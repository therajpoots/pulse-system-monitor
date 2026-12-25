//! History tab: everything Pulse remembers. Any value as a graph over minutes, hours, days or
//! months, stacked on one time axis with the events of Windows and the trainings, next to the same
//! time before, as a pattern of hours and days, and as a table for a spreadsheet.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::chart::{self, ChartStyle};
use crate::dashboard::panel;
use crate::engine;
use crate::history::{self, MetricDef, Point};
use crate::icons::{self, Icon};
use crate::longterm::{self, Table};
use crate::reliability::{self, Incident, Report};
use crate::sampler::Shared;
use crate::shell::notice;
use crate::snapshot::Snapshot;
use crate::sources::win;
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_alerts::level_color;
use crate::tabs_reliability::{asleep_color, event_tip, off_color, severity};
use crate::tabs_training::outcome_color;
use crate::theme::*;
use crate::training::Record;
use crate::when;
use crate::widgets::*;
use crate::zoom;

const DAY: f64 = 86_400.0;

/// Name, length in seconds, and seconds per point where the long history is read.
const RANGES: [(&str, f64, i64); 11] = [
    ("5 min", 300.0, 0),
    ("15 min", 900.0, 0),
    ("1 h", 3600.0, 0),
    ("3 h", 10_800.0, 0),
    ("6 h", 21_600.0, 0),
    ("12 h", 43_200.0, 0),
    ("24 h", DAY, 0),
    ("7 days", 7.0 * DAY, 600),
    ("30 days", 30.0 * DAY, 1800),
    ("90 days", 90.0 * DAY, 7200),
    ("1 year", 365.0 * DAY, 21_600),
];

/// Groups of the metric table with the names shown for them.
const GROUPS: [(&str, &str); 9] = [
    ("GPU", "GPU"),
    ("CPU", "CPU"),
    ("Memory", "Memory"),
    ("Storage", "Disk"),
    ("Network", "Network"),
    ("Power", "Power"),
    ("Thermal", "Heat"),
    ("FPS", "FPS"),
    ("System", "System"),
];

/// Points of a graph at most: more cannot be told apart and only cost time.
const POINTS: f64 = 600.0;
const MINI: usize = 48;
const ROW_H: f32 = 28.0;
const LANE_H: f32 = 18.0;
const TITLE_H: f32 = 17.0;
const AXIS_H: f32 = 11.0;
const GAP: f32 = 4.0;
/// Rows of the list where the page scrolls, before "Show all".
const FIRST_ROWS: usize = 12;

/// What is open in the tab, and what was read for it.
pub struct View {
    range: usize,
    group: Option<&'static str>,
    search: String,
    events: bool,
    before: bool,
    all_rows: bool,
    /// The value the pattern shows when it is not the first graph.
    focus: Option<usize>,
    /// Moment under the pointer, marked in every graph.
    pointed: Option<f64>,
    now: (u64, Vec<f32>),
    curves: Curves,
    list: List,
    pattern: Pattern,
    /// How far the long history reaches, and when that was looked up.
    reach: (f64, Option<(f64, f64, usize, u64)>),
    export: Arc<Mutex<Export>>,
}

impl Default for View {
    fn default() -> Self {
        View {
            range: 6,
            group: None,
            search: String::new(),
            events: true,
            before: false,
            all_rows: false,
            focus: None,
            pointed: None,
            now: (u64::MAX, Vec::new()),
            curves: Curves::default(),
            list: List::default(),
            pattern: Pattern::default(),
            reach: (f64::NEG_INFINITY, None),
            export: Default::default(),
        }
    }
}

pub fn history_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut view = std::mem::take(&mut state.history);
    view.follow(cx, &state.settings.history_graphs);
    let report = view.events.then(|| {
        reliability::keep_fresh(state.reliability.log(), ui.ctx(), cx.utc_offset);
        state.reliability.log().lock().ok().and_then(|st| st.report.clone())
    });
    let report = report.flatten();
    let report = report.as_deref();

    card(ui, |ui| hero(ui, cx, state, &mut view));
    ui.add_space(10.0);
    if RANGES[view.range].1 > DAY && !state.settings.long_history {
        off_notice(ui, state);
        ui.add_space(10.0);
    }

    const BETWEEN: f32 = 10.0;
    let width = ui.available_width();
    if width < 900.0 && !cx.fit {
        card(ui, |ui| {
            section(ui, "GRAPHS", Some(&view.graph_note(cx)));
            graphs(ui, cx, state, &mut view, report);
        });
        ui.add_space(BETWEEN);
        card(ui, |ui| {
            section(ui, "VALUES", Some(&view.list_note(state)));
            values(ui, state, &mut view);
        });
        ui.add_space(BETWEEN);
        card(ui, |ui| {
            section(ui, "PATTERN", Some(&view.pattern.note()));
            pattern(ui, cx, state, &mut view);
        });
        state.history = view;
        return;
    }

    // everything in view at once: only the list scrolls
    let room = if cx.fit { ui.available_height() } else { (ui.clip_rect().height() - (ui.cursor().top() - ui.min_rect().top())).max(480.0) };
    let (area, _) = ui.allocate_exact_size(vec2(width, room.floor()), Sense::hover());
    let (values_at, graphs_at, pattern_at) = if width >= 900.0 {
        let left = (width * 0.27).clamp(290.0, 420.0);
        let (side, graphs) = area.split_left_right_at_x(area.left() + left);
        let graphs = Rect::from_min_max(pos2(graphs.left() + BETWEEN, graphs.top()), graphs.max);
        let pattern_h = if area.height() >= 436.0 { (area.height() * 0.36).clamp(196.0, 260.0) } else { 0.0 };
        let (list, pattern) = side.split_top_bottom_at_y(side.bottom() - pattern_h);
        let list = if pattern_h > 0.0 { Rect::from_min_max(list.min, pos2(list.right(), list.bottom() - BETWEEN)) } else { list };
        (list, graphs, (pattern_h > 0.0).then_some(pattern))
    } else {
        let part = |from: f32, to: f32| {
            let (top, bottom) = (area.top() + area.height() * from, area.top() + area.height() * to);
            Rect::from_min_max(pos2(area.left(), top), pos2(area.right(), if to < 1.0 { bottom - BETWEEN } else { bottom }))
        };
        (part(0.45, 0.78), part(0.0, 0.45), Some(part(0.78, 1.0)))
    };
    let note = view.graph_note(cx);
    panel(ui, graphs_at, "GRAPHS", Some(&note), |ui| graphs(ui, cx, state, &mut view, report));
    let note = view.list_note(state);
    panel(ui, values_at, "VALUES", Some(&note), |ui| values(ui, state, &mut view));
    if let Some(at) = pattern_at {
        let note = view.pattern.note();
        panel(ui, at, "PATTERN", Some(&note), |ui| pattern(ui, cx, state, &mut view));
    }
    state.history = view;
}

fn off_notice(ui: &mut Ui, state: &mut TabState) {
    ui.horizontal(|ui| {
        const BUTTON: f32 = 110.0;
        let width = (ui.available_width() - BUTTON).max(160.0);
        ui.allocate_ui_with_layout(vec2(width, 34.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            notice(ui, Icon::Calendar, AMBER, "Pulse only remembers the last 24 hours, because the longer history is switched off.");
        });
        if action_button(ui, Some(Icon::Check), "Switch on", accent(), true).clicked() {
            state.settings.long_history = true;
            state.actions.settings_changed = true;
        }
    });
}

impl View {
    /// Reads what the page shows again where it is out of date.
    fn follow(&mut self, cx: &TabCtx, chosen: &[String]) {
        if self.now.0 != cx.snap.seq {
            self.now = (cx.snap.seq, history::extract(cx.snap));
        }
        let now = cx.snap.t_unix;
        if now <= 0.0 {
            return;
        }
        self.curves.keep_fresh(cx, self.range, self.before, chosen);
        self.list.keep_fresh(cx, self.range);
        if (now - self.reach.0).abs() > 60.0 {
            self.reach = (now, longterm::reach());
        }
    }

    fn value_now(&self, metric: usize) -> f32 {
        let v = self.now.1.get(metric).copied().unwrap_or(f32::NAN);
        in_unit(&history::metrics()[metric], v)
    }

    fn graph_note(&self, cx: &TabCtx) -> String {
        match self.pointed {
            Some(t) if RANGES[self.range].1 <= 3600.0 => chart::clock(t, cx.utc_offset, true),
            Some(t) => when::friendly(t, cx.snap.t_unix, cx.utc_offset),
            None => format!("last {}", RANGES[self.range].0),
        }
    }

    fn list_note(&self, state: &TabState) -> String {
        format!("{} of {} shown", state.settings.history_graphs.len().min(self.list.rows.len()), self.list.rows.len())
    }

    fn set_range(&mut self, range: usize) {
        self.range = range;
        self.pointed = None;
        if let Ok(mut export) = self.export.lock() {
            if !matches!(*export, Export::Writing) {
                *export = Export::Idle;
            }
        }
    }
}

// ---- values and their units -----------------------------------------------------------------

/// Unit of a metric in the way of the settings, and the fixed top of its graph.
fn unit_of(def: &MetricDef) -> (&'static str, Option<f32>) {
    if def.unit == "°C" && fahrenheit() {
        ("°F", def.max.map(|c| c * 1.8 + 32.0))
    } else {
        (def.unit, def.max)
    }
}

fn in_unit(def: &MetricDef, v: f32) -> f32 {
    match def.unit {
        "°C" if fahrenheit() => v * 1.8 + 32.0,
        // older notes hold CPU use above 100 (Windows counts from the base clock)
        "%" if v > 100.0 => 100.0,
        _ => v,
    }
}

fn all_in_unit(def: &MetricDef, mut points: Vec<Point>) -> Vec<Point> {
    if def.unit == "%" || def.unit == "°C" && fahrenheit() {
        for p in &mut points {
            (p.avg, p.min, p.max) = (in_unit(def, p.avg), in_unit(def, p.min), in_unit(def, p.max));
        }
    }
    points
}

/// "87%", "0.35 MB/s", "12,480/s": as exact as the size of the number asks for.
fn written(v: f32, unit: &str) -> String {
    let size = v.abs();
    if size >= 10_000.0 && v > 0.0 {
        return format!("{}{}{unit}", group_thousands(v.round() as u64), chart::space_before(unit));
    }
    let decimals = match unit {
        "MHz" | "/s" | "°C" | "°F" | "fps" => 0,
        "%" => usize::from(size > 0.0 && size < 9.95),
        "" if v.fract() == 0.0 => 0,
        _ if size < 0.995 => 2,
        _ if size < 99.5 => 1,
        _ => 0,
    };
    chart::format_value(v, unit, decimals)
}

/// Section and name of a metric: "T1200" and "Load".
fn names(metric: usize, snap: &Snapshot) -> (String, String) {
    let def = &history::metrics()[metric];
    let number = |prefix: &str| def.key.strip_prefix(prefix).and_then(|rest| rest.split('.').next()).and_then(|n| n.parse::<usize>().ok());
    if let Some(gpu) = number("gpu") {
        let name = snap.gpus.get(gpu).map(|g| tabs::short_gpu_name(&g.name)).unwrap_or_else(|| format!("GPU {}", gpu + 1));
        return (name, def.label.to_owned());
    }
    let section = GROUPS.iter().find(|(group, _)| *group == def.group).map_or(def.group, |(_, name)| name);
    match number("tz") {
        Some(zone) => (section.to_owned(), snap.thermal.get(zone).map(|z| z.friendly.clone()).unwrap_or_else(|| format!("Zone {}", zone + 1))),
        None => (section.to_owned(), def.label.to_owned()),
    }
}

/// Name of a metric that stands alone.
fn full_name(metric: usize, snap: &Snapshot) -> String {
    let (section, name) = names(metric, snap);
    if history::metrics()[metric].group == "GPU" {
        format!("{section}  {name}")
    } else {
        name
    }
}

// ---- where the points come from ---------------------------------------------------------------

/// The last 24 hours are in memory, everything older is in the file of the long history.
enum Source<'a> {
    Memory(MutexGuard<'a, Shared>, usize),
    File(Option<Table>, i64),
}

impl<'a> Source<'a> {
    fn open(shared: &'a Mutex<Shared>, from: f64, to: f64, now: f64, step: i64) -> Option<Source<'a>> {
        if now - from <= DAY + 60.0 {
            let shared = shared.lock().ok()?;
            let level = shared.history.level_for_range(now - from);
            Some(Source::Memory(shared, level))
        } else {
            Some(Source::File(Table::read(from, to), step.max(longterm::STEP)))
        }
    }

    /// Seconds between two points when a stretch of `span` seconds is drawn.
    fn step(&self, span: f64) -> f64 {
        match self {
            Source::Memory(shared, level) => {
                let slot = shared.history.slot_seconds(*level) as f64;
                (span / POINTS / slot).ceil().max(1.0) * slot
            }
            Source::File(_, step) => *step as f64,
        }
    }

    fn points(&self, metric: usize, from: f64, to: f64) -> Vec<Point> {
        let def = &history::metrics()[metric];
        let points = match self {
            Source::Memory(shared, level) => thin(&shared.history.series(metric, *level, from, to), self.step(to - from), from, to),
            Source::File(Some(table), step) => table.series(def.key, from, to, *step),
            Source::File(None, _) => Vec::new(),
        };
        all_in_unit(def, points)
    }
}

/// One point per `step` seconds, at fixed times so that a curve does not flicker while it moves on.
fn thin(points: &[Point], step: f64, from: f64, to: f64) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::new();
    let mut count = 0.0f32;
    for p in points.iter().filter(|p| !p.avg.is_nan()) {
        let t = ((p.t / step).floor() + 0.5) * step;
        match out.last_mut().filter(|last| last.t == t) {
            Some(last) => {
                last.avg = (last.avg * count + p.avg) / (count + 1.0);
                last.min = last.min.min(p.min);
                last.max = last.max.max(p.max);
                count += 1.0;
            }
            None => {
                out.push(Point { t, ..*p });
                count = 1.0;
            }
        }
    }
    if let Some(last) = out.last_mut() {
        last.t = last.t.min(to);
    }
    out.retain(|p| p.t >= from);
    out
}

/// Every point with the seconds it stands for: until the next one, unless Pulse was closed then.
pub(crate) fn stretches(points: &[Point], step: f64) -> impl Iterator<Item = (f64, &Point)> {
    let longest = (step * 3.0).max(15.0);
    points.iter().enumerate().filter(|(_, p)| !p.avg.is_nan()).map(move |(i, p)| {
        let next = points.get(i + 1).map_or(step, |next| next.t - p.t);
        (if next <= longest { next } else { step }, p)
    })
}

// ---- the chosen graphs ------------------------------------------------------------------------

struct Curve {
    metric: usize,
    name: String,
    unit: &'static str,
    color: Color32,
    top: Option<f32>,
    points: Vec<Point>,
    before: Vec<Point>,
    low: f32,
    avg: f32,
    high: f32,
    avg_before: f32,
}

/// A training on the time axis.
struct Training {
    from: f64,
    /// Infinity while it runs.
    to: f64,
    color: Color32,
    title: String,
    text: String,
}

/// Value, caption, colour and explanation of a number tile.
type Tile = (String, &'static str, Color32, String);

#[derive(Default)]
struct Curves {
    range: usize,
    compared: bool,
    in_fahrenheit: bool,
    chosen: Vec<String>,
    /// End of the time axis: the moment everything was read.
    now: f64,
    lines: Vec<Curve>,
    trainings: Vec<Training>,
    tiles: Vec<Tile>,
}

fn mean(points: &[Point]) -> f32 {
    let (sum, n) = points.iter().filter(|p| !p.avg.is_nan()).fold((0.0f64, 0u32), |(sum, n), p| (sum + p.avg as f64, n + 1));
    if n > 0 {
        (sum / n as f64) as f32
    } else {
        f32::NAN
    }
}

impl Curves {
    fn keep_fresh(&mut self, cx: &TabCtx, range: usize, compared: bool, chosen: &[String]) {
        let (_, span, step) = RANGES[range];
        let now = cx.snap.t_unix;
        let same = self.range == range && self.compared == compared && self.in_fahrenheit == fahrenheit() && self.chosen == chosen;
        if same && (now - self.now).abs() < (span / 700.0).clamp(1.0, 300.0) {
            return;
        }
        *self = Curves { range, compared, in_fahrenheit: fahrenheit(), chosen: chosen.to_vec(), now, ..Curves::default() };

        let from = now - span;
        if let Some(source) = Source::open(cx.shared, from, now, now, step) {
            for metric in chosen.iter().filter_map(|key| history::metric_index(key)) {
                let def = &history::metrics()[metric];
                let (unit, top) = unit_of(def);
                let points = source.points(metric, from, now);
                let known = || points.iter().filter(|p| !p.avg.is_nan());
                self.lines.push(Curve {
                    metric,
                    name: full_name(metric, cx.snap),
                    unit,
                    color: def.color,
                    top,
                    low: known().map(|p| p.min).fold(f32::NAN, f32::min),
                    avg: mean(&points),
                    high: known().map(|p| p.max).fold(f32::NAN, f32::max),
                    avg_before: f32::NAN,
                    before: Vec::new(),
                    points,
                });
            }
            self.tiles = tiles(&source, from, now, cx);
        }
        // the first source is closed by now: both may hold the same lock
        if compared {
            if let Some(source) = Source::open(cx.shared, from - span, from, now, step) {
                for line in &mut self.lines {
                    line.before = source.points(line.metric, from - span, from);
                    line.avg_before = mean(&line.before);
                    for p in &mut line.before {
                        p.t += span;
                    }
                }
            }
        }
        if let Some(services) = engine::get() {
            if let Ok(st) = services.training.lock() {
                let all = st.active.iter().map(|run| &run.record).chain(&st.past);
                self.trainings = all.map(|r| training(r, now)).filter(|t| t.to > from).collect();
            }
        }
    }
}

fn training(r: &Record, now: f64) -> Training {
    let mut text = format!("{}, {}", r.outcome.label(), fmt_duration(r.seconds(now)));
    if let Some(load) = r.load.get() {
        text += &format!(", GPU at {load:.0}% on average");
    }
    if r.peak_vram > 0 {
        text += &format!(", up to {} of video memory", fmt_bytes(r.peak_vram));
    }
    Training { from: r.started, to: if r.ended > 0.0 { r.ended } else { f64::INFINITY }, color: outcome_color(r.outcome), title: r.title.clone(), text }
}

/// The range in four numbers: work, heat, energy and data.
fn tiles(source: &Source, from: f64, now: f64, cx: &TabCtx) -> Vec<Tile> {
    let step = source.step(now - from);
    let points = |key: &str| history::metric_index(key).map(|m| source.points(m, from, now)).unwrap_or_default();
    let highest = |points: &[Point]| points.iter().map(|p| p.max).filter(|v| !v.is_nan()).fold(f32::NAN, f32::max);
    let mut tiles: Vec<Tile> = Vec::new();

    let load = points("gpu0.load");
    if load.iter().any(|p| !p.avg.is_nan()) {
        // an empty sum of decimals is -0.0, which would be written as "-0.0 h"
        let busy = stretches(&load, step).filter(|(_, p)| p.avg >= 50.0).map(|(secs, _)| secs).sum::<f64>() + 0.0;
        let seen: f64 = stretches(&load, step).map(|(secs, _)| secs).sum();
        let tip = format!("Time the first graphics card was at least half loaded, of {} that Pulse watched.", fmt_duration(seen));
        tiles.push((format!("{:.1} h", busy / 3600.0), "GPU at work", NV_GREEN, tip));
    } else {
        let load = mean(&points("cpu.util"));
        tiles.push((written(load, "%"), "CPU on average", BLUE, "Average load of the processor in this time.".to_owned()));
    }

    let (part, heat) = [("GPU", "gpu0.temp"), ("CPU", "cpu.temp")].map(|(part, key)| (part, highest(&points(key)))).into_iter().find(|(_, v)| !v.is_nan()).unwrap_or(("GPU", f32::NAN));
    if !heat.is_nan() {
        let unit = if fahrenheit() { "°F" } else { "°C" };
        let celsius = if fahrenheit() { (heat - 32.0) / 1.8 } else { heat };
        let caption = if part == "GPU" { "hottest GPU" } else { "hottest CPU" };
        tiles.push((written(heat, unit), caption, temp_color(celsius, 90.0), format!("Highest temperature of the {part} in this time.")));
    }

    let energy: f64 = stretches(&points("power.gpu"), step).map(|(secs, p)| secs * p.avg as f64 / 3600.0).sum();
    if energy > 0.0 {
        let price = cx.settings.energy_price as f64;
        let cost = if price > 0.0 { format!(" That is {} at your price per kWh.", fmt_money(energy / 1000.0 * price, &cx.settings.currency)) } else { String::new() };
        tiles.push((fmt_energy(energy), "GPU energy", ORANGE, format!("What the graphics card used in this time, from its own power sensor.{cost}")));
    } else {
        let memory = highest(&points("mem.pct"));
        tiles.push((written(memory, "%"), "fullest memory", PURPLE, "Highest use of the memory in this time.".to_owned()));
    }

    let bytes = |key: &str| stretches(&points(key), step).map(|(secs, p)| secs * p.avg as f64 * 125_000.0).sum::<f64>();
    let (down, up) = (bytes("net.rx"), bytes("net.tx"));
    tiles.push((fmt_bytes(down as u64), "received", BLUE, format!("Received over the network in this time; sent: {}.", fmt_bytes(up as u64))));
    tiles
}

// ---- the list of values -----------------------------------------------------------------------

struct Row {
    metric: usize,
    name: String,
    section: String,
    mini: Vec<f32>,
    top: f32,
}

#[derive(Default)]
struct List {
    range: usize,
    in_fahrenheit: bool,
    read_at: f64,
    rows: Vec<Row>,
    /// Values that are only kept for 24 hours and have nothing to show in a longer range.
    short: usize,
}

impl List {
    fn keep_fresh(&mut self, cx: &TabCtx, range: usize) {
        let (_, span, step) = RANGES[range];
        let now = cx.snap.t_unix;
        let every = if span > DAY { 600.0 } else { (span / MINI as f64).clamp(5.0, 60.0) };
        if self.range == range && self.in_fahrenheit == fahrenheit() && (now - self.read_at).abs() < every {
            return;
        }
        *self = List { range, in_fahrenheit: fahrenheit(), read_at: now, ..List::default() };
        let from = now - span;
        let Some(source) = Source::open(cx.shared, from, now, now, step) else { return };
        for (metric, def) in history::metrics().iter().enumerate() {
            if span > DAY && !longterm::KEPT.contains(&def.key) {
                self.short += usize::from(known_now(def.key, cx.snap));
                continue;
            }
            let points = source.points(metric, from, now);
            if points.iter().all(|p| p.avg.is_nan()) {
                continue;
            }
            let mini = small_curve(&points, from, now);
            let (section, name) = names(metric, cx.snap);
            let highest = mini.iter().copied().filter(|v| !v.is_nan()).fold(0.0, f32::max);
            self.rows.push(Row { metric, name, section, mini, top: unit_of(def).1.unwrap_or(highest * 1.1) });
        }
        // the table has the processor first, but the graphics card is why most people open this
        self.rows.sort_by_key(|row| GROUPS.iter().position(|(group, _)| *group == history::metrics()[row.metric].group));
    }
}

/// This PC has the hardware behind a metric (told by the GPUs and heat sensors it names).
fn known_now(key: &str, snap: &Snapshot) -> bool {
    let number = |prefix: &str| key.strip_prefix(prefix).and_then(|rest| rest.split('.').next()).and_then(|n| n.parse::<usize>().ok());
    match (number("gpu"), number("tz")) {
        (Some(gpu), _) => gpu < snap.gpus.len(),
        (_, Some(zone)) => zone < snap.thermal.len(),
        _ => true,
    }
}

/// Averages of `MINI` equal parts; a single empty part takes the value before it.
fn small_curve(points: &[Point], from: f64, to: f64) -> Vec<f32> {
    let mut parts = [(0.0f32, 0.0f32); MINI];
    for p in points.iter().filter(|p| !p.avg.is_nan()) {
        let i = ((p.t - from) / (to - from) * MINI as f64) as usize;
        let part = &mut parts[i.min(MINI - 1)];
        *part = (part.0 + p.avg, part.1 + 1.0);
    }
    let mut last = f32::NAN;
    let means = parts.map(|(sum, n)| if n > 0.0 { sum / n } else { f32::NAN });
    means
        .into_iter()
        .map(|v| {
            let shown = if v.is_nan() { last } else { v };
            last = v;
            shown
        })
        .collect()
}

// ---- the band at the top ----------------------------------------------------------------------

fn hero(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    let now = cx.snap.t_unix;
    let reach = view.reach.1.filter(|_| state.settings.long_history);
    let days = reach.map_or(0.0, |(first, ..)| ((now - first) / DAY).max(0.0));
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let (share, value, caption) = match reach {
                Some(_) if days < 1.0 => ((days / state.settings.long_history_days as f64) as f32, format!("{:.0} h", days * 24.0), "kept"),
                Some(_) => ((days / state.settings.long_history_days as f64) as f32, format!("{:.0}", days.floor()), if days < 2.0 { "day kept" } else { "days kept" }),
                None => (1.0, "24 h".to_owned(), "kept"),
            };
            let share = tabs::anim(ui, Id::new("history_kept"), share);
            progress_ring(ui, 84.0, share.max(0.03), accent(), &value, caption);
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 104.0;
            let tiles = &view.curves.tiles;
            let wide = ui.available_width() > 860.0 && !tiles.is_empty();
            let text_w = if wide { ui.available_width() - tiles.len() as f32 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("History").size(18.0).strong().color(TEXT()));
                        let (text, color) = if state.settings.save_history { ("recording", GREEN) } else { ("until Pulse closes", AMBER) };
                        status_pill(ui, text, color, state.settings.save_history);
                    });
                    ui.add(egui::Label::new(RichText::new(sentence(cx, state, reach)).size(11.5).color(MUTED())).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (value, caption, color, tip) in tiles {
                        number_tile(ui, TILE, value, caption, *color).on_hover_text(format!("{tip} Range: last {}.", RANGES[view.range].0));
                    }
                }
            });
            if !wide {
                number_tiles(ui, 92.0, tiles);
            }
            controls(ui, cx, view);
        });
    });
}

fn sentence(cx: &TabCtx, state: &TabState, reach: Option<(f64, f64, usize, u64)>) -> String {
    let count = longterm::KEPT.len();
    let kept_for = match state.settings.long_history_days {
        days if days >= 700 => "2 years".to_owned(),
        days if days >= 365 => "a year".to_owned(),
        days => format!("{days} days"),
    };
    match reach {
        Some((first, _, _, size)) => {
            format!("Every value of the last 24 hours, and the {count} main ones since {} ({}, kept for {kept_for}).", when::friendly(first, cx.snap.t_unix, cx.utc_offset), fmt_bytes(size))
        }
        None if state.settings.long_history => format!("Every value of the last 24 hours. From now on the {count} main ones are also kept for {kept_for}."),
        None => "Every value of the last 24 hours. Keeping the main ones for months is switched off.".to_owned(),
    }
}

fn controls(ui: &mut Ui, cx: &TabCtx, view: &mut View) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 6.0);
        for (i, (name, ..)) in RANGES.iter().enumerate() {
            if pill_button(ui, None, name, view.range == i, accent()).clicked() {
                view.set_range(i);
            }
        }
        ui.add_space(6.0);
        let events = pill_button(ui, Some(Icon::Bell), "Events", view.events, accent());
        if events.on_hover_text(here!("Crashes, driver resets and errors from the log of Windows, and when the PC was off or asleep")).clicked() {
            view.events = !view.events;
        }
        let name = match view.range {
            6 => "Day before",
            7 => "Week before",
            8 => "Month before",
            10 => "Year before",
            _ => "Time before",
        };
        if pill_button(ui, Some(Icon::Refresh), name, view.before, accent()).on_hover_text("Also draws the same length of time before this one, in grey").clicked() {
            view.before = !view.before;
        }
        ui.add_space(6.0);
        export_button(ui, cx, view);
    });
}

// ---- the graphs -------------------------------------------------------------------------------

fn graphs(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, report: Option<&Report>) {
    if view.curves.lines.is_empty() {
        notice(ui, Icon::Chart, accent(), "Choose a value in the list and its graph appears here. All graphs share one time axis.");
        return;
    }
    ui.spacing_mut().item_spacing.y = GAP;
    let room = ui.available_height();
    let lanes = usize::from(report.is_some()) + usize::from(!view.curves.trainings.is_empty());
    let fixed = lanes as f32 * (LANE_H + GAP) + AXIS_H;
    let each = (room - fixed) / view.curves.lines.len() as f32 - TITLE_H - 2.0 * GAP;
    if room > 1.0e5 {
        stack(ui, cx, state, view, report, 86.0);
    } else if each >= if zoom::in_sheet() { 24.0 } else { 54.0 } {
        stack(ui, cx, state, view, report, each.floor());
    } else {
        zoom::scroll(ui, "history_graphs", room, |ui| stack(ui, cx, state, view, report, if zoom::in_sheet() { 24.0 } else { 72.0 }));
    }
}

fn stack(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, report: Option<&Report>, height: f32) {
    let span = RANGES[view.range].1;
    let (from, to) = (view.curves.now - span, view.curves.now);
    let mut pointed: Option<f64> = None;
    let mut shades: Vec<(f64, f64, Color32)> = Vec::new();
    let mut marks: Vec<(f64, Color32)> = Vec::new();
    if let Some(report) = report {
        shades = report.away.iter().map(|a| (a.from, a.to, if a.asleep { asleep_color() } else { off_color() })).collect();
        let serious = report.incidents.iter().filter(|i| i.level == crate::alerts::Level::Bad && !i.ordinary);
        marks = serious.map(|i| (i.t, RED.gamma_multiply(0.55))).collect();
        let (at, opened) = events_lane(ui, report, from, to, cx);
        pointed = pointed.or(at);
        if let Some(event) = opened {
            state.reliability.open_event(event, cx.snap.t_unix);
            state.actions.open_tab = Some(Tab::Reliability);
        }
    }
    if !view.curves.trainings.is_empty() {
        let (at, opened) = trainings_lane(ui, &view.curves.trainings, from, to);
        pointed = pointed.or(at);
        if opened {
            state.actions.open_tab = Some(Tab::Training);
        }
    }

    let in_pattern = view.pattern_metric(&state.settings.history_graphs);
    let count = view.curves.lines.len();
    let mut removed = None;
    for (i, line) in view.curves.lines.iter().enumerate() {
        let last = i + 1 == count;
        if title_row(ui, line, view.value_now(line.metric), view.pointed, view.before, count > 1 && in_pattern == Some(line.metric)) {
            removed = Some(history::metrics()[line.metric].key);
        }
        let height = if last { height + AXIS_H } else { height };
        let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
        let style = ChartStyle {
            color: line.color,
            unit: line.unit,
            y_max: line.top,
            height,
            band: !view.before,
            axis: last,
            marks: &marks,
            shades: &shades,
            before: &line.before,
            cross: Some(view.pointed.unwrap_or(f64::NAN)),
            ..Default::default()
        };
        // before the graph: one that lies on top would keep the pointer from it
        let picked = ui.interact(rect, Id::new(("history_pick", line.metric)), Sense::click()).clicked();
        let at = chart::time_chart(ui, Id::new(("history_chart", line.metric)), &line.points, span, to, cx.utc_offset, &style);
        pointed = pointed.or(at);
        if line.points.iter().all(|p| p.avg.is_nan()) {
            let kept = span <= DAY || longterm::KEPT.contains(&history::metrics()[line.metric].key);
            let text = if kept { "No readings in this time" } else { "Only kept for 24 hours" };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(11.0), DIM());
        }
        if picked {
            view.focus = Some(line.metric);
        }
        if let Some(t) = view.pointed.filter(|t| last && (from..=to).contains(t)) {
            time_label(ui, rect, (t - from) / span, t, span, cx.utc_offset);
        }
    }

    if let Some(key) = removed {
        state.settings.history_graphs.retain(|k| k != key);
        state.actions.settings_changed = true;
    }
    if view.pointed != pointed {
        view.pointed = pointed;
        ui.ctx().request_repaint();
    }
}

/// The pointed moment on the time axis under the last graph.
fn time_label(ui: &Ui, chart_at: Rect, share: f64, t: f64, span: f64, offset: i64) {
    let (left, right) = chart::curve_span(chart_at);
    let text = if span <= 3600.0 {
        chart::clock(t, offset, true)
    } else if span <= DAY {
        chart::clock(t, offset, false)
    } else {
        format!("{} {}", when::day(t, offset), when::time(t, offset))
    };
    let galley = ui.painter().layout_no_wrap(text, FontId::proportional(10.0), Color32::WHITE);
    let half = galley.size().x / 2.0 + 6.0;
    let x = (left + share as f32 * (right - left)).clamp(chart_at.left() + half, chart_at.right() - half);
    let pill = Rect::from_center_size(pos2(x, chart_at.bottom() - 9.0), vec2(half * 2.0, 15.0));
    ui.painter().rect_filled(pill, 7.5, accent());
    ui.painter().galley(pos2(pill.left() + 6.0, pill.center().y - galley.size().y / 2.0), galley, Color32::WHITE);
}

/// A strip over the graphs on their time axis; returns it with the ends of the axis.
fn lane(ui: &mut Ui, name: &str) -> (Rect, egui::Response, f32, f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), LANE_H), Sense::click());
    let (left, right) = chart::curve_span(rect);
    ui.painter().rect_filled(rect, 5.0, chart_bg());
    let (shown, font) = fit_text(ui.painter(), name, 9.5, 8.0, rect.right() - right - 8.0, DIM());
    ui.painter().text(pos2(right + 6.0, rect.center().y), Align2::LEFT_CENTER, shown, font, DIM());
    (rect, response, left, right)
}

/// Dots for what went wrong. Returns the moment under the pointer and the event that was clicked.
fn events_lane<'a>(ui: &mut Ui, report: &'a Report, from: f64, to: f64, cx: &TabCtx) -> (Option<f64>, Option<&'a Incident>) {
    struct Dot<'a> {
        x: f32,
        event: &'a Incident,
        count: u32,
        entries: usize,
    }
    let (rect, response, left, right) = lane(ui, "Events");
    let x_of = |t: f64| left + ((t - from) / (to - from)) as f32 * (right - left);
    let painter = ui.painter_at(rect);
    for away in report.away.iter().filter(|a| a.to > from) {
        let shade = if away.asleep { asleep_color() } else { off_color() };
        let (a, b) = (x_of(away.from.max(from)), x_of(away.to.min(to)));
        painter.rect_filled(Rect::from_x_y_ranges(a..=b.max(a + 1.0), rect.y_range()), 0.0, shade);
    }
    let mut dots: Vec<Dot> = Vec::new();
    for event in report.incidents.iter().filter(|i| !i.ordinary && i.t >= from) {
        let x = x_of(event.t.min(to));
        match dots.last_mut().filter(|d| (d.x - x).abs() < 6.0) {
            Some(d) => {
                d.count += event.times;
                d.entries += 1;
                if severity(event.level) > severity(d.event.level) {
                    d.event = event;
                }
            }
            None => dots.push(Dot { x, event, count: event.times, entries: 1 }),
        }
    }
    let pointer = response.hover_pos();
    let near = pointer.and_then(|p| dots.iter().filter(|d| (d.x - p.x).abs() < 8.0).min_by(|a, b| (a.x - p.x).abs().total_cmp(&(b.x - p.x).abs())));
    for d in &dots {
        let color = level_color(d.event.level);
        let at = pos2(d.x, rect.center().y);
        if near.is_some_and(|n| n.x == d.x) {
            painter.circle_filled(at, 7.0, color.gamma_multiply(0.3));
        }
        painter.circle_filled(at, if d.count > 1 { 4.0 } else { 3.2 }, color);
    }
    let Some(d) = near else {
        let t = pointer.filter(|p| (left..=right).contains(&p.x)).map(|p| from + ((p.x - left) / (right - left)) as f64 * (to - from));
        return (t, None);
    };
    let clicked = response.clicked();
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| event_tip(ui, d.event, d.count, d.entries, cx.snap.t_unix, cx.utc_offset));
    (Some(d.event.t), clicked.then_some(d.event))
}

/// Bars for the trainings. Returns the moment under the pointer and whether a bar was clicked.
fn trainings_lane(ui: &mut Ui, trainings: &[Training], from: f64, to: f64) -> (Option<f64>, bool) {
    let (rect, response, left, right) = lane(ui, "GPU jobs");
    let x_of = |t: f64| left + ((t - from) / (to - from)) as f32 * (right - left);
    let painter = ui.painter_at(rect);
    let pointer = response.hover_pos();
    let mut near = None;
    for training in trainings {
        let (a, b) = (x_of(training.from.max(from)), x_of(training.to.min(to)));
        let bar = Rect::from_x_y_ranges(a..=b.max(a + 3.0), rect.top() + 4.0..=rect.bottom() - 4.0);
        let pointed = pointer.is_some_and(|p| bar.expand(2.0).contains(p));
        painter.rect_filled(bar, 3.0, training.color.gamma_multiply(if pointed { 0.9 } else { 0.6 }));
        if pointed {
            near = Some(training);
        }
    }
    let t = pointer.filter(|p| (left..=right).contains(&p.x)).map(|p| from + ((p.x - left) / (right - left)) as f64 * (to - from));
    let Some(training) = near else { return (t, false) };
    let clicked = response.clicked();
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| {
        ui.set_max_width(300.0);
        ui.label(RichText::new(&training.title).size(12.0).strong().color(training.color));
        ui.label(RichText::new(&training.text).size(11.0).color(TEXT()));
    });
    (t, clicked)
}

/// Name and numbers over a graph; true when its cross was clicked.
fn title_row(ui: &mut Ui, line: &Curve, now: f32, pointed: Option<f64>, compared: bool, in_pattern: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), TITLE_H), Sense::hover());
    let y = rect.center().y;
    let cross_at = Rect::from_center_size(pos2(rect.right() - 8.0, y), vec2(16.0, 16.0));
    let cross = named(ui.interact(cross_at, Id::new(("history_remove", line.metric)), Sense::click()), &format!("Remove {}", line.name));
    let removed = cross.clicked();
    icons::draw(ui.painter(), cross_at.shrink(4.0), Icon::Close, if cross.hovered() { RED } else { DIM() });
    cross.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Take this graph away");

    let painter = ui.painter_at(rect);
    let middle = |galley: &Arc<egui::Galley>| y - galley.size().y / 2.0;
    let value = pointed.map_or(now, |t| chart::point_at(&line.points, t).map_or(f32::NAN, |p| p.avg));
    let value = painter.layout_no_wrap(written(value, line.unit), FontId::monospace(11.5), line.color);
    let end = cross_at.left() - 8.0 - value.size().x;
    painter.galley(pos2(end, middle(&value)), value, line.color);

    painter.circle_filled(pos2(rect.left() + 5.0, y), 3.5, line.color);
    let (name, font) = fit_text(&painter, &line.name, 11.5, 9.5, (end - rect.left() - 24.0).max(30.0), TEXT());
    let name = painter.layout_no_wrap(name, font, TEXT());
    let mut x = rect.left() + 14.0 + name.size().x + 10.0;
    painter.galley(pos2(rect.left() + 14.0, middle(&name)), name, TEXT());
    if in_pattern && x + 14.0 < end {
        icons::draw(&painter, Rect::from_center_size(pos2(x + 3.0, y), vec2(11.0, 11.0)), Icon::Grid, MUTED());
        x += 16.0;
    }
    if line.avg.is_nan() {
        return removed;
    }
    let number = |v: f32| written(v, line.unit);
    let options = if compared && !line.avg_before.is_nan() {
        vec![format!("average {}, before {}", number(line.avg), number(line.avg_before))]
    } else {
        vec![format!("lowest {}   average {}   highest {}", number(line.low), number(line.avg), number(line.high)), format!("average {}", number(line.avg))]
    };
    for text in options {
        let text = painter.layout_no_wrap(text, FontId::proportional(10.0), MUTED());
        if x + text.size().x + 12.0 < end {
            painter.galley(pos2(x, middle(&text)), text, MUTED());
            break;
        }
    }
    removed
}

// ---- choosing values --------------------------------------------------------------------------

fn values(ui: &mut Ui, state: &mut TabState, view: &mut View) {
    let inside = ui.available_height() < 1.0e5;
    let metrics = history::metrics();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        if pill_button(ui, None, "All", view.group.is_none(), accent()).clicked() {
            view.group = None;
        }
        for (group, name) in GROUPS {
            if view.list.rows.iter().any(|row| metrics[row.metric].group == group) && pill_button(ui, None, name, view.group == Some(group), accent()).clicked() {
                view.group = Some(group);
            }
        }
    });
    search_field(ui, &mut view.search, "find a value", f32::INFINITY);

    enum Entry<'a> {
        Section(&'a str),
        Value(&'a Row),
    }
    let words: Vec<String> = view.search.split_whitespace().map(str::to_lowercase).collect();
    let wanted = |row: &&Row| {
        let def = &metrics[row.metric];
        let text = format!("{} {} {} {}", row.section, row.name, def.group, def.key).to_lowercase();
        view.group.is_none_or(|g| def.group == g) && words.iter().all(|w| text.contains(w.as_str()))
    };
    let rows: Vec<&Row> = view.list.rows.iter().filter(wanted).collect();
    let several = rows.iter().any(|row| row.section != rows[0].section);
    let mut entries: Vec<Entry> = Vec::new();
    let mut section = "";
    for row in &rows {
        if several && row.section != section {
            section = &row.section;
            entries.push(Entry::Section(section));
        }
        entries.push(Entry::Value(row));
    }

    let mut toggled: Option<usize> = None;
    let mut draw = |ui: &mut Ui, entry: &Entry| match entry {
        Entry::Section(name) => {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
            ui.painter().text(pos2(rect.left() + 2.0, rect.bottom() - 9.0), Align2::LEFT_CENTER, name, FontId::proportional(10.5), DIM());
        }
        Entry::Value(row) => {
            let chosen = state.settings.history_graphs.iter().any(|k| k == metrics[row.metric].key);
            let response = value_row(ui, row, view.value_now(row.metric), chosen);
            zoom::pass(&response);
            if response.clicked() {
                toggled = Some(row.metric);
            }
        }
    };
    ui.spacing_mut().item_spacing.y = 2.0;
    if rows.is_empty() {
        let text = if view.list.rows.is_empty() { "Nothing was recorded in this time yet." } else { "No value of that name." };
        ui.label(RichText::new(text).size(11.0).color(DIM()));
    } else if inside {
        let below = if view.list.short > 0 { 22.0 } else { 0.0 };
        let height = (ui.available_height() - below).max(ROW_H);
        zoom::rows(ui, "history_values", ROW_H, entries.len(), height, 280.0, |ui, range| {
            for entry in entries.iter().take(range.end).skip(range.start) {
                draw(ui, entry);
            }
        });
    } else {
        for entry in entries.iter().take(if view.all_rows { usize::MAX } else { FIRST_ROWS }) {
            draw(ui, entry);
        }
        if entries.len() > FIRST_ROWS {
            ui.add_space(3.0);
            let text = if view.all_rows { "Show fewer".to_owned() } else { format!("Show all {}", rows.len()) };
            if ghost_button(ui, Some(Icon::List), &text, accent()).clicked() {
                view.all_rows = !view.all_rows;
            }
        }
    }
    if view.list.short > 0 {
        ui.add_space(5.0);
        ui.label(RichText::new(format!("{} more values are kept for 24 hours only", view.list.short)).size(10.0).color(DIM()));
    }
    if let Some(metric) = toggled {
        let graphs = &mut state.settings.history_graphs;
        let key = metrics[metric].key;
        if graphs.iter().any(|k| k == key) {
            graphs.retain(|k| k != key);
        } else {
            graphs.push(key.to_owned());
        }
        state.actions.settings_changed = true;
    }
}

fn value_row(ui: &mut Ui, row: &Row, value: f32, chosen: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let def = &history::metrics()[row.metric];
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let near = response.hovered() || response.has_focus();
    if chosen || near {
        painter.rect_filled(rect, 6.0, if chosen { accent().gamma_multiply(if near { 0.2 } else { 0.13 }) } else { HOVER() });
    }
    let y = rect.center().y;
    let dot = pos2(rect.left() + 11.0, y);
    if chosen {
        painter.circle_filled(dot, 4.5, def.color);
    } else {
        painter.circle_stroke(dot, 4.0, stroke(1.2, DIM()));
    }
    const VALUE_W: f32 = 76.0;
    let mini_w = if rect.width() > 230.0 { (rect.width() * 0.24).clamp(56.0, 150.0) } else { 0.0 };
    let (text, font) = fit_mono(painter, &written(value, unit_of(def).0), 11.5, 9.0, VALUE_W, TEXT());
    painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, text, font, if value.is_nan() { DIM() } else { TEXT() });
    let mini = Rect::from_min_size(pos2(rect.right() - 14.0 - VALUE_W - mini_w, rect.top() + 3.0), vec2(mini_w, ROW_H - 6.0));
    if mini_w > 0.0 {
        sparkline_in(painter, mini, &row.mini, row.top, def.color, MINI, false);
    }
    let left = rect.left() + 23.0;
    let (name, font) = fit_text(painter, &row.name, 11.5, 9.5, mini.left() - 6.0 - left, TEXT());
    painter.text(pos2(left, y), Align2::LEFT_CENTER, name, font, TEXT());
    let tip = format!("{}: {}\n{}", row.section, row.name, if chosen { "Click takes its graph away" } else { "Click shows it as a graph" });
    named(response, &row.name).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip)
}

// ---- the pattern of days and hours ------------------------------------------------------------

/// Average of every hour of the last days as a field of colours: a column per day, midnight on top.
#[derive(Default)]
struct Pattern {
    of: Option<(usize, i64, bool, bool)>,
    read_at: f64,
    /// First day of every column with its 24 hours; a column is a day, or a week when there are many.
    columns: Vec<(i64, [f32; 24])>,
    weekly: bool,
    low: f32,
    high: f32,
    usual: String,
    field: Option<egui::TextureHandle>,
}

impl View {
    /// The value in the pattern: the graph that was clicked, else the first one that is kept long enough.
    fn pattern_metric(&self, chosen: &[String]) -> Option<usize> {
        let kept = |metric: &usize| longterm::KEPT.contains(&history::metrics()[*metric].key);
        let mut shown = chosen.iter().filter_map(|key| history::metric_index(key));
        let clicked = self.focus.filter(|metric| chosen.iter().any(|k| k == history::metrics()[*metric].key));
        clicked.filter(kept).or_else(|| shown.find(kept))
    }
}

impl Pattern {
    fn note(&self) -> String {
        match self.of {
            Some((_, days, ..)) => format!("last {days} days"),
            None => String::new(),
        }
    }

    fn keep_fresh(&mut self, ctx: &egui::Context, cx: &TabCtx, metric: usize, days: i64) {
        let now = cx.snap.t_unix;
        let of = Some((metric, days, dark(), fahrenheit()));
        if self.of == of && (now - self.read_at).abs() < 600.0 {
            return;
        }
        *self = Pattern { of, read_at: now, ..Pattern::default() };
        let def = &history::metrics()[metric];
        let known = Table::read(now - days as f64 * DAY, now).map(|table| table.hours(def.key, cx.utc_offset)).unwrap_or_default();
        let Some(first) = known.first().map(|(day, _)| *day) else { return };
        let today = when::day_number(now, cx.utc_offset);
        let first = first.min(today - 6);
        let mut columns: Vec<(i64, [f32; 24])> = (first..=today).map(|day| (day, [f32::NAN; 24])).collect();
        for (day, hours) in known {
            if let Some(column) = columns.get_mut((day - first) as usize) {
                column.1 = hours.map(|v| in_unit(def, v));
            }
        }
        self.usual = usual(&columns, unit_of(def).0);
        self.weekly = columns.len() > 120;
        if self.weekly {
            // day 0 was a Thursday
            let week = |day: i64| (day + 3).div_euclid(7);
            columns = columns.chunk_by(|a, b| week(a.0) == week(b.0)).map(|days| (days[0].0, hour_means(days))).collect();
        }
        let all = || columns.iter().flat_map(|(_, hours)| hours.iter().copied()).filter(|v| !v.is_nan());
        let (low, high) = (all().fold(f32::INFINITY, f32::min), all().fold(f32::NEG_INFINITY, f32::max));
        // values that never come near zero, like a temperature, start at their lowest
        self.low = if low > high * 0.35 { low } else { 0.0 };
        self.high = high.max(self.low + 1.0e-6);
        let mut image = egui::ColorImage::new([columns.len(), 24], Color32::TRANSPARENT);
        for (x, (_, hours)) in columns.iter().enumerate() {
            for (y, v) in hours.iter().enumerate().filter(|(_, v)| !v.is_nan()) {
                image.pixels[y * columns.len() + x] = self.color(*v, def.color);
            }
        }
        self.columns = columns;
        self.field = Some(ctx.load_texture("history_pattern", image, egui::TextureOptions::NEAREST));
    }

    fn color(&self, v: f32, color: Color32) -> Color32 {
        lerp_color(lerp_color(CARD(), color, 0.10), color, ((v - self.low) / (self.high - self.low)).clamp(0.0, 1.0))
    }
}

/// Average of every hour over some days.
fn hour_means(days: &[(i64, [f32; 24])]) -> [f32; 24] {
    std::array::from_fn(|hour| {
        let (sum, n) = days.iter().map(|(_, hours)| hours[hour]).filter(|v| !v.is_nan()).fold((0.0f32, 0.0f32), |(sum, n), v| (sum + v, n + 1.0));
        if n > 0.0 {
            sum / n
        } else {
            f32::NAN
        }
    })
}

/// When the value is usually high and low, in words.
fn usual(days: &[(i64, [f32; 24])], unit: &str) -> String {
    let hours = hour_means(days);
    let known = || hours.iter().enumerate().filter(|(_, v)| !v.is_nan());
    let highest = known().max_by(|a, b| a.1.total_cmp(b.1));
    let lowest = known().min_by(|a, b| a.1.total_cmp(b.1));
    match (highest, lowest) {
        (Some((top, high)), Some((bottom, low))) if known().count() >= 12 && high - low > high.abs() * 0.05 => {
            format!("usually highest around {top:02}:00 ({}), lowest around {bottom:02}:00 ({})", written(*high, unit), written(*low, unit))
        }
        (Some((_, high)), _) if known().count() >= 12 => format!("about the same at every hour ({})", written(*high, unit)),
        _ => "the usual hours show after a few days".to_owned(),
    }
}

fn pattern(ui: &mut Ui, cx: &TabCtx, state: &TabState, view: &mut View) {
    let Some(metric) = view.pattern_metric(&state.settings.history_graphs) else {
        ui.add(egui::Label::new(RichText::new("Shows at which hours of the day a value is high. Choose one of the main values, like the load of the GPU.").size(11.0).color(DIM())).wrap());
        return;
    };
    let days = (RANGES[view.range].1 / DAY) as i64;
    view.pattern.keep_fresh(ui.ctx(), cx, metric, days.clamp(14, 365));
    let p = &view.pattern;
    let def = &history::metrics()[metric];
    let name = full_name(metric, cx.snap);
    let Some(field) = p.field.as_ref() else {
        let text = if state.settings.long_history { format!("{name}: the pattern of days and hours fills up while Pulse runs.") } else { "The pattern needs the longer history, which is switched off.".to_owned() };
        ui.add(egui::Label::new(RichText::new(text).size(11.0).color(DIM())).wrap());
        return;
    };
    ui.add(egui::Label::new(RichText::new(format!("{name}: {}", p.usual)).size(10.5).color(MUTED())).wrap());

    const HOURS_W: f32 = 20.0;
    const DATES_H: f32 = 13.0;
    let room = ui.available_height();
    let height = if room < 1.0e5 { room.max(60.0) } else { 170.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let map = Rect::from_min_max(rect.min + vec2(HOURS_W, 1.0), rect.max - vec2(1.0, DATES_H));
    let painter = ui.painter_at(rect);
    painter.rect_filled(map, 0.0, chart_bg());
    painter.image(field.id(), map, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    let (w, h) = (map.width() / p.columns.len() as f32, map.height() / 24.0);
    let lines = stroke(1.0, CARD());
    if w >= 5.0 {
        for i in 1..p.columns.len() {
            painter.vline(map.left() + i as f32 * w, map.y_range(), lines);
        }
    }
    for hour in 1..24 {
        if h >= 5.0 || hour % 6 == 0 {
            painter.hline(map.x_range(), map.top() + hour as f32 * h, lines);
        }
    }
    for hour in [0, 6, 12, 18] {
        painter.text(pos2(map.left() - 5.0, map.top() + (hour as f32 + 0.5) * h), Align2::RIGHT_CENTER, format!("{hour:02}"), FontId::proportional(9.0), DIM());
    }
    let start_of = |day: i64| (day * 86_400 - cx.utc_offset) as f64;
    let labels = ((map.width() / 70.0) as usize).clamp(2, 6).min(p.columns.len());
    for i in 0..labels {
        let column = i * (p.columns.len() - 1) / (labels - 1).max(1);
        let align = if i == 0 { Align2::LEFT_TOP } else if i + 1 == labels { Align2::RIGHT_TOP } else { Align2::CENTER_TOP };
        let x = if i == 0 { map.left() } else if i + 1 == labels { map.right() } else { map.left() + (column as f32 + 0.5) * w };
        painter.text(pos2(x, map.bottom() + 2.0), align, when::day(start_of(p.columns[column].0), cx.utc_offset), FontId::proportional(9.0), DIM());
    }

    let Some(at) = response.hover_pos().filter(|at| map.contains(*at)) else { return };
    let (x, y) = (((at.x - map.left()) / w) as usize, ((at.y - map.top()) / h) as usize);
    let Some((day, hours)) = p.columns.get(x) else { return };
    let y = y.min(23);
    let cell = Rect::from_min_size(map.min + vec2(x as f32 * w, y as f32 * h), vec2(w, h));
    painter.rect_stroke(cell.expand(0.5), 1.0, stroke(1.5, TEXT()), egui::StrokeKind::Outside);
    let start = start_of(*day);
    let date = if p.weekly { format!("Week of {}", when::day(start, cx.utc_offset)) } else { format!("{} {}", when::weekday(start, cx.utc_offset), when::day(start, cx.utc_offset)) };
    let value = if hours[y].is_nan() { "Pulse was not running".to_owned() } else { format!("{} on average", written(hours[y], unit_of(def).0)) };
    response.on_hover_text_at_pointer(format!("{date}, {y:02}:00 to {:02}:00\n{value}", (y + 1) % 24));
}

// ---- the table for a spreadsheet ----------------------------------------------------------------

#[derive(Default)]
enum Export {
    #[default]
    Idle,
    Writing,
    Done(PathBuf, u64),
    Failed(String),
}

fn export_button(ui: &mut Ui, cx: &TabCtx, view: &View) {
    let Ok(mut export) = view.export.lock() else { return };
    match &*export {
        Export::Writing => {
            ghost_button(ui, Some(Icon::Doc), "Writing …", MUTED());
        }
        Export::Done(path, size) => {
            let response = ghost_button(ui, Some(Icon::Folder), &format!("Show the file ({})", fmt_bytes(*size)), GREEN);
            if response.on_hover_text(path.display().to_string()).clicked() {
                win::show_in_folder(path);
            }
        }
        state => {
            let (text, color) = if matches!(state, Export::Failed(_)) { ("Export failed, try again", RED) } else { ("Export as CSV", accent()) };
            let tip = match state {
                Export::Failed(why) => why.clone(),
                _ => format!("Writes every value of the last {} into a table that Excel can open", RANGES[view.range].0),
            };
            if ghost_button(ui, Some(Icon::Doc), text, color).on_hover_text(tip).clicked() {
                *export = Export::Writing;
                let (slot, shared, ctx) = (Arc::clone(&view.export), Arc::clone(cx.shared), ui.ctx().clone());
                let (range, offset) = (view.range, cx.utc_offset);
                std::thread::spawn(move || {
                    let done = match write_table(range, &shared, offset) {
                        Ok((path, size)) => Export::Done(path, size),
                        Err(e) => Export::Failed(e.to_string()),
                    };
                    if let Ok(mut slot) = slot.lock() {
                        *slot = done;
                    }
                    ctx.request_repaint();
                });
            }
        }
    }
}

fn write_table(range: usize, shared: &Mutex<Shared>, offset: i64) -> std::io::Result<(PathBuf, u64)> {
    let (name, span, _) = RANGES[range];
    let now = when::now();
    let path = crate::report::reports_dir().join(format!("history-{}-{}.csv", when::stamp(now, offset), name.replace(' ', "-")));
    let mut out = std::io::BufWriter::new(std::fs::File::create(&path)?);
    if span > DAY {
        let table = Table::read(now - span, now).ok_or_else(|| std::io::Error::other("the long history is still empty"))?;
        table.write_csv(&mut out, offset)?;
    } else {
        write_fine(&mut out, shared, now - span, now, offset)?;
    }
    out.flush()?;
    drop(out);
    let size = std::fs::metadata(Path::new(&path))?.len();
    Ok((path, size))
}

/// Everything the memory knows about a stretch of the last 24 hours.
fn write_fine(out: &mut impl Write, shared: &Mutex<Shared>, from: f64, now: f64, offset: i64) -> std::io::Result<()> {
    let (columns, slot) = {
        let shared = shared.lock().map_err(|_| std::io::Error::other("the history is not available"))?;
        let level = shared.history.level_for_range(now - from);
        let all = history::metrics().iter().enumerate().map(|(metric, def)| (def, shared.history.series(metric, level, from, now)));
        let used: Vec<(&MetricDef, Vec<Point>)> = all.filter(|(_, points)| points.iter().any(|p| !p.avg.is_nan())).collect();
        (used, shared.history.slot_seconds(level))
    };
    write!(out, "time")?;
    for (def, _) in &columns {
        write!(out, ",{} avg,{} min,{} max", def.key, def.key, def.key)?;
    }
    writeln!(out)?;
    let count = columns.first().map_or(0, |(_, points)| points.len());
    for i in 0..count {
        let start = columns[0].1[i].t - slot as f64 / 2.0;
        write!(out, "{} {}", when::date(start, offset), chart::clock(start, offset, true))?;
        for (_, points) in &columns {
            let p = &points[i];
            for v in [p.avg, p.min, p.max] {
                if v.is_nan() {
                    write!(out, ",")?;
                } else {
                    write!(out, ",{v:.2}")?;
                }
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(t: f64, avg: f32) -> Point {
        Point { t, min: avg - 1.0, max: avg + 1.0, avg }
    }

    #[test]
    fn thinned_curves_keep_their_extremes() {
        let points: Vec<Point> = (0..120).map(|i| point(i as f64 + 0.5, if i == 65 { 90.0 } else { 10.0 })).collect();
        let out = thin(&points, 10.0, 0.0, 120.0);
        assert_eq!(out.len(), 12);
        assert_eq!(out[6].t, 65.0);
        assert_eq!(out[6].max, 91.0);
        assert!((out[6].avg - 18.0).abs() < 0.01);
        assert_eq!(out[0].avg, 10.0);
        // the last slot is only half over: its point must not lie in the future
        let out = thin(&points, 50.0, 0.0, 120.0);
        assert_eq!(out.last().map(|p| p.t), Some(120.0));
    }

    #[test]
    fn time_with_pulse_closed_does_not_count() {
        let points = [point(5.0, 80.0), point(15.0, 80.0), point(1000.0, 80.0), point(1010.0, 80.0)];
        let seconds: Vec<f64> = stretches(&points, 10.0).map(|(secs, _)| secs).collect();
        assert_eq!(seconds, [10.0, 10.0, 10.0, 10.0]);
    }

    #[test]
    fn small_curves_bridge_one_empty_part_only() {
        let part = 100.0;
        let points: Vec<Point> = [0, 2, 3, 6].iter().map(|i| point((*i as f64 + 0.5) * part, *i as f32)).collect();
        let curve = small_curve(&points, 0.0, MINI as f64 * part);
        assert_eq!(curve.len(), MINI);
        assert_eq!(&curve[..4], &[0.0, 0.0, 2.0, 3.0]);
        assert_eq!(curve[4], 3.0);
        assert!(curve[5].is_nan());
        assert_eq!(curve[6], 6.0);
    }

    #[test]
    fn numbers_are_as_exact_as_needed() {
        assert_eq!(written(87.4, "%"), "87%");
        assert_eq!(written(0.35, "%"), "0.3%");
        assert_eq!(written(0.0, "%"), "0%");
        assert_eq!(written(0.35, "MB/s"), "0.35 MB/s");
        assert_eq!(written(12_480.4, "/s"), "12,480/s");
        assert_eq!(written(1590.0, "MHz"), "1590 MHz");
        assert_eq!(written(15.34, "GiB"), "15.3 GiB");
        assert_eq!(written(312.0, ""), "312");
        assert_eq!(written(0.25, ""), "0.25");
    }

    #[test]
    fn the_usual_hours() {
        let day = |shift: f32| std::array::from_fn(|hour| if (14..18).contains(&hour) { 80.0 + shift + hour as f32 * 0.1 } else { 5.0 + (hour as f32 - 3.0).abs() * 0.1 });
        let text = usual(&[(0, day(0.0)), (1, day(4.0))], "%");
        assert_eq!(text, "usually highest around 17:00 (84%), lowest around 03:00 (5.0%)");
        assert_eq!(usual(&[(0, [50.0; 24])], "%"), "about the same at every hour (50%)");
        let mut short = [f32::NAN; 24];
        short[3] = 1.0;
        assert_eq!(usual(&[(0, short)], "%"), "the usual hours show after a few days");
    }

    #[test]
    fn every_group_has_a_name() {
        for def in history::metrics() {
            assert!(GROUPS.iter().any(|(group, _)| *group == def.group), "{} is in an unknown group", def.key);
        }
        for key in longterm::KEPT {
            assert!(history::metric_index(key).is_some());
        }
    }
}
