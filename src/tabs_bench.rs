//! Benchmarks tab (CPU · Memory · Storage · GPU · Local network · Internet) with
//! live animated readouts, and the CPU-Z-style specification cards that the
//! System tab shares.

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense, Stroke, Ui};

use std::sync::Arc;

use crate::bench_stage::capital;
use crate::benchmarks::marks::{Age, Marks};
use crate::benchmarks::{self, Kind, Live, Test};
use crate::snapshot::GpuSample;
use crate::tabs::{anim, flow_salted, TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;

// ---- animated primitives ------------------------------------------------------

/// Horizontal result bar that grows into place; `prev` draws a thin marker for the last run. `from`
/// says which test the number belongs to: a badge marks what is new, a click shows all its runs.
#[allow(clippy::too_many_arguments)]
fn result_bar(ui: &mut Ui, id: &str, label: &str, value: f64, max: f64, text: &str, color: Color32, prev: Option<f64>, from: Option<Origin>) {
    let sense = if from.is_some() { Sense::click() } else { Sense::hover() };
    let more = air(ui, 14.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0 + more), sense);
    let value_font = FontId::monospace(11.5);
    let label_font = FontId::proportional(11.0);
    let sign = from.as_ref().and_then(|from| from.sign.as_ref());
    let old = matches!(sign, Some(Sign::Old(_)));
    let (label_ink, value_ink, color) = if old { (DIM(), MUTED(), color.gamma_multiply(0.5)) } else { (MUTED(), TEXT(), color) };
    // the columns size to their text so nothing overlaps the bar
    let text_w = ui.fonts(|f| f.layout_no_wrap(text.to_owned(), value_font.clone(), TEXT()).size().x) + 10.0;
    let sign_w = sign.map_or(0.0, |sign| badge_size(ui.painter(), sign.words()).x + 6.0);
    let label_w = (ui.fonts(|f| f.layout_no_wrap(label.to_owned(), label_font.clone(), MUTED()).size().x) + 10.0 + sign_w).clamp(90.0, (rect.width() * 0.46).max(90.0));
    let painter = ui.painter();
    if from.is_some() && response.hovered() {
        painter.rect_filled(rect.expand2(vec2(4.0, 0.0)), 6.0, HOVER());
    }
    let (label_shown, label_font) = fit_text(painter, label, 11.0, 9.5, label_w - 6.0 - sign_w, label_ink);
    let end = painter.text(pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, label_shown, label_font, label_ink).right();
    if let Some(sign) = sign {
        sign.draw(painter, pos2(end + 6.0, rect.center().y));
    }
    let inset = 6.0 + more * 0.36;
    let bar = Rect::from_min_max(pos2(rect.left() + label_w, rect.top() + inset), pos2((rect.right() - text_w).max(rect.left() + label_w + 20.0), rect.bottom() - inset));
    painter.rect_filled(bar, 4.0, TRACK());
    let frac = if max > 0.0 { (value / max).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let f = anim(ui, Id::new(id).with("bar"), frac);
    if f > 0.0 {
        let fill = Rect::from_min_size(bar.min, vec2((bar.width() * f).max(2.0), bar.height()));
        painter.rect_filled(fill, 4.0, color);
        painter.rect_filled(Rect::from_min_size(fill.min, vec2(fill.width(), fill.height() * 0.45)), 4.0, Color32::WHITE.gamma_multiply(0.12));
    }
    // the same number was only carried over
    if let Some(p) = prev.filter(|p| *p != value) {
        if max > 0.0 && p > 0.0 {
            let x = bar.left() + bar.width() * (p / max).clamp(0.0, 1.0) as f32;
            painter.line_segment([pos2(x, bar.top() - 3.0), pos2(x, bar.bottom() + 3.0)], Stroke::new(1.5_f32, TEXT().gamma_multiply(0.7)));
        }
    }
    painter.text(pos2(rect.right(), rect.center().y), Align2::RIGHT_CENTER, text, value_font, value_ink);
    if let Some(from) = from {
        let response = named(response, label).on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.on_hover_text(&from.tip).clicked() {
            crate::bench_past::ask(ui.ctx(), from.test, &from.on);
        }
    }
}

// ---- what is new -----------------------------------------------------------------

/// The sign on a result: from the newest run, or how old it is beside newer ones.
#[derive(Clone)]
enum Sign {
    /// With the glow of the first seconds.
    New(f32),
    Old(String),
}

impl Sign {
    fn words(&self) -> &str {
        match self {
            Sign::New(_) => "NEW",
            Sign::Old(age) => age,
        }
    }

    fn draw(&self, painter: &egui::Painter, left_center: egui::Pos2) {
        match self {
            Sign::New(glow) => badge(painter, left_center, self.words(), GREEN, true, *glow),
            Sign::Old(age) => badge(painter, left_center, age, DIM(), false, 0.0),
        };
    }
}

/// Where a number on the page comes from.
#[derive(Clone)]
struct Origin {
    test: Test,
    on: String,
    sign: Option<Sign>,
    tip: String,
}

/// Knows for a section, and in it for one volume or graphics card, which numbers are new.
struct Ages<'a> {
    marks: &'a Marks,
    on: &'a str,
    /// Not everything is from the same run, so the older numbers say how old they are.
    mixed: bool,
    now: f64,
    utc_offset: i64,
    glow: f32,
}

impl<'a> Ages<'a> {
    fn new(ui: &Ui, cx: &TabCtx, marks: &'a Marks, kind: Kind) -> Self {
        let now = benchmarks::now_unix();
        // two rings of light in the first seconds after the end, then it is quiet
        const LIT_S: f64 = 6.0;
        let since = now - marks.newest(kind);
        let glow = if (0.0..LIT_S).contains(&since) && animations() { ((since % 1.5) / 1.5) as f32 } else { 0.0 };
        if glow > 0.0 {
            repaint_in(ui.ctx(), std::time::Duration::from_millis(40));
        }
        Ages { marks, on: "", mixed: marks.mixed(kind), now, utc_offset: cx.utc_offset, glow }
    }

    /// The same for one volume or graphics card.
    fn on<'b>(&self, on: &'b str) -> Ages<'b>
    where
        'a: 'b,
    {
        Ages { marks: self.marks, on, mixed: self.mixed, now: self.now, utc_offset: self.utc_offset, glow: self.glow }
    }

    fn sign(&self, test: Test) -> Option<Sign> {
        match self.marks.age(test, self.on)? {
            Age::New => Some(Sign::New(self.glow)),
            Age::Old(when) => self.mixed.then(|| Sign::Old(short_age(self.now - when))),
        }
    }

    fn of(&self, test: Test) -> Option<Origin> {
        let age = self.marks.age(test, self.on)?;
        let runs = self.marks.runs(test, self.on).count();
        let when = match age {
            Age::New => "Measured in the newest run.".to_owned(),
            Age::Old(when) => format!("Measured {}.", when_words(when, self.now, self.utc_offset)),
        };
        let more = if runs > 1 { format!("Click to see all {runs} runs.") } else { "Click to see its history.".to_owned() };
        Some(Origin { test, on: self.on.to_owned(), sign: self.sign(test), tip: format!("{when} {more}") })
    }

    /// The title of a card with these tests, and beside it whether they are new or how old they are.
    fn title(&self, ui: &mut Ui, title: &str, tests: &[Test], note: Option<&str>) {
        let ages: Vec<Age> = tests.iter().filter_map(|test| self.marks.age(*test, self.on)).collect();
        let new = ages.iter().filter(|age| **age == Age::New).count();
        let newest = ages.iter().filter_map(|age| if let Age::Old(when) = age { Some(*when) } else { None }).fold(0.0, f64::max);
        let words = match note {
            Some(note) => note.to_owned(),
            None if new > 0 && new < ages.len() => format!("{new} of {} from the newest run", ages.len()),
            None if new > 0 => "from the newest run".to_owned(),
            None if newest > 0.0 => when_words(newest, self.now, self.utc_offset),
            None => String::new(),
        };
        let sign = (new > 0).then_some(("NEW", GREEN, self.glow));
        section_with(ui, crate::icons::for_title(title), title, sign, Some(&words));
    }
}

/// "4 min", "3 h", "12 d": the age of a number in a few letters.
fn short_age(seconds: f64) -> String {
    match seconds.max(0.0) {
        s if s < 3600.0 => format!("{} min", (s / 60.0).round().max(1.0)),
        s if s < 86_400.0 => format!("{} h", (s / 3600.0).round()),
        s if s < 60.0 * 86_400.0 => format!("{} d", (s / 86_400.0).round()),
        s => format!("{} mo", (s / 30.4 / 86_400.0).round()),
    }
}

/// The newest results of a section in a row, with what has changed; a click shows all runs of the test.
fn fresh_row(ui: &mut Ui, marks: &Marks, kind: Kind) {
    const MOST: usize = 8;
    let new = marks.new_in(kind);
    if new.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        let words = if new.len() == 1 { "new result" } else { "new results" };
        let (rect, _) = ui.allocate_exact_size(vec2(74.0, 22.0), Sense::hover());
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, words, FontId::proportional(10.5), GREEN);
        let mut chips: Vec<(Test, String)> = Vec::new();
        for test in &new {
            // in the order in which they ran
            for on in marks.devices(*test).into_iter().rev() {
                if marks.age(*test, on) == Some(Age::New) {
                    chips.push((*test, on.to_owned()));
                }
            }
        }
        for (test, on) in chips.iter().take(MOST) {
            fresh_chip(ui, marks, *test, on);
        }
        if chips.len() > MOST {
            ui.label(RichText::new(format!("and {} more below", chips.len() - MOST)).size(10.5).color(DIM()));
        }
    });
}

fn fresh_chip(ui: &mut Ui, marks: &Marks, test: Test, on: &str) {
    let Some((mark, before)) = marks.last_two(test, on) else { return };
    let name = if test.kind() == Kind::Gpu && marks.devices(test).len() > 1 { format!("{} · {}", test.label(), crate::tabs::short_gpu_name(on)) } else { test.label().to_owned() };
    let layout = |text: String, size: f32, ink: Color32| ui.painter().layout_no_wrap(text, FontId::proportional(size), ink);
    let (name, value) = (layout(name, 10.5, MUTED()), layout(test.words(mark.value), 11.0, TEXT()));
    let change = before.and_then(|before| crate::bench_past::change(test, mark.value, before.value)).map(|(words, color)| layout(words, 10.0, color));
    let change_w = change.as_ref().map_or(0.0, |change| change.size().x + 6.0);
    let (rect, response) = ui.allocate_exact_size(vec2(name.size().x + value.size().x + change_w + 22.0, 22.0), Sense::click());
    let hot = response.hovered();
    ui.painter().rect_filled(rect, 7.0, GREEN.gamma_multiply(if hot { 0.2 } else { 0.1 }));
    ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.0_f32, GREEN.gamma_multiply(0.45)), egui::StrokeKind::Inside);
    let mut x = rect.left() + 8.0;
    for (galley, gap) in [(Some(name), 6.0), (Some(value), 6.0), (change, 0.0)] {
        if let Some(galley) = galley {
            let at = pos2(x, rect.center().y - galley.size().y / 2.0);
            x += galley.size().x + gap;
            ui.painter().galley(at, galley, TEXT());
        }
    }
    let tip = match before {
        Some(before) => format!("Before: {}. Click to see all runs.", test.words(before.value)),
        None => "The first run of this test. Click to see its history.".to_owned(),
    };
    if named(response, test.label()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        crate::bench_past::ask(ui.ctx(), test, on);
    }
}

/// Speedometer with a damped needle; the readout sits in the gap at the bottom of the arc.
fn gauge(ui: &mut Ui, id: &str, size: f32, value: f64, max: f64, title: &str, text: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size * 1.02), Sense::hover());
    let painter = ui.painter();
    let center = pos2(rect.center().x, rect.top() + size * 0.46);
    let radius = size * 0.40;
    let start = 135f32.to_radians();
    let sweep = 270f32.to_radians();
    let arc = |from: f32, to: f32, r: f32| -> Vec<egui::Pos2> {
        let n = (((to - from) / sweep) * 80.0).ceil().max(2.0) as usize;
        (0..=n).map(|i| center + r * vec2((from + (to - from) * i as f32 / n as f32).cos(), (from + (to - from) * i as f32 / n as f32).sin())).collect()
    };
    painter.add(egui::Shape::line(arc(start, start + sweep, radius), Stroke::new(size * 0.065, TRACK())));
    let frac = if max > 0.0 { (value / max).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let f = anim(ui, Id::new(id).with("gauge"), frac);
    if f > 0.003 {
        painter.add(egui::Shape::line(arc(start, start + sweep * f, radius), Stroke::new(size * 0.065, color)));
    }
    for i in 0..=9 {
        let a = start + sweep * i as f32 / 9.0;
        let (c, s) = (a.cos(), a.sin());
        painter.line_segment([center + (radius - size * 0.055) * vec2(c, s), center + (radius - size * 0.085) * vec2(c, s)], Stroke::new(1.0_f32, DIM()));
    }
    let a = start + sweep * f;
    let tip = center + (radius - size * 0.11) * vec2(a.cos(), a.sin());
    painter.line_segment([center, tip], Stroke::new(2.5_f32, TEXT()));
    painter.circle_filled(center, size * 0.03, TEXT());
    // readout in the gap between the arc ends (shrunk to fit it), scale ends below the arc, title last
    let gap_w = size * 0.52;
    let (shown, font) = fit_mono(painter, text, size * 0.115, 9.0, gap_w, TEXT());
    painter.text(pos2(center.x, center.y + size * 0.2), Align2::CENTER_CENTER, shown, FontId::monospace(font.size), TEXT());
    painter.text(pos2(center.x - size * 0.3, center.y + size * 0.36), Align2::CENTER_CENTER, "0", FontId::proportional(8.5), DIM());
    painter.text(pos2(center.x + size * 0.3, center.y + size * 0.36), Align2::CENTER_CENTER, &format!("{max:.0}"), FontId::proportional(8.5), DIM());
    let (title_shown, title_font) = fit_text(painter, title, size * 0.08, 8.0, size * 0.96, MUTED());
    painter.text(pos2(center.x, center.y + size * 0.49), Align2::CENTER_CENTER, title_shown, title_font, MUTED());
}

/// Scrolling digits box with a blinking caret.
fn digits_ticker(ui: &mut Ui, text: &str, running: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, faint(6));
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0_f32, CARD_BORDER()), egui::StrokeKind::Inside);
    let font = FontId::monospace(13.0);
    let char_w = painter.layout_no_wrap("0".repeat(40), font.clone(), TEXT()).size().x / 40.0;
    // both lines begin behind the "3.", and the caret has a place at the end
    let per_line = (((rect.width() - 16.0) / char_w) as usize).saturating_sub(2).max(8);
    let total = per_line * 2 - 1;
    // the newest digits while they come, the first ones afterwards
    let shown = match text.len() {
        long if long <= total => text,
        long if running => &text[long - total..],
        _ => &text[..total],
    };
    let prefix = if running && text.len() > total { "… " } else { "3." };
    let line1: String = shown.chars().take(per_line).collect();
    let line2: String = shown.chars().skip(per_line).collect();
    let clip = painter.with_clip_rect(rect.shrink(4.0));
    clip.text(pos2(rect.left() + 8.0, rect.top() + 14.0), Align2::LEFT_CENTER, format!("{prefix}{line1}"), font.clone(), TEXT());
    let caret = if running && (ui.input(|i| i.time) * 2.0) as i64 % 2 == 0 { "▌" } else { "" };
    clip.text(pos2(rect.left() + 8.0, rect.top() + 32.0), Align2::LEFT_CENTER, format!("  {line2}{caret}"), font, accent());
}

/// "just now", "3 h ago", then the date.
pub(crate) fn when_words(when: f64, now: f64, utc_offset: i64) -> String {
    let ago = now - when;
    if ago < 90.0 {
        "just now".to_owned()
    } else if ago < 86_400.0 {
        format!("{} ago", fmt_duration(ago))
    } else {
        crate::when::friendly(when, now, utc_offset)
    }
}

// ---- vector icons + hero header --------------------------------------------------

/// Small 2D icon for a section, drawn with the painter (no font glyphs involved).
fn section_icon(painter: &egui::Painter, rect: Rect, kind: Kind, color: Color32, t: f64, active: bool) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let stroke = Stroke::new(1.6_f32, color);
    let pulse = if active { 0.5 + 0.5 * ((t * 3.0).sin() as f32) } else { 0.0 };
    match kind {
        Kind::Cpu => {
            let body = Rect::from_center_size(c, vec2(s * 0.5, s * 0.5));
            painter.rect_filled(body, 3.0, color.gamma_multiply(0.18 + 0.25 * pulse));
            painter.rect_stroke(body, 3.0, stroke, egui::StrokeKind::Inside);
            painter.rect_stroke(body.shrink(s * 0.12), 2.0, Stroke::new(1.0_f32, color.gamma_multiply(0.7)), egui::StrokeKind::Inside);
            for i in 0..4 {
                let f = -0.19 + 0.127 * i as f32;
                painter.line_segment([pos2(c.x + s * f, body.top()), pos2(c.x + s * f, body.top() - s * 0.12)], stroke);
                painter.line_segment([pos2(c.x + s * f, body.bottom()), pos2(c.x + s * f, body.bottom() + s * 0.12)], stroke);
                painter.line_segment([pos2(body.left(), c.y + s * f), pos2(body.left() - s * 0.12, c.y + s * f)], stroke);
                painter.line_segment([pos2(body.right(), c.y + s * f), pos2(body.right() + s * 0.12, c.y + s * f)], stroke);
            }
        }
        Kind::Ram => {
            let body = Rect::from_center_size(c, vec2(s * 0.84, s * 0.4));
            painter.rect_filled(body, 2.0, color.gamma_multiply(0.18 + 0.25 * pulse));
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
            for i in 0..6 {
                let x = body.left() + s * 0.08 + i as f32 * s * 0.13;
                painter.rect_filled(Rect::from_min_size(pos2(x, body.top() + s * 0.07), vec2(s * 0.09, s * 0.17)), 1.0, color.gamma_multiply(0.8));
                painter.line_segment([pos2(x + s * 0.045, body.bottom()), pos2(x + s * 0.045, body.bottom() + s * 0.08)], stroke);
            }
        }
        Kind::Storage => {
            let body = Rect::from_center_size(c, vec2(s * 0.8, s * 0.56));
            painter.rect_filled(body, 3.0, color.gamma_multiply(0.18 + 0.25 * pulse));
            painter.rect_stroke(body, 3.0, stroke, egui::StrokeKind::Inside);
            let platter = c + vec2(-s * 0.1, 0.0);
            painter.circle_stroke(platter, s * 0.18, stroke);
            let a = if active { (t * 6.0) as f32 } else { 0.8 };
            painter.line_segment([platter, platter + s * 0.16 * vec2(a.cos(), a.sin())], stroke);
            painter.circle_filled(pos2(body.right() - s * 0.1, c.y), s * 0.035, color);
        }
        Kind::Gpu => {
            let body = Rect::from_center_size(c + vec2(0.0, s * 0.04), vec2(s * 0.88, s * 0.5));
            painter.rect_filled(body, 3.0, color.gamma_multiply(0.18 + 0.25 * pulse));
            painter.rect_stroke(body, 3.0, stroke, egui::StrokeKind::Inside);
            let fan = pos2(body.left() + s * 0.26, body.center().y);
            painter.circle_stroke(fan, s * 0.17, stroke);
            let a0 = if active { (t * 8.0) as f32 } else { 0.4 };
            for i in 0..3 {
                let a = a0 + i as f32 * 2.094;
                painter.line_segment([fan, fan + s * 0.14 * vec2(a.cos(), a.sin())], stroke);
            }
            painter.rect_stroke(Rect::from_min_size(pos2(body.left() + s * 0.5, body.top() + s * 0.12), vec2(s * 0.28, s * 0.26)), 2.0, Stroke::new(1.0_f32, color.gamma_multiply(0.7)), egui::StrokeKind::Inside);
            painter.line_segment([pos2(body.left() + s * 0.05, body.bottom()), pos2(body.left() + s * 0.6, body.bottom())], Stroke::new(2.5_f32, color.gamma_multiply(0.8)));
        }
        Kind::Lan => {
            let router = Rect::from_center_size(c + vec2(0.0, s * 0.22), vec2(s * 0.8, s * 0.22));
            painter.rect_filled(router, 3.0, color.gamma_multiply(0.18 + 0.25 * pulse));
            painter.rect_stroke(router, 3.0, stroke, egui::StrokeKind::Inside);
            painter.circle_filled(pos2(router.left() + s * 0.12, router.center().y), s * 0.03, color);
            painter.circle_filled(pos2(router.left() + s * 0.24, router.center().y), s * 0.03, if active { color.gamma_multiply(pulse) } else { color.gamma_multiply(0.4) });
            let ant = pos2(c.x, router.top());
            painter.line_segment([ant, ant - vec2(0.0, s * 0.2)], stroke);
            for i in 1..=2 {
                let r = s * 0.14 * i as f32;
                let pts: Vec<egui::Pos2> = (0..12).map(|k| ant - vec2(0.0, s * 0.2) + r * vec2((-2.2 + 1.35 * k as f32 / 11.0).cos(), (-2.2 + 1.35 * k as f32 / 11.0).sin())).collect();
                painter.add(egui::Shape::line(pts, Stroke::new(1.3_f32, color.gamma_multiply(if active { 0.4 + 0.6 * pulse } else { 0.7 }))));
            }
        }
        Kind::Web => {
            let r = s * 0.4;
            painter.circle_filled(c, r, color.gamma_multiply(0.14 + 0.2 * pulse));
            painter.circle_stroke(c, r, stroke);
            painter.line_segment([pos2(c.x - r, c.y), pos2(c.x + r, c.y)], Stroke::new(1.0_f32, color.gamma_multiply(0.7)));
            painter.line_segment([pos2(c.x, c.y - r), pos2(c.x, c.y + r)], Stroke::new(1.0_f32, color.gamma_multiply(0.7)));
            for k in [0.45f32, -0.45] {
                let pts: Vec<egui::Pos2> = (0..=16).map(|i| {
                    let a = -1.5708 + 3.1416 * i as f32 / 16.0;
                    pos2(c.x + r * k * a.cos(), c.y + r * a.sin())
                }).collect();
                painter.add(egui::Shape::line(pts, Stroke::new(1.0_f32, color.gamma_multiply(0.7))));
            }
            if active {
                let a = (t * 2.5) as f32;
                painter.circle_filled(c + r * vec2(a.cos(), a.sin() * 0.45), s * 0.05, color);
            }
        }
    }
}

/// Moving-gradient band shown while a test runs.
fn sweep_bar(ui: &mut Ui, color: Color32, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, TRACK());
    let done = Rect::from_min_size(rect.min, vec2(rect.width() * fraction.clamp(0.0, 1.0), rect.height()));
    painter.rect_filled(done, 3.0, color.gamma_multiply(0.55));
    let t = ui.input(|i| i.time);
    let phase = ((t * 0.9) % 1.0) as f32;
    let x = rect.left() + rect.width() * phase;
    for i in 0..6 {
        let w = 26.0 - 4.0 * i as f32;
        let seg = Rect::from_center_size(pos2(x - 8.0 * i as f32, rect.center().y), vec2(w.max(4.0), rect.height()));
        painter.rect_filled(seg.intersect(rect), 3.0, Color32::WHITE.gamma_multiply(0.25 - 0.04 * i as f32));
    }
    crate::theme::repaint_in(ui.ctx(), std::time::Duration::from_millis(40));
}

/// Row of large numbers with captions; wraps into as many lines as needed. `signs` say which are new;
/// one sign counts for all that follow.
fn headline_row(ui: &mut Ui, items: &[(String, String, Color32)], signs: &[Option<Sign>]) {
    const GAP: f32 = 8.0;
    let width = ui.available_width();
    // as many beside each other as can be read well, and every row filled to the end
    let wide = |text: &str, font: FontId| ui.painter().layout_no_wrap(text.to_owned(), font, TEXT()).size().x;
    let needs = items.iter().map(|(value, caption, _)| wide(value, FontId::monospace(16.0)).max(wide(caption, FontId::proportional(8.0)))).fold(90.0, f32::max) + 16.0;
    let per_row = (((width + GAP) / (needs + GAP)) as usize).clamp(1, items.len().max(1));
    let rows = items.len().div_ceil(per_row);
    let more = air_for(ui, rows, 18.0);
    air_taken(ui, more * rows as f32);
    let mut signs = signs.iter();
    let mut sign: &Option<Sign> = &None;
    let mut rest = items;
    for row in 0..rows {
        let (chunk, others) = rest.split_at(items.len() / rows + (row < items.len() % rows) as usize);
        rest = others;
        let item_w = (width - GAP * (chunk.len() as f32 - 1.0)) / chunk.len() as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (value, caption, color) in chunk {
                sign = signs.next().unwrap_or(sign);
                let (rect, _) = ui.allocate_exact_size(vec2(item_w, 46.0 + more), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, 6.0, color.gamma_multiply(0.08));
                painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 2.0, *color);
                let middle = rect.center().y;
                let (text, font) = fit_mono(painter, value, 19.0 + more * 0.25, 11.0, rect.width() - 16.0, TEXT());
                painter.text(pos2(rect.left() + 10.0, middle - 6.0 - more * 0.15), Align2::LEFT_CENTER, text, FontId::monospace(font.size), TEXT());
                let (cap, cap_font) = fit_text(painter, caption, 9.5 + more * 0.06, 8.0, rect.width() - 16.0, MUTED());
                painter.text(pos2(rect.left() + 10.0, middle + 12.0 + more * 0.15), Align2::LEFT_CENTER, cap, cap_font, MUTED());
                // on the corner, where the number never reaches
                if let Some(sign @ Sign::New(_)) = sign {
                    let end = (rect.right() + 3.0).min(ui.clip_rect().right() - 1.0);
                    sign.draw(painter, pos2(end - badge_size(painter, sign.words()).x, rect.top()));
                }
            }
        });
    }
}

fn live_strip(ui: &mut Ui, live: &Live, color: Color32) {
    ui.horizontal(|ui| {
        ring_gauge(ui, 54.0, Some(live.fraction), color, &format!("{:.0}%", live.fraction * 100.0), "progress", "");
        ui.add_space(4.0);
        let spark_w = (ui.available_width() * 0.4).clamp(80.0, 320.0);
        let text_w = (ui.available_width() - spark_w - 16.0).max(120.0);
        ui.allocate_ui_with_layout(vec2(text_w, 62.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_max_width(text_w);
            ui.add(egui::Label::new(RichText::new(&live.phase).size(12.0).strong()).truncate());
            let number = if live.number >= 1000.0 {
                group_thousands(live.number.round() as u64)
            } else if live.number >= 100.0 {
                format!("{:.0}", live.number)
            } else {
                format!("{:.2}", live.number)
            };
            ui.label(RichText::new(format!("{number} {}", live.unit)).size(22.0).monospace().color(color));
            if !live.values.is_empty() {
                let values: Vec<String> = live.values.iter().map(|(k, v)| format!("{k} {v}")).collect();
                one_line(ui, &values.join("  ·  "), 10.0, MUTED());
            }
        });
        if !live.series.is_empty() {
            let max = live.series.iter().copied().fold(0.0f32, f32::max) * 1.15;
            sparkline(ui, &live.series, max.max(1e-6), color, vec2(spark_w, 54.0), 240);
        }
    });
    if !live.note.is_empty() {
        ui.add(egui::Label::new(RichText::new(&live.note).size(9.5).color(DIM())).wrap());
    }
}

// ---- the tab ---------------------------------------------------------------------

const SECTIONS: [(Kind, &str, &str); Kind::ALL.len()] = [
    (Kind::Cpu, "CPU", "ray tracing and a 3D island without the graphics card, π digits, AI, sorting, video and audio"),
    (Kind::Ram, "Memory", "streaming bandwidth of one and all threads, latency from L1 to DRAM"),
    (Kind::Storage, "Storage", "sequential 1 MiB and random 4 KiB with the cache bypassed"),
    #[cfg(windows)]
    (Kind::Gpu, "GPU", "a city like in a game, ray tracing, a landscape, colliding galaxies, AI and memory, on every graphics card"),
    (Kind::Lan, "Local network", "gateway latency and jitter, TCP connect, DNS resolver, TCP stack"),
    (Kind::Web, "Internet", "DNS, ping, HTTPS first byte, download and upload"),
];

pub(crate) fn section_color(kind: Kind) -> Color32 {
    match kind {
        Kind::Cpu => BLUE,
        Kind::Ram => PURPLE,
        Kind::Storage => AMBER,
        Kind::Gpu => NV_GREEN,
        Kind::Lan => TEAL,
        Kind::Web => CYAN,
    }
}

pub fn bench_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let hub = state.bench_hub.clone();
    // options always follow the settings; the volume too unless the user picked none
    if let Ok(mut s) = hub.lock() {
        if !s.running {
            s.options = benchmarks::Options::from_settings(&state.settings);
            if !state.settings.bench_volume.is_empty() && s.volumes.iter().any(|v| v.letter == state.settings.bench_volume) {
                s.volume = state.settings.bench_volume.clone();
            }
            // the chosen adapter must still exist and be up; otherwise Windows' own route
            s.net_adapter = cx.snap.adapters.iter().find(|a| a.up && a.name == state.settings.bench_adapter).cloned();
        }
    }
    let (running, live, results, previous, marks, queue, volume, volumes, adapters) = {
        let s = hub.lock().unwrap();
        (s.running, s.live.clone(), s.results.clone(), s.previous.clone(), Arc::clone(&s.marks), s.queue.clone(), s.volume.clone(), s.volumes.clone(), s.gpu_adapters.clone())
    };
    if running {
        crate::theme::repaint_in(ui.ctx(), std::time::Duration::from_millis(80));
    }
    let section = state.bench_section.min(SECTIONS.len() - 1);
    let (kind, name, blurb) = SECTIONS[section];
    let color = section_color(kind);
    let t = ui.input(|i| i.time);

    // ---- section strip ----
    let wide = ui.available_width() >= 1180.0;
    card(ui, |ui| {
        // the counters reach over the upper edge of the buttons
        ui.add_space(4.0);
        let active = running && live.kind == Some(kind);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (i, (k, label, _)) in SECTIONS.iter().enumerate() {
                let selected = section == i;
                let busy = live.kind == Some(*k) && running;
                let col = section_color(*k);
                let (rect, resp) = ui.allocate_exact_size(vec2(118.0, 34.0), Sense::click());
                if resp.clicked() {
                    state.bench_section = i;
                }
                let painter = ui.painter();
                let fill = if selected { col.gamma_multiply(0.22) } else if resp.hovered() { faint(14) } else { faint(6) };
                painter.rect_filled(rect, 8.0, fill);
                if selected {
                    painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, col.gamma_multiply(0.8)), egui::StrokeKind::Inside);
                }
                section_icon(painter, Rect::from_min_size(rect.min + vec2(6.0, 4.0), vec2(26.0, 26.0)), *k, if selected || busy { col } else { MUTED() }, t, busy);
                painter.text(pos2(rect.left() + 38.0, rect.center().y), Align2::LEFT_CENTER, *label, FontId::proportional(11.5), if selected { TEXT() } else { MUTED() });
                if busy {
                    painter.circle_filled(pos2(rect.right() - 9.0, rect.top() + 9.0), 3.0, col.gamma_multiply(0.5 + 0.5 * ((t * 4.0).sin() as f32)));
                } else if marks.is_unseen(*k) {
                    let new = marks.ran_in(*k);
                    let words = new.len().to_string();
                    badge(painter, pos2(rect.right() - badge_size(painter, &words).x + 3.0, rect.top() + 2.0), &words, GREEN, true, 0.0);
                    let names = new.iter().map(|test| test.label()).collect::<Vec<_>>().join(", ");
                    resp.on_hover_text(format!("New: {names}"));
                }
            }
            if wide {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_size_before_wrap().x, 34.0), Sense::hover());
                let painter = ui.painter();
                painter.line_segment([rect.left_top() + vec2(8.0, 4.0), rect.left_bottom() + vec2(8.0, -4.0)], Stroke::new(1.0_f32, CARD_BORDER()));
                let left = rect.left() + 24.0;
                painter.text(pos2(left, rect.top() + 9.0), Align2::LEFT_CENTER, name, FontId::proportional(15.0), TEXT());
                let (words, font) = fit_text(painter, blurb, 11.0, 9.5, rect.right() - left, MUTED());
                painter.text(pos2(left, rect.bottom() - 6.0), Align2::LEFT_CENTER, words, font, MUTED());
            }
        });
        ui.add_space(6.0);
        // ---- hero: icon, title, blurb, controls ----
        ui.horizontal(|ui| {
            if !wide {
                let (icon_rect, _) = ui.allocate_exact_size(vec2(54.0, 54.0), Sense::hover());
                ui.painter().rect_filled(icon_rect, 10.0, color.gamma_multiply(0.14));
                section_icon(ui.painter(), icon_rect.shrink(8.0), kind, color, t, active);
                ui.add_space(6.0);
            }
            ui.vertical(|ui| {
                if !wide {
                    ui.label(RichText::new(name).size(18.0).strong());
                    ui.add(egui::Label::new(RichText::new(blurb).size(10.5).color(MUTED())).wrap());
                    ui.add_space(2.0);
                }
                let options = hub.lock().map(|s| s.options).unwrap_or_else(|_| benchmarks::Options::from_settings(&state.settings));
                let gpu_count = adapters.len().max(1);
                let selected_in = |k: Kind| k.tests().iter().filter(|t| options.has(**t)).count();
                let est = |kinds: &[Kind]| benchmarks::estimate(kinds, &options, gpu_count);
                ui.horizontal_wrapped(|ui| {
                    let gpu_loads: Vec<(String, f32)> = cx.snap.gpus.iter().map(|g| (g.name.clone(), crate::tabs::gpu_load(g).unwrap_or(0.0))).collect();
                    let ctx = ui.ctx().clone();
                    let launch = |kinds: Vec<Kind>| {
                        if let Ok(mut s) = hub.lock() {
                            s.gpu_loads = gpu_loads.clone();
                        }
                        benchmarks::start(&hub, kinds, ctx.clone());
                    };
                    if running {
                        if ghost_button(ui, Some(crate::icons::Icon::Close), "Stop", RED).clicked() {
                            if let Ok(s) = hub.lock() {
                                s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        if !state.bench_stage.is_open() {
                            let watch = action_button(ui, Some(crate::icons::Icon::Expand), "Watch", live.kind.map_or(color, section_color), true);
                            if watch.on_hover_text("Shows the test in large").clicked() {
                                state.bench_stage.open(ui.ctx());
                            }
                        }
                        let queued = if queue.is_empty() { String::new() } else { format!(" · then {}", queue.iter().map(|k| k.label()).collect::<Vec<_>>().join(", ")) };
                        ui.label(RichText::new(format!("running {}{}", live.kind.map(|k| k.label()).unwrap_or(""), queued)).size(10.5).color(DIM()));
                    } else {
                        let n_sel = selected_in(kind);
                        let run_tip = if n_sel == 0 {
                            "no test of this section is selected - tick some below".to_owned()
                        } else {
                            format!("{n_sel} of {} tests · about {}", kind.tests().len(), fmt_est(est(&[kind])))
                        };
                        let run = action_button(ui, Some(crate::icons::Icon::Play), &format!("Run {name}"), color, n_sel > 0);
                        if run.on_hover_text(run_tip).clicked() {
                            launch(vec![kind]);
                        }
                        let all: Vec<Kind> = Kind::ALL.iter().copied().filter(|k| selected_in(*k) > 0).collect();
                        let all_tip = format!(
                            "{} - one after another, about {}",
                            all.iter().map(|k| format!("{} ({})", k.label(), selected_in(*k))).collect::<Vec<_>>().join(", "),
                            fmt_est(est(&all))
                        );
                        if ghost_button(ui, Some(crate::icons::Icon::Play), "Run everything", color).on_hover_text(all_tip).clicked() && !all.is_empty() {
                            launch(all.clone());
                        }
                        // pick sections
                        let some = egui::Button::new(RichText::new("Run some…").size(11.5)).min_size(vec2(0.0, 26.0)).corner_radius(8.0).fill(faint(4));
                        egui::menu::menu_custom_button(ui, some, |ui| {
                            ui.set_min_width(300.0);
                            ui.label(RichText::new("Sections to run, with the tests selected in each").size(10.5).color(MUTED()));
                            for (i, k) in Kind::ALL.iter().enumerate() {
                                let n = selected_in(*k);
                                let mut on = state.bench_pick & (1 << i) != 0 && n > 0;
                                let label = if n == 0 {
                                    format!("{} · no test selected", k.label())
                                } else {
                                    format!("{} · {n} of {} tests · ≈ {}", k.label(), k.tests().len(), fmt_est(est(&[*k])))
                                };
                                if ui.add_enabled(n > 0, egui::Checkbox::new(&mut on, RichText::new(label).size(11.0))).changed() {
                                    if on {
                                        state.bench_pick |= 1 << i;
                                    } else {
                                        state.bench_pick &= !(1 << i);
                                    }
                                }
                            }
                            let picked: Vec<Kind> = Kind::ALL.iter().enumerate().filter(|(i, k)| state.bench_pick & (1 << i) != 0 && selected_in(**k) > 0).map(|(_, k)| *k).collect();
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let words = format!("Start {} section{} · ≈ {}", picked.len(), if picked.len() == 1 { "" } else { "s" }, fmt_est(est(&picked)));
                                if action_button(ui, Some(crate::icons::Icon::Play), &words, color, !picked.is_empty()).clicked() {
                                    launch(picked.clone());
                                    ui.close_menu();
                                }
                                if word_button(ui, "all", color).clicked() {
                                    state.bench_pick = 0x3F;
                                }
                                if word_button(ui, "none", color).clicked() {
                                    state.bench_pick = 0;
                                }
                            });
                        });
                    }
                    ui.add_space(6.0);
                    let st = &mut state.settings;
                    match kind {
                        Kind::Cpu => {
                            let wide = chooser_name(ui, "π", 58.0);
                            egui::ComboBox::from_id_salt("pi_secs").width(wide).selected_text(format!("{} s", st.bench_pi_seconds)).show_ui(ui, |ui| {
                                for v in [10u64, 30, 60] {
                                    ui.selectable_value(&mut st.bench_pi_seconds, v, format!("{v} s"));
                                }
                            });
                        }
                        Kind::Storage => {
                            let wide = chooser_name(ui, "volume", 180.0);
                            let mut vol = volume.clone();
                            egui::ComboBox::from_id_salt("bench_volume").width(wide).selected_text(volume_label(&volumes, &vol)).show_ui(ui, |ui| {
                                for v in &volumes {
                                    ui.selectable_value(&mut vol, v.letter.clone(), volume_label(&volumes, &v.letter));
                                }
                            });
                            if vol != volume {
                                st.bench_volume = vol.clone();
                                hub.lock().unwrap().volume = vol;
                            }
                        }
                        Kind::Lan | Kind::Web => {
                            let wide = chooser_name(ui, "adapter", 260.0);
                            let usable: Vec<&crate::snapshot::AdapterInfo> = cx.snap.adapters.iter().filter(|a| a.up && a.kind != "loopback" && a.addresses.iter().any(|ip| ip.is_ipv4())).collect();
                            let current = if usable.iter().any(|a| a.name == st.bench_adapter) { st.bench_adapter.clone() } else { String::new() };
                            let shown = |name: &str| -> String {
                                if name.is_empty() {
                                    return here!("Automatic (Windows route)").to_owned();
                                }
                                match usable.iter().find(|a| a.name == name) {
                                    Some(a) => format!("{} · {}", a.name, a.addresses.iter().find(|ip| ip.is_ipv4()).map(|ip| ip.to_string()).unwrap_or_default()),
                                    None => name.to_owned(),
                                }
                            };
                            let mut pick = current.clone();
                            egui::ComboBox::from_id_salt("bench_adapter").width(wide).selected_text(shown(&pick)).show_ui(ui, |ui| {
                                ui.selectable_value(&mut pick, String::new(), shown(""));
                                for a in &usable {
                                    let gw = a.gateways.iter().find(|g| g.is_ipv4()).map(|g| format!("gateway {g}")).unwrap_or_else(|| "no gateway".to_owned());
                                    ui.selectable_value(&mut pick, a.name.clone(), format!("{} ({}) · {gw}", shown(&a.name), a.kind));
                                }
                            });
                            if pick != current {
                                st.bench_adapter = pick;
                            }
                            let tip = here!("Automatic: Windows picks the route (HTTPS through WinHTTP, proxy-aware). A specific adapter: every socket is bound to that adapter's address, so ping, DNS and the speed test all go out through it (plain HTTP to the same Cloudflare endpoint). Lets you compare Wi-Fi with Ethernet, or test a VPN / USB tether.");
                            ui.label(RichText::new("?").size(10.5).color(DIM())).on_hover_text(tip);
                        }
                        _ => {}
                    }
                    if ghost_button(ui, Some(crate::icons::Icon::Chart), "History", color).on_hover_text("Every run so far of each test").clicked() {
                        crate::bench_past::ask_section(ui.ctx(), kind);
                    }
                    if !running && ghost_button(ui, Some(crate::icons::Icon::Expand), "Picture", color).on_hover_text("All results in one picture, to keep or to share").clicked() {
                        state.bench_card.open(ui, crate::bench_card::facts(cx.info, &results, &marks, cx.utc_offset));
                    }
                    if ghost_button(ui, Some(crate::icons::Icon::Sliders), "Settings", color).on_hover_text("Threads, seconds, file size, internet streams").clicked() {
                        state.settings_view.open("Benchmarks");
                        state.actions.open_settings = true;
                    }
                });
                // ---- which tests of this section run ----
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    ui.label(RichText::new("tests").size(10.5).color(MUTED()));
                    let st = &mut state.settings;
                    let mut mask = benchmarks::Test::mask_from_skip(&st.bench_skip);
                    let before = mask;
                    for t in kind.tests() {
                        let on = mask & t.bit() != 0;
                        if test_chip(ui, t.label(), on, color).on_hover_text(t.help()).clicked() && !running {
                            mask ^= t.bit();
                        }
                    }
                    if word_button(ui, "all", color).clicked() && !running {
                        for t in kind.tests() {
                            mask |= t.bit();
                        }
                    }
                    if word_button(ui, "none", color).clicked() && !running {
                        for t in kind.tests() {
                            mask &= !t.bit();
                        }
                    }
                    if mask != before {
                        st.bench_skip = benchmarks::Test::skip_from_mask(mask);
                        if let Ok(mut s) = hub.lock() {
                            s.options.tests = mask;
                        }
                    }
                    let n = selected_in(kind);
                    let words = format!("{n} of {} · ≈ {}", kind.tests().len(), fmt_est(est(&[kind])));
                    ui.add(egui::Label::new(RichText::new(words).size(10.0).color(DIM())).extend());
                });
            });
        });
        if !(running && live.kind == Some(kind)) {
            fresh_row(ui, &marks, kind);
        }
        if running && live.kind.is_some() {
            ui.add_space(4.0);
            sweep_bar(ui, live.kind.map(section_color).unwrap_or(color), live.fraction);
            ui.add_space(4.0);
            live_strip(ui, &live, live.kind.map(section_color).unwrap_or(color));
        }
    });

    match kind {
        Kind::Cpu => cpu_section(ui, cx, state, &results, &previous, &marks, running && live.kind == Some(Kind::Cpu), &live),
        Kind::Ram => ram_section(ui, cx, &results, &previous, &marks),
        Kind::Storage => storage_section(ui, cx, &results, &previous, &marks, &volumes),
        Kind::Gpu => gpu_section(ui, cx, state, &results, &previous, &marks, &adapters, &live, running && live.kind == Some(Kind::Gpu)),
        Kind::Lan => lan_section(ui, cx, &results, &previous, &marks),
        Kind::Web => web_section(ui, cx, &results, &previous, &marks),
    }
    look_at_new(ui, state, &marks, kind);
    crate::bench_stage::show(ui.ctx(), cx, state);
    crate::bench_past::show(ui.ctx(), cx, state, &marks);
    crate::bench_card::show(ui.ctx(), cx, state);
}

/// Somebody who has had a section before his eyes for some seconds has seen what is new in it.
fn look_at_new(ui: &Ui, state: &TabState, marks: &Marks, kind: Kind) {
    const LOOKED_AT_S: f64 = 3.0;
    let place = Id::new("section of the benchmarks that is looked at");
    let now = ui.input(|i| i.time);
    let covered = state.bench_stage.is_open() || !ui.input(|i| i.focused);
    let (section, since, last): (Kind, f64, f64) = ui.data(|d| d.get_temp(place)).unwrap_or((kind, now, now));
    // another section, or the page was left in between
    let since = if section != kind || now - last > 10.0 || covered || !marks.is_unseen(kind) { now } else { since };
    ui.data_mut(|d| d.insert_temp(place, (kind, since, now)));
    if !marks.is_unseen(kind) || covered {
        return;
    }
    if now - since >= LOOKED_AT_S {
        if let Ok(mut hub) = state.bench_hub.lock() {
            Arc::make_mut(&mut hub.marks).seen(kind);
        }
    } else {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(LOOKED_AT_S - (now - since) + 0.05));
    }
}

/// Short estimate text: "18 s", "1 min 20 s", "1 h 05 min".
fn fmt_est(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{} h {:02} min", s / 3600, (s / 60) % 60)
    }
}

/// Toggle chip for one test: a check square and the name; filled with the section colour when on.
fn test_chip(ui: &mut Ui, label: &str, on: bool, color: Color32) -> egui::Response {
    let font = FontId::proportional(10.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, TEXT());
    let pad = vec2(8.0, 4.0);
    let box_w = 14.0;
    let size = vec2(galley.size().x + box_w + pad.x * 2.0, galley.size().y + pad.y * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    let fill = if on { color.gamma_multiply(0.2) } else if response.hovered() { HOVER() } else { faint(4) };
    painter.rect_filled(rect, 7.0, fill);
    painter.rect_stroke(rect, 7.0, Stroke::new(1.0_f32, if on { color.gamma_multiply(0.7) } else { CARD_BORDER() }), egui::StrokeKind::Inside);
    let sq = Rect::from_center_size(pos2(rect.left() + pad.x + 5.0, rect.center().y), vec2(10.0, 10.0));
    if on {
        painter.rect_filled(sq, 2.0, color);
        painter.line_segment([pos2(sq.left() + 2.5, sq.center().y), pos2(sq.center().x - 0.5, sq.bottom() - 2.5)], Stroke::new(1.6_f32, Color32::BLACK));
        painter.line_segment([pos2(sq.center().x - 0.5, sq.bottom() - 2.5), pos2(sq.right() - 2.0, sq.top() + 2.5)], Stroke::new(1.6_f32, Color32::BLACK));
    } else {
        painter.rect_stroke(sq, 2.0, Stroke::new(1.0_f32, MUTED()), egui::StrokeKind::Inside);
    }
    painter.galley(pos2(rect.left() + pad.x + box_w, rect.top() + pad.y), galley, if on { TEXT() } else { MUTED() });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The name of a chooser in a row that wraps, and how wide the chooser may be. Both go to the next
/// line together where they do not fit; unlike a button, a chooser does not do that by itself.
fn chooser_name(ui: &mut Ui, name: &str, width: f32) -> f32 {
    let words = ui.painter().layout_no_wrap(name.to_owned(), FontId::proportional(10.5), MUTED()).size().x;
    let beside = words + 2.0 * ui.spacing().item_spacing.x;
    if ui.available_size_before_wrap().x < beside + width {
        ui.end_row();
    }
    let width = width.min(ui.available_size_before_wrap().x - beside).max(40.0);
    ui.label(RichText::new(name).size(10.5).color(MUTED()));
    width
}

/// Card shown before a section has ever run.
fn idle_card(ui: &mut Ui, kind: Kind, title: &str, text: &str) {
    let color = section_color(kind);
    if !title.is_empty() {
        section(ui, title, None);
    }
    ui.horizontal(|ui| {
        let (icon_rect, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
        ui.painter().rect_filled(icon_rect, 8.0, color.gamma_multiply(0.1));
        section_icon(ui.painter(), icon_rect.shrink(7.0), kind, color.gamma_multiply(0.8), 0.0, false);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.label(RichText::new("Not run yet").size(12.0).strong().color(MUTED()));
            ui.add(egui::Label::new(RichText::new(text).size(10.5).color(DIM())).wrap());
        });
    });
}

/// The tests of a section with what each of them does, for the time before their first run. Those
/// that are not chosen are dimmed.
fn tests_list(ui: &mut Ui, kind: Kind, chosen: u64) {
    let tests = kind.tests();
    let long = |test: &Test| ui.painter().layout_no_wrap(capital(test.label()), FontId::proportional(11.5), TEXT()).size().x;
    let name_w = 16.0 + tests.iter().map(long).fold(0.0, f32::max) + 16.0;
    let width = ui.available_width();
    for test in tests {
        let on = chosen & test.bit() != 0;
        let [ink, soft, dot] = if on { [TEXT(), MUTED(), section_color(kind)] } else { [DIM(); 3] };
        let words = ui.painter().layout(test.help().to_owned(), FontId::proportional(10.5), soft, (width - name_w).max(120.0));
        let name = ui.painter().layout_no_wrap(capital(test.label()), FontId::proportional(11.5), ink);
        let line = name.size().y;
        let high = words.size().y.max(line);
        let more = air(ui, 14.0);
        let (rect, _) = ui.allocate_exact_size(vec2(width, high + 3.0 + more), Sense::hover());
        // name and dot stand beside the first line of the words
        let top = rect.top() + (rect.height() - high) / 2.0;
        let painter = ui.painter();
        painter.circle_filled(pos2(rect.left() + 5.0, top + line / 2.0), 2.5, dot);
        painter.galley(pos2(rect.left() + 16.0, top), name, ink);
        painter.galley(pos2(rect.left() + name_w, top + 1.0), words, soft);
    }
}

fn volume_label(volumes: &[benchmarks::storage::Volume], letter: &str) -> String {
    match volumes.iter().find(|v| v.letter == letter) {
        Some(v) => format!("{} {} · {} free", v.letter, if v.label.is_empty() { v.fs.clone() } else { v.label.clone() }, fmt_gib(v.free)),
        None => letter.to_owned(),
    }
}

// ---- CPU -------------------------------------------------------------------------

fn cpu_section(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, results: &benchmarks::Results, previous: &benchmarks::Results, marks: &Marks, running: bool, live: &Live) {
    let ages = Ages::new(ui, cx, marks, Kind::Cpu);
    let mut flow = flow_salted(ui, cx, 1);
    let r = results.cpu.as_ref();
    let p = previous.cpu.as_ref();
    let x = |key: &str| r.and_then(|r| benchmarks::extra(&r.extras, key));
    let px = |key: &str| p.and_then(|p| benchmarks::extra(&p.extras, key));
    let threads = |test: Test| r.map_or(cx.info.logical_cpus.max(1), |r| r.threads_of(test));
    flow.card(|ui| {
        ages.title(ui, "π DIGITS IN THE TIME BUDGET", &[Test::CpuPi], None);
        let text = if running { live.text.clone() } else { r.map(|r| r.hex_prefix.clone()).unwrap_or_default() };
        if !text.is_empty() || running {
            digits_ticker(ui, &text, running);
        }
        ui.add_space(4.0);
        match r {
            Some(r) => {
                let scaling = if r.single_terms_per_s > 0.0 { r.multi_terms_per_s / r.single_terms_per_s } else { 0.0 };
                headline_row(ui, &[
                    (group_thousands(r.multi_digits), format!("hex digits · {} threads · {:.0} s", r.threads_of(Test::CpuPi), r.seconds), CYAN),
                    (group_thousands(r.single_digits), format!("hex digits · 1 thread · {:.0} s", r.seconds), BLUE),
                    (format!("{:.1} M/s", r.multi_terms_per_s / 1e6), "series terms · all threads".to_owned(), CYAN),
                    (format!("×{scaling:.1}"), "multi-thread scaling".to_owned(), if scaling > r.threads_of(Test::CpuPi) as f64 * 0.6 { GREEN } else { AMBER }),
                ], &[ages.sign(Test::CpuPi)]);
                ui.add_space(6.0);
                let max = (r.multi_digits.max(r.single_digits) as f64).max(1.0);
                result_bar(ui, "pi_single", "single thread", r.single_digits as f64, max, &format!("{} digits", group_thousands(r.single_digits)), BLUE, p.map(|p| p.single_digits as f64), ages.of(Test::CpuPi));
                result_bar(ui, "pi_multi", &format!("{} threads", r.threads_of(Test::CpuPi)), r.multi_digits as f64, max, &format!("{} digits", group_thousands(r.multi_digits)), CYAN, p.map(|p| p.multi_digits as f64), ages.of(Test::CpuPi));
                let rate_max = r.multi_terms_per_s.max(r.single_terms_per_s).max(1.0);
                result_bar(ui, "rate_single", "series terms · 1 thread", r.single_terms_per_s, rate_max, &format!("{:.1} M/s", r.single_terms_per_s / 1e6), BLUE, p.map(|p| p.single_terms_per_s), ages.of(Test::CpuPi));
                result_bar(ui, "rate_multi", "series terms · all", r.multi_terms_per_s, rate_max, &format!("{:.1} M/s", r.multi_terms_per_s / 1e6), CYAN, p.map(|p| p.multi_terms_per_s), ages.of(Test::CpuPi));
                let verified = if r.verified { "digits verified against the known expansion" } else { "digits not verified" };
                let decimal = format!("≈ {} decimal digits (multi)", group_thousands((r.multi_digits as f64 * 1.2041) as u64));
                tag_row(ui, &[(verified, if r.verified { GREEN } else { RED }), (decimal.as_str(), DIM()), ("BBP digit extraction", DIM())]);
            }
            None if running => {
                ui.label(RichText::new("measuring…").size(10.5).color(DIM()));
            }
            None => {
                ui.add(egui::Label::new(RichText::new("The test computes hexadecimal digits of π one by one (Bailey-Borwein-Plouffe): first on one thread, then on every thread, each for the chosen time. Later digits cost more series terms, so the term rate is the score that scales with cores.").size(10.5).color(DIM())).wrap());
            }
        }
    });
    flow.card(|ui| {
        ages.title(ui, "FP32 FMA THROUGHPUT", &[Test::CpuFma], Some("8-wide AVX2 FMA loop, measured"));
        match r {
            Some(r) => {
                headline_row(ui, &[
                    (format!("{:.2} TFLOPS", r.multi_gflops / 1000.0), format!("FP32 · all {} threads", r.threads_of(Test::CpuFma)), CYAN),
                    (format!("{:.0} GFLOPS", r.single_gflops), "FP32 · one core".to_owned(), BLUE),
                ], &[ages.sign(Test::CpuFma)]);
                ui.add_space(6.0);
                let max = r.multi_gflops.max(r.single_gflops).max(1.0);
                result_bar(ui, "fl_single", "one core", r.single_gflops, max, &format!("{:.0} GFLOPS", r.single_gflops), BLUE, p.map(|p| p.single_gflops), ages.of(Test::CpuFma));
                result_bar(ui, "fl_multi", "all cores", r.multi_gflops, max, &format!("{:.0} GFLOPS", r.multi_gflops), CYAN, p.map(|p| p.multi_gflops), ages.of(Test::CpuFma));
            }
            None => {
                ui.label(RichText::new("Runs with the π test.").size(10.5).color(DIM()));
            }
        }
    });
    // ---- what the CPU draws ----
    let previews = r.map(|r| r.previews.as_slice()).unwrap_or_default();
    flow.card(|ui| scene_card_for(ui, state, live, running, Kind::Cpu, "WHAT THE CPU IS DRAWING", previews, &ages));
    // ---- rendering · 3D ----
    flow.card(|ui| {
        ages.title(ui, "RAY TRACING AND 3D", &[Test::CpuRender, Test::CpuRaster], Some("by the processor alone, all threads"));
        match (x("render_mrays"), x("raster_mtris")) {
            (Some(mrays), Some(mtris)) => {
                headline_row(ui, &[
                    (format!("{mrays:.0} M rays/s"), format!("flower of mirrors, {:.0} fps", x("render_fps").unwrap_or(0.0)), PURPLE),
                    (format!("{mtris:.1} M tri/s"), format!("island, {:.0} fps", x("raster_fps").unwrap_or(0.0)), BLUE),
                ], &[ages.sign(Test::CpuRender), ages.sign(Test::CpuRaster)]);
                ui.add_space(6.0);
                let m1 = mrays.max(px("render_mrays").unwrap_or(0.0)).max(1.0);
                result_bar(ui, "cpu_rt", "ray tracing", mrays, m1, &format!("{mrays:.1} M rays/s"), PURPLE, px("render_mrays"), ages.of(Test::CpuRender));
                let m2 = mtris.max(px("raster_mtris").unwrap_or(0.0)).max(1.0);
                result_bar(ui, "cpu_rs", "triangles", mtris, m2, &format!("{mtris:.1} M tri/s"), BLUE, px("raster_mtris"), ages.of(Test::CpuRaster));
                tag_row(ui, &[("shadows", DIM()), ("reflections", DIM()), ("smooth edges", DIM()), (&format!("{} threads", threads(Test::CpuRender)), DIM())]);
            }
            _ => idle_card(ui, Kind::Cpu, "", "A flower of 1,200 mirrors by ray tracing, and an island of 41,000 triangles drawn the way games do it. No graphics card is involved: this is what the processor manages by itself."),
        }
    });
    // ---- AI ----
    flow.card(|ui| {
        ages.title(ui, "AI WORKLOAD", &[Test::CpuAi], Some("FP32 · SGEMM · convolution · MLP inference"));
        match (x("ai_gemm_gflops"), x("ai_conv_gflops"), x("ai_inferences")) {
            (Some(gemm), Some(conv), Some(inf)) => {
                let peak = r.map(|r| r.multi_gflops).unwrap_or(0.0);
                headline_row(ui, &[
                    (format!("{gemm:.0} GFLOPS"), "matrix multiply 512³".to_owned(), NV_GREEN),
                    (format!("{conv:.0} GFLOPS"), "3×3 convolution 32-32 ch".to_owned(), GREEN),
                    (format!("{}/s", group_thousands(inf as u64)), "MLP inferences 784-256-10".to_owned(), CYAN),
                ], &[ages.sign(Test::CpuAi)]);
                ui.add_space(6.0);
                let max = gemm.max(conv).max(peak).max(1.0);
                result_bar(ui, "cpu_gemm", "SGEMM", gemm, max, &format!("{gemm:.0} GFLOPS"), NV_GREEN, px("ai_gemm_gflops"), ages.of(Test::CpuAi));
                result_bar(ui, "cpu_conv", "convolution", conv, max, &format!("{conv:.0} GFLOPS"), GREEN, px("ai_conv_gflops"), ages.of(Test::CpuAi));
                if peak > 0.0 {
                    result_bar(ui, "cpu_aipeak", "FMA peak · all cores", peak, max, &format!("{peak:.0} GFLOPS"), DIM(), None, None);
                    ui.label(RichText::new(format!("the matrix multiply reaches {:.0} % of the FMA peak. The rest is memory traffic, the usual gap between a real program and the peak", 100.0 * gemm / peak)).size(10.0).color(MUTED()));
                }
            }
            _ => idle_card(ui, Kind::Cpu, "", "The kernels behind training and inference: a 512×512×512 FP32 matrix multiply, a 3×3 convolution layer and an MLP forward pass (batch 64), all threads."),
        }
    });
    // ---- mathematics · parallel compute ----
    flow.card(|ui| {
        ages.title(ui, "MATHEMATICS · PARALLEL COMPUTE", &[Test::CpuPrimes, Test::CpuSort], Some("prime sieve · sorting · scaling"));
        match (x("primes_mnums"), x("sort_single"), x("sort_multi")) {
            (Some(mnums), Some(s1), Some(sn)) => {
                let scaling = sn / s1.max(1e-9);
                let pi_scaling = r.map(|r| if r.single_terms_per_s > 0.0 { r.multi_terms_per_s / r.single_terms_per_s } else { 0.0 }).unwrap_or(0.0);
                headline_row(ui, &[
                    (format!("{mnums:.0} M/s"), "integers sieved · 1 thread".to_owned(), AMBER),
                    (format!("{sn:.0} M keys/s"), format!("parallel sort · {} threads", threads(Test::CpuSort)), CYAN),
                    (format!("×{scaling:.1}"), "sort scaling vs 1 thread".to_owned(), if scaling > 2.0 { GREEN } else { AMBER }),
                ], &[ages.sign(Test::CpuPrimes), ages.sign(Test::CpuSort)]);
                ui.add_space(6.0);
                let max = sn.max(s1).max(1.0);
                result_bar(ui, "cpu_sort1", "sort 16 M keys · one thread", s1, max, &format!("{s1:.0} M keys/s"), BLUE, px("sort_single"), ages.of(Test::CpuSort));
                result_bar(ui, "cpu_sortn", "sort 16 M keys · all threads", sn, max, &format!("{sn:.0} M keys/s"), CYAN, px("sort_multi"), ages.of(Test::CpuSort));
                let primes_ok = x("primes_ok").map(|v| v > 0.5).unwrap_or(false);
                let count = x("primes_count").map(|v| group_thousands(v as u64)).unwrap_or_default();
                tag_row(ui, &[
                    (&format!("{count} primes below 10⁸{}", if primes_ok { " - verified" } else { " (unexpected)" }), if primes_ok { GREEN } else { RED }),
                    (&format!("π terms scale ×{pi_scaling:.1}"), DIM()),
                    (if x("sort_ok").map(|v| v > 0.5).unwrap_or(false) { "parallel sort verified" } else { "sort not verified" }, DIM()),
                ]);
            }
            _ => idle_card(ui, Kind::Cpu, "", "Integer mathematics: a sieve of Eratosthenes to 100 000 000 (checked against the known prime count). Parallel compute: 16 million keys sorted on one thread and on all threads, results compared."),
        }
    });
    // ---- video · audio ----
    flow.card(|ui| {
        ages.title(ui, "VIDEO · AUDIO ENCODING (SOFTWARE)", &[Test::CpuVideo, Test::CpuAudio], Some("transform stages · not a hardware encoder"));
        match (x("video_fps"), x("audio_single_x"), x("audio_multi_x")) {
            (Some(vfps), Some(a1), Some(an)) => {
                headline_row(ui, &[
                    (format!("{vfps:.0} fps"), format!("1080p intra transform · {:.0} Mpix/s", x("video_mpix").unwrap_or(0.0)), ORANGE),
                    (format!("×{an:.0}"), "audio coder · realtime · all threads".to_owned(), PINK),
                    (format!("×{a1:.0}"), "audio coder · realtime · 1 thread".to_owned(), PURPLE),
                ], &[ages.sign(Test::CpuVideo), ages.sign(Test::CpuAudio)]);
                ui.add_space(6.0);
                let vmax = vfps.max(px("video_fps").unwrap_or(0.0)).max(1.0);
                result_bar(ui, "cpu_video", "video · RGB-YUV 4:2:0 · 8×8 DCT · quantisation", vfps, vmax, &format!("{vfps:.0} frames/s"), ORANGE, px("video_fps"), ages.of(Test::CpuVideo));
                let amax = an.max(a1).max(1.0);
                result_bar(ui, "cpu_audio1", "audio · 2048-FFT band coder · 1 thread", a1, amax, &format!("×{a1:.0} realtime"), PURPLE, px("audio_single_x"), ages.of(Test::CpuAudio));
                result_bar(ui, "cpu_audion", "audio · all threads", an, amax, &format!("×{an:.0} realtime"), PINK, px("audio_multi_x"), ages.of(Test::CpuAudio));
                ui.label(RichText::new("These are the compute-heavy stages of an encoder (colour conversion, DCT, quantisation / windowed FFT and bit allocation) written here in Rust. They compare one PC with another; they are not the speed of a certain codec.").size(10.0).color(DIM()));
            }
            _ => idle_card(ui, Kind::Cpu, "", "The transform stages of a video encoder on 1920×1080 frames and of a transform audio coder on 48 kHz stereo, written in plain Rust: how fast this CPU would encode in software."),
        }
    });
    // the results come first: where room is short, the facts scroll
    flow.yielding(170.0);
    cpu_spec_card(&mut flow, cx);
    cache_spec_card(&mut flow, cx);
}

// ---- memory ----------------------------------------------------------------------

fn ram_section(ui: &mut Ui, cx: &TabCtx, results: &benchmarks::Results, previous: &benchmarks::Results, marks: &Marks) {
    let ages = Ages::new(ui, cx, marks, Kind::Ram);
    let mut flow = flow_salted(ui, cx, 2);
    let r = results.ram.as_ref();
    let p = previous.ram.as_ref();
    let theoretical = memory_theoretical_gbs(cx);
    flow.card(|ui| {
        ages.title(ui, "BANDWIDTH", &[Test::RamBandwidth], None);
        match r.filter(|r| r.read_gbs > 0.0) {
            Some(r) => {
                let dram = r.latency.last().map(|(_, v)| *v).unwrap_or(0.0);
                headline_row(ui, &[
                    (format!("{:.1} GB/s", r.read_gbs), format!("read · {} threads", r.threads), PURPLE),
                    (format!("{:.1} GB/s", r.write_gbs), "write · all threads".to_owned(), PINK),
                    (format!("{:.1} GB/s", r.copy_gbs), "copy · all threads".to_owned(), BLUE),
                    (if dram > 0.0 { format!("{dram:.0} ns") } else { dash() }, "DRAM latency".to_owned(), TEAL),
                ], &[ages.sign(Test::RamBandwidth), ages.sign(Test::RamBandwidth), ages.sign(Test::RamBandwidth), ages.sign(Test::RamLatency)]);
                ui.add_space(6.0);
                let max = [r.read_gbs, r.write_gbs, r.copy_gbs, r.single_read_gbs, r.single_write_gbs, theoretical].iter().cloned().fold(1.0, f64::max);
                result_bar(ui, "ram_read", &format!("read · {} threads", r.threads), r.read_gbs, max, &format!("{:.1} GB/s", r.read_gbs), PURPLE, p.map(|p| p.read_gbs), ages.of(Test::RamBandwidth));
                result_bar(ui, "ram_write", "write · all", r.write_gbs, max, &format!("{:.1} GB/s", r.write_gbs), PINK, p.map(|p| p.write_gbs), ages.of(Test::RamBandwidth));
                result_bar(ui, "ram_copy", "copy · all", r.copy_gbs, max, &format!("{:.1} GB/s", r.copy_gbs), BLUE, p.map(|p| p.copy_gbs), ages.of(Test::RamBandwidth));
                result_bar(ui, "ram_sread", "read · one thread", r.single_read_gbs, max, &format!("{:.1} GB/s", r.single_read_gbs), PURPLE.gamma_multiply(0.6), p.map(|p| p.single_read_gbs), ages.of(Test::RamBandwidth));
                result_bar(ui, "ram_swrite", "write · one thread", r.single_write_gbs, max, &format!("{:.1} GB/s", r.single_write_gbs), PINK.gamma_multiply(0.6), p.map(|p| p.single_write_gbs), ages.of(Test::RamBandwidth));
                if theoretical > 0.0 {
                    result_bar(ui, "ram_theory", "bus ceiling (MT/s × 8 B × channels)", theoretical, max, &format!("{theoretical:.1} GB/s"), DIM(), None, None);
                    ui.label(RichText::new(format!("read reaches {:.0} % of the bus ceiling", 100.0 * r.read_gbs / theoretical)).size(10.5).color(MUTED()));
                }
            }
            None => {
                idle_card(ui, Kind::Ram, "", "Streaming read, write and copy over 24 MiB buffers per thread on every thread, then one thread over 128 MiB, compared with the bus ceiling.");
            }
        }
    });
    flow.card(|ui| {
        ages.title(ui, "LATENCY LADDER", &[Test::RamLatency], Some("one dependent load after another"));
        match r {
            Some(r) if !r.latency.is_empty() => {
                let max = r.latency.iter().map(|(_, v)| *v).fold(1.0, f64::max);
                for (i, (label, ns)) in r.latency.iter().enumerate() {
                    let color = [GREEN, TEAL, CYAN, BLUE, PURPLE][i.min(4)];
                    let prev = p.and_then(|p| p.latency.iter().find(|(k, _)| k == label).map(|(_, v)| *v));
                    result_bar(ui, &format!("lat{i}"), label, *ns, max, &format!("{ns:.1} ns"), color, prev, ages.of(Test::RamLatency));
                }
                ui.label(RichText::new("Working sets that fit a cache show that cache's latency; the 512 MiB chase is DRAM + TLB walks, what pointer-heavy code feels.").size(9.5).color(DIM()));
            }
            _ => {
                ui.label(RichText::new("Runs with the bandwidth test.").size(10.5).color(DIM()));
            }
        }
    });
    memory_spec_card(&mut flow, cx);
    runs_card(&mut flow, cx, marks, Kind::Ram);
    // until there are results, their place shows what the memory is doing
    if r.is_none_or(|r| r.read_gbs <= 0.0 && r.latency.is_empty()) {
        flow.card(|ui| {
            section(ui, "LIVE MEMORY", Some("last 90 s"));
            ui.label(RichText::new("A PC that is short of memory measures slower.").size(10.0).color(MUTED()));
            ui.add_space(4.0);
            crate::tabs::memory_graphs(ui, cx);
        });
    }
}

/// All runs of a section, on a full screen where the results leave room for them.
fn runs_card(flow: &mut Flow, cx: &TabCtx, marks: &Marks, kind: Kind) {
    if cx.fit {
        flow.card(|ui| crate::bench_past::runs_card(ui, cx, marks, kind));
    }
}

fn memory_theoretical_gbs(cx: &TabCtx) -> f64 {
    let modules = &cx.info.smbios.memory;
    let mts = modules.iter().map(|m| if m.configured_mts > 0 { m.configured_mts } else { m.speed_mts }).max().unwrap_or(0) as f64;
    let channels = modules.len().clamp(1, 8) as f64;
    let width = modules.iter().map(|m| m.data_width).filter(|w| *w > 0).max().unwrap_or(64) as f64;
    mts * 1e6 * (width / 8.0) * channels / 1e9
}

// ---- storage ---------------------------------------------------------------------

fn storage_section(ui: &mut Ui, cx: &TabCtx, results: &benchmarks::Results, previous: &benchmarks::Results, marks: &Marks, volumes: &[benchmarks::storage::Volume]) {
    let all = Ages::new(ui, cx, marks, Kind::Storage);
    let mut flow = flow_salted(ui, cx, 3);
    if results.storage.is_empty() {
        flow.card(|ui| {
            idle_card(ui, Kind::Storage, "SEQUENTIAL · RANDOM", here!("A 50 MB file (size in Settings) written and read in 1 MiB blocks with the Windows cache bypassed, then one second each of random 4 KiB reads and writes at queue depth 1. Pick the volume in the header."));
        });
    }
    for r in &results.storage {
        let p = previous.storage.iter().find(|x| x.volume == r.volume);
        let ages = all.on(&r.volume);
        flow.card(|ui| {
            ages.title(ui, &format!("VOLUME {}", r.volume), &Kind::Storage.tests(), None);
            if !r.error.is_empty() {
                ui.label(RichText::new(&r.error).size(10.5).color(RED));
            }
            headline_row(ui, &[
                (format!("{:.0} MB/s", r.seq_read_mbs), "sequential read".to_owned(), ORANGE),
                (format!("{:.0} MB/s", r.seq_write_mbs), "sequential write".to_owned(), AMBER),
                (format!("{:.0} IOPS", r.rand_read_iops), format!("4K random read · {:.0} µs", r.rand_read_us), GREEN),
                (format!("{:.0} IOPS", r.rand_write_iops), format!("4K random write · {:.0} µs", r.rand_write_us), TEAL),
            ], &[ages.sign(Test::StorageSeq), ages.sign(Test::StorageSeq), ages.sign(Test::StorageRandom)]);
            ui.add_space(6.0);
            let max = r.seq_read_mbs.max(r.seq_write_mbs).max(1.0);
            result_bar(ui, &format!("sw{}", r.volume), "sequential write · 1 MiB", r.seq_write_mbs, max, &format!("{:.0} MB/s", r.seq_write_mbs), AMBER, p.map(|p| p.seq_write_mbs), ages.of(Test::StorageSeq));
            result_bar(ui, &format!("sr{}", r.volume), "sequential read · 1 MiB", r.seq_read_mbs, max, &format!("{:.0} MB/s", r.seq_read_mbs), ORANGE, p.map(|p| p.seq_read_mbs), ages.of(Test::StorageSeq));
            let imax = r.rand_read_iops.max(r.rand_write_iops).max(1.0);
            result_bar(ui, &format!("rr{}", r.volume), "random 4K read · QD1", r.rand_read_iops, imax, &format!("{:.0} IOPS · {:.0} µs", r.rand_read_iops, r.rand_read_us), GREEN, p.map(|p| p.rand_read_iops), ages.of(Test::StorageRandom));
            result_bar(ui, &format!("rw{}", r.volume), "random 4K write · QD1", r.rand_write_iops, imax, &format!("{:.0} IOPS · {:.0} µs", r.rand_write_iops, r.rand_write_us), TEAL, p.map(|p| p.rand_write_iops), ages.of(Test::StorageRandom));
            if let Some(v) = volumes.iter().find(|v| v.letter == r.volume) {
                if let Some(idx) = v.disk_index {
                    if let Some(d) = cx.info.specs.disk(idx) {
                        if let Some(pci) = &d.pci {
                            let ceiling = crate::specs::pcie_gbs(pci.cur_gen, pci.cur_lanes) * 1000.0;
                            if ceiling > 0.0 {
                                ui.label(RichText::new(format!("interface {} · sequential read uses {:.0} % of the link", pci.link_text(), 100.0 * r.seq_read_mbs / ceiling)).size(10.0).color(MUTED()));
                            }
                        }
                    }
                }
            }
            ui.label(RichText::new(format!("{} MB file, cache bypassed; the file deleted itself", r.file_mb)).size(9.5).color(DIM()));
        });
    }
    storage_spec_card(&mut flow, cx, volumes);
    runs_card(&mut flow, cx, marks, Kind::Storage);
    flow.card(|ui| {
        section(ui, "LIVE DRIVES", Some("all drives together · last 90 s"));
        ui.label(RichText::new("A drive that is busy with something else measures slower.").size(10.0).color(MUTED()));
        ui.add_space(4.0);
        crate::tabs::all_drives_graphs(ui, cx);
    });
}

// ---- GPU -------------------------------------------------------------------------

/// Loads a PNG thumbnail into the texture cache (once per path).
pub(crate) fn preview_texture(ui: &Ui, state: &mut TabState, key: &str, path: &str) -> Option<egui::TextureHandle> {
    if let Some(t) = state.bench_textures.get(key) {
        return Some(t.clone());
    }
    let img = image::open(path).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    let tex = ui.ctx().load_texture(key.to_owned(), color, egui::TextureOptions::LINEAR);
    state.bench_textures.insert(key.to_owned(), tex.clone());
    Some(tex)
}

/// The scene the GPU is drawing right now, as a texture refreshed whenever a new frame arrives.
pub(crate) fn live_texture(ctx: &egui::Context, state: &mut TabState, live: &Live) -> Option<egui::TextureHandle> {
    let frame = live.frame.as_ref()?;
    if state.bench_live_seq != live.frame_seq || !state.bench_textures.contains_key("live") {
        let color = egui::ColorImage { size: [frame.0, frame.1], pixels: frame.2.chunks_exact(4).map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect() };
        match state.bench_textures.get_mut("live") {
            // the same place on the graphics card is written again
            Some(texture) => texture.set(color, egui::TextureOptions::LINEAR),
            None => {
                state.bench_textures.insert("live".to_owned(), ctx.load_texture("bench-live", color, egui::TextureOptions::LINEAR));
            }
        }
        state.bench_live_seq = live.frame_seq;
    }
    state.bench_textures.get("live").cloned()
}

fn scene_card(ui: &mut Ui, state: &mut TabState, live: &Live, running: bool, results: &benchmarks::Results, all: &Ages) {
    // all cards draw the same: the pictures of one are enough
    let first = results.gpu.iter().find(|r| !r.previews.is_empty());
    let (on, previews) = first.map(|r| (r.name.as_str(), r.previews.as_slice())).unwrap_or_default();
    scene_card_for(ui, state, live, running, Kind::Gpu, "WHAT THE GPU IS DRAWING", previews, &all.on(on));
}

const PICTURE_GAP: f32 = 8.0;
/// The name under a picture.
const PICTURE_NAME: f32 = 18.0;

/// How many pictures stand in each row, and how wide they are: every row is filled, and with a
/// limited height they are as large as it allows. Where even small ones find no room, all of them
/// have the same size.
fn picture_rows(count: usize, width: f32, between: f32, room: Option<f32>) -> Vec<(usize, f32)> {
    let wide = |in_row: usize| (width - PICTURE_GAP * (in_row as f32 - 1.0)) / in_row as f32;
    let most = (((width + PICTURE_GAP) / (150.0 + PICTURE_GAP)) as usize).clamp(1, count.max(1));
    // rows with fewer and larger pictures come first
    let filled = |per_row: usize| -> Vec<(usize, f32)> {
        let rows = count.div_ceil(per_row);
        (0..rows).map(|row| count / rows + (row >= rows - count % rows) as usize).map(|n| (n, wide(n).min(620.0))).collect()
    };
    match room {
        None => filled(most),
        Some(room) => (1..=most).map(filled).find(|rows| pictures_height(rows, between) <= room).unwrap_or_else(|| {
            let full = count / most;
            let last = count % most;
            std::iter::repeat_n(most, full).chain((last > 0).then_some(last)).map(|n| (n, wide(most))).collect()
        }),
    }
}

/// The shape of the pictures, height to width.
const PICTURE_SHAPE: f32 = 9.0 / 16.0;

fn pictures_height(rows: &[(usize, f32)], between: f32) -> f32 {
    rows.iter().map(|(_, wide)| wide * PICTURE_SHAPE + PICTURE_NAME).sum::<f32>() + between * (rows.len() as f32 - 1.0)
}

/// How high the pictures of each row are drawn: a little higher than they are where the card has
/// height to spare, their sides are left out then.
fn picture_heights(rows: &[(usize, f32)], between: f32, room: Option<f32>) -> Vec<f32> {
    const MORE: f32 = 0.75 - PICTURE_SHAPE;
    let most: f32 = rows.iter().map(|(_, wide)| wide * MORE).sum();
    let spare = room.map_or(0.0, |room| room - pictures_height(rows, between) - 1.0).clamp(0.0, most);
    rows.iter().map(|(_, wide)| wide * (PICTURE_SHAPE + MORE * spare / most.max(1.0))).collect()
}

/// What a benchmark is drawing: the picture of the moment while it runs, the kept ones afterwards.
/// A click opens the large view.
#[allow(clippy::too_many_arguments)]
fn scene_card_for(ui: &mut Ui, state: &mut TabState, live: &Live, running: bool, kind: Kind, title: &str, previews: &[(String, String)], ages: &Ages) {
    let note = if running { "as it is being drawn" } else { "click one to see it large" };
    crate::widgets::section_icon(ui, crate::icons::Icon::Fps, title, Some(note));
    let width = ui.available_width();
    if running {
        let (rect, response) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::click());
        match (live_texture(ui.ctx(), state, live), live.test) {
            (Some(texture), _) => {
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().add(egui::epaint::RectShape::filled(rect, 8.0, Color32::WHITE).with_texture(texture.id(), whole));
            }
            (None, Some(test)) if test.scene().is_none() => crate::bench_pictures::draw(ui.painter(), rect, test, ui.input(|i| i.time), live, section_color(kind)),
            _ => {
                ui.painter().rect_filled(rect, 8.0, TRACK());
            }
        }
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Click to watch it large").clicked() {
            state.bench_stage.open(ui.ctx());
        }
        return;
    }
    if previews.is_empty() {
        ui.label(RichText::new("The scenes appear here while the test runs, and stay as pictures afterwards.").size(10.5).color(DIM()));
        return;
    }
    let between = ui.spacing().item_spacing.y;
    if room_left(ui).is_some() {
        // small pictures need this much; the card gets what its column has to spare
        let small = picture_rows(previews.len(), width, between, Some(0.0));
        flow_flex(ui, ui.min_rect().height() + pictures_height(&small, between));
    }
    let rows = picture_rows(previews.len(), width, between, room_left(ui));
    let heights = picture_heights(&rows, between, room_left(ui));
    let mut rest = previews;
    for ((count, thumb_w), thumb_h) in rows.into_iter().zip(heights) {
        let (row, others) = rest.split_at(count);
        rest = others;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = PICTURE_GAP;
            for (file, path) in row {
                let title = benchmarks::scene_title(file);
                let (rect, response) = ui.allocate_exact_size(vec2(thumb_w, thumb_h + PICTURE_NAME), Sense::click());
                let response = named(response, title);
                let picture = Rect::from_min_size(rect.min, vec2(thumb_w, thumb_h));
                match preview_texture(ui, state, path, path) {
                    Some(texture) => {
                        let part = (thumb_w * PICTURE_SHAPE / thumb_h).min(1.0);
                        let seen = Rect::from_center_size(pos2(0.5, 0.5), vec2(part, 1.0));
                        ui.painter().add(egui::epaint::RectShape::filled(picture, 6.0, Color32::WHITE).with_texture(texture.id(), seen));
                    }
                    None => {
                        ui.painter().rect_filled(picture, 6.0, TRACK());
                    }
                }
                let edge = if response.hovered() { section_color(kind) } else { CARD_BORDER() };
                ui.painter().rect_stroke(picture, 6.0, Stroke::new(1.0_f32, edge), egui::StrokeKind::Inside);
                let sign = Test::of_scene(file).and_then(|test| ages.sign(test));
                if let Some(sign @ Sign::New(_)) = &sign {
                    sign.draw(ui.painter(), picture.min + vec2(6.0, 13.0));
                }
                let (words, font) = fit_text(ui.painter(), title, 10.5, 9.0, thumb_w - 44.0, MUTED());
                let end = ui.painter().text(pos2(rect.left() + 1.0, rect.bottom() - 7.0), Align2::LEFT_CENTER, words, font, MUTED()).right();
                if let Some(sign @ Sign::Old(_)) = &sign {
                    sign.draw(ui.painter(), pos2(end + 6.0, rect.bottom() - 7.0));
                }
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    state.bench_stage.look_at(ui.ctx(), kind, path);
                }
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn gpu_section(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, results: &benchmarks::Results, previous: &benchmarks::Results, marks: &Marks, adapters: &[String], live: &Live, running: bool) {
    let all = Ages::new(ui, cx, marks, Kind::Gpu);
    let mut flow = flow_salted(ui, cx, 4);
    flow.card(|ui| scene_card(ui, state, live, running, results, &all));
    if results.gpu.is_empty() {
        flow.card(|ui| {
            idle_card(ui, Kind::Gpu, "WHAT IS MEASURED", "Every graphics card of the PC takes its turn, and only its own working time is counted.");
            let cards: Vec<(&str, Color32)> = adapters.iter().map(|name| (name.as_str(), NV_GREEN)).collect();
            tag_row(ui, &cards);
            ui.add_space(4.0);
            tests_list(ui, Kind::Gpu, benchmarks::Test::mask_from_skip(&state.settings.bench_skip));
        });
    }
    for r in &results.gpu {
        let p = previous.gpu.iter().find(|x| x.name == r.name);
        let ages = all.on(&r.name);
        let live = cx.snap.gpus.iter().find(|g| g.name == r.name);
        flow.card(|ui| {
            ages.title(ui, &r.name.to_uppercase(), &[Test::GpuPeak, Test::GpuAi, Test::GpuGame, Test::GpuTrace, Test::GpuRender, Test::GpuVram, Test::GpuFill], None);
            if !r.error.is_empty() {
                ui.label(RichText::new(&r.error).size(10.5).color(RED));
            }
            if !r.busy_note.is_empty() {
                tag(ui, &r.busy_note, AMBER);
            }
            let peak = live.and_then(|g| crate::tabs::gpu_tflops(g)).map(|(_, peak, _)| peak).unwrap_or(0.0) as f64;
            headline_row(ui, &[
                (format!("{:.2} TFLOPS", r.fp32_tflops), "AI · FP32 matrix multiply".to_owned(), NV_GREEN),
                (format!("{:.0} fps", r.game_fps), "city, like a game".to_owned(), BLUE),
                (format!("{:.0} M paths/s", benchmarks::extra(&r.extras, "trace_mpaths").unwrap_or(0.0)), "studio, ray tracing".to_owned(), PURPLE),
                (format!("{:.0} GB/s", r.vram_gbs), "VRAM copy".to_owned(), AMBER),
            ], &[ages.sign(Test::GpuAi), ages.sign(Test::GpuGame), ages.sign(Test::GpuTrace), ages.sign(Test::GpuVram)]);
            ui.add_space(6.0);
            let max = r.fp32_tflops.max(r.fp16_tflops).max(peak).max(r.fma_tflops).max(0.1);
            result_bar(ui, &format!("gfma{}", r.name), "FP32 FMA peak · shader cores", r.fma_tflops, max, &format!("{:.2} TFLOPS", r.fma_tflops), TEAL, p.map(|p| p.fma_tflops), ages.of(Test::GpuPeak));
            result_bar(ui, &format!("g32{}", r.name), "AI · FP32 matrix multiply", r.fp32_tflops, max, &format!("{:.2} TFLOPS", r.fp32_tflops), NV_GREEN, p.map(|p| p.fp32_tflops), ages.of(Test::GpuAi));
            if r.fp16_tflops > 0.0 {
                result_bar(ui, &format!("g16{}", r.name), "AI · FP16 matrix multiply", r.fp16_tflops, max, &format!("{:.2} TFLOPS", r.fp16_tflops), GREEN, p.map(|p| p.fp16_tflops), ages.of(Test::GpuAi));
            }
            if peak > 0.0 {
                result_bar(ui, &format!("gpk{}", r.name), "FP32 peak at boost clock", peak, max, &format!("{peak:.2} TFLOPS"), DIM(), None, None);
            }
            ui.add_space(4.0);
            let traced = |r: &benchmarks::GpuResult| benchmarks::extra(&r.extras, "trace_fps").unwrap_or(0.0);
            let fmax = r.game_fps.max(r.render_fps).max(traced(r)).max(1.0);
            result_bar(ui, &format!("gg{}", r.name), "city · 1920×1080", r.game_fps, fmax, &format!("{:.0} fps, {:.0} M tri/s", r.game_fps, r.game_mtris_s), BLUE, p.map(|p| p.game_fps), ages.of(Test::GpuGame));
            result_bar(ui, &format!("gt{}", r.name), "studio, ray tracing · 1280×720", traced(r), fmax, &format!("{:.0} fps", traced(r)), PURPLE, p.map(traced), ages.of(Test::GpuTrace));
            result_bar(ui, &format!("gr{}", r.name), "mountain lake · 1280×720", r.render_fps, fmax, &format!("{:.0} fps", r.render_fps), CYAN, p.map(|p| p.render_fps), ages.of(Test::GpuRender));
            ui.add_space(4.0);
            let bmax = r.vram_gbs.max(r.fill_gpix_s * 4.0).max(1.0);
            result_bar(ui, &format!("gv{}", r.name), "VRAM copy bandwidth", r.vram_gbs, bmax, &format!("{:.0} GB/s", r.vram_gbs), AMBER, p.map(|p| p.vram_gbs), ages.of(Test::GpuVram));
            result_bar(ui, &format!("gf{}", r.name), "fill rate · blended", r.fill_gpix_s * 4.0, bmax, &format!("{:.1} Gpix/s", r.fill_gpix_s), ORANGE, p.map(|p| p.fill_gpix_s * 4.0), ages.of(Test::GpuFill));
        });
        let x = |key: &str| benchmarks::extra(&r.extras, key);
        let px = |key: &str| p.and_then(|p| benchmarks::extra(&p.extras, key));
        if !r.extras.is_empty() {
            flow.card(|ui| {
                let tests = [Test::GpuNbody, Test::GpuConv, Test::GpuFp64, Test::GpuDct, Test::GpuReduce];
                ages.title(ui, &format!("{} · COMPUTE WORKLOADS", crate::tabs::short_gpu_name(&r.name).to_uppercase()), &tests, Some("mathematics · parallel compute · AI · video"));
                let fp64 = x("fp64_gflops");
                headline_row(ui, &[
                    (x("nbody_gflops").map(|v| format!("{v:.0} GFLOPS")).unwrap_or_else(dash), format!("N-body · {:.1} G interactions/s", x("nbody_ginter").unwrap_or(0.0)), NV_GREEN),
                    (x("conv_gflops").map(|v| format!("{v:.0} GFLOPS")).unwrap_or_else(dash), "AI · 3×3 convolution 64-64 ch".to_owned(), GREEN),
                    (fp64.map(|v| format!("{v:.0} GFLOPS")).unwrap_or_else(|| "n/a".to_owned()), if fp64.is_some() { "FP64 peak (mathematics)".to_owned() } else { "FP64 not supported by this driver".to_owned() }, TEAL),
                    (x("dct_fps").map(|v| format!("{} fps", group_thousands(v as u64))).unwrap_or_else(dash), "video · 1080p 8×8 DCT + quantisation".to_owned(), ORANGE),
                ], &[ages.sign(Test::GpuNbody), ages.sign(Test::GpuConv), ages.sign(Test::GpuFp64), ages.sign(Test::GpuDct)]);
                ui.add_space(6.0);
                let fmax = [x("nbody_gflops"), x("conv_gflops"), fp64, Some(r.fma_tflops * 1000.0)].iter().flatten().cloned().fold(1.0, f64::max);
                result_bar(ui, &format!("gnb{}", r.name), "parallel compute · N-body 16 384 bodies", x("nbody_gflops").unwrap_or(0.0), fmax, &format!("{:.0} GFLOPS", x("nbody_gflops").unwrap_or(0.0)), NV_GREEN, px("nbody_gflops"), ages.of(Test::GpuNbody));
                result_bar(ui, &format!("gcv{}", r.name), "AI · convolution layer", x("conv_gflops").unwrap_or(0.0), fmax, &format!("{:.0} GFLOPS", x("conv_gflops").unwrap_or(0.0)), GREEN, px("conv_gflops"), ages.of(Test::GpuConv));
                if let Some(v) = fp64 {
                    result_bar(ui, &format!("g64{}", r.name), "FP64 dependent chains", v, fmax, &format!("{v:.0} GFLOPS"), TEAL, px("fp64_gflops"), ages.of(Test::GpuFp64));
                }
                result_bar(ui, &format!("gpk2{}", r.name), "FP32 FMA peak (for scale)", r.fma_tflops * 1000.0, fmax, &format!("{:.0} GFLOPS", r.fma_tflops * 1000.0), DIM(), None, None);
                ui.add_space(4.0);
                if let Some(gbs) = x("reduce_gbs") {
                    let m = gbs.max(r.vram_gbs).max(1.0);
                    result_bar(ui, &format!("grd{}", r.name), &format!("parallel reduction · 16 M values · {:.1} G values/s", x("reduce_gelem").unwrap_or(0.0)), gbs, m, &format!("{gbs:.0} GB/s"), CYAN, px("reduce_gbs"), ages.of(Test::GpuReduce));
                }
                // a full screen with several cards has no room for it
                if !cx.fit || results.gpu.len() < 2 {
                    ui.label(RichText::new("Compute shaders through Direct3D 11, timed with GPU timestamp queries. The video number is the DCT/quantisation stage on the shader cores, not the NVENC/AMF/QuickSync hardware encoder.").size(10.0).color(DIM()));
                }
            });
        }
    }
    flow.yielding(150.0);
    gpu_spec_card(&mut flow, cx);
}

// ---- networks --------------------------------------------------------------------

fn lan_section(ui: &mut Ui, cx: &TabCtx, results: &benchmarks::Results, previous: &benchmarks::Results, marks: &Marks) {
    let ages = Ages::new(ui, cx, marks, Kind::Lan);
    let mut flow = flow_salted(ui, cx, 5);
    let r = results.lan.as_ref();
    let p = previous.lan.as_ref();
    flow.card(|ui| {
        ages.title(ui, "GATEWAY", &[Test::LanPing], None);
        match r {
            Some(r) => {
                if !r.error.is_empty() {
                    ui.label(RichText::new(&r.error).size(10.5).color(RED));
                }
                let size = ((ui.available_width() - 40.0) / 3.0).clamp(96.0, 190.0);
                ui.horizontal_wrapped(|ui| {
                    gauge(ui, "lan_ping", size, r.ping_avg, 20.0, &format!("ping {}", r.gateway), &format!("{:.1} ms", r.ping_avg), TEAL);
                    gauge(ui, "lan_jit", size, r.jitter, 5.0, "jitter", &format!("{:.2} ms", r.jitter), CYAN);
                    gauge(ui, "lan_loss", size, if r.sent > 0 { 100.0 * (r.sent - r.received) as f64 / r.sent as f64 } else { 0.0 }, 10.0, "loss", &format!("{} / {}", r.received, r.sent), if r.received < r.sent { RED } else { GREEN });
                });
                ui.add_space(6.0);
                let rows = vec![
                    ("min / avg / max".to_owned(), format!("{:.2} / {:.2} / {:.2} ms", r.ping_min, r.ping_avg, r.ping_max)),
                    ("TCP connect".to_owned(), if r.tcp_port > 0 { format!("{:.2} ms (port {})", r.tcp_connect_ms, r.tcp_port) } else { "no open TCP port on the gateway".to_owned() }),
                    ("DNS resolver".to_owned(), if r.dns_ms > 0.0 { format!("{:.1} ms via {}", r.dns_ms, r.dns_server) } else { "no answer".to_owned() }),
                    ("TCP stack · loopback".to_owned(), format!("{:.1} Gb/s", r.loopback_gbs)),
                    ("adapter".to_owned(), if r.link_mbps > 0.0 { format!("{} · link {:.0} Mb/s", r.adapter, r.link_mbps) } else { r.adapter.clone() }),
                ];
                kv_list(ui, "lan_rows", &rows);
                if let Some(p) = p {
                    ui.label(RichText::new(format!("last run: ping {:.2} ms · jitter {:.2} ms · loopback {:.1} Gb/s", p.ping_avg, p.jitter, p.loopback_gbs)).size(9.5).color(DIM()));
                }
            }
            None => {
                idle_card(ui, Kind::Lan, "", "40 ICMP echoes to the default gateway every 100 ms, TCP connect to the gateway, a raw DNS query to the configured resolver, and the TCP stack over loopback.");
            }
        }
    });
    flow.card(|ui| {
        ages.title(ui, "TCP · DNS · LOOPBACK", &Kind::Lan.tests(), Some("the local hops"));
        match r {
            Some(r) => {
                headline_row(ui, &[
                    (if r.tcp_port > 0 { format!("{:.2} ms", r.tcp_connect_ms) } else { dash() }, if r.tcp_port > 0 { format!("TCP connect · gateway port {}", r.tcp_port) } else { "TCP connect · no open port".to_owned() }, BLUE),
                    (if r.dns_ms > 0.0 { format!("{:.1} ms", r.dns_ms) } else { dash() }, format!("DNS query · {}", r.dns_server), PURPLE),
                    (format!("{:.1} Gb/s", r.loopback_gbs), "TCP stack over loopback".to_owned(), CYAN),
                    (format!("{:.0} Mb/s", r.link_mbps), format!("{} link", r.adapter), GREEN),
                ], &[ages.sign(Test::LanTcp), ages.sign(Test::LanDns), ages.sign(Test::LanLoopback), None]);
                ui.add_space(6.0);
                let lmax = r.ping_avg.max(r.tcp_connect_ms).max(r.dns_ms).max(p.map(|p| p.ping_avg).unwrap_or(0.0)).max(1.0);
                result_bar(ui, "lan_ping_b", "gateway ping (ICMP)", r.ping_avg, lmax, &format!("{:.2} ms", r.ping_avg), TEAL, p.map(|p| p.ping_avg), ages.of(Test::LanPing));
                if r.tcp_port > 0 {
                    result_bar(ui, "lan_tcp_b", "TCP connect to the gateway", r.tcp_connect_ms, lmax, &format!("{:.2} ms", r.tcp_connect_ms), BLUE, p.map(|p| p.tcp_connect_ms), ages.of(Test::LanTcp));
                }
                if r.dns_ms > 0.0 {
                    result_bar(ui, "lan_dns_b", "DNS query to the resolver", r.dns_ms, lmax, &format!("{:.1} ms", r.dns_ms), PURPLE, p.map(|p| p.dns_ms), ages.of(Test::LanDns));
                }
                let verdict = if r.ping_avg < 2.0 { ("wired-class latency to the router", GREEN) } else if r.ping_avg < 10.0 { ("normal Wi-Fi latency", TEAL) } else if r.ping_avg < 30.0 { ("slow Wi-Fi: interference or distance", AMBER) } else { ("very slow local hop", RED) };
                tag_row(ui, &[verdict, (if r.received < r.sent { "packets lost on the local link" } else { "no local packet loss" }, if r.received < r.sent { RED } else { DIM() })]);
            }
            None => {
                ui.label(RichText::new("TCP connect time to the router, a raw DNS query to the configured resolver and the throughput of the TCP stack over loopback (which is bounded by the CPU and the network stack, not by any link).").size(10.5).color(DIM()));
            }
        }
    });
    flow.card(|ui| {
        section(ui, "LIVE LINK", Some("all interfaces · last 90 s"));
        let snap = cx.snap;
        if let Some(q) = snap.net_quality.iter().find(|q| q.label.to_ascii_lowercase().contains("gateway")).or_else(|| snap.net_quality.get(1)) {
            ui.label(RichText::new(format!("live gateway ping {} · loss {:.0} %", q.last_ms.map(|v| format!("{v:.0} ms")).unwrap_or_else(|| "lost".to_owned()), q.loss_pct)).size(10.0).color(MUTED()));
        }
        ui.add_space(4.0);
        crate::tabs::traffic_graphs(ui, cx);
    });
    adapter_spec_card(&mut flow, cx);
    runs_card(&mut flow, cx, marks, Kind::Lan);
}

fn web_section(ui: &mut Ui, cx: &TabCtx, results: &benchmarks::Results, previous: &benchmarks::Results, marks: &Marks) {
    let ages = Ages::new(ui, cx, marks, Kind::Web);
    let mut flow = flow_salted(ui, cx, 6);
    let r = results.web.as_ref();
    let p = previous.web.as_ref();
    let snap = cx.snap;
    let active = snap.nets.iter().filter(|n| n.bandwidth_bps.is_none_or(|l| l > 0.0 && l < 1e15)).max_by(|a, b| {
        (a.rx_bps.unwrap_or(0.0) + a.tx_bps.unwrap_or(0.0)).partial_cmp(&(b.rx_bps.unwrap_or(0.0) + b.tx_bps.unwrap_or(0.0))).unwrap()
    });
    // ---- speed ----
    flow.card(|ui| {
        ages.title(ui, "INTERNET SPEED", &[Test::WebDownload, Test::WebUpload], None);
        match r {
            Some(r) => {
                if !r.error.is_empty() {
                    ui.label(RichText::new(&r.error).size(10.5).color(RED));
                }
                let route = if r.adapter.is_empty() {
                    crate::words::here(format!("Windows' own route · {}", if r.protocol.is_empty() { "HTTPS · WinHTTP" } else { r.protocol.as_str() }))
                } else {
                    format!("through {} · {}", r.adapter, r.protocol)
                };
                tag_row(ui, &[(&route, if r.adapter.is_empty() { DIM() } else { CYAN }), (&format!("server {}", r.server), DIM())]);
                let top = r.download_mbps.max(r.upload_mbps).max(p.map(|p| p.download_mbps.max(p.upload_mbps)).unwrap_or(0.0));
                let scale = [50.0, 100.0, 200.0, 500.0, 1000.0, 2500.0, 10000.0].into_iter().find(|s| *s >= top * 1.1).unwrap_or(10000.0);
                let size = ((ui.available_width() - 40.0) / 3.0).clamp(96.0, 210.0);
                ui.horizontal_wrapped(|ui| {
                    gauge(ui, "web_down", size, r.download_mbps, scale, "download", &format!("{:.1} Mb/s", r.download_mbps), CYAN);
                    gauge(ui, "web_up", size, r.upload_mbps, scale, "upload", &format!("{:.1} Mb/s", r.upload_mbps), BLUE);
                    gauge(ui, "web_ping", size, r.ping_avg, 100.0, &format!("ping {}", r.ping_target), &format!("{:.0} ms", r.ping_avg), TEAL);
                });
                ui.add_space(6.0);
                let max = r.download_mbps.max(r.upload_mbps).max(p.map(|p| p.download_mbps.max(p.upload_mbps)).unwrap_or(0.0)).max(1.0);
                result_bar(ui, "web_dl", &format!("download · {:.1} MB/s · {:.0} MB moved", r.download_mbps / 8.0, r.download_mb), r.download_mbps, max, &format!("{:.1} Mb/s", r.download_mbps), CYAN, p.map(|p| p.download_mbps), ages.of(Test::WebDownload));
                result_bar(ui, "web_ul", &format!("upload · {:.1} MB/s · {:.0} MB moved", r.upload_mbps / 8.0, r.upload_mb), r.upload_mbps, max, &format!("{:.1} Mb/s", r.upload_mbps), BLUE, p.map(|p| p.upload_mbps), ages.of(Test::WebUpload));
                if let Some(a) = active {
                    if let Some(link) = a.bandwidth_bps.map(|l| l * 8.0 / 1e6).filter(|l| *l > 0.0) {
                        let note = if link >= r.download_mbps {
                            format!("{} link {:.0} Mb/s right now: the download used {:.0} % of it; the rest of the limit is beyond this PC", a.name, link, 100.0 * r.download_mbps / link)
                        } else {
                            format!("{} link rate right now {:.0} Mb/s (a Wi-Fi rate moves with the signal); the test measured {:.0} Mb/s at the time", a.name, link, r.download_mbps)
                        };
                        ui.add(egui::Label::new(RichText::new(note).size(10.0).color(MUTED())).wrap());
                    }
                }
                if let Some(p) = p {
                    ui.label(RichText::new(format!("last run: {:.1} / {:.1} Mb/s · ping {:.0} ms", p.download_mbps, p.upload_mbps, p.ping_avg)).size(9.5).color(DIM()));
                }
            }
            None => {
                idle_card(ui, Kind::Web, "", "DNS lookups, 20 echoes to 1.1.1.1, then HTTPS to speed.cloudflare.com: first byte, download and upload for the configured seconds and streams. Moves up to a few hundred MB on fast links.");
            }
        }
    });
    // ---- latency ----
    flow.card(|ui| {
        ages.title(ui, "LATENCY · DNS · FIRST BYTE", &[Test::WebPing, Test::WebDns, Test::WebDownload], Some("what makes pages feel slow"));
        match r {
            Some(r) => {
                headline_row(ui, &[
                    (format!("{:.0} ms", r.ping_avg), format!("ping · min {:.1} · jitter {:.2} ms", r.ping_min, r.jitter), TEAL),
                    (format!("{:.0} ms", r.dns_ms), "DNS lookup average".to_owned(), PURPLE),
                    (format!("{:.0} ms", r.ttfb_ms), if r.adapter.is_empty() { "HTTPS first byte".to_owned() } else { "HTTP first byte".to_owned() }, AMBER),
                    (format!("{:.0} %", r.loss_pct), "packet loss".to_owned(), if r.loss_pct >= 1.0 { RED } else { GREEN }),
                ], &[ages.sign(Test::WebPing), ages.sign(Test::WebDns), ages.sign(Test::WebDownload), ages.sign(Test::WebPing)]);
                ui.add_space(6.0);
                let max = r.ttfb_ms.max(r.ping_avg).max(r.dns_ms).max(p.map(|p| p.ttfb_ms).unwrap_or(0.0)).max(1.0);
                result_bar(ui, "web_ping_b", "ping to 1.1.1.1 (ICMP)", r.ping_avg, max, &format!("{:.1} ms", r.ping_avg), TEAL, p.map(|p| p.ping_avg), ages.of(Test::WebPing));
                let dns_label = if r.adapter.is_empty() { "DNS lookups (system resolver)".to_owned() } else { format!("DNS queries ({} resolver)", r.adapter) };
                let ttfb_label = if r.adapter.is_empty() { "HTTPS first byte (TLS + request + response start)" } else { "HTTP first byte (request + response start)" };
                result_bar(ui, "web_dns_b", &dns_label, r.dns_ms, max, &format!("{:.1} ms", r.dns_ms), PURPLE, p.map(|p| p.dns_ms), ages.of(Test::WebDns));
                result_bar(ui, "web_ttfb_b", ttfb_label, r.ttfb_ms, max, &format!("{:.0} ms", r.ttfb_ms), AMBER, p.map(|p| p.ttfb_ms), ages.of(Test::WebDownload));
                let verdict = if r.ping_avg < 20.0 && r.jitter < 5.0 { ("excellent for gaming and calls", GREEN) } else if r.ping_avg < 60.0 { ("fine for calls and most games", TEAL) } else if r.ping_avg < 150.0 { ("noticeable in games and video calls", AMBER) } else { ("high latency: distant or congested route", RED) };
                tag_row(ui, &[verdict, (&format!("server {}", r.server), DIM())]);
            }
            None => {
                ui.label(RichText::new("Ping, jitter and loss to 1.1.1.1, the time the system resolver needs for a lookup, and the time to the first byte of an HTTPS response: the numbers behind \"the internet feels slow\" when the speed itself is fine.").size(10.5).color(DIM()));
            }
        }
    });
    // ---- live activity ----
    flow.card(|ui| {
        section(ui, "LIVE NETWORK ACTIVITY", Some("all interfaces · last 90 s"));
        if let Some(a) = active {
            ui.label(RichText::new(format!("{} · {}", a.name, link_words(a.bandwidth_bps))).size(10.0).color(MUTED()));
        }
        if let Some(q) = snap.net_quality.first() {
            ui.label(RichText::new(format!("live ping {} · loss {:.0} % (background probe every second)", q.last_ms.map(|v| format!("{v:.0} ms")).unwrap_or_else(|| "lost".to_owned()), q.loss_pct)).size(10.0).color(MUTED()));
        }
        ui.add_space(4.0);
        crate::tabs::traffic_graphs(ui, cx);
    });
    // ---- how ----
    flow.yielding(150.0).card(|ui| {
        section(ui, "HOW THE INTERNET TEST WORKS", None);
        for (title, body) in [
            ("Measured, not estimated", here!("Every number comes from this PC during the run: the Windows HTTP stack (WinHTTP) talks to speed.cloudflare.com, ICMP echoes go to 1.1.1.1, the lookups use the configured resolver.")),
            ("Download / upload", "Several parallel HTTPS streams each fetch or post 25 MB chunks for the configured seconds; the rate is bytes moved over the wall-clock time of the whole phase, like a browser speed test."),
            ("Why it can differ from the plan", "Wi-Fi link rate, the router, the ISP route to Cloudflare and anything else using the line at that moment all cap the result; run it twice at a quiet moment for the best figure."),
            ("Choosing an adapter", here!("With \"Automatic\" Windows picks the route and the HTTPS stack is used. Pick an adapter and every socket is bound to its address: the echoes leave from it, the DNS queries go to its resolver and the speed test runs as plain HTTP to the same endpoint through that interface - so Wi-Fi and Ethernet, a VPN or a phone tether can be measured one at a time. An adapter without a gateway reports \"unreachable network\".")),
            ("Safe to repeat", "Nothing is stored on disk; the only cost is the data moved (up to a few hundred MB on fast links), which matters on metered connections."),
        ] {
            ui.label(RichText::new(title).size(11.5).strong());
            ui.add(egui::Label::new(RichText::new(body).size(10.5).color(MUTED())).wrap());
            ui.add_space(4.0 + air(ui, 16.0));
        }
    });
    runs_card(&mut flow, cx, marks, Kind::Web);
}

// ---- CPU-Z style specification cards (shared with the System tab) -----------------

pub fn cpu_spec_card(flow: &mut Flow, cx: &TabCtx) {
    let c = &cx.info.specs.cpuid;
    let t = &cx.info.specs.topology;
    let sm = &cx.info.smbios;
    flow.card(|ui| {
        section(ui, "PROCESSOR", Some(here!("CPUID · SMBIOS · Windows topology")));
        let classes = if t.classes.len() > 1 {
            t.classes.iter().map(|(class, n)| format!("{n} {}", if *class == t.classes[0].0 { "performance" } else { "efficient" })).collect::<Vec<_>>().join(" + ")
        } else {
            String::new()
        };
        let mut rows = vec![
            ("Name".to_owned(), if c.brand.is_empty() { cx.info.cpu_name.clone() } else { c.brand.clone() }),
            ("Vendor".to_owned(), format!("{}{}", c.vendor, if c.hypervisor { " · hypervisor present (Hyper-V / VBS)" } else { "" })),
            ("Family / model / stepping".to_owned(), format!("{} / {} (0x{:X}) / {} · signature 0x{:X}", c.family, c.model, c.model, c.stepping, c.signature)),
            ("Cores / threads".to_owned(), format!("{} cores · {} threads{}{}", t.physical_cores, t.logical, if t.smt { " · SMT" } else { "" }, if classes.is_empty() { String::new() } else { format!(" · {classes}") })),
            ("Packages / NUMA".to_owned(), format!("{} / {}", t.packages.max(1), t.numa_nodes.max(1))),
        ];
        if !sm.cpu_family.is_empty() || !sm.cpu_socket.is_empty() {
            rows.push(("Socket (SMBIOS)".to_owned(), format!("{} · family {}", sm.cpu_socket, sm.cpu_family).trim_matches(&[' ', '·'][..]).to_owned()));
        }
        let mut clocks = Vec::new();
        if c.base_mhz > 0 {
            clocks.push(format!("base {} MHz", c.base_mhz));
        }
        if c.max_mhz > 0 {
            clocks.push(format!("max {} MHz", c.max_mhz));
        }
        if c.bus_mhz > 0 {
            clocks.push(format!("bus {} MHz", c.bus_mhz));
        }
        if sm.cpu_external_mhz > 0 {
            clocks.push(format!("external clock {} MHz", sm.cpu_external_mhz));
        }
        if sm.cpu_max_mhz > 0 {
            clocks.push(format!("SMBIOS max {} MHz", sm.cpu_max_mhz));
        }
        if let Some(f) = cx.snap.cpu.freq_mhz {
            clocks.push(format!("now {f:.0} MHz"));
        }
        rows.push(("Clocks".to_owned(), clocks.join(" · ")));
        if sm.cpu_voltage_v > 0.0 {
            rows.push(("Core voltage (SMBIOS)".to_owned(), format!("{:.1} V", sm.cpu_voltage_v)));
        }
        if c.address_bits.0 > 0 {
            rows.push(("Address bits".to_owned(), format!("{} physical · {} virtual", c.address_bits.0, c.address_bits.1)));
        }
        if !sm.cpu_characteristics.is_empty() {
            rows.push(("Characteristics".to_owned(), sm.cpu_characteristics.join(", ")));
        }
        kv_list(ui, "spec_cpu", &rows);
        ui.add_space(4.0);
        ui.label(RichText::new("INSTRUCTION SETS").size(9.5).color(DIM())).on_hover_text("What the CPU can execute (from CPUID). Hover a pill for what that extension does and which software uses it.");
        let tags: Vec<(&str, Color32, &str)> = c
            .features
            .iter()
            .map(|f| (*f, if f.starts_with("AVX-512") || f.starts_with("AMX") { PURPLE } else if f.starts_with("AVX") || *f == "FMA3" { BLUE } else { DIM() }, isa_help(f)))
            .collect();
        tag_row_tips(ui, &tags);
    });
}

/// Plain-language explanation of a CPUID feature flag.
pub fn isa_help(name: &str) -> &'static str {
    match name {
        "MMX" => "1997 64-bit integer SIMD. Legacy; still used by some old codecs.",
        "SSE" => "128-bit single-precision float SIMD (1999). Baseline for every modern program.",
        "SSE2" => here!("128-bit double-precision and integer SIMD. Required by 64-bit Windows itself."),
        "SSE3" => "Horizontal adds and a few extra SIMD ops; used in codecs and physics.",
        "SSSE3" => "Byte shuffles and absolute values in SIMD; video encoders (x264 / x265) lean on it.",
        "SSE4.1" => "Dot products, rounding, blends and packed min/max for SIMD; image and video filters.",
        "SSE4.2" => "String / text search and CRC32 instructions; used by parsers and checksums.",
        "AVX" => "256-bit float SIMD (2011): twice the width of SSE for scientific and media code.",
        "AVX2" => "256-bit integer SIMD + gather loads: the workhorse of today's codecs, compression and AI inference on the CPU.",
        "FMA3" => "Fused multiply-add: a×b+c in one rounded step. Doubles the peak FLOPS of AVX; the FMA benchmark here uses it.",
        "F16C" => "Conversion between 16-bit and 32-bit floats; half-precision AI weights and HDR images.",
        "AES-NI" => "Hardware AES encryption: BitLocker, TLS, VPNs and ZIP encryption run many times faster.",
        "PCLMULQDQ" => "Carry-less multiply: speeds up AES-GCM (TLS) and CRC calculations.",
        "POPCNT" => "Counts set bits in one instruction; bitmaps, chess engines, databases.",
        "MOVBE" => "Loads / stores with byte swapping; network protocols and big-endian file formats.",
        "RDRAND" => "Hardware random numbers from the CPU for cryptographic keys.",
        "RDSEED" => "Hardware entropy source that seeds random generators.",
        "HTT" => "Hyper-Threading: two hardware threads share one core (8 cores show as 16 threads here).",
        "BMI1" => "Bit-manipulation set 1: fast bit-field extraction for compression and parsers.",
        "BMI2" => "Bit-manipulation set 2 (PDEP / PEXT, variable shifts): compression (zstd, LZ4) and chess engines.",
        "ADX" => "Multi-precision add with two carry flags: big-number arithmetic in RSA / ECC crypto.",
        "SHA" => "Hardware SHA-1 / SHA-256 hashing: file integrity, git, TLS certificates, blockchains.",
        "AVX-512F" => "512-bit SIMD foundation: 2× AVX2 width for HPC, AI and media; this CPU has it, consumer Alder/Raptor Lake do not.",
        "AVX-512DQ" => "AVX-512 double-word and quad-word integer / float conversions.",
        "AVX-512IFMA" => "52-bit integer fused multiply-add: big-number crypto and hashing.",
        "AVX-512CD" => "Conflict detection for vectorising loops with scattered writes (histograms).",
        "AVX-512BW" => "AVX-512 byte and word operations: strings, image processing, video.",
        "AVX-512VL" => "Lets AVX-512 instructions work on 128 / 256-bit registers too.",
        "AVX-512VBMI" => "Byte permutes across 512 bits: text processing, base64, compression.",
        "AVX-512VBMI2" => "Compress / expand bytes and words; parsing and decompression.",
        "GFNI" => "Galois-field byte operations: AES-like ciphers, error-correcting codes, bit matrices.",
        "VAES" => "AES on 256 / 512-bit registers: four blocks per instruction for disk and network encryption.",
        "VPCLMULQDQ" => "Wide carry-less multiply for faster TLS and CRC.",
        "AVX-512VNNI" => "Vector neural-network instructions: INT8 / INT16 dot products for AI inference (OpenVINO, oneDNN use it).",
        "AVX-512BITALG" => "Bit counting and bit shuffles per byte for compression and bioinformatics.",
        "AVX-512VPOPCNTDQ" => "Population count on 512-bit vectors.",
        "AVX-512BF16" => "bfloat16 dot products for AI training and inference.",
        "AVX-512FP16" => "Half-precision float arithmetic in AVX-512 (Sapphire Rapids).",
        "AMX-TILE" | "AMX-INT8" | "AMX-BF16" => "Advanced Matrix Extensions: tile registers for matrix multiply, the AI accelerator in Sapphire Rapids and newer Xeons.",
        "x86-64" => "64-bit mode: more than 4 GB of address space and 16 general registers.",
        "NX" => "No-execute page protection: data pages cannot run as code (DEP).",
        "RDTSCP" => "Serialising time-stamp counter read; precise timing and profiling (Pulse's benchmarks use it).",
        "LZCNT" => "Count leading zeros in one instruction; compression and maths libraries.",
        "ABM" => "Advanced bit manipulation (LZCNT + POPCNT) on AMD.",
        "SSE4a" => "AMD's SSE4 subset: streaming stores and bit extraction.",
        "FMA4" => "AMD four-operand fused multiply-add (Bulldozer family).",
        "XOP" => "AMD extended operations (Bulldozer family).",
        "TSX" | "RTM" | "HLE" => "Transactional memory for lock-free data structures (often disabled by microcode).",
        "SGX" => "Software Guard Extensions: encrypted enclaves for secrets.",
        "CET" => "Control-flow Enforcement: shadow stacks against return-oriented exploits.",
        "VMX" | "SVM" | "VT-x" | "AMD-V" => "Hardware virtualisation: Hyper-V, WSL2, Docker and VirtualBox need it.",
        "AVX-VNNI" => "INT8 / INT16 dot products on 256-bit registers for AI inference without AVX-512.",
        "SSE4A" => "AMD's SSE4 subset: streaming stores and bit extraction.",
        "hypervisor" => here!("A hypervisor is present (Hyper-V / VBS): Windows itself runs as a guest, which slightly changes timing and counters."),
        _ => "",
    }
}

pub fn cache_spec_card(flow: &mut Flow, cx: &TabCtx) {
    let t = &cx.info.specs.topology;
    let sm = &cx.info.smbios;
    flow.card(|ui| {
        section(ui, "CACHES", Some(here!("Windows processor topology")));
        if t.caches.is_empty() {
            ui.label(RichText::new("no cache topology reported").size(10.5).color(DIM()));
        } else {
            // a narrow card leaves out the sums; the view of the firmware below has them
            let wide = ui.available_width() >= 430.0;
            let more = air_for(ui, t.caches.len(), 9.0);
            air_taken(ui, more * t.caches.len() as f32);
            egui::Grid::new("spec_caches").num_columns(4).striped(true).spacing([10.0, 3.0 + more]).show(ui, |ui| {
                for name in ["Level", "Size", "Ways · line", if wide { "Shared by" } else { "Threads" }] {
                    th(ui, name);
                }
                ui.end_row();
                for c in &t.caches {
                    mono(ui, &format!("L{} {}", c.level, c.kind));
                    let sum = if wide && c.count > 1 { format!(" = {}", fmt_bytes(c.size * c.count as u64)) } else { String::new() };
                    mono(ui, &format!("{} × {}{sum}", c.count, fmt_bytes(c.size)));
                    mono(ui, &format!("{}-way · {} B", c.associativity, c.line));
                    mono(ui, &if wide { format!("{} threads", c.shared_by) } else { c.shared_by.to_string() });
                    ui.end_row();
                }
            });
        }
        if !sm.caches.is_empty() {
            ui.add_space(4.0);
            let caches: Vec<String> = sm.caches.iter().map(|c| format!("{} {} {} {}", c.designation, fmt_bytes(c.size_bytes), c.kind, c.associativity).trim_end().to_owned()).collect();
            ui.label(RichText::new(dots_stay(&format!("firmware view: {}", caches.join(" · ")))).size(9.5).color(DIM()));
        }
    });
}

pub fn memory_spec_card(flow: &mut Flow, cx: &TabCtx) {
    let sm = &cx.info.smbios;
    let modules = &sm.memory;
    if modules.is_empty() {
        return;
    }
    flow.card(|ui| {
        section(ui, "MEMORY", Some("SMBIOS type 16 / 17"));
        let total: u64 = modules.iter().map(|m| m.size_bytes).sum();
        let kind = modules.first().map(|m| m.type_name.clone()).filter(|kind| !kind.is_empty()).unwrap_or_else(|| "RAM".to_owned());
        let rated = modules.iter().map(|m| m.speed_mts).max().unwrap_or(0);
        let configured = modules.iter().map(|m| m.configured_mts).max().unwrap_or(0);
        let width = modules.iter().map(|m| m.data_width).max().unwrap_or(0);
        let ecc = modules.iter().any(|m| m.total_width > m.data_width && m.data_width > 0) || sm.mem_error_correction.contains("ECC");
        let channels = modules.len();
        let channel_name = match channels {
            1 => "single channel",
            2 => "dual channel",
            3 => "triple channel",
            4 => "quad channel",
            _ => "",
        };
        let mut rows = vec![
            ("Installed".to_owned(), format!("{} in {} module(s) · {}{}", fmt_gib(total), channels, channel_name, if sm.mem_slots > 0 { format!(" · {} slot(s)", sm.mem_slots) } else { String::new() })),
            ("Type".to_owned(), format!("{kind}{}{}", if width > 0 { format!(" · {width}-bit data bus") } else { String::new() }, if ecc { " · ECC" } else { "" })),
            ("Rated speed".to_owned(), if rated > 0 { format!("{rated} MT/s ({kind}-{rated}) · DRAM clock {} MHz", rated / 2) } else { dash() }),
            ("Configured speed".to_owned(), if configured > 0 { format!("{configured} MT/s · DRAM clock {} MHz", configured / 2) } else { dash() }),
            ("Bus ceiling".to_owned(), {
                let gbs = memory_theoretical_gbs(cx);
                if gbs > 0.0 { format!("{gbs:.1} GB/s = {} MT/s × {} B × {} channel(s)", if configured > 0 { configured } else { rated }, width.max(64) / 8, channels) } else { dash() }
            }),
        ];
        if sm.mem_max_capacity > 0 {
            rows.push(("Maximum capacity".to_owned(), fmt_gib(sm.mem_max_capacity)));
        }
        if !sm.mem_error_correction.is_empty() {
            rows.push(("Error correction".to_owned(), sm.mem_error_correction.clone()));
        }
        rows.push(("Timings".to_owned(), "not readable without SPD access (needs a kernel driver)".to_owned()));
        rows.retain(|(_, value)| *value != dash());
        kv_list(ui, "spec_mem", &rows);
        ui.add_space(4.0);
        // one compact line per module (CPU-Z SPD style), wrapping inside the card instead of scrolling sideways
        for m in modules {
            let voltage = {
                let mut v = Vec::new();
                if m.configured_mv > 0 {
                    v.push(format!("{:.2} V", m.configured_mv as f32 / 1000.0));
                }
                if m.min_mv > 0 || m.max_mv > 0 {
                    v.push(format!("({:.2} to {:.2} V)", m.min_mv as f32 / 1000.0, m.max_mv as f32 / 1000.0));
                }
                v.join(" ")
            };
            ui.label(RichText::new(format!("{} {}", m.locator, m.bank).trim().to_owned()).size(11.0).strong());
            ui.add(
                egui::Label::new(
                    RichText::new(dots_stay(&together([
                        fmt_gib(m.size_bytes),
                        format!("{} {}", m.type_name, m.form_factor),
                        m.technology.clone(),
                        if m.speed_mts > 0 { format!("rated {} MT/s", m.speed_mts) } else { String::new() },
                        if m.configured_mts > 0 { format!("configured {} MT/s", m.configured_mts) } else { String::new() },
                        if m.ranks > 0 { format!("{}R", m.ranks) } else { String::new() },
                        if m.data_width > 0 { format!("{} / {} bit", m.data_width, m.total_width) } else { String::new() },
                        voltage,
                    ])))
                    .size(10.5)
                    .color(MUTED()),
                )
                .wrap(),
            );
            let maker = together([m.manufacturer.clone(), m.part_number.clone(), if m.serial.is_empty() { String::new() } else { format!("S/N {}", m.serial) }]);
            if !maker.is_empty() {
                ui.add(egui::Label::new(RichText::new(maker).size(10.5).color(DIM())).wrap());
            }
            ui.add_space(2.0 + air(ui, 12.0));
        }
    });
}

pub fn storage_spec_card(flow: &mut Flow, cx: &TabCtx, volumes: &[benchmarks::storage::Volume]) {
    let specs = &cx.info.specs;
    flow.card(|ui| {
        section(ui, "DRIVES", Some("NVMe identify · PCI link · SMART"));
        let mut any = false;
        for d in &cx.snap.disks {
            let Some(h) = &d.health else { continue };
            any = true;
            let index: Option<u32> = d.name.split_whitespace().next().and_then(|s| s.parse().ok());
            let spec = index.and_then(|i| specs.disk(i));
            let vols: Vec<String> = volumes.iter().filter(|v| v.disk_index == index).map(|v| v.letter.clone()).collect();
            let suffix = if vols.is_empty() || d.name.contains(':') { String::new() } else { format!("  ·  {}", vols.join(" ")) };
            ui.label(RichText::new(format!("{}  ·  physical disk {}{}", h.model, d.name, suffix)).size(12.0).strong());
            let mut rows = vec![("Bus".to_owned(), {
                    let named = |name: &str, value: &str| if value.trim().is_empty() { String::new() } else { format!("{name} {value}") };
                    together([h.bus_type.clone(), named("firmware", &h.firmware), named("serial", &h.serial)])
                })];
            if let Some(s) = spec {
                if let Some(pci) = &s.pci {
                    let gen_text = pci.link_text();
                    rows.push(("Interface".to_owned(), format!("{}{}", gen_text, if pci.cur_gen > 0 { " per direction = link ceiling (rated speed is not stored on the drive)" } else { "" })));
                }
                if let Some(n) = &s.nvme {
                    rows.push(("NVMe".to_owned(), format!("version {} · {} namespace(s) · capacity {}", n.version, n.namespaces, fmt_bytes(n.capacity_bytes as u64))));
                    rows.push((
                        "Transfer".to_owned(),
                        format!(
                            "max {} per command · sector {} B · write cache {}",
                            if n.max_transfer_kib > 0 { format!("{} KiB", n.max_transfer_kib) } else { dash() },
                            n.lba_bytes,
                            if n.volatile_write_cache { "volatile (present)" } else { "none" }
                        ),
                    ));
                    if !n.power_states.is_empty() {
                        let ps: Vec<String> = n.power_states.iter().enumerate().map(|(i, (w, en, ex))| format!("PS{i} {w:.2} W ({en}/{ex} µs)")).collect();
                        rows.push(("Power states".to_owned(), ps.join(" · ")));
                    }
                    if let (Some(w), Some(c)) = (n.warning_temp_c, n.critical_temp_c) {
                        rows.push(("Thermal limits".to_owned(), format!("warning {w:.0} °C · critical {c:.0} °C")));
                    }
                }
            }
            if let Some(n) = &h.nvme {
                rows.push(("Health".to_owned(), format!("{} % used · spare {} % · {} written · {} read · {} h on · {} power cycles · {} unsafe shutdowns · {} media errors", n.percentage_used, n.available_spare, fmt_bytes(n.data_written_bytes as u64), fmt_bytes(n.data_read_bytes as u64), n.power_on_hours, n.power_cycles, n.unsafe_shutdowns, n.media_errors)));
            }
            if let Some(t) = h.temperature_c {
                rows.push(("Temperature".to_owned(), fmt_temp(t, 0)));
            }
            kv_list(ui, &format!("spec_disk_{}", d.name), &rows);
            ui.add_space(6.0);
        }
        if !any {
            ui.label(RichText::new("no drive identity available yet (read every 30 s)").size(10.5).color(DIM()));
        }
    });
}

pub fn gpu_spec_card(flow: &mut Flow, cx: &TabCtx) {
    let specs = &cx.info.specs;
    flow.card(|ui| {
        section(ui, "GRAPHICS", Some(if cfg!(windows) { "DXGI · NVML · PCI link" } else { "DRM · NVML · PCI link" }));
        for gpu in &cx.snap.gpus {
            ui.label(RichText::new(&gpu.name).size(12.0).strong());
            let rows = gpu_spec_rows(gpu, specs);
            kv_list(ui, &format!("spec_gpu_{}", gpu.luid), &rows);
            ui.add_space(6.0);
        }
    });
}

pub fn gpu_spec_rows(gpu: &GpuSample, specs: &crate::specs::Specs) -> Vec<(String, String)> {
    let mut rows = vec![
        ("Vendor · IDs".to_owned(), format!("{} · vendor 0x{:04X} · device 0x{:04X}{}", gpu.vendor, gpu.vendor_id, gpu.device_id, if cfg!(windows) { format!(" · LUID {}", gpu.luid) } else { String::new() })),
        ("Memory".to_owned(), format!("dedicated {} · shared {}", fmt_gib(gpu.dedicated_total), fmt_gib(gpu.shared_total))),
    ];
    if let Some(pci) = specs.gpu_link(gpu.vendor_id, gpu.device_id) {
        rows.push(("Bus interface".to_owned(), pci.link_text()));
    }
    if let Some(n) = &gpu.nvml {
        rows.push(("Driver".to_owned(), format!("{} · CUDA {} · VBIOS {} · bus {}", n.driver, n.cuda, n.vbios, n.bus_id)));
        rows.push((
            "Silicon".to_owned(),
            format!("{} · compute capability {} · {} CUDA cores · {}-bit memory bus", n.arch, n.compute_capability, n.cuda_cores.map(|c| c.to_string()).unwrap_or_else(dash), n.mem_bus_width.map(|w| w.to_string()).unwrap_or_else(dash)),
        ));
        rows.push((
            "Clocks (max)".to_owned(),
            format!(
                "graphics {} · SM {} · memory {} · video {} MHz",
                n.max_clk_graphics.map(|v| v.to_string()).unwrap_or_else(dash),
                n.max_clk_sm.map(|v| v.to_string()).unwrap_or_else(dash),
                n.max_clk_mem.map(|v| v.to_string()).unwrap_or_else(dash),
                n.max_clk_video.map(|v| v.to_string()).unwrap_or_else(dash)
            ),
        ));
        rows.push(("Power limit".to_owned(), n.power_limit_w.map(|p| format!("{p:.0} W")).unwrap_or_else(dash)));
    }
    rows
}

pub fn adapter_spec_card(flow: &mut Flow, cx: &TabCtx) {
    flow.card(|ui| {
        section(ui, "NETWORK ADAPTERS", None);
        for a in cx.snap.adapters.iter().filter(|a| a.kind != "loopback") {
            let link = if a.rx_speed_bps > 0 && a.rx_speed_bps != u64::MAX { format!("{} Mb/s", a.rx_speed_bps / 1_000_000) } else { "no link".to_owned() };
            ui.horizontal_wrapped(|ui| {
                tag(ui, if a.up { "UP" } else { "DOWN" }, if a.up { GREEN } else { DIM() });
                ui.label(RichText::new(format!("{} · {} · {} · {}", a.name, a.kind, link, a.mac)).size(11.0).color(if a.up { TEXT() } else { DIM() }));
            });
            ui.add_space(air(ui, 12.0));
        }
        if let Some(w) = &cx.snap.wifi {
            ui.label(RichText::new(format!("Wi-Fi: {} · signal {} % · {} · rx {:.0} / tx {:.0} Mb/s · {}", w.ssid, w.signal_pct, w.phy, w.rx_rate_mbps, w.tx_rate_mbps, w.security)).size(10.5).color(MUTED()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fill_their_rows() {
        let counts = |rows: Vec<(usize, f32)>| rows.into_iter().map(|(count, _)| count).collect::<Vec<_>>();
        // in a page that scrolls: small ones, those in a row with fewer are larger
        let rows = picture_rows(5, 520.0, 4.0, None);
        assert_eq!(counts(rows.clone()), [2, 3]);
        assert_eq!(rows[0].1, 256.0);
        // in a card with a height: as large as it allows
        assert_eq!(counts(picture_rows(5, 352.0, 4.0, Some(508.0))), [1, 2, 2]);
        assert_eq!(counts(picture_rows(2, 352.0, 4.0, Some(480.0))), [1, 1]);
        assert_eq!(counts(picture_rows(2, 352.0, 4.0, Some(130.0))), [2]);
        // no room even for small ones: all of the same size
        let rows = picture_rows(5, 352.0, 4.0, Some(100.0));
        assert_eq!(counts(rows.clone()), [2, 2, 1]);
        assert_eq!((rows[0].1, rows[2].1), (172.0, 172.0));
        assert!(picture_rows(0, 352.0, 4.0, None).is_empty());
    }

    #[test]
    fn pictures_grow_into_the_room_below_them() {
        let rows = [(1, 346.0), (2, 169.0), (2, 169.0)];
        let own = pictures_height(&rows, 4.0);
        // no height of its own, or none to spare: as they are
        for room in [None, Some(own - 20.0), Some(own)] {
            assert_eq!(picture_heights(&rows, 4.0, room), [346.0 * PICTURE_SHAPE, 169.0 * PICTURE_SHAPE, 169.0 * PICTURE_SHAPE]);
        }
        let filled = picture_heights(&rows, 4.0, Some(own + 101.0));
        assert!((filled.iter().sum::<f32>() + 3.0 * PICTURE_NAME + 8.0 - own - 100.0).abs() < 0.1, "{filled:?}");
        // but not beyond 4:3
        assert!((picture_heights(&rows, 4.0, Some(own + 900.0))[1] - 169.0 * 0.75).abs() < 0.01);
        assert!(picture_heights(&[], 4.0, Some(100.0)).is_empty());
    }
}
