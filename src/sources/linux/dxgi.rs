//! The graphics cards the kernel knows (`/sys/class/drm`), and which programs keep them busy: the
//! drivers of AMD and Intel write that into `/proc/<pid>/fdinfo`. NVIDIA cards tell their details
//! through NVML, as on Windows.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{names, number, read};
use crate::snapshot::GpuSample;

pub fn vendor_name(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10DE => "NVIDIA",
        0x1002 | 0x1022 => "AMD",
        0x8086 => "Intel",
        0x1AF4 | 0x1B36 | 0x1234 => "Virtual",
        0x15AD => "VMware",
        0x1414 => "Microsoft",
        0x5143 => "Qualcomm",
        _ => "Unknown vendor",
    }
}

#[derive(Clone, Debug, Default)]
pub struct Card {
    /// `/sys/class/drm/card0/device`
    pub folder: String,
    /// Place on the bus, "0000:01:00.0".
    pub address: String,
    pub vendor: u32,
    pub device: u32,
    /// The place once more, written like the numbers Windows gives its adapters.
    pub luid: String,
}

fn hex(path: String) -> u32 {
    read(path).and_then(|text| u32::from_str_radix(text.trim_start_matches("0x"), 16).ok()).unwrap_or(0)
}

/// The cards of this PC; they do not change while Pulse runs.
pub fn cards() -> &'static [Card] {
    static CARDS: OnceLock<Vec<Card>> = OnceLock::new();
    CARDS.get_or_init(|| {
        let mut out: Vec<Card> = Vec::new();
        for name in names("/sys/class/drm").iter().filter(|name| name.starts_with("card") && !name.contains('-')) {
            let folder = format!("/sys/class/drm/{name}/device");
            let address = std::fs::canonicalize(&folder).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
            let vendor = hex(format!("{folder}/vendor"));
            if vendor == 0 || out.iter().any(|card| card.address == address) {
                continue;
            }
            let place = address.replace(['.', ':'], " ");
            let parts: Vec<u32> = place.split(' ').filter_map(|part| u32::from_str_radix(part, 16).ok()).collect();
            let low = match parts[..] {
                [domain, bus, slot, function] => domain << 16 | bus << 8 | slot << 3 | function,
                _ => 1 + out.len() as u32,
            };
            out.push(Card { vendor, device: hex(format!("{folder}/device")), luid: format!("0x00000000_0x{low:08x}"), folder, address });
        }
        out
    })
}

/// The name in the public list of PCI devices, which most systems have on board.
fn listed_name(vendor: u32, device: u32) -> Option<String> {
    let text = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"].iter().find_map(|file| std::fs::read(file).ok())?;
    let text = String::from_utf8_lossy(&text);
    let mut inside = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('\t') {
            if inside && !rest.starts_with('\t') && rest.starts_with(&format!("{device:04x}")) {
                let name = rest[4..].trim();
                let name = name.split_once('[').and_then(|(_, rest)| rest.split_once(']')).map_or(name, |(inner, _)| inner);
                return Some(format!("{} {name}", vendor_name(vendor)));
            }
        } else if !line.starts_with('#') {
            if inside {
                return None;
            }
            inside = line.starts_with(&format!("{vendor:04x}"));
        }
    }
    None
}

pub struct DxgiAdapter {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub luid: String,
    pub dedicated_video: u64,
    pub shared_system: u64,
    pub software: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryInfo {
    pub local_budget: u64,
    pub nonlocal_budget: u64,
}

pub struct Dxgi {
    pub adapters: Vec<DxgiAdapter>,
}

impl Dxgi {
    pub fn new() -> Option<Self> {
        let adapters: Vec<DxgiAdapter> = cards()
            .iter()
            .map(|card| DxgiAdapter {
                name: listed_name(card.vendor, card.device).unwrap_or_else(|| format!("{} graphics (0x{:04x})", vendor_name(card.vendor), card.device)),
                vendor_id: card.vendor,
                device_id: card.device,
                luid: card.luid.clone(),
                dedicated_video: number(format!("{}/mem_info_vram_total", card.folder)).unwrap_or(0.0) as u64,
                shared_system: number(format!("{}/mem_info_gtt_total", card.folder)).unwrap_or(0.0) as u64,
                software: false,
            })
            .collect();
        Some(Dxgi { adapters })
    }

    pub fn memory(&self, _index: usize) -> Option<MemoryInfo> {
        None
    }
}

fn card_of(luid: &str) -> Option<&'static Card> {
    cards().iter().find(|card| card.luid == luid)
}

/// The load the driver itself counts, also for the programs of others.
fn busy(card: &Card) -> Option<f32> {
    number(format!("{}/gpu_busy_percent", card.folder)).map(|v| v as f32)
}

fn celsius(card: &Card) -> Option<f32> {
    let folder = format!("{}/hwmon", card.folder);
    names(&folder).iter().find_map(|chip| number(format!("{folder}/{chip}/temp1_input"))).map(|millis| (millis / 1000.0) as f32)
}

/// Fills in what the counters of the programs do not tell: the driver of NVIDIA knows its load and
/// memory only itself, that of AMD counts the whole card, and the heat hangs at the card.
pub fn complete(gpu: &mut GpuSample) {
    if let Some(deep) = &gpu.nvml {
        gpu.load = gpu.load.filter(|load| *load > 0.0).or(deep.gpu_util.map(|pct| pct as f32)).or(gpu.load);
        gpu.dedicated_used = gpu.dedicated_used.or(deep.mem_used);
        if gpu.dedicated_total == 0 {
            gpu.dedicated_total = deep.mem_total;
        }
        return;
    }
    let Some(card) = card_of(&gpu.luid) else { return };
    if let Some(pct) = busy(card) {
        gpu.load = Some(gpu.load.unwrap_or(0.0).max(pct));
    }
    gpu.zone_temp_c = celsius(card);
}

/// One program at one card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Client {
    pub pid: u32,
    pub id: String,
    pub card: String,
    /// Name of the engine as Windows would call it, and how long it has worked, in ns.
    pub engines: Vec<(String, u64)>,
    pub memory: u64,
}

fn engine_name(kernel: &str) -> &'static str {
    match kernel {
        "gfx" | "render" | "rcs" => "3D",
        "compute" | "ccs" => "Compute",
        "copy" | "dma" | "bcs" => "Copy",
        "dec" | "video" | "vcs" | "jpeg" => "VideoDecode",
        "enc" | "enc_1" => "VideoEncode",
        "video-enhance" | "vecs" => "VideoProcessing",
        _ => "Other",
    }
}

fn client(pid: u32, text: &str) -> Option<Client> {
    let mut out = Client { pid, ..Client::default() };
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        let amount = value.split_whitespace().next().and_then(|v| v.parse::<u64>().ok());
        match key {
            "drm-client-id" => out.id = value.to_owned(),
            "drm-pdev" => out.card = value.to_owned(),
            _ if key.starts_with("drm-engine-capacity") => {}
            _ if key.starts_with("drm-engine-") => {
                let name = engine_name(&key["drm-engine-".len()..]);
                match out.engines.iter_mut().find(|(known, _)| known == name) {
                    Some((_, busy)) => *busy += amount.unwrap_or(0),
                    None => out.engines.push((name.to_owned(), amount.unwrap_or(0))),
                }
            }
            "drm-memory-vram" | "drm-resident-vram0" | "drm-resident-local0" => out.memory += amount.unwrap_or(0) * if value.ends_with("KiB") { 1 << 10 } else if value.ends_with("MiB") { 1 << 20 } else { 1 },
            _ => {}
        }
    }
    (!out.id.is_empty() && !out.card.is_empty()).then_some(out)
}

/// Every program of this user that has a graphics card open.
pub fn clients() -> Vec<Client> {
    // most programs never draw: they are looked at again only now and then
    static IDLE: Mutex<Option<HashMap<u32, Instant>>> = Mutex::new(None);
    let mut guard = IDLE.lock().unwrap_or_else(|e| e.into_inner());
    let idle = guard.get_or_insert_with(HashMap::new);
    let mut out = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let pids: Vec<u32> = names("/proc").iter().filter_map(|name| name.parse().ok()).collect();
    for pid in &pids {
        if idle.get(pid).is_some_and(|at| at.elapsed() < Duration::from_secs(20)) {
            continue;
        }
        let mut draws = false;
        let Ok(files) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            idle.insert(*pid, Instant::now());
            continue;
        };
        for file in files.flatten() {
            if !std::fs::read_link(file.path()).is_ok_and(|target| target.starts_with("/dev/dri")) {
                continue;
            }
            draws = true;
            let info = std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{}", file.file_name().to_string_lossy())).unwrap_or_default();
            if let Some(client) = client(*pid, &info).filter(|c| seen.insert((c.card.clone(), c.id.clone()))) {
                out.push(client);
            }
        }
        if draws {
            idle.remove(pid);
        } else {
            idle.insert(*pid, Instant::now());
        }
    }
    idle.retain(|pid, _| pids.contains(pid));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_drivers_write_is_understood() {
        let intel = "pos:\t0\ndrm-driver:\ti915\ndrm-pdev:\t0000:00:02.0\ndrm-client-id:\t7\ndrm-engine-render:\t9288864723 ns\ndrm-engine-copy:\t2035071108 ns\ndrm-engine-video:\t0 ns\ndrm-engine-capacity-video:\t2\n";
        let client = client(42, intel).unwrap();
        assert_eq!((client.pid, client.id.as_str(), client.card.as_str()), (42, "7", "0000:00:02.0"));
        assert_eq!(client.engines[0], ("3D".to_owned(), 9_288_864_723));
        assert_eq!(client.engines.len(), 3);
        let amd = "drm-pdev:\t0000:0b:00.0\ndrm-client-id:\t12\ndrm-memory-vram:\t2048 KiB\ndrm-engine-gfx:\t5 ns\n";
        assert_eq!(super::client(1, amd).unwrap().memory, 2048 << 10);
        assert_eq!(super::client(1, "pos: 0\nflags: 02\n"), None);
    }

    #[test]
    fn looks_at_this_pc() {
        println!("{:#?}\n{:#?}", cards(), clients());
    }
}
