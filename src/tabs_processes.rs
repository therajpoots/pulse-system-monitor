//! Processes tab: every program with what it uses, the heaviest ones on top, and the chosen one
//! explained next to the list with what can be done about it. The table is the one the sampler
//! reads every two seconds anyway; lines are built again only when it or a control changed.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Key, Layout, Modifiers, Painter, Rect, RichText, Sense, Ui, UiBuilder};

use crate::appicon;
use crate::brand;
use crate::dashboard::panel;
use crate::icons::{self, Icon};
use crate::program_notes::Notes;
use crate::program_panel::{Act, Member, Panel, Subject};
use crate::shell::Popup;
use crate::snapshot::{ProcSample, Snapshot};
use crate::sources::proc;
use crate::sources::win::{self, AppWindow};
use crate::table::tint;
use crate::tabs::{self, TabCtx, TabState};
use crate::theme::*;
use crate::tile_art::{self, of_speed, Art, Show, Tile};
use crate::widgets::*;
use crate::zoom;

/// Points of the small graphs: two minutes.
pub const POINTS: usize = 60;
const ROW: f32 = 24.0;
const HEAD: f32 = 36.0;
const NAME_MIN: f32 = 170.0;
/// Left of the name: the arrow that unfolds a program.
const ARROW: f32 = 20.0;
/// Free strip for the scroll bar.
const BAR: f32 = 10.0;
/// From this width on the details stand next to the list.
const SIDE_BY_SIDE: f32 = 900.0;
/// The order stays as it is this long after the pointer last moved over the list.
const HOLD_S: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Condition {
    #[default]
    Runs,
    /// A store app Windows put to sleep.
    Asleep,
    Paused,
    /// Its window no longer answers.
    Stuck,
}

/// One line: a process, or all processes of a program together.
#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub pid: u32,
    pub name: String,
    /// The name in small letters: lines are grouped and searched by it.
    pub key: String,
    /// Processes in this line.
    pub count: usize,
    /// Stands below the program it belongs to.
    pub inside: bool,
    pub cpu: f32,
    pub gpu: f32,
    pub engine: String,
    pub vram: u64,
    pub memory: u64,
    pub growth: i64,
    pub growth_s: f32,
    pub disk: f64,
    pub net: f64,
    pub threads: u32,
    pub handles: u32,
    pub age: f64,
    pub parent: u32,
    pub condition: Condition,
    /// Title of its window.
    pub title: String,
}

impl Entry {
    fn of(p: &ProcSample) -> Self {
        Self {
            pid: p.pid,
            name: p.name.clone(),
            key: p.name.to_lowercase(),
            count: 1,
            cpu: p.cpu_pct,
            gpu: p.gpu_pct,
            engine: p.gpu_engine.clone(),
            vram: p.gpu_dedicated + p.gpu_shared,
            memory: p.ws_private,
            growth: p.private_growth.unwrap_or(0),
            growth_s: p.growth_span_s,
            disk: p.io_read_bps + p.io_write_bps,
            threads: p.threads,
            handles: p.handles,
            age: p.elapsed_s,
            parent: p.parent_pid.unwrap_or(0),
            ..Self::default()
        }
    }

    /// All processes of a program as one line. The one with a window stands for it, else the
    /// one that started first.
    pub fn join(members: &[&Entry]) -> Self {
        let Some(face) = members.iter().max_by(|a, b| (!a.title.is_empty()).cmp(&!b.title.is_empty()).then(a.age.total_cmp(&b.age))) else {
            return Self::default();
        };
        let mut engines: Vec<(&str, f32)> = Vec::new();
        for m in members.iter().filter(|m| m.gpu > 0.0) {
            match engines.iter_mut().find(|(name, _)| *name == m.engine) {
                Some((_, load)) => *load += m.gpu,
                None => engines.push((&m.engine, m.gpu)),
            }
        }
        let (engine, gpu) = engines.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or(("", 0.0));
        let has = |c: Condition| members.iter().any(|m| m.condition == c);
        Self {
            count: members.len(),
            inside: false,
            cpu: members.iter().map(|m| m.cpu).sum(),
            gpu: gpu.min(100.0),
            engine: engine.to_owned(),
            vram: members.iter().map(|m| m.vram).sum(),
            memory: members.iter().map(|m| m.memory).sum(),
            growth: members.iter().map(|m| m.growth).sum(),
            growth_s: members.iter().map(|m| m.growth_s).fold(0.0, f32::max),
            disk: members.iter().map(|m| m.disk).sum(),
            net: members.iter().map(|m| m.net).sum(),
            threads: members.iter().map(|m| m.threads).sum(),
            handles: members.iter().map(|m| m.handles).sum(),
            age: members.iter().map(|m| m.age).fold(0.0, f64::max),
            condition: if has(Condition::Stuck) {
                Condition::Stuck
            } else if has(Condition::Paused) {
                Condition::Paused
            } else if has(Condition::Runs) {
                Condition::Runs
            } else {
                Condition::Asleep
            },
            ..(*face).clone()
        }
    }

    /// Tells lines apart from one table to the next: the process, or the program of several.
    fn id(&self) -> u64 {
        if self.count < 2 {
            return self.pid as u64;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.key.hash(&mut hasher);
        hasher.finish() | 1 << 63
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
enum Column {
    Name,
    Pid,
    #[default]
    Cpu,
    Gpu,
    Engine,
    Vram,
    Memory,
    Growth,
    Disk,
    Net,
    Threads,
    Handles,
    Age,
}

/// Column, name, width, how early it leaves a narrow table (high goes first), and what it says.
const COLUMNS: [(Column, &str, f32, u8, &str); 12] = [
    (Column::Pid, "ID", 50.0, 6, "The number Windows gave the process."),
    (Column::Cpu, "CPU", 68.0, 0, "Share of all processors together."),
    (Column::Gpu, "GPU", 68.0, 2, "Load of the busiest engine it uses. Training runs on the compute engine, which Task Manager leaves out."),
    (Column::Engine, "Engine", 76.0, 11, "The part of the graphics card it works on."),
    (Column::Vram, "GPU memory", 78.0, 3, "Memory of the graphics card, and normal memory the card uses."),
    (Column::Memory, "Memory", 74.0, 1, "Memory that only this program uses."),
    (Column::Growth, "Growth", 72.0, 8, "How much its memory changed lately. One that only ever grows may have a leak."),
    (Column::Disk, "Disk", 78.0, 4, "Reading and writing together. Files Windows still holds in memory count too."),
    (Column::Net, "Network", 78.0, 5, "Download and upload together. The services of Windows are only counted when Pulse runs as administrator."),
    (Column::Threads, "Threads", 54.0, 9, "Pieces of work it can do side by side."),
    (Column::Handles, "Handles", 58.0, 10, "Files, windows and connections it holds open. A number that only grows is a leak."),
    (Column::Age, "Running", 76.0, 7, "Time since it started."),
];

/// The columns with a picture behind their numbers.
const PARTS: [Column; 6] = [Column::Cpu, Column::Gpu, Column::Vram, Column::Memory, Column::Disk, Column::Net];

/// What full colour means in each column.
struct Scale {
    memory: f64,
    vram: f64,
}

impl Scale {
    fn of(snap: &Snapshot) -> Scale {
        let vram = snap.gpus.iter().map(|gpu| tabs::gpu_vram(gpu).1).max().unwrap_or(0);
        Scale { memory: (snap.mem.total as f64).max(1.0), vram: vram.max(1 << 30) as f64 }
    }
}

impl Column {
    fn color(self) -> Color32 {
        match self {
            Column::Cpu => brand::processor(),
            Column::Gpu | Column::Engine => brand::card(0),
            Column::Vram => TEAL,
            Column::Memory => PURPLE,
            Column::Growth => ORANGE,
            Column::Disk => AMBER,
            Column::Net => CYAN,
            _ => MUTED(),
        }
    }

    /// What comes up behind the numbers while the pointer is on them.
    fn art(self) -> Option<Art> {
        match self {
            Column::Cpu => Some(Art::Processor),
            Column::Gpu => Some(Art::Card),
            Column::Vram | Column::Memory => Some(Art::Memory),
            Column::Disk => Some(Art::Ssd),
            Column::Net => Some(Art::Internet),
            _ => None,
        }
    }

    /// How much of the part a program takes, 0 to 1, for the picture of it.
    fn load(self, e: &Entry, scale: &Scale) -> f32 {
        match self {
            Column::Cpu => e.cpu / 100.0,
            Column::Gpu => e.gpu / 100.0,
            Column::Vram => (e.vram as f64 / scale.vram) as f32,
            Column::Memory => (e.memory as f64 / scale.memory) as f32,
            // what the cell does not name does not move either
            Column::Disk if e.disk >= 1024.0 => of_speed(e.disk),
            Column::Net if e.net >= 1.0 => of_speed(e.net),
            _ => 0.0,
        }
    }

    /// Text of a cell and how much colour it gets, 0 to 1.
    fn cell(self, e: &Entry, scale: &Scale) -> (String, f32) {
        let nothing = || ("·".to_owned(), 0.0);
        let percent = |v: f32| if v < 0.05 { nothing() } else { (format!("{v:.1} %"), v / 60.0) };
        match self {
            Column::Name => (e.name.clone(), 0.0),
            Column::Pid if e.count > 1 => nothing(),
            Column::Pid => (e.pid.to_string(), 0.0),
            Column::Cpu => percent(e.cpu),
            Column::Gpu => percent(e.gpu),
            Column::Engine if e.gpu < 0.05 => nothing(),
            Column::Engine => (e.engine.clone(), 0.0),
            Column::Vram if e.vram < 1 << 20 => nothing(),
            Column::Vram => (fmt_bytes(e.vram), (e.vram as f64 / scale.vram * 1.5) as f32),
            Column::Memory => (fmt_bytes(e.memory), (e.memory as f64 / scale.memory * 4.0) as f32),
            Column::Growth if e.growth.abs() < 1 << 20 => nothing(),
            Column::Growth => {
                let text = format!("{}{}", if e.growth > 0 { "+" } else { "−" }, fmt_bytes(e.growth.unsigned_abs()));
                (text, if e.growth > 0 { e.growth as f32 / (1u64 << 30) as f32 } else { 0.0 })
            }
            Column::Disk if e.disk < 1024.0 => nothing(),
            Column::Disk => (fmt_rate(e.disk), (e.disk / 300e6) as f32),
            Column::Net if e.net < 1.0 => nothing(),
            Column::Net => (fmt_net_rate(e.net), (e.net / 12e6) as f32),
            Column::Threads => (group_thousands(e.threads as u64), 0.0),
            Column::Handles => (group_thousands(e.handles as u64), 0.0),
            Column::Age => (short_age(e.age), 0.0),
        }
    }

    /// Largest first, or from A to Z.
    fn compare(self, a: &Entry, b: &Entry) -> Ordering {
        match self {
            Column::Name => a.key.cmp(&b.key),
            Column::Pid => a.pid.cmp(&b.pid),
            Column::Engine => (a.gpu < 0.05).cmp(&(b.gpu < 0.05)).then_with(|| a.engine.cmp(&b.engine)),
            Column::Cpu => b.cpu.total_cmp(&a.cpu),
            Column::Gpu => b.gpu.total_cmp(&a.gpu).then(b.vram.cmp(&a.vram)),
            Column::Vram => b.vram.cmp(&a.vram),
            Column::Memory => b.memory.cmp(&a.memory),
            Column::Growth => b.growth.cmp(&a.growth),
            Column::Disk => b.disk.total_cmp(&a.disk),
            Column::Net => b.net.total_cmp(&a.net),
            Column::Threads => b.threads.cmp(&a.threads),
            Column::Handles => b.handles.cmp(&a.handles),
            Column::Age => b.age.total_cmp(&a.age),
        }
    }
}

/// "42 s", "17 min", "2 h 13", "12 d 4 h"
fn short_age(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h {:02}", s / 3600, s % 3600 / 60),
        _ => format!("{} d {} h", s / 86_400, s % 86_400 / 3600),
    }
}

/// The columns that leave the name at least `NAME_MIN`, in the order of the table.
fn fitting(width: f32, network: bool) -> Vec<&'static (Column, &'static str, f32, u8, &'static str)> {
    let mut shown: Vec<_> = COLUMNS.iter().filter(|c| network || c.0 != Column::Net).collect();
    while shown.len() > 1 && shown.iter().map(|c| c.2).sum::<f32>() > width - NAME_MIN {
        let first_to_go = shown.iter().enumerate().max_by_key(|(_, c)| c.3).map(|(i, _)| i).unwrap_or(0);
        shown.remove(first_to_go);
    }
    shown
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Quick {
    #[default]
    All,
    Active,
    Gpu,
    Disk,
    Big,
    Growing,
    New,
    Stuck,
}

impl Quick {
    const ALL: [Quick; 8] = [Quick::All, Quick::Active, Quick::Gpu, Quick::Disk, Quick::Big, Quick::Growing, Quick::New, Quick::Stuck];

    fn words(self) -> (&'static str, &'static str) {
        match self {
            Quick::All => ("All", "Everything that runs"),
            Quick::Active => ("Active", "Uses the processor: 0.5 % or more"),
            Quick::Gpu => ("GPU", "Works on the graphics card or holds its memory"),
            Quick::Disk => ("Disk", "Reads or writes files right now"),
            Quick::Big => ("Big", "100 MiB of memory or more"),
            Quick::Growing => ("Growing", "Takes more memory than a while ago"),
            Quick::New => ("New", "Started in the last 10 minutes"),
            Quick::Stuck => ("Not responding", "The window no longer answers"),
        }
    }

    fn takes(self, e: &Entry) -> bool {
        match self {
            Quick::All => true,
            Quick::Active => e.cpu >= 0.5,
            Quick::Gpu => e.gpu >= 0.05 || e.vram >= 1 << 20,
            Quick::Disk => e.disk >= 1024.0,
            Quick::Big => e.memory >= 100 << 20,
            Quick::Growing => e.growth >= 1 << 20,
            Quick::New => e.age < 600.0,
            Quick::Stuck => e.condition == Condition::Stuck,
        }
    }
}

/// What the details describe. The start time tells a reused process number apart.
#[derive(Clone, PartialEq, Debug)]
struct Choice {
    pid: u32,
    key: String,
    name: String,
    whole: bool,
    started: f64,
}

/// The heaviest program for one part of the PC.
#[derive(Clone)]
struct Heavy {
    entry: Entry,
    text: String,
    color: Color32,
    /// How much of the part it takes, 0 to 1.
    load: f32,
    column: Column,
}

pub struct View {
    search: String,
    quick: Quick,
    /// All processes of a program in one line.
    together: bool,
    sort: Column,
    reversed: bool,
    unfolded: HashSet<String>,
    choice: Option<Choice>,
    /// The details above the list (narrow window) or above the sheet.
    popup: Popup,
    /// The table lies open in a sheet.
    sheet: bool,
    /// Scroll to the chosen line in the next frame.
    jump: bool,
    /// Which table the lines were built from, and when it was read.
    mark: Option<(usize, u32, u64)>,
    table_t: f64,
    dirty: bool,
    held: bool,
    singles: Vec<Entry>,
    lines: Vec<Entry>,
    programs: usize,
    counts: [usize; 8],
    heaviest: Vec<Heavy>,
    /// CPU, GPU, memory, GPU memory, disk, network by process.
    tracks: HashMap<u32, VecDeque<[f32; 6]>>,
    windows: Vec<AppWindow>,
    notes: Notes,
    subject: Option<Subject>,
    panel: Panel,
}

impl Default for View {
    fn default() -> Self {
        Self {
            search: String::new(),
            quick: Quick::All,
            together: true,
            sort: Column::Cpu,
            reversed: false,
            unfolded: HashSet::new(),
            choice: None,
            popup: Popup::default(),
            sheet: false,
            jump: false,
            mark: None,
            table_t: 0.0,
            dirty: false,
            held: false,
            singles: Vec::new(),
            lines: Vec::new(),
            programs: 0,
            counts: [0; 8],
            heaviest: Vec::new(),
            tracks: HashMap::new(),
            windows: Vec::new(),
            notes: Notes::default(),
            subject: None,
            panel: Panel::default(),
        }
    }
}

impl View {
    /// A click on a heading: sorts by it, a second one turns the order round.
    fn sort_by(&mut self, column: Option<Column>) {
        let Some(column) = column else { return };
        self.reversed = self.sort == column && !self.reversed;
        self.sort = column;
        self.dirty = true;
    }

    /// Shows the lines of one program.
    pub fn find(&mut self, name: &str) {
        self.search = name.to_owned();
        self.quick = Quick::All;
        self.together = true;
        self.dirty = true;
    }

    /// Another tab is shown: gives back the memory, keeps what was chosen.
    pub fn rest(&mut self) {
        if self.mark.is_none() {
            return;
        }
        *self = Self {
            search: std::mem::take(&mut self.search),
            quick: self.quick,
            together: self.together,
            sort: self.sort,
            reversed: self.reversed,
            unfolded: std::mem::take(&mut self.unfolded),
            choice: self.choice.take(),
            panel: std::mem::take(&mut self.panel),
            ..Self::default()
        };
        self.panel.rest();
    }

    /// Takes over a new process table, and builds the lines when something changed.
    fn follow(&mut self, ui: &Ui, cx: &TabCtx) {
        let processes = &cx.snap.processes;
        let mark = processes.first().map(|p| (processes.len(), p.pid, p.elapsed_s.to_bits()));
        if mark.is_some() && mark != self.mark {
            self.mark = mark;
            self.table_t = cx.snap.t_unix;
            self.windows = win::app_windows();
            self.read_table(ui, cx);
            self.dirty = true;
        }
        if self.panel.take_changed() {
            let panel = &self.panel;
            self.singles.retain(|e| !panel.gone(e.pid));
            for e in &mut self.singles {
                match panel.paused_here(e.pid) {
                    Some(true) => e.condition = Condition::Paused,
                    Some(false) if e.condition == Condition::Paused => e.condition = Condition::Runs,
                    _ => {}
                }
            }
            self.dirty = true;
        }
        if self.dirty {
            self.dirty = false;
            self.arrange(cx);
            self.subject = self.describe(cx);
        }
    }

    fn read_table(&mut self, ui: &Ui, cx: &TabCtx) {
        let alive: HashSet<u32> = cx.snap.processes.iter().map(|p| p.pid).collect();
        self.panel.keep(&alive, cx.snap.t_unix);
        self.notes.keep(&alive);
        self.tracks.retain(|pid, _| alive.contains(pid));
        let net: HashMap<u32, f64> = cx.snap.net_apps.iter().map(|a| (a.pid, a.down_bps + a.up_bps)).collect();
        let windows: HashMap<u32, &AppWindow> = self.windows.iter().rev().map(|w| (w.pid, w)).collect();
        let mut singles: Vec<Entry> = Vec::with_capacity(cx.snap.processes.len());
        for p in &cx.snap.processes {
            if self.panel.gone(p.pid) {
                continue;
            }
            let mut e = Entry::of(p);
            e.net = net.get(&p.pid).copied().unwrap_or(0.0);
            if let Some(window) = windows.get(&p.pid) {
                e.title = window.title.clone();
                if window.hung {
                    e.condition = Condition::Stuck;
                }
            }
            if p.suspended {
                // Windows puts apps from the store to sleep while nobody sees them
                let store = || {
                    let path = appicon::path_of(ui.ctx(), p.pid, &p.name).map(|p| p.to_lowercase());
                    path.map(|p| ["\\windowsapps\\", "\\systemapps\\", "\\immersivecontrolpanel\\"].iter().any(|f| p.contains(f))).unwrap_or(true)
                };
                e.condition = if self.panel.paused_here(p.pid) == Some(true) || !store() { Condition::Paused } else { Condition::Asleep };
            }
            let track = self.tracks.entry(p.pid).or_default();
            if track.len() == POINTS {
                track.pop_front();
            }
            track.push_back([e.cpu, e.gpu, e.memory as f32, e.vram as f32, e.disk as f32, e.net as f32]);
            singles.push(e);
        }
        self.singles = singles;
    }

    /// Search, grouping, quick filter and order.
    fn arrange(&mut self, cx: &TabCtx) {
        let programs = by_program(self.singles.iter());
        self.programs = programs.len();
        self.heaviest = heaviest(&programs, cx.snap.net_apps_available, &Scale::of(cx.snap));

        let wanted = self.search.trim().to_lowercase();
        let found = self.singles.iter().filter(|e| {
            wanted.is_empty() || e.key.contains(&wanted) || e.title.to_lowercase().contains(&wanted) || e.pid.to_string() == wanted
        });
        let groups: Vec<Vec<&Entry>> = if self.together { by_program(found) } else { found.map(|e| vec![e]).collect() };
        let mut lines: Vec<(Entry, &Vec<&Entry>)> = groups.iter().map(|g| (if g.len() == 1 { g[0].clone() } else { Entry::join(g) }, g)).collect();
        self.counts = Quick::ALL.map(|q| lines.iter().filter(|(e, _)| q.takes(e)).count());
        lines.retain(|(e, _)| self.quick.takes(e));

        let places: HashMap<u64, usize> = if self.held { self.lines.iter().enumerate().map(|(i, e)| (e.id(), i)).collect() } else { HashMap::new() };
        let place = |e: &Entry| places.get(&e.id()).copied().unwrap_or(usize::MAX);
        let order = |a: &Entry, b: &Entry| {
            let first = self.sort.compare(a, b);
            place(a)
                .cmp(&place(b))
                .then(if self.reversed { first.reverse() } else { first })
                .then_with(|| b.cpu.total_cmp(&a.cpu))
                .then_with(|| b.memory.cmp(&a.memory))
                .then(a.pid.cmp(&b.pid))
        };
        lines.sort_by(|a, b| order(&a.0, &b.0));
        let mut out: Vec<Entry> = Vec::with_capacity(lines.len());
        for (line, group) in lines {
            let open = line.count > 1 && self.unfolded.contains(&line.key);
            out.push(line);
            if open {
                let at = out.len();
                out.extend(group.iter().map(|e| Entry { inside: true, ..(*e).clone() }));
                out[at..].sort_by(|a, b| order(a, b));
            }
        }
        self.lines = out;
    }

    fn choose(&mut self, entry: &Entry) {
        self.choice = Some(Choice {
            pid: entry.pid,
            key: entry.key.clone(),
            name: entry.name.clone(),
            whole: entry.count > 1,
            started: self.table_t - entry.age,
        });
        self.panel.forget_words();
        self.dirty = true;
    }

    fn is_chosen(&self, entry: &Entry) -> bool {
        self.choice.as_ref().is_some_and(|c| if c.whole { entry.count > 1 && entry.key == c.key } else { entry.count < 2 && entry.pid == c.pid })
    }

    /// Everything the details show about the choice; None once it has ended.
    fn describe(&self, cx: &TabCtx) -> Option<Subject> {
        let choice = self.choice.as_ref()?;
        let born = |e: &Entry| self.table_t - e.age;
        let mut members: Vec<&Entry> = self
            .singles
            .iter()
            .filter(|e| if choice.whole { e.key == choice.key } else { e.pid == choice.pid && (born(e) - choice.started).abs() < 5.0 })
            .collect();
        let entry = match members.as_slice() {
            [] => return None,
            [one] => (*one).clone(),
            _ => Entry::join(&members),
        };
        // the first one started comes first: it can start the others again, so it also ends first
        members.sort_by(|a, b| b.age.total_cmp(&a.age));
        let name_of = |pid: u32| cx.snap.processes.iter().find(|p| p.pid == pid).map(|p| (p.name.clone(), p.elapsed_s));
        let root = members.first().map(|m| (m.parent, m.age)).unwrap_or_default();
        // Windows reuses process numbers: a "parent" younger than its child is a stranger
        let parent = name_of(root.0).filter(|(_, age)| root.0 != 0 && *age + 1.0 >= root.1).map(|(name, _)| (root.0, name));
        let inside: HashSet<u32> = members.iter().map(|m| m.pid).collect();
        let table: Vec<(u32, u32, f64)> = self.singles.iter().map(|e| (e.pid, e.parent, born(e))).collect();
        let mut helpers: Vec<u32> = Vec::new();
        for pid in members.iter().flat_map(|m| proc::tree(m.pid, &table)) {
            if !inside.contains(&pid) && !helpers.contains(&pid) {
                helpers.push(pid);
            }
        }
        let member = |e: &Entry| Member { pid: e.pid, name: e.name.clone(), started: born(e), paused: e.condition == Condition::Paused };
        let mut track = vec![[0.0f32; 6]; members.iter().filter_map(|m| self.tracks.get(&m.pid)).map(|t| t.len()).max().unwrap_or(0)];
        for points in members.iter().filter_map(|m| self.tracks.get(&m.pid)) {
            let skip = track.len() - points.len();
            for (sum, point) in track[skip..].iter_mut().zip(points) {
                for (a, b) in sum.iter_mut().zip(point) {
                    *a += b;
                }
            }
        }
        let windows = self.windows.iter().filter(|w| inside.contains(&w.pid)).count();
        Some(Subject {
            members: members.iter().map(|e| member(e)).collect(),
            helpers: helpers.iter().filter_map(|pid| self.singles.iter().find(|e| e.pid == *pid)).map(member).collect(),
            entry,
            parent,
            track,
            windows,
        })
    }
}

/// Processes with the same name, in the order they came.
fn by_program<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<Vec<&'a Entry>> {
    let mut places: HashMap<&str, usize> = HashMap::new();
    let mut out: Vec<Vec<&Entry>> = Vec::new();
    for e in entries {
        let at = *places.entry(&e.key).or_insert(out.len());
        if at == out.len() {
            out.push(Vec::new());
        }
        out[at].push(e);
    }
    out
}

/// The program that uses most of each part, as far as it uses enough to be worth a tile.
fn heaviest(programs: &[Vec<&Entry>], network: bool, scale: &Scale) -> Vec<Heavy> {
    let top = |column: Column, least: f64, value: &dyn Fn(&Entry) -> f64, text: &dyn Fn(&Entry) -> String| -> Option<Heavy> {
        let (group, _) = programs.iter().map(|g| (g, g.iter().map(|e| value(e)).sum::<f64>())).filter(|(_, v)| *v >= least).max_by(|a, b| a.1.total_cmp(&b.1))?;
        let entry = if group.len() == 1 { group[0].clone() } else { Entry::join(group) };
        Some(Heavy { text: text(&entry), color: column.color(), load: column.load(&entry, scale), column, entry })
    };
    [
        top(Column::Gpu, 1.0, &|e| e.gpu as f64, &|e| format!("{:.0} % of the graphics card", e.gpu)),
        top(Column::Cpu, 0.5, &|e| e.cpu as f64, &|e| format!("{:.1} % of the processor", e.cpu)),
        top(Column::Memory, 1.0, &|e| e.memory as f64, &|e| format!("{} of memory", fmt_bytes(e.memory))),
        top(Column::Disk, 100e3, &|e| e.disk, &|e| format!("{} on the drive", fmt_rate(e.disk))),
        if network { top(Column::Net, 10e3, &|e| e.net, &|e| format!("{} on the network", fmt_net_rate(e.net))) } else { None },
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn processes_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut view = std::mem::take(&mut state.processes);
    view.follow(ui, cx);
    card(ui, |ui| hero(ui, cx, &mut view));
    ui.add_space(10.0);

    let width = ui.available_width();
    let height = if cx.fit { ui.available_height() } else { crate::tabs::left_in_view(ui).max(420.0) };
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let beside = width >= SIDE_BY_SIDE;
    if beside && view.choice.is_none() {
        // something to read right away: the program that works hardest
        if let Some(entry) = view.heaviest.first().map(|h| h.entry.clone()) {
            view.choose(&entry);
            view.follow(ui, cx);
        }
    }
    let side = (width * 0.3).clamp(320.0, 440.0);
    let left = if beside { Rect::from_min_max(area.min, pos2(area.right() - side - 10.0, area.bottom())) } else { area };
    let note = if view.held {
        "order held while you point at it".to_owned()
    } else {
        match COLUMNS.iter().find(|c| c.0 == view.sort) {
            Some(column) => format!("sorted by {}", column.1),
            None => "sorted by name".to_owned(),
        }
    };
    let act = panel(ui, left, "PROCESSES", Some(&note), |ui| list(ui, cx, &mut view, beside));
    if beside {
        let right = Rect::from_min_max(pos2(area.right() - side, area.top()), area.max);
        // from the open sheet the details come up above it, and only there
        if !view.sheet {
            view.popup.close();
        }
        let elsewhere = view.popup.is_open();
        panel(ui, right, "DETAILS", None, |ui| {
            if !elsewhere {
                details(ui, cx, state, &mut view);
            }
        });
    }
    let mut popup = std::mem::take(&mut view.popup);
    let stays = view.panel.asks() || state.limits.is_open(ui.ctx());
    popup.show(ui.ctx(), "process_details", vec2(420.0, 640.0), stays, |ui| details(ui, cx, state, &mut view));
    view.popup = popup;
    if let (Some(act), Some(subject)) = (act, &view.subject) {
        view.panel.act(act, ui.ctx(), cx, state, subject);
    }
    view.panel.question(ui.ctx(), cx, state, view.subject.as_ref());
    view.panel.commands(ui.ctx(), cx, state, view.subject.as_ref());
    view.notes.read_wanted(ui.ctx());
    state.processes = view;
}

fn details(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    match (&view.subject, &view.choice) {
        (Some(subject), _) => {
            let note = (subject.members.len() == 1).then(|| view.notes.of(subject.entry.pid, &subject.entry.name)).flatten();
            view.panel.show(ui, cx, state, subject, note.as_deref());
        }
        (None, Some(choice)) => nothing_to_show(ui, Icon::Close, &format!("{} has ended", choice.name), "Choose another line to see more about it."),
        (None, None) => nothing_to_show(ui, Icon::List, "Nothing chosen", "Click a line to see what it is, what it uses and what you can do about it."),
    }
}

/// Says in the middle of an empty card why it is empty.
pub(crate) fn nothing_to_show(ui: &mut Ui, icon: Icon, title: &str, text: &str) {
    // a page that scrolls has no middle
    let room = ui.available_height();
    ui.add_space(if room > 1.0e4 { 10.0 } else { (room * 0.3).clamp(10.0, 160.0) });
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 20.0, faint(8));
        icons::draw(ui.painter(), rect.shrink(12.0), icon, MUTED());
        ui.add_space(4.0);
        ui.label(RichText::new(title).size(13.0).strong().color(TEXT()));
        ui.add(egui::Label::new(RichText::new(text).size(11.0).color(MUTED())).wrap());
    });
}

fn hero(ui: &mut Ui, cx: &TabCtx, view: &mut View) {
    let snap = cx.snap;
    let total = tabs::cpu_load(snap).unwrap_or(0.0);
    let count = |c: Condition| view.singles.iter().filter(|e| e.condition == c).count();
    let (stuck, paused) = (count(Condition::Stuck), count(Condition::Paused));
    let active = view.singles.iter().filter(|e| e.cpu >= 0.5).count();
    let (color, verdict) = if view.singles.is_empty() {
        (accent(), "reading the processes".to_owned())
    } else if stuck > 0 {
        (RED, format!("{stuck} not responding"))
    } else if paused > 0 {
        (AMBER, format!("{paused} paused"))
    } else {
        (GREEN, format!("{active} at work"))
    };
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let shown = tabs::anim(ui, Id::new("processes_cpu"), total / 100.0);
            progress_ring(ui, 84.0, shown, brand::processor(), &format!("{total:.0} %"), "processor");
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 172.0;
            let width = ui.available_width();
            let tiles = (((width - 330.0) / (TILE + 8.0)).floor().max(0.0) as usize).min(view.heaviest.len());
            let text_w = width - tiles as f32 * (TILE + 8.0);
            let mut chosen = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Processes").size(18.0).strong().color(TEXT()));
                        status_pill(ui, &verdict, color, false);
                    });
                    let sentence = format!(
                        "{} processes of {} programs, with {} threads. Click one to see what it is, right-click for what you can do with it.",
                        group_thousands(view.singles.len() as u64),
                        view.programs,
                        group_thousands(snap.mem.threads as u64),
                    );
                    ui.add(egui::Label::new(RichText::new(sentence).size(11.5).color(MUTED())).wrap());
                });
                for heavy in view.heaviest.iter().take(tiles) {
                    if heavy_tile(ui, TILE, heavy).clicked() {
                        chosen = Some(heavy.clone());
                    }
                }
            });
            if let Some(heavy) = chosen {
                view.search.clear();
                view.quick = Quick::All;
                view.sort = heavy.column;
                view.reversed = false;
                view.jump = true;
                let entry = if view.together { heavy.entry } else { view.singles.iter().find(|e| e.pid == heavy.entry.pid).cloned().unwrap_or(heavy.entry) };
                view.choose(&entry);
            }
            controls(ui, view);
        });
    });
}

/// Picture, name and what it takes; a click shows it in the list.
fn heavy_tile(ui: &mut Ui, width: f32, heavy: &Heavy) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 48.0), Sense::click());
    let painter = ui.painter();
    let near = response.hovered() || response.has_focus();
    let tinted = if near { 0.18 } else { 0.08 };
    painter.rect_filled(rect, 6.0, heavy.color.gamma_multiply(tinted));
    let ground = lerp_color(CARD().to_opaque(), heavy.color, tinted);
    let mut show = Show::default();
    if let Some(art) = heavy.column.art() {
        let load = heavy.load;
        show = tile_art::follow_line(ui, response.id, near, load);
        art.draw(painter, &Tile { rect, color: heavy.color, ground, load, second: 0.0, words: tile_art::Words::Over }, show);
    }
    painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 2.0, heavy.color);
    let left = rect.left() + 42.0;
    let room = rect.right() - 8.0 - left;
    let (name, font) = fit_text(painter, &heavy.entry.name, 12.5, 10.0, room, TEXT());
    tile_art::words(painter, pos2(left, rect.top() + 17.0), Align2::LEFT_CENTER, name, font, TEXT(), ground, show);
    let ink = lerp_color(MUTED(), TEXT(), 0.85 * show.shown);
    let (text, font) = fit_text(painter, &heavy.text, 10.0, 8.5, room, ink);
    tile_art::words(painter, pos2(left, rect.top() + 33.0), Align2::LEFT_CENTER, text, font, ink, ground, show);
    let picture = Rect::from_center_size(pos2(rect.left() + 23.0, rect.center().y), vec2(20.0, 20.0));
    appicon::draw_process(ui, picture, heavy.entry.pid, &heavy.entry.name, Color32::WHITE);
    named(response, &heavy.entry.name).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn controls(ui: &mut Ui, view: &mut View) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (quick, n) in Quick::ALL.into_iter().zip(view.counts) {
            if n == 0 && quick != Quick::All && quick != view.quick {
                continue;
            }
            let (name, tip) = quick.words();
            if pill_button(ui, None, &format!("{name} {n}"), view.quick == quick, accent()).on_hover_text(tip).clicked() {
                view.quick = quick;
                view.dirty = true;
            }
        }
        let tip = "All processes of a program in one line. Click the arrow of a line to unfold it.";
        if pill_button(ui, Some(Icon::Grid), "One line per program", view.together, accent()).on_hover_text(tip).clicked() {
            view.together = !view.together;
            view.dirty = true;
            view.jump = view.choice.is_some();
            if !view.together {
                if let Some(choice) = &mut view.choice {
                    choice.whole = false;
                }
            }
        }
        if search_field(ui, &mut view.search, "name, window or id", 190.0).changed() {
            view.dirty = true;
        }
    });
}

/// How a line is drawn.
struct Look {
    chosen: bool,
    near: bool,
    odd: bool,
    open: bool,
    /// The pictures in the cells of `PARTS`.
    parts: [Show; PARTS.len()],
}

/// The table; returns what was chosen in the menu of a line.
fn list(ui: &mut Ui, cx: &TabCtx, view: &mut View, beside: bool) -> Option<Act> {
    let snap = cx.snap;
    view.sheet = zoom::in_sheet();
    let beside = beside && !view.sheet;
    if view.singles.is_empty() {
        nothing_to_show(ui, Icon::Refresh, "Reading the processes", "The first table is here in a moment.");
        return None;
    }
    paused_row(ui, cx, view);
    ui.spacing_mut().item_spacing.y = 0.0;
    // in the sheet the lines lie in columns, each below its own heading
    let mut spread = view.sheet.then(|| zoom::spread(ui, "process_rows", ROW, view.lines.len(), 460.0, HEAD, f32::INFINITY));
    let width = spread.as_ref().map(|s| s.width).unwrap_or(ui.available_width() - BAR);
    let columns = fitting(width, snap.net_apps_available);
    let name_w = width - columns.iter().map(|c| c.2).sum::<f32>();
    if view.lines.is_empty() {
        let clicked = header(ui, cx, view, &columns, name_w, width);
        view.sort_by(clicked);
        nothing_to_show(ui, Icon::Search, "Nothing found", "No process fits the search and the filter above.");
        return None;
    }
    let scale = Scale::of(snap);
    let jump = std::mem::take(&mut view.jump).then(|| view.lines.iter().position(|e| view.is_chosen(e))).flatten();
    let mut rows: Vec<(usize, egui::Response)> = Vec::new();
    let mut toggled = None;
    let mut draw = |ui: &mut Ui, range: Range<usize>| {
        let mut pictures: Vec<(Rect, u32, &str, Color32)> = Vec::with_capacity(range.len());
        let origin = ui.cursor().min;
        for (line, i) in range.enumerate() {
            let Some(entry) = view.lines.get(i) else { break };
            let rect = Rect::from_min_size(pos2(origin.x, origin.y + line as f32 * ROW), vec2(width, ROW));
            ui.allocate_rect(rect, Sense::hover());
            let response = ui.interact(rect, Id::new(("process", entry.id(), entry.inside)), Sense::click());
            let near = response.hovered();
            let parts = PARTS.map(|column| tile_art::follow_line(ui, response.id.with(column), near, column.load(entry, &scale)));
            let look = Look { chosen: view.is_chosen(entry), near, odd: i % 2 == 1, open: view.unfolded.contains(&entry.key), parts };
            let note = if entry.count > 1 { None } else { view.notes.of(entry.pid, &entry.name) };
            let picture = row(ui.painter(), rect, entry, &columns, name_w, look, note, &scale);
            let ink = if matches!(entry.condition, Condition::Asleep | Condition::Paused) { Color32::from_white_alpha(120) } else { Color32::WHITE };
            pictures.push((picture, entry.pid, &entry.name, ink));
            let folds = entry.count > 1 && !entry.inside;
            let on_arrow = folds && response.interact_pointer_pos().is_some_and(|p| p.x < rect.left() + ARROW + 2.0);
            if folds && ((on_arrow && response.clicked()) || (view.sheet && response.double_clicked())) {
                toggled = Some(entry.key.clone());
            }
            if !on_arrow {
                zoom::pass(&response);
            }
            rows.push((i, named(response, &entry.name)));
        }
        // one texture for all of them, painted in one go
        for (rect, pid, name, ink) in pictures {
            appicon::draw_process(ui, rect, pid, name, ink);
        }
    };
    let mut clicked = None;
    let place = match spread.take() {
        Some(mut spread) => {
            if let Some(at) = jump {
                spread.turn_to(at);
            }
            let mut head = |ui: &mut Ui| clicked = header(ui, cx, view, &columns, name_w, width).or(clicked);
            spread.show(ui, &mut head, &mut draw)
        }
        None => {
            clicked = header(ui, cx, view, &columns, name_w, width);
            let height = ui.available_height() - 4.0;
            let mut scroll = egui::ScrollArea::vertical().id_salt("process_rows").auto_shrink([false, false]).max_height(height);
            if let Some(at) = jump {
                // the chosen line comes to the middle
                scroll = scroll.vertical_scroll_offset(((at as f32 + 0.5) * ROW - height / 2.0).max(0.0));
            }
            let out = scroll.show_rows(ui, ROW, view.lines.len(), &mut draw);
            zoom::more_below(ui, &out);
            out.inner_rect
        }
    };
    view.sort_by(clicked);

    let resting = ui.input(|i| i.pointer.time_since_last_movement()) > HOLD_S;
    let held = (ui.rect_contains_pointer(place) && !resting) || ui.ctx().is_context_menu_open();
    if view.held && !held {
        view.dirty = true;
    }
    view.held = held;

    if let Some(key) = toggled {
        if !view.unfolded.remove(&key) {
            view.unfolded.insert(key);
        }
        view.dirty = true;
    } else if let Some((i, response)) = rows.iter().find(|(_, r)| r.clicked() || r.secondary_clicked()) {
        let entry = view.lines[*i].clone();
        view.choose(&entry);
        if !beside && response.clicked() {
            view.popup.open(ui.ctx());
        }
        // the menu below is about this line, not about the one before
        view.subject = view.describe(cx);
    }
    keys(ui, view, beside);

    let mut act = None;
    for (_, response) in &rows {
        response.context_menu(|ui| {
            if let Some(subject) = &view.subject {
                act = view.panel.menu(ui, cx, subject);
            }
        });
    }
    if act.is_none() && !view.panel.asks() && view.choice.is_some() && free_keys(ui) {
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete)) {
            act = Some(Act::Ask);
        } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F9)) {
            act = Some(Act::Commands);
        }
    }
    act
}

/// No text field or button wants the keys.
pub(crate) fn free_keys(ui: &Ui) -> bool {
    ui.memory(|m| m.focused().is_none()) && !ui.ctx().is_context_menu_open()
}

/// Up and down move the choice, right and left unfold and fold, Enter opens the details.
fn keys(ui: &mut Ui, view: &mut View, beside: bool) {
    if view.popup.is_open() || view.panel.asks() || !free_keys(ui) {
        return;
    }
    let pressed = |key: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let step = if pressed(Key::ArrowDown) {
        1
    } else if pressed(Key::ArrowUp) {
        -1
    } else if pressed(Key::PageDown) {
        15
    } else if pressed(Key::PageUp) {
        -15
    } else {
        0
    };
    let at = view.lines.iter().position(|e| view.is_chosen(e));
    // a filter can leave nothing to choose
    if step != 0 && !view.lines.is_empty() {
        let next = at.map(|at| at as i64 + step).unwrap_or(0).clamp(0, view.lines.len() as i64 - 1);
        let entry = view.lines[next as usize].clone();
        view.choose(&entry);
        view.jump = true;
    }
    let Some(entry) = at.map(|at| view.lines[at].clone()) else { return };
    if entry.count > 1 && pressed(Key::ArrowRight) {
        view.dirty |= view.unfolded.insert(entry.key.clone());
    }
    if pressed(Key::ArrowLeft) && view.unfolded.remove(&entry.key) {
        if entry.inside {
            // the choice goes up to the program
            if let Some(line) = view.lines.iter().find(|e| e.count > 1 && e.key == entry.key).cloned() {
                view.choose(&line);
            }
        }
        view.dirty = true;
    }
    if !beside && pressed(Key::Enter) {
        view.popup.open(ui.ctx());
    }
}

/// Reminder of what Pulse or a debugger froze, with the way back.
fn paused_row(ui: &mut Ui, cx: &TabCtx, view: &mut View) {
    let paused: Vec<&Entry> = view.singles.iter().filter(|e| e.condition == Condition::Paused).collect();
    let (text, button) = match paused.as_slice() {
        [] => return,
        [one] => (format!("{} is paused: it does nothing, but keeps its memory.", one.name), "Resume"),
        more => (format!("{} processes are paused: they do nothing, but keep their memory.", more.len()), "Resume all"),
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    ui.painter().rect_filled(rect, 7.0, AMBER.gamma_multiply(0.12));
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(5.0, 3.0))).layout(Layout::right_to_left(Align::Center)));
    let clicked = ghost_button(&mut child, Some(Icon::Play), button, AMBER).clicked();
    let room = child.min_rect().left() - rect.left() - 40.0;
    let painter = ui.painter();
    icons::draw(painter, Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(13.0, 13.0)), Icon::Pause, AMBER);
    let (text, font) = fit_text(painter, &text, 11.5, 9.5, room, TEXT());
    painter.text(pos2(rect.left() + 30.0, rect.center().y), Align2::LEFT_CENTER, text, font, TEXT());
    if clicked {
        let pids: Vec<(u32, String)> = paused.iter().map(|e| (e.pid, e.name.clone())).collect();
        view.panel.resume_all(&pids, cx.snap.t_unix);
    }
}

/// The heading of the table with the sums; returns the column that was clicked.
fn header(ui: &mut Ui, cx: &TabCtx, view: &View, columns: &[&(Column, &str, f32, u8, &str)], name_w: f32, width: f32) -> Option<Column> {
    let snap = cx.snap;
    let mut clicked = None;
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEAD), Sense::hover());
    let mut x = rect.left();
    let name: (Column, &str, f32, u8, &str) = (Column::Name, "Name", name_w, 0, "");
    for (column, title, cell_w, _, tip) in std::iter::once(&name).chain(columns.iter().copied()) {
        let cell_w = if *column == Column::Name { name_w } else { *cell_w };
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cell_w, HEAD));
        x += cell_w;
        // the load of the whole part in percent, for its picture
        let all = |of: fn(&Entry) -> f64| view.singles.iter().map(of).sum::<f64>();
        let load = match column {
            Column::Cpu => tabs::cpu_load(snap),
            Column::Gpu => snap.gpus.iter().filter_map(tabs::gpu_load).reduce(f32::max),
            Column::Memory => Some(snap.mem.used as f32 / snap.mem.total.max(1) as f32 * 100.0),
            Column::Vram => snap.gpus.iter().map(tabs::gpu_vram).filter(|(_, total)| *total > 0).map(|(used, total)| used.unwrap_or(0) as f32 / total as f32 * 100.0).reduce(f32::max),
            Column::Disk => Some(of_speed(all(|e| e.disk)) * 100.0),
            Column::Net => Some(of_speed(all(|e| e.net)) * 100.0),
            _ => None,
        };
        let total = match column {
            Column::Name => format!("{} shown", group_thousands(view.lines.iter().filter(|e| !e.inside).count() as u64)),
            Column::Cpu | Column::Gpu => load.map(|v| format!("{v:.0} %")).unwrap_or_default(),
            Column::Memory => fmt_bytes(snap.mem.used),
            // what the lines below add up to: on the card and in shared memory
            Column::Vram => fmt_bytes(snap.gpus.iter().map(|g| g.dedicated_used.unwrap_or(0) + g.shared_used.unwrap_or(0)).sum()),
            Column::Disk => fmt_rate(all(|e| e.disk)),
            Column::Net => fmt_net_rate(all(|e| e.net)),
            Column::Threads => group_thousands(snap.mem.threads as u64),
            Column::Handles => group_thousands(tabs::all_handles(snap)),
            Column::Pid | Column::Engine | Column::Growth | Column::Age => String::new(),
        };
        let response = named(ui.interact(cell, ui.id().with(("process_column", *title)), Sense::click()), title);
        let sorted = view.sort == *column;
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(cell.shrink2(vec2(1.0, 2.0)), 5.0, HOVER());
        }
        let mut show = Show::default();
        let ground = CARD().to_opaque();
        if let Some(art) = column.art() {
            let load = load.unwrap_or(0.0) / 100.0;
            show = tile_art::follow_line(ui, response.id, response.hovered(), load);
            art.draw_small(painter, &Tile { rect: cell.shrink2(vec2(2.0, 3.0)), color: column.color(), ground, load, second: 0.0, words: tile_art::Words::Left }, show);
        }
        let color = if sorted { accent() } else { lerp_color(MUTED(), TEXT(), show.shown) };
        let (at, align) = match column {
            Column::Name => (cell.left() + ARROW, Align2::LEFT_CENTER),
            _ => (cell.right() - 8.0, Align2::RIGHT_CENTER),
        };
        let (total, font) = fit_mono(painter, &total, 11.5, 8.5, cell_w - 12.0, TEXT());
        tile_art::words(painter, pos2(at, cell.top() + 11.0), align, total, font, if *column == Column::Name { MUTED() } else { TEXT() }, ground, show);
        let word = tile_art::words(painter, pos2(at, cell.top() + 25.5), align, (*title).to_owned(), FontId::proportional(10.0), color, ground, show);
        if sorted {
            let c = pos2(if *column == Column::Name { word.right() + 8.0 } else { word.left() - 8.0 }, word.center().y);
            let up = if view.reversed { -1.0 } else { 1.0 };
            let points = vec![c + vec2(-3.5, -2.0 * up), c + vec2(3.5, -2.0 * up), c + vec2(0.0, 2.5 * up)];
            painter.add(egui::Shape::convex_polygon(points, color, egui::Stroke::NONE));
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let tip = match column {
            Column::Name => String::new(),
            Column::Cpu => format!("{tip} One busy thread is {:.1} % on this PC.", 100.0 / cx.info.logical_cpus.max(1) as f32),
            _ => (*tip).to_owned(),
        };
        let response = if tip.is_empty() { response } else { response.on_hover_text(tip) };
        if response.clicked() {
            clicked = Some(*column);
        }
    }
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, stroke(1.0, CARD_BORDER()));
    clicked
}

/// Paints a line and returns the place of its picture.
#[allow(clippy::too_many_arguments)]
fn row(painter: &Painter, rect: Rect, e: &Entry, columns: &[&(Column, &str, f32, u8, &str)], name_w: f32, look: Look, note: Option<String>, scale: &Scale) -> Rect {
    let y = rect.center().y;
    let back = rect.shrink2(vec2(0.0, 0.5));
    if look.chosen {
        painter.rect_filled(back, 6.0, accent().gamma_multiply(0.16));
    } else if look.near {
        painter.rect_filled(back, 6.0, HOVER());
    } else if look.odd {
        painter.rect_filled(back, 6.0, faint(3));
    }
    let quiet = matches!(e.condition, Condition::Asleep | Condition::Paused);
    let ink = if quiet { MUTED() } else { TEXT() };

    if e.count > 1 {
        let c = pos2(rect.left() + ARROW * 0.5, y);
        let points = if look.open {
            vec![c + vec2(-3.5, -2.0), c + vec2(3.5, -2.0), c + vec2(0.0, 2.5)]
        } else {
            vec![c + vec2(-2.0, -3.5), c + vec2(2.5, 0.0), c + vec2(-2.0, 3.5)]
        };
        painter.add(egui::Shape::convex_polygon(points, MUTED(), egui::Stroke::NONE));
    }
    let mut left = rect.left() + ARROW + if e.inside { 14.0 } else { 0.0 };
    let picture = Rect::from_center_size(pos2(left + 8.0, y), vec2(16.0, 16.0));
    left += 23.0;
    let mut right = rect.left() + name_w - 8.0;

    let mark = match e.condition {
        Condition::Stuck => Some(("not responding", RED)),
        Condition::Paused => Some(("paused", AMBER)),
        Condition::Asleep => Some(("asleep", DIM())),
        Condition::Runs => None,
    };
    if let Some((text, color)) = mark.filter(|_| right - left > 130.0) {
        let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(9.5), color);
        let pill = Rect::from_min_size(pos2(right - galley.size().x - 10.0, y - 7.5), vec2(galley.size().x + 10.0, 15.0));
        painter.rect_filled(pill, 7.5, color.gamma_multiply(0.15));
        painter.galley(pos2(pill.left() + 5.0, y - galley.size().y / 2.0), galley, color);
        right = pill.left() - 6.0;
    }
    // a process below its program is told apart by what it does, not by the name they share
    let (name, rest) = match (e.inside, note) {
        (true, Some(note)) => (note, e.title.clone()),
        (_, note) => (e.name.clone(), if e.title.is_empty() { note.unwrap_or_default() } else { e.title.clone() }),
    };
    let badge = (e.count > 1).then(|| painter.layout_no_wrap(format!("× {}", e.count), FontId::proportional(10.0), MUTED()));
    let badge_w = badge.as_ref().map(|g| g.size().x + 16.0).unwrap_or(0.0);
    let (name, font) = fit_text(painter, &name, 12.0, 10.5, (right - left - badge_w).max(20.0), ink);
    left = painter.text(pos2(left, y), Align2::LEFT_CENTER, name, font, ink).right() + 6.0;
    if let Some(galley) = badge {
        let pill = Rect::from_min_size(pos2(left, y - 7.5), vec2(galley.size().x + 10.0, 15.0));
        painter.rect_filled(pill, 7.5, faint(10));
        painter.galley(pos2(pill.left() + 5.0, y - galley.size().y / 2.0), galley, MUTED());
        left = pill.right() + 6.0;
    }
    if !rest.is_empty() && right - left > 36.0 {
        let (rest, font) = fit_text(painter, &rest, 10.5, 10.0, right - left, DIM());
        painter.text(pos2(left, y), Align2::LEFT_CENTER, rest, font, DIM());
    }

    let mut x = rect.left() + name_w;
    for (column, _, width, _, _) in columns {
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(*width, ROW));
        x += width;
        let (text, share) = column.cell(e, scale);
        let (inner, tinted) = (cell.shrink2(vec2(1.5, 2.0)), tint(share));
        if share > 0.0 {
            painter.rect_filled(inner, 4.0, column.color().gamma_multiply(tinted));
        }
        let ground = lerp_color(CARD().to_opaque(), column.color(), tinted);
        let mut show = Show::default();
        if let (Some(art), Some(part)) = (column.art(), PARTS.iter().position(|part| part == column)) {
            let load = column.load(e, scale);
            show = look.parts[part];
            art.draw_small(painter, &Tile { rect: inner, color: column.color(), ground, load, second: 0.0, words: tile_art::Words::Left }, show);
        }
        let color = if text == "·" {
            DIM()
        } else if quiet || share <= 0.0 {
            MUTED()
        } else {
            TEXT()
        };
        let (text, font) = fit_mono(painter, &text, 11.0, 8.5, width - 12.0, color);
        tile_art::words(painter, pos2(cell.right() - 8.0, y), Align2::RIGHT_CENTER, text, font, color, ground, show);
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pid: u32, name: &str, cpu: f32, gpu: f32, engine: &str, age: f64) -> Entry {
        Entry { pid, name: name.to_owned(), key: name.to_lowercase(), count: 1, cpu, gpu, engine: engine.to_owned(), memory: pid as u64 * 1000, age, ..Entry::default() }
    }

    #[test]
    fn programs_add_up() {
        let mut parts = [entry(1, "Chrome", 1.0, 10.0, "3D", 50.0), entry(2, "chrome", 2.0, 5.0, "3D", 90.0), entry(3, "chrome", 0.5, 12.0, "Video", 10.0)];
        parts[2].title = "News".to_owned();
        parts[1].condition = Condition::Asleep;
        let groups = by_program(parts.iter());
        assert_eq!(groups.len(), 1);
        let line = Entry::join(&groups[0]);
        assert_eq!((line.count, line.pid, line.title.as_str()), (3, 3, "News"));
        assert_eq!((line.cpu, line.gpu, line.engine.as_str()), (3.5, 15.0, "3D"));
        assert_eq!((line.memory, line.age), (6000, 90.0));
        assert_eq!(line.condition, Condition::Runs);
        assert!(line.id() > u32::MAX as u64 && parts[0].id() == 1);
    }

    #[test]
    fn narrow_tables_lose_the_least_important_columns() {
        let names = |width: f32, network: bool| fitting(width, network).iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!(names(2000.0, true).len(), 12);
        assert_eq!(names(2000.0, false).len(), 11);
        assert_eq!(names(100.0, true), [Column::Cpu]);
        assert_eq!(names(470.0, true), [Column::Cpu, Column::Gpu, Column::Vram, Column::Memory]);
        for width in [300.0, 520.0, 700.0, 900.0, 1100.0] {
            let used: f32 = fitting(width, true).iter().map(|c| c.2).sum();
            assert!(used <= width - NAME_MIN, "{width}");
        }
    }

    #[test]
    fn order_and_filters() {
        let (a, b) = (entry(1, "alpha", 5.0, 0.0, "", 10.0), entry(2, "beta", 1.0, 40.0, "Compute", 9000.0));
        assert_eq!(Column::Cpu.compare(&a, &b), Ordering::Less);
        assert_eq!(Column::Gpu.compare(&a, &b), Ordering::Greater);
        assert_eq!(Column::Name.compare(&a, &b), Ordering::Less);
        assert_eq!(Column::Engine.compare(&a, &b), Ordering::Greater);
        assert!(Quick::New.takes(&a) && !Quick::New.takes(&b));
        assert!(Quick::Gpu.takes(&b) && !Quick::Gpu.takes(&a));
    }

    #[test]
    fn ages_stay_short() {
        for (seconds, text) in [(42.9, "42 s"), (60.0, "1 min"), (3599.0, "59 min"), (7980.0, "2 h 13"), (1_051_200.0, "12 d 4 h")] {
            assert_eq!(short_age(seconds), text);
        }
    }
}
