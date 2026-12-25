//! What every game ran like, session by session: how long, how many frames, how evenly, and what the PC did
//! meanwhile. The frames are measured for the FPS page anyway; here they are added up and kept, so that
//! one day can be compared with another, and one setting with another.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::framestats::{STUTTER, STUTTER_MS};
use crate::settings::UserSettings;
use crate::snapshot::{FpsProcess, GpuSample, Snapshot};
use crate::sources::{etw, win};
use crate::tabs::{gpu_load, gpu_temp, gpu_vram};
use crate::training::Mean;

/// A session is kept from this many seconds of drawing on.
const LEAST_S: f64 = 60.0;
/// It is over when nothing was drawn for this long.
const END_AFTER_S: f64 = 600.0;
/// Slower than this it is no game.
const LEAST_FPS: f32 = 15.0;
/// A program outside of the full screen has to use this much of a graphics card (in %) to count as a game.
const LEAST_CARD: f32 = 12.0;
/// The frames of a moment are complete after this many seconds.
const DELAY_S: f64 = 3.0;
/// Points of the curve while it grows, and in the file.
const POINTS: usize = 480;
const KEPT_POINTS: usize = 240;
/// Sessions that are kept.
const KEEP: usize = 400;
const SAVE_EVERY_S: f64 = 60.0;

/// These draw all the time as well, when a video plays or something in them moves. They are kept only
/// when somebody watches them.
const NO_GAMES: [&str; 40] = [
    "chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "msedgewebview2", "discord", "teams", "ms-teams", "slack", "zoom", "whatsapp",
    "whatsapp.root", "telegram", "signal", "skype", "spotify", "vlc", "mpc-hc64", "potplayermini64", "obs64", "code", "devenv", "cursor", "explorer",
    "applicationframehost", "steamwebhelper", "steam", "epicgameslauncher", "riotclientux", "riotclientuxrender", "searchhost", "startmenuexperiencehost",
    "shellexperiencehost", "textinputhost", "taskmgr", "pulse", "vector",
];

// ---- how long the frames took ----------------------------------------------------------------------

/// How many frames took how long. The columns grow by two percent, from a quarter of a millisecond to two
/// seconds, so the lows are exact to one percent at any frame rate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Times(Vec<u32>);

const FIRST_MS: f32 = 0.25;
const GROWTH: f32 = 1.02;
const COLUMNS: usize = 455;

impl Times {
    fn column(ms: f32) -> usize {
        (((ms / FIRST_MS).max(1.0).ln() / GROWTH.ln()) as usize).min(COLUMNS - 1)
    }

    fn time(column: usize) -> f32 {
        FIRST_MS * GROWTH.powf(column as f32 + 0.5)
    }

    fn add(&mut self, ms: f32) {
        self.0.resize(COLUMNS, 0);
        self.0[Self::column(ms)] += 1;
    }

    /// The time that only this share of the frames exceeds; None with too few frames to say so.
    pub fn exceeded_by(&self, share: f32) -> Option<f32> {
        let count: u64 = self.0.iter().map(|count| u64::from(*count)).sum();
        let mut left = (count as f64 * f64::from(share)).ceil() as u64;
        if count == 0 || (count as f64) * f64::from(share) < 1.0 {
            return None;
        }
        for (column, frames) in self.0.iter().enumerate().rev() {
            if u64::from(*frames) >= left {
                return Some(Self::time(column));
            }
            left -= u64::from(*frames);
        }
        None
    }

    /// The share of the frames in columns of the same width, `step` ms each; the last one has all the longer ones.
    pub fn even_columns(&self, step: f32, count: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; count.max(1)];
        let whole = self.0.iter().map(|count| *count as f32).sum::<f32>().max(1.0);
        for (column, frames) in self.0.iter().enumerate().filter(|(_, frames)| **frames > 0) {
            // a column of the record can reach over several of these
            let (from, to) = (FIRST_MS * GROWTH.powi(column as i32), FIRST_MS * GROWTH.powi(column as i32 + 1));
            let (first, last) = ((from / step) as usize, (to / step) as usize);
            for at in first..=last {
                let part = (to.min((at + 1) as f32 * step) - from.max(at as f32 * step)) / (to - from);
                out[at.min(count - 1)] += *frames as f32 / whole * part.max(0.0);
            }
        }
        out
    }

    fn save(&self) -> String {
        let filled = self.0.iter().enumerate().filter(|(_, count)| **count > 0);
        filled.map(|(column, count)| format!("{column}:{count}")).collect::<Vec<_>>().join(" ")
    }

    fn load(text: &str) -> Times {
        let mut times = Times(vec![0; COLUMNS]);
        for (column, count) in text.split(' ').filter_map(|part| part.split_once(':')) {
            if let (Ok(column), Ok(count)) = (column.parse::<usize>(), count.parse::<u32>()) {
                times.0[column.min(COLUMNS - 1)] += count;
            }
        }
        times
    }
}

// ---- a session ------------------------------------------------------------------------------------

/// One point of the curve; a value that is not known is NaN.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub fps: f32,
    /// The rate that 99 % of the frames in this stretch reached.
    pub low: f32,
    /// Load of the graphics card in %, its temperature, load of the processor in %.
    pub card: f32,
    pub temp: f32,
    pub cpu: f32,
}

impl Point {
    const NOTHING: Point = Point { fps: f32::NAN, low: f32::NAN, card: f32::NAN, temp: f32::NAN, cpu: f32::NAN };

    fn numbers(self) -> [f32; 5] {
        [self.fps, self.low, self.card, self.temp, self.cpu]
    }
}

#[derive(Clone, Debug, Default)]
pub struct Session {
    /// Its start in milliseconds, which no other session on this PC has.
    pub id: u64,
    pub pid: u32,
    pub program: String,
    pub path: String,
    pub started: f64,
    /// When the last frame came.
    pub ended: f64,
    /// Seconds in which it drew frame after frame. The rest of the time it was minimised or behind others.
    pub played_s: f64,
    pub frames: u64,
    pub times: Times,
    pub worst_ms: f32,
    pub stutters: u32,
    /// "1920 x 1080, 144 Hz".
    pub screen: String,
    pub gpu: String,
    pub driver: String,
    pub card: Mean,
    pub temp: Mean,
    pub power: Mean,
    pub cpu: Mean,
    /// Its busiest thread, in % of one processor thread.
    pub thread: Mean,
    pub max_temp: f32,
    pub vram: u64,
    pub vram_total: u64,
    /// Seconds of play on battery.
    pub battery_s: f64,
    /// Seconds between two points of the curve.
    pub step: f32,
    pub curve: Vec<Point>,
    pub note: String,
}

impl Session {
    pub fn average(&self) -> Option<f32> {
        (self.played_s > 0.0 && self.frames > 0).then(|| (self.frames as f64 / self.played_s) as f32)
    }

    /// The rate that 99 % (99.9 %) of the frames reached.
    pub fn low_1pct(&self) -> Option<f32> {
        self.times.exceeded_by(0.01).map(|ms| 1000.0 / ms)
    }

    pub fn low_01pct(&self) -> Option<f32> {
        self.times.exceeded_by(0.001).map(|ms| 1000.0 / ms)
    }

    pub fn stutters_per_min(&self) -> f32 {
        if self.played_s < 1.0 { 0.0 } else { (f64::from(self.stutters) / self.played_s * 60.0) as f32 }
    }

    /// Mostly on battery, where Windows and the drivers hold the speed back.
    pub fn on_battery(&self) -> bool {
        self.battery_s > self.played_s * 0.5
    }

    /// One line of text for the file.
    fn save(&self) -> String {
        let number = |v: f32| if v.is_finite() { format!("{v:.0}") } else { String::new() };
        let curve: Vec<String> = self.curve.iter().map(|point| point.numbers().map(number).join(",")).collect();
        let fields = [
            ("id", self.id.to_string()),
            ("pid", self.pid.to_string()),
            ("program", self.program.clone()),
            ("path", self.path.clone()),
            ("started", format!("{:.0}", self.started)),
            ("ended", format!("{:.0}", self.ended)),
            ("played", format!("{:.1}", self.played_s)),
            ("frames", self.frames.to_string()),
            ("times", self.times.save()),
            ("worst", format!("{:.1}", self.worst_ms)),
            ("stutters", self.stutters.to_string()),
            ("screen", self.screen.clone()),
            ("gpu", self.gpu.clone()),
            ("driver", self.driver.clone()),
            ("card", self.card.save()),
            ("temp", self.temp.save()),
            ("power", self.power.save()),
            ("cpu", self.cpu.save()),
            ("thread", self.thread.save()),
            ("max_temp", format!("{:.0}", self.max_temp)),
            ("vram", self.vram.to_string()),
            ("vram_total", self.vram_total.to_string()),
            ("battery", format!("{:.0}", self.battery_s)),
            ("step", self.step.to_string()),
            ("curve", curve.join(";")),
            ("note", self.note.clone()),
        ];
        let clean = |value: &str| value.replace(['\t', '\n', '\r'], " ");
        fields.iter().filter(|(_, value)| !value.is_empty()).map(|(key, value)| format!("{key}={}", clean(value))).collect::<Vec<_>>().join("\t")
    }

    fn load(line: &str) -> Option<Session> {
        let mut s = Session::default();
        for (key, value) in line.trim_end().split('\t').filter_map(|part| part.split_once('=')) {
            let number = || value.parse::<f64>().unwrap_or(0.0);
            let words = || value.to_owned();
            match key {
                "id" => s.id = value.parse().unwrap_or(0),
                "pid" => s.pid = value.parse().unwrap_or(0),
                "program" => s.program = words(),
                "path" => s.path = words(),
                "started" => s.started = number(),
                "ended" => s.ended = number(),
                "played" => s.played_s = number(),
                "frames" => s.frames = value.parse().unwrap_or(0),
                "times" => s.times = Times::load(value),
                "worst" => s.worst_ms = number() as f32,
                "stutters" => s.stutters = value.parse().unwrap_or(0),
                "screen" => s.screen = words(),
                "gpu" => s.gpu = words(),
                "driver" => s.driver = words(),
                "card" => s.card = Mean::load(value),
                "temp" => s.temp = Mean::load(value),
                "power" => s.power = Mean::load(value),
                "cpu" => s.cpu = Mean::load(value),
                "thread" => s.thread = Mean::load(value),
                "max_temp" => s.max_temp = number() as f32,
                "vram" => s.vram = value.parse().unwrap_or(0),
                "vram_total" => s.vram_total = value.parse().unwrap_or(0),
                "battery" => s.battery_s = number(),
                "step" => s.step = number() as f32,
                "curve" => {
                    let point = |text: &str| {
                        let mut numbers = text.split(',').map(|v| v.parse().unwrap_or(f32::NAN));
                        let mut next = || numbers.next().unwrap_or(f32::NAN);
                        Point { fps: next(), low: next(), card: next(), temp: next(), cpu: next() }
                    };
                    s.curve = value.split(';').map(point).collect();
                }
                "note" => s.note = words(),
                _ => {}
            }
        }
        (s.id != 0 && !s.program.is_empty() && s.started > 0.0).then_some(s)
    }
}

/// Two points of the curve become one: the averages, and the lower one of the lows.
fn halve(curve: &[Point]) -> Vec<Point> {
    let known = |a: f32, b: f32, both: fn(f32, f32) -> f32| match (a.is_finite(), b.is_finite()) {
        (true, true) => both(a, b),
        (true, false) => a,
        _ => b,
    };
    let mean = |a: f32, b: f32| known(a, b, |a, b| (a + b) / 2.0);
    curve
        .chunks(2)
        .map(|pair| match pair {
            [a, b] => Point { fps: mean(a.fps, b.fps), low: known(a.low, b.low, f32::min), card: mean(a.card, b.card), temp: mean(a.temp, b.temp), cpu: mean(a.cpu, b.cpu) },
            one => one[0],
        })
        .collect()
}

// ---- while it runs ----------------------------------------------------------------------------------

struct Live {
    session: Session,
    /// Up to here the frames are counted (unix time).
    seen: f64,
    /// It is a game, or somebody watches it.
    kept: bool,
    /// It covered the screen, or its window was in front: from then on only the time in front counts.
    full: bool,
    was_in_front: bool,
    /// Its own share of the graphics card.
    share: Mean,
    /// The present step of the curve: the times of its frames, and what the PC did.
    frames: Vec<f32>,
    step: [Mean; 3],
}

impl Live {
    fn begin(program: &FpsProcess, now: f64) -> Live {
        let session = Session { id: (now * 1000.0) as u64, pid: program.pid, program: program.name.clone(), started: now, ended: now, step: 1.0, ..Session::default() };
        Live::of(session, now)
    }

    fn of(session: Session, now: f64) -> Live {
        Live { session, seen: now, kept: false, full: false, was_in_front: false, share: Mean::default(), frames: Vec::new(), step: Default::default() }
    }

    fn step_ends(&self) -> f64 {
        self.session.started + (self.session.curve.len() + 1) as f64 * f64::from(self.session.step)
    }

    fn close_step(&mut self) {
        let mut point = Point { card: self.step[0].get().unwrap_or(f32::NAN), temp: self.step[1].get().unwrap_or(f32::NAN), cpu: self.step[2].get().unwrap_or(f32::NAN), ..Point::NOTHING };
        if !self.frames.is_empty() {
            let whole: f32 = self.frames.iter().sum();
            point.fps = self.frames.len() as f32 * 1000.0 / whole.max(0.01);
            self.frames.sort_by(f32::total_cmp);
            let slow = (self.frames.len() as f32 * 0.01).ceil() as usize;
            point.low = 1000.0 / self.frames[self.frames.len() - slow.clamp(1, self.frames.len())].max(0.01);
        } else {
            point = Point::NOTHING;
        }
        self.frames.clear();
        self.step = Default::default();
        self.session.curve.push(point);
        if self.session.curve.len() >= POINTS {
            self.session.curve = halve(&self.session.curve);
            self.session.step *= 2.0;
        }
    }

    /// Counts the frames that came since the last time: when each ended (unix time) and how long it took.
    fn take(&mut self, frames: &[(f64, f32)], usual_ms: f32) {
        let seen = self.seen;
        for (end, ms) in frames.iter().filter(|(end, ms)| *end > seen && *ms > 0.0 && *ms < 2000.0) {
            while *end >= self.step_ends() {
                self.close_step();
            }
            self.frames.push(*ms);
            let session = &mut self.session;
            session.frames += 1;
            session.played_s += f64::from(*ms) / 1000.0;
            session.times.add(*ms);
            session.worst_ms = session.worst_ms.max(*ms);
            session.stutters += u32::from(usual_ms > 0.0 && *ms > STUTTER * usual_ms && *ms > STUTTER_MS);
            session.ended = *end;
        }
        if let Some((end, _)) = frames.last() {
            self.seen = self.seen.max(*end);
        }
    }

    /// What the PC does while it is played.
    fn note_pc(&mut self, program: &FpsProcess, snap: &Snapshot, dt: f64) {
        let gpu = card_of(snap, program.pid);
        let (load, temp) = (gpu.and_then(gpu_load), gpu.and_then(gpu_temp));
        let cpu = snap.cpu.load;
        for (mean, value) in self.step.iter_mut().zip([load, temp, cpu]) {
            mean.add(value, dt);
        }
        let session = &mut self.session;
        session.card.add(load, dt);
        session.temp.add(temp, dt);
        session.power.add(gpu.and_then(|gpu| gpu.nvml.as_ref()?.power_w), dt);
        session.cpu.add(cpu, dt);
        session.thread.add(program.thread_pct, dt);
        session.max_temp = session.max_temp.max(temp.unwrap_or(0.0));
        if let Some(gpu) = gpu {
            let (used, total) = gpu_vram(gpu);
            session.vram = session.vram.max(used.unwrap_or(0));
            session.vram_total = total;
            if session.gpu != gpu.name {
                session.gpu = gpu.name.clone();
            }
        }
        if snap.power.ac_online == Some(false) {
            session.battery_s += dt;
        }
        let share = snap.gpus.iter().flat_map(|gpu| &gpu.procs).filter(|p| p.pid == program.pid).map(|p| p.pct).fold(0.0, f32::max);
        self.share.add(Some(share), dt);
    }

    /// Ready for the file.
    fn finished(mut self) -> Session {
        if !self.frames.is_empty() {
            self.close_step();
        }
        let curve = &mut self.session.curve;
        while curve.last().is_some_and(|point| !point.fps.is_finite()) {
            curve.pop();
        }
        while curve.len() > KEPT_POINTS {
            *curve = halve(curve);
            self.session.step *= 2.0;
        }
        self.session
    }
}

/// The card a program draws with: the one it keeps busiest.
fn card_of(snap: &Snapshot, pid: u32) -> Option<&GpuSample> {
    let share = |gpu: &GpuSample| gpu.procs.iter().filter(|p| p.pid == pid).map(|p| p.pct).fold(0.0, f32::max);
    // of equals the first one, which is the one with the most memory
    snap.gpus.iter().rev().max_by(|a, b| share(a).total_cmp(&share(b)))
}

// ---- all of them ------------------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    active: Vec<Live>,
    /// The oldest first; None until somebody wants to see them.
    past: Option<Arc<Vec<Session>>>,
    begun: bool,
    ticked: f64,
    saved: f64,
}

pub type Hub = Arc<Mutex<State>>;

pub fn new_hub() -> Hub {
    Hub::default()
}

fn past_file() -> PathBuf {
    crate::settings::data_dir().join("fps-sessions.txt")
}

fn active_file() -> PathBuf {
    crate::settings::data_dir().join("fps-active.txt")
}

fn read_file(path: PathBuf) -> Vec<Session> {
    std::fs::read_to_string(path).map(|text| text.lines().filter_map(Session::load).collect()).unwrap_or_default()
}

/// Writes next to the file and swaps, so a power cut never leaves half a file.
fn write_file<'a>(path: PathBuf, sessions: impl Iterator<Item = &'a Session>) {
    let text: String = sessions.map(|session| session.save() + "\n").collect();
    if text.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    let temp = path.with_extension("tmp");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(&temp, path);
    }
}

fn append(session: &Session) {
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(past_file()) {
        let _ = std::io::Write::write_all(&mut file, (session.save() + "\n").as_bytes());
    }
}

impl State {
    /// Goes on with the sessions that were running when Pulse ended, if the game still runs.
    fn resume(&mut self, snap: &Snapshot) {
        for session in read_file(active_file()) {
            let runs = snap.processes.iter().any(|p| p.pid == session.pid && p.name == session.program && snap.t_unix - p.elapsed_s < session.started + 5.0);
            if runs && snap.t_unix - session.ended < END_AFTER_S {
                let mut live = Live::of(session, snap.t_unix);
                live.kept = true;
                self.active.push(live);
            } else {
                append(&session);
            }
        }
        write_file(active_file(), std::iter::empty());
    }

    fn add_past(&mut self, session: &Session, persist: bool) {
        if persist {
            append(session);
        }
        if let Some(past) = &mut self.past {
            Arc::make_mut(past).push(session.clone());
        }
    }

    fn all_past(&mut self) -> Arc<Vec<Session>> {
        let past = self.past.get_or_insert_with(|| {
            #[cfg(feature = "samples")]
            if std::env::var_os("PULSE_SAMPLE_HISTORY").is_some() {
                return Arc::new(samples::sessions(crate::when::now()));
            }
            let mut sessions = read_file(past_file());
            if sessions.len() > KEEP {
                sessions.drain(..sessions.len() - KEEP);
                write_file(past_file(), sessions.iter());
            }
            Arc::new(sessions)
        });
        Arc::clone(past)
    }
}

/// Adds what came since the last reading; returns the sessions that are over now.
pub fn tick(hub: &Hub, snap: &Snapshot, set: &UserSettings, persist: bool) -> Vec<Session> {
    let Ok(mut state) = hub.lock() else { return Vec::new() };
    if !set.fps_log {
        state.active.clear();
        return Vec::new();
    }
    if state.active.is_empty() && (!snap.fps.running || snap.fps.processes.is_empty()) {
        return Vec::new();
    }
    let now = snap.t_unix;
    if !state.begun {
        state.begun = true;
        if persist {
            state.resume(snap);
        }
    }
    let dt = (now - state.ticked).clamp(0.0, 5.0);
    state.ticked = now;
    let name_of = |pid: u32| snap.processes.iter().find(|p| p.pid == pid).map(|p| p.name.as_str());
    let front = win::program_in_front();
    let covering = win::full_screen_program();

    for program in &snap.fps.processes {
        let watched = set.fps_slot(&program.name).is_some();
        let unwanted = !watched && NO_GAMES.iter().any(|name| name.eq_ignore_ascii_case(&program.name));
        if program.compositor || program.paused.is_some() || !program.steady() || unwanted || set.fps_not.contains(&program.name) {
            continue;
        }
        let known = state.active.iter().position(|live| live.session.pid == program.pid && live.session.program == program.name);
        let at = match known {
            Some(at) => at,
            None if program.fps >= LEAST_FPS => {
                state.active.push(Live::begin(program, now));
                state.active.len() - 1
            }
            None => continue,
        };
        let live = &mut state.active[at];
        let is_it = |pid: Option<u32>| pid.is_some_and(|pid| pid == program.pid || name_of(pid) == Some(program.name.as_str()));
        let in_front = is_it(front);
        live.was_in_front |= in_front;
        live.full |= is_it(covering);
        // behind other windows a game often draws less on purpose
        if live.was_in_front && !in_front && !watched {
            live.seen = now;
            continue;
        }
        let frames = etw::recent_frames(program.pid, (now - live.seen + DELAY_S).clamp(2.0, 60.0), None).frames;
        live.take(&frames, program.minute.median_ms);
        live.note_pc(program, snap, dt);
        if !live.kept && live.session.played_s >= LEAST_S && (watched || live.full || live.share.get().is_some_and(|share| share >= LEAST_CARD)) {
            live.kept = true;
            let (wide, high, hz) = win::display_mode();
            live.session.screen = format!("{wide} x {high}, {hz} Hz");
            live.session.path = win::process_image_name(program.pid).unwrap_or_default();
            live.session.driver = card_of(snap, program.pid).and_then(|gpu| gpu.nvml.as_ref()).map(|nvml| nvml.driver.clone()).unwrap_or_default();
        }
    }

    // a stretch without frames is a gap in the curve
    for live in &mut state.active {
        while now - DELAY_S >= live.step_ends() {
            live.close_step();
        }
    }
    let gone = |live: &Live| {
        let runs = snap.processes.is_empty() || snap.processes.iter().any(|p| p.pid == live.session.pid);
        !runs || now - live.session.ended > END_AFTER_S
    };
    let mut over = Vec::new();
    let mut at = 0;
    while at < state.active.len() {
        if gone(&state.active[at]) {
            let live = state.active.remove(at);
            if live.kept {
                over.push(live.finished());
            }
        } else {
            at += 1;
        }
    }
    for session in &over {
        state.add_past(session, persist);
    }
    if persist && (!over.is_empty() || now - state.saved > SAVE_EVERY_S) && (state.saved > 0.0 || state.active.iter().any(|live| live.kept)) {
        state.saved = now;
        save(&state);
    }
    over
}

fn save(state: &State) {
    write_file(active_file(), state.active.iter().filter(|live| live.kept).map(|live| &live.session));
}

/// Writes the sessions that are running (Pulse or Windows is closing).
pub fn save_now(hub: &Hub) {
    if let Ok(state) = hub.lock() {
        if state.active.iter().any(|live| live.kept) {
            save(&state);
        }
    }
}

/// The sessions of the past, the oldest first, and the ones that are running.
pub fn all(hub: &Hub) -> (Arc<Vec<Session>>, Vec<Session>) {
    match hub.lock() {
        Ok(mut state) => (state.all_past(), state.active.iter().filter(|live| live.kept).map(|live| live.session.clone()).collect()),
        Err(_) => Default::default(),
    }
}

fn change(hub: &Hub, persist: bool, work: impl FnOnce(&mut Vec<Session>)) {
    if let Ok(mut state) = hub.lock() {
        let mut past = state.all_past();
        work(Arc::make_mut(&mut past));
        if persist {
            write_file(past_file(), past.iter());
        }
        state.past = Some(past);
    }
}

pub fn delete(hub: &Hub, ids: &[u64], persist: bool) {
    change(hub, persist, |past| past.retain(|session| !ids.contains(&session.id)));
}

pub fn set_note(hub: &Hub, id: u64, note: &str, persist: bool) {
    let note: String = note.chars().filter(|c| !c.is_control()).take(300).collect();
    change(hub, persist, |past| {
        if let Some(session) = past.iter_mut().find(|session| session.id == id) {
            session.note = note;
        }
    });
}

/// All sessions as a table for Excel.
pub fn csv(sessions: &[&Session], utc_offset: i64) -> String {
    let mut out = "date,program,seconds played,frames,average fps,1% low fps,0.1% low fps,longest frame ms,stutters,GPU load %,GPU temperature C,highest GPU temperature C,CPU load %,screen,GPU,driver,on battery,note\n".to_owned();
    let number = |v: Option<f32>| v.map(|v| format!("{v:.1}")).unwrap_or_default();
    let words = |v: &str| format!("\"{}\"", v.replace('"', "'"));
    for s in sessions {
        let row = [
            words(&crate::when::date_time(s.started, utc_offset)),
            words(&s.program),
            format!("{:.0}", s.played_s),
            s.frames.to_string(),
            number(s.average()),
            number(s.low_1pct()),
            number(s.low_01pct()),
            format!("{:.1}", s.worst_ms),
            s.stutters.to_string(),
            number(s.card.get()),
            number(s.temp.get()),
            if s.max_temp > 0.0 { format!("{:.0}", s.max_temp) } else { String::new() },
            number(s.cpu.get()),
            words(&s.screen),
            words(&s.gpu),
            words(&s.driver),
            if s.on_battery() { "yes" } else { "no" }.to_owned(),
            words(&s.note),
        ];
        out.push_str(&(row.join(",") + "\n"));
    }
    out
}

#[cfg(feature = "samples")]
mod samples {
    use super::*;

    /// Made-up sessions of the last weeks, for pictures.
    pub fn sessions(now: f64) -> Vec<Session> {
        // days ago, hour of the day, minutes, average, share of late frames, temperature, on battery, note
        const RACER: [(f64, f64, f64, f32, f32, f32, bool, &str); 9] = [
            (19.0, 20.4, 74.0, 97.0, 0.016, 79.0, false, ""),
            (17.0, 21.1, 52.0, 95.0, 0.018, 81.0, false, "Ultra settings"),
            (14.0, 19.8, 88.0, 112.0, 0.011, 76.0, false, "High settings"),
            (12.0, 22.0, 41.0, 58.0, 0.031, 66.0, true, "On the train"),
            (10.0, 20.7, 96.0, 110.0, 0.012, 77.0, false, ""),
            (7.0, 18.9, 63.0, 113.0, 0.010, 75.0, false, ""),
            (5.0, 21.5, 47.0, 124.0, 0.007, 73.0, false, "New driver"),
            (3.0, 20.2, 109.0, 126.0, 0.006, 72.0, false, ""),
            (1.0, 19.6, 81.0, 127.0, 0.006, 72.0, false, ""),
        ];
        const DRIFT: [(f64, f64, f64, f32, f32, f32, bool, &str); 5] = [
            (18.0, 17.0, 35.0, 142.0, 0.008, 70.0, false, ""),
            (13.0, 18.2, 58.0, 139.0, 0.009, 71.0, false, ""),
            (8.0, 16.4, 44.0, 143.0, 0.008, 70.0, false, ""),
            (4.0, 17.7, 66.0, 156.0, 0.006, 68.0, false, ""),
            (2.0, 18.5, 39.0, 158.0, 0.005, 67.0, false, ""),
        ];
        let mut out = Vec::new();
        let offset = win::local_utc_offset_seconds() as f64;
        for (program, list) in [("Space Racer", &RACER[..]), ("City Drift", &DRIFT[..])] {
            for (i, (days, hour, minutes, average, late, temp, battery, note)) in list.iter().enumerate() {
                let started = (((now + offset) / 86_400.0).floor() - days) * 86_400.0 + hour * 3600.0 - offset;
                out.push(session(program, i as u32, started, minutes * 60.0, *average, *late, *temp, *battery, note));
            }
        }
        out.sort_by(|a, b| a.started.total_cmp(&b.started));
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn session(program: &str, seed: u32, started: f64, played_s: f64, average: f32, late: f32, temp: f32, battery: bool, note: &str) -> Session {
        let mut state = 7u32.wrapping_mul(program.len() as u32 + 31).wrapping_add(seed.wrapping_mul(977));
        let mut chance = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32
        };
        let mut s = Session {
            id: (started * 1000.0) as u64,
            program: program.to_owned(),
            path: format!(r"C:\Games\{program}\{program}.exe"),
            started,
            ended: started + played_s * 1.04,
            screen: "1920 x 1080, 144 Hz".to_owned(),
            gpu: "NVIDIA GeForce RTX 4070".to_owned(),
            driver: if average > 120.0 { "581.42" } else { "576.02" }.to_owned(),
            note: note.to_owned(),
            max_temp: temp + 3.0,
            vram: 6_900 << 20,
            vram_total: 12_282 << 20,
            battery_s: if battery { played_s } else { 0.0 },
            step: (played_s / 220.0) as f32,
            ..Session::default()
        };
        let mut mood = 0.0f32;
        for i in 0..220 {
            mood = mood * 0.86 + (chance() - 0.5) * 0.32;
            // now and then a new level is loaded
            let loads = i % 57 == 41;
            let fps = average * (1.0 + mood) * if loads { 0.55 } else { 1.0 };
            let low = fps * (0.70 + 0.12 * chance()) * if loads { 0.4 } else { 1.0 };
            let warm = 1.0 - (-(i as f32) / 26.0).exp();
            let card = (93.0 + 6.0 * chance()).min(99.0) * if loads { 0.5 } else { 1.0 };
            let heat = 48.0 + (temp - 48.0) * warm + chance() * 1.6;
            let cpu = 34.0 + 14.0 * chance();
            s.curve.push(Point { fps, low, card, temp: heat, cpu });
            s.card.add(Some(card), 1.0);
            s.temp.add(Some(heat), 1.0);
            s.cpu.add(Some(cpu), 1.0);
            s.thread.add(Some(61.0 + 12.0 * chance()), 1.0);
            s.power.add(Some(168.0 + 20.0 * chance()), 1.0);
            // two hundred frames stand for all of this stretch
            let weight = (f64::from(fps) * played_s / 220.0 / 200.0).max(1.0);
            for _ in 0..200 {
                let usual = 1000.0 / fps;
                let ms = if chance() < late { usual * (1.4 + 1.6 * chance()) } else { usual * (0.90 + 0.2 * chance()) };
                s.times.0.resize(COLUMNS, 0);
                s.times.0[Times::column(ms)] += weight as u32;
                s.frames += weight as u64;
                s.played_s += f64::from(ms) / 1000.0 * weight.floor();
                s.worst_ms = s.worst_ms.max(ms * 2.4);
            }
        }
        s.stutters = (played_s as f32 * late * 0.9) as u32;
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames of the same length, one after the other.
    fn even(from: f64, seconds: f64, ms: f32) -> Vec<(f64, f32)> {
        let count = (seconds * 1000.0 / f64::from(ms)).round() as usize;
        (1..=count).map(|i| (from + i as f64 * f64::from(ms) / 1000.0, ms)).collect()
    }

    fn game() -> FpsProcess {
        FpsProcess { pid: 77, name: "Space Racer".to_owned(), ..FpsProcess::default() }
    }

    #[test]
    fn lows_are_exact_at_any_rate() {
        for usual in [1.6f32, 8.33, 16.67, 40.0] {
            let mut times = Times::default();
            (0..990).for_each(|_| times.add(usual));
            (0..10).for_each(|_| times.add(usual * 3.0));
            let near = |found: Option<f32>, ms: f32| (found.unwrap() / ms - 1.0).abs() < 0.012;
            assert!(near(times.exceeded_by(0.01), usual * 3.0) && near(times.exceeded_by(0.5), usual), "{usual}");
            // a thousand frames are just enough for a low of 0.1 %
            assert!(near(times.exceeded_by(0.001), usual * 3.0));
            let shares = times.even_columns(usual / 4.0, 20);
            assert!((shares.iter().sum::<f32>() - 1.0).abs() < 1e-3 && (shares[12] + shares[11] - 0.01).abs() < 0.002, "{shares:?}");
        }
        assert_eq!(Times::default().exceeded_by(0.01), None);
    }

    #[test]
    fn a_session_adds_up() {
        let mut live = Live::begin(&game(), 1000.0);
        live.take(&even(1000.0, 10.0, 10.0), 10.0);
        // the same frames once more, as the record reaches back: nothing new
        live.take(&even(1000.0, 10.0, 10.0), 10.0);
        let mut slow = even(1010.0, 1.0, 10.0);
        slow.push((1011.05, 50.0));
        live.take(&slow, 10.0);
        // a minute in the menu of Windows
        live.take(&[(1080.0, 5000.0)], 10.0);
        live.take(&even(1080.0, 9.0, 20.0), 20.0);
        let s = live.finished();
        assert_eq!((s.frames, s.stutters, s.worst_ms), (1000 + 100 + 1 + 450, 1, 50.0));
        assert!((s.played_s - 20.05).abs() < 0.01 && (s.average().unwrap() - 1551.0 / 20.05).abs() < 0.1, "{s:?}");
        // one point per second, with a gap where nothing was drawn
        assert_eq!(s.step, 1.0);
        assert!((s.curve[3].fps - 100.0).abs() < 1.0 && s.curve[40].fps.is_nan() && (s.curve[84].fps - 50.0).abs() < 1.0, "{:?}", s.curve);
        assert!((s.curve[11].low - 20.0).abs() < 0.5);
    }

    #[test]
    fn a_long_session_keeps_a_short_curve() {
        let mut live = Live::begin(&game(), 0.0);
        let mut at = 0.0;
        while at < 7200.0 {
            live.take(&even(at, 10.0, 20.0), 20.0);
            at += 10.0;
        }
        let s = live.finished();
        assert!(s.curve.len() <= KEPT_POINTS && s.curve.len() > KEPT_POINTS / 3, "{}", s.curve.len());
        assert!((s.curve.len() as f32 * s.step - 7200.0).abs() < 2.0 * s.step);
        assert!(s.curve.iter().all(|point| (point.fps - 50.0).abs() < 1.0));
    }

    #[test]
    fn sessions_survive_the_file() {
        let mut live = Live::begin(&game(), 1_800_000_000.0);
        live.take(&even(1_800_000_000.0, 30.0, 12.5), 12.5);
        let mut s = live.finished();
        s.note = "new\tdriver".to_owned();
        s.max_temp = 74.0;
        s.screen = "1920 x 1080, 144 Hz".to_owned();
        let back = Session::load(&s.save()).unwrap();
        assert_eq!((back.id, back.program.as_str(), back.frames, back.note.as_str()), (s.id, "Space Racer", s.frames, "new driver"));
        assert_eq!((back.times.clone(), back.curve.len(), back.screen.as_str(), back.max_temp), (s.times.clone(), s.curve.len(), "1920 x 1080, 144 Hz", 74.0));
        assert!((back.average().unwrap() - 80.0).abs() < 0.2 && back.curve[2].card.is_nan() && back.curve[2].fps == 80.0);
        assert!(Session::load("nothing").is_none() && Session::load("").is_none());
        let table = csv(&[&back], 0);
        assert_eq!(table.lines().count(), 2);
        assert_eq!(table.lines().next().unwrap().split(',').count(), 18);
    }

    /// What is measured with a pretended game, from the first frame to the end.
    #[test]
    fn a_game_is_kept_and_a_browser_is_not() {
        let hub = new_hub();
        let set = UserSettings { fps_app: "Space Racer".to_owned(), ..UserSettings::default() };
        let mut snap = Snapshot::default();
        snap.t_unix = 1000.0;
        // nothing is measured: nothing begins
        assert!(tick(&hub, &snap, &set, false).is_empty());
        assert!(hub.lock().unwrap().active.is_empty());
        // a session that was going on ends when its program is gone
        let mut live = Live::begin(&game(), 1000.0);
        live.take(&even(1000.0, 90.0, 10.0), 10.0);
        live.kept = true;
        hub.lock().unwrap().active.push(live);
        snap.t_unix = 1092.0;
        snap.processes = vec![crate::snapshot::ProcSample { pid: 5, name: "other".to_owned(), ..Default::default() }];
        hub.lock().unwrap().past = Some(Arc::default());
        let over = tick(&hub, &snap, &set, false);
        assert_eq!(over.len(), 1);
        assert!((over[0].average().unwrap() - 100.0).abs() < 0.1);
        let (past, running) = all(&hub);
        assert_eq!((past.len(), running.len()), (1, 0));
        delete(&hub, &[past[0].id], false);
        assert!(all(&hub).0.is_empty());
        assert!(NO_GAMES.iter().all(|name| *name == name.to_lowercase()));
    }
}
