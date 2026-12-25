//! Recognises GPU jobs (AI training, inference, renders) on their own and keeps a record of
//! each: how long it ran, how hard the GPU worked, peak memory, energy and cost - and, where
//! the job's terminal or log file says so, epoch, loss and time left.
//!
//! Everything here is measured or read; a value the hardware does not report stays empty.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::settings::UserSettings;
use crate::snapshot::{GpuProc, GpuSample, Snapshot};
use crate::sources::{console, proc};
use crate::trainlog::{self, Progress, Reader, Tail};

/// Seconds a program has to work the GPU before it counts as a job.
const START_AFTER_S: f64 = 45.0;
/// GPU silence after which the state reads "GPU idle".
const IDLE_AFTER_S: f64 = 120.0;
/// Notebooks and servers stay open for ever: their run ends after this much silence …
const END_IDLE_SERVICE_S: f64 = 600.0;
/// … and a script that is still open but does nothing on the GPU after this much.
const END_IDLE_SCRIPT_S: f64 = 3600.0;
const CURVE_POINTS: usize = 360;
const PAST_POINTS: usize = 120;
const KEEP_RUNS: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Outcome {
    #[default]
    Running,
    /// Ended by itself without an error.
    Finished,
    /// Ended with an error code.
    Failed,
    /// Ctrl+C, terminal closed, or ended from Pulse.
    Stopped,
    /// The program is still open but stopped using the GPU.
    WentIdle,
    /// Ended while Pulse was not running.
    Unseen,
    /// Ended, and the system does not tell how: Linux says that only to the program that started it.
    Ended,
}

impl Outcome {
    fn key(self) -> &'static str {
        match self {
            Outcome::Running => "running",
            Outcome::Finished => "finished",
            Outcome::Failed => "failed",
            Outcome::Stopped => "stopped",
            Outcome::WentIdle => "idle",
            Outcome::Unseen => "unseen",
            Outcome::Ended => "ended",
        }
    }
    fn from_key(key: &str) -> Outcome {
        [Outcome::Finished, Outcome::Failed, Outcome::Stopped, Outcome::WentIdle, Outcome::Unseen, Outcome::Ended]
            .into_iter()
            .find(|o| o.key() == key)
            .unwrap_or_default()
    }
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Running => "running",
            Outcome::Finished => "finished",
            Outcome::Failed => "failed",
            Outcome::Stopped => "stopped",
            Outcome::WentIdle => "went idle",
            Outcome::Unseen => "ended unseen",
            Outcome::Ended => "ended",
        }
    }
    pub fn explain(self) -> &'static str {
        match self {
            Outcome::Running => "The job is running.",
            Outcome::Finished => "The program ended by itself and reported no error.",
            Outcome::Failed => here!("The program ended with an error code: an exception, a crash, or it was ended in Task Manager."),
            Outcome::Stopped => "Stopped with Ctrl+C, by closing its terminal, or from Pulse.",
            Outcome::WentIdle => "The program is still open (a notebook or server), but it stopped using the GPU.",
            Outcome::Unseen => "It ended while Pulse was closed, so how it ended is not known.",
            Outcome::Ended => "Linux tells only the program that started it how it ended; its log knows more.",
        }
    }
}

/// Time-weighted average.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mean {
    sum: f64,
    weight: f64,
}

impl Mean {
    pub fn add(&mut self, value: Option<f32>, dt: f64) {
        if let Some(v) = value.filter(|v| v.is_finite()) {
            self.sum += v as f64 * dt;
            self.weight += dt;
        }
    }
    pub fn get(&self) -> Option<f32> {
        (self.weight > 0.0).then(|| (self.sum / self.weight) as f32)
    }
    pub fn save(&self) -> String {
        format!("{:.3}/{:.1}", self.sum, self.weight)
    }
    pub fn load(text: &str) -> Mean {
        let mut parts = text.split('/').map(|p| p.parse::<f64>().unwrap_or(0.0));
        Mean { sum: parts.next().unwrap_or(0.0), weight: parts.next().unwrap_or(0.0) }
    }
}

/// What is known about one run, live or past.
#[derive(Clone, Debug, Default)]
pub struct Record {
    /// Start in milliseconds, unique among the runs of one PC.
    pub id: u64,
    pub pid: u32,
    /// Creation time of the process: with the pid it finds the job again after a restart of Pulse.
    pub process_started: f64,
    pub title: String,
    pub program: String,
    pub script: String,
    pub command: String,
    pub folder: String,
    /// Script or batch file that started the job, and its process.
    pub launcher: String,
    pub root_pid: u32,
    pub root_started: f64,
    pub gpu: String,
    pub started: f64,
    /// Pulse measures from here on (later than `started` when it was opened afterwards).
    pub watched_from: f64,
    pub ended: f64,
    pub watched_s: f64,
    /// Seconds the GPU was below half load while the job ran: waiting for data or the CPU.
    pub waiting_s: f64,
    pub outcome: Outcome,
    pub exit_code: Option<u32>,
    pub load: Mean,
    pub temp: Mean,
    pub power: Mean,
    pub cpu: Mean,
    pub max_temp: f32,
    pub max_power: f32,
    pub peak_vram: u64,
    pub vram_total: u64,
    pub peak_ram: u64,
    pub energy_wh: f64,
    /// The energy comes from the GPU's own counter (else power × time).
    pub energy_counter: bool,
    /// Price of a kWh when the run ended, and its currency.
    pub price: f32,
    pub currency: String,
    /// Seconds between two points of `curve`: load %, video memory %, °C, W.
    pub curve_step: f32,
    pub curve: Vec<[f32; 4]>,
    pub epoch: Option<f64>,
    pub epochs: Option<f64>,
    pub step: Option<f64>,
    pub loss: Option<f64>,
    pub best_loss: Option<f64>,
    pub rate: String,
    pub metrics: Vec<(String, f64)>,
    pub losses: Vec<(f32, f32)>,
    pub note: String,
}

impl Record {
    pub fn seconds(&self, now: f64) -> f64 {
        ((if self.ended > 0.0 { self.ended } else { now }) - self.started).max(0.0)
    }
    pub fn cost(&self) -> Option<f64> {
        (self.price > 0.0 && self.energy_wh > 0.0).then(|| self.energy_wh / 1000.0 * self.price as f64)
    }
    pub fn waiting_pct(&self) -> Option<f32> {
        (self.watched_s > 60.0).then(|| (self.waiting_s / self.watched_s * 100.0) as f32)
    }
    pub fn vram_pct(&self) -> Option<f32> {
        (self.vram_total > 0 && self.peak_vram > 0).then(|| self.peak_vram as f32 / self.vram_total as f32 * 100.0)
    }
    fn take_progress(&mut self, p: &Progress) {
        self.epoch = p.epoch.or(self.epoch);
        self.epochs = p.epochs.or(self.epochs);
        self.step = p.step.or(self.step);
        self.loss = p.loss.or(self.loss);
        self.best_loss = p.best_loss.or(self.best_loss);
        if !p.rate.is_empty() {
            self.rate = p.rate.clone();
        }
        if !p.metrics.is_empty() {
            self.metrics = p.metrics.clone();
        }
        if !p.curve.is_empty() {
            self.losses = p.curve.clone();
        }
    }

    // ---- one line of text per run -----------------------------------------------------

    fn save(&self) -> String {
        let opt = |v: Option<f64>| v.map(|v| format!("{v}")).unwrap_or_default();
        let curve: Vec<String> = self.curve.iter().map(|p| format!("{:.0},{:.0},{:.0},{:.0}", p[0], p[1], p[2], p[3])).collect();
        let losses: Vec<String> = self.losses.iter().map(|(x, y)| format!("{x},{y}")).collect();
        let metrics: Vec<String> = self.metrics.iter().map(|(n, v)| format!("{n},{v}")).collect();
        let fields = [
            ("id", self.id.to_string()),
            ("pid", self.pid.to_string()),
            ("process_started", format!("{:.3}", self.process_started)),
            ("title", self.title.clone()),
            ("program", self.program.clone()),
            ("script", self.script.clone()),
            ("command", self.command.chars().take(1000).collect()),
            ("folder", self.folder.clone()),
            ("launcher", self.launcher.clone()),
            ("root_pid", self.root_pid.to_string()),
            ("root_started", format!("{:.3}", self.root_started)),
            ("gpu", self.gpu.clone()),
            ("started", format!("{:.0}", self.started)),
            ("watched_from", format!("{:.0}", self.watched_from)),
            ("ended", format!("{:.0}", self.ended)),
            ("watched_s", format!("{:.0}", self.watched_s)),
            ("waiting_s", format!("{:.0}", self.waiting_s)),
            ("outcome", self.outcome.key().to_owned()),
            ("exit_code", self.exit_code.map(|c| c.to_string()).unwrap_or_default()),
            ("load", self.load.save()),
            ("temp", self.temp.save()),
            ("power", self.power.save()),
            ("cpu", self.cpu.save()),
            ("max_temp", format!("{:.0}", self.max_temp)),
            ("max_power", format!("{:.1}", self.max_power)),
            ("peak_vram", self.peak_vram.to_string()),
            ("vram_total", self.vram_total.to_string()),
            ("peak_ram", self.peak_ram.to_string()),
            ("energy_wh", format!("{:.3}", self.energy_wh)),
            ("energy_counter", (self.energy_counter as u8).to_string()),
            ("price", self.price.to_string()),
            ("currency", self.currency.clone()),
            ("epoch", opt(self.epoch)),
            ("epochs", opt(self.epochs)),
            ("step", opt(self.step)),
            ("loss", opt(self.loss)),
            ("best_loss", opt(self.best_loss)),
            ("rate", self.rate.clone()),
            ("metrics", metrics.join(";")),
            ("curve_step", self.curve_step.to_string()),
            ("curve", curve.join(";")),
            ("losses", losses.join(";")),
            ("note", self.note.clone()),
        ];
        let parts: Vec<String> = fields.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", escape(v))).collect();
        parts.join("\t")
    }

    fn load(line: &str) -> Option<Record> {
        let mut r = Record::default();
        for part in line.trim_end().split('\t') {
            let Some((key, value)) = part.split_once('=') else { continue };
            let value = unescape(value);
            let number = || value.parse::<f64>().unwrap_or(0.0);
            let optional = || value.parse::<f64>().ok();
            match key {
                "id" => r.id = value.parse().unwrap_or(0),
                "pid" => r.pid = value.parse().unwrap_or(0),
                "process_started" => r.process_started = number(),
                "title" => r.title = value,
                "program" => r.program = value,
                "script" => r.script = value,
                "command" => r.command = value,
                "folder" => r.folder = value,
                "launcher" => r.launcher = value,
                "root_pid" => r.root_pid = value.parse().unwrap_or(0),
                "root_started" => r.root_started = number(),
                "gpu" => r.gpu = value,
                "started" => r.started = number(),
                "watched_from" => r.watched_from = number(),
                "ended" => r.ended = number(),
                "watched_s" => r.watched_s = number(),
                "waiting_s" => r.waiting_s = number(),
                "outcome" => r.outcome = Outcome::from_key(&value),
                "exit_code" => r.exit_code = value.parse().ok(),
                "load" => r.load = Mean::load(&value),
                "temp" => r.temp = Mean::load(&value),
                "power" => r.power = Mean::load(&value),
                "cpu" => r.cpu = Mean::load(&value),
                "max_temp" => r.max_temp = number() as f32,
                "max_power" => r.max_power = number() as f32,
                "peak_vram" => r.peak_vram = value.parse().unwrap_or(0),
                "vram_total" => r.vram_total = value.parse().unwrap_or(0),
                "peak_ram" => r.peak_ram = value.parse().unwrap_or(0),
                "energy_wh" => r.energy_wh = number(),
                "energy_counter" => r.energy_counter = value == "1",
                "price" => r.price = number() as f32,
                "currency" => r.currency = value,
                "epoch" => r.epoch = optional(),
                "epochs" => r.epochs = optional(),
                "step" => r.step = optional(),
                "loss" => r.loss = optional(),
                "best_loss" => r.best_loss = optional(),
                "rate" => r.rate = value,
                "metrics" => r.metrics = value.split(';').filter_map(|m| m.rsplit_once(',').and_then(|(n, v)| Some((n.to_owned(), v.parse().ok()?)))).collect(),
                "curve_step" => r.curve_step = number() as f32,
                "curve" => {
                    r.curve = value
                        .split(';')
                        .filter_map(|p| {
                            let v: Vec<f32> = p.split(',').filter_map(|x| x.parse().ok()).collect();
                            <[f32; 4]>::try_from(v).ok()
                        })
                        .collect()
                }
                "losses" => r.losses = value.split(';').filter_map(|p| p.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))).collect(),
                "note" => r.note = value,
                _ => {}
            }
        }
        (r.id != 0 && r.started > 0.0).then_some(r)
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// A run in progress.
pub struct Run {
    pub record: Record,
    pub progress: Progress,
    /// Where the progress comes from ("terminal window", a file path, or empty).
    pub progress_source: String,
    /// Log file chosen by the user for this run.
    pub chosen_log: Option<PathBuf>,
    /// Seconds since the job last used the GPU.
    pub idle_s: f64,
    /// Followed by hand: no GPU work needed, ends with the program.
    pub manual: bool,
    /// Notebook or server: stays open when the work is done.
    service: bool,
    pids: Vec<u32>,
    gpus: Vec<usize>,
    watch: Option<proc::Watch>,
    missing_since: Option<f64>,
    last_busy: f64,
    energy_start: Option<(u64, f64)>,
    bucket: ([f64; 4], f64),
    /// (time, share done) for the time-left estimate.
    marks: VecDeque<(f64, f64)>,
    stall_told: bool,
    nan_told: bool,
}

impl Run {
    pub fn idle(&self) -> bool {
        !self.manual && self.idle_s >= IDLE_AFTER_S
    }
    pub fn pids(&self) -> &[u32] {
        &self.pids
    }
    /// Seconds left and whether that covers the whole run (else only the current bar).
    /// Measured from how the share done has moved; the job's own number while that is unknown.
    pub fn time_left(&self, now: f64) -> Option<(f64, bool)> {
        let whole = self.progress.epochs.is_some() || self.progress.left_is_total;
        if let Some(left) = left_from_marks(&self.marks, now) {
            return Some((left, whole));
        }
        self.progress.left_s.map(|s| (s, self.progress.left_is_total))
    }
}

/// Time left from the pace of the last 20 minutes.
fn left_from_marks(marks: &VecDeque<(f64, f64)>, now: f64) -> Option<f64> {
    let last = *marks.back()?;
    if last.1 >= 1.0 {
        return Some(0.0);
    }
    let from = *marks.iter().find(|m| last.0 - m.0 <= 1200.0)?;
    let (dt, done) = (last.0 - from.0, last.1 - from.1);
    if dt < 30.0 || done <= 0.0 {
        return None;
    }
    Some(((1.0 - last.1) / (done / dt) - (now - last.0)).max(0.0))
}

#[derive(Default)]
struct Candidate {
    load: f64,
    first: f64,
    seen: f64,
    gpu: usize,
}

#[derive(Default)]
pub struct State {
    pub active: Vec<Run>,
    /// Newest first.
    pub past: Vec<Record>,
    candidates: HashMap<u32, Candidate>,
    last_tick: f64,
    last_save: f64,
    loaded: bool,
    watcher: bool,
    /// Processes the user ended from Pulse.
    ended_here: HashSet<u32>,
    /// Asks the log watcher to look again right away.
    look_again: bool,
}

impl State {
    /// The run shown first: the one that used the GPU last, longest running first.
    pub fn main_run(&self) -> Option<&Run> {
        self.active.iter().min_by(|a, b| a.idle().cmp(&b.idle()).then(a.record.started.total_cmp(&b.record.started)))
    }
}

pub type Hub = Arc<Mutex<State>>;

pub fn new_hub() -> Hub {
    Hub::default()
}

/// Things worth telling the user.
#[derive(Clone, Debug)]
pub enum Event {
    Started,
    Ended(Record),
    /// The program still runs but the GPU has been idle for this many seconds.
    Stalled(Record, f64),
    LossBroken(Record),
}

fn past_file() -> PathBuf {
    crate::settings::data_dir().join("training.txt")
}

fn active_file() -> PathBuf {
    crate::settings::data_dir().join("training-active.txt")
}

/// Programs that train or compute on the GPU even when they also draw something.
fn runtime(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    stem.starts_with("python") || matches!(stem, "julia" | "rscript" | "rterm" | "rsession" | "matlab" | "octave-cli")
}

fn is_compute(gpu: &GpuSample, job: &GpuProc) -> bool {
    if job.engine.contains("CUDA") || job.engine.contains("Compute") || runtime(&job.name) {
        return true;
    }
    gpu.nvml.as_ref().map(|n| n.procs.iter().any(|p| p.pid == job.pid && p.compute && !p.graphics)).unwrap_or(false)
}

/// One sample: finds new jobs, updates the running ones and closes those that ended.
pub fn tick(hub: &Hub, snap: &Snapshot, set: &UserSettings, persist: bool) -> Vec<Event> {
    let mut events = Vec::new();
    let Ok(mut guard) = hub.lock() else { return events };
    let st = &mut *guard;
    let now = snap.t_unix;
    if !st.loaded {
        st.loaded = true;
        load(st, now, persist);
    }
    let dt = now - st.last_tick;
    // a long gap means the PC slept: nothing was measured in it
    let dt = if (0.0..60.0).contains(&dt) && st.last_tick > 0.0 { dt } else { 0.0 };
    st.last_tick = now;

    // ---- who works on the GPU right now ----
    let own = std::process::id();
    let mut jobs: HashMap<u32, (usize, f32)> = HashMap::new();
    for (index, gpu) in snap.gpus.iter().enumerate().filter(|(_, g)| !g.software) {
        for job in gpu.procs.iter().filter(|p| p.pid != own && p.pct > 0.5) {
            if is_compute(gpu, job) {
                let entry = jobs.entry(job.pid).or_insert((index, 0.0));
                if job.pct > entry.1 {
                    *entry = (index, job.pct);
                }
            }
        }
    }
    let ease = 1.0 - (-dt / 20.0).exp();
    for (pid, (gpu, _)) in &jobs {
        let c = st.candidates.entry(*pid).or_insert_with(|| Candidate { first: now, ..Candidate::default() });
        c.seen = now;
        c.gpu = *gpu;
    }
    for (pid, c) in st.candidates.iter_mut() {
        let load = jobs.get(pid).map(|j| j.1).unwrap_or(0.0) as f64;
        c.load += (load - c.load) * ease;
    }
    st.candidates.retain(|_, c| now - c.seen < 90.0);

    // ---- new runs ----
    if set.train_track {
        let known: HashSet<u32> = st.active.iter().flat_map(|r| r.pids.iter().copied()).collect();
        let ready: Vec<(u32, usize)> = st
            .candidates
            .iter()
            .filter(|(pid, c)| !known.contains(pid) && now - c.first >= START_AFTER_S && c.load >= set.train_min_load as f64 * 0.8)
            .map(|(pid, c)| (*pid, c.gpu))
            .collect();
        for (pid, gpu) in ready {
            let launch = launch_of(pid, snap);
            // workers of the same job (data loaders, one process per GPU) belong to one run
            if let Some(run) = st.active.iter_mut().find(|r| r.record.pid == launch.main || (r.record.script == launch.script && !launch.script.is_empty() && r.record.root_pid == launch.root)) {
                run.pids.push(pid);
                if !run.gpus.contains(&gpu) {
                    run.gpus.push(gpu);
                }
                continue;
            }
            let first = st.candidates.get(&pid).map(|c| c.first).unwrap_or(now);
            let run = begin(pid, vec![gpu], launch, first, snap, false);
            events.push(Event::Started);
            st.active.push(run);
        }
    }

    // ---- running ones ----
    let usage: HashMap<u32, (f32, u64)> = snap.processes.iter().map(|p| (p.pid, (p.cpu_pct, p.ws_private))).collect();
    for run in &mut st.active {
        let own_load: f32 = run.pids.iter().filter_map(|p| jobs.get(p)).map(|j| j.1).sum();
        if own_load >= 3.0 {
            run.last_busy = now;
        }
        run.idle_s = now - run.last_busy;
        if !run.idle() {
            run.stall_told = false;
        }
        measure(run, snap, &usage, now, dt);
        if let Some(share) = run.progress.fraction() {
            note_progress(&mut run.marks, now, share);
        }
        if run.idle() && !run.service && !run.stall_told && run.idle_s >= set.alert_stall_min as f64 * 60.0 {
            run.stall_told = true;
            events.push(Event::Stalled(run.record.clone(), run.idle_s));
        }
        if run.progress.loss_broken && !run.nan_told {
            run.nan_told = true;
            events.push(Event::LossBroken(run.record.clone()));
        }
        if !run.progress.loss_broken {
            run.nan_told = false;
        }
        // ---- the end ----
        let code = run.watch.as_ref().and_then(|w| w.exit_code());
        if run.watch.is_none() {
            if usage.contains_key(&run.record.pid) || snap.processes.is_empty() {
                run.missing_since = None;
            } else if run.missing_since.is_none() {
                run.missing_since = Some(now);
            }
        }
        let gone = run.missing_since.map(|t| now - t > 12.0).unwrap_or(false);
        let limit = if run.service { END_IDLE_SERVICE_S } else { END_IDLE_SCRIPT_S };
        if let Some(code) = code {
            let known = cfg!(windows).then_some(code);
            run.record.exit_code = known;
            run.record.outcome = if run.pids.iter().any(|p| st.ended_here.contains(p)) { Outcome::Stopped } else { known.map_or(Outcome::Ended, outcome_of) };
            run.record.ended = now;
        } else if gone {
            run.record.outcome = Outcome::Unseen;
            run.record.ended = now;
        } else if !run.manual && run.idle_s >= limit {
            run.record.outcome = Outcome::WentIdle;
            run.record.ended = run.last_busy;
        }
    }
    let (done, going): (Vec<Run>, Vec<Run>) = std::mem::take(&mut st.active).into_iter().partition(|r| r.record.ended > 0.0);
    st.active = going;
    let closed = !done.is_empty();
    for run in done {
        for pid in &run.pids {
            st.candidates.remove(pid);
        }
        let record = finish(run, set);
        events.push(Event::Ended(record.clone()));
        st.past.insert(0, record);
    }
    st.past.truncate(KEEP_RUNS);
    if persist && (closed || (now - st.last_save > 60.0 && !st.active.is_empty())) {
        st.last_save = now;
        save(st, closed);
    }
    if !st.active.is_empty() && !st.watcher {
        st.watcher = true;
        let hub = Arc::clone(hub);
        let _ = std::thread::Builder::new().name("training-log".to_owned()).spawn(move || watch_logs(hub));
    }
    events
}

fn note_progress(marks: &mut VecDeque<(f64, f64)>, now: f64, share: f64) {
    if let Some(last) = marks.back() {
        if (share - last.1).abs() < 1e-9 {
            return;
        }
        // a new bar starts from zero: the old pace says nothing about it
        if share < last.1 - 0.02 {
            marks.clear();
        }
    }
    marks.push_back((now, share));
    if marks.len() > 400 {
        let mut index = 0;
        marks.retain(|_| {
            index += 1;
            index > 200 || index % 2 == 1
        });
    }
}

fn begin(pid: u32, gpus: Vec<usize>, launch: Launch, first_seen: f64, snap: &Snapshot, manual: bool) -> Run {
    let now = snap.t_unix;
    let process_started = proc::started_unix(pid).unwrap_or(0.0);
    let program = crate::sources::win::process_image_name(pid).unwrap_or_default();
    let service = launch.service && !manual;
    // a notebook or server may have been open for days: its run starts with the work
    let started = if service || process_started <= 0.0 { first_seen } else { process_started };
    let gpu_names: Vec<String> = gpus.iter().filter_map(|i| snap.gpus.get(*i)).map(|g| crate::tabs::short_gpu_name(&g.name)).collect();
    let record = Record {
        id: (started * 1000.0) as u64 + (pid % 1000) as u64,
        pid,
        process_started,
        title: launch.title,
        program,
        script: launch.script,
        command: proc::command_line(pid).unwrap_or_default(),
        folder: proc::working_folder(pid).unwrap_or_default(),
        launcher: launch.launcher,
        root_pid: launch.root,
        root_started: proc::started_unix(launch.root).unwrap_or(0.0),
        gpu: gpu_names.join(" + "),
        started,
        watched_from: first_seen,
        curve_step: 5.0,
        ..Record::default()
    };
    live(record, vec![pid], gpus, service, manual, now)
}

fn live(record: Record, pids: Vec<u32>, gpus: Vec<usize>, service: bool, manual: bool, now: f64) -> Run {
    Run {
        watch: proc::Watch::new(record.pid),
        progress: Progress::default(),
        progress_source: String::new(),
        chosen_log: None,
        idle_s: 0.0,
        manual,
        service,
        pids,
        gpus,
        missing_since: None,
        last_busy: now,
        energy_start: None,
        bucket: ([0.0; 4], 0.0),
        marks: VecDeque::new(),
        stall_told: false,
        nan_told: false,
        record,
    }
}

/// Follows a program chosen by hand until it ends (a render, a simulation, an encode).
pub fn follow(hub: &Hub, pid: u32, snap: &Snapshot) {
    let Ok(mut st) = hub.lock() else { return };
    if st.active.iter().any(|r| r.pids.contains(&pid)) {
        return;
    }
    let mut launch = launch_of(pid, snap);
    launch.main = pid;
    let gpus: Vec<usize> = snap.gpus.iter().enumerate().filter(|(_, g)| g.procs.iter().any(|p| p.pid == pid && p.pct > 0.5)).map(|(i, _)| i).collect();
    let run = begin(pid, gpus, launch, snap.t_unix, snap, true);
    st.active.push(run);
}

/// The user ended this process from Pulse: its run reads "stopped", not "failed".
pub fn ended_by_user(hub: &Hub, pids: &[u32]) {
    if let Ok(mut st) = hub.lock() {
        if st.ended_here.len() > 500 {
            st.ended_here.clear();
        }
        st.ended_here.extend(pids);
    }
}

fn measure(run: &mut Run, snap: &Snapshot, usage: &HashMap<u32, (f32, u64)>, now: f64, dt: f64) {
    let gpus: Vec<&GpuSample> = run.gpus.iter().filter_map(|i| snap.gpus.get(*i)).collect();
    let average = |values: Vec<f32>| (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32);
    let load = average(gpus.iter().filter_map(|g| crate::tabs::gpu_load(g)).collect());
    let temp = gpus.iter().filter_map(|g| crate::tabs::gpu_temp(g)).fold(None, |a: Option<f32>, b| Some(a.map_or(b, |a| a.max(b))));
    let watts: Vec<f32> = gpus.iter().filter_map(|g| g.nvml.as_ref().and_then(|n| n.power_w)).collect();
    let power = (!watts.is_empty()).then(|| watts.iter().sum::<f32>());
    let (mut used, mut total) = (0u64, 0u64);
    for g in &gpus {
        let (u, t) = crate::tabs::gpu_vram(g);
        used += u.unwrap_or(0);
        total += t;
    }
    let r = &mut run.record;
    r.watched_s += dt;
    r.load.add(load, dt);
    r.temp.add(temp, dt);
    r.power.add(power, dt);
    r.max_temp = r.max_temp.max(temp.unwrap_or(0.0));
    r.max_power = r.max_power.max(power.unwrap_or(0.0));
    r.peak_vram = r.peak_vram.max(used);
    r.vram_total = r.vram_total.max(total);
    if load.map(|l| l < 50.0).unwrap_or(false) {
        r.waiting_s += dt;
    }
    let (cpu, ram) = run.pids.iter().filter_map(|p| usage.get(p)).fold((0.0f32, 0u64), |a, b| (a.0 + b.0, a.1 + b.1));
    if ram > 0 {
        r.cpu.add(Some(cpu), dt);
        r.peak_ram = r.peak_ram.max(ram);
    }
    // the GPU's own energy counter where it has one, else power × time
    let counter: Option<u64> = (!gpus.is_empty()).then(|| gpus.iter().map(|g| g.nvml.as_ref().and_then(|n| n.energy_mj)).sum::<Option<u64>>()).flatten();
    match (counter, run.energy_start) {
        (Some(mj), Some((from, before))) if mj >= from => {
            r.energy_wh = before + (mj - from) as f64 / 3.6e6;
            r.energy_counter = true;
        }
        (Some(mj), _) => run.energy_start = Some((mj, r.energy_wh)),
        (None, _) => r.energy_wh += power.unwrap_or(0.0) as f64 * dt / 3600.0,
    }
    // the curve: averages over `curve_step` seconds; the step doubles when it gets long
    if dt > 0.0 && !gpus.is_empty() {
        let vram_pct = if total > 0 { used as f64 / total as f64 * 100.0 } else { 0.0 };
        let values = [load.unwrap_or(0.0) as f64, vram_pct, temp.unwrap_or(0.0) as f64, power.unwrap_or(0.0) as f64];
        for (sum, v) in run.bucket.0.iter_mut().zip(values) {
            *sum += v * dt;
        }
        run.bucket.1 += dt;
        if run.bucket.1 >= r.curve_step as f64 {
            let (sums, weight) = std::mem::take(&mut run.bucket);
            r.curve.push(sums.map(|s| (s / weight) as f32));
            if r.curve.len() > CURVE_POINTS {
                r.curve = halve(&r.curve);
                r.curve_step *= 2.0;
            }
        }
    }
    let _ = now;
}

fn halve(points: &[[f32; 4]]) -> Vec<[f32; 4]> {
    points
        .chunks(2)
        .map(|pair| {
            let mut out = [0.0; 4];
            for p in pair {
                for (o, v) in out.iter_mut().zip(p) {
                    *o += v / pair.len() as f32;
                }
            }
            out
        })
        .collect()
}

fn finish(run: Run, set: &UserSettings) -> Record {
    let mut r = run.record;
    r.take_progress(&run.progress);
    r.price = set.energy_price;
    r.currency = set.currency.clone();
    while r.curve.len() > PAST_POINTS {
        r.curve = halve(&r.curve);
        r.curve_step *= 2.0;
    }
    while r.losses.len() > PAST_POINTS {
        let mut index = 0;
        r.losses.retain(|_| {
            index += 1;
            index % 2 == 1
        });
    }
    r
}

/// Exit code in one word: 0 is a normal end, the rest an error, except the codes Windows
/// uses when a program is told to stop.
fn outcome_of(code: u32) -> Outcome {
    match code {
        0 => Outcome::Finished,
        // Ctrl+C / terminal closed; Python ends with 130 when it catches Ctrl+C in some shells
        0xC000_013A | 130 => Outcome::Stopped,
        _ => Outcome::Failed,
    }
}

/// Exit code in words.
pub fn explain_exit(code: u32) -> String {
    match code {
        0 => "no error".to_owned(),
        1 => here!("exit code 1: the script raised an error, or it was ended in Task Manager").to_owned(),
        0xC000_013A => "stopped with Ctrl+C or its terminal was closed".to_owned(),
        0xC000_0005 => "crashed: access violation (0xC0000005), usually a driver or native library fault".to_owned(),
        0xC000_0017 => "out of memory (0xC0000017)".to_owned(),
        0xC000_0409 => "crashed: the program stopped itself after an internal error (0xC0000409)".to_owned(),
        0xC000_00FD => "crashed: stack overflow (0xC00000FD)".to_owned(),
        0xC000_0135 => "a DLL it needs is missing (0xC0000135)".to_owned(),
        c if c > 0x8000_0000 => format!("crashed with code 0x{c:08X}"),
        c => format!("exit code {c}"),
    }
}

// ---- which program is it ------------------------------------------------------------

/// Who started the job and what to call it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Launch {
    main: u32,
    title: String,
    script: String,
    launcher: String,
    root: u32,
    service: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    File(String),
    Module(String),
    Code(String),
    Nothing,
}

/// Splits a command line at spaces outside quotes.
fn split_args(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut any) = (false, false);
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'"') => {
                chars.next();
                word.push('"');
                any = true;
            }
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut word));
                    any = false;
                }
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(word);
    }
    out
}

/// What a Python-like interpreter was told to run; the second part is the index after it.
fn what_runs(args: &[String]) -> (What, usize) {
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        let next = || args.get(i + 1).cloned().unwrap_or_default();
        match a {
            "-c" => return (What::Code(next()), i + 2),
            "-X" | "-W" | "-Q" | "--check-hash-based-pycs" => i += 1,
            _ if a.starts_with('-') && !a.starts_with("--") && a.ends_with('m') => {
                let module = next();
                // launch helpers name the real script later on
                let helper = ["torch.distributed", "accelerate", "deepspeed", "horovod", "runpy", "debugpy", "pdb"].iter().any(|h| module.starts_with(h));
                if helper {
                    if let Some(at) = args.iter().skip(i + 2).position(|a| a.to_ascii_lowercase().ends_with(".py")) {
                        return (What::File(args[i + 2 + at].clone()), i + 3 + at);
                    }
                }
                return (What::Module(module), i + 2);
            }
            _ if a.starts_with('-') => {}
            _ => return (What::File(a.to_owned()), i + 1),
        }
        i += 1;
    }
    (What::Nothing, args.len())
}

fn stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned())
}

/// "train_unet · C0": the script, its folder when the script name says nothing, and the
/// name the user gave the run on the command line.
fn title_of(what: &What, rest: &[String], folder: &str) -> String {
    let mut title = match what {
        What::File(path) => {
            let name = stem(path);
            const PLAIN: [&str; 12] = ["main", "train", "run", "app", "launch", "__main__", "cli", "trainer", "training", "finetune", "test", "start"];
            if PLAIN.contains(&name.to_ascii_lowercase().as_str()) {
                let parent = Path::new(path).parent().filter(|p| p.is_absolute()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(folder).join(Path::new(path).parent().unwrap_or(Path::new(""))));
                // "src" and "scripts" say nothing either
                let mut parent = parent.as_path();
                while let (Some(name), Some(up)) = (parent.file_name(), parent.parent()) {
                    if ["src", "scripts", "bin", "code", "python", "tools"].iter().any(|p| name.eq_ignore_ascii_case(p)) {
                        parent = up;
                    } else {
                        break;
                    }
                }
                match parent.file_name() {
                    Some(dir) => format!("{} · {name}", dir.to_string_lossy()),
                    None => name,
                }
            } else {
                name
            }
        }
        What::Module(module) if module.contains("ipykernel") => "Jupyter notebook".to_owned(),
        What::Module(module) => module.trim_end_matches(".__main__").to_owned(),
        What::Code(_) => "Python code".to_owned(),
        What::Nothing => "Python session".to_owned(),
    };
    const NAMES: [&str; 13] = [
        "--name", "--run-name", "--run_name", "--exp-name", "--exp_name", "--experiment", "--experiment-name", "--experiment_name", "--tag", "--model", "--model-name", "--model_name", "--config",
    ];
    for key in NAMES {
        let mut value = None;
        for (i, arg) in rest.iter().enumerate() {
            if arg == key {
                value = rest.get(i + 1).filter(|v| !v.starts_with('-')).cloned();
            } else if let Some(v) = arg.strip_prefix(key).and_then(|r| r.strip_prefix('=')) {
                value = Some(v.to_owned());
            }
        }
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            let v = if v.contains(['\\', '/']) { stem(&v) } else { v };
            title.push_str(" · ");
            title.extend(v.chars().take(40));
            break;
        }
    }
    title
}

fn launch_of(pid: u32, snap: &Snapshot) -> Launch {
    let table: HashMap<u32, (&str, Option<u32>)> = snap.processes.iter().map(|p| (p.pid, (p.name.as_str(), p.parent_pid))).collect();
    let mut launch = describe(
        pid,
        &|p| table.get(&p).map(|(n, up)| ((*n).to_owned(), up.unwrap_or(0))),
        &|p| proc::command_line(p),
        &|p| proc::started_unix(p),
        &|p| proc::working_folder(p).unwrap_or_default(),
    );
    if launch.title.is_empty() {
        let path = crate::sources::win::process_image_name(pid).unwrap_or_default();
        launch.title = proc::file_version_text(&path, "FileDescription").filter(|t| !t.trim().is_empty()).unwrap_or_else(|| {
            if path.is_empty() {
                table.get(&pid).map(|(n, _)| (*n).to_owned()).unwrap_or_else(|| format!("PID {pid}"))
            } else {
                stem(&path)
            }
        });
    }
    launch
}

/// Walks up from the process on the GPU to the script the user started.
fn describe(
    pid: u32,
    table: &dyn Fn(u32) -> Option<(String, u32)>,
    command: &dyn Fn(u32) -> Option<String>,
    started: &dyn Fn(u32) -> Option<f64>,
    folder: &dyn Fn(u32) -> String,
) -> Launch {
    let mut out = Launch { main: pid, root: pid, ..Launch::default() };
    let name = table(pid).map(|(n, _)| n).unwrap_or_default();
    let is_python = runtime(&name);
    let args = split_args(&command(pid).unwrap_or_default());
    let (mut what, mut rest_at) = if is_python { what_runs(&args) } else { (What::Nothing, 0) };
    let mut rest: Vec<String> = args.get(rest_at..).unwrap_or_default().to_vec();
    // a data-loader or multiprocessing worker is named after its parent script
    let mut worker = matches!(&what, What::Code(code) if code.contains("spawn_main") || code.contains("resource_tracker") || code.contains("semaphore_tracker"));
    let mut current = pid;
    let mut named = pid;
    for _ in 0..8 {
        let Some((_, parent)) = table(current) else { break };
        let Some((parent_name, _)) = (parent != 0).then(|| table(parent)).flatten() else { break };
        // Windows reuses process numbers: a "parent" younger than its child is a stranger
        if let (Some(a), Some(b)) = (started(parent), started(current)) {
            if a > b + 0.5 {
                break;
            }
        }
        let parent_args = split_args(&command(parent).unwrap_or_default());
        if runtime(&parent_name) && is_python {
            let (up, at) = what_runs(&parent_args);
            if worker {
                what = up;
                rest_at = at;
                rest = parent_args.get(rest_at..).unwrap_or_default().to_vec();
                worker = matches!(&what, What::Code(code) if code.contains("spawn_main"));
                named = parent;
                out.main = parent;
            } else if up == what && up != What::Nothing {
                // the small launcher python.exe of a virtual environment runs the same script
            } else {
                match &up {
                    What::File(path) => out.launcher = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    What::Module(module) if module.contains("ipykernel") => out.launcher = "Jupyter notebook".to_owned(),
                    What::Module(module) => out.launcher = module.clone(),
                    _ => break,
                }
            }
        } else if let Some(script) = shell_script(&parent_name, &parent_args) {
            out.launcher = script;
        } else {
            break;
        }
        out.root = parent;
        current = parent;
    }
    if is_python {
        out.title = title_of(&what, &rest, &folder(named));
        out.script = match &what {
            What::File(path) if Path::new(path).is_absolute() => path.clone(),
            What::File(path) => Path::new(&folder(named)).join(path).display().to_string(),
            What::Module(module) => format!("-m {module}"),
            _ => String::new(),
        };
        out.service = matches!(&what, What::Module(m) if m.contains("ipykernel") || m.contains("jupyter")) || what == What::Nothing;
    } else {
        out.service = true;
    }
    out
}

/// Batch or PowerShell file a shell was started for; None for a terminal the user types in.
fn shell_script(name: &str, args: &[String]) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let shell = name.strip_suffix(".exe").unwrap_or(&name);
    if !matches!(shell, "cmd" | "powershell" | "pwsh" | "bash" | "sh") {
        return None;
    }
    args.iter().skip(1).find_map(|a| {
        let file = a.trim_matches(|c: char| c == '"' || c == '\'' || c == '&' || c.is_whitespace());
        let lower = file.to_ascii_lowercase();
        [".bat", ".cmd", ".ps1", ".sh"].iter().any(|e| lower.ends_with(e)).then(|| file.rsplit(['\\', '/']).next().unwrap_or(file).to_owned())
    })
}

/// What tells one process of an interpreter or a shell from the next: the script it runs.
pub fn script_title(name: &str, command: &str, folder: &str) -> Option<String> {
    let args = split_args(command);
    let last_part = |path: &str| path.rsplit(['\\', '/']).next().unwrap_or(path).to_owned();
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if runtime(name) {
        let (what, rest) = what_runs(&args);
        return match &what {
            What::Nothing => None,
            What::Code(code) if code.contains("spawn_main") || code.contains("resource_tracker") => Some("worker of a script".to_owned()),
            _ => Some(title_of(&what, args.get(rest..).unwrap_or_default(), folder)),
        };
    }
    match name {
        "java" | "javaw" => {
            let mut words = args.iter().skip(1);
            while let Some(word) = words.next() {
                match word.as_str() {
                    "-jar" => return words.next().map(|jar| last_part(jar)),
                    "-cp" | "-classpath" | "--class-path" | "-p" | "--module-path" => drop(words.next()),
                    option if option.starts_with('-') => {}
                    class => return Some(class.to_owned()),
                }
            }
            None
        }
        "node" | "rundll32" => {
            let script = last_part(args.iter().skip(1).find(|a| !a.starts_with('-'))?);
            Some(script.split(',').next().unwrap_or_default().to_owned())
        }
        _ => shell_script(name, &args),
    }
}

/// The script that started the job (a batch file running several trainings) is still at work.
pub fn root_alive(r: &Record) -> bool {
    r.root_pid != 0 && r.root_pid != r.pid && r.root_started > 0.0 && proc::started_unix(r.root_pid).map(|t| (t - r.root_started).abs() < 1.0).unwrap_or(false) && still_running(r.root_pid)
}

/// Whether that script does something right now: a batch window left open by `pause` or an
/// interactive prompt is alive too, but nothing more comes from it.
pub fn script_at_work(r: &Record, snap: &Snapshot) -> bool {
    if !root_alive(r) {
        return false;
    }
    snap.processes.iter().any(|p| {
        if p.pid == r.root_pid {
            return p.cpu_pct > 0.02;
        }
        p.parent_pid == Some(r.root_pid) && !matches!(p.name.to_ascii_lowercase().as_str(), "conhost" | "openconsole")
    })
}

fn still_running(pid: u32) -> bool {
    proc::Watch::new(pid).map(|w| w.exit_code().is_none()).unwrap_or(false)
}

// ---- progress from the terminal and log files -----------------------------------------

/// Reads the progress of the running jobs every few seconds; ends with the last job.
fn watch_logs(hub: Hub) {
    struct Following {
        tail: Option<Tail>,
        screen: Reader,
        searched: Option<std::time::Instant>,
        screen_misses: u32,
    }
    let mut following: HashMap<u64, Following> = HashMap::new();
    loop {
        let set = crate::engine::settings();
        let jobs: Vec<(u64, u32, String, f64, Option<PathBuf>)> = {
            let Ok(mut st) = hub.lock() else { return };
            if st.active.is_empty() {
                st.watcher = false;
                return;
            }
            if std::mem::take(&mut st.look_again) {
                following.clear();
            }
            let main = st.main_run().map(|r| r.record.id);
            let picked = (!set.train_log_path.is_empty()).then(|| PathBuf::from(&set.train_log_path));
            st.active
                .iter()
                .map(|r| (r.record.id, r.record.pid, r.record.folder.clone(), r.record.started, r.chosen_log.clone().or_else(|| picked.clone().filter(|_| Some(r.record.id) == main))))
                .collect()
        };
        following.retain(|id, _| jobs.iter().any(|j| j.0 == *id));
        for (id, pid, folder, started, chosen) in jobs {
            let f = following.entry(id).or_insert_with(|| Following { tail: None, screen: Reader::default(), searched: None, screen_misses: 0 });
            // a file picked by the user always wins
            if let Some(path) = &chosen {
                if f.tail.as_ref().map(|t| &t.path != path).unwrap_or(true) {
                    f.tail = Some(Tail::new(path.clone()));
                }
            } else if set.train_log_auto && f.tail.is_none() && f.searched.map(|t| t.elapsed() > Duration::from_secs(60)).unwrap_or(true) {
                f.searched = Some(std::time::Instant::now());
                f.tail = best_log(&folder, started);
            }
            let mut result: Option<(Progress, String)> = None;
            if let Some(tail) = &mut f.tail {
                let _ = tail.poll();
                if tail.reader.progress.found() {
                    result = Some((tail.reader.progress.clone(), tail.path.display().to_string()));
                }
            }
            if result.is_none() && set.train_log_auto && f.screen_misses < 3 {
                match console::screen_text(pid, 120) {
                    Some(text) => {
                        f.screen_misses = 0;
                        if read_screen(&mut f.screen, &text) {
                            result = Some((f.screen.progress.clone(), "terminal window".to_owned()));
                        }
                    }
                    // no console of its own: three tries, then leave it alone
                    None => f.screen_misses += 1,
                }
            }
            if let (Some((progress, source)), Ok(mut st)) = (result, hub.lock()) {
                if let Some(run) = st.active.iter_mut().find(|r| r.record.id == id) {
                    run.record.take_progress(&progress);
                    run.progress = progress;
                    run.progress_source = source;
                }
            }
        }
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(500));
            if hub.lock().map(|s| s.look_again || s.active.is_empty()).unwrap_or(true) {
                break;
            }
        }
    }
}

/// The terminal shows the same lines again and again: they are read afresh each time and
/// only the loss curve is carried over.
fn read_screen(kept: &mut Reader, text: &str) -> bool {
    let mut fresh = Reader::default();
    fresh.text(text);
    if !fresh.progress.found() {
        return kept.progress.found();
    }
    let new = fresh.progress;
    let old = &kept.progress;
    let mut curve = old.curve.clone();
    let last_x = curve.last().map(|p| p.0);
    for point in &new.curve {
        if last_x.map(|x| point.0 > x).unwrap_or(true) {
            curve.push(*point);
        }
    }
    if curve.len() > 400 {
        curve = curve.into_iter().step_by(2).collect();
    }
    let best = match (old.best_loss, new.best_loss) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    // totals announced at the start scroll away
    let (epochs, steps) = (new.epochs.or(old.epochs), new.steps.or(old.steps));
    kept.progress = Progress { curve, best_loss: best, epochs, steps, ..new };
    true
}

/// The log file of the job folder that holds the most useful progress.
fn best_log(folder: &str, started: f64) -> Option<Tail> {
    if folder.is_empty() {
        return None;
    }
    let mut best: Option<(u32, Tail)> = None;
    for path in trainlog::find_logs(Path::new(folder), started).into_iter().take(8) {
        let mut tail = Tail::new(path);
        if tail.poll().is_err() {
            continue;
        }
        let p = &tail.reader.progress;
        let score = p.loss.is_some() as u32 * 2 + p.step.is_some() as u32 + p.epoch.is_some() as u32 * 2 + p.fraction().is_some() as u32;
        // a single number in some unrelated text file is not a training log
        if score >= 2 && best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, tail));
        }
    }
    best.map(|b| b.1)
}

/// The user picked a log file (or "find it automatically" with None) for a run.
pub fn choose_log(hub: &Hub, id: u64, path: Option<PathBuf>) {
    if let Ok(mut st) = hub.lock() {
        if let Some(run) = st.active.iter_mut().find(|r| r.record.id == id) {
            run.chosen_log = path;
            run.progress = Progress::default();
            run.progress_source.clear();
            run.marks.clear();
        }
        st.look_again = true;
    }
}

// ---- files -------------------------------------------------------------------------------

fn load(st: &mut State, now: f64, persist: bool) {
    let read = |path: PathBuf| -> Vec<Record> { std::fs::read_to_string(path).map(|t| t.lines().filter_map(Record::load).collect()).unwrap_or_default() };
    st.past = read(past_file());
    let mut closed = false;
    for mut r in read(active_file()) {
        let same = r.process_started > 0.0 && proc::started_unix(r.pid).map(|t| (t - r.process_started).abs() < 0.5).unwrap_or(false) && still_running(r.pid);
        if same {
            r.ended = 0.0;
            r.outcome = Outcome::Running;
            // which GPU it uses shows up with the first samples
            let service = r.script.is_empty() || r.script.contains("ipykernel");
            let pid = r.pid;
            st.active.push(live(r, vec![pid], vec![0], service, false, now));
        } else if !st.past.iter().any(|p| p.id == r.id) {
            r.outcome = Outcome::Unseen;
            // last time Pulse saw it alive
            r.ended = r.ended.max(r.watched_from + r.watched_s);
            st.past.insert(0, r);
            closed = true;
        }
    }
    st.past.sort_by(|a, b| b.started.total_cmp(&a.started));
    if closed && persist {
        save(st, true);
    }
}

fn save(st: &State, with_past: bool) {
    let active: Vec<String> = st.active.iter().filter(|r| !r.manual).map(|r| r.record.save()).collect();
    write_lines(&active_file(), &active);
    if with_past {
        let past: Vec<String> = st.past.iter().map(Record::save).collect();
        write_lines(&past_file(), &past);
    }
}

/// Writes next to the file and swaps, so a power cut never leaves half a file.
fn write_lines(path: &Path, lines: &[String]) {
    if lines.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let mut text = lines.join("\n");
    text.push('\n');
    let temp = path.with_extension("tmp");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(&temp, path);
    }
}

/// Saves the running jobs (Pulse or Windows is closing).
pub fn save_now(hub: &Hub) {
    if let Ok(st) = hub.lock() {
        if st.loaded {
            save(&st, false);
        }
    }
}

pub fn set_note(hub: &Hub, id: u64, note: &str) {
    if let Ok(mut st) = hub.lock() {
        if let Some(r) = st.past.iter_mut().find(|r| r.id == id) {
            r.note = note.chars().filter(|c| !c.is_control()).take(300).collect();
        }
        save(&st, true);
    }
}

pub fn delete(hub: &Hub, id: u64) {
    if let Ok(mut st) = hub.lock() {
        st.past.retain(|r| r.id != id);
        let past: Vec<String> = st.past.iter().map(Record::save).collect();
        write_lines(&past_file(), &past);
    }
}

/// Table of all runs for a spreadsheet.
pub fn csv(runs: &[Record], utc_offset: i64) -> String {
    let mut out = String::from(
        "title,started,ended,hours,result,exit_code,gpu,avg_load_pct,gpu_waiting_pct,avg_power_w,max_power_w,avg_temp_c,max_temp_c,peak_vram_mib,peak_ram_mib,gpu_energy_wh,cost,currency,epoch,epochs,last_loss,best_loss,speed,script,command,note\n",
    );
    let quote = |t: &str| format!("\"{}\"", t.replace('"', "\"\""));
    let num = |v: Option<f32>| v.map(|v| format!("{v:.1}")).unwrap_or_default();
    let any = |v: Option<f64>| v.map(|v| v.to_string()).unwrap_or_default();
    for r in runs {
        let when = |t: f64| if t > 0.0 { crate::when::date_time(t, utc_offset) } else { String::new() };
        out.push_str(&format!(
            "{},{},{},{:.3},{},{},{},{},{},{},{:.1},{},{:.0},{},{},{:.2},{},{},{},{},{},{},{},{},{},{}\n",
            quote(&r.title),
            when(r.started),
            when(r.ended),
            r.seconds(r.ended) / 3600.0,
            r.outcome.label(),
            r.exit_code.map(|c| c.to_string()).unwrap_or_default(),
            quote(&r.gpu),
            num(r.load.get()),
            num(r.waiting_pct()),
            num(r.power.get()),
            r.max_power,
            num(r.temp.get()),
            r.max_temp,
            r.peak_vram >> 20,
            r.peak_ram >> 20,
            r.energy_wh,
            r.cost().map(|c| format!("{c:.3}")).unwrap_or_default(),
            quote(&r.currency),
            any(r.epoch),
            any(r.epochs),
            any(r.loss),
            any(r.best_loss),
            quote(&r.rate),
            quote(&r.script),
            quote(&r.command),
            quote(&r.note),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::words::way;

    fn args(command: &str) -> Vec<String> {
        split_args(command)
    }

    #[test]
    fn command_lines() {
        assert_eq!(args(r#""C:\Program Files\Python\python.exe" -u train.py --name "my run""#), vec![r"C:\Program Files\Python\python.exe", "-u", "train.py", "--name", "my run"]);
        assert_eq!(what_runs(&args("python -X dev -u scripts/train.py --lr 1")).0, What::File("scripts/train.py".into()));
        assert_eq!(what_runs(&args("python -m ipykernel_launcher -f x.json")).0, What::Module("ipykernel_launcher".into()));
        assert_eq!(what_runs(&args("python -m torch.distributed.run --nproc_per_node 2 train.py --lr 1")).0, What::File("train.py".into()));
        assert_eq!(what_runs(&args("python")).0, What::Nothing);
    }

    #[test]
    fn titles() {
        let title = |command: &str, folder: &str| {
            let a = args(&way(command));
            let (what, at) = what_runs(&a);
            title_of(&what, &a[at..], &way(folder))
        };
        assert_eq!(title("python -u scripts/evaluate_video.py --split test --stride 1 --name C0", r"E:\jobs"), "evaluate_video · C0");
        assert_eq!(title("python train.py", r"E:\projects\unet"), "unet · train");
        assert_eq!(title(r"python E:\projects\unet\src\main.py --config configs\big.yaml", r"C:\"), "unet · main · big");
        assert_eq!(title("python -m ipykernel_launcher -f x.json", ""), "Jupyter notebook");
        assert_eq!(title("python -m ultralytics.train --model=yolo", ""), "ultralytics.train · yolo");
    }

    /// The process chain of a real job: batch script, venv launcher pairs, worker.
    #[test]
    fn finds_the_script_and_its_launcher() {
        let table = |p: u32| -> Option<(String, u32)> {
            let (name, parent) = match p {
                50 => ("python.exe", 40),
                40 => ("python.exe", 31),
                31 => ("python.exe", 30),
                30 => ("python.exe", 20),
                20 => ("python.exe", 10),
                10 => ("cmd.exe", 5),
                5 => ("explorer.exe", 1),
                _ => return None,
            };
            Some((name.to_owned(), parent))
        };
        let command = |p: u32| -> Option<String> {
            Some(way(
                match p {
                    50 => r#"python.exe -c "from multiprocessing.spawn import spawn_main; spawn_main(parent_pid=40)" --multiprocessing-fork"#,
                    40 | 31 => r"python.exe -u scripts/measure.py --name C0",
                    30 | 20 => r"python.exe scripts\night_run.py --root D:\x",
                    10 => r"C:\Windows\system32\cmd.exe /c E:\jobs\night.bat",
                    _ => "explorer.exe",
                },
            ))
        };
        let started = |p: u32| Some(1000.0 + p as f64);
        let folder = |_: u32| way(r"E:\jobs");
        let l = describe(40, &table, &command, &started, &folder);
        assert_eq!((l.title.as_str(), l.main, l.root, l.launcher.as_str(), l.service), ("measure · C0", 40, 10, "night.bat", false));
        assert_eq!(l.script, way(r"E:\jobs\scripts/measure.py"));
        // the worker joins its parent's run
        let w = describe(50, &table, &command, &started, &folder);
        assert_eq!((w.title.as_str(), w.main, w.root), ("measure · C0", 40, 10));
        assert_eq!(w.script, l.script);
        // a reused process number is not a parent
        let late = |p: u32| Some(if p == 31 { 9000.0 } else { 1000.0 + p as f64 });
        assert_eq!(describe(40, &table, &command, &late, &folder).root, 40);
    }

    #[test]
    fn records_survive_the_file() {
        let mut r = Record { id: 7, pid: 42, title: "a\tb\\n = c".into(), started: 1000.0, ended: 4600.0, outcome: Outcome::Failed, exit_code: Some(1), ..Record::default() };
        r.load.add(Some(80.0), 10.0);
        r.load.add(Some(40.0), 10.0);
        r.curve = vec![[1.0, 2.0, 3.0, 4.0], [5.0, 6.0, 7.0, 8.0]];
        r.losses = vec![(1.0, 0.5), (2.0, 0.25)];
        r.metrics = vec![("accuracy".into(), 0.9)];
        r.loss = Some(0.25);
        r.note = "best so far\nsecond line".into();
        let back = Record::load(&r.save()).unwrap();
        assert_eq!((back.title.as_str(), back.note.as_str(), back.outcome, back.exit_code), (r.title.as_str(), r.note.as_str(), r.outcome, r.exit_code));
        assert_eq!((back.load.get(), &back.curve, &back.losses, &back.metrics, back.loss), (Some(60.0), &r.curve, &r.losses, &r.metrics, Some(0.25)));
        assert_eq!(back.seconds(0.0), 3600.0);
    }

    #[test]
    fn time_left_follows_the_pace() {
        let mut marks = VecDeque::new();
        for i in 0..=60 {
            note_progress(&mut marks, i as f64 * 10.0, i as f64 * 0.005);
        }
        // 30 % after 600 s: 1400 s to go
        assert!((left_from_marks(&marks, 600.0).unwrap() - 1400.0).abs() < 1.0);
        // a new bar starts over
        note_progress(&mut marks, 610.0, 0.0);
        assert!(left_from_marks(&marks, 610.0).is_none());
    }

    fn sample(t: f64, load: f32) -> Snapshot {
        let gpu = GpuSample {
            name: "NVIDIA T1200 Laptop GPU".into(),
            load: Some(load),
            dedicated_total: 4 << 30,
            dedicated_used: Some(3 << 30),
            procs: vec![GpuProc { pid: 4_000_000_000, name: "python.exe".into(), pct: load, engine: "CUDA (NVML)".into(), ..GpuProc::default() }],
            ..GpuSample::default()
        };
        let me = crate::snapshot::ProcSample { pid: 4_000_000_000, name: "python.exe".into(), ..Default::default() };
        Snapshot { t_unix: t, gpus: vec![gpu], processes: vec![me], ..Snapshot::default() }
    }

    /// Starts after 45 s of load, not for a short burst, and ends when the process is gone.
    #[test]
    fn a_run_from_start_to_end() {
        let hub = new_hub();
        hub.lock().unwrap().loaded = true;
        let set = UserSettings::default();
        let mut t = 1000.0;
        for _ in 0..30 {
            assert!(tick(&hub, &sample(t, 98.0), &set, false).is_empty());
            t += 1.0;
        }
        let mut started = 0;
        for _ in 0..60 {
            started += tick(&hub, &sample(t, 98.0), &set, false).iter().filter(|e| matches!(e, Event::Started)).count();
            t += 1.0;
        }
        assert_eq!(started, 1);
        let ended = (0..40).find_map(|i| {
            let mut gone = sample(t + i as f64, 0.0);
            gone.processes[0].pid = 1;
            tick(&hub, &gone, &set, false).into_iter().find_map(|e| if let Event::Ended(r) = e { Some(r) } else { None })
        });
        let r = ended.expect("the run ended");
        assert_eq!(r.outcome, Outcome::Unseen);
        assert_eq!(r.peak_vram, 3 << 30);
        assert!(r.watched_s > 40.0 && r.load.get().unwrap() > 60.0);
    }
}
