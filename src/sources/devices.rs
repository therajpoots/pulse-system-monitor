//! What the system knows about the hardware: processor topology with every cache level, PCI devices
//! with their link (device properties), the drives, and what NVMe controllers tell about themselves.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::core::GUID;

use crate::specs::{AtaIdentify, CacheLevel, DiskSpec, NvmeIdentify, PciDevice, Topology};

// ---- topology / caches --------------------------------------------------------

pub fn topology() -> Topology {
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
pub struct DevPropKey {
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

pub fn ids_from_instance(id: &str) -> (u16, u16) {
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

pub fn disk_specs(pci: &[PciDevice]) -> Vec<DiskSpec> {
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
        let ata = if nvme.is_none() { ata_identify(handle) } else { None };
        let turns = seeks(handle);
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
        out.push(DiskSpec { index: number[1], pci: parent_pci, nvme, ata, turns, size: None });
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
        vendor_id: u16::from_le_bytes([ctrl[0], ctrl[1]]),
        // told in pieces of 4 KiB
        wants_mib: u32::from_le_bytes(ctrl[272..276].try_into().unwrap()) / 256,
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
    const OF_THE_ADAPTER: u32 = 49;
    const NVME: u32 = 3;
    const IDENTIFY: u32 = 1;
    told_by_protocol(handle, OF_THE_ADAPTER, [NVME, IDENTIFY, cns, nsid], 4096)
}

/// The words with which a drive for SATA describes itself, passed on by Windows without administrator
/// rights.
fn ata_identify(handle: isize) -> Option<AtaIdentify> {
    const ATA: u32 = 2;
    const IDENTIFY: u32 = 1;
    // of the device; some drivers only know the question to the adapter
    [50, 49].into_iter().find_map(|property| AtaIdentify::parse(&told_by_protocol(handle, property, [ATA, IDENTIFY, 0, 0], 512)?))
}

/// Asks a drive in its own language: which protocol, what kind of data, and two values that depend on it.
fn told_by_protocol(handle: isize, property: u32, question: [u32; 4], size: usize) -> Option<Vec<u8>> {
    const HEAD: usize = 8;
    const DESCRIPTION: usize = 40;
    let mut buffer = vec![0u8; HEAD + DESCRIPTION + size];
    // the property, a plain question for it, the four words, and where the answer begins and how long it is
    let words = [property, 0, question[0], question[1], question[2], question[3], DESCRIPTION as u32, size as u32];
    for (place, word) in buffer.chunks_exact_mut(4).zip(words) {
        place.copy_from_slice(&word.to_le_bytes());
    }
    let returned = query(handle, &buffer.clone(), &mut buffer)?;
    let from = HEAD + u32::from_le_bytes(buffer[HEAD + 16..HEAD + 20].try_into().unwrap()) as usize;
    (from + size <= buffer.len() && returned >= from + 512).then(|| buffer[from..from + size].to_vec())
}

/// Whether the drive has to move something to get from one place to another, as only a hard disk does.
fn seeks(handle: isize) -> Option<bool> {
    const SEEK_PENALTY: u32 = 7;
    let mut question = [0u8; 12];
    question[..4].copy_from_slice(&SEEK_PENALTY.to_le_bytes());
    let mut answer = [0u8; 12];
    query(handle, &question, &mut answer).filter(|length| *length > 8).map(|_| answer[8] != 0)
}

/// Returns how long the answer is.
fn query(handle: isize, question: &[u8], answer: &mut [u8]) -> Option<usize> {
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    let mut returned = 0u32;
    // SAFETY: both buffers are as long as stated.
    let done = unsafe { DeviceIoControl(handle, IOCTL_STORAGE_QUERY_PROPERTY, question.as_ptr().cast(), question.len() as u32, answer.as_mut_ptr().cast(), answer.len() as u32, &mut returned, null_mut()) };
    (done != 0).then_some(returned as usize)
}
