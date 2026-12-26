//! Alerts tab: what Pulse noticed and when, what it should tell, and how a message reaches the
//! user: as a notification and a sound on this PC, and on the phone.

use std::collections::HashMap;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Ui};

use crate::alerts::{self, Channel, Delivery, Entry, Level, Rule, Went, RULES};
use crate::engine::{self, Services};
use crate::icons::{self, Icon};
use crate::settings::UserSettings;
use crate::shell::notice;
use crate::sources::win;
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::theme::*;
use crate::when;
use crate::widgets::*;
use crate::zoom;

const ROW_H: f32 = 40.0;
/// Rows of the list where the page scrolls, before "Show all".
const FIRST_ROWS: usize = 8;
const WEEK_S: f64 = 7.0 * 86_400.0;
const GROUPS: [&str; 4] = ["Load monitoring", "Hardware", "Privacy", "System"];

/// What is open in the tab.
pub struct View {
    /// Copy of the list, renewed when something was added.
    log: Vec<Entry>,
    /// Shown group, "" = all.
    group: &'static str,
    /// Alerts from this time on carry the mark for "new".
    new_from: f64,
    /// When the tab was drawn last: a later visit starts without marks.
    drawn: f64,
    all_rows: bool,
    /// The list is emptied with a second click.
    phone: Option<Channel>,
    qr: Option<(String, egui::TextureHandle)>,
    copied: f64,
}

impl Default for View {
    fn default() -> Self {
        View { log: Vec::new(), group: "", new_from: f64::INFINITY, drawn: 0.0, all_rows: false, phone: None, qr: None, copied: f64::NEG_INFINITY }
    }
}

pub fn alerts_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let Some(services) = engine::get() else { return };
    let before = state.settings.clone();
    let mut view = std::mem::take(&mut state.alerts);
    view.refresh(services, ui.input(|i| (i.time, i.focused)));

    card(ui, |ui| hero(ui, cx, &view, &state.settings));
    ui.add_space(10.0);
    let columns = tabs::columns(cx, ui.available_width()).min(3);
    let fit = cx.fit.then(|| ui.available_height());
    {
        let mut flow = Flow::with_fit(ui, columns, fit, 33);
        flow.card(|ui| what_happened(ui, cx, services, &mut view, state));
        rules_card(&mut flow, state);
        this_pc_card(&mut flow, cx, state);
        phone_card(&mut flow, cx, state, &mut view);
        limits_card(&mut flow, cx, &state.settings);
    }
    state.alerts = view;
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

impl View {
    fn refresh(&mut self, services: &Services, (time, focused): (f64, bool)) {
        if time - self.drawn > 2.0 {
            self.new_from = f64::INFINITY;
        }
        self.drawn = time;
        let Ok(mut st) = services.alerts.lock() else { return };
        let newest = |log: &[Entry]| log.first().map(|e| e.t);
        if self.log.len() != st.log.len() || newest(&self.log) != newest(&st.log) {
            self.log = st.log.clone();
        }
        if st.unseen > 0 {
            let oldest = st.log.iter().filter(|e| e.told).take(st.unseen).last().map(|e| e.t);
            self.new_from = self.new_from.min(oldest.unwrap_or(f64::INFINITY));
            if focused {
                st.unseen = 0;
            }
        }
    }

    fn is_new(&self, e: &Entry) -> bool {
        e.told && e.t >= self.new_from
    }
}

pub(crate) fn level_color(level: Level) -> Color32 {
    match level {
        Level::Good => GREEN,
        Level::Info => BLUE,
        Level::Warn => AMBER,
        Level::Bad => RED,
    }
}

fn rule_of(e: &Entry) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.key == e.rule)
}

/// Where to look when something was reported.
fn tab_of(rule: &str) -> Option<(Tab, &'static str)> {
    Some(match rule {
        "train_done" | "train_fail" | "train_stall" | "loss_nan" => (Tab::Training, "Load monitoring"),
        "vram" | "gpu_hot" => (Tab::Gpu, "GPU"),
        "cpu_hot" => (Tab::Cpu, "CPU"),
        "power" => (Tab::Power, "Power"),
        "ram" => (Tab::Memory, "Memory"),
        "drive_health" => (Tab::Storage, "Storage"),
        "disk_low" | "clean_done" => (Tab::Clean, "Clean"),
        "plan" => (Tab::Control, "Control"),
        "net_down" | "lan_new" => (Tab::Network, "Network"),
        "camera" | "microphone" | "suspect" => (Tab::Privacy, "Privacy"),
        "gpu_reset" | "hw_error" | "crash" | "health_report" => (Tab::Reliability, "Reliability"),
        _ => return None,
    })
}

// ---- the band at the top ------------------------------------------------------------------

/// "a Windows notification, a sound and ntfy on the phone"
fn ways(set: &UserSettings) -> String {
    let mut on: Vec<&str> = Vec::new();
    if set.alert_notify {
        on.push(here!("a Windows notification"));
    }
    if set.alert_sound != "off" {
        on.push("a sound");
    }
    for (used, name) in [(set.ntfy_on, "ntfy on the phone"), (set.telegram_on, "Telegram"), (set.discord_on, "Discord")] {
        if used {
            on.push(name);
        }
    }
    match on.split_last() {
        None => String::new(),
        Some((only, [])) => (*only).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

fn hour(h: u32) -> String {
    format!("{h:02}:00")
}

fn hero(ui: &mut Ui, cx: &TabCtx, view: &View, set: &UserSettings) {
    let now = cx.snap.t_unix;
    let new: Vec<&Entry> = view.log.iter().filter(|e| view.is_new(e)).collect();
    let worst = new.iter().map(|e| e.level as u8).max();
    let color = new.iter().find(|e| Some(e.level as u8) == worst).map(|e| level_color(e.level)).unwrap_or(GREEN);
    let week = view.log.iter().take_while(|e| now - e.t < WEEK_S);
    let today = when::day_number(now, cx.utc_offset);
    let (mut told_today, mut told_week, mut problems) = (0, 0, 0);
    for e in week.clone() {
        told_today += (when::day_number(e.t, cx.utc_offset) == today) as usize;
        told_week += 1;
        problems += matches!(e.level, Level::Warn | Level::Bad) as usize;
    }
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            bell(ui, 84.0, color, !new.is_empty());
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 104.0;
            let wide = ui.available_width() > 760.0;
            let text_w = if wide { ui.available_width() - 3.0 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Alerts").size(18.0).strong().color(TEXT()));
                        match new.len() {
                            0 => status_pill(ui, "all quiet", GREEN, false),
                            1 => status_pill(ui, "1 new", color, true),
                            n => status_pill(ui, &format!("{n} new"), color, true),
                        };
                    });
                    let ways = ways(set);
                    let mut text = if ways.is_empty() {
                        "Pulse writes everything down here but tells you nothing: no notification, sound or phone is switched on.".to_owned()
                    } else {
                        format!("When something matters you get {ways}.")
                    };
                    if set.alert_sound != "off" && set.alert_quiet_from != set.alert_quiet_to {
                        text += &format!(" No sound from {} to {}.", hour(set.alert_quiet_from), hour(set.alert_quiet_to));
                    }
                    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(MUTED())).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (count, caption, color) in [(told_today, "today", BLUE), (told_week, "in 7 days", PURPLE), (problems, "warnings in 7 days", if problems > 0 { AMBER } else { GREEN })] {
                        number_tile(ui, TILE, &count.to_string(), caption, color);
                    }
                }
            });
            let week: Vec<&Entry> = week.collect();
            week_lane(ui, &week, now, cx.utc_offset);
        });
    });
}

/// The bell of the tab; it swings while there is something new.
fn bell(ui: &mut Ui, size: f32, color: Color32, ringing: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let radius = size / 2.0 - 4.0;
    painter.circle_filled(center, radius, color.gamma_multiply(0.12));
    painter.circle_stroke(center, radius, stroke(3.0, color.gamma_multiply(0.55)));
    let mut at = center;
    if ringing && animations() {
        let t = ui.input(|i| i.time) as f32;
        // a short swing every two seconds
        let phase = (t / 2.0).fract();
        let swing = if phase < 0.35 { (phase * 60.0).sin() * (1.0 - phase / 0.35) } else { 0.0 };
        at.x += swing * 3.0;
        let wave = (t * 0.6).fract();
        painter.circle_stroke(center, radius * (0.55 + 0.42 * wave), stroke(1.5, color.gamma_multiply(0.5 * (1.0 - wave))));
        anim_tick(ui.ctx());
    }
    icons::draw(painter, Rect::from_center_size(at, vec2(size * 0.4, size * 0.4)), Icon::Bell, color);
}

/// The last seven days as a strip with one dot per alert.
fn week_lane(ui: &mut Ui, week: &[&Entry], now: f64, utc_offset: i64) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 8.0, chart_bg());
    let x_of = |t: f64| rect.left() + 8.0 + ((t - (now - WEEK_S)) / WEEK_S) as f32 * (rect.width() - 16.0);
    let base = rect.bottom() - 22.0;
    painter.hline(rect.left() + 8.0..=rect.right() - 8.0, base, stroke(1.0, TRACK()));
    let today = when::day_number(now, utc_offset);
    for back in 0..=7 {
        let midnight = ((today - back) * 86_400 - utc_offset) as f64;
        let (from, to) = (x_of(midnight).max(rect.left() + 8.0), x_of((midnight + 86_400.0).min(now)));
        if midnight > now - WEEK_S {
            painter.vline(from, rect.top() + 6.0..=rect.bottom() - 6.0, stroke(1.0, grid_color()));
        }
        let name = match back {
            0 => "today".to_owned(),
            1 => "yesterday".to_owned(),
            _ => when::day(midnight + 43_200.0, utc_offset),
        };
        let galley = painter.layout_no_wrap(name, FontId::proportional(9.5), DIM());
        if galley.size().x + 6.0 < to - from {
            painter.galley(pos2((from + to - galley.size().x) / 2.0, rect.bottom() - 15.0), galley, DIM());
        }
    }
    if week.is_empty() {
        painter.text(pos2(rect.center().x, rect.top() + 14.0), Align2::CENTER_CENTER, "nothing happened in the last seven days", FontId::proportional(10.5), DIM());
        return;
    }
    // alerts close together stand on top of each other
    let mut stacked: HashMap<i32, usize> = HashMap::new();
    let mut near: Vec<&Entry> = Vec::new();
    let pointer = response.hover_pos();
    for e in week {
        let x = x_of(e.t);
        let floor = stacked.entry((x / 7.0) as i32).or_default();
        let at = pos2(x, base - 3.0 - (*floor).min(3) as f32 * 6.5);
        *floor += 1;
        let color = level_color(e.level);
        let hot = pointer.map(|p| (p.x - x).abs() < 6.0).unwrap_or(false);
        painter.circle_filled(at, if hot { 4.0 } else { 3.0 }, if e.told { color } else { color.gamma_multiply(0.55) });
        if hot {
            near.push(e);
        }
    }
    if !near.is_empty() {
        response.on_hover_ui_at_pointer(|ui| {
            for e in near.iter().take(6) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(when::friendly(e.t, now, utc_offset)).size(10.5).color(MUTED()));
                    ui.label(RichText::new(&e.title).size(11.5).color(level_color(e.level)));
                });
            }
            if near.len() > 6 {
                ui.label(RichText::new(format!("and {} more", near.len() - 6)).size(10.5).color(DIM()));
            }
        });
    }
}

// ---- the list -----------------------------------------------------------------------------

fn what_happened(ui: &mut Ui, cx: &TabCtx, services: &Services, view: &mut View, state: &mut TabState) {
    section(ui, "WHAT HAPPENED", if view.log.is_empty() { None } else { Some("a click opens the place to look") });
    if view.log.is_empty() {
        ui.add_space(4.0);
        notice(ui, Icon::Check, GREEN, "Nothing yet. Finished GPU jobs, heat, full memory or a lost internet connection appear here with the time.");
        return;
    }
    let group_of = |e: &Entry| rule_of(e).map(|r| r.group).unwrap_or("System");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for name in std::iter::once("").chain(GROUPS) {
            let count = view.log.iter().filter(|e| name.is_empty() || group_of(e) == name).count();
            let label = format!("{} {count}", if name.is_empty() { "All" } else { name });
            if pill_button(ui, None, &label, view.group == name, accent()).clicked() {
                view.group = name;
            }
        }
        if sure_button(ui, Icon::Trash, "Empty the list", "Really empty the list?") {
            alerts::clear(&services.alerts, services.persist);
        }
    });
    let rows: Vec<&Entry> = view.log.iter().filter(|e| view.group.is_empty() || group_of(e) == view.group).collect();
    if rows.is_empty() {
        ui.label(RichText::new("Nothing in this group.").size(11.5).color(MUTED()));
        return;
    }
    let mut open = None;
    let mut all_rows = view.all_rows;
    let mut row = |ui: &mut Ui, e: &Entry| {
        // the click leads to another tab, so it waits whether a second one opens the card instead
        if zoom::single_click(&alert_row(ui, e, view.is_new(e), cx)) {
            open = tab_of(&e.rule).map(|(tab, _)| tab);
        }
    };
    ui.spacing_mut().item_spacing.y = 4.0;
    if cx.fit || zoom::in_sheet() {
        let height = zoom::list_height(ui, 260.0, 4000.0);
        zoom::rows(ui, "alert_rows", ROW_H, rows.len(), height, 440.0, |ui, range| {
            for e in rows.iter().take(range.end).skip(range.start) {
                row(ui, e);
            }
        });
    } else {
        for e in rows.iter().take(if all_rows { usize::MAX } else { FIRST_ROWS }) {
            row(ui, e);
        }
        if rows.len() > FIRST_ROWS {
            let text = if all_rows { "Show fewer".to_owned() } else { format!("Show all {}", rows.len()) };
            if ghost_button(ui, Some(Icon::List), &text, accent()).clicked() {
                all_rows = !all_rows;
            }
        }
    }
    view.all_rows = all_rows;
    if open.is_some() {
        state.actions.open_tab = open;
    }
}

fn alert_row(ui: &mut Ui, e: &Entry, new: bool, cx: &TabCtx) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let color = level_color(e.level);
    let near = response.hovered() || response.has_focus();
    painter.rect_filled(rect, 7.0, if near { HOVER() } else if new { color.gamma_multiply(0.12) } else { faint(4) });
    painter.rect_filled(Rect::from_min_size(rect.min + vec2(4.0, 8.0), vec2(3.0, rect.height() - 16.0)), 1.5, if e.told { color } else { color.gamma_multiply(0.5) });
    let (left, right) = (rect.left() + 15.0, rect.right() - 10.0);
    let (first, second) = (rect.top() + 13.0, rect.top() + 28.5);
    let when = painter.layout_no_wrap(when::friendly(e.t, cx.snap.t_unix, cx.utc_offset), FontId::proportional(10.0), DIM());
    let mut end = right - when.size().x;
    painter.galley(pos2(end, first - when.size().y / 2.0), when, DIM());
    if new {
        end -= 11.0;
        painter.circle_filled(pos2(end + 3.0, first), 3.0, accent());
    }
    let ink = if e.told { TEXT() } else { MUTED() };
    let (title, font) = fit_text(painter, &e.title, 12.5, 10.5, (end - 10.0 - left).max(30.0), ink);
    painter.text(pos2(left, first), Align2::LEFT_CENTER, title, font, ink);
    let (text, font) = fit_text(painter, &e.text, 10.5, 9.5, right - left, MUTED());
    painter.text(pos2(left, second), Align2::LEFT_CENTER, text, font, MUTED());
    let response = named(response, &e.title);
    let place = tab_of(&e.rule);
    let response = if place.is_some() { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response };
    response.on_hover_ui(|ui| {
        ui.set_max_width(360.0);
        ui.label(RichText::new(&e.title).size(12.5).strong().color(color));
        ui.label(RichText::new(when::date_time(e.t, cx.utc_offset)).size(10.5).color(DIM()));
        ui.label(RichText::new(&e.text).size(11.5).color(TEXT()));
        if !e.told {
            ui.label(RichText::new("Only written down, no message was sent.").size(10.5).color(DIM()));
        }
        if let Some((_, name)) = place {
            ui.label(RichText::new(format!("Click: open the {name} tab")).size(10.5).color(accent()));
        }
    })
}

// ---- what to tell -------------------------------------------------------------------------

/// Which events lead to a message, each with its limit.
pub fn rules_card(flow: &mut Flow, state: &mut TabState) {
    let set = &mut state.settings;
    flow.card(|ui| {
        let on = alerts::rules().filter(|r| set.alert_rules.iter().any(|k| k == r.key)).count();
        section(ui, "WHAT TO TELL ME", Some(&format!("{on} of {} on", alerts::rules().count())));
        // spare height goes between the lines, so the card has no empty end; where it is short
        // they move together a little
        let rows = alerts::rules().count() as f32;
        let natural = rows * 25.0 + GROUPS.len() as f32 * 19.0 + 26.0;
        let extra = (fill_height(ui, natural - rows * 1.8, natural + rows * 11.0) - natural) / rows;
        ui.spacing_mut().item_spacing.y = 2.0 + extra.clamp(-1.8, 11.0);
        for (i, group) in GROUPS.iter().enumerate() {
            if i > 0 {
                ui.add_space(5.0);
            }
            ui.label(RichText::new(group.to_uppercase()).size(9.5).color(accent()));
            for rule in alerts::rules().filter(|r| r.group == *group) {
                let mut on = set.alert_rules.iter().any(|k| k == rule.key);
                let has_limit = matches!(rule.key, "vram" | "gpu_hot" | "cpu_hot" | "ram" | "disk_low" | "net_down" | "train_stall");
                let space = if has_limit { 74.0 } else { 0.0 };
                if switch_row_with(ui, &mut on, rule.title, "", crate::words::shown(rule.what), space, |ui| limit(ui, set, rule.key)) {
                    if on {
                        set.alert_rules.push(rule.key.to_owned());
                    } else {
                        set.alert_rules.retain(|k| k != rule.key);
                    }
                }
            }
        }
        ui.add_space(2.0);
        ui.add(egui::Label::new(RichText::new("What is switched off is still written into the list, without a message. Hover a line to see what it means.").size(10.0).color(DIM())).wrap());
    });
}

/// A temperature limit in the unit of the settings.
fn degrees(value: &mut f32) -> egui::DragValue<'_> {
    let widget = egui::DragValue::new(value).range(40.0..=110.0).speed(0.3);
    let widget = widget.custom_formatter(|c, _| fmt_temp(c as f32, 0));
    widget.custom_parser(|text| {
        let number: f64 = text.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse().ok()?;
        Some(if fahrenheit() { (number - 32.0) / 1.8 } else { number })
    })
}

fn plain<'a>(value: &'a mut f32, from: f32, to: f32, unit: &'static str) -> egui::DragValue<'a> {
    egui::DragValue::new(value).range(from..=to).speed(0.3).fixed_decimals(0).suffix(unit)
}

/// A full hour, written "22:00".
fn clock(value: &mut u32) -> egui::DragValue<'_> {
    let widget = egui::DragValue::new(value).range(0..=23).speed(0.08).custom_formatter(|h, _| hour(h as u32));
    widget.custom_parser(|text| text.split(':').next()?.trim().parse().ok())
}

/// The value from which a rule applies.
fn limit(ui: &mut Ui, set: &mut UserSettings, key: &str) {
    let (widget, hint) = match key {
        "vram" => (plain(&mut set.alert_vram_pct, 50.0, 100.0, " %"), "From this share of the GPU memory on"),
        "gpu_hot" => (degrees(&mut set.alert_gpu_c), "From this GPU temperature on"),
        "cpu_hot" => (degrees(&mut set.alert_cpu_c), "From this processor temperature on"),
        "ram" => (plain(&mut set.alert_ram_pct, 50.0, 100.0, " %"), "From this share of the system memory on"),
        "disk_low" => (plain(&mut set.alert_disk_gb, 1.0, 500.0, " GB"), "Below this much free space"),
        "net_down" => (plain(&mut set.alert_net_secs, 10.0, 600.0, " s"), "After this long without an answer"),
        "train_stall" => (plain(&mut set.alert_stall_min, 1.0, 120.0, " min"), "After this long without work for the GPU"),
        _ => return,
    };
    ui.add(widget).on_hover_text(format!("{hint}. Drag, or click to type."));
}

// ---- how it arrives -----------------------------------------------------------------------

/// How the last message through a channel went.
fn delivery_line(ui: &mut Ui, services: &Services, channel: Channel, cx: &TabCtx, none_yet: &str) {
    let delivery = services.alerts.lock().ok().and_then(|st| st.channels.get(&channel).cloned());
    let (text, color) = match &delivery {
        Some(Delivery { sending: true, .. }) => ("Sending…".to_owned(), BLUE),
        Some(Delivery { at, went: Some(went), waiting, .. }) => {
            let when = when::friendly(*at, cx.snap.t_unix, cx.utc_offset);
            match went {
                Went::Sent => (format!("Sent {when}"), GREEN),
                Went::Unsure => (format!("Sent {when}, but no answer came. It is not sent twice."), AMBER),
                Went::Failed(why) if *waiting > 0 => (format!("{waiting} waiting, tried {when}: {why}"), AMBER),
                Went::Failed(why) => (format!("Did not work {when}: {why}"), RED),
            }
        }
        _ => (none_yet.to_owned(), DIM()),
    };
    if !text.is_empty() {
        ui.add(egui::Label::new(RichText::new(text).size(10.5).color(color)).wrap());
    }
}

/// Notification and sound.
pub fn this_pc_card(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    let Some(services) = engine::get() else { return };
    let set = &mut state.settings;
    let now = cx.snap.t_unix;
    flow.card(|ui| {
        section(ui, "ON THIS PC", None);
        let hint = here!("Windows keeps notifications back while a game or a film fills the screen and while \"Do not disturb\" is on; they are in the notification list then.");
        switch_row_with(ui, &mut set.alert_notify, here!("Windows notification"), "In the corner of the screen and in the notification list", hint, 58.0, |ui| {
            if ghost_button(ui, None, "Test", accent()).clicked() {
                alerts::test(&services.alerts, Channel::Windows, now);
            }
        });
        ui.add_space(4.0);
        ui.label(RichText::new("Sound").size(12.0).color(TEXT()));
        let sounds = [
            ("chime", "Chime", "Four soft notes: rising for good news, falling for bad"),
            ("bell", "Bell", "One stroke for good news, more for bad"),
            ("alarm", "Alarm", "Loud and hard to miss"),
            ("off", "No sound", ""),
        ];
        if let Some(kind) = choices(ui, &set.alert_sound, &sounds, &[]) {
            set.alert_sound = kind.to_owned();
            play(kind, set.alert_volume);
        }
        if set.alert_sound != "off" {
            let kind = set.alert_sound.clone();
            field_row(ui, "Volume", |ui| {
                if ghost_button(ui, Some(Icon::Play), "Listen", accent()).clicked() {
                    play(&kind, set.alert_volume);
                }
                ui.spacing_mut().slider_width = (ui.available_width() - 130.0).clamp(60.0, 160.0);
                let slider = egui::Slider::new(&mut set.alert_volume, 0.05..=1.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0));
                let slider = slider.custom_parser(|text| text.trim_end_matches(['%', ' ']).parse::<f64>().ok().map(|v| v / 100.0));
                if ui.add(slider).drag_stopped() {
                    play(&kind, set.alert_volume);
                }
            });
            field_row(ui, "No sound between", |ui| {
                ui.add(clock(&mut set.alert_quiet_to));
                ui.label(RichText::new("and").size(11.0).color(MUTED()));
                ui.add(clock(&mut set.alert_quiet_from));
            });
            if set.alert_quiet_from == set.alert_quiet_to {
                ui.label(RichText::new("Twice the same hour: sound at any time.").size(10.0).color(DIM()));
            }
        }
    });
}

/// A value that has a limit: how far it has come, and where the limit is, as shares of its bar.
struct Near {
    name: String,
    value: String,
    limit: String,
    share: f32,
    mark: f32,
    /// Reached, and whether somebody would be told.
    over: bool,
    told: bool,
}

/// Every value with a limit as it is now.
fn near(cx: &TabCtx, set: &UserSettings) -> Vec<Near> {
    let snap = cx.snap;
    let told = |rule: &str| set.alert_rules.iter().any(|key| key == rule);
    let line = |rule: &str, name: String, value: String, limit: String, share: f32, mark: f32| Near { name, value, limit, share, mark, over: share >= mark, told: told(rule) };
    let percent = |value: f32| format!("{value:.0} %");
    let mut lines = Vec::new();
    for gpu in &snap.gpus {
        let name = tabs::short_gpu_name(&gpu.name);
        let (used, total) = tabs::gpu_vram(gpu);
        // the "dedicated" memory of an integrated GPU is a token 128 MB and always full
        if let (Some(used), true) = (used, total >= 1 << 30) {
            let share = used as f32 / total as f32;
            lines.push(line("vram", format!("Memory of {name}"), percent(share * 100.0), percent(set.alert_vram_pct), share, set.alert_vram_pct / 100.0));
        }
        if let Some(t) = gpu.nvml.as_ref().and_then(|n| n.temp) {
            lines.push(line("gpu_hot", format!("Heat of {name}"), fmt_temp(t as f32, 0), fmt_temp(set.alert_gpu_c, 0), t as f32 / 110.0, set.alert_gpu_c / 110.0));
        }
    }
    if let Some(t) = snap.cpu.temp_c {
        lines.push(line("cpu_hot", "Heat of the processor".to_owned(), fmt_temp(t, 0), fmt_temp(set.alert_cpu_c, 0), t / 110.0, set.alert_cpu_c / 110.0));
    }
    lines.push(line("ram", "Memory in use".to_owned(), percent(snap.mem.load_pct), percent(set.alert_ram_pct), snap.mem.load_pct / 100.0, set.alert_ram_pct / 100.0));
    for v in snap.volumes.iter().filter(|v| win::is_volume(&v.name)) {
        let (Some(free_mb), Some(free_pct)) = (v.free_mb, v.free_pct) else { continue };
        let (free, whole) = (free_mb / 1024.0, free_mb / 1024.0 * 100.0 / (free_pct as f64).max(0.01));
        let limit = set.alert_disk_gb as f64;
        let share = |left: f64| (1.0 - left / whole.max(1.0)).clamp(0.0, 1.0) as f32;
        lines.push(line("disk_low", format!("Free on {}", v.name), format!("{free:.1} GB"), format!("{limit:.0} GB"), share(free), share(limit)));
    }
    lines
}

/// Where the values stand that have a limit, each with a mark at its limit.
fn limits_card(flow: &mut Flow, cx: &TabCtx, set: &UserSettings) {
    const ROW: f32 = 28.0;
    let lines = near(cx, set);
    flow.card(|ui| {
        section_icon(ui, Icon::Gauge, "NOW AND YOUR LIMITS", Some("the line in a bar is the limit"));
        ui.spacing_mut().item_spacing.y = 0.0;
        let natural = lines.len() as f32 * ROW;
        let high = (fill_height(ui, natural, natural * 1.8) / lines.len() as f32).max(ROW);
        for of in &lines {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
            let painter = ui.painter();
            let color = match () {
                _ if !of.told => DIM(),
                _ if of.over => RED,
                _ if of.share > of.mark * 0.93 => AMBER,
                _ => accent(),
            };
            let words = rect.center().y - 5.0;
            let small = FontId::proportional(10.5);
            let limit = painter.text(pos2(rect.right(), words), Align2::RIGHT_CENTER, format!(" / {}", of.limit), small, DIM());
            let value = painter.text(pos2(limit.left(), words), Align2::RIGHT_CENTER, &of.value, FontId::monospace(11.5), if of.over && of.told { RED } else { TEXT() });
            let (name, font) = fit_text(painter, &of.name, 11.5, 9.5, value.left() - rect.left() - 10.0, MUTED());
            painter.text(pos2(rect.left(), words), Align2::LEFT_CENTER, name, font, MUTED());
            let bar = Rect::from_min_max(pos2(rect.left(), rect.center().y + 5.0), pos2(rect.right(), rect.center().y + 10.0));
            painter.rect_filled(bar, 3.0, TRACK());
            painter.rect_filled(bar.with_max_x(bar.left() + (bar.width() * of.share.clamp(0.0, 1.0)).max(4.0)), 3.0, color);
            let mark = bar.left() + bar.width() * of.mark.clamp(0.0, 1.0);
            painter.line_segment([pos2(mark, bar.top() - 3.0), pos2(mark, bar.bottom() + 3.0)], stroke(1.6, TEXT()));
            response.on_hover_text(match (of.told, of.over) {
                (false, _) => "Switched off in \"What to tell me\".",
                (_, true) => "Over your limit: Pulse has told you, or does when it stays like this.",
                _ => "Below your limit.",
            });
        }
    });
}

/// `chime::play` returns when the sound is over.
fn play(kind: &str, volume: f32) {
    if kind == "off" {
        return;
    }
    let kind = kind.to_owned();
    let _ = std::thread::Builder::new().name("sound".to_owned()).spawn(move || crate::chime::play(&kind, Level::Good, volume));
}

/// Messages to a phone: through ntfy, Telegram or a Discord channel.
pub fn phone_card(flow: &mut Flow, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    let Some(services) = engine::get() else { return };
    let set = &mut state.settings;
    let used = if set.telegram_on && !set.ntfy_on {
        Channel::Telegram
    } else if set.discord_on && !set.ntfy_on {
        Channel::Discord
    } else {
        Channel::Ntfy
    };
    let open = view.phone.unwrap_or(used);
    flow.card(|ui| {
        let on = [set.ntfy_on, set.telegram_on, set.discord_on].iter().filter(|on| **on).count();
        section(ui, "ON YOUR PHONE", Some(if on > 0 { "on" } else { "off" }));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            for (channel, name, on, hint) in [
                (Channel::Ntfy, "ntfy", set.ntfy_on, "Free app for Android and iPhone, no account"),
                (Channel::Telegram, "Telegram", set.telegram_on, "Through a bot of your own"),
                (Channel::Discord, "Discord", set.discord_on, "Into a channel of your server"),
            ] {
                let icon = on.then_some(Icon::Check);
                if pill_button(ui, icon, name, open == channel, accent()).on_hover_text(hint).clicked() {
                    view.phone = Some(channel);
                }
            }
        });
        ui.add_space(2.0);
        match open {
            Channel::Telegram => telegram(ui, cx, services, set),
            Channel::Discord => discord(ui, cx, services, set),
            _ => ntfy(ui, cx, services, set, view),
        }
    });
}

fn small(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(10.5).color(MUTED())).wrap());
}

/// "1  Install the app …"
fn step(ui: &mut Ui, number: usize, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        let (at, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        ui.painter().circle_filled(at.center(), 8.0, accent().gamma_multiply(0.22));
        ui.painter().text(at.center(), Align2::CENTER_CENTER, number.to_string(), FontId::proportional(10.0), TEXT());
        ui.add(egui::Label::new(RichText::new(text).size(11.0).color(TEXT())).wrap());
    });
}

fn ntfy(ui: &mut Ui, cx: &TabCtx, services: &Services, set: &mut UserSettings, view: &mut View) {
    let topic = set.ntfy_topic.trim().to_owned();
    if topic.is_empty() {
        small(ui, "ntfy is a free app for Android and iPhone that needs no account. Pulse makes up a channel name that nobody can guess, and the phone listens to it.");
        ui.add_space(4.0);
        if action_button(ui, Some(Icon::Phone), "Make my channel", accent(), true).clicked() {
            set.ntfy_topic = alerts::random_topic();
            set.ntfy_on = true;
        }
        return;
    }
    let server = set.ntfy_server.trim().trim_end_matches('/').to_owned();
    let address = format!("{server}/{topic}");
    ui.horizontal_top(|ui| {
        if ui.available_width() > 300.0 {
            qr_code(ui, &address, view);
            ui.add_space(4.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            step(ui, 1, "Install the app \"ntfy\" on the phone.");
            step(ui, 2, "In the app press + and enter this name, or scan the code to follow it in the browser:");
            let (name, font) = fit_mono(ui.painter(), &topic, 12.5, 9.5, ui.available_width(), accent());
            ui.label(RichText::new(name).font(font).color(accent()));
            let time = ui.input(|i| i.time);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                let copied = time - view.copied < 2.0;
                if ghost_button(ui, Some(if copied { Icon::Check } else { Icon::Doc }), if copied { "Copied" } else { "Copy" }, accent()).clicked() {
                    ui.ctx().copy_text(topic.clone());
                    view.copied = time;
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
                }
                if ghost_button(ui, Some(Icon::Refresh), "New name", accent()).on_hover_text("Makes up another channel. The phone has to follow the new name then.").clicked() {
                    set.ntfy_topic = alerts::random_topic();
                }
            });
            step(ui, 3, "Send a test.");
        });
    });
    switch_row_with(ui, &mut set.ntfy_on, "Send alerts here", "", "", 0.0, |_| {});
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if action_button(ui, Some(Icon::Phone), "Send a test", accent(), true).clicked() {
            alerts::test(&services.alerts, Channel::Ntfy, cx.snap.t_unix);
        }
        if ghost_button(ui, Some(Icon::Globe), "Look in the browser", accent()).on_hover_text(&address).clicked() {
            win::shell_open(&address);
        }
    });
    delivery_line(ui, services, Channel::Ntfy, cx, "Nothing sent since Pulse was started.");
    field_row(ui, "Server", |ui| {
        ui.add(egui::TextEdit::singleline(&mut set.ntfy_server).desired_width(170.0)).on_hover_text("Leave it as it is unless you run a server of your own");
    });
    small(ui, "Whoever knows the name can read the messages, so keep it to yourself. They say which program it is about and the name of this PC.");
}

/// The address as a QR code with whole screen pixels per square.
fn qr_code(ui: &mut Ui, address: &str, view: &mut View) {
    if view.qr.as_ref().map(|(text, _)| text != address).unwrap_or(true) {
        let Ok(code) = qrcodegen::QrCode::encode_text(address, qrcodegen::QrCodeEcc::Medium) else { return };
        const MARGIN: i32 = 4;
        let side = (code.size() + 2 * MARGIN) as usize;
        let mut picture = egui::ColorImage::new([side, side], Color32::WHITE);
        for y in 0..side {
            for x in 0..side {
                if code.get_module(x as i32 - MARGIN, y as i32 - MARGIN) {
                    picture.pixels[y * side + x] = Color32::BLACK;
                }
            }
        }
        view.qr = Some((address.to_owned(), ui.ctx().load_texture("ntfy_qr", picture, egui::TextureOptions::NEAREST)));
    }
    let Some((_, texture)) = &view.qr else { return };
    let scale = ui.ctx().pixels_per_point();
    let modules = texture.size()[0] as f32;
    let size = modules * (124.0 * scale / modules).floor().max(1.0) / scale;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let corner = pos2((rect.left() * scale).round() / scale, (rect.top() * scale).round() / scale);
    let rect = Rect::from_min_size(corner, vec2(size, size));
    ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    response.on_hover_text(format!("Scan it with the camera of the phone:\n{address}"));
}

fn telegram(ui: &mut Ui, cx: &TabCtx, services: &Services, set: &mut UserSettings) {
    step(ui, 1, "In Telegram write /newbot to @BotFather. It gives you a token for your own bot.");
    step(ui, 2, "Paste the token here:");
    ui.add(egui::TextEdit::singleline(&mut set.telegram_token).password(true).desired_width(f32::INFINITY).hint_text(hint("123456789:AA…")));
    step(ui, 3, "Open your new bot, press Start, then:");
    let found = services.alerts.lock().ok().and_then(|mut st| st.telegram_chat.take_if(|answer| answer.is_ok()).or_else(|| st.telegram_chat.clone()));
    if let Some(Ok(chat)) = &found {
        set.telegram_chat = chat.clone();
        set.telegram_on = true;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if ghost_button(ui, Some(Icon::Search), "Find my chat", accent()).clicked() {
            alerts::find_telegram_chat(&services.alerts, &set.telegram_token);
        }
        let ready = !set.telegram_chat.trim().is_empty();
        if action_button(ui, Some(Icon::Phone), "Send a test", accent(), ready).clicked() && ready {
            alerts::test(&services.alerts, Channel::Telegram, cx.snap.t_unix);
        }
    });
    match &found {
        Some(Err(why)) => {
            ui.add(egui::Label::new(RichText::new(format!("No chat found: {why}")).size(10.5).color(RED)).wrap());
        }
        _ if !set.telegram_chat.trim().is_empty() => {
            ui.label(RichText::new(format!("Chat found: {}", set.telegram_chat.trim())).size(10.5).color(GREEN));
        }
        _ => {}
    }
    switch_row(ui, &mut set.telegram_on, "Send alerts here", "");
    delivery_line(ui, services, Channel::Telegram, cx, "Nothing sent since Pulse was started.");
    small(ui, here!("The token is kept as plain text in Pulse-data\\settings.txt next to Pulse.exe. Do not share that file."));
}

fn discord(ui: &mut Ui, cx: &TabCtx, services: &Services, set: &mut UserSettings) {
    step(ui, 1, "In Discord open the settings of a channel of your server, then Integrations, then Webhooks.");
    step(ui, 2, "Make a new webhook, copy its address and paste it here:");
    ui.add(egui::TextEdit::singleline(&mut set.discord_url).password(true).desired_width(f32::INFINITY).hint_text(hint("https://discord.com/api/webhooks/…")));
    let ready = !set.discord_url.trim().is_empty();
    ui.add_space(2.0);
    if action_button(ui, Some(Icon::Phone), "Send a test", accent(), ready).clicked() && ready {
        alerts::test(&services.alerts, Channel::Discord, cx.snap.t_unix);
    }
    switch_row(ui, &mut set.discord_on, "Send alerts here", "");
    delivery_line(ui, services, Channel::Discord, cx, "Nothing sent since Pulse was started.");
    small(ui, here!("Everybody in that channel sees the messages. The address is kept as plain text in Pulse-data\\settings.txt next to Pulse.exe."));
}
