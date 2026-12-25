//! Programs kept off the internet: which ones, and the buttons that change it. The rules stand in
//! Windows' firewall (`sources/firewall.rs`); they are read only while somebody looks at them.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align2, Context, FontId, Rect, RichText, Sense, Ui, UiBuilder};

use crate::icons::Icon;
use crate::shell::notice;
use crate::sources::firewall::{self, Blocked, Rules};
use crate::sources::helper::Job;
use crate::sources::win;
use crate::theme::*;
use crate::widgets::*;
use crate::{appicon, zoom};

/// The rules are read again this often while they are shown, and while only their number is.
const READ_EVERY_S: f64 = 10.0;
const COUNT_EVERY_S: f64 = 120.0;
/// How long the words about the last change stay.
const SAID_S: f64 = 15.0;
const ROW_H: f32 = 42.0;

/// Takes the internet from a program with all its files, or gives it back; Windows asks once
/// first. `Err` says why it cannot be blocked at all.
pub fn change(job: &Job, ctx: &Context, files: &[&str], block: bool, after: impl FnOnce(bool) + Send + 'static) -> Result<(), &'static str> {
    let path = files.first().copied().unwrap_or("");
    let file = match files.len() {
        0 | 1 => firewall::file_name(path).to_owned(),
        n => format!("{} ({n} files)", firewall::file_name(path)),
    };
    let task = |what| [&["firewall", what], files].concat();
    if !block {
        job.start(ctx, &task("allow"), &format!("give {file} the internet back"), &format!("{file} may use the internet again."), after);
        return Ok(());
    }
    if let Some(why) = firewall::refused(path) {
        return Err(why);
    }
    let done = format!("{file} cannot reach the internet any more. {}", firewall::shared_by(path).unwrap_or_default());
    job.start(ctx, &task("block"), &format!("take the internet from {file}"), done.trim(), after);
    Ok(())
}

/// What a block does to this program, for the pointer.
pub fn block_tip(path: &str, rules: &Rules) -> String {
    let mut tip = "Windows' firewall then stops everything it sends and receives. Windows asks you first.".to_owned();
    if let Some(more) = firewall::shared_by(path) {
        tip += "\n";
        tip += more;
    }
    if rules.off {
        tip += "\nThe firewall is switched off on this PC, so a block has no effect until it is on.";
    }
    tip
}

#[derive(Default)]
struct Read {
    rules: Arc<Rules>,
    known: bool,
    reading: bool,
    asked: f64,
    /// The window for a file is open, and the file that was chosen in it.
    picking: bool,
    picked: Option<PathBuf>,
}

/// The list and what is being done to it.
#[derive(Default)]
pub struct Blocker {
    read: Arc<Mutex<Read>>,
    job: Job,
    /// How the last change went: whether it worked, the words and the time.
    said: Option<(bool, String, f64)>,
}

impl Blocker {
    /// The rules as they were a moment ago; `None` before the first reading.
    pub fn rules(&self, ctx: &Context, now: f64) -> Option<Arc<Rules>> {
        self.read_within(ctx, now, READ_EVERY_S)
    }

    /// How many programs are kept off the internet.
    pub fn count(&self, ctx: &Context, now: f64) -> usize {
        self.read_within(ctx, now, COUNT_EVERY_S).map_or(0, |rules| rules.blocked.iter().filter(|b| b.outgoing).count())
    }

    fn read_within(&self, ctx: &Context, now: f64, age: f64) -> Option<Arc<Rules>> {
        let mut read = self.read.lock().ok()?;
        if !read.reading && now - read.asked > age {
            read.asked = now;
            read.reading = true;
            let (slot, ctx) = (self.read.clone(), ctx.clone());
            let started = std::thread::Builder::new().name("firewall rules".to_owned()).spawn(move || {
                let rules = firewall::read();
                if let Ok(mut read) = slot.lock() {
                    read.rules = Arc::new(rules);
                    (read.known, read.reading) = (true, false);
                }
                ctx.request_repaint();
            });
            read.reading = started.is_ok();
        }
        read.known.then(|| read.rules.clone())
    }

    pub fn set(&mut self, ctx: &Context, path: &str, block: bool, now: f64) {
        let read = self.read.clone();
        let result = change(&self.job, ctx, &[path], block, move |_| {
            if let Ok(mut read) = read.lock() {
                read.asked = 0.0;
            }
        });
        self.said = result.err().map(|why| (false, why.to_owned(), now));
    }

    /// Lets the user choose a program file; `message` blocks it once it is there.
    fn pick(&self, ctx: &Context) {
        let Ok(mut read) = self.read.lock() else { return };
        if read.picking {
            return;
        }
        let owner = win::active_window();
        let (slot, ctx) = (self.read.clone(), ctx.clone());
        let started = std::thread::Builder::new().name("choose a program".to_owned()).spawn(move || {
            let picked = win::pick_file(owner, "Program without internet", "", &[("Programs", "*.exe"), ("All files", "*.*")]);
            if let Ok(mut read) = slot.lock() {
                (read.picking, read.picked) = (false, picked);
            }
            ctx.request_repaint();
        });
        read.picking = started.is_ok();
    }

    /// One line about the change that is under way, or how the last one went. Call it wherever a
    /// button of this list can be clicked, in every frame.
    pub fn message(&mut self, ui: &mut Ui, now: f64) {
        let picked = self.read.lock().ok().and_then(|mut read| read.picked.take());
        if let Some(path) = picked {
            self.set(ui.ctx(), &path.display().to_string(), true, now);
        }
        if let Some((worked, words)) = self.job.said() {
            self.job.forget();
            self.said = Some((worked, words, now));
        }
        if let Some(what) = self.job.running() {
            notice(ui, Icon::Shield, accent(), &format!("Waiting for Windows: {what}."));
        } else if let Some((worked, words, _)) = self.said.as_ref().filter(|(_, _, since)| now - since < SAID_S) {
            let (icon, color) = if *worked { (Icon::Check, GREEN) } else { (Icon::Warn, AMBER) };
            notice(ui, icon, color, words);
        }
    }

    /// Whether there is something to say: a list then leaves room for it.
    pub fn speaks(&self, now: f64) -> bool {
        self.job.running().is_some() || self.job.said().is_some() || self.said.as_ref().is_some_and(|(_, _, since)| now - since < SAID_S)
    }

    /// "Block internet" or "Allow internet" for one program; nothing where neither is possible.
    pub fn button(&mut self, ui: &mut Ui, path: &str, now: f64) {
        if !firewall::AVAILABLE || path.is_empty() {
            return;
        }
        let Some(rules) = self.rules(ui.ctx(), now) else { return };
        match rules.of(path) {
            Some(rule) if rule.by_pulse => {
                let tip = "Takes the block out of Windows' firewall. Windows asks you first.";
                if ghost_button(ui, Some(Icon::Globe), "Allow internet", GREEN).on_hover_text(tip).clicked() {
                    self.set(ui.ctx(), path, false, now);
                }
            }
            None if firewall::refused(path).is_none() => {
                if ghost_button(ui, Some(Icon::Block), "Block internet", ORANGE).on_hover_text(block_tip(path, &rules)).clicked() {
                    self.set(ui.ctx(), path, true, now);
                }
            }
            _ => {}
        }
    }

    /// The content of a card: every blocked program with its way back, and a button for one more.
    pub fn list(&mut self, ui: &mut Ui, now: f64) {
        let rules = self.rules(ui.ctx(), now);
        ui.spacing_mut().item_spacing.y = 6.0;
        let tip = "Choose the program file. A running program is easier to block in the Processes tab or on the Apps page of the network window.";
        if action_button(ui, Some(Icon::Block), "Block a program…", accent(), true).on_hover_text(tip).clicked() {
            self.pick(ui.ctx());
        }
        hint_line(ui, "The block stands in Windows' firewall: it also holds while Pulse is closed.");
        self.message(ui, now);
        let Some(rules) = rules else {
            ui.label(RichText::new("Reading the rules of the firewall …").size(11.0).color(DIM()));
            return;
        };
        if rules.off {
            notice(ui, Icon::Warn, AMBER, "Windows' firewall is switched off on this PC, so these blocks have no effect until it is on.");
        }
        let rows: Vec<&Blocked> = rules.blocked.iter().filter(|b| b.outgoing).collect();
        if rows.is_empty() {
            crate::tabs_processes::nothing_to_show(ui, Icon::Globe, "No program is blocked", "Every program on this PC may use the internet.");
            return;
        }
        let mut free = None;
        let height = zoom::list_height(ui, (rows.len().min(8) as f32) * (ROW_H + 4.0), 4000.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        zoom::rows(ui, "blocked_programs", ROW_H, rows.len(), height, 460.0, |ui, range| {
            for rule in &rows[range] {
                if row(ui, rule) {
                    free = Some(rule.path.clone());
                }
            }
        });
        if let Some(path) = free {
            self.set(ui.ctx(), &path, false, now);
        }
    }
}

/// Small grey words below a button.
fn hint_line(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(10.5).color(MUTED())).wrap());
}

/// Icon, name and place of a blocked program; true when it shall have the internet back.
fn row(ui: &mut Ui, rule: &Blocked) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let file = firewall::file_name(&rule.path);
    ui.painter().rect_filled(rect, 7.0, faint(4));
    let mut clicked = false;
    let right = if rule.by_pulse {
        let place = Rect::from_min_max(pos2(rect.right() - 128.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
        let mut side = ui.new_child(UiBuilder::new().max_rect(place).layout(egui::Layout::right_to_left(egui::Align::Center)));
        let button = ghost_button(&mut side, Some(Icon::Globe), "Allow again", GREEN);
        clicked = button.on_hover_text(format!("{file} may then use the internet again. Windows asks you first.")).clicked();
        side.min_rect().left()
    } else {
        let word = "not made by Pulse";
        ui.painter().text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, word, FontId::proportional(10.0), DIM()).left()
    };
    let left = rect.left() + 40.0;
    let room = (right - 10.0 - left).max(20.0);
    let (name, font) = fit_text(ui.painter(), file, 12.5, 10.5, room, TEXT());
    ui.painter().text(pos2(left, rect.top() + 14.0), Align2::LEFT_CENTER, name, font, TEXT());
    let (path, font) = fit_text(ui.painter(), &rule.path, 10.0, 9.0, room, DIM());
    ui.painter().text(pos2(left, rect.top() + 29.0), Align2::LEFT_CENTER, path, font, DIM());
    appicon::draw_file(ui, Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), vec2(22.0, 22.0)), &rule.path, file);
    let way = if rule.incoming { "nothing goes out or comes in" } else { "nothing goes out" };
    let maker = if rule.by_pulse { "" } else { "\nThe rule was made by Windows, by another program or by you. It can be changed in Windows' own firewall settings." };
    response.on_hover_text(format!("{}\n{way}{maker}", rule.path));
    clicked
}
