//! The frame rate page: which programs draw now, how fast and how evenly, and what holds them back.
//! Several can be watched at once. Each of them has a color of its own, the same on this page, in the
//! overlay and on the dashboard.

use std::cmp::{Ordering, Reverse};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use egui::epaint::Mesh;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Shape, Ui, Vec2};

use crate::chart::{self, Readout};
use crate::dashboard::panel;
use crate::framestats::{Minute, Pace, Recent};
use crate::icons::{self, Icon};
use crate::plot::{Across, Line, Plot};
use crate::settings::{UserSettings, FPS_SLOTS};
use crate::shell::notice;
use crate::snapshot::{FpsProcess, GpuSample, Snapshot};
use crate::sources::{etw, fullscreen, win};
use crate::table::{numbers, words, Clicks, Column, Pen, Sort, Table, NOTHING};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::widgets::*;
use crate::{appicon, fps_past, when, zoom};

/// One color for each place of the watch list.
pub(crate) const COLORS: [Color32; FPS_SLOTS] = [GREEN, BLUE, ORANGE, PURPLE, CYAN, PINK];
/// From this width on the details stand beside the list.
pub(crate) const SIDE_BY_SIDE: f32 = 900.0;
pub(crate) const GAP: f32 = 10.0;
/// Height of a line of the list.
const LINE: f32 = 24.0;
/// Seconds in the picture of the single frames.
const SPAN: f64 = 10.0;
/// More frames a second than this are shown without digits after the point.
const WHOLE: f32 = 9.95;

// ---- what the tiles, the overlay and the dashboard ask ----------------------------------------

/// The program whose frame rate stands where there is room for one only: the first of the watched
/// ones that has frames, else the one in front (the sampler lists it first).
pub(crate) fn target<'a>(snap: &'a Snapshot, settings: &UserSettings) -> Option<&'a FpsProcess> {
    let programs = &snap.fps.processes;
    programs.iter().find(|p| settings.fps_slot(&p.name).is_some()).or_else(|| programs.iter().find(|p| !p.compositor))
}

/// The watched programs that have frames, with their places.
pub(crate) fn watched_now<'a>(snap: &'a Snapshot, settings: &UserSettings) -> Vec<(usize, &'a FpsProcess)> {
    let of = |slot: usize| snap.fps.processes.iter().find(|p| settings.fps_slot(&p.name) == Some(slot));
    settings.fps_watched().into_iter().filter_map(|(slot, _)| of(slot).map(|p| (slot, p))).collect()
}

/// Why there is no frame rate to show while the measurement runs.
pub(crate) fn silence(snap: &Snapshot) -> &'static str {
    if snap.fps.heard {
        "Nothing draws right now. Start a game, or bring it to the front."
    } else {
        "Windows has not reported a frame yet. If this stays so, Pulse starts the measurement again by itself."
    }
}

/// A game's name without what its engine adds to the file name: "GAME" for "GAME-Win64-Shipping".
pub(crate) fn plain_name(name: &str) -> &str {
    for ending in ["-Shipping", "-Test", "-Development"] {
        for system in ["-Win64", "-WinGDK", "-Win32"] {
            if let Some(plain) = name.strip_suffix(ending).and_then(|front| front.strip_suffix(system)).filter(|plain| !plain.is_empty()) {
                return plain;
            }
        }
    }
    name
}

pub(crate) fn rate(fps: f32) -> String {
    if fps >= WHOLE || fps < 0.05 {
        format!("{fps:.0}")
    } else {
        format!("{fps:.1}")
    }
}

/// How often the screen changes its picture per second.
fn screen_rate() -> f32 {
    match win::display_mode() {
        (_, _, hz) if hz > 1 => hz as f32,
        _ => 60.0,
    }
}

/// The tile of the strip: value, two lines below it, and how much of the screen's rate is reached.
pub(crate) fn tile(snap: &Snapshot, settings: &UserSettings) -> (String, String, String, Option<f32>) {
    let words = |value: &str, first: &str, second: &str| (value.to_owned(), first.to_owned(), second.to_owned(), None);
    let fps = &snap.fps;
    if !fps.running {
        return if fps.needs_admin {
            words("\u{2014}", "needs administrator", "FPS tab - relaunch")
        } else {
            words("off", "FPS capture off", "enable in FPS tab")
        };
    }
    let Some(main) = target(snap, settings) else {
        return if fps.heard {
            words("\u{2014}", "nothing draws now", "start a game")
        } else {
            words("\u{2014}", "no frame reported", "still listening")
        };
    };
    let first = match main.low_1pct() {
        Some(low) => format!("{}  \u{b7}  1% low {low:.0}", plain_name(&main.name)),
        None => plain_name(&main.name).to_owned(),
    };
    let mut rest: Vec<String> = watched_now(snap, settings)
        .iter()
        .filter(|(_, p)| p.name != main.name)
        .map(|(_, p)| format!("{} {}", plain_name(&p.name), rate(p.fps)))
        .collect();
    let paused = main.paused.is_some();
    if paused || rest.is_empty() {
        rest.insert(0, in_short(main));
    }
    let share = (!paused).then(|| (main.fps / screen_rate()).min(1.0));
    (format!("{} fps", rate(main.fps)), first, rest.join("  \u{b7}  "), share)
}

/// One line about how a program draws.
pub(crate) fn in_short(program: &FpsProcess) -> String {
    if program.paused.is_some() {
        return "paused, last values".to_owned();
    }
    match (program.minute.pace, program.frame_ms()) {
        (Pace::Steady, Some(ms)) => match program.minute.stutters {
            1 => format!("{ms:.1} ms  \u{b7}  1 stutter"),
            count => format!("{ms:.1} ms  \u{b7}  {count} stutters"),
        },
        (Pace::Bursts, _) => "draws for moments".to_owned(),
        _ => "draws only on change".to_owned(),
    }
}

/// The watched programs as pills that can be taken off, for the settings.
pub(crate) fn watched_pills(ui: &mut Ui, state: &mut TabState) {
    let watched: Vec<(usize, String)> = state.settings.fps_watched().into_iter().map(|(slot, name)| (slot, name.to_owned())).collect();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.spacing_mut().interact_size.y = 26.0;
        ui.label(RichText::new(if watched.is_empty() { "Follows the game in front." } else { "Watches" }).size(12.0).color(TEXT()));
        for (slot, name) in &watched {
            if pill_button(ui, Some(Icon::Close), plain_name(name), true, COLORS[*slot]).on_hover_text("Click to stop watching it").clicked() {
                state.settings.fps_toggle(name);
            }
        }
        if ghost_button(ui, Some(Icon::Fps), "Choose programs", accent()).on_hover_text("Opens the FPS page: every open program has a tick there").clicked() {
            state.actions.open_tab = Some(Tab::Fps);
        }
    });
}

/// The frame rates of the last minute, one line per program, and the rate of the screen across them.
/// A program that has been paused for longer than that has no line.
pub(crate) fn minute_plot(ui: &mut Ui, salt: &str, utc_offset: i64, lines: &[(String, Color32, Arc<Minute>)], height: f32, legend: bool) {
    let until = lines.iter().map(|(_, _, minute)| minute.until).fold(0.0, f64::max);
    let mut highest = 0.0f32;
    let mut drawn = Vec::with_capacity(lines.len());
    for (name, color, minute) in lines {
        if minute.until <= until - 59.0 {
            continue;
        }
        let count = minute.seconds.len();
        let mut points = Vec::with_capacity(count);
        for (at, second) in minute.seconds.iter().enumerate() {
            if second.fps.is_finite() {
                highest = highest.max(second.fps);
            }
            points.push((minute.until - (count - 1 - at) as f64, second.fps as f64));
        }
        let line = Line::new(name.clone(), *color, points, "fps").decimals(0);
        drawn.push(if lines.len() == 1 { line.area() } else { line });
    }
    let top = (highest * 1.15).max(30.0) as f64;
    let plot = Plot {
        across: Across::Time { utc_offset },
        height,
        range: Some((0.0, top)),
        x_range: Some((until - 59.0, until)),
        legend,
        ..Default::default()
    };
    let area = plot.show(ui, Id::new(("fps_minute", salt)), &drawn);
    let hz = screen_rate();
    if hz as f64 <= top && area.height() > 30.0 {
        let y = area.bottom() - (hz as f64 / top) as f32 * area.height();
        let painter = ui.painter();
        painter.extend(Shape::dashed_line(&[pos2(area.left(), y), pos2(area.right(), y)], stroke(1.0, MUTED().gamma_multiply(0.7)), 4.0, 4.0));
        // on a piece of the ground, so that no line runs through the words
        let words = painter.layout_no_wrap(format!("screen {hz:.0} Hz"), FontId::proportional(9.5), MUTED());
        let top = if y - area.top() > 16.0 { y - 3.0 - words.size().y } else { y + 3.0 };
        let place = Rect::from_min_size(pos2(area.left() + 5.0, top), words.size());
        painter.rect_filled(place.expand2(vec2(3.0, 0.5)), 3.0, chart_bg());
        painter.galley(place.min, words, MUTED());
    }
}

// ---- the list ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Quick {
    #[default]
    All,
    Drawing,
    Watched,
    Still,
}

#[derive(Default)]
pub struct View {
    /// The program the details are about; without a choice they follow the main one.
    choice: Option<String>,
    quick: Quick,
    sort: Option<Sort>,
    /// The names as they stand in the list, and when they were put in order.
    order: Vec<String>,
    ordered_at: f64,
    /// With nothing watched: which program has which color.
    seats: [String; FPS_SLOTS],
    /// The single frames of the chosen program, fetched once per reading.
    recent: Option<(u64, u32, Arc<Recent>)>,
    /// Until when the list says that all places are taken.
    full_until: f64,
    over_list: bool,
    /// The sessions of the past instead of what draws now.
    history: bool,
    past: fps_past::View,
}

impl View {
    /// `--section History` opens that side of the page.
    pub fn open(&mut self, section: &str) {
        self.history |= section.eq_ignore_ascii_case("history");
    }

    /// With nothing watched, the programs that draw get the colors and keep them while they are listed.
    fn seat(&mut self, snap: &Snapshot, settings: &UserSettings) {
        let programs = merged(snap);
        for seat in &mut self.seats {
            if !programs.iter().any(|p| p.name == *seat) {
                seat.clear();
            }
        }
        let main = target(snap, settings).map(|p| p.name.as_str());
        for program in &programs {
            let wanted = program.weight() > 0 || main == Some(program.name.as_str());
            if program.compositor || !wanted || self.seats.contains(&program.name) {
                continue;
            }
            let at_rest = |seat: &String| programs.iter().any(|p| p.name == *seat && p.pace_now() == Pace::Idle);
            let free = self.seats.iter().position(String::is_empty).or_else(|| self.seats.iter().position(at_rest));
            if let Some(at) = free {
                self.seats[at] = program.name.clone();
            }
        }
    }

    fn color(&self, settings: &UserSettings, name: &str) -> Option<Color32> {
        let place = if settings.fps_watched().is_empty() {
            self.seats.iter().position(|seat| seat == name)
        } else {
            settings.fps_slot(name)
        };
        place.map(|at| COLORS[at])
    }

    fn recent(&mut self, seq: u64, program: &FpsProcess) -> Arc<Recent> {
        if let Some(frames) = &program.paused {
            return Arc::clone(frames);
        }
        match &self.recent {
            Some((of, whose, frames)) if (*of, *whose) == (seq, program.pid) => Arc::clone(frames),
            _ => {
                let frames = Arc::new(etw::recent_frames(program.pid, SPAN, None));
                self.recent = Some((seq, program.pid, Arc::clone(&frames)));
                frames
            }
        }
    }

    /// Puts the list in order: at once when something was clicked, else every few seconds only and
    /// never under the pointer, so that no line jumps away from the eyes or the mouse.
    fn arrange(&mut self, rows: &mut [Row], now: f64) {
        if self.order.is_empty() || (now - self.ordered_at > 3.0 && !self.over_list) {
            let sort = self.sort;
            rows.sort_by(|a, b| compare(a, b, sort));
            self.order = rows.iter().map(|row| row.name.clone()).collect();
            self.ordered_at = now;
        } else {
            rows.sort_by_key(|row| self.order.iter().position(|name| *name == row.name).unwrap_or(usize::MAX));
        }
    }
}

/// A line of the list: a program that has drawn within the last minute, or an open one that has not.
struct Row {
    name: String,
    pid: u32,
    /// Of its window.
    title: String,
    program: Option<FpsProcess>,
    slot: Option<usize>,
    color: Option<Color32>,
    /// Its share of the graphics card in %.
    card: Option<f32>,
    open: bool,
    /// All its windows are down in the taskbar.
    minimised: bool,
}

impl Row {
    fn pace(&self) -> Pace {
        self.program.as_ref().map_or(Pace::Idle, FpsProcess::pace_now)
    }

    fn draws(&self) -> bool {
        self.pace() != Pace::Idle
    }

    /// It has stopped drawing but still runs: its numbers are its last ones.
    fn paused(&self) -> bool {
        self.program.as_ref().is_some_and(|p| p.paused.is_some())
    }

    fn desktop(&self) -> bool {
        self.program.as_ref().is_some_and(|p| p.compositor)
    }

    fn shown(&self) -> &str {
        if self.desktop() {
            "Windows desktop"
        } else {
            plain_name(&self.name)
        }
    }

    fn value(&self, column: usize) -> Option<f32> {
        if column == CARD_COLUMN {
            return self.card;
        }
        let program = self.program.as_ref()?;
        match column {
            2 | 3 => Some(program.fps),
            4 => program.low_1pct(),
            5 => program.low_01pct(),
            6 => program.frame_ms(),
            7 => program.steady().then_some(program.minute.worst_ms),
            8 => program.steady().then_some(program.minute.stutters as f32),
            10 => program.thread_pct,
            _ => None,
        }
    }

    /// One short text on how it draws, in several lengths, the longest first.
    fn status(&self) -> Vec<String> {
        let words = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect();
        let Some(program) = self.program.as_ref().filter(|_| self.open) else {
            return match (self.open, self.minimised) {
                (false, _) => words(&["not open"]),
                (true, true) => words(&["minimised, draws nothing", "minimised"]),
                (true, false) => words(&["draws nothing now", "at rest"]),
            };
        };
        if !program.steady() && !self.paused() {
            return vec![in_short(program)];
        }
        let state = if self.paused() { "paused  \u{b7}  " } else { "" };
        let fps = format!("{state}{} fps", rate(program.fps));
        let mut ways = vec![fps.clone(), format!("{state}{}", rate(program.fps))];
        if let Some(low) = program.low_1pct() {
            ways.insert(0, format!("{fps}  \u{b7}  1% low {low:.0}"));
        }
        ways
    }

    /// What stands beside its name: why its numbers stand still, else the title of its window.
    fn note(&self) -> &str {
        match (self.open, self.paused(), self.minimised) {
            (false, ..) => "not open",
            (_, true, true) => "minimised, last values",
            (_, true, false) => "paused, last values",
            (_, false, true) if self.program.is_none() => "minimised",
            _ => &self.title,
        }
    }
}

const NAME_COLUMN: usize = 1;
const CARD_COLUMN: usize = 9;
const API_COLUMN: usize = 11;
const COLUMNS: [Column; 12] = [
    words("", 26.0, 0, "Tick the programs to watch, up to six. With none ticked the game in front is followed."),
    words("Program", 0.0, 0, "A click shows its details."),
    words("Last minute", 96.0, 5, "Its frame rate over the last minute."),
    numbers("FPS", 58.0, 0, "Frames per second in the last two seconds."),
    numbers("1 % low", 58.0, 2, "99 of 100 frames of the last minute came at least this fast. Close to the FPS means smooth."),
    numbers("0.1 % low", 62.0, 7, "999 of 1000 frames of the last minute came at least this fast."),
    numbers("Frame", 62.0, 4, "Time from one frame to the next."),
    numbers("Worst", 62.0, 8, "The longest wait for a frame in the last minute."),
    numbers("Stutters", 60.0, 6, "Frames of the last minute that took at least 2.5 times as long as usual."),
    numbers("Graphics", 62.0, 3, "How much of the graphics card it uses."),
    numbers("Thread", 56.0, 9, "How busy its busiest thread is. Close to 100 % the processor holds the frames back."),
    words("Draws with", 92.0, 10, "The interface it hands its frames over with."),
];

/// The order of two lines. Without a chosen column: the watched ones, then what draws, what is
/// paused, the desktop, and the silent windows by name.
fn compare(a: &Row, b: &Row, sort: Option<Sort>) -> Ordering {
    let by_name = || a.shown().to_lowercase().cmp(&b.shown().to_lowercase());
    let Some(sort) = sort else {
        let group = |row: &Row| match (row.slot, &row.program) {
            (Some(slot), _) => (0, slot, Reverse(0)),
            (None, Some(p)) => (if p.compositor { 2 } else { 1 }, 0, Reverse(p.weight())),
            (None, None) => (3, 0, Reverse(0)),
        };
        let fps = |row: &Row| row.program.as_ref().map_or(0.0, |p| p.fps);
        return group(a).cmp(&group(b)).then(fps(b).total_cmp(&fps(a))).then_with(by_name);
    };
    let turned = |order: Ordering| if sort.reversed { order.reverse() } else { order };
    let order = match sort.column {
        NAME_COLUMN => turned(by_name()),
        API_COLUMN => match (&a.program, &b.program) {
            (Some(x), Some(y)) => turned(api(x.source).cmp(api(y.source))),
            (x, y) => y.is_some().cmp(&x.is_some()),
        },
        column => match (a.value(column), b.value(column)) {
            // the largest first; those without a value stay at the end either way
            (Some(x), Some(y)) => turned(y.total_cmp(&x)),
            (x, y) => y.is_some().cmp(&x.is_some()),
        },
    };
    order.then_with(by_name)
}

fn api(source: &str) -> &'static str {
    match source {
        "DXGI" => "DirectX",
        "D3D9" => "DirectX 9",
        _ => "Vulkan / OpenGL",
    }
}

/// One entry per program: of several processes the one that draws best, which the list has first.
fn merged(snap: &Snapshot) -> Vec<&FpsProcess> {
    let mut programs: Vec<&FpsProcess> = Vec::new();
    for program in &snap.fps.processes {
        if !programs.iter().any(|p| p.name.eq_ignore_ascii_case(&program.name)) {
            programs.push(program);
        }
    }
    programs
}

/// A program with a window.
#[derive(Clone)]
struct Windowed {
    name: String,
    pid: u32,
    /// Of its first window that is not minimised.
    title: String,
    /// All its windows are.
    minimised: bool,
}

fn open_windows(snap: &Snapshot) -> Vec<Windowed> {
    let mut programs: Vec<Windowed> = Vec::new();
    for window in win::app_windows() {
        let Some(process) = snap.processes.iter().find(|p| p.pid == window.pid) else {
            continue;
        };
        if window.pid == std::process::id() || process.name.eq_ignore_ascii_case("explorer") {
            continue;
        }
        let found = Windowed { name: process.name.clone(), pid: window.pid, title: window.title, minimised: window.minimised };
        match programs.iter_mut().find(|known| known.name == found.name) {
            Some(known) if known.minimised && !found.minimised => *known = found,
            Some(_) => {}
            None => programs.push(found),
        }
    }
    programs
}

/// Everything that can stand in the list.
fn gather(ui: &Ui, snap: &Snapshot, settings: &UserSettings, view: &View) -> Vec<Row> {
    let windows = kept(ui, "fps_windows", 3.0, || open_windows(snap));
    let card_of = |pid: u32| snap.processes.iter().find(|p| p.pid == pid).map(|p| p.gpu_pct);
    let mut rows: Vec<Row> = Vec::new();
    for program in merged(snap) {
        let window = windows.iter().find(|w| w.name.eq_ignore_ascii_case(&program.name));
        rows.push(Row {
            name: program.name.clone(),
            pid: program.pid,
            title: window.map(|w| w.title.clone()).unwrap_or_default(),
            slot: settings.fps_slot(&program.name),
            color: view.color(settings, &program.name),
            card: card_of(program.pid),
            program: Some(program.clone()),
            open: true,
            minimised: window.is_some_and(|w| w.minimised),
        });
    }
    let silent = windows.into_iter().map(|window| (window, true));
    let closed = settings.fps_watched().into_iter().map(|(_, name)| {
        let window = Windowed { name: name.to_owned(), pid: 0, title: String::new(), minimised: false };
        (window, false)
    });
    for (window, open) in silent.chain(closed) {
        let Windowed { name, pid, title, minimised } = window;
        if rows.iter().any(|row| row.name.eq_ignore_ascii_case(&name)) {
            continue;
        }
        // a program that is watched can be open without a window
        let process = snap.processes.iter().find(|p| p.pid == pid || p.name.eq_ignore_ascii_case(&name));
        rows.push(Row {
            pid: process.map_or(pid, |p| p.pid),
            card: process.map(|p| p.gpu_pct),
            open: open || process.is_some(),
            slot: settings.fps_slot(&name),
            color: view.color(settings, &name),
            program: None,
            title,
            name,
            minimised,
        });
    }
    rows
}

// ---- the page ---------------------------------------------------------------------------------

pub fn fps_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.fps_app.clone();
    let mut view = std::mem::take(&mut state.fps);
    let running = cx.snap.fps.running;
    if running && state.settings.fps_watched().is_empty() {
        view.seat(cx.snap, &state.settings);
    }
    let mut rows = gather(ui, cx.snap, &state.settings, &view);
    let now = ui.input(|i| i.time);
    view.arrange(&mut rows, now);

    card(ui, |ui| hero(ui, cx, state, &mut view, &rows));
    ui.add_space(GAP);
    let height = if cx.fit {
        ui.available_height()
    } else {
        crate::tabs::left_in_view(ui).max(420.0)
    };
    if view.history {
        fps_past::page(ui, cx, state, &mut view.past, height);
    } else if running {
        live(ui, cx, state, &mut view, rows, height);
    } else {
        start(ui, cx, state, &mut view, &rows, height);
    }
    state.fps = view;
    if state.settings.fps_app != before {
        state.actions.settings_changed = true;
    }
}

/// Everything while the measurement runs: the list and the last minute on the left, the details of
/// one program on the right; one below the other in a narrow window.
fn live(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, rows: Vec<Row>, height: f32) {
    let main = target(cx.snap, &state.settings).map(|p| p.name.clone());
    let listed: Vec<&Row> = rows
        .iter()
        .filter(|row| match view.quick {
            Quick::All => true,
            Quick::Drawing => row.draws(),
            Quick::Watched => row.slot.is_some(),
            Quick::Still => !row.draws(),
        })
        .collect();
    let by_name = |name: &Option<String>| name.as_ref().and_then(|name| rows.iter().find(|row| row.name == *name));
    let chosen = by_name(&view.choice).or_else(|| by_name(&main)).or_else(|| rows.first());

    let width = ui.available_width();
    let wanted = list_height(listed.len().max(3)) + 45.0;
    let (list, graph, about);
    if width >= SIDE_BY_SIDE {
        // a page that scrolls shows the details in full
        let least = if cx.fit { 0.0 } else { 640.0 };
        let (area, _) = ui.allocate_exact_size(vec2(width, height.max(least)), Sense::hover());
        let details = (width * 0.4).clamp(390.0, 620.0);
        let left = area.with_max_x(area.right() - details - GAP);
        list = left.with_max_y(left.top() + wanted.min(0.6 * area.height()));
        graph = left.with_min_y(list.bottom() + GAP);
        about = area.with_min_x(left.right() + GAP);
    } else {
        let room = height - 2.0 * GAP;
        let heights = if cx.fit {
            let list = wanted.min(room * 0.34);
            let graph = (room * 0.28).min(220.0);
            [list, graph, room - list - graph]
        } else {
            [wanted.min(260.0), 210.0, (room - wanted.min(260.0) - 210.0).max(560.0)]
        };
        let (area, _) = ui.allocate_exact_size(vec2(width, heights.iter().sum::<f32>() + 2.0 * GAP), Sense::hover());
        list = area.with_max_y(area.top() + heights[0]);
        graph = Rect::from_min_size(pos2(area.left(), list.bottom() + GAP), vec2(width, heights[1]));
        about = area.with_min_y(graph.bottom() + GAP);
    }

    let now = ui.input(|i| i.time);
    let drawing = rows.iter().filter(|row| row.draws()).count();
    let paused = rows.iter().filter(|row| row.paused()).count();
    let note = match paused {
        _ if now < view.full_until => "all six places are taken: untick one first".to_owned(),
        0 => format!("{drawing} of {} draw now", rows.len()),
        _ => format!("{drawing} of {} draw now, {paused} paused", rows.len()),
    };
    let chosen_name = chosen.map_or("", |row| row.name.as_str());
    panel(ui, list, "PROGRAMS", Some(&note), |ui| programs(ui, state, view, &listed, chosen_name, cx.utc_offset));

    // the last minute of a paused program is over, so it stands alone in the graph
    let alone = chosen.filter(|row| row.paused());
    let mut lines: Vec<(String, Color32, Arc<Minute>)> = Vec::new();
    let mut colored: Vec<&Row> = rows.iter().filter(|row| row.color.is_some() && alone.map_or(true, |only| only.name == row.name)).collect();
    colored.sort_by_key(|row| COLORS.iter().position(|color| Some(*color) == row.color));
    for row in colored {
        if let (Some(program), Some(color)) = (&row.program, row.color) {
            lines.push((row.shown().to_owned(), color, Arc::clone(&program.minute)));
        }
    }
    if let Some((row, program)) = chosen.filter(|row| row.color.is_none()).and_then(|row| row.program.as_ref().map(|p| (row, p))) {
        lines.push((row.shown().to_owned(), MUTED(), Arc::clone(&program.minute)));
    }
    let when = if alone.is_some() { "the minute before it paused" } else { "last minute" };
    panel(ui, graph, "FRAME RATE", Some(when), |ui| {
        if lines.is_empty() {
            nothing_to_show(ui, Icon::Fps, "No frame rate to draw", silence(cx.snap));
        } else {
            let height = room(ui, 220.0).max(60.0);
            minute_plot(ui, "page", cx.utc_offset, &lines, height, height >= 100.0);
        }
    });

    panel(ui, about, "DETAILS", None, |ui| match chosen {
        Some(row) => details(ui, cx, state, view, row),
        None => nothing_to_show(ui, Icon::Fps, "No program to show", silence(cx.snap)),
    });
}

/// Height that is left in a panel; a sheet that is as tall as its content has none.
fn room(ui: &Ui, natural: f32) -> f32 {
    let height = ui.available_height();
    if height < 1.0e5 {
        height
    } else {
        natural
    }
}

fn list_height(lines: usize) -> f32 {
    LINE * (lines + 1) as f32
}

fn hero(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, rows: &[Row]) {
    let fps = &cx.snap.fps;
    let main = target(cx.snap, &state.settings).filter(|_| fps.running);
    let drawing = rows.iter().filter(|row| row.draws() && !row.desktop()).count();
    let watched = rows.iter().filter(|row| row.slot.is_some()).count();
    let (words, color) = match (fps.running, drawing) {
        (true, 0) if rows.iter().any(Row::paused) => ("Paused".to_owned(), MUTED()),
        (true, 0) => ("Nothing draws".to_owned(), MUTED()),
        (true, 1) => ("1 program draws".to_owned(), GREEN),
        (true, count) => (format!("{count} programs draw"), GREEN),
        (false, _) if fps.needs_admin => ("Needs administrator".to_owned(), AMBER),
        (false, _) if fps.error.is_some() => ("Not possible".to_owned(), RED),
        (false, _) if cx.want_fps.load(Relaxed) => ("Starting".to_owned(), MUTED()),
        _ => ("Off".to_owned(), DIM()),
    };
    // the programs with a color as tiles, the watched ones in the order of their places
    let has_tile = |row: &&Row| row.color.is_some() && (row.slot.is_some() || row.draws() || row.paused());
    let mut shown: Vec<&Row> = rows.iter().filter(|_| fps.running).filter(has_tile).collect();
    shown.sort_by_key(|row| (row.slot, COLORS.iter().position(|color| Some(*color) == row.color)));

    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let share = main.map_or(0.0, |p| (p.fps / screen_rate()).min(1.0));
            let share = tabs::anim(ui, Id::new("fps_ring"), share);
            let paused = main.is_some_and(|p| p.paused.is_some());
            let ring = main.and_then(|p| view.color(&state.settings, &p.name)).filter(|_| !paused);
            let ring = ring.unwrap_or(if paused { MUTED() } else { GREEN });
            let value = main.map_or("\u{2014}".to_owned(), |p| rate(p.fps));
            progress_ring(ui, 84.0, share, ring, &value, if paused { "paused" } else { "fps" });
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let width = ui.available_width();
            let free = (width - 330.0).max(0.0);
            // the more programs, the narrower their tiles
            let tiles = ((free / 138.0) as usize).min(shown.len());
            let tile_w = (free / tiles.max(1) as f32 - 8.0).clamp(130.0, 172.0);
            let text_w = width - tiles as f32 * (tile_w + 8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.allocate_ui_with_layout(vec2(text_w - 8.0, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w - 8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Frame rate").size(18.0).strong().color(TEXT()));
                        status_pill(ui, &words, color, false);
                    });
                    let text = if view.history { fps_past::sentence(ui) } else { in_a_sentence(cx, &state.settings, main, watched) };
                    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(MUTED())).wrap());
                });
                for row in shown.iter().take(tiles) {
                    if tile_of(ui, row, tile_w).on_hover_text("Shows its details").clicked() {
                        view.choice = Some(row.name.clone());
                    }
                }
            });
            controls(ui, cx, state, view, rows, watched);
        });
    });
}

/// What the page does now, in words.
fn in_a_sentence(cx: &TabCtx, settings: &UserSettings, main: Option<&FpsProcess>, watched: usize) -> String {
    let fps = &cx.snap.fps;
    if !fps.running {
        let text = if fps.needs_admin {
            "Windows shows the frames of other programs to administrators only."
        } else if fps.error.is_some() {
            "Windows refused the measurement. The card below says why."
        } else {
            "Measures every game and program that draws, all at the same time."
        };
        return text.to_owned();
    }
    let have_frames = watched_now(cx.snap, settings).len();
    let paused = main.is_some_and(|p| p.paused.is_some());
    let Some(main) = main.map(|p| if p.compositor { "the Windows desktop" } else { plain_name(&p.name) }) else {
        return silence(cx.snap).to_owned();
    };
    match watched {
        _ if paused => format!("{main} is paused: it runs but draws nothing, like a minimised game. Its last values stay here until it goes on."),
        0 => format!("Follows the program in front: {main}. Tick programs in the list to watch several at once."),
        _ if have_frames == 0 => format!("Nothing that is watched draws now. Until it does, {main} is followed."),
        1 => format!("Watches {main}. Tick more programs in the list to compare them."),
        count if settings.overlay_all_fps => format!("Watches {count} programs. The tile shows {main}, the overlay all of them."),
        count => format!("Watches {count} programs. The tile and the overlay show {main}."),
    }
}

/// The row of buttons in the head of the page.
fn controls(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, rows: &[Row], watched: usize) {
    let fps = &cx.snap.fps;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if etw::AVAILABLE {
            for (history, icon, name, tip) in [
                (false, Icon::Fps, "Now", "What draws at this moment"),
                (true, Icon::Clock, "History", "Every game session so far: frame rate, lows, temperatures and curves, day by day"),
            ] {
                if pill_button(ui, Some(icon), name, view.history == history, accent()).on_hover_text(tip).clicked() {
                    view.history = history;
                }
            }
            ui.add_space(8.0);
        }
        if view.history {
            fps_past::tools(ui, cx, state, &mut view.past);
            return;
        }
        if fps.running {
            let draw = rows.iter().filter(|row| row.draws()).count();
            for (quick, name, count, tip) in [
                (Quick::All, "All", rows.len(), "Every program that draws or has a window"),
                (Quick::Drawing, "Drawing", draw, "Programs that draw now"),
                (Quick::Watched, "Watched", watched, "Programs with a tick"),
                (Quick::Still, "At rest", rows.len() - draw, "Open programs that draw nothing, or only when something in them changes"),
            ] {
                if pill_button(ui, None, &format!("{name} {count}"), view.quick == quick, accent()).on_hover_text(tip).clicked() {
                    view.quick = quick;
                }
            }
            ui.add_space(8.0);
        }
        let tip = "Follows the program in front of the others; if it draws nothing, the one that draws the most frames. A click takes all ticks away.";
        if pill_button(ui, Some(Icon::Fps), "Automatic", watched == 0, accent()).on_hover_text(tip).clicked() {
            state.settings.fps_app.clear();
            view.order.clear();
        }
        let tip = "Shows the frame rates above the game. Ctrl + Shift + O does the same.";
        if pill_button(ui, Some(Icon::Expand), "Overlay", state.settings.overlay_visible, accent()).on_hover_text(tip).clicked() {
            state.actions.toggle_overlay = true;
        }
        let hidden_by = fullscreen::last().filter(|game| game.exclusive);
        let (text, color) = match &hidden_by {
            Some(game) => (format!("Overlay hidden by {}", game.name), AMBER),
            None => ("Overlay settings".to_owned(), MUTED()),
        };
        let icon = if hidden_by.is_some() { Icon::Warn } else { Icon::Gear };
        if ghost_button(ui, Some(icon), &text, color).on_hover_text("What it shows, where it stands, and what helps over full-screen games").clicked() {
            state.settings_view.open("Overlay");
            state.actions.open_settings = true;
        }
        if fps.running && ghost_button(ui, Some(Icon::Power), "Switch off", MUTED()).on_hover_text("Stops the measurement of frames and of the data use per program").clicked() {
            cx.want_fps.store(false, Relaxed);
        }
    });
}

/// A program as a tile in the head of the page.
fn tile_of(ui: &mut Ui, row: &Row, width: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 48.0), Sense::click());
    let color = row.color.unwrap_or(MUTED());
    let painter = ui.painter();
    let near = response.hovered() || response.has_focus();
    painter.rect_filled(rect, 6.0, color.gamma_multiply(if near { 0.18 } else { 0.08 }));
    painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 2.0, color);
    let left = rect.left() + 42.0;
    let room = rect.right() - 8.0 - left;
    let (name, font) = fit_text(painter, row.shown(), 12.5, 10.0, room, TEXT());
    painter.text(pos2(left, rect.top() + 17.0), Align2::LEFT_CENTER, name, font, TEXT());
    let ways = row.status();
    let (text, font) = fit_text(painter, best_wording(painter, &ways, 10.5, room), 10.5, 8.5, room, MUTED());
    painter.text(pos2(left, rect.top() + 33.0), Align2::LEFT_CENTER, text, font, MUTED());
    let icon = Rect::from_center_size(pos2(rect.left() + 23.0, rect.center().y), vec2(20.0, 20.0));
    appicon::draw_process(ui, icon, row.pid, &row.name, Color32::WHITE);
    named(response, row.shown()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The list itself.
fn programs(ui: &mut Ui, state: &mut TabState, view: &mut View, rows: &[&Row], chosen: &str, utc_offset: i64) {
    if rows.is_empty() {
        let (title, text) = match view.quick {
            Quick::Watched => ("Nothing is watched", "Tick programs under \"All\". Until then the game in front is followed."),
            Quick::Drawing => ("Nothing draws right now", "A game or a video shows up here as soon as it draws."),
            _ => ("No program", "Open programs show up here."),
        };
        nothing_to_show(ui, Icon::Fps, title, text);
        view.over_list = false;
        return;
    }
    let many_stutters = state.settings.thresholds.fps_stutters as f32;
    let mut ticked: Option<String> = None;
    let height = room(ui, list_height(rows.len()));
    let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
    let table = Table { clicks: Clicks::Choose, sort: view.sort, row: LINE, rest: 150.0, ..Table::new("fps_programs", &COLUMNS, height) };
    let answer = table.show(ui, rows.len(), &mut |line, pen| {
        let row = rows[line];
        pen.about(&row.name, row.name == chosen);
        pen.quiet(!row.draws());
        pen.tip(|| tip_of(row, utc_offset));
        if tick(pen, row) {
            ticked = Some(row.name.clone());
        }
        pen.process(row.pid, row.shown(), row.note());
        match (&row.program, pen.cell()) {
            (Some(program), Some(cell)) => trace(pen.ui, cell, program, row.color),
            _ => {}
        }
        numbers_of(pen, row, many_stutters);
    });
    view.over_list = zoom::pointer(ui).is_some_and(|at| place.contains(at));
    if let Some(line) = answer.clicked {
        view.choice = Some(rows[line].name.clone());
    }
    if let Some(column) = answer.heading {
        if column == 0 {
            view.sort = None; // the ticked ones first is the usual order
        } else {
            view.sort.get_or_insert(Sort::by(usize::MAX)).click(Some(column));
        }
        view.order.clear();
    }
    if let Some(name) = ticked {
        if state.settings.fps_toggle(&name) {
            view.order.clear();
        } else {
            view.full_until = ui.input(|i| i.time) + 4.0;
        }
    }
}

fn tip_of(row: &Row, utc_offset: i64) -> String {
    let mut text = row.shown().to_owned();
    if row.desktop() {
        text.push_str("\nWindows puts all windows together to one picture with this program (dwm).");
    } else if !row.title.is_empty() {
        text = format!("{text}\n{}", row.title);
    }
    if let Some(program) = row.program.as_ref().filter(|_| row.paused()) {
        let why = if row.minimised { "It is minimised" } else { "It runs but draws nothing" };
        return format!("{text}\n{why}. These are its last values, from {}.", when::time(program.last, utc_offset));
    }
    let how = match (&row.program, row.pace()) {
        _ if !row.open => "It is not open. Its frames show up here as soon as it draws.",
        (None, _) if row.minimised => "It is minimised and draws nothing.",
        (None, _) => "It draws nothing right now.",
        (_, Pace::Steady) => "It draws frame after frame.",
        (_, Pace::Bursts) => "It draws for moments: while something in it moves.",
        (_, Pace::Idle) => "It draws only when something in it changes.",
    };
    format!("{text}\n{how}")
}

/// The box that puts a program on the watch list; true when it was clicked.
fn tick(pen: &mut Pen, row: &Row) -> bool {
    let Some(cell) = pen.cell() else {
        return false;
    };
    let watched = row.slot.is_some();
    let what = format!("{} {}", if watched { "Stop watching" } else { "Watch" }, row.shown());
    let answer = named(pen.ui.interact(cell, Id::new(("fps_tick", &row.name)), Sense::click()), &what);
    let near = answer.hovered() || answer.has_focus();
    let painter = pen.ui.painter();
    let place = Rect::from_center_size(cell.center(), vec2(14.0, 14.0));
    let color = row.color.unwrap_or(accent());
    if watched {
        painter.rect_filled(place, 4.0, if near { color.gamma_multiply(0.8) } else { color });
        icons::draw(painter, place.shrink(2.5), Icon::Check, if dark() { Color32::BLACK } else { Color32::WHITE });
    } else {
        painter.rect_stroke(place, 4.0, stroke(1.2, if near { accent() } else { DIM().gamma_multiply(0.8) }), egui::StrokeKind::Inside);
        if let Some(color) = row.color {
            painter.circle_filled(place.center(), 3.0, color);
        }
    }
    answer.on_hover_text(what).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// The frame rate of the last minute, small.
fn trace(ui: &Ui, cell: Rect, program: &FpsProcess, color: Option<Color32>) {
    let values: Vec<f32> = program.minute.seconds.iter().map(|second| second.fps).collect();
    let top = values.iter().copied().filter(|v| v.is_finite()).fold(1.0, f32::max) * 1.1;
    sparkline_in(&ui.painter().with_clip_rect(cell.intersect(ui.clip_rect())), cell.shrink2(vec2(7.0, 4.0)), &values, top, color.unwrap_or(MUTED()), values.len(), false);
}

/// The cells with numbers, from "FPS" to the end of the line.
fn numbers_of(pen: &mut Pen, row: &Row, many_stutters: f32) {
    let text = |column: usize, form: &dyn Fn(f32) -> String| row.value(column).map_or(NOTHING.to_owned(), form);
    match row.color {
        Some(color) if row.draws() => pen.colored_number(&text(3, &rate), color),
        _ => pen.number(&text(3, &rate)),
    }
    pen.number(&text(4, &rate));
    pen.number(&text(5, &rate));
    pen.number(&text(6, &milliseconds));
    pen.number(&text(7, &milliseconds));
    match row.value(8) {
        Some(count) if count >= many_stutters => pen.colored_number(&format!("{count:.0}"), AMBER),
        _ => pen.number(&text(8, &|count| format!("{count:.0}"))),
    }
    match row.card {
        Some(load) if load >= 0.5 => pen.share(&format!("{load:.0} %"), load / 100.0, NV_GREEN),
        _ => pen.number(NOTHING),
    }
    match row.value(10) {
        Some(load) if load >= 92.0 => pen.colored_number(&format!("{load:.0} %"), AMBER),
        _ => pen.number(&text(10, &|load| format!("{load:.0} %"))),
    }
    pen.text(row.program.as_ref().map_or(NOTHING, |p| api(p.source)));
}

pub(crate) fn milliseconds(ms: f32) -> String {
    if ms >= 100.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{ms:.1} ms")
    }
}

// ---- the details of one program ---------------------------------------------------------------

fn details(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, row: &Row) {
    head(ui, row);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let watched = row.slot.is_some();
        let (icon, text) = if watched { (Icon::Close, "Stop watching") } else { (Icon::Check, "Watch") };
        let clicked = if watched {
            ghost_button(ui, Some(icon), text, MUTED()).clicked()
        } else {
            action_button(ui, Some(icon), text, accent(), true).on_hover_text("Gives it a color, a line in the graph and a row in the overlay").clicked()
        };
        if clicked {
            if state.settings.fps_toggle(&row.name) {
                view.order.clear();
            } else {
                view.full_until = ui.input(|i| i.time) + 4.0;
            }
        }
        if row.open && ghost_button(ui, Some(Icon::List), "Open in Processes", MUTED()).clicked() {
            state.processes.find(&row.name);
            state.actions.open_tab = Some(Tab::Processes);
        }
        if let Some(program) = &row.program {
            if ghost_button(ui, Some(Icon::Doc), "Copy numbers", MUTED()).clicked() {
                ui.ctx().copy_text(as_text(row, program, cx.utc_offset));
            }
        }
        if fps_past::has(ui, Some(&row.name)) && ghost_button(ui, Some(Icon::Clock), "Its history", MUTED()).on_hover_text("All sessions of this game so far").clicked() {
            view.past.look_at(&row.name);
            view.history = true;
        }
    });
    ui.add_space(2.0);
    let Some(program) = &row.program else {
        let (title, text) = match (row.open, row.minimised) {
            (true, true) => ("It is minimised", "A minimised program draws nothing. Open it, and its frames show up here at once."),
            (true, false) => ("It draws nothing right now", "Bring it to the front, or start something in it: the frames show up here at once."),
            _ => ("It is not open", "Its frames show up here as soon as it runs and draws. Until then the game in front is followed."),
        };
        nothing_to_show(ui, Icon::Fps, title, text);
        return;
    };

    let paused = program.paused.is_some();
    let gpu = card_of(cx.snap, program.pid);
    let load = gpu.and_then(tabs::gpu_load);
    let (icon, color, text) = if paused {
        let why = if row.minimised { "it is minimised and draws nothing" } else { "it runs but draws nothing" };
        let since = when::time(program.last, cx.utc_offset);
        let text = format!("Paused: {why}. These are its last values, from {since}. They go on as soon as it draws again.");
        (Icon::Pause, BLUE, text)
    } else {
        let hz = screen_rate();
        let held = held_by(program.minute.pace, program.fps, program.minute.even, hz, load, program.thread_pct);
        verdict(held, program, hz, load, cx.snap.power.ac_online == Some(false))
    };
    notice(ui, icon, color, &text);

    let minute = &program.minute;
    let number = |value: Option<f32>, form: &dyn Fn(f32) -> String| value.map_or("\u{2014}".to_owned(), form);
    let steady = program.steady();
    let color = row.color.unwrap_or(accent());
    // green is even, amber is what the eye notices
    let judged = |value: Option<f32>, uneven: &dyn Fn(f32) -> bool| match value {
        Some(value) if uneven(value) => AMBER,
        Some(_) => GREEN,
        None => MUTED(),
    };
    let (low, lowest) = (program.low_1pct(), program.low_01pct());
    let worst = steady.then_some(minute.worst_ms);
    let late = steady.then_some(minute.stutters as f32);
    let many = state.settings.thresholds.fps_stutters as f32;
    let much_less = |low: f32| low < 0.6 * program.fps;
    ui.add_space(2.0);
    number_tiles(
        ui,
        88.0,
        &[
            (rate(program.fps), if paused { "last fps" } else { "fps now" }, color, COLUMNS[3].tip.to_owned()),
            (number(low, &rate), "1 % low", judged(low, &much_less), COLUMNS[4].tip.to_owned()),
            (number(lowest, &rate), "0.1 % low", judged(lowest, &much_less), COLUMNS[5].tip.to_owned()),
            (number(program.frame_ms(), &milliseconds), "per frame", if program.frame_ms().is_some() { BLUE } else { MUTED() }, COLUMNS[6].tip.to_owned()),
            (number(worst, &milliseconds), "longest wait", judged(worst, &|ms| ink_of(ms, minute.median_ms, GREEN) != GREEN), COLUMNS[7].tip.to_owned()),
            (number(late, &|n| format!("{n:.0}")), "stutters", judged(late, &|n| n >= many), COLUMNS[8].tip.to_owned()),
        ],
    );
    ui.add_space(2.0);

    if !paused {
        // the limits next to the frame rate: whichever is full holds it back
        let share = |value: Option<f32>| value.map(|v| (v / 100.0).clamp(0.0, 1.0));
        let percent = |value: Option<f32>| value.map_or("not known".to_owned(), |v| format!("{v:.0} %"));
        let ink = |value: Option<f32>, full: f32| if value.is_some_and(|v| v >= full) { AMBER } else { accent() };
        let name = gpu.map_or("Graphics card", |g| g.name.as_str());
        let thread = program.thread_pct;
        hbar(ui, name, &percent(load), share(load), ink(load, 94.0));
        hbar(ui, "Its busiest processor thread", &percent(thread), share(thread), ink(thread, 92.0));
        if let Some((Some(used), total)) = gpu.map(tabs::gpu_vram).filter(|(_, total)| *total > 0) {
            let filled = used as f32 / total as f32;
            let words = format!("{} of {}", fmt_bytes(used), fmt_bytes(total));
            hbar(ui, "Memory of the card", &words, Some(filled), if filled >= 0.95 { AMBER } else { accent() });
        }
    }

    let recent = view.recent(cx.snap.seq, program);
    let even = steady && !minute.spread.is_empty();
    // the two pictures share what is left
    let caption_h = CAPTION + ui.spacing().item_spacing.y * 2.0;
    let left = room(ui, 420.0) - 4.0 - if even { 2.0 * caption_h } else { caption_h };
    let (first, second) = if even { ((left * 0.58).max(74.0), (left * 0.42).max(60.0)) } else { (left.clamp(74.0, 320.0), 0.0) };
    ui.add_space(4.0);
    caption(ui, "TIME OF EVERY FRAME", if paused { "its last 10 seconds" } else { "last 10 seconds" });
    frame_times(ui, Id::new("fps_frames"), &recent, program, color, first);
    if even {
        caption(ui, "HOW EVENLY THEY COME", &format!("{:.0} % close to {}", minute.even * 100.0, milliseconds(minute.median_ms)));
        spread(ui, Id::new("fps_spread"), minute, second);
    }
}

const CAPTION: f32 = 13.0;

/// The heading of a picture inside a card, with a remark at its right end.
fn caption(ui: &mut Ui, title: &str, remark: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), CAPTION), Sense::hover());
    let painter = ui.painter();
    let title = painter.text(rect.left_center(), Align2::LEFT_CENTER, title, FontId::proportional(9.5), accent());
    let (remark, font) = fit_text(painter, remark, 9.5, 8.0, (rect.right() - title.right() - 12.0).max(20.0), DIM());
    painter.text(rect.right_center(), Align2::RIGHT_CENTER, remark, font, DIM());
}

/// Icon, name, window title and where it stands.
fn head(ui: &mut Ui, row: &Row) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let path = appicon::path_of(ui.ctx(), row.pid, &row.name).unwrap_or_default();
    appicon::draw_large(ui, Rect::from_min_size(rect.min + vec2(0.0, 2.0), vec2(40.0, 40.0)), &path, &row.name, Color32::WHITE);
    let mut lines = vec![(row.shown().to_owned(), 16.0, TEXT())];
    if !row.title.is_empty() && row.title != row.name {
        lines.push((row.title.clone(), 11.0, TEXT().gamma_multiply(0.85)));
    }
    let mut facts: Vec<String> = Vec::new();
    if row.open && row.pid != 0 {
        facts.push(format!("PID {}", row.pid));
    }
    if let Some(program) = &row.program {
        facts.push(api(program.source).to_owned());
    }
    if let Some(card) = row.card.filter(|load| *load >= 0.5) {
        facts.push(format!("{card:.0} % of the graphics card"));
    }
    if !row.open {
        facts.push("not open".to_owned());
    }
    lines.push((facts.join("  \u{b7}  "), 10.5, MUTED()));
    let painter = ui.painter();
    let left = rect.left() + 52.0;
    let steps: f32 = lines.iter().map(|(_, size, _)| size + 3.0).sum();
    let mut y = rect.center().y - steps / 2.0;
    for (text, size, ink) in lines {
        let (text, font) = fit_text(painter, &text, size, (size * 0.8).max(9.5), rect.right() - left, ink);
        painter.text(pos2(left, y + (size + 3.0) / 2.0), Align2::LEFT_CENTER, text, font, ink);
        y += size + 3.0;
    }
}

/// The numbers of a program for the clipboard.
fn as_text(row: &Row, program: &FpsProcess, utc_offset: i64) -> String {
    let minute = &program.minute;
    let mut lines = vec![format!("{} (PID {}, {})", row.shown(), program.pid, api(program.source))];
    if program.paused.is_some() {
        lines.push(format!("Paused; its last values, from {}", when::time(program.last, utc_offset)));
    }
    lines.push(format!("Frame rate: {} fps", rate(program.fps)));
    if program.steady() {
        let mut add = |name: &str, value: Option<f32>| {
            if let Some(value) = value {
                lines.push(format!("{name}: {} fps", rate(value)));
            }
        };
        add("1 % low", program.low_1pct());
        add("0.1 % low", program.low_01pct());
        lines.push(format!("Usual frame time: {:.2} ms", minute.median_ms));
        lines.push(format!("Longest frame: {:.1} ms", minute.worst_ms));
        lines.push(format!("Stutters: {} in {} frames", minute.stutters, minute.frames));
    } else {
        lines.push(format!("{} frames in the last minute; it draws only when something changes", minute.frames));
    }
    lines.join("\n")
}

/// The graphics card a program draws with: the one it loads most, else the first.
fn card_of(snap: &Snapshot, pid: u32) -> Option<&GpuSample> {
    let share = |gpu: &GpuSample| gpu.procs.iter().filter(|p| p.pid == pid).map(|p| p.pct).fold(0.0, f32::max);
    let mut best: Option<(&GpuSample, f32)> = None;
    for gpu in &snap.gpus {
        let load = share(gpu);
        if best.map_or(true, |(_, most)| load > most) {
            best = Some((gpu, load));
        }
    }
    best.map(|(gpu, _)| gpu)
}

/// What holds a frame rate where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    /// It draws only when something changes.
    OnChange,
    Moments,
    ByScreen,
    /// More frames than the screen can show.
    PastScreen,
    ByCard,
    ByProcessor,
    /// A limit in the game or the driver at this rate.
    ByCap(f32),
    Open,
}

/// `card` and `thread` in %: load of the graphics card and of the program's busiest thread.
fn held_by(pace: Pace, fps: f32, even: f32, hz: f32, card: Option<f32>, thread: Option<f32>) -> Held {
    const CAPS: [f32; 13] = [24.0, 30.0, 40.0, 45.0, 48.0, 50.0, 60.0, 72.0, 75.0, 90.0, 100.0, 120.0, 144.0];
    match pace {
        Pace::Idle => return Held::OnChange,
        Pace::Bursts => return Held::Moments,
        Pace::Steady => {}
    }
    let card = card.unwrap_or(0.0);
    let cap = CAPS.into_iter().find(|cap| (fps - cap).abs() <= cap * 0.015);
    if (fps - hz).abs() <= (hz * 0.03).max(1.0) {
        Held::ByScreen
    } else if fps > hz {
        Held::PastScreen
    } else if card >= 94.0 {
        Held::ByCard
    } else if thread.is_some_and(|load| load >= 92.0) && card < 85.0 {
        Held::ByProcessor
    } else if let Some(cap) = cap.filter(|_| even >= 0.85) {
        Held::ByCap(cap)
    } else {
        Held::Open
    }
}

/// The same in words, with what can be done about it.
fn verdict(held: Held, program: &FpsProcess, hz: f32, card: Option<f32>, on_battery: bool) -> (Icon, Color32, String) {
    let (icon, color, mut text) = match held {
        Held::OnChange => (Icon::Info, MUTED(), "Draws only when something in it changes. That is normal for a program that is not a game, and it saves power.".to_owned()),
        Held::Moments => (Icon::Info, BLUE, format!("Draws for moments, while something in it moves: about {} frames per second then.", rate(program.fps))),
        Held::ByScreen => (Icon::Check, GREEN, format!("Reaches the full rate of your screen, {hz:.0} Hz.")),
        Held::PastScreen => {
            let card = card.map_or(String::new(), |load| format!(" The graphics card works at {load:.0} % for it."));
            (Icon::Check, GREEN, format!("Faster than your screen, which shows {hz:.0} a second. A limit at {hz:.0} keeps the PC cooler and quieter.{card}"))
        }
        Held::ByCard => (Icon::Chip, AMBER, "The graphics card is the limit. A lower resolution, or less shadows and effects, bring more frames.".to_owned()),
        Held::ByProcessor => (Icon::Chip, AMBER, "The processor is the limit: one of its threads is full. Less view distance, crowds or physics help; a lower resolution does not.".to_owned()),
        Held::ByCap(cap) => (Icon::Check, GREEN, format!("Held at {cap:.0} by a limit in the game or the driver, or by vertical sync.")),
        Held::Open => (Icon::Info, BLUE, "Neither the graphics card nor a processor thread is full. It waits for memory, disk or network, or it has a limit of its own.".to_owned()),
    };
    if program.steady() {
        if program.minute.stutters >= 3 {
            text.push_str(&format!(" {} frames came late within the last minute.", program.minute.stutters));
        }
        if on_battery {
            text.push_str(" On battery, Windows and the driver hold the speed back.");
        }
    }
    (icon, color, text)
}

/// How far a frame is from the usual time, as a color.
fn ink_of(ms: f32, usual: f32, normal: Color32) -> Color32 {
    if ms > 2.5 * usual && ms >= 8.0 {
        RED
    } else if ms > 1.5 * usual && ms >= 5.0 {
        AMBER
    } else {
        normal
    }
}

/// The time of every single frame of the last seconds; of a paused program: its last ones. Steps,
/// because a frame stands on the screen until the next one comes; a rest of the program is a gap.
fn frame_times(ui: &mut Ui, id: Id, recent: &Recent, program: &FpsProcess, color: Color32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, chart_bg());
    let area = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 8.0), pos2(rect.right() - 46.0, rect.bottom() - 18.0));
    let small = FontId::proportional(9.5);
    let start = recent.until - SPAN;
    let x_of = |t: f64| area.left() + ((t - start) / SPAN) as f32 * area.width();
    let paused = program.paused.is_some();
    let (first, last) = if paused { ("10 s before", "last frame") } else { ("10 s ago", "now") };
    for (share, text, side) in [(0.0, first, Align2::LEFT_CENTER), (0.5, "5 s", Align2::CENTER_CENTER), (1.0, last, Align2::RIGHT_CENTER)] {
        let x = area.left() + share * area.width();
        painter.line_segment([pos2(x, area.top()), pos2(x, area.bottom())], stroke(1.0, grid_color()));
        painter.text(pos2(x, rect.bottom() - 9.0), side, text, small.clone(), DIM());
    }
    painter.line_segment([area.left_bottom(), area.right_bottom()], stroke(1.0, grid_color()));

    // longer waits are rests, not frames
    let rest = if program.steady() { 2000.0 } else { 250.0 };
    let mut times: Vec<f32> = recent.frames.iter().map(|(_, ms)| *ms).filter(|ms| *ms < rest).collect();
    if times.len() < 20 {
        for (t, _) in recent.frames.iter().filter(|(t, _)| *t >= start) {
            let x = x_of(*t);
            painter.line_segment([pos2(x, area.bottom()), pos2(x, area.bottom() - (area.height() * 0.45).min(40.0))], stroke(1.6, color));
        }
        let span = if paused { "its last 10 seconds" } else { "the last 10 seconds" };
        let text = match recent.frames.len() {
            0 => format!("No frame in {span}"),
            1 => format!("1 frame in {span}"),
            count => format!("{count} frames in {span}"),
        };
        painter.text(pos2(area.center().x, area.top() + 6.0), Align2::CENTER_TOP, text, FontId::proportional(11.0), MUTED());
        return;
    }
    times.sort_by(f32::total_cmp);
    let usual = times[times.len() / 2];
    let late = times[(times.len() * 99 / 100).min(times.len() - 1)];
    let worst = times[times.len() - 1];
    let mut top = (late * 1.3).max(usual * 2.2).max(5.0);
    if worst <= top * 1.6 {
        top = top.max(worst * 1.05);
    }
    let y_of = |ms: f32| area.bottom() - (ms / top).min(1.0) * area.height();

    // lines at familiar frame rates, as many as have room
    let mut taken: Vec<f32> = Vec::new();
    for fps in [60.0, 30.0, 120.0, 240.0, 15.0, 144.0, 90.0, 20.0, 10.0, 5.0, 2.0] {
        let y = y_of(1000.0 / fps);
        if 1000.0 / fps < top && taken.iter().all(|other| (other - y).abs() >= 14.0) && area.bottom() - y >= 6.0 {
            painter.line_segment([pos2(area.left(), y), pos2(area.right(), y)], stroke(1.0, grid_color()));
            painter.text(pos2(area.right() + 5.0, y), Align2::LEFT_CENTER, format!("{fps:.0} fps"), small.clone(), DIM());
            taken.push(y);
        }
    }

    // the shortest and the longest frame at every point of the width
    let columns = (area.width() as usize).max(1);
    let mut span = vec![(f32::MAX, 0.0f32); columns];
    let column = |t: f64| (((t - start) / SPAN).clamp(0.0, 1.0) * (columns - 1) as f64) as usize;
    let mut cut: Option<(f32, f32)> = None;
    for (t, ms) in &recent.frames {
        if *t < start || *ms >= rest {
            continue;
        }
        for (low, high) in &mut span[column(t - *ms as f64 / 1000.0)..=column(*t)] {
            *low = low.min(*ms);
            *high = high.max(*ms);
        }
        if *ms > top && cut.map_or(true, |(_, most)| *ms > most) {
            cut = Some((x_of(*t), *ms));
        }
    }
    let step = area.width() / columns as f32;
    let mut mesh = Mesh::default();
    for (at, (low, high)) in span.into_iter().enumerate() {
        if high <= 0.0 {
            continue;
        }
        let (left, right) = (area.left() + at as f32 * step, area.left() + (at + 1) as f32 * step);
        let ink = ink_of(high, usual, color);
        let (upper, lower) = (y_of(high) - 0.8, y_of(low) + 0.8);
        mesh.add_colored_rect(Rect::from_min_max(pos2(left, lower), pos2(right, area.bottom())), color.gamma_multiply(0.10));
        mesh.add_colored_rect(Rect::from_min_max(pos2(left, upper), pos2(right, lower)), ink);
    }
    painter.add(Shape::mesh(mesh));
    if let Some((x, ms)) = cut {
        // beside the frame that is longer than the picture is high
        let words = painter.layout_no_wrap(milliseconds(ms), small, TEXT());
        let right = x + 5.0;
        let left = if right + words.size().x <= area.right() { right } else { x - (ms as f64 / 1000.0 / SPAN) as f32 * area.width() - 5.0 - words.size().x };
        painter.galley(pos2(left, area.top() + 1.0), words, TEXT());
    }

    // what is under the pointer
    let Some(at) = zoom::pointer(ui).filter(|at| rect.contains(*at) && area.x_range().contains(at.x)) else {
        return;
    };
    let t = start + ((at.x - area.left()) / area.width()) as f64 * SPAN;
    let next = recent.frames.partition_point(|(end, _)| *end < t);
    let mut lines = Vec::new();
    match recent.frames.get(next) {
        Some((end, ms)) if *ms < rest && end - *ms as f64 / 1000.0 <= t => {
            lines.push(Readout { text: format!("{}  \u{b7}  {} fps", milliseconds(*ms), rate(1000.0 / ms.max(0.01))), color: TEXT(), dot: Some(ink_of(*ms, usual, color)) });
        }
        _ => lines.push(Readout::plain("no frame".to_owned(), MUTED())),
    }
    let since = if paused { "before the end" } else { "ago" };
    lines.push(Readout::plain(format!("{:.1} s {since}", recent.until - t), DIM()));
    painter.line_segment([pos2(at.x, area.top()), pos2(at.x, area.bottom())], stroke(1.0, MUTED().gamma_multiply(0.6)));
    chart::readout(ui, id, rect, at.x, &lines);
}

/// How many frames took how long: one narrow hill means even, a long tail means it stutters.
pub(crate) fn spread(ui: &mut Ui, id: Id, minute: &Minute, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, chart_bg());
    let area = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 8.0), pos2(rect.right() - 8.0, rect.bottom() - 18.0));
    painter.line_segment([area.left_bottom(), area.right_bottom()], stroke(1.0, grid_color()));
    let count = minute.spread.len();
    let most = minute.spread.iter().copied().fold(0.0, f32::max);
    if count < 2 || most <= 0.0 {
        return;
    }
    let step = area.width() / count as f32;
    let time_at = |column: usize| column as f32 * minute.spread_step;
    let pointed = zoom::pointer(ui).filter(|at| rect.contains(*at) && area.x_range().contains(at.x));
    let near = pointed.map(|at| (((at.x - area.left()) / step) as usize).min(count - 1));
    for (column, share) in minute.spread.iter().enumerate() {
        let left = area.left() + column as f32 * step;
        if near == Some(column) {
            painter.rect_filled(Rect::from_min_max(pos2(left, area.top()), pos2(left + step, area.bottom())), 2.0, faint(10));
        }
        if *share <= 0.0 {
            continue;
        }
        let tall = (share / most * area.height()).max(2.0);
        let color = ink_of(time_at(column).max(minute.spread_step), minute.median_ms, GREEN);
        painter.rect_filled(Rect::from_min_max(pos2(left + 1.0, area.bottom() - tall), pos2(left + step - 1.0, area.bottom())), 1.5, color);
    }
    let font = FontId::proportional(9.5);
    let y = rect.bottom() - 9.0;
    let middle = |column: usize| area.left() + (column as f32 + 0.5) * step;
    painter.text(pos2(area.left(), y), Align2::LEFT_CENTER, "0 ms", font.clone(), DIM());
    painter.text(pos2(middle(12), y), Align2::CENTER_CENTER, format!("{} usual", milliseconds(time_at(12))), font.clone(), MUTED());
    painter.text(pos2(middle(24), y), Align2::CENTER_CENTER, milliseconds(time_at(24)), font.clone(), DIM());
    painter.text(pos2(area.right(), y), Align2::RIGHT_CENTER, format!("{:.0}+ ms", time_at(count - 1)), font, DIM());
    if let (Some(at), Some(column)) = (pointed, near) {
        let share = minute.spread[column] * 100.0;
        let share = if share > 0.0 && share < 1.0 { "less than 1 %".to_owned() } else { format!("{share:.0} %") };
        let time = if column == count - 1 { format!("longer than {}", milliseconds(time_at(column) - minute.spread_step / 2.0)) } else { format!("about {}", milliseconds(time_at(column))) };
        chart::readout(ui, id, rect, at.x, &[Readout::plain(format!("{share} of the frames"), TEXT()), Readout::plain(time, MUTED())]);
    }
}

// ---- before the measurement runs --------------------------------------------------------------

/// The page while nothing is measured: what it can do, the switch, and the programs to choose from.
fn start(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, rows: &[Row], height: f32) {
    let mut facts = vec![
        (Icon::Fps, "Every game and program", "DirectX 9 to 12, Vulkan and OpenGL games, browsers, video calls, and the desktop itself."),
        (Icon::Chart, "More than one number", "1 % and 0.1 % lows, the time of every frame, the longest waits, stutters, and what holds the frame rate back."),
        (Icon::Grid, "Several at the same time", "Tick up to six programs. Each has its own color, line and numbers here, on the dashboard and in the overlay."),
        (Icon::Shield, "Nothing is put into a game", "Pulse reads what Windows notes down about every frame. It does not open, change or slow down the game."),
    ];
    if !cx.elevated {
        facts.push((Icon::User, "Why administrator", "Windows gives these notes to administrators only. Pulse asks once and opens again at the same place."));
    }

    let width = ui.available_width();
    let (left, right);
    // title, heading, switch and its text, above the boxes
    const ABOVE: f32 = 150.0;
    if width >= SIDE_BY_SIDE {
        let list = (width * 0.4).clamp(390.0, 620.0);
        let least = if cx.fit { 0.0 } else { ABOVE + facts_height(ui, &facts, width - list - GAP - 24.0) };
        let (area, _) = ui.allocate_exact_size(vec2(width, height.max(least)), Sense::hover());
        left = area.with_max_x(area.right() - list - GAP);
        right = area.with_min_x(left.right() + GAP);
    } else {
        let list = list_height(rows.len().clamp(3, 8)) + 45.0;
        let list = if cx.fit { list.min(height * 0.45) } else { list };
        let least = if cx.fit { 0.0 } else { ABOVE + facts_height(ui, &facts, width - 24.0) + GAP + list };
        let (area, _) = ui.allocate_exact_size(vec2(width, height.max(least)), Sense::hover());
        left = area.with_max_y(area.bottom() - list - GAP);
        right = area.with_min_y(left.bottom() + GAP);
    }
    panel(ui, left, "FRAME RATE OF EVERY GAME", None, |ui| {
        ui.label(RichText::new("See how fast and how evenly every game and program draws").size(16.0).strong().color(TEXT()));
        ui.add_space(4.0);
        ui.scope(|ui| {
            // the switch with its state; its own explanation stands right below
            tabs::fps_controls(ui, cx, state);
        });
        ui.add_space(6.0);
        fact_boxes(ui, &facts);
    });
    let none = rows.is_empty();
    panel(ui, right, "OPEN PROGRAMS", Some("tick what to watch"), |ui| {
        if none {
            nothing_to_show(ui, Icon::Fps, "No program is open", "Open programs show up here.");
        } else {
            let all: Vec<&Row> = rows.iter().collect();
            choose(ui, state, view, &all);
        }
    });
}

/// The open programs with their ticks only: there are no numbers yet.
fn choose(ui: &mut Ui, state: &mut TabState, view: &mut View, rows: &[&Row]) {
    const COLUMNS: [Column; 3] = [
        words("", 26.0, 0, "Tick the programs to watch, up to six. With none ticked the game in front is followed."),
        words("Program", 0.0, 0, "Programs that are open now"),
        numbers("Graphics", 70.0, 1, "How much of the graphics card it uses"),
    ];
    let mut ticked: Option<String> = None;
    let height = room(ui, list_height(rows.len()));
    let table = Table { clicks: Clicks::Choose, row: LINE, rest: 150.0, ..Table::new("fps_choose", &COLUMNS, height) };
    let answer = table.show(ui, rows.len(), &mut |line, pen| {
        let row = rows[line];
        pen.about(&row.name, row.slot.is_some());
        pen.tip(|| format!("{}\nClick to {}", row.shown(), if row.slot.is_some() { "take the tick away" } else { "watch it" }));
        if tick(pen, row) {
            ticked = Some(row.name.clone());
        }
        pen.process(row.pid, row.shown(), row.note());
        match row.card {
            Some(load) if load >= 0.5 => pen.share(&format!("{load:.0} %"), load / 100.0, NV_GREEN),
            _ => pen.number(NOTHING),
        }
    });
    // here a click anywhere on the line is a tick
    if let Some(name) = ticked.or_else(|| answer.clicked.map(|line| rows[line].name.clone())) {
        state.settings.fps_toggle(&name);
        view.order.clear();
    }
}

/// Room between two explanations.
const BETWEEN: f32 = 8.0;

/// How the explanations stand in this width: boxes side by side, lines, the width of a box, and
/// the height at which no text is cut.
fn fact_grid(ui: &Ui, facts: &[(Icon, &str, &str)], width: f32) -> (usize, usize, f32, f32) {
    let across = if width >= 520.0 { 2 } else { 1 };
    let down = facts.len().div_ceil(across);
    let box_w = (width - (across - 1) as f32 * BETWEEN) / across as f32;
    // a single box in the last line takes all of it
    let alone = facts.len() % across;
    let mut least: f32 = 58.0;
    for (at, (_, _, text)) in facts.iter().enumerate() {
        let whole = if at >= facts.len() - alone { width } else { box_w };
        let words = ui.painter().layout((*text).to_owned(), FontId::proportional(11.0), MUTED(), whole - 62.0);
        least = least.max(words.size().y + 34.0);
    }
    (across, down, box_w, least)
}

/// The height all explanations need in this width.
fn facts_height(ui: &Ui, facts: &[(Icon, &str, &str)], width: f32) -> f32 {
    let (_, down, _, least) = fact_grid(ui, facts, width);
    down as f32 * (least + BETWEEN)
}

/// Short explanations in boxes that share the free height.
fn fact_boxes(ui: &mut Ui, facts: &[(Icon, &str, &str)]) {
    let width = ui.available_width();
    let (across, down, box_w, least) = fact_grid(ui, facts, width);
    let free = room(ui, down as f32 * (90.0 + BETWEEN)) / down as f32 - BETWEEN;
    let height = free.clamp(least, 170.0f32.max(least));
    // large boxes carry larger letters
    let scale = if height >= 104.0 && box_w >= 380.0 { 1.15 } else { 1.0 };
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing, vec2(BETWEEN, BETWEEN));
    for line in facts.chunks(across) {
        ui.horizontal(|ui| {
            let width = if line.len() < across { width } else { box_w };
            for (icon, title, text) in line {
                let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                fact_box(ui, rect, *icon, title, text, scale);
            }
        });
    }
    ui.spacing_mut().item_spacing = gap;
}

fn fact_box(ui: &Ui, rect: Rect, icon: Icon, title: &str, text: &str, scale: f32) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 8.0, faint(6));
    let badge = pos2(rect.left() + 26.0 * scale, rect.center().y);
    painter.circle_filled(badge, 15.0 * scale, accent().gamma_multiply(0.14));
    icons::draw(&painter, Rect::from_center_size(badge, Vec2::splat(14.0 * scale)), icon, accent());
    let left = rect.left() + 52.0 * scale;
    let room = rect.right() - 10.0 - left;
    let title = painter.layout(title.to_owned(), FontId::proportional(12.5 * scale), TEXT(), room);
    let words = painter.layout(text.to_owned(), FontId::proportional(11.0 * scale), MUTED(), room);
    let top = rect.center().y - (title.size().y + 3.0 + words.size().y) / 2.0;
    let below = top + title.size().y + 3.0;
    painter.galley(pos2(left, top), title, TEXT());
    painter.galley(pos2(left, below), words, MUTED());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str, fps: f32, pace: Pace) -> FpsProcess {
        let minute = Minute { pace, ..Default::default() };
        FpsProcess { name: name.to_owned(), fps, source: "DXGI", compositor: name == "dwm", minute: Arc::new(minute), ..Default::default() }
    }

    fn snapshot(programs: Vec<FpsProcess>) -> Snapshot {
        let mut snap = Snapshot::default();
        snap.fps.running = true;
        snap.fps.processes = programs;
        snap
    }

    #[test]
    fn a_rate_is_explained_by_what_is_full() {
        let steady = |fps, even, card, thread| held_by(Pace::Steady, fps, even, 60.0, Some(card), Some(thread));
        assert_eq!(held_by(Pace::Idle, 0.6, 0.0, 60.0, Some(99.0), Some(99.0)), Held::OnChange);
        assert_eq!(held_by(Pace::Bursts, 40.0, 0.5, 60.0, None, None), Held::Moments);
        assert_eq!(steady(59.6, 0.97, 99.0, 20.0), Held::ByScreen);
        assert_eq!(steady(143.0, 0.8, 70.0, 95.0), Held::PastScreen);
        assert_eq!(steady(41.0, 0.7, 98.0, 40.0), Held::ByCard);
        assert_eq!(steady(41.0, 0.7, 50.0, 97.0), Held::ByProcessor);
        assert_eq!(steady(30.1, 0.95, 40.0, 30.0), Held::ByCap(30.0));
        assert_eq!(steady(30.1, 0.4, 40.0, 30.0), Held::Open, "uneven frames are not held at a rate");
        assert_eq!(held_by(Pace::Steady, 37.0, 0.9, 60.0, None, None), Held::Open);
    }

    #[test]
    fn the_watched_programs_come_first() {
        let snap = snapshot(vec![program("game", 143.0, Pace::Steady), program("chrome", 60.0, Pace::Steady), program("dwm", 60.0, Pace::Steady)]);
        let mut settings = UserSettings::default();
        settings.fps_app.clear();
        assert_eq!(target(&snap, &settings).unwrap().name, "game");
        assert!(watched_now(&snap, &settings).is_empty());
        assert!(settings.fps_toggle("Chrome.exe"));
        assert!(settings.fps_toggle("dwm"));
        assert!(settings.fps_toggle("closed"));
        assert_eq!(target(&snap, &settings).unwrap().name, "chrome");
        let watched: Vec<(usize, &str)> = watched_now(&snap, &settings).into_iter().map(|(slot, p)| (slot, p.name.as_str())).collect();
        assert_eq!(watched, [(0, "chrome"), (1, "dwm")]);
    }

    #[test]
    fn colors_stay_with_their_programs() {
        let mut settings = UserSettings::default();
        settings.fps_app.clear();
        let mut view = View::default();
        view.seat(&snapshot(vec![program("a", 60.0, Pace::Steady), program("b", 30.0, Pace::Bursts), program("c", 0.5, Pace::Idle)]), &settings);
        assert_eq!(view.color(&settings, "a"), Some(COLORS[0]));
        assert_eq!(view.color(&settings, "b"), Some(COLORS[1]));
        assert_eq!(view.color(&settings, "c"), None);
        // the order turns around and one goes to rest: the colors stay
        view.seat(&snapshot(vec![program("b", 90.0, Pace::Steady), program("a", 0.5, Pace::Idle), program("d", 60.0, Pace::Steady)]), &settings);
        assert_eq!(view.color(&settings, "a"), Some(COLORS[0]));
        assert_eq!(view.color(&settings, "b"), Some(COLORS[1]));
        assert_eq!(view.color(&settings, "d"), Some(COLORS[2]));
    }

    #[test]
    fn lines_without_a_number_stand_at_the_end() {
        let row = |name: &str, fps: Option<f32>| Row {
            name: name.to_owned(),
            pid: 1,
            title: String::new(),
            program: fps.map(|fps| program(name, fps, Pace::Steady)),
            slot: None,
            color: None,
            card: None,
            open: true,
            minimised: false,
        };
        let mut rows = vec![row("silent", None), row("slow", Some(20.0)), row("fast", Some(90.0))];
        let names = |rows: &[Row]| rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        rows.sort_by(|a, b| compare(a, b, Some(Sort::by(3))));
        assert_eq!(names(&rows), ["fast", "slow", "silent"]);
        rows.sort_by(|a, b| compare(a, b, Some(Sort { column: 3, reversed: true })));
        assert_eq!(names(&rows), ["slow", "fast", "silent"]);
        rows.sort_by(|a, b| compare(a, b, None));
        assert_eq!(names(&rows), ["fast", "slow", "silent"]);
    }

    #[test]
    fn the_tile_names_the_other_watched_programs() {
        let snap = snapshot(vec![program("game", 143.2, Pace::Steady), program("Zoom", 0.6, Pace::Idle)]);
        let mut settings = UserSettings::default();
        settings.fps_app = "game|Zoom".to_owned();
        let (value, first, second, share) = tile(&snap, &settings);
        assert_eq!((value.as_str(), first.as_str(), second.as_str()), ("143 fps", "game", "Zoom 0.6"));
        assert!(share.unwrap() > 0.0);
    }

    #[test]
    fn a_paused_game_keeps_its_place_and_its_numbers() {
        let mut game = program("game", 143.2, Pace::Steady);
        game.paused = Some(Arc::new(Recent { until: 100.0, frames: Vec::new() }));
        let snap = snapshot(vec![game.clone(), program("Zoom", 0.6, Pace::Idle)]);
        let mut settings = UserSettings::default();
        settings.fps_app.clear();

        let (value, first, second, share) = tile(&snap, &settings);
        assert_eq!((value.as_str(), first.as_str(), second.as_str()), ("143 fps", "game", "paused, last values"));
        assert_eq!(share, None, "a rate from before says nothing about the screen now");
        let mut view = View::default();
        view.seat(&snap, &settings);
        assert_eq!(view.color(&settings, "game"), Some(COLORS[0]));

        let row = |name: &str, program: Option<FpsProcess>, minimised: bool| Row {
            name: name.to_owned(),
            pid: 1,
            title: "a title".to_owned(),
            program,
            slot: None,
            color: None,
            card: None,
            open: true,
            minimised,
        };
        let paused = row("game", Some(game.clone()), true);
        assert!(!paused.draws() && paused.paused());
        assert_eq!(paused.value(3), Some(143.2));
        assert_eq!(paused.status(), ["paused  \u{b7}  143 fps", "paused  \u{b7}  143"]);
        assert_eq!(paused.note(), "minimised, last values");

        let mut rows = vec![row("silent", None, true), paused, row("chat", Some(program("chat", 30.0, Pace::Steady)), false)];
        rows.sort_by(|a, b| compare(a, b, None));
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["chat", "game", "silent"]);
        assert_eq!((rows[0].note(), rows[2].note()), ("a title", "minimised"));
    }
}
