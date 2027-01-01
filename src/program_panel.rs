//! The program chosen in the Processes tab: what it is, what it uses and what can be done about it.
//! It is read beside the window, and only while it is chosen.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align, Align2, Color32, Context, FontId, Id, Layout, Rect, RichText, Sense, Ui, UiBuilder};

use crate::brand;
use crate::commands::{self, Send};
use crate::icons::{self, Icon};
use crate::limit_panel::Aim;
use crate::shell::{notice, popup_frame};
use crate::sources::firewall::{self, Rules};
use crate::sources::helper::Job;
use crate::sources::proc::{self, Details, Priority};
use crate::sources::{command, flows, win};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_processes::{Condition, Entry, POINTS};
use crate::theme::*;
use crate::widgets::*;
use crate::{appicon, blocklist, engine, limit_panel, limits, program_notes, training, trust, when, zoom};

/// The details are read again this often while they are shown.
const READ_EVERY_S: f64 = 10.0;
/// How long the words about the last change stay.
const SAID_S: f64 = 12.0;
/// A process that is still listed this long after its end did not end after all.
const GONE_S: f64 = 10.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    /// Opens the question how to end it.
    Ask,
    CloseWindows,
    End,
    /// With everything it started.
    EndTree,
    Pause,
    Resume,
    Block,
    Allow,
    Folder,
    LookUp,
    Follow,
    Copy,
    Priority(Priority),
    Efficiency(bool),
    /// One bit for each processor it may use.
    Processors(usize),
    /// It stands still while the PC runs on battery, or not any more.
    RestOnBattery(bool),
    /// Opens the page with its limits.
    Limit,
    /// Opens the list of everything that can be sent to it.
    Commands,
    Elevate,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub pid: u32,
    pub name: String,
    pub started: f64,
    pub paused: bool,
}

/// The chosen line with everything the panel shows about it.
#[derive(Clone, Debug)]
pub struct Subject {
    pub entry: Entry,
    /// Its processes, the first one started first.
    pub members: Vec<Member>,
    /// Other programs that they started, the starters first.
    pub helpers: Vec<Member>,
    pub parent: Option<(u32, String)>,
    /// CPU, GPU, memory, GPU memory, disk, network of the last two minutes.
    pub track: Vec<[f32; 6]>,
    pub windows: usize,
}

impl Subject {
    pub fn paused(&self) -> bool {
        self.members.iter().any(|m| m.paused)
    }

    /// "conhost, node × 3"
    pub fn helper_names(&self) -> String {
        let mut names: Vec<(&str, usize)> = Vec::new();
        for helper in &self.helpers {
            match names.iter_mut().find(|(name, _)| *name == helper.name) {
                Some((_, count)) => *count += 1,
                None => names.push((&helper.name, 1)),
            }
        }
        let more = names.len().saturating_sub(6);
        let mut words: Vec<String> = names.iter().take(6).map(|(name, n)| if *n > 1 { format!("{name} × {n}") } else { name.to_string() }).collect();
        if more > 0 {
            words.push(format!("{more} more"));
        }
        words.join(", ")
    }
}

#[derive(Default)]
struct Read {
    pid: u32,
    asked: f64,
    reading: bool,
    details: Option<Arc<Details>>,
    rules: Arc<Rules>,
}

#[derive(Default)]
pub struct Panel {
    read: Arc<Mutex<Read>>,
    /// How the last change went: whether it worked, the words and the time.
    said: Option<(bool, String, f64)>,
    /// The question how to end it is open.
    ask: bool,
    /// Processes paused (or let go on) here, until the next table shows it.
    paused_here: HashMap<u32, bool>,
    /// Processes ended here, and when: the table still lists them for a moment.
    gone: HashMap<u32, f64>,
    changed: bool,
    /// A change that waits for the administrator question.
    job: Job,
    /// A command that takes a moment, and the list of all of them.
    work: Job,
    sheet: commands::Sheet,
}

impl Panel {
    /// The tab is not shown any more.
    pub fn rest(&mut self) {
        self.said = None;
        self.ask = false;
        self.sheet.close();
        if let Ok(mut read) = self.read.lock() {
            read.pid = 0;
            read.details = None;
        }
    }

    /// Something was ended or paused since the last call.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn gone(&self, pid: u32) -> bool {
        self.gone.contains_key(&pid)
    }

    pub fn paused_here(&self, pid: u32) -> Option<bool> {
        self.paused_here.get(&pid).copied()
    }

    /// Forgets what is known about processes that are not in the new table.
    pub fn keep(&mut self, alive: &HashSet<u32>, now: f64) {
        self.gone.retain(|pid, since| alive.contains(pid) && now - *since < GONE_S);
        self.paused_here.retain(|pid, _| alive.contains(pid));
    }

    /// Another program was chosen: the words about the last one go.
    pub fn forget_words(&mut self) {
        self.said = None;
    }

    /// A question or the list of commands lies above the page.
    pub fn asks(&self) -> bool {
        self.ask || self.sheet.is_open()
    }

    /// What is known about the process; reads it when it is new here, or was read a while ago.
    fn look(&self, ctx: &Context, entry: &Entry, now: f64) -> (Option<Arc<Details>>, Arc<Rules>) {
        let Ok(mut read) = self.read.lock() else { return Default::default() };
        if read.pid != entry.pid {
            read.pid = entry.pid;
            read.details = None;
            read.asked = 0.0;
        }
        if !read.reading && now - read.asked > READ_EVERY_S {
            read.asked = now;
            read.reading = true;
            let (slot, ctx, pid, name) = (self.read.clone(), ctx.clone(), entry.pid, entry.name.clone());
            let started = std::thread::Builder::new().name("process details".to_owned()).spawn(move || {
                let (details, rules) = (proc::details(pid, &name), firewall::read());
                if let Ok(mut read) = slot.lock() {
                    read.reading = false;
                    read.rules = Arc::new(rules);
                    if read.pid == pid {
                        read.details = Some(Arc::new(details));
                    }
                }
                ctx.request_repaint();
            });
            if started.is_err() {
                read.reading = false;
            }
        }
        (read.details.clone(), read.rules.clone())
    }

    fn read_again(&self) {
        if let Ok(mut read) = self.read.lock() {
            read.asked = 0.0;
        }
    }

    fn path(&self) -> String {
        self.read.lock().ok().and_then(|read| read.details.as_ref().map(|d| d.path.clone())).unwrap_or_default()
    }

    fn say(&mut self, worked: bool, words: impl Into<String>, now: f64) {
        self.said = Some((worked, words.into(), now));
    }

    // ---- doing ---------------------------------------------------------------

    /// Changes every process that is still the one shown and tells how it went; returns the ones
    /// that need nothing more.
    fn each(&mut self, members: &[Member], now: f64, done: String, change: impl Fn(&Member) -> Result<(), String>) -> Vec<u32> {
        let mut worked = Vec::with_capacity(members.len());
        let mut reason = None;
        for member in members {
            // one that has ended meanwhile needs no change
            let result = if proc::still_runs(member.pid, member.started) { change(member) } else { Ok(()) };
            match result {
                Ok(()) => worked.push(member.pid),
                Err(why) => reason = reason.or(Some(why)),
            }
        }
        match reason {
            None => self.say(true, done, now),
            Some(why) if worked.is_empty() => self.say(false, why, now),
            Some(why) => self.say(false, format!("Done for {} of {} processes. {why}", worked.len(), members.len()), now),
        }
        worked
    }

    pub fn act(&mut self, act: Act, ctx: &Context, cx: &TabCtx, state: &mut TabState, subject: &Subject) {
        let now = cx.snap.t_unix;
        let name = subject.entry.name.as_str();
        match act {
            Act::Ask => self.ask = true,
            Act::CloseWindows => {
                let pids: Vec<u32> = subject.members.iter().map(|m| m.pid).collect();
                if win::ask_to_close(&pids) > 0 {
                    self.say(true, format!("{name} was asked to close. If something is not saved, it asks you now."), now);
                } else {
                    self.say(false, format!("{name} has no window left to close. End it instead."), now);
                }
            }
            Act::End | Act::EndTree => {
                let mut targets = subject.members.clone();
                if act == Act::EndTree {
                    targets.extend(subject.helpers.iter().cloned());
                }
                if let Some(services) = engine::get() {
                    training::ended_by_user(&services.training, &targets.iter().map(|m| m.pid).collect::<Vec<_>>());
                }
                let done = if targets.len() == 1 { format!("{name} has ended.") } else { format!("{name} has ended, {} processes in all.", targets.len()) };
                let ended = self.each(&targets, now, done, |m| proc::end(m.pid, &m.name));
                self.gone.extend(ended.into_iter().map(|pid| (pid, now)));
                self.changed = true;
            }
            Act::Pause => {
                subject.members.iter().for_each(|m| command::forget_nap(m.pid));
                let done = format!("{name} is paused. It keeps its memory and goes on where it stopped when you resume it.");
                let paused = self.each(&subject.members, now, done, |m| if m.paused { Ok(()) } else { proc::pause(m.pid, &m.name) });
                self.paused_here.extend(paused.into_iter().map(|pid| (pid, true)));
                self.changed = true;
            }
            Act::Resume => {
                subject.members.iter().for_each(|m| command::forget_nap(m.pid));
                let resumed = self.each(&subject.members, now, format!("{name} goes on."), |m| if m.paused { proc::resume(m.pid) } else { Ok(()) });
                self.paused_here.extend(resumed.into_iter().map(|pid| (pid, false)));
                self.changed = true;
            }
            Act::Block | Act::Allow => {
                let block = act == Act::Block;
                let (details, rules) = self.look(ctx, &subject.entry, now);
                let files = files(ctx, subject, &details.unwrap_or_default());
                let open = |file: &&str| rules.of(file).map_or(block && firewall::refused(file).is_none(), |rule| !block && rule.by_pulse);
                let mut wanted: Vec<&str> = files.iter().map(String::as_str).filter(open).collect();
                if wanted.is_empty() {
                    // says why
                    wanted.extend(files.first().map(String::as_str));
                }
                let read = self.read.clone();
                let result = blocklist::change(&self.job, ctx, &wanted, block, move |_| {
                    if let Ok(mut read) = read.lock() {
                        read.asked = 0.0;
                    }
                });
                if let Err(why) = result {
                    self.say(false, why, now);
                }
            }
            Act::Folder => win::show_in_folder(Path::new(&self.path())),
            Act::LookUp => {
                let path = self.path();
                let file = if path.is_empty() { name } else { firewall::file_name(&path) };
                win::search_web(&crate::words::here(format!("what is {file} in Windows")));
            }
            Act::Follow => {
                if let Some(services) = engine::get() {
                    training::follow(&services.training, subject.entry.pid, cx.snap);
                    self.say(true, format!("Pulse records {name} until it ends. The Load monitoring tab shows it."), now);
                }
            }
            Act::Copy => {
                let (details, _) = self.look(ctx, &subject.entry, now);
                ctx.copy_text(in_words(cx, subject, &details.unwrap_or_default()));
                self.say(true, "Copied. You can paste it anywhere.", now);
            }
            Act::Priority(priority) => {
                let done = format!("{name} now has the priority \"{}\" until it ends.", priority.label());
                self.each(&subject.members, now, done, |m| proc::set_priority(m.pid, priority));
                self.read_again();
            }
            Act::Efficiency(on) => {
                let done = if on { format!("{name} now runs in efficiency mode.") } else { format!("{name} runs at full speed again.") };
                self.each(&subject.members, now, done, |m| proc::set_efficiency(m.pid, on));
                self.read_again();
            }
            Act::Processors(mask) => {
                let done = format!("{name} may use {} processors until it ends.", mask.count_ones());
                self.each(&subject.members, now, done, |m| proc::set_affinity(m.pid, mask));
                self.read_again();
            }
            Act::RestOnBattery(on) => {
                let set = &mut state.settings;
                set.rest_programs.retain(|known| !known.eq_ignore_ascii_case(name));
                if on {
                    set.rest_programs.push(name.to_owned());
                    if set.rest_below == 0 {
                        set.rest_below = crate::batteryrest::AT_ONCE;
                    }
                }
                state.actions.settings_changed = true;
                let done = if on {
                    format!("{name} pauses when the charger comes off and goes on when it is back. Load monitoring > GPU jobs on battery has the details.")
                } else {
                    format!("{name} goes on without the charger, too.")
                };
                self.say(true, done, now);
            }
            Act::Limit => {
                // the line in the list stands for every program of that name
                let aim = if subject.members.len() > 1 { Aim::Name } else { Aim::One };
                state.limits.open(ctx, subject.entry.pid, name, &self.path(), aim);
            }
            Act::Commands => self.sheet.open(ctx),
            Act::Elevate => tabs::relaunch(ctx, state, cx.args, Tab::Processes, &[]),
        }
    }

    /// Does what was chosen in the list of commands.
    fn send(&mut self, what: Send, ctx: &Context, cx: &TabCtx, state: &mut TabState, subject: &Subject) {
        let now = cx.snap.t_unix;
        let name = subject.entry.name.clone();
        let pids: Vec<u32> = subject.members.iter().map(|m| m.pid).collect();
        let act = match what {
            Send::Close => Some(Act::CloseWindows),
            Send::End => Some(Act::End),
            Send::EndTree => Some(Act::EndTree),
            Send::Pause => Some(Act::Pause),
            Send::Resume => Some(Act::Resume),
            Send::File => Some(Act::Folder),
            Send::LookUp => Some(Act::LookUp),
            Send::Priority(level) => Some(Act::Priority(level)),
            Send::Efficiency(on) => Some(Act::Efficiency(on)),
            Send::Processors(share) => {
                let (details, _) = self.look(ctx, &subject.entry, now);
                details.and_then(|d| d.affinity).map(|(_, system)| Act::Processors(share.of(system)))
            }
            _ => None,
        };
        if let Some(act) = act {
            self.act(act, ctx, cx, state, subject);
            self.sheet.read_again();
            return;
        }
        match what {
            Send::PauseFor(seconds) => {
                self.act(Act::Pause, ctx, cx, state, subject);
                let paused: Vec<&Member> = subject.members.iter().filter(|m| self.paused_here.get(&m.pid) == Some(&true)).collect();
                paused.iter().for_each(|m| command::nap(m.pid, m.started, seconds));
                if !paused.is_empty() {
                    let at = when::time(now + seconds as f64, cx.utc_offset);
                    self.say(true, format!("{name} is paused. It goes on by itself at {at}."), now);
                }
            }
            Send::CommandLine => {
                let lines: Vec<String> = subject.members.iter().filter_map(|m| proc::command_line(m.pid)).filter(|line| !line.trim().is_empty()).collect();
                match lines.len() {
                    0 => self.say(false, here!("Windows does not tell how it was started."), now),
                    n => {
                        ctx.copy_text(lines.join("\r\n"));
                        self.say(true, if n == 1 { "Copied. You can paste it anywhere.".to_owned() } else { format!("Copied {n} command lines, one below the other.") }, now);
                    }
                }
            }
            Send::Drive(level) => {
                self.each(&subject.members, now, commands::done(what, &name), |m| command::set_drive_priority(m.pid, level));
            }
            Send::Memory(level) => {
                self.each(&subject.members, now, commands::done(what, &name), |m| command::set_memory_priority(m.pid, level));
            }
            #[cfg(windows)]
            Send::GiveBack => self.work.run(ctx, "Taking unused memory out of the RAM", move || {
                let given: Vec<Result<u64, String>> = pids.iter().map(|pid| command::give_back(*pid)).collect();
                let sum: u64 = given.iter().flatten().sum();
                match given.into_iter().find_map(Result::err) {
                    Some(why) if sum == 0 => Err(why),
                    _ => Ok(format!("{name} gave back {}. What it needs again comes back by itself.", fmt_bytes(sum))),
                }
            }),
            Send::Answer => self.work.run(ctx, "Asking its window", move || command::answers(&pids)),
            #[cfg(not(windows))]
            Send::Signal(number) => {
                let members: Vec<(u32, f64, String)> = subject.members.iter().map(|m| (m.pid, m.started, m.name.clone())).collect();
                self.work.run(ctx, "Sending it", move || {
                    for (pid, _, name) in members.iter().filter(|(pid, started, _)| proc::still_runs(*pid, *started)) {
                        command::signal(*pid, name, number)?;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    let left = members.iter().filter(|(pid, started, _)| proc::still_runs(*pid, *started)).count();
                    let words = commands::done(what, &name);
                    Ok(if left == 0 { format!("{words} It has ended.") } else { format!("{words} It goes on running.") })
                });
            }
            #[cfg(windows)]
            Send::Terminal(signal) => {
                // one of each terminal is enough: all programs in it hear the same
                let first: Vec<(u32, f64)> = subject.members.iter().map(|m| (m.pid, m.started)).collect();
                self.work.run(ctx, "Sending it", move || {
                    let (pid, _) = *first.iter().find(|(pid, _)| command::has_terminal(*pid)).ok_or("It has no terminal.")?;
                    command::signal(pid, signal)?;
                    std::thread::sleep(std::time::Duration::from_millis(1200));
                    let left = first.iter().filter(|(pid, started)| proc::still_runs(*pid, *started)).count();
                    let words = commands::done(what, &name);
                    Ok(match left {
                        0 => format!("{words} It has ended."),
                        _ => format!("{words} It is still running: it may be saving something, or it does not listen to that."),
                    })
                });
            }
            _ if commands::starts_again(what) => {
                let owner = (what != Send::Restart).then(win::active_window);
                let members: Vec<(u32, f64, String)> = subject.members.iter().map(|m| (m.pid, m.started, m.name.clone())).collect();
                // the ones that were not started by another one of the same name
                let parent = |pid: u32| cx.snap.processes.iter().find(|p| p.pid == pid).and_then(|p| p.parent_pid);
                let roots: Vec<u32> = pids.iter().copied().filter(|pid| !parent(*pid).is_some_and(|parent| pids.contains(&parent))).collect();
                self.work.run(ctx, "Starting it again. A program with a window may ask you something first", move || {
                    command::restart(&members, &roots, owner).map(|()| commands::done(what, &name))
                });
            }
            Send::Mute(on) => self.work.run(ctx, "Changing its sound", move || command::mute(&pids, on).map(|()| commands::done(what, &name))),
            #[cfg(windows)]
            Send::Window(on) => self.work.run(ctx, "Moving its window", move || command::window(&pids, on).map(|_| commands::done(what, &name))),
            _ => {}
        }
        self.sheet.read_again();
    }

    /// The list of commands, while it is open.
    pub fn commands(&mut self, ctx: &Context, cx: &TabCtx, state: &mut TabState, subject: Option<&Subject>) {
        if !self.sheet.is_open() {
            return;
        }
        let Some(subject) = subject else {
            // it has ended
            self.sheet.close();
            return;
        };
        let now = cx.snap.t_unix;
        self.hear(now);
        let (details, _) = self.look(ctx, &subject.entry, now);
        let ready = details.is_some();
        let details = details.unwrap_or_default();
        let busy = self.work.running();
        let said = self.said.clone().filter(|(_, _, since)| now - since < SAID_S);
        let known = commands::Known { subject, details: &details, ready };
        let mut sheet = std::mem::take(&mut self.sheet);
        let sent = sheet.show(ctx, &known, said.as_ref().map(|(worked, words, _)| (*worked, words.as_str())), busy.as_deref());
        self.sheet = sheet;
        if let Some(what) = sent {
            self.send(what, ctx, cx, state, subject);
        }
    }

    /// Takes over how a change went that was made beside the window.
    fn hear(&mut self, now: f64) {
        for job in [self.job.clone(), self.work.clone()] {
            if let Some((worked, words)) = job.said() {
                job.forget();
                self.say(worked, words, now);
                self.sheet.read_again();
                self.read_again();
            }
        }
    }

    pub fn resume_all(&mut self, paused: &[(u32, String)], now: f64) {
        let mut reason = None;
        for (pid, _) in paused {
            match proc::resume(*pid) {
                Ok(()) => {
                    self.paused_here.insert(*pid, false);
                }
                Err(why) => reason = Some(why),
            }
        }
        self.changed = true;
        match (reason, paused) {
            (Some(why), _) => self.say(false, why, now),
            (None, [(_, name)]) => self.say(true, format!("{name} goes on."), now),
            _ => self.say(true, format!("{} processes go on.", paused.len()), now),
        }
    }

    // ---- showing ---------------------------------------------------------------

    pub fn show(&mut self, ui: &mut Ui, cx: &TabCtx, state: &mut TabState, subject: &Subject, note: Option<&str>) {
        let now = cx.snap.t_unix;
        self.hear(now);
        let (details, rules) = self.look(ui.ctx(), &subject.entry, now);
        let known = details.is_some();
        let d = details.unwrap_or_default();
        let run = run_among(&subject.members);
        let files = files(ui.ctx(), subject, &d);
        let mut act = None;
        let height = ui.available_height();
        zoom::scroll(ui, ("program", subject.entry.pid), height, |ui| {
            if !zoom::in_sheet() {
                // the scroll bar gets a strip of its own
                ui.set_width(ui.available_width() - 9.0);
            }
            ui.spacing_mut().item_spacing.y = 8.0;
            head(ui, subject, &d, note);
            tags(ui, subject, &d, &files, &rules, run.as_deref());
            if let Some(text) = program_notes::about(&subject.entry.name) {
                ui.add(egui::Label::new(RichText::new(text).size(11.0).color(MUTED())).wrap());
            }
            graphs(ui, cx, subject);
            if let Some(what) = self.job.running() {
                notice(ui, Icon::Shield, accent(), &crate::words::here(format!("Waiting for Windows: {what}.")));
            } else if let Some(what) = self.work.running() {
                notice(ui, Icon::Refresh, accent(), &format!("{what}."));
            } else if let Some((worked, words, _)) = self.said.as_ref().filter(|(_, _, since)| now - since < SAID_S) {
                let (icon, color) = if *worked { (Icon::Check, GREEN) } else { (Icon::Warn, AMBER) };
                notice(ui, icon, color, words);
            }
            if known {
                buttons(ui, subject, &d, &files, &rules, run.is_some(), &mut act);
                if let Some(why) = &d.refused {
                    notice(ui, Icon::Shield, accent(), why);
                } else if d.locked {
                    let why = if cx.elevated {
                        here!("Windows protects this process: nobody may change it.")
                    } else if state.relaunch_failed {
                        here!("Pulse was not started again, because Windows' question was answered with no.")
                    } else {
                        here!("It belongs to Windows or runs as administrator, so Pulse may only look at it.")
                    };
                    notice(ui, Icon::Shield, AMBER, why);
                    if !cx.elevated && crate::words::CAN_RAISE && action_button(ui, Some(Icon::Shield), here!("Restart Pulse as administrator"), accent(), true).clicked() {
                        act = Some(Act::Elevate);
                    }
                } else {
                    speed(ui, cx, subject, &d, &mut act);
                    limits_row(ui, subject, &d, &mut act);
                }
            }
            ui.add_space(2.0);
            fact_rows(ui, &facts(cx, subject, &d), 1, 78.0);
        });
        if let Some(act) = act {
            self.act(act, ui.ctx(), cx, state, subject);
        }
    }

    /// The rows of the menu of a line.
    pub fn menu(&self, ui: &mut Ui, cx: &TabCtx, subject: &Subject) -> Option<Act> {
        let (details, rules) = self.look(ui.ctx(), &subject.entry, cx.snap.t_unix);
        let known = details.is_some();
        let d = details.unwrap_or_default();
        let change = known && d.refused.is_none() && !d.locked;
        let (blocked, free) = online(&files(ui.ctx(), subject, &d), &rules);
        let mut act = None;
        ui.set_width(196.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        {
            let mut row = |ui: &mut Ui, icon: Icon, color: Color32, enabled: bool, text: &str, what: Act| {
                if menu_row(ui, icon, color, enabled, text) {
                    act = Some(what);
                }
            };
            row(ui, Icon::Close, RED, change, "End…", Act::Ask);
            if subject.paused() {
                row(ui, Icon::Play, GREEN, change, "Resume", Act::Resume);
            } else {
                row(ui, Icon::Pause, AMBER, change, "Pause", Act::Pause);
            }
            menu_line(ui);
            if d.priority == Some(Priority::Below) {
                row(ui, Icon::Gauge, accent(), change, "Normal priority", Act::Priority(Priority::Normal));
            } else {
                row(ui, Icon::Gauge, accent(), change, "Low priority", Act::Priority(Priority::Below));
            }
            let eco = d.efficiency == Some(true);
            row(ui, Icon::Moon, accent(), change && d.efficiency.is_some(), if eco { "Full speed" } else { "Efficiency mode" }, Act::Efficiency(!eco));
            row(ui, Icon::Sliders, accent(), change, "Limits…", Act::Limit);
            if cx.snap.power.battery_present {
                let rests = cx.settings.rest_programs.iter().any(|name| name.eq_ignore_ascii_case(&subject.entry.name));
                row(ui, Icon::Battery, accent(), change || rests, if rests { "Go on without charger" } else { "Pause on battery" }, Act::RestOnBattery(!rests));
            }
            row(ui, Icon::Bolt, accent(), true, "Send a command…", Act::Commands);
            if !firewall::AVAILABLE {
                // blocking a program is up to root here
            } else if free == 0 && rules.of(&d.path).is_some() {
                row(ui, Icon::Globe, accent(), blocked > 0, "Allow internet", Act::Allow);
            } else {
                row(ui, Icon::Block, accent(), known && free > 0, "Block internet", Act::Block);
            }
            menu_line(ui);
            if run_among(&subject.members).is_none() {
                row(ui, Icon::Brain, accent(), true, "Record as a run", Act::Follow);
            }
            row(ui, Icon::Folder, accent(), !d.path.is_empty(), "Show the file", Act::Folder);
            row(ui, Icon::Search, accent(), true, "Look it up online", Act::LookUp);
            row(ui, Icon::Doc, accent(), known, "Copy the details", Act::Copy);
        }
        if act.is_some() {
            ui.close_menu();
        }
        act
    }

    /// The question how to end the program, while it is open.
    pub fn question(&mut self, ctx: &Context, cx: &TabCtx, state: &mut TabState, subject: Option<&Subject>) {
        if !self.ask {
            return;
        }
        let Some(subject) = subject else {
            // it ended by itself
            self.ask = false;
            return;
        };
        let (details, _) = self.look(ctx, &subject.entry, cx.snap.t_unix);
        let known = details.is_some();
        let d = details.unwrap_or_default();
        let name = subject.entry.name.as_str();
        let many = subject.members.len();
        let run = run_among(subject.members.iter().chain(&subject.helpers));
        let mut act = None;
        let mut close = false;
        let modal = egui::Modal::new(Id::new("end_program")).frame(popup_frame()).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 60.0).clamp(240.0, 400.0));
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                let (at, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                appicon::draw_large(ui, at, &d.path, name, Color32::WHITE);
                let (title, font) = fit_text(ui.painter(), &format!("End {name}?"), 17.0, 12.0, ui.available_width(), TEXT());
                ui.label(RichText::new(title).font(font).color(TEXT()));
            });
            if let Some(why) = &d.refused {
                notice(ui, Icon::Shield, accent(), why);
                close = choice_row(ui, Icon::Check, "Leave it alone", "Nothing changes.", accent()).clicked();
                return;
            }
            if d.locked && !cx.elevated {
                notice(ui, Icon::Shield, AMBER, here!("It belongs to Windows or runs as administrator, so only an administrator can end it."));
                if crate::words::CAN_RAISE && choice_row(ui, Icon::Shield, here!("Restart Pulse as administrator"), here!("Windows asks you first. Then try again."), AMBER).clicked() {
                    act = Some(Act::Elevate);
                }
                close = choice_row(ui, Icon::Check, "Leave it running", "Nothing changes.", accent()).clicked();
                return;
            }
            if let Some(title) = &run {
                notice(ui, Icon::Brain, AMBER, &format!("The GPU job \"{title}\" is part of it and stops too. What it did since its last checkpoint is lost."));
            }
            if cfg!(not(windows)) && known {
                let text = "Sends it SIGTERM, the usual way: it can save first and end in peace.";
                if choice_row(ui, Icon::Check, "Ask it to end", text, GREEN).clicked() {
                    act = Some(Act::CloseWindows);
                }
            }
            if subject.windows > 0 && subject.entry.condition != Condition::Stuck {
                let text = "Like the X of its window: it can save first and may ask you.";
                if choice_row(ui, Icon::Windows, "Ask it to close", text, GREEN).clicked() {
                    act = Some(Act::CloseWindows);
                }
            }
            let title = if many > 1 { format!("End all {many} processes") } else { "End it now".to_owned() };
            if known && choice_row(ui, Icon::Close, &title, "It stops at once. What it has not saved is lost.", RED).clicked() {
                act = Some(Act::End);
            }
            if known && !subject.helpers.is_empty() {
                let title = match subject.helpers.len() {
                    1 => "End it and the program it started".to_owned(),
                    n => format!("End it and the {n} programs it started"),
                };
                if choice_row(ui, Icon::List, &title, &format!("Also ends {}.", subject.helper_names()), RED).clicked() {
                    act = Some(Act::EndTree);
                }
            }
            close = choice_row(ui, Icon::Check, "Leave it running", "Nothing changes.", accent()).clicked();
        });
        if act.is_some() || close || modal.should_close() {
            self.ask = false;
        }
        if let Some(act) = act {
            self.act(act, ctx, cx, state, subject);
        }
    }
}

/// Title of the running training job that some of the processes belong to.
fn run_among<'a>(members: impl IntoIterator<Item = &'a Member>) -> Option<String> {
    let hub = engine::get()?.training.lock().ok()?;
    if hub.active.is_empty() {
        return None;
    }
    let pids: HashSet<u32> = members.into_iter().map(|m| m.pid).collect();
    hub.active.iter().find(|run| run.pids().iter().any(|pid| pids.contains(pid))).map(|run| run.record.title.clone())
}

/// Everything the panel says, as text.
fn in_words(cx: &TabCtx, subject: &Subject, d: &Details) -> String {
    let e = &subject.entry;
    let mut out = format!("{}\r\n", e.name);
    if let Some(about) = program_notes::about(&e.name) {
        out += &format!("{about}\r\n");
    }
    let uses = format!(
        "processor {:.1} %, graphics card {:.0} %, memory {}, graphics memory {}, drive {}",
        e.cpu,
        e.gpu,
        fmt_bytes(e.memory),
        fmt_bytes(e.vram),
        fmt_rate(e.disk)
    );
    for (name, value) in std::iter::once(("Uses", uses)).chain(facts(cx, subject, d)) {
        out += &format!("{name}: {value}\r\n");
    }
    out
}

/// Picture, name, what it does and who made it.
fn head(ui: &mut Ui, subject: &Subject, d: &Details, note: Option<&str>) {
    let e = &subject.entry;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let painter = ui.painter();
    let left = rect.left() + 52.0;
    let room = rect.right() - left;
    let mut maker = d.description.clone();
    if !d.company.is_empty() {
        maker = if maker.is_empty() { d.company.clone() } else { format!("{maker} · {}", d.company) };
    }
    let what = note.unwrap_or(&e.title);
    let mut lines = vec![(e.name.as_str(), 16.0, 11.5, TEXT())];
    lines.extend([(what, 11.0, 10.0, TEXT().gamma_multiply(0.85)), (maker.as_str(), 10.5, 9.5, MUTED())].into_iter().filter(|(text, ..)| !text.is_empty()));
    let steps = [19.0, 14.0, 13.0];
    let mut top = rect.center().y - steps[..lines.len()].iter().sum::<f32>() / 2.0;
    for ((text, size, least, color), step) in lines.into_iter().zip(steps) {
        let (shown, font) = fit_text(painter, text, size, least, room, color);
        painter.text(pos2(left, top + step / 2.0), Align2::LEFT_CENTER, shown, font, color);
        top += step;
    }
    appicon::draw_large(ui, Rect::from_min_size(rect.min + vec2(0.0, 2.0), vec2(40.0, 40.0)), &d.path, &e.name, Color32::WHITE);
    if !what.is_empty() || !maker.is_empty() {
        response.on_hover_text([what, maker.as_str()].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join("\n"));
    }
}

/// The program files of its processes, that of the shown one first.
fn files(ctx: &Context, subject: &Subject, d: &Details) -> Vec<String> {
    let mut files = appicon::files_of(ctx, subject.members.iter().map(|m| (m.pid, m.name.as_str())));
    if !d.path.is_empty() {
        files.retain(|file| !file.eq_ignore_ascii_case(&d.path));
        files.insert(0, d.path.clone());
    }
    files
}

/// How many of the files Pulse keeps off the internet, and how many it still could.
fn online(files: &[String], rules: &Rules) -> (usize, usize) {
    let blocked = files.iter().filter(|file| rules.of(file).is_some_and(|rule| rule.by_pulse)).count();
    let free = files.iter().filter(|file| rules.of(file).is_none() && firewall::refused(file).is_none()).count();
    (blocked, free)
}

fn tags(ui: &mut Ui, subject: &Subject, d: &Details, files: &[String], rules: &Rules, run: Option<&str>) {
    let e = &subject.entry;
    let count = format!("{} processes", e.count);
    let services = format!("{} services", d.services.len());
    let names = d.services.join("\n");
    let growth = format!("Its memory grew by {} in {}.", fmt_bytes(e.growth.unsigned_abs()), fmt_duration(e.growth_s as f64));
    let mut tags: Vec<(&str, Color32, &str)> = vec![match e.condition {
        Condition::Runs => ("running", GREEN, "It works, or waits for something to do."),
        Condition::Asleep => ("asleep", MUTED(), here!("Windows put this app to sleep while nobody sees it. It takes no processor time.")),
        Condition::Paused => ("paused", AMBER, "It does nothing until it is resumed, and keeps its memory."),
        Condition::Stuck => ("not responding", RED, here!("Its window has not answered Windows for more than five seconds. It may come back by itself.")),
    }];
    if e.count > 1 {
        tags.push((&count, accent(), "All processes of this program together. The arrow in the list shows them one by one."));
    }
    if let Some(title) = run {
        tags.push(("GPU job", NV_GREEN, title));
    }
    if d.refused.is_some() {
        tags.push((here!("part of Windows"), BLUE, "Pulse does not end or pause it."));
    } else if d.locked {
        tags.push((here!("needs administrator"), AMBER, here!("Windows only lets an administrator change it.")));
    }
    let cut: Vec<_> = files.iter().filter_map(|file| rules.of(file)).collect();
    let words = if cut.len() == files.len() { "no internet".to_owned() } else { format!("no internet for {} of {} files", cut.len(), files.len()) };
    if let Some(rule) = cut.first() {
        let tip = if rule.by_pulse { here!("Blocked here. The rule stands in Windows' firewall.") } else { here!("A rule in Windows' firewall blocks it. It was not made by Pulse.") };
        tags.push((&words, RED, tip));
    }
    if d.efficiency == Some(true) {
        tags.push(("efficiency mode", TEAL, "It runs at low clocks to save power."));
    }
    let held = held_among(subject);
    let part = format!("{held} of {} limited", subject.members.len());
    if held > 0 {
        let words = if held == subject.members.len() { "limited" } else { &part };
        tags.push((words, ORANGE, "Pulse holds it back. Its limits are below."));
    }
    match d.priority {
        Some(Priority::High | Priority::Realtime) => tags.push(("high priority", ORANGE, "It goes before nearly everything else.")),
        Some(Priority::Above) => tags.push(("raised priority", ORANGE, "It goes before normal programs.")),
        Some(Priority::Below | Priority::Idle) => tags.push(("low priority", TEAL, "Other programs go first.")),
        _ => {}
    }
    match d.services.len() {
        0 => {}
        1 => tags.push(("service", PURPLE, &names)),
        _ => tags.push((&services, PURPLE, &names)),
    }
    if e.growth >= 100 << 20 {
        tags.push(("growing", ORANGE, &growth));
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        tag_row_tips(ui, &tags);
    });
}

/// What it used in the last two minutes.
fn graphs(ui: &mut Ui, cx: &TabCtx, subject: &Subject) {
    const GAP: f32 = 6.0;
    const HEIGHT: f32 = 50.0;
    let e = &subject.entry;
    let pids: HashSet<u32> = subject.members.iter().map(|m| m.pid).collect();
    let links = cx.snap.connections.iter().filter(|c| pids.contains(&c.pid) && c.remote.is_some()).count();
    let gpu = if e.gpu < 0.05 { "0 %".to_owned() } else { format!("{:.0} % {}", e.gpu, e.engine) };
    // without an administrator Windows keeps the traffic of its own services to itself
    let closed = !cx.snap.net_ends_available && e.net < 1.0 && subject.members.iter().all(|m| flows::refused(m.pid));
    let measured = cx.snap.net_apps_available && !closed;
    let network = match (measured, links) {
        (true, _) => fmt_net_rate(e.net),
        (false, 1) => "1 connection".to_owned(),
        (false, n) => format!("{n} connections"),
    };
    let network_tip = if measured {
        "Download and upload together."
    } else {
        here!("Its open connections. How much it sends and receives is known when Pulse runs as administrator.")
    };
    // name, value, colour, full height at least, explanation
    let cells: [(&str, String, Color32, f32, &str); 6] = [
        ("Processor", format!("{:.1} %", e.cpu), brand::processor(), 4.0, "Share of all processors together."),
        ("Graphics", gpu, brand::card(0), 95.0, "Load of the busiest engine it uses."),
        ("Memory", fmt_bytes(e.memory), PURPLE, (64u64 << 20) as f32, "Memory that only this program uses."),
        ("Graphics memory", fmt_bytes(e.vram), TEAL, (64u64 << 20) as f32, "Memory of the graphics card, and normal memory the card uses."),
        ("Drive", fmt_rate(e.disk), AMBER, 1e6, here!("Reading and writing together. Files Windows still holds in memory count too.")),
        ("Network", network, CYAN, 100e3, network_tip),
    ];
    let width = ui.available_width();
    let columns = if width >= 420.0 { 3 } else { 2 };
    let rows = cells.len() / columns;
    let cell_w = (width - GAP * (columns as f32 - 1.0)) / columns as f32;
    let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * (HEIGHT + GAP) - GAP), Sense::hover());
    for (i, (name, value, color, least, tip)) in cells.iter().enumerate() {
        let at = area.min + vec2((i % columns) as f32 * (cell_w + GAP), (i / columns) as f32 * (HEIGHT + GAP));
        let rect = Rect::from_min_size(at, vec2(cell_w, HEIGHT));
        ui.interact(rect, Id::new(("program_graph", i)), Sense::hover()).on_hover_text(format!("{tip}\nThe graph shows the last two minutes."));
        let painter = ui.painter();
        painter.rect_filled(rect, 7.0, faint(5));
        let y = rect.top() + 12.0;
        let end = painter.text(pos2(rect.left() + 8.0, y), Align2::LEFT_CENTER, name, FontId::proportional(10.0), MUTED()).right();
        let ink = if value.starts_with("0 ") { DIM() } else { TEXT() };
        let (value, font) = fit_mono(painter, value, 11.5, 8.5, rect.right() - 14.0 - end, ink);
        painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, value, font, ink);
        if i == 5 && !measured {
            continue;
        }
        let values: Vec<f32> = subject.track.iter().map(|point| point[i]).collect();
        let top = values.iter().copied().fold(*least, f32::max) * 1.05;
        let below = Rect::from_min_max(pos2(rect.left() + 4.0, rect.top() + 21.0), pos2(rect.right() - 4.0, rect.bottom() - 2.0));
        sparkline_in(painter, below, &values, top, *color, POINTS, false);
    }
}

fn buttons(ui: &mut Ui, subject: &Subject, d: &Details, files: &[String], rules: &Rules, recorded: bool, act: &mut Option<Act>) {
    let change = d.refused.is_none() && !d.locked;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let mut offer = |response: egui::Response, tip: &str, what: Act| {
            if response.on_hover_text(tip).clicked() {
                *act = Some(what);
            }
        };
        if change {
            offer(action_button(ui, Some(Icon::Close), "End…", RED, true), "Asks how first. Key: Del", Act::Ask);
            if subject.paused() {
                offer(action_button(ui, Some(Icon::Play), "Resume", GREEN, true), "It goes on where it stopped.", Act::Resume);
            } else {
                let tip = "Freezes it: no more processor and graphics load, but its memory stays taken. Its window does not react until you resume it.";
                offer(ghost_button(ui, Some(Icon::Pause), "Pause", AMBER), tip, Act::Pause);
            }
        }
        let tip = format!("All {} commands: end, pause, restart, Ctrl+C, priorities, window, sound and more, with their names on Linux. Key: F9", commands::count());
        offer(ghost_button(ui, Some(Icon::Bolt), "Send a command…", accent()), &tip, Act::Commands);
        let (blocked, free) = online(files, rules);
        if blocked > 0 {
            offer(ghost_button(ui, Some(Icon::Globe), "Allow internet", GREEN), here!("Takes the block out of Windows' firewall. Windows asks you first."), Act::Allow);
        }
        if free > 0 {
            let mut tip = blocklist::block_tip(&d.path, rules);
            if free > 1 {
                tip += &format!("\nIts processes run from {free} program files; all of them are blocked.");
            }
            offer(ghost_button(ui, Some(Icon::Block), "Block internet", ORANGE), &tip, Act::Block);
        }
        if !recorded && d.refused.is_none() {
            let tip = "Pulse records time, load, memory, heat and energy until it ends, and tells you when it does.";
            offer(ghost_button(ui, Some(Icon::Brain), "Record as a run", accent()), tip, Act::Follow);
        }
        if !d.path.is_empty() {
            offer(ghost_button(ui, Some(Icon::Folder), "Show the file", accent()), &d.path, Act::Folder);
        }
        offer(ghost_button(ui, Some(Icon::Search), "Look it up", accent()), "Searches the web for the name of the file.", Act::LookUp);
        offer(ghost_button(ui, Some(Icon::Doc), "Copy", accent()), "Copies everything shown here as text.", Act::Copy);
    });
}

/// How fast it may run: priority, efficiency mode and processors.
fn speed(ui: &mut Ui, cx: &TabCtx, subject: &Subject, d: &Details, act: &mut Option<Act>) {
    let hint = |p: Priority| match p {
        Priority::Idle => "Works only when nothing else wants the processor.",
        Priority::Below => "Steps back behind normal programs. Good for long jobs while you work.",
        Priority::Normal => here!("What Windows gives every program."),
        Priority::Above => "Goes before normal programs.",
        Priority::High | Priority::Realtime => "Goes before nearly everything. The PC can feel slow while it is busy.",
    };
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), stroke(1.0, CARD_BORDER()));
    ui.add_space(3.0);
    let items = Priority::OFFERED.map(|p| (p.label(), p.label(), hint(p)));
    if let Some(label) = choice_field(ui, "Priority", "Who gets the processor first when many want it. It lasts until the program ends.", d.priority.map(Priority::label).unwrap_or(""), &items) {
        *act = Priority::OFFERED.into_iter().find(|p| p.label() == label).map(Act::Priority);
    }
    if let Some(mut on) = d.efficiency {
        if switch_row(ui, &mut on, "Efficiency mode", "Low clocks: cooler and quieter, but slower.") {
            *act = Some(Act::Efficiency(on));
        }
    }
    if let Some((mask, system)) = d.affinity.filter(|(mask, _)| *mask != 0) {
        if let Some(mask) = processors(ui, cx, subject.entry.pid, mask, system) {
            *act = Some(Act::Processors(mask));
        }
    }
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), stroke(1.0, CARD_BORDER()));
}

/// How many of its processes Pulse holds back.
fn held_among(subject: &Subject) -> usize {
    let held = limits::held();
    subject.members.iter().filter(|m| held.contains(&m.pid)).count()
}

/// What Pulse lets it use, and the way to change that.
fn limits_row(ui: &mut Ui, subject: &Subject, d: &Details, act: &mut Option<Act>) {
    let e = &subject.entry;
    let count = subject.members.len();
    let held = held_among(subject);
    let rule = if count > 1 {
        limits::rule_of_name(&e.name)
    } else {
        let started = subject.members.first().map_or(0.0, |m| m.started);
        limits::rule_for(e.pid, started, &e.name, &d.path)
    };
    field_row(ui, "Limits", |ui| {
        let words = if rule.is_some() { "Change…" } else { "Limit it…" };
        let tip = "How much of the processor, the memory, the internet and the graphics card it may use.";
        if ghost_button(ui, Some(Icon::Sliders), words, accent()).on_hover_text(tip).clicked() {
            *act = Some(Act::Limit);
        }
    });
    // without a rule of its own it can still share the limits of the program that started it
    let shared = || subject.members.iter().filter(|_| held > 0).find_map(|m| limits::holder(m.pid));
    let own = rule.is_some();
    let Some(rule) = rule.map(|(rule, _)| rule).or_else(shared) else { return };
    let mut words = limit_panel::in_words(&rule);
    if !own && !rule.name.eq_ignore_ascii_case(&e.name) {
        words.push((format!("shared with {}", rule.name), MUTED()));
    } else if held > 0 && held < count {
        words.push((format!("only {held} of {count} processes"), AMBER));
    }
    tag_row(ui, &words.iter().map(|(text, color)| (text.as_str(), *color)).collect::<Vec<_>>());
}

/// A square for each processor, filled by its load; a click takes it from the program or gives it
/// back. Returns the new set.
fn processors(ui: &mut Ui, cx: &TabCtx, pid: u32, mask: usize, system: usize) -> Option<usize> {
    const GAP: f32 = 3.0;
    let numbers: Vec<usize> = (0..usize::BITS as usize).filter(|i| system >> i & 1 == 1).collect();
    let count = numbers.len();
    let used = (mask & system).count_ones() as usize;
    let half = numbers.iter().take(count.div_ceil(2)).fold(0, |set, i| set | 1 << i);
    let mut wanted = None;
    field_row(ui, &format!("Processors: {used} of {count}"), |ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        if pill_button(ui, None, "Half", mask == half, accent()).on_hover_text("Leaves the other half free for the rest of the PC.").clicked() {
            wanted = Some(half);
        }
        if pill_button(ui, None, "All", mask == system, accent()).clicked() {
            wanted = Some(system);
        }
    });
    let width = ui.available_width();
    let per_row = count.clamp(1, if width < 300.0 { 8 } else { 16 });
    let side = ((width + GAP) / per_row as f32 - GAP).min(34.0);
    let rows = count.div_ceil(per_row);
    let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * (20.0 + GAP) - GAP), Sense::hover());
    for (at, number) in numbers.iter().enumerate() {
        let min = area.min + vec2((at % per_row) as f32 * (side + GAP), (at / per_row) as f32 * (20.0 + GAP));
        let rect = Rect::from_min_size(min, vec2(side, 20.0));
        let allowed = mask >> number & 1 == 1;
        let load = cx.snap.cpu.cores.get(*number).copied().unwrap_or(0.0).clamp(0.0, 100.0);
        let tip = format!(
            "Processor {number}, {load:.0} % busy. {}",
            if allowed { "Click to keep this program off it." } else { "This program stays off it. Click to give it back." }
        );
        let response = named(ui.interact(rect, Id::new(("processor", pid, *number)), Sense::click()), &format!("Processor {number}"));
        let near = response.hovered();
        let painter = ui.painter();
        if allowed {
            painter.rect_filled(rect, 4.0, BLUE.gamma_multiply(0.14));
            let top = rect.bottom() - rect.height() * load / 100.0;
            painter.rect_filled(Rect::from_min_max(pos2(rect.left(), top), rect.max), 4.0, BLUE.gamma_multiply(0.55));
        }
        painter.rect_stroke(rect, 4.0, stroke(1.0, if near { accent() } else if allowed { BLUE.gamma_multiply(0.5) } else { CARD_BORDER() }), egui::StrokeKind::Inside);
        painter.text(rect.center(), Align2::CENTER_CENTER, number.to_string(), FontId::monospace(9.0), if allowed { TEXT() } else { DIM() });
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() && mask ^ 1 << number != 0 {
            wanted = Some(mask ^ 1 << number);
        }
    }
    wanted.filter(|set| *set != mask)
}

fn facts(cx: &TabCtx, subject: &Subject, d: &Details) -> Vec<(&'static str, String)> {
    let e = &subject.entry;
    let now = cx.snap.t_unix;
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut add = |name: &'static str, value: String| {
        if !value.trim().is_empty() {
            out.push((name, value));
        }
    };
    if e.count > 1 {
        let numbers: Vec<String> = subject.members.iter().take(60).map(|m| m.pid.to_string()).collect();
        add("Process ids", numbers.join(", "));
    } else {
        add("Process id", e.pid.to_string());
    }
    if e.age > 0.0 {
        add("Started", format!("{}, {} ago", when::friendly(now - e.age, now, cx.utc_offset), fmt_duration(e.age)));
    }
    if let Some((pid, name)) = &subject.parent {
        add("Started by", format!("{name} ({pid})"));
    }
    add("It started", subject.helper_names());
    add("Window", e.title.clone());
    add("Work", format!("{} threads, {} open handles", group_thousands(e.threads as u64), group_thousands(e.handles as u64)));
    if e.growth.abs() >= 1 << 20 {
        let sign = if e.growth > 0 { "+" } else { "−" };
        add("Memory", format!("{sign}{} in the last {}", fmt_bytes(e.growth.unsigned_abs()), fmt_duration(e.growth_s as f64)));
    }
    add("Services", d.services.join(", "));
    add("Publisher", d.company.clone());
    add("Signature", trust::seal_of(&d.path).map(|seal| seal.words()).unwrap_or_default());
    add("File", d.path.clone());
    add("Command", d.command_line.trim().to_owned());
    add("Folder", d.folder.clone());
    out
}

pub(crate) fn menu_line(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, stroke(1.0, CARD_BORDER()));
}

/// One line of a menu; true when it was clicked.
pub(crate) fn menu_row(ui: &mut Ui, icon: Icon, color: Color32, enabled: bool, text: &str) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), sense);
    let near = enabled && (response.hovered() || response.has_focus());
    if near {
        ui.painter().rect_filled(rect, 6.0, color.gamma_multiply(0.16));
    }
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    let (at, _) = child.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
    icons::draw(child.painter(), at, icon, if enabled { color } else { DIM() });
    child.add_space(3.0);
    child.label(RichText::new(text).size(12.0).color(if enabled { TEXT() } else { DIM() }));
    let response = named(response, text);
    enabled && response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(pid: u32, name: &str) -> Member {
        Member { pid, name: name.to_owned(), started: 0.0, paused: false }
    }

    fn subject(helpers: &[&str]) -> Subject {
        Subject {
            entry: Entry { pid: 1, name: "cmd".to_owned(), count: 1, ..Entry::default() },
            members: vec![member(1, "cmd")],
            helpers: helpers.iter().enumerate().map(|(i, name)| member(i as u32 + 2, name)).collect(),
            parent: None,
            track: Vec::new(),
            windows: 0,
        }
    }

    /// The words of a menu line belong to the line; they are not text to select.
    #[test]
    fn a_menu_line_is_clicked_on_its_words() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let words = egui::pos2(60.0, 20.0);
        let button = |pressed| egui::Event::PointerButton { pos: words, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let mut clicked = false;
        for events in [vec![egui::Event::PointerMoved(words)], Vec::new(), vec![button(true)], vec![button(false)]] {
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 200.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| clicked |= menu_row(ui, Icon::Trash, RED, true, "Delete everything in it"));
            });
        }
        assert!(clicked);
    }

    #[test]
    fn helpers_are_named_once() {
        assert_eq!(subject(&["node", "conhost", "node"]).helper_names(), "node × 2, conhost");
        assert_eq!(subject(&["a", "b", "c", "d", "e", "f", "g", "h"]).helper_names(), "a, b, c, d, e, f, 2 more");
        assert_eq!(subject(&[]).helper_names(), "");
    }

    #[test]
    fn ended_processes_stay_hidden_for_a_moment() {
        let mut panel = Panel::default();
        panel.gone.insert(7, 100.0);
        panel.paused_here.insert(8, true);
        panel.keep(&HashSet::from([7, 8]), 104.0);
        assert!(panel.gone(7) && panel.paused_here(8) == Some(true));
        // still listed after ten seconds: it did not end
        panel.keep(&HashSet::from([7]), 111.0);
        assert!(!panel.gone(7) && panel.paused_here(8).is_none());
    }

    #[test]
    fn a_stranger_with_the_same_number_is_left_alone() {
        let mut panel = Panel::default();
        let own = std::process::id();
        let touched = std::cell::Cell::new(0);
        let stranger = [Member { started: 1000.0, ..member(own, "pulse") }];
        let worked = panel.each(&stranger, 5.0, "done".to_owned(), |_| {
            touched.set(touched.get() + 1);
            Ok(())
        });
        assert_eq!((worked, touched.get()), (vec![own], 0));
        let itself = [Member { started: proc::started_unix(own).unwrap(), ..member(own, "pulse") }];
        let worked = panel.each(&itself, 5.0, "done".to_owned(), |_| Err("no".to_owned()));
        assert!(worked.is_empty());
        assert_eq!(panel.said, Some((false, "no".to_owned(), 5.0)));
    }
}
