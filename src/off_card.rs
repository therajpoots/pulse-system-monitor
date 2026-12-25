//! The card of the planned shutdown: what is to happen and when, and while a plan is on, how long it
//! still takes.

use egui::{vec2, Color32, RichText, Ui};

use crate::engine;
use crate::icons::Icon;
use crate::offtimer::{self, Phase, Story};
use crate::settings::UserSettings;
use crate::shell::clock_left;
use crate::tabs::{TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;

const WHEN: [(&str, &str, &str); 5] = [
    ("in", "In a while", "After so many minutes, whatever is running"),
    ("at", "At a time", "Once, or on chosen days of the week"),
    ("program", "Program ends", "When a program has ended: a render, a copy or an update that runs through the night"),
    ("download", "Download done", "When the network has been quiet for some minutes"),
    ("idle", "Nobody here", "After some time without mouse and keyboard. A film, a call or a GPU job holds it off"),
];

/// Names of the running programs that somebody might wait for, the largest first.
fn programs(cx: &TabCtx) -> Vec<String> {
    const OWN: [&str; 3] = ["pulse", "system", "idle"];
    let mut names: Vec<(u64, String)> = Vec::new();
    for p in cx.snap.processes.iter().filter(|p| !OWN.contains(&p.name.to_lowercase().as_str())) {
        match names.iter_mut().find(|(_, name)| name.eq_ignore_ascii_case(&p.name)) {
            Some((memory, _)) => *memory += p.ws_private,
            None => names.push((p.ws_private, p.name.clone())),
        }
    }
    names.sort_by(|a, b| b.cmp(a));
    names.into_iter().take(80).map(|(_, name)| name).collect()
}

/// "It shuts down today 23:30."
fn preview(set: &UserSettings, now: f64, utc_offset: i64) -> Option<String> {
    let verb = match set.off_action.as_str() {
        "restart" => "restarts",
        "sleep" => "goes to sleep",
        "hibernate" => "hibernates",
        _ => "shuts down",
    };
    let planned = UserSettings { off_from: now, ..set.clone() };
    let when = match set.off_when.as_str() {
        "in" | "at" => {
            let time = when_words(offtimer::due(&planned, now, utc_offset)?, now, utc_offset);
            if set.off_when == "at" && set.off_days != 0 {
                format!("{}, next {time}", offtimer::days_in_words(set.off_days))
            } else {
                time
            }
        }
        "program" if set.off_program.is_empty() => return None,
        "program" => format!("when {} has ended", set.off_program),
        "download" => format!("when less than {} KB/s have been moved for {}", set.off_speed, minutes(set.off_quiet)),
        _ => format!("after {} without mouse and keyboard", minutes(set.off_idle)),
    };
    Some(format!("The PC {verb} {when}."))
}

fn when_words(t: f64, now: f64, utc_offset: i64) -> String {
    crate::when::friendly(t, now, utc_offset)
}

/// "45 min", "2 h", "1 h 30 min"
pub fn minutes(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// "12:05" under an hour, then "2 h 14 min".
fn left_words(seconds: f64) -> String {
    if seconds < 3600.0 {
        clock_left(seconds)
    } else {
        minutes((seconds / 60.0).ceil() as u32)
    }
}

pub fn content(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let Some(services) = engine::get() else { return };
    if state.settings.off_on {
        planned(ui, cx, services, &state.settings);
        return;
    }
    let caps = services.awake.lock().map(|awake| awake.caps).unwrap_or_default();
    let set = &mut state.settings;
    ui.spacing_mut().item_spacing.y = 6.0;
    let mut off = Vec::new();
    if !caps.sleep {
        off.push("sleep");
    }
    if !caps.hibernate {
        off.push("hibernate");
    }
    let what = offtimer::ACTIONS.map(|(key, name)| (key, name, ""));
    if let Some(key) = choices(ui, &set.off_action, &what, &off) {
        set.off_action = key.to_owned();
    }
    if let Some(key) = choices(ui, &set.off_when, &WHEN, &[]) {
        set.off_when = key.to_owned();
    }
    match set.off_when.as_str() {
        "in" => {
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(26.0);
                ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                ui.add(egui::DragValue::new(&mut set.off_minutes).range(1..=1440).suffix(" min"));
                for (quick, name) in [(30, "30 min"), (60, "1 h"), (120, "2 h"), (240, "4 h")] {
                    if pill_button(ui, None, name, set.off_minutes == quick, BLUE).clicked() {
                        set.off_minutes = quick;
                    }
                }
            });
        }
        "at" => {
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(26.0);
                ui.spacing_mut().item_spacing = vec2(3.0, 5.0);
                let (mut hour, mut minute) = (set.off_at / 60, set.off_at % 60);
                let two = |value: f64, _: std::ops::RangeInclusive<usize>| format!("{value:02.0}");
                ui.add(egui::DragValue::new(&mut hour).range(0..=23).custom_formatter(two)).on_hover_text("Drag it, or click and type");
                ui.label(RichText::new(":").size(13.0).color(TEXT()));
                ui.add(egui::DragValue::new(&mut minute).range(0..=59).custom_formatter(two)).on_hover_text("Drag it, or click and type");
                set.off_at = hour * 60 + minute;
                ui.add_space(5.0);
                for (day, name) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].into_iter().enumerate() {
                    if pill_button(ui, None, name, set.off_days & (1 << day) != 0, BLUE).on_hover_text("Chosen days repeat every week. Without a day it happens once.").clicked() {
                        set.off_days ^= 1 << day;
                    }
                }
            });
        }
        "program" => {
            field_row(ui, "Program", |ui| {
                let shown = if set.off_program.is_empty() { "Choose one" } else { set.off_program.as_str() }.to_owned();
                egui::ComboBox::from_id_salt("program to wait for").width(190.0).height(300.0).selected_text(shown).show_ui(ui, |ui| {
                    for name in programs(cx) {
                        ui.selectable_value(&mut set.off_program, name.clone(), name);
                    }
                });
            });
        }
        "download" => {
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(26.0);
                ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                ui.label(RichText::new("Less than").size(12.0).color(TEXT()));
                ui.add(egui::DragValue::new(&mut set.off_speed).range(1..=100_000).suffix(" KB/s"));
                ui.label(RichText::new("for").size(12.0).color(TEXT()));
                ui.add(egui::DragValue::new(&mut set.off_quiet).range(1..=240).suffix(" min"));
            });
        }
        _ => {
            field_row(ui, "Without mouse and keyboard for", |ui| {
                ui.add(egui::DragValue::new(&mut set.off_idle).range(5..=1440).suffix(" min"));
            });
        }
    }
    let words = preview(set, cx.snap.t_unix, cx.utc_offset);
    ui.horizontal(|ui| {
        if action_button(ui, Some(Icon::Clock), "Plan it", accent(), words.is_some()).clicked() {
            offtimer::make(set);
        }
        let words = words.unwrap_or_else(|| "Choose the program first.".to_owned());
        ui.add(egui::Label::new(RichText::new(words).size(11.0).color(MUTED())).wrap());
    });
    if !matches!(set.off_when.as_str(), "in" | "at") {
        switch_row(ui, &mut set.off_every, "Every time", "Off: once only");
    }
    if matches!(set.off_action.as_str(), "shutdown" | "restart") {
        switch_row(ui, &mut set.off_force, "Also close programs with unsaved work", "Off: such a program can keep the PC on. On: what is not saved is lost");
    }
}

/// A plan is on: a ring with the time that is left, and the way out.
fn planned(ui: &mut Ui, cx: &TabCtx, services: &engine::Services, set: &UserSettings) {
    let now = crate::when::now();
    let (phase, story, next) = match services.off.lock() {
        Ok(st) => (st.phase, st.story.clone(), offtimer::next(&st, set, cx.utc_offset)),
        Err(_) => return,
    };
    let action = offtimer::name(&set.off_action);
    let (title, share, ring, words) = match (next, &story) {
        (Some(due), _) if matches!(set.off_when.as_str(), "in" | "at") || !matches!(phase, Phase::Waiting | Phase::Off) => {
            let left = (due - now).max(0.0);
            // a plan for tonight fills up over the last hours, not over days
            let whole = (due - set.off_from).clamp(60.0, 12.0 * 3600.0);
            let days = if set.off_when == "at" { offtimer::days_in_words(set.off_days) } else { String::new() };
            let words = if days.is_empty() { format!("in {}", left_words(left)) } else { format!("in {}, {days}", left_words(left)) };
            (format!("{action} {}", when_words(due, now, cx.utc_offset)), left / whole, left_words(left), words)
        }
        (_, Story::Program { name, running }) => {
            let words = if *running { format!("{name} is still running.") } else { format!("Waits until {name} has run and ended.") };
            (format!("{action} when {name} has ended"), 1.0, "…".to_owned(), words)
        }
        (_, Story::Download { rate, begun, quiet_s }) => {
            let asked = set.off_quiet as f64 * 60.0;
            let words = match (begun, *quiet_s > 0.0) {
                (false, _) => format!("Waits for the download to begin; the network moves {rate:.0} KB/s."),
                (true, false) => format!("It goes on with {}.", fmt_net_rate(rate * 1000.0)),
                (true, true) => format!("Quiet for {} of {}.", clock_left(*quiet_s), minutes(set.off_quiet)),
            };
            (format!("{action} when the download is done"), if *begun { 1.0 - quiet_s / asked } else { 1.0 }, clock_left((asked - quiet_s).max(0.0)), words)
        }
        (_, Story::Idle { untouched_s, held }) => {
            let asked = set.off_idle as f64 * 60.0;
            let words = if held.is_empty() { format!("Nobody has touched the PC for {} of {}.", clock_left(*untouched_s), minutes(set.off_idle)) } else { format!("Held off: {held}.") };
            (format!("{action} when nobody is here"), 1.0 - untouched_s / asked, left_words((asked - untouched_s).max(0.0)), words)
        }
        _ => (format!("{action} is planned"), 1.0, "…".to_owned(), String::new()),
    };
    let soon = next.is_some_and(|due| due - now < 600.0);
    let color: Color32 = if soon { AMBER } else { accent() };
    ui.horizontal(|ui| {
        progress_ring(ui, 92.0, share as f32, color, &ring, "");
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(title).size(16.0).strong().color(TEXT())).wrap());
            if !words.is_empty() {
                ui.add(egui::Label::new(RichText::new(words).size(11.5).color(if soon { AMBER } else { MUTED() })).wrap());
            }
            let hint = if crate::tray::AVAILABLE { "Pulse has to keep running for it; hidden next to the clock is enough. A minute before it asks." } else { "Pulse has to keep running for it; minimised is enough. A minute before it asks." };
            ui.add(egui::Label::new(RichText::new(hint).size(10.0).color(DIM())).wrap());
        });
    });
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if ghost_button(ui, Some(Icon::Close), "Cancel the plan", RED).clicked() {
            services.send(engine::UiCmd::PlanOver);
        }
        if next.is_some() {
            if ghost_button(ui, Some(Icon::Clock), "30 min later", accent()).clicked() {
                offtimer::later(services, set, 1800.0);
            }
        }
        if offtimer::repeats(set) && set.off_when == "at" && ghost_button(ui, Some(Icon::Calendar), "Skip the next time", MUTED()).clicked() {
            offtimer::cancel(services, set);
        }
    });
    if next.is_some() || !matches!(story, Story::Program { .. }) {
        crate::theme::repaint_in(ui.ctx(), std::time::Duration::from_millis(1000));
    }
}

/// "Shut down 23:30", then only the time: for the line at the bottom and the menu of the icon.
pub fn short(services: &engine::Services, set: &UserSettings, utc_offset: i64) -> Option<[String; 2]> {
    if !set.off_on {
        return None;
    }
    let action = offtimer::name(&set.off_action);
    let next = services.off.lock().ok().and_then(|st| offtimer::next(&st, set, utc_offset));
    Some(match (next, set.off_when.as_str()) {
        (Some(due), "in" | "at") => {
            let time = crate::when::time(due, utc_offset);
            [format!("{action} {time}"), time]
        }
        (_, "program") => [format!("{action} after {}", set.off_program), action.to_owned()],
        (_, "download") => [format!("{action} after the download"), action.to_owned()],
        _ => [format!("{action} when idle"), action.to_owned()],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_in_words() {
        const HERE: i64 = 5 * 3600;
        let now = crate::when::unix(2026, 12, 23, 20.0 * 3600.0, HERE);
        let set = |when: &str| UserSettings { off_when: when.to_owned(), off_at: 23 * 60 + 30, off_minutes: 90, ..UserSettings::default() };
        assert_eq!(preview(&set("in"), now, HERE).as_deref(), Some("The PC shuts down today 21:30."));
        assert_eq!(preview(&set("at"), now, HERE).as_deref(), Some("The PC shuts down today 23:30."));
        let days = UserSettings { off_days: 0x1F, off_action: "sleep".to_owned(), ..set("at") };
        assert_eq!(preview(&days, now, HERE).as_deref(), Some("The PC goes to sleep Monday to Friday, next today 23:30."));
        assert_eq!(preview(&set("program"), now, HERE), None);
        assert_eq!((minutes(90), minutes(120), minutes(5)), ("1 h 30 min".to_owned(), "2 h".to_owned(), "5 min".to_owned()));
        assert_eq!((left_words(3599.0), left_words(8000.0)), ("59:59".to_owned(), "2 h 14 min".to_owned()));
    }
}
