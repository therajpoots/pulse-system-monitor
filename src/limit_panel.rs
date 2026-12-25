//! The limits of one program: how much it may use of the processor, the memory, the internet line
//! and the graphics card. One popup serves every place that offers limits; the card with all the
//! limits in force stands in the Control tab.

use std::collections::HashMap;
use std::time::Duration;

use egui::{pos2, vec2, Align, Align2, Color32, Context, CursorIcon, FontId, Key, Layout, Rect, RichText, Sense, Ui, ViewportId, WidgetInfo};

use crate::icons::{self, Icon};
use crate::limits::{self, Live, Rule, Target};
use crate::shell::{notice, Popup};
use crate::snapshot::{ProcSample, Snapshot};
use crate::sources::limit::Hold;
use crate::sources::{flows, proc};
use crate::table::{numbers, unless_zero, words, Clicks, Column, Sort, Table};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::widgets::*;
use crate::{appicon, zoom};

const MIB: f64 = 1024.0 * 1024.0;
const GIB: f64 = 1024.0 * MIB;
const LEAST_MEMORY: f64 = 32.0 * MIB;
/// From this share of its limit on a program counts as held back.
const NEAR: f64 = 0.95;
/// Left edge of everything below the badge of a line.
const INDENT: f32 = 31.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum What {
    Processor,
    Memory,
    Download,
    Upload,
    Graphics,
}

impl What {
    #[cfg(windows)]
    const ALL: [What; 5] = [What::Processor, What::Memory, What::Download, What::Upload, What::Graphics];
    /// The speed on the internet and the graphics card belong to root on Linux.
    #[cfg(not(windows))]
    const ALL: [What; 2] = [What::Processor, What::Memory];

    fn name(self) -> &'static str {
        match self {
            What::Processor => "Processor",
            What::Memory => "Memory",
            What::Download => "Download",
            What::Upload => "Upload",
            What::Graphics => "Graphics card",
        }
    }

    fn short(self) -> &'static str {
        match self {
            What::Processor => "processor",
            What::Memory => "memory",
            What::Download => "down",
            What::Upload => "up",
            What::Graphics => "graphics",
        }
    }

    fn icon(self) -> Icon {
        match self {
            What::Processor => Icon::Chip,
            What::Memory => Icon::Ram,
            What::Download => Icon::Globe,
            What::Upload => Icon::Net,
            What::Graphics => Icon::Fps,
        }
    }

    fn color(self) -> Color32 {
        match self {
            What::Processor => BLUE,
            What::Memory => PURPLE,
            What::Download => GREEN,
            What::Upload => CYAN,
            What::Graphics => NV_GREEN,
        }
    }

    fn hint(self, threads: usize) -> String {
        match self {
            What::Processor => format!("Share of the whole processor. One of its {threads} threads fully busy is {:.1} %.", 100.0 / threads.max(1) as f64),
            What::Memory => "How much of the program may lie in the RAM.".to_owned(),
            What::Download => "How fast it may receive, from the internet and from your own network.".to_owned(),
            What::Upload => "How fast it may send, to the internet and into your own network.".to_owned(),
            What::Graphics => {
                "Share of the time in which it may compute on the graphics card. Its video memory cannot be limited from outside the program.".to_owned()
            }
        }
    }

    fn of(self, rule: &Rule) -> Option<f64> {
        match self {
            What::Processor => rule.cpu.map(f64::from),
            What::Memory => rule.memory.map(|v| v as f64),
            What::Download => rule.down.map(|v| v as f64),
            What::Upload => rule.up.map(|v| v as f64),
            What::Graphics => rule.gpu.map(f64::from),
        }
    }

    fn put(self, rule: &mut Rule, value: Option<f64>) {
        match self {
            What::Processor => rule.cpu = value.map(|v| v as f32),
            What::Memory => rule.memory = value.map(|v| v as u64),
            What::Download => rule.down = value.map(|v| v as u64),
            What::Upload => rule.up = value.map(|v| v as u64),
            What::Graphics => rule.gpu = value.map(|v| v as f32),
        }
    }

    /// Least and most that can be chosen.
    fn ends(self, ram: f64) -> (f64, f64) {
        match self {
            What::Processor => (1.0, 100.0),
            What::Memory => (LEAST_MEMORY, ram.max(GIB)),
            What::Download | What::Upload if bits_per_second() => (12.5e3, 125e6),
            What::Download | What::Upload => (10.0 * 1024.0, 100.0 * MIB),
            What::Graphics => (5.0, 95.0),
        }
    }

    /// Where a value stands on the track, 0 to 1. Memory and speeds grow by factors.
    fn place(self, value: f64, ram: f64) -> f32 {
        let (least, most) = self.ends(ram);
        let share = match self {
            What::Processor | What::Graphics => (value - least) / (most - least),
            _ => (value.max(1.0) / least).ln() / (most / least).ln(),
        };
        share.clamp(0.0, 1.0) as f32
    }

    fn at(self, place: f32, ram: f64) -> f64 {
        let (least, most) = self.ends(ram);
        let share = f64::from(place.clamp(0.0, 1.0));
        let value = match self {
            What::Processor | What::Graphics => least + (most - least) * share,
            _ => least * (most / least).powf(share),
        };
        self.tidy(value, ram)
    }

    /// Distance of the round values around this one.
    fn step(self, value: f64) -> f64 {
        match self {
            What::Processor | What::Graphics => 1.0,
            What::Memory if value < GIB => 32.0 * MIB,
            What::Memory if value < 4.0 * GIB => 128.0 * MIB,
            What::Memory => 512.0 * MIB,
            What::Download | What::Upload => {
                let (unit, _) = speed_unit(value);
                let shown = value / unit;
                unit * if shown >= 100.0 {
                    10.0
                } else if shown >= 10.0 {
                    1.0
                } else {
                    0.1
                }
            }
        }
    }

    /// The round value next to this one that can be chosen.
    fn tidy(self, value: f64, ram: f64) -> f64 {
        let (least, most) = self.ends(ram);
        let step = self.step(value);
        ((value / step).round() * step).clamp(least, most)
    }

    /// One step along the track, at least as far as the next round value.
    fn nudge(self, value: f64, steps: i32, ram: f64) -> f64 {
        let from = self.place(value, ram);
        let mut tries = (1..=20).map(|n| self.at(from + (n * steps.signum()) as f32 * 0.01, ram));
        tries.find(|v| *v != value).unwrap_or(value)
    }

    /// What it is set to when it is switched on: nothing that hurts at once.
    fn gentle(self, now: Option<f64>, ram: f64) -> f64 {
        match self {
            What::Processor | What::Graphics => 50.0,
            What::Memory => {
                let wanted = (now.unwrap_or(0.0) * 1.05).max(256.0 * MIB);
                let step = self.step(wanted);
                ((wanted / step).ceil() * step).min(self.ends(ram).1)
            }
            What::Download | What::Upload if bits_per_second() => 1e6,
            What::Download | What::Upload => MIB,
        }
    }

    /// A limit in words: "25 %", "1.5 GiB", "800 KB/s".
    fn words(self, value: f64) -> String {
        match self {
            What::Processor | What::Graphics => format!("{} %", trimmed(value, if value < 10.0 { 1 } else { 0 })),
            What::Memory if value >= GIB => format!("{} GiB", trimmed(value / GIB, 2)),
            What::Memory => format!("{:.0} MiB", value / MIB),
            What::Download | What::Upload => {
                let (unit, name) = speed_unit(value);
                let shown = value / unit;
                format!("{} {name}", trimmed(shown, if shown < 10.0 { 2 } else { 0 }))
            }
        }
    }

    /// Reads "1.5 MB/s", "800k", "2 g" or a bare number, which takes the unit that is shown.
    fn read(self, text: &str, shown: f64) -> Option<f64> {
        let text = text.trim().to_ascii_lowercase().replace(',', ".");
        let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
        let number: f64 = text[..end].parse().ok()?;
        let unit = text[end..].trim_start().chars().next();
        let factor = match self {
            What::Processor | What::Graphics => 1.0,
            What::Memory => match unit {
                Some('g') => GIB,
                Some('m') => MIB,
                Some('k') => 1024.0,
                _ if shown >= GIB => GIB,
                _ => MIB,
            },
            What::Download | What::Upload => {
                let [small, large] = speed_units();
                match unit {
                    Some('g') => large.0 * large.0 / small.0,
                    Some('m') => large.0,
                    Some('k') => small.0,
                    _ => speed_unit(shown).0,
                }
            }
        };
        Some(number * factor).filter(|v| v.is_finite() && *v > 0.0)
    }

    /// What is used now, in the words the rest of Pulse uses.
    fn use_words(self, value: f64) -> String {
        match self {
            What::Processor | What::Graphics if value < 0.05 => "0 %".to_owned(),
            What::Processor | What::Graphics => format!("{value:.1} %"),
            What::Memory => fmt_bytes(value as u64),
            What::Download | What::Upload => fmt_net_rate(value),
        }
    }
}

/// Bytes and name of the two units of a speed.
fn speed_units() -> [(f64, &'static str); 2] {
    if bits_per_second() {
        [(125.0, "kb/s"), (125e3, "Mb/s")]
    } else {
        [(1024.0, "KB/s"), (MIB, "MB/s")]
    }
}

/// The unit in which a speed is shown.
fn speed_unit(value: f64) -> (f64, &'static str) {
    let [small, large] = speed_units();
    if value >= large.0 * 0.999 {
        large
    } else {
        small
    }
}

/// The number without zeros at its end.
fn trimmed(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// "processor 25 %", "down 1 MB/s": the limits as small tags.
pub fn in_words(rule: &Rule) -> Vec<(String, Color32)> {
    What::ALL.into_iter().filter_map(|what| what.of(rule).map(|v| (format!("{} {}", what.short(), what.words(v)), what.color()))).collect()
}

// ---- what a program uses ---------------------------------------------------------------------

/// What a program uses at the moment, from the table of processes.
#[derive(Clone, Copy, Default)]
struct Use {
    cpu: f64,
    in_ram: u64,
    /// What it asked for, in the RAM or in the page file.
    asked: u64,
    /// Down and up; `None` when Windows does not tell.
    net: Option<(f64, f64)>,
    gpu: f64,
}

fn members<'a>(ctx: &Context, snap: &'a Snapshot, target: &Target) -> Vec<&'a ProcSample> {
    match target {
        Target::Process(pid, _) => snap.processes.iter().filter(|p| p.pid == *pid).collect(),
        Target::Program(name) if target.by_name() => {
            snap.processes.iter().filter(|p| p.name.eq_ignore_ascii_case(name) && limits::off_limits(p.pid, &p.name).is_none()).collect()
        }
        Target::Program(path) => {
            let name = limits::stem(path);
            let same = |p: &&ProcSample| {
                p.name.eq_ignore_ascii_case(name) && appicon::path_of(ctx, p.pid, &p.name).is_some_and(|other| other.eq_ignore_ascii_case(path))
            };
            snap.processes.iter().filter(same).collect()
        }
    }
}

fn uses(snap: &Snapshot, members: &[&ProcSample]) -> Use {
    let told = snap.net_apps_available && (snap.net_ends_available || members.iter().any(|p| !flows::refused(p.pid)));
    let net = told.then(|| {
        let own = snap.net_apps.iter().filter(|a| members.iter().any(|p| p.pid == a.pid));
        own.fold((0.0, 0.0), |(down, up), a| (down + a.down_bps, up + a.up_bps))
    });
    Use {
        cpu: members.iter().map(|p| f64::from(p.cpu_pct)).sum(),
        in_ram: members.iter().map(|p| p.ws_private).sum(),
        asked: members.iter().map(|p| p.private_bytes).sum(),
        net,
        gpu: members.iter().map(|p| f64::from(p.gpu_pct)).sum::<f64>().min(100.0),
    }
}

/// What is used of one thing. A rule in force measures better than the table does.
fn now(what: What, rule: &Rule, live: Option<&Live>, used: &Use) -> Option<f64> {
    let live = live.filter(|l| !l.pids.is_empty());
    let measured = match (what, live) {
        (_, None) => None,
        (What::Processor, Some(l)) => Some(l.cpu),
        (What::Memory, Some(l)) => Some(l.memory as f64).filter(|m| *m > 0.0),
        (What::Download, Some(l)) => l.down,
        (What::Upload, Some(l)) => l.up,
        (What::Graphics, Some(l)) => l.gpu,
    };
    measured.or(match what {
        What::Processor => Some(used.cpu),
        What::Memory => Some(if rule.strict { used.asked } else { used.in_ram } as f64),
        What::Download => used.net.map(|(down, _)| down),
        What::Upload => used.net.map(|(_, up)| up),
        What::Graphics => Some(used.gpu),
    })
}

// ---- the popup -------------------------------------------------------------------------------

/// Which processes a new limit is for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Aim {
    One,
    /// Every process of the same program file.
    File,
    /// Every program of that name, as the lists show them in one line.
    Name,
}

/// The program the popup is about.
#[derive(Clone, Default)]
struct Subject {
    /// 0 when it was opened for a program and not for one process.
    pid: u32,
    started: f64,
    name: String,
    /// Empty when Windows does not tell.
    path: String,
}

struct Pick {
    pid: u32,
    name: String,
    /// Where the first one of them lies.
    path: String,
    files: Vec<String>,
    count: usize,
    cpu: f64,
    memory: u64,
    down: f64,
    up: f64,
    gpu: f64,
    limited: bool,
}

pub struct Panel {
    popup: Popup,
    /// The window it was opened in.
    place: ViewportId,
    subject: Option<Subject>,
    /// As it is being set; `None` while the program is still to be chosen.
    rule: Option<Rule>,
    from_list: bool,
    height: f32,
    opened: f64,
    search: String,
    sort: Sort,
    picks: Vec<Pick>,
    /// Processes that are not in the list.
    closed: usize,
    picked_at: f64,
    left_over: Vec<String>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            popup: Popup::default(),
            place: ViewportId::ROOT,
            subject: None,
            rule: None,
            from_list: false,
            height: 0.0,
            opened: 0.0,
            search: String::new(),
            sort: Sort::by(1),
            picks: Vec::new(),
            closed: 0,
            picked_at: f64::NEG_INFINITY,
            left_over: Vec::new(),
        }
    }
}

impl Panel {
    /// Whether it lies over the page in this window.
    pub fn is_open(&self, ctx: &Context) -> bool {
        self.popup.is_open() && self.place == ctx.viewport_id()
    }

    /// The window is going away.
    pub fn leave(&mut self, place: ViewportId) {
        if self.place == place {
            self.popup.close();
        }
    }

    fn show_up(&mut self, ctx: &Context) {
        self.popup.close();
        self.popup.open(ctx);
        self.place = ctx.viewport_id();
        self.height = 0.0;
        self.opened = ctx.input(|i| i.time);
        ctx.request_repaint();
    }

    pub fn open(&mut self, ctx: &Context, pid: u32, name: &str, path: &str, aim: Aim) {
        // the start in the table of processes can be some seconds off
        let started = proc::started_unix(pid).unwrap_or(0.0);
        self.from_list = false;
        self.take(Subject { pid, started, name: name.to_owned(), path: path.to_owned() }, aim);
        self.show_up(ctx);
    }

    fn take(&mut self, mut subject: Subject, aim: Aim) {
        let known = match aim {
            Aim::Name => limits::rule_of_name(&subject.name),
            Aim::One | Aim::File => limits::rule_for(subject.pid, subject.started, &subject.name, &subject.path),
        };
        let rule = match known {
            Some((rule, live)) => {
                match &rule.target {
                    // the limit is for another file of that name: the page tells about that one
                    Target::Program(file) if !rule.target.by_name() && !file.eq_ignore_ascii_case(&subject.path) => {
                        subject.path = file.clone();
                        subject.pid = live.pids.first().copied().unwrap_or(0);
                        subject.started = proc::started_unix(subject.pid).unwrap_or(0.0);
                    }
                    _ => {}
                }
                rule
            }
            None => {
                let target = match aim {
                    Aim::Name => Target::Program(subject.name.clone()),
                    Aim::File if !subject.path.is_empty() => Target::Program(subject.path.clone()),
                    _ => Target::Process(subject.pid, subject.started),
                };
                Rule { family: matches!(target, Target::Process(..)), ..Rule::new(target, &subject.name) }
            }
        };
        self.rule = Some(rule);
        self.subject = Some(subject);
        self.height = 0.0;
    }

    fn edit(&mut self, ctx: &Context, rule: &Rule, live: &Live) {
        let subject = match &rule.target {
            Target::Program(_) if rule.target.by_name() => {
                let path = live.pids.first().and_then(|pid| appicon::path_of(ctx, *pid, &rule.name));
                Subject { name: rule.name.clone(), path: path.unwrap_or_default(), ..Subject::default() }
            }
            Target::Program(path) => Subject { name: rule.name.clone(), path: path.clone(), ..Subject::default() },
            Target::Process(pid, started) => Subject {
                pid: *pid,
                started: *started,
                name: rule.name.clone(),
                path: appicon::path_of(ctx, *pid, &rule.name).unwrap_or_default(),
            },
        };
        self.subject = Some(subject);
        self.rule = Some(rule.clone());
        self.from_list = false;
        self.show_up(ctx);
    }

    /// Asks first which program is meant.
    pub fn choose(&mut self, ctx: &Context) {
        self.subject = None;
        self.rule = None;
        self.search.clear();
        self.picked_at = f64::NEG_INFINITY;
        self.show_up(ctx);
    }

    pub fn show(&mut self, ctx: &Context, cx: &TabCtx, state: &mut TabState) {
        if !self.is_open(ctx) {
            return;
        }
        let listing = self.rule.is_none();
        let wanted = match (listing, self.height > 0.0) {
            (true, _) => 540.0,
            (false, true) => self.height,
            (false, false) => 380.0,
        };
        let most = vec2(if listing { 640.0 } else { 500.0 }, (wanted + 24.0).max(240.0));
        let mut popup = std::mem::take(&mut self.popup);
        let mut done = false;
        popup.show(ctx, "program_limits", most, false, |ui| {
            ui.add_space(2.0);
            if listing {
                self.list(ui, cx, state);
                return;
            }
            let room = ui.available_height();
            let mut used = 0.0;
            zoom::scroll(ui, "program_limits", room, |ui| {
                let top = ui.cursor().top();
                done = self.page(ui, cx, state);
                used = ui.min_rect().bottom() - top;
            });
            if (used - self.height).abs() > 1.0 {
                self.height = used;
                ctx.request_repaint();
            }
        });
        if done {
            popup.close();
        }
        self.popup = popup;
    }

    /// The limits of one program. True when it is done with.
    fn page(&mut self, ui: &mut Ui, cx: &TabCtx, state: &mut TabState) -> bool {
        let (Some(subject), Some(mut rule)) = (self.subject.clone(), self.rule.clone()) else { return true };
        let snap = cx.snap;
        let live = limits::rules().into_iter().find(|(r, _)| r.id == rule.id && rule.id != 0).map(|(_, live)| live);
        if rule.id != 0 && live.is_none() {
            // taken away in the meantime, in another window
            rule = Rule { id: 0, cpu: None, memory: None, down: None, up: None, gpu: None, ..rule };
        }
        let members = members(ui.ctx(), snap, &rule.target);
        let used = uses(snap, &members);
        let running = !members.is_empty() || live.as_ref().is_some_and(|l| !l.pids.is_empty());
        // what else the limits could be for
        let named = Target::Program(subject.name.clone());
        let filed = Target::Program(subject.path.clone());
        let everyone = self::members(ui.ctx(), snap, &named);
        let twins = if subject.path.is_empty() { 0 } else { self::members(ui.ctx(), snap, &filed).len() };
        let files = appicon::files_of(ui.ctx(), everyone.iter().map(|p| (p.pid, p.name.as_str())));

        ui.spacing_mut().item_spacing.y = 6.0;
        head(ui, &subject, &rule.target, members.len(), &files);
        ui.add_space(4.0);

        let mut effect = false;
        let mut done = false;
        let refused = (subject.pid != 0).then(|| limits::off_limits(subject.pid, &subject.name)).flatten();
        if let Some(why) = &refused {
            notice(ui, Icon::Shield, AMBER, why);
        } else {
            let mut aims: Vec<(Icon, String, &str, Target)> = Vec::with_capacity(3);
            let every = match everyone.len() {
                0 | 1 => "Each time it runs".to_owned(),
                n => format!("All {n} named {}", subject.name),
            };
            aims.push((Icon::List, every, "Every program of this name, wherever its file lies, also when it starts again. They share the limits.", named));
            if !subject.path.is_empty() && (files.len() > 1 || rule.target == filed) {
                let these = if twins == 1 { "The one of this file".to_owned() } else { format!("The {twins} of this file") };
                aims.push((Icon::Doc, these, &subject.path, filed));
            }
            if subject.pid != 0 {
                let tip = "This one until it ends. The limits do not hold for others of the same name.";
                aims.push((Icon::Dot, format!("Only process {}", subject.pid), tip, Target::Process(subject.pid, subject.started)));
            }
            if aims.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for (icon, words, tip, target) in aims {
                        let chosen = same_target(&rule.target, &target);
                        if pill_button(ui, Some(icon), &words, chosen, accent()).on_hover_text(tip).clicked() && !chosen {
                            effect = rule.id != 0;
                            if effect {
                                limits::remove(rule.id);
                            }
                            let family = matches!(target, Target::Process(..));
                            rule = Rule { id: 0, target, family, keep: rule.keep && !family, ..rule.clone() };
                        }
                    }
                });
                ui.add_space(2.0);
            }
            let others = everyone.len().saturating_sub(members.len());
            if rule.limits_anything() && others > 0 && !matches!(rule.target, Target::Process(..)) {
                let words = match others {
                    1 => format!("1 more process named {} runs from another file, without this limit.", subject.name),
                    n => format!("{n} more processes named {} run from other files, without this limit.", subject.name),
                };
                notice(ui, Icon::Info, AMBER, &words);
            }
            effect |= self.lines(ui, cx, &mut rule, live.as_ref(), &used);
            if rule.limits_anything() {
                ui.separator();
                effect |= switch_row(ui, &mut rule.family, "Also the programs it starts", "They share the limits with it.");
                if matches!(rule.target, Target::Program(_)) {
                    let text = "They are in force again the next time Pulse runs.";
                    effect |= switch_row(ui, &mut rule.keep, "Remember these limits", text);
                }
            }
            if let Some(trouble) = live.as_ref().and_then(|l| l.trouble.as_ref()) {
                notice(ui, Icon::Warn, AMBER, trouble);
            }
            let words = if !running {
                "It is not running now. The limits wait for it."
            } else {
                here!("Limits work as long as Pulse runs, also while it is hidden next to the clock.")
            };
            ui.add(egui::Label::new(RichText::new(words).size(10.5).color(DIM())).wrap());
        }

        ui.add_space(2.0);
        let mut back = false;
        ui.horizontal(|ui| {
            if self.from_list {
                back = ghost_button(ui, Some(Icon::List), "Another program", accent()).clicked();
            }
            if rule.id != 0 && ghost_button(ui, Some(Icon::Close), "Take the limits away", RED).clicked() {
                rule = Rule { cpu: None, memory: None, down: None, up: None, gpu: None, ..rule.clone() };
                effect = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                done = action_button(ui, None, "Done", accent(), true).clicked();
            });
        });
        if effect {
            rule.id = limits::set(rule.clone());
            remember(state);
        }
        self.rule = if back { None } else { Some(rule) };
        if back {
            self.picked_at = f64::NEG_INFINITY;
        }
        done
    }

    /// One line for each thing that can be limited, with what belongs to it below.
    fn lines(&mut self, ui: &mut Ui, cx: &TabCtx, rule: &mut Rule, live: Option<&Live>, used: &Use) -> bool {
        let ram = cx.snap.mem.total as f64;
        let mut effect = false;
        for what in What::ALL {
            if what == What::Graphics && cx.snap.gpus.iter().all(|g| g.software) {
                continue;
            }
            let cannot = (what == What::Graphics && !Hold::possible()).then_some("needs Windows 11");
            let mut limit = what.of(rule);
            let hint = what.hint(cx.info.logical_cpus as usize);
            if line(ui, what, &mut limit, now(what, rule, live, used), ram, cannot, &hint) {
                effect = true;
            }
            what.put(rule, limit);
            match what {
                What::Memory if rule.memory.is_some() => {
                    below(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            let soft = pill_button(ui, None, here!("The rest goes to the page file"), !rule.strict, PURPLE);
                            if soft.on_hover_text("The program goes on with everything it has, but gets slower.").clicked() && rule.strict {
                                rule.strict = false;
                                effect = true;
                            }
                            let strict = pill_button(ui, None, "More is refused", rule.strict, PURPLE);
                            let tip = if cfg!(windows) {
                                "Windows gives the program no more than this. Many programs stop with an error then."
                            } else {
                                "Linux ends the program when it wants more than this."
                            };
                            if strict.on_hover_text(tip).clicked() && !rule.strict {
                                rule.strict = true;
                                effect = true;
                            }
                        });
                    });
                }
                What::Upload if rule.down.is_some() || rule.up.is_some() => {
                    below(ui, |ui| {
                        let old = live.map_or(0, |l| l.old_links);
                        let title = match old {
                            0 => "Hold back connections from before".to_owned(),
                            1 => "Hold back 1 connection from before".to_owned(),
                            n => format!("Hold back {n} connections from before"),
                        };
                        let text = "Connections that were open before the limit can only be slowed down by stopping the program for moments. Off: they stay fast until the program opens new ones.";
                        if Hold::possible() {
                            effect |= switch_row(ui, &mut rule.hold_old, &title, text);
                        } else {
                            aside(ui, "Connections that were open before the limit stay fast until the program opens new ones.");
                        }
                        if rule.down.is_some() && rule.up.is_none() {
                            aside(ui, "A download limit also slows down what the program sends.");
                        }
                    });
                }
                What::Graphics if rule.gpu.is_some() => {
                    below(ui, |ui| {
                        aside(ui, "The program is stopped for moments, so a training runs in steps and a game stutters. It takes about 10 seconds to settle.");
                    });
                }
                _ => {}
            }
        }
        effect
    }

    // ---- which program ---------------------------------------------------------

    fn list(&mut self, ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
        let time = ui.input(|i| i.time);
        // the places of the files are read in the background
        let fresh = time - self.opened < 3.0;
        if time - self.picked_at >= if fresh { 0.25 } else { 2.0 } {
            self.gather(ui.ctx(), cx.snap);
            self.picked_at = time;
        }
        if fresh {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Limit a program").size(16.0).strong().color(TEXT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                search_field(ui, &mut self.search, "Search a program", 210.0);
            });
        });
        let wanted = self.search.trim().to_lowercase();
        let shown: Vec<&Pick> = self.picks.iter().filter(|p| wanted.is_empty() || p.name.to_lowercase().contains(&wanted)).collect();
        let foot = 28.0;
        let height = (ui.available_height() - foot - ui.spacing().item_spacing.y).max(80.0);
        let mut chosen = None;
        let mut heading = None;
        if shown.is_empty() {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                ui.set_min_height(height);
                let (title, text) = if self.picks.is_empty() {
                    ("Looking…", "The running programs are being listed.")
                } else {
                    ("No such program", "No running program has these letters in its name.")
                };
                nothing_to_show(ui, Icon::Search, title, text);
            });
        } else {
            let table = Table { clicks: Clicks::Choose, sort: Some(self.sort), rest: 150.0, least: 420.0, ..Table::new("limit_picks", &PICKS, height) };
            let answer = table.show(ui, shown.len(), &mut |line, pen| {
                let Some(pick) = shown.get(line) else { return };
                pen.about(&pick.name, false);
                pen.tip(|| format!("{}\nClick to choose how much it may use.", first_lines(&pick.files)));
                let note = match (pick.limited, pick.count, pick.files.len()) {
                    (true, _, _) => "limited".to_owned(),
                    (false, 1, _) => String::new(),
                    (false, n, 1) => format!("{n} processes"),
                    (false, n, files) => format!("{n} processes, {files} files"),
                };
                pen.file(&pick.path, &pick.name, &note);
                pen.number(&unless_zero(pick.cpu, || format!("{:.1} %", pick.cpu)));
                pen.number(&fmt_bytes(pick.memory));
                pen.number(&unless_zero(pick.down, || fmt_net_rate(pick.down)));
                pen.number(&unless_zero(pick.up, || fmt_net_rate(pick.up)));
                pen.number(&unless_zero(pick.gpu, || format!("{:.0} %", pick.gpu)));
            });
            heading = answer.heading;
            chosen = answer.clicked.and_then(|line| shown.get(line)).map(|p| Subject {
                pid: p.pid,
                started: 0.0,
                name: p.name.clone(),
                path: p.path.clone(),
            });
        }
        if self.closed > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.set_height(foot);
                if !cx.elevated && crate::words::CAN_RAISE {
                    let tip = here!("Then services and programs that run as administrator are in the list too. Windows asks first; Pulse closes and opens again here.");
                    let button = ghost_button(ui, Some(Icon::Shield), here!("Restart as administrator"), AMBER);
                    if button.on_hover_text(tip).clicked() {
                        tabs::relaunch(ui.ctx(), state, cx.args, Tab::Control, &[]);
                    }
                }
                let text = match (state.relaunch_failed, cx.elevated) {
                    (true, _) => here!("The Windows question was answered with No.").to_owned(),
                    (_, true) => crate::words::here(format!("{} more processes belong to Windows itself and are not offered.", self.closed)),
                    (_, false) => crate::words::here(format!("{} more processes belong to Windows, to services or to other users.", self.closed)),
                };
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| aside(ui, &text));
            });
        }
        if self.sort.click(heading) {
            let sort = self.sort;
            arrange(&mut self.picks, sort);
        }
        if let Some(mut subject) = chosen {
            subject.started = proc::started_unix(subject.pid).unwrap_or(0.0);
            self.from_list = true;
            self.take(subject, Aim::Name);
            ui.ctx().request_repaint();
        }
    }

    /// The running programs, one line for each name.
    fn gather(&mut self, ctx: &Context, snap: &Snapshot) {
        let speeds: HashMap<u32, (f64, f64)> = snap.net_apps.iter().map(|a| (a.pid, (a.down_bps, a.up_bps))).collect();
        let held = limits::held();
        let mut places: HashMap<String, usize> = HashMap::new();
        self.picks.clear();
        self.closed = 0;
        for p in &snap.processes {
            let path = match limits::off_limits(p.pid, &p.name) {
                Some(_) => None,
                None => appicon::path_of(ctx, p.pid, &p.name).filter(|path| !path.is_empty()),
            };
            let Some(path) = path else {
                self.closed += 1;
                continue;
            };
            let at = *places.entry(p.name.to_lowercase()).or_insert_with(|| {
                self.picks.push(Pick {
                    pid: p.pid,
                    name: p.name.clone(),
                    path: path.clone(),
                    files: Vec::new(),
                    count: 0,
                    cpu: 0.0,
                    memory: 0,
                    down: 0.0,
                    up: 0.0,
                    gpu: 0.0,
                    limited: false,
                });
                self.picks.len() - 1
            });
            let pick = &mut self.picks[at];
            let (down, up) = speeds.get(&p.pid).copied().unwrap_or_default();
            pick.count += 1;
            pick.cpu += f64::from(p.cpu_pct);
            pick.memory += p.ws_private;
            pick.down += down;
            pick.up += up;
            pick.gpu += f64::from(p.gpu_pct);
            pick.limited |= held.contains(&p.pid);
            if !pick.files.iter().any(|file| file.eq_ignore_ascii_case(&path)) {
                pick.files.push(path);
            }
        }
        arrange(&mut self.picks, self.sort);
    }
}

const PICKS: [Column; 6] = [
    words("Program", 0.0, 0, "All processes of one name together"),
    numbers("Processor", 74.0, 0, "Share of the whole processor"),
    numbers("Memory", 78.0, 0, "What it has in the RAM for itself"),
    numbers("Down", 78.0, 2, "What it receives now"),
    numbers("Up", 74.0, 3, "What it sends now"),
    numbers("Graphics", 70.0, 1, "Share of the graphics card"),
];

fn arrange(picks: &mut [Pick], sort: Sort) {
    picks.sort_by(|a, b| {
        let order = match sort.column {
            1 => b.cpu.total_cmp(&a.cpu),
            2 => b.memory.cmp(&a.memory),
            3 => b.down.total_cmp(&a.down),
            4 => b.up.total_cmp(&a.up),
            5 => b.gpu.total_cmp(&a.gpu),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        let order = if sort.reversed { order.reverse() } else { order };
        order.then_with(|| a.name.cmp(&b.name))
    });
}

/// The settings remember the limits that are to come back.
fn remember(state: &mut TabState) {
    state.settings.program_limits = limits::text();
    state.actions.settings_changed = true;
}

fn first_lines(files: &[String]) -> String {
    const MOST: usize = 6;
    let mut out = files.iter().take(MOST).cloned().collect::<Vec<_>>().join("\n");
    if files.len() > MOST {
        out += &format!("\nand {} more files", files.len() - MOST);
    }
    out
}

fn same_target(a: &Target, b: &Target) -> bool {
    match (a, b) {
        (Target::Program(a), Target::Program(b)) => a.eq_ignore_ascii_case(b),
        // the start is read again each time and can differ by a little
        (Target::Process(a, from), Target::Process(b, since)) => a == b && (from - since).abs() < 1.0,
        _ => false,
    }
}

/// `count`: the processes the limits are for. `files`: the program files with this name.
fn head(ui: &mut Ui, subject: &Subject, target: &Target, count: usize, files: &[String]) {
    const PICTURE: f32 = 38.0;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), PICTURE), Sense::hover());
    let picture = Rect::from_min_size(rect.min, vec2(PICTURE, PICTURE));
    appicon::draw_large(ui, picture, &subject.path, &subject.name, Color32::WHITE);
    let painter = ui.painter();
    let left = picture.right() + 11.0;
    let (title, font) = fit_text(painter, &format!("Limits for {}", subject.name), 16.0, 11.0, rect.right() - left, TEXT());
    painter.text(pos2(left, rect.top() + 10.0), Align2::LEFT_CENTER, title, font, TEXT());
    let running = match count {
        0 => "not running".to_owned(),
        1 => "1 process".to_owned(),
        n => format!("{n} processes"),
    };
    let several = target.by_name() && files.len() > 1;
    let place = if several { format!("{} program files", files.len()) } else { subject.path.clone() };
    let line = if place.is_empty() { running } else { format!("{running} · {place}") };
    let (shown, font) = fit_text(painter, &line, 10.5, 9.5, rect.right() - left, MUTED());
    painter.text(pos2(left, rect.top() + 28.0), Align2::LEFT_CENTER, shown, font, MUTED());
    let tip = if several { first_lines(files) } else { subject.path.clone() };
    if !tip.is_empty() {
        response.on_hover_text(tip);
    }
}

/// Room below a line, level with its name.
fn below(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(INDENT);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui);
        });
    });
}

fn aside(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(10.5).color(DIM())).wrap());
}

/// One thing that can be limited: name, what is used now and a switch; while it is on also the
/// track and the number. True when the change is to take effect.
fn line(ui: &mut Ui, what: What, limit: &mut Option<f64>, now: Option<f64>, ram: f64, cannot: Option<&str>, hint: &str) -> bool {
    const FIELD: f32 = 92.0;
    let color = what.color();
    let held = matches!((now, *limit), (Some(now), Some(limit)) if now >= limit * NEAR);
    let mut effect = false;

    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let y = rect.center().y;
    let badge = Rect::from_center_size(pos2(rect.left() + 11.0, y), vec2(22.0, 22.0));
    let ink = if cannot.is_some() { DIM() } else { TEXT() };
    ui.painter().rect_filled(badge, 6.0, color.gamma_multiply(0.18));
    icons::draw(ui.painter(), badge.shrink(4.5), what.icon(), color);
    let name = ui.painter().text(pos2(rect.left() + INDENT, y), Align2::LEFT_CENTER, what.name(), FontId::proportional(12.5), ink);
    let knob = Rect::from_min_size(pos2(rect.right() - SWITCH.x, y - SWITCH.y / 2.0), SWITCH);
    let (text, ink) = match (cannot, now) {
        (Some(why), _) => (why.to_owned(), DIM()),
        (None, Some(now)) if held => (format!("{} now, at its limit", what.use_words(now)), AMBER),
        (None, Some(now)) => (format!("{} now", what.use_words(now)), MUTED()),
        (None, None) => (String::new(), MUTED()),
    };
    let right = knob.left() - 10.0;
    let (text, font) = fit_text(ui.painter(), &text, 11.0, 9.0, right - name.right() - 10.0, ink);
    ui.painter().text(pos2(right, y), Align2::RIGHT_CENTER, text, font, ink);
    response.on_hover_text(hint);
    let mut on = limit.is_some();
    if switch_at(ui, knob, ("limit", what.name()), &mut on, what.name(), cannot.is_none()) {
        *limit = on.then(|| what.gentle(now, ram));
        effect = true;
    }

    let Some(mut value) = *limit else { return effect };
    let (least, most) = what.ends(ram);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(INDENT - 8.0);
        let width = (ui.available_width() - FIELD - 10.0).max(60.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
        let bar = Rect::from_center_size(rect.center(), vec2(width - 16.0, 7.0));
        if let Some(at) = response.interact_pointer_pos() {
            value = what.at((at.x - bar.left()) / bar.width(), ram);
        }
        effect |= response.drag_stopped() || response.clicked();
        if response.has_focus() {
            let keys = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, keys));
            let steps = ui.input(|i| i.num_presses(Key::ArrowRight) as i32 - i.num_presses(Key::ArrowLeft) as i32);
            if steps != 0 {
                value = what.nudge(value, steps, ram);
                effect = true;
            }
        }
        let x = |v: f64| bar.left() + bar.width() * what.place(v, ram);
        let up_to = |x: f32| Rect::from_min_max(bar.min, pos2(x, bar.max.y));
        let painter = ui.painter();
        painter.rect_filled(bar, 3.5, TRACK());
        painter.rect_filled(up_to(x(value)), 3.5, color.gamma_multiply(0.28));
        if let Some(now) = now.filter(|v| x(*v) > bar.left() + 1.0) {
            painter.rect_filled(up_to(x(now)), 3.5, if held { AMBER } else { color });
        }
        let near = response.hovered() || response.dragged() || response.has_focus();
        let knob = pos2(x(value), bar.center().y);
        painter.circle(knob, if near { 7.5 } else { 6.5 }, palette().card, stroke(2.0, color));
        response.widget_info(|| WidgetInfo::slider(true, value, what.name()));
        response.on_hover_cursor(CursorIcon::ResizeHorizontal);

        ui.add_space(10.0);
        let shown = value;
        let field = egui::DragValue::new(&mut value)
            .range(least..=most)
            .speed((shown * 0.01).max(0.1))
            .update_while_editing(false)
            .custom_formatter(move |v, _| what.words(v))
            .custom_parser(move |text| what.read(text, shown));
        let field = ui.add_sized(vec2(FIELD, 22.0), field);
        if field.dragged() || field.drag_stopped() {
            value = what.tidy(value, ram);
        }
        effect |= field.drag_stopped() || (field.changed() && !field.dragged());
        field.on_hover_text("Drag it, or click and type, for example 250 KB, 1.5 MB or 20.");
    });
    *limit = Some(value);
    effect
}

// ---- the card with all limits ----------------------------------------------------------------

/// Note in the title of the card.
pub fn note() -> String {
    match limits::rules().len() {
        0 => String::new(),
        1 => "1 program".to_owned(),
        n => format!("{n} programs"),
    }
}

/// Content of the card, right after its title.
pub fn overview(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    if title_button(ui, Icon::Sliders, "Limit a program…", "Choose a program and how much it may use") {
        state.limits.choose(ui.ctx());
    }
    state.limits.left_over.extend(limits::left_over());
    if !state.limits.left_over.is_empty() {
        let names = state.limits.left_over.join(", ");
        notice(ui, Icon::Warn, AMBER, &format!("Pulse was ended while limits were on. These keep them until they are started again: {names}."));
        if ghost_button(ui, Some(Icon::Check), "All right", accent()).clicked() {
            state.limits.left_over.clear();
        }
    }
    let rules = limits::rules();
    if rules.is_empty() {
        let text = if cfg!(windows) {
        "Hold a program back that takes too much of the internet line, the processor, the memory or the graphics card."
    } else {
        "Hold a program back that takes too much of the processor or of the memory."
    };
        nothing_to_show(ui, Icon::Sliders, "Nothing is limited", text);
        return;
    }
    let mut touch = None;
    let mut boxes = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 7.0;
        for (rule, live) in &rules {
            if let Some(what) = rule_box(ui, rule, live) {
                touch = Some((rule.clone(), what));
            }
        }
        if rules.len() > 1 && sure_button(ui, Icon::Close, "Take all limits away", "Sure? Click again") {
            touch = Some((rules[0].0.clone(), Touch::RemoveAll));
        }
    };
    if cx.fit || zoom::in_sheet() {
        let height = ui.available_height();
        zoom::scroll(ui, "program_limits", height, boxes);
    } else {
        boxes(ui);
    }
    match touch {
        Some((rule, Touch::Edit)) => {
            let live = rules.iter().find(|(r, _)| r.id == rule.id).map(|(_, live)| live.clone()).unwrap_or_default();
            state.limits.edit(ui.ctx(), &rule, &live);
        }
        Some((rule, Touch::Remove)) => {
            limits::remove(rule.id);
            remember(state);
        }
        Some((_, Touch::RemoveAll)) => {
            limits::lift_all();
            remember(state);
        }
        None => {}
    }
}

enum Touch {
    Edit,
    Remove,
    RemoveAll,
}

/// One program with its limits and how close it is to them.
fn rule_box(ui: &mut Ui, rule: &Rule, live: &Live) -> Option<Touch> {
    const PAD: f32 = 10.0;
    const HEAD: f32 = 22.0;
    const CELL_W: f32 = 116.0;
    const CELL_H: f32 = 31.0;
    const GAP: f32 = 12.0;
    let limits: Vec<(What, f64)> = What::ALL.into_iter().filter_map(|what| what.of(rule).map(|v| (what, v))).collect();
    let width = ui.available_width();
    let inner = width - PAD * 2.0;
    let columns = (((inner + GAP) / (CELL_W + GAP)) as usize).clamp(1, limits.len().max(1));
    let cell_w = (inner - GAP * (columns - 1) as f32) / columns as f32;
    let rows = limits.len().div_ceil(columns) as f32;
    let trouble = live.trouble.as_ref().map(|text| ui.painter().layout(text.clone(), FontId::proportional(10.5), AMBER, inner));
    let below = trouble.as_ref().map_or(0.0, |g| g.size().y + 5.0);
    let height = 7.0 + HEAD + 4.0 + rows * CELL_H + (rows - 1.0) * 5.0 + below + 8.0;

    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let cross_at = Rect::from_center_size(pos2(rect.right() - PAD - 8.0, rect.top() + 7.0 + HEAD / 2.0), vec2(20.0, 20.0));
    let cross = named(ui.interact(cross_at, ui.id().with(("lift", rule.id)), Sense::click()), "Take the limits away");
    let near = response.hovered() || response.has_focus();
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, if near { HOVER() } else { faint(4) });
    painter.rect_stroke(rect, 8.0, stroke(1.0, if near { accent() } else { CARD_BORDER() }), egui::StrokeKind::Inside);

    let left = rect.left() + PAD;
    let y = rect.top() + 7.0 + HEAD / 2.0;
    let picture = Rect::from_center_size(pos2(left + 9.0, y), vec2(18.0, 18.0));
    match (&rule.target, live.pids.first()) {
        (Target::Program(path), _) if !rule.target.by_name() => appicon::draw_file(ui, picture, path, &rule.name),
        (Target::Process(pid, _), _) | (_, Some(pid)) => appicon::draw_process(ui, picture, *pid, &rule.name, Color32::WHITE),
        _ => appicon::draw_file(ui, picture, "", &rule.name),
    }
    let count = match (&rule.target, live.pids.len()) {
        (_, 0) => "not running".to_owned(),
        (Target::Process(pid, _), 1) => format!("process {pid}"),
        (_, 1) => "1 process".to_owned(),
        (_, n) => format!("{n} processes"),
    };
    let note = if rule.keep { format!("{count} · remembered") } else { count };
    let note = painter.text(pos2(cross_at.left() - 8.0, y), Align2::RIGHT_CENTER, note, FontId::proportional(10.5), MUTED());
    let name_at = left + 25.0;
    let (name, font) = fit_text(painter, &rule.name, 12.5, 10.0, note.left() - name_at - 10.0, TEXT());
    painter.text(pos2(name_at, y), Align2::LEFT_CENTER, name, font, TEXT());
    if cross.hovered() {
        painter.rect_filled(cross_at, 5.0, RED.gamma_multiply(0.2));
    }
    icons::draw(painter, cross_at.shrink(5.5), Icon::Close, if cross.hovered() { RED } else { MUTED() });

    let used = Use::default();
    for (at, (what, limit)) in limits.iter().enumerate() {
        let top = rect.top() + 7.0 + HEAD + 4.0 + (at / columns) as f32 * (CELL_H + 5.0);
        let from = left + (at % columns) as f32 * (cell_w + GAP);
        let now = if live.pids.is_empty() { None } else { now(*what, rule, Some(live), &used) };
        let held = now.is_some_and(|now| now >= limit * NEAR);
        painter.text(pos2(from, top + 6.0), Align2::LEFT_CENTER, what.name(), FontId::proportional(10.0), MUTED());
        let words = match now {
            Some(now) => format!("{} of {}", what.use_words(now), what.words(*limit)),
            None => format!("up to {}", what.words(*limit)),
        };
        let ink = if held { AMBER } else { TEXT() };
        let (words, font) = fit_text(painter, &words, 11.0, 9.0, cell_w, ink);
        painter.text(pos2(from, top + 18.5), Align2::LEFT_CENTER, words, font, ink);
        let bar = Rect::from_min_size(pos2(from, top + CELL_H - 4.0), vec2(cell_w, 3.5));
        painter.rect_filled(bar, 1.75, TRACK());
        let share = now.map_or(0.0, |now| (now / limit).clamp(0.0, 1.0) as f32);
        if share > 0.01 {
            let color = if held { AMBER } else { what.color() };
            painter.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * share, bar.height())), 1.75, color);
        }
    }
    if let Some(trouble) = trouble {
        painter.galley(pos2(left, rect.bottom() - 8.0 - trouble.size().y), trouble, AMBER);
    }

    if cross.on_hover_text("Take the limits away").on_hover_cursor(CursorIcon::PointingHand).clicked() {
        return Some(Touch::Remove);
    }
    let edit = named(response, &format!("Change the limits of {}", rule.name)).on_hover_cursor(CursorIcon::PointingHand);
    edit.clicked().then_some(Touch::Edit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAM: f64 = 32.0 * GIB;

    #[test]
    fn the_track_gives_back_what_it_shows() {
        for what in What::ALL {
            let (least, most) = what.ends(RAM);
            assert_eq!(what.at(0.0, RAM), least, "{what:?}");
            assert!((what.at(1.0, RAM) - most).abs() < 1.0, "{what:?}");
            for n in 0..=100 {
                let value = what.at(n as f32 / 100.0, RAM);
                let again = what.at(what.place(value, RAM), RAM);
                assert!((again - value).abs() <= what.step(value) * 1.01, "{what:?} at {n}: {value} became {again}");
            }
            let middle = what.at(0.5, RAM);
            assert!(what.nudge(middle, 1, RAM) > middle && what.nudge(middle, -1, RAM) < middle, "{what:?}");
        }
    }

    #[test]
    fn values_are_read_as_they_are_written() {
        let [(small, _), (large, _)] = speed_units();
        for (what, value) in [
            (What::Processor, 25.0),
            (What::Memory, 1.5 * GIB),
            (What::Memory, 640.0 * MIB),
            (What::Download, 300.0 * small),
            (What::Upload, 2.5 * large),
            (What::Graphics, 70.0),
        ] {
            let text = what.words(value);
            let back = what.read(&text, value).unwrap();
            assert!((back - value).abs() < value * 1e-6, "{what:?}: {text} became {back}");
        }
        assert_eq!(What::Memory.read("1.5 g", MIB), Some(1.5 * GIB));
        assert_eq!(What::Memory.read("512", 300.0 * MIB), Some(512.0 * MIB));
        assert_eq!(What::Memory.read("2", 1.5 * GIB), Some(2.0 * GIB));
        assert_eq!(What::Download.read("2,5", 3.0 * large), Some(2.5 * large));
        assert_eq!(What::Download.read("800k", 3.0 * large), Some(800.0 * small));
        assert_eq!(What::Processor.read("40 %", 10.0), Some(40.0));
        assert_eq!(What::Processor.read("", 10.0), None);
        assert_eq!(What::Processor.read("much", 10.0), None);
        assert_eq!(What::Processor.read("0", 10.0), None);
    }

    #[test]
    fn a_new_memory_limit_leaves_room_for_what_is_used() {
        for used in [10.0 * MIB, 700.0 * MIB, 1.0 * GIB, 4.02 * GIB, 11.7 * GIB] {
            let limit = What::Memory.gentle(Some(used), RAM);
            assert!(limit >= used && limit <= (used * 1.2).max(256.0 * MIB), "{used} gave {limit}");
        }
    }

    #[test]
    fn limits_in_words() {
        let mut rule = Rule::new(Target::Process(7, 0.0), "x");
        assert!(in_words(&rule).is_empty());
        rule.cpu = Some(12.5);
        let (large, unit) = speed_units()[1];
        rule.down = Some(large as u64);
        let words: Vec<String> = in_words(&rule).into_iter().map(|(text, _)| text).collect();
        // without root Linux holds nobody back on the internet, so there it is not among the limits
        let (cpu, down) = ("processor 12 %".to_owned(), format!("down 1 {unit}"));
        assert_eq!(words, if What::ALL.contains(&What::Download) { vec![cpu, down] } else { vec![cpu] });
    }
}
