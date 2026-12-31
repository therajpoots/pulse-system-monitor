//! Direct Win32 readers: memory status, performance info, power status, the
//! battery class driver (IOCTL), power plan / power mode, SMBIOS tables,
//! registry strings, local-time offset and DWM window styling.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, FILETIME, SYSTEMTIME};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Storage::FileSystem::CreateFileW;
use windows_sys::Win32::System::Power::{
    GetSystemPowerStatus, PowerGetActiveScheme, PowerReadFriendlyName, SYSTEM_POWER_STATUS,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::Registry::{RegCloseKey, RegGetValueW, RegOpenKeyExW};
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GetSystemFirmwareTable, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW};
use windows_sys::Win32::System::Time::SystemTimeToFileTime;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowLongPtrW};

use crate::snapshot::{AtaSmart, BatterySample, BatteryStatic, DriveHealth, MemModule, NvmeSmart, SmbiosInfo};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A plain message of Windows, for the moment when Pulse has no window of its own.
pub fn message_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND};
    unsafe { MessageBoxW(0, wide(text).as_ptr(), wide(title).as_ptr(), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND) };
}

fn utf16_until_nul(buf: &[u16]) -> String {
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

// ---- memory ----------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct MemStatus {
    pub load_pct: u32,
    pub total: u64,
    pub available: u64,
    pub pagefile_total: u64,
    pub pagefile_available: u64,
}

pub fn memory_status() -> Option<MemStatus> {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return None;
    }
    Some(MemStatus {
        load_pct: status.dwMemoryLoad,
        total: status.ullTotalPhys,
        available: status.ullAvailPhys,
        pagefile_total: status.ullTotalPageFile,
        pagefile_available: status.ullAvailPageFile,
    })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PerfInfo {
    pub commit_total: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    pub system_cache: u64,
    pub kernel_total: u64,
    pub kernel_paged: u64,
    pub kernel_nonpaged: u64,
    pub page_size: u64,
    pub handles: u32,
    pub processes: u32,
    pub threads: u32,
}

pub fn performance_info() -> Option<PerfInfo> {
    let mut info: PERFORMANCE_INFORMATION = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
    info.cb = size;
    if unsafe { K32GetPerformanceInfo(&mut info, size) } == 0 {
        return None;
    }
    let page = info.PageSize as u64;
    Some(PerfInfo {
        commit_total: info.CommitTotal as u64 * page,
        commit_limit: info.CommitLimit as u64 * page,
        commit_peak: info.CommitPeak as u64 * page,
        system_cache: info.SystemCache as u64 * page,
        kernel_total: info.KernelTotal as u64 * page,
        kernel_paged: info.KernelPaged as u64 * page,
        kernel_nonpaged: info.KernelNonpaged as u64 * page,
        page_size: page,
        handles: info.HandleCount,
        processes: info.ProcessCount,
        threads: info.ThreadCount,
    })
}

// ---- power status ----------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct PowerStatus {
    pub ac_online: Option<bool>,
    pub battery_present: bool,
    pub charging: bool,
    pub percent: Option<u8>,
    pub life_s: Option<u32>,
    pub battery_saver: bool,
}

pub fn power_status() -> Option<PowerStatus> {
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return None;
    }
    let told = PowerStatus {
        ac_online: match status.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        battery_present: status.BatteryFlag != 128 && status.BatteryFlag != 255,
        charging: status.BatteryFlag & 8 != 0,
        percent: (status.BatteryLifePercent != 255).then_some(status.BatteryLifePercent),
        life_s: (status.BatteryLifeTime != u32::MAX).then_some(status.BatteryLifeTime),
        battery_saver: status.SystemStatusFlag & 1 != 0,
    };
    #[cfg(feature = "samples")]
    let told = super::sample_laptop::power(told);
    Some(told)
}

/// Friendly name of the active power plan ("Balanced", ...).
pub fn power_plan_name() -> Option<String> {
    unsafe {
        let mut guid: *mut GUID = null_mut();
        if PowerGetActiveScheme(0, &mut guid) != 0 || guid.is_null() {
            return None;
        }
        let mut size: u32 = 0;
        PowerReadFriendlyName(0, guid, null(), null(), null_mut(), &mut size);
        let mut buffer = vec![0u16; (size as usize / 2).max(1) + 1];
        let status = PowerReadFriendlyName(0, guid, null(), null(), buffer.as_mut_ptr() as *mut u8, &mut size);
        LocalFree(guid as *mut c_void);
        (status == 0).then(|| utf16_until_nul(&buffer))
    }
}

// ---- battery class driver --------------------------------------------------

const GUID_DEVCLASS_BATTERY: GUID = GUID {
    data1: 0x72631E54,
    data2: 0x78A4,
    data3: 0x11D0,
    data4: [0xBC, 0xF7, 0x00, 0xAA, 0x00, 0xB7, 0xB3, 0x2A],
};
const DIGCF_PRESENT: u32 = 0x2;
const DIGCF_DEVICEINTERFACE: u32 = 0x10;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const OPEN_EXISTING: u32 = 3;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const INVALID_HANDLE_VALUE: isize = -1;
const IOCTL_BATTERY_QUERY_TAG: u32 = 0x294040;
const IOCTL_BATTERY_QUERY_INFORMATION: u32 = 0x294044;
const IOCTL_BATTERY_QUERY_STATUS: u32 = 0x29404C;
const BATTERY_UNKNOWN_CAPACITY: u32 = 0xFFFF_FFFF;
const BATTERY_UNKNOWN_VOLTAGE: u32 = 0xFFFF_FFFF;
const BATTERY_UNKNOWN_RATE: i32 = i32::MIN;
const BATTERY_UNKNOWN_TIME: u32 = 0xFFFF_FFFF;
const BATTERY_CAPACITY_RELATIVE: u32 = 0x4000_0000;

#[repr(C)]
struct BatteryQueryInformation {
    tag: u32,
    level: u32,
    at_rate: i32,
}

#[repr(C)]
struct BatteryInformation {
    capabilities: u32,
    technology: u8,
    reserved: [u8; 3],
    chemistry: [u8; 4],
    designed_capacity: u32,
    full_charged_capacity: u32,
    default_alert1: u32,
    default_alert2: u32,
    critical_bias: u32,
    cycle_count: u32,
}

#[repr(C)]
struct BatteryWaitStatus {
    tag: u32,
    timeout: u32,
    power_state: u32,
    low_capacity: u32,
    high_capacity: u32,
}

#[repr(C)]
struct BatteryStatus {
    power_state: u32,
    capacity: u32,
    voltage: u32,
    rate: i32,
}

pub struct Battery {
    handle: isize,
    tag: u32,
    pub info: BatteryStatic,
}

unsafe fn ioctl<I, O>(handle: isize, code: u32, input: &I, output: &mut O) -> bool {
    let mut returned: u32 = 0;
    DeviceIoControl(
        handle,
        code,
        input as *const I as *const c_void,
        std::mem::size_of::<I>() as u32,
        output as *mut O as *mut c_void,
        std::mem::size_of::<O>() as u32,
        &mut returned,
        null_mut(),
    ) != 0
}

unsafe fn ioctl_string(handle: isize, tag: u32, level: u32) -> Option<String> {
    let query = BatteryQueryInformation { tag, level, at_rate: 0 };
    let mut buffer = [0u16; 256];
    let mut returned: u32 = 0;
    let ok = DeviceIoControl(
        handle,
        IOCTL_BATTERY_QUERY_INFORMATION,
        &query as *const _ as *const c_void,
        std::mem::size_of::<BatteryQueryInformation>() as u32,
        buffer.as_mut_ptr() as *mut c_void,
        (buffer.len() * 2) as u32,
        &mut returned,
        null_mut(),
    ) != 0;
    ok.then(|| utf16_until_nul(&buffer).trim().to_owned())
        .filter(|s| !s.is_empty())
}

impl Battery {
    /// Opens the first present battery device.
    pub fn open() -> Option<Self> {
        unsafe {
            let set = SetupDiGetClassDevsW(&GUID_DEVCLASS_BATTERY, null(), 0, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
            if set == INVALID_HANDLE_VALUE || set == 0 {
                return None;
            }
            let mut result = None;
            for index in 0..8u32 {
                let mut interface: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
                interface.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
                if SetupDiEnumDeviceInterfaces(set, null(), &GUID_DEVCLASS_BATTERY, index, &mut interface) == 0 {
                    break;
                }
                let mut required: u32 = 0;
                SetupDiGetDeviceInterfaceDetailW(set, &interface, null_mut(), 0, &mut required, null_mut());
                if required == 0 {
                    continue;
                }
                let mut buffer = vec![0u64; (required as usize + 7) / 8 + 1];
                let detail = buffer.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                (*detail).cbSize = if std::mem::size_of::<usize>() == 8 { 8 } else { 6 };
                if SetupDiGetDeviceInterfaceDetailW(set, &interface, detail, required, null_mut(), null_mut()) == 0 {
                    continue;
                }
                let path_ptr = (*detail).DevicePath.as_ptr();
                let handle = CreateFileW(
                    path_ptr,
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    0,
                );
                if handle == INVALID_HANDLE_VALUE || handle == 0 {
                    continue;
                }
                let wait: u32 = 0;
                let mut tag: u32 = 0;
                if !ioctl(handle, IOCTL_BATTERY_QUERY_TAG, &wait, &mut tag) || tag == 0 {
                    CloseHandle(handle);
                    continue;
                }
                let query = BatteryQueryInformation { tag, level: 0, at_rate: 0 };
                let mut info: BatteryInformation = std::mem::zeroed();
                let mut stat = BatteryStatic {
                    present: true,
                    ..Default::default()
                };
                if ioctl(handle, IOCTL_BATTERY_QUERY_INFORMATION, &query, &mut info) {
                    stat.chemistry = String::from_utf8_lossy(&info.chemistry)
                        .trim_matches(char::from(0))
                        .trim()
                        .to_owned();
                    stat.relative_units = info.capabilities & BATTERY_CAPACITY_RELATIVE != 0;
                    stat.designed_mwh = (info.designed_capacity != BATTERY_UNKNOWN_CAPACITY).then_some(info.designed_capacity);
                    stat.full_charged_mwh =
                        (info.full_charged_capacity != BATTERY_UNKNOWN_CAPACITY).then_some(info.full_charged_capacity);
                    stat.cycle_count = (info.cycle_count != 0).then_some(info.cycle_count);
                }
                let query = BatteryQueryInformation { tag, level: 5, at_rate: 0 };
                // day, month, and the year as two bytes
                let mut made = [0u8; 4];
                if ioctl(handle, IOCTL_BATTERY_QUERY_INFORMATION, &query, &mut made) {
                    let year = u16::from_le_bytes([made[2], made[3]]);
                    stat.made = ((2005..2100).contains(&year) && (1..=12).contains(&made[1])).then_some((year, made[1]));
                }
                stat.name = ioctl_string(handle, tag, 4).unwrap_or_default();
                stat.manufacturer = ioctl_string(handle, tag, 6).unwrap_or_default();
                result = Some(Battery {
                    handle,
                    tag,
                    info: stat,
                });
                break;
            }
            SetupDiDestroyDeviceInfoList(set);
            result
        }
    }

    pub fn status(&self) -> Option<BatterySample> {
        unsafe {
            let wait = BatteryWaitStatus {
                tag: self.tag,
                timeout: 0,
                power_state: 0,
                low_capacity: 0,
                high_capacity: 0,
            };
            let mut status: BatteryStatus = std::mem::zeroed();
            if !ioctl(self.handle, IOCTL_BATTERY_QUERY_STATUS, &wait, &mut status) {
                return None;
            }
            let mut sample = BatterySample {
                on_ac: status.power_state & 1 != 0,
                discharging: status.power_state & 2 != 0,
                charging: status.power_state & 4 != 0,
                critical: status.power_state & 8 != 0,
                capacity_mwh: (status.capacity != BATTERY_UNKNOWN_CAPACITY).then_some(status.capacity),
                voltage_mv: (status.voltage != BATTERY_UNKNOWN_VOLTAGE).then_some(status.voltage),
                rate_mw: (status.rate != BATTERY_UNKNOWN_RATE).then_some(status.rate),
                estimated_time_s: None,
                temperature_c: None,
            };
            let query = BatteryQueryInformation { tag: self.tag, level: 3, at_rate: 0 };
            let mut seconds: u32 = 0;
            if ioctl(self.handle, IOCTL_BATTERY_QUERY_INFORMATION, &query, &mut seconds) && seconds != BATTERY_UNKNOWN_TIME {
                sample.estimated_time_s = Some(seconds);
            }
            let query = BatteryQueryInformation { tag: self.tag, level: 2, at_rate: 0 };
            let mut tenths_kelvin: u32 = 0;
            if ioctl(self.handle, IOCTL_BATTERY_QUERY_INFORMATION, &query, &mut tenths_kelvin) && tenths_kelvin > 0 {
                sample.temperature_c = Some(tenths_kelvin as f32 / 10.0 - 273.15);
            }
            Some(sample)
        }
    }
}

impl Drop for Battery {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

// ---- SMBIOS ----------------------------------------------------------------

struct SmbiosStructure<'a> {
    kind: u8,
    data: &'a [u8],
    strings: Vec<String>,
}

impl SmbiosStructure<'_> {
    fn byte(&self, offset: usize) -> u8 {
        self.data.get(offset).copied().unwrap_or(0)
    }
    fn word(&self, offset: usize) -> u16 {
        u16::from_le_bytes([self.byte(offset), self.byte(offset + 1)])
    }
    fn dword(&self, offset: usize) -> u32 {
        u32::from_le_bytes([self.byte(offset), self.byte(offset + 1), self.byte(offset + 2), self.byte(offset + 3)])
    }
    fn qword(&self, offset: usize) -> u64 {
        (self.dword(offset) as u64) | ((self.dword(offset + 4) as u64) << 32)
    }
    fn string(&self, offset: usize) -> String {
        let index = self.byte(offset) as usize;
        if index == 0 {
            return String::new();
        }
        self.strings.get(index - 1).cloned().unwrap_or_default().trim().to_owned()
    }
}

fn parse_smbios(table: &[u8]) -> Vec<SmbiosStructure<'_>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let kind = table[pos];
        let length = table[pos + 1] as usize;
        if length < 4 || pos + length > table.len() {
            break;
        }
        let data = &table[pos..pos + length];
        let mut cursor = pos + length;
        let mut strings = Vec::new();
        loop {
            let start = cursor;
            while cursor < table.len() && table[cursor] != 0 {
                cursor += 1;
            }
            if cursor >= table.len() {
                break;
            }
            if cursor == start {
                // "\0\0" right after the formatted area: structure has no strings.
                cursor += 2;
                break;
            }
            strings.push(String::from_utf8_lossy(&table[start..cursor]).into_owned());
            cursor += 1;
            if cursor < table.len() && table[cursor] == 0 {
                cursor += 1;
                break;
            }
        }
        out.push(SmbiosStructure { kind, data, strings });
        if kind == 127 {
            break;
        }
        pos = cursor;
    }
    out
}

fn memory_type_name(code: u8) -> &'static str {
    match code {
        0x12 => "SDRAM",
        0x13 => "SGRAM",
        0x14 => "RDRAM",
        0x15 => "DDR",
        0x16 => "DDR2",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x20 => "HBM",
        0x21 => "HBM2",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        0x24 => "HBM3",
        _ => "RAM",
    }
}

fn form_factor_name(code: u8) -> &'static str {
    match code {
        0x03 => "SIMM",
        0x09 => "DIMM",
        0x0C => "RIMM",
        0x0D => "SODIMM",
        0x0E => "SRIMM",
        0x0F => "FB-DIMM",
        0x10 => "Die",
        0x05 => "Chip",
        0x0B => "Row of chips",
        _ => "",
    }
}

/// A table of the firmware, empty when there is none.
fn firmware_table(provider: u32, table: u32) -> Vec<u8> {
    let size = unsafe { GetSystemFirmwareTable(provider, table, null_mut(), 0) };
    let mut bytes = vec![0u8; size as usize];
    let written = unsafe { GetSystemFirmwareTable(provider, table, bytes.as_mut_ptr(), size) } as usize;
    // more than there was room for: nothing was written
    bytes.truncate(if written > bytes.len() { 0 } else { written });
    bytes
}

fn smbios_table() -> Vec<u8> {
    const RSMB: u32 = 0x5253_4D42;
    // eight bytes of Windows' own come first
    firmware_table(RSMB, 0).get(8..).unwrap_or_default().to_vec()
}

/// All structures of one kind, without their texts.
pub fn smbios_structures(kind: u8) -> Vec<Vec<u8>> {
    parse_smbios(&smbios_table()).iter().filter(|s| s.kind == kind).map(|s| s.data.to_vec()).collect()
}

/// All structures of one kind, each with its texts.
pub fn smbios_texts(kind: u8) -> Vec<(Vec<u8>, Vec<String>)> {
    parse_smbios(&smbios_table()).into_iter().filter(|s| s.kind == kind).map(|s| (s.data.to_vec(), s.strings)).collect()
}

/// An ACPI table by its name, like "DSDT".
pub fn acpi_table(name: &[u8; 4]) -> Vec<u8> {
    const ACPI: u32 = 0x4143_5049;
    firmware_table(ACPI, u32::from_le_bytes(*name))
}

pub fn smbios_info() -> SmbiosInfo {
    let mut info = SmbiosInfo::default();
    let table = smbios_table();
    for s in parse_smbios(&table) {
        match s.kind {
            0 => {
                info.bios_vendor = s.string(0x04);
                info.bios_version = s.string(0x05);
                info.bios_date = s.string(0x08);
            }
            1 => {
                info.sys_manufacturer = s.string(0x04);
                info.sys_product = s.string(0x05);
                info.sys_version = s.string(0x06);
            }
            2 => {
                info.board_manufacturer = s.string(0x04);
                info.board_product = s.string(0x05);
            }
            4 if info.cpu_version.is_empty() => {
                info.cpu_socket = s.string(0x04);
                info.cpu_version = s.string(0x10);
                info.cpu_max_mhz = s.word(0x14) as u32;
                info.cpu_current_mhz = s.word(0x16) as u32;
                let cores = s.byte(0x23) as u32;
                let threads = s.byte(0x25) as u32;
                info.cpu_cores = if cores == 0xFF && s.data.len() > 0x2B { s.word(0x2A) as u32 } else { cores };
                info.cpu_threads = if threads == 0xFF && s.data.len() > 0x2F { s.word(0x2E) as u32 } else { threads };
                let family = s.byte(0x06);
                let family = if family == 0xFE && s.data.len() > 0x29 { s.word(0x28) } else { family as u16 };
                info.cpu_family = format!("code 0x{family:02X}");
                let voltage = s.byte(0x11);
                info.cpu_voltage_v = if voltage & 0x80 != 0 { (voltage & 0x7F) as f32 / 10.0 } else { 0.0 };
                info.cpu_external_mhz = s.word(0x12) as u32;
                if s.data.len() >= 0x10 {
                    info.cpu_id = u64::from_le_bytes(s.data[0x08..0x10].try_into().unwrap_or([0; 8]));
                }
                if s.data.len() > 0x27 {
                    let c = s.word(0x26);
                    for (bit, name) in [(2, "64-bit"), (3, "multi-core"), (4, "hardware threads"), (5, "execute protection"), (6, "enhanced virtualization"), (7, "power/performance control"), (8, "128-bit capable")] {
                        if c & (1 << bit) != 0 {
                            info.cpu_characteristics.push(name.to_owned());
                        }
                    }
                }
            }
            7 => {
                let raw = s.word(0x09);
                let size_bytes = if raw == 0xFFFF && s.data.len() > 0x1E {
                    let v = s.dword(0x1B);
                    (v & 0x7FFF_FFFF) as u64 * if v & 0x8000_0000 != 0 { 65536 } else { 1024 }
                } else {
                    (raw & 0x7FFF) as u64 * if raw & 0x8000 != 0 { 65536 } else { 1024 }
                };
                if size_bytes == 0 {
                    continue;
                }
                let assoc = match s.byte(0x12) {
                    3 => "direct",
                    4 => "2-way",
                    5 => "4-way",
                    6 => "full",
                    7 => "8-way",
                    8 => "16-way",
                    9 => "12-way",
                    10 => "24-way",
                    11 => "32-way",
                    12 => "48-way",
                    13 => "64-way",
                    14 => "20-way",
                    _ => "",
                };
                let kind = match s.byte(0x11) {
                    3 => "instruction",
                    4 => "data",
                    5 => "unified",
                    _ => "",
                };
                info.caches.push(crate::snapshot::SmbiosCache {
                    designation: s.string(0x04),
                    size_bytes,
                    associativity: assoc.to_owned(),
                    kind: kind.to_owned(),
                });
            }
            16 if info.mem_slots == 0 => {
                let max_kb = s.dword(0x07);
                info.mem_max_capacity = if max_kb == 0x8000_0000 && s.data.len() > 0x16 { s.qword(0x0F) } else { max_kb as u64 * 1024 };
                info.mem_slots = s.word(0x0D) as u32;
                info.mem_error_correction = match s.byte(0x0E) {
                    3 => "none",
                    4 => "parity",
                    5 => "single-bit ECC",
                    6 => "multi-bit ECC",
                    7 => "CRC",
                    _ => "",
                }
                .to_owned();
            }
            17 => {
                let raw_size = s.word(0x0C);
                let size_bytes = if raw_size == 0 || raw_size == 0xFFFF {
                    0
                } else if raw_size == 0x7FFF {
                    s.dword(0x1C) as u64 * 1024 * 1024
                } else if raw_size & 0x8000 != 0 {
                    (raw_size & 0x7FFF) as u64 * 1024
                } else {
                    raw_size as u64 * 1024 * 1024
                };
                if size_bytes == 0 {
                    continue;
                }
                info.memory.push(MemModule {
                    locator: s.string(0x10),
                    bank: s.string(0x11),
                    size_bytes,
                    speed_mts: s.word(0x15) as u32,
                    configured_mts: if s.data.len() > 0x21 { s.word(0x20) as u32 } else { 0 },
                    type_name: memory_type_name(s.byte(0x12)).to_owned(),
                    form_factor: form_factor_name(s.byte(0x0E)).to_owned(),
                    manufacturer: s.string(0x17),
                    part_number: s.string(0x1A),
                    configured_mv: if s.data.len() > 0x27 { s.word(0x26) as u32 } else { 0 },
                    total_width: s.word(0x08) as u32,
                    data_width: s.word(0x0A) as u32,
                    ranks: if s.data.len() > 0x1B { (s.byte(0x1B) & 0x0F) as u32 } else { 0 },
                    serial: s.string(0x18),
                    min_mv: if s.data.len() > 0x23 { s.word(0x22) as u32 } else { 0 },
                    max_mv: if s.data.len() > 0x25 { s.word(0x24) as u32 } else { 0 },
                    technology: if s.data.len() > 0x28 {
                        match s.byte(0x28) {
                            3 => "DRAM",
                            4 => "NVDIMM-N",
                            5 => "NVDIMM-F",
                            6 => "NVDIMM-P",
                            7 => "Intel Optane",
                            _ => "",
                        }
                        .to_owned()
                    } else {
                        String::new()
                    },
                });
            }
            _ => {}
        }
    }
    info
}

// ---- the computer ----------------------------------------------------------

/// Name, version and build of the system.
pub struct Os {
    pub name: String,
    pub version: String,
    pub build: String,
}

pub fn os() -> Os {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build: u32 = registry_string(KEY, "CurrentBuild").and_then(|b| b.parse().ok()).unwrap_or(0);
    let product = registry_string(KEY, "ProductName").unwrap_or_default();
    Os {
        // Windows 11 still calls itself 10 there
        name: if build >= 22000 { product.replace("Windows 10", "Windows 11") } else { product },
        version: registry_string(KEY, "DisplayVersion").unwrap_or_default(),
        build: format!("{build}.{}", registry_dword(KEY, "UBR").unwrap_or(0)),
    }
}

/// Empty when Windows does not know it.
pub fn cpu_name() -> String {
    registry_string(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_default()
}

pub fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// Opens a file to write in it; everything goes to the drive at once, not into a cache first.
pub fn open_through(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const WRITE_THROUGH: u32 = 0x8000_0000;
    std::fs::OpenOptions::new().write(true).create(true).truncate(false).custom_flags(WRITE_THROUGH).open(path)
}

/// Whether a file lies on a drive that can be pulled out.
pub fn on_a_stick(path: &std::path::Path) -> bool {
    let root: String = path.to_string_lossy().chars().take(3).collect();
    // SAFETY: a zero-terminated root path.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide(&root).as_ptr()) == 2 }
}

/// Whether a volume of the counters is a drive with a letter ("C:"), not a hidden partition.
pub fn is_volume(name: &str) -> bool {
    name.len() == 2 && name.ends_with(':')
}

// ---- registry / misc -------------------------------------------------------

pub fn registry_string(subkey: &str, value: &str) -> Option<String> {
    const HKLM: isize = 0x8000_0002u32 as i32 as isize;
    registry_string_in(HKLM, subkey, value)
}

/// What this PC says about where it stands: the words of its time zone, "(UTC+05:00) Islamabad, Karachi",
/// and the two letters of the country its user chose.
pub fn whereabouts() -> (String, String) {
    #[cfg(feature = "samples")]
    if super::demo::on() {
        return super::demo::whereabouts();
    }
    const HKCU: isize = 0x8000_0001u32 as i32 as isize;
    const ZONES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones";
    let zone = registry_string(r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation", "TimeZoneKeyName").unwrap_or_default();
    let words = registry_string(&format!(r"{ZONES}\{zone}"), "Display").unwrap_or(zone);
    (words, registry_string_in(HKCU, r"Control Panel\International\Geo", "Name").unwrap_or_default())
}

fn registry_string_in(root: isize, subkey: &str, value: &str) -> Option<String> {
    const RRF_RT_REG_SZ: u32 = 0x2;
    let subkey_w = wide(subkey);
    let value_w = wide(value);
    let mut size: u32 = 0;
    unsafe {
        if RegGetValueW(root, subkey_w.as_ptr(), value_w.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) != 0 {
            return None;
        }
        let mut buffer = vec![0u16; size as usize / 2 + 1];
        if RegGetValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr() as *mut c_void,
            &mut size,
        ) != 0
        {
            return None;
        }
        Some(utf16_until_nul(&buffer).trim().to_owned())
    }
}

pub fn registry_dword(subkey: &str, value: &str) -> Option<u32> {
    const HKLM: isize = 0x8000_0002u32 as i32 as isize;
    registry_dword_in(HKLM, subkey, value)
}

/// Windows "apps use light theme" setting of the current user.
pub fn system_light_theme() -> bool {
    const HKCU: isize = 0x8000_0001u32 as i32 as isize;
    registry_dword_in(HKCU, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme") == Some(1)
}

fn registry_dword_in(root: isize, subkey: &str, value: &str) -> Option<u32> {
    const RRF_RT_REG_DWORD: u32 = 0x10;
    let subkey_w = wide(subkey);
    let value_w = wide(value);
    let mut data: u32 = 0;
    let mut size: u32 = 4;
    unsafe {
        (RegGetValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut data as *mut u32 as *mut c_void,
            &mut size,
        ) == 0)
            .then_some(data)
    }
}

pub fn uptime_seconds() -> f64 {
    unsafe { GetTickCount64() as f64 / 1000.0 }
}

/// Seconds to add to a UTC unix timestamp to get local wall-clock time.
pub fn local_utc_offset_seconds() -> i64 {
    unsafe {
        let mut local: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut local);
        let mut file_time: FILETIME = std::mem::zeroed();
        if SystemTimeToFileTime(&local, &mut file_time) == 0 {
            return 0;
        }
        let ticks = ((file_time.dwHighDateTime as u64) << 32) | file_time.dwLowDateTime as u64;
        let local_unix = (ticks / 10_000_000) as i64 - 11_644_473_600;
        let utc_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        local_unix - utc_unix
    }
}

pub fn process_image_name(pid: u32) -> Option<String> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return None;
        }
        let mut buffer = vec![0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..len as usize]);
        #[cfg(feature = "samples")]
        let path = super::demo::file(path);
        Some(path)
    }
}

/// Native Windows 11 rounded corners + dark title-bar colouring for an
/// undecorated window (replaces the transparent-window trick, which can flicker).
pub fn style_window(hwnd: isize, border_rgb: (u8, u8, u8)) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: u32 = 2;
    let dark: u32 = 1;
    let round: u32 = DWMWCP_ROUND;
    let color: u32 = (border_rgb.2 as u32) << 16 | (border_rgb.1 as u32) << 8 | border_rgb.0 as u32;
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const u32 as *const c_void, 4);
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const u32 as *const c_void, 4);
        DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &color as *const u32 as *const c_void, 4);
    }
}


// ---- physical drive health (storage property queries) ----------------------

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;

fn open_drive(index: u32) -> Option<isize> {
    let path = wide(&format!(r"\\.\PhysicalDrive{index}"));
    // Zero desired access is enough for property queries and works without admin rights.
    let handle = unsafe { CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, 0) };
    (handle != INVALID_HANDLE_VALUE && handle != 0).then_some(handle)
}

unsafe fn storage_query(handle: isize, input: &[u8], output: &mut [u8]) -> Option<usize> {
    let mut returned: u32 = 0;
    let ok = DeviceIoControl(
        handle,
        IOCTL_STORAGE_QUERY_PROPERTY,
        input.as_ptr() as *const c_void,
        input.len() as u32,
        output.as_mut_ptr() as *mut c_void,
        output.len() as u32,
        &mut returned,
        null_mut(),
    ) != 0;
    ok.then_some(returned as usize)
}

fn le_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn le_u128(b: &[u8], o: usize) -> u128 {
    u128::from_le_bytes(b[o..o + 16].try_into().unwrap())
}

fn ansi_at(buf: &[u8], offset: usize) -> String {
    if offset == 0 || offset >= buf.len() {
        return String::new();
    }
    let end = buf[offset..].iter().position(|b| *b == 0).map(|p| offset + p).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[offset..end]).trim().to_owned()
}

fn bus_type_name(code: u32) -> &'static str {
    match code {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "IEEE 1394",
        5 => "SSA",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        14 => "Virtual",
        15 => "File-backed virtual",
        16 => "Storage Spaces",
        17 => "NVMe",
        18 => "SCM",
        19 => "UFS",
        _ => "Unknown bus",
    }
}

/// Model / serial / firmware / bus type, device temperature with thresholds and,
/// for NVMe drives, the SMART / health log page. Everything is optional.
pub fn drive_health(index: u32) -> Option<DriveHealth> {
    let handle = open_drive(index)?;
    let mut health = DriveHealth {
        index,
        ..Default::default()
    };
    unsafe {
        // StorageDeviceProperty (0), PropertyStandardQuery (0)
        let query = [0u8; 12];
        let mut out = vec![0u8; 2048];
        if let Some(n) = storage_query(handle, &query, &mut out) {
            if n >= 36 {
                health.model = format!("{} {}", ansi_at(&out, le_u32(&out, 12) as usize), ansi_at(&out, le_u32(&out, 16) as usize))
                    .trim()
                    .to_owned();
                health.firmware = ansi_at(&out, le_u32(&out, 20) as usize);
                health.serial = ansi_at(&out, le_u32(&out, 24) as usize);
                health.bus_type = bus_type_name(le_u32(&out, 28)).to_owned();
            }
        }

        // StorageDeviceTemperatureProperty (51)
        let mut query = [0u8; 12];
        query[..4].copy_from_slice(&51u32.to_le_bytes());
        let mut out = vec![0u8; 24 + 16 * 8];
        if let Some(n) = storage_query(handle, &query, &mut out) {
            if n >= 40 {
                let critical = le_u16(&out, 8) as i16;
                let warning = le_u16(&out, 10) as i16;
                let count = le_u16(&out, 12) as usize;
                if critical > 0 {
                    health.critical_temp_c = Some(critical as f32);
                }
                if warning > 0 {
                    health.warning_temp_c = Some(warning as f32);
                }
                if count > 0 {
                    let temp = le_u16(&out, 24 + 2) as i16;
                    if temp > -100 && temp < 200 {
                        health.temperature_c = Some(temp as f32);
                    }
                }
            }
        }

        // NVMe SMART / health log via StorageAdapterProtocolSpecificProperty (49)
        if health.bus_type == "NVMe" || health.bus_type == "Unknown bus" {
            let mut buffer = vec![0u8; 8 + 40 + 512];
            buffer[0..4].copy_from_slice(&49u32.to_le_bytes()); // PropertyId
            buffer[4..8].copy_from_slice(&0u32.to_le_bytes()); // PropertyStandardQuery
            let p = 8;
            buffer[p..p + 4].copy_from_slice(&3u32.to_le_bytes()); // ProtocolTypeNvme
            buffer[p + 4..p + 8].copy_from_slice(&2u32.to_le_bytes()); // NVMeDataTypeLogPage
            buffer[p + 8..p + 12].copy_from_slice(&2u32.to_le_bytes()); // health info log page
            buffer[p + 12..p + 16].copy_from_slice(&0u32.to_le_bytes()); // sub value
            buffer[p + 16..p + 20].copy_from_slice(&40u32.to_le_bytes()); // ProtocolDataOffset
            buffer[p + 20..p + 24].copy_from_slice(&512u32.to_le_bytes()); // ProtocolDataLength
            let input = buffer.clone();
            if let Some(n) = storage_query(handle, &input, &mut buffer) {
                let data_offset = 8 + le_u32(&buffer, 8 + 16) as usize;
                let data_len = le_u32(&buffer, 8 + 20) as usize;
                if n >= data_offset + 196 && data_len >= 196 && data_offset + 200 <= buffer.len() {
                    let log = &buffer[data_offset..];
                    let temp_k = le_u16(log, 1);
                    health.nvme = Some(NvmeSmart {
                        critical_warning: log[0],
                        available_spare: log[3],
                        spare_threshold: log[4],
                        percentage_used: log[5],
                        data_read_bytes: le_u128(log, 32) * 512_000,
                        data_written_bytes: le_u128(log, 48) * 512_000,
                        controller_busy_min: le_u128(log, 96) as u64,
                        power_cycles: le_u128(log, 112) as u64,
                        power_on_hours: le_u128(log, 128) as u64,
                        unsafe_shutdowns: le_u128(log, 144) as u64,
                        media_errors: le_u128(log, 160) as u64,
                        error_log_entries: le_u128(log, 176) as u64,
                        warning_temp_minutes: le_u32(log, 192),
                        critical_temp_minutes: le_u32(log, 196),
                    });
                    if health.temperature_c.is_none() && temp_k > 200 {
                        health.temperature_c = Some(temp_k as f32 - 273.15);
                    }
                    if health.bus_type == "Unknown bus" {
                        health.bus_type = "NVMe".to_owned();
                    }
                }
            }
        }
        // a drive for SATA keeps a table of its own; behind USB nothing comes through
        if health.nvme.is_none() && matches!(health.bus_type.as_str(), "SATA" | "ATA" | "RAID" | "Unknown bus") {
            const IOCTL_STORAGE_PREDICT_FAILURE: u32 = 0x002D_1100;
            let mut answer = [0u8; 516];
            let mut returned = 0u32;
            if DeviceIoControl(handle, IOCTL_STORAGE_PREDICT_FAILURE, null(), 0, answer.as_mut_ptr().cast(), answer.len() as u32, &mut returned, null_mut()) != 0 && returned as usize >= answer.len() {
                health.ata = ata_smart(&answer[4..], le_u32(&answer, 0) != 0, &health.model);
                if health.temperature_c.is_none() {
                    health.temperature_c = health.ata.as_ref().and_then(|smart| smart.temperature).map(f32::from);
                }
            }
        }
        CloseHandle(handle);
    }
    let _ = le_u64;
    Some(health)
}

/// Reads the table of a drive for SATA: thirty lines with a number, a value that falls from 100 to 0 in most
/// of them, and the count itself.
fn ata_smart(table: &[u8], failing: bool, model: &str) -> Option<AtaSmart> {
    let model = model.to_uppercase();
    let mut smart = AtaSmart { failing, ..AtaSmart::default() };
    let mut lines = 0;
    for line in table.get(2..362)?.chunks_exact(12).filter(|line| line[0] != 0) {
        lines += 1;
        let (id, value) = (line[0], line[3]);
        // the upper bytes of a count hold other things with some makers
        let low = u64::from(u32::from_le_bytes([line[5], line[6], line[7], line[8]]));
        let all = low | u64::from(line[9]) << 32 | u64::from(line[10]) << 40;
        match id {
            5 => smart.reallocated = Some(low),
            9 => smart.hours = Some(low).filter(|hours| *hours < 300_000),
            12 => smart.starts = Some(low),
            197 => smart.pending = Some(low),
            198 => smart.uncorrectable = Some(low),
            190 | 194 => smart.temperature = Some(line[5]).filter(|celsius| (5..110).contains(celsius)).or(smart.temperature),
            177 if model.starts_with("SAMSUNG") => smart.left = Some(value.min(100)),
            202 if model.starts_with("CT") || model.contains("MICRON") || model.contains("CRUCIAL") => smart.left = Some(value.min(100)),
            231 if model.contains("KINGSTON") => smart.left = Some(value.min(100)),
            233 if model.contains("INTEL") => smart.left = Some(value.min(100)),
            241 if model.starts_with("SAMSUNG") => smart.written = Some(all * 512),
            246 if model.starts_with("CT") || model.contains("MICRON") || model.contains("CRUCIAL") => smart.written = Some(all * 512),
            _ => {}
        }
    }
    (lines > 0).then_some(smart)
}

// ---- reboot / crash evidence -----------------------------------------------

pub fn registry_key_exists(subkey: &str) -> bool {
    const HKLM: isize = 0x8000_0002u32 as i32 as isize;
    const KEY_READ: u32 = 0x2_0019;
    let subkey_w = wide(subkey);
    let mut key: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKLM, subkey_w.as_ptr(), 0, KEY_READ, &mut key) == 0 {
            RegCloseKey(key);
            true
        } else {
            false
        }
    }
}

pub fn pending_reboot() -> bool {
    registry_key_exists(r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired")
        || registry_key_exists(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending")
        || registry_string(r"SYSTEM\CurrentControlSet\Control\Session Manager", "PendingFileRenameOperations")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
}

fn modified_unix(meta: &std::fs::Metadata) -> Option<f64> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs_f64())
}

/// Crash dumps left by blue screens: (name, modified time) newest first, plus the full MEMORY.DMP time.
pub fn crash_dumps() -> (Vec<(String, f64)>, Option<f64>) {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let mut dumps: Vec<(String, f64)> = std::fs::read_dir(format!(r"{root}\Minidump"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().map(|x| x.eq_ignore_ascii_case("dmp")).unwrap_or(false))
                .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), modified_unix(&e.metadata().ok()?)?)))
                .collect()
        })
        .unwrap_or_default();
    dumps.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let memory = std::fs::metadata(format!(r"{root}\MEMORY.DMP")).ok().and_then(|m| modified_unix(&m));
    (dumps, memory)
}


// ---- screen and full-screen programs -----------------------------------------

/// Current primary display mode: width, height, refresh rate (Hz).
pub fn display_mode() -> (u32, u32, u32) {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    let ok = unsafe { EnumDisplaySettingsW(null(), ENUM_CURRENT_SETTINGS, &mut mode) } != 0;
    if ok {
        (mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency)
    } else {
        (0, 0, 0)
    }
}

/// The process whose window is in front.
pub fn program_in_front() -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd != 0 {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
    }
    (pid != 0).then_some(pid)
}

/// The process whose window is in front and covers its whole monitor without a title bar.
pub fn full_screen_program() -> Option<u32> {
    full_screen_window().map(|(_, pid)| pid)
}

/// That window and its process.
pub fn full_screen_window() -> Option<(isize, u32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, GWL_STYLE, WS_CAPTION};
    unsafe {
        let hwnd = GetForegroundWindow();
        // no window is ever in front on the hidden desktop where Pulse is tested
        #[cfg(feature = "samples")]
        let hwnd = std::env::var("PULSE_SAMPLE_FRONT").ok().and_then(|title| find_window(&title)).unwrap_or(hwnd);
        if hwnd == 0 || hwnd == GetShellWindow() || hwnd == GetDesktopWindow() {
            return None;
        }
        let (left, top, right, bottom) = window_monitor_rect(hwnd)?;
        let mut rect: RECT = std::mem::zeroed();
        let covers = GetWindowRect(hwnd, &mut rect) != 0 && rect.left <= left && rect.top <= top && rect.right >= right && rect.bottom >= bottom;
        if !covers || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (pid != 0).then_some((hwnd, pid))
    }
}

/// Pixel rectangle (left, top, right, bottom) of the monitor a window is on.
pub fn window_monitor_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if monitor == 0 {
            return None;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let r = info.rcMonitor;
        Some((r.left, r.top, r.right, r.bottom))
    }
}

/// Tells the shell that a window is (or no longer is) a full-screen window, so
/// the taskbar drops below it while it is active. Pulse's full-screen dashboard
/// is a plain window laid over the monitor, not a winit full-screen window, so
/// the shell has to be told explicitly.
pub fn mark_fullscreen(hwnd: isize, on: bool) {
    use windows::Win32::Foundation::{BOOL, HWND};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ITaskbarList2, TaskbarList};
    unsafe {
        // winit already initialised COM on this thread; a second call is harmless
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(list) = CoCreateInstance::<_, ITaskbarList2>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
            let _ = list.HrInit();
            let _ = list.MarkFullscreenWindow(HWND(hwnd as *mut c_void), BOOL::from(on));
        }
    }
}

/// Hides a window without hiding it from the program: a cloaked window is not drawn, has no
/// taskbar button and is not in Alt-Tab, but still gets its messages (a really hidden window
/// makes eframe redraw without a pause).
pub fn cloak(hwnd: isize, on: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
    let value: i32 = on.into();
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_CLOAK as u32, (&value as *const i32).cast(), 4);
    }
}

/// Puts the main window away so that only the tray icon is left, or brings it back. A window
/// that comes back stays cloaked: the caller shows it once it has painted fresh content.
pub fn park_window(hwnd: isize, parked: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOWMINNOACTIVE};
    if parked {
        cloak(hwnd, true);
    }
    unsafe {
        ShowWindow(hwnd, if parked { SW_SHOWMINNOACTIVE } else { SW_RESTORE });
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(list) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
            let window = HWND(hwnd as *mut c_void);
            let _ = list.HrInit();
            let _ = if parked { list.DeleteTab(window) } else { list.AddTab(window) };
        }
        if !parked {
            SetForegroundWindow(hwnd);
        }
    }
}

/// Hands memory that is not in use right now back to Windows; pages needed again are simply
/// mapped back in. Called once when Pulse goes out of sight.
pub fn trim_memory() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Free room and size of the drive a path lies on, in bytes.
pub fn drive_room(path: &str) -> Option<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let (mut free, mut size) = (0u64, 0u64);
    let ok = unsafe { GetDiskFreeSpaceExW(wide(path).as_ptr(), &mut free, &mut size, null_mut()) };
    (ok != 0).then_some((free, size))
}

/// For threads with long work: they wait whenever anybody else needs the processor. With
/// `out_of_sight` the drives serve them last as well.
pub fn step_back(out_of_sight: bool) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe {
        SetThreadPriority(GetCurrentThread(), if out_of_sight { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_PRIORITY_BELOW_NORMAL });
    }
}

/// For a thread that has to be on time and only works for moments.
pub fn step_forward() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}

/// One row of the kernel process table (`NtQuerySystemInformation(SystemProcessInformation)`):
/// everything the Processes tab shows, for every process, from a single call.
#[derive(Clone, Debug, Default)]
pub struct ProcRow {
    pub pid: u32,
    pub parent_pid: u32,
    /// Image name without the extension ("msedge"), "System" / "Idle" for the kernel rows.
    pub name: String,
    pub threads: u32,
    pub handles: u32,
    /// Kernel + user time in 100 ns units (cumulative).
    pub cpu_100ns: u64,
    /// Process start as unix seconds.
    pub created_unix: f64,
    pub working_set: u64,
    pub working_set_private: u64,
    pub private_bytes: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    /// Every thread is suspended: paused by the user or parked by Windows.
    pub suspended: bool,
}

#[repr(C)]
#[allow(non_snake_case)]
struct SystemProcessInformation {
    NextEntryOffset: u32,
    NumberOfThreads: u32,
    WorkingSetPrivateSize: i64,
    HardFaultCount: u32,
    NumberOfThreadsHighWatermark: u32,
    CycleTime: u64,
    CreateTime: i64,
    UserTime: i64,
    KernelTime: i64,
    ImageNameLength: u16,
    ImageNameMaximumLength: u16,
    ImageNameBuffer: *const u16,
    BasePriority: i32,
    UniqueProcessId: usize,
    InheritedFromUniqueProcessId: usize,
    HandleCount: u32,
    SessionId: u32,
    UniqueProcessKey: usize,
    PeakVirtualSize: usize,
    VirtualSize: usize,
    PageFaultCount: u32,
    PeakWorkingSetSize: usize,
    WorkingSetSize: usize,
    QuotaPeakPagedPoolUsage: usize,
    QuotaPagedPoolUsage: usize,
    QuotaPeakNonPagedPoolUsage: usize,
    QuotaNonPagedPoolUsage: usize,
    PagefileUsage: usize,
    PeakPagefileUsage: usize,
    PrivatePageCount: usize,
    ReadOperationCount: i64,
    WriteOperationCount: i64,
    OtherOperationCount: i64,
    ReadTransferCount: i64,
    WriteTransferCount: i64,
    OtherTransferCount: i64,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, length: u32, return_length: *mut u32) -> i32;
}

/// The thread records follow each process record (80 bytes each on 64-bit Windows, with the
/// state at offset 68 and the wait reason at 72). Nearly every process is decided by its
/// first thread, so this costs next to nothing.
fn all_threads_suspended(buffer: &[u8], start: usize, threads: usize) -> bool {
    const RECORD: usize = 80;
    const WAITING: u32 = 5;
    const SUSPENDED: u32 = 5;
    let field = |at: usize| buffer.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    threads > 0 && (0..threads).all(|i| field(start + i * RECORD + 68) == Some(WAITING) && field(start + i * RECORD + 72) == Some(SUSPENDED))
}

/// The whole process table in one kernel call (~1 ms for a few hundred processes).
pub fn process_table(buffer: &mut Vec<u8>) -> Vec<ProcRow> {
    const SYSTEM_PROCESS_INFORMATION: u32 = 5;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    if buffer.len() < 256 << 10 {
        buffer.resize(256 << 10, 0);
    }
    let mut needed = 0u32;
    for _ in 0..4 {
        let status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buffer.as_mut_ptr() as *mut c_void, buffer.len() as u32, &mut needed) };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            buffer.resize((needed as usize + (64 << 10)).max(buffer.len() * 2), 0);
            continue;
        }
        if status != 0 {
            return Vec::new();
        }
        break;
    }
    let mut rows = Vec::with_capacity(400);
    let mut offset = 0usize;
    loop {
        if offset + std::mem::size_of::<SystemProcessInformation>() > buffer.len() {
            break;
        }
        let p = unsafe { &*(buffer.as_ptr().add(offset) as *const SystemProcessInformation) };
        let name = if p.ImageNameBuffer.is_null() || p.ImageNameLength == 0 {
            if p.UniqueProcessId == 0 { "Idle".to_owned() } else { "System".to_owned() }
        } else {
            let chars = unsafe { std::slice::from_raw_parts(p.ImageNameBuffer, (p.ImageNameLength / 2) as usize) };
            let full = String::from_utf16_lossy(chars);
            match full.rsplit_once('.') {
                Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") => stem.to_owned(),
                _ => full,
            }
        };
        rows.push(ProcRow {
            pid: p.UniqueProcessId as u32,
            parent_pid: p.InheritedFromUniqueProcessId as u32,
            name,
            threads: p.NumberOfThreads,
            handles: p.HandleCount,
            cpu_100ns: (p.KernelTime.max(0) + p.UserTime.max(0)) as u64,
            created_unix: if p.CreateTime > 0 { p.CreateTime as f64 / 1e7 - 11_644_473_600.0 } else { 0.0 },
            working_set: p.WorkingSetSize as u64,
            working_set_private: p.WorkingSetPrivateSize.max(0) as u64,
            private_bytes: p.PrivatePageCount as u64,
            read_bytes: p.ReadTransferCount.max(0) as u64,
            write_bytes: p.WriteTransferCount.max(0) as u64,
            suspended: all_threads_suspended(buffer, offset + std::mem::size_of::<SystemProcessInformation>(), p.NumberOfThreads as usize),
        });
        if p.NextEntryOffset == 0 {
            break;
        }
        offset += p.NextEntryOffset as usize;
    }
    rows
}

/// Processor time each thread of some processes has used so far: process, thread, 100 ns. Read from
/// the table `process_table` has left in the buffer.
pub fn thread_times(buffer: &[u8], pids: &[u32]) -> Vec<(u32, u32, u64)> {
    const RECORD: usize = 80;
    let head = std::mem::size_of::<SystemProcessInformation>();
    let long = |at: usize| buffer.get(at..at + 8).and_then(|bytes| bytes.try_into().ok()).map_or(0, u64::from_le_bytes);
    let mut times = Vec::new();
    let mut offset = 0usize;
    while !pids.is_empty() && offset + head <= buffer.len() {
        let p = unsafe { &*(buffer.as_ptr().add(offset) as *const SystemProcessInformation) };
        let pid = p.UniqueProcessId as u32;
        if pids.contains(&pid) {
            // kernel time, user time, …, the number of the thread at 48
            let records = (0..p.NumberOfThreads as usize).map(|i| offset + head + i * RECORD);
            times.extend(records.map(|at| (pid, long(at + 48) as u32, long(at) + long(at + 8))));
        }
        if p.NextEntryOffset == 0 {
            break;
        }
        offset += p.NextEntryOffset as usize;
    }
    times
}

/// Claims the single-instance lock: a named mutex that lives as long as this process.
/// Returns false when another Pulse already holds it.
pub fn claim_single_instance() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = wide("Local\\Pulse.SystemVitals.SingleInstance");
    let handle = unsafe { CreateMutexW(null(), 1, name.as_ptr()) };
    if handle == 0 {
        // access denied = the mutex exists and belongs to a Pulse running as administrator;
        // any other failure must not block the start
        return unsafe { GetLastError() } != ERROR_ACCESS_DENIED;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        return false;
    }
    // the handle is deliberately kept open so the mutex stays owned until the process ends
    true
}

/// Whether another process runs as administrator; None when it may not be asked.
pub fn is_elevated_process(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process == 0 {
            return None;
        }
        let mut token = 0;
        let mut answer = None;
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) != 0 {
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut size = 0;
            if GetTokenInformation(token, TokenElevation, (&mut elevation as *mut TOKEN_ELEVATION).cast(), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut size) != 0 {
                answer = Some(elevation.TokenIsElevated != 0);
            }
            CloseHandle(token);
        }
        CloseHandle(process);
        answer
    }
}

/// Rights an account can have but Windows leaves switched off until a program needs them. The
/// numbers are fixed in every Windows.
#[derive(Clone, Copy)]
pub enum Right {
    ShutDown = 19,
    Debug = 20,
}

/// Switches a right on for this process. False when the account does not have it.
pub fn switch_on(right: Right) -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, LUID};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let wanted = LUID_AND_ATTRIBUTES { Luid: LUID { LowPart: right as u32, HighPart: 0 }, Attributes: SE_PRIVILEGE_ENABLED };
    let rights = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [wanted] };
    unsafe {
        let mut token = 0;
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        // it also reports success when the account lacks the right; the error code tells
        let done = AdjustTokenPrivileges(token, 0, &rights, 0, null_mut(), null_mut()) != 0 && GetLastError() == 0;
        CloseHandle(token);
        done
    }
}

/// Restart as administrator: waits until the Pulse that started this one has saved and quit.
/// One that hangs is ended after `patience`, otherwise the restart would quietly do nothing.
pub fn take_over(pid: u32, patience: std::time::Duration) {
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    // the number may belong to another program by now: only ever touch a Pulse
    let own = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let is_pulse = process_image_name(pid).map(|image| image.eq_ignore_ascii_case(&own)).unwrap_or(false);
    if pid == std::process::id() || !is_pulse {
        return;
    }
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process == 0 {
            return;
        }
        if WaitForSingleObject(process, patience.as_millis() as u32) == WAIT_TIMEOUT {
            TerminateProcess(process, 0);
            WaitForSingleObject(process, 2000);
        }
        CloseHandle(process);
    }
}

/// Brings the running Pulse window to the front (restores it when minimised).
pub fn raise_existing(title: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW};
    let Some(hwnd) = find_window(title) else { return false };
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        SetForegroundWindow(hwnd);
    }
    true
}

/// Top-level window with exactly this title.
pub fn find_window(title: &str) -> Option<isize> {
    let title = wide(title);
    let hwnd = unsafe { FindWindowW(null(), title.as_ptr()) };
    (hwnd != 0).then_some(hwnd)
}

/// The window of the calling thread that has the focus: owner of a dialog.
pub fn active_window() -> isize {
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() }
}

/// Windows' "Open file" dialog. Blocks until it is closed, so it needs a thread of its own.
/// `filters` are pairs of a name and patterns: ("Log files", "*.log;*.txt").
pub fn pick_file(owner: isize, title: &str, folder: &str, filters: &[(&str, &str)]) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let mut filter: Vec<u16> = filters.iter().flat_map(|(name, patterns)| [wide(name), wide(patterns)]).flatten().collect();
    filter.push(0);
    let (title, folder) = (wide(title), wide(folder));
    let mut file = vec![0u16; 4096];
    let picked = unsafe {
        let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let mut dialog: OPENFILENAMEW = std::mem::zeroed();
        dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        dialog.hwndOwner = owner;
        dialog.lpstrFilter = filter.as_ptr();
        dialog.nFilterIndex = 1;
        dialog.lpstrFile = file.as_mut_ptr();
        dialog.nMaxFile = file.len() as u32;
        dialog.lpstrTitle = title.as_ptr();
        if folder.len() > 1 {
            dialog.lpstrInitialDir = folder.as_ptr();
        }
        dialog.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT;
        let picked = GetOpenFileNameW(&mut dialog) != 0;
        if com {
            CoUninitialize();
        }
        picked
    };
    let length = file.iter().position(|c| *c == 0).unwrap_or(0);
    (picked && length > 0).then(|| std::ffi::OsString::from_wide(&file[..length]).into())
}

/// The folder of the user for pictures, wherever it was moved to.
pub fn pictures_folder() -> std::path::PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let known = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok().and_then(|path| {
            let text = path.to_string().ok();
            CoTaskMemFree(Some(path.as_ptr().cast_const().cast()));
            text
        })
    };
    match known {
        Some(path) => path.into(),
        None => std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Pictures"),
    }
}

/// A test opens nothing on the desktop of whoever sits at the PC.
fn is_a_test(what: &str) -> bool {
    let test = std::env::var_os("PULSE_DRY_RUN").is_some();
    if test {
        log::info!("a test, so this is not opened: {what}");
    }
    test
}

/// Opens the folder of a file with the file selected.
pub fn show_in_folder(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    if is_a_test(&path.display().to_string()) {
        return;
    }
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let explorer = std::path::Path::new(&windows).join("explorer.exe");
    let mut command = std::process::Command::new(explorer);
    command.raw_arg(format!("/select,\"{}\"", path.display())).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let _ = command.spawn();
}

/// Asks a search engine, in the browser of the user.
pub fn search_web(words: &str) {
    shell_open(&format!("https://www.google.com/search?q={}", super::in_address(words)));
}

/// Opens a folder or file with the shell.
pub fn shell_open(path: &str) {
    if is_a_test(path) {
        return;
    }
    let verb = wide("open");
    let target = wide(path);
    unsafe {
        ShellExecuteW(0, verb.as_ptr(), target.as_ptr(), null(), null(), 1);
    }
}

/// A window a person can see and close, with the process it belongs to.
pub struct AppWindow {
    pub pid: u32,
    pub title: String,
    /// Has not answered Windows for more than five seconds.
    pub hung: bool,
    pub minimised: bool,
    pub(super) handle: isize,
}

impl AppWindow {
    #[cfg(test)]
    pub fn window(&self) -> isize {
        self.handle
    }
}

/// The windows of the task bar. Hidden, owned and tool windows and Pulse's own are left out.
pub fn app_windows() -> Vec<AppWindow> {
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowExW, GetClassNameW, GetWindow, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, GWL_EXSTYLE,
        GW_OWNER, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };

    unsafe extern "system" fn visit(hwnd: isize, list: isize) -> i32 {
        let list = &mut *(list as *mut Vec<AppWindow>);
        if IsWindowVisible(hwnd) == 0 || GetWindow(hwnd, GW_OWNER) != 0 {
            return 1;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_EX_TOOLWINDOW != 0 && style & WS_EX_APPWINDOW == 0 {
            return 1;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut c_void, 4);
        // a stored name: this does not wait for a window that hangs
        let mut text = [0u16; 256];
        let length = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32);
        if cloaked != 0 || length <= 0 {
            return 1;
        }
        let mut class = [0u16; 64];
        let class_length = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..class_length]);
        if class == "Progman" || class == "WorkerW" {
            return 1;
        }
        // the frame of a store app belongs to a helper of Windows, its content to the app
        let mut owner = hwnd;
        if class == "ApplicationFrameWindow" {
            let core = wide("Windows.UI.Core.CoreWindow");
            let inside = FindWindowExW(hwnd, 0, core.as_ptr(), null());
            if inside != 0 {
                owner = inside;
            }
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(owner, &mut pid);
        if pid != 0 && pid != std::process::id() {
            let title = String::from_utf16_lossy(&text[..length as usize]);
            list.push(AppWindow { pid, title, hung: IsHungAppWindow(hwnd) != 0, minimised: IsIconic(hwnd) != 0, handle: hwnd });
        }
        1
    }

    let mut list: Vec<AppWindow> = Vec::new();
    unsafe {
        EnumWindows(Some(visit), &mut list as *mut Vec<AppWindow> as isize);
    }
    list
}

/// Closes the windows of these processes the way the cross in their corner does: the program
/// may still ask to save. Returns how many windows were asked.
pub fn ask_to_close(pids: &[u32]) -> usize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    app_windows().iter().filter(|w| pids.contains(&w.pid) && unsafe { PostMessageW(w.handle, WM_CLOSE, 0, 0) } != 0).count()
}

/// A Windows error code in Windows' own words.
pub fn error_text(code: u32) -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::{FormatMessageW, FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS};
    if code == 5 || code == 0x8007_0005 {
        return "Windows refused: this needs administrator rights.".to_owned();
    }
    let mut text = [0u16; 512];
    let length = unsafe {
        FormatMessageW(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, null(), code, 0, text.as_mut_ptr(), text.len() as u32, null())
    } as usize;
    let words = String::from_utf16_lossy(&text[..length]);
    match words.trim() {
        "" => format!("Windows error 0x{code:08X}."),
        words => words.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_of_a_sata_drive_is_read() {
        let mut table = [0u8; 512];
        let mut line = |n: usize, id: u8, value: u8, raw: &[u8]| {
            let at = 2 + n * 12;
            table[at] = id;
            table[at + 3] = value;
            table[at + 5..at + 5 + raw.len()].copy_from_slice(raw);
        };
        line(0, 5, 100, &[3]);
        // hours with something else in the upper bytes
        line(1, 9, 90, &[0x10, 0x27, 0, 0, 0x55, 0x66]);
        line(2, 12, 99, &[0xe8, 0x03]);
        line(3, 194, 66, &[34, 0, 20, 0, 45]);
        line(4, 177, 87, &[0x20]);
        line(5, 241, 99, &[0, 0, 0, 0, 1]);
        line(6, 197, 100, &[0]);
        let smart = ata_smart(&table, false, "Samsung SSD 860 EVO 500GB").unwrap();
        assert_eq!((smart.reallocated, smart.hours, smart.starts, smart.pending), (Some(3), Some(10_000), Some(1000), Some(0)));
        assert_eq!((smart.temperature, smart.left, smart.written), (Some(34), Some(87), Some((1u64 << 32) * 512)));
        // what only Samsung means by these numbers is not believed of others
        let other = ata_smart(&table, true, "ST1000LM035").unwrap();
        assert_eq!((other.failing, other.left, other.written, other.hours), (true, None, None, Some(10_000)));
        assert_eq!(ata_smart(&[0; 512], false, ""), None);
    }

    /// Whatever drives this PC has, everything about them can be said.
    #[test]
    fn the_drives_of_this_pc() {
        let specs = crate::sources::devices::disk_specs(&crate::sources::devices::pci_devices());
        for spec in &specs {
            let Some(health) = drive_health(spec.index) else { continue };
            let about = crate::drives::About::of(&health, Some(spec));
            println!("{:?}\n{}\n{:#?}\n{:?}", about.signs(), about.verdict.words, about.facts().into_iter().filter(|(name, _)| *name != "Serial number").collect::<Vec<_>>(), spec.ata);
            assert!(!about.name.is_empty() || health.model.is_empty());
        }
    }
}
