//! Reliability tab. The time line: every crash, cut-off, driver reset, hardware error and failed
//! update of the last 30 days with the load and the heat around it, what it means and what helps.
//! The second page: how battery, drives and cooling age, how fast the drives fill up, and the
//! weekly report. Nothing of this is read before the tab is opened.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::alerts::Level;
use crate::chart;
use crate::engine;
use crate::health::{self, Battery, Drive, Heat, Trends, Volume};
use crate::history::{self, Point};
use crate::icons::Icon;
use crate::longterm::Table;
use crate::plot::{Across, Line, Plot};
use crate::reliability::{self, Group, Incident, Lane, Report};
use crate::sampler::Shared;
use crate::shell::notice;
use crate::sources::win;
use crate::tabs::{self, TabCtx, TabState};
use crate::tabs_alerts::level_color;
use crate::theme::*;
use crate::when;
use crate::widgets::*;
use crate::{tabs_starts, zoom};

const DAY_S: f64 = 86_400.0;
const RANGES: [(&str, f64); 3] = [("24 hours", 1.0), ("7 days", 7.0), ("30 days", 30.0)];
const ROW_H: f32 = 40.0;
/// Rows of the list where the page scrolls, before "Show all".
const FIRST_ROWS: usize = 8;
const LANE_H: f32 = 20.0;
/// Room for the names in front of the lanes.
const NAMES_W: f32 = 78.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Filter {
    Trouble,
    Only(Lane),
    /// Also starts, shutdowns and installed updates.
    Everything,
}

impl Filter {
    fn shows(self, i: &Incident) -> bool {
        match self {
            Filter::Trouble => !i.ordinary,
            Filter::Only(lane) => !i.ordinary && i.lane == lane,
            Filter::Everything => true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Events,
    Health,
    Starts,
}

/// What is open in the tab.
pub struct View {
    log: reliability::Hub,
    health: health::Hub,
    page: Page,
    starts: tabs_starts::View,
    days: f64,
    filter: Filter,
    /// Time and kind of the open event; its place changes when the log is read again.
    open: Option<(f64, Lane)>,
    all_rows: bool,
    rows: Vec<Group>,
    /// The report and the filter `rows` was made for.
    rows_of: Option<(f64, Filter)>,
    curves: Curves,
    moment: Moment,
    copied: f64,
    /// Newest weekly report, and when the folder was looked at.
    newest: (Option<(PathBuf, f64)>, f64),
}

impl Default for View {
    fn default() -> Self {
        View {
            log: Default::default(),
            health: Default::default(),
            page: Page::Events,
            starts: Default::default(),
            days: 30.0,
            filter: Filter::Trouble,
            open: None,
            all_rows: false,
            rows: Vec::new(),
            rows_of: None,
            curves: Curves::default(),
            moment: Moment::default(),
            copied: f64::NEG_INFINITY,
            newest: (None, f64::NEG_INFINITY),
        }
    }
}

pub fn reliability_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut view = std::mem::take(&mut state.reliability);
    reliability::keep_fresh(&view.log, ui.ctx(), cx.utc_offset);
    if view.page == Page::Starts {
        view.starts.follow(ui.ctx());
    }
    let (report, reading) = view.log.lock().map(|st| (st.report.clone(), st.reading)).unwrap_or_default();
    if let Some(report) = &report {
        view.follow(report);
    }

    card(ui, |ui| hero(ui, cx, report.as_deref(), reading, &mut view));
    ui.add_space(10.0);
    match (view.page, &report) {
        (Page::Health, _) => health_page(ui, cx, state, &mut view),
        (Page::Starts, _) => tabs_starts::page(ui, cx, state, &mut view.starts),
        (Page::Events, Some(report)) => time_line_page(ui, cx, report, &mut view),
        (Page::Events, None) => {}
    }
    state.reliability = view;
}

impl View {
    /// Opens the page of this name ("health", "starts" or "events").
    pub fn show(&mut self, page: &str) {
        self.page = match page {
            "health" => Page::Health,
            "starts" => Page::Starts,
            _ => Page::Events,
        };
    }

    /// What Windows' log says; empty until somebody asks for it with `reliability::keep_fresh`.
    pub fn log(&self) -> &reliability::Hub {
        &self.log
    }

    /// Opens the time line at one event.
    pub fn open_event(&mut self, event: &Incident, now: f64) {
        self.page = Page::Events;
        self.days = RANGES.iter().map(|(_, days)| *days).find(|days| now - event.t < days * DAY_S).unwrap_or(reliability::DAYS);
        self.filter = if event.ordinary { Filter::Everything } else { Filter::Trouble };
        self.open = Some((event.t, event.lane));
        self.rows_of = None;
    }

    /// Makes the rows of the list and opens an event when none is.
    fn follow(&mut self, report: &Report) {
        if self.rows_of == Some((report.read_at, self.filter)) {
            return;
        }
        self.rows_of = Some((report.read_at, self.filter));
        self.rows = reliability::groups(&report.incidents, |i| self.filter.shows(i));
        let listed = self.place(report).is_some_and(|at| self.rows.iter().any(|g| g.members.contains(&at)));
        if !listed {
            let first = match self.filter {
                Filter::Trouble => report.last_trouble().or(report.incidents.iter().find(|i| !i.ordinary)),
                _ => self.rows.first().map(|g| &report.incidents[g.members[0]]),
            };
            self.open = first.map(|i| (i.t, i.lane));
        }
    }

    /// Where the open event is in the report.
    fn place(&self, report: &Report) -> Option<usize> {
        let (t, lane) = self.open?;
        report.incidents.iter().position(|i| i.t == t && i.lane == lane)
    }
}

// ---- the band at the top ------------------------------------------------------------------

fn hero(ui: &mut Ui, cx: &TabCtx, report: Option<&Report>, reading: bool, view: &mut View) {
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    let last = report.and_then(|r| r.last_trouble());
    let since = report.map(|r| r.since.max(now - reliability::DAYS * DAY_S)).unwrap_or(now);
    let calm = (now - last.map(|i| i.t).unwrap_or(since)).max(0.0) / DAY_S;
    let (color, verdict) = match report {
        None => (accent(), "reading Windows' log"),
        Some(_) if calm >= 7.0 => (GREEN, "steady"),
        Some(_) if calm >= 2.0 => (BLUE, "calm again"),
        Some(_) => (AMBER, "trouble lately"),
    };
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let (value, caption) = match report {
                None => ("…".to_owned(), ""),
                Some(_) if calm < 1.0 => (format!("{:.0} h", (calm * 24.0).floor()), "calm"),
                Some(_) => (format!("{:.0}", calm.floor()), if calm < 2.0 { "day calm" } else { "days calm" }),
            };
            let share = tabs::anim(ui, Id::new("days_calm"), (calm / reliability::DAYS) as f32);
            progress_ring(ui, 84.0, share.max(0.03), color, &value, caption);
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 96.0;
            let of_starts = if view.page == Page::Starts { view.starts.tiles() } else { Vec::new() };
            let wide = ui.available_width() > 860.0 && (report.is_some() || !of_starts.is_empty());
            let text_w = if wide { ui.available_width() - 4.0 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Reliability").size(18.0).strong().color(TEXT()));
                        status_pill(ui, verdict, color, report.is_none());
                    });
                    let words = if view.page == Page::Starts { view.starts.sentence(now, offset) } else { sentence(report, last, now, offset) };
                    ui.add(egui::Label::new(RichText::new(words).size(11.5).color(MUTED())).wrap());
                });
                if wide && !of_starts.is_empty() {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (value, caption, color, tip) in &of_starts {
                        number_tile(ui, TILE, value, caption, *color).on_hover_text(tip);
                    }
                } else if let Some(report) = report.filter(|_| wide) {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let count = |lane: Lane, serious: bool| -> u32 {
                        report.incidents.iter().filter(|i| i.lane == lane && !i.ordinary && (!serious || i.level == Level::Bad)).map(|i| i.times).sum()
                    };
                    let tiles = [
                        (count(Lane::Windows, true), "crashes, cut-offs", RED, "Blue screens, and times the PC went off without shutting down."),
                        (count(Lane::Graphics, false), "graphics errors", AMBER, "Errors and resets of the graphics driver. CUDA programs that stop by themselves are often in here too."),
                        (count(Lane::Memory, false), "memory full", AMBER, "Times Windows ran out of memory it can promise to programs."),
                        (count(Lane::Programs, false), "program crashes", AMBER, "Programs that crashed or no longer answered."),
                    ];
                    for (n, caption, color, tip) in tiles {
                        number_tile(ui, TILE, &n.to_string(), caption, if n == 0 { GREEN } else { color }).on_hover_text(format!("{tip} In the last 30 days."));
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (page, icon, name) in [(Page::Events, Icon::Clock, "Time line"), (Page::Health, Icon::Battery, "Wear and space"), (Page::Starts, Icon::Power, "Starts")] {
                    if pill_button(ui, Some(icon), name, view.page == page, accent()).clicked() {
                        view.page = page;
                    }
                }
                if let Some(report) = report.filter(|_| view.page == Page::Events) {
                    let read = ghost_button(ui, Some(Icon::Refresh), if reading { "Reading …" } else { "Read again" }, accent());
                    if read.on_hover_text(format!("Read {}. New trouble appears by itself.", when::ago(report.read_at, now))).clicked() {
                        reliability::refresh(&view.log, ui.ctx(), offset);
                    }
                }
            });
        });
    });
}

fn sentence(report: Option<&Report>, last: Option<&Incident>, now: f64, offset: i64) -> String {
    let Some(report) = report else {
        return "Pulse goes through what Windows wrote down in the last 30 days: crashes, driver resets, hardware errors, full memory and failed updates.".to_owned();
    };
    if let Some(error) = &report.error {
        return format!("Windows' event log could not be read: {error}");
    }
    let start = now - reliability::DAYS * DAY_S;
    let back = if report.since > start { format!("since {}, where the log of Windows begins", when::day(report.since, offset)) } else { "in the last 30 days".to_owned() };
    match last {
        Some(i) => format!("Last serious event: {}, {}. Everything here comes from the event log of Windows.", i.title, when::friendly(i.t, now, offset)),
        None => format!("No crash, no cut-off and no failing hardware {back}."),
    }
}

// ---- the time line --------------------------------------------------------------------------

fn time_line_page(ui: &mut Ui, cx: &TabCtx, report: &Report, view: &mut View) {
    let columns = tabs::columns(cx, ui.available_width()).min(2);
    let fit = cx.fit.then(|| ui.available_height());
    view.curves.keep_fresh(view.days, cx.snap.t_unix, cx.shared);
    let place = view.place(report);
    if let Some(i) = place.map(|at| &report.incidents[at]).filter(|i| view.moment.of != Some(i.t)) {
        view.moment = Moment::read(i.t, cx.snap.t_unix, cx.shared);
    }
    let mut flow = Flow::with_fit(ui, columns, fit, 35);
    flow.card_pinned(false, |ui| time_line(ui, cx, report, view));
    flow.card_pinned(false, |ui| event_list(ui, cx, report, view));
    flow.card_pinned(true, |ui| match place {
        Some(at) => details(ui, cx, report, at, view),
        None => {
            section_icon(ui, Icon::Shield, "WHAT IT MEANS", None);
            notice(ui, Icon::Check, GREEN, "Nothing to explain: Windows wrote down no trouble. What happens from now on appears here by itself.");
        }
    });
}

/// GPU load, heat and memory under the lanes.
#[derive(Default)]
struct Curves {
    days: f64,
    read_at: f64,
    lines: Vec<Line>,
}

/// Averages over steps of `step` seconds; where Pulse was not running the line has a gap.
fn even(points: &[Point], step: f64) -> Vec<(f64, f64)> {
    let mut steps: Vec<(f64, f64, f64)> = Vec::new();
    for p in points.iter().filter(|p| p.avg.is_finite()) {
        let t = ((p.t / step).floor() + 0.5) * step;
        match steps.last_mut() {
            Some(last) if last.0 == t => {
                last.1 += p.avg as f64;
                last.2 += 1.0;
                continue;
            }
            Some(last) if t - last.0 > step * 1.5 => {
                let gap = last.0 + step;
                steps.push((gap, f64::NAN, 1.0));
            }
            _ => {}
        }
        steps.push((t, p.avg as f64, 1.0));
    }
    steps.into_iter().map(|(t, sum, n)| (t, sum / n)).collect()
}

/// A temperature line in the unit of the settings, drawn against a fixed top.
fn heat_line(name: &str, points: Vec<(f64, f64)>) -> Line {
    if fahrenheit() {
        Line::new(name, ORANGE, points.into_iter().map(|(t, c)| (t, c * 1.8 + 32.0)).collect(), "°F").decimals(0).own_top(212.0)
    } else {
        Line::new(name, ORANGE, points, "°C").decimals(0).own_top(100.0)
    }
}

impl Curves {
    fn keep_fresh(&mut self, days: f64, now: f64, shared: &Mutex<Shared>) {
        let every = if days <= 1.0 { 60.0 } else { 600.0 };
        if self.days == days && now - self.read_at < every {
            return;
        }
        (self.days, self.read_at) = (days, now);
        let from = now - days * DAY_S;
        let step = (days * DAY_S / 360.0).max(240.0);
        let mut lines: Vec<Line> = Vec::new();
        let mut add = |of: &dyn Fn(&str) -> Vec<Point>| {
            // the graphics card when it can be measured, else the processor
            let first = |keys: [&str; 2]| keys.iter().map(|k| (k.starts_with("gpu"), even(&of(k), step))).find(|(_, points)| !points.is_empty());
            if let Some((gpu, points)) = first(["gpu0.load", "cpu.util"]) {
                lines.push(Line::new(if gpu { "GPU load" } else { "CPU load" }, GREEN, points, "%").decimals(0).area());
            }
            if let Some((gpu, points)) = first(["gpu0.temp", "cpu.temp"]) {
                lines.push(heat_line(if gpu { "GPU heat" } else { "CPU heat" }, points));
            }
            let memory = even(&of("mem.pct"), step);
            if !memory.is_empty() {
                lines.push(Line::new("Memory", PURPLE, memory, "%").decimals(0));
            }
        };
        if days <= 1.0 {
            if let Ok(shared) = shared.lock() {
                let level = shared.history.level_for_range(DAY_S);
                add(&|key| history::metric_index(key).map(|m| shared.history.series(m, level, from, now)).unwrap_or_default());
            }
        } else if let Some(table) = Table::read(from, now) {
            add(&|key| table.values(key));
        }
        self.lines = lines;
    }
}

/// Events so close together that they share one dot.
struct Dot {
    lane: usize,
    x: f32,
    level: Level,
    count: u32,
    /// The newest of them and how many entries it stands for.
    newest: usize,
    entries: usize,
    ordinary: bool,
}

pub(crate) fn severity(level: Level) -> u8 {
    match level {
        Level::Good => 0,
        Level::Info => 1,
        Level::Warn => 2,
        Level::Bad => 3,
    }
}

fn time_line(ui: &mut Ui, cx: &TabCtx, report: &Report, view: &mut View) {
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    section_icon(ui, Icon::Clock, "TIME LINE", Some("one dot per event, a click opens it"));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for (name, days) in RANGES {
            if pill_button(ui, None, name, view.days == days, accent()).clicked() {
                view.days = days;
            }
        }
        if ui.available_width() > 150.0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (name, color) in [("asleep", asleep_color()), ("off", off_color())] {
                    ui.label(RichText::new(name).size(10.0).color(DIM()));
                    let (swatch, _) = ui.allocate_exact_size(vec2(14.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(swatch, 3.0, color);
                    ui.painter().rect_stroke(swatch, 3.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
                }
            });
        }
    });
    ui.add_space(2.0);

    let from = now - view.days * DAY_S;
    let lanes_h = LANE_H * Lane::ALL.len() as f32;
    let (lanes, response) = ui.allocate_exact_size(vec2(ui.available_width(), lanes_h), Sense::click());
    let open = view.place(report).map(|at| &report.incidents[at]);

    // the graph below gives the place of the time axis, the lanes follow it
    let height = fill_height(ui, 104.0, 240.0).max(84.0);
    let mut area = Rect::NOTHING;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (names, _) = ui.allocate_exact_size(vec2(NAMES_W - 8.0, height), Sense::hover());
        for (i, line) in view.curves.lines.iter().enumerate() {
            let y = names.top() + 18.0 + i as f32 * 17.0;
            ui.painter().circle_filled(pos2(names.left() + 5.0, y), 3.5, line.color);
            ui.painter().text(pos2(names.left() + 13.0, y), Align2::LEFT_CENTER, &line.name, FontId::proportional(10.5), MUTED());
        }
        let marks = open.map(|i| (i.t, level_color(i.level), i.title.clone())).into_iter().collect();
        let plot = Plot { across: Across::Time { utc_offset: offset }, height, range: Some((0.0, 100.0)), x_range: Some((from, now)), marks, legend: false, ..Default::default() };
        area = plot.show(ui, Id::new("reliability_curves"), &view.curves.lines);
        if view.curves.lines.is_empty() {
            let text = "Pulse has no readings from this time yet";
            ui.painter().text(area.center(), Align2::CENTER_CENTER, text, FontId::proportional(10.5), DIM());
        }
    });

    let painter = ui.painter_at(lanes);
    let (left, right) = (area.left(), area.right());
    let x_of = |t: f64| left + ((t - from) / (now - from)) as f32 * (right - left);
    painter.rect_filled(Rect::from_min_max(pos2(left - 8.0, lanes.top()), lanes.max), 6.0, chart_bg());
    for (x, _) in chart::time_ticks(from, now, offset, right - left) {
        painter.vline(x_of(x), lanes.y_range(), stroke(1.0, grid_color()));
    }
    for away in report.away.iter().filter(|a| a.to > from) {
        let (a, b) = (x_of(away.from.max(from)), x_of(away.to.min(now)));
        let color = if away.asleep { asleep_color() } else { off_color() };
        painter.rect_filled(Rect::from_x_y_ranges(a..=b.max(a + 1.0), lanes.y_range()), 0.0, color);
    }
    if let Some(i) = open.filter(|i| i.t >= from) {
        painter.vline(x_of(i.t), lanes.y_range(), stroke(1.2, level_color(i.level).gamma_multiply(0.8)));
    }

    let mut dots: Vec<Dot> = Vec::new();
    for (lane, kind) in Lane::ALL.iter().enumerate() {
        let y = lanes.top() + (lane as f32 + 0.5) * LANE_H;
        let mut total = 0;
        let first = dots.len();
        for (at, i) in report.incidents.iter().enumerate().filter(|(_, i)| i.lane == *kind && i.t >= from) {
            total += if i.ordinary { 0 } else { i.times };
            let x = x_of(i.t);
            match dots[first..].last_mut().filter(|d| (d.x - x).abs() < 5.0 && d.ordinary == i.ordinary) {
                Some(d) => {
                    d.count += i.times;
                    d.entries += 1;
                    if severity(i.level) > severity(d.level) {
                        (d.level, d.newest) = (i.level, at);
                    }
                }
                None => dots.push(Dot { lane, x, level: i.level, count: i.times, newest: at, entries: 1, ordinary: i.ordinary }),
            }
        }
        let ink = if total > 0 { TEXT() } else { DIM() };
        painter.text(pos2(lanes.left() + 2.0, y), Align2::LEFT_CENTER, kind.label(), FontId::proportional(10.5), ink);
        if total > 0 {
            painter.text(pos2(left - 14.0, y), Align2::RIGHT_CENTER, total.to_string(), FontId::monospace(9.5), MUTED());
        }
        if lane > 0 {
            painter.hline(left - 8.0..=lanes.right(), lanes.top() + lane as f32 * LANE_H, stroke(1.0, grid_color()));
        }
    }

    let pointer = response.hover_pos();
    let near = pointer.and_then(|p| {
        let lane = ((p.y - lanes.top()) / LANE_H) as usize;
        let close = dots.iter().enumerate().filter(|(_, d)| d.lane == lane && (d.x - p.x).abs() < 9.0);
        close.min_by(|a, b| (a.1.x - p.x).abs().total_cmp(&(b.1.x - p.x).abs())).map(|(k, _)| k)
    });
    for (k, d) in dots.iter().enumerate() {
        let at = pos2(d.x, lanes.top() + (d.lane as f32 + 0.5) * LANE_H);
        let color = if d.ordinary { MUTED().gamma_multiply(0.7) } else { level_color(d.level) };
        let size = if d.ordinary { 2.2 } else { 3.4 + (d.count as f32).ln().min(3.4) * 0.8 };
        if near == Some(k) {
            painter.circle_filled(at, size + 4.0, color.gamma_multiply(0.3));
        }
        painter.circle_filled(at, size, color);
    }

    if let Some(d) = near.map(|k| &dots[k]) {
        let i = &report.incidents[d.newest];
        if response.clicked() {
            view.open = Some((i.t, i.lane));
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| event_tip(ui, i, d.count, d.entries, now, offset));
    } else if let Some(p) = pointer.filter(|p| p.x >= left && p.x <= right) {
        let t = from + ((p.x - left) / (right - left)) as f64 * (now - from);
        let text = match report.away.iter().find(|a| (a.from..=a.to).contains(&t)) {
            Some(a) => {
                let state = if a.asleep { "Asleep" } else { "Off" };
                format!("{state} for {}, from {} to {}", fmt_duration(a.to - a.from), when::friendly(a.from, now, offset), when::friendly(a.to, now, offset))
            }
            None => when::friendly(t, now, offset),
        };
        response.on_hover_text_at_pointer(text);
    }
}

/// Hover text of a dot that stands for `count` events in `entries` lines of the log.
pub(crate) fn event_tip(ui: &mut Ui, i: &Incident, count: u32, entries: usize, now: f64, offset: i64) {
    ui.set_max_width(320.0);
    ui.label(RichText::new(&i.title).size(12.0).strong().color(level_color(i.level)));
    ui.label(RichText::new(when::friendly(i.t, now, offset)).size(10.5).color(MUTED()));
    ui.label(RichText::new(&i.what).size(11.0).color(TEXT()));
    if count > 1 {
        let text = if entries > 1 { format!("{count} events close together") } else { format!("{count} times in a row") };
        ui.label(RichText::new(text).size(10.5).color(MUTED()));
    }
}

pub(crate) fn asleep_color() -> Color32 {
    BLUE.gamma_multiply(if dark() { 0.13 } else { 0.10 })
}

pub(crate) fn off_color() -> Color32 {
    MUTED().gamma_multiply(if dark() { 0.28 } else { 0.24 })
}

// ---- the list ---------------------------------------------------------------------------------

fn event_list(ui: &mut Ui, cx: &TabCtx, report: &Report, view: &mut View) {
    section_icon(ui, Icon::List, "EVENTS", Some("last 30 days, newest first"));
    let count = |filter: Filter| -> u32 { report.incidents.iter().filter(|i| filter.shows(i)).map(|i| i.times).sum() };
    let kinds = std::iter::once((Filter::Trouble, "Trouble")).chain(Lane::ALL.iter().map(|l| (Filter::Only(*l), l.label()))).chain([(Filter::Everything, "Everything")]);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for (filter, name) in kinds {
            let n = count(filter);
            if n == 0 && matches!(filter, Filter::Only(_)) {
                continue;
            }
            let response = pill_button(ui, None, &format!("{name} {n}"), view.filter == filter, accent());
            let tip = match filter {
                Filter::Trouble => "Everything that went wrong",
                Filter::Everything => "Also starts, shutdowns and installed updates",
                Filter::Only(_) => "",
            };
            let response = if tip.is_empty() { response } else { response.on_hover_text(tip) };
            if response.clicked() {
                view.filter = filter;
                view.all_rows = false;
            }
        }
    });
    if view.rows.is_empty() {
        ui.add_space(2.0);
        notice(ui, Icon::Check, GREEN, "Nothing. Windows wrote down no trouble of this kind.");
        return;
    }
    let open = view.place(report);
    let mut chosen = None;
    let mut row = |ui: &mut Ui, group: &Group| {
        let selected = open.is_some_and(|at| group.members.contains(&at));
        let response = event_row(ui, report, group, selected, cx);
        zoom::pass(&response);
        if response.clicked() {
            chosen = Some(group.members[0]);
        }
    };
    ui.spacing_mut().item_spacing.y = 4.0;
    if cx.fit || zoom::in_sheet() {
        let all = view.rows.len() as f32 * (ROW_H + 4.0);
        let height = zoom::list_height(ui, all.min(170.0), all.max(170.0));
        zoom::rows(ui, "event_rows", ROW_H, view.rows.len(), height, 440.0, |ui, range| {
            for group in view.rows.iter().take(range.end).skip(range.start) {
                row(ui, group);
            }
        });
    } else {
        for group in view.rows.iter().take(if view.all_rows { usize::MAX } else { FIRST_ROWS }) {
            row(ui, group);
        }
        if view.rows.len() > FIRST_ROWS {
            let text = if view.all_rows { "Show fewer".to_owned() } else { format!("Show all {}", view.rows.len()) };
            if ghost_button(ui, Some(Icon::List), &text, accent()).clicked() {
                view.all_rows = !view.all_rows;
            }
        }
    }
    if let Some(i) = chosen.map(|at| &report.incidents[at]) {
        view.open = Some((i.t, i.lane));
    }
}

fn event_row(ui: &mut Ui, report: &Report, group: &Group, selected: bool, cx: &TabCtx) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let i = &report.incidents[group.members[0]];
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let color = if i.ordinary { MUTED() } else { level_color(i.level) };
    let near = response.hovered() || response.has_focus();
    painter.rect_filled(rect, 7.0, if selected { accent().gamma_multiply(0.14) } else if near { HOVER() } else { faint(4) });
    if selected {
        painter.rect_stroke(rect, 7.0, stroke(1.0, accent().gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    painter.rect_filled(Rect::from_min_size(rect.min + vec2(5.0, 8.0), vec2(3.0, rect.height() - 16.0)), 1.5, color);
    let (left, right) = (rect.left() + 16.0, rect.right() - 10.0);
    let (first, second) = (rect.top() + 13.0, rect.top() + 28.5);
    let when = painter.layout_no_wrap(when::friendly(i.t, cx.snap.t_unix, cx.utc_offset), FontId::proportional(10.0), DIM());
    let mut end = right - when.size().x;
    painter.galley(pos2(end, first - when.size().y / 2.0), when, DIM());
    if group.count > 1 {
        let times = painter.layout_no_wrap(format!("{} times", group.count), FontId::proportional(10.0), color);
        let pill = Rect::from_min_size(pos2(end - times.size().x - 22.0, first - 7.5), vec2(times.size().x + 14.0, 15.0));
        painter.rect_filled(pill, 7.5, color.gamma_multiply(0.15));
        painter.galley(pos2(pill.left() + 7.0, first - times.size().y / 2.0), times, color);
        end = pill.left();
    }
    let (title, font) = fit_text(painter, &i.title, 12.5, 10.5, (end - 10.0 - left).max(30.0), TEXT());
    painter.text(pos2(left, first), Align2::LEFT_CENTER, title, font, TEXT());
    let (text, font) = fit_text(painter, &format!("{}: {}", i.lane.label(), i.what), 10.5, 9.5, right - left, MUTED());
    painter.text(pos2(left, second), Align2::LEFT_CENTER, text, font, MUTED());
    named(response, &i.title).on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ---- one event --------------------------------------------------------------------------------

/// What Pulse measured around an event.
#[derive(Default)]
struct Moment {
    of: Option<f64>,
    lines: Vec<Line>,
    range: (f64, f64),
    /// The last readings before it: value, name and colour.
    last: Vec<(String, &'static str, Color32, String)>,
    /// Averages of ten minutes instead of single readings.
    coarse: bool,
}

impl Moment {
    fn read(t: f64, now: f64, shared: &Mutex<Shared>) -> Moment {
        const KEYS: [&str; 7] = ["gpu0.load", "gpu0.temp", "gpu0.power", "cpu.util", "cpu.temp", "mem.pct", "mem.commit_pct"];
        let coarse = now - t > 0.97 * DAY_S;
        let around = if coarse { 3.0 * 3600.0 } else { 900.0 };
        let (from, to) = (t - around, (t + around).min(now));
        let series: Vec<Vec<Point>> = if coarse {
            let table = Table::read(from, to);
            KEYS.iter().map(|key| table.as_ref().map(|t| t.values(key)).unwrap_or_default()).collect()
        } else {
            let Ok(shared) = shared.lock() else { return Moment::default() };
            let level = shared.history.level_for_range(now - t + around);
            KEYS.iter().map(|key| history::metric_index(key).map(|m| shared.history.series(m, level, from, to)).unwrap_or_default()).collect()
        };
        let reach = if coarse { 1200.0 } else { 150.0 };
        let before = |k: usize| series[k].iter().rev().find(|p| p.t <= t + 1.0 && p.t >= t - reach && p.avg.is_finite());
        let share = |p: &Point| format!("{:.0} %", p.avg);
        let heat = |p: &Point| fmt_temp(p.max, 0);
        let watts = |p: &Point| format!("{:.0} W", p.avg);
        let rows: [(usize, &'static str, &dyn Fn(&Point) -> String, &dyn Fn(f32) -> Color32, &str); 7] = [
            (0, "GPU load", &share, &|_| GREEN, "How busy the graphics card was."),
            (1, "GPU heat", &heat, &|v| temp_color(v, 87.0), "Temperature of the graphics card."),
            (2, "GPU power", &watts, &|_| AMBER, "Power the graphics card took."),
            (3, "CPU load", &share, &|_| BLUE, "How busy the processor was."),
            (4, "CPU heat", &heat, &|v| temp_color(v, 95.0), "Temperature of the processor."),
            (5, "memory", &share, &|v| if v > 90.0 { RED } else { PURPLE }, "Share of the memory in use."),
            (6, "promised", &share, &|v| if v > 90.0 { RED } else { TEAL }, "Memory promised to programs, as a share of what Windows can give. At 100 % programs fail."),
        ];
        let last = rows.iter().filter_map(|(k, name, write, color, tip)| before(*k).map(|p| (write(p), *name, color(p.max), (*tip).to_owned()))).collect();
        let step = if coarse { 600.0 } else { 10.0 };
        let mut lines = Vec::new();
        for (k, name, color) in [(0, "GPU load", GREEN), (3, "CPU load", BLUE), (5, "Memory", PURPLE)] {
            let points = even(&series[k], step);
            if !points.is_empty() {
                let line = Line::new(name, color, points, "%").decimals(0);
                lines.push(if k == 0 { line.area() } else { line });
            }
        }
        for (k, name) in [(1, "GPU heat"), (4, "CPU heat")] {
            let points = even(&series[k], step);
            if !points.is_empty() {
                lines.push(heat_line(name, points));
                break;
            }
        }
        Moment { of: Some(t), lines, range: (from, to), last, coarse }
    }
}

fn details(ui: &mut Ui, cx: &TabCtx, report: &Report, at: usize, view: &mut View) {
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    let i = &report.incidents[at];
    section_icon(ui, Icon::Shield, "WHAT IT MEANS", Some(&when::date_time(i.t, offset)));
    let color = if i.ordinary { MUTED() } else { level_color(i.level) };
    ui.horizontal(|ui| {
        let (shown, font) = fit_text(ui.painter(), &i.title, 16.0, 12.0, (ui.available_width() - 90.0).max(60.0), TEXT());
        ui.label(RichText::new(shown).font(font).strong().color(TEXT())).on_hover_text(&i.title);
        status_pill(ui, i.lane.label(), color, false);
    });
    ui.spacing_mut().item_spacing.y = 5.0;
    ui.add(egui::Label::new(RichText::new(&i.what).size(11.5).color(TEXT())).wrap());
    if !i.advice.is_empty() {
        notice(ui, Icon::Bolt, accent(), &i.advice);
    }
    let mut facts = i.facts.clone();
    facts.insert(0, ("When", format!("{} ({})", when::friendly(i.t, now, offset), when::ago(i.t, now))));
    if i.times > 1 {
        facts.push(("How often", format!("{} times in a row", i.times)));
    }
    fact_rows(ui, &facts, 1, 96.0);
    ui.add_space(3.0);

    let words = i.entry.and_then(|entry| reliability::words(&view.log, ui.ctx(), entry)).filter(|w| !w.trim().is_empty());
    let words = words.map(|w| w.split_whitespace().collect::<Vec<_>>().join(" "));
    // what comes below the graph: Windows' sentence and the buttons
    let words_h = words.as_ref().map(|w| ui.painter().layout(w.clone(), FontId::proportional(10.5), MUTED(), ui.available_width()).size().y.min(120.0) + 22.0).unwrap_or(0.0);
    let below = words_h + 62.0;

    let moment = &view.moment;
    ui.label(RichText::new(if moment.coarse { "AROUND IT, IN AVERAGES OF TEN MINUTES" } else { "JUST BEFORE IT" }).size(9.5).color(accent()));
    if moment.last.is_empty() && moment.lines.is_empty() {
        ui.add(egui::Label::new(RichText::new("Pulse was not running at that moment, so it has no readings of it. While it runs, load, heat and memory before every event are kept, even when the power goes away.").size(11.0).color(MUTED())).wrap());
        // the card keeps its spare height at the end
        fill_height(ui, below, 4000.0);
    } else {
        number_tiles(ui, 74.0, &moment.last);
        let height = (fill_height(ui, 130.0 + below, 4000.0) - below).clamp(118.0, 322.0);
        let marks = vec![(i.t, level_color(i.level), i.title.clone())];
        let plot = Plot { across: Across::Time { utc_offset: offset }, height, range: Some((0.0, 100.0)), x_range: Some(moment.range), marks, ..Default::default() };
        plot.show(ui, Id::new("moment"), &moment.lines);
    }
    if let Some(words) = &words {
        ui.label(RichText::new("IN THE WORDS OF WINDOWS").size(9.5).color(accent()));
        ui.add(egui::Label::new(RichText::new(words).size(10.5).color(MUTED())).wrap());
    }
    ui.add_space(2.0);
    buttons(ui, cx, report, at, words.as_deref(), view);
}

fn buttons(ui: &mut Ui, cx: &TabCtx, report: &Report, at: usize, words: Option<&str>, view: &mut View) {
    let i = &report.incidents[at];
    let time = ui.input(|input| input.time);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        // step through the same trouble at other times
        if let Some(group) = view.rows.iter().find(|g| g.members.len() > 1 && g.members.contains(&at)) {
            let k = group.members.iter().position(|m| *m == at).unwrap_or(0);
            let mut go = None;
            if ghost_button(ui, None, "Older", if k + 1 < group.members.len() { accent() } else { DIM() }).clicked() {
                go = group.members.get(k + 1);
            }
            ui.label(RichText::new(format!("{} of {}", k + 1, group.members.len())).size(10.5).color(MUTED()));
            if ghost_button(ui, None, "Newer", if k > 0 { accent() } else { DIM() }).clicked() {
                go = k.checked_sub(1).and_then(|k| group.members.get(k));
            }
            if let Some(other) = go.map(|m| &report.incidents[*m]) {
                view.open = Some((other.t, other.lane));
            }
        }
        let copied = time - view.copied < 2.0;
        if ghost_button(ui, Some(if copied { Icon::Check } else { Icon::Doc }), if copied { "Copied" } else { "Copy" }, accent()).on_hover_text("Everything about this event as text").clicked() {
            ui.ctx().copy_text(as_text(i, words, &view.moment, cx.utc_offset));
            view.copied = time;
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(2100));
        }
        if !i.origin.is_empty() && ghost_button(ui, Some(Icon::Search), "Search the web", accent()).on_hover_text(search_words(i)).clicked() {
            win::search_web(&search_words(i));
        }
        if let Some(folder) = i.facts.iter().find(|(name, _)| *name == "Report").and_then(|(_, path)| std::path::Path::new(path).parent()) {
            if ghost_button(ui, Some(Icon::Folder), "Open the folder", accent()).on_hover_text("Where Windows put the report of this crash").clicked() {
                win::shell_open(&folder.display().to_string());
            }
        }
    });
}

/// What to type into a search engine: who reported it, the code and the name.
fn search_words(i: &Incident) -> String {
    let code = i.facts.iter().find(|(name, _)| *name == "Code").map(|(_, code)| code.as_str()).unwrap_or_default();
    [i.origin.as_str(), &i.title, code].iter().filter(|w| !w.is_empty()).cloned().collect::<Vec<_>>().join(" ")
}

fn as_text(i: &Incident, words: Option<&str>, moment: &Moment, offset: i64) -> String {
    let mut lines = vec![i.title.clone(), format!("{} ({}, {})", when::date_time(i.t, offset), i.lane.label(), i.origin), i.what.clone()];
    if !i.advice.is_empty() {
        lines.push(format!("What helps: {}", i.advice));
    }
    lines.extend(i.facts.iter().map(|(name, value)| format!("{name}: {value}")));
    if !moment.last.is_empty() {
        let readings: Vec<String> = moment.last.iter().map(|(value, name, ..)| format!("{name} {value}")).collect();
        lines.push(format!("Just before: {}", readings.join(", ")));
    }
    if let Some(words) = words {
        lines.push(format!("Windows: {words}"));
    }
    lines.join("\r\n")
}

// ---- wear and space -----------------------------------------------------------------------------

fn health_page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    if let Ok(shared) = cx.shared.lock() {
        health::keep_fresh(&view.health, ui.ctx(), &shared.latest, &shared.info, cx.utc_offset);
    }
    let trends = view.health.lock().ok().and_then(|st| st.trends.clone());
    let columns = tabs::columns(cx, ui.available_width()).min(3);
    let fit = cx.fit.then(|| ui.available_height());
    let mut flow = Flow::with_fit(ui, columns, fit, 36);
    let Some(trends) = trends else {
        flow.card(|ui| {
            section_icon(ui, Icon::Battery, "WEAR AND SPACE", None);
            notice(ui, Icon::Clock, accent(), "Reading Windows' battery report and the notes of Pulse …");
        });
        return;
    };
    if let Some(battery) = &trends.battery {
        flow.card(|ui| battery_card(ui, cx, battery));
    }
    if !trends.drives.is_empty() {
        flow.card(|ui| drives_card(ui, &trends.drives));
    }
    flow.card(|ui| space_card(ui, cx, &trends));
    flow.card(|ui| heat_card(ui, cx, &trends.heat));
    flow.card(|ui| report_card(ui, cx, state, view, &trends));
}

fn battery_card(ui: &mut Ui, cx: &TabCtx, b: &Battery) {
    let (level, words) = b.verdict();
    section_icon(ui, Icon::Battery, "BATTERY", Some(words));
    let color = level_color(level);
    let mut facts = vec![
        ("Full charge", format!("{:.1} Wh", b.full / 1000.0)),
        ("When new", format!("{:.1} Wh", b.design / 1000.0)),
        ("Charged", format!("{:.0} times", b.cycles)),
    ];
    match b.per_month {
        Some(m) if m > 0.05 => {
            facts.push(("Loses", format!("{m:.1} points a month")));
            let half = (b.pct() - 50.0) / m;
            if half > 0.0 && half < 60.0 {
                facts.push(("Down to half", format!("in about {half:.0} months")));
            }
        }
        Some(_) => facts.push(("Loses", "nothing measurable".to_owned())),
        None => {}
    }
    if b.cycles <= 0.0 {
        facts.retain(|(name, _)| *name != "Charged");
    }
    ui.horizontal(|ui| {
        progress_ring(ui, 88.0, (b.pct() / 100.0) as f32, color, &format!("{:.0} %", b.pct()), "of new");
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            fact_rows(ui, &facts, 1, 84.0);
        });
    });
    if b.points.len() >= 2 {
        ui.add_space(2.0);
        ui.label(RichText::new("CAPACITY, PERCENT OF NEW").size(9.5).color(accent()));
        let height = fill_height(ui, 110.0, 260.0);
        let low = b.points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let line = Line::new("Capacity", color, b.points.clone(), "%").decimals(0).area();
        let plot = Plot { across: Across::Time { utc_offset: cx.utc_offset }, height, range: Some(((low - 8.0).max(0.0), 100.0)), legend: false, ..Default::default() };
        plot.show(ui, Id::new("battery_wear"), &[line]);
    }
}

fn drives_card(ui: &mut Ui, drives: &[Drive]) {
    section_icon(ui, Icon::Disk, "DRIVES", Some("rated life used up"));
    for (k, d) in drives.iter().enumerate() {
        if k > 0 {
            ui.add_space(6.0);
        }
        let (level, words) = d.verdict();
        let color = level_color(level);
        ui.horizontal(|ui| {
            let (shown, font) = fit_text(ui.painter(), &d.now.model, 13.0, 10.5, (ui.available_width() - 130.0).max(60.0), TEXT());
            ui.label(RichText::new(shown).font(font).strong().color(TEXT())).on_hover_text(&d.now.model);
            status_pill(ui, words, color, false);
        });
        ui.horizontal(|ui| {
            let bar_w = (ui.available_width() - 52.0).max(40.0);
            mini_bar(ui, (d.now.wear / 100.0) as f32, color, bar_w, 8.0);
            ui.label(RichText::new(format!("{:.0} %", d.now.wear)).size(11.5).monospace().color(TEXT()));
        });
        let mut facts = vec![("Written", fmt_bytes(d.now.written as u64))];
        if let Some(pace) = d.per_day {
            facts.push(("Per day", fmt_bytes(pace as u64)));
        }
        facts.push(("Switched on", fmt_duration(d.now.hours * 3600.0)));
        if let Some(years) = d.years_left {
            facts.push(("Rated life", if years > 30.0 { "more than 30 years left".to_owned() } else { format!("about {years:.0} years left") }));
        }
        facts.push(("Spare blocks", format!("{:.0} %", d.now.spare)));
        facts.push(("Power cuts", format!("{:.0}", d.now.cut_off)));
        facts.push(("Unreadable", format!("{:.0} blocks", d.now.damaged)));
        fact_rows(ui, &facts, if ui.available_width() > 360.0 { 2 } else { 1 }, 84.0);
    }
    small(ui, "Power cuts count how often the power went away while the drive was at work. The rated life is what the maker promises; most drives last longer.");
}

fn space_card(ui: &mut Ui, cx: &TabCtx, trends: &Trends) {
    section_icon(ui, Icon::Calendar, "WHEN IS IT FULL", Some("at the pace so far"));
    space_rows(ui, &trends.volumes, trends.notes, cx.utc_offset, true);
}

/// The drives, how full they are and when they will be; with `plot` also how the free room changed.
pub(crate) fn space_rows(ui: &mut Ui, volumes: &[Volume], notes: usize, utc_offset: i64, plot: bool) {
    for v in volumes {
        volume_row(ui, v);
        ui.add_space(4.0);
    }
    if volumes.iter().all(|v| v.loses.is_none()) {
        small(ui, &match 3usize.saturating_sub(notes) {
            0 | 1 => "The first forecast comes tomorrow.".to_owned(),
            days => format!("The first forecast comes in {days} days: Pulse notes the free space once a day."),
        });
    }
    if !plot {
        return;
    }
    let lines: Vec<Line> = volumes
        .iter()
        .zip([BLUE, PURPLE, TEAL, ORANGE])
        .filter(|(v, _)| v.points.len() >= 3)
        .map(|(v, color)| Line::new(format!("{} free", v.name), color, v.points.iter().map(|(t, free)| (*t, free / 1_073_741_824.0)).collect(), "GiB"))
        .collect();
    if !lines.is_empty() {
        let height = fill_height(ui, 120.0, 260.0).max(102.0);
        Plot { across: Across::Time { utc_offset }, height, ..Default::default() }.show(ui, Id::new("free_space"), &lines);
    }
}

fn volume_row(ui: &mut Ui, v: &Volume) {
    let color = level_color(v.verdict());
    let used = 1.0 - v.free / v.size.max(1.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(&v.name).size(13.0).strong().color(TEXT()));
        ui.label(RichText::new(format!("{} free of {}", fmt_bytes(v.free as u64), fmt_bytes(v.size as u64))).size(11.0).color(MUTED()));
    });
    let width = ui.available_width();
    mini_bar(ui, used as f32, color, width, 8.0);
    let text = match (v.days_left(), v.loses) {
        (Some(days), Some(pace)) if days < 730.0 => {
            let left = if days < 60.0 { format!("{days:.0} days") } else { format!("{:.0} months", days / 30.4) };
            format!("Full in about {left}: {} more every day.", fmt_bytes(pace as u64))
        }
        (_, Some(pace)) if pace < -50.0 * 1_048_576.0 => "It is getting emptier.".to_owned(),
        (_, Some(_)) => "It is not filling up.".to_owned(),
        (_, None) => return,
    };
    small(ui, &text);
}

fn heat_card(ui: &mut Ui, cx: &TabCtx, heat: &[Heat]) {
    section_icon(ui, Icon::Thermo, "HEAT UNDER LOAD", Some("average per week"));
    if heat.is_empty() {
        notice(ui, Icon::Clock, BLUE, "The first point comes after an hour of work under load. When the same work gets hotter from month to month, dust or dry thermal paste is the usual cause.");
        return;
    }
    const COLORS: [Color32; 3] = [NV_GREEN, ORANGE, BLUE];
    for (h, color) in heat.iter().zip(COLORS) {
        let Some((_, last)) = h.weeks.last() else { continue };
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, color);
            ui.label(RichText::new(&h.name).size(12.0).color(TEXT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(fmt_temp(*last as f32, 0)).size(13.0).monospace().color(TEXT()));
                if let Some(change) = h.change() {
                    let color = if change >= 6.0 { AMBER } else { MUTED() };
                    let degrees = if fahrenheit() { change * 1.8 } else { change };
                    ui.label(RichText::new(format!("{degrees:+.0}° since {}", when::day(h.weeks[0].0, cx.utc_offset))).size(10.5).color(color));
                }
            });
        });
    }
    if heat.iter().any(|h| h.weeks.len() >= 2) {
        let lines: Vec<Line> = heat
            .iter()
            .zip(COLORS)
            .map(|(h, color)| Line::new(h.name.clone(), color, h.weeks.iter().map(|(t, c)| (*t, if fahrenheit() { c * 1.8 + 32.0 } else { *c })).collect(), if fahrenheit() { "°F" } else { "°C" }).decimals(0))
            .collect();
        let height = fill_height(ui, 110.0, 240.0);
        Plot { across: Across::Time { utc_offset: cx.utc_offset }, height, legend: false, ..Default::default() }.show(ui, Id::new("heat_weeks"), &lines);
    } else {
        small(ui, "The line starts with the second week. When the same work gets hotter from month to month, dust or dry thermal paste is the usual cause.");
    }
}

fn report_card(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, trends: &Trends) {
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    section_icon(ui, Icon::Doc, "WEEKLY REPORT", None);
    let what = "One page with the trouble of the week, your GPU jobs, temperatures, battery, drives and free space. An alert brings the summary.";
    if switch_row(ui, &mut state.settings.weekly_report, "Write one every week", what) {
        state.actions.settings_changed = true;
    }
    let time = ui.input(|i| i.time);
    let (writing, written) = view.health.lock().map(|st| (st.writing, st.written.clone())).unwrap_or_default();
    if time - view.newest.1 > 5.0 || writing {
        view.newest = (health::newest_report(), time);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if action_button(ui, Some(Icon::Doc), if writing { "Writing …" } else { "Write one now" }, accent(), !writing).clicked() && !writing {
            let parts = cx.shared.lock().map(|s| (Arc::clone(&s.latest), Arc::clone(&s.info)));
            if let (Some(services), Ok((snap, info))) = (engine::get(), parts) {
                health::write_report_soon(services, (*snap).clone(), (*info).clone(), Some(Arc::clone(&view.health)));
            }
        }
        if let Some((path, t)) = &view.newest.0 {
            let shown = path.display().to_string();
            if ghost_button(ui, Some(Icon::Folder), "Open the last one", accent()).on_hover_text(format!("{shown}\n{}", when::friendly(*t, now, offset))).clicked() {
                win::shell_open(&shown);
            }
        }
    });
    match written {
        Some(Err(error)) => notice(ui, Icon::Warn, RED, &error),
        Some(Ok(path)) => small(ui, &format!("Written: {}", path.display())),
        None => {}
    }
    let notes = match trends.first_note {
        Some(first) => format!("Pulse notes battery, drives and free space once a day: {} so far, the first on {}.", trends.notes, when::day(first, offset)),
        None => "Pulse notes battery, drives and free space once a day. The first note comes a few minutes after the start.".to_owned(),
    };
    small(ui, &notes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_leave_gaps() {
        let point = |t: f64, avg: f32| Point { t, min: avg, max: avg, avg };
        let points = [point(0.0, 10.0), point(5.0, 20.0), point(12.0, 40.0), point(95.0, 60.0), point(96.0, f32::NAN)];
        let steps = even(&points, 10.0);
        let times: Vec<f64> = steps.iter().map(|p| p.0).collect();
        assert_eq!(times, [5.0, 15.0, 25.0, 95.0]);
        assert_eq!((steps[0].1, steps[1].1, steps[3].1), (15.0, 40.0, 60.0));
        assert!(steps[2].1.is_nan());
    }
}
