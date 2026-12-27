//! Room and pace for the program in front. Memory: what programs at rest keep in the RAM goes back to
//! Windows, on a click or when it gets tight. Processor: while it is busy, programs in the background step
//! back by one priority, and they come forward again when it is calm. The program in front, programs that
//! play sound, the guards of games and everything of Windows itself are left alone, and nothing stays
//! changed when Pulse closes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::engine::Services;
use crate::settings::UserSettings;
use crate::snapshot::{ProcSample, Snapshot};
use crate::sources::proc::{self, Priority};
use crate::sources::{command, front, win};
use crate::when;

/// A program is at rest when it was not in front for this long …
pub const REST_S: f64 = 300.0;
/// … and has had next to nothing to do for this long.
const CALM_S: f64 = 60.0;
/// Less than this part of one core is next to nothing.
const NEXT_TO_NOTHING: f32 = 0.01;
/// Less than this is not worth the trouble.
const LEAST_MEMORY: u64 = 8 << 20;
/// Between two times that Pulse takes memory back by itself, and after one that brought little.
const PAUSE_S: f64 = 600.0;
const LONG_PAUSE_S: f64 = 1800.0;
const LITTLE: u64 = 200 << 20;

/// Percent of the whole processor from which a program in the background is in the way.
const IN_THE_WAY: f32 = 3.0;
/// The processor has to be busy for this long before anybody steps back, and calm for this long before
/// everybody comes forward again; calm is this much below busy.
const BUSY_S: f64 = 3.0;
const CALM_AGAIN_S: f64 = 6.0;
const CALM_BELOW: f32 = 15.0;

/// Programs that guard games against cheating. They take every touch for an attack.
const GUARDS: [&str; 12] = ["vgc", "vgtray", "easyanticheat", "battleye", "beservice", "faceit", "xigncode", "gameguard", "gamemon", "punkbuster", "pnkbstr", "anticheat"];

/// Why a program is left alone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alone {
    Pulse,
    Windows,
    Guard,
    /// It belongs to somebody else, or it runs with the rights of an administrator.
    Locked,
}

/// A program with nothing to do that nobody has looked at for a while.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rest {
    pub name: String,
    pub path: String,
    /// Its processes with the time each was started.
    pub pids: Vec<(u32, f64)>,
    /// What only it uses in the RAM, and what Windows has promised to it.
    pub memory: u64,
    pub promised: u64,
    /// When it was in front last; None: not since Pulse was started.
    pub last: Option<f64>,
}

/// What happens to a program that works in the background.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pace {
    Normal,
    /// It has stepped back since then.
    Aside(f64),
    /// It plays sound, which must not falter.
    Sound,
    /// The user has a limit for it.
    Limited,
    /// The user does not want it touched.
    Left,
    Alone(Alone),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Busy {
    pub name: String,
    pub path: String,
    pub cpu: f32,
    pub pace: Pace,
}

/// Where the memory is and who works, as of one reading.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub t: f64,
    /// The program in front.
    pub front: String,
    /// The memory of the PC, what Windows can hand out at once, and the part of that which is empty.
    pub total: u64,
    pub available: u64,
    pub empty: u64,
    /// What the core of Windows and the drivers have set aside for themselves.
    pub core: u64,
    /// Bytes of the program in front, of the other programs in use, and of those at rest.
    pub in_front: u64,
    pub in_use: u64,
    pub at_rest: u64,
    /// The largest first.
    pub resting: Vec<Rest>,
    /// The busiest first.
    pub background: Vec<Busy>,
}

/// Something that was done, for the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    Memory {
        /// Bytes that were available before and after.
        before: u64,
        after: u64,
        /// What the programs had to let go of; a part of it stays in the RAM until Windows needs it.
        taken: u64,
        programs: u32,
        by_itself: bool,
    },
    Pace {
        seconds: f64,
        names: Vec<String>,
    },
}

impl Done {
    /// How much more memory there was afterwards.
    pub fn came(&self) -> u64 {
        match self {
            Done::Memory { before, after, .. } => after.saturating_sub(*before),
            Done::Pace { .. } => 0,
        }
    }

    fn line(&self, t: f64) -> String {
        match self {
            Done::Memory { before, after, taken, programs, by_itself } => format!("{t:.0}\tmemory\t{before}\t{after}\t{taken}\t{programs}\t{}", u8::from(*by_itself)),
            Done::Pace { seconds, names } => format!("{t:.0}\tpace\t{seconds:.0}\t{}", names.join(", ")),
        }
    }

    fn parse(line: &str) -> Option<(f64, Done)> {
        let parts: Vec<&str> = line.split('\t').collect();
        let t = parts.first()?.parse().ok()?;
        let done = match parts[1..] {
            ["memory", before, after, taken, programs, own] => Done::Memory { before: before.parse().ok()?, after: after.parse().ok()?, taken: taken.parse().ok()?, programs: programs.parse().ok()?, by_itself: own == "1" },
            ["pace", seconds, names] => Done::Pace { seconds: seconds.parse().ok()?, names: names.split(", ").map(str::to_owned).collect() },
            _ => return None,
        };
        Some((t, done))
    }
}

#[derive(Default)]
pub struct State {
    pub picture: Option<Arc<Picture>>,
    /// Memory is being taken back at this moment.
    pub taking: bool,
    /// Who has stepped back, and since when.
    pub aside: Vec<(String, f64)>,
    /// What was done, the newest last. Read from the file with the first question.
    log: Option<Vec<(f64, Done)>>,
}

pub fn hub() -> &'static Mutex<State> {
    static HUB: OnceLock<Mutex<State>> = OnceLock::new();
    HUB.get_or_init(Default::default)
}

/// What the page shows; empty for a moment after it was opened.
pub fn picture() -> Option<Arc<Picture>> {
    #[cfg(feature = "samples")]
    if samples::active() {
        return Some(samples::picture());
    }
    hub().lock().ok()?.picture.clone().filter(|picture| when::now() - picture.t < 30.0)
}

/// Load of the processor in percent, as the page shows it.
pub fn load(snap: &Snapshot) -> f32 {
    #[cfg(feature = "samples")]
    if samples::active() {
        return samples::load_at(when::now()) as f32;
    }
    snap.cpu.load.unwrap_or(0.0)
}

/// Load and memory in use over the last seconds, for a picture; None when they are measured.
pub fn made_up_curves(_seconds: f64) -> Option<[Vec<(f64, f64)>; 2]> {
    #[cfg(feature = "samples")]
    if samples::active() {
        return Some(samples::curves(_seconds));
    }
    None
}

/// Memory is being taken back at this moment.
pub fn taking() -> bool {
    hub().lock().is_ok_and(|state| state.taking)
}

/// Who has stepped back, and since when.
pub fn aside() -> Vec<(String, f64)> {
    #[cfg(feature = "samples")]
    if samples::active() {
        return samples::aside();
    }
    hub().lock().map(|state| state.aside.clone()).unwrap_or_default()
}

fn log_file() -> PathBuf {
    crate::settings::data_dir().join("optimized.txt")
}

/// Everything that was done, the newest last.
pub fn log() -> Vec<(f64, Done)> {
    #[cfg(feature = "samples")]
    if samples::active() {
        return samples::log();
    }
    let Ok(mut state) = hub().lock() else { return Vec::new() };
    state.log.get_or_insert_with(read_log).clone()
}

fn read_log() -> Vec<(f64, Done)> {
    std::fs::read_to_string(log_file()).unwrap_or_default().lines().filter_map(Done::parse).collect()
}

fn remember(t: f64, done: Done, keep: bool) {
    const MOST: usize = 300;
    let Ok(mut state) = hub().lock() else { return };
    let log = state.log.get_or_insert_with(read_log);
    log.push((t, done));
    if log.len() > MOST {
        log.drain(..log.len() - MOST);
    }
    if keep {
        let text: String = log.iter().map(|(t, done)| done.line(*t) + "\n").collect();
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        let _ = std::fs::write(log_file(), text);
    }
}

/// When the page was drawn last, in milliseconds: only then is the whole picture put together.
static LOOKED_AT: AtomicU64 = AtomicU64::new(0);
/// Somebody without the page wants the memory back.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Called with every frame of the page.
pub fn watch() {
    LOOKED_AT.store((when::now() * 1000.0) as u64, Ordering::Relaxed);
}

fn watched(now: f64) -> bool {
    now - LOOKED_AT.load(Ordering::Relaxed) as f64 / 1000.0 < 5.0
}

/// Takes the memory back with the next reading, wherever the wish comes from.
pub fn ask_for_room() {
    ASKED.store(true, Ordering::Relaxed);
}

/// The readings of the processes have to come often: somebody looks, or it gets busy.
pub fn needs_processes() -> bool {
    HURRY.load(Ordering::Relaxed) || watched(when::now())
}

static HURRY: AtomicBool = AtomicBool::new(false);

/// Nothing is changed in runs for pictures and tests.
fn dry_run() -> bool {
    std::env::var_os("PULSE_DRY_RUN").is_some()
}

// ---- who is who ---------------------------------------------------------------------------

fn small(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn cores() -> f32 {
    static CORES: OnceLock<f32> = OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1.0, |n| n.get() as f32))
}

/// What can be told about a process once and for all.
#[derive(Clone, Debug, Default)]
struct Kind {
    path: String,
    alone: Option<Alone>,
}

impl Kind {
    fn of(pid: u32, name: &str) -> Kind {
        let path = win::process_image_name(pid).unwrap_or_default();
        let alone = why_alone(pid, name, &path).or_else(|| (path.is_empty() || !command::may_change(pid)).then_some(Alone::Locked));
        Kind { path, alone }
    }
}

fn why_alone(pid: u32, name: &str, path: &str) -> Option<Alone> {
    let small = small(name);
    let folder = small_folder(path);
    if pid == std::process::id() || small == "pulse" || small.starts_with("pulse-") {
        Some(Alone::Pulse)
    } else if GUARDS.iter().any(|guard| small.starts_with(guard) || (guard.len() > 6 && small.contains(guard))) {
        Some(Alone::Guard)
    } else if pid <= 4 || proc::protected_name(name) || small == "explorer" || folder.starts_with(&small_folder(&format!(r"{}\x", crate::sources::wincheck::windows_folder()))) {
        Some(Alone::Windows)
    } else {
        None
    }
}

/// The folder of a file in small letters, with the backslash at its end.
fn small_folder(path: &str) -> String {
    path.rsplit_once('\\').map(|(folder, _)| folder.to_ascii_lowercase() + "\\").unwrap_or_default()
}

/// The program in front with all of its processes and everything it has started: a window with a command
/// line in it is in front together with the script that runs there.
fn front_family(processes: &[ProcSample], front: Option<u32>) -> HashSet<u32> {
    let Some(own) = front.and_then(|pid| processes.iter().find(|p| p.pid == pid)) else { return HashSet::new() };
    let mut family: HashSet<u32> = processes.iter().filter(|p| p.name.eq_ignore_ascii_case(&own.name)).map(|p| p.pid).collect();
    // the desktop has started nearly everything
    if !own.name.eq_ignore_ascii_case("explorer") {
        family.extend(proc::tree(own.pid, &table_of(processes, 0.0)));
    }
    family
}

/// Every process with the one that started it and the time of its start, counted from `now`.
fn table_of(processes: &[ProcSample], now: f64) -> Vec<Row> {
    processes.iter().map(|p| (p.pid, p.parent_pid.unwrap_or(0), now - p.elapsed_s)).collect()
}

type Row = (u32, u32, f64);

// ---- the keeper ---------------------------------------------------------------------------

/// A program that has stepped back.
#[derive(Clone, Debug, PartialEq)]
struct Aside {
    pid: u32,
    started: f64,
    name: String,
    was: Priority,
    /// It also runs at low clocks.
    saves: bool,
    since: f64,
}

/// Works after every reading, on the thread of the sampler.
#[derive(Default)]
pub struct Keeper {
    begun: f64,
    read_at: f64,
    /// When a program was in front last, by its name in small letters.
    seen: HashMap<String, f64>,
    /// When a process was started, and since when it has had next to nothing to do.
    calm: HashMap<u32, (f64, f64)>,
    kinds: HashMap<u32, (f64, Kind)>,
    sounds: (f64, HashSet<u32>),
    tight_since: Option<f64>,
    next_time: f64,
    busy_since: Option<f64>,
    calm_since: Option<f64>,
    aside: Vec<Aside>,
    /// Who did not let itself be changed.
    refused: HashSet<(u32, u64)>,
    /// The names of all that stepped back since the processor got busy, and when that was.
    session: Option<(f64, Vec<String>)>,
    cleaned: bool,
}

impl Keeper {
    pub fn tick(&mut self, services: &'static Services, snap: &Snapshot, set: &UserSettings) {
        #[cfg(feature = "samples")]
        if samples::active() {
            return;
        }
        let now = snap.t_unix;
        let act = services.persist && !dry_run();
        if self.begun == 0.0 {
            self.begun = now;
        }
        if act && !self.cleaned {
            self.cleaned = true;
            clean_up();
        }
        let front = front::pid();
        if let Some(program) = front.and_then(|pid| snap.processes.iter().find(|p| p.pid == pid)) {
            self.seen.insert(small(&program.name), now);
        }
        let fresh = snap.processes_at != self.read_at && !snap.processes.is_empty();
        if fresh {
            self.read_at = snap.processes_at;
            self.follow(&snap.processes, now);
        }
        if self.pace_without_note(snap, set, front, fresh, act, now) && act {
            note(&self.aside);
        }
        let asked = fresh && ASKED.swap(false, Ordering::Relaxed);
        let tight = self.is_tight(snap, set, now);
        let shown = watched(now);
        if !fresh || !(shown || asked || tight) {
            return;
        }
        let picture = Arc::new(self.picture(snap, set, front, now));
        if asked || tight {
            if tight {
                self.next_time = now + PAUSE_S;
            }
            take_back(services, &picture.resting, tight && !asked);
        }
        if let Ok(mut state) = hub().lock() {
            // one that brought little is not tried again soon
            if let Some((t, done @ Done::Memory { by_itself: true, .. })) = state.log.as_ref().and_then(|log| log.last()) {
                if done.came() < LITTLE {
                    self.next_time = self.next_time.max(t + LONG_PAUSE_S);
                }
            }
            state.picture = Some(picture);
        }
        if shown {
            services.ctx.request_repaint();
        }
    }

    /// Notes who has nothing to do.
    fn follow(&mut self, processes: &[ProcSample], now: f64) {
        let alive: HashSet<u32> = processes.iter().map(|p| p.pid).collect();
        self.calm.retain(|pid, _| alive.contains(pid));
        self.kinds.retain(|pid, _| alive.contains(pid));
        for p in processes {
            let started = now - p.elapsed_s;
            let entry = self.calm.entry(p.pid).or_insert((started, now));
            // a number that Windows has given to another process
            if (entry.0 - started).abs() > 5.0 {
                *entry = (started, now);
                self.kinds.remove(&p.pid);
            }
            if p.cpu_pct * cores() / 100.0 >= NEXT_TO_NOTHING {
                entry.1 = now;
            }
        }
    }

    fn kind(&mut self, p: &ProcSample, now: f64) -> &Kind {
        let started = now - p.elapsed_s;
        &self.kinds.entry(p.pid).or_insert_with(|| (started, Kind::of(p.pid, &p.name))).1
    }

    fn is_tight(&mut self, snap: &Snapshot, set: &UserSettings, now: f64) -> bool {
        const HOLD_S: f64 = 10.0;
        if !set.room_auto || snap.mem.load_pct < set.room_from {
            self.tight_since = None;
            return false;
        }
        let since = *self.tight_since.get_or_insert(now);
        // nobody can be called unused before Pulse has watched for a while
        now - since >= HOLD_S && now >= self.next_time && now - self.begun >= REST_S
    }

    fn picture(&mut self, snap: &Snapshot, set: &UserSettings, front: Option<u32>, now: f64) -> Picture {
        let family = front_family(&snap.processes, front);
        let name = front.and_then(|pid| snap.processes.iter().find(|p| p.pid == pid)).map(|p| p.name.clone()).unwrap_or_default();
        let empty = snap.mem.free_zero.map_or(0, |free| free as u64);
        let mut picture = Picture { t: now, front: name, total: snap.mem.total, available: snap.mem.available, empty, core: snap.mem.kernel_total, ..Picture::default() };
        let left = |name: &str| set.optimize_never.iter().any(|one| one.eq_ignore_ascii_case(name));
        for p in &snap.processes {
            if family.contains(&p.pid) {
                picture.in_front += p.ws_private;
                continue;
            }
            let kind = self.kind(p, now).clone();
            let last = self.seen.get(&small(&p.name)).copied();
            let calm = self.calm.get(&p.pid).is_some_and(|(_, since)| now - since >= CALM_S);
            let held = crate::limits::holder(p.pid).is_some();
            let rests = kind.alone.is_none() && calm && !held && !left(&p.name) && last.is_none_or(|last| now - last >= REST_S);
            if !rests {
                picture.in_use += p.ws_private;
            } else {
                picture.at_rest += p.ws_private;
                let at = picture.resting.iter().position(|rest| rest.name.eq_ignore_ascii_case(&p.name)).unwrap_or_else(|| {
                    picture.resting.push(Rest { name: p.name.clone(), path: kind.path.clone(), last, ..Rest::default() });
                    picture.resting.len() - 1
                });
                let rest = &mut picture.resting[at];
                rest.pids.push((p.pid, now - p.elapsed_s));
                rest.memory += p.ws_private;
                rest.promised += p.private_bytes;
            }
            if p.cpu_pct >= 0.1 {
                let aside = self.aside.iter().find(|one| one.pid == p.pid).map(|one| one.since);
                let pace = match kind.alone {
                    Some(why) => Pace::Alone(why),
                    None if aside.is_some() => Pace::Aside(aside.unwrap_or(now)),
                    None if left(&p.name) => Pace::Left,
                    None if held => Pace::Limited,
                    None if self.sounds.1.contains(&p.pid) => Pace::Sound,
                    None => Pace::Normal,
                };
                match picture.background.iter_mut().find(|busy| busy.name.eq_ignore_ascii_case(&p.name)) {
                    Some(busy) => {
                        busy.cpu += p.cpu_pct;
                        if matches!(pace, Pace::Aside(_)) {
                            busy.pace = pace;
                        }
                    }
                    None => picture.background.push(Busy { name: p.name.clone(), path: kind.path.clone(), cpu: p.cpu_pct, pace }),
                }
            }
        }
        picture.resting.retain(|rest| rest.memory >= LEAST_MEMORY);
        picture.at_rest = picture.resting.iter().map(|rest| rest.memory).sum();
        picture.resting.sort_by(|a, b| b.memory.cmp(&a.memory));
        picture.background.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
        picture
    }

    // ---- the pace -------------------------------------------------------------------------

    /// True when somebody stepped back or came forward.
    fn pace_without_note(&mut self, snap: &Snapshot, set: &UserSettings, front: Option<u32>, fresh: bool, act: bool, now: f64) -> bool {
        let load = snap.cpu.load.unwrap_or(0.0);
        let busy = set.step_on && load >= set.step_from;
        let calm = !set.step_on || load < set.step_from - CALM_BELOW;
        HURRY.store(set.step_on && !calm, Ordering::Relaxed);
        self.busy_since = busy.then(|| self.busy_since.unwrap_or(now));
        self.calm_since = calm.then(|| self.calm_since.unwrap_or(now));
        if self.aside.is_empty() && !(fresh && self.busy_since.is_some_and(|since| now - since >= BUSY_S)) {
            return false;
        }
        let family = front_family(&snap.processes, front);
        let before = self.aside.len();
        let everybody = !set.step_on || self.calm_since.is_some_and(|since| now - since >= CALM_AGAIN_S);
        let left = |name: &str| set.optimize_never.iter().any(|one| one.eq_ignore_ascii_case(name));
        let alive: HashSet<u32> = snap.processes.iter().map(|p| p.pid).collect();
        let (stay, back): (Vec<Aside>, Vec<Aside>) = std::mem::take(&mut self.aside).into_iter().partition(|one| !everybody && alive.contains(&one.pid) && !family.contains(&one.pid) && !left(&one.name));
        self.aside = stay;
        if act && !back.is_empty() {
            let table = table_of(&snap.processes, now);
            back.iter().for_each(|one| one.come_forward(&table));
        }
        if busy && fresh && self.busy_since.is_some_and(|since| now - since >= BUSY_S) {
            self.step_back(snap, set, &family, act, now);
        }
        let changed = !back.is_empty() || self.aside.len() != before;
        if changed {
            if let Ok(mut state) = hub().lock() {
                state.aside = self.aside.iter().map(|one| (one.name.clone(), one.since)).collect();
            }
        }
        if self.aside.is_empty() {
            if let Some((since, names)) = self.session.take().filter(|(since, _)| now - since >= 10.0) {
                remember(now, Done::Pace { seconds: now - since, names }, act && !cfg!(test));
            }
        }
        changed
    }

    fn step_back(&mut self, snap: &Snapshot, set: &UserSettings, family: &HashSet<u32>, act: bool, now: f64) {
        let in_the_way: Vec<&ProcSample> = snap.processes.iter().filter(|p| p.cpu_pct >= IN_THE_WAY && !family.contains(&p.pid) && !self.aside.iter().any(|one| one.pid == p.pid)).collect();
        if in_the_way.is_empty() {
            return;
        }
        if now - self.sounds.0 >= 8.0 {
            self.sounds = (now, command::sounding().into_iter().collect());
        }
        for p in in_the_way {
            let started = now - p.elapsed_s;
            let key = (p.pid, started.round() as u64);
            let left = set.optimize_never.iter().any(|one| one.eq_ignore_ascii_case(&p.name));
            if left || self.sounds.1.contains(&p.pid) || self.refused.contains(&key) || crate::limits::holder(p.pid).is_some() || self.kind(p, now).alone.is_some() {
                continue;
            }
            // whoever chose another priority had a reason
            let Some(was) = proc::priority(p.pid).filter(|was| matches!(was, Priority::Normal | Priority::Above)) else {
                self.refused.insert(key);
                continue;
            };
            if act && proc::set_priority(p.pid, Priority::Below).is_err() {
                self.refused.insert(key);
                continue;
            }
            let saves = set.step_saving && proc::efficiency(p.pid) == Some(false) && (!act || proc::set_efficiency(p.pid, true).is_ok());
            self.aside.push(Aside { pid: p.pid, started, name: p.name.clone(), was, saves, since: now });
            let (_, names) = self.session.get_or_insert_with(|| (now, Vec::new()));
            if !names.contains(&p.name) {
                names.push(p.name.clone());
            }
        }
    }
}

impl Aside {
    /// Gives a program its own priority back, and those that it has started in the meantime: they were
    /// born with the low one.
    fn come_forward(&self, table: &[Row]) {
        if !proc::still_runs(self.pid, self.started) {
            return;
        }
        let forward = |pid: u32| {
            // somebody may have chosen another one since
            if proc::priority(pid) == Some(Priority::Below) {
                let _ = proc::set_priority(pid, self.was);
            }
        };
        forward(self.pid);
        if self.saves {
            let _ = proc::set_efficiency(self.pid, false);
        }
        for child in proc::tree(self.pid, table).into_iter().skip(1) {
            if table.iter().any(|(pid, _, born)| *pid == child && *born >= self.since - 1.0) {
                forward(child);
            }
        }
    }

    fn line(&self) -> String {
        format!("{}\t{:.0}\t{:.0}\t{}\t{}\t{}\n", self.pid, self.started, self.since, u8::from(self.was == Priority::Above), u8::from(self.saves), self.name)
    }

    fn parse(line: &str) -> Option<Aside> {
        let mut parts = line.splitn(6, '\t');
        let (pid, started, since) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        let was = if parts.next()? == "1" { Priority::Above } else { Priority::Normal };
        Some(Aside { pid, started, was, saves: parts.next()? == "1", name: parts.next()?.to_owned(), since })
    }
}

fn note_file() -> PathBuf {
    crate::settings::data_dir().join("stepped back.txt")
}

/// Written down in case Pulse is ended by force.
fn note(aside: &[Aside]) {
    if let Ok(mut now) = NOTED.lock() {
        *now = aside.to_vec();
    }
    if aside.is_empty() {
        let _ = std::fs::remove_file(note_file());
    } else {
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        let _ = std::fs::write(note_file(), aside.iter().map(Aside::line).collect::<String>());
    }
}

/// The same for the thread that closes Pulse.
static NOTED: Mutex<Vec<Aside>> = Mutex::new(Vec::new());

fn table_now() -> Vec<Row> {
    win::process_table(&mut Vec::new()).into_iter().map(|row| (row.pid, row.parent_pid, row.created_unix)).collect()
}

/// Whoever is still low from the last time comes forward again.
fn clean_up() {
    let Ok(text) = std::fs::read_to_string(note_file()) else { return };
    let table = table_now();
    text.lines().filter_map(Aside::parse).for_each(|one| one.come_forward(&table));
    let _ = std::fs::remove_file(note_file());
}

/// Everybody comes forward again: Pulse is closing.
pub fn finish() {
    let aside = NOTED.lock().map(|mut aside| std::mem::take(&mut *aside)).unwrap_or_default();
    if !aside.is_empty() {
        let table = table_now();
        aside.iter().for_each(|one| one.come_forward(&table));
        let _ = std::fs::remove_file(note_file());
    }
}

// ---- the memory ---------------------------------------------------------------------------

/// Gives the memory of these programs back to Windows, on a thread of its own.
pub fn take_back(services: &'static Services, resting: &[Rest], by_itself: bool) {
    #[cfg(feature = "samples")]
    if samples::active() {
        samples::take_back(&services.ctx);
        return;
    }
    {
        let Ok(mut state) = hub().lock() else { return };
        if resting.is_empty() || std::mem::replace(&mut state.taking, true) {
            return;
        }
    }
    let list = resting.to_vec();
    let act = services.persist && !dry_run();
    let ctx = services.ctx.clone();
    let work = move || {
        let available = || win::memory_status().map_or(0, |memory| memory.available);
        let before = available();
        let (mut taken, mut programs) = (0, 0);
        for rest in &list {
            let mut reached = false;
            for (pid, started) in &rest.pids {
                if act && proc::still_runs(*pid, *started) {
                    if let Ok(bytes) = command::give_back(*pid) {
                        taken += bytes;
                        reached = true;
                    }
                }
            }
            programs += u32::from(reached);
        }
        // the largest part has to be packed or written to the page file first, which takes seconds
        const STEP: Duration = Duration::from_millis(250);
        let (mut after, mut grew) = (available(), 0);
        for step in 0..40 {
            std::thread::sleep(STEP);
            let now = available();
            if now > after + (8 << 20) {
                grew = step;
            }
            after = after.max(now);
            if step >= 20 && step - grew >= 8 {
                break;
            }
        }
        remember(when::now(), Done::Memory { before, after, taken, programs, by_itself }, act);
        if let Ok(mut state) = hub().lock() {
            state.taking = false;
        }
        ctx.request_repaint();
    };
    if std::thread::Builder::new().name("memory back".to_owned()).spawn(work).is_err() {
        if let Ok(mut state) = hub().lock() {
            state.taking = false;
        }
    }
}

// ---- pictures -----------------------------------------------------------------------------

/// Made-up programs for pictures and films.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    const GIB: f64 = 1_073_741_824.0;
    /// When the memory was taken back in this run.
    static TAKEN: Mutex<Option<f64>> = Mutex::new(None);

    pub fn active() -> bool {
        std::env::var_os("PULSE_SAMPLE_OPTIMIZE").is_some()
    }

    fn bytes(gib: f64) -> u64 {
        (gib * GIB) as u64
    }

    /// A processor that has much to do since a minute and a half.
    pub fn load_at(t: f64) -> f64 {
        let ago = when::now() - t;
        let wave = (t * 0.9).sin() * 4.0 + (t * 0.23).sin() * 5.0;
        if ago < 98.0 || (260.0..330.0).contains(&ago) { 88.0 + wave * 0.7 } else { 34.0 + wave }
    }

    pub fn curves(seconds: f64) -> [Vec<(f64, f64)>; 2] {
        let now = when::now();
        let taken = *TAKEN.lock().unwrap();
        let used = |t: f64| match taken {
            Some(at) if t > at => 75.4,
            _ => 89.3 - ((now - t) / 600.0).powf(0.8) * 21.0 + (t * 0.11).sin() * 0.8,
        };
        let times: Vec<f64> = (0..=300).map(|n| now - seconds + f64::from(n) * seconds / 300.0).collect();
        [times.iter().map(|t| (*t, load_at(*t))).collect(), times.iter().map(|t| (*t, used(*t))).collect()]
    }

    pub fn aside() -> Vec<(String, f64)> {
        let now = when::now();
        if stepping() { vec![("python".to_owned(), now - 95.0), ("Backup".to_owned(), now - 61.0)] } else { Vec::new() }
    }

    /// The switch on the page does what it would do.
    fn stepping() -> bool {
        crate::engine::settings().step_on
    }

    pub fn log() -> Vec<(f64, Done)> {
        let now = when::now();
        let memory = |before: f64, after: f64, taken: f64, programs: u32, by_itself: bool| Done::Memory { before: bytes(before), after: bytes(after), taken: bytes(taken), programs, by_itself };
        let pace = |seconds: f64, names: &[&str]| Done::Pace { seconds, names: names.iter().map(|name| name.to_string()).collect() };
        let mut log = vec![
            (now - 26.0 * 3600.0, memory(3.6, 6.9, 5.1, 19, true)),
            (now - 9.0 * 3600.0, pace(1260.0, &["python", "Backup"])),
            (now - 5.2 * 3600.0, memory(3.1, 6.2, 4.4, 17, true)),
            (now - 2.4 * 3600.0, pace(415.0, &["python"])),
            (now - 1.1 * 3600.0, pace(188.0, &["python", "Photo Editor"])),
        ];
        if let Some(t) = *TAKEN.lock().unwrap() {
            log.push((t, memory(3.4, 7.8, 5.9, 14, false)));
        }
        log
    }

    pub fn take_back(ctx: &egui::Context) {
        if let Ok(mut state) = hub().lock() {
            state.taking = true;
        }
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1600));
            *TAKEN.lock().unwrap() = Some(when::now());
            if let Ok(mut state) = hub().lock() {
                state.taking = false;
            }
            ctx.request_repaint();
        });
    }

    pub fn picture() -> Arc<Picture> {
        let now = when::now();
        let taken = TAKEN.lock().unwrap().is_some();
        let left = if taken { 0.09 } else { 1.0 };
        let rest = |name: &str, memory: f64, promised: f64, count: u32, last: Option<f64>| Rest {
            name: name.to_owned(),
            path: format!(r"C:\Program Files\{name}\{name}.exe"),
            pids: (0..count).map(|n| (n + 4000, now - 9000.0)).collect(),
            memory: bytes(memory * left),
            promised: bytes(promised),
            last: last.map(|hours| now - hours * 3600.0),
        };
        let resting = vec![
            rest("Photo Editor", 1.42, 2.1, 3, Some(1.6)),
            rest("Browser", 1.31, 2.6, 14, Some(0.7)),
            rest("Chat", 0.84, 1.3, 6, Some(2.2)),
            rest("Video Call", 0.71, 0.9, 5, Some(5.1)),
            rest("Game Shop", 0.52, 0.7, 7, None),
            rest("Music", 0.41, 0.6, 4, Some(3.3)),
            rest("Notes", 0.28, 0.4, 2, Some(8.4)),
            rest("Mail", 0.24, 0.5, 3, Some(1.1)),
            rest("Cloud Drive", 0.13, 0.2, 1, None),
            rest("Printer Tools", 0.07, 0.1, 2, None),
        ];
        let wave = ((now * 0.7).sin() * 1.6) as f32;
        let busy = |name: &str, cpu: f32, pace: Pace| Busy { name: name.to_owned(), path: format!(r"C:\Program Files\{name}\{name}.exe"), cpu: (cpu + wave * cpu / 40.0).max(0.1), pace };
        let background = vec![
            busy("python", 38.0, if stepping() { Pace::Aside(now - 95.0) } else { Pace::Normal }),
            busy("Backup", 11.5, if stepping() { Pace::Aside(now - 61.0) } else { Pace::Normal }),
            busy("Music", 1.4, Pace::Sound),
            busy("MsMpEng", 1.1, Pace::Alone(Alone::Windows)),
            busy("Updater", 0.9, Pace::Limited),
            busy("Browser", 0.4, Pace::Normal),
        ];
        let (available, empty) = if taken { (bytes(7.8), bytes(3.9)) } else { (bytes(3.4), bytes(0.3)) };
        Arc::new(Picture { t: now, front: "Racing Legends".to_owned(), total: bytes(31.7), available, empty, core: bytes(1.4), in_front: bytes(6.8), in_use: bytes(7.4), at_rest: resting.iter().map(|rest| rest.memory).sum(), resting, background })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(name: &str, pid: u32, parent: u32, cpu: f32) -> ProcSample {
        ProcSample { name: name.to_owned(), pid, parent_pid: Some(parent), cpu_pct: cpu, elapsed_s: 5000.0 - pid as f64, ws_private: 100 << 20, ..ProcSample::default() }
    }

    #[test]
    fn a_program_in_front_brings_its_family() {
        let all = [process("explorer", 10, 1, 0.0), process("Terminal", 20, 10, 0.0), process("python", 30, 20, 9.0), process("Terminal", 40, 10, 0.0), process("chrome", 50, 10, 0.0)];
        let family = |front| {
            let mut family: Vec<u32> = front_family(&all, Some(front)).into_iter().collect();
            family.sort_unstable();
            family
        };
        assert_eq!(family(20), [20, 30, 40]);
        assert_eq!(family(10), [10], "the desktop is no family of everything");
        assert!(front_family(&all, None).is_empty() && front_family(&all, Some(99)).is_empty());
    }

    #[test]
    fn some_are_never_touched() {
        assert_eq!(why_alone(std::process::id(), "x", ""), Some(Alone::Pulse));
        assert_eq!(why_alone(500, "vgc", r"C:\Program Files\Riot Vanguard\vgc.exe"), Some(Alone::Guard));
        assert_eq!(why_alone(500, "EasyAntiCheat_EOS", r"C:\x\y.exe"), Some(Alone::Guard));
        assert_eq!(why_alone(500, "StartMenuExperienceHost", &format!(r"{}\SystemApps\a\b.exe", crate::sources::wincheck::windows_folder())), Some(Alone::Windows));
        assert_eq!(why_alone(500, "lsass", ""), Some(Alone::Windows));
        assert_eq!(why_alone(500, "photoshop", r"C:\Program Files\Adobe\photoshop.exe"), None);
    }

    #[test]
    fn what_was_done_is_read_back() {
        let memory = Done::Memory { before: 5, after: 9, taken: 7, programs: 3, by_itself: true };
        let pace = Done::Pace { seconds: 61.0, names: vec!["a b".to_owned(), "c".to_owned()] };
        assert_eq!(Done::parse(&memory.line(12.0)), Some((12.0, memory.clone())));
        assert_eq!(Done::parse(&pace.line(13.0)), Some((13.0, pace)));
        assert_eq!((memory.came(), Done::parse("nonsense")), (4, None));
        let aside = Aside { pid: 7, started: 100.0, name: "a\tb".to_owned(), was: Priority::Above, saves: true, since: 200.0 };
        assert_eq!(Aside::parse(aside.line().trim_end()), Some(aside));
    }

    /// The whole way with a process of its own: busy, still busy, in front, busy again, calm.
    #[test]
    fn a_busy_processor_makes_room() {
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new("ping.exe").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).creation_flags(0x0800_0000).spawn().unwrap();
        let pid = child.id();
        proc::set_priority(pid, Priority::Normal).unwrap();
        let started = proc::started_unix(pid).unwrap();
        let mut keeper = Keeper::default();
        // the program lies in the folder of Windows, which would protect it
        keeper.kinds.insert(pid, (started, Kind { path: r"C:\Apps\ping.exe".to_owned(), alone: None }));
        let mut set = UserSettings { step_on: true, step_from: 80.0, ..UserSettings::default() };
        let mut at = |load: f32, now: f64, front: Option<u32>, set: &UserSettings| {
            let mut snap = Snapshot { t_unix: now, ..Snapshot::default() };
            snap.cpu.load = Some(load);
            snap.processes = vec![ProcSample { name: "ping".to_owned(), pid, parent_pid: Some(1), cpu_pct: 40.0, elapsed_s: now - started, ..ProcSample::default() }];
            keeper.pace_without_note(&snap, set, front, true, true, now);
            proc::priority(pid)
        };
        let begun = when::now();
        assert_eq!(at(95.0, begun, None, &set), Some(Priority::Normal), "a moment of work is no reason");
        assert_eq!(at(95.0, begun + 4.0, None, &set), Some(Priority::Below));
        assert_eq!(at(70.0, begun + 6.0, None, &set), Some(Priority::Below), "a little less is not calm");
        assert_eq!(at(95.0, begun + 8.0, Some(pid), &set), Some(Priority::Normal), "in front it goes first");
        assert_eq!(at(95.0, begun + 12.0, None, &set), Some(Priority::Below));
        assert_eq!(at(20.0, begun + 14.0, None, &set), Some(Priority::Below));
        assert_eq!(at(20.0, begun + 21.0, None, &set), Some(Priority::Normal), "calm for a while");
        assert_eq!(at(95.0, begun + 23.0, None, &set), Some(Priority::Normal));
        assert_eq!(at(95.0, begun + 27.0, None, &set), Some(Priority::Below));
        set.optimize_never = vec!["ping".to_owned()];
        assert_eq!(at(95.0, begun + 28.0, None, &set), Some(Priority::Normal), "the user said no");
        set.optimize_never.clear();
        assert_eq!(at(95.0, begun + 29.0, None, &set), Some(Priority::Below));
        set.step_on = false;
        assert_eq!(at(95.0, begun + 30.0, None, &set), Some(Priority::Normal), "switched off");
        let _ = child.kill();
        let _ = child.wait();
    }

    /// With processes of its own: one steps back, what it starts meanwhile is born low, and both come
    /// forward again.
    #[test]
    fn a_program_steps_back_and_comes_forward() {
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "ping -n 3 127.0.0.1 >nul & ping -n 20 127.0.0.1 >nul"]).creation_flags(0x0800_0000).spawn().unwrap();
        let pid = child.id();
        // whoever runs the tests may have stepped back himself
        proc::set_priority(pid, Priority::Normal).unwrap();
        let started = proc::started_unix(pid).unwrap();
        assert!(command::may_change(pid) && !command::may_change(4));
        std::thread::sleep(Duration::from_millis(1200));
        let aside = Aside { pid, started, name: "cmd".to_owned(), was: Priority::Normal, saves: false, since: when::now() };
        proc::set_priority(pid, Priority::Below).unwrap();
        let born = |table: &[Row]| table.iter().find(|(_, parent, born)| *parent == pid && *born > aside.since).map(|row| row.0);
        let mut table = table_now();
        for _ in 0..80 {
            if born(&table).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            table = table_now();
        }
        let second = born(&table).expect("the second one was started");
        assert_eq!((proc::priority(pid), proc::priority(second)), (Some(Priority::Below), Some(Priority::Below)));
        aside.come_forward(&table);
        assert_eq!((proc::priority(pid), proc::priority(second)), (Some(Priority::Normal), Some(Priority::Normal)));
        let _ = proc::end(second, "ping");
        let _ = child.kill();
        let _ = child.wait();
        // one that has ended is no trouble
        aside.come_forward(&[]);
    }
}
