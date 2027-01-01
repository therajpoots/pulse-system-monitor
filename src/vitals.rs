//! How a PC does, in a few numbers: what one Pulse tells another about its PC, and what the page with all
//! PCs shows of each. Names of programs are in it, but no files, no addresses and no websites.

use crate::brand::Maker;
use crate::diagnostics::{Finding, Severity};
use crate::json::{json_string, Json};
use crate::snapshot::{Snapshot, StaticInfo};
use crate::sources::win;
use crate::tabs;
use crate::training;

/// So many programs, graphics cards, drives and findings at most.
const PROGRAMS: usize = 6;
const CARDS: usize = 8;
const DRIVES: usize = 8;
const FINDINGS: usize = 6;
/// The longest word that is taken from another PC.
const WORD: usize = 160;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub name: String,
    pub load: Option<f32>,
    pub used: u64,
    pub total: u64,
    pub celsius: Option<f32>,
    pub watts: Option<f32>,
    /// Not every short name says it: "T1200".
    pub maker: Maker,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    pub name: String,
    pub free: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub name: String,
    pub cpu: f32,
    pub gpu: f32,
    pub memory: u64,
}

/// A job on the graphics card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub title: String,
    pub seconds: f64,
    pub load: Option<f32>,
    pub loss: Option<f64>,
    pub left_s: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vitals {
    pub host: String,
    pub system: String,
    /// The version of Pulse there.
    pub pulse: String,
    pub processor: String,
    pub cores: u32,
    pub up_s: f64,
    pub cpu: Option<f32>,
    pub cpu_celsius: Option<f32>,
    pub memory: u64,
    pub memory_total: u64,
    pub cards: Vec<Card>,
    pub drives: Vec<Drive>,
    pub down: f64,
    pub up: f64,
    pub ping_ms: Option<f32>,
    /// Percent, and whether the charger is connected.
    pub battery: Option<(u32, bool)>,
    pub job: Option<Job>,
    pub programs: Vec<Program>,
    /// How serious (2 = critical, 1 = a warning, 0 = worth knowing), and the words.
    pub findings: Vec<(u32, String, String)>,
}

impl Vitals {
    pub fn of(snap: &Snapshot, info: &StaticInfo, job: Option<Job>, findings: &[Finding]) -> Vitals {
        let cards = snap.gpus.iter().filter(|gpu| !gpu.software).take(CARDS).map(|gpu| {
            let (used, total) = tabs::gpu_vram(gpu);
            Card {
                name: tabs::short_gpu_name(&gpu.name),
                load: tabs::gpu_load(gpu),
                used: used.unwrap_or(0),
                total,
                celsius: tabs::gpu_temp(gpu),
                watts: gpu.nvml.as_ref().and_then(|n| n.power_w),
                maker: Maker::of_card(gpu.vendor_id, &gpu.name),
            }
        });
        let drives = snap.volumes.iter().filter(|v| win::is_volume(&v.name)).filter_map(|v| {
            let free = v.free_mb? * 1024.0 * 1024.0;
            let total = free / f64::from(v.free_pct.filter(|pct| *pct > 0.01)?) * 100.0;
            Some(Drive { name: v.name.clone(), free: free as u64, total: total as u64 })
        });
        let mut busy: Vec<_> = snap.processes.iter().filter(|p| p.pid > 4).collect();
        busy.sort_by(|a, b| (b.cpu_pct + b.gpu_pct).total_cmp(&(a.cpu_pct + a.gpu_pct)).then(b.ws_private.cmp(&a.ws_private)));
        Vitals {
            host: info.host.clone(),
            system: format!("{} {}", info.os_name, info.os_version).trim().to_owned(),
            pulse: env!("CARGO_PKG_VERSION").to_owned(),
            processor: info.cpu_name.clone(),
            cores: info.logical_cpus as u32,
            up_s: snap.system.uptime_s.unwrap_or(0.0),
            cpu: snap.cpu.load,
            cpu_celsius: snap.cpu.temp_c,
            memory: snap.mem.used,
            memory_total: snap.mem.total,
            cards: cards.collect(),
            drives: drives.take(DRIVES).collect(),
            down: snap.nets.iter().filter_map(|n| n.rx_bps).sum(),
            up: snap.nets.iter().filter_map(|n| n.tx_bps).sum(),
            ping_ms: snap.net_quality.iter().find(|q| q.label == "internet").and_then(|q| q.last_ms),
            battery: snap.power.battery_pct.filter(|_| snap.power.battery_present).map(|pct| (u32::from(pct), snap.power.ac_online == Some(true))),
            job,
            programs: busy.iter().take(PROGRAMS).map(|p| Program { name: p.name.clone(), cpu: p.cpu_pct, gpu: p.gpu_pct, memory: p.ws_private }).collect(),
            findings: findings
                .iter()
                .filter(|finding| finding.over_s == 0.0)
                .take(FINDINGS)
                .map(|finding| {
                    let level = match finding.severity {
                        Severity::Crit => 2,
                        Severity::Warn => 1,
                        Severity::Info => 0,
                    };
                    (level, finding.title.clone(), finding.detail.clone())
                })
                .collect(),
        }
    }

    /// The card that works most, or the one with the most memory.
    pub fn main_card(&self) -> Option<&Card> {
        self.cards.iter().max_by(|a, b| a.load.unwrap_or(0.0).total_cmp(&b.load.unwrap_or(0.0)).then(a.total.cmp(&b.total)))
    }

    pub fn memory_pct(&self) -> Option<f32> {
        (self.memory_total > 0).then(|| (self.memory as f64 / self.memory_total as f64 * 100.0) as f32)
    }

    pub fn json(&self) -> String {
        let number = |value: Option<f64>| value.filter(|v| v.is_finite()).map_or("null".to_owned(), |v| format!("{:.2}", v).trim_end_matches('0').trim_end_matches('.').to_owned());
        let small = |value: Option<f32>| number(value.map(f64::from));
        let list = |items: Vec<String>| format!("[{}]", items.join(","));
        let cards = self.cards.iter().map(|c| format!("[{},{},{},{},{},{},{}]", json_string(&c.name), small(c.load), c.used, c.total, small(c.celsius), small(c.watts), json_string(c.maker.word())));
        let drives = self.drives.iter().map(|d| format!("[{},{},{}]", json_string(&d.name), d.free, d.total));
        let programs = self.programs.iter().map(|p| format!("[{},{},{},{}]", json_string(&p.name), small(Some(p.cpu)), small(Some(p.gpu)), p.memory));
        let findings = self.findings.iter().map(|(level, title, text)| format!("[{level},{},{}]", json_string(title), json_string(text)));
        let job = self.job.as_ref().map_or("null".to_owned(), |job| {
            let loss = job.loss.filter(|loss| loss.is_finite()).map_or("null".to_owned(), |loss| format!("{loss:e}"));
            format!("[{},{},{},{loss},{}]", json_string(&job.title), number(Some(job.seconds)), small(job.load), number(job.left_s))
        });
        let battery = self.battery.map_or("null".to_owned(), |(pct, charger)| format!("[{pct},{}]", u32::from(charger)));
        format!(
            "{{\"host\":{},\"system\":{},\"pulse\":{},\"processor\":{},\"cores\":{},\"up\":{},\"cpu\":{},\"cpu_c\":{},\"mem\":[{},{}],\"cards\":{},\"drives\":{},\"net\":[{},{}],\"ping\":{},\"battery\":{battery},\"job\":{job},\"programs\":{},\"findings\":{}}}",
            json_string(&self.host),
            json_string(&self.system),
            json_string(&self.pulse),
            json_string(&self.processor),
            self.cores,
            number(Some(self.up_s)),
            small(self.cpu),
            small(self.cpu_celsius),
            self.memory,
            self.memory_total,
            list(cards.collect()),
            list(drives.collect()),
            number(Some(self.down)),
            number(Some(self.up)),
            small(self.ping_ms),
            list(programs.collect()),
            list(findings.collect()),
        )
    }

    /// Reads what another PC sent. What is missing stays empty: that one may be an older or a newer Pulse.
    pub fn parse(text: &str) -> Option<Vitals> {
        let json = Json::parse(text)?;
        let word = |value: Option<&Json>| value.and_then(Json::text).unwrap_or("").chars().filter(|c| !c.is_control()).take(WORD).collect::<String>();
        let number = |value: Option<&Json>| value.and_then(Json::number).filter(|n| n.is_finite());
        let amount = |value: Option<&Json>| number(value).unwrap_or(0.0).max(0.0);
        let share = |value: Option<&Json>| number(value).map(|n| n.clamp(0.0, 100.0) as f32);
        let field = |key: &str| json.get(key);
        let items = |key: &str, most: usize| field(key).map(Json::list).unwrap_or_default().iter().take(most).map(Json::list);
        let host = word(field("host"));
        if host.is_empty() {
            return None;
        }
        let pair = |key: &str| {
            let list = field(key).map(Json::list).unwrap_or_default();
            (amount(list.first()), amount(list.get(1)))
        };
        let ((memory, memory_total), (down, up)) = (pair("mem"), pair("net"));
        let battery = field("battery").map(Json::list).filter(|list| list.len() == 2);
        let job = field("job").map(Json::list).filter(|list| list.len() >= 5);
        Some(Vitals {
            host,
            system: word(field("system")),
            pulse: word(field("pulse")),
            processor: word(field("processor")),
            cores: amount(field("cores")) as u32,
            up_s: amount(field("up")),
            cpu: share(field("cpu")),
            cpu_celsius: number(field("cpu_c")).map(|n| n as f32),
            memory: memory as u64,
            memory_total: memory_total as u64,
            cards: items("cards", CARDS)
                .map(|c| Card {
                    name: word(c.first()),
                    load: share(c.get(1)),
                    used: amount(c.get(2)) as u64,
                    total: amount(c.get(3)) as u64,
                    celsius: number(c.get(4)).map(|n| n as f32),
                    watts: number(c.get(5)).map(|n| n as f32),
                    // an older Pulse does not say it
                    maker: Maker::of_card(0, &format!("{} {}", word(c.get(6)), word(c.first()))),
                })
                .collect(),
            drives: items("drives", DRIVES).map(|d| Drive { name: word(d.first()), free: amount(d.get(1)) as u64, total: amount(d.get(2)) as u64 }).collect(),
            down,
            up,
            ping_ms: number(field("ping")).map(|n| n as f32),
            battery: battery.map(|list| (amount(list.first()).min(100.0) as u32, amount(list.get(1)) > 0.0)),
            job: job.map(|j| Job { title: word(j.first()), seconds: amount(j.get(1)), load: share(j.get(2)), loss: number(j.get(3)), left_s: number(j.get(4)) }),
            programs: items("programs", PROGRAMS)
                .map(|p| Program { name: word(p.first()), cpu: share(p.get(1)).unwrap_or(0.0), gpu: share(p.get(2)).unwrap_or(0.0), memory: amount(p.get(3)) as u64 })
                .collect(),
            findings: items("findings", FINDINGS).map(|f| (amount(f.first()).min(2.0) as u32, word(f.get(1)), word(f.get(2)))).collect(),
        })
    }
}

/// The job that counts at this moment, as the load monitoring sees it.
pub fn job_now(hub: &training::Hub, now: f64) -> Option<Job> {
    let training = hub.lock().ok()?;
    let run = training.main_run().filter(|run| !run.idle())?;
    let record = &run.record;
    Some(Job { title: record.title.clone(), seconds: record.seconds(now), load: record.load.get(), loss: record.loss, left_s: run.time_left(now).map(|(seconds, _)| seconds) })
}

/// Some PCs of somebody who trains at home, for pictures.
#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::*;

    const GIB: u64 = 1 << 30;

    pub fn trainer() -> Vitals {
        let card = |load: f32, used: u64, celsius: f32, watts: f32| Card { name: "RTX 4090".to_owned(), load: Some(load), used: used * GIB, total: 24 * GIB, celsius: Some(celsius), watts: Some(watts), maker: Maker::Nvidia };
        let program = |name: &str, cpu: f32, gpu: f32, memory: u64| Program { name: name.to_owned(), cpu, gpu, memory: memory << 20 };
        Vitals {
            host: "TRAINER".to_owned(),
            system: "Ubuntu 24.04 LTS".to_owned(),
            pulse: "0.8.0".to_owned(),
            processor: "AMD Ryzen Threadripper PRO 5965WX".to_owned(),
            cores: 48,
            up_s: 1_240_000.0,
            cpu: Some(37.0),
            cpu_celsius: Some(64.0),
            memory: 92 * GIB,
            memory_total: 128 * GIB,
            cards: vec![card(98.0, 21, 71.0, 412.0), card(97.0, 20, 68.0, 405.0)],
            drives: vec![Drive { name: "/".to_owned(), free: 212 * GIB, total: 931 * GIB }, Drive { name: "/data".to_owned(), free: 1_410 * GIB, total: 3_726 * GIB }],
            down: 1.4e6,
            up: 0.2e6,
            ping_ms: Some(11.0),
            battery: None,
            job: Some(Job { title: "train.py".to_owned(), seconds: 15_420.0, load: Some(97.5), loss: Some(0.4182), left_s: Some(6_300.0) }),
            programs: vec![program("python", 21.4, 98.0, 41_200), program("python", 6.2, 0.0, 9_800), program("Xorg", 0.4, 1.0, 310), program("sshd", 0.1, 0.0, 22)],
            findings: vec![(1, "The graphics card is held back by its power limit".to_owned(), "It could clock higher, but draws all the power it may. Normal under full load.".to_owned())],
        }
    }

    pub fn living_room() -> Vitals {
        Vitals {
            host: "LIVING-ROOM".to_owned(),
            system: "Windows 11 Home 25H2".to_owned(),
            pulse: "0.8.0".to_owned(),
            processor: "Intel Core i5-12400F".to_owned(),
            cores: 12,
            up_s: 9_100.0,
            cpu: Some(41.0),
            cpu_celsius: Some(58.0),
            memory: 13 * GIB,
            memory_total: 32 * GIB,
            cards: vec![Card { name: "RX 7800 XT".to_owned(), load: Some(88.0), used: 11 * GIB, total: 16 * GIB, celsius: None, watts: None, maker: Maker::Amd }],
            drives: vec![Drive { name: "C:".to_owned(), free: 96 * GIB, total: 953 * GIB }],
            down: 4.1e6,
            up: 0.6e6,
            ping_ms: Some(9.0),
            battery: None,
            job: None,
            programs: vec![Program { name: "ForzaHorizon5".to_owned(), cpu: 31.0, gpu: 86.0, memory: 7_900 << 20 }, Program { name: "Discord".to_owned(), cpu: 1.2, gpu: 0.8, memory: 420 << 20 }],
            findings: Vec::new(),
        }
    }

    pub fn server() -> Vitals {
        Vitals {
            host: "NAS".to_owned(),
            system: "Debian 13".to_owned(),
            pulse: "0.8.0".to_owned(),
            processor: "Intel N100".to_owned(),
            cores: 4,
            up_s: 7_890_000.0,
            cpu: Some(6.0),
            cpu_celsius: Some(44.0),
            memory: 5 * GIB,
            memory_total: 16 * GIB,
            drives: vec![Drive { name: "/".to_owned(), free: 61 * GIB, total: 117 * GIB }, Drive { name: "/srv".to_owned(), free: 320 * GIB, total: 7_452 * GIB }],
            down: 0.3e6,
            up: 11.2e6,
            ping_ms: Some(10.0),
            programs: vec![Program { name: "smbd".to_owned(), cpu: 4.1, gpu: 0.0, memory: 96 << 20 }],
            findings: vec![(2, "Drive /srv is nearly full".to_owned(), "320 GiB left of 7.3 TiB.".to_owned())],
            ..Vitals::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_arrives_as_it_was_sent() {
        for vitals in [samples::trainer(), samples::living_room(), samples::server(), Vitals { host: "\"odd\"\\name".to_owned(), ..Vitals::default() }] {
            assert_eq!(Vitals::parse(&vitals.json()), Some(vitals));
        }
    }

    #[test]
    fn strangers_cannot_send_nonsense() {
        assert_eq!(Vitals::parse(""), None);
        assert_eq!(Vitals::parse("{}"), None);
        let odd = "{\"host\":\"A\\n\\u0007B\",\"cpu\":1e9,\"mem\":[-5],\"cards\":[1,[\"x\",\"y\"]],\"battery\":[900,1],\"job\":[1],\"cores\":\"many\",\"new\":{\"a\":1}}";
        let vitals = Vitals::parse(odd).unwrap();
        assert_eq!((vitals.host.as_str(), vitals.cpu, vitals.memory, vitals.cards.len(), vitals.battery, vitals.job, vitals.cores), ("AB", Some(100.0), 0, 2, Some((100, true)), None, 0));
        let long = format!("{{\"host\":\"{}\",\"programs\":[{}]}}", "h".repeat(9_000), vec!["[\"p\",1,1,1]"; 500].join(","));
        let vitals = Vitals::parse(&long).unwrap();
        assert_eq!((vitals.host.len(), vitals.programs.len()), (WORD, PROGRAMS));
    }
}
