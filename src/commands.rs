//! "Send a command": everything that can be sent to a running program, in one list, like the signals
//! in the task managers of Linux. Each line says what it is called there; what does not fit the
//! program is grey and says why.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{pos2, vec2, Align2, Color32, Context, CursorIcon, FontId, Key, Modifiers, Rect, Sense, Ui};

use crate::icons::{self, Icon};
use crate::program_panel::Subject;
use crate::shell::Popup;
use crate::sources::command::{self, OnWindow, Reach, Signal};
use crate::sources::proc::{Details, Priority};
use crate::theme::*;
use crate::widgets::*;
use crate::{appicon, zoom};

/// How many processors it may use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Share {
    One,
    Half,
    All,
}

impl Share {
    /// The processors as bits, out of those the PC has.
    pub fn of(self, system: usize) -> usize {
        let count = system.count_ones();
        let wanted = match self {
            Share::One => 1,
            Share::Half => count.div_ceil(2),
            Share::All => count,
        };
        let bits = (0..usize::BITS).filter(|bit| system >> bit & 1 == 1).take(wanted.max(1) as usize);
        bits.fold(0, |mask, bit| mask | 1 << bit)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Send {
    Close,
    Terminal(Signal),
    End,
    EndTree,
    Restart,
    RestartAsAdministrator,
    Pause,
    Resume,
    /// Seconds.
    PauseFor(u64),
    Answer,
    CommandLine,
    File,
    LookUp,
    Priority(Priority),
    Efficiency(bool),
    Processors(Share),
    Drive(u32),
    GiveBack,
    Memory(u32),
    Window(OnWindow),
    Mute(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    End,
    Pause,
    Ask,
    Processor,
    Drive,
    Memory,
    Window,
    Sound,
}

impl Group {
    const ALL: [Group; 8] = [Group::End, Group::Pause, Group::Ask, Group::Processor, Group::Drive, Group::Memory, Group::Window, Group::Sound];

    fn title(self) -> &'static str {
        match self {
            Group::End => "END IT",
            Group::Pause => "PAUSE IT",
            Group::Ask => "ASK ABOUT IT",
            Group::Processor => "PROCESSOR",
            Group::Drive => "DRIVE",
            Group::Memory => "MEMORY",
            Group::Window => "ITS WINDOW",
            Group::Sound => "ITS SOUND",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Group::End => RED,
            Group::Pause => AMBER,
            Group::Ask => GREEN,
            Group::Processor => BLUE,
            Group::Drive => ORANGE,
            Group::Memory => PURPLE,
            Group::Window => CYAN,
            Group::Sound => PINK,
        }
    }

    /// The groups side by side, so that the columns are about equally high.
    fn columns(count: usize) -> Vec<Vec<Group>> {
        use Group::*;
        match count {
            3.. => vec![vec![End, Pause, Ask], vec![Processor, Drive, Memory], vec![Window, Sound]],
            2 => vec![vec![End, Pause, Processor], vec![Window, Sound, Drive, Memory, Ask]],
            _ => vec![Self::ALL.to_vec()],
        }
    }
}

struct Command {
    what: Send,
    group: Group,
    icon: Icon,
    title: &'static str,
    /// What it is called on Linux; empty when it has no name there.
    linux: &'static str,
    text: &'static str,
}

const fn command(what: Send, group: Group, icon: Icon, title: &'static str, linux: &'static str, text: &'static str) -> Command {
    Command { what, group, icon, title, linux, text }
}

const LIST: &[Command] = &[
    command(Send::Close, Group::End, Icon::Windows, "Ask it to close", "SIGTERM 15", "Like the X of its window: it can save first and may ask you."),
    command(
        Send::Terminal(Signal::Interrupt),
        Group::End,
        Icon::Bolt,
        "Interrupt it, Ctrl+C",
        "SIGINT 2",
        "As if you pressed Ctrl+C in its terminal. Many trainings save their state then. Every program in that terminal gets it.",
    ),
    command(
        Send::Terminal(Signal::Break),
        Group::End,
        Icon::Bolt,
        "Break it off, Ctrl+Break",
        "SIGQUIT 3",
        "Stronger than Ctrl+C: nearly every program in that terminal ends at once.",
    ),
    command(
        Send::Terminal(Signal::Hangup),
        Group::End,
        Icon::Close,
        "Close its terminal",
        "SIGHUP 1",
        "Closes the window of its terminal. The programs in it get a few seconds to finish.",
    ),
    command(Send::End, Group::End, Icon::Close, "End it now", "SIGKILL 9", "It stops at once. What it has not saved is lost."),
    command(Send::EndTree, Group::End, Icon::List, "End it and what it started", "kill -9 -group", "Also ends the other programs it has started. What they have not saved is lost."),
    command(
        Send::Restart,
        Group::End,
        Icon::Refresh,
        "Restart it",
        "",
        "Ends it and starts it again with the same words in the same folder. One with a window is asked to close first, one without is ended at once.",
    ),
    command(
        Send::RestartAsAdministrator,
        Group::End,
        Icon::Shield,
        "Restart it as administrator",
        "sudo",
        "Like \"Restart it\", but with administrator rights. Windows asks you first.",
    ),
    command(
        Send::Pause,
        Group::Pause,
        Icon::Pause,
        "Pause it",
        "SIGSTOP 19",
        "Freezes it: no more processor and graphics load, its memory stays taken. Its window does not react until it goes on.",
    ),
    command(Send::Resume, Group::Pause, Icon::Play, "Let it go on", "SIGCONT 18", "It goes on where it stopped."),
    command(Send::PauseFor(60), Group::Pause, Icon::Clock, "Pause it for 1 minute", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::PauseFor(600), Group::Pause, Icon::Clock, "Pause it for 10 minutes", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::PauseFor(3600), Group::Pause, Icon::Clock, "Pause it for 1 hour", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::Answer, Group::Ask, Icon::Bell, "Does it answer?", "kill -0", "Asks its window for a sign of life and tells how long that took."),
    command(Send::CommandLine, Group::Ask, Icon::Doc, "Copy its command line", "ps -o args", "The words it was started with, to paste them somewhere."),
    command(Send::File, Group::Ask, Icon::Folder, "Show its file", "which", "Opens the folder in which its program file lies."),
    command(Send::LookUp, Group::Ask, Icon::Search, "Look it up online", "", "Searches the web for the name of the file."),
    command(
        Send::Priority(Priority::High),
        Group::Processor,
        Icon::Gauge,
        "High priority",
        "nice -10",
        "It goes before nearly everything. The PC can feel slow while it is busy.",
    ),
    command(Send::Priority(Priority::Above), Group::Processor, Icon::Gauge, "Raised priority", "nice -5", "It goes before normal programs."),
    command(Send::Priority(Priority::Normal), Group::Processor, Icon::Gauge, "Normal priority", "nice 0", "What Windows gives every program."),
    command(
        Send::Priority(Priority::Below),
        Group::Processor,
        Icon::Gauge,
        "Low priority",
        "nice 10",
        "It steps back behind normal programs. Good for long jobs while you work.",
    ),
    command(Send::Priority(Priority::Idle), Group::Processor, Icon::Gauge, "Lowest priority", "nice 19", "It works only when nothing else wants the processor."),
    command(Send::Efficiency(true), Group::Processor, Icon::Moon, "Efficiency mode", "", "Low clocks: cooler and quieter, but slower."),
    command(Send::Efficiency(false), Group::Processor, Icon::Bolt, "Full speed", "", "Takes the efficiency mode away."),
    command(Send::Processors(Share::One), Group::Processor, Icon::Chip, "Only one processor", "taskset 1", "All its work shares one processor. The others stay free."),
    command(Send::Processors(Share::Half), Group::Processor, Icon::Chip, "Half of the processors", "taskset", "The other half stays free for the rest of the PC."),
    command(Send::Processors(Share::All), Group::Processor, Icon::Chip, "All processors", "taskset", "It may use every processor, as usual."),
    command(Send::Drive(2), Group::Drive, Icon::Disk, "Normal turn at the drive", "ionice -c 2", "It reads and writes like every other program."),
    command(Send::Drive(1), Group::Drive, Icon::Disk, "Others go first at the drive", "ionice -n 7", "Its reading and writing waits while other programs need the drive."),
    command(
        Send::Drive(0),
        Group::Drive,
        Icon::Disk,
        "Last at the drive",
        "ionice -c 3",
        "It reads and writes like a background task: only when nobody else needs the drive.",
    ),
    command(
        Send::GiveBack,
        Group::Memory,
        Icon::Ram,
        "Give back unused memory",
        "",
        "Takes what it does not use at the moment out of the RAM. What it needs again comes back by itself.",
    ),
    command(
        Send::Memory(1),
        Group::Memory,
        Icon::Ram,
        "Its memory goes first",
        "",
        "When the RAM gets short, Windows moves the memory of this program into the page file first.",
    ),
    command(Send::Memory(5), Group::Memory, Icon::Ram, "Its memory stays as usual", "", "Windows treats its memory like that of every program."),
    command(Send::Window(OnWindow::Front), Group::Window, Icon::Windows, "Bring it to the front", "", "Its window comes up, also when it was minimised."),
    command(Send::Window(OnWindow::Minimise), Group::Window, Icon::Windows, "Minimise it", "", "Only its button in the task bar stays."),
    command(Send::Window(OnWindow::Maximise), Group::Window, Icon::Expand, "Maximise it", "", "Its window fills the screen."),
    command(Send::Window(OnWindow::Restore), Group::Window, Icon::Windows, "Back to its normal size", "", "Neither minimised nor maximised."),
    command(
        Send::Window(OnWindow::Middle),
        Group::Window,
        Icon::Windows,
        "Into the middle of the screen",
        "",
        "Helps when a window lies outside the screen. One that is too large gets smaller.",
    ),
    command(Send::Window(OnWindow::NextScreen), Group::Window, Icon::Windows, "To the next screen", "", "Moves its window to the screen to the right, from the last one to the first."),
    command(Send::Window(OnWindow::Top(true)), Group::Window, Icon::Tray, "Always on top", "", "Its window stays above the others."),
    command(Send::Window(OnWindow::Top(false)), Group::Window, Icon::Tray, "Not on top any more", "", "Other windows may cover it again."),
    command(Send::Window(OnWindow::SeeThrough(true)), Group::Window, Icon::Dot, "Make it see-through", "", "You can read what lies behind its window."),
    command(Send::Window(OnWindow::SeeThrough(false)), Group::Window, Icon::Dot, "Make it solid again", "", "Takes the see-through look away."),
    command(
        Send::Window(OnWindow::Hide),
        Group::Window,
        Icon::Moon,
        "Hide its window",
        "",
        "It goes on without a window and without a button in the task bar. The window comes back with the next command, or when you close Pulse.",
    ),
    command(Send::Window(OnWindow::Show), Group::Window, Icon::Windows, "Show the hidden window", "", "Brings back what was hidden here."),
    command(Send::Window(OnWindow::Redraw), Group::Window, Icon::Refresh, "Draw it anew", "SIGWINCH 28", "Helps when parts of its window stay blank."),
    command(Send::Window(OnWindow::Blink), Group::Window, Icon::Bell, "Blink", "", "Its window and its button in the task bar blink, so you can find it."),
    command(Send::Mute(true), Group::Sound, Icon::Block, "Mute it", "", "Like the volume mixer of Windows. Windows remembers it for this program."),
    command(Send::Mute(false), Group::Sound, Icon::Bell, "Sound on again", "", "It can be heard again."),
];

/// Signals of Linux that Windows has no counterpart for.
const ONLY_THERE: [&str; 21] = [
    "ILL", "TRAP", "ABRT", "BUS", "FPE", "USR1", "SEGV", "USR2", "PIPE", "ALRM", "STKFLT", "CHLD", "TSTP", "TTIN", "TTOU", "URG", "XCPU", "XFSZ", "VTALRM", "PROF", "SYS",
];

/// What is known about the program while the list is open.
pub struct Known<'a> {
    pub subject: &'a Subject,
    pub details: &'a Details,
    /// The details have been read.
    pub ready: bool,
}

/// It ends something for good and asks for a second click.
fn is_grave(what: Send) -> bool {
    matches!(what, Send::Terminal(_) | Send::End | Send::EndTree | Send::Restart | Send::RestartAsAdministrator)
}

/// Afterwards there is nothing more to choose here, or something else has come to the front.
fn is_last(what: Send) -> bool {
    matches!(what, Send::End | Send::EndTree | Send::File | Send::LookUp | Send::Window(OnWindow::Front) | Send::RestartAsAdministrator)
}

/// In a word or two why it cannot be sent now.
fn blocked(what: Send, known: &Known, reach: &Reach) -> Option<&'static str> {
    let d = known.details;
    let looks_only = matches!(what, Send::Answer | Send::CommandLine | Send::File | Send::LookUp);
    let changes_process = !looks_only && !matches!(what, Send::Window(_) | Send::Mute(_) | Send::Close);
    if !known.ready && !looks_only {
        return Some("reading…");
    }
    if d.refused.is_some() && changes_process {
        return Some("part of Windows");
    }
    let no = |blocked: bool, why: &'static str| blocked.then_some(why);
    let about_window = match what {
        Send::Window(OnWindow::Show) => no(reach.hidden == 0, "nothing hidden"),
        Send::Close | Send::Window(_) => no(reach.windows == 0, "no window"),
        _ => None,
    };
    if about_window.is_some() {
        return about_window;
    }
    if d.locked && !looks_only && !matches!(what, Send::Mute(_)) {
        return Some("needs administrator");
    }
    match what {
        Send::Terminal(_) => no(!reach.terminal, "no terminal"),
        Send::EndTree => no(known.subject.helpers.is_empty(), "started nothing"),
        Send::Resume => no(!known.subject.paused(), "not paused"),
        Send::File | Send::Restart | Send::RestartAsAdministrator => no(d.path.is_empty(), "file unknown"),
        Send::CommandLine => no(d.command_line.is_empty(), "not known"),
        Send::Efficiency(_) => no(d.efficiency.is_none(), "not offered"),
        Send::Processors(_) => no(d.affinity.is_none_or(|(mask, _)| mask == 0), "not offered"),
        Send::Window(OnWindow::NextScreen) => no(reach.screens < 2, "one screen"),
        Send::Mute(_) => no(reach.muted.is_none(), "makes no sound"),
        _ => None,
    }
}

/// It is like that already.
fn holds(what: Send, known: &Known, reach: &Reach) -> bool {
    let d = known.details;
    match what {
        Send::Pause => known.subject.paused(),
        Send::Priority(level) => d.priority == Some(level),
        Send::Efficiency(true) => d.efficiency == Some(true),
        Send::Processors(share) => d.affinity.is_some_and(|(mask, system)| mask == share.of(system)),
        Send::Drive(level) => reach.drive == Some(level),
        Send::Memory(level) => reach.memory == Some(level),
        Send::Window(OnWindow::Top(true)) => reach.on_top,
        Send::Window(OnWindow::SeeThrough(true)) => reach.see_through,
        Send::Mute(true) => reach.muted == Some(true),
        _ => false,
    }
}

/// The entries with all these letters, in the order of the list; a signal is also found by its
/// number and without "SIG".
fn matching(search: &str) -> Vec<&'static Command> {
    let words: Vec<String> = search.to_lowercase().split_whitespace().map(str::to_owned).collect();
    let fits = |entry: &Command| {
        let names = format!("{} {} {}", entry.title, entry.linux, entry.group.title()).to_lowercase();
        words.iter().all(|word| match word.parse::<u32>() {
            Ok(_) => entry.linux.starts_with("SIG") && entry.linux.ends_with(&format!(" {word}")),
            Err(_) => names.contains(word.as_str()) || (word.len() > 3 && entry.text.to_lowercase().contains(word.as_str())),
        })
    };
    let mut list: Vec<&Command> = LIST.iter().filter(|entry| fits(entry)).collect();
    // what begins with the letters comes before what only contains them
    let first = words.first().cloned().unwrap_or_default();
    list.sort_by_key(|entry| {
        let title = entry.title.to_lowercase();
        let signal = entry.linux.to_lowercase();
        !(title.split_whitespace().any(|word| word.starts_with(&first)) || signal.trim_start_matches("sig").starts_with(&first))
    });
    list
}

#[derive(Default)]
struct Looked {
    pids: Vec<u32>,
    reach: Option<Reach>,
    reading: bool,
    asked: f64,
}

/// The list while it is open.
#[derive(Default)]
pub struct Sheet {
    popup: Popup,
    search: String,
    /// The line the arrow keys are on.
    at: Option<usize>,
    /// The command that waits for a second click, and until when.
    sure: Option<(Send, f64)>,
    looked: Arc<Mutex<Looked>>,
    /// Just opened: the search field takes the keys.
    fresh: bool,
}

const ROW: f32 = 23.0;
const HEADING: f32 = 27.0;
const COLUMN: f32 = 276.0;
const GAP: f32 = 14.0;
const HEAD: f32 = 34.0;
const FOOT: f32 = 46.0;
/// How long a second click counts.
const SURE_S: f64 = 4.0;
const READ_EVERY_S: f64 = 2.0;

impl Sheet {
    pub fn open(&mut self, ctx: &Context) {
        self.popup.close();
        self.popup.open(ctx);
        self.search.clear();
        self.at = None;
        self.sure = None;
        self.fresh = true;
        if let Ok(mut looked) = self.looked.lock() {
            looked.pids.clear();
        }
        ctx.request_repaint();
    }

    pub fn close(&mut self) {
        self.popup.close();
    }

    pub fn is_open(&self) -> bool {
        self.popup.is_open()
    }

    /// Something was changed: how it is now is read again.
    pub fn read_again(&self) {
        if let Ok(mut looked) = self.looked.lock() {
            looked.asked = 0.0;
        }
    }

    /// What the commands can reach; read beside the window.
    fn look(&self, ctx: &Context, pids: &[u32]) -> Option<Reach> {
        let now = ctx.input(|i| i.time);
        let mut looked = self.looked.lock().ok()?;
        if looked.pids != pids {
            *looked = Looked { pids: pids.to_vec(), reading: looked.reading, asked: f64::NEG_INFINITY, reach: None };
        }
        if !looked.reading && now - looked.asked > READ_EVERY_S {
            looked.reading = true;
            looked.asked = now;
            let (slot, ctx, pids) = (Arc::clone(&self.looked), ctx.clone(), pids.to_vec());
            let started = std::thread::Builder::new().name("commands".to_owned()).spawn(move || {
                let reach = command::reach(&pids);
                if let Ok(mut looked) = slot.lock() {
                    looked.reading = false;
                    if looked.pids == pids {
                        looked.reach = Some(reach);
                    }
                }
                ctx.request_repaint();
            });
            if started.is_err() {
                looked.reading = false;
            }
        }
        ctx.request_repaint_after(Duration::from_secs_f64(READ_EVERY_S));
        looked.reach.clone()
    }

    /// Draws the list and returns the command that was sent. `said` is how the last one went,
    /// `busy` what is being done.
    pub fn show(&mut self, ctx: &Context, known: &Known, said: Option<(bool, &str)>, busy: Option<&str>) -> Option<Send> {
        if !self.popup.is_open() {
            return None;
        }
        let pids: Vec<u32> = known.subject.members.iter().map(|m| m.pid).collect();
        let reach = self.look(ctx, &pids);
        let reading = Known { subject: known.subject, details: known.details, ready: known.ready && reach.is_some() };
        let reach = reach.unwrap_or_default();
        let columns = (((ctx.screen_rect().width() - 80.0 - 36.0 + GAP) / (COLUMN + GAP)) as usize).clamp(1, 3);
        let layout = Group::columns(columns);
        let height_of = |groups: &Vec<Group>| groups.iter().map(|group| HEADING + ROW * LIST.iter().filter(|c| c.group == *group).count() as f32).sum::<f32>();
        let list_height = layout.iter().map(height_of).fold(0.0, f32::max);
        let most = vec2(columns as f32 * (COLUMN + GAP) - GAP, 14.0 + HEAD + 8.0 + list_height + 8.0 + FOOT);
        let mut popup = std::mem::take(&mut self.popup);
        let mut sent = None;
        popup.show(ctx, "send_command", most, false, |ui| {
            sent = self.content(ui, &reading, &reach, &layout, said, busy);
        });
        self.popup = popup;
        if sent.is_some_and(is_last) {
            self.popup.close();
        }
        sent
    }

    fn content(&mut self, ui: &mut Ui, known: &Known, reach: &Reach, layout: &[Vec<Group>], said: Option<(bool, &str)>, busy: Option<&str>) -> Option<Send> {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.head(ui, known);
        ui.add_space(8.0);
        let now = ui.input(|i| i.time);
        self.sure = self.sure.filter(|(_, until)| now < *until);
        let searching = !self.search.trim().is_empty();
        // the lines from top to bottom, column by column: the order of the arrow keys
        let lines: Vec<&'static Command> = if searching {
            matching(&self.search)
        } else {
            layout.iter().flatten().flat_map(|group| LIST.iter().filter(move |c| c.group == *group)).collect()
        };
        let free = |line: usize| lines.get(line).is_some_and(|c| blocked(c.what, known, reach).is_none());
        let pressed = |key: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let mut keyed = false;
        if searching && !self.at.is_some_and(free) {
            self.at = (0..lines.len()).find(|line| free(*line));
        }
        if pressed(Key::ArrowDown) {
            self.at = (self.at.map_or(0, |at| at + 1)..lines.len()).find(|line| free(*line)).or(self.at);
            keyed = true;
        }
        if pressed(Key::ArrowUp) {
            self.at = (0..self.at.unwrap_or(0)).rev().find(|line| free(*line)).or(self.at);
            keyed = true;
        }
        let mut chosen = pressed(Key::Enter).then_some(self.at).flatten().filter(|at| free(*at));

        let height = (ui.available_height() - FOOT - 8.0).max(60.0);
        let mut near = None;
        if lines.is_empty() {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            let name = self.search.trim().to_uppercase();
            let name = name.strip_prefix("SIG").unwrap_or(&name);
            let words = if ONLY_THERE.contains(&name) {
                format!("Windows has nothing like SIG{name}: its programs cannot be sent that signal.")
            } else {
                "No command has these letters.".to_owned()
            };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, words, FontId::proportional(12.0), MUTED());
        } else {
            zoom::scroll(ui, "send_command_list", height, |ui| {
                let width = ui.available_width();
                let top = ui.cursor().min;
                if searching {
                    let (area, _) = ui.allocate_exact_size(vec2(width, ROW * lines.len() as f32), Sense::hover());
                    for (line, entry) in lines.iter().enumerate() {
                        let rect = Rect::from_min_size(area.min + vec2(0.0, line as f32 * ROW), vec2(width, ROW - 1.0));
                        self.line(ui, rect, line, entry, known, reach, true, &mut near, &mut chosen);
                    }
                    return;
                }
                let column = (width - GAP * (layout.len() as f32 - 1.0)) / layout.len() as f32;
                let mut line = 0;
                let mut lowest = top.y;
                for (i, groups) in layout.iter().enumerate() {
                    let left = top.x + i as f32 * (column + GAP);
                    let mut y = top.y;
                    for group in groups {
                        heading(ui, Rect::from_min_size(pos2(left, y), vec2(column, HEADING)), *group);
                        y += HEADING;
                        for entry in LIST.iter().filter(|c| c.group == *group) {
                            let rect = Rect::from_min_size(pos2(left, y), vec2(column, ROW - 1.0));
                            self.line(ui, rect, line, entry, known, reach, false, &mut near, &mut chosen);
                            if keyed && self.at == Some(line) {
                                ui.scroll_to_rect(rect, None);
                            }
                            line += 1;
                            y += ROW;
                        }
                    }
                    lowest = lowest.max(y);
                }
                ui.allocate_exact_size(vec2(width, lowest - top.y), Sense::hover());
            });
        }
        ui.add_space(8.0);
        let shown = near.or(self.at).and_then(|line| lines.get(line)).copied();
        foot(ui, shown, known, said.filter(|_| near.is_none()), busy);

        let what = lines.get(chosen?)?.what;
        if is_grave(what) && self.sure.is_none_or(|(waiting, _)| waiting != what) {
            self.sure = Some((what, now + SURE_S));
            ui.ctx().request_repaint_after(Duration::from_secs_f64(SURE_S + 0.05));
            return None;
        }
        self.sure = None;
        Some(what)
    }

    fn head(&mut self, ui: &mut Ui, known: &Known) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEAD), Sense::hover());
        let name = known.subject.entry.name.as_str();
        let badge = Rect::from_min_size(rect.min + vec2(0.0, 1.0), vec2(32.0, 32.0));
        appicon::draw_large(ui, badge, &known.details.path, name, Color32::WHITE);
        let field_w = (rect.width() * 0.36).clamp(120.0, 230.0);
        let left = badge.right() + 10.0;
        let room = rect.right() - field_w - 14.0 - left;
        let painter = ui.painter();
        let ways = [format!("Send a command to {name}"), format!("Send to {name}"), name.to_owned()];
        let (title, font) = fit_text(painter, best_wording(painter, &ways, 16.0, room), 16.0, 12.0, room, TEXT());
        painter.text(pos2(left, rect.top() + 9.0), Align2::LEFT_CENTER, title, font, TEXT());
        let count = known.subject.members.len();
        let words = if count > 1 { format!("goes to all {count} processes of this name") } else { format!("process {}", known.subject.entry.pid) };
        let (words, font) = fit_text(painter, &words, 10.5, 9.0, room, MUTED());
        painter.text(pos2(left, rect.top() + 26.0), Align2::LEFT_CENTER, words, font, MUTED());
        let at = Rect::from_min_size(pos2(rect.right() - field_w, rect.top() + 4.0), vec2(field_w, 24.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
        let field = search_field(&mut child, &mut self.search, "Search, or a signal: kill, 15", field_w);
        if std::mem::take(&mut self.fresh) {
            field.request_focus();
        }
        if field.changed() {
            self.at = None;
            self.sure = None;
        }
        // Enter sends the line that is marked; the field keeps the keys for the next one
        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            field.request_focus();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn line(
        &self,
        ui: &Ui,
        rect: Rect,
        line: usize,
        entry: &Command,
        known: &Known,
        reach: &Reach,
        explained: bool,
        near: &mut Option<usize>,
        chosen: &mut Option<usize>,
    ) {
        let why = blocked(entry.what, known, reach);
        let sure = self.sure.is_some_and(|(waiting, _)| waiting == entry.what);
        let grave = is_grave(entry.what);
        let color = if grave && entry.group == Group::End { RED } else { entry.group.color() };
        let sense = if why.is_some() { Sense::hover() } else { Sense::click() };
        let response = named(ui.interact(rect, ui.id().with(("command", entry.title)), sense), entry.title);
        let pointed = response.hovered();
        if pointed {
            *near = Some(line);
        }
        if why.is_none() && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *chosen = Some(line);
        }
        let painter = ui.painter();
        if sure {
            painter.rect_filled(rect, 6.0, RED.gamma_multiply(0.24));
            painter.rect_stroke(rect, 6.0, stroke(1.0, RED), egui::StrokeKind::Inside);
        } else if why.is_none() && (pointed || self.at == Some(line)) {
            painter.rect_filled(rect, 6.0, color.gamma_multiply(0.16));
            if self.at == Some(line) {
                painter.rect_stroke(rect, 6.0, stroke(1.0, color.gamma_multiply(0.7)), egui::StrokeKind::Inside);
            }
        }
        let y = rect.center().y;
        let at = Rect::from_center_size(pos2(rect.left() + 13.0, y), vec2(12.0, 12.0));
        let now = why.is_none() && holds(entry.what, known, reach);
        let ink = if why.is_some() { DIM() } else { TEXT() };
        let (icon, tint) = if now { (Icon::Check, GREEN) } else { (entry.icon, if why.is_some() { DIM() } else { color }) };
        icons::draw(painter, at, icon, tint);
        let (note, font) = match why {
            Some(why) => (why, FontId::proportional(9.5)),
            None if now => ("now", FontId::proportional(9.5)),
            None => (entry.linux, FontId::monospace(9.5)),
        };
        let right = rect.right() - 7.0;
        let note_w = if note.is_empty() { 0.0 } else { painter.text(pos2(right, y), Align2::RIGHT_CENTER, note, font, if now { GREEN } else { DIM() }).width() + 8.0 };
        let left = rect.left() + 25.0;
        let words = if sure { format!("Click again: {}", entry.title) } else { entry.title.to_owned() };
        let title_room = if explained { 210.0 } else { right - note_w - left };
        let (words, font) = fit_text(painter, &words, 12.0, 9.5, title_room, ink);
        painter.text(pos2(left, y), Align2::LEFT_CENTER, words, font, ink);
        if explained {
            let from = left + 218.0;
            if right - note_w - from > 60.0 {
                let (text, font) = fit_text(painter, entry.text, 10.5, 10.0, right - note_w - from, MUTED());
                painter.text(pos2(from, y), Align2::LEFT_CENTER, text, font, if why.is_some() { DIM() } else { MUTED() });
            }
        }
    }
}

fn heading(ui: &Ui, rect: Rect, group: Group) {
    let painter = ui.painter();
    let y = rect.bottom() - 10.0;
    painter.circle_filled(pos2(rect.left() + 13.0, y), 2.5, group.color());
    let end = painter.text(pos2(rect.left() + 25.0, y), Align2::LEFT_CENTER, group.title(), FontId::proportional(9.5), MUTED()).right();
    painter.hline(end + 8.0..=rect.right() - 6.0, y, stroke(1.0, CARD_BORDER()));
}

/// What the line under the mouse does; otherwise how the last command went.
fn foot(ui: &mut Ui, entry: Option<&Command>, known: &Known, said: Option<(bool, &str)>, busy: Option<&str>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOT), Sense::hover());
    let (icon, color, text): (Icon, Color32, String) = match (busy, said, entry) {
        (Some(busy), ..) => (Icon::Refresh, accent(), busy.to_owned()),
        (_, Some((true, words)), _) => (Icon::Check, GREEN, words.to_owned()),
        (_, Some((false, words)), _) => (Icon::Warn, AMBER, words.to_owned()),
        (_, _, Some(entry)) => {
            let text = match entry.what {
                Send::EndTree if !known.subject.helpers.is_empty() => format!("Also ends {}. What they have not saved is lost.", known.subject.helper_names()),
                Send::File if !known.details.path.is_empty() => format!("Opens the folder of {}", known.details.path),
                _ => entry.text.to_owned(),
            };
            (entry.icon, entry.group.color(), text)
        }
        _ => (Icon::Info, accent(), "Point at a command to read what it does. The names on the right are those of Linux. What does not fit this program is grey.".to_owned()),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, color.gamma_multiply(0.1));
    painter.rect_stroke(rect, 8.0, stroke(1.0, color.gamma_multiply(0.35)), egui::StrokeKind::Inside);
    icons::draw(painter, Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(15.0, 15.0)), icon, color);
    let room = rect.width() - 46.0;
    let mut job = egui::text::LayoutJob::simple(text, FontId::proportional(11.0), TEXT(), room);
    job.wrap.max_rows = 2;
    let galley = painter.layout_job(job);
    painter.galley(pos2(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0), galley, TEXT());
}

/// The words when it worked.
pub fn done(what: Send, name: &str) -> String {
    match what {
        Send::Terminal(Signal::Interrupt) => format!("{name} was sent Ctrl+C."),
        Send::Terminal(Signal::Break) => format!("{name} was sent Ctrl+Break."),
        Send::Terminal(Signal::Hangup) => format!("The terminal of {name} was closed."),
        Send::Restart => format!("{name} was started again."),
        Send::RestartAsAdministrator => format!("{name} was started again as administrator."),
        Send::Drive(0) => format!("{name} now waits for everybody else at the drive."),
        Send::Drive(1) => format!("{name} now lets others go first at the drive."),
        Send::Drive(_) => format!("{name} has its normal turn at the drive again."),
        Send::Memory(1) => format!("When the RAM gets short, the memory of {name} goes first."),
        Send::Memory(_) => format!("The memory of {name} is treated as usual again."),
        Send::Mute(true) => format!("{name} is muted."),
        Send::Mute(false) => format!("{name} can be heard again."),
        Send::Window(OnWindow::Front) => format!("{name} is in front."),
        Send::Window(OnWindow::Minimise) => format!("{name} is minimised."),
        Send::Window(OnWindow::Maximise) => format!("{name} is maximised."),
        Send::Window(OnWindow::Restore) => format!("{name} has its normal size again."),
        Send::Window(OnWindow::Top(true)) => format!("{name} stays above the other windows."),
        Send::Window(OnWindow::Top(false)) => format!("Other windows may cover {name} again."),
        Send::Window(OnWindow::Hide) => format!("{name} goes on without a window. \"Show the hidden window\" brings it back."),
        Send::Window(OnWindow::Show) => format!("The window of {name} is back."),
        Send::Window(OnWindow::SeeThrough(true)) => format!("You can look through {name} now."),
        Send::Window(OnWindow::SeeThrough(false)) => format!("{name} is solid again."),
        Send::Window(OnWindow::Middle) => format!("{name} is in the middle of its screen."),
        Send::Window(OnWindow::NextScreen) => format!("{name} is on the next screen."),
        Send::Window(OnWindow::Redraw) => format!("{name} was told to draw its window anew."),
        Send::Window(OnWindow::Blink) => format!("{name} blinks in the task bar."),
        _ => format!("Sent to {name}."),
    }
}

/// How many commands there are.
pub fn count() -> usize {
    LIST.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(search: &str) -> Vec<&'static str> {
        matching(search).iter().map(|c| c.title).collect()
    }

    #[test]
    fn every_command_stands_there_once() {
        for (i, entry) in LIST.iter().enumerate() {
            assert!(!LIST[..i].iter().any(|other| other.title == entry.title || other.what == entry.what), "{} twice", entry.title);
            assert!(entry.title.len() <= 31, "{} is too long", entry.title);
            assert!(entry.text.ends_with('.') && entry.text.len() < 160, "{}", entry.title);
        }
        assert!(count() >= 40);
        for columns in 1..=3 {
            let mut groups: Vec<Group> = Group::columns(columns).concat();
            assert_eq!(groups.len(), Group::ALL.len());
            groups.retain(|group| !Group::ALL.contains(group));
            assert!(groups.is_empty());
        }
    }

    #[test]
    fn signals_are_found_by_name_and_number() {
        assert_eq!(found("9"), ["End it now"]);
        assert_eq!(found("15"), ["Ask it to close"]);
        assert_eq!(found("sigterm"), ["Ask it to close"]);
        assert_eq!(found("STOP")[0], "Pause it");
        assert_eq!(found("cont")[0], "Let it go on");
        assert_eq!(found("hup"), ["Close its terminal"]);
        assert_eq!(found("mute")[0], "Mute it");
        assert_eq!(found("priority").len(), 5);
        assert!(found("usr1").is_empty() && ONLY_THERE.contains(&"USR1"));
        assert_eq!(found("").len(), LIST.len());
    }

    #[test]
    fn processors_are_shared_out() {
        assert_eq!(Share::One.of(0b1111_1111), 0b1);
        assert_eq!(Share::Half.of(0b1111_1111), 0b1111);
        assert_eq!(Share::All.of(0b1111_1111), 0b1111_1111);
        assert_eq!(Share::Half.of(0b1010_1010), 0b1010);
        assert_eq!(Share::Half.of(0b1), 0b1);
    }
}
