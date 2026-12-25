//! The counters of the sampler under the names Windows gives them, filled from `/proc` and `/sys`.
//! Rates are differences between two collections.

use std::collections::HashMap;
use std::time::Instant;

use super::win::{self, drives, mounts};
use super::{dxgi, names, number, read};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CounterId(usize);

#[derive(Clone, Debug)]
enum Value {
    One(f64),
    Many(Vec<(String, f64)>),
}

/// The groups of files that are read together.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Processor,
    Memory,
    System,
    Tcp,
    Disk,
    Graphics,
    Heat,
    Volumes,
}

fn group_of(path: &str) -> Option<Group> {
    let object = path.trim_start_matches('\\').split(['(', '\\']).next()?;
    Some(match object {
        "Processor Information" => Group::Processor,
        "Memory" | "Paging File" => Group::Memory,
        "System" => Group::System,
        "TCPv4" => Group::Tcp,
        "PhysicalDisk" => Group::Disk,
        "GPU Adapter Memory" | "GPU Engine" | "GPU Process Memory" => Group::Graphics,
        "Thermal Zone Information" => Group::Heat,
        "LogicalDisk" => Group::Volumes,
        _ => return None,
    })
}

#[derive(Default)]
pub struct PdhQuery {
    paths: Vec<String>,
    groups: Vec<Group>,
    values: HashMap<String, Value>,
    /// Running totals of the last collection, by a name of their own.
    before: HashMap<String, f64>,
    after: HashMap<String, f64>,
    at: Option<Instant>,
    seconds: f64,
}

impl PdhQuery {
    pub fn new() -> Option<Self> {
        Some(Self::default())
    }

    pub fn add(&mut self, path: &str) -> Option<CounterId> {
        let group = group_of(path)?;
        if !self.groups.contains(&group) {
            self.groups.push(group);
        }
        self.paths.push(path.to_owned());
        Some(CounterId(self.paths.len() - 1))
    }

    pub fn value(&self, id: CounterId) -> Option<f64> {
        match self.values.get(self.paths.get(id.0)?)? {
            Value::One(v) => Some(*v),
            Value::Many(_) => None,
        }
    }

    pub fn array(&self, id: CounterId) -> Vec<(String, f64)> {
        match self.paths.get(id.0).and_then(|path| self.values.get(path)) {
            Some(Value::Many(list)) => list.clone(),
            _ => Vec::new(),
        }
    }

    pub fn collect(&mut self) {
        let now = Instant::now();
        self.seconds = self.at.replace(now).map_or(0.0, |at| now.duration_since(at).as_secs_f64());
        self.values.clear();
        for group in self.groups.clone() {
            match group {
                Group::Processor => self.processor(),
                Group::Memory => self.memory(),
                Group::System => self.system(),
                Group::Tcp => self.tcp(),
                Group::Disk => self.disks(),
                Group::Graphics => self.graphics(),
                Group::Heat => self.heat(),
                Group::Volumes => self.volumes(),
            }
        }
        self.before = std::mem::take(&mut self.after);
    }

    fn one(&mut self, path: &str, value: f64) {
        self.values.insert(path.to_owned(), Value::One(value));
    }

    fn many(&mut self, path: &str, list: Vec<(String, f64)>) {
        self.values.insert(path.to_owned(), Value::Many(list));
    }

    /// How much a total has grown since the last collection; None the first time.
    fn growth(&mut self, name: &str, total: f64) -> Option<f64> {
        self.after.insert(name.to_owned(), total);
        self.before.get(name).map(|old| (total - old).max(0.0))
    }

    fn rate(&mut self, path: &str, name: &str, total: f64) {
        if let Some(growth) = self.growth(name, total).filter(|_| self.seconds > 0.05) {
            self.one(path, growth / self.seconds);
        }
    }

    // ---- the groups -----------------------------------------------------------------------------

    fn processor(&mut self) {
        let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        let base = base_mhz();
        let (mut loads, mut speeds) = (Vec::new(), Vec::new());
        for line in stat.lines() {
            let mut words = line.split_whitespace();
            let Some(name) = words.next() else { continue };
            if let Some(core) = name.strip_prefix("cpu") {
                let t: Vec<f64> = words.filter_map(|w| w.parse().ok()).collect();
                if t.len() < 7 {
                    continue;
                }
                // user, nice, system, idle, waiting for a drive, interrupts, their later part, stolen
                let whole: f64 = t.iter().take(8).sum();
                let parts = [("busy", whole - t[3] - t[4]), ("user", t[0] + t[1]), ("kernel", t[2] + t[5] + t[6]), ("irq", t[5]), ("soft", t[6])];
                let Some(passed) = self.growth(&format!("{name} whole"), whole) else {
                    for (part, total) in parts {
                        self.growth(&format!("{name} {part}"), total);
                    }
                    continue;
                };
                let share = |grown: Option<f64>| grown.map(|g| if passed > 0.0 { (g / passed * 100.0).min(100.0) } else { 0.0 });
                if core.is_empty() {
                    let shown = ["% Processor Time", "% User Time", "% Privileged Time", "% Interrupt Time", "% DPC Time"];
                    for ((part, total), label) in parts.into_iter().zip(shown) {
                        if let Some(v) = share(self.growth(&format!("{name} {part}"), total)) {
                            self.one(&format!(r"\Processor Information(_Total)\{label}"), v);
                        }
                    }
                } else if let Some(v) = share(self.growth(&format!("{name} busy"), parts[0].1)) {
                    loads.push((format!("0,{core}"), v));
                    if let Some(khz) = number(format!("/sys/devices/system/cpu/cpu{core}/cpufreq/scaling_cur_freq")) {
                        speeds.push((format!("0,{core}"), khz / 1000.0 / base * 100.0));
                    }
                }
            } else if let ("intr" | "softirq", Some(total)) = (name, words.next().and_then(|w| w.parse().ok())) {
                let label = if name == "intr" { "Interrupts/sec" } else { "DPC Rate" };
                self.rate(&format!(r"\Processor Information(_Total)\{label}"), name, total);
            }
        }
        if base > 1.0 {
            self.one(r"\Processor Information(_Total)\Processor Frequency", base);
            let speed = if speeds.is_empty() { cpuinfo_mhz().map(|mhz| mhz / base * 100.0) } else { Some(speeds.iter().map(|(_, v)| v).sum::<f64>() / speeds.len() as f64) };
            if let Some(speed) = speed {
                self.one(r"\Processor Information(_Total)\% Processor Performance", speed);
                if let Some(Value::One(load)) = self.values.get(r"\Processor Information(_Total)\% Processor Time").cloned() {
                    self.one(r"\Processor Information(_Total)\% Processor Utility", load * speed / 100.0);
                }
            }
        }
        self.many(r"\Processor Information(*)\% Processor Time", loads);
        self.many(r"\Processor Information(*)\% Processor Performance", speeds);
    }

    fn memory(&mut self) {
        let table = |file: &str| -> HashMap<String, f64> {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            text.lines().filter_map(|line| line.replace(':', " ").split_once(' ').map(|(k, v)| (k.to_owned(), v.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0.0)))).collect()
        };
        let info = table("/proc/meminfo");
        let bytes = |key: &str| info.get(key).copied().unwrap_or(0.0) * 1024.0;
        let kept = bytes("Cached") + bytes("Buffers") + bytes("SReclaimable");
        let unwritten = bytes("Dirty") + bytes("Writeback");
        self.one(r"\Memory\Cache Bytes", kept);
        self.one(r"\Memory\Modified Page List Bytes", unwritten);
        self.one(r"\Memory\Standby Cache Normal Priority Bytes", (kept - bytes("Shmem") - unwritten).max(0.0));
        self.one(r"\Memory\Free & Zero Page List Bytes", bytes("MemFree"));
        if bytes("SwapTotal") > 0.0 {
            self.one(r"\Paging File(_Total)\% Usage", 100.0 * (1.0 - bytes("SwapFree") / bytes("SwapTotal")));
        }
        let events = table("/proc/vmstat");
        let total = |key: &str| events.get(key).copied().unwrap_or(0.0);
        for (path, name, value) in [
            (r"\Memory\Page Faults/sec", "faults", total("pgfault")),
            (r"\Memory\Pages Input/sec", "hard faults", total("pgmajfault")),
            // counted in KiB
            (r"\Memory\Pages/sec", "pages", (total("pgpgin") + total("pgpgout")) / 4.0),
            (r"\Memory\Page Reads/sec", "swapped in", total("pswpin")),
            (r"\Memory\Page Writes/sec", "swapped out", total("pswpout")),
        ] {
            self.rate(path, name, value);
        }
    }

    fn system(&mut self) {
        let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        let value = |key: &str| stat.lines().find_map(|line| line.strip_prefix(key)?.trim().parse::<f64>().ok());
        if let Some(switches) = value("ctxt ") {
            self.rate(r"\System\Context Switches/sec", "switches", switches);
        }
        if let Some(running) = value("procs_running ") {
            // those that run are not waiting
            let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            self.one(r"\System\Processor Queue Length", (running - processors).max(0.0));
        }
        if let Some(info) = win::performance_info() {
            if info.processes > 0 {
                self.one(r"\System\Processes", info.processes as f64);
            }
            self.one(r"\System\Threads", info.threads as f64);
        }
        self.one(r"\System\System Up Time", win::uptime_seconds());
    }

    fn tcp(&mut self) {
        let text = std::fs::read_to_string("/proc/net/snmp").unwrap_or_default();
        let mut rows = text.lines().filter_map(|line| line.strip_prefix("Tcp: "));
        let (Some(titles), Some(numbers)) = (rows.next(), rows.next()) else { return };
        let table: HashMap<&str, f64> = titles.split(' ').zip(numbers.split(' ').map(|v| v.parse().unwrap_or(0.0))).collect();
        let get = |key: &str| table.get(key).copied().unwrap_or(0.0);
        self.one(r"\TCPv4\Connections Established", get("CurrEstab"));
        self.rate(r"\TCPv4\Segments Retransmitted/sec", "retransmitted", get("RetransSegs"));
        self.rate(r"\TCPv4\Segments/sec", "segments", get("InSegs") + get("OutSegs"));
    }

    fn disks(&mut self) {
        const LABELS: [&str; 9] = [
            "% Disk Time", "% Idle Time", "Disk Read Bytes/sec", "Disk Write Bytes/sec", "Disk Reads/sec", "Disk Writes/sec", "Current Disk Queue Length", "Avg. Disk sec/Read",
            "Avg. Disk sec/Write",
        ];
        let text = std::fs::read_to_string("/proc/diskstats").unwrap_or_default();
        let rows: HashMap<&str, Vec<f64>> = text
            .lines()
            .filter_map(|line| {
                let words: Vec<&str> = line.split_whitespace().collect();
                Some((*words.get(2)?, words[3..].iter().map(|v| v.parse().unwrap_or(0.0)).collect()))
            })
            .collect();
        let mut lists: Vec<Vec<(String, f64)>> = vec![Vec::new(); LABELS.len()];
        // everything together: times on average, amounts added up
        let mut all = [0.0f64; 9];
        let mut count = 0.0;
        for (index, name) in drives().iter().enumerate() {
            let Some(row) = rows.get(name.as_str()).filter(|row| row.len() >= 11) else { continue };
            let mut grown = [0.0; 7];
            let mut known = true;
            // reads, sectors read, ms reading, writes, sectors written, ms writing, ms busy
            for (slot, column) in [0usize, 2, 3, 4, 6, 7, 9].into_iter().enumerate() {
                match self.growth(&format!("{name} {column}"), row[column]) {
                    Some(growth) => grown[slot] = growth,
                    None => known = false,
                }
            }
            if !known || self.seconds < 0.05 {
                continue;
            }
            let [reads, read_sectors, read_ms, writes, written_sectors, write_ms, busy_ms] = grown;
            let busy = (busy_ms / (self.seconds * 10.0)).min(100.0);
            let each = |ms: f64, times: f64| if times > 0.0 { ms / times / 1000.0 } else { 0.0 };
            let values = [
                busy, 100.0 - busy, read_sectors * 512.0 / self.seconds, written_sectors * 512.0 / self.seconds, reads / self.seconds, writes / self.seconds, row[8], each(read_ms, reads),
                each(write_ms, writes),
            ];
            count += 1.0;
            for (i, value) in values.into_iter().enumerate() {
                lists[i].push((format!("{index} {name}"), value));
                all[i] = if matches!(i, 7 | 8) { all[i].max(value) } else { all[i] + value };
            }
        }
        if count > 0.0 {
            for (i, value) in all.into_iter().enumerate() {
                lists[i].push(("_Total".to_owned(), if i < 2 { value / count } else { value }));
            }
        }
        for (label, list) in LABELS.iter().zip(lists) {
            self.many(&format!(r"\PhysicalDisk(*)\{label}"), list);
        }
    }

    fn graphics(&mut self) {
        let cards = dxgi::cards();
        let own = |card: &dxgi::Card| format!("luid_{}_phys_0", card.luid);
        let memory = |file: &str| -> Vec<(String, f64)> { cards.iter().filter_map(|card| Some((own(card), number(format!("{}/{file}", card.folder))?))).collect() };
        self.many(r"\GPU Adapter Memory(*)\Dedicated Usage", memory("mem_info_vram_used"));
        self.many(r"\GPU Adapter Memory(*)\Shared Usage", memory("mem_info_gtt_used"));
        let mut engines: HashMap<String, f64> = HashMap::new();
        let mut local: HashMap<String, f64> = HashMap::new();
        for client in dxgi::clients() {
            let Some(card) = cards.iter().find(|card| card.address == client.card) else { continue };
            let place = format!("pid_{}_luid_{}_phys_0", client.pid, card.luid);
            if client.memory > 0 {
                *local.entry(place.clone()).or_default() += client.memory as f64;
            }
            for (engine, busy_ns) in &client.engines {
                let grown = self.growth(&format!("{} {} {engine}", client.pid, client.id), *busy_ns as f64);
                if let Some(grown) = grown.filter(|_| self.seconds > 0.05) {
                    *engines.entry(format!("{place}_eng_0_engtype_{engine}")).or_default() += grown / (self.seconds * 1e9) * 100.0;
                }
            }
        }
        self.many(r"\GPU Engine(*)\Utilization Percentage", engines.into_iter().collect());
        self.many(r"\GPU Process Memory(*)\Dedicated Usage", local.clone().into_iter().collect());
        self.many(r"\GPU Process Memory(*)\Local Usage", local.into_iter().collect());
    }

    fn heat(&mut self) {
        let zones = sensors().into_iter().map(|(name, celsius)| (name, (celsius + 273.15) * 10.0)).collect();
        self.many(r"\Thermal Zone Information(*)\High Precision Temperature", zones);
    }

    fn volumes(&mut self) {
        let (mut shares, mut rooms) = (Vec::new(), Vec::new());
        for (place, _) in mounts() {
            let Some((free, total)) = win::drive_room(&place).filter(|(_, total)| *total > 0) else { continue };
            shares.push((place.clone(), free as f64 / total as f64 * 100.0));
            rooms.push((place, free as f64 / 1_048_576.0));
        }
        self.many(r"\LogicalDisk(*)\% Free Space", shares);
        self.many(r"\LogicalDisk(*)\Free Megabytes", rooms);
    }
}

/// The clock the maker promises, in MHz: at 100 % of it nothing slows the processor down.
fn base_mhz() -> f64 {
    static BASE: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *BASE.get_or_init(|| {
        let folder = "/sys/devices/system/cpu/cpu0/cpufreq";
        let named = win::cpu_name().split_once("@ ").and_then(|(_, clock)| clock.trim_end_matches("GHz").trim().parse::<f64>().ok()).map(|ghz| ghz * 1000.0);
        number(format!("{folder}/base_frequency"))
            .map(|khz| khz / 1000.0)
            .or(named)
            .or_else(|| number("/sys/devices/system/cpu/cpu0/acpi_cppc/nominal_freq"))
            .or_else(|| number(format!("{folder}/cpuinfo_max_freq")).map(|khz| khz / 1000.0))
            .or_else(cpuinfo_mhz)
            .unwrap_or(0.0)
    })
}

fn cpuinfo_mhz() -> Option<f64> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    let clocks: Vec<f64> = text.lines().filter(|line| line.starts_with("cpu MHz")).filter_map(|line| line.split_once(':')?.1.trim().parse().ok()).collect();
    (!clocks.is_empty()).then(|| clocks.iter().sum::<f64>() / clocks.len() as f64)
}

/// Every temperature somebody measures, by name. The one of the processor begins with "CPU".
fn sensors() -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::new();
    let mut put = |name: String, millis: f64| {
        let celsius = millis / 1000.0;
        if (1.0..150.0).contains(&celsius) && !out.iter().any(|(known, _)| *known == name) {
            out.push((name, celsius));
        }
    };
    for chip in names("/sys/class/hwmon") {
        let folder = format!("/sys/class/hwmon/{chip}");
        let kind = read(format!("{folder}/name")).unwrap_or_default();
        for n in 1..=12 {
            let Some(millis) = number(format!("{folder}/temp{n}_input")) else { continue };
            let label = read(format!("{folder}/temp{n}_label")).unwrap_or_default();
            let name = match kind.as_str() {
                "coretemp" if label.starts_with("Package") => "CPU".to_owned(),
                // the single cores are many, and the package is as hot as the hottest
                "coretemp" => continue,
                "k10temp" | "zenpower" if label == "Tctl" || label == "Tdie" || label.is_empty() => "CPU".to_owned(),
                "k10temp" | "zenpower" => format!("CPU {label}"),
                "cpu_thermal" | "soc_thermal" => "CPU".to_owned(),
                "amdgpu" | "nouveau" | "i915" | "xe" => format!("GPU {}", if label.is_empty() { "edge" } else { &label }),
                "nvme" if n > 1 => continue,
                "nvme" => "NVMe".to_owned(),
                "iwlwifi_1" | "ath10k_hwmon" | "ath11k_hwmon" | "mt7921_phy0" => "Wi-Fi".to_owned(),
                "acpitz" => format!("ACPI {n}"),
                _ if label.is_empty() => format!("{kind} {n}"),
                _ => format!("{kind} {label}"),
            };
            put(name, millis);
        }
    }
    for zone in names("/sys/class/thermal").iter().filter(|name| name.starts_with("thermal_zone")) {
        let folder = format!("/sys/class/thermal/{zone}");
        let kind = read(format!("{folder}/type")).unwrap_or_default();
        let Some(millis) = number(format!("{folder}/temp")) else { continue };
        let name = match kind.as_str() {
            "x86_pkg_temp" | "cpu-thermal" | "cpu_thermal" => "CPU".to_owned(),
            "acpitz" | "iwlwifi_1" => continue,
            _ => kind.replace("pch_", "PCH "),
        };
        put(name, millis);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_come_with_the_second_reading() {
        let mut query = PdhQuery::new().unwrap();
        let load = query.add(r"\Processor Information(_Total)\% Processor Time").unwrap();
        let cores = query.add(r"\Processor Information(*)\% Processor Time").unwrap();
        let faults = query.add(r"\Memory\Page Faults/sec").unwrap();
        let free = query.add(r"\LogicalDisk(*)\% Free Space").unwrap();
        let switches = query.add(r"\System\Context Switches/sec").unwrap();
        assert!(query.add(r"\Power Meter(_Total)\Power").is_none());
        query.collect();
        assert_eq!(query.value(load), None);
        std::thread::sleep(std::time::Duration::from_millis(300));
        query.collect();
        assert!(query.value(load).is_some_and(|v| (0.0..=100.0).contains(&v)));
        assert_eq!(query.array(cores).len(), std::thread::available_parallelism().unwrap().get());
        assert!(query.value(faults).is_some() && query.value(switches).is_some_and(|v| v > 0.0));
        assert!(!query.array(free).is_empty(), "{:?}", mounts());
        println!("heat {:?}, base {} MHz", sensors(), base_mhz());
    }
}
