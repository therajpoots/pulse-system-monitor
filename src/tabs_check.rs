//! The page "PC check" among the benchmarks: everything one should look at before buying a PC, step by step, and
//! a report at the end. One step is open at a time; whatever it listens to rests as soon as the page is left.

use std::sync::{mpsc, Arc};

use egui::{pos2, vec2, Align, Align2, Color32, Context, FontId, Id, Layout, Rect, RichText, Sense, StrokeKind, Ui};

use crate::check::{self, Check, Group, Here, Outcome, Sold, Step, Verdict, Weight};
use crate::check_steps::{color_of, icon_of, Work};
use crate::dashboard::panel;
use crate::engine;
use crate::icons::{self, Icon};
use crate::tabs::{self, TabCtx, TabState};
use crate::tabs_alerts::level_color;
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::widgets::*;
use crate::{check_art, check_report, when, zoom};

const BETWEEN: f32 = 10.0;
pub const COLOR: Color32 = GREEN;
pub const NAME: &str = "PC check";
pub const BLURB: &str = "for buying a laptop or PC, new or used: every key, dot, socket and part, with a report at the end";

const STEPS: &str = "STEPS";
const LOOK_FOR: &str = "WHAT TO LOOK FOR";

#[derive(Default)]
pub struct View {
    /// The page is chosen in the strip of the benchmarks.
    pub on: bool,
    pub work: Work,
    here: Option<Arc<Here>>,
    looking: Option<mpsc::Receiver<Here>>,
    pub check: Option<Check>,
    /// The open step; None for the first page and for the report.
    step: Option<Step>,
    /// The report is open: of this check, or of an earlier one.
    pub report: Option<Shown>,
    past: Option<Vec<Check>>,
    sold: Sold,
    drawn: bool,
    awake: bool,
    /// The step that was finished last, and when.
    just: Option<(Step, f64)>,
    pub picture: check_report::Picture,
    #[cfg(feature = "samples")]
    sampled: bool,
}

#[derive(Clone, PartialEq)]
pub enum Shown {
    Own,
    Earlier(Box<Check>),
}

/// Before every frame: when the page was not drawn in the last one, its microphone, sounds and tests end.
pub fn rest(ctx: &Context, state: &mut TabState) {
    let view = &mut state.check;
    if std::mem::take(&mut view.drawn) {
        view.awake = true;
    } else if std::mem::take(&mut view.awake) {
        view.work.rest(ctx);
    }
}

fn persist() -> bool {
    engine::get().is_some_and(|services| services.persist)
}

impl View {
    fn follow(&mut self, ctx: &Context, cx: &TabCtx) {
        #[cfg(feature = "samples")]
        if !std::mem::replace(&mut self.sampled, true) {
            samples::fill(self, ctx, cx);
        }
        if self.here.is_none() && self.looking.is_none() {
            let (send, receive) = mpsc::channel();
            let ctx = ctx.clone();
            let work = move || {
                let _ = send.send(Here::look());
                ctx.request_repaint();
            };
            let _ = std::thread::Builder::new().name("look at the PC".to_owned()).spawn(work);
            self.looking = Some(receive);
        }
        if let Some(here) = self.looking.as_ref().and_then(|looking| looking.try_recv().ok()) {
            self.here = Some(Arc::new(here));
            self.looking = None;
        }
        if self.past.is_none() {
            self.past = Some(check::past());
        }
    }

    /// The check of this PC that was not finished, if one is not too old.
    fn unfinished(&self, cx: &TabCtx, here: &Here) -> Option<&Check> {
        const MONTH_S: f64 = 30.0 * 86_400.0;
        let id = check::id_of(cx.info, &here.ties);
        self.past.iter().flatten().find(|check| check.id == id && !check.is_over() && check.looked_at() > 0 && when::now() - check.changed < MONTH_S)
    }

    fn begin(&mut self, ctx: &Context, cx: &TabCtx, here: &Here) {
        self.work.rest(ctx);
        self.work = Work::default();
        let machine = cx.info.smbios.machine();
        let machine = if machine.trim().is_empty() { "This PC".to_owned() } else { machine };
        let mut check = Check::new(check::id_of(cx.info, &here.ties), &machine, self.sold, &here.steps(cx.info), when::now());
        check.parts = check::parts(cx.info, cx.snap, here);
        self.step = check.next_open(None);
        self.check = Some(check);
        self.report = None;
    }

    /// Keeps the check in its file, so that it can go on tomorrow.
    fn keep(&mut self) {
        let Some(check) = &mut self.check else { return };
        check.changed = when::now();
        if persist() {
            check::save(check);
        }
        let own = check.clone();
        let past = self.past.get_or_insert_default();
        past.retain(|old| (old.id, old.began) != (own.id, own.began));
        past.insert(0, own);
    }

    fn open(&mut self, ctx: &Context, step: Step) {
        self.work.rest(ctx);
        self.step = Some(step);
        self.report = None;
        ctx.request_repaint();
    }

    fn finish(&mut self, ctx: &Context, step: Step, outcome: Outcome, cx: &TabCtx, here: &Here) {
        let found = self.work.found(step, cx, here, self.check.as_ref().map(|check| check.sold).unwrap_or_default());
        let facts = self.work.facts(step, cx, here);
        self.just = Some((step, ctx.input(|i| i.time)));
        let Some(check) = &mut self.check else { return };
        if let Some(done) = check.of_mut(step) {
            done.outcome = outcome;
            if outcome == Outcome::Skipped {
                done.ticked.clear();
                (done.found, done.facts) = Default::default();
            } else {
                done.found = found;
                done.facts = facts;
            }
        }
        let next = check.next_open(Some(step));
        self.keep();
        self.work.rest(ctx);
        self.step = next;
        if next.is_none() {
            self.report = Some(Shown::Own);
        }
        ctx.request_repaint();
    }
}

pub fn page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut view = std::mem::take(&mut state.check);
    view.drawn = true;
    view.follow(ui.ctx(), cx);
    ui.add_space(BETWEEN);
    let Some(here) = view.here.clone() else {
        card(ui, |ui| {
            ui.set_min_height(if cx.fit { ui.available_height() - 20.0 } else { 260.0 });
            nothing_to_show(ui, Icon::Checklist, "Looking at this PC", "What is in it, whose it is, and which steps it needs.");
        });
        state.check = view;
        return;
    };
    if let Some(shown) = view.report.clone() {
        let own = view.check.clone();
        let check = match &shown {
            Shown::Own => own.as_ref(),
            Shown::Earlier(check) => Some(check.as_ref()),
        };
        let wish = check.and_then(|check| check_report::page(ui, cx, check, shown == Shown::Own, &mut view.picture));
        match wish {
            Some(check_report::Wish::Step(step)) => view.open(ui.ctx(), step),
            Some(check_report::Wish::Back) => {
                view.report = None;
                view.step = view.check.as_ref().filter(|_| shown == Shown::Own).and_then(|check| check.next_open(None));
            }
            Some(check_report::Wish::Again) => {
                view.report = None;
                view.step = None;
                view.check = None;
            }
            Some(check_report::Wish::Delete) => {
                if let Shown::Earlier(old) = &shown {
                    if persist() {
                        check::remove(old);
                    }
                    if let Some(past) = &mut view.past {
                        past.retain(|check| (check.id, check.began) != (old.id, old.began));
                    }
                }
                view.report = None;
            }
            None if check.is_none() => view.report = None,
            None => {}
        }
    } else if let (Some(step), true) = (view.step, view.check.is_some()) {
        view.work.follow(ui.ctx(), step, cx, &here);
        if step == Step::Keyboard && view.work.keys.wants_to_go_on(ui.input(|i| i.time)) {
            view.finish(ui.ctx(), step, Outcome::Looked, cx, &here);
        } else {
            running(ui, cx, &mut view, step, &here);
        }
    } else {
        first_page(ui, cx, &mut view, &here);
    }
    view.picture.show(ui.ctx(), cx);
    state.check = view;
}

// ---- the first page ---------------------------------------------------------------------------------------

fn first_page(ui: &mut Ui, cx: &TabCtx, view: &mut View, here: &Here) {
    if !cx.fit {
        card(ui, |ui| welcome(ui, cx, view, here, 210.0));
        ui.add_space(BETWEEN);
        card(ui, |ui| {
            section_icon(ui, Icon::List, "WHAT IS LOOKED AT", None);
            contents(ui, cx, here);
        });
        if view.past.as_ref().is_some_and(|past| !past.is_empty()) {
            ui.add_space(BETWEEN);
            card(ui, |ui| {
                section_icon(ui, Icon::Clock, "CHECKED SO FAR", None);
                earlier(ui, cx, view);
            });
        }
        return;
    }
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let (left, right) = area.split_left_right_at_fraction(0.42);
    let (left, right) = (left.with_max_x(left.max.x - BETWEEN / 2.0), right.with_min_x(right.min.x + BETWEEN / 2.0));
    panel(ui, left, "BEFORE YOU PAY", None, |ui| {
        let height = ui.available_height();
        // the words below the picture were measured in the frame before
        let key = Id::new(("check welcome", ui.available_width() as i32));
        let words: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(230.0);
        let picture = (height - words - 2.0).clamp(150.0, 520.0).floor();
        zoom::scroll(ui, "check welcome", height, |ui| {
            let from = ui.min_rect().height();
            welcome(ui, cx, view, here, picture);
            let now = ui.min_rect().height() - from - picture;
            if (now - words).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(key, now));
                ui.ctx().request_repaint();
            }
        });
    });
    let past = view.past.as_ref().map_or(0, Vec::len);
    let share = if past == 0 { 1.0 } else { 0.68 };
    let (above, below) = right.split_top_bottom_at_fraction(share);
    panel(ui, if past == 0 { above } else { above.with_max_y(above.max.y - BETWEEN / 2.0) }, "WHAT IS LOOKED AT", None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "check contents", height, |ui| contents(ui, cx, here));
    });
    if past > 0 {
        panel(ui, below.with_min_y(below.min.y + BETWEEN / 2.0), "CHECKED SO FAR", Some("a stick with Pulse on it takes them along"), |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "check earlier", height, |ui| earlier(ui, cx, view));
        });
    }
}

fn welcome(ui: &mut Ui, cx: &TabCtx, view: &mut View, here: &Here, picture: f32) {
    let t = if animations() { ui.input(|i| i.time) } else { 2.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), picture), Sense::hover());
    check_art::ground(ui.painter(), rect, COLOR);
    // one drawing after the other
    const EACH_S: f64 = 7.0;
    let inner = rect.shrink(12.0);
    match (t / EACH_S) as usize % 5 {
        0 => check_art::parts(ui.painter(), inner, t, BLUE),
        1 => check_art::screen(ui.painter(), inner, t, PINK),
        2 => check_art::case(ui.painter(), inner, t, TEAL),
        3 => check_art::battery(ui.painter(), inner, t, GREEN, Some(0.82), Some(0.6), true),
        _ => check_art::speakers(ui.painter(), inner, t, PINK, None),
    }
    anim_tick(ui.ctx());
    ui.add_space(10.0);
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.label(RichText::new("Check a PC before you buy it").size(20.0).strong().color(TEXT()));
    let steps = here.steps(cx.info);
    let minutes = steps.iter().map(|step| step.seconds()).sum::<u32>().div_ceil(60);
    let words = format!(
        "Pulse leads you through {} steps, tells you what to look for in each, and tests by itself whatever it can: keys, sockets, battery, drives, memory, heat, and whether a company still holds the PC. It takes about {minutes} minutes. You can stop at any time and go on later.",
        steps.len()
    );
    ui.add(egui::Label::new(RichText::new(words).size(12.0).color(MUTED())).wrap());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.label(RichText::new("This PC is").size(11.5).color(MUTED()));
        for sold in Sold::ALL {
            if pill_button(ui, None, sold.label(), view.sold == sold, COLOR).on_hover_text(sold.hint()).clicked() {
                view.sold = sold;
            }
        }
    });
    let unfinished = view.unfinished(cx, here).cloned();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        if let Some(old) = &unfinished {
            let words = format!("Go on: {} of {} done", old.steps.len() - old.open(), old.steps.len());
            if action_button(ui, Some(Icon::Play), &words, COLOR, true).on_hover_text(format!("Begun {}", when::ago(old.began, when::now()))).clicked() {
                view.sold = old.sold;
                view.step = old.next_open(None);
                view.check = Some(old.clone());
                view.work = Work::default();
            }
            if ghost_button(ui, Some(Icon::Refresh), "Begin anew", COLOR).clicked() {
                view.begin(ui.ctx(), cx, here);
            }
        } else if action_button(ui, Some(Icon::Play), "Begin the check", COLOR, true).clicked() {
            view.begin(ui.ctx(), cx, here);
        }
    });
    ui.add(egui::Label::new(RichText::new("Put Pulse.exe on a USB stick and start it on the PC in the shop: it needs no installation, and it keeps the reports on the stick.").size(11.0).color(DIM())).wrap());
}

/// All steps with a line on each.
fn contents(ui: &mut Ui, cx: &TabCtx, here: &Here) {
    let steps = here.steps(cx.info);
    let width = ui.available_width();
    let columns = ((width / 265.0) as usize).clamp(1, 3);
    let rows = steps.len().div_ceil(columns);
    let room = ui.available_height();
    let tall = if room < 2000.0 { ((room - 8.0 * (rows as f32 - 1.0)) / rows as f32 - 1.0).clamp(54.0, 92.0) } else { 58.0 };
    for row in steps.chunks(columns) {
        // the last row is filled to the end, too
        let each = (width - 8.0 * (row.len() as f32 - 1.0)) / row.len() as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for step in row {
                let color = color_of(*step);
                let (rect, response) = ui.allocate_exact_size(vec2(each, tall), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, 9.0, if response.hovered() { color.gamma_multiply(0.13) } else { faint(5) });
                painter.rect_stroke(rect, 9.0, stroke(1.0, if response.hovered() { color.gamma_multiply(0.5) } else { CARD_BORDER() }), StrokeKind::Inside);
                let sign = Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(28.0, 28.0));
                painter.rect_filled(sign, 8.0, color.gamma_multiply(0.18));
                icons::draw(painter, sign.shrink(6.0), icon_of(*step), color);
                let left = sign.right() + 10.0;
                let text = painter.layout(step.brief().to_owned(), FontId::proportional(10.5), MUTED(), rect.right() - left - 8.0);
                let top = rect.center().y - (17.0 + text.size().y) / 2.0;
                painter.text(pos2(left, top), Align2::LEFT_TOP, step.label(), FontId::proportional(12.5), TEXT());
                painter.galley(pos2(left, top + 17.0), text, MUTED());
                response.on_hover_text(step.aim());
            }
        });
        ui.add_space(8.0 - ui.spacing().item_spacing.y);
    }
}

pub fn color_of_verdict(verdict: Verdict) -> Color32 {
    match verdict {
        Verdict::Open => MUTED(),
        Verdict::Good => GREEN,
        Verdict::Fair => TEAL,
        Verdict::Bargain => AMBER,
        Verdict::Avoid => RED,
    }
}

/// Earlier checks, of this PC and of others.
fn earlier(ui: &mut Ui, cx: &TabCtx, view: &mut View) {
    let mut chosen = None;
    for old in view.past.iter().flatten().take(40) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
        let response = named(response, &old.machine).on_hover_cursor(egui::CursorIcon::PointingHand);
        let color = color_of_verdict(old.verdict());
        let painter = ui.painter();
        painter.rect_filled(rect, 8.0, if response.hovered() { color.gamma_multiply(0.14) } else { faint(5) });
        let score = Rect::from_min_size(rect.min + vec2(8.0, 6.0), vec2(40.0, 28.0));
        painter.rect_filled(score, 7.0, color.gamma_multiply(0.2));
        let words = if old.verdict() == Verdict::Open { "...".to_owned() } else { old.score().to_string() };
        painter.text(score.center(), Align2::CENTER_CENTER, words, FontId::proportional(14.0), color);
        let end = painter.text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, when::friendly(old.changed, when::now(), cx.utc_offset), FontId::proportional(10.5), DIM()).left();
        let left = score.right() + 12.0;
        let (name, font) = fit_text(painter, &old.machine, 12.5, 10.0, end - left - 10.0, TEXT());
        painter.text(pos2(left, rect.top() + 13.0), Align2::LEFT_CENTER, name, font, TEXT());
        let count = old.bad().len();
        let words = format!("{}, {}", old.headline(), if count == 0 { "no flaws".to_owned() } else { format!("{count} flaw{}", if count == 1 { "" } else { "s" }) });
        let (words, font) = fit_text(painter, &words, 10.5, 9.0, end - left - 10.0, MUTED());
        painter.text(pos2(left, rect.top() + 28.0), Align2::LEFT_CENTER, words, font, MUTED());
        if response.clicked() {
            chosen = Some(old.clone());
        }
    }
    if let Some(old) = chosen {
        view.report = Some(Shown::Earlier(Box::new(old)));
    }
}

// ---- a step at work ---------------------------------------------------------------------------------------

fn running(ui: &mut Ui, cx: &TabCtx, view: &mut View, step: Step, here: &Here) {
    if cx.fit {
        let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
        let (left, right) = ((area.width() * 0.155).clamp(196.0, 250.0), (area.width() * 0.26).clamp(290.0, 400.0));
        let list = Rect::from_min_max(area.min, pos2(area.left() + left, area.bottom()));
        let look = Rect::from_min_max(pos2(area.right() - right, area.top()), area.max);
        let stage = Rect::from_min_max(pos2(list.right() + BETWEEN, area.top()), pos2(look.left() - BETWEEN, area.bottom()));
        let note = progress_words(view);
        panel(ui, list, STEPS, Some(&note), |ui| steps(ui, view, step));
        panel(ui, stage, &step.label().to_uppercase(), None, |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, ("check stage", step.key()), height, |ui| at_work(ui, cx, view, step, here, Some(height)));
        });
        panel(ui, look, LOOK_FOR, None, |ui| {
            let height = ui.available_height();
            look_for(ui, cx, view, step, here, Some(height));
        });
        return;
    }
    card(ui, |ui| strip(ui, view, step));
    ui.add_space(BETWEEN);
    let width = ui.available_width();
    if width < 820.0 {
        card(ui, |ui| {
            section_icon(ui, icon_of(step), &step.label().to_uppercase(), None);
            at_work(ui, cx, view, step, here, None);
        });
        ui.add_space(BETWEEN);
        card(ui, |ui| {
            section_icon(ui, Icon::Search, LOOK_FOR, None);
            look_for(ui, cx, view, step, here, None);
        });
        return;
    }
    let mut flow = Flow::with_fit(ui, 2, None, 61);
    flow.card_pinned(false, |ui| {
        section_icon(ui, icon_of(step), &step.label().to_uppercase(), None);
        at_work(ui, cx, view, step, here, None);
    });
    flow.card_pinned(true, |ui| {
        section_icon(ui, Icon::Search, LOOK_FOR, None);
        look_for(ui, cx, view, step, here, None);
    });
}

fn progress_words(view: &View) -> String {
    view.check.as_ref().map_or(String::new(), |check| format!("{} of {}", check.steps.len() - check.open(), check.steps.len()))
}

/// The state of a step: a ring, a tick, or how many flaws it has.
fn sign(ui: &Ui, at: egui::Pos2, check: &Check, step: Step, open: bool, just: Option<f64>) {
    let painter = ui.painter();
    let done = check.of(step).cloned().unwrap_or_default();
    let bad = check.bad_in(step);
    // a step that was just finished jumps a little
    let jump = just.map_or(1.0, |since| {
        let t = ui.input(|i| i.time) - since;
        if t < 0.5 && animations() {
            ui.ctx().request_repaint();
            0.4 + 0.6 * zoom::spring(t * 1.6)
        } else {
            1.0
        }
    });
    let radius = 7.5 * jump;
    match (done.outcome, bad.first().map(|bad| bad.weight)) {
        (_, Some(weight)) if done.outcome != Outcome::Skipped => {
            painter.circle_filled(at, radius, level_color(weight.level()));
            painter.text(at, Align2::CENTER_CENTER, bad.len().to_string(), FontId::proportional(9.5), Color32::BLACK);
        }
        (Outcome::Looked, _) => {
            painter.circle_filled(at, radius, GREEN);
            icons::draw(painter, Rect::from_center_size(at, vec2(11.0, 11.0) * jump), Icon::Tick, Color32::BLACK);
        }
        (Outcome::Skipped, _) => {
            painter.circle_filled(at, radius, faint(26));
            painter.line_segment([at - vec2(3.0, 0.0), at + vec2(3.0, 0.0)], stroke(1.6, MUTED()));
        }
        _ => {
            painter.circle_stroke(at, radius, stroke(1.4, if open { color_of(step) } else { MUTED().gamma_multiply(0.55) }));
        }
    }
}

fn steps(ui: &mut Ui, view: &mut View, open: Step) {
    let Some(check) = view.check.clone() else { return };
    let height = ui.available_height();
    let foot = 34.0;
    let groups: Vec<Group> = check.steps.iter().map(|(step, _)| step.group()).fold(Vec::new(), |mut all, group| {
        if all.last() != Some(&group) {
            all.push(group);
        }
        all
    });
    let row = ((height - foot - 8.0 - groups.len() as f32 * 19.0) / check.steps.len() as f32).clamp(22.0, 32.0);
    let mut chosen = None;
    zoom::scroll(ui, "check steps", height - foot, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut last = None;
        for (step, _) in &check.steps {
            if last != Some(step.group()) {
                last = Some(step.group());
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 19.0), Sense::hover());
                let (words, font) = fit_text(ui.painter(), step.group().label(), 9.0, 7.5, rect.width() - 6.0, DIM());
                ui.painter().text(rect.left_bottom() + vec2(4.0, -3.0), Align2::LEFT_BOTTOM, words, font, DIM());
            }
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
            let response = named(response, step.label()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let color = color_of(*step);
            let own = *step == open;
            if own || response.hovered() {
                ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), 7.0, if own { color.gamma_multiply(0.20) } else { faint(12) });
            }
            let just = view.just.filter(|(done, _)| done == step).map(|(_, since)| since);
            sign(ui, pos2(rect.left() + 14.0, rect.center().y), &check, *step, own, just);
            let (words, font) = fit_text(ui.painter(), step.label(), 12.0, 9.5, rect.width() - 34.0, TEXT());
            ui.painter().text(pos2(rect.left() + 28.0, rect.center().y), Align2::LEFT_CENTER, words, font, if own { TEXT() } else { MUTED() });
            if response.clicked() && !own {
                chosen = Some(*step);
            }
        }
    });
    ui.add_space(4.0);
    if ghost_button(ui, Some(Icon::Doc), "Report so far", COLOR).clicked() {
        view.keep();
        view.work.rest(ui.ctx());
        view.report = Some(Shown::Own);
    }
    if let Some(step) = chosen {
        view.open(ui.ctx(), step);
    }
}

/// The steps as small signs in a row, for a window that is not full screen.
fn strip(ui: &mut Ui, view: &mut View, open: Step) {
    let Some(check) = view.check.clone() else { return };
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for (step, _) in &check.steps {
            let own = *step == open;
            let words = if own { ui.painter().layout_no_wrap(step.label().to_owned(), FontId::proportional(11.5), TEXT()).size().x + 12.0 } else { 0.0 };
            let (rect, response) = ui.allocate_exact_size(vec2(46.0 + words, 26.0), Sense::click());
            let response = named(response, step.label()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let color = color_of(*step);
            ui.painter().rect_filled(rect, 8.0, if own { color.gamma_multiply(0.22) } else if response.hovered() { faint(16) } else { faint(6) });
            let just = view.just.filter(|(done, _)| done == step).map(|(_, since)| since);
            sign(ui, pos2(rect.left() + 13.0, rect.center().y), &check, *step, own, just);
            icons::draw(ui.painter(), Rect::from_center_size(pos2(rect.left() + 32.0, rect.center().y), vec2(13.0, 13.0)), icon_of(*step), if own { color } else { MUTED() });
            if own {
                ui.painter().text(pos2(rect.left() + 45.0, rect.center().y), Align2::LEFT_CENTER, step.label(), FontId::proportional(11.5), TEXT());
            }
            if response.on_hover_text(step.label()).clicked() && !own {
                chosen = Some(*step);
            }
        }
        if ghost_button(ui, Some(Icon::Doc), "Report so far", COLOR).clicked() {
            view.keep();
            view.work.rest(ui.ctx());
            view.report = Some(Shown::Own);
        }
    });
    if let Some(step) = chosen {
        view.open(ui.ctx(), step);
    }
}

/// The picture with everything that can be tried in it, what to do, and what was measured.
fn at_work(ui: &mut Ui, cx: &TabCtx, view: &mut View, step: Step, here: &Here, height: Option<f32>) {
    ui.add(egui::Label::new(RichText::new(step.aim()).size(12.0).color(MUTED())).wrap());
    ui.add_space(2.0);
    // what stands below the picture was measured in the frame before, and the picture gets the rest
    let key = Id::new(("below the picture", step.key(), ui.available_width() as i32));
    let below: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(150.0);
    let used = ui.min_rect().height();
    let least = match step {
        Step::Drives => 210.0,
        Step::Load => 230.0,
        _ => 150.0,
    };
    let natural = match step {
        Step::Drives if check::drives(cx.info, cx.snap).len() > 1 => 640.0,
        Step::Drives => 450.0,
        Step::Keyboard => (ui.available_width() / crate::keyboard::width(true) * crate::keyboard::ROWS + 30.0).clamp(170.0, 330.0),
        Step::Load => 270.0,
        _ => 230.0,
    };
    let tall = height.map_or(natural, |height| (height - used - below - 8.0).max(least));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), tall.floor()), Sense::hover());
    view.work.draw(ui, rect, step, cx, here);
    let from = ui.min_rect().bottom();
    ui.add_space(6.0);
    view.work.controls(ui, step, cx, here);
    ui.add_space(4.0);
    for (n, words) in step.todo().iter().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (sign, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().circle_filled(sign.center(), 8.5, color_of(step).gamma_multiply(0.22));
            ui.painter().text(sign.center(), Align2::CENTER_CENTER, (n + 1).to_string(), FontId::proportional(10.5), color_of(step));
            ui.add(egui::Label::new(RichText::new(*words).size(12.0).color(TEXT())).wrap());
        });
    }
    let mut facts = view.work.facts(step, cx, here);
    facts.retain(|(name, _)| !matches!(name.as_str(), "Keys tried" | "Also heard" | "Buttons" | "Field" | "Also noticed" | "USB sockets"));
    if !facts.is_empty() && step != Step::Drives {
        ui.add_space(4.0);
        kv_list(ui, &format!("check {}", step.key()), &facts);
    }
    let now = ui.min_rect().bottom() - from;
    if (now - below).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(key, now));
        ui.ctx().request_repaint();
    }
}

/// What Pulse has found, the flaws to tick, and the way to the next step.
fn look_for(ui: &mut Ui, cx: &TabCtx, view: &mut View, step: Step, here: &Here, height: Option<f32>) {
    let Some(check) = &view.check else { return };
    let found = view.work.found(step, cx, here, check.sold);
    let done = check.of(step).cloned().unwrap_or_default();
    let mut toggled = None;
    const FOOT: f32 = 40.0;
    // what each flaw means is always there when all of it finds room, else only below those that are ticked
    let width = ui.available_width() - 6.0;
    let all: f32 = found.iter().map(|bad| finding_height(ui, &bad.words, Some(&bad.means), bad.weight, width) + 5.0).sum::<f32>()
        + step.flaws().iter().map(|flaw| finding_height(ui, flaw.words, Some(flaw.means), flaw.weight, width) + 5.0).sum::<f32>()
        + 30.0;
    let roomy = height.is_none_or(|height| all <= height - FOOT);
    let mut body = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        for bad in &found {
            finding(ui, &bad.words, &bad.means, bad.weight, None, true);
        }
        if !found.is_empty() {
            ui.add_space(3.0);
        }
        small(ui, "Tick what you see. What you do not tick counts as fine.");
        for flaw in step.flaws() {
            let on = done.ticked.iter().any(|key| key == flaw.key);
            if finding(ui, flaw.words, flaw.means, flaw.weight, Some(on), roomy || on) {
                toggled = Some(flaw.key);
            }
        }
    };
    match height {
        Some(height) => {
            zoom::scroll(ui, ("check flaws", step.key()), height - FOOT, &mut body);
        }
        None => body(ui),
    }
    if let (Some(key), Some(own)) = (toggled, view.check.as_mut().and_then(|check| check.of_mut(step))) {
        if own.ticked.iter().any(|known| known == key) {
            own.ticked.retain(|known| known != key);
        } else {
            own.ticked.push(key.to_owned());
        }
        view.keep();
    }
    ui.add_space(6.0);
    let flaws = !found.is_empty() || view.check.as_ref().and_then(|check| check.of(step)).is_some_and(|done| !done.ticked.is_empty());
    let busy = view.work.is_busy();
    let ready = view.work.is_done(step);
    // "fine" cannot be said of a test that never ran
    let waits = view.work.waits_for_test(step) && !flaws;
    let mut outcome = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let words = match () {
            _ if busy => "The test is running",
            _ if flaws => "Note it and go on",
            _ if waits => "Run the test first",
            _ if ready => "Everything works, go on",
            _ => "All fine, go on",
        };
        let button = action_button(ui, Some(Icon::Check), words, if flaws { AMBER } else { GREEN }, !busy && !waits);
        if ready && !busy && animations() {
            // it asks to be pressed
            let beat = (ui.input(|i| i.time) * 1.3).rem_euclid(1.0) as f32;
            ui.painter().rect_stroke(button.rect.expand(1.0 + 6.0 * beat), 10.0, stroke(2.0, GREEN.gamma_multiply(0.7 * (1.0 - beat))), StrokeKind::Outside);
            anim_tick(ui.ctx());
        }
        if button.clicked() {
            outcome = Some(Outcome::Looked);
        }
        if ghost_button(ui, None, "Skip", MUTED()).on_hover_text("It stands as skipped in the report").clicked() {
            outcome = Some(Outcome::Skipped);
        }
        if let Some((_, _)) = view.just.filter(|_| ui.available_width() > 60.0 && height.is_some()) {
            // room for one step back
            if let Some(before) = before(view.check.as_ref(), step) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if word_button(ui, "Back", MUTED()).on_hover_text(before.label()).clicked() {
                        view.step = Some(before);
                    }
                });
            }
        }
    });
    if let Some(outcome) = outcome {
        view.finish(ui.ctx(), step, outcome, cx, here);
    } else if view.step != Some(step) {
        view.work.rest(ui.ctx());
    }
}

fn before(check: Option<&Check>, step: Step) -> Option<Step> {
    let steps = &check?.steps;
    let at = steps.iter().position(|(own, _)| *own == step)?;
    steps.get(at.checked_sub(1)?).map(|(step, _)| *step)
}

type Words = Arc<egui::Galley>;

/// The words of a flaw as they will stand: its head, what it means, and its weight at the right.
fn laid_out(ui: &Ui, words: &str, means: Option<&str>, weight: Weight, width: f32, strong: bool) -> (Words, Option<Words>, Words) {
    let painter = ui.painter();
    let sign = painter.layout_no_wrap(weight.label().to_owned(), FontId::proportional(9.5), if strong { level_color(weight.level()) } else { DIM() });
    let head = painter.layout(words.to_owned(), FontId::proportional(12.0), TEXT(), width - LEFT - sign.size().x - 24.0);
    let text = means.map(|means| painter.layout(means.to_owned(), FontId::proportional(11.0), MUTED(), width - LEFT - 12.0));
    (head, text, sign)
}

/// The words of a flaw begin so far from its left edge.
const LEFT: f32 = 32.0;

fn height_of(head: &Words, text: Option<&Words>) -> f32 {
    7.0 + head.size().y + text.map_or(0.0, |text| text.size().y + 4.0) + 8.0
}

fn finding_height(ui: &Ui, words: &str, means: Option<&str>, weight: Weight, width: f32) -> f32 {
    let (head, text, _) = laid_out(ui, words, means, weight, width, true);
    height_of(&head, text.as_ref())
}

/// A flaw: to tick (`on` is Some), or found by Pulse. `open`: what it means stands below it. True when it
/// was clicked.
pub fn finding(ui: &mut Ui, words: &str, means: &str, weight: Weight, on: Option<bool>, open: bool) -> bool {
    let color = level_color(weight.level());
    let shown = on != Some(false);
    let width = ui.available_width();
    let left = LEFT;
    let (head, text, sign) = laid_out(ui, words, open.then_some(means), weight, width, shown);
    let height = height_of(&head, text.as_ref());
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), if on.is_some() { Sense::click() } else { Sense::hover() });
    let hot = on.is_some() && response.hovered();
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, if shown { color.gamma_multiply(if hot { 0.20 } else { 0.13 }) } else if hot { faint(14) } else { faint(5) });
    if shown {
        painter.rect_stroke(rect, 8.0, stroke(1.0, color.gamma_multiply(0.45)), StrokeKind::Inside);
    }
    let middle = pos2(rect.left() + 17.0, rect.top() + 7.0 + 8.0);
    match on {
        Some(on) => {
            let square = Rect::from_center_size(middle, vec2(14.0, 14.0));
            painter.rect_filled(square, 4.0, if on { color } else { Color32::TRANSPARENT });
            painter.rect_stroke(square, 4.0, stroke(1.3, if on { color } else { MUTED() }), StrokeKind::Inside);
            if on {
                icons::draw(painter, square.shrink(1.5), Icon::Tick, Color32::BLACK);
            }
        }
        None => icons::draw(painter, Rect::from_center_size(middle, vec2(15.0, 15.0)), if weight >= Weight::Big { Icon::Warn } else { Icon::Info }, color),
    }
    painter.galley(pos2(rect.right() - 10.0 - sign.size().x, rect.top() + 9.0), sign, DIM());
    let below = rect.top() + 7.0 + head.size().y + 4.0;
    painter.galley(pos2(rect.left() + left, rect.top() + 7.0), head, TEXT());
    if let Some(text) = text {
        painter.galley(pos2(rect.left() + left, below), text, MUTED());
    }
    if on.is_none() {
        return false;
    }
    let response = named(response, words).on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = if open { response } else { response.on_hover_text(means) };
    response.clicked()
}

/// The ring with the points, for the report and for the picture of it.
pub fn score_words(check: &Check) -> String {
    if check.verdict() == Verdict::Open { format!("{}/{}", check.steps.len() - check.open(), check.steps.len()) } else { check.score().to_string() }
}

pub fn score_share(ui: &Ui, check: &Check) -> f32 {
    let share = if check.verdict() == Verdict::Open { (check.steps.len() - check.open()) as f32 / check.steps.len().max(1) as f32 } else { check.score() as f32 / 100.0 };
    tabs::anim(ui, Id::new("fitness"), share)
}

#[cfg(feature = "samples")]
mod samples {
    //! `PULSE_SAMPLE_CHECK` opens the page as it looks in the middle of a check: `start`, the key of a step,
    //! `report`, `bad` for the report of a PC that nobody should buy, `colour3` for one of the colours in the
    //! window (with `PULSE_EMBED`), or `colours` for the real thing over the whole screen.

    use super::*;
    use crate::check::Finding;
    use crate::edid::{Link, Panel};
    use crate::sources::whose::Ties;

    fn here() -> Here {
        Here {
            ties: Ties { start_password: Some(false), setup_password: Some(false), genuine: Some(true), key_inside: true, chip: Some(true), serial: "5CD1482K7M".to_owned(), portable: true, set_up: Some(when::now() - 9.0 * 86_400.0), ..Ties::default() },
            panels: vec![Panel { maker: "BOE".to_owned(), model: "NV156FHM-N4X".to_owned(), link: Link::Inside, made: Some((23, 2021)), size_mm: (344, 194), pixels: (1920, 1080), hz: 60.0, bits: Some(8), colours: Some(97.0) }],
            touch: 10,
            bluetooth: Some(true),
            camera: true,
            fingers: vec!["Synaptics WBF".to_owned()],
            faces: Vec::new(),
            microphones: 1,
            past: Some(check::Past { since: when::now() - 30.0 * 86_400.0, ..check::Past::default() }),
        }
    }

    pub fn fill(view: &mut View, ctx: &Context, cx: &TabCtx) {
        let Ok(what) = std::env::var("PULSE_SAMPLE_CHECK") else { return };
        let here = here();
        let mut check = Check::new(1, &cx.info.smbios.machine(), Sold::Used, &here.steps(cx.info), when::now() - 780.0);
        check.parts = check::parts(cx.info, cx.snap, &here);
        // "colour3" is the fourth of the colours over the whole window
        let page = what.strip_prefix("colour").and_then(|page| page.parse().ok());
        let whole = what == "colours";
        let open = if page.is_some() || whole { Some(Step::Screen) } else { Step::from_key(&what) };
        let bad = what == "bad";
        for (step, done) in &mut check.steps {
            if Some(*step) == open {
                break;
            }
            done.outcome = Outcome::Looked;
            let ticked: &[&str] = match (*step, bad) {
                (Step::Case, false) => &["scratches"],
                (Step::Case, true) => &["liquid", "screws"],
                (Step::Speakers, true) => &["rattle"],
                (Step::Screen, false) => &["clouds"],
                _ => &[],
            };
            done.ticked = ticked.iter().map(|key| (*key).to_owned()).collect();
            let found: &[(Weight, &str, &str)] = match (*step, bad) {
                (Step::Owner, true) => &[(Weight::Stop, "It still belongs to example.com (registered for the setup of a company)", "The company can lock it or ask for its own account at any time. Only the company can let it go, so do not pay before that has happened and Windows was set up anew.")],
                (Step::Keyboard, true) => &[(Weight::Middle, "Key without effect: F7", "On most laptops the whole keyboard has to be replaced. Look up what one costs for this model.")],
                _ => &[],
            };
            done.found = found.iter().map(|(weight, words, means)| Finding { words: (*words).to_owned(), means: (*means).to_owned(), weight: *weight }).collect();
            let made_up: &[(&str, &str)] = match *step {
                Step::Keyboard => &[("Keys tried", "96 of 96"), ("Also heard", "Mute, Volume down, Volume up")],
                Step::Pointer => &[("Field", "100 % reacted"), ("Buttons", "left, right, scroll up, scroll down"), ("Hands off", "stood still")],
                Step::Touch => &[("Field", "100 % reacted"), ("Fingers at once", "10 of 10")],
                Step::Sockets => &[("USB sockets", "4 of 4 have answered"), ("Also noticed", "charger, second screen")],
                Step::Microphone => &[("Loudest moment", "46 %")],
                Step::Memory => &[("Tested", "6.0 GiB, 12 times"), ("Mistakes", "none")],
                Step::Load => &[("Processor", "up to 92 \u{b0}C"), ("Graphics card", "up to 74 \u{b0}C"), ("Pace at the end", "118 % of the usual clock")],
                _ => &[],
            };
            done.facts = if made_up.is_empty() { view.work.facts(*step, cx, &here) } else { made_up.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect() };
            if *step == Step::Battery {
                done.found = view.work.found(*step, cx, &here, Sold::Used);
            }
        }
        match what.as_str() {
            "report" | "bad" => {
                view.report = Some(Shown::Own);
                view.check = Some(check);
            }
            _ if open.is_some() => {
                view.step = open;
                view.check = Some(check);
            }
            _ => {
                let mut other = Check::new(2, "Lenovo ThinkPad T14 Gen 2", Sold::Used, &Step::ALL, when::now() - 90_000.0);
                other.steps.iter_mut().for_each(|(_, done)| done.outcome = Outcome::Looked);
                other.of_mut(Step::Case).unwrap().ticked = vec!["hinge".to_owned(), "scratches".to_owned()];
                view.past = Some(vec![check, other]);
            }
        }
        view.here = Some(Arc::new(here));
        view.work.sample(open);
        if let Some(page) = page {
            view.work.screen.open_at(page);
        } else if whole {
            // as a click on the button does it
            view.work.screen.open(ctx);
        }
    }
}
