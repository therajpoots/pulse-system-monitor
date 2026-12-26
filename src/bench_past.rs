//! Every run so far of a benchmark: a curve from run to run, the best and the usual number, and the list.
//! A click on any result opens it.

use egui::emath::TSTransform;
use egui::{pos2, vec2, Align2, Color32, Context, FontId, Id, Pos2, Rect, RichText, Sense, Shape, Ui};

use crate::benchmarks::marks::{Age, Mark, Marks};
use crate::benchmarks::{Kind, Test};
use crate::chart;
use crate::shell::popup_frame;
use crate::tabs::{TabCtx, TabState};
use crate::tabs_bench::section_color;
use crate::theme::*;
use crate::widgets::*;
use crate::zoom;

const OPENING_S: f64 = 0.4;
const WISH: &str = "history of a benchmark that was asked for";
/// Section, test and device; without a test the first one that has something to show.
type Wish = Option<(Kind, Option<Test>, String)>;

#[derive(Default)]
pub struct View {
    open_since: Option<f64>,
    test: Option<Test>,
    /// The graphics card or the volume.
    on: String,
}

/// Opens the history of this test; may be called from anywhere on the page.
pub fn ask(ctx: &Context, test: Test, on: &str) {
    ctx.data_mut(|d| d.insert_temp::<Wish>(Id::new(WISH), Some((test.kind(), Some(test), on.to_owned()))));
}

/// Opens it with the first test of a section that has any runs.
pub fn ask_section(ctx: &Context, kind: Kind) {
    ctx.data_mut(|d| d.insert_temp::<Wish>(Id::new(WISH), Some((kind, None, String::new()))));
}

/// What a number has changed against another one: "+4 %", green when it is better. Nothing below 1 %.
pub fn change(test: Test, now: f64, before: f64) -> Option<(String, Color32)> {
    if now <= 0.0 || before <= 0.0 {
        return None;
    }
    let percent = 100.0 * (now - before) / before;
    if percent.abs() < 1.0 {
        return None;
    }
    let better = (percent > 0.0) != test.less_is_better();
    let color = if percent.abs() < 3.0 { MUTED() } else if better { GREEN } else { ORANGE };
    let words = if percent.abs() < 1000.0 { format!("{percent:+.0} %") } else { format!("× {:.0}", now / before) };
    Some((words, color))
}

fn first_test(marks: &Marks, kind: Kind) -> Test {
    let tests = kind.tests();
    // what is new comes first
    let new = marks.new_in(kind).first().copied();
    new.or_else(|| tests.iter().copied().find(|test| !marks.devices(*test).is_empty())).unwrap_or(tests[0])
}

/// Once per frame of the page with the benchmarks.
pub fn show(ctx: &Context, cx: &TabCtx, state: &mut TabState, marks: &Marks) {
    let now = ctx.input(|i| i.time);
    if let Some((kind, test, on)) = ctx.data_mut(|d| d.remove_temp::<Wish>(Id::new(WISH))).flatten() {
        let test = test.unwrap_or_else(|| first_test(marks, kind));
        state.bench_past = View { open_since: Some(now), test: Some(test), on };
    }
    let mut view = std::mem::take(&mut state.bench_past);
    let (Some(since), Some(test)) = (view.open_since, view.test) else { return };
    let screen = ctx.screen_rect();
    let mut close = false;
    let modal = egui::Modal::new(Id::new("bench_past")).backdrop_color(Color32::from_black_alpha(if dark() { 170 } else { 110 })).frame(popup_frame()).show(ctx, |ui| {
        let room = (screen.size() - vec2(76.0, 72.0)).max(vec2(260.0, 220.0)).min(vec2(1120.0, 700.0));
        ui.set_min_size(room);
        ui.set_max_size(room);
        close = view.content(ui, cx, marks, test, room);
    });
    if close || (now - since > 0.4 && modal.should_close()) {
        view.open_since = None;
    }
    let progress = if animations() { ((now - since) / OPENING_S).clamp(0.0, 1.0) } else { 1.0 };
    if progress < 1.0 {
        let scale = 0.30 + 0.70 * zoom::spring(now - since);
        let middle = screen.center().to_vec2();
        ctx.transform_layer_shapes(modal.response.layer_id, TSTransform::new(middle * (1.0 - scale), scale));
        ctx.request_repaint();
    }
    state.bench_past = view;
}

impl View {
    /// True when it is to be closed.
    fn content(&mut self, ui: &mut Ui, cx: &TabCtx, marks: &Marks, test: Test, room: egui::Vec2) -> bool {
        let kind = test.kind();
        let (head, _) = ui.allocate_exact_size(vec2(room.x, 22.0), Sense::hover());
        let y = head.center().y;
        let close = zoom::close_dot(ui, pos2(head.left() + 7.0, y), ui.id().with("close"));
        ui.painter().text(pos2(head.left() + 26.0, y), Align2::LEFT_CENTER, "Benchmark history", FontId::proportional(13.0), TEXT());
        ui.painter().text(pos2(head.right(), y), Align2::RIGHT_CENTER, "Esc closes", FontId::proportional(10.0), DIM());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
            for other in Kind::ALL {
                if pill_button(ui, None, other.label(), other == kind, section_color(other)).clicked() && other != kind {
                    self.test = Some(first_test(marks, other));
                    self.on.clear();
                }
            }
        });
        ui.add_space(4.0);
        let height = (head.top() + room.y - ui.cursor().top()).max(120.0);
        let side = if room.x >= 720.0 { 268.0 } else { 0.0 };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            if side > 0.0 {
                ui.allocate_ui_with_layout(vec2(side, height), egui::Layout::top_down(egui::Align::Min), |ui| self.list(ui, marks, test, height));
            }
            let width = ui.available_width();
            ui.allocate_ui_with_layout(vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(width);
                if side == 0.0 {
                    self.pills(ui, marks, test);
                }
                self.one(ui, cx, marks, test, height);
            });
        });
        close
    }

    fn choose(&mut self, test: Test) {
        self.test = Some(test);
        self.on.clear();
    }

    /// In a narrow window the tests stand above, not beside.
    fn pills(&mut self, ui: &mut Ui, marks: &Marks, test: Test) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for other in test.kind().tests() {
                let known = !marks.devices(other).is_empty();
                if known && pill_button(ui, None, other.label(), other == test, section_color(test.kind())).clicked() {
                    self.choose(other);
                }
            }
        });
        ui.add_space(4.0);
    }

    /// The tests of the section, each with its newest number and a small curve.
    fn list(&mut self, ui: &mut Ui, marks: &Marks, test: Test, height: f32) {
        egui::ScrollArea::vertical().id_salt("tests with a history").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for other in test.kind().tests() {
                if self.list_row(ui, marks, other, other == test) {
                    self.choose(other);
                }
            }
        });
    }

    fn list_row(&self, ui: &mut Ui, marks: &Marks, test: Test, chosen: bool) -> bool {
        let color = section_color(test.kind());
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 44.0), Sense::click());
        let painter = ui.painter();
        let fill = if chosen { color.gamma_multiply(0.18) } else if response.hovered() { HOVER() } else { faint(4) };
        painter.rect_filled(rect, 8.0, fill);
        if chosen {
            painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 2.0, color);
        }
        let device = marks.devices(test).first().map(|on| (*on).to_owned()).unwrap_or_default();
        let runs: Vec<&Mark> = marks.runs(test, &device).collect();
        let left = rect.left() + 12.0;
        let ink = if runs.is_empty() { DIM() } else { TEXT() };
        let end = painter.text(pos2(left, rect.top() + 14.0), Align2::LEFT_CENTER, capital(test.label()), FontId::proportional(12.0), ink).right();
        if marks.age(test, &device) == Some(Age::New) {
            badge(painter, pos2(end + 7.0, rect.top() + 14.0), "NEW", GREEN, true, 0.0);
        }
        let words = match runs.last() {
            Some(newest) => test.words(newest.value),
            None => "not run yet".to_owned(),
        };
        painter.text(pos2(left, rect.top() + 31.0), Align2::LEFT_CENTER, words, FontId::proportional(11.0), if runs.is_empty() { DIM() } else { MUTED() });
        let curve = Rect::from_min_max(pos2(rect.right() - 92.0, rect.top() + 9.0), pos2(rect.right() - 34.0, rect.bottom() - 9.0));
        let recent: Vec<f64> = runs.iter().rev().take(24).rev().map(|mark| mark.value).collect();
        if recent.len() > 1 {
            painter.add(Shape::line(curve_points(&recent, curve), stroke(1.5, color)));
        }
        if !runs.is_empty() {
            painter.text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, format!("{} ×", runs.len()), FontId::proportional(10.0), DIM());
        }
        named(response, test.label()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(test.help()).clicked()
    }

    /// One test: the numbers that matter, the curve and all runs.
    fn one(&mut self, ui: &mut Ui, cx: &TabCtx, marks: &Marks, test: Test, height: f32) {
        let bottom = ui.cursor().top() + height;
        let color = section_color(test.kind());
        let devices = marks.devices(test);
        if !devices.contains(&self.on.as_str()) {
            self.on = devices.first().map(|on| (*on).to_owned()).unwrap_or_default();
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(capital(test.label())).size(18.0).strong());
            if devices.len() > 1 {
                ui.add_space(8.0);
                for device in &devices {
                    let name = if test.kind() == Kind::Gpu { crate::tabs::short_gpu_name(device) } else { (*device).to_owned() };
                    if pill_button(ui, None, &name, *device == self.on, color).clicked() {
                        self.on = (*device).to_owned();
                    }
                }
            }
        });
        ui.add(egui::Label::new(RichText::new(test.help()).size(10.5).color(MUTED())).wrap());
        ui.add_space(6.0);
        let runs: Vec<&Mark> = marks.runs(test, &self.on).collect();
        let Some(newest) = runs.last().copied() else {
            ui.add_space(20.0);
            ui.label(RichText::new("This test has not run yet. Tick it on the page and press Run; every run is kept here.").size(12.0).color(MUTED()));
            return;
        };
        // numbers of other settings are shown, but not compared
        let equal: Vec<&Mark> = runs.iter().copied().filter(|mark| mark.how == newest.how).collect();
        let best = best_of(test, &equal);
        let average = equal.iter().map(|mark| mark.value).sum::<f64>() / equal.len() as f64;
        let against = |value: f64, what: &str| match change(test, newest.value, value) {
            Some((words, _)) => format!("{what}, now {words}"),
            None => format!("{what}, now the same"),
        };
        let first = equal[0];
        let since = crate::when::friendly(first.when, benchmarks_now(), cx.utc_offset);
        let tiles = [
            (test.words(newest.value), "newest run".to_owned(), color),
            (test.words(best.value), if std::ptr::eq(best, newest) { "best, this is it".to_owned() } else { against(best.value, "best") }, GREEN),
            (test.words(average), format!("average of {} runs", equal.len()), BLUE),
            (test.words(first.value), if equal.len() > 1 { against(first.value, "first") } else { format!("first, {since}") }, MUTED()),
        ];
        let gap = 8.0;
        let across = if ui.available_width() >= 560.0 { 4 } else { 2 };
        let width = (ui.available_width() - gap * (across as f32 - 1.0)) / across as f32;
        for row in tiles.chunks(across) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (value, caption, color) in row {
                    number_tile(ui, width, value, caption, *color);
                }
            });
        }
        ui.add_space(6.0);
        let room = bottom - ui.cursor().top();
        // the list takes what it needs, up to a part of the room
        const LINE: f32 = 24.0;
        let list = (runs.len() as f32 * LINE).min(room * 0.45).max(LINE * 2.0);
        self.curve(ui, cx, test, &runs, newest, best, color, (room - list - 12.0).max(70.0));
        ui.add_space(6.0);
        let total = runs.len();
        egui::ScrollArea::vertical().id_salt(("runs", test.key(), self.on.clone())).max_height((bottom - ui.cursor().top()).max(40.0)).auto_shrink([false, false]).show_rows(ui, LINE, total, |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for index in range {
                let at = total - 1 - index;
                let mark = runs[at];
                let before = runs[..at].iter().rev().find(|other| other.how == mark.how);
                run_row(ui, cx, marks, test, mark, before.copied(), std::ptr::eq(mark, best) && total > 1, at + 1 == total, LINE);
            }
        });
    }

    /// Run after run at equal distances, whatever time lies between them.
    #[allow(clippy::too_many_arguments)]
    fn curve(&self, ui: &mut Ui, cx: &TabCtx, test: Test, runs: &[&Mark], newest: &Mark, best: &Mark, color: Color32, height: f32) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8.0, chart_bg());
        let (low, high) = runs.iter().fold((f64::INFINITY, 0.0f64), |(low, high), mark| (low.min(mark.value), high.max(mark.value)));
        // small changes stay small: the axis never shows less than a quarter of the number
        let pad = (high - low).max(high * 0.25) * 0.15;
        let (bottom, top) = ((low - pad).min(high * 0.8).max(0.0), high + pad);
        let labels: Vec<(f64, String)> = {
            let step = chart::nice_step(top - bottom, if height < 110.0 { 2.0 } else { 4.0 });
            let from = (bottom / step).ceil() as i64;
            (from..).map(|i| i as f64 * step).take_while(|v| *v <= top).map(|v| (v, test.words(v))).collect()
        };
        let label_w = labels.iter().map(|(_, words)| painter.layout_no_wrap(words.clone(), FontId::proportional(9.5), DIM()).size().x).fold(0.0, f32::max);
        let area = Rect::from_min_max(rect.min + vec2(16.0, 14.0), pos2(rect.right() - label_w - 16.0, rect.bottom() - 22.0));
        let y_of = |value: f64| area.bottom() - ((value - bottom) / (top - bottom)) as f32 * area.height();
        for (value, words) in &labels {
            let y = y_of(*value);
            painter.line_segment([pos2(area.left() - 8.0, y), pos2(area.right() + 4.0, y)], stroke(1.0, grid_color()));
            painter.text(pos2(area.right() + 10.0, y), Align2::LEFT_CENTER, words, FontId::proportional(9.5), DIM());
        }
        let step = if runs.len() > 1 { area.width() / (runs.len() - 1) as f32 } else { 0.0 };
        let place = |index: usize, mark: &Mark| -> Pos2 {
            let x = if runs.len() > 1 { area.left() + step * index as f32 } else { area.center().x };
            pos2(x, y_of(mark.value))
        };
        let equal: Vec<Pos2> = runs.iter().enumerate().filter(|(_, mark)| mark.how == newest.how).map(|(index, mark)| place(index, mark)).collect();
        if equal.len() > 1 {
            chart::paint_area(&painter, &equal, area.bottom(), color);
            painter.add(Shape::line(equal, stroke(2.0, color)));
        }
        // the day under the first run of each day, as far as there is room
        let mut free = f32::NEG_INFINITY;
        let mut last_day = i64::MIN;
        for (index, mark) in runs.iter().enumerate() {
            let day = crate::when::day_number(mark.when, cx.utc_offset);
            if day != last_day {
                last_day = day;
                let words = painter.layout_no_wrap(crate::when::day(mark.when, cx.utc_offset), FontId::proportional(9.5), DIM());
                let half = words.size().x / 2.0;
                let x = between(place(index, mark).x, rect.left() + half + 4.0, rect.right() - half - 4.0);
                if x - half > free {
                    free = x + half + 14.0;
                    painter.galley(pos2(x - half, area.bottom() + 6.0), words, DIM());
                }
            }
        }
        let dot = (step * 0.3).clamp(1.6, 4.0);
        let near = response.hover_pos().and_then(|pointer| {
            let distance = |index: usize| (place(index, runs[index]).x - pointer.x).abs();
            (0..runs.len()).min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        });
        for (index, mark) in runs.iter().enumerate() {
            let at = place(index, mark);
            if mark.how != newest.how {
                painter.circle_stroke(at, dot, stroke(1.2, DIM()));
            } else {
                painter.circle_filled(at, if runs.len() == 1 { 5.0 } else { dot }, color);
            }
            if std::ptr::eq(*mark, best) && runs.len() > 1 {
                painter.circle_stroke(at, dot + 3.0, stroke(1.5, GREEN));
            }
            if near == Some(index) {
                painter.line_segment([pos2(at.x, area.top()), pos2(at.x, area.bottom())], stroke(1.0, MUTED()));
                painter.circle_filled(at, dot + 1.5, TEXT());
            }
        }
        if let Some(index) = near {
            let mark = runs[index];
            let when = crate::when::friendly(mark.when, benchmarks_now(), cx.utc_offset);
            let mut lines = vec![(test.words(mark.value), 13.0, TEXT()), (format!("run {} of {}, {when}", index + 1, runs.len()), 10.5, MUTED())];
            if !mark.how.is_empty() {
                lines.push((mark.how.clone(), 10.5, if mark.how == newest.how { MUTED() } else { AMBER }));
            }
            let galleys: Vec<_> = lines.into_iter().map(|(words, size, ink)| painter.layout_no_wrap(words, FontId::proportional(size), ink)).collect();
            let size = galleys.iter().fold(vec2(0.0, 0.0), |size, galley| vec2(size.x.max(galley.size().x), size.y + galley.size().y + 2.0)) + vec2(18.0, 12.0);
            let at = place(index, mark);
            let x = if at.x + size.x + 14.0 > area.right() { at.x - size.x - 12.0 } else { at.x + 12.0 };
            let corner = pos2(x.max(rect.left() + 4.0), area.top());
            painter.rect_filled(Rect::from_min_size(corner, size), 6.0, palette().card);
            painter.rect_stroke(Rect::from_min_size(corner, size), 6.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
            let mut y = corner.y + 6.0;
            for galley in galleys {
                let step = galley.size().y + 2.0;
                painter.galley(pos2(corner.x + 9.0, y), galley, TEXT());
                y += step;
            }
        }
    }
}

/// Every test of a section with all its runs as a curve, for the room a page has left. A click opens
/// one in large.
pub fn runs_card(ui: &mut Ui, cx: &TabCtx, marks: &Marks, kind: Kind) {
    const LEAST: f32 = 46.0;
    const GAP: f32 = 6.0;
    section_icon(ui, crate::icons::Icon::Chart, "ALL RUNS SO FAR", Some("a click shows one in large"));
    let rows: Vec<(Test, String)> = kind.tests().into_iter().flat_map(|test| marks.devices(test).into_iter().map(move |on| (test, on.to_owned()))).collect();
    if rows.is_empty() {
        ui.label(RichText::new("Every run is kept and drawn here, so you see when something gets slower.").size(11.0).color(DIM()));
        return;
    }
    ui.spacing_mut().item_spacing.y = GAP;
    let count = rows.len() as f32;
    let high = ((fill_height(ui, count * (LEAST + GAP) - GAP, count * 340.0) + GAP) / count - GAP).max(LEAST).floor();
    for (test, on) in &rows {
        run_line(ui, cx, marks, *test, on, high);
    }
}

fn run_line(ui: &mut Ui, cx: &TabCtx, marks: &Marks, test: Test, on: &str, high: f32) {
    let color = section_color(test.kind());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8.0, if response.hovered() { HOVER() } else { faint(4) });
    let runs: Vec<&Mark> = marks.runs(test, on).collect();
    let Some(newest) = runs.last().copied() else { return };
    let equal: Vec<&Mark> = runs.iter().copied().filter(|mark| mark.how == newest.how).collect();
    let best = best_of(test, &equal);

    let y = rect.center().y;
    let side = (rect.width() * 0.3).clamp(96.0, 190.0);
    let left = rect.left() + 12.0;
    let name = if on.is_empty() { capital(test.label()) } else { format!("{} {on}", capital(test.label())) };
    let (name, font) = fit_text(&painter, &name, 12.0, 10.0, side - 14.0, TEXT());
    painter.text(pos2(left, y - 8.0), Align2::LEFT_CENTER, name, font, TEXT());
    let when = crate::when::friendly(newest.when, benchmarks_now(), cx.utc_offset);
    let words = if runs.len() == 1 { format!("one run, {when}") } else { format!("{} runs · last {when}", runs.len()) };
    let (words, font) = fit_text(&painter, &words, 10.0, 8.5, side - 14.0, DIM());
    painter.text(pos2(left, y + 8.0), Align2::LEFT_CENTER, words, font, DIM());

    let right = rect.right() - 12.0;
    let value = painter.text(pos2(right, y - 8.0), Align2::RIGHT_CENTER, test.words(newest.value), FontId::monospace(12.5), TEXT());
    let of_best = if std::ptr::eq(best, newest) { "the best so far".to_owned() } else { format!("best {}", test.words(best.value)) };
    let foot = painter.text(pos2(right, y + 8.0), Align2::RIGHT_CENTER, of_best, FontId::proportional(10.0), if std::ptr::eq(best, newest) && equal.len() > 1 { GREEN } else { DIM() });

    let place = Rect::from_min_max(pos2(rect.left() + side + 8.0, rect.top() + 9.0), pos2(value.left().min(foot.left()) - 18.0, rect.bottom() - 9.0));
    if place.width() > 40.0 {
        let recent: Vec<f64> = equal.iter().rev().take(60).rev().map(|mark| mark.value).collect();
        if recent.len() > 1 {
            let points = curve_points(&recent, place.shrink2(vec2(0.0, place.height() * 0.12)));
            chart::paint_area(&painter, &points, place.bottom(), color);
            painter.add(Shape::line(points.clone(), stroke(1.8, color)));
            painter.circle_filled(points[points.len() - 1], 3.0, color);
        } else {
            painter.line_segment([place.left_center(), place.right_center()], stroke(1.0, grid_color()));
            painter.circle_filled(place.center(), 3.5, color);
        }
    }
    if named(response, test.label()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(test.help()).clicked() {
        ask(ui.ctx(), test, on);
    }
}

fn best_of<'a>(test: Test, runs: &[&'a Mark]) -> &'a Mark {
    let better = |a: &&&'a Mark, b: &&&'a Mark| if test.less_is_better() { b.value.total_cmp(&a.value) } else { a.value.total_cmp(&b.value) };
    runs.iter().max_by(better).copied().unwrap_or(runs[0])
}

/// The curve of some numbers in a small place, from their lowest to their highest.
fn curve_points(values: &[f64], rect: Rect) -> Vec<Pos2> {
    let (low, high) = values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| (low.min(*v), high.max(*v)));
    // equal numbers lie in the middle, and a change of a few percent does not fill the place
    let span = (high - low).max(high.abs() * 0.1).max(1e-9);
    let middle = (high + low) / 2.0;
    let step = rect.width() / (values.len() - 1).max(1) as f32;
    values.iter().enumerate().map(|(i, v)| pos2(rect.left() + step * i as f32, rect.center().y - ((v - middle) / span) as f32 * rect.height())).collect()
}

/// One line of the list: when, how much, and against the run before.
#[allow(clippy::too_many_arguments)]
fn run_row(ui: &mut Ui, cx: &TabCtx, marks: &Marks, test: Test, mark: &Mark, before: Option<&Mark>, best: bool, newest: bool, height: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, height), Sense::hover());
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(rect, 5.0, HOVER());
    }
    painter.line_segment([rect.left_bottom(), rect.right_bottom()], stroke(1.0, faint(8)));
    let y = rect.center().y;
    let wide = rect.width();
    let when = crate::when::friendly(mark.when, benchmarks_now(), cx.utc_offset);
    painter.text(pos2(rect.left() + 8.0, y), Align2::LEFT_CENTER, when, FontId::proportional(11.0), MUTED());
    let value = painter.text(pos2(rect.left() + wide * 0.27, y), Align2::LEFT_CENTER, test.words(mark.value), FontId::monospace(11.5), TEXT());
    let mut x = value.right() + 8.0;
    if newest && marks.age(test, &mark.on) == Some(Age::New) {
        x = badge(&painter, pos2(x, y), "NEW", GREEN, true, 0.0).right() + 6.0;
    }
    if best {
        badge(&painter, pos2(x, y), "best", GREEN, false, 0.0);
    }
    if let Some((words, color)) = before.and_then(|before| change(test, mark.value, before.value)) {
        painter.text(pos2(rect.left() + wide * 0.60, y), Align2::LEFT_CENTER, words, FontId::proportional(11.0), color);
    }
    let (how, font) = fit_text(&painter, &mark.how, 10.5, 9.0, wide * 0.26, DIM());
    painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, how, font, DIM());
}

fn benchmarks_now() -> f64 {
    crate::benchmarks::now_unix()
}

fn capital(words: &str) -> String {
    crate::bench_stage::capital(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_know_what_is_better() {
        assert_eq!(change(Test::GpuGame, 110.0, 100.0), Some(("+10 %".to_owned(), GREEN)));
        assert_eq!(change(Test::RamLatency, 110.0, 100.0), Some(("+10 %".to_owned(), ORANGE)));
        assert_eq!(change(Test::RamLatency, 80.0, 100.0), Some(("-20 %".to_owned(), GREEN)));
        assert_eq!((change(Test::GpuGame, 100.4, 100.0), change(Test::GpuGame, 100.0, 0.0)), (None, None));
    }

    #[test]
    fn the_best_run_is_found() {
        let mark = |value: f64| Mark { when: 0.0, test: Test::CpuPi, on: String::new(), value, how: String::new() };
        let marks = [mark(5.0), mark(9.0), mark(7.0)];
        let runs: Vec<&Mark> = marks.iter().collect();
        assert_eq!((best_of(Test::CpuPi, &runs).value, best_of(Test::RamLatency, &runs).value), (9.0, 5.0));
    }
}
