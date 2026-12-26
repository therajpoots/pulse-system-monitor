//! Control tab: the profiles, the limits of programs, what starts with Windows, keep awake, and
//! the programs without internet.

use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align, Align2, Color32, Context, FontId, Layout, Rect, RichText, Sense, Ui, UiBuilder};

use crate::dashboard::panel;
use crate::engine;
use crate::icons::{self, Icon};
use crate::profiles::{self, Item, GAMING, KEEP, QUIET, TRAINING};
use crate::shell::notice;
use crate::sources::helper::Job;
use crate::sources::startup::{self, Place};
use crate::settings::UserSettings;
use crate::sources::{display, fans, firewall, powermode, win};
use crate::table::{numbers, unless_zero, words, Column, Sort, Table, NOTHING};
use crate::tabs::{self, TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;
use crate::tune::{self, Advice};
use crate::{appicon, hold, limit_panel, off_card, program_notes, tabs_training, tabs_tune, zoom};

const BETWEEN: f32 = 10.0;
/// A profile card with all of its lines, and the least width that shows them without cutting.
const PROFILE_H: f32 = 226.0;
const PROFILE_W: f32 = 182.0;
/// The line about the fans and the clock above the cards.
const HELD_H: f32 = 26.0;
/// The line of a menu that opens something instead of being a value.
const FIND: &str = "find";
/// How long the page says how the last change went.
const SAID_S: f64 = 10.0;

// ---- what the page knows --------------------------------------------------------------------

/// What Windows says; read in the background when the tab is opened.
#[derive(Clone, Default)]
struct Found {
    items: Vec<startup::Item>,
    /// Every rate one of the displays offers, highest first.
    rates: Vec<u32>,
    /// What Windows does by itself after a while.
    plan: Arc<Vec<powermode::Setting>>,
}

#[derive(Default)]
struct Reading {
    found: Option<Arc<Found>>,
    under_way: bool,
}

type Slot = Arc<Mutex<Reading>>;

/// Reads the list anew. `keep_order` leaves every line where it was: after a switch nothing jumps.
fn read(slot: &Slot, ctx: &Context, sort: Sort, keep_order: bool) {
    {
        let Ok(mut reading) = slot.lock() else { return };
        if reading.under_way {
            return;
        }
        reading.under_way = true;
    }
    let (mine, ctx) = (slot.clone(), ctx.clone());
    let started = std::thread::Builder::new().name("startup list".to_owned()).spawn(move || {
        let mut items = startup::list();
        let mut rates: Vec<u32> = display::displays().into_iter().flat_map(|d| d.rates).collect();
        rates.sort_unstable_by(|a, b| b.cmp(a));
        rates.dedup();
        let plan = Arc::new(powermode::plan_settings());
        if let Ok(mut reading) = mine.lock() {
            match reading.found.as_deref().filter(|_| keep_order) {
                Some(old) => {
                    let place = |item: &startup::Item| old.items.iter().position(|o| o.place == item.place && o.key == item.key);
                    items.sort_by_key(|i| place(i).unwrap_or(usize::MAX));
                }
                None => put_in_order(&mut items, sort),
            }
            *reading = Reading { found: Some(Arc::new(Found { items, rates, plan })), under_way: false };
        }
        ctx.request_repaint();
    });
    if let (Err(_), Ok(mut reading)) = (started, slot.lock()) {
        reading.under_way = false;
    }
}

fn put_in_order(items: &mut [startup::Item], sort: Sort) {
    match sort.column {
        2 => items.sort_by_key(|i| (i.place.label(), i.name.to_lowercase())),
        1 => items.sort_by_key(|i| i.name.to_lowercase()),
        _ => items.sort_by_key(|i| (!i.on, i.name.to_lowercase())),
    }
    if sort.reversed {
        items.reverse();
    }
}

/// What the program behind an entry uses now.
#[derive(Clone, Copy, Default)]
struct Use {
    cpu: f32,
    memory: u64,
    runs: bool,
}

pub struct View {
    slot: Slot,
    sort: Sort,
    job: Job,
    /// How the last change went: whether it worked, the words and the time.
    said: Option<(bool, String, f64)>,
    uses: Vec<Use>,
    used_at: f64,
    /// The profile shown where there is only room for one.
    picked: usize,
    /// Shutting down by "plan", or after a "job".
    rest: &'static str,
    seen_at: f64,
}

impl Default for View {
    fn default() -> Self {
        Self {
            slot: Default::default(),
            sort: Sort::by(0),
            job: Job::default(),
            said: None,
            uses: Vec::new(),
            used_at: 0.0,
            picked: 0,
            rest: "plan",
            seen_at: f64::NEG_INFINITY,
        }
    }
}

impl View {
    /// Reads again when the tab comes back into view, and counts what the programs use.
    fn follow(&mut self, ctx: &Context, cx: &TabCtx) -> Option<Arc<Found>> {
        let now = cx.snap.t_unix;
        if (now - self.seen_at).abs() > 5.0 {
            read(&self.slot, ctx, self.sort, false);
            self.used_at = 0.0;
        }
        self.seen_at = now;
        let found = self.slot.lock().ok()?.found.clone()?;
        if (now - self.used_at).abs() >= 2.0 || self.uses.len() != found.items.len() {
            self.used_at = now;
            self.uses = vec![Use::default(); found.items.len()];
            for p in &cx.snap.processes {
                let Some(image) = appicon::path_of(ctx, p.pid, &p.name) else { continue };
                for (used, _) in self.uses.iter_mut().zip(&found.items).filter(|(_, item)| item.is_program(&image)) {
                    *used = Use { cpu: used.cpu + p.cpu_pct, memory: used.memory + p.ws_private, runs: true };
                }
            }
        }
        Some(found)
    }

    fn set_order(&mut self) {
        if let Ok(mut reading) = self.slot.lock() {
            if let Some(found) = reading.found.as_deref() {
                let mut sorted = found.clone();
                put_in_order(&mut sorted.items, self.sort);
                reading.found = Some(Arc::new(sorted));
            }
        }
        self.used_at = 0.0;
    }

    /// Switches an entry on or off; the ones for all users go through Windows' question.
    fn switch(&mut self, ctx: &Context, item: &startup::Item, on: bool, runs: bool, now: f64) {
        let name = item.name.as_str();
        let done = match (on, runs) {
            (true, _) => crate::words::here(format!("{name} starts with Windows again.")),
            (false, true) => crate::words::here(format!("{name} no longer starts with Windows. It still runs until you close it.")),
            (false, false) => crate::words::here(format!("{name} no longer starts with Windows.")),
        };
        if crate::sources::package::packaged() {
            crate::sources::win::shell_open("ms-settings:startupapps");
            self.said = Some((false, "Pulse is installed as a package, and such a program may not switch others. Windows' own list is open now.".to_owned(), now));
            return;
        }
        let (slot, sort) = (self.slot.clone(), self.sort);
        if item.place.needs_admin() && !cfg_elevated() {
            let after = {
                let ctx = ctx.clone();
                move |worked: bool| {
                    if worked {
                        read(&slot, &ctx, sort, true);
                    }
                }
            };
            let what = crate::words::here(format!("{name} is set for all users, so Windows asks you first"));
            self.job.start(ctx, &["startup", item.place.key(), &item.key, if on { "on" } else { "off" }], &what, &done, after);
            return;
        }
        self.said = Some(match startup::set(item.place, &item.key, on) {
            Ok(()) => (true, done, now),
            Err(why) => (false, format!("{name} was not changed: {why}"), now),
        });
        // seen at once; what Windows says follows
        if let Ok(mut reading) = slot.lock() {
            if let Some(found) = reading.found.as_deref().filter(|_| matches!(self.said, Some((true, ..)))) {
                let mut changed = found.clone();
                for i in changed.items.iter_mut().filter(|i| i.place == item.place && i.key == item.key) {
                    i.on = on;
                }
                reading.found = Some(Arc::new(changed));
            }
        }
        read(&slot, ctx, sort, true);
    }
}

fn cfg_elevated() -> bool {
    crate::sources::etw::is_elevated()
}

// ---- the page -------------------------------------------------------------------------------

pub fn control_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.clone();
    let mut view = std::mem::take(&mut state.control);
    let found = view.follow(ui.ctx(), cx);
    let found = found.as_deref();

    card(ui, |ui| hero(ui, cx, state, found));
    ui.add_space(BETWEEN);
    if cx.fit {
        in_view(ui, cx, state, &mut view, found);
    } else {
        card(ui, |ui| {
            section(ui, "PROFILES", Some(PROFILES_NOTE));
            profile_cards(ui, cx, state, &mut view, found, false);
        });
        ui.add_space(BETWEEN);
        let columns = tabs::columns(cx, ui.available_width()).min(2);
        let mut flow = Flow::with_fit(ui, columns, None, 37);
        flow.card(|ui| {
            section(ui, "PROGRAM LIMITS", Some(&limit_panel::note()));
            limit_panel::overview(ui, cx, state);
        });
        flow.card(|ui| {
            section(ui, STARTS, Some(&startup_note(found)));
            startup_list(ui, cx, &mut view, found);
        });
        flow.card(|ui| {
            section(ui, REST, None);
            ways(ui, &mut view);
            rest(ui, cx, state, &view, found);
        });
        if firewall::AVAILABLE {
            flow.card(|ui| {
                section(ui, "PROGRAMS WITHOUT INTERNET", None);
                state.blocker.list(ui, cx.snap.t_unix);
            });
        }
    }
    state.control = view;
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

const PROFILES_NOTE: &str = "what was set before comes back afterwards";
const REST: &str = "SHUT DOWN AND SLEEP";
const STARTS: &str = if cfg!(windows) { "STARTS WITH WINDOWS" } else { "STARTS WITH THE DESKTOP" };

/// Everything at once, without scrolling the page.
fn in_view(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, found: Option<&Found>) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let low = area.height() < 560.0;
    let refused = if profiles::refused().is_some() { 46.0 } else { 0.0 };
    let held = if holds_something(cx, &state.settings) { HELD_H + 8.0 } else { 0.0 };
    let profiles_h = card_height(cx, state) + 86.0 + refused + held;
    let cut = |rect: Rect, right: f32, bottom: f32| Rect::from_min_max(rect.min, pos2(rect.right() - right, rect.bottom() - bottom));
    let (profiles_at, startup_at, others) = if low || area.width() >= 1180.0 {
        let (left, right) = area.split_left_right_at_fraction(if low { 0.5 } else { 0.58 });
        let left = cut(left, BETWEEN, 0.0);
        if low {
            let (top, below) = right.split_top_bottom_at_fraction(0.56);
            (left, cut(top, 0.0, BETWEEN), below)
        } else {
            let (top, below) = left.split_top_bottom_at_y(left.top() + profiles_h + BETWEEN);
            (cut(top, 0.0, BETWEEN), right, below)
        }
    } else {
        let (top, below) = area.split_top_bottom_at_y(area.top() + profiles_h + BETWEEN);
        let (list, others) = below.split_top_bottom_at_fraction(0.55);
        (cut(top, 0.0, BETWEEN), cut(list, 0.0, BETWEEN), others)
    };
    let (finish_at, internet_at) = others.split_left_right_at_fraction(if firewall::AVAILABLE { 0.5 } else { 1.0 });
    let (limits_at, startup_at) = if startup_at.width() > 900.0 {
        let (left, right) = startup_at.split_left_right_at_fraction(0.4);
        (cut(left, BETWEEN, 0.0), right)
    } else {
        let (top, below) = startup_at.split_top_bottom_at_fraction(if low { 0.42 } else { 0.36 });
        (cut(top, 0.0, BETWEEN), below)
    };
    panel(ui, profiles_at, "PROFILES", Some(PROFILES_NOTE), |ui| profile_cards(ui, cx, state, view, found, true));
    panel(ui, limits_at, "PROGRAM LIMITS", Some(&limit_panel::note()), |ui| limit_panel::overview(ui, cx, state));
    panel(ui, startup_at, STARTS, Some(&startup_note(found)), |ui| startup_list(ui, cx, view, found));
    panel(ui, cut(finish_at, if firewall::AVAILABLE { BETWEEN } else { 0.0 }, 0.0), REST, None, |ui| {
        ways(ui, view);
        let height = ui.available_height();
        zoom::scroll(ui, ("shut down", view.rest), height, |ui| rest(ui, cx, state, view, found));
    });
    if firewall::AVAILABLE {
        panel(ui, internet_at, "PROGRAMS WITHOUT INTERNET", None, |ui| state.blocker.list(ui, cx.snap.t_unix));
    }
}

/// The two ways to a PC that is off, in the row of the title where there is room for them.
fn ways(ui: &mut Ui, view: &mut View) {
    let ways = [
        ("plan", "By plan", "Shut down, restart or sleep in a while, at a time, or when something is over"),
        ("job", "After a GPU job", "What happens when the last job of the graphics card is over, and keeping the PC awake until then"),
    ];
    if let Some(gap) = title_gap(ui).filter(|gap| gap.width() > 190.0) {
        let place = UiBuilder::new().id_salt("ways to switch off").max_rect(gap.expand2(vec2(0.0, 4.0)).translate(vec2(0.0, 4.0))).layout(Layout::right_to_left(Align::Center));
        let mut place = ui.new_child(place);
        place.spacing_mut().item_spacing.x = 5.0;
        for (key, name, hint) in ways.iter().rev() {
            if pill_button(&mut place, None, name, view.rest == *key, accent()).on_hover_text(*hint).clicked() {
                view.rest = key;
            }
        }
    } else if let Some(way) = choices(ui, view.rest, &ways, &[]) {
        view.rest = way;
    }
    ui.add_space(4.0);
}

fn rest(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &View, found: Option<&Found>) {
    if view.rest == "plan" {
        off_card::content(ui, cx, state);
    } else {
        tabs_training::finish(ui, cx, state);
        by_itself(ui, found);
    }
}

// ---- the band at the top --------------------------------------------------------------------

fn hero(ui: &mut Ui, cx: &TabCtx, state: &TabState, found: Option<&Found>) {
    let set = &state.settings;
    let power = &cx.snap.power;
    let key = profiles::in_force(set);
    let by_itself = !key.is_empty() && key != set.profile;
    let held = power.energy_saver && power.ac_online == Some(true);
    let (icon, color, _) = look(key);
    let starts = found.map(|f| f.items.iter().filter(|i| i.on && !i.missing).count());
    let blocked = state.blocker.count(ui.ctx(), cx.snap.t_unix);

    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let (rect, _) = ui.allocate_exact_size(vec2(76.0, 76.0), Sense::hover());
            badge(ui, rect, icon, color, !key.is_empty());
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 96.0;
            let wide = ui.available_width() > 860.0;
            let tiles = if cfg!(windows) { 4.0 } else { 2.0 };
            let text_w = if wide { ui.available_width() - tiles * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Control").size(18.0).strong().color(TEXT()));
                        let state = match (key, by_itself) {
                            ("", _) => "no profile is on".to_owned(),
                            (_, true) => format!("{} came on by itself", profiles::title(key)),
                            (_, false) => format!("{} is on", profiles::title(key)),
                        };
                        status_pill(ui, &state, if key.is_empty() { MUTED() } else { color }, !key.is_empty());
                    });
                    let (text, ink) = sentence(key, by_itself, held);
                    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(ink)).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let mode = short_mode(&power.overlay_mode);
                    let tip = crate::words::here(format!("Windows works with \"{}\" now, chosen is \"{}\".", or_unknown(&power.overlay_mode), or_unknown(power.mode_chosen)));
                    number_tile(ui, TILE, mode, "power mode at work", if held { AMBER } else { GREEN }).on_hover_text(tip);
                    if cfg!(windows) {
                        let tip = "Windows' energy saver. While it is on, Windows holds the processor back, whatever power mode is chosen.";
                        number_tile(ui, TILE, if power.energy_saver { "on" } else { "off" }, "energy saver", if held { AMBER } else { GREEN }).on_hover_text(tip);
                    }
                    let count = starts.map_or("…".to_owned(), |n| n.to_string());
                    let words = if cfg!(windows) { "start with Windows" } else { "start by themselves" };
                    number_tile(ui, TILE, &count, words, BLUE).on_hover_text(here!("Programs that Windows starts by itself after you sign in."));
                    if firewall::AVAILABLE {
                        number_tile(ui, TILE, &blocked.to_string(), "without internet", PURPLE).on_hover_text("Programs kept off the internet by a rule of Windows' firewall.");
                    }
                }
            });
            if powermode::SETTINGS_PAGE.is_empty() {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let settings = ghost_button(ui, Some(Icon::Bolt), "Windows' power settings", if held { AMBER } else { accent() });
                if settings.on_hover_text("Power mode and energy saver, in the settings of Windows").clicked() {
                    win::shell_open(powermode::SETTINGS_PAGE);
                }
            });
        });
    });
}

fn sentence(key: &str, by_itself: bool, held: bool) -> (&'static str, Color32) {
    if held {
        return (here!("Windows' energy saver is on while the PC is plugged in. It holds the processor back and overrules every power mode, also the one of a profile. Switch it off in Windows' power settings."), AMBER);
    }
    let text = match (key, by_itself) {
        ("", _) if !cfg!(windows) => "A profile sets the power mode, keeps the PC awake and sets the pace of Pulse with one click.",
        ("", _) => "A profile sets the power mode, the overlay, the display and the pace of Pulse with one click.",
        (GAMING, true) => "A game fills the screen. When it ends, everything goes back to what it was.",
        (_, true) => "The graphics card works on a job. When it ends, everything goes back to what it was.",
        _ => "It is in force while Pulse runs. Switched off, or when Pulse closes, everything goes back to what it was.",
    };
    (text, MUTED())
}

fn or_unknown(mode: &str) -> &str {
    if mode.is_empty() { "unknown" } else { mode }
}

/// The names of Windows, short enough for a tile.
fn short_mode(mode: &str) -> &'static str {
    match mode {
        "Best performance" | "Performance" => "Best",
        "Better performance" => "Better",
        "Balanced" => "Balanced",
        "Best power efficiency" | "Power saver" => "Saving",
        "Game mode" => "Game",
        "" => NO_VALUE,
        _ => "Custom",
    }
}

// ---- profiles -------------------------------------------------------------------------------

fn look(key: &str) -> (Icon, Color32, &'static str) {
    match key {
        TRAINING => (Icon::Brain, NV_GREEN, "Full power and no sleep, while Pulse itself steps back."),
        GAMING if !cfg!(windows) => (Icon::Fps, ORANGE, "Full power, and fresh readings twice a second."),
        GAMING => (Icon::Fps, ORANGE, "Full power, the fastest display and the overlay in the game."),
        QUIET => (Icon::Moon, BLUE, "Cool, silent and long on battery."),
        _ => (Icon::Power, MUTED(), ""),
    }
}

/// A round sign in the colour of a profile; its ring breathes while the profile is in force.
fn badge(ui: &Ui, rect: Rect, icon: Icon, color: Color32, alive: bool) {
    let (painter, middle, radius) = (ui.painter(), rect.center(), rect.width() / 2.0);
    painter.circle_filled(middle, radius * 0.86, color.gamma_multiply(if alive { 0.22 } else { 0.12 }));
    if alive {
        let breath = if animations() { (ui.input(|i| i.time) * 1.8).sin() as f32 * 0.5 + 0.5 } else { 1.0 };
        painter.circle_stroke(middle, radius * (0.88 + 0.07 * breath), stroke(2.0, color.gamma_multiply(0.45 + 0.45 * breath)));
        if animations() {
            anim_tick(ui.ctx());
        }
    }
    icons::draw(painter, Rect::from_center_size(middle, vec2(radius * 0.86, radius * 0.86)), icon, color);
}

/// What a card has to say, and so its height, depends on what this PC lets programs change.
fn items(cx: &TabCtx, set: &UserSettings) -> impl Iterator<Item = Item> + Clone {
    let (fans, clock) = (hold::has_fans(set, cx.info), hold::has_clock(set, cx.info));
    let here = move |item: &Item| match item {
        Item::Fan => fans,
        Item::Clock => clock,
        // the clock of the processor and the rate of the display are up to root and to the desktop on Linux
        Item::Overlay | Item::Rate | Item::Speed => cfg!(windows),
        _ => true,
    };
    Item::ALL.into_iter().filter(here)
}

fn card_height(cx: &TabCtx, state: &TabState) -> f32 {
    PROFILE_H + (items(cx, &state.settings).count() as f32 - 5.0) * 22.0
}

/// Whether the profile in force holds the fans or the clock of the graphics card.
fn holds_something(cx: &TabCtx, set: &UserSettings) -> bool {
    let wish = hold::wish(set, cx.info);
    wish.least > 0 || wish.clock > 0
}

/// The fans and the clock while a profile holds them: how it goes, or the question of Windows.
pub(crate) fn held_line(ui: &mut Ui, cx: &TabCtx, set: &UserSettings) {
    let size = vec2(ui.available_width(), HELD_H);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = 7.0;
        let (job, wish, keeper) = (hold::job(), hold::wish(set, cx.info), cx.snap.keeper.as_ref());
        let (what, waits) = match (wish.least > 0, wish.clock > 0) {
            (true, true) => ("fans and the clock", "The fans and the clock wait for your yes"),
            (false, true) => ("clock", "The clock waits for your yes"),
            _ => ("fans", "The fans wait for your yes"),
        };
        let tip = format!("Only a program with administrator rights may set the {what} of the graphics card, so Windows asks you once after each start of the PC.");
        if job.running().is_some() {
            status_pill(ui, "Windows asks you", AMBER, true).on_hover_text(tip);
            return;
        }
        if let Some((false, why)) = job.said() {
            status_pill(ui, &why, AMBER, false);
        }
        if hold::missing(set, cx.info, keeper) {
            status_pill(ui, waits, AMBER, false).on_hover_text(&tip);
            if ghost_button(ui, Some(Icon::Shield), "Allow it", accent()).on_hover_text(tip).clicked() {
                job.forget();
                hold::ask(ui.ctx(), set, cx.info);
            }
            return;
        }
        match keeper.and_then(|keeper| keeper.fans).filter(|_| wish.least > 0) {
            Some(fans) if fans.error != 0 => {
                status_pill(ui, "The fans do not answer, trying again", AMBER, false);
            }
            Some(fans) => {
                let hot = fans.level > fans.chosen;
                let words = if hot { format!("Fans of the graphics card at {} % because of {} °C", fans.level, fans.celsius) } else { format!("Fans of the graphics card at {} %, {} °C", fans.level, fans.celsius) };
                status_pill(ui, &words, if hot { ORANGE } else { TEAL }, true).on_hover_text("The speed of the profile is the least one. When it gets hot the fans turn faster by themselves.");
            }
            None => {}
        }
        match keeper.and_then(|keeper| keeper.clock).filter(|_| wish.clock > 0) {
            Some(clock) if clock.error != 0 => {
                status_pill(ui, "The driver does not take the clock, trying again", AMBER, false);
            }
            Some(clock) => {
                let words = format!("Graphics card held at {} MHz or less", group_thousands(u64::from(clock.chosen)));
                status_pill(ui, &words, TEAL, true).on_hover_text("Below that it still goes up and down by itself. It is free again when the profile ends, and when Pulse closes.");
            }
            None => {}
        }
    });
}

/// `fill`: the cards take the height that is there.
fn profile_cards(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, found: Option<&Found>, fill: bool) {
    const KEYS: [&str; 3] = [TRAINING, GAMING, QUIET];
    ui.spacing_mut().item_spacing.y = 8.0;
    let set = &mut state.settings;
    let when = if cfg!(windows) {
        "Gaming while a game fills the screen, Heavy load while the graphics card works on a job, and back when it is over"
    } else {
        "Heavy load while the graphics card works on a job, and back when it is over"
    };
    switch_row(ui, &mut set.profile_auto, "Switch by itself", when);
    if let Some((item, why)) = profiles::refused() {
        notice(ui, Icon::Warn, AMBER, &crate::words::here(format!("Windows did not take the {}: {why}.", name_of(item).to_lowercase())));
    }
    if holds_something(cx, set) {
        held_line(ui, cx, set);
    }
    let width = ui.available_width();
    let all = width >= 3.0 * PROFILE_W + 16.0;
    if !all {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (index, key) in KEYS.into_iter().enumerate() {
                let (icon, color, _) = look(key);
                if pill_button(ui, Some(icon), profiles::title(key), view.picked == index, color).clicked() {
                    view.picked = index;
                }
            }
        });
    }
    let shown = if all { &KEYS[..] } else { &KEYS[view.picked..=view.picked] };
    let least = card_height(cx, state);
    let room = if fill { ui.available_height() } else { least };
    let height = room.clamp(least, least + 26.0);
    let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let each = (width - 8.0 * (shown.len() - 1) as f32) / shown.len() as f32;
    let rates = found.map_or(&[][..], |f| &f.rates);
    for (index, key) in shown.iter().enumerate() {
        let at = pos2(row.left() + index as f32 * (each + 8.0), row.top());
        profile_card(ui, cx, Rect::from_min_size(at, vec2(each, height)), key, state, rates);
    }
}

fn profile_card(ui: &mut Ui, cx: &TabCtx, rect: Rect, key: &str, state: &mut TabState, rates: &[u32]) {
    let set = &mut state.settings;
    let on = profiles::in_force(set) == key;
    let (icon, color, words) = look(key);
    let painter = ui.painter();
    painter.rect_filled(rect, 9.0, if on { color.gamma_multiply(0.10) } else { faint(5) });
    painter.rect_stroke(rect, 9.0, stroke(if on { 1.5 } else { 1.0 }, if on { color } else { CARD_BORDER() }), egui::StrokeKind::Inside);
    let inner = rect.shrink2(vec2(11.0, 10.0));
    let mut ui = ui.new_child(UiBuilder::new().id_salt(("profile", key)).max_rect(inner).layout(Layout::top_down(Align::Min)));
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 0.0;

    let (head, _) = ui.allocate_exact_size(vec2(inner.width(), 30.0), Sense::hover());
    badge(ui, Rect::from_min_size(head.min, vec2(30.0, 30.0)), icon, color, on);
    let mut right = head.right();
    if on {
        let word = if set.profile == key { "in force" } else { "by itself" };
        right = ui.painter().text(pos2(right, head.center().y), Align2::RIGHT_CENTER, word, FontId::proportional(10.5), color).left() - 6.0;
    }
    let (name, font) = fit_text(ui.painter(), profiles::title(key), 14.0, 11.0, right - head.left() - 38.0, TEXT());
    ui.painter().text(pos2(head.left() + 38.0, head.center().y), Align2::LEFT_CENTER, name, font, TEXT());

    let galley = ui.painter().layout(words.to_owned(), FontId::proportional(10.5), MUTED(), inner.width());
    let (text_at, _) = ui.allocate_exact_size(vec2(inner.width(), 34.0), Sense::hover());
    ui.painter().galley(pos2(text_at.left(), text_at.center().y - galley.size().y / 2.0), galley, MUTED());

    const BUTTON: f32 = 27.0;
    let items = items(cx, set);
    let row_h = ((inner.bottom() - text_at.bottom() - BUTTON - 5.0) / items.clone().count() as f32).clamp(20.0, 27.0);
    let values = profiles::definition(set, key);
    let mut wanted = None;
    for item in items {
        let (line, _) = ui.allocate_exact_size(vec2(inner.width(), row_h), Sense::hover());
        let name = name_of(item);
        ui.painter().hline(line.x_range(), line.top(), stroke(1.0, grid_color()));
        let label = ui.painter().text(pos2(line.left(), line.center().y), Align2::LEFT_CENTER, name, FontId::proportional(11.0), MUTED());
        let current = values.get(item).unwrap_or(KEEP);
        let field = Rect::from_min_max(pos2(label.right() + 8.0, line.top() + 1.5), pos2(line.right() + 5.0, line.bottom() - 1.5));
        if item == Item::Rate && rates.len() == 1 {
            let only = format!("{} Hz only", rates[0]);
            ui.painter().text(pos2(line.right(), line.center().y), Align2::RIGHT_CENTER, only, FontId::proportional(11.0), DIM());
            continue;
        }
        let ways = [in_words(item, current), in_short(item, current)];
        let shown = best_wording(ui.painter(), &ways, 11.5, field.width() - 22.0);
        if let Some(value) = drop_down(ui, field, name, shown, if current == KEEP { DIM() } else { TEXT() }, current, &offers(item, current, rates, &cx.info.card_clocks)) {
            match value.as_str() {
                FIND => tabs_tune::ask(ui.ctx()),
                _ => wanted = Some((item, value)),
            }
        }
    }
    if let Some((item, value)) = wanted {
        profiles::change(set, key, item, &value);
        if matches!(item, Item::Fan | Item::Clock) {
            hold::ask(ui.ctx(), set, cx.info);
        }
    }

    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - BUTTON), inner.max);
    let mut foot_ui = ui.new_child(UiBuilder::new().max_rect(foot).layout(Layout::left_to_right(Align::Center)));
    if on {
        if ghost_button(&mut foot_ui, Some(Icon::Close), "Switch off", color).clicked() {
            profiles::choose(set, "");
        }
    } else if action_button(&mut foot_ui, Some(icon), "Switch on", color, true).clicked() {
        profiles::choose(set, key);
        hold::ask(foot_ui.ctx(), set, cx.info);
    }
    if profiles::is_own(set, key) {
        let mut side = ui.new_child(UiBuilder::new().max_rect(foot).layout(Layout::right_to_left(Align::Center)));
        let link = side.add(egui::Label::new(RichText::new("Standard").size(10.5).color(MUTED())).sense(Sense::click()));
        if link.on_hover_text("Back to the values this profile came with").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            profiles::to_standard(set, key);
        }
    }
}

fn name_of(item: Item) -> &'static str {
    match item {
        Item::Power => "Power mode",
        Item::Speed => "Processor",
        Item::Overlay => "Overlay",
        Item::Refresh => "Pulse reads",
        Item::Rate => "Display",
        Item::Awake => "Keep awake",
        Item::Fan => "GPU fans",
        Item::Clock => "GPU clock",
    }
}

fn in_words(item: Item, value: &str) -> String {
    match (item, value) {
        (Item::Fan | Item::Clock, KEEP) => "automatic".to_owned(),
        (_, KEEP) => "as it is".to_owned(),
        (Item::Power, mode) => powermode::label(mode).to_owned(),
        (Item::Speed, "100") => "full speed".to_owned(),
        (Item::Speed, "99") => "without boost".to_owned(),
        (Item::Speed, most) => format!("at most {most} %"),
        (Item::Overlay, "on") => "shown".to_owned(),
        (Item::Overlay, _) => "hidden".to_owned(),
        (Item::Refresh, ms) => match ms.parse::<f64>().unwrap_or(1000.0) {
            ms if ms < 1000.0 => format!("{:.0} times a second", 1000.0 / ms),
            ms if ms == 1000.0 => "every second".to_owned(),
            ms => format!("every {} s", ms / 1000.0),
        },
        (Item::Rate, display::MAX) => "highest rate".to_owned(),
        (Item::Rate, hz) => format!("{hz} Hz"),
        (Item::Awake, "off") => "no".to_owned(),
        (Item::Awake, "training") => "during a GPU job".to_owned(),
        (Item::Awake, _) => "always".to_owned(),
        (Item::Fan, "100") => "full speed".to_owned(),
        (Item::Fan, speed) => format!("at least {speed} %"),
        (Item::Clock, FIND) => "find the best one …".to_owned(),
        (Item::Clock, most) => format!("at most {}", megahertz(most)),
    }
}

fn megahertz(number: &str) -> String {
    format!("{} MHz", number.parse().map_or_else(|_| number.to_owned(), group_thousands))
}

fn in_short(item: Item, value: &str) -> String {
    match (item, value) {
        (Item::Power, powermode::BEST) => "performance".to_owned(),
        (Item::Power, powermode::SAVER) => "efficiency".to_owned(),
        (Item::Awake, "training") => "in a job".to_owned(),
        (Item::Speed, "99") => "no boost".to_owned(),
        (Item::Rate, display::MAX) => "highest".to_owned(),
        (Item::Fan, speed) if speed != KEEP => format!("{speed} %"),
        (Item::Clock, most) if most != KEEP => megahertz(most),
        _ => in_words(item, value),
    }
}

/// The lines of the menu of an item: key, words and hint.
fn offers(item: Item, current: &str, rates: &[u32], clocks: &[u32]) -> Vec<(String, String, String)> {
    let steps = if item == Item::Clock { tune::choices(clocks) } else { Vec::new() };
    let mut keys: Vec<String> = match item {
        Item::Power => [powermode::BEST, powermode::BALANCED, powermode::SAVER].map(str::to_owned).to_vec(),
        Item::Speed => ["100", "99", "80", "60"].map(str::to_owned).to_vec(),
        Item::Overlay => ["on", "off"].map(str::to_owned).to_vec(),
        Item::Refresh => ["250", "500", "1000", "2000", "3000", "5000"].map(str::to_owned).to_vec(),
        Item::Rate => std::iter::once(display::MAX.to_owned()).chain(rates.iter().filter(|hz| **hz >= 30).take(7).map(u32::to_string)).collect(),
        Item::Awake => ["off", "training", "always"].map(str::to_owned).to_vec(),
        Item::Fan => fans::CHOICES.map(|speed| speed.to_string()).to_vec(),
        Item::Clock => steps.iter().map(|(clock, _)| clock.to_string()).collect(),
    };
    if current != KEEP && !keys.iter().any(|k| k == current) {
        keys.push(current.to_owned());
    }
    keys.push(KEEP.to_owned());
    if item == Item::Clock {
        keys.push(FIND.to_owned());
    }
    let advice = |key: &str| steps.iter().find(|(clock, _)| clock.to_string() == key).and_then(|(_, advice)| *advice);
    keys.into_iter()
        .map(|key| {
            let hint = match (item, key.as_str()) {
                (Item::Fan | Item::Clock, KEEP) => "The driver decides, as ever",
                (Item::Fan, _) => "When it gets hot the fans turn faster than this",
                (_, KEEP) => "The profile does not touch it",
                (Item::Speed, "99") => "It stays at its base clock: much cooler, so the fans turn slower and the battery lasts longer",
                (Item::Speed, "100") => "With the boost above the base clock",
                (Item::Speed, _) => "Cooler and quieter still, and noticeably slower",
                (Item::Refresh, "250" | "500") => "Finer graphs, a little more work for the processor",
                (Item::Refresh, "3000" | "5000") => "The least work for the processor",
                (Item::Rate, _) => "The picture goes black for a moment when it changes",
                (Item::Clock, FIND) => "Runs the card for a minute and shows the clock at which a watt does the most work",
                (Item::Clock, key) => match advice(key) {
                    Some(Advice::MostWork) => "The most work per watt, as you measured it",
                    Some(Advice::NearlyFull) => "Nearly the full speed for less power, as you measured it",
                    Some(Advice::Cool) => "Much less power and heat, and slower, as you measured it",
                    None => "The card never runs faster than this; below it, it goes up and down as ever",
                },
                _ => "",
            };
            let words = match advice(&key).filter(|_| item == Item::Clock) {
                Some(Advice::MostWork) => format!("{}, most work per watt", in_words(item, &key)),
                Some(Advice::NearlyFull) => format!("{}, nearly full speed", in_words(item, &key)),
                Some(Advice::Cool) => format!("{}, cool and quiet", in_words(item, &key)),
                None => in_words(item, &key),
            };
            (key, words, hint.to_owned())
        })
        .collect()
}

// ---- what Windows does by itself ------------------------------------------------------------

/// What the power plan does after a while, for mains and for battery.
fn by_itself(ui: &mut Ui, found: Option<&Found>) {
    let Some(plan) = found.map(|f| &f.plan).filter(|p| !p.is_empty()) else { return };
    const ROW: f32 = 16.0;
    let width = ui.available_width();
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW * (plan.len() + 1) as f32 + 5.0), Sense::hover());
    let painter = ui.painter();
    let small = FontId::proportional(10.5);
    let columns = [rect.left(), rect.left() + width * 0.42, rect.left() + width * 0.72];
    let mut y = rect.top() + ROW / 2.0;
    for (x, words) in columns.into_iter().zip([here!("Windows by itself"), "plugged in", "on battery"]) {
        painter.text(pos2(x, y), Align2::LEFT_CENTER, words, small.clone(), DIM());
    }
    painter.hline(rect.x_range(), y + ROW / 2.0 + 1.0, stroke(1.0, grid_color()));
    y += 4.0;
    for setting in plan.iter() {
        y += ROW;
        painter.text(pos2(columns[0], y), Align2::LEFT_CENTER, setting.name, FontId::proportional(11.0), MUTED());
        for (x, value) in columns[1..].iter().zip([&setting.mains, &setting.battery]) {
            let (value, ink) = if value.is_empty() { ("·", DIM()) } else { (value.as_str(), TEXT()) };
            painter.text(pos2(*x, y), Align2::LEFT_CENTER, value, FontId::proportional(11.0), ink);
        }
    }
}

// ---- what starts with Windows ---------------------------------------------------------------

const COLUMNS: [Column; 6] = [
    words("On", 62.0, 0, "Whether it starts with Windows. A shield means that Windows asks you before the change."),
    words("Program", 0.0, 0, "What starts, and who made it"),
    words("Where it is set", 168.0, 2, "The list of Windows it stands in"),
    numbers("CPU", 58.0, 3, "What it uses at the moment; a dot when it is not running"),
    numbers("Memory", 76.0, 1, "Memory it holds at the moment; a dot when it is not running"),
    words("", 50.0, 4, ""),
];

fn startup_note(found: Option<&Found>) -> String {
    match found {
        Some(found) => format!("{} of {} are on", found.items.iter().filter(|i| i.on).count(), found.items.len()),
        None => "reading …".to_owned(),
    }
}

fn startup_list(ui: &mut Ui, cx: &TabCtx, view: &mut View, found: Option<&Found>) {
    let now = cx.snap.t_unix;
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        const BUTTON: f32 = 84.0;
        let width = (ui.available_width() - BUTTON).max(120.0);
        ui.allocate_ui_with_layout(vec2(width, 26.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            let text = if cfg!(windows) {
                "Switched off, an entry stays in the list and can be switched on again at any time, as in the Task Manager."
            } else {
                "Switched off, an entry stays in the list and can be switched on again at any time."
            };
            ui.add(egui::Label::new(RichText::new(text).size(10.5).color(MUTED())).wrap());
        });
        if ghost_button(ui, Some(Icon::Refresh), "Read", accent()).on_hover_text(here!("Reads the lists of Windows again")).clicked() {
            read(&view.slot, ui.ctx(), view.sort, false);
        }
    });
    message(ui, view, now);
    let Some(found) = found else {
        crate::tabs_processes::nothing_to_show(ui, Icon::Windows, "Reading …", here!("Pulse goes through the lists of Windows."));
        return;
    };
    if found.items.is_empty() {
        crate::tabs_processes::nothing_to_show(ui, Icon::Check, "Nothing starts by itself", here!("Windows has no program in its startup lists."));
        return;
    }
    const ROW: f32 = 26.0;
    let waiting = view.job.running().is_some();
    let height = zoom::list_height(ui, found.items.len() as f32 * ROW + 26.0, f32::INFINITY);
    let mut wanted = None;
    let table = Table { row: ROW, sort: Some(view.sort), rest: 150.0, least: 520.0, ..Table::new("startup_list", &COLUMNS, height) };
    let answer = table.show(ui, found.items.len(), &mut |line, pen| {
        let item = &found.items[line];
        let used = view.uses.get(line).copied().unwrap_or_default();
        pen.about((item.place.key(), &item.key), false);
        pen.quiet(!item.on);
        pen.tip(|| tip(item));
        if let Some(cell) = pen.cell() {
            let place = Rect::from_min_size(pos2(cell.left() + 6.0, cell.center().y - SWITCH.y / 2.0), SWITCH);
            let mut on = item.on;
            if switch_at(pen.ui, place, ("starts", item.place.key(), &item.key), &mut on, &item.name, !item.locked && !waiting) {
                wanted = Some((line, on, used.runs));
            }
            if item.place.needs_admin() {
                icons::draw(pen.ui.painter(), Rect::from_center_size(pos2(place.right() + 11.0, cell.center().y), vec2(11.0, 11.0)), Icon::Shield, DIM());
            }
        }
        pen.file(&item.path, &item.name, &item.publisher);
        match (item.missing, item.locked) {
            (true, _) => pen.colored("the program is gone", AMBER),
            (_, true) => pen.colored("set by your organisation", AMBER),
            _ => pen.text(item.place.label()),
        }
        if used.runs {
            pen.number(&unless_zero(used.cpu as f64, || format!("{:.1}%", used.cpu)));
            pen.number(&fmt_bytes(used.memory));
        } else {
            pen.number(NOTHING);
            pen.number(NOTHING);
        }
        if let Some(cell) = pen.cell() {
            let signs = [(Icon::Folder, "Show the file"), (Icon::Search, "Look it up on the web")];
            for (n, (icon, words)) in signs.into_iter().enumerate() {
                let place = Rect::from_center_size(pos2(cell.left() + 13.0 + n as f32 * 22.0, cell.center().y), vec2(20.0, 20.0));
                let response = pen.ui.interact(place, pen.ui.id().with((words, item.place.key(), &item.key)), Sense::click());
                let near = response.hovered();
                if near {
                    pen.ui.painter().rect_filled(place, 5.0, HOVER());
                }
                icons::draw(pen.ui.painter(), place.shrink(4.5), icon, if near { accent() } else { DIM() });
                if response.on_hover_text(words).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    match icon {
                        Icon::Folder => win::show_in_folder(Path::new(&item.path)),
                        _ => win::search_web(&format!("{} {} startup program", item.publisher, item.name)),
                    }
                }
            }
        }
    });
    if view.sort.click(answer.heading.filter(|column| *column < 3)) {
        view.set_order();
    }
    if let Some((line, on, runs)) = wanted {
        if engine::get().is_some_and(|s| s.persist) {
            view.switch(ui.ctx(), &found.items[line], on, runs, now);
        }
    }
}

/// The change that is under way, or how the last one went.
fn message(ui: &mut Ui, view: &mut View, now: f64) {
    if let Some((worked, words)) = view.job.said() {
        view.job.forget();
        view.said = Some((worked, words, now));
    }
    if let Some(what) = view.job.running() {
        notice(ui, Icon::Shield, accent(), &format!("{what}."));
    } else if let Some((worked, words, _)) = view.said.as_ref().filter(|(_, _, since)| now - since < SAID_S) {
        let (icon, color) = if *worked { (Icon::Check, GREEN) } else { (Icon::Warn, AMBER) };
        notice(ui, icon, color, words);
    }
}

fn tip(item: &startup::Item) -> String {
    let file = Path::new(&item.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut lines = vec![item.name.clone()];
    if let Some(about) = program_notes::about(&file).filter(|_| item.place != Place::StoreApp) {
        lines.push(about.to_owned());
    }
    lines.push(item.command.clone());
    if !item.path.is_empty() && !item.command.contains(&item.path) {
        lines.push(item.path.clone());
    }
    if item.missing {
        lines.push(here!("The program does not exist any more, so Windows has nothing to start.").to_owned());
    }
    lines.join("\n")
}
