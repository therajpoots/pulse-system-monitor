//! Alerts: watches the live values and the training tracker and tells the user with a Windows
//! notification, a sound and a message on the phone (ntfy, Telegram or a Discord channel).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::sources::http::{self, json_string};
use crate::sources::{eventlog, win};
use crate::theme::fmt_temp;
use crate::training::{self, Event, Outcome, Record};
use crate::when;
use crate::widgets::{fmt_bytes, fmt_duration, fmt_energy, fmt_money};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Level {
    Good,
    #[default]
    Info,
    Warn,
    Bad,
}

impl Level {
    fn key(self) -> &'static str {
        match self {
            Level::Good => "good",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Bad => "bad",
        }
    }
    fn from_key(key: &str) -> Level {
        [Level::Good, Level::Warn, Level::Bad].into_iter().find(|l| l.key() == key).unwrap_or_default()
    }
}

pub struct Rule {
    pub key: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub what: &'static str,
}

pub const RULES: &[Rule] = &[
    Rule { key: "train_done", group: "Load monitoring", title: "GPU job finished", what: "A GPU job of three minutes or more is over. For a script that starts several jobs you get one message when the script is done." },
    Rule { key: "train_fail", group: "Load monitoring", title: "GPU job failed", what: "The job ended with an error code, for example an exception or out of memory." },
    Rule { key: "train_stall", group: "Load monitoring", title: "A job no longer uses the GPU", what: "The program is still open but the GPU has had nothing to do for a while: a hang, or it waits for data." },
    Rule { key: "loss_nan", group: "Load monitoring", title: "Loss is not a number", what: "The log of the job shows a loss of NaN or infinity: from here on the run learns nothing." },
    Rule { key: "power", group: "Load monitoring", title: "Running on battery during a GPU job", what: "The charger came off while a job runs, or the battery is almost empty." },
    Rule { key: "vram", group: "Hardware", title: "GPU memory nearly full", what: "For a minute or longer. The next allocation can fail with \"out of memory\"." },
    Rule { key: "gpu_hot", group: "Hardware", title: "GPU too hot", what: "Above your limit for 30 seconds." },
    Rule { key: "cpu_hot", group: "Hardware", title: "Processor too hot", what: "Above your limit for a minute." },
    Rule { key: "gpu_reset", group: "Hardware", title: "GPU driver stopped or reset", what: "Windows logged that the display driver hung or was restarted. A running GPU job usually dies with it." },
    Rule { key: "hw_error", group: "Hardware", title: "Hardware error", what: "The processor, memory or PCI Express reported an error to Windows, corrected or not. Repeated ones are the first sign of a failing part." },
    Rule { key: "crash", group: "Hardware", title: "PC crashed or went off", what: "After a blue screen or a power cut you get a note at the next start, with the time of the last sign of life." },
    Rule { key: "drive_health", group: "Hardware", title: "SSD reports a problem", what: "The drive's own health data shows a warning, no spare blocks left or its rated life used up." },
    Rule { key: "camera", group: "Privacy", title: "A program uses the camera", what: "At the moment it begins, with the name of the program. Programs you know can be left out on the Privacy page." },
    Rule { key: "microphone", group: "Privacy", title: "A program uses the microphone", what: "At the moment it begins. Programs you know, for example the one for your calls, can be left out on the Privacy page." },
    Rule { key: "suspect", group: "Privacy", title: "A program worth a look", what: "A program without a valid signature keeps sending data, or its file was changed, or it hides behind the name of a part of Windows. Once for each program." },
    Rule { key: "lan_new", group: "Privacy", title: "New device in your network", what: "A device joined that was never seen before. Only for networks you let Pulse watch, on the page Devices of the network window." },
    Rule { key: "ram", group: "System", title: "Memory nearly full", what: "Above your limit for a minute: Windows starts swapping to disk and everything slows down." },
    Rule { key: "disk_low", group: "System", title: "Disk nearly full", what: "Less free space than your limit on one of the drives: checkpoints and updates start to fail." },
    Rule { key: "net_down", group: "System", title: "Internet connection lost", what: "No answer from the ping target for longer than your limit, and once more when it is back." },
    Rule { key: "plan", group: "System", title: "Planned shutdown", what: "One minute before the PC shuts down, restarts or sleeps by plan, and when a plan was missed." },
    Rule { key: "fps_done", group: "System", title: "Game session over", what: "After ten minutes of play or more: how long, how many frames per second, and how evenly. For the programs in the history of the FPS page." },
    Rule { key: "clean_done", group: "System", title: "Scheduled cleaning finished", what: "The planned cleaning ran; the message says how much space it freed." },
    Rule { key: "health_report", group: "System", title: "Weekly health report is ready", what: "The report about battery, SSD and temperatures was written." },
];

/// The rules that can come true on this PC: the ones about crashes live from the log of Windows.
pub fn rules() -> impl Iterator<Item = &'static Rule> + Clone {
    let from_log = |key: &str| matches!(key, "gpu_reset" | "hw_error" | "crash" | "health_report");
    RULES.iter().filter(move |rule| eventlog::AVAILABLE || !from_log(rule.key))
}

pub fn default_rules() -> Vec<String> {
    RULES.iter().map(|r| r.key.to_owned()).collect()
}

/// A rule that came with a newer version is on until the user switches it off. `known` are the rules
/// there were when the settings were written; version 0.5 did not write them down.
pub fn with_new_rules(mut on: Vec<String>, known: Option<&str>) -> Vec<String> {
    let is_new = |key: &str| match known {
        Some(known) => !known.split(',').any(|old| old == key),
        None => matches!(key, "plan" | "clean_done"),
    };
    for rule in RULES.iter().filter(|rule| is_new(rule.key)) {
        if !on.iter().any(|key| key == rule.key) {
            on.push(rule.key.to_owned());
        }
    }
    on
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub t: f64,
    pub rule: String,
    pub level: Level,
    pub title: String,
    pub text: String,
    /// Was told to the user (else it is only listed).
    pub told: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Channel {
    Windows,
    Sound,
    Ntfy,
    Telegram,
    Discord,
}

/// How the last message through a channel went.
#[derive(Clone, Debug, Default)]
pub struct Delivery {
    pub at: f64,
    pub result: Option<Result<(), String>>,
    pub sending: bool,
    /// Messages that wait for the internet to come back.
    pub waiting: usize,
}

/// A condition that has to hold for a while, tells once and arms again when it is over.
#[derive(Default)]
struct Watch {
    since: Option<f64>,
    told: bool,
    last: Option<f64>,
}

const COOLDOWN_S: f64 = 600.0;

impl Watch {
    fn check(&mut self, on: bool, clear: bool, hold_s: f64, now: f64) -> bool {
        if on {
            let since = *self.since.get_or_insert(now);
            let rested = self.last.map(|t| now - t >= COOLDOWN_S).unwrap_or(true);
            if !self.told && now - since >= hold_s && rested {
                self.told = true;
                self.last = Some(now);
                return true;
            }
        } else if clear {
            self.since = None;
            self.told = false;
        } else if !self.told {
            self.since = None;
        }
        false
    }
}

struct Job {
    entry: Entry,
    /// A test through one channel, whatever is switched on.
    only: Option<Channel>,
}

#[derive(Default)]
pub struct State {
    /// Newest first.
    pub log: Vec<Entry>,
    pub unseen: usize,
    pub channels: HashMap<Channel, Delivery>,
    /// Answer of "find my chat": the chat number or what went wrong.
    pub telegram_chat: Option<Result<String, String>>,
    watches: HashMap<String, Watch>,
    /// Finished jobs of scripts that are still at work, and when each script last did something.
    steps: Vec<Record>,
    script_seen: HashMap<u32, f64>,
    checked_scripts: f64,
    last_tick: f64,
    internet_seen: bool,
    outbox: Option<Sender<Job>>,
}

pub type Hub = Arc<Mutex<State>>;

const KEEP: usize = 400;

pub fn new_hub() -> Hub {
    let mut log: Vec<Entry> = std::fs::read_to_string(log_file()).unwrap_or_default().lines().filter_map(read_line).collect();
    log.reverse();
    log.truncate(KEEP);
    Arc::new(Mutex::new(State { log, ..Default::default() }))
}

fn log_file() -> PathBuf {
    crate::settings::data_dir().join("alerts.log")
}

fn write_line(e: &Entry) -> String {
    let clean = |s: &str| s.replace(['\t', '\r'], " ").replace('\n', " · ");
    format!("{:.0}\t{}\t{}\t{}\t{}\t{}\n", e.t, e.rule, e.level.key(), e.told as u8, clean(&e.title), clean(&e.text))
}

fn read_line(line: &str) -> Option<Entry> {
    let mut parts = line.splitn(6, '\t');
    Some(Entry {
        t: parts.next()?.parse().ok()?,
        rule: parts.next()?.to_owned(),
        level: Level::from_key(parts.next()?),
        told: parts.next()? == "1",
        title: parts.next()?.to_owned(),
        text: parts.next()?.to_owned(),
    })
}

/// A game was played for a while and is closed now.
pub fn session_over(hub: &Hub, set: &UserSettings, persist: bool, session: &crate::fpsruns::Session) {
    if session.played_s < 600.0 {
        return;
    }
    let rate = |fps: Option<f32>| fps.map_or("?".to_owned(), |fps| format!("{fps:.0}"));
    let mut text = format!("{} fps on average, 1 % low {}, 0.1 % low {}.", rate(session.average()), rate(session.low_1pct()), rate(session.low_01pct()));
    if session.max_temp > 0.0 {
        text += &format!(" The graphics card reached {}.", fmt_temp(session.max_temp, 0));
    }
    let title = format!("{}: {}", crate::tabs_fps::plain_name(&session.program), fmt_duration(session.played_s));
    push(hub, set, persist, Entry { t: session.ended, rule: "fps_done".to_owned(), level: Level::Info, title, text, told: true });
}

/// Lists an event and, when its rule is on, tells the user.
pub fn push(hub: &Hub, set: &UserSettings, persist: bool, mut entry: Entry) {
    let on = set.alert_rules.iter().any(|k| *k == entry.rule);
    entry.told &= on;
    let Ok(mut st) = hub.lock() else { return };
    if persist {
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        // now and then the file is written new, so it cannot grow for ever
        let line = write_line(&entry);
        if st.log.len() + 1 >= KEEP {
            st.log.truncate(KEEP / 2);
            let text: String = st.log.iter().rev().map(write_line).chain(Some(line)).collect();
            let _ = std::fs::write(log_file(), text);
        } else if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(log_file()) {
            let _ = std::io::Write::write_all(&mut file, line.as_bytes());
        }
    }
    st.log.insert(0, entry.clone());
    if entry.told {
        st.unseen += 1;
        if persist {
            send(&mut st, hub, Job { entry, only: None });
        }
    }
}

/// Empties the list, on the disk too.
pub fn clear(hub: &Hub, persist: bool) {
    if let Ok(mut st) = hub.lock() {
        st.log.clear();
        st.unseen = 0;
        if persist {
            let _ = std::fs::remove_file(log_file());
        }
    }
}

/// A made-up message through one channel, to see whether it arrives.
pub fn test(hub: &Hub, channel: Channel, now: f64) {
    if let Ok(mut st) = hub.lock() {
        let entry = Entry { t: now, rule: "test".to_owned(), level: Level::Good, title: "Test from Pulse".to_owned(), text: "This is what an alert looks like. All good.".to_owned(), told: true };
        send(&mut st, hub, Job { entry, only: Some(channel) });
    }
}

fn send(st: &mut State, hub: &Hub, job: Job) {
    if st.outbox.is_none() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let hub = Arc::clone(hub);
        if std::thread::Builder::new().name("alerts".to_owned()).spawn(move || courier(receiver, hub)).is_ok() {
            st.outbox = Some(sender);
        }
    }
    if let Some(outbox) = &st.outbox {
        let _ = outbox.send(job);
    }
}

// ---- what is watched ------------------------------------------------------------------

fn entry(now: f64, rule: &str, level: Level, title: impl Into<String>, text: impl Into<String>) -> Entry {
    Entry { t: now, rule: rule.to_owned(), level, title: title.into(), text: text.into(), told: true }
}

/// Runs after every sample.
pub fn tick(hub: &Hub, snap: &Snapshot, set: &UserSettings, events: &[Event], persist: bool) {
    let Ok(mut st) = hub.lock() else { return };
    let mut out = from_training(&mut st, snap, set, events);
    let training_active = events.iter().any(|e| matches!(e, Event::Started)) || crate::engine::get().and_then(|s| s.training.lock().ok().map(|t| t.active.iter().any(|r| !r.idle()))).unwrap_or(false);
    evaluate(&mut st, snap, set, training_active, &mut out);
    drop(st);
    for e in out {
        push(hub, set, persist, e);
    }
}

/// "42 min", "3 h 05 min"
fn spell(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s {
        0..=90 => format!("{s} s"),
        91..=5399 => format!("{} min", (s + 30) / 60),
        5400..=172_799 => format!("{} h {:02} min", s / 3600, s % 3600 / 60),
        _ => fmt_duration(seconds),
    }
}

/// The run in one sentence, for a message.
pub fn summary(r: &Record, now: f64) -> String {
    let mut parts = vec![format!("{} ran for {}", r.title, spell(r.seconds(now)))];
    if let Some(load) = r.load.get() {
        parts.push(format!("average GPU load {load:.0} %"));
    }
    if r.peak_vram > 0 {
        parts.push(format!("peak GPU memory {}", fmt_bytes(r.peak_vram)));
    }
    if r.energy_wh >= 1.0 {
        let cost = r.cost().map(|c| format!(" ({})", fmt_money(c, &r.currency))).unwrap_or_default();
        parts.push(format!("{}{cost}", fmt_energy(r.energy_wh)));
    }
    if let Some(loss) = r.loss {
        parts.push(format!("last loss {loss:.4}"));
    }
    parts.join(", ") + "."
}

/// Jobs shorter than this are listed, not told: somebody trying things out sits in front of the PC.
const SHORT_S: f64 = 180.0;
/// A script without a program at work for this long is over, even if its window stays open.
const SCRIPT_QUIET_S: f64 = 180.0;

fn from_training(st: &mut State, snap: &Snapshot, set: &UserSettings, events: &[Event]) -> Vec<Entry> {
    let now = snap.t_unix;
    let mut out = Vec::new();
    for event in events {
        match event {
            Event::Started => {}
            Event::Ended(r) => {
                let in_script = !r.launcher.is_empty() && training::script_at_work(r, snap);
                if in_script {
                    st.steps.push(r.clone());
                    st.script_seen.insert(r.root_pid, now);
                }
                let mut e = match r.outcome {
                    Outcome::Finished => entry(now, "train_done", Level::Good, "GPU job finished", summary(r, now)),
                    Outcome::WentIdle => entry(now, "train_done", Level::Good, "GPU job finished", format!("{} The program is still open.", summary(r, now))),
                    Outcome::Failed => {
                        let why = r.exit_code.map(training::explain_exit).unwrap_or_default();
                        let title = if in_script { format!("A job of {} failed", r.launcher) } else { "GPU job failed".to_owned() };
                        entry(now, "train_fail", Level::Bad, title, format!("{} {why}", summary(r, now)).trim().to_owned())
                    }
                    Outcome::Stopped => entry(now, "train_done", Level::Info, "GPU job stopped by hand", summary(r, now)),
                    Outcome::Ended => entry(now, "train_done", Level::Info, "GPU job has ended", format!("{} Its log tells how it went.", summary(r, now))),
                    Outcome::Unseen | Outcome::Running => entry(now, "train_done", Level::Info, "GPU job ended while Pulse was closed", summary(r, now)),
                };
                e.told = match r.outcome {
                    Outcome::Failed => in_script || r.seconds(now) >= SHORT_S,
                    Outcome::Finished | Outcome::WentIdle | Outcome::Ended => !in_script && r.seconds(now) >= SHORT_S,
                    _ => false,
                };
                out.push(e);
            }
            Event::Stalled(r, idle) => out.push(entry(
                now,
                "train_stall",
                Level::Warn,
                "A job no longer uses the GPU",
                format!("{} is still open but the GPU has had nothing to do for {}. It may hang, or it waits for data or input.", r.title, spell(*idle)),
            )),
            Event::LossBroken(r) => out.push(entry(now, "loss_nan", Level::Bad, "Loss is not a number", format!("The log of {} shows a loss of NaN or infinity. Going on does not help: lower the learning rate or go back to the last checkpoint.", r.title))),
        }
    }
    // scripts that started several jobs: one message when all is done
    if !st.steps.is_empty() && now - st.checked_scripts >= 5.0 {
        st.checked_scripts = now;
        for r in &st.steps {
            if training::script_at_work(r, snap) {
                st.script_seen.insert(r.root_pid, now);
            }
        }
        let over: HashSet<u32> = st
            .steps
            .iter()
            .filter(|r| {
                let quiet = now - st.script_seen.get(&r.root_pid).copied().unwrap_or(0.0);
                quiet >= if training::root_alive(r) { SCRIPT_QUIET_S } else { 0.1 }
            })
            .map(|r| r.root_pid)
            .collect();
        for root in over {
            let (mine, rest): (Vec<Record>, Vec<Record>) = std::mem::take(&mut st.steps).into_iter().partition(|r| r.root_pid == root);
            st.steps = rest;
            st.script_seen.remove(&root);
            let mut e = script_over(&mine, now);
            e.told = e.told && set.train_track;
            out.push(e);
        }
    }
    out
}

fn script_over(steps: &[Record], now: f64) -> Entry {
    let failed = steps.iter().filter(|r| r.outcome == Outcome::Failed).count();
    let first = steps.iter().map(|r| r.started).fold(f64::MAX, f64::min);
    let gpu_time: f64 = steps.iter().map(|r| r.seconds(now)).sum();
    let energy: f64 = steps.iter().map(|r| r.energy_wh).sum();
    let name = steps.first().map(|r| r.launcher.clone()).unwrap_or_default();
    let jobs = if steps.len() == 1 { "1 GPU job".to_owned() } else { format!("{} GPU jobs", steps.len()) };
    let mut text = format!("{jobs} in {}, {} of it on the GPU", spell(now - first), spell(gpu_time));
    if energy >= 1.0 {
        text += &format!(", {energy:.0} Wh");
    }
    text += ".";
    if failed > 0 {
        text += &format!(" {failed} of them ended with an error.");
    }
    let mut e = entry(now, "train_done", if failed > 0 { Level::Warn } else { Level::Good }, format!("{name} is done"), text);
    e.told = now - first >= SHORT_S;
    e
}

fn evaluate(st: &mut State, snap: &Snapshot, set: &UserSettings, training_active: bool, out: &mut Vec<Entry>) {
    let now = snap.t_unix;
    if now - st.last_tick > 30.0 {
        // the PC slept: whatever was building up starts again
        for w in st.watches.values_mut().filter(|w| !w.told) {
            w.since = None;
        }
    }
    st.last_tick = now;
    let log = &st.log;
    // conditions that last for days are told once a day / once a week, also across restarts
    let told_lately = |title: &str, seconds: f64| log.iter().take_while(|e| now - e.t < seconds).any(|e| e.told && e.title == title);
    let watches = &mut st.watches;
    let mut watch = |key: String, on: bool, clear: bool, hold: f64| watches.entry(key).or_default().check(on, clear, hold, now);

    for (i, gpu) in snap.gpus.iter().enumerate() {
        let name = crate::tabs::short_gpu_name(&gpu.name);
        let (used, total) = crate::tabs::gpu_vram(gpu);
        // the "dedicated" memory of an integrated GPU is a token 128 MB and always full
        if let (Some(used), true) = (used, total >= 1 << 30) {
            let pct = used as f32 / total as f32 * 100.0;
            if watch(format!("vram{i}"), pct >= set.alert_vram_pct, pct < set.alert_vram_pct - 3.0, 60.0) {
                out.push(entry(now, "vram", Level::Warn, "GPU memory nearly full", format!("{name}: {} of {} in use ({pct:.0} %). The next allocation can fail with \"out of memory\".", fmt_bytes(used), fmt_bytes(total))));
            }
        }
        if let Some(n) = &gpu.nvml {
            if let Some(t) = n.temp.map(|t| t as f32) {
                if watch(format!("gpu_hot{i}"), t >= set.alert_gpu_c, t < set.alert_gpu_c - 4.0, 30.0) {
                    let slows = n.temp_slowdown.map(|s| format!(" It slows itself down from {}.", fmt_temp(s as f32, 0))).unwrap_or_default();
                    out.push(entry(now, "gpu_hot", Level::Warn, "GPU too hot", format!("{name} is at {}, your limit is {}.{slows}", fmt_temp(t, 0), fmt_temp(set.alert_gpu_c, 0))));
                }
            }
        }
    }
    if let Some(t) = snap.cpu.temp_c {
        if watch("cpu_hot".to_owned(), t >= set.alert_cpu_c, t < set.alert_cpu_c - 4.0, 60.0) {
            out.push(entry(now, "cpu_hot", Level::Warn, "Processor too hot", format!("{} for a minute, your limit is {}. Check the fan and the air vents.", fmt_temp(t, 0), fmt_temp(set.alert_cpu_c, 0))));
        }
    }
    let ram = snap.mem.load_pct;
    if watch("ram".to_owned(), ram >= set.alert_ram_pct, ram < set.alert_ram_pct - 3.0, 60.0) {
        let mut top: Vec<_> = snap.processes.iter().filter(|p| p.pid > 4).collect();
        top.sort_by(|a, b| b.ws_private.cmp(&a.ws_private));
        let top: Vec<String> = top.iter().take(2).map(|p| format!("{} {}", p.name, fmt_bytes(p.ws_private))).collect();
        out.push(entry(now, "ram", Level::Warn, "Memory nearly full", format!("{ram:.0} % of the memory is in use. Biggest: {}.", top.join(", "))));
    }

    for v in &snap.volumes {
        let (Some(free_mb), true) = (v.free_mb, win::is_volume(&v.name)) else { continue };
        let free = free_mb / 1024.0;
        let limit = set.alert_disk_gb as f64;
        if watch(format!("disk{}", v.name), free < limit, free > limit * 1.15 + 0.5, 20.0) {
            let title = format!("Drive {} is nearly full", v.name);
            let lately = told_lately(&title, 86_400.0);
            let mut e = entry(now, "disk_low", Level::Warn, title, format!("{free:.1} GB left, your limit is {limit:.0} GB. The Clean tab shows what can go."));
            e.told = !lately;
            if e.told {
                out.push(e);
            }
        }
    }

    if set.ping_enabled {
        if let Some(q) = snap.net_quality.iter().find(|q| q.label == "internet") {
            let answer = q.last_ms.is_some();
            st.internet_seen |= answer;
            // a network that never lets a ping through is not an outage
            if st.internet_seen && q.sent >= 3 {
                let down_since = st.watches.get("net").filter(|w| w.told).and_then(|w| w.since);
                if st.watches.entry("net".to_owned()).or_default().check(!answer, answer, set.alert_net_secs as f64, now) {
                    out.push(entry(now, "net_down", Level::Warn, "Internet connection lost", format!("No answer from {} for {:.0} seconds.", q.target, set.alert_net_secs)));
                } else if let (Some(since), true) = (down_since, answer) {
                    out.push(entry(now, "net_down", Level::Good, "Internet is back", format!("It was gone for {}.", spell(now - since))));
                }
            }
        }
    }

    for d in &snap.disks {
        let Some(h) = &d.health else { continue };
        let Some(n) = &h.nvme else { continue };
        let problem = if n.critical_warning != 0 {
            Some(format!("The drive has raised its critical-warning flag (code {}). Make a backup now.", n.critical_warning))
        } else if n.spare_threshold > 0 && n.available_spare <= n.spare_threshold {
            Some(format!("Only {} % of the spare blocks are left. Make a backup and plan a new drive.", n.available_spare))
        } else if n.percentage_used >= 100 {
            Some(format!("It has used {} % of the writing its maker promises. It may go on for long, but have a backup.", n.percentage_used))
        } else {
            None
        };
        let title = format!("{} reports a problem", if h.model.is_empty() { "A drive" } else { h.model.trim() });
        if st.watches.entry(format!("drive{}", h.index)).or_default().check(problem.is_some(), problem.is_none(), 0.0, now) {
            let lately = st.log.iter().take_while(|e| now - e.t < 7.0 * 86_400.0).any(|e| e.told && e.title == title);
            if !lately {
                out.push(entry(now, "drive_health", Level::Bad, title, problem.unwrap_or_default()));
            }
        }
    }

    let on_battery = snap.power.ac_online == Some(false) && snap.power.battery_present;
    let left = snap.power.battery_pct.unwrap_or(100);
    let rest = snap.power.battery_life_s.filter(|s| (60..86_400).contains(s)).map(|s| format!(", about {} left", spell(s as f64))).unwrap_or_default();
    if st.watches.entry("unplugged".to_owned()).or_default().check(on_battery && training_active, !on_battery, 10.0, now) {
        out.push(entry(now, "power", Level::Warn, "A GPU job is running on battery", format!("The charger is off (battery {left} %{rest}). The GPU is slower on battery and the run dies when it is empty.")));
    }
    if st.watches.entry("battery".to_owned()).or_default().check(on_battery && training_active && left <= 15, !on_battery, 0.0, now) {
        out.push(entry(now, "power", Level::Bad, "Battery almost empty during a GPU job", format!("{left} %{rest}. Plug the charger in now to save the run.")));
    }
}

// ---- telling the user -----------------------------------------------------------------

/// Hours (local) in which no sound is made.
fn is_quiet(now: f64, utc_offset: i64, from: u32, to: u32) -> bool {
    let hour = when::civil(now, utc_offset).hour;
    match from.cmp(&to) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => (from..to).contains(&hour),
        std::cmp::Ordering::Greater => hour >= from || hour < to,
    }
}

struct Failure {
    text: String,
    /// Worth another try later (no internet, too many messages).
    again: bool,
}

/// Address and body of the message for a phone service.
fn letter(channel: Channel, set: &UserSettings, title: &str, text: &str, level: Level) -> Result<(String, String), String> {
    match channel {
        Channel::Ntfy => {
            if set.ntfy_topic.trim().is_empty() {
                return Err("no topic chosen yet".to_owned());
            }
            let (tag, priority) = match level {
                Level::Good => ("white_check_mark", 3),
                Level::Info => ("information_source", 3),
                Level::Warn => ("warning", 4),
                Level::Bad => ("rotating_light", 4),
            };
            let body = format!("{{\"topic\":{},\"title\":{},\"message\":{},\"priority\":{priority},\"tags\":[\"{tag}\"]}}", json_string(set.ntfy_topic.trim()), json_string(title), json_string(text));
            Ok((format!("{}/", set.ntfy_server.trim().trim_end_matches('/')), body))
        }
        Channel::Telegram => {
            let token = set.telegram_token.trim();
            if !valid_token(token) {
                return Err("the bot token is missing or incomplete".to_owned());
            }
            if set.telegram_chat.trim().is_empty() {
                return Err("no chat yet: press \"Find my chat\"".to_owned());
            }
            let body = format!("{{\"chat_id\":{},\"text\":{}}}", json_string(set.telegram_chat.trim()), json_string(&format!("{title}\n{text}")));
            Ok((format!("https://api.telegram.org/bot{token}/sendMessage"), body))
        }
        Channel::Discord => {
            let url = set.discord_url.trim();
            let known = ["https://discord.com/api/webhooks/", "https://discordapp.com/api/webhooks/", "https://ptb.discord.com/api/webhooks/", "https://canary.discord.com/api/webhooks/"];
            if !known.iter().any(|k| url.starts_with(k)) {
                return Err("this is not a Discord webhook address".to_owned());
            }
            let body = format!("{{\"username\":\"Pulse\",\"content\":{},\"allowed_mentions\":{{\"parse\":[]}}}}", json_string(&format!("**{title}**\n{text}")));
            Ok((url.to_owned(), body))
        }
        Channel::Windows | Channel::Sound => Err(String::new()),
    }
}

fn valid_token(token: &str) -> bool {
    token.split_once(':').map(|(bot, key)| bot.len() >= 6 && bot.bytes().all(|b| b.is_ascii_digit()) && key.len() >= 20 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).unwrap_or(false)
}

fn phone(channel: Channel, set: &UserSettings, e: &Entry, now: f64, utc_offset: i64) -> Result<(), Failure> {
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    // a message that had to wait says when it happened
    let late = if now - e.t > 90.0 { format!(" ({})", when::time(e.t, utc_offset)) } else { String::new() };
    let text = format!("{}{late}\n{host}", e.text);
    let (url, body) = letter(channel, set, &e.title, &text, e.level).map_err(|text| Failure { text, again: false })?;
    let reply = http::post_json(&url, &body).map_err(|text| Failure { text, again: true })?;
    if (200..300).contains(&reply.status) {
        return Ok(());
    }
    let said = ["description", "error", "message"].iter().find_map(|k| http::json_field(&reply.body, k)).unwrap_or_else(|| "no reason given".to_owned());
    Err(Failure { text: format!("refused: {said} ({})", reply.status), again: reply.status == 429 || reply.status >= 500 })
}

fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Own thread: sounds take a second and the internet may take long or be gone.
fn courier(inbox: Receiver<Job>, hub: Hub) {
    const GIVE_UP_S: f64 = 3600.0;
    let utc_offset = crate::sources::win::local_utc_offset_seconds();
    let mut waiting: Vec<(Channel, Entry)> = Vec::new();
    let note = |channel: Channel, change: &dyn Fn(&mut Delivery)| {
        if let Ok(mut st) = hub.lock() {
            change(st.channels.entry(channel).or_default());
        }
        if let Some(services) = crate::engine::get() {
            services.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    };
    loop {
        let job = if waiting.is_empty() {
            match inbox.recv() {
                Ok(job) => Some(job),
                Err(_) => return,
            }
        } else {
            match inbox.recv_timeout(Duration::from_secs(60)) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        let set = crate::engine::settings();
        let mut post: Vec<(Channel, Entry)> = Vec::new();
        if let Some(job) = job {
            let wanted = |channel: Channel| match job.only {
                Some(only) => only == channel,
                None => match channel {
                    Channel::Windows => set.alert_notify,
                    Channel::Sound => set.alert_sound != "off" && !is_quiet(unix_now(), utc_offset, set.alert_quiet_from, set.alert_quiet_to),
                    Channel::Ntfy => set.ntfy_on,
                    Channel::Telegram => set.telegram_on,
                    Channel::Discord => set.discord_on,
                },
            };
            if wanted(Channel::Windows) {
                crate::tray::notify(&job.entry.title, &job.entry.text, job.entry.level);
                note(Channel::Windows, &|d| *d = Delivery { at: unix_now(), result: Some(Ok(())), ..Default::default() });
            }
            if wanted(Channel::Sound) {
                let kind = if set.alert_sound == "off" { "chime" } else { set.alert_sound.as_str() };
                let played = crate::chime::play(kind, job.entry.level, set.alert_volume);
                let result = if played { Ok(()) } else { Err(here!("Windows could not play the sound").to_owned()) };
                note(Channel::Sound, &|d| *d = Delivery { at: unix_now(), result: Some(result.clone()), ..Default::default() });
            }
            post.extend([Channel::Ntfy, Channel::Telegram, Channel::Discord].into_iter().filter(|c| wanted(*c)).map(|c| (c, job.entry.clone())));
        }
        // older messages first; a new one goes behind those of the same service
        let mut all = std::mem::take(&mut waiting);
        all.append(&mut post);
        for channel in [Channel::Ntfy, Channel::Telegram, Channel::Discord] {
            let mine: Vec<&Entry> = all.iter().filter(|(c, _)| *c == channel).map(|(_, e)| e).collect();
            if mine.is_empty() {
                continue;
            }
            note(channel, &|d| d.sending = true);
            let mut kept = Vec::new();
            let mut last: Result<(), String> = Ok(());
            for (i, e) in mine.iter().enumerate() {
                match phone(channel, &set, e, unix_now(), utc_offset) {
                    Ok(()) => last = Ok(()),
                    Err(f) if f.again => {
                        last = Err(f.text);
                        kept.extend(mine[i..].iter().filter(|e| e.rule != "test" && unix_now() - e.t < GIVE_UP_S).map(|e| (*e).clone()));
                        break;
                    }
                    Err(f) => last = Err(f.text),
                }
            }
            let count = kept.len();
            note(channel, &|d| *d = Delivery { at: unix_now(), result: Some(last.clone()), sending: false, waiting: count });
            waiting.extend(kept.into_iter().map(|e| (channel, e)));
        }
    }
}

/// Asks Telegram who wrote to the bot last: that is the chat the messages go to.
pub fn find_telegram_chat(hub: &Hub, token: &str) {
    let hub = Arc::clone(hub);
    let token = token.trim().to_owned();
    if let Ok(mut st) = hub.lock() {
        st.telegram_chat = None;
        st.channels.entry(Channel::Telegram).or_default().sending = true;
    }
    let _ = std::thread::Builder::new().name("telegram".to_owned()).spawn(move || {
        let found = if !valid_token(&token) {
            Err("the bot token is missing or incomplete".to_owned())
        } else {
            match http::post_json(&format!("https://api.telegram.org/bot{token}/getUpdates"), "{\"limit\":100}") {
                Ok(reply) if reply.status == 200 => last_chat(&reply.body).ok_or_else(|| "nobody wrote to the bot yet: open it in Telegram, press Start, then try again".to_owned()),
                Ok(reply) => Err(http::json_field(&reply.body, "description").unwrap_or_else(|| format!("refused ({})", reply.status))),
                Err(e) => Err(e),
            }
        };
        if let Ok(mut st) = hub.lock() {
            st.channels.entry(Channel::Telegram).or_default().sending = false;
            st.telegram_chat = Some(found);
        }
        if let Some(services) = crate::engine::get() {
            services.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    });
}

/// Number of the last `"chat":{"id":…` in the answer.
fn last_chat(body: &str) -> Option<String> {
    let at = body.rfind("\"chat\":{\"id\":")? + "\"chat\":{\"id\":".len();
    let number: String = body[at..].chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    (!number.is_empty()).then_some(number)
}

/// A name nobody guesses: whoever knows the topic can read the messages.
pub fn random_topic() -> String {
    use std::hash::{BuildHasher, Hasher};
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bits = std::collections::hash_map::RandomState::new().build_hasher().finish();
    let mut name = String::from("pulse-");
    for _ in 0..12 {
        name.push(LETTERS[(bits & 31) as usize] as char);
        bits >>= 5;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{GpuSample, NvmlSample, VolumeSample};

    const DRIVE: &str = if cfg!(windows) { "C:" } else { "/" };
    use crate::sources::ping::ProbeStats;

    #[test]
    fn rules_of_a_newer_version_are_on() {
        let on = |keys: &[&str], known: Option<&str>| with_new_rules(keys.iter().map(|key| key.to_string()).collect(), known);
        // settings of 0.5, in which the user had switched all but one off
        assert_eq!(on(&["ram"], None), ["ram", "plan", "clean_done"]);
        // switched off since: stays off
        let known = default_rules().join(",");
        assert_eq!(on(&["ram"], Some(&known)), ["ram"]);
    }

    #[test]
    fn holds_tells_once_and_arms_again() {
        let mut w = Watch::default();
        assert!(!w.check(true, false, 30.0, 100.0));
        assert!(!w.check(false, false, 30.0, 110.0)); // below the limit: starts over
        assert!(!w.check(true, false, 30.0, 120.0));
        assert!(!w.check(true, false, 30.0, 149.0));
        assert!(w.check(true, false, 30.0, 150.0));
        assert!(!w.check(true, false, 30.0, 400.0));
        w.check(false, true, 30.0, 410.0);
        // again within ten minutes: keeps quiet until the pause is over
        assert!(!w.check(true, false, 30.0, 420.0));
        assert!(!w.check(true, false, 30.0, 460.0));
        assert!(w.check(true, false, 30.0, 751.0));
    }

    fn sample(t: f64) -> Snapshot {
        let mut snap = Snapshot { t_unix: t, ..Default::default() };
        let nvml = NvmlSample { mem_used: Some(4050 << 20), mem_total: 4096 << 20, temp: Some(70), ..Default::default() };
        snap.gpus.push(GpuSample { name: "NVIDIA T1200 Laptop GPU".into(), nvml: Some(nvml), dedicated_total: 4096 << 20, ..Default::default() });
        snap.volumes = vec![
            VolumeSample { name: DRIVE.into(), free_pct: Some(5.0), free_mb: Some(3000.0) },
            VolumeSample { name: "HarddiskVolume1".into(), free_pct: Some(5.0), free_mb: Some(30.0) },
        ];
        snap.net_quality.push(ProbeStats { label: "internet".into(), target: "1.1.1.1".into(), last_ms: Some(20.0), sent: 30, ..Default::default() });
        snap
    }

    #[test]
    fn values_over_their_limits() {
        let set = UserSettings::default();
        let mut st = State::default();
        let mut out = Vec::new();
        for t in 0..70 {
            evaluate(&mut st, &sample(1000.0 + t as f64), &set, false, &mut out);
        }
        let rules: Vec<&str> = out.iter().map(|e| e.rule.as_str()).collect();
        assert_eq!(rules, ["disk_low", "vram"]);
        assert!(out[0].title.contains(DRIVE) && out[0].text.contains("2.9 GB"), "{:?}", out[0]);
        assert!(out[1].text.contains("(99 %)"), "{:?}", out[1]);
    }

    #[test]
    fn internet_lost_and_back() {
        let set = UserSettings::default();
        let mut st = State::default();
        let mut out = Vec::new();
        for t in 0..400 {
            let mut snap = sample(1000.0 + t as f64);
            snap.gpus.clear();
            snap.volumes.clear();
            if (10..300).contains(&t) {
                snap.net_quality[0].last_ms = None;
            }
            evaluate(&mut st, &snap, &set, false, &mut out);
        }
        let titles: Vec<&str> = out.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["Internet connection lost", "Internet is back"]);
        assert_eq!(out[1].text, "It was gone for 5 min.");
        // a network that swallows pings from the start is no outage
        let mut st = State::default();
        out.clear();
        for t in 0..100 {
            let mut snap = sample(1000.0 + t as f64);
            snap.gpus.clear();
            snap.volumes.clear();
            snap.net_quality[0].last_ms = None;
            evaluate(&mut st, &snap, &set, false, &mut out);
        }
        assert!(out.is_empty());
    }

    #[test]
    fn battery_only_matters_during_a_job() {
        let set = UserSettings::default();
        let run = |training: bool| {
            let mut st = State::default();
            let mut out = Vec::new();
            for t in 0..60 {
                let mut snap = Snapshot { t_unix: 1000.0 + t as f64, ..Default::default() };
                snap.power.ac_online = Some(false);
                snap.power.battery_present = true;
                snap.power.battery_pct = Some(if t < 30 { 40 } else { 14 });
                evaluate(&mut st, &snap, &set, training, &mut out);
            }
            out.iter().map(|e| e.level).collect::<Vec<_>>()
        };
        assert_eq!(run(true), [Level::Warn, Level::Bad]);
        assert!(run(false).is_empty());
    }

    #[test]
    fn a_script_with_several_jobs() {
        let job = |start: f64, end: f64, outcome| Record { title: "train.py".into(), launcher: "night_run.py".into(), started: start, ended: end, outcome, energy_wh: 20.0, ..Default::default() };
        let e = script_over(&[job(0.0, 1800.0, Outcome::Finished), job(2000.0, 3800.0, Outcome::Failed)], 7200.0);
        assert_eq!((e.title.as_str(), e.level, e.told), ("night_run.py is done", Level::Warn, true));
        assert_eq!(e.text, "2 GPU jobs in 2 h 00 min, 60 min of it on the GPU, 40 Wh. 1 of them ended with an error.");
    }

    #[test]
    fn quiet_hours_over_midnight() {
        let at = |hour: f64| hour * 3600.0;
        assert!(is_quiet(at(23.5), 0, 22, 7) && is_quiet(at(3.0), 0, 22, 7) && !is_quiet(at(12.0), 0, 22, 7));
        assert!(is_quiet(at(13.0), 0, 12, 14) && !is_quiet(at(14.0), 0, 12, 14));
        assert!(!is_quiet(at(3.0), 0, 0, 0));
    }

    #[test]
    fn letters_for_the_phone() {
        let mut set = UserSettings { ntfy_topic: "pulse-abc".into(), ..Default::default() };
        let (url, body) = letter(Channel::Ntfy, &set, "Done \"now\"", "a\nb", Level::Good).unwrap();
        assert_eq!(url, "https://ntfy.sh/");
        assert_eq!(body, r#"{"topic":"pulse-abc","title":"Done \"now\"","message":"a\nb","priority":3,"tags":["white_check_mark"]}"#);
        assert!(letter(Channel::Telegram, &set, "", "", Level::Good).is_err());
        set.telegram_token = "1234567890:AAExampleExampleExampleExample_-1".into();
        assert!(letter(Channel::Telegram, &set, "", "", Level::Good).unwrap_err().contains("Find my chat"));
        set.telegram_chat = "-10042".into();
        assert!(letter(Channel::Telegram, &set, "T", "x", Level::Bad).unwrap().1.contains(r#""chat_id":"-10042","text":"T\nx""#));
        set.discord_url = "https://example.com/api/webhooks/1/2".into();
        assert!(letter(Channel::Discord, &set, "T", "x", Level::Bad).is_err());
        assert_eq!(last_chat(r#"{"ok":true,"result":[{"message":{"chat":{"id":77,"type":"private"}}},{"message":{"chat":{"id":-91}}}]}"#).as_deref(), Some("-91"));
        assert_eq!(last_chat(r#"{"ok":true,"result":[]}"#), None);
        assert!(random_topic().len() == 18 && random_topic() != random_topic());
    }

    #[test]
    fn log_lines() {
        let e = Entry { t: 1_766_480_000.0, rule: "vram".into(), level: Level::Warn, title: "GPU memory\tnearly full".into(), text: "line one\nline two".into(), told: true };
        let back = read_line(write_line(&e).trim_end_matches('\n')).unwrap();
        assert_eq!((back.title.as_str(), back.text.as_str(), back.level, back.told), ("GPU memory nearly full", "line one · line two", Level::Warn, true));
        let keys: HashSet<&str> = RULES.iter().map(|r| r.key).collect();
        assert_eq!(keys.len(), RULES.len());
    }
}
