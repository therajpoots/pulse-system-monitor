//! How long this PC took to start, every time, and which programs held it up. Windows writes the times
//! down by itself and lets everybody read them. What the programs needed in the first three minutes
//! Pulse writes down itself when it starts with Windows. A longer look of Windows' own needs an
//! administrator and is only taken when somebody asks for it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::sources::eventlog::{self, Raw, Want};
use crate::sources::startup;
use crate::sources::win::{self, ProcRow};
use crate::when;

/// So many days are read.
pub const DAYS: f64 = 60.0;
const DAY_S: f64 = 86_400.0;
/// Longer than this no start lasts, not even with a long wait for the password.
const LONGEST_S: f64 = 1800.0;
const MOST: usize = 8_000;

/// One program that Windows started for the user.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub name: String,
    /// The file name and what stands behind it, as the log has it.
    pub command: String,
    pub from: f64,
    /// So many seconds passed before Windows could go on with the next one.
    pub held: f32,
}

/// What a program needed in the first minutes, measured by Pulse.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Need {
    pub name: String,
    pub cpu_s: f32,
    pub read: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Start {
    /// Windows began to load, or woke up its saved core ("fast startup").
    pub begun: f64,
    pub fast: bool,
    /// The place for the password was there.
    pub welcome: Option<f64>,
    /// Somebody signed in.
    pub entered: Option<f64>,
    pub desktop: Option<f64>,
    /// The last program of the user was started.
    pub ready: Option<f64>,
    pub programs: Vec<Program>,
    pub needs: Vec<Need>,
}

/// The parts of a start, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Windows,
    /// For the person at the PC; it does not count.
    Waiting,
    SigningIn,
    Programs,
}

impl Start {
    /// The parts with their beginning and end.
    pub fn parts(&self) -> Vec<(Part, f64, f64)> {
        let mut out = Vec::new();
        let mut at = self.begun;
        let mut add = |part: Part, until: Option<f64>| {
            if let Some(until) = until.filter(|until| *until >= at) {
                out.push((part, at, until));
                at = until;
            }
        };
        add(Part::Windows, self.welcome.or(self.entered));
        if self.welcome.is_some() {
            add(Part::Waiting, self.entered);
        }
        add(Part::SigningIn, self.desktop);
        add(Part::Programs, self.ready);
        out
    }

    pub fn seconds_of(&self, part: Part) -> f32 {
        self.parts().iter().filter(|(which, ..)| *which == part).map(|(_, from, to)| (to - from) as f32).sum()
    }

    /// Until it can be used, without the time it waited for somebody.
    pub fn seconds(&self) -> f32 {
        self.parts().iter().filter(|(part, ..)| *part != Part::Waiting).map(|(_, from, to)| (to - from) as f32).sum()
    }

    pub fn slowest(&self) -> Option<&Program> {
        self.programs.iter().filter(|program| program.held >= 1.0).max_by(|a, b| a.held.total_cmp(&b.held))
    }

    pub fn end(&self) -> f64 {
        self.parts().last().map_or(self.begun, |(.., to)| *to)
    }
}

/// A program over the last starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Usual {
    pub name: String,
    pub command: String,
    pub times: usize,
    pub average: f32,
    pub most: f32,
    /// Processor seconds in the first minutes of the last start that was measured.
    pub cpu_s: Option<f32>,
    pub read: Option<u64>,
    /// From its entry in the list of what starts with Windows, when it still has one.
    pub publisher: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub read_at: f64,
    /// The newest first.
    pub starts: Vec<Start>,
    pub programs: Vec<Usual>,
    /// Seconds the firmware needed before Windows came into play, at the last start.
    pub firmware_s: Option<f32>,
    pub error: Option<String>,
    pub slow: Vec<Slow>,
}

impl Report {
    /// The middle one of the last starts.
    pub fn usual(&self) -> Option<f32> {
        let mut seconds: Vec<f32> = self.starts.iter().take(10).filter(|start| start.desktop.is_some()).map(Start::seconds).collect();
        seconds.sort_by(f32::total_cmp);
        seconds.get(seconds.len() / 2).copied()
    }
}

// ---- from the logs ------------------------------------------------------------------------

const SHELL: &str = "Microsoft-Windows-Shell-Core";
const WINLOGON: &str = "Microsoft-Windows-Winlogon";

const fn want(source: &'static str, ids: &'static [u32]) -> Want {
    Want { source, ids, also: "" }
}

fn read_logs() -> (Vec<Raw>, Option<String>) {
    let asked: [(&str, &[Want]); 4] = [
        ("System", &[want("Microsoft-Windows-Kernel-Boot", &[27])]),
        ("Microsoft-Windows-Winlogon/Operational", &[want(WINLOGON, &[1, 811])]),
        ("Microsoft-Windows-User Profile Service/Operational", &[want("Microsoft-Windows-User Profiles Service", &[1])]),
        ("Microsoft-Windows-Shell-Core/Operational", &[want(SHELL, &[9649, 9706, 9707, 9708])]),
    ];
    let mut all = Vec::new();
    let mut error = None;
    for (log, wants) in asked {
        match eventlog::read(log, wants, DAYS * DAY_S, MOST) {
            Ok(found) => all.extend(found),
            Err(why) => error = Some(why),
        }
    }
    all.sort_by(|a, b| a.t.total_cmp(&b.t).then(a.record.cmp(&b.record)));
    (all, error)
}

/// "Discord.exe" --processStart Discord.exe -> Discord. The log keeps only the name of the file.
fn name_of(command: &str) -> String {
    let started = command.split_once("--processStart ").map(|(_, rest)| rest.split(' ').next().unwrap_or("").trim_matches('"'));
    let file = started.unwrap_or_else(|| command.split('"').find(|part| !part.trim().is_empty()).unwrap_or(command)).trim();
    // without quotes the options stand right behind the name
    let lower = file.to_ascii_lowercase();
    let file = lower.find(".exe").map_or(file, |at| &file[..at]);
    file.rsplit(['\\', '/']).next().unwrap_or(file).to_owned()
}

/// Puts the entries of all logs, the oldest first, together to starts, the newest first.
fn assemble(events: &[Raw]) -> Vec<Start> {
    let is = |event: &Raw, source: &str, id: u32| event.id == id && event.source == source;
    let mut starts: Vec<Start> = Vec::new();
    let mut open: Vec<Program> = Vec::new();
    for event in events {
        if is(event, "Microsoft-Windows-Kernel-Boot", 27) {
            let kind = event.data.iter().map(|(_, text)| eventlog::number(text)).next().unwrap_or(9);
            // 2 is waking up from hibernation: nothing starts anew
            if kind < 2 {
                starts.push(Start { begun: event.t, fast: kind == 1, ..Start::default() });
                open.clear();
            }
            continue;
        }
        let Some(start) = starts.last_mut().filter(|start| event.t - start.begun < LONGEST_S) else { continue };
        if is(event, WINLOGON, 811) && event.get("Event") == "0" {
            start.welcome.get_or_insert(event.t);
        } else if is(event, WINLOGON, 1) && start.desktop.is_none() {
            // after a wrong password there is another one
            start.entered = Some(event.t);
        } else if event.id == 1 && start.desktop.is_none() {
            start.entered.get_or_insert(event.t);
        } else if event.source == SHELL {
            match event.id {
                9649 if matches!(event.get("psz"), "AfterDesktopSwitch" | "ImmersiveShellAndTaskbar") => {
                    // the first of the two is only a way for older versions of Windows
                    if start.programs.is_empty() || start.desktop.is_none() {
                        start.desktop = Some(event.t);
                    }
                }
                9707 => open.push(Program { name: name_of(event.get("Command")), command: event.get("Command").to_owned(), from: event.t, held: 0.0 }),
                9708 => {
                    if let Some(at) = open.iter().rposition(|program| program.command == event.get("Command")) {
                        let mut program = open.remove(at);
                        program.held = (event.t - program.from) as f32;
                        start.programs.push(program);
                        start.ready = Some(event.t);
                    }
                }
                9706 if !start.programs.is_empty() => start.ready = Some(event.t),
                _ => {}
            }
        }
    }
    // somebody who signs in much later, or an updater in between, belongs to no start
    for start in &mut starts {
        if start.ready.zip(start.desktop).is_some_and(|(ready, desktop)| ready < desktop) {
            start.ready = start.desktop;
        }
    }
    starts.reverse();
    starts
}

/// The programs of the last starts, the slowest first.
fn usual(starts: &[Start], entries: &[startup::Item]) -> Vec<Usual> {
    const LAST: usize = 10;
    let mut found: Vec<Usual> = Vec::new();
    for start in starts.iter().take(LAST) {
        // a program that is started twice counts once, with both times
        let mut held: HashMap<&str, (&Program, f32)> = HashMap::new();
        for program in &start.programs {
            held.entry(&program.name).or_insert((program, 0.0)).1 += program.held;
        }
        for (name, (program, seconds)) in held {
            let need = start.needs.iter().find(|need| need.name.eq_ignore_ascii_case(name));
            match found.iter_mut().find(|known| known.name.eq_ignore_ascii_case(name)) {
                Some(known) => {
                    known.average += seconds;
                    known.most = known.most.max(seconds);
                    known.times += 1;
                    known.cpu_s = known.cpu_s.or(need.map(|need| need.cpu_s));
                    known.read = known.read.or(need.map(|need| need.read));
                }
                None => found.push(Usual {
                    name: name.to_owned(),
                    command: program.command.clone(),
                    times: 1,
                    average: seconds,
                    most: seconds,
                    cpu_s: need.map(|need| need.cpu_s),
                    read: need.map(|need| need.read),
                    publisher: String::new(),
                    path: String::new(),
                }),
            }
        }
    }
    for program in &mut found {
        program.average /= program.times as f32;
        let file = format!("{}.exe", program.name).to_lowercase();
        let entry = entries.iter().find(|item| item.command.to_lowercase().contains(&file) || item.path.to_lowercase().ends_with(&format!("\\{file}")));
        if let Some(entry) = entry {
            program.publisher.clone_from(&entry.publisher);
            program.path.clone_from(&entry.path);
        }
    }
    found.sort_by(|a, b| b.average.total_cmp(&a.average).then_with(|| a.name.cmp(&b.name)));
    found
}

/// Seconds the firmware needed, from the note Windows keeps about the last start.
#[cfg(windows)]
fn firmware_seconds() -> Option<f32> {
    use crate::sources::reg::{Key, MACHINE};
    let key = Key::read(MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Power")?;
    key.number("FwPOSTTime").filter(|ms| (1..600_000).contains(ms)).map(|ms| ms as f32 / 1000.0)
}

#[cfg(not(windows))]
fn firmware_seconds() -> Option<f32> {
    None
}

pub fn read(now: f64) -> Report {
    let (events, error) = read_logs();
    let mut starts = assemble(&events);
    let measured = std::fs::read_to_string(needs_file()).unwrap_or_default();
    for (begun, needs) in parse_needs(&measured) {
        if let Some(start) = starts.iter_mut().find(|start| (start.begun - begun).abs() < 120.0) {
            start.needs = needs;
        }
    }
    let programs = usual(&starts, &startup::list());
    let slow = std::fs::read_to_string(slow_file()).map(|text| parse_slow(&text)).unwrap_or_default();
    Report { read_at: now, starts, programs, firmware_s: firmware_seconds(), error, slow }
}

// ---- what the programs needed ---------------------------------------------------------------

/// So long after somebody signed in it is written down.
const MEASURE_S: std::ops::Range<f64> = 175.0..600.0;

fn needs_file() -> PathBuf {
    crate::settings::data_dir().join("starts.txt")
}

/// Everything that runs has run since the start, so its sums are what it needed for it.
fn needs(table: &[ProcRow], signed_in: f64) -> Vec<Need> {
    const PARTS: [&str; 5] = ["Idle", "System", "Registry", "Memory Compression", "Secure System"];
    let mut found: Vec<Need> = Vec::new();
    for row in table.iter().filter(|row| row.pid > 4 && !PARTS.contains(&row.name.as_str()) && row.created_unix > signed_in - 5.0) {
        let cpu_s = row.cpu_100ns as f32 / 1e7;
        match found.iter_mut().find(|need| need.name == row.name) {
            Some(need) => {
                need.cpu_s += cpu_s;
                need.read += row.read_bytes;
            }
            None => found.push(Need { name: row.name.clone(), cpu_s, read: row.read_bytes }),
        }
    }
    found.retain(|need| need.cpu_s >= 0.2 || need.read >= 10 << 20);
    found.sort_by(|a, b| b.cpu_s.total_cmp(&a.cpu_s));
    found.truncate(30);
    found
}

fn needs_text(begun: f64, needs: &[Need]) -> String {
    let mut text = format!("S\t{begun:.0}\n");
    for need in needs {
        text += &format!("P\t{:.2}\t{}\t{}\n", need.cpu_s, need.read, need.name.replace('\t', " "));
    }
    text
}

fn parse_needs(text: &str) -> Vec<(f64, Vec<Need>)> {
    let mut out: Vec<(f64, Vec<Need>)> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.splitn(4, '\t').collect();
        match parts[..] {
            ["S", begun] => out.extend(begun.parse().ok().map(|begun| (begun, Vec::new()))),
            ["P", cpu, read, name] => {
                if let (Some((_, needs)), Ok(cpu_s), Ok(read)) = (out.last_mut(), cpu.parse(), read.parse()) {
                    needs.push(Need { name: name.to_owned(), cpu_s, read });
                }
            }
            _ => {}
        }
    }
    out
}

/// Writes down once per start what the programs needed, when Pulse runs early enough.
#[derive(Default)]
pub struct Keeper {
    done: bool,
}

impl Keeper {
    pub fn tick(&mut self, now: f64) {
        if self.done || !eventlog::AVAILABLE {
            return;
        }
        let begun = now - win::uptime_seconds();
        if now - begun > LONGEST_S {
            self.done = true;
            return;
        }
        let table = win::process_table(&mut Vec::new());
        // the desktop is there since somebody signed in
        let Some(signed_in) = table.iter().filter(|row| row.name.eq_ignore_ascii_case("explorer")).map(|row| row.created_unix).min_by(f64::total_cmp) else { return };
        let since = now - signed_in;
        if since < MEASURE_S.start {
            return;
        }
        self.done = true;
        if since < MEASURE_S.end {
            let before = std::fs::read_to_string(needs_file()).unwrap_or_default();
            let mut kept = parse_needs(&before);
            if kept.iter().any(|(known, _)| (known - begun).abs() < 120.0) {
                return;
            }
            kept.push((begun, needs(&table, signed_in)));
            let first = kept.len().saturating_sub(30);
            let text: String = kept[first..].iter().map(|(begun, needs)| needs_text(*begun, needs)).collect();
            let _ = std::fs::create_dir_all(crate::settings::data_dir());
            let _ = std::fs::write(needs_file(), text);
        }
    }
}

// ---- the longer look of Windows -------------------------------------------------------------

/// Something Windows itself found slow at a start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slow {
    pub t: f64,
    /// "program", "driver", "service" or "device"; "start" for the whole of it.
    pub kind: String,
    pub name: String,
    pub file: String,
    /// Milliseconds it took, and how many more than usual.
    pub ms: u64,
    pub more: u64,
}

fn slow_file() -> PathBuf {
    crate::settings::data_dir().join("slow-starts.txt")
}

/// Run by the helper with the rights of an administrator: the log says it to nobody else.
pub fn write_slow() -> Result<(), u32> {
    let ids: &[u32] = &[100, 101, 102, 103, 106, 107, 108, 109, 110];
    let wants = [want("Microsoft-Windows-Diagnostics-Performance", ids)];
    let found = eventlog::read("Microsoft-Windows-Diagnostics-Performance/Operational", &wants, DAYS * DAY_S, 2_000).map_err(|_| 5u32)?;
    let clean = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    let mut text = String::new();
    for raw in &found {
        let kind = match raw.id {
            100 => "start",
            101 => "program",
            102 => "driver",
            103 => "service",
            109 => "device",
            _ => "part of Windows",
        };
        let (ms, more) = if raw.id == 100 { (raw.number("BootTime"), raw.number("BootPostBootTime")) } else { (raw.number("TotalTime"), raw.number("DegradationTime")) };
        let friendly = raw.get("FriendlyName").trim();
        let name = if friendly.is_empty() { raw.get("Name") } else { friendly };
        text += &format!("{:.0}\t{kind}\t{ms}\t{more}\t{}\t{}\n", raw.t, clean(name), clean(raw.get("Path")));
    }
    std::fs::create_dir_all(crate::settings::data_dir()).map_err(|e| e.raw_os_error().unwrap_or(5) as u32)?;
    std::fs::write(slow_file(), text).map_err(|e| e.raw_os_error().unwrap_or(5) as u32)
}

fn parse_slow(text: &str) -> Vec<Slow> {
    let line = |line: &str| {
        let parts: Vec<&str> = line.split('\t').collect();
        let [t, kind, ms, more, name, file] = parts[..] else { return None };
        Some(Slow { t: t.parse().ok()?, kind: kind.to_owned(), name: name.to_owned(), file: file.to_owned(), ms: ms.parse().ok()?, more: more.parse().ok()? })
    };
    text.lines().filter_map(line).collect()
}

// ---- for the page ---------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub report: Option<Arc<Report>>,
    pub reading: bool,
}

pub type Hub = Arc<Mutex<State>>;

/// Reads everything on a thread of its own, unless that is going on already.
pub fn refresh(hub: &Hub, ctx: &egui::Context) {
    let Ok(mut state) = hub.lock() else { return };
    if state.reading {
        return;
    }
    let (shared, ctx) = (Arc::clone(hub), ctx.clone());
    state.reading = std::thread::Builder::new()
        .name("starts of Windows".to_owned())
        .spawn(move || {
            #[cfg(feature = "samples")]
            let report = if std::env::var_os("PULSE_SAMPLE_STARTS").is_some() { samples::report(when::now()) } else { read(when::now()) };
            #[cfg(not(feature = "samples"))]
            let report = read(when::now());
            if let Ok(mut state) = shared.lock() {
                state.report = Some(Arc::new(report));
                state.reading = false;
            }
            ctx.request_repaint();
        })
        .is_ok();
}

pub fn keep_fresh(hub: &Hub, ctx: &egui::Context) {
    let old = hub.lock().map(|state| state.report.as_ref().is_none_or(|report| when::now() - report.read_at > 900.0)).unwrap_or(false);
    if old {
        refresh(hub, ctx);
    }
}

/// Made-up starts for pictures.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    pub fn report(now: f64) -> Report {
        // days ago, fast, Windows, waiting, signing in, and the seconds of five programs
        let rows: [(f64, bool, f64, f64, f64, [f32; 5]); 12] = [
            (0.3, false, 21.0, 9.0, 6.0, [8.1, 2.2, 1.0, 0.6, 0.4]),
            (1.4, true, 9.0, 6.0, 5.0, [6.9, 1.8, 1.4, 0.7, 0.3]),
            (2.3, false, 24.0, 14.0, 6.0, [9.4, 2.9, 0.9, 0.5, 0.4]),
            (4.2, true, 8.5, 5.0, 4.6, [5.2, 2.0, 1.1, 0.6, 0.3]),
            (6.1, false, 26.0, 21.0, 7.2, [12.6, 2.5, 1.2, 0.8, 0.5]),
            (7.9, false, 22.0, 8.0, 6.1, [7.7, 2.1, 1.0, 0.6, 0.4]),
            (10.2, true, 9.1, 7.0, 5.1, [4.9, 1.6, 0.8, 0.5, 0.3]),
            (13.0, false, 31.0, 11.0, 8.0, [14.8, 3.9, 2.2, 0.9, 0.6]),
            (16.4, false, 23.0, 9.0, 6.4, [8.8, 2.4, 1.1, 0.6, 0.4]),
            (20.1, true, 8.8, 5.0, 4.9, [5.5, 1.9, 0.9, 0.5, 0.3]),
            (23.7, false, 22.5, 12.0, 6.0, [3.1, 2.0, 0.9, 0.6, 0.4]),
            (27.5, false, 21.9, 10.0, 5.8, [2.9, 2.1, 1.0, 0.5, 0.4]),
        ];
        const NAMES: [(&str, &str); 5] = [("Discord", "Discord.exe\" --processStart Discord.exe"), ("Steam", "steam.exe\" -silent"), ("OneDrive", "OneDrive.exe\" /background"), ("Spotify", "Spotify.exe\" --autostart"), ("obs64", "obs64.exe\"")];
        let starts: Vec<Start> = rows
            .iter()
            .enumerate()
            .map(|(n, (days, fast, windows, waiting, signing, held))| {
                let begun = now - days * DAY_S;
                let welcome = begun + windows;
                let entered = welcome + waiting;
                let desktop = entered + signing;
                let mut at = desktop + 7.0;
                let mut programs = Vec::new();
                for ((name, command), held) in NAMES.iter().zip(held) {
                    programs.push(Program { name: (*name).to_owned(), command: (*command).to_owned(), from: at, held: *held });
                    at += f64::from(*held);
                }
                let needs = [("Discord", 14.2, 310u64 << 20), ("steam", 9.8, 280 << 20), ("OneDrive", 6.1, 95 << 20), ("Spotify", 5.2, 180 << 20), ("obs64", 2.4, 120 << 20)];
                let needs = if n == 0 { needs.map(|(name, cpu_s, read)| Need { name: name.to_owned(), cpu_s, read }).to_vec() } else { Vec::new() };
                Start { begun, fast: *fast, welcome: Some(welcome), entered: Some(entered), desktop: Some(desktop), ready: Some(at), programs, needs }
            })
            .collect();
        let programs = usual(&starts, &startup::list());
        Report { read_at: now, starts, programs, firmware_s: Some(11.4), error: None, slow: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: f64 = 1_798_000_000.0;

    fn raw(source: &str, id: u32, after: f64, data: &[(&str, &str)]) -> Raw {
        let data = data.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect();
        Raw { t: T + after, source: source.to_owned(), id, record: (after * 100.0) as u64, level: 4, data, binary: Vec::new() }
    }

    const BOOT: &str = "Microsoft-Windows-Kernel-Boot";

    #[test]
    fn a_start_is_put_together() {
        let discord = "Discord.exe\" --processStart Discord.exe";
        let events = [
            raw(BOOT, 27, 0.0, &[("BootType", "0x0")]),
            raw(WINLOGON, 811, 34.0, &[("Event", "0"), ("SubscriberName", "GPClient")]),
            raw(WINLOGON, 1, 40.0, &[]),
            // the first password was wrong
            raw(WINLOGON, 1, 45.0, &[]),
            raw("Microsoft-Windows-User Profiles Service", 1, 45.2, &[("Session", "1")]),
            raw(WINLOGON, 811, 45.3, &[("Event", "2"), ("SubscriberName", "Profiles")]),
            raw(SHELL, 9649, 50.0, &[("psz", "ImmersiveShellAndTaskbar")]),
            raw(SHELL, 9649, 52.0, &[("psz", "AfterDesktopSwitch")]),
            raw(SHELL, 9707, 60.0, &[("Command", "vgtray.exe\"")]),
            raw(SHELL, 9708, 61.0, &[("PID", "12"), ("Command", "vgtray.exe\"")]),
            raw(SHELL, 9707, 61.0, &[("Command", discord)]),
            raw(SHELL, 9708, 69.5, &[("PID", "13"), ("Command", discord)]),
            raw(SHELL, 9706, 70.0, &[("KeyName", "Run")]),
            // somebody else signs in hours later
            raw(WINLOGON, 1, 9000.0, &[]),
            raw(SHELL, 9707, 9001.0, &[("Command", "late.exe")]),
            // waking up from hibernation is no start, the fast one is
            raw(BOOT, 27, 20_000.0, &[("BootType", "0x2")]),
            raw(BOOT, 27, 40_000.0, &[("BootType", "1")]),
            raw(WINLOGON, 1, 40_002.0, &[]),
            raw(SHELL, 9649, 40_008.0, &[("psz", "AfterDesktopSwitch")]),
        ];
        let starts = assemble(&events);
        assert_eq!(starts.len(), 2);
        let (fast, full) = (&starts[0], &starts[1]);
        assert!(fast.fast && !full.fast);
        assert_eq!((fast.seconds(), fast.seconds_of(Part::Waiting)), (8.0, 0.0));
        let parts: Vec<(Part, f64)> = full.parts().iter().map(|(part, from, to)| (*part, to - from)).collect();
        assert_eq!(parts, [(Part::Windows, 34.0), (Part::Waiting, 11.0), (Part::SigningIn, 7.0), (Part::Programs, 18.0)]);
        assert_eq!(full.seconds(), 59.0);
        assert_eq!(full.programs.iter().map(|program| (program.name.as_str(), program.held)).collect::<Vec<_>>(), [("vgtray", 1.0), ("Discord", 8.5)]);
        assert_eq!(full.slowest().map(|program| program.name.as_str()), Some("Discord"));
        assert_eq!(full.end(), T + 70.0);

        let usual = usual(&starts, &[]);
        assert_eq!((usual[0].name.as_str(), usual[0].average, usual[0].times), ("Discord", 8.5, 1));
        assert!(assemble(&events[1..6]).is_empty());
    }

    #[test]
    fn programs_get_their_names() {
        let names = ["updater.exe\" --wake", "Discord.exe\" --processStart Discord.exe --x \"y\"", "\"C:\\a b\\Tool.EXE\" -s", "C:\\x\\y.exe /background", "plain", ""].map(name_of);
        assert_eq!(names, ["updater", "Discord", "Tool", "y", "plain", ""]);
    }

    #[test]
    fn what_programs_needed_is_added_up() {
        let row = |name: &str, cpu: u64, read: u64, created: f64| ProcRow { pid: 9, name: name.to_owned(), cpu_100ns: cpu, read_bytes: read, created_unix: created, ..ProcRow::default() };
        let table = [row("a", 10_000_000, 5, 1000.0), row("a", 20_000_000, 7, 1001.0), row("early", 90_000_000, 0, 900.0), row("small", 100, 0, 1002.0), row("System", 90_000_000, 0, 1003.0), row("reads", 0, 20 << 20, 1004.0)];
        let found = needs(&table, 1000.0);
        assert_eq!(found, [Need { name: "a".to_owned(), cpu_s: 3.0, read: 12 }, Need { name: "reads".to_owned(), cpu_s: 0.0, read: 20 << 20 }]);
        let text = needs_text(500.0, &found) + &needs_text(900.0, &[]);
        assert_eq!(parse_needs(&text), [(500.0, found), (900.0, Vec::new())]);
        assert!(parse_needs("P\t1\t2\tx\nnothing").is_empty());
    }

    #[test]
    fn the_longer_look_is_read_back() {
        let text = "1000\tdriver\t8000\t6500\tSome driver\tC:\\x.sys\nbroken\n";
        let slow = parse_slow(text);
        assert_eq!(slow, [Slow { t: 1000.0, kind: "driver".to_owned(), name: "Some driver".to_owned(), file: "C:\\x.sys".to_owned(), ms: 8000, more: 6500 }]);
    }

    /// What this PC knows: `cargo test starts_here -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn starts_here() {
        let report = read(when::now());
        println!("{:?} {:?} {:?}", report.error, report.firmware_s, report.usual());
        for start in &report.starts {
            println!("{} fast {} {:.1} s {:?}", when::date_time(start.begun, 5 * 3600), start.fast, start.seconds(), start.parts().iter().map(|(part, from, to)| (*part, ((to - from) * 10.0).round() / 10.0)).collect::<Vec<_>>());
            println!("    {:?}", start.programs.iter().map(|program| (program.name.as_str(), program.held)).collect::<Vec<_>>());
        }
        for program in &report.programs {
            println!("{program:?}");
        }
    }
}
