//! GPU jobs stand still while the PC runs on battery, and go on when the power is back.
//!
//! A training empties a battery within an hour, is slower on it, and is lost when it is empty. Frozen, it
//! keeps everything in the memory and needs next to nothing. No program stays frozen for good: it goes on
//! when the power is back, when the user says so, when the switch is turned off and when Pulse ends. A note
//! on the disk lets the next start wake what a crash has left behind.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use crate::alerts::{self, Entry, Level};
use crate::engine::Services;
use crate::settings::UserSettings;
use crate::snapshot::{PowerSample, ProcSample, Snapshot};
use crate::sources::{proc, sleep, win};
use crate::widgets::fmt_duration;

/// The charger has to be off (or back) for this long: a loose plug and a flickering line change nothing.
const SETTLED_S: f64 = 4.0;
/// Whoever touched the PC within this time works with the program in front.
const PRESENT_S: f64 = 300.0;
/// Choices of `UserSettings::rest_below`: 0 = never, 100 = at once, else from that charge down.
pub const AT_ONCE: u32 = 100;

#[derive(Clone, Debug, PartialEq)]
struct Member {
    pid: u32,
    started: f64,
    name: String,
}

/// A job or program that stands still.
#[derive(Clone, Debug)]
pub struct Rest {
    /// The number of the run; None for a program from the list of the user.
    pub run: Option<u64>,
    pub title: String,
    pub since: f64,
    /// The program itself first, then everything it has started.
    members: Vec<Member>,
    /// Tables of processes in which it was awake again.
    awake_in: Vec<f64>,
}

#[derive(Default)]
struct State {
    resting: Vec<Rest>,
    /// Go on without power, by the wish of the user or because nobody may pause them.
    excused: Vec<(u32, f64)>,
}

static STATE: Mutex<State> = Mutex::new(State { resting: Vec::new(), excused: Vec::new() });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn note_file() -> PathBuf {
    crate::settings::data_dir().join("resting.txt")
}

/// What stands still at the moment.
pub fn resting() -> Vec<Rest> {
    state().resting.clone()
}

/// The user wants this one to go on although there is no power.
pub fn go_on(services: &Services, title: &str) {
    let mut state = state();
    let (woken, rest) = std::mem::take(&mut state.resting).into_iter().partition(|rest: &Rest| rest.title == title);
    state.resting = rest;
    for rest in &woken {
        wake(services, rest, crate::when::now());
        state.excused.extend(rest.members.first().map(|main| (main.pid, main.started)));
    }
    write_note(&state.resting);
}

/// Pulse ends: everything goes on.
pub fn finish() {
    let resting = std::mem::take(&mut state().resting);
    for rest in &resting {
        thaw(&rest.members);
    }
    write_note(&[]);
}

// ---- freezing and waking ----------------------------------------------------------------------

/// A test of this very thing names the one program it may touch.
fn only_this() -> Option<String> {
    if cfg!(feature = "samples") { std::env::var("PULSE_TEST_REST").ok() } else { None }
}

/// All other tests and the pictures only pretend.
fn pretend() -> bool {
    std::env::var_os("PULSE_DRY_RUN").is_some() && only_this().is_none()
}

/// The program and everything it has started, each with the time of its start. The starters come first.
fn family(main: u32, others: &[u32], processes: &[ProcSample], now: f64) -> Vec<Member> {
    let table: Vec<(u32, u32, f64)> = processes.iter().map(|p| (p.pid, p.parent_pid.unwrap_or(0), now - p.elapsed_s)).collect();
    let mut pids: Vec<u32> = Vec::new();
    for pid in [main].iter().chain(others).flat_map(|pid| proc::tree(*pid, &table)) {
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    let known = |pid: u32| processes.iter().find(|p| p.pid == pid).map(|p| p.name.clone());
    pids.into_iter().filter_map(|pid| Some(Member { pid, started: proc::started_unix(pid)?, name: known(pid)? })).collect()
}

/// Freezes the program with its helpers, or nothing of it and says why.
fn freeze(members: &[Member]) -> Result<Vec<Member>, String> {
    if pretend() {
        return Ok(members.to_vec());
    }
    let mut frozen: Vec<Member> = Vec::new();
    for (place, member) in members.iter().enumerate() {
        match proc::pause(member.pid, &member.name) {
            Ok(()) => frozen.push(member.clone()),
            Err(why) if place == 0 => return Err(why),
            // a helper that has just ended, or one that belongs to somebody else
            Err(_) => {}
        }
    }
    if frozen.is_empty() { Err("It has already ended.".to_owned()) } else { Ok(frozen) }
}

/// The helpers first, so that the program finds them at work.
fn thaw(members: &[Member]) {
    if pretend() {
        return;
    }
    for member in members.iter().rev() {
        if proc::still_runs(member.pid, member.started) {
            let _ = proc::resume(member.pid);
        }
    }
}

fn wake(services: &Services, rest: &Rest, now: f64) {
    thaw(&rest.members);
    mark(services, rest.run, None, now);
}

/// Tells the tracker, so that it does not take the rest for a hang.
fn mark(services: &Services, run: Option<u64>, since: Option<f64>, now: f64) {
    let Some(id) = run else { return };
    if let Ok(mut training) = services.training.lock() {
        if let Some(run) = training.active.iter_mut().find(|run| run.record.id == id) {
            run.rest(since, now);
        }
    }
}

fn write_note(resting: &[Rest]) {
    if pretend() {
        return;
    }
    let lines: String = resting.iter().flat_map(|rest| &rest.members).map(|m| format!("{}\t{:.3}\t{}\n", m.pid, m.started, m.name)).collect();
    if lines.is_empty() {
        let _ = std::fs::remove_file(note_file());
    } else {
        let _ = std::fs::write(note_file(), lines);
    }
}

fn read_note(text: &str) -> Vec<Member> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            Some(Member { pid: parts.next()?.parse().ok()?, started: parts.next()?.parse().ok()?, name: parts.next()?.to_owned() })
        })
        .collect()
}

// ---- the keeper -------------------------------------------------------------------------------

/// When the power went and came, on the thread of the sampler.
#[derive(Default)]
pub struct Keeper {
    begun: bool,
    off_since: Option<f64>,
    on_since: Option<f64>,
}

impl Keeper {
    /// Whether the jobs should stand still. None: the plug has only just moved.
    fn verdict(&mut self, now: f64, power: &PowerSample, below: u32) -> Option<bool> {
        if below == 0 {
            return Some(false);
        }
        match power.ac_online {
            Some(true) => {
                self.off_since = None;
                (now - *self.on_since.get_or_insert(now) >= SETTLED_S).then_some(false)
            }
            Some(false) if power.battery_present => {
                self.on_since = None;
                let charge = power.battery_pct.map_or(100, u32::from);
                (now - *self.off_since.get_or_insert(now) >= SETTLED_S).then_some(below >= AT_ONCE || charge <= below)
            }
            _ => None,
        }
    }

    pub fn tick(&mut self, services: &Services, snap: &Snapshot, set: &UserSettings) {
        if !self.begun {
            self.begun = true;
            if let Ok(text) = std::fs::read_to_string(note_file()) {
                // a crash or a power cut: they have been waiting for us
                thaw(&read_note(&text));
                write_note(&[]);
            }
        }
        let resting = !state().resting.is_empty();
        if set.rest_below == 0 && !resting {
            return;
        }
        if resting {
            look_after(services, snap);
        }
        match self.verdict(snap.t_unix, &snap.power, set.rest_below) {
            Some(true) => pause_all(services, snap, set),
            Some(false) => wake_all(services, snap, set),
            None => {}
        }
    }
}

/// One that could stand still.
struct Candidate {
    run: Option<u64>,
    title: String,
    main: u32,
    pids: Vec<u32>,
}

fn candidates(services: &Services, snap: &Snapshot, set: &UserSettings) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = Vec::new();
    if let Ok(training) = services.training.lock() {
        let working = training.active.iter().filter(|run| !run.idle() && run.resting.is_none());
        found.extend(working.map(|run| Candidate { run: Some(run.record.id), title: run.record.title.clone(), main: run.record.pid, pids: run.pids().to_vec() }));
    }
    for name in &set.rest_programs {
        let of_it: Vec<&ProcSample> = snap.processes.iter().filter(|p| p.name.eq_ignore_ascii_case(name)).collect();
        // the one that has started the others
        let Some(main) = of_it.iter().max_by(|a, b| a.elapsed_s.total_cmp(&b.elapsed_s)) else { continue };
        if !found.iter().any(|other| of_it.iter().any(|p| other.pids.contains(&p.pid))) {
            found.push(Candidate { run: None, title: name.clone(), main: main.pid, pids: of_it.iter().map(|p| p.pid).collect() });
        }
    }
    if let Some(only) = only_this() {
        found.retain(|one| snap.processes.iter().any(|p| p.pid == one.main && p.name.eq_ignore_ascii_case(&only)));
    }
    found
}

fn pause_all(services: &Services, snap: &Snapshot, set: &UserSettings) {
    let now = snap.t_unix;
    let mut state = state();
    let known = |state: &State, pid: u32| state.resting.iter().any(|rest| rest.members.iter().any(|m| m.pid == pid));
    let wanted: Vec<Candidate> = candidates(services, snap, set).into_iter().filter(|one| !known(&state, one.main)).collect();
    if wanted.is_empty() {
        return;
    }
    let front = if sleep::untouched_seconds() < PRESENT_S { win::program_in_front() } else { None };
    let mut told = Vec::new();
    for one in wanted {
        // somebody works in its window right now
        if front.is_some_and(|front| front == one.main || one.pids.contains(&front)) {
            continue;
        }
        let members = family(one.main, &one.pids, &snap.processes, now);
        let Some(main) = members.first().map(|main| (main.pid, main.started)) else { continue };
        if state.excused.iter().any(|(pid, started)| *pid == main.0 && (started - main.1).abs() < 5.0) {
            continue;
        }
        match freeze(&members) {
            Ok(members) => {
                state.resting.push(Rest { run: one.run, title: one.title.clone(), since: now, members, awake_in: Vec::new() });
                mark(services, one.run, Some(now), now);
                told.push(one.title);
            }
            Err(why) => {
                // asked once, not with every reading
                state.excused.push(main);
                tell(services, set, now, Level::Warn, "A GPU job could not be paused", format!("{} goes on without the charger. {why}", one.title));
            }
        }
    }
    write_note(&state.resting);
    drop(state);
    if !told.is_empty() {
        let left = snap.power.battery_pct.map(|pct| format!(" (battery {pct} %)")).unwrap_or_default();
        let words = if told.len() == 1 { "stands still. It goes on by itself" } else { "stand still. They go on by themselves" };
        tell(services, set, now, Level::Info, "Paused on battery", format!("The charger is off{left}, so {} {words} when the power is back.", listed(&told)));
    }
}

fn wake_all(services: &Services, snap: &Snapshot, set: &UserSettings) {
    let now = snap.t_unix;
    let mut state = state();
    if snap.power.ac_online == Some(true) {
        state.excused.clear();
    }
    let resting = std::mem::take(&mut state.resting);
    if resting.is_empty() {
        return;
    }
    for rest in &resting {
        wake(services, rest, now);
    }
    write_note(&[]);
    drop(state);
    if snap.power.ac_online == Some(true) {
        let titles: Vec<String> = resting.iter().map(|rest| rest.title.clone()).collect();
        let longest = resting.iter().map(|rest| now - rest.since).fold(0.0, f64::max);
        let goes = if titles.len() == 1 { "goes" } else { "go" };
        tell(services, set, now, Level::Good, "The power is back", format!("{} {goes} on after a rest of {}.", listed(&titles), fmt_duration(longest)));
    }
}

/// Lets go of what has ended, and of what somebody else has woken.
fn look_after(services: &Services, snap: &Snapshot) {
    /// So many tables of processes in a row have to say that it is awake.
    const SURE: usize = 2;
    if snap.processes.is_empty() {
        return;
    }
    let mut state = state();
    let before = state.resting.len();
    let mut excused = Vec::new();
    state.resting.retain_mut(|rest| {
        let Some(main) = rest.members.first() else { return false };
        let Some(process) = snap.processes.iter().find(|p| p.pid == main.pid) else {
            // it was ended while it stood still: its helpers would stay frozen without it
            wake(services, rest, snap.t_unix);
            return false;
        };
        // the table of a moment ago does not know about the rest yet
        if process.suspended || snap.processes_at < rest.since + 2.0 {
            rest.awake_in.clear();
            return true;
        }
        if !pretend() && !rest.awake_in.contains(&snap.processes_at) {
            rest.awake_in.push(snap.processes_at);
        }
        if rest.awake_in.len() < SURE {
            return true;
        }
        excused.push((main.pid, main.started));
        let helpers = Rest { members: rest.members[1..].to_vec(), ..rest.clone() };
        wake(services, &helpers, snap.t_unix);
        false
    });
    state.excused.append(&mut excused);
    if state.resting.len() != before {
        write_note(&state.resting);
    }
}

fn tell(services: &Services, set: &UserSettings, now: f64, level: Level, title: &str, text: String) {
    alerts::push(&services.alerts, set, services.persist, Entry { t: now, rule: "power".to_owned(), level, title: title.to_owned(), text, told: true });
}

/// "train.py", "train.py and render", "a, b and 2 more"
fn listed(titles: &[String]) -> String {
    match titles {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(plugged: bool, charge: u8) -> PowerSample {
        PowerSample { ac_online: Some(plugged), battery_present: true, battery_pct: Some(charge), ..Default::default() }
    }

    #[test]
    fn a_loose_plug_changes_nothing() {
        let mut keeper = Keeper::default();
        assert_eq!(keeper.verdict(0.0, &power(true, 80), AT_ONCE), None);
        assert_eq!(keeper.verdict(10.0, &power(true, 80), AT_ONCE), Some(false));
        // off for two seconds
        assert_eq!(keeper.verdict(11.0, &power(false, 80), AT_ONCE), None);
        assert_eq!(keeper.verdict(13.0, &power(false, 80), AT_ONCE), None);
        assert_eq!(keeper.verdict(14.0, &power(true, 80), AT_ONCE), None);
        assert_eq!(keeper.verdict(18.0, &power(true, 80), AT_ONCE), Some(false));
        // off for good
        assert_eq!(keeper.verdict(20.0, &power(false, 80), AT_ONCE), None);
        assert_eq!(keeper.verdict(24.0, &power(false, 80), AT_ONCE), Some(true));
        assert_eq!(keeper.verdict(24.5, &power(true, 80), AT_ONCE), None);
        assert_eq!(keeper.verdict(29.0, &power(true, 81), AT_ONCE), Some(false));
    }

    #[test]
    fn it_can_wait_until_the_battery_is_lower() {
        let mut keeper = Keeper::default();
        keeper.verdict(0.0, &power(false, 60), 50);
        assert_eq!(keeper.verdict(9.0, &power(false, 60), 50), Some(false));
        assert_eq!(keeper.verdict(900.0, &power(false, 50), 50), Some(true));
        assert_eq!(keeper.verdict(901.0, &power(false, 50), 30), Some(false), "a new choice counts at once");
        assert_eq!(keeper.verdict(902.0, &power(false, 50), 0), Some(false), "switched off");
        // a PC without a battery never rests
        let desktop = PowerSample { ac_online: Some(true), ..Default::default() };
        assert_eq!(keeper.verdict(903.0, &desktop, AT_ONCE), None);
        assert_eq!(keeper.verdict(909.0, &desktop, AT_ONCE), Some(false));
        assert_eq!(Keeper::default().verdict(0.0, &PowerSample::default(), AT_ONCE), None);
    }

    #[test]
    fn the_note_finds_them_again() {
        let members = [Member { pid: 12, started: 1_798_000_000.25, name: "python".into() }, Member { pid: 14, started: 1_798_000_001.0, name: "a name with spaces".into() }];
        let text: String = members.iter().map(|m| format!("{}\t{:.3}\t{}\n", m.pid, m.started, m.name)).collect();
        assert_eq!(read_note(&text), members);
        assert!(read_note("nonsense\n12\t\n").is_empty());
    }

    #[test]
    fn titles_in_one_sentence() {
        let titles = ["a", "b", "c", "d"].map(str::to_owned);
        assert_eq!([1, 2, 3, 4].map(|n| listed(&titles[..n])), ["a", "a and b", "a, b and 1 more", "a, b and 2 more"]);
    }

    /// A real program with a helper: frozen, it stops counting; woken, it goes on.
    #[test]
    #[cfg(windows)]
    fn a_program_stands_still_and_goes_on() {
        if pretend() {
            return;
        }
        let mut child = std::process::Command::new("cmd").args(["/c", "ping -n 60 127.0.0.1 > nul"]).spawn().expect("cmd starts");
        std::thread::sleep(std::time::Duration::from_millis(700));
        let mut buffer = Vec::new();
        let table = |buffer: &mut Vec<u8>| win::process_table(buffer);
        let now = crate::when::now();
        let processes: Vec<ProcSample> = table(&mut buffer).iter().map(|row| ProcSample { pid: row.pid, parent_pid: Some(row.parent_pid), name: row.name.clone(), elapsed_s: now - row.created_unix, ..Default::default() }).collect();
        let members = family(child.id(), &[], &processes, now);
        assert!(members.len() >= 2 && members[0].pid == child.id(), "{members:?}");
        let stands = |buffer: &mut Vec<u8>| members.iter().all(|m| table(buffer).iter().any(|row| row.pid == m.pid && row.suspended));

        assert_eq!(freeze(&members).unwrap(), members);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(stands(&mut buffer));
        thaw(&members);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!stands(&mut buffer));
        for member in members.iter().rev() {
            let _ = proc::end(member.pid, &member.name);
        }
        let _ = child.wait();
        assert!(freeze(&members).is_err(), "it has ended");
    }
}
