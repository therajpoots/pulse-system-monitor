//! The best clock of the graphics card, above whatever page is shown: speed and power over the highest
//! clock, the two clocks worth holding, and the profiles that hold them.

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui, UiBuilder};

use crate::hold;
use crate::icons::{self, Icon};
use crate::plot::{Across, Line, Plot};
use crate::profiles::{self, Item, GAMING, KEEP, QUIET, TRAINING};
use crate::shell::{notice, Popup};
use crate::tabs::{TabCtx, TabState};
use crate::tabs_leaks::step as numbered;
use crate::theme::*;
use crate::tune::{self, Advice, Outcome, Progress, State, Step};
use crate::when;
use crate::widgets::*;

const GAP: f32 = 10.0;
/// Where a graphics card counts as hot, in °C.
const HOT: f32 = 87.0;
/// A card with a clock to choose, and the least width at which two of them stand side by side.
const CARD_H: f32 = 142.0;
const CARD_W: f32 = 270.0;

#[derive(Default)]
pub struct View {
    popup: Popup,
}

/// Opens it from a page that only has the drawing surface.
pub fn ask(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(Id::new("open_best_clock"), true));
}

pub fn show(ctx: &egui::Context, cx: &TabCtx, state: &mut TabState) {
    let asked = ctx.data_mut(|data| data.remove_temp::<bool>(Id::new("open_best_clock"))).is_some();
    let mut view = std::mem::take(&mut state.tune);
    if asked {
        view.popup.open(ctx);
    }
    if view.popup.is_open() {
        let before = state.settings.clone();
        // before the first test there is only the explanation
        let tune = tune::state();
        let refused = tune.problem.is_some() || matches!(hold::job().said(), Some((false, _)));
        let high = if tune.run.is_some() || tune.outcome.is_some() { 620.0 } else if refused { 262.0 } else { 214.0 };
        view.popup.show(ctx, "best_clock", vec2(880.0, high), false, |ui| page(ui, cx, state, &tune));
        if state.settings != before {
            state.actions.settings_changed = true;
        }
    }
    state.tune = view;
}

fn page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, tune: &State) {
    head(ui, cx, state, tune);
    ui.add_space(8.0);
    // what went wrong stands above everything else
    let refused = hold::job().said().filter(|(worked, _)| !worked).map(|(_, why)| why);
    if let Some(why) = tune.problem.clone().or(refused).filter(|_| tune.run.is_none()) {
        notice(ui, Icon::Warn, AMBER, &why);
        ui.add_space(6.0);
    }
    match (&tune.run, tune.outcome.as_deref()) {
        (Some(run), _) => {
            running(ui, run);
            ui.add_space(8.0);
            let height = ui.available_height();
            curves(ui, &run.done, None, height);
        }
        (None, Some(outcome)) => {
            let height = ui.available_height();
            egui::ScrollArea::vertical().id_salt("best clock").auto_shrink([false, false]).max_height(height).show(ui, |ui| found(ui, cx, state, outcome, height));
        }
        (None, None) => how_it_goes(ui),
    }
}

fn head(ui: &mut Ui, cx: &TabCtx, state: &TabState, tune: &State) {
    let (color, verdict) = match (&tune.run, &tune.outcome) {
        (Some(_), _) if hold::job().running().is_some() => (AMBER, "Windows asks you".to_owned()),
        (Some(_), _) => (accent(), "measuring".to_owned()),
        (None, Some(outcome)) => (GREEN, format!("measured {}", when::ago(outcome.at, cx.snap.t_unix))),
        (None, None) => (MUTED(), "not measured yet".to_owned()),
    };
    const BUTTON: f32 = 128.0;
    ui.horizontal(|ui| {
        let (sign, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
        ui.painter().circle_filled(sign.center(), 27.0, color.gamma_multiply(0.14));
        ui.painter().circle_stroke(sign.center(), 27.0, stroke(2.0, color.gamma_multiply(0.6)));
        icons::draw(ui.painter(), sign.shrink(16.0), Icon::Gauge, color);
        ui.add_space(6.0);
        let width = (ui.available_width() - BUTTON).max(150.0);
        ui.allocate_ui_with_layout(vec2(width, 56.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Best clock").size(18.0).strong().color(TEXT()));
                status_pill(ui, &verdict, color, tune.run.is_some());
            });
            let card = tune.outcome.as_ref().map(|outcome| outcome.card.clone()).or_else(|| cx.snap.gpus.iter().find(|gpu| gpu.nvml.is_some()).map(|gpu| gpu.name.clone())).unwrap_or_default();
            let known = tune.outcome.as_ref().and_then(|outcome| outcome.sentence());
            let text = format!("{card}: {}", known.as_deref().unwrap_or("the last bit of clock costs the most power. Pulse measures how much on this card, and what a lower one brings."));
            ui.add(egui::Label::new(RichText::new(text).size(11.5).color(MUTED())).wrap());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if tune.run.is_some() {
                if ghost_button(ui, Some(Icon::Close), "Stop", RED).clicked() {
                    tune::stop();
                }
            } else {
                let words = if tune.outcome.is_some() { "Measure again" } else { "Measure" };
                let tip = "The card works at full load for about a minute. Close games and other jobs on it first.";
                if action_button(ui, Some(Icon::Play), words, accent(), true).on_hover_text(tip).clicked() {
                    hold::job().forget();
                    tune::start(ui.ctx(), &state.settings, cx.info);
                }
            }
        });
    });
}

fn how_it_goes(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 9.0;
    section_icon(ui, Icon::List, "HOW IT GOES", None);
    let steps = [
        "Windows asks you once: only a program with administrator rights may set the clock.",
        "For about a minute the card multiplies matrices, as it does when it trains an AI: first as fast as it likes, then with eight lower clocks.",
        "Pulse reads speed, power and temperature at every one of them, and shows where a watt does the most work.",
        "Nothing stays changed. You decide which profile holds the clock; without a profile, and when Pulse closes, the card is free again.",
    ];
    for (n, words) in steps.iter().enumerate() {
        numbered(ui, n + 1, words);
    }
}

fn running(ui: &mut Ui, run: &Progress) {
    let of = run.done.len() + 1;
    let tried = if run.most == 0 { "without a limit".to_owned() } else { format!("at most {} MHz", group_thousands(u64::from(run.most))) };
    let shown = |value: f32, text: String| if value > 0.0 { text } else { dash() };
    let tiles = [
        (format!("{of} of 9"), "clock in test", accent(), tried),
        (shown(run.now.clock, format!("{:.0} MHz", run.now.clock)), "clock now", CYAN, String::new()),
        (shown(run.now.watts, format!("{:.1} W", run.now.watts)), "power now", ORANGE, String::new()),
        (shown(run.now.celsius, format!("{:.0} °C", run.now.celsius)), "temperature", temp_color(run.now.celsius, HOT), String::new()),
    ];
    number_tiles(ui, 130.0, &tiles);
    ui.add_space(8.0);
    progress_bar(ui, "best clock", run.fraction, accent(), true);
}

/// Speed, power and work per watt over the clock, all in percent of the card without a limit.
fn curves(ui: &mut Ui, steps: &[Step], outcome: Option<&Outcome>, height: f32) {
    let top = ui.cursor().top();
    section_icon(ui, Icon::Chart, "SPEED AND POWER OVER THE CLOCK", Some("100 % = without a limit"));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (name, color) in [("speed", CYAN), ("power", ORANGE), ("work per watt", GREEN)] {
            tag(ui, name, color);
        }
    });
    ui.add_space(4.0);
    let height = (height - (ui.cursor().top() - top)).max(110.0);
    let Some(free) = steps.first().filter(|_| steps.len() >= 2) else {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        ui.painter().rect_filled(rect, 6.0, chart_bg());
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "The card warms up; the first points follow.", FontId::proportional(11.0), DIM());
        return;
    };
    let line = |name: &str, color: Color32, of: fn(&Step) -> f32| {
        let points = steps.iter().rev().map(|step| (f64::from(step.clock), f64::from(of(step) / of(free).max(1e-9) * 100.0))).collect();
        Line::new(name, color, points, "%").decimals(0).dots()
    };
    let lines = [line("speed", CYAN, |step| step.speed), line("power", ORANGE, |step| step.watts), line("work per watt", GREEN, Step::per_watt)];
    let highest = lines.iter().flat_map(|line| line.points.iter().map(|point| point.1)).fold(100.0, f64::max);
    let mut marks = Vec::new();
    for (advice, step) in outcome.map_or(Vec::new(), Outcome::offers) {
        let words = match advice {
            Advice::MostWork => "most work per watt",
            Advice::NearlyFull => "nearly full speed",
            Advice::Cool => "cool and quiet",
        };
        marks.push((f64::from(step.clock), color_of(advice), words.to_owned()));
    }
    let plot = Plot { across: Across::Count("MHz"), height, range: Some((0.0, highest * 1.08)), marks, legend: false, ..Plot::default() };
    plot.show(ui, Id::new("best clock curves"), &lines);
}

fn found(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, outcome: &Outcome, height: f32) {
    let Some(free) = outcome.free() else { return };
    let offers = outcome.offers();
    let width = ui.available_width();
    let beside = width >= 2.0 * CARD_W + GAP;
    let holder = [TRAINING, GAMING, QUIET].into_iter().find(|key| holds(state, key).is_some());
    let below = if beside { CARD_H } else { 2.0 * CARD_H + GAP } + GAP + if holder.is_some() { 34.0 } else { 0.0 };
    // the spaces egui puts between the parts belong to the height, too
    let between = 4.0 * ui.spacing().item_spacing.y + 2.0;
    curves(ui, &outcome.steps, Some(outcome), (height - below - between).max(170.0));
    ui.add_space(GAP);

    let best = outcome.best().map_or(0, |best| best.most);
    let each = if beside && offers.len() > 1 { (width - GAP) / 2.0 } else { width };
    let (area, _) = ui.allocate_exact_size(vec2(width, if beside { CARD_H } else { 2.0 * CARD_H + GAP }), Sense::hover());
    for (n, (advice, step)) in offers.into_iter().enumerate() {
        let place = if beside { vec2(n as f32 * (each + GAP), 0.0) } else { vec2(0.0, n as f32 * (CARD_H + GAP)) };
        let title = match advice {
            _ if step.most == 0 => "FULL SPEED",
            Advice::MostWork => "MOST WORK PER WATT",
            Advice::Cool => "COOL AND QUIET",
            Advice::NearlyFull if step.most == best => "NEARLY FULL SPEED AND MOST WORK PER WATT",
            Advice::NearlyFull => "NEARLY FULL SPEED",
        };
        let words = match step.most {
            0 => "Without a limit this card does the most with its power.".to_owned(),
            _ => format!("{:.0} W instead of {:.0} W. A job of an hour takes {:.0} minutes longer.", step.watts, free.watts, outcome.longer(step)),
        };
        offer(ui, cx, state, Rect::from_min_size(area.min + place, vec2(each, CARD_H)), title, color_of(advice), step, free, &words);
    }
    let Some(holder) = holder else { return };
    ui.add_space(6.0);
    if hold::wish(&state.settings, cx.info).clock > 0 {
        crate::tabs_control::held_line(ui, cx, &state.settings);
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        status_pill(ui, &format!("{} is off, so the card is free", profiles::title(holder)), MUTED(), false);
        if ghost_button(ui, Some(Icon::Power), "Switch it on", accent()).clicked() {
            profiles::choose(&mut state.settings, holder);
            hold::ask(ui.ctx(), &state.settings, cx.info);
        }
    });
}

fn color_of(advice: Advice) -> Color32 {
    match advice {
        Advice::MostWork => GREEN,
        Advice::NearlyFull => CYAN,
        Advice::Cool => BLUE,
    }
}

fn holds(state: &TabState, key: &str) -> Option<u16> {
    profiles::definition(&state.settings, key).get(Item::Clock)?.parse().ok()
}

/// One clock worth holding: what it does, and the profiles that hold it.
#[allow(clippy::too_many_arguments)]
fn offer(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, rect: Rect, title: &str, color: Color32, step: &Step, free: &Step, words: &str) {
    ui.painter().rect_filled(rect, 9.0, faint(5));
    ui.painter().rect_stroke(rect, 9.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
    ui.painter().rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 12.0), vec2(3.0, rect.height() - 24.0)), 2.0, color);
    let inner = rect.shrink2(vec2(14.0, 10.0));
    let mut ui = ui.new_child(UiBuilder::new().id_salt(title).max_rect(inner).layout(Layout::top_down(Align::Min)));
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 5.0;
    ui.label(RichText::new(title).size(10.0).color(color));

    let (row, _) = ui.allocate_exact_size(vec2(inner.width(), 30.0), Sense::hover());
    let clock = if step.most == 0 { "no limit".to_owned() } else { format!("{} MHz", group_thousands(u64::from(step.most))) };
    let (clock, font) = fit_mono(ui.painter(), &clock, 21.0, 13.0, row.width() * 0.42, TEXT());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, clock, font, TEXT());
    let share = |of: fn(&Step) -> f32| format!("{:.0} %", of(step) / of(free).max(1e-9) * 100.0);
    let numbers = [(share(|step| step.speed), "speed", CYAN), (share(|step| step.watts), "power", ORANGE), (format!("{:.0} °C", step.celsius), "heat", temp_color(step.celsius, HOT))];
    let place = row.width() * 0.56 / 3.0;
    for (n, (value, name, ink)) in numbers.into_iter().enumerate() {
        let x = row.right() - place * (2 - n) as f32;
        ui.painter().text(pos2(x, row.top() + 9.0), Align2::RIGHT_CENTER, value, FontId::monospace(13.0), ink);
        ui.painter().text(pos2(x, row.top() + 24.0), Align2::RIGHT_CENTER, name, FontId::proportional(9.5), MUTED());
    }

    let galley = ui.painter().layout(words.to_owned(), FontId::proportional(11.0), MUTED(), inner.width());
    let (text_at, _) = ui.allocate_exact_size(vec2(inner.width(), 28.0), Sense::hover());
    ui.painter().galley(text_at.left_top(), galley, MUTED());
    if step.most == 0 {
        return;
    }
    let line = vec2(inner.width(), 28.0);
    ui.allocate_ui_with_layout(line, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(line);
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(RichText::new("Hold it in").size(11.0).color(MUTED()));
        for (key, icon) in [(TRAINING, Icon::Brain), (GAMING, Icon::Fps), (QUIET, Icon::Moon)] {
            let on = holds(state, key) == Some(step.most);
            let tip = if on { "The profile leaves the clock alone again" } else { "The profile holds this clock while it is in force" };
            // where it is narrow the signs have to do
            let icon = (inner.width() >= 300.0).then_some(icon);
            if pill_button(ui, icon, profiles::title(key), on, color).on_hover_text(tip).clicked() {
                let value = if on { KEEP.to_owned() } else { step.most.to_string() };
                profiles::change(&mut state.settings, key, Item::Clock, &value);
                hold::ask(ui.ctx(), &state.settings, cx.info);
            }
        }
    });
}
