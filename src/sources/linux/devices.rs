//! What the kernel knows about the hardware: processor topology with every cache level, PCI devices
//! with their link, and which of them each drive hangs off. All of it lies open in `/sys`.

use std::collections::BTreeSet;
use std::path::Path;

use crate::specs::{AtaIdentify, CacheLevel, DiskSpec, PciDevice, Topology};

use super::{names, number, read, win};

/// How many processors a list like "0-3,8" names.
fn count_of(list: &str) -> u32 {
    list.split(',')
        .filter_map(|part| match part.trim().split_once('-') {
            Some((from, to)) => Some(to.parse::<u32>().ok()?.checked_sub(from.parse().ok()?)? + 1),
            None => part.trim().parse::<u32>().ok().map(|_| 1),
        })
        .sum()
}

/// "48K", "8192K" or "16M" in bytes.
fn size_of(text: &str) -> u64 {
    let digits = text.trim_end_matches(|c: char| !c.is_ascii_digit());
    let unit = match text.chars().last() {
        Some('K') => 1 << 10,
        Some('M') => 1 << 20,
        Some('G') => 1 << 30,
        _ => 1,
    };
    digits.parse::<u64>().unwrap_or(0) * unit
}

pub fn topology() -> Topology {
    const CPUS: &str = "/sys/devices/system/cpu";
    let mut topology = Topology::default();
    let (mut packages, mut cores, mut caches) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    // the parts of a hybrid processor have lists of their own
    let fast = read("/sys/devices/cpu_core/cpus").map(|list| count_of(&list));
    let small = read("/sys/devices/cpu_atom/cpus").map(|list| count_of(&list));
    for cpu in names(CPUS).iter().filter(|name| name.strip_prefix("cpu").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))) {
        let folder = format!("{CPUS}/{cpu}");
        let Some(core) = read(format!("{folder}/topology/core_id")) else { continue };
        let package = read(format!("{folder}/topology/physical_package_id")).unwrap_or_default();
        topology.logical += 1;
        cores.insert((package.clone(), core));
        packages.insert(package);
        for index in names(format!("{folder}/cache")).iter().filter(|name| name.starts_with("index")) {
            let text = |file: &str| read(format!("{folder}/cache/{index}/{file}")).unwrap_or_default();
            let kind = match text("type").as_str() {
                "Data" => "data",
                "Instruction" => "instruction",
                _ => "unified",
            };
            let cache = CacheLevel {
                level: text("level").parse().unwrap_or(0),
                kind,
                size: size_of(&text("size")),
                count: 1,
                shared_by: count_of(&text("shared_cpu_list")),
                associativity: text("ways_of_associativity").parse().unwrap_or(0),
                line: text("coherency_line_size").parse().unwrap_or(0),
            };
            // every processor that shares a cache lists it again
            if cache.size == 0 || !caches.insert((cache.level, kind, text("shared_cpu_list"))) {
                continue;
            }
            match topology.caches.iter_mut().find(|c| c.level == cache.level && c.kind == cache.kind && c.size == cache.size) {
                Some(known) => known.count += 1,
                None => topology.caches.push(cache),
            }
        }
    }
    topology.packages = packages.len() as u32;
    topology.physical_cores = cores.len() as u32;
    topology.smt = topology.logical > topology.physical_cores;
    topology.numa_nodes = names("/sys/devices/system/node").iter().filter(|name| name.strip_prefix("node").is_some_and(|n| n.parse::<u32>().is_ok())).count().max(1) as u32;
    topology.classes = match (fast, small) {
        // only the fast ones have two threads
        (Some(fast), Some(small)) if small > 0 => vec![(1, topology.physical_cores.saturating_sub(small).min(fast)), (0, small)],
        _ => vec![(0, topology.physical_cores)],
    };
    topology.caches.sort_by(|a, b| a.level.cmp(&b.level).then(a.kind.cmp(b.kind)));
    topology
}

/// Generation of a link from its speed: "8.0 GT/s PCIe".
fn generation(speed: &str) -> u32 {
    match speed.split_whitespace().next().and_then(|gt| gt.parse::<f32>().ok()).unwrap_or(0.0) {
        gt if gt >= 64.0 => 6,
        gt if gt >= 32.0 => 5,
        gt if gt >= 16.0 => 4,
        gt if gt >= 8.0 => 3,
        gt if gt >= 5.0 => 2,
        gt if gt >= 2.5 => 1,
        _ => 0,
    }
}

const PCI: &str = "/sys/bus/pci/devices";

fn pci_device(address: &str) -> PciDevice {
    let text = |file: &str| read(format!("{PCI}/{address}/{file}")).unwrap_or_default();
    let id = |file: &str| u16::from_str_radix(text(file).trim_start_matches("0x"), 16).unwrap_or(0);
    let lanes = |file: &str| text(file).parse::<u32>().ok().filter(|lanes| (1..=32).contains(lanes)).unwrap_or(0);
    PciDevice {
        instance_id: address.to_owned(),
        vendor_id: id("vendor"),
        device_id: id("device"),
        cur_gen: generation(&text("current_link_speed")),
        cur_lanes: lanes("current_link_width"),
        max_gen: generation(&text("max_link_speed")),
        max_lanes: lanes("max_link_width"),
    }
}

pub fn pci_devices() -> Vec<PciDevice> {
    names(PCI).iter().map(|address| pci_device(address)).collect()
}

/// The PCI device closest to a drive in its real path; for NVMe that is the controller.
fn parent_of(drive: &str) -> Option<String> {
    let real = std::fs::canonicalize(format!("/sys/block/{drive}")).ok()?;
    let parts: Vec<String> = real.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
    parts.into_iter().rev().find(|part| part.contains(':') && Path::new(PCI).join(part).exists())
}

/// What a controller tells about itself is for root only, so that part stays empty.
pub fn disk_specs(pci: &[PciDevice]) -> Vec<DiskSpec> {
    let find = |address: String| pci.iter().find(|device| device.instance_id == address).cloned();
    let spec = |(index, drive): (usize, &String)| {
        let turns = turns(drive);
        let sata = sata_link(drive).map(|speed| AtaIdentify { rpm: if turns { 0 } else { 1 }, speed_now: speed, ..AtaIdentify::default() });
        let size = number(format!("/sys/block/{drive}/size")).map(|sectors| sectors as u64 * 512);
        DiskSpec { index: index as u32, pci: parent_of(drive).and_then(find), ata: sata, turns: Some(turns), size, ..DiskSpec::default() }
    };
    win::drives().iter().enumerate().map(spec).collect()
}

/// The generation of the link of a drive for SATA: its real path names the plug, ".../ata3/host2/...".
fn sata_link(drive: &str) -> Option<u32> {
    let real = std::fs::canonicalize(format!("/sys/block/{drive}")).ok()?.display().to_string();
    let plug: u32 = real.split('/').find_map(|part| part.strip_prefix("ata")?.parse().ok())?;
    Some(sata_generation(&read(format!("/sys/class/ata_link/link{plug}/sata_spd"))?))
}

fn sata_generation(speed: &str) -> u32 {
    match speed.split_whitespace().next() {
        Some("1.5") => 1,
        Some("3.0") => 2,
        Some("6.0") => 3,
        _ => 0,
    }
}

/// Whether a drive turns.
pub fn turns(drive: &str) -> bool {
    number(format!("/sys/block/{drive}/queue/rotational")) == Some(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_sizes_are_read() {
        assert_eq!((count_of("0-3,8"), count_of("5"), count_of("")), (5, 1, 0));
        assert_eq!((size_of("48K"), size_of("8192K"), size_of("16M"), size_of("")), (49_152, 8 << 20, 16 << 20, 0));
        assert_eq!((sata_generation("6.0 Gbps"), sata_generation("<unknown>")), (3, 0));
        assert_eq!((generation("8.0 GT/s PCIe"), generation("16.0 GT/s PCIe"), generation("Unknown"), generation("")), (3, 4, 0, 0));
    }

    #[test]
    fn this_processor_has_cores() {
        let topology = topology();
        assert_eq!(topology.logical as usize, std::thread::available_parallelism().map_or(1, |n| n.get()));
        assert!(topology.physical_cores >= 1 && topology.physical_cores <= topology.logical && topology.packages >= 1, "{topology:?}");
    }
}
