//! Whose PC this is: whether a company still has it in its hands, whether a password guards its settings, and
//! whether Windows on it is paid for. For somebody who is about to buy it. Everything is only read.

use std::ffi::{c_void, CStr};

use windows_sys::core::GUID;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use super::reg::{Key, MACHINE};
use super::win::{self, wide};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ties {
    /// The network of a company it belongs to, on its own servers.
    pub domain: Option<String>,
    /// The same with Microsoft's servers: the name of the organisation, or its number.
    pub cloud: Option<String>,
    /// Who manages it from afar.
    pub managed: Option<String>,
    /// Who will ask for the account of the company after Windows was set up anew.
    pub autopilot: Option<String>,
    /// A program against theft that comes back after every new start.
    pub tracker: bool,
    /// Whether a password is asked before the PC starts, and before its settings may be changed.
    pub start_password: Option<bool>,
    pub setup_password: Option<bool>,
    pub genuine: Option<bool>,
    /// The server that keeps this Windows alive; companies have one, and so have cracks.
    pub key_server: Option<String>,
    /// A licence for Windows is stored in the PC itself.
    pub key_inside: bool,
    /// Version 2 of the security chip, which Windows 11 asks for.
    pub chip: Option<bool>,
    pub serial: String,
    /// A laptop, a tablet or one of both.
    pub portable: bool,
    /// When Windows was set up, unix seconds.
    pub set_up: Option<f64>,
}

impl Ties {
    pub fn belongs_to(&self) -> Option<&str> {
        [&self.domain, &self.cloud, &self.managed, &self.autopilot].into_iter().find_map(|who| who.as_deref())
    }
}

pub fn ties() -> Ties {
    let versions = Key::read(MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let (start_password, setup_password) = passwords();
    let machine = win::smbios_texts(1);
    Ties {
        domain: domain(),
        cloud: cloud(),
        managed: managed(),
        autopilot: autopilot(),
        tracker: ["rpcnet", "rpcnetp"].iter().any(|name| win::registry_key_exists(&format!(r"SYSTEM\CurrentControlSet\Services\{name}"))),
        start_password,
        setup_password,
        genuine: genuine(),
        key_server: Key::read(MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\SoftwareProtectionPlatform")
            .and_then(|key| key.text("KeyManagementServiceName"))
            .filter(|server| !server.trim().is_empty()),
        key_inside: !win::acpi_table(b"MSDM").is_empty(),
        chip: chip(),
        serial: machine.first().and_then(|(data, texts)| text(data, texts, 7)).filter(|serial| is_serial(serial)).unwrap_or_default(),
        portable: win::smbios_structures(3).iter().any(|data| data.get(5).is_some_and(|kind| matches!(kind & 0x7f, 8..=12 | 14 | 30..=32))),
        set_up: versions.and_then(|key| key.number("InstallDate")).map(f64::from).filter(|when| *when > 0.0),
    }
}

/// The text a structure of the firmware points to.
fn text(data: &[u8], texts: &[String], at: usize) -> Option<String> {
    let number = usize::from(*data.get(at)?);
    texts.get(number.checked_sub(1)?).map(|text| text.trim().to_owned())
}

/// Some makers leave the field as it came from the factory.
fn is_serial(serial: &str) -> bool {
    const EMPTY: [&str; 7] = ["to be filled by o.e.m.", "system serial number", "default string", "not specified", "none", "0", "123456789"];
    !serial.is_empty() && !EMPTY.contains(&serial.to_lowercase().as_str())
}

/// The status of the passwords, as the firmware tells it.
fn passwords() -> (Option<bool>, Option<bool>) {
    let status = win::smbios_structures(24).first().and_then(|data| data.get(4).copied());
    let of = |shift: u8| match status? >> shift & 3 {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    (of(6), of(2))
}

/// The library may be missing on a small Windows, so none of it is linked.
fn call(library: &str, name: &CStr) -> Option<unsafe extern "system" fn() -> isize> {
    // SAFETY: names that end with 0; only libraries of Windows itself.
    unsafe {
        let library = LoadLibraryExW(wide(library).as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if library == 0 { None } else { GetProcAddress(library, name.as_ptr().cast()) }
    }
}

fn domain() -> Option<String> {
    type Joined = unsafe extern "system" fn(*const u16, *mut *mut u16, *mut i32) -> u32;
    type Free = unsafe extern "system" fn(*const c_void) -> u32;
    const DOMAIN: i32 = 3;
    // SAFETY: the forms these functions have since Windows 2000; the name is given back after reading.
    unsafe {
        let joined: Joined = std::mem::transmute(call("netapi32.dll", c"NetGetJoinInformation")?);
        let free: Free = std::mem::transmute(call("netapi32.dll", c"NetApiBufferFree")?);
        let (mut name, mut kind) = (std::ptr::null_mut::<u16>(), 0i32);
        if joined(std::ptr::null(), &mut name, &mut kind) != 0 || name.is_null() {
            return None;
        }
        let length = (0..256).find(|n| *name.add(*n) == 0).unwrap_or(0);
        let words = String::from_utf16_lossy(std::slice::from_raw_parts(name, length));
        free(name.cast());
        (kind == DOMAIN).then_some(words)
    }
}

fn cloud() -> Option<String> {
    const PLACE: &str = r"SYSTEM\CurrentControlSet\Control\CloudDomainJoin";
    let joined = Key::read(MACHINE, &format!(r"{PLACE}\JoinInfo"))?;
    joined.subkeys().into_iter().find_map(|name| {
        let tenant = Key::read(MACHINE, &format!(r"{PLACE}\JoinInfo\{name}"))?.text("TenantId")?;
        let called = Key::read(MACHINE, &format!(r"{PLACE}\TenantInfo\{tenant}")).and_then(|key| key.text("DisplayName"));
        Some(called.filter(|name| !name.trim().is_empty()).unwrap_or(tenant))
    })
}

fn managed() -> Option<String> {
    const PLACE: &str = r"SOFTWARE\Microsoft\Enrollments";
    Key::read(MACHINE, PLACE)?.subkeys().into_iter().find_map(|name| {
        let key = Key::read(MACHINE, &format!(r"{PLACE}\{name}"))?;
        // entries of other kinds lie next to those of a management
        let account = key.text("UPN").filter(|account| account.contains('@'))?;
        (key.number("EnrollmentState") == Some(1)).then(|| account.rsplit('@').next().unwrap_or_default().to_owned())
    })
}

fn autopilot() -> Option<String> {
    let key = Key::read(MACHINE, r"SOFTWARE\Microsoft\Provisioning\Diagnostics\Autopilot")?;
    let filled = |name: &str| key.text(name).filter(|text| !text.trim().is_empty());
    filled("CloudAssignedTenantDomain").or_else(|| filled("CloudAssignedTenantId"))
}

fn genuine() -> Option<bool> {
    type Genuine = unsafe extern "system" fn(*const GUID, *mut i32, *mut c_void) -> i32;
    const WINDOWS: GUID = GUID::from_u128(0x55c92734_d682_4d71_983e_d6ec3f16059f);
    // SAFETY: the form of this function since Windows Vista; the last answer is not wanted.
    unsafe {
        let ask: Genuine = std::mem::transmute(call("slwga.dll", c"SLIsGenuineLocal")?);
        let mut state = 0i32;
        (ask(&WINDOWS, &mut state, std::ptr::null_mut()) == 0).then_some(state == 0)
    }
}

fn chip() -> Option<bool> {
    type Info = unsafe extern "system" fn(u32, *mut [u32; 4]) -> u32;
    // SAFETY: four numbers, the second of them the version.
    unsafe {
        let ask: Info = std::mem::transmute(call("tbs.dll", c"Tbsi_GetDeviceInfo")?);
        let mut told = [1u32, 0, 0, 0];
        Some(ask(std::mem::size_of_val(&told) as u32, &mut told) == 0 && told[1] >= 2)
    }
}

/// Whether the screen notices fingers, and how many at once.
pub fn touch_points() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_DIGITIZER, SM_MAXIMUMTOUCHES};
    /// A touch screen, inside or beside the PC, that is ready.
    const TOUCH: i32 = 0x1 | 0x2;
    const READY: i32 = 0x80;
    // SAFETY: plain questions.
    let (kind, points) = unsafe { (GetSystemMetrics(SM_DIGITIZER), GetSystemMetrics(SM_MAXIMUMTOUCHES)) };
    if kind & TOUCH != 0 && kind & READY != 0 { points.max(1) as u32 } else { 0 }
}

/// How many devices of a class are there now.
fn present(class: u128) -> usize {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT};
    let class = GUID::from_u128(class);
    let mut size = 0u32;
    // SAFETY: Windows tells how much room it needs and gets that much.
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(&mut size, &class, std::ptr::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != 0 || size < 2 {
            return 0;
        }
        let mut list = vec![0u16; size as usize];
        if CM_Get_Device_Interface_ListW(&class, std::ptr::null(), list.as_mut_ptr(), size, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != 0 {
            return 0;
        }
        list.split(|unit| *unit == 0).filter(|place| !place.is_empty()).count()
    }
}

/// None when there is none, otherwise whether it is switched on.
pub fn bluetooth() -> Option<bool> {
    if present(0x0850302a_b344_4fda_9be9_90576b8d46f0) > 0 {
        return Some(true);
    }
    // its transmitter stays in the list of devices when it is switched off
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, DIGCF_PRESENT, SP_DEVINFO_DATA};
    const CLASS: GUID = GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974);
    // SAFETY: the list is made here and given back.
    unsafe {
        let list = SetupDiGetClassDevsW(&CLASS, std::ptr::null(), 0, DIGCF_PRESENT);
        if list == -1 || list == 0 {
            return None;
        }
        let mut device: SP_DEVINFO_DATA = std::mem::zeroed();
        device.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        let there = SetupDiEnumDeviceInfo(list, 0, &mut device) != 0;
        SetupDiDestroyDeviceInfoList(list);
        there.then_some(false)
    }
}

pub fn has_camera() -> bool {
    present(0xe5323777_f976_4f5b_9b55_b94699c46e44) > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_numbers_are_none() {
        assert!(is_serial("5CD1234ABC") && !is_serial("To be filled by O.E.M.") && !is_serial(""));
        assert_eq!(text(&[1, 27, 0, 0, 1, 2, 3, 4], &["a".into(), "b".into(), "c".into(), " d ".into()], 7).as_deref(), Some("d"));
        assert_eq!(text(&[1, 27, 0, 0, 1, 2, 3, 0], &["a".into()], 7), None);
    }

    #[test]
    fn the_ties_of_this_pc() {
        let began = std::time::Instant::now();
        let mut ties = ties();
        // the number stays out of the log
        ties.serial = format!("{} signs", ties.serial.len());
        println!("{ties:#?}\n{:.0} ms; touch {}, bluetooth {:?}, camera {}", began.elapsed().as_secs_f64() * 1000.0, touch_points(), bluetooth(), has_camera());
    }
}
