//! CPU-Z-style static hardware detail, read once at start:
//! CPUID (vendor, family / model / stepping, instruction sets, reported clocks),
//! the processor topology with every cache level, PCI devices with their PCIe link
//! generation / lanes, the NVMe controller of every drive and the PCI device each
//! drive hangs off (`sources::devices`).

use crate::sources::devices::{disk_specs, pci_devices, topology};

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
    /// Who made the controller, by its PCI number.
    pub vendor_id: u16,
    /// How much memory of the PC it would like to borrow, in MiB; drives with their own ask for none.
    pub wants_mib: u32,
    /// Per power state: max power W, entry latency µs, exit latency µs.
    pub power_states: Vec<(f32, u32, u32)>,
    pub warning_temp_c: Option<f32>,
    pub critical_temp_c: Option<f32>,
    pub lba_bytes: u32,
    pub namespace_bytes: u128,
}

/// What a drive for SATA tells about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AtaIdentify {
    /// Turns in a minute; 1 for an SSD, 0 when it does not say.
    pub rpm: u16,
    /// Generation of the link as it is now, and the most the drive can do; 0 when it does not say.
    pub speed_now: u32,
    pub speed_most: u32,
    /// 0 when it does not say.
    pub capacity_bytes: u64,
}

impl AtaIdentify {
    /// Reads the 256 words that every such drive answers with.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn parse(bytes: &[u8]) -> Option<AtaIdentify> {
        let word = |n: usize| bytes.get(n * 2..n * 2 + 2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        // an empty answer, or one of a drive that knows nothing of this
        if bytes.len() < 512 || bytes.iter().all(|byte| *byte == 0) {
            return None;
        }
        let told = |value: u16| if value == 0xffff { 0 } else { value };
        let can = told(word(76)?);
        let speed_most = (1..=3).rev().find(|generation| can & (1 << generation) != 0).unwrap_or(0);
        let speed_now = u32::from(told(word(77)?) >> 1 & 7);
        let sectors = (100..104).rev().try_fold(0u64, |all, n| word(n).map(|part| all << 16 | u64::from(part)))?;
        // sectors of another size than 512 bytes are told in words of two bytes
        let large = word(106)?;
        let sector = if large >> 14 == 1 && large & 1 << 12 != 0 { 2 * (u64::from(word(118)?) << 16 | u64::from(word(117)?)) } else { 512 };
        let capacity_bytes = sectors.checked_mul(sector).filter(|bytes| (1 << 30..1 << 50).contains(bytes)).unwrap_or(0);
        Some(AtaIdentify { rpm: told(word(217)?), speed_now: if speed_now <= 3 { speed_now } else { 0 }, speed_most, capacity_bytes })
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiskSpec {
    pub index: u32,
    pub pci: Option<PciDevice>,
    pub nvme: Option<NvmeIdentify>,
    pub ata: Option<AtaIdentify>,
    /// Whether something in it turns; None when nobody says.
    pub turns: Option<bool>,
    /// What the system says it holds, where the drive itself is not asked.
    pub size: Option<u64>,
}

impl DiskSpec {
    /// How much the drive holds, as it says itself.
    pub fn bytes(&self) -> Option<u64> {
        let nvme = self.nvme.as_ref().map(|nvme| nvme.capacity_bytes.min(u128::from(u64::MAX)) as u64);
        let own = nvme.or(self.ata.as_ref().map(|ata| ata.capacity_bytes)).filter(|bytes| *bytes > 0);
        own.or(self.size)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sata_drive_describes_itself() {
        let mut words = [0u8; 512];
        let mut set = |n: usize, value: u16| words[n * 2..n * 2 + 2].copy_from_slice(&value.to_le_bytes());
        set(76, 0b1110);
        set(77, 0b0100);
        set(217, 5400);
        // 1,953,525,168 sectors: 1 TB
        set(100, 0x6db0);
        set(101, 0x7470);
        assert_eq!(AtaIdentify::parse(&words), Some(AtaIdentify { rpm: 5400, speed_now: 2, speed_most: 3, capacity_bytes: 1_000_204_886_016 }));
        assert_eq!(AtaIdentify::parse(&[0; 512]), None);
        assert_eq!(AtaIdentify::parse(&[1; 100]), None);
    }
}
