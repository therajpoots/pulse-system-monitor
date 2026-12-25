//! CPU-Z-style static hardware detail, read once at start:
//! CPUID (vendor, family / model / stepping, instruction sets, reported clocks),
//! the processor topology with every cache level (Windows), PCI devices with
//! their PCIe link generation / lanes (device properties), the NVMe controller
//! of every drive and the PCI device each drive hangs off.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::core::GUID;

#[derive(Clone, Debug, Default)]
pub struct CpuId {
    pub vendor: String,
    pub brand: String,
    pub family: u32,
    pub model: u32,
    pub stepping: u32,
    pub signature: u32,
    pub features: Vec<&'static str>,
    pub hypervisor: bool,
    /// CPUID leaf 0x16 (Intel): base / max / bus MHz as the firmware reports them.
    pub base_mhz: u32,
    pub max_mhz: u32,
    pub bus_mhz: u32,
    pub address_bits: (u32, u32),
}

#[derive(Clone, Debug, Default)]
pub struct CacheLevel {
    pub level: u8,
    pub kind: &'static str,
    pub size: u64,
    /// Number of caches of this kind in the system and logical processors that share one.
    pub count: u32,
    pub shared_by: u32,
    pub associativity: u8,
    pub line: u16,
}

#[derive(Clone, Debug, Default)]
pub struct Topology {
    pub packages: u32,
    pub numa_nodes: u32,
    pub physical_cores: u32,
    pub logical: u32,
    pub smt: bool,
    /// Cores per efficiency class (hybrid parts: class 1 = performance, 0 = efficient).
    pub classes: Vec<(u8, u32)>,
    pub caches: Vec<CacheLevel>,
}

#[derive(Clone, Debug, Default)]
pub struct PciDevice {
    pub instance_id: String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub cur_gen: u32,
    pub cur_lanes: u32,
    pub max_gen: u32,
    pub max_lanes: u32,
}

impl PciDevice {
    pub fn link_text(&self) -> String {
        if self.cur_gen == 0 || self.cur_lanes == 0 {
            return "link not reported".to_owned();
        }
        let mut s = format!("PCIe {}.0 ×{}", self.cur_gen, self.cur_lanes);
        if self.max_gen > 0 && (self.max_gen != self.cur_gen || self.max_lanes != self.cur_lanes) {
            s.push_str(&format!(" (max {}.0 ×{})", self.max_gen, self.max_lanes));
        }
        s.push_str(&format!(" · {:.2} GB/s", pcie_gbs(self.cur_gen, self.cur_lanes)));
        s
    }
}

/// Usable link bandwidth per direction in GB/s (payload after encoding overhead).
pub fn pcie_gbs(gen: u32, lanes: u32) -> f64 {
    let per_lane = match gen {
        1 => 0.25,
        2 => 0.5,
        3 => 0.985,
        4 => 1.969,
        5 => 3.938,
        6 => 7.563,
        _ => 0.0,
    };
    per_lane * lanes as f64
}

#[derive(Clone, Debug, Default)]
pub struct NvmeIdentify {
    pub version: String,
    pub capacity_bytes: u128,
    pub namespaces: u32,
    pub max_transfer_kib: u32,
    pub volatile_write_cache: bool,
    /// Per power state: max power W, entry latency µs, exit latency µs.
    pub power_states: Vec<(f32, u32, u32)>,
    pub warning_temp_c: Option<f32>,
    pub critical_temp_c: Option<f32>,
    pub lba_bytes: u32,
    pub namespace_bytes: u128,
}

#[derive(Clone, Debug, Default)]
pub struct DiskSpec {
    pub index: u32,
    pub pci: Option<PciDevice>,
    pub nvme: Option<NvmeIdentify>,
}

#[derive(Clone, Debug, Default)]
pub struct Specs {
    pub cpuid: CpuId,
    pub topology: Topology,
    pub pci: Vec<PciDevice>,
    pub disks: Vec<DiskSpec>,
}

pub fn collect() -> Specs {
    let pci = pci_devices();
    let mut disks = disk_specs(&pci);
    disks.sort_by_key(|d| d.index);
    Specs { cpuid: cpuid(), topology: topology(), pci, disks }
}

impl Specs {
    /// PCI device of a graphics adapter by its DXGI vendor / device id.
    pub fn gpu_link(&self, vendor_id: u32, device_id: u32) -> Option<&PciDevice> {
        self.pci.iter().find(|p| p.vendor_id as u32 == vendor_id && p.device_id as u32 == device_id)
    }
    pub fn disk(&self, index: u32) -> Option<&DiskSpec> {
        self.disks.iter().find(|d| d.index == index)
    }
}

// ---- CPUID -------------------------------------------------------------------

#[cfg(target_arch = "x86_64")]
fn cpuid() -> CpuId {
    use std::arch::x86_64::{__cpuid, __cpuid_count};
    let leaf = |l: u32, s: u32| __cpuid_count(l, s);
    let r0 = __cpuid(0);
    let max_leaf = r0.eax;
    let mut vendor = Vec::new();
    vendor.extend_from_slice(&r0.ebx.to_le_bytes());
    vendor.extend_from_slice(&r0.edx.to_le_bytes());
    vendor.extend_from_slice(&r0.ecx.to_le_bytes());
    let vendor = String::from_utf8_lossy(&vendor).trim().to_owned();
    let r1 = leaf(1, 0);
    let stepping = r1.eax & 0xF;
    let base_model = (r1.eax >> 4) & 0xF;
    let base_family = (r1.eax >> 8) & 0xF;
    let ext_model = (r1.eax >> 16) & 0xF;
    let ext_family = (r1.eax >> 20) & 0xFF;
    let family = if base_family == 0xF { base_family + ext_family } else { base_family };
    let model = if base_family == 0x6 || base_family == 0xF { (ext_model << 4) | base_model } else { base_model };
    let mut features: Vec<&'static str> = Vec::new();
    let mut f = |on: bool, name: &'static str| {
        if on {
            features.push(name);
        }
    };
    let edx1 = r1.edx;
    let ecx1 = r1.ecx;
    f(edx1 & (1 << 23) != 0, "MMX");
    f(edx1 & (1 << 25) != 0, "SSE");
    f(edx1 & (1 << 26) != 0, "SSE2");
    f(ecx1 & 1 != 0, "SSE3");
    f(ecx1 & (1 << 9) != 0, "SSSE3");
    f(ecx1 & (1 << 19) != 0, "SSE4.1");
    f(ecx1 & (1 << 20) != 0, "SSE4.2");
    f(ecx1 & (1 << 28) != 0, "AVX");
    f(ecx1 & (1 << 12) != 0, "FMA3");
    f(ecx1 & (1 << 29) != 0, "F16C");
    f(ecx1 & (1 << 25) != 0, "AES-NI");
    f(ecx1 & (1 << 1) != 0, "PCLMULQDQ");
    f(ecx1 & (1 << 23) != 0, "POPCNT");
    f(ecx1 & (1 << 22) != 0, "MOVBE");
    f(ecx1 & (1 << 30) != 0, "RDRAND");
    f(ecx1 & (1 << 5) != 0, "VT-x");
    f(edx1 & (1 << 28) != 0, "HTT");
    if max_leaf >= 7 {
        let r7 = leaf(7, 0);
        f(r7.ebx & (1 << 3) != 0, "BMI1");
        f(r7.ebx & (1 << 8) != 0, "BMI2");
        f(r7.ebx & (1 << 5) != 0, "AVX2");
        f(r7.ebx & (1 << 18) != 0, "RDSEED");
        f(r7.ebx & (1 << 19) != 0, "ADX");
        f(r7.ebx & (1 << 29) != 0, "SHA");
        f(r7.ebx & (1 << 4) != 0, "HLE");
        f(r7.ebx & (1 << 11) != 0, "RTM");
        f(r7.ebx & (1 << 16) != 0, "AVX-512F");
        f(r7.ebx & (1 << 17) != 0, "AVX-512DQ");
        f(r7.ebx & (1 << 21) != 0, "AVX-512IFMA");
        f(r7.ebx & (1 << 28) != 0, "AVX-512CD");
        f(r7.ebx & (1 << 30) != 0, "AVX-512BW");
        f(r7.ebx & (1 << 31) != 0, "AVX-512VL");
        f(r7.ecx & (1 << 1) != 0, "AVX-512VBMI");
        f(r7.ecx & (1 << 6) != 0, "AVX-512VBMI2");
        f(r7.ecx & (1 << 8) != 0, "GFNI");
        f(r7.ecx & (1 << 9) != 0, "VAES");
        f(r7.ecx & (1 << 11) != 0, "AVX-512VNNI");
        f(r7.ecx & (1 << 12) != 0, "AVX-512BITALG");
        f(r7.ecx & (1 << 14) != 0, "AVX-512VPOPCNTDQ");
        f(r7.edx & (1 << 23) != 0, "AVX-512FP16");
        f(r7.edx & (1 << 24) != 0, "AMX-TILE");
        f(r7.edx & (1 << 25) != 0, "AMX-INT8");
        f(r7.edx & (1 << 22) != 0, "AMX-BF16");
        if r7.eax >= 1 {
            let r71 = leaf(7, 1);
            f(r71.eax & (1 << 4) != 0, "AVX-VNNI");
            f(r71.eax & (1 << 5) != 0, "AVX-512BF16");
        }
    }
    let ext_max = __cpuid(0x8000_0000).eax;
    if ext_max >= 0x8000_0001 {
        let re = leaf(0x8000_0001, 0);
        f(re.edx & (1 << 29) != 0, "x86-64");
        f(re.edx & (1 << 20) != 0, "NX");
        f(re.edx & (1 << 27) != 0, "RDTSCP");
        f(re.ecx & (1 << 5) != 0, "LZCNT");
        f(re.ecx & (1 << 6) != 0, "SSE4A");
        f(re.ecx & (1 << 2) != 0, "AMD-V");
    }
    let mut brand = String::new();
    if ext_max >= 0x8000_0004 {
        let mut bytes = Vec::with_capacity(48);
        for l in 0x8000_0002..=0x8000_0004 {
            let r = leaf(l, 0);
            for v in [r.eax, r.ebx, r.ecx, r.edx] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        brand = String::from_utf8_lossy(&bytes).trim_matches(char::from(0)).trim().to_owned();
    }
    let (base_mhz, max_mhz, bus_mhz) = if max_leaf >= 0x16 {
        let r = leaf(0x16, 0);
        (r.eax & 0xFFFF, r.ebx & 0xFFFF, r.ecx & 0xFFFF)
    } else {
        (0, 0, 0)
    };
    let address_bits = if ext_max >= 0x8000_0008 {
        let r = leaf(0x8000_0008, 0);
        (r.eax & 0xFF, (r.eax >> 8) & 0xFF)
    } else {
        (0, 0)
    };
    CpuId {
        vendor,
        brand,
        family,
        model,
        stepping,
        signature: r1.eax,
        features,
        hypervisor: ecx1 & (1 << 31) != 0,
        base_mhz,
        max_mhz,
        bus_mhz,
        address_bits,
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn cpuid() -> CpuId {
    CpuId::default()
}

// ---- topology / caches (Windows) ---------------------------------------------

fn topology() -> Topology {
    use windows_sys::Win32::System::SystemInformation::GetLogicalProcessorInformationEx;
    const RELATION_ALL: i32 = 0xffff;
    let mut len: u32 = 0;
    unsafe { GetLogicalProcessorInformationEx(RELATION_ALL, null_mut(), &mut len) };
    if len == 0 {
        return Topology::default();
    }
    let mut buf = vec![0u8; len as usize];
    if unsafe { GetLogicalProcessorInformationEx(RELATION_ALL, buf.as_mut_ptr() as *mut _, &mut len) } == 0 {
        return Topology::default();
    }
    let mut t = Topology::default();
    let mut classes: Vec<(u8, u32)> = Vec::new();
    // (level, kind) -> (size, assoc, line, count, shared)
    let mut caches: Vec<CacheLevel> = Vec::new();
    let mut logical_mask: u64 = 0;
    let mut p = 0usize;
    while p + 8 <= buf.len() {
        let relationship = u32::from_le_bytes(buf[p..p + 4].try_into().unwrap());
        let size = u32::from_le_bytes(buf[p + 4..p + 8].try_into().unwrap()) as usize;
        if size == 0 || p + size > buf.len() {
            break;
        }
        let rec = &buf[p..p + size];
        match relationship {
            // RelationProcessorCore: Flags (8), EfficiencyClass (9), GroupCount (30), GroupMask.Mask (32)
            0 => {
                t.physical_cores += 1;
                let flags = rec[8];
                let class = rec[9];
                if flags & 1 != 0 {
                    t.smt = true;
                }
                if rec.len() >= 40 {
                    let mask = u64::from_le_bytes(rec[32..40].try_into().unwrap());
                    logical_mask |= mask;
                    t.logical += mask.count_ones();
                }
                match classes.iter_mut().find(|(c, _)| *c == class) {
                    Some(e) => e.1 += 1,
                    None => classes.push((class, 1)),
                }
            }
            1 => t.numa_nodes += 1,
            // RelationCache: Level (8), Associativity (9), LineSize (10), CacheSize (12), Type (16), Mask (40)
            2 => {
                let level = rec[8];
                let assoc = rec[9];
                let line = u16::from_le_bytes([rec[10], rec[11]]);
                let size = u32::from_le_bytes(rec[12..16].try_into().unwrap()) as u64;
                let kind = match u32::from_le_bytes(rec[16..20].try_into().unwrap()) {
                    0 => "unified",
                    1 => "instruction",
                    2 => "data",
                    3 => "trace",
                    _ => "?",
                };
                let shared = if rec.len() >= 48 { u64::from_le_bytes(rec[40..48].try_into().unwrap()).count_ones() } else { 0 };
                match caches.iter_mut().find(|c| c.level == level && c.kind == kind && c.size == size) {
                    Some(c) => c.count += 1,
                    None => caches.push(CacheLevel { level, kind, size, count: 1, shared_by: shared, associativity: assoc, line }),
                }
            }
            3 => t.packages += 1,
            _ => {}
        }
        p += size;
    }
    if t.logical == 0 {
        t.logical = logical_mask.count_ones();
    }
    classes.sort_by(|a, b| b.0.cmp(&a.0));
    caches.sort_by(|a, b| a.level.cmp(&b.level).then(a.kind.cmp(b.kind)));
    t.classes = classes;
    t.caches = caches;
    t
}

// ---- PCI devices --------------------------------------------------------------

#[repr(C)]
pub(crate) struct DevPropKey {
    pub fmtid: GUID,
    pub pid: u32,
}

const PCI_PROPS: GUID = GUID { data1: 0x3ab22e31, data2: 0x8264, data3: 0x4b4e, data4: [0x9a, 0xf5, 0xa8, 0xd2, 0xd8, 0xe3, 0x3e, 0x62] };

fn devnode_u32(devinst: u32, pid: u32) -> Option<u32> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::CM_Get_DevNode_PropertyW;
    let key = DevPropKey { fmtid: PCI_PROPS, pid };
    let mut kind: u32 = 0;
    let mut value: u32 = 0;
    let mut size: u32 = 4;
    let rc = unsafe { CM_Get_DevNode_PropertyW(devinst, &key as *const DevPropKey as *const _, &mut kind, &mut value as *mut u32 as *mut u8, &mut size, 0) };
    (rc == 0 && size == 4).then_some(value)
}

fn device_id(devinst: u32) -> String {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::CM_Get_Device_IDW;
    let mut buf = [0u16; 512];
    let rc = unsafe { CM_Get_Device_IDW(devinst, buf.as_mut_ptr(), buf.len() as u32, 0) };
    if rc != 0 {
        return String::new();
    }
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

pub(crate) fn ids_from_instance(id: &str) -> (u16, u16) {
    let hex = |tag: &str| -> u16 {
        id.find(tag)
            .map(|i| &id[i + tag.len()..])
            .and_then(|s| u16::from_str_radix(&s[..s.len().min(4)], 16).ok())
            .unwrap_or(0)
    };
    (hex("VEN_"), hex("DEV_"))
}

fn pci_device_from(devinst: u32) -> PciDevice {
    let instance_id = device_id(devinst);
    let (vendor_id, device_id) = ids_from_instance(&instance_id);
    PciDevice {
        instance_id,
        vendor_id,
        device_id,
        cur_gen: devnode_u32(devinst, 9).unwrap_or(0),
        cur_lanes: devnode_u32(devinst, 10).unwrap_or(0),
        max_gen: devnode_u32(devinst, 11).unwrap_or(0),
        max_lanes: devnode_u32(devinst, 12).unwrap_or(0),
    }
}

pub fn pci_devices() -> Vec<PciDevice> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, DIGCF_ALLCLASSES, DIGCF_PRESENT, SP_DEVINFO_DATA,
    };
    let enumerator: Vec<u16> = "PCI".encode_utf16().chain(std::iter::once(0)).collect();
    let set = unsafe { SetupDiGetClassDevsW(null(), enumerator.as_ptr(), 0, DIGCF_PRESENT | DIGCF_ALLCLASSES) };
    if set == -1 || set == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut index = 0;
    loop {
        let mut data: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        if unsafe { SetupDiEnumDeviceInfo(set, index, &mut data) } == 0 {
            break;
        }
        index += 1;
        out.push(pci_device_from(data.DevInst));
    }
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    out
}

// ---- disks: physical drive number -> PCI parent + NVMe identify -----------------

const GUID_DEVINTERFACE_DISK: GUID = GUID { data1: 0x53f56307, data2: 0xb6bf, data3: 0x11d0, data4: [0x94, 0xf2, 0x00, 0xa0, 0xc9, 0x1e, 0xfb, 0x8b] };

fn disk_specs(pci: &[PciDevice]) -> Vec<DiskSpec> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Parent, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE,
        DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
    let set = unsafe { SetupDiGetClassDevsW(&GUID_DEVINTERFACE_DISK, null(), 0, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) };
    if set == -1 || set == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut index = 0;
    loop {
        let mut iface: SP_DEVICE_INTERFACE_DATA = unsafe { std::mem::zeroed() };
        iface.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
        if unsafe { SetupDiEnumDeviceInterfaces(set, null(), &GUID_DEVINTERFACE_DISK, index, &mut iface) } == 0 {
            break;
        }
        index += 1;
        let mut needed = 0u32;
        unsafe { SetupDiGetDeviceInterfaceDetailW(set, &iface, null_mut(), 0, &mut needed, null_mut()) };
        if needed == 0 {
            continue;
        }
        let mut detail = vec![0u8; needed as usize];
        let detail_ptr = detail.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
        unsafe { (*detail_ptr).cbSize = if cfg!(target_pointer_width = "64") { 8 } else { 6 } };
        let mut devinfo: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        devinfo.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        if unsafe { SetupDiGetDeviceInterfaceDetailW(set, &iface, detail_ptr, needed, &mut needed, &mut devinfo) } == 0 {
            continue;
        }
        let path_ptr = unsafe { (*detail_ptr).DevicePath.as_ptr() };
        let handle = unsafe { CreateFileW(path_ptr, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, 0) };
        if handle == INVALID_HANDLE_VALUE || handle == 0 {
            continue;
        }
        let mut number = [0u32; 3];
        let mut returned = 0u32;
        let ok = unsafe { DeviceIoControl(handle, IOCTL_STORAGE_GET_DEVICE_NUMBER, null(), 0, number.as_mut_ptr() as *mut c_void, 12, &mut returned, null_mut()) } != 0;
        let nvme = nvme_identify(handle);
        unsafe { CloseHandle(handle) };
        if !ok {
            continue;
        }
        // walk up to the first PCI ancestor (the NVMe controller for NVMe drives)
        let mut parent_pci = None;
        let mut node = devinfo.DevInst;
        for _ in 0..4 {
            let mut parent = 0u32;
            if unsafe { CM_Get_Parent(&mut parent, node, 0) } != 0 {
                break;
            }
            let id = device_id(parent);
            if id.starts_with("PCI\\") {
                parent_pci = pci.iter().find(|p| p.instance_id == id).cloned().or_else(|| Some(pci_device_from(parent)));
                break;
            }
            node = parent;
        }
        out.push(DiskSpec { index: number[1], pci: parent_pci, nvme });
    }
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    out
}

/// NVMe Identify Controller (CNS 1) and Identify Namespace (CNS 0) through the
/// storage protocol-specific property; works without administrator rights.
fn nvme_identify(handle: isize) -> Option<NvmeIdentify> {
    let ctrl = nvme_identify_raw(handle, 1, 0)?;
    if ctrl.len() < 4096 {
        return None;
    }
    let mdts = ctrl[77] as u32;
    let ver = u32::from_le_bytes(ctrl[80..84].try_into().unwrap());
    let npss = ctrl[263] as usize;
    let mut power_states = Vec::new();
    for i in 0..=npss.min(31) {
        let o = 2048 + 32 * i;
        let mp = u16::from_le_bytes([ctrl[o], ctrl[o + 1]]) as f32;
        let scale = if ctrl[o + 3] & 1 != 0 { 0.0001 } else { 0.01 }; // MXPS: 0.0001 W units when set
        let enlat = u32::from_le_bytes(ctrl[o + 4..o + 8].try_into().unwrap());
        let exlat = u32::from_le_bytes(ctrl[o + 8..o + 12].try_into().unwrap());
        power_states.push((mp * scale, enlat, exlat));
    }
    let wctemp = u16::from_le_bytes([ctrl[266], ctrl[267]]);
    let cctemp = u16::from_le_bytes([ctrl[268], ctrl[269]]);
    let mut id = NvmeIdentify {
        version: format!("{}.{}", ver >> 16, (ver >> 8) & 0xFF),
        capacity_bytes: u128::from_le_bytes(ctrl[280..296].try_into().unwrap()),
        namespaces: u32::from_le_bytes(ctrl[516..520].try_into().unwrap()),
        // MDTS is in units of the minimum page size (4 KiB on every current controller)
        max_transfer_kib: if mdts == 0 { 0 } else { 4 << mdts },
        volatile_write_cache: ctrl[525] & 1 != 0,
        power_states,
        warning_temp_c: (wctemp > 0).then(|| wctemp as f32 - 273.15),
        critical_temp_c: (cctemp > 0).then(|| cctemp as f32 - 273.15),
        lba_bytes: 0,
        namespace_bytes: 0,
    };
    if let Some(ns) = nvme_identify_raw(handle, 0, 1) {
        if ns.len() >= 4096 {
            let nsze = u64::from_le_bytes(ns[0..8].try_into().unwrap());
            let flbas = (ns[26] & 0xF) as usize;
            let lbaf = 128 + 4 * flbas;
            let lbads = ns[lbaf + 2] as u32;
            if (9..=16).contains(&lbads) {
                id.lba_bytes = 1 << lbads;
                id.namespace_bytes = nsze as u128 * id.lba_bytes as u128;
            }
        }
    }
    Some(id)
}

fn nvme_identify_raw(handle: isize, cns: u32, nsid: u32) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    let mut buffer = vec![0u8; 8 + 40 + 4096];
    buffer[0..4].copy_from_slice(&49u32.to_le_bytes()); // StorageAdapterProtocolSpecificProperty
    buffer[4..8].copy_from_slice(&0u32.to_le_bytes()); // PropertyStandardQuery
    let p = 8;
    buffer[p..p + 4].copy_from_slice(&3u32.to_le_bytes()); // ProtocolTypeNvme
    buffer[p + 4..p + 8].copy_from_slice(&1u32.to_le_bytes()); // NVMeDataTypeIdentify
    buffer[p + 8..p + 12].copy_from_slice(&cns.to_le_bytes()); // CNS
    buffer[p + 12..p + 16].copy_from_slice(&nsid.to_le_bytes()); // namespace id
    buffer[p + 16..p + 20].copy_from_slice(&40u32.to_le_bytes()); // ProtocolDataOffset
    buffer[p + 20..p + 24].copy_from_slice(&4096u32.to_le_bytes()); // ProtocolDataLength
    let input = buffer.clone();
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            input.as_ptr() as *const c_void,
            input.len() as u32,
            buffer.as_mut_ptr() as *mut c_void,
            buffer.len() as u32,
            &mut returned,
            null_mut(),
        )
    } != 0;
    if !ok {
        return None;
    }
    let data_offset = 8 + u32::from_le_bytes(buffer[8 + 16..8 + 20].try_into().unwrap()) as usize;
    if data_offset + 4096 > buffer.len() || (returned as usize) < data_offset + 512 {
        return None;
    }
    Some(buffer[data_offset..data_offset + 4096].to_vec())
}
