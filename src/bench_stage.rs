//! The large view of a benchmark: it opens by itself when a test of the processor or the graphics
//! card begins, shows what is drawn or computed, the number so far and what is still to come.
//! Closing it does not stop the test; when the test is over it shows the results.

use egui::emath::TSTransform;
use egui::{pos2, vec2, Align2, Color32, Context, FontId, Id, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::bench_pictures;
use crate::benchmarks::{self, Kind, Live, Options, Results, Test};
use crate::icons::{self, Icon};
use crate::shell::popup_frame;
use crate::tabs::{TabCtx, TabState};
use crate::tabs_bench::{live_texture, preview_texture, section_color};
use crate::theme::*;
use crate::widgets::*;
use crate::zoom;

const OPENING_S: f64 = 0.45;
/// The second click of a double click lands beside a view that the first one opened.
const SETTLE_S: f64 = 0.5;

#[derive(Default)]
pub struct Stage {
    /// The run that was looked at last.
    run: u64,
    open_since: Option<f64>,
    /// What is on the screen since when.
    test: Option<Test>,
    test_since: f64,
    /// The number shown, which follows the measured one calmly.
    number: f64,
    /// The picture chosen among the results, and the section whose earlier results are looked at.
    chosen: String,
    gallery: Option<Kind>,
}

/// Everything about the run that is drawn.
struct Run {
    running: bool,
    live: Live,
    plan: Vec<Test>,
    options: Options,
    /// Names of the graphics cards in the order of their results.
    adapters: Vec<String>,
    results: Results,
}

impl Run {
    /// The results of a test, one for each card it ran on.
    fn words(&self, test: Test) -> Vec<String> {
        if self.running {
            self.live.done.iter().filter(|(t, ..)| *t == test).map(|(_, _, words)| words.clone()).collect()
        } else {
            self.results.words(test).into_iter().map(|(_, words)| words).collect()
        }
    }
}

impl Stage {
    pub fn is_open(&self) -> bool {
        self.open_since.is_some()
    }

    pub fn open(&mut self, ctx: &Context) {
        self.open_since = Some(ctx.input(|i| i.time));
        ctx.request_repaint();
    }

    /// Opens the pictures and results of an earlier run.
    pub fn look_at(&mut self, ctx: &Context, kind: Kind, path: &str) {
        self.gallery = Some(kind);
        self.chosen = path.to_owned();
        self.open(ctx);
    }
}

/// Once per frame of the page with the benchmarks.
pub fn show(ctx: &Context, cx: &TabCtx, state: &mut TabState) {
    let run = {
        let Ok(hub) = state.bench_hub.lock() else { return };
        let mut plan: Vec<Test> = hub.plan.iter().flat_map(|kind| kind.tests()).filter(|t| hub.options.has(*t)).collect();
        if hub.running && hub.runs != state.bench_stage.run {
            state.bench_stage.run = hub.runs;
            state.bench_stage.chosen.clear();
            state.bench_stage.gallery = None;
            state.bench_stage.test = None;
            // the kept pictures are about to be drawn anew
            state.bench_textures.retain(|name, _| name == "live");
            let drawn = plan.iter().any(|t| matches!(t.kind(), Kind::Cpu | Kind::Gpu));
            state.bench_stage.open_since = (drawn && state.settings.bench_show).then(|| ctx.input(|i| i.time));
        }
        if state.bench_stage.open_since.is_none() {
            return;
        }
        if let Some(kind) = state.bench_stage.gallery {
            plan = kind.tests().into_iter().filter(|t| !hub.results.words(*t).is_empty()).collect();
        }
        Run { running: hub.running, live: hub.live.clone(), plan, options: hub.options, adapters: hub.gpu_adapters.clone(), results: hub.results.clone() }
    };
    let mut stage = std::mem::take(&mut state.bench_stage);
    let now = ctx.input(|i| i.time);
    let since = stage.open_since.unwrap_or(now);
    let screen = ctx.screen_rect();
    let mut close = false;
    let modal = egui::Modal::new(Id::new("bench_stage")).backdrop_color(Color32::from_black_alpha(if dark() { 170 } else { 110 })).frame(popup_frame()).show(ctx, |ui| {
        let room = (screen.size() - vec2(76.0, 72.0)).max(vec2(260.0, 220.0));
        close = stage.content(ui, cx, state, &run, room);
    });
    let settled = now - since > SETTLE_S;
    if close || (settled && modal.should_close()) {
        stage.open_since = None;
        stage.gallery = None;
    }
    // it grows out of the middle of the page, a little too far, and comes to rest
    let progress = if animations() { ((now - since) / OPENING_S).clamp(0.0, 1.0) } else { 1.0 };
    if progress < 1.0 {
        let scale = 0.30 + 0.70 * zoom::spring((now - since) * 0.9);
        let middle = screen.center().to_vec2();
        ctx.transform_layer_shapes(modal.response.layer_id, TSTransform::new(middle * (1.0 - scale), scale));
        ctx.request_repaint();
    } else if run.running {
        repaint_in(ctx, std::time::Duration::from_millis(33));
    }
    state.bench_stage = stage;
}

impl Stage {
    /// True when it is to be closed.
    fn content(&mut self, ui: &mut Ui, cx: &TabCtx, state: &mut TabState, run: &Run, room: Vec2) -> bool {
        const HEAD: f32 = 30.0;
        const FOOT: f32 = 44.0;
        let now = ui.input(|i| i.time);
        // the list of tests stands beside the picture when there is room for both
        let side = if room.x >= 860.0 { (room.x * 0.21).clamp(230.0, 300.0) } else { 0.0 };
        let gap = if side > 0.0 { 16.0 } else { 0.0 };
        let mut picture = vec2(room.x - side - gap, room.y - HEAD - FOOT);
        picture.x = picture.x.min(picture.y * 16.0 / 9.0);
        picture.y = picture.y.min(picture.x * 9.0 / 16.0);
        let size = vec2(picture.x + side + gap, HEAD + picture.y + FOOT);
        let (all, _) = ui.allocate_exact_size(size, Sense::hover());

        let close = self.head(ui, Rect::from_min_size(all.min, vec2(size.x, HEAD)), state, run);
        let screen = Rect::from_min_size(all.min + vec2(0.0, HEAD), picture);
        if run.running {
            if self.test != run.live.test {
                self.test = run.live.test;
                self.test_since = now;
                self.number = 0.0;
            }
            self.play(ui, screen, state, run);
        } else {
            self.results(ui, screen, state, run);
        }
        foot(ui, Rect::from_min_max(pos2(all.left(), screen.bottom()), pos2(all.left() + picture.x, all.bottom())), run);
        if side > 0.0 {
            beside(ui, cx, Rect::from_min_max(pos2(screen.right() + gap, screen.top()), all.max), run);
        }
        close
    }

    fn head(&self, ui: &mut Ui, rect: Rect, state: &mut TabState, run: &Run) -> bool {
        let y = rect.top() + 8.0;
        let close = zoom::close_dot(ui, pos2(rect.left() + 7.0, y), ui.id().with("close"));
        let mut kinds: Vec<&str> = Vec::new();
        for test in &run.plan {
            if !kinds.contains(&test.kind().label()) {
                kinds.push(test.kind().label());
            }
        }
        let title = if run.running { format!("{} benchmark", kinds.join(", ")) } else { format!("{} benchmark: results", kinds.join(", ")) };
        let painter = ui.painter();
        let end = painter.text(pos2(rect.left() + 26.0, y), Align2::LEFT_CENTER, title, FontId::proportional(13.0), TEXT()).right();
        if run.running && !run.live.text.is_empty() && run.live.kind == Some(Kind::Gpu) {
            painter.text(pos2(end + 12.0, y), Align2::LEFT_CENTER, &run.live.text, FontId::proportional(11.5), MUTED());
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(rect.center().x, y - 13.0), pos2(rect.right(), y + 13.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
        if run.running {
            if ghost_button(&mut child, Some(Icon::Close), "Stop the test", RED).clicked() {
                if let Ok(hub) = state.bench_hub.lock() {
                    hub.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            child.add_space(4.0);
            child.label(RichText::new("Esc closes the view, the test goes on").size(10.0).color(DIM()));
        } else {
            child.label(RichText::new("Esc closes").size(10.0).color(DIM()));
        }
        close
    }

    /// What is drawn or computed at the moment, with its name and the number so far.
    fn play(&mut self, ui: &mut Ui, rect: Rect, state: &mut TabState, run: &Run) {
        let live = &run.live;
        let color = live.kind.map_or(accent(), section_color);
        let now = ui.input(|i| i.time);
        match (live_texture(ui.ctx(), state, live), live.test) {
            (Some(texture), Some(_)) => picture(ui, rect, texture.id()),
            (_, Some(test)) if test.scene().is_none() => bench_pictures::draw(ui.painter(), rect, test, now - self.test_since, live, color),
            _ => {
                // the scene is being built
                ui.painter().rect_filled(rect, 10.0, Color32::from_rgb(9, 11, 18));
                let dots = ".".repeat((now * 3.0) as usize % 4);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, format!("Preparing{dots}"), FontId::proportional(15.0), Color32::from_white_alpha(120));
            }
        }
        // the first moments of a test fade in from black
        let fade = 1.0 - ((now - self.test_since) / 0.5).clamp(0.0, 1.0) as f32;
        if fade > 0.0 {
            ui.painter().rect_filled(rect, 10.0, Color32::from_black_alpha((fade * 255.0) as u8));
        }
        let height = (rect.height() * 0.30).clamp(76.0, 150.0);
        shade(ui, Rect::from_min_max(pos2(rect.left(), rect.bottom() - height), rect.max));
        let (title, text) = match live.test {
            Some(test) => test.scene().map_or((test.label(), test.help()), |scene| (scene.title, scene.text)),
            None => ("", ""),
        };
        let painter = ui.painter();
        let large = (rect.width() / 34.0).clamp(17.0, 30.0);
        let base = rect.bottom() - 18.0;
        // the number follows at the pace of the eye
        let step = 1.0 - (-f64::from(ui.input(|i| i.stable_dt)) * 7.0).exp();
        self.number = if self.number == 0.0 || live.number == 0.0 { live.number } else { self.number + (live.number - self.number) * step };
        let mut left_of_number = rect.right() - 20.0;
        if live.number > 0.0 {
            let unit = painter.text(pos2(rect.right() - 20.0, base), Align2::RIGHT_BOTTOM, &live.unit, FontId::proportional(large * 0.55), Color32::from_white_alpha(200));
            let number = painter.text(pos2(unit.left() - 8.0, base + large * 0.28), Align2::RIGHT_BOTTOM, number_words(self.number), FontId::monospace(large * 1.5), Color32::WHITE);
            left_of_number = number.left();
            if live.series.len() > 2 {
                let chart = Rect::from_min_max(pos2(rect.right() - 20.0 - large * 7.0, number.top() - large * 1.5), pos2(rect.right() - 20.0, number.top() - 4.0));
                let top = live.series.iter().copied().fold(0.0f32, f32::max) * 1.1;
                sparkline_in(painter, chart, &live.series, top.max(1e-6), Color32::WHITE, live.series.len().max(30), false);
                left_of_number = left_of_number.min(chart.left());
            }
        }
        let room = left_of_number - rect.left() - 44.0;
        let (words, font) = fit_text(painter, text, 12.5, 11.0, room, Color32::WHITE);
        let low = painter.text(pos2(rect.left() + 20.0, base), Align2::LEFT_BOTTOM, words, font, Color32::from_white_alpha(190));
        painter.text(pos2(rect.left() + 20.0, low.top() - 4.0), Align2::LEFT_BOTTOM, capital(title), FontId::proportional(large), Color32::WHITE);
    }

    /// The kept pictures of the run: one large, the others below it.
    fn results(&mut self, ui: &mut Ui, rect: Rect, state: &mut TabState, run: &Run) {
        let results = &run.results;
        let has = |kind: Kind| run.plan.iter().any(|t| t.kind() == kind && t.scene().is_some());
        // title, result and file of each scene; all graphics cards draw the same, so one picture is enough
        let mut kept: Vec<(String, String, String)> = Vec::new();
        let cpu = results.cpu.iter().filter(|_| has(Kind::Cpu)).flat_map(|r| &r.previews);
        let gpu = results.gpu.iter().filter(|_| has(Kind::Gpu)).flat_map(|r| &r.previews);
        for (file, path) in cpu.chain(gpu) {
            let title = benchmarks::scene_title(file).to_owned();
            if kept.iter().any(|(known, ..)| *known == title) {
                continue;
            }
            let test = Test::ALL.into_iter().find(|t| t.scene().is_some_and(|s| s.file == file));
            let words = test.map(|t| results.words(t)).unwrap_or_default();
            let words: Vec<String> = words.into_iter().map(|(card, words)| if card.is_empty() { words } else { format!("{}: {words}", crate::tabs::short_gpu_name(&card)) }).collect();
            kept.push((title, words.join("     "), path.clone()));
        }
        if kept.is_empty() {
            ui.painter().rect_filled(rect, 10.0, Color32::from_rgb(9, 11, 18));
            let words = if run.live.done.is_empty() { "The test was stopped." } else { "Done. The results are on the page." };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, words, FontId::proportional(16.0), Color32::from_white_alpha(170));
            return;
        }
        let chosen = kept.iter().position(|(_, _, path)| *path == self.chosen).unwrap_or(0);
        let strip = if kept.len() > 1 { (rect.height() * 0.17).clamp(54.0, 104.0) } else { 0.0 };
        let mut large = rect.size() - vec2(0.0, if strip > 0.0 { strip + 10.0 } else { 0.0 });
        large.x = large.x.min(large.y * 16.0 / 9.0);
        let at = Rect::from_min_size(pos2(rect.center().x - large.x / 2.0, rect.top()), vec2(large.x, large.x * 9.0 / 16.0));
        let (title, result, path) = &kept[chosen];
        if let Some(texture) = preview_texture(ui, state, path, path) {
            picture(ui, at, texture.id());
            shade(ui, Rect::from_min_max(pos2(at.left(), at.bottom() - 74.0), at.max));
            let painter = ui.painter();
            let low = painter.text(at.left_bottom() + vec2(18.0, -14.0), Align2::LEFT_BOTTOM, result, FontId::proportional(12.5), Color32::from_white_alpha(210));
            painter.text(pos2(at.left() + 18.0, low.top() - 3.0), Align2::LEFT_BOTTOM, title, FontId::proportional(22.0), Color32::WHITE);
        }
        if strip == 0.0 {
            return;
        }
        let gap = 8.0;
        let width = (strip * 16.0 / 9.0).min((rect.width() - gap * (kept.len() as f32 - 1.0)) / kept.len() as f32);
        let total = width * kept.len() as f32 + gap * (kept.len() as f32 - 1.0);
        for (i, (title, result, path)) in kept.iter().enumerate() {
            let min = pos2(rect.center().x - total / 2.0 + i as f32 * (width + gap), rect.bottom() - strip);
            let small = Rect::from_min_size(min, vec2(width, width * 9.0 / 16.0));
            let response = named(ui.interact(small, ui.id().with(("kept", i)), Sense::click()), title);
            if let Some(texture) = preview_texture(ui, state, path, path) {
                picture(ui, small, texture.id());
            }
            let (edge, ink) = if i == chosen { (2.0, accent()) } else { (1.0, if response.hovered() { TEXT() } else { CARD_BORDER() }) };
            ui.painter().rect_stroke(small, 6.0, stroke(edge, ink), StrokeKind::Outside);
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("{title}\n{result}")).clicked() {
                self.chosen = path.clone();
            }
        }
    }
}

pub(crate) fn capital(words: &str) -> String {
    match words.chars().next() {
        Some(first) if first.is_ascii() => first.to_ascii_uppercase().to_string() + &words[1..],
        // the small pi stays small
        _ => words.to_owned(),
    }
}

fn picture(ui: &Ui, rect: Rect, texture: egui::TextureId) {
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().add(egui::epaint::RectShape::filled(rect, 10.0, Color32::WHITE).with_texture(texture, whole));
}

/// Dark towards the lower edge, so that white words can be read on any picture.
fn shade(ui: &Ui, rect: Rect) {
    let mut mesh = egui::Mesh::default();
    let dark_ = Color32::from_black_alpha(190);
    let solid = rect.bottom() - 10.0;
    for (y, color) in [(rect.top(), Color32::TRANSPARENT), (solid, dark_)] {
        mesh.colored_vertex(pos2(rect.left(), y), color);
        mesh.colored_vertex(pos2(rect.right(), y), color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    ui.painter().add(mesh);
    let round = egui::CornerRadius { nw: 0, ne: 0, sw: 10, se: 10 };
    ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left(), solid), rect.max), round, dark_);
}

fn number_words(number: f64) -> String {
    if number >= 10_000.0 {
        group_thousands(number.round() as u64)
    } else if number >= 100.0 {
        format!("{number:.0}")
    } else if number >= 10.0 {
        format!("{number:.1}")
    } else {
        format!("{number:.2}")
    }
}

/// How far the run is: one piece for each test, as long as it takes.
fn foot(ui: &Ui, rect: Rect, run: &Run) {
    let painter = ui.painter();
    if !run.running {
        painter.text(pos2(rect.left(), rect.center().y + 6.0), Align2::LEFT_CENTER, "Click a small picture to see it large.", FontId::proportional(11.5), MUTED());
        return;
    }
    let bar = Rect::from_min_size(rect.min + vec2(0.0, 14.0), vec2(rect.width(), 6.0));
    // the tests of a graphics card run once on each card
    let mut pieces: Vec<Test> = Vec::new();
    for kind in Kind::ALL {
        let of_kind = run.plan.iter().filter(|t| t.kind() == kind);
        for _ in 0..if kind == Kind::Gpu { run.adapters.len().max(1) } else { 1 } {
            pieces.extend(of_kind.clone());
        }
    }
    let total: f64 = pieces.iter().map(|t| t.seconds(&run.options)).sum::<f64>().max(1e-3);
    let gap = if pieces.len() < 60 { 3.0 } else { 1.0 };
    let done = run.live.done.len();
    let now_at = run.live.kind.map(|kind| {
        // the part of the running test that is through, from the progress of its section
        let of_kind: Vec<&Test> = pieces.iter().filter(|t| t.kind() == kind).collect();
        let seconds: f64 = of_kind.iter().map(|t| t.seconds(&run.options)).sum();
        let before = run.live.done.iter().filter(|(t, ..)| t.kind() == kind).count();
        let through: f64 = of_kind.iter().take(before).map(|t| t.seconds(&run.options)).sum();
        let this = of_kind.get(before).map_or(1.0, |t| t.seconds(&run.options)).max(1e-3);
        ((f64::from(run.live.fraction) * seconds - through) / this).clamp(0.0, 1.0) as f32
    });
    let mut x = bar.left();
    let mut left = 0.0;
    for (i, test) in pieces.iter().enumerate() {
        let part = test.seconds(&run.options);
        let width = (part / total) as f32 * bar.width();
        let piece = Rect::from_min_size(pos2(x, bar.top()), vec2((width - gap).max(1.0), bar.height()));
        let color = section_color(test.kind());
        painter.rect_filled(piece, 3.0, TRACK());
        let filled = if i < done {
            1.0
        } else if i == done {
            now_at.unwrap_or(0.0)
        } else {
            0.0
        };
        left += part * f64::from(1.0 - filled);
        if filled > 0.0 {
            painter.rect_filled(Rect::from_min_size(piece.min, vec2(piece.width() * filled, piece.height())), 3.0, color);
        }
        x += width;
    }
    let y = bar.bottom() + 13.0;
    let words = format!("Test {} of {}, about {} left", (done + 1).min(pieces.len()), pieces.len(), fmt_duration(left.max(1.0)));
    let end = painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, words, FontId::proportional(11.5), TEXT()).right();
    let facts = run.live.values.iter().map(|(name, value)| format!("{name} {value}")).collect::<Vec<_>>().join("   ");
    let (facts, font) = fit_text(painter, &facts, 11.0, 9.5, rect.right() - end - 24.0, MUTED());
    painter.text(pos2(rect.right(), y), Align2::RIGHT_CENTER, facts, font, MUTED());
}

/// The tests one below the other with their results, and how the hardware is doing.
fn beside(ui: &mut Ui, cx: &TabCtx, rect: Rect, run: &Run) {
    let facts = if run.running { hardware(cx, run) } else { Vec::new() };
    let facts_h = if facts.is_empty() { 0.0 } else { 30.0 + facts.len() as f32 * 19.0 };
    let mut list = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - facts_h));
    let painter = ui.painter();
    let cards = run.plan.iter().any(|t| t.kind() == Kind::Gpu) && run.adapters.len() > 1;
    if cards {
        // two numbers in a line: which card is which
        let names: Vec<String> = run.adapters.iter().map(|name| crate::tabs::short_gpu_name(name)).collect();
        let (names, font) = fit_text(painter, &names.join(" / "), 10.5, 8.5, list.width() - 12.0, MUTED());
        painter.text(pos2(list.right() - 8.0, list.top() + 7.0), Align2::RIGHT_CENTER, names, font, MUTED());
        list.min.y += 20.0;
    }
    let row = (list.height() / run.plan.len().max(1) as f32).clamp(14.0, 32.0);
    let size = (row * 0.45).clamp(9.0, 12.5);
    for (i, test) in run.plan.iter().enumerate() {
        let y = list.top() + (i as f32 + 0.5) * row;
        if y > list.bottom() {
            break;
        }
        let color = section_color(test.kind());
        let now = run.running && run.live.test == Some(*test);
        let results = run.words(*test);
        let line = Rect::from_min_max(pos2(list.left(), y - row / 2.0 + 1.0), pos2(list.right(), y + row / 2.0 - 1.0));
        if now {
            painter.rect_filled(line, 6.0, color.gamma_multiply(0.16));
        }
        let mark = Rect::from_center_size(pos2(list.left() + 12.0, y), Vec2::splat(size));
        if now {
            let turn = ui.input(|i| i.time) as f32 * 4.0;
            let arc: Vec<egui::Pos2> = (0..=10).map(|k| mark.center() + egui::Vec2::angled(turn + k as f32 * 0.42) * (size * 0.5)).collect();
            painter.add(egui::Shape::line(arc, Stroke::new(1.8_f32, color)));
        } else if results.is_empty() {
            painter.circle_stroke(mark.center(), size * 0.32, stroke(1.0, DIM()));
        } else if run.running && cards && test.kind() == Kind::Gpu && results.len() < run.adapters.len() {
            // the other card is still to come
            painter.circle_stroke(mark.center(), size * 0.36, stroke(1.0, color));
            painter.circle_filled(mark.center(), size * 0.17, color);
        } else {
            icons::draw(painter, mark, Icon::Check, color);
        }
        let name = capital(test.scene().map_or(test.label(), |scene| scene.title));
        let ink = if now || !results.is_empty() { TEXT() } else { MUTED() };
        let end = painter.text(pos2(list.left() + 26.0, y), Align2::LEFT_CENTER, name, FontId::proportional(size), ink).right();
        let words = short_pair(&results);
        let (words, font) = fit_mono(painter, &words, size, size * 0.72, list.right() - 8.0 - end - 10.0, color);
        painter.text(pos2(list.right() - 8.0, y), Align2::RIGHT_CENTER, words, font, color);
    }
    if facts.is_empty() {
        return;
    }
    let top = rect.bottom() - facts_h + 14.0;
    painter.hline(rect.x_range(), top, stroke(1.0, CARD_BORDER()));
    for (i, (name, value, color)) in facts.iter().enumerate() {
        let y = top + 16.0 + i as f32 * 19.0;
        painter.text(pos2(rect.left() + 4.0, y), Align2::LEFT_CENTER, name, FontId::proportional(11.0), MUTED());
        painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, value, FontId::monospace(11.5), *color);
    }
}

/// "182 fps" and "44 fps" become "182 / 44 fps".
fn short_pair(words: &[String]) -> String {
    let unit = |w: &str| w.split_once(' ').map(|(_, unit)| unit.to_owned());
    match words {
        [first, .., last] if words.iter().all(|w| unit(w).is_some() && unit(w) == unit(last)) => {
            let numbers: Vec<&str> = words.iter().filter_map(|w| w.split_once(' ')).map(|(number, _)| number).collect();
            format!("{} {}", numbers.join(" / "), unit(first).unwrap_or_default())
        }
        _ => words.join(" / "),
    }
}

/// Load, clock, heat and power of what is being tested.
fn hardware(cx: &TabCtx, run: &Run) -> Vec<(&'static str, String, Color32)> {
    let snap = cx.snap;
    let mut out = Vec::new();
    let gpu = snap.gpus.iter().find(|g| g.name == run.live.text).filter(|_| run.live.kind == Some(Kind::Gpu));
    if let Some(gpu) = gpu {
        out.push(("Graphics card", crate::tabs::gpu_load(gpu).map_or_else(dash, |v| format!("{v:.0} %")), TEXT()));
        let more = gpu.nvml.as_ref();
        out.extend(more.and_then(|n| n.clk_graphics).map(|v| ("Clock", format!("{} MHz", group_thousands(u64::from(v))), TEXT())));
        out.extend(crate::tabs::gpu_temp(gpu).map(|v| ("Temperature", fmt_temp(v, 0), temp_color(v, 90.0))));
        out.extend(more.and_then(|n| n.power_w).map(|v| ("Power", format!("{v:.0} W"), TEXT())));
    }
    out.extend(crate::tabs::cpu_load(snap).map(|v| ("Processor", format!("{v:.0} %"), TEXT())));
    if gpu.is_none() {
        out.extend(snap.cpu.freq_mhz.map(|v| ("Clock", format!("{} MHz", group_thousands(v as u64)), TEXT())));
    }
    out.extend(snap.cpu.temp_c.map(|v| (if gpu.is_some() { "Processor heat" } else { "Temperature" }, fmt_temp(v, 0), temp_color(v, 100.0))));
    out
}
