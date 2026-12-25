//! "Send a command": everything that can be sent to a running program, in one list, like the signals
//! in the task managers of Linux. Each line says what it is called there; what does not fit the
//! program is grey and says why.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{pos2, vec2, Align2, Color32, Context, CursorIcon, FontId, Key, Modifiers, Rect, Sense, Ui};

use crate::icons::{self, Icon};
use crate::program_panel::Subject;
use crate::shell::Popup;
use crate::sources::command::{self as reaching, Reach};
#[cfg(windows)]
use crate::sources::command::{OnWindow, Signal};
use crate::sources::proc::{Details, Priority};
use crate::theme::*;
use crate::widgets::*;
use crate::{appicon, zoom};

/// What there is to send, which differs from system to system.
#[cfg_attr(windows, path = "commands/windows.rs")]
#[cfg_attr(not(windows), path = "commands/linux.rs")]
mod list;

use list::{HINT, LIST, LOCKED, ONLY_THERE, PROTECTED};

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
    /// Through the terminal it sits in.
    #[cfg(windows)]
    Terminal(Signal),
    /// One of the signals of the kernel, by number.
    #[cfg(not(windows))]
    Signal(i32),
    End,
    EndTree,
    Restart,
    #[cfg(windows)]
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
    #[cfg(windows)]
    GiveBack,
    Memory(u32),
    #[cfg(windows)]
    Window(OnWindow),
    Mute(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    End,
    Pause,
    Ask,
    Processor,
    Drive,
    Memory,
    #[cfg(windows)]
    Window,
    Sound,
    #[cfg(not(windows))]
    Signal,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::End => "END IT",
            Group::Pause => "PAUSE IT",
            Group::Ask => "ASK ABOUT IT",
            Group::Processor => "PROCESSOR",
            Group::Drive => "DRIVE",
            Group::Memory => "MEMORY",
            #[cfg(windows)]
            Group::Window => "ITS WINDOW",
            Group::Sound => "ITS SOUND",
            #[cfg(not(windows))]
            Group::Signal => "ALL OTHER SIGNALS",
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
            #[cfg(windows)]
            Group::Window => CYAN,
            Group::Sound => PINK,
            #[cfg(not(windows))]
            Group::Signal => CYAN,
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

/// What is known about the program while the list is open.
pub struct Known<'a> {
    pub subject: &'a Subject,
    pub details: &'a Details,
    /// The details have been read.
    pub ready: bool,
}

/// It ends something for good and asks for a second click.
fn is_grave(what: Send) -> bool {
    matches!(what, Send::End | Send::EndTree | Send::Restart) || list::is_grave(what)
}

/// Afterwards there is nothing more to choose here, or something else has come to the front.
fn is_last(what: Send) -> bool {
    #[cfg(windows)]
    if matches!(what, Send::Window(OnWindow::Front) | Send::RestartAsAdministrator) {
        return true;
    }
    matches!(what, Send::End | Send::EndTree | Send::File | Send::LookUp)
}

/// It ends the program and starts it once more.
pub fn starts_again(what: Send) -> bool {
    #[cfg(windows)]
    if what == Send::RestartAsAdministrator {
        return true;
    }
    what == Send::Restart
}

/// In a word or two why it cannot be sent now.
fn blocked(what: Send, known: &Known, reach: &Reach) -> Option<&'static str> {
    let d = known.details;
    let looks_only = matches!(what, Send::Answer | Send::CommandLine | Send::File | Send::LookUp);
    let changes_process = !looks_only && !matches!(what, Send::Mute(_)) && !list::is_harmless(what);
    if !known.ready && !looks_only {
        return Some("reading…");
    }
    if d.refused.is_some() && changes_process {
        return Some(PROTECTED);
    }
    let special = list::blocked(what, known, reach);
    if special.is_some() {
        return special;
    }
    if d.locked && !looks_only && !matches!(what, Send::Mute(_)) {
        return Some(LOCKED);
    }
    let no = |blocked: bool, why: &'static str| blocked.then_some(why);
    match what {
        Send::EndTree => no(known.subject.helpers.is_empty(), "started nothing"),
        Send::Resume => no(!known.subject.paused(), "not paused"),
        Send::File | Send::Restart => no(d.path.is_empty(), "file unknown"),
        #[cfg(windows)]
        Send::RestartAsAdministrator => no(d.path.is_empty(), "file unknown"),
        Send::CommandLine => no(d.command_line.is_empty(), "not known"),
        Send::Efficiency(_) => no(d.efficiency.is_none(), "not offered"),
        Send::Processors(_) => no(d.affinity.is_none_or(|(mask, _)| mask == 0), "not offered"),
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
        Send::Mute(true) => reach.muted == Some(true),
        _ => list::holds(what, reach),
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
                let reach = reaching::reach(&pids);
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
        let layout = list::columns(columns);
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
        _ => (Icon::Info, accent(), HINT.to_owned()),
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
        Send::Restart => format!("{name} was started again."),
        Send::Drive(0) => format!("{name} now waits for everybody else at the drive."),
        Send::Drive(1) => format!("{name} now lets others go first at the drive."),
        Send::Drive(_) => format!("{name} has its normal turn at the drive again."),
        Send::Mute(true) => format!("{name} is muted."),
        Send::Mute(false) => format!("{name} can be heard again."),
        _ => list::done(what, name),
    }
}

/// How many commands there are.
pub fn count() -> usize {
    LIST.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_stands_there_once() {
        for (i, entry) in LIST.iter().enumerate() {
            assert!(!LIST[..i].iter().any(|other| other.title == entry.title || other.what == entry.what), "{} twice", entry.title);
            assert!(entry.title.len() <= 31, "{} is too long", entry.title);
            assert!(entry.text.ends_with('.') && entry.text.len() < 160, "{}", entry.title);
        }
        assert!(count() >= 40);
        for columns in 1..=3 {
            let mut groups: Vec<Group> = list::columns(columns).concat();
            assert_eq!(groups.len(), list::GROUPS.len());
            groups.retain(|group| !list::GROUPS.contains(group));
            assert!(groups.is_empty());
        }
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
