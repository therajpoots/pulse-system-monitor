//! Overview bar and all tabs.

use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense, Ui};

use crate::bench::BenchResult;
use crate::brand;
use crate::chart::{self, format_value};
use crate::finder;
use crate::heavy;
use crate::history;
use crate::plot;
use crate::sampler::Shared;
use crate::settings::UserSettings;
use crate::snapshot::*;
use crate::sources;
use crate::table::{numbers, unless_zero, words, Column, Table};
use crate::theme::*;
use crate::tile_art::{self, of_speed, Art, Picture};
use crate::widgets::*;
use crate::zoom;

pub struct TabCtx<'a> {
    pub snap: &'a Snapshot,
    pub info: &'a StaticInfo,
    pub shared: &'a Arc<Mutex<Shared>>,
    pub utc_offset: i64,
    pub interval_ms: u64,
    pub want_fps: &'a std::sync::atomic::AtomicBool,
    pub elevated: bool,
    pub args: &'a [String],
    pub settings: &'a UserSettings,
    /// Primary monitor size in points (for the overlay picker).
    pub monitor: egui::Vec2,
    /// Full-screen / maximised: card flows fill the body height instead of scrolling the page.
    pub fit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Overview,
    Diagnostics,
    Gpu,
    Cpu,
    Memory,
    Storage,
    Network,
    /// How much was loaded and sent so far.
    Data,
    Power,
    Fps,
    Training,
    History,
    Screen,
    Reliability,
    /// What is broken in Windows, and the repairs.
    Windows,
    Privacy,
    Alerts,
    Processes,
    Clean,
    /// Memory and pace for the program in front.
    Optimize,
    Control,
    Bench,
    System,
    Settings,
    /// Every performance counter as text; only with `--tab raw`, not in the strip.
    Raw,
}

impl Tab {
    /// The tabs of the strip, left to right.
    pub const ALL: &'static [Tab] = &[
        Tab::Overview,
        Tab::Diagnostics,
        Tab::Gpu,
        Tab::Cpu,
        Tab::Memory,
        Tab::Storage,
        Tab::Network,
        Tab::Data,
        Tab::Power,
        Tab::Fps,
        Tab::Training,
        Tab::History,
        Tab::Screen,
        Tab::Reliability,
        Tab::Windows,
        Tab::Privacy,
        Tab::Alerts,
        Tab::Processes,
        Tab::Clean,
        Tab::Optimize,
        Tab::Control,
        Tab::Bench,
        Tab::System,
        Tab::Settings,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Diagnostics => "Diagnosis",
            Tab::Gpu => "GPU",
            Tab::Cpu => "CPU",
            Tab::Memory => "Memory",
            Tab::Storage => "Storage",
            Tab::Network => "Network",
            Tab::Data => "Data usage",
            Tab::Power => "Power",
            Tab::Fps => "FPS",
            Tab::Training => "Load monitoring",
            Tab::History => "History",
            Tab::Screen => "Screen time",
            Tab::Reliability => "Reliability",
            Tab::Windows => "Windows health",
            Tab::Privacy => "Privacy",
            Tab::Alerts => "Alerts",
            Tab::Processes => "Processes",
            Tab::Clean => "Clean",
            Tab::Optimize => "Optimize",
            Tab::Control => "Control",
            Tab::Bench => "Benchmarks",
            Tab::System => "System",
            Tab::Settings => "Settings",
            Tab::Raw => "Raw",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Tab::Overview => "overview",
            Tab::Diagnostics => "diagnosis",
            Tab::Gpu => "gpu",
            Tab::Cpu => "cpu",
            Tab::Memory => "memory",
            Tab::Storage => "storage",
            Tab::Network => "network",
            Tab::Data => "data",
            Tab::Power => "power",
            Tab::Fps => "fps",
            Tab::Training => "training",
            Tab::History => "history",
            Tab::Screen => "screen",
            Tab::Reliability => "reliability",
            Tab::Windows => "windows",
            Tab::Privacy => "privacy",
            Tab::Alerts => "alerts",
            Tab::Processes => "processes",
            Tab::Clean => "clean",
            Tab::Optimize => "optimize",
            Tab::Control => "control",
            Tab::Bench => "bench",
            Tab::System => "system",
            Tab::Settings => "settings",
            Tab::Raw => "raw",
        }
    }
    /// What the tab is for, shown when the pointer rests on it.
    pub fn hint(self) -> &'static str {
        match self {
            Tab::Overview => "Every part of the PC on one page, with live graphs.",
            Tab::Diagnostics => "What is wrong or close to its limit right now, why, and what helps.",
            Tab::Gpu => "Load by engine, memory, clocks, power, heat and the programs on the card.",
            Tab::Cpu => "Load of every core, clock, waiting work and the programs behind it.",
            Tab::Memory => "What fills the memory, page faults and the modules in the slots.",
            Tab::Storage => "Speed, delay, health and free space of the drives.",
            Tab::Network => "Upload and download, ping, the apps behind the traffic and where they connect.",
            Tab::Data => "How much was downloaded and uploaded so far, by the day, the network and the program, and what is left of your limit.",
            Tab::Power => "Battery, charging, where the energy goes, and temperatures.",
            Tab::Fps => "Frame rate and frame times of the game or program you choose.",
            Tab::Training => "Every GPU job: how long, how hard, energy, cost, loss and time left.",
            Tab::History => "Graphs of every reading, for minutes or for months.",
            Tab::Screen => "How long you used every program and every website.",
            Tab::Reliability => "Crashes, driver resets and hardware errors on a time line, and the weekly health report.",
            Tab::Windows => "Program errors, missing DLLs, dead registry entries and holes in the protection, each with what repairs it.",
            Tab::Privacy => if cfg!(windows) { "Where your data goes and when, who uses the camera and the microphone, and which ways lead into this PC." } else { "Who uses the camera and the microphone, and which programs are worth a look." },
            Tab::Alerts => "What Pulse told you, what it watches for, and how it reaches you.",
            Tab::Processes => "Every program with its CPU, GPU, memory and disk use.",
            Tab::Clean => "Junk files, the biggest folders, and cleaning on a schedule.",
            Tab::Optimize => "Takes memory back from programs at rest, and lets the background step back while the processor is busy.",
            Tab::Control => here!("Profiles for heavy load, gaming and quiet, and what starts with Windows."),
            Tab::Bench => "Tests for CPU, memory, drive, GPU and network, compared with earlier results.",
            Tab::System => here!("Everything about the hardware and Windows."),
            Tab::Settings => "Look, refresh rate, widget, limits and data.",
            Tab::Raw => "Every counter Pulse reads, as text.",
        }
    }
    /// The strip leaves a small gap in front of these.
    pub fn starts_group(self) -> bool {
        matches!(self, Tab::Gpu | Tab::Training | Tab::Processes | Tab::System)
    }
    /// The tabs of this PC. Linux measures no frames, its log is not read here, and only some of its
    /// desktops tell which program is in front.
    pub fn shown() -> &'static [Tab] {
        static SHOWN: std::sync::OnceLock<Vec<Tab>> = std::sync::OnceLock::new();
        let here = |tab: &Tab| match tab {
            Tab::Fps => sources::etw::AVAILABLE,
            Tab::Reliability => sources::eventlog::AVAILABLE,
            Tab::Windows | Tab::Optimize => cfg!(windows),
            Tab::Screen => sources::front::possible(),
            _ => true,
        };
        SHOWN.get_or_init(|| Tab::ALL.iter().copied().filter(here).collect())
    }
    pub fn from_key(key: &str) -> Option<Tab> {
        Tab::shown().iter().copied().find(|t| t.key() == key.trim().to_ascii_lowercase())
    }
}

pub struct TabState {
    pub raw_filter: String,
    pub dash_range: usize,
    pub findings: Vec<crate::diagnostics::Finding>,
    pub diagnosis: crate::tabs_diagnosis::View,
    pub fps: crate::tabs_fps::View,
    pub relaunch_failed: bool,
    pub settings: UserSettings,
    pub bench: Option<BenchResult>,
    pub bench_slot: Arc<Mutex<Option<BenchResult>>>,
    pub bench_running: bool,
    /// Benchmarks tab: shared engine state and the selected section.
    pub bench_hub: crate::benchmarks::Hub,
    pub bench_section: usize,
    /// Disk cleaner state (scan results, selection, progress).
    pub clean_hub: crate::cleaner::Hub,
    pub clean_confirm: bool,
    /// Sections ticked in the benchmark tab's "Run…" picker (bit per `Kind::ALL` index).
    pub bench_pick: u8,
    /// Textures for the GPU benchmark previews (live frame + saved thumbnails), by key.
    pub bench_textures: std::collections::HashMap<String, egui::TextureHandle>,
    pub bench_live_seq: u64,
    /// The large view of the running test.
    pub bench_stage: crate::bench_stage::Stage,
    /// All runs of a test so far.
    pub bench_past: crate::bench_past::View,
    /// All results as one picture.
    pub bench_card: crate::bench_card::View,
    /// The check of a PC before somebody buys it.
    pub check: crate::tabs_check::View,
    pub actions: Actions,
    /// Board / dashboard layout editing.
    pub board_edit: bool,
    pub board_drag: Option<crate::board::BoardDrag>,
    /// Selected section of the settings UI.
    pub settings_view: crate::tabs_settings::View,
    pub network: crate::netwindow::View,
    /// What is typed into "Look up a program" on the Network tab.
    pub look_up: String,
    /// What goes where in the world, and the map of it on the Network tab.
    pub world: crate::worldmap::Model,
    pub world_eyes: std::collections::HashMap<Id, crate::worldmap::Eye>,
    /// Programs that may not use the internet.
    pub blocker: crate::blocklist::Blocker,
    pub sys_report: Option<String>,
    pub training: crate::tabs_training::View,
    pub alerts: crate::tabs_alerts::View,
    pub reliability: crate::tabs_reliability::View,
    #[cfg(windows)]
    pub windows: crate::tabs_windows::View,
    #[cfg(windows)]
    pub optimize: crate::tabs_optimize::View,
    pub privacy: crate::tabs_privacy::View,
    /// The leak finder, above whatever is shown.
    pub leaks: crate::tabs_leaks::View,
    /// The best clock of the graphics card, above whatever is shown.
    pub tune: crate::tabs_tune::View,
    /// This PC and the others of the user.
    pub pcs: crate::tabs_pcs::View,
    pub history: crate::tabs_history::View,
    pub processes: crate::tabs_processes::View,
    pub control: crate::tabs_control::View,
    pub screen: crate::tabs_screen::View,
    pub data: crate::tabs_data::Page,
    pub charge: crate::charge_card::View,
    pub disk: crate::tabs_disk::View,
    /// The page with the limits of a program, above whatever is shown.
    pub limits: crate::limit_panel::Panel,
}

/// Requests from the settings UI that the window owner has to apply.
#[derive(Default, Clone)]
pub struct Actions {
    pub clear_history: bool,
    pub reset_settings: bool,
    pub open_data_folder: bool,
    pub go_mode: Option<&'static str>,
    pub settings_changed: bool,
    pub resize_window: Option<egui::Vec2>,
    pub toggle_overlay: bool,
    pub toggle_widget: bool,
    pub open_settings: bool,
    pub open_network: bool,
    pub open_update: bool,
    pub open_notes: bool,
    pub edit_layout: bool,
    pub open_tab: Option<Tab>,
    /// Save and quit without the "close or keep the widget" question.
    pub quit_now: bool,
}

impl Default for TabState {
    fn default() -> Self {
        Self {
            raw_filter: String::new(),
            dash_range: 1,
            findings: Vec::new(),
            diagnosis: Default::default(),
            fps: Default::default(),
            relaunch_failed: false,
            settings: UserSettings::default(),
            bench: None,
            bench_slot: Arc::new(Mutex::new(None)),
            bench_running: false,
            bench_hub: crate::benchmarks::new_hub(),
            bench_section: 0,
            clean_hub: crate::cleaner::new_hub(),
            clean_confirm: false,
            bench_pick: 0x3F,
            bench_textures: std::collections::HashMap::new(),
            bench_live_seq: 0,
            bench_stage: Default::default(),
            bench_past: Default::default(),
            bench_card: Default::default(),
            check: Default::default(),
            actions: Actions::default(),
            board_edit: false,
            board_drag: None,
            settings_view: crate::tabs_settings::View::default(),
            network: Default::default(),
            look_up: String::new(),
            world: Default::default(),
            world_eyes: Default::default(),
            blocker: Default::default(),
            sys_report: None,
            training: Default::default(),
            alerts: Default::default(),
            reliability: Default::default(),
            #[cfg(windows)]
            windows: Default::default(),
            #[cfg(windows)]
            optimize: Default::default(),
            privacy: Default::default(),
            leaks: Default::default(),
            tune: Default::default(),
            pcs: Default::default(),
            history: Default::default(),
            processes: Default::default(),
            control: Default::default(),
            screen: Default::default(),
            data: Default::default(),
            charge: Default::default(),
            disk: Default::default(),
            limits: Default::default(),
        }
    }
}

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// What is left of the visible part of a page that scrolls, below what stands on it already. The
/// place where a page may draw is a little higher than the part that is shown.
pub(crate) fn left_in_view(ui: &Ui) -> f32 {
    ui.clip_rect().height() - 2.0 * ui.visuals().clip_rect_margin - (ui.cursor().top() - ui.min_rect().top())
}

/// Eased value animation capped at ~25 fps (egui's built-in animation
/// repaints at full refresh rate, which costs CPU for a monitor that is
/// always on screen).
pub(crate) fn anim(ui: &Ui, id: Id, target: f32) -> f32 {
    if target.is_nan() {
        return 0.0;
    }
    const DURATION: f64 = 0.3;
    let now = ui.input(|i| i.time);
    let (from, to, t0) = ui
        .data(|d| d.get_temp::<(f32, f32, f64)>(id))
        .unwrap_or((target, target, now - DURATION));
    let progress = ((now - t0) / DURATION).clamp(0.0, 1.0) as f32;
    let eased = 1.0 - (1.0 - progress) * (1.0 - progress);
    let current = from + (to - from) * eased;
    if (to - target).abs() > 1e-4 {
        ui.data_mut(|d| d.insert_temp(id, (current, target, now)));
    }
    if (current - target).abs() > 1e-4 {
        crate::theme::repaint_in(ui.ctx(), std::time::Duration::from_millis(crate::theme::anim_period_ms(ui.ctx()).unwrap_or(100).clamp(16, 100)));
    }
    current
}

/// Load of all processors together, never above 100.
pub(crate) fn cpu_load(snap: &Snapshot) -> Option<f32> {
    snap.cpu.load
}

pub(crate) fn gpu_load(gpu: &GpuSample) -> Option<f32> {
    gpu.nvml.as_ref().and_then(|n| n.gpu_util.map(|u| u as f32)).or(gpu.load)
}

pub(crate) fn gpu_vram(gpu: &GpuSample) -> (Option<u64>, u64) {
    if let Some(n) = &gpu.nvml {
        if n.mem_total > 0 {
            return (n.mem_used, n.mem_total);
        }
    }
    if gpu.dedicated_total >= 512 * 1024 * 1024 {
        return (gpu.dedicated_used, gpu.dedicated_total);
    }
    (gpu.shared_used, gpu.shared_total)
}

pub(crate) fn gpu_temp(gpu: &GpuSample) -> Option<f32> {
    gpu.nvml.as_ref().and_then(|n| n.temp.map(|t| t as f32)).or(gpu.zone_temp_c)
}

pub(crate) fn short_gpu_name(name: &str) -> String {
    let mut s = name.to_owned();
    for strip in ["NVIDIA ", "Intel(R) ", "AMD ", "Radeon ", "(TM)", "Laptop GPU", "Graphics"] {
        s = s.replace(strip, "");
    }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        name.to_owned()
    } else {
        s
    }
}

pub fn chip_count(snap: &Snapshot, settings: &UserSettings) -> usize {
    let mut n = 0;
    for key in ["cpu", "memory", "fps", "power", "disk", "network", "data"] {
        if settings.chip_on(key) {
            n += 1;
        }
    }
    if settings.chip_on("gpu") {
        n += snap.gpus.len().clamp(1, 3);
    }
    n.max(1)
}

// ---- overview bar ----------------------------------------------------------

pub(crate) struct Chip {
    /// cpu · memory · gpu0 · gpu1 · gpu2 · fps · power · disk · network · data
    pub key: String,
    pub title: String,
    pub value: String,
    pub line1: String,
    pub line2: String,
    pub color: Color32,
    pub spark: Vec<f32>,
    pub spark_max: f32,
    pub frac: Option<f32>,
    /// Second value drawn under the first at the same size (network: down / up),
    /// with its own sparkline laid over the first one.
    pub pair: Option<ChipPair>,
    /// The part it is about, which comes up under the pointer. Its colour is that of the tile.
    pub picture: Option<Picture>,
}

pub(crate) struct ChipPair {
    pub value2: String,
    pub spark2: Vec<f32>,
    pub color2: Color32,
}


/// One overview chip drawn into an arbitrary rectangle (board tiles).
pub(crate) fn draw_chip_in(ui: &mut Ui, rect: Rect, chip: &Chip, index: usize) {
    let id = Id::new("chip_hover").with(index).with(rect.min.x as i32);
    let response = ui.interact(rect, id, Sense::hover());
    let painter = ui.painter();
    if !dark() {
        painter.rect_filled(rect.translate(vec2(0.0, 2.0)), 8.0, palette().shadow);
    }
    painter.rect_filled(rect, 8.0, CARD());
    // every part has a colour, processor and graphics cards that of their maker, and under the pointer its picture
    let mut show = tile_art::Show::default();
    let mut ground = CARD().to_opaque();
    if let Some(picture) = &chip.picture {
        ground = lerp_color(ground, picture.color, tile_art::TINT);
        painter.rect_filled(rect, 8.0, picture.color.gamma_multiply(tile_art::TINT));
        show = tile_art::follow(ui, id, response.contains_pointer(), picture);
        picture.draw(painter, rect, ground, tile_art::Words::Left, show);
        let edge = Rect::from_min_max(pos2(rect.left(), rect.top() + 8.0), pos2(rect.left() + 3.0, rect.bottom() - 8.0));
        painter.rect_stroke(rect, 8.0, stroke(1.0, lerp_color(CARD_BORDER(), picture.color, 0.35)), egui::StrokeKind::Inside);
        painter.rect_filled(edge, 1.5, picture.color);
    } else {
        painter.rect_stroke(rect, 8.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
    }
    // what is written stands out more while the picture is behind it
    let brighter = |color: Color32, most: f32| lerp_color(color, TEXT(), most * show.shown);
    let write = |p: &egui::Painter, at: egui::Pos2, text: String, font: FontId, color: Color32| tile_art::words(p, at, Align2::LEFT_CENTER, text, font, color, ground, show);
    let h = rect.height();
    // what has no room on the tile, or not all of it
    let missing = std::cell::RefCell::new(Vec::new());
    let compare = |shown: &str, full: &str| {
        if shown != full {
            missing.borrow_mut().push(full.to_owned());
        }
    };
    // the curve stands beside the words; a tall tile has room for it below them, over the whole width,
    // and a narrow one has none: the words take the width, the bar the bottom edge
    let (narrow, tall) = (rect.width() < 124.0, h >= 94.0);
    let beside = !narrow && !tall;
    let spark_w = if beside { (rect.width() * 0.32).clamp(40.0, 120.0) } else { 0.0 };
    let spark_bottom = rect.top() + (h - 20.0).clamp(30.0, 74.0);
    let text_area = Rect::from_min_max(rect.min, pos2(rect.right() - spark_w - if beside { 10.0 } else { 0.0 }, rect.bottom()));
    let text_painter = painter.with_clip_rect(text_area.intersect(painter.clip_rect()));
    // captions drawn under the sparkline may use the whole chip width
    let wide_painter = painter.with_clip_rect(Rect::from_min_max(rect.min, pos2(rect.right() - 6.0, rect.bottom())).intersect(painter.clip_rect()));
    let wide_w = rect.width() - 16.0;
    // rows adapt to the tile height: a short dashboard row keeps the value and one
    // caption instead of cutting the last line in half (the rest stays in the tooltip)
    // two arrows with their numbers say what they are where a title has no room above them
    let titled = chip.pair.is_none() || h >= 46.0;
    if titled {
        let ink = chip.picture.map_or_else(MUTED, |picture| tile_art::title_ink(picture.color, show));
        let (title, title_font) = fit_text(&text_painter, &chip.title, 9.5, 8.5, text_area.width() - 9.0, ink);
        compare(&title, &chip.title);
        write(&text_painter, pos2(rect.left() + 9.0, rect.top() + 9.0), title, title_font, ink);
    }
    let x = rect.left() + 9.0;
    match &chip.pair {
        Some(pair) => {
            // two equal values: a small down-arrow + value, then an up-arrow + value
            let arrow = |painter: &egui::Painter, center: egui::Pos2, up: bool, color: Color32| {
                let (w, h) = (3.5, 3.5);
                let points = if up {
                    vec![pos2(center.x, center.y - h), pos2(center.x + w, center.y + h), pos2(center.x - w, center.y + h)]
                } else {
                    vec![pos2(center.x - w, center.y - h), pos2(center.x + w, center.y - h), pos2(center.x, center.y + h)]
                };
                painter.add(egui::Shape::convex_polygon(points, color, egui::Stroke::NONE));
            };
            // a narrow tile has no curve, so its two lines share the height under the title
            let (font, y1, y2) = if h >= 64.0 {
                (14.0, 24.0, 39.0)
            } else if h >= 48.0 && narrow {
                (13.0, h * 0.5, h * 0.5 + 15.0)
            } else if h >= 54.0 {
                (13.0, 22.0, 36.0)
            } else if titled {
                (11.5, 21.0, 34.0)
            } else {
                (12.0, h * 0.5 - 8.0, h * 0.5 + 7.0)
            };
            let max_w = (text_area.width() - 20.0).max(20.0);
            arrow(&text_painter, pos2(x + 3.5, rect.top() + y1), false, chip.color);
            let (v1, f1) = fit_text(&text_painter, &chip.value, font, 10.0, max_w, TEXT());
            compare(&v1, &chip.value);
            write(&text_painter, pos2(x + 10.0, rect.top() + y1), v1, f1, TEXT());
            arrow(&text_painter, pos2(x + 3.5, rect.top() + y2), true, pair.color2);
            let (v2, f2) = fit_text(&text_painter, &pair.value2, font, 10.0, max_w, TEXT());
            compare(&v2, &pair.value2);
            write(&text_painter, pos2(x + 10.0, rect.top() + y2), v2, f2, TEXT());
            if h >= 56.0 && (h >= 64.0 || !narrow) {
                let y3 = if h >= 64.0 { 55.0 } else { h - 8.0 };
                let below = rect.top() + y3 - 6.0 > spark_bottom + 6.0;
                let (p, w) = if below { (&wide_painter, wide_w) } else { (&text_painter, max_w + 10.0) };
                let ink = brighter(MUTED(), 0.85);
                let (l2, f3) = fit_text(p, &chip.line2, 9.5, 8.0, w, ink);
                compare(&l2, &chip.line2);
                write(p, pos2(x, rect.top() + y3), l2, f3, ink);
            } else {
                compare("", &chip.line2);
            }
            if chip.line1 != chip.line2 {
                compare("", &chip.line1);
            }
        }
        None => {
            // short tiles: the value moves up so the caption under it never overlaps it
            let with_caption = h >= 50.0;
            let (font, y1) = if h >= 64.0 {
                (18.0, 27.0)
            } else if with_caption {
                (15.0, if narrow { h * 0.5 - 3.5 } else { 24.0 })
            } else {
                (15.0, h * 0.5 + 4.0)
            };
            let max_w = (text_area.width() - 10.0).max(20.0);
            let (value, value_font) = fit_text(&text_painter, &chip.value, font, 11.0, max_w, TEXT());
            compare(&value, &chip.value);
            write(&text_painter, pos2(x, rect.top() + y1), value, value_font, TEXT());
            let caption = |y: f32, text: &str, color: Color32| {
                // under the sparkline (and its bar) the caption may run the full width
                let below = rect.top() + y - 6.0 > spark_bottom + 12.0;
                let (p, w) = if below { (&wide_painter, wide_w) } else { (&text_painter, max_w) };
                let (shown, font) = fit_text(p, text, 9.5, 8.0, w, color);
                compare(&shown, text);
                write(p, pos2(x, rect.top() + y), shown, font, color);
            };
            if h >= 64.0 {
                caption(45.0, &chip.line1, brighter(MUTED(), 0.85));
                caption(57.0, &chip.line2, brighter(DIM(), 0.7));
            } else {
                if with_caption {
                    caption(h - if narrow { 15.5 } else { 9.0 }, &chip.line1, brighter(MUTED(), 0.85));
                } else {
                    compare("", &chip.line1);
                }
                compare("", &chip.line2);
            }
        }
    }
    let spark_rect = if tall {
        Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 66.0), pos2(rect.right() - 8.0, rect.bottom() - if chip.frac.is_some() { 14.0 } else { 8.0 }))
    } else {
        Rect::from_min_max(pos2(rect.right() - spark_w - 6.0, rect.top() + 8.0), pos2(rect.right() - 7.0, spark_bottom))
    };
    if beside || tall {
        // the curve makes room for the picture
        let painter = &tile_art::pale(painter, show);
        sparkline_in(painter, spark_rect, &chip.spark, chip.spark_max, chip.color, chip.spark.len().max(90), true);
        if let Some(pair) = &chip.pair {
            sparkline_in(painter, spark_rect, &pair.spark2, chip.spark_max, pair.color2, pair.spark2.len().max(90), false);
        }
    }
    if let Some(f) = chip.frac {
        let f = anim(ui, Id::new("chip_frac").with(index), f.clamp(0.0, 1.0));
        let bar = if tall {
            Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - 10.0), pos2(rect.right() - 8.0, rect.bottom() - 6.0))
        } else if narrow {
            Rect::from_min_max(pos2(rect.left() + 9.0, rect.bottom() - 6.5), pos2(rect.right() - 9.0, rect.bottom() - 3.5))
        } else {
            Rect::from_min_max(pos2(rect.right() - spark_w - 6.0, spark_rect.bottom() + 6.0), pos2(rect.right() - 7.0, spark_rect.bottom() + 11.0))
        };
        // so does the bar, unless it is the lower edge of the tile
        let painter = &if narrow { painter.clone() } else { tile_art::pale(painter, show) };
        painter.rect_filled(bar, 2.0, TRACK());
        let fill = Rect::from_min_size(bar.min, vec2((bar.width() * f).max(2.0), bar.height()));
        painter.rect_filled(fill, 2.0, chip.color);
        if animations() && f > 0.3 {
            // travelling highlight = "activity" shimmer
            let t = ui.input(|i| i.time);
            let phase = ((t * 0.8) % 1.0) as f32;
            let x = fill.left() + fill.width() * phase;
            let glow = Rect::from_center_size(pos2(x, fill.center().y), vec2(10.0, fill.height()));
            painter.rect_filled(glow.intersect(fill), 2.0, Color32::WHITE.gamma_multiply(0.35));
            crate::theme::anim_tick(ui.ctx());
        }
    }
    let hover = match &chip.pair {
        // a second copy of the same words would only be in the way of the picture
        _ if chip.picture.is_some() => missing.into_inner().join("\n"),
        Some(pair) => format!("{}\ndown {}\nup {}\n{}\n{}", chip.title, chip.value, pair.value2, chip.line1, chip.line2),
        None => format!("{}\n{}\n{}\n{}", chip.title, chip.value, chip.line1, chip.line2),
    };
    if !hover.is_empty() {
        response.on_hover_text(hover);
    }
}

/// The watts that run into the battery, or out of it when they are below 0.
pub(crate) fn battery_flow(power: &PowerSample) -> f32 {
    let Some(battery) = &power.battery else { return 0.0 };
    let watts = battery.rate_mw.map_or(0.0, |rate| rate as f32 / 1000.0);
    match (battery.charging, battery.discharging) {
        (true, _) => watts.abs().max(1.0),
        (_, true) => -watts.abs().max(1.0),
        _ => watts,
    }
}

/// The current from the wall, as strong as what is known to be drawn from it.
pub(crate) fn mains(power: &PowerSample, color: Color32) -> Picture {
    let on = power.ac_online != Some(false);
    Picture::new(Art::Mains, color, if on { (power.gpu_power_w.unwrap_or(0.0) / 150.0).clamp(0.2, 1.0) } else { 0.0 })
}

/// A hard disk turns; the others have no moving parts. Of several drives one without them counts.
pub(crate) fn drive_art<'a>(drives: impl Iterator<Item = &'a DiskSample>, info: &StaticInfo) -> Art {
    let turns = |drive: &DiskSample| drive.health.as_ref().and_then(|health| info.specs.disk(health.index)).is_some_and(|spec| spec.turns == Some(true));
    let kinds: Vec<bool> = drives.map(turns).collect();
    if !kinds.is_empty() && kinds.iter().all(|turns| *turns) { Art::HardDisk } else { Art::Ssd }
}

/// Every chip the overview can show, regardless of the user's selection.
pub(crate) fn build_chips(cx: &TabCtx) -> Vec<Chip> {
    let snap = cx.snap;
    let recent = |key: &str| -> Vec<f32> {
        let idx = match history::metric_index(key) {
            Some(i) => i,
            None => return Vec::new(),
        };
        cx.shared.lock().map(|s| s.history.recent(idx, 90)).unwrap_or_default()
    };
    let recent_gpu = |g: usize, offset: usize| -> Vec<f32> {
        match history::gpu_metric(g, offset) {
            Some(i) => cx.shared.lock().map(|s| s.history.recent(i, 90)).unwrap_or_default(),
            None => Vec::new(),
        }
    };
    let mut chips: Vec<Chip> = Vec::new();

    // CPU
    let top = snap.processes.first();
    chips.push(Chip {
        key: "cpu".to_owned(),
        title: "CPU".to_owned(),
        value: opt_pct(snap.cpu.load),
        line1: format!(
            "{}  ·  {}",
            snap.cpu.freq_mhz.map(|f| format!("{:.2} GHz", f / 1000.0)).unwrap_or_else(dash),
            snap.cpu.temp_c.map(|t| fmt_temp(t, 0)).unwrap_or_else(|| "no temp".to_owned())
        ),
        line2: top
            .map(|p| format!("top {} {:.0}%", p.name, p.cpu_pct))
            .unwrap_or_default(),
        color: brand::processor(),
        spark: recent("cpu.util"),
        spark_max: 100.0,
        frac: snap.cpu.load.map(|u| u / 100.0),
        pair: None,
        picture: snap.cpu.load.map(|load| Picture::new(Art::Processor, brand::processor(), load / 100.0)),
    });

    // RAM
    let mem = &snap.mem;
    let mem_frac = if mem.total > 0 { Some(mem.used as f32 / mem.total as f32) } else { None };
    chips.push(Chip {
        key: "memory".to_owned(),
        title: "MEMORY".to_owned(),
        value: mem_frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash),
        line1: format!("{:.1} / {:.1} GiB", mem.used as f64 / GIB, mem.total as f64 / GIB),
        line2: format!("commit {:.1} GiB", mem.commit_total as f64 / GIB),
        color: mem_frac.map(|f| if f > 0.9 { RED } else if f > 0.8 { AMBER } else { PURPLE }).unwrap_or(PURPLE),
        spark: recent("mem.pct"),
        spark_max: 100.0,
        frac: mem_frac,
        pair: None,
        picture: mem_frac.map(|full| Picture::new(Art::Memory, PURPLE, full).at_pace(0.35 + 0.5 * full)),
    });

    // GPUs
    for (g, gpu) in snap.gpus.iter().take(3).enumerate() {
        let load = gpu_load(gpu);
        let (used, total) = gpu_vram(gpu);
        let temp = gpu_temp(gpu);
        let dedicated = gpu.dedicated_total >= 512 * 1024 * 1024;
        let line1 = format!(
            "{}  ·  {}",
            match (used, total) {
                (Some(u), t) if t > 0 && dedicated => format!("{:.1}/{:.1} GiB", u as f64 / GIB, t as f64 / GIB),
                (Some(u), _) => format!("{:.1} GiB shared", u as f64 / GIB),
                _ => "mem n/a".to_owned(),
            },
            temp.map(|t| fmt_temp(t, 0)).unwrap_or_else(|| if gpu.asleep { "asleep" } else { "no temp" }.to_owned())
        );
        let line2 = match &gpu.nvml {
            _ if gpu.asleep => "switched off to save power".to_owned(),
            Some(n) => format!(
                "{}  ·  {}  ·  {}",
                n.power_w.map(|p| format!("{p:.0} W")).unwrap_or_else(dash),
                n.pstate.clone().unwrap_or_default(),
                n.clk_graphics.map(|c| format!("{c} MHz")).unwrap_or_default()
            ),
            None => {
                let busiest = gpu.engines.first().map(|(e, v)| format!("{e} {v:.0}%")).unwrap_or_else(|| "idle".to_owned());
                format!("{}  ·  {busiest}", gpu.vendor)
            }
        };
        chips.push(Chip {
            key: format!("gpu{g}"),
            title: format!("GPU {}", short_gpu_name(&gpu.name)).to_uppercase(),
            value: opt_pct(load),
            line1,
            line2,
            color: brand::card(g),
            spark: recent_gpu(g, 0),
            spark_max: 100.0,
            frac: load.map(|l| l / 100.0),
            pair: None,
            picture: load.map(|load| Picture::new(Art::Card, brand::card(g), load / 100.0)),
        });
    }
    if snap.gpus.is_empty() {
        chips.push(Chip {
            key: "gpu0".to_owned(),
            title: "GPU".to_owned(),
            value: dash(),
            line1: "no adapter found".to_owned(),
            line2: String::new(),
            color: DIM(),
            spark: Vec::new(),
            spark_max: 100.0,
            frac: None,
            pair: None,
            picture: None,
        });
    }

    // FPS
    let (value, line1, line2, frac) = crate::tabs_fps::tile(snap, cx.settings);
    chips.push(Chip {
        key: "fps".to_owned(),
        title: "FPS".to_owned(),
        value,
        line1,
        line2,
        color: GREEN,
        spark: recent("fps.top"),
        spark_max: f32::NAN,
        frac,
        pair: None,
        picture: Some(Picture::new(Art::Screen, GREEN, frac.unwrap_or(0.0))),
    });

    // POWER
    let pw = &snap.power;
    let (value, line1) = match (&pw.battery, pw.battery_pct) {
        (Some(b), pct) => {
            let rate = b.rate_mw.map(|r| r as f32 / 1000.0);
            let watts = match rate {
                Some(r) if r < -0.05 => Some(format!("{:.1} W", -r)),
                Some(r) if r > 0.05 => Some(format!("+{r:.1} W")),
                _ => None,
            };
            let charge = pct.map(|p| format!("{p}%"));
            let state = if b.charging {
                "charging"
            } else if b.discharging {
                "on battery"
            } else if b.on_ac {
                "AC · battery full"
            } else {
                "AC"
            };
            match (watts, charge) {
                (Some(watts), Some(charge)) => (watts, format!("{state} · {charge}")),
                (Some(value), None) | (None, Some(value)) => (value, state.to_owned()),
                (None, None) => ("AC".to_owned(), state.to_owned()),
            }
        }
        (None, pct) => (
            match pw.ac_online {
                Some(true) => "AC".to_owned(),
                Some(false) => pct.map(|p| format!("{p}%")).unwrap_or_else(|| "battery".to_owned()),
                None => dash(),
            },
            pct.map(|p| format!("battery {p}%")).unwrap_or_else(|| "no battery".to_owned()),
        ),
    };
    let line2 = {
        let mut parts = Vec::new();
        if !pw.overlay_mode.is_empty() {
            parts.push(pw.overlay_mode.clone());
        } else if !pw.plan_name.is_empty() {
            parts.push(pw.plan_name.clone());
        }
        if let Some(g) = pw.gpu_power_w {
            parts.push(format!("GPU {g:.0} W"));
        }
        if let Some(t) = pw.battery_life_s {
            parts.push(format!("{} left", fmt_duration(t as f64)));
        }
        parts.join("  ·  ")
    };
    chips.push(Chip {
        key: "power".to_owned(),
        title: "POWER".to_owned(),
        value,
        line1,
        line2,
        color: ORANGE,
        spark: recent("power.system"),
        spark_max: f32::NAN,
        frac: pw.battery_pct.map(|p| p as f32 / 100.0),
        pair: None,
        picture: Some(match pw.battery_pct {
            Some(pct) => Picture::of_battery(ORANGE, pct as f32 / 100.0, battery_flow(pw)),
            None => mains(pw, ORANGE),
        }),
    });

    // DISK
    let total_disk = snap.disks.iter().find(|d| d.name == "_Total");
    let busy = total_disk.and_then(|d| d.busy_pct.map(|b| b.min(100.0)));
    chips.push(Chip {
        key: "disk".to_owned(),
        title: "DISK".to_owned(),
        value: opt_pct(busy),
        line1: format!(
            "R {}  W {}",
            total_disk.and_then(|d| d.read_bps).map(fmt_rate).unwrap_or_else(dash),
            total_disk.and_then(|d| d.write_bps).map(fmt_rate).unwrap_or_else(dash)
        ),
        line2: format!(
            "latency {}  ·  queue {}",
            total_disk
                .and_then(|d| match (d.read_latency_ms, d.write_latency_ms) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                })
                .map(|l| format!("{l:.1} ms"))
                .unwrap_or_else(dash),
            total_disk.and_then(|d| d.queue).map(|q| format!("{q:.1}")).unwrap_or_else(dash)
        ),
        color: AMBER,
        spark: recent("disk.busy"),
        spark_max: 100.0,
        frac: busy.map(|b| b / 100.0),
        pair: None,
        picture: Some(Picture::new(drive_art(snap.disks.iter().filter(|d| d.name != "_Total"), cx.info), AMBER, busy.unwrap_or(0.0) / 100.0)),
    });

    // NET
    let rx: f64 = snap.nets.iter().filter_map(|n| n.rx_bps).sum();
    let tx: f64 = snap.nets.iter().filter_map(|n| n.tx_bps).sum();
    let active = snap.nets.iter().max_by(|a, b| {
        (a.rx_bps.unwrap_or(0.0) + a.tx_bps.unwrap_or(0.0))
            .partial_cmp(&(b.rx_bps.unwrap_or(0.0) + b.tx_bps.unwrap_or(0.0)))
            .unwrap()
    });
    let ping = snap.net_quality.first().map(|q| match q.last_ms {
        Some(p) => format!("ping {p:.0} ms{}", if q.loss_pct >= 1.0 { format!(" · {:.0}% loss", q.loss_pct) } else { String::new() }),
        None if q.sent > 0 => "ping lost".to_owned(),
        None => String::new(),
    });
    chips.push(Chip {
        key: "network".to_owned(),
        title: "NETWORK".to_owned(),
        value: fmt_net_rate(rx),
        line1: active.map(|n| n.name.clone()).unwrap_or_default(),
        line2: match ping {
            Some(p) if !p.is_empty() => p,
            _ => active.map(|n| n.name.clone()).unwrap_or_default(),
        },
        color: GREEN,
        spark: recent("net.rx"),
        spark_max: f32::NAN,
        frac: None,
        pair: Some(ChipPair { value2: fmt_net_rate(tx), spark2: recent("net.tx"), color2: BLUE }),
        picture: Some(Picture::of_traffic(CYAN, rx, tx)),
    });
    chips.push(crate::tabs_data::chip(cx));
    // auto-scale sparks with NaN max (a pair shares one scale so down and up are comparable)
    for chip in chips.iter_mut() {
        if chip.spark_max.is_nan() {
            let peak = |values: &[f32]| values.iter().copied().filter(|v| v.is_finite()).fold(0.0, f32::max);
            let mut max = peak(&chip.spark);
            if let Some(pair) = &chip.pair {
                max = max.max(peak(&pair.spark2));
            }
            chip.spark_max = max * 1.1;
        }
    }
    chips
}

pub fn overview_bar(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut chips = build_chips(cx);
    // user-selected chips (Settings → Widget)
    let st = cx.settings;
    chips.retain(|c| {
        let t = c.key.as_str();
        if t.starts_with("gpu") {
            st.chip_on("gpu")
        } else {
            st.chip_on(t)
        }
    });
    if chips.is_empty() {
        chips.push(Chip {
            key: "none".to_owned(),
            title: "PULSE".to_owned(),
            value: "no chips".to_owned(),
            line1: "enable some in Settings".to_owned(),
            line2: String::new(),
            color: DIM(),
            spark: Vec::new(),
            spark_max: 1.0,
            frac: None,
            pair: None,
            picture: None,
        });
    }

    // Rows of the same length that always fill the width; flatter tiles in a small window.
    const GAP: f32 = 8.0;
    let screen = ui.ctx().screen_rect().size();
    let roomy = screen.x >= 640.0 && screen.y >= 720.0;
    let (min_width, height) = if roomy { (158.0, 66.0) } else { (98.0, 52.0) };
    let width = ui.available_width();
    let most = (((width + GAP) / (min_width + GAP)).floor() as usize).clamp(1, chips.len());
    let rows = chips.len().div_ceil(most);
    let mut index = 0;
    for row in 0..rows {
        let count = chips.len() / rows + usize::from(row < chips.len() % rows);
        let size = vec2((width - GAP * (count as f32 - 1.0)) / count as f32, height);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for chip in &chips[index..index + count] {
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let response = named(response, &chip.title);
                draw_chip_in(ui, rect, chip, index);
                index += 1;
                if chip.key == "network" && response.double_clicked() {
                    state_open_network(ui);
                } else if response.clicked() {
                    state.actions.open_tab = chip_tab(&chip.key);
                }
                if response.hovered() {
                    ui.painter().rect_stroke(rect, 8.0, stroke(1.0, chip.color.gamma_multiply(0.6)), egui::StrokeKind::Inside);
                }
            }
        });
    }
}

/// The detail tab behind an overview tile.
fn chip_tab(key: &str) -> Option<Tab> {
    match key {
        "cpu" => Some(Tab::Cpu),
        "memory" => Some(Tab::Memory),
        "fps" => Some(Tab::Fps),
        "power" => Some(Tab::Power),
        "disk" => Some(Tab::Storage),
        "network" => Some(Tab::Network),
        "data" => Some(Tab::Data),
        _ if key.starts_with("gpu") => Some(Tab::Gpu),
        _ => None,
    }
}


fn spacing_of(ui: &Ui) -> f32 {
    ui.spacing().item_spacing.y * 2.0
}

/// Fills whatever height is left in a panel with 26 px history rows (last 90 s), most important first.
pub(crate) fn fill_history(ui: &mut Ui, cx: &TabCtx, rows: &[(&str, &str, Color32, Option<f32>, &str, usize)]) {
    // where the card is as tall as its content there is nothing to fill
    let Some(avail) = room_left(ui).map(|room| room - 2.0) else { return };
    // the card takes the spare height of its column; it needs room for two rows at least
    flow_flex(ui, ui.min_rect().height() + 2.0 * 26.0 + spacing_of(ui));
    let spacing = ui.spacing().item_spacing.y;
    // as many 26 px rows as fit; a smaller gap gets one shorter row (min 16 px)
    let mut fit = ((avail + spacing) / (26.0 + spacing)).floor() as usize;
    let height;
    if fit == 0 {
        if avail < 16.0 {
            return;
        }
        fit = 1;
        height = avail;
    } else {
        // stretch the rows so the panel is used to the bottom (taller rows when there are few metrics)
        let shown = fit.min(rows.len()).max(1);
        height = ((avail - spacing * (shown as f32 - 1.0)) / shown as f32).clamp(16.0, 130.0);
    }
    let Ok(shared) = cx.shared.lock() else {
        return;
    };
    for (label, key, color, max, unit, decimals) in rows.iter().take(fit) {
        let Some(idx) = history::metric_index(key) else {
            continue;
        };
        let values = shared.history.recent(idx, 90);
        let latest = values.iter().rev().find(|v| v.is_finite()).copied();
        let max = max.unwrap_or_else(|| values.iter().copied().filter(|v| v.is_finite()).fold(0.0f32, f32::max) * 1.1);
        metric_row_h(ui, height, label, &latest.map(|v| format_value(v, unit, *decimals)).unwrap_or_else(dash), &values, max.max(1e-6), *color);
    }
}

/// Card columns for the widget tabs: automatic from the width unless locked in settings. Where the
/// cards have to fit a screen they may be a little narrower.
pub(crate) fn columns(cx: &TabCtx, width: f32) -> usize {
    match cx.settings.overview_columns {
        0 if cx.fit => (((width + 12.0) / 412.0) as usize).clamp(1, 4),
        0 => flow_columns(width),
        n => n.clamp(1, 4),
    }
}

/// The card flow of a tab: fills the remaining height in full-screen mode, flows naturally otherwise.
pub(crate) fn flow_for<'a>(ui: &'a mut Ui, cx: &TabCtx) -> Flow<'a> {
    flow_salted(ui, cx, 0)
}

pub(crate) fn flow_salted<'a>(ui: &'a mut Ui, cx: &TabCtx, salt: usize) -> Flow<'a> {
    let width = ui.available_width();
    // the benchmark sections (salt > 0) hold many small result cards: four columns on wide screens
    let n = if salt > 0 && cx.fit && width >= 1400.0 && cx.settings.overview_columns == 0 { 4 } else { columns(cx, width) };
    let fit = if cx.fit { Some(ui.available_height()) } else { None };
    Flow::with_fit(ui, n, fit, salt)
}

// ---- dispatcher ------------------------------------------------------------

pub fn show_tab(ui: &mut Ui, tab: Tab, cx: &TabCtx, state: &mut TabState) {
    if tab != Tab::Processes {
        state.processes.rest();
    }
    match tab {
        Tab::Overview => overview_tab(ui, cx),
        Tab::Diagnostics => crate::tabs_diagnosis::diagnosis_tab(ui, cx, state),
        Tab::Fps => crate::tabs_fps::fps_tab(ui, cx, state),
        Tab::Gpu => gpu_tab(ui, cx),
        Tab::Cpu => cpu_tab(ui, cx, state),
        Tab::Memory => memory_tab(ui, cx, state),
        Tab::Storage => storage_tab(ui, cx),
        Tab::Network => network_tab(ui, cx, state),
        Tab::Power => power_tab(ui, cx, state),
        Tab::Processes => crate::tabs_processes::processes_tab(ui, cx, state),
        Tab::History => crate::tabs_history::history_tab(ui, cx, state),
        Tab::Screen => crate::tabs_screen::screen_tab(ui, cx, state),
        Tab::Data => crate::tabs_data::data_tab(ui, cx, state),
        Tab::Bench => crate::tabs_bench::bench_tab(ui, cx, state),
        Tab::Clean => crate::tabs_clean::clean_tab(ui, cx, state),
        Tab::Training => crate::tabs_training::training_tab(ui, cx, state),
        Tab::Alerts => crate::tabs_alerts::alerts_tab(ui, cx, state),
        Tab::Reliability => crate::tabs_reliability::reliability_tab(ui, cx, state),
        #[cfg(windows)]
        Tab::Windows => crate::tabs_windows::windows_tab(ui, cx, state),
        #[cfg(windows)]
        Tab::Optimize => crate::tabs_optimize::optimize_tab(ui, cx, state),
        #[cfg(not(windows))]
        Tab::Windows | Tab::Optimize => {}
        Tab::Privacy => crate::tabs_privacy::privacy_tab(ui, cx, state),
        Tab::Control => crate::tabs_control::control_tab(ui, cx, state),
        Tab::System => system_tab(ui, cx),
        Tab::Raw => raw_tab(ui, cx, state),
        Tab::Settings => settings_tab(ui, cx, state),
    }
}

// ---- overview tab ----------------------------------------------------------

/// FP32 throughput derived from measured clock and SM load:
/// (now at current clock, peak at boost clock, utilised ≈ now × load) in TFLOPS.
pub(crate) fn gpu_tflops(gpu: &GpuSample) -> Option<(f64, f64, f64)> {
    let n = gpu.nvml.as_ref()?;
    let cores = n.cuda_cores? as f64;
    // a card that is switched off has no clock: it computes nothing
    let clock = if gpu.asleep { 0 } else { n.clk_graphics? };
    let now = cores * 2.0 * clock as f64 * 1e6 / 1e12;
    let peak = cores * 2.0 * n.max_clk_graphics? as f64 * 1e6 / 1e12;
    let used = now * gpu_load(gpu).unwrap_or(0.0) as f64 / 100.0;
    Some((now, peak, used))
}

/// `index`: the card, and in hundreds the page: the same card stands on several of them.
pub(crate) fn gpu_rings(ui: &mut Ui, gpu: &GpuSample, index: usize, size: f32) {
    let load = gpu_load(gpu);
    let (used, total) = gpu_vram(gpu);
    let temp = gpu_temp(gpu);
    let nv = gpu.nvml.as_ref();
    let tflops = gpu_tflops(gpu);
    let ncols = if tflops.is_some() { 5 } else { 4 };
    let size = if ncols == 5 { size.min(((ui.available_width() - 40.0) / 5.0 - 8.0).max(44.0)) } else { size };
    ui.columns(ncols, |cols| {
        cols[0].vertical_centered(|ui| {
            let f = load.map(|l| anim(ui, Id::new("ring_load").with(index), l / 100.0));
            ring_gauge(
                ui,
                size,
                f,
                brand::card(index % 100),
                &opt_pct(load),
                "LOAD",
                if gpu.asleep { "asleep" } else if nv.is_some() { "CUDA kernels active" } else { "busiest engine" },
            );
        });
        let frac = match (used, total) {
            (Some(u), t) if t > 0 => Some(u as f32 / t as f32),
            _ => None,
        };
        let color = match frac {
            Some(f) if f > 0.92 => RED,
            Some(f) if f > 0.80 => AMBER,
            _ => PURPLE,
        };
        cols[1].vertical_centered(|ui| {
            let f = frac.map(|f| anim(ui, Id::new("ring_vram").with(index), f));
            ring_gauge(
                ui,
                size,
                f,
                color,
                &frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash),
                if gpu.dedicated_total >= 512 * 1024 * 1024 { "VRAM" } else { "SHARED MEM" },
                &match (used, total) {
                    (Some(u), t) if t > 0 => format!("{:.2} / {:.1} GiB", u as f64 / GIB, t as f64 / GIB),
                    (Some(u), _) => format!("{:.2} GiB", u as f64 / GIB),
                    _ => "n/a".to_owned(),
                },
            );
        });
        let limit = nv.and_then(|n| n.temp_slowdown).filter(|t| *t > 0).unwrap_or(95) as f32;
        cols[2].vertical_centered(|ui| {
            let f = temp.map(|t| anim(ui, Id::new("ring_temp").with(index), t / limit));
            ring_gauge(
                ui,
                size,
                f,
                temp.map(|t| temp_color(t, limit)).unwrap_or(MUTED()),
                &temp.map(|t| format!("{t:.0}°C")).unwrap_or_else(dash),
                "TEMP",
                &if gpu.asleep { "asleep".to_owned() } else if nv.is_some() { format!("slowdown {limit:.0}°C") } else if temp.is_some() { "ACPI zone".to_owned() } else { "not reported".to_owned() },
            );
        });
        let power = nv.and_then(|n| n.power_w);
        let limit_w = nv.and_then(|n| n.power_limit_w);
        cols[3].vertical_centered(|ui| {
            let f = match (power, limit_w) {
                (Some(p), Some(l)) if l > 0.0 => Some(anim(ui, Id::new("ring_power").with(index), p / l)),
                _ => None,
            };
            ring_gauge(
                ui,
                size,
                f,
                ORANGE,
                &power.map(|p| format!("{p:.1} W")).unwrap_or_else(dash),
                "POWER",
                &if gpu.asleep {
                    "asleep".to_owned()
                } else {
                    limit_w.map(|l| format!("limit {l:.0} W")).unwrap_or_else(|| if nv.is_some() { "no limit reported".to_owned() } else { "not reported".to_owned() })
                },
            );
        });
        if let Some((_, peak, used_t)) = tflops {
            cols[4].vertical_centered(|ui| {
                let f = anim(ui, Id::new("ring_flops").with(index), if peak > 0.0 { (used_t / peak) as f32 } else { 0.0 });
                ring_gauge(
                    ui,
                    size,
                    Some(f),
                    PINK,
                    &format!("{used_t:.2} T"),
                    "FP32 TFLOPS",
                    &format!("of {peak:.2} T at boost"),
                );
            });
        }
    });
}

fn overview_tab(ui: &mut Ui, cx: &TabCtx) {
    let mut flow = flow_for(ui, cx);
    let snap = cx.snap;
    for (i, gpu) in snap.gpus.iter().enumerate() {
        flow.card(|ui| {
            section(
                ui,
                &gpu.name.to_uppercase(),
                Some(&format!("{}{}", gpu.vendor, gpu.nvml.as_ref().map(|n| format!("  ·  driver {}  ·  CUDA {}", n.driver, n.cuda)).unwrap_or_default())),
            );
            gpu_rings(ui, gpu, i, 74.0);
        });
    }

    if cx.settings.show_3d {
        flow.card(|ui| {
            section(ui, "COMPONENTS", None);
            crate::components::component_cards(ui, cx, 104.0);
        });
    }
    if cx.settings.show_flow {
        flow.card(|ui| {
            section(ui, "ENERGY · ACTIVITY FLOW", None);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), fill_height(ui, 150.0, 320.0)), Sense::hover());
            system_flow(ui, rect, snap);
        });
    }

    // CPU + memory rings
    flow.card(|ui| {
        section(ui, "CPU · MEMORY", Some(&cx.info.cpu_name));
        let cpu = &snap.cpu;
        let mem = &snap.mem;
        ui.columns(4, |cols| {
            cols[0].vertical_centered(|ui| {
                let f = cpu.load.map(|u| anim(ui, Id::new("ring_cpu"), u / 100.0));
                ring_gauge(ui, 74.0, f, brand::processor(), &opt_pct(cpu.load), "CPU", &format!("{} logical cores", cpu.cores.len()));
            });
            cols[1].vertical_centered(|ui| {
                let f = cpu.perf_pct.map(|p| anim(ui, Id::new("ring_freq"), (p / 100.0).min(1.0)));
                ring_gauge(
                    ui,
                    74.0,
                    f,
                    CYAN,
                    &cpu.freq_mhz.map(|m| format!("{:.2}", m / 1000.0)).unwrap_or_else(dash),
                    "GHz",
                    &cpu.base_mhz.map(|b| format!("base {:.2} GHz", b / 1000.0)).unwrap_or_default(),
                );
            });
            cols[2].vertical_centered(|ui| {
                let frac = (mem.total > 0).then(|| mem.used as f32 / mem.total as f32);
                let f = frac.map(|f| anim(ui, Id::new("ring_mem"), f));
                ring_gauge(
                    ui,
                    74.0,
                    f,
                    frac.map(|f| if f > 0.9 { RED } else { PURPLE }).unwrap_or(PURPLE),
                    &frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash),
                    "MEMORY",
                    &format!("{:.1} / {:.1} GiB", mem.used as f64 / GIB, mem.total as f64 / GIB),
                );
            });
            cols[3].vertical_centered(|ui| {
                let frac = (mem.commit_limit > 0).then(|| mem.commit_total as f32 / mem.commit_limit as f32);
                let f = frac.map(|f| anim(ui, Id::new("ring_commit"), f));
                ring_gauge(
                    ui,
                    74.0,
                    f,
                    PINK,
                    &frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash),
                    "COMMIT",
                    &format!("{:.1} / {:.1} GiB", mem.commit_total as f64 / GIB, mem.commit_limit as f64 / GIB),
                );
            });
        });
        if !cpu.cores.is_empty() {
            ui.add_space(4.0);
            core_grid(ui, &cpu.cores, 18.0, 54.0);
        }
        ui.add_space(4.0);
        fill_history(
            ui,
            cx,
            &[
                ("CPU load", "cpu.util", brand::processor(), Some(100.0), "%", 0),
                ("CPU clock", "cpu.freq", CYAN, None, " MHz", 0),
                ("CPU temp", "cpu.temp", AMBER, Some(100.0), "°C", 0),
                ("kernel time", "cpu.kernel", TEAL, Some(100.0), "%", 0),
                ("memory in use", "mem.pct", PURPLE, Some(100.0), "%", 0),
                ("commit", "mem.commit", PINK, None, " GiB", 1),
                ("hard faults", "mem.hard_faults", RED, None, "/s", 0),
                ("IRQ + DPC", "cpu.interrupt", PINK, None, "%", 1),
            ],
        );
    });

    // quick history (last 90 s)
    flow.card(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        section(ui, "LAST 90 SECONDS", Some("1 s resolution · see History tab for 24 h"));
        let mut rows: Vec<(&str, String, &str, f32, Color32)> = vec![
            ("CPU", opt_pct(snap.cpu.load), "cpu.util", 100.0, brand::processor()),
            ("MEMORY", format!("{:.1} GiB", snap.mem.used as f64 / GIB), "mem.used", (snap.mem.total as f64 / GIB) as f32, PURPLE),
            (
                "DISK",
                snap.disks.iter().find(|d| d.name == "_Total").and_then(|d| d.busy_pct).map(|b| format!("{:.0}%", b.min(100.0))).unwrap_or_else(dash),
                "disk.busy",
                100.0,
                AMBER,
            ),
            ("NET RX", fmt_bits_rate(snap.nets.iter().filter_map(|n| n.rx_bps).sum()), "net.rx", f32::NAN, GREEN),
            (
                "POWER",
                snap.power.battery.as_ref().and_then(|b| b.rate_mw).map(|r| format!("{:.1} W", r.abs() as f32 / 1000.0)).unwrap_or_else(dash),
                "power.system",
                f32::NAN,
                ORANGE,
            ),
        ];
        if let Some(gpu) = snap.gpus.first() {
            rows.insert(0, ("GPU LOAD", opt_pct(gpu_load(gpu)), "gpu0.load", 100.0, brand::card(0)));
            let (used, total) = gpu_vram(gpu);
            rows.insert(
                1,
                (
                    "GPU MEM",
                    used.map(|u| format!("{:.2} GiB", u as f64 / GIB)).unwrap_or_else(dash),
                    "gpu0.vram",
                    (total as f64 / GIB) as f32,
                    PURPLE,
                ),
            );
            if let Some(n) = &gpu.nvml {
                rows.insert(2, ("GPU TEMP", n.temp.map(|t| format!("{t} °C")).unwrap_or_else(dash), "gpu0.temp", 100.0, AMBER));
                rows.insert(3, ("GPU POWER", n.power_w.map(|p| format!("{p:.1} W")).unwrap_or_else(dash), "gpu0.power", n.power_limit_w.unwrap_or(f32::NAN), ORANGE));
                rows.insert(4, ("GPU CLOCK", n.clk_graphics.map(|c| format!("{c} MHz")).unwrap_or_else(dash), "gpu0.clock", n.max_clk_graphics.unwrap_or(2000) as f32, CYAN));
            }
        }
        let (count, gap) = (rows.len() as f32, ui.spacing().item_spacing.y);
        let height = room_left(ui).map_or(26.0, |room| {
            flow_flex(ui, ui.min_rect().height() + count * (20.0 + gap));
            ((room + gap) / count - gap).clamp(16.0, 60.0)
        });
        let shared = cx.shared.lock().unwrap();
        for (label, value, key, max, color) in rows {
            let values = history::metric_index(key).map(|i| shared.history.recent(i, 90)).unwrap_or_default();
            let max = if max.is_nan() { values.iter().copied().filter(|v| v.is_finite()).fold(0.0, f32::max) * 1.1 } else { max };
            metric_row_h(ui, height, label, &value, &values, max, color);
        }
    });

    // heavy loads
    let top_n = cx.settings.top_n.max(1);
    flow.card(|ui| {
        // three lists below each other would be a long card
        let lines = if heavy::side_by_side(ui.available_width()) { top_n } else { top_n.div_ceil(2) };
        section(ui, "HEAVY LOADS", Some(&format!("{} processes · top {lines} by CPU / GPU / RAM", snap.processes.len())));
        heavy::show(ui, snap, lines);
    });

    // drives
    let drives: Vec<&DiskSample> = snap.disks.iter().filter(|d| d.name != "_Total" && d.health.is_some()).collect();
    if !drives.is_empty() {
        flow.card(|ui| {
            section(ui, "DRIVE HEALTH", Some("from the drive's own SMART / health log"));
            for d in drives {
                drive_health_row(ui, d);
            }
        });
    }
}

/// Which process metric a top-consumers card ranks by.
#[derive(Clone, Copy)]
pub(crate) enum TopBy {
    Cpu,
    Memory,
    Io,
}

impl TopBy {
    fn amount(self, p: &ProcSample) -> f64 {
        match self {
            TopBy::Cpu => f64::from(p.cpu_pct),
            TopBy::Memory => p.ws_private as f64,
            TopBy::Io => p.io_read_bps + p.io_write_bps,
        }
    }

    /// The heaviest ones first, a hundred at most, without those that need next to nothing. With `all` it is every
    /// process: somebody who searches one wants to see it, also while it does nothing.
    fn heaviest(self, processes: &[ProcSample], all: bool) -> Vec<&ProcSample> {
        let least = match self {
            TopBy::Cpu => 0.05,
            TopBy::Memory => 1024.0 * 1024.0,
            TopBy::Io => 1.0,
        };
        let mut list: Vec<&ProcSample> = processes.iter().filter(|p| all || self.amount(p) >= least).collect();
        list.sort_by(|a, b| self.amount(b).total_cmp(&self.amount(a)).then(b.ws_private.cmp(&a.ws_private)));
        if !all {
            list.truncate(100);
        }
        list
    }
}

const TOP_CPU: [Column; 6] = [
    words("Program", 0.0, 0, ""),
    numbers("ID", 50.0, 4, "The number Windows gave the process."),
    numbers("Threads", 58.0, 5, ""),
    numbers("Memory", 74.0, 3, "Memory only this process uses."),
    numbers("CPU", 64.0, 0, "Share of the whole processor, all cores together."),
    words("", 96.0, 1, ""),
];

const TOP_MEMORY: [Column; 6] = [
    words("Program", 0.0, 0, ""),
    numbers("ID", 50.0, 4, "The number Windows gave the process."),
    numbers("With shared", 82.0, 5, "Everything it has in memory, with the parts other programs use, too."),
    numbers("Promised", 74.0, 3, "What Windows has promised it, in memory or in the page file."),
    numbers("Memory", 74.0, 0, "Memory only this process uses."),
    words("", 96.0, 1, ""),
];

const TOP_IO: [Column; 5] = [
    words("Program", 0.0, 0, ""),
    numbers("ID", 50.0, 4, "The number Windows gave the process."),
    numbers("Read", 78.0, 0, "Files, network and devices together: Windows does not tell them apart."),
    numbers("Write", 78.0, 0, "Files, network and devices together: Windows does not tell them apart."),
    words("", 96.0, 1, ""),
];

/// Card listing the heaviest processes by one metric: the first ones where the page scrolls, all
/// that count for something where the card has a height of its own, and in its sheet.
pub(crate) fn top_processes_card(flow: &mut Flow, cx: &TabCtx, by: TopBy) {
    const FIRST: usize = 10;
    let snap = cx.snap;
    let (title, color, columns): (_, _, &[Column]) = match by {
        TopBy::Cpu => ("TOP CPU CONSUMERS", brand::processor(), &TOP_CPU),
        TopBy::Memory => ("TOP MEMORY CONSUMERS", PURPLE, &TOP_MEMORY),
        TopBy::Io => ("TOP DISK I/O", AMBER, &TOP_IO),
    };
    let drive = drive_art(snap.disks.iter().filter(|d| d.name != "_Total"), cx.info);
    flow.card(|ui| {
        section(ui, title, Some(&format!("{} processes · live", snap.processes.len())));
        let height = zoom::list_height(ui, Table::natural(FIRST, FIRST, false), f32::INFINITY);
        finder::over(ui, title, "Search a program", snap.processes.len(), height, |ui, find, height| {
            let mut top = by.heaviest(&snap.processes, find.is_on());
            let whole = match by {
                TopBy::Cpu => 100.0,
                TopBy::Memory => snap.mem.total.max(1) as f64,
                TopBy::Io => top.first().map_or(1.0, |p| by.amount(p)).max(1.0),
            };
            if !find.sift(ui, &mut top, |find, p| find.finds(&[&p.name, &p.pid.to_string()])) {
                return;
            }
            if top.is_empty() {
                ui.label(RichText::new("nothing to show right now").size(10.5).color(DIM()));
                return;
            }
            // a page that scrolls has no list that scrolls in it, but whoever searches gets all that fits
            let total = if room_left(ui).is_some() || find.is_on() { top.len() } else { top.len().min(FIRST) };
            let table = Table { jump: find.jump(), ..Table::new(title, columns, height) };
            table.show(ui, total, &mut |line, pen| {
                let p = top[line];
                pen.about(p.pid, false);
                pen.process(p.pid, &p.name, "");
                pen.number(&p.pid.to_string());
                match by {
                    TopBy::Cpu => {
                        pen.number(&p.threads.to_string());
                        pen.number(&fmt_bytes(p.ws_private));
                        pen.part(Art::Processor, &format!("{:.1}%", p.cpu_pct), p.cpu_pct, 100.0, color);
                    }
                    TopBy::Memory => {
                        pen.number(&fmt_bytes(p.ws));
                        pen.number(&fmt_bytes(p.private_bytes));
                        let share = (p.ws_private as f64 / whole * 100.0) as f32;
                        pen.part(Art::Memory, &fmt_bytes(p.ws_private), share, 100.0, color);
                    }
                    TopBy::Io => {
                        for bps in [p.io_read_bps, p.io_write_bps] {
                            pen.part(drive, &unless_zero(bps, || fmt_rate(bps)), of_speed(bps) * 100.0, 300.0, color);
                        }
                    }
                }
                pen.bar(by.amount(p) / whole, color);
            });
        });
    });
}

pub(crate) fn drive_health_row(ui: &mut Ui, d: &DiskSample) {
    let Some(h) = &d.health else {
        return;
    };
    ui.horizontal(|ui| {
        let health = h.nvme.as_ref().map(|n| (100 - n.percentage_used.min(100)) as f32 / 100.0);
        let f = health.map(|v| anim(ui, Id::new("drive_health").with(&d.name), v));
        ring_gauge(
            ui,
            56.0,
            f,
            health.map(|v| if v < 0.2 { RED } else if v < 0.5 { AMBER } else { TEAL }).unwrap_or(MUTED()),
            &health.map(|v| format!("{:.0}%", v * 100.0)).unwrap_or_else(dash),
            "HEALTH",
            if h.nvme.is_some() { "100 − wear" } else { "no SMART" },
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(format!("{}  ·  {}", if h.model.is_empty() { format!("disk {}", d.name) } else { h.model.clone() }, h.bus_type)).size(11.5));
            let mut parts = Vec::new();
            if let Some(t) = h.temperature_c {
                parts.push(fmt_temp(t, 0));
            }
            if let Some(n) = &h.nvme {
                parts.push(format!("{} h powered", group_thousands(n.power_on_hours)));
                parts.push(format!("{} cycles", group_thousands(n.power_cycles)));
                parts.push(format!("{} written", fmt_bytes(n.data_written_bytes.min(u64::MAX as u128) as u64)));
                parts.push(format!("spare {}%", n.available_spare));
                parts.push(format!("{} media errors", n.media_errors));
                parts.push(format!("{} unsafe shutdowns", n.unsafe_shutdowns));
                if n.critical_warning != 0 {
                    parts.push(format!("CRITICAL WARNING 0x{:02X}", n.critical_warning));
                }
            }
            ui.label(RichText::new(dots_stay(&parts.join("  ·  "))).size(10.0).color(if h.nvme.as_ref().map(|n| n.critical_warning != 0 || n.media_errors > 0).unwrap_or(false) { RED } else { MUTED() }));
            if let Some(busy) = d.busy_pct {
                ui.label(RichText::new(format!("busy {:.0}%  ·  R {}  W {}", busy.min(100.0), d.read_bps.map(fmt_rate).unwrap_or_else(dash), d.write_bps.map(fmt_rate).unwrap_or_else(dash))).size(10.0).color(DIM()));
            }
        });
    });
}

pub(crate) fn metric_row_h(ui: &mut Ui, height: f32, label: &str, value: &str, values: &[f32], max: f32, color: Color32) {
    ui.horizontal(|ui| {
        let (label_rect, _) = ui.allocate_exact_size(vec2(72.0, height), Sense::hover());
        ui.painter().text(label_rect.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(10.5), MUTED());
        let (value_rect, _) = ui.allocate_exact_size(vec2(78.0, height), Sense::hover());
        ui.painter().text(value_rect.right_center(), Align2::RIGHT_CENTER, value, FontId::monospace(11.5), color);
        ui.add_space(4.0);
        sparkline(ui, values, max, color, vec2(ui.available_width(), height), 90);
    });
}

/// One bar per core, none narrower than `least`: in as few rows as possible, all of the same length.
/// They share the height that is left in the card, up to `tall` each; in a page that scrolls
/// each gets `tall`. Nothing is drawn where not even short bars fit.
pub(crate) fn core_grid(ui: &mut Ui, cores: &[f32], least: f32, tall: f32) {
    const GAP: f32 = 3.0;
    if cores.is_empty() {
        return;
    }
    let width = ui.available_width() + GAP;
    let most = ((width / (least + GAP)).floor() as usize).max(1);
    let rows = cores.len().div_ceil(most);
    let per_row = cores.len().div_ceil(rows).max(1);
    let bar_w = (width / per_row as f32 - GAP).clamp(4.0, 60.0);
    let gap = ui.spacing().item_spacing.y;
    let bar_h = room_left(ui).map_or(tall, |room| ((room + gap) / rows as f32 - gap).min(tall));
    if bar_h < 24.0 {
        return;
    }
    let own = brand::processor();
    let towards = if own == RED { ORANGE } else { CYAN };
    for (row_i, row) in cores.chunks(per_row).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (i, v) in row.iter().enumerate() {
                let idx = row_i * per_row + i;
                let f = anim(ui, Id::new("core").with(idx), v / 100.0);
                let name = if bar_h >= 46.0 { idx.to_string() } else { String::new() };
                vbar(ui, f, lerp_color(own, towards, (idx as f32 / cores.len().max(1) as f32) * 0.6), &name, vec2(bar_w, bar_h));
            }
        });
    }
}

// ---- GPU tab ---------------------------------------------------------------

fn gpu_tab(ui: &mut Ui, cx: &TabCtx) {
    let mut flow = flow_for(ui, cx);
    let snap = cx.snap;
    if snap.gpus.is_empty() {
        flow.card(|ui| {
            ui.label(RichText::new("No GPU adapter reported by DXGI or the GPU performance counters.").color(MUTED()));
        });
        return;
    }
    for (i, gpu) in snap.gpus.iter().enumerate() {
        flow.card(|ui| gpu_card(ui, cx, gpu, i));
    }
}

/// Everything about one graphics card: two columns where there is room for them.
fn gpu_card(ui: &mut Ui, cx: &TabCtx, gpu: &GpuSample, i: usize) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(&gpu.name).size(14.0).strong());
        tag(ui, &gpu.vendor, brand::card(i));
        if let Some(n) = &gpu.nvml {
            tag(ui, &format!("NVML · driver {}", n.driver), MUTED());
            tag(ui, &format!("CUDA {}", n.cuda), MUTED());
            if let Some(p) = &n.pstate {
                tag(ui, p, MUTED());
            }
        }
    });
    ui.label(
        RichText::new(together([
            if cfg!(windows) { format!("LUID {}", gpu.luid) } else { String::new() },
            format!("vendor 0x{:04X} device 0x{:04X}", gpu.vendor_id, gpu.device_id),
            format!("dedicated {}", fmt_gib(gpu.dedicated_total)),
            format!("shared {}", fmt_gib(gpu.shared_total)),
        ]))
        .size(10.0)
        .color(DIM()),
    );
    if gpu.asleep {
        ui.label(
            RichText::new(here!("Windows has switched this card off to save power. Pulse leaves it asleep; its readings come back as soon as a program uses it."))
                .size(11.0)
                .color(BLUE),
        );
    }
    ui.add_space(4.0);
    gpu_rings(ui, gpu, 100 + i, 74.0);
    ui.add_space(4.0);
    if ui.available_width() < 640.0 {
        gpu_engines(ui, gpu);
        gpu_memory(ui, gpu, i);
        gpu_clocks(ui, cx, gpu);
        gpu_details(ui, gpu, i);
        gpu_processes(ui, gpu, i);
        return;
    }
    ui.scope(|ui| {
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 24.0);
        ui.columns(2, |halves| {
            for half in halves.iter_mut() {
                half.spacing_mut().item_spacing.x = gap;
            }
            gpu_engines(&mut halves[0], gpu);
            gpu_clocks(&mut halves[0], cx, gpu);
            gpu_memory(&mut halves[0], gpu, i);
            gpu_graphs(&mut halves[0], cx, gpu, i);
            gpu_details(&mut halves[1], gpu, i);
            gpu_processes(&mut halves[1], gpu, i);
        });
    });
}

fn gpu_engines(ui: &mut Ui, gpu: &GpuSample) {
    section(ui, "ENGINES", Some(if cfg!(windows) { "Windows' own counters" } else { "as the driver counts them" }));
    if gpu.engines.is_empty() {
        ui.label(RichText::new("no engine activity reported").size(11.0).color(DIM()));
    }
    let color = |name: &str| match name.to_ascii_lowercase().as_str() {
        "3d" => BLUE,
        "cuda" | "compute" | "compute_0" | "compute_1" => NV_GREEN,
        "copy" => CYAN,
        "videodecode" => PINK,
        "videoencode" => ORANGE,
        "videoprocessing" => PURPLE,
        _ => MUTED(),
    };
    let bars: Vec<_> = gpu.engines.iter().map(|(name, pct)| (name.as_str(), format!("{pct:.1}%"), Some(pct / 100.0), color(name))).collect();
    hbars(ui, "100.0%", &bars);
    if let Some(n) = gpu.nvml.as_ref().filter(|_| cfg!(windows)) {
        // always there, so that nothing below moves when the load comes and goes
        let seen = gpu.engines.iter().map(|(_, v)| *v).fold(0.0, f32::max);
        let hidden = n.gpu_util.is_some_and(|u| u as f32 > seen + 20.0);
        let text = if hidden { "Working now, but not counted here: trust the LOAD ring" } else { "CUDA work is not counted here: trust the LOAD ring" };
        ui.add(egui::Label::new(RichText::new(text).size(10.5).color(if hidden { AMBER } else { DIM() })).truncate()).on_hover_text(crate::words::here(format!(
            "The driver reports {} % work on the compute cores, Windows' counters see at most {seen:.0} %. With this driver, training and other CUDA programs do not reach the counters that Task Manager shows.",
            n.gpu_util.unwrap_or(0)
        )));
    }
    ui.add_space(4.0);
}

fn gpu_memory(ui: &mut Ui, gpu: &GpuSample, i: usize) {
    section(ui, "MEMORY", None);
    let bytes = |v: Option<u64>| v.map(fmt_bytes).unwrap_or_else(dash);
    let mut items = vec![
        ("Dedicated used".to_owned(), bytes(gpu.dedicated_used)),
        ("Shared used".to_owned(), bytes(gpu.shared_used)),
        ("Total committed".to_owned(), bytes(gpu.committed)),
        ("Dedicated budget".to_owned(), bytes(gpu.local_budget)),
        ("Shared budget".to_owned(), bytes(gpu.nonlocal_budget)),
        ("Dedicated total".to_owned(), fmt_bytes(gpu.dedicated_total)),
    ];
    if let Some(n) = &gpu.nvml {
        items.push(("VRAM used (driver)".to_owned(), bytes(n.mem_used)));
        items.push(("VRAM total (driver)".to_owned(), fmt_bytes(n.mem_total)));
        items.push(("Memory controller load".to_owned(), opt_pct(n.mem_util)));
    }
    stat_grid(ui, &format!("gpu_mem_{i}"), 3, &items);
    ui.add_space(4.0);
}

fn gpu_clocks(ui: &mut Ui, cx: &TabCtx, gpu: &GpuSample) {
    let Some(n) = &gpu.nvml else { return };
    section(ui, "CLOCKS", Some("MHz now / at most"));
    // the driver counts its cards in this order, and the first one is measured
    let first = cx.snap.gpus.iter().find(|other| other.nvml.is_some()).is_some_and(|other| std::ptr::eq(other, gpu));
    let tip = "Looks for the clock at which a watt does the most work, and lets a profile hold it.";
    if first && crate::hold::has_clock(cx.settings, cx.info) && title_button(ui, crate::icons::Icon::Gauge, "Best clock", tip) {
        crate::tabs_tune::ask(ui.ctx());
    }
    let bars = [
        ("Graphics", n.clk_graphics, n.max_clk_graphics, CYAN),
        ("SM", n.clk_sm, n.max_clk_sm, CYAN),
        ("Memory", n.clk_mem, n.max_clk_mem, PURPLE),
        ("Video", n.clk_video, n.max_clk_video, MUTED()),
    ]
    .map(|(label, now, most, color)| match (now, most) {
        (Some(now), Some(most)) if most > 0 => (label, format!("{now} / {most}"), Some(now as f32 / most as f32), color),
        (Some(now), _) => (label, now.to_string(), None, color),
        _ => (label, dash(), None, color),
    });
    hbars(ui, "00000 / 00000", &bars);
    ui.add_space(4.0);
}

fn gpu_details(ui: &mut Ui, gpu: &GpuSample, i: usize) {
    let Some(n) = &gpu.nvml else { return };
    let whole = |v: Option<u32>| v.map(|v| v.to_string()).unwrap_or_else(dash);
    section(ui, "WHAT THE DRIVER SAYS", Some("NVML"));
    let peak = |clock: Option<u32>| match (n.cuda_cores, clock) {
        (Some(cores), Some(clock)) => format!("{:.2}", cores as f64 * 2.0 * clock as f64 * 1e6 / 1e12),
        _ => dash(),
    };
    let rows = [
        ("Encoder (NVENC)", opt_pct(n.enc_util)),
        ("Decoder (NVDEC)", opt_pct(n.dec_util)),
        ("Fan", n.fan.map(|f| format!("{f}%")).unwrap_or_else(|| "passive / n/a".to_owned())),
        ("PCIe link", format!("Gen{} x{} (max Gen{} x{})", whole(n.pcie_gen), whole(n.pcie_width), whole(n.pcie_max_gen), whole(n.pcie_max_width))),
        ("PCIe to the GPU", n.pcie_rx_kbs.map(|k| fmt_rate(k as f64 * 1024.0)).unwrap_or_else(dash)),
        ("PCIe from the GPU", n.pcie_tx_kbs.map(|k| fmt_rate(k as f64 * 1024.0)).unwrap_or_else(dash)),
        ("Energy since driver start", n.energy_mj.map(|mj| format!("{:.2} Wh", mj as f64 / 3_600_000.0)).unwrap_or_else(dash)),
        ("Slows down / shuts down at", format!("{} / {} °C", whole(n.temp_slowdown), whole(n.temp_shutdown))),
        ("Architecture", format!("{} · CC {}", n.arch, n.compute_capability)),
        ("CUDA cores", whole(n.cuda_cores)),
        ("Memory bus", n.mem_bus_width.map(|w| format!("{w} bit")).unwrap_or_else(dash)),
        ("VBIOS", n.vbios.clone()),
        ("PCI bus", n.bus_id.clone()),
        ("FP32 peak now / boost", format!("{} / {} TFLOPS", peak(n.clk_graphics), peak(n.max_clk_graphics))),
    ];
    let rows: Vec<(String, String)> = rows.into_iter().map(|(name, value)| (name.to_owned(), value)).collect();
    kv_list(ui, &format!("gpu_nvml_{i}"), &rows);
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Throttle").size(10.5).color(MUTED()));
        match &n.throttle {
            Some(list) if list.is_empty() => tag(ui, "none, full boost", GREEN),
            Some(list) => {
                for (label, severity) in list {
                    tag(ui, label, match severity { 0 => MUTED(), 1 => AMBER, _ => RED });
                }
            }
            None => tag(ui, "not reported", DIM()),
        }
    });
    ui.add_space(4.0);
}

fn gpu_graphs(ui: &mut Ui, cx: &TabCtx, gpu: &GpuSample, i: usize) {
    let key = |name: &str| format!("gpu{i}.{name}");
    let (load, vram, shared, temp, power, clock) = (key("load"), key("vram"), key("shared"), key("temp"), key("power"), key("clock"));
    if gpu.nvml.is_some() {
        fill_history(
            ui,
            cx,
            &[
                ("load", &load, brand::card(i), Some(100.0), "%", 0),
                ("VRAM", &vram, PURPLE, Some((gpu.dedicated_total as f64 / GIB) as f32), " GiB", 2),
                ("temp", &temp, AMBER, Some(100.0), "°C", 0),
                ("power", &power, ORANGE, None, " W", 1),
                ("clock", &clock, CYAN, None, " MHz", 0),
            ],
        );
    } else {
        fill_history(
            ui,
            cx,
            &[
                ("load", &load, brand::card(i), Some(100.0), "%", 0),
                ("memory", &shared, PURPLE, None, " GiB", 2),
                ("temp", &temp, AMBER, Some(100.0), "°C", 0),
            ],
        );
    }
}

const GPU_PROCESSES: [Column; 8] = [
    words("Program", 0.0, 0, ""),
    numbers("ID", 50.0, 5, "The number Windows gave the process."),
    words("Engine", 92.0, 6, "The part of the graphics card it uses most."),
    numbers("Load", 66.0, 0, "Load of that engine, as Windows counts it."),
    numbers("Kernels", 58.0, 1, "How busy it keeps the compute cores, as the driver says."),
    numbers("Dedicated", 74.0, 2, "Memory of the graphics card itself."),
    numbers("Shared", 74.0, 3, "Normal memory the card uses."),
    words("Kind", 72.0, 4, "What the driver says it does on the card."),
];

fn gpu_processes(ui: &mut Ui, gpu: &GpuSample, i: usize) {
    section(ui, "PROCESSES ON THIS GPU", Some(&gpu.procs.len().to_string()));
    if gpu.procs.is_empty() {
        ui.label(RichText::new("none").size(11.0).color(DIM()));
        return;
    }
    // what only the NVIDIA driver knows has no place in the table of another card
    let driver = gpu.nvml.as_ref().filter(|n| !n.procs.is_empty());
    let columns: Vec<Column> = GPU_PROCESSES.into_iter().filter(|c| driver.is_some() || !matches!(c.title, "Kernels" | "Kind")).collect();
    let height = zoom::list_height(ui, Table::natural(gpu.procs.len(), 14, false), f32::INFINITY);
    let salt = format!("gpu_procs_{i}");
    let vram = gpu_vram(gpu).1.max(1 << 30) as f64;
    let color = brand::card(i);
    finder::over(ui, &salt, "Search a program", gpu.procs.len(), height, |ui, find, height| {
        let mut procs: Vec<&GpuProc> = gpu.procs.iter().collect();
        if !find.sift(ui, &mut procs, |find, p| find.finds(&[&p.name, &p.pid.to_string()])) {
            return;
        }
        let table = Table { least: 300.0, jump: find.jump(), ..Table::new(&salt, &columns, height) };
        table.show(ui, procs.len(), &mut |line, pen| {
            let p = procs[line];
            pen.about(p.pid, false);
            pen.quiet(p.pct < 0.05);
            pen.process(p.pid, &p.name, "");
            pen.number(&p.pid.to_string());
            pen.text(&p.engine);
            let load = if p.pct < 0.05 { 0.0 } else { p.pct };
            pen.part(Art::Card, &unless_zero(load as f64, || format!("{load:.1}%")), load, 60.0, color);
            let known = driver.and_then(|n| n.procs.iter().find(|of| of.pid == p.pid));
            if driver.is_some() {
                let kernels = known.and_then(|n| n.sm).unwrap_or(0);
                pen.share(&unless_zero(kernels as f64, || format!("{kernels}%")), kernels as f32 / 60.0, NV_GREEN);
            }
            for bytes in [p.dedicated, p.shared] {
                let text = unless_zero((bytes >> 20) as f64, || fmt_bytes(bytes));
                pen.part(Art::Memory, &text, if bytes < 1 << 20 { 0.0 } else { (bytes as f64 / vram * 100.0) as f32 }, 100.0, TEAL);
            }
            match known {
                Some(n) if n.compute => pen.tag(if n.graphics { "CUDA + 3D" } else { "CUDA" }, NV_GREEN),
                Some(n) if n.graphics => pen.tag("3D", BLUE),
                _ => pen.skip(),
            }
        });
    });
}

// ---- CPU tab ---------------------------------------------------------------

fn cpu_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut flow = flow_for(ui, cx);
    let cpu = &cx.snap.cpu;
    let sys = &cx.snap.system;
    flow.card(|ui| {
        section(ui, &cx.info.cpu_name.to_uppercase(), Some(&format!("{} logical processors", cx.info.logical_cpus)));
        ui.columns(4, |cols| {
            cols[0].vertical_centered(|ui| {
                let f = cpu.load.map(|u| anim(ui, Id::new("cpu_ring_util"), u / 100.0));
                ring_gauge(ui, 74.0, f, brand::processor(), &opt_pct(cpu.load), "LOAD", "time the cores work");
            });
            cols[1].vertical_centered(|ui| {
                let f = cpu.perf_pct.map(|p| anim(ui, Id::new("cpu_ring_perf"), (p / 100.0).min(1.0)));
                ring_gauge(
                    ui,
                    74.0,
                    f,
                    CYAN,
                    &cpu.freq_mhz.map(|m| format!("{:.2}", m / 1000.0)).unwrap_or_else(dash),
                    "GHz",
                    &format!("{} of base {}", opt_pct(cpu.perf_pct), cpu.base_mhz.map(|b| format!("{b:.0} MHz")).unwrap_or_default()),
                );
            });
            cols[2].vertical_centered(|ui| {
                let f = cpu.temp_c.map(|t| anim(ui, Id::new("cpu_ring_temp"), t / 100.0));
                ring_gauge(
                    ui,
                    74.0,
                    f,
                    cpu.temp_c.map(|t| temp_color(t, 100.0)).unwrap_or(MUTED()),
                    &cpu.temp_c.map(|t| format!("{t:.0}°C")).unwrap_or_else(dash),
                    "TEMP",
                    if cpu.temp_c.is_some() { "ACPI CPU zone" } else { "no CPU thermal zone" },
                );
            });
            cols[3].vertical_centered(|ui| {
                let f = cpu.privileged.map(|p| anim(ui, Id::new("cpu_ring_kernel"), p / 100.0));
                ring_gauge(ui, 74.0, f, PURPLE, &opt_pct(cpu.privileged), "KERNEL", &format!("user {}", opt_pct(cpu.user)));
            });
        });
        ui.add_space(4.0);
        section(ui, "PER CORE (load %)", Some(&format!("{} cores", cpu.cores.len())));
        core_grid(ui, &cpu.cores, 22.0, 54.0);
        if !cpu.cores_perf.is_empty() {
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "per-core frequency: {}",
                    cpu.cores_perf
                        .iter()
                        .map(|p| if p.is_nan() { dash() } else { format!("{:.1}", p / 100.0 * cpu.base_mhz.unwrap_or(0.0) / 1000.0) })
                        .collect::<Vec<_>>()
                        .join("  ")
                        + " GHz"
                ))
                .size(10.0)
                .color(DIM()),
            );
        }
        ui.add_space(4.0);
        fill_history(
            ui,
            cx,
            &[
                ("load", "cpu.util", brand::processor(), Some(100.0), "%", 0),
                ("clock", "cpu.freq", CYAN, None, " MHz", 0),
                ("temp", "cpu.temp", AMBER, Some(100.0), "°C", 0),
                ("kernel", "cpu.kernel", PURPLE, Some(100.0), "%", 0),
                ("IRQ + DPC", "cpu.interrupt", RED, None, "%", 1),
            ],
        );
    });
    flow.card(|ui| {
        section(ui, "TIME BREAKDOWN · RATES", None);
        let items = vec![
            ("User time".to_owned(), opt_pct(cpu.user)),
            ("Privileged (kernel)".to_owned(), opt_pct(cpu.privileged)),
            ("Interrupt time".to_owned(), opt_f(cpu.interrupt, 1, "%")),
            ("DPC time".to_owned(), opt_f(cpu.dpc, 1, "%")),
            ("Work vs base clock".to_owned(), opt_pct(cpu.utility)),
            ("Idle C1 / C2 / C3".to_owned(), format!("{} / {} / {}", opt_pct(cpu.c1), opt_pct(cpu.c2), opt_pct(cpu.c3))),
            ("Interrupts".to_owned(), cpu.interrupts_ps.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("DPC rate".to_owned(), cpu.dpc_rate.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("Context switches".to_owned(), sys.context_switches_ps.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("System calls".to_owned(), sys.syscalls_ps.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("Exceptions".to_owned(), sys.exceptions_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash)),
            ("Processor queue".to_owned(), cpu.queue_len.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
            ("Processes".to_owned(), sys.processes.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
            ("Threads".to_owned(), sys.threads.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
            ("Handles".to_owned(), sys.handles.map(|v| group_thousands(v as u64)).unwrap_or_else(dash)),
            ("Uptime".to_owned(), sys.uptime_s.map(fmt_duration).unwrap_or_else(dash)),
        ];
        stat_grid(ui, "cpu_stats", 4, &items);
    });
    flops_card(&mut flow, cx, state);
    let sm = &cx.info.smbios;
    flow.card(|ui| {
        section(ui, if sm.cpu_cores > 0 { "PROCESSOR (SMBIOS)" } else { "PROCESSOR" }, None);
        let topology = &cx.info.specs.topology;
        let (cores, threads) = if sm.cpu_cores > 0 { (sm.cpu_cores, sm.cpu_threads) } else { (topology.physical_cores, topology.logical) };
        let mhz = |value: u32| if value > 0 { format!("{value} MHz") } else { String::new() };
        let mut rows = vec![
            ("Model".to_owned(), if sm.cpu_version.is_empty() { cx.info.cpu_name.clone() } else { sm.cpu_version.clone() }),
            ("Socket".to_owned(), sm.cpu_socket.clone()),
            ("Cores / threads".to_owned(), format!("{cores} / {threads}")),
            ("Logical processors".to_owned(), cx.info.logical_cpus.to_string()),
            ("Highest clock".to_owned(), mhz(sm.cpu_max_mhz)),
            ("Clock at the start".to_owned(), mhz(sm.cpu_current_mhz)),
            ("Base clock".to_owned(), cpu.base_mhz.map(|b| format!("{b:.0} MHz")).unwrap_or_else(dash)),
        ];
        // what the firmware does not tell is left out
        rows.retain(|(_, value)| !value.is_empty());
        kv_list(ui, "cpu_static", &rows);
    });
    thermal_card(&mut flow, cx);
    top_processes_card(&mut flow, cx, TopBy::Cpu);
}

const ZONES: [Column; 5] = [
    words("Zone", 74.0, 0, "The name the firmware gave it. The dot is its colour in the chart."),
    words("Meaning", 0.0, 0, ""),
    words("Temperature", 128.0, 0, ""),
    numbers("Passive limit", 80.0, 2, "How much of its speed the device may keep while it cools down: 100% is no limit."),
    numbers("Reasons", 62.0, 3, "Why the firmware slows the device down; 0x0 is no reason."),
];
const ZONE_COLORS: [Color32; 10] = [AMBER, BLUE, RED, NV_GREEN, PURPLE, CYAN, PINK, TEAL, ORANGE, GREEN];

fn thermal_card(flow: &mut Flow, cx: &TabCtx) {
    let zones = &cx.snap.thermal;
    flow.card(|ui| {
        let title = if cfg!(windows) { "ACPI THERMAL ZONES" } else { "TEMPERATURES" };
        section(ui, title, Some(&format!("{} zones", zones.len())));
        if let Some(turns) = cx.snap.fan_turns {
            fans_row(ui, turns);
        }
        if zones.is_empty() {
            ui.label(RichText::new("no thermal zones exposed by firmware").size(11.0).color(DIM()));
            return;
        }
        let color = |zone: usize| ZONE_COLORS[zone % ZONE_COLORS.len()];
        let table = Table { rest: 70.0, least: 300.0, ..Table::new("zones", &ZONES, Table::natural(zones.len(), 40, false)) };
        table.show(ui, zones.len(), &mut |line, pen| {
            let zone = &zones[line];
            if let Some(cell) = pen.cell() {
                let painter = pen.ui.painter();
                painter.circle_filled(pos2(cell.left() + 9.0, cell.center().y), 3.0, color(line));
                painter.text(pos2(cell.left() + 18.0, cell.center().y), Align2::LEFT_CENTER, &zone.name, FontId::monospace(11.0), TEXT());
            }
            pen.text(&zone.friendly);
            if let Some(cell) = pen.cell() {
                let painter = pen.ui.painter();
                let at = pos2(cell.left() + 7.0, cell.center().y);
                match zone.temp_c {
                    Some(t) => {
                        let heat = temp_color(t, 95.0);
                        painter.text(at, Align2::LEFT_CENTER, fmt_temp(t, 1), FontId::monospace(11.0), heat);
                        let track = Rect::from_min_max(pos2(cell.left() + 58.0, at.y - 3.0), pos2(cell.right() - 7.0, at.y + 3.0));
                        painter.rect_filled(track, 3.0, TRACK());
                        painter.rect_filled(track.with_max_x(track.left() + track.width() * (t / 100.0).clamp(0.02, 1.0)), 3.0, heat);
                    }
                    None => {
                        painter.text(at, Align2::LEFT_CENTER, "no reading", FontId::proportional(11.0), DIM());
                    }
                }
            }
            pen.number(&zone.passive_limit.map(|p| format!("{p:.0}%")).unwrap_or_else(dash));
            pen.number(&zone.throttle_reasons.map(|r| format!("0x{:X}", r as u32)).unwrap_or_else(dash));
        });
        zones_chart(ui, cx, &color);
    });
}

/// How fast the fans of the laptop turn, each with a wheel that turns along.
fn fans_row(ui: &mut Ui, turns: [u16; 2]) {
    /// About as fast as the fans of a laptop get.
    const FASTEST: f32 = 6_000.0;
    let width = (ui.available_width() - 8.0) / 2.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (i, rpm) in turns.into_iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 6.0, faint(4));
            let middle = pos2(rect.left() + 17.0, rect.center().y);
            let color = if rpm == 0 { DIM() } else { TEAL };
            // slower than the real one, whose blades nobody could see
            let angle = if animations() { ui.input(|i| i.time) as f32 * rpm as f32 / 900.0 } else { 0.0 };
            painter.circle_stroke(middle, 10.5, stroke(1.2, color.gamma_multiply(0.6)));
            for blade in 0..3 {
                let at = angle + blade as f32 * std::f32::consts::TAU / 3.0;
                let point = |radius: f32, turn: f32| middle + radius * egui::Vec2::angled(at + turn);
                painter.add(egui::Shape::convex_polygon(vec![middle, point(8.6, -0.32), point(8.6, 0.45)], color, egui::Stroke::NONE));
            }
            painter.circle_filled(middle, 2.4, CARD());
            let name = painter.text(pos2(rect.left() + 34.0, rect.center().y), Align2::LEFT_CENTER, format!("Fan {}", i + 1), FontId::proportional(11.0), MUTED()).right();
            let words = if rpm == 0 { "stands still".to_owned() } else { format!("{} RPM", group_thousands(rpm as u64)) };
            let value = painter.text(pos2(rect.right() - 9.0, rect.center().y), Align2::RIGHT_CENTER, words, FontId::monospace(11.5), TEXT()).left();
            let track = Rect::from_min_max(pos2(name + 10.0, rect.center().y - 3.0), pos2(value - 10.0, rect.center().y + 3.0));
            if track.width() > 20.0 {
                painter.rect_filled(track, 3.0, TRACK());
                painter.rect_filled(track.with_max_x(track.left() + track.width() * (rpm as f32 / FASTEST).clamp(0.0, 1.0)), 3.0, color);
            }
            response.on_hover_text("Turns per minute, read from the BIOS every few seconds. The BIOS decides how fast the fans turn; programs cannot.");
        }
    });
    if turns != [0, 0] {
        anim_tick(ui.ctx());
    }
    ui.add_space(3.0);
}

/// All zones over the last half hour, in the room the table leaves.
fn zones_chart(ui: &mut Ui, cx: &TabCtx, color: &dyn Fn(usize) -> Color32) {
    const MINUTES: f64 = 30.0;
    flow_flex(ui, ui.min_rect().height());
    let height = room_left(ui).map_or(130.0, |room| (room - 32.0).min(360.0));
    if height < 80.0 {
        return;
    }
    let now = cx.snap.t_unix;
    let lines: Vec<Vec<(f64, f64)>> = kept(ui, "zones", 5.0, || {
        let Ok(shared) = cx.shared.lock() else { return Vec::new() };
        let level = shared.history.level_for_range(MINUTES * 60.0);
        let of = |zone| history::zone_metric(zone).map(|m| shared.history.series(m, level, now - MINUTES * 60.0, now)).unwrap_or_default();
        let mut lines: Vec<Vec<(f64, f64)>> = (0..cx.snap.thermal.len()).map(|zone| chart::averages(&of(zone))).collect();
        if fahrenheit() {
            lines.iter_mut().flatten().for_each(|p| p.1 = p.1 * 1.8 + 32.0);
        }
        lines
    });
    ui.add_space(6.0);
    ui.label(RichText::new("LAST 30 MINUTES").size(10.0).color(DIM()));
    let lines: Vec<plot::Line> = cx
        .snap
        .thermal
        .iter()
        .zip(lines)
        .enumerate()
        .filter(|(_, (_, points))| points.iter().any(|p| p.1.is_finite()))
        .map(|(i, (zone, points))| plot::Line::new(zone.name.as_str(), color(i), points, if fahrenheit() { "°F" } else { "°C" }).decimals(0))
        .collect();
    let time = plot::Across::Time { utc_offset: cx.utc_offset };
    plot::Plot { across: time, height, x_range: Some((now - MINUTES * 60.0, now)), legend: false, ..Default::default() }.show(ui, Id::new("zones"), &lines);
}

// ---- memory tab ------------------------------------------------------------

fn memory_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut flow = flow_for(ui, cx);
    // memory findings from the diagnosis rules, with the rules themselves
    let mine: Vec<crate::diagnostics::Finding> = state.findings.iter().filter(|f| f.area == "Memory").cloned().collect();
    let thr = state.settings.thresholds.clone();
    let hard_faults = cx.snap.mem.hard_faults_ps;
    flow.card(|ui| {
        section(ui, "MEMORY FAULTS · CHECKS", Some(&format!("{} rule{} firing · checked every 2 s", mine.len(), if mine.len() == 1 { "" } else { "s" })));
        if mine.is_empty() {
            ui.horizontal(|ui| {
                tag(ui, "ALL CLEAR", GREEN);
                ui.label(RichText::new("no memory pressure, paging, commit or leak issue right now").size(11.0).color(MUTED()));
            });
        }
        for f in &mine {
            ui.horizontal(|ui| {
                tag(ui, f.severity.label(), crate::dashboard::severity_color(f.severity));
                ui.add(egui::Label::new(RichText::new(&f.title).size(12.5).strong()).truncate());
            });
            ui.add(egui::Label::new(RichText::new(&f.detail).size(10.5).color(MUTED())).wrap());
            ui.add_space(2.0);
        }
        ui.add_space(4.0);
        ui.label(RichText::new("WHAT IS WATCHED").size(10.0).color(DIM()));
        let fired = |needle: &str| mine.iter().any(|f| f.title.to_ascii_lowercase().contains(needle));
        for (rule, needle) in [
            ("Physical memory exhausted · almost nothing free".to_owned(), "exhausted"),
            (format!("Memory pressure · more than {:.0} % in use", thr.mem_warn_pct), "pressure"),
            (format!("Commit charge above {:.0} % of its limit", thr.commit_warn_pct), "commit"),
            (format!("Heavy paging · hard page faults above {:.0}/s (now {})", thr.hard_faults_ps, hard_faults.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash)), "paging"),
            (format!("A process growing by more than {:.0} MB per 10 min (leak candidate)", thr.leak_mb_per_10min), "growing"),
            ("A process holding an unusual number of handles".to_owned(), "handles"),
        ] {
            ui.horizontal(|ui| {
                let on = fired(needle);
                tag(ui, if on { "FIRING" } else { "ok" }, if on { AMBER } else { DIM() });
                ui.add(egui::Label::new(RichText::new(rule).size(10.5).color(if on { TEXT() } else { MUTED() })).truncate());
            });
        }
    });
    let mem = &cx.snap.mem;
    flow.card(|ui| {
        section(ui, "PHYSICAL MEMORY", Some(&format!("{} installed", fmt_gib(mem.total))));
        ui.columns(4, |cols| {
            let used_frac = (mem.total > 0).then(|| mem.used as f32 / mem.total as f32);
            cols[0].vertical_centered(|ui| {
                let f = used_frac.map(|f| anim(ui, Id::new("mem_ring_used"), f));
                ring_gauge(ui, 74.0, f, PURPLE, &used_frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash), "IN USE", &fmt_gib(mem.used));
            });
            cols[1].vertical_centered(|ui| {
                let f = used_frac.map(|f| anim(ui, Id::new("mem_ring_avail"), 1.0 - f));
                ring_gauge(ui, 74.0, f, GREEN, &fmt_gib(mem.available), "AVAILABLE", "incl. standby cache");
            });
            let commit_frac = (mem.commit_limit > 0).then(|| mem.commit_total as f32 / mem.commit_limit as f32);
            cols[2].vertical_centered(|ui| {
                let f = commit_frac.map(|f| anim(ui, Id::new("mem_ring_commit"), f));
                ring_gauge(
                    ui,
                    74.0,
                    f,
                    PINK,
                    &commit_frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash),
                    "COMMIT",
                    &format!("{} / {}", fmt_gib(mem.commit_total), fmt_gib(mem.commit_limit)),
                );
            });
            cols[3].vertical_centered(|ui| {
                let f = mem.pagefile_pct.map(|p| anim(ui, Id::new("mem_ring_pf"), p / 100.0));
                ring_gauge(ui, 74.0, f, AMBER, &opt_pct(mem.pagefile_pct), "PAGEFILE", &format!("{} total", fmt_gib(mem.pagefile_total.saturating_sub(mem.total))));
            });
        });
        // composition bar
        ui.add_space(6.0);
        let standby = mem.standby_core.unwrap_or(0.0) + mem.standby_normal.unwrap_or(0.0) + mem.standby_reserve.unwrap_or(0.0);
        let modified = mem.modified.unwrap_or(0.0);
        let free = mem.free_zero.unwrap_or(0.0);
        let total = mem.total as f64;
        if total > 0.0 {
            let in_use = (total - standby - modified - free).max(0.0);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 4.0, TRACK());
            let mut x = rect.left();
            for (bytes, color) in [(in_use, PURPLE), (modified, ORANGE), (standby, TEAL), (free, DIM())] {
                let w = (bytes / total) as f32 * rect.width();
                if w > 0.5 {
                    painter.rect_filled(Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height())), 2.0, color);
                }
                x += w;
            }
            ui.horizontal_wrapped(|ui| {
                for (label, bytes, color) in [("in use", in_use, PURPLE), ("modified", modified, ORANGE), ("standby", standby, TEAL), ("free", free, DIM())] {
                    tag(ui, &format!("{label} {}", fmt_gib(bytes as u64)), color);
                }
            });
        }
        ui.add_space(4.0);
        fill_history(
            ui,
            cx,
            &[
                ("in use", "mem.pct", PURPLE, Some(100.0), "%", 0),
                ("commit", "mem.commit", PINK, None, " GiB", 1),
                ("hard faults", "mem.hard_faults", RED, None, "/s", 0),
                ("standby cache", "mem.cache", TEAL, None, " GiB", 1),
                ("page faults", "mem.page_faults", AMBER, None, "/s", 0),
                ("commit %", "mem.commit_pct", PINK, Some(100.0), "%", 0),
            ],
        );
    });
    flow.card(|ui| {
        section(ui, "DETAILS", None);
        if sources::kernel::AVAILABLE && title_button(ui, crate::icons::Icon::Search, "Leak finder", "What drivers and programs keep open, how much memory of Windows belongs to it, and who is behind it.") {
            crate::tabs_leaks::ask(ui.ctx());
        }
        let opt_b = |v: Option<f64>| v.map(|b| fmt_bytes(b as u64)).unwrap_or_else(dash);
        let items = vec![
            ("Commit peak".to_owned(), fmt_gib(mem.commit_peak)),
            ("Commit available".to_owned(), fmt_gib(mem.pagefile_available)),
            ("System cache".to_owned(), fmt_bytes(mem.system_cache)),
            ("Cache bytes (file)".to_owned(), opt_b(mem.cache_bytes)),
            ("Kernel paged pool".to_owned(), fmt_bytes(mem.kernel_paged)),
            ("Kernel nonpaged pool".to_owned(), fmt_bytes(mem.kernel_nonpaged)),
            ("Kernel total".to_owned(), fmt_bytes(mem.kernel_total)),
            ("System code".to_owned(), opt_b(mem.sys_code)),
            ("System drivers".to_owned(), opt_b(mem.sys_driver)),
            ("Standby core / normal / reserve".to_owned(), format!("{} / {} / {}", opt_b(mem.standby_core), opt_b(mem.standby_normal), opt_b(mem.standby_reserve))),
            ("Modified pages".to_owned(), opt_b(mem.modified)),
            ("Free & zero pages".to_owned(), opt_b(mem.free_zero)),
            ("Page faults".to_owned(), mem.page_faults_ps.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("Hard faults (pages in)".to_owned(), mem.hard_faults_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash)),
            ("Pages".to_owned(), mem.pages_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash)),
            ("Page reads / writes".to_owned(), format!("{} / {}", mem.page_reads_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash), mem.page_writes_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash))),
            ("Handles / processes / threads".to_owned(), format!("{} / {} / {}", group_thousands(all_handles(cx.snap)), mem.processes, mem.threads)),
        ];
        stat_grid(ui, "mem_details", 3, &items);
    });
    // the card with every fact about the modules follows; where nothing is known this says why
    if cx.info.smbios.memory.is_empty() {
        flow.card(|ui| {
            section(ui, "MEMORY MODULES", None);
            let why = if cfg!(windows) { "no module information from firmware" } else { "This Linux shows them only to root: sudo dmidecode -t memory" };
            ui.label(RichText::new(why).size(11.0).color(DIM()));
        });
    }
    top_processes_card(&mut flow, cx, TopBy::Memory);
    crate::tabs_bench::memory_spec_card(&mut flow, cx);
}

// ---- storage tab -----------------------------------------------------------

fn storage_tab(ui: &mut Ui, cx: &TabCtx) {
    let mut flow = flow_for(ui, cx);
    let snap = cx.snap;
    // beside a single drive, the sum of all drives would only say the same again
    let single = snap.disks.iter().filter(|d| d.name != "_Total").count() == 1;
    for d in snap.disks.iter().filter(|d| !single || d.name != "_Total") {
        let is_total = d.name == "_Total";
        flow.card(|ui| {
            section(
                ui,
                &if is_total { "ALL PHYSICAL DISKS".to_owned() } else { format!("PHYSICAL DISK {}", d.name) },
                Some(match () {
                    _ if !cfg!(windows) => "/proc/diskstats",
                    _ if is_total => "PhysicalDisk(_Total)",
                    _ => "PhysicalDisk",
                }),
            );
            let about = d.health.as_ref().map(|health| (crate::drives::About::of(health, cx.info.specs.disk(health.index)), health.index));
            if let Some((about, index)) = &about {
                let size = cx.info.specs.disk(*index).and_then(|spec| spec.bytes());
                crate::drive_card::strip(ui, about, size, d.busy_pct.unwrap_or(0.0) / 100.0);
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                let busy = d.busy_pct.map(|b| b.min(100.0));
                let f = busy.map(|b| anim(ui, Id::new("disk_ring").with(&d.name), b / 100.0));
                ring_gauge(ui, 64.0, f, AMBER, &opt_pct(busy), "BUSY", &d.idle_pct.map(|i| format!("idle {i:.0}%")).unwrap_or_default());
                ui.add_space(8.0);
                let items = vec![
                    ("Read".to_owned(), d.read_bps.map(fmt_rate).unwrap_or_else(dash)),
                    ("Write".to_owned(), d.write_bps.map(fmt_rate).unwrap_or_else(dash)),
                    ("Read IOPS".to_owned(), d.reads_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash)),
                    ("Write IOPS".to_owned(), d.writes_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash)),
                    ("Read latency".to_owned(), d.read_latency_ms.map(|v| format!("{v:.2} ms")).unwrap_or_else(dash)),
                    ("Write latency".to_owned(), d.write_latency_ms.map(|v| format!("{v:.2} ms")).unwrap_or_else(dash)),
                    ("Queue length".to_owned(), d.queue.map(|v| format!("{v:.1}")).unwrap_or_else(dash)),
                    ("Avg request".to_owned(), match (d.read_bps, d.reads_ps) {
                        (Some(b), Some(r)) if r > 0.5 => fmt_bytes((b / r as f64) as u64),
                        _ => dash(),
                    }),
                ];
                ui.vertical(|ui| stat_grid(ui, &format!("disk_{}", d.name), 4, &items));
            });
            if let Some(h) = &d.health {
                ui.add_space(4.0);
                section(ui, "DRIVE HEALTH", Some(if h.nvme.is_some() { "NVMe health log" } else if h.ata.is_some() { "SMART" } else { "nothing told" }));
                let mut items = vec![("Temperature".to_owned(), h.temperature_c.map(|t| format!("{t:.0} °C")).unwrap_or_else(dash))];
                if h.warning_temp_c.is_some() || h.critical_temp_c.is_some() {
                    items.push(("Warning / critical".to_owned(), format!("{} / {}", h.warning_temp_c.map(|t| format!("{t:.0} °C")).unwrap_or_else(dash), h.critical_temp_c.map(|t| format!("{t:.0} °C")).unwrap_or_else(dash))));
                }
                if let Some(n) = &h.nvme {
                    items.extend([
                        ("Critical warning".to_owned(), if n.critical_warning == 0 { "none".to_owned() } else { format!("0x{:02X}", n.critical_warning) }),
                        ("Endurance used".to_owned(), format!("{}%", n.percentage_used)),
                        ("Available spare".to_owned(), format!("{}% (threshold {}%)", n.available_spare, n.spare_threshold)),
                        ("Power-on hours".to_owned(), format!("{} h", group_thousands(n.power_on_hours))),
                        ("Power cycles".to_owned(), group_thousands(n.power_cycles)),
                        ("Unsafe shutdowns".to_owned(), group_thousands(n.unsafe_shutdowns)),
                        ("Media errors".to_owned(), group_thousands(n.media_errors)),
                        ("Error log entries".to_owned(), group_thousands(n.error_log_entries)),
                        ("Data written".to_owned(), fmt_bytes(n.data_written_bytes.min(u64::MAX as u128) as u64)),
                        ("Data read".to_owned(), fmt_bytes(n.data_read_bytes.min(u64::MAX as u128) as u64)),
                        ("Controller busy".to_owned(), format!("{} min", group_thousands(n.controller_busy_min))),
                        ("Time over warning / critical temp".to_owned(), format!("{} / {} min", n.warning_temp_minutes, n.critical_temp_minutes)),
                    ]);
                } else if let Some(a) = &h.ata {
                    let count = |value: Option<u64>| value.map(group_thousands).unwrap_or_else(dash);
                    items.extend([
                        ("Expects to fail".to_owned(), if a.failing { "yes" } else { "no" }.to_owned()),
                        ("Replaced places".to_owned(), count(a.reallocated)),
                        ("Waiting to be replaced".to_owned(), count(a.pending)),
                        ("Could not be read".to_owned(), count(a.uncorrectable)),
                        ("Power-on hours".to_owned(), a.hours.map(|hours| format!("{} h", group_thousands(hours))).unwrap_or_else(dash)),
                        ("Power cycles".to_owned(), count(a.starts)),
                    ]);
                    items.extend(a.left.map(|left| ("Life left".to_owned(), format!("{left}%"))));
                    items.extend(a.written.map(|bytes| ("Data written".to_owned(), fmt_bytes(bytes))));
                }
                stat_grid(ui, &format!("smart_{}", d.name), 4, &items);
            }
            if let Some((about, _)) = &about {
                ui.add_space(4.0);
                section(ui, "ABOUT THIS DRIVE", None);
                // hours and written data stand among the numbers above
                crate::drive_card::facts(ui, about, &["Kind", "In use", "Written"]);
            }
            if single {
                ui.add_space(4.0);
                drive_graphs(ui, cx);
            }
        });
    }
    flow.card(|ui| {
        section(ui, "VOLUMES", Some("free space"));
        volume_bars(ui, snap);
        let sys = &snap.system;
        ui.add_space(4.0);
        let items = vec![
            ("File read (system)".to_owned(), sys.file_read_bps.map(fmt_rate).unwrap_or_else(dash)),
            ("File write (system)".to_owned(), sys.file_write_bps.map(fmt_rate).unwrap_or_else(dash)),
        ];
        stat_grid(ui, "storage_sys", 2, &items);
        if !single {
            ui.add_space(4.0);
            drive_graphs(ui, cx);
        }
    });
    top_processes_card(&mut flow, cx, TopBy::Io);
}

/// All drives together over the last minutes, in the room that is left.
fn drive_graphs(ui: &mut Ui, cx: &TabCtx) {
    fill_history(
        ui,
        cx,
        &[
            ("busy", "disk.busy", AMBER, Some(100.0), "%", 0),
            ("read", "disk.read", TEAL, None, " MB/s", 1),
            ("write", "disk.write", ORANGE, None, " MB/s", 1),
            ("latency", "disk.latency", RED, None, " ms", 1),
        ],
    );
}

/// One bar for every drive letter.
pub(crate) fn volume_bars(ui: &mut Ui, snap: &Snapshot) {
    if snap.volumes.is_empty() {
        ui.label(RichText::new("no logical disks").size(11.0).color(DIM()));
    }
    for v in &snap.volumes {
        let free_frac = v.free_pct.map(|p| p / 100.0);
        let used_frac = free_frac.map(|f| 1.0 - f);
        let free_mb = v.free_mb.unwrap_or(0.0);
        let total_mb = free_frac.filter(|f| *f > 0.0001).map(|f| free_mb / f as f64);
        hbar(
            ui,
            &v.name,
            &format!(
                "{} free of {}  ({:.0}% used)",
                fmt_bytes((free_mb * 1024.0 * 1024.0) as u64),
                total_mb.map(|t| fmt_bytes((t * 1024.0 * 1024.0) as u64)).unwrap_or_else(dash),
                used_frac.unwrap_or(0.0) * 100.0
            ),
            used_frac,
            used_frac.map(|u| if u > 0.9 { RED } else if u > 0.8 { AMBER } else { TEAL }).unwrap_or(TEAL),
        );
    }
}

// ---- network tab -----------------------------------------------------------

/// Colour for a round-trip time.
pub(crate) fn ping_color(ms: f32) -> Color32 {
    if ms < 40.0 {
        GREEN
    } else if ms < 100.0 {
        AMBER
    } else {
        RED
    }
}

/// Link quality block: ping · jitter · loss for every probe, with a sparkline of the recent replies.
pub(crate) fn link_quality(ui: &mut Ui, cx: &TabCtx, compact: bool) {
    let snap = cx.snap;
    if !cx.settings.ping_enabled {
        ui.label(RichText::new("The ping is switched off in the settings, section Readings.").size(10.5).color(DIM()));
        return;
    }
    if snap.net_quality.is_empty() {
        ui.label(RichText::new("probing…").size(10.5).color(DIM()));
        return;
    }
    for q in &snap.net_quality {
        if let Some(err) = &q.error {
            ui.label(RichText::new(format!("{}: {err}", q.label)).size(10.5).color(RED));
            continue;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, _) = ui.allocate_exact_size(vec2(if compact { 58.0 } else { 74.0 }, 30.0), Sense::hover());
            ui.painter().text(pos2(r.left(), r.top() + 8.0), Align2::LEFT_CENTER, q.label.to_uppercase(), FontId::proportional(9.5), MUTED());
            ui.painter().text(pos2(r.left(), r.top() + 21.0), Align2::LEFT_CENTER, &q.target, FontId::proportional(9.0), DIM());
            let ping = q.last_ms;
            let col = ping.map(ping_color).unwrap_or(RED);
            let (r, _) = ui.allocate_exact_size(vec2(62.0, 30.0), Sense::hover());
            ui.painter().text(pos2(r.left(), r.top() + 9.0), Align2::LEFT_CENTER, ping.map(|p| format!("{p:.0} ms")).unwrap_or_else(|| "lost".to_owned()), FontId::monospace(14.0), col);
            ui.painter().text(pos2(r.left(), r.top() + 23.0), Align2::LEFT_CENTER, "ping", FontId::proportional(9.0), DIM());
            let (r, _) = ui.allocate_exact_size(vec2(62.0, 30.0), Sense::hover());
            ui.painter().text(pos2(r.left(), r.top() + 9.0), Align2::LEFT_CENTER, q.jitter_ms.map(|j| format!("{j:.1} ms")).unwrap_or_else(dash), FontId::monospace(14.0), q.jitter_ms.map(|j| if j > 30.0 { RED } else if j > 10.0 { AMBER } else { TEXT() }).unwrap_or(MUTED()));
            ui.painter().text(pos2(r.left(), r.top() + 23.0), Align2::LEFT_CENTER, "jitter", FontId::proportional(9.0), DIM());
            let (r, _) = ui.allocate_exact_size(vec2(58.0, 30.0), Sense::hover());
            ui.painter().text(pos2(r.left(), r.top() + 9.0), Align2::LEFT_CENTER, format!("{:.0}%", q.loss_pct), FontId::monospace(14.0), if q.loss_pct >= 10.0 { RED } else if q.loss_pct >= 2.0 { AMBER } else { TEXT() });
            ui.painter().text(pos2(r.left(), r.top() + 23.0), Align2::LEFT_CENTER, "loss", FontId::proportional(9.0), DIM());
            // min / avg / max needs 120 pt plus a readable sparkline; otherwise it stays in the tooltip
            if !compact && ui.available_width() >= 120.0 + 6.0 + 90.0 {
                let (r, _) = ui.allocate_exact_size(vec2(120.0, 30.0), Sense::hover());
                let clip = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                clip.text(
                    pos2(r.left(), r.top() + 9.0),
                    Align2::LEFT_CENTER,
                    format!("{} / {} / {}", q.min_ms.map(|v| format!("{v:.0}")).unwrap_or_else(dash), q.avg_ms.map(|v| format!("{v:.0}")).unwrap_or_else(dash), q.max_ms.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
                    FontId::monospace(11.0),
                    MUTED(),
                );
                clip.text(pos2(r.left(), r.top() + 23.0), Align2::LEFT_CENTER, format!("min / avg / max · {} probes", q.sent), FontId::proportional(9.0), DIM());
            }
            let w = (ui.available_width() - 4.0).max(40.0);
            let max = q.recent.iter().copied().filter(|v| v.is_finite()).fold(0.0f32, f32::max).max(20.0) * 1.2;
            sparkline(ui, &q.recent, max, col, vec2(w, 30.0), 30);
        })
        .response
        .on_hover_text(format!(
            "{} ({})\nmin / avg / max {} / {} / {} ms · {} probes\njitter {} · loss {:.0}%",
            q.label,
            q.target,
            q.min_ms.map(|v| format!("{v:.0}")).unwrap_or_else(dash),
            q.avg_ms.map(|v| format!("{v:.0}")).unwrap_or_else(dash),
            q.max_ms.map(|v| format!("{v:.0}")).unwrap_or_else(dash),
            q.sent,
            q.jitter_ms.map(|j| format!("{j:.1} ms")).unwrap_or_else(dash),
            q.loss_pct
        ));
    }
}

/// The programs that move the most per second. Returns the program that was clicked; in the
/// `compact` form the lines cannot be clicked.
pub(crate) fn top_net_apps(ui: &mut Ui, cx: &TabCtx, n: usize, compact: bool) -> Option<(u32, String)> {
    let snap = cx.snap;
    if !snap.net_apps_available {
        let why = if snap.fps.needs_admin || !cx.elevated || !sources::etw::AVAILABLE {
            crate::words::TRAFFIC_UNKNOWN
        } else {
            "How much each program moves is measured together with the FPS. Switch that on in the FPS tab."
        };
        ui.label(RichText::new(why).size(10.0).color(DIM()));
        return None;
    }
    // Smoothed and held: one-second samples jump around and processes come and go, which
    // made the lists re-sort every tick. Rates are averaged (~3 s), a row stays for 15 s
    // after its traffic stops, order only changes when a lower row clearly overtakes.
    let view_id = Id::new("net_apps_view");
    let mut view: NetAppsView = ui.data(|d| d.get_temp(view_id)).unwrap_or_default();
    if snap.t_unix != view.last_t {
        view.last_t = snap.t_unix;
        for app in &snap.net_apps {
            match view.rows.iter_mut().find(|r| r.pid == app.pid) {
                Some(r) => {
                    r.name = app.name.clone();
                    r.down = r.down * 0.6 + app.down_bps * 0.4;
                    r.up = r.up * 0.6 + app.up_bps * 0.4;
                    if app.down_bps >= 1.0 || app.up_bps >= 1.0 {
                        r.last_active = snap.t_unix;
                    }
                }
                None => view.rows.push(HeldNetApp { pid: app.pid, name: app.name.clone(), down: app.down_bps, up: app.up_bps, last_active: snap.t_unix }),
            }
        }
        for r in view.rows.iter_mut() {
            if !snap.net_apps.iter().any(|a| a.pid == r.pid) {
                r.down *= 0.6;
                r.up *= 0.6;
            }
        }
        view.rows.retain(|r| snap.t_unix - r.last_active < 15.0);
        // sticky order per direction: a row moves up only when it clearly exceeds the one above (25 %)
        let rows = view.rows.clone();
        let settle = |order: &mut Vec<u32>, rate: &dyn Fn(&HeldNetApp) -> f64| {
            order.retain(|pid| rows.iter().any(|r| r.pid == *pid && rate(r) >= 1.0));
            let mut newcomers: Vec<&HeldNetApp> = rows.iter().filter(|r| rate(r) >= 1.0 && !order.contains(&r.pid)).collect();
            newcomers.sort_by(|a, b| rate(b).partial_cmp(&rate(a)).unwrap_or(std::cmp::Ordering::Equal));
            order.extend(newcomers.iter().map(|r| r.pid));
            let value = |pid: u32| rows.iter().find(|r| r.pid == pid).map(|r| rate(r)).unwrap_or(0.0);
            for _ in 0..2 {
                for i in 1..order.len() {
                    if value(order[i]) > value(order[i - 1]) * 1.25 {
                        order.swap(i - 1, i);
                    }
                }
            }
        };
        settle(&mut view.order_down, &|r| r.down);
        settle(&mut view.order_up, &|r| r.up);
        ui.data_mut(|d| d.insert_temp(view_id, view.clone()));
    }
    let down: Vec<&HeldNetApp> = view.order_down.iter().filter_map(|pid| view.rows.iter().find(|r| r.pid == *pid)).collect();
    let up: Vec<&HeldNetApp> = view.order_up.iter().filter_map(|pid| view.rows.iter().find(|r| r.pid == *pid)).collect();
    if down.is_empty() && up.is_empty() {
        ui.label(RichText::new("No program is moving data right now.").size(10.0).color(DIM()));
        return None;
    }
    let max_down = down.iter().map(|a| a.down).fold(1.0f64, f64::max);
    let max_up = up.iter().map(|a| a.up).fold(1.0f64, f64::max);
    let mut chosen: Option<(u32, String)> = None;
    let mut row = |ui: &mut Ui, app: &HeldNetApp, bps: f64, max: f64, color: Color32, salt: &str| {
        // name | bar | rate, all of them inside the column whatever its width is
        const RATE: f32 = 66.0;
        let sense = if compact { Sense::hover() } else { Sense::click() };
        let (r, answer) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), sense);
        if !compact && (answer.hovered() || answer.has_focus()) {
            ui.painter().rect_filled(r.expand2(vec2(4.0, 1.0)), 4.0, HOVER());
        }
        let bar = (r.width() * 0.27).clamp(24.0, 160.0);
        let name = Rect::from_min_max(r.min, pos2((r.right() - RATE - bar - 8.0).max(r.left() + 20.0), r.bottom()));
        let (shown, font) = fit_text(ui.painter(), &app.name, 10.5, 9.0, name.width(), TEXT());
        ui.painter().text(name.left_center(), Align2::LEFT_CENTER, shown, font, TEXT());
        let frac = anim(ui, Id::new("net_app_bar").with(salt).with(app.pid), (bps / max) as f32).clamp(0.0, 1.0);
        let track = Rect::from_min_size(pos2(name.right() + 4.0, r.center().y - 3.0), vec2(bar, 6.0));
        ui.painter().rect_filled(track, 3.0, TRACK());
        ui.painter().rect_filled(Rect::from_min_size(track.min, vec2((bar * frac).max(3.0), 6.0)), 3.0, color);
        ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, fmt_net_rate(bps), FontId::monospace(10.5), color);
        let answer = answer.on_hover_text(format!("{} (PID {})\ndown {} · up {} (3 s average)", app.name, app.pid, fmt_net_rate(app.down), fmt_net_rate(app.up)));
        if !compact && answer.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            chosen = Some((app.pid, app.name.clone()));
        }
    };
    ui.columns(2, |cols| {
        cols[0].label(RichText::new("TOP DOWN").size(9.5).color(DIM()));
        for app in down.iter().take(n) {
            row(&mut cols[0], app, app.down, max_down, GREEN, "down");
        }
        if down.is_empty() {
            cols[0].label(RichText::new(NO_VALUE).size(10.0).color(DIM()));
        }
        cols[1].label(RichText::new("TOP UP").size(9.5).color(DIM()));
        for app in up.iter().take(n) {
            row(&mut cols[1], app, app.up, max_up, BLUE, "up");
        }
        if up.is_empty() {
            cols[1].label(RichText::new(NO_VALUE).size(10.0).color(DIM()));
        }
    });
    chosen
}

/// Smoothed per-process rates kept between frames so the bandwidth lists do not flicker.
#[derive(Clone, Default)]
struct NetAppsView {
    last_t: f64,
    rows: Vec<HeldNetApp>,
    order_down: Vec<u32>,
    order_up: Vec<u32>,
}

#[derive(Clone)]
struct HeldNetApp {
    pid: u32,
    name: String,
    down: f64,
    up: f64,
    last_active: f64,
}

/// Opens the network details. A page only has the drawing surface, so the request is parked in egui
/// memory with the window it came from, and picked up by the main window.
pub(crate) fn state_open_network(ui: &Ui) {
    ask_for_network(ui.ctx(), ui.ctx().viewport_id());
}

pub(crate) fn ask_for_network(ctx: &egui::Context, from: egui::ViewportId) {
    ctx.memory_mut(|m| m.data.insert_temp(Id::new("open_network"), from));
}

/// Opens the network details at one program.
pub(crate) fn open_network_at(ui: &Ui, pid: u32, name: String) {
    state_open_network(ui);
    ui.ctx().data_mut(|d| d.insert_temp(Id::new("open_network_program"), (pid, name)));
}

/// Opens the network details at one of their pages.
pub(crate) fn open_network_page(ui: &Ui, page: &'static str) {
    state_open_network(ui);
    ui.ctx().data_mut(|d| d.insert_temp(Id::new("open_network_page"), page));
}

/// The page `open_network_page` asked for, once.
pub(crate) fn take_network_page(ctx: &egui::Context) -> Option<&'static str> {
    ctx.data_mut(|d| d.remove_temp(Id::new("open_network_page")))
}

/// The program `open_network_at` asked for, once.
pub(crate) fn take_network_program(ctx: &egui::Context) -> Option<(u32, String)> {
    ctx.data_mut(|d| {
        let id = Id::new("open_network_program");
        let wanted = d.get_temp::<(u32, String)>(id);
        if wanted.is_some() {
            d.remove::<(u32, String)>(id);
        }
        wanted
    })
}

/// The window in which somebody asked for the network details, once.
pub(crate) fn take_open_network(ctx: &egui::Context) -> Option<egui::ViewportId> {
    ctx.data_mut(|d| d.remove_temp(Id::new("open_network")))
}

fn network_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    const GAP: f32 = 12.0;
    /// What the two cards under the map need.
    const BELOW: f32 = 216.0;
    let snap = cx.snap;
    let room = ui.available_rect_before_wrap();
    let large = cx.fit && cx.settings.overview_columns == 0 && room.width() >= 1250.0 && room.height() >= 560.0;
    if !large || snap.nets.len() > 2 {
        let mut flow = flow_for(ui, cx);
        speed_card(&mut flow, cx, state);
        flow.card(|ui| crate::worldmap::card(ui, cx, state));
        quality_card(&mut flow, cx);
        bandwidth_card(&mut flow, cx, state);
        adapters_card(&mut flow, cx);
        interface_cards(&mut flow, cx);
        tcp_card(&mut flow, cx);
        return;
    }
    // on a large screen the whole world, two columns wide, and the rest around it
    let side = ((room.width() - 2.0 * GAP) / 3.0).floor();
    let cut = pos2(room.right() - side - GAP, room.bottom() - BELOW - GAP);
    let world = Rect::from_min_max(room.min, cut);
    let below = Rect::from_min_max(pos2(room.left(), cut.y + GAP), pos2(cut.x, room.bottom()));
    let beside = Rect::from_min_max(pos2(cut.x + GAP, room.top()), room.max);
    flow_in(ui, "world", world, 1, |flow| flow.card(|ui| crate::worldmap::card(ui, cx, state)));
    flow_in(ui, "below", below, 2, |flow| {
        quality_card(flow, cx);
        bandwidth_card(flow, cx, state);
    });
    flow_in(ui, "beside", beside, 1, |flow| {
        speed_card(flow, cx, state);
        interface_cards(flow, cx);
        adapters_card(flow, cx);
        tcp_card(flow, cx);
    });
    ui.allocate_rect(room, Sense::hover());
}

fn speed_card(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    flow.card(|ui| {
        section(ui, "SPEED", Some("all interfaces · last 90 s"));
        let [rx, tx] = traffic_now(cx);
        ui.label(RichText::new(format!("{} down · {} up as bytes", fmt_rate(rx), fmt_rate(tx))).size(10.0).color(DIM()));
        if crate::tabs_data::in_short(ui, cx, &state.settings) {
            state.actions.open_tab = Some(Tab::Data);
        }
        traffic_graphs(ui, cx);
    });
}

/// Bytes a second of all adapters together: received and sent.
pub(crate) fn traffic_now(cx: &TabCtx) -> [f64; 2] {
    let nets = &cx.snap.nets;
    [nets.iter().filter_map(|n| n.rx_bps).sum(), nets.iter().filter_map(|n| n.tx_bps).sum()]
}

/// What came and went in the last 90 seconds, on one scale, with the packets and the connections.
pub(crate) fn traffic_graphs(ui: &mut Ui, cx: &TabCtx) {
    let [rx, tx] = traffic_now(cx);
    let top = ["net.rx", "net.tx"].iter().map(|key| highest(&recent(cx, key))).fold(1.0, f32::max) * 1.1;
    let latest = |key: &str, unit: &str| recent(cx, key).iter().rev().find(|v| v.is_finite()).map(|v| format_value(*v, unit, 0)).unwrap_or_else(dash);
    live_graphs(ui, cx, &[
        ("Download", "net.rx", fmt_net_rate(rx), Some(top), GREEN),
        ("Upload", "net.tx", fmt_net_rate(tx), Some(top), BLUE),
        ("packets", "net.packets", latest("net.packets", "/s"), None, CYAN),
        ("TCP connections", "net.tcp", latest("net.tcp", ""), None, PURPLE),
    ]);
}

/// What all drives together did in the last 90 seconds.
pub(crate) fn all_drives_graphs(ui: &mut Ui, cx: &TabCtx) {
    let all = cx.snap.disks.iter().find(|disk| disk.name == "_Total");
    let rate = |of: fn(&DiskSample) -> Option<f64>| all.and_then(of).map(fmt_rate).unwrap_or_else(dash);
    let latency = all.and_then(|disk| [disk.read_latency_ms, disk.write_latency_ms].into_iter().flatten().reduce(f32::max));
    live_graphs(ui, cx, &[
        ("read", "disk.read", rate(|disk| disk.read_bps), None, GREEN),
        ("write", "disk.write", rate(|disk| disk.write_bps), None, ORANGE),
        ("busy", "disk.busy", opt_pct(all.and_then(|disk| disk.busy_pct).map(|busy| busy.min(100.0))), Some(100.0), AMBER),
        ("latency", "disk.latency", latency.map(|ms| format!("{ms:.1} ms")).unwrap_or_else(dash), None, RED),
    ]);
}

/// How full the memory was in the last 90 seconds, and what had to be fetched from the drive.
pub(crate) fn memory_graphs(ui: &mut Ui, cx: &TabCtx) {
    let mem = &cx.snap.mem;
    let of = |used: u64, all: u64| if all > 0 { format!("{:.0}%", 100.0 * used as f64 / all as f64) } else { dash() };
    let faults = |rate: Option<f32>| rate.map(|v| format_value(v, "/s", 0)).unwrap_or_else(dash);
    live_graphs(ui, cx, &[
        ("in use", "mem.pct", of(mem.used, mem.total), Some(100.0), PURPLE),
        ("commit", "mem.commit_pct", of(mem.commit_total, mem.commit_limit), Some(100.0), PINK),
        ("hard faults", "mem.hard_faults", faults(mem.hard_faults_ps), None, RED),
        ("page faults", "mem.page_faults", faults(mem.page_faults_ps), None, AMBER),
    ]);
}

/// The open handles of all processes together. Windows' own sum counts its core twice, which matters as
/// soon as a driver leaks them.
pub(crate) fn all_handles(snap: &Snapshot) -> u64 {
    snap.system.handles.map_or(u64::from(snap.mem.handles), |handles| handles as u64)
}

/// The last 90 seconds of a value of the history.
fn recent(cx: &TabCtx, key: &str) -> Vec<f32> {
    let known = history::metric_index(key).and_then(|at| cx.shared.lock().ok().map(|shared| shared.history.recent(at, 90)));
    known.unwrap_or_default()
}

fn highest(values: &[f32]) -> f32 {
    values.iter().copied().filter(|v| v.is_finite()).fold(0.0, f32::max)
}

/// Name, value and the last 90 seconds in rows of the same height: they share the card where it has
/// a height of its own. Each is a label, a key of the history, the value now, the top of the graph
/// (or as high as it goes) and a colour.
pub(crate) fn live_graphs(ui: &mut Ui, cx: &TabCtx, rows: &[(&str, &str, String, Option<f32>, Color32)]) {
    const LEAST: f32 = 22.0;
    const MOST: f32 = 180.0;
    let gap = ui.spacing().item_spacing.y;
    let count = rows.len().max(1) as f32;
    let height = room_left(ui).map_or(26.0, |room| {
        flow_flex(ui, ui.min_rect().height() + count * (LEAST + gap));
        ((room - 2.0 + gap) / count - gap).clamp(16.0, MOST)
    });
    for (label, key, value, top, color) in rows {
        let values = recent(cx, key);
        let top = top.unwrap_or_else(|| highest(&values) * 1.1);
        metric_row_h(ui, height, label, value, &values, top.max(1e-6), *color);
    }
}

fn quality_card(flow: &mut Flow, cx: &TabCtx) {
    flow.card(|ui| {
        section(ui, "LINK QUALITY", Some("one ping per second · jitter = change between answers"));
        link_quality(ui, cx, false);
        crate::netwindow::answer_times(ui, cx);
    });
}

fn bandwidth_card(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    flow.card(|ui| {
        /// The field for a program stands in the row of the title where that leaves it enough room.
        const FIELD: std::ops::Range<f32> = 170.0..250.0;
        section(ui, "APPS USING BANDWIDTH", None);
        let found = match title_gap(ui).filter(|gap| gap.width() >= FIELD.start) {
            Some(gap) => {
                let width = gap.width().min(FIELD.end);
                let place = Rect::from_center_size(pos2(gap.right() - width / 2.0, gap.center().y + 2.0), vec2(width, 24.0));
                let mut row = ui.new_child(egui::UiBuilder::new().id_salt("look up").max_rect(place));
                crate::netapps::look_up(&mut row, cx, &mut state.look_up, width)
            }
            None => {
                let width = ui.available_width();
                crate::netapps::look_up(ui, cx, &mut state.look_up, width)
            }
        };
        if let Some((pid, name)) = top_net_apps(ui, cx, 5, false).or(found) {
            open_network_at(ui, pid, name);
        }
        ui.add_space(6.0);
        let tip = "The world map, download and upload over time, who talks and how often, every open connection and every device";
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if action_button(ui, Some(crate::icons::Icon::Globe), "Open the network details", accent(), true).on_hover_text(tip).clicked() {
                state_open_network(ui);
            }
            let devices = match crate::neighbours::count() {
                Some((_, new @ 1..)) => format!("Devices: {new} new"),
                Some((here, _)) if here > 0 => format!("{here} devices here"),
                _ => "Who is in my network?".to_owned(),
            };
            if ghost_button(ui, Some(crate::icons::Icon::Phone), &devices, accent()).on_hover_text("Every device in this network with its name and its maker.").clicked() {
                open_network_page(ui, "Devices");
            }
        });
    });
}

fn adapters_card(flow: &mut Flow, cx: &TabCtx) {
    let snap = cx.snap;
    flow.card(|ui| {
        section(ui, "ADAPTERS", Some("addresses · gateway · DNS · DHCP · link"));
        if let Some(w) = &snap.wifi {
            ui.horizontal_wrapped(|ui| {
                tag(ui, "WI-FI", CYAN);
                ui.label(RichText::new(format!("{} · signal {}% · rx {:.0} / tx {:.0} Mb/s · {} · {}", w.ssid, w.signal_pct, w.rx_rate_mbps, w.tx_rate_mbps, w.phy, w.security)).size(10.5));
            });
        }
        for a in snap.adapters.iter().filter(|a| crate::sources::net::worth_listing(a)) {
            ui.horizontal_wrapped(|ui| {
                tag(ui, if a.up { "UP" } else { "DOWN" }, if a.up { GREEN } else { DIM() });
                let name = if a.name.contains(a.kind.as_str()) { a.name.clone() } else { format!("{} ({})", a.name, a.kind) };
                ui.label(RichText::new(name).size(11.0).color(if a.up { TEXT() } else { DIM() })).on_hover_text(&a.description);
                let list = |name: &str, ips: &[std::net::IpAddr]| if ips.is_empty() { String::new() } else { format!("{name}{}", ips.iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join(" ")) };
                // Linux does not say where an address came from
                let way = if !cfg!(windows) || a.addresses.is_empty() { "" } else if a.dhcp { "DHCP" } else { "static" };
                let words = together([list("", &a.addresses), a.mac.clone(), list("gw ", &a.gateways), list("dns ", &a.dns_servers), way.to_owned()]);
                ui.label(RichText::new(dots_stay(&words)).size(10.0).color(MUTED()));
            });
        }
    });
}

/// One card for every interface that Windows counts traffic for.
fn interface_cards(flow: &mut Flow, cx: &TabCtx) {
    if cx.snap.nets.is_empty() {
        flow.card(|ui| {
            ui.label(RichText::new("no network interfaces reported").color(MUTED()));
        });
    }
    for n in &cx.snap.nets {
        flow.card(|ui| {
            let bw = n.bandwidth_bps.unwrap_or(0.0);
            section(ui, &n.name.to_uppercase(), Some(&link_words(n.bandwidth_bps)));
            let rx = n.rx_bps.unwrap_or(0.0);
            let tx = n.tx_bps.unwrap_or(0.0);
            let share = |rate: f64| (bw > 0.0).then(|| (rate / bw) as f32);
            hbars(ui, "0000.0 Mb/s", &[("Receive", fmt_net_rate(rx), share(rx), GREEN), ("Send", fmt_net_rate(tx), share(tx), BLUE)]);
            let items = vec![
                ("Receive, in bytes".to_owned(), fmt_rate(rx)),
                ("Send, in bytes".to_owned(), fmt_rate(tx)),
                ("Packets in / out".to_owned(), format!("{} / {} /s", n.packets_rx_ps.map(|v| format!("{v:.0}")).unwrap_or_else(dash), n.packets_tx_ps.map(|v| format!("{v:.0}")).unwrap_or_else(dash))),
                ("Receive errors".to_owned(), n.errors_rx.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
                ("Receive discards".to_owned(), n.discards_rx.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
                ("Output queue".to_owned(), n.out_queue.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
            ];
            stat_grid(ui, &format!("net_{}", n.name), 3, &items);
        });
    }
}

fn tcp_card(flow: &mut Flow, cx: &TabCtx) {
    let sys = &cx.snap.system;
    flow.card(|ui| {
        section(ui, "TCP", None);
        let items = vec![
            ("TCPv4 connections".to_owned(), sys.tcp4_connections.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
            ("TCPv6 connections".to_owned(), sys.tcp6_connections.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
            ("Segments".to_owned(), sys.tcp_segments_ps.map(|v| format!("{v:.0}/s")).unwrap_or_else(dash)),
            ("Retransmitted".to_owned(), sys.tcp_retransmits_ps.map(|v| format!("{v:.1}/s")).unwrap_or_else(dash)),
        ];
        stat_grid(ui, "tcp", 4, &items);
    });
}

// ---- power tab -------------------------------------------------------------

fn power_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut flow = flow_for(ui, cx);
    let pw = &cx.snap.power;
    let bs = &cx.info.battery;
    flow.card(|ui| {
        let state = match (&pw.battery, pw.ac_online) {
            (Some(b), _) if b.charging => "Charging",
            (Some(b), _) if b.discharging => "On battery",
            (_, Some(true)) => "On AC power",
            (_, Some(false)) => "On battery",
            _ => "Power state unknown",
        };
        section(ui, "POWER", Some(state));
        if pw.battery_present {
            battery_bar(ui, pw, cx.snap.charge_limit(), vec2(ui.available_width(), 58.0));
            ui.add_space(4.0);
        }
        let columns = match (pw.battery_present, pw.gpu_power_w) {
            (true, _) => 4,
            // a PC without a battery has nothing to show in the first three rings
            (false, Some(_)) => 1,
            (false, None) => 0,
        };
        let gpu_ring = |ui: &mut Ui| {
            let gpu = pw.gpu_power_w;
            let f = gpu.map(|g| anim(ui, Id::new("pw_ring_gpu"), g / 100.0));
            ring_gauge(ui, 74.0, f, brand::card(0), &gpu.map(|g| format!("{g:.1} W")).unwrap_or_else(dash), "GPU POWER", "NVML, all NVIDIA GPUs");
        };
        if columns == 1 {
            ui.vertical_centered(gpu_ring);
        }
        if columns == 4 {
            ui.columns(4, |cols| {
                let pct = pw.battery_pct.map(|p| p as f32);
                cols[0].vertical_centered(|ui| {
                    let f = pct.map(|p| anim(ui, Id::new("pw_ring_pct"), p / 100.0));
                    ring_gauge(
                        ui,
                        74.0,
                        f,
                        pct.map(|p| if p < 20.0 { RED } else { GREEN }).unwrap_or(MUTED()),
                        &pct.map(|p| format!("{p:.0}%")).unwrap_or_else(dash),
                        "BATTERY",
                        &pw.battery_life_s.map(|s| format!("{} left", fmt_duration(s as f64))).unwrap_or_else(|| if pw.battery_present { "no estimate".to_owned() } else { "no battery".to_owned() }),
                    );
                });
                let rate = pw.battery.as_ref().and_then(|b| b.rate_mw).map(|r| r as f32 / 1000.0);
                let max_rate = bs.designed_mwh.map(|d| d as f32 / 1000.0 / 2.0).unwrap_or(60.0).max(10.0);
                cols[1].vertical_centered(|ui| {
                    let f = rate.map(|r| anim(ui, Id::new("pw_ring_rate"), r.abs() / max_rate));
                    ring_gauge(
                        ui,
                        74.0,
                        f,
                        if rate.unwrap_or(0.0) > 0.0 { GREEN } else { ORANGE },
                        &rate.map(|r| format!("{:.1} W", r.abs())).unwrap_or_else(dash),
                        match rate {
                            Some(r) if r > 0.05 => "CHARGE RATE",
                            Some(r) if r < -0.05 => "SYSTEM DRAW",
                            _ => "RATE",
                        },
                        "battery class driver",
                    );
                });
                let health = match (bs.full_charged_mwh, bs.designed_mwh) {
                    (Some(f), Some(d)) if d > 0 => Some(f as f32 / d as f32),
                    _ => None,
                };
                cols[2].vertical_centered(|ui| {
                    let f = health.map(|h| anim(ui, Id::new("pw_ring_health"), h));
                    ring_gauge(
                        ui,
                        74.0,
                        f,
                        health.map(|h| if h < 0.6 { RED } else if h < 0.8 { AMBER } else { TEAL }).unwrap_or(MUTED()),
                        &health.map(|h| format!("{:.0}%", h * 100.0)).unwrap_or_else(dash),
                        "HEALTH",
                        &format!("full {} / design {}", bs.full_charged_mwh.map(|v| format!("{:.1} Wh", v as f32 / 1000.0)).unwrap_or_else(dash), bs.designed_mwh.map(|v| format!("{:.1} Wh", v as f32 / 1000.0)).unwrap_or_else(dash)),
                    );
                });
                cols[3].vertical_centered(gpu_ring);
            });
        }
        let b = pw.battery.as_ref();
        let mut items = vec![
            ("Voltage".to_owned(), b.and_then(|b| b.voltage_mv).map(|v| format!("{:.3} V", v as f32 / 1000.0)).unwrap_or_else(dash)),
            ("Remaining capacity".to_owned(), b.and_then(|b| b.capacity_mwh).map(|c| format!("{:.2} Wh", c as f32 / 1000.0)).unwrap_or_else(dash)),
            ("Estimated time".to_owned(), b.and_then(|b| b.estimated_time_s).map(|s| fmt_duration(s as f64)).unwrap_or_else(dash)),
            ("Battery temperature".to_owned(), b.and_then(|b| b.temperature_c).map(|t| format!("{t:.1} °C")).unwrap_or_else(|| cx.snap.thermal.iter().find(|z| z.name.contains("BAT")).and_then(|z| z.temp_c).map(|t| format!("{t:.1} °C (zone)")).unwrap_or_else(dash))),
            ("Cycle count".to_owned(), bs.cycle_count.map(|c| c.to_string()).unwrap_or_else(dash)),
            ("Chemistry".to_owned(), if bs.chemistry.is_empty() { dash() } else { bs.chemistry.clone() }),
            ("Battery".to_owned(), format!("{} {}", bs.manufacturer, bs.name).trim().to_owned()),
            ("Critical".to_owned(), if b.map(|b| b.critical).unwrap_or(false) { "YES".to_owned() } else { "no".to_owned() }),
            ("Power plan".to_owned(), if pw.plan_name.is_empty() { dash() } else { pw.plan_name.clone() }),
            ("Power mode".to_owned(), if pw.overlay_mode.is_empty() { dash() } else { pw.overlay_mode.clone() }),
            ("Energy saver".to_owned(), if pw.energy_saver { "on".to_owned() } else { "off".to_owned() }),
            ("Power meter (EMI)".to_owned(), pw.power_meter_w.map(|w| format!("{w:.2} W")).unwrap_or_else(|| "not reporting".to_owned())),
        ];
        if !pw.battery_present {
            const OF_BATTERY: usize = 8;
            items.drain(..OF_BATTERY);
        }
        stat_grid(ui, "power_stats", 4, &items);
        ui.add_space(4.0);
        fill_history(
            ui,
            cx,
            &[
                ("battery power", "power.system", ORANGE, None, " W", 1),
                ("GPU power", "gpu0.power", brand::card(0), None, " W", 1),
                ("battery", "power.battery", GREEN, Some(100.0), "%", 0),
                ("CPU clock", "cpu.freq", CYAN, None, " MHz", 0),
            ],
        );
    });
    if crate::charge_card::offered(cx, state) {
        flow.card(|ui| crate::charge_card::card(ui, cx, state));
    }
    for gpu in &cx.snap.gpus {
        if let Some(n) = &gpu.nvml {
            flow.card(|ui| {
                section(ui, &format!("{} POWER", gpu.name.to_uppercase()), None);
                hbar(
                    ui,
                    "Draw vs limit",
                    &format!("{} / {}", n.power_w.map(|p| format!("{p:.1} W")).unwrap_or_else(dash), n.power_limit_w.map(|l| format!("{l:.0} W")).unwrap_or_else(dash)),
                    match (n.power_w, n.power_limit_w) {
                        (Some(p), Some(l)) if l > 0.0 => Some(p / l),
                        _ => None,
                    },
                    ORANGE,
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Throttle").size(10.5).color(MUTED()));
                    match &n.throttle {
                        Some(list) if list.is_empty() => tag(ui, "none, full boost", GREEN),
                        Some(list) => {
                            for (label, severity) in list {
                                tag(ui, label, match severity { 0 => MUTED(), 1 => AMBER, _ => RED });
                            }
                        }
                        None => tag(ui, "not reported", DIM()),
                    }
                    if let Some(e) = n.energy_mj {
                        tag(ui, &format!("{:.2} Wh since driver load", e as f64 / 3_600_000.0), MUTED());
                    }
                });
                // where the energy goes: the live flow diagram right under the GPU power, as tall as the card allows
                ui.add_space(6.0);
                section(ui, "ENERGY · ACTIVITY FLOW", None);
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), fill_height(ui, 170.0, 460.0)), Sense::hover());
                system_flow(ui, rect, cx.snap);
            });
        }
    }
    if cx.snap.gpus.iter().all(|g| g.nvml.is_none()) {
        flow.card(|ui| {
            section(ui, "ENERGY · ACTIVITY FLOW", None);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), fill_height(ui, 170.0, 460.0)), Sense::hover());
            system_flow(ui, rect, cx.snap);
        });
    }
    thermal_card(&mut flow, cx);
}

// ---- system tab ------------------------------------------------------------

fn system_tab(ui: &mut Ui, cx: &TabCtx) {
    use crate::when;
    let booted = |t: f64| format!("{} {}, {}", when::weekday(t, cx.utc_offset), when::day(t, cx.utc_offset), when::time(t, cx.utc_offset));
    // a data sheet: four columns on a wide screen
    let mut flow = flow_salted(ui, cx, 1);
    let info = cx.info;
    let sm = &info.smbios;
    flow.card(|ui| {
        section(ui, "OPERATING SYSTEM", None);
        let rows = vec![
            ("Edition".to_owned(), info.os_name.clone()),
            ("Version / build".to_owned(), format!("{} · {}", info.os_version, info.os_build)),
            ("Host".to_owned(), info.host.clone()),
            ("User".to_owned(), info.user.clone()),
            ("Uptime".to_owned(), cx.snap.system.uptime_s.map(fmt_duration).unwrap_or_else(dash)),
            ("Booted".to_owned(), info.boot_unix.map(booted).unwrap_or_else(dash)),
        ];
        kv_list(ui, "sys_os", &rows);
    });
    flow.card(|ui| {
        section(ui, "HARDWARE (SMBIOS)", None);
        let mut rows = vec![
            ("System".to_owned(), format!("{} {}", sm.machine(), sm.sys_version).trim().to_owned()),
            ("Mainboard".to_owned(), format!("{} {}", sm.board_manufacturer, sm.board_product).trim().to_owned()),
            ("BIOS".to_owned(), format!("{} {} ({})", sm.bios_vendor, sm.bios_version, sm.bios_date).trim().to_owned()),
        ];
        // the modules have a card of their own where the firmware tells about them
        if sm.memory.is_empty() {
            rows.push(("Memory".to_owned(), format!("{} in use by the system", fmt_gib(cx.snap.mem.total))));
        }
        kv_list(ui, "sys_hw", &rows);
    });
    let bs = &info.battery;
    if bs.present {
        flow.card(|ui| {
            section(ui, "BATTERY", None);
            let rows = vec![
                ("Device".to_owned(), format!("{} {}", bs.manufacturer, bs.name).trim().to_owned()),
                ("Chemistry".to_owned(), bs.chemistry.clone()),
                ("Designed capacity".to_owned(), bs.designed_mwh.map(|v| format!("{:.2} Wh", v as f32 / 1000.0)).unwrap_or_else(dash)),
                ("Full-charge capacity".to_owned(), bs.full_charged_mwh.map(|v| format!("{:.2} Wh", v as f32 / 1000.0)).unwrap_or_else(dash)),
                ("Cycle count".to_owned(), bs.cycle_count.map(|c| c.to_string()).unwrap_or_else(dash)),
                ("Units".to_owned(), if bs.relative_units { "relative".to_owned() } else { "mWh".to_owned() }),
            ];
            kv_list(ui, "sys_bat", &rows);
        });
    }
    crate::tabs_bench::cpu_spec_card(&mut flow, cx);
    crate::tabs_bench::cache_spec_card(&mut flow, cx);
    crate::tabs_bench::memory_spec_card(&mut flow, cx);
    crate::tabs_bench::gpu_spec_card(&mut flow, cx);
    crate::tabs_bench::storage_spec_card(&mut flow, cx, &crate::benchmarks::storage::volumes_cached());
    flow.yielding(150.0).card(|ui| {
        section(ui, "DATA SOURCES", None);
        kv_list(ui, "sys_sources", &info.sources);
        ui.add_space(4.0);
        let size = kept(ui, "history size", 20.0, || std::fs::metadata(&info.history_path).map(|m| m.len()).ok());
        let rows = vec![
            ("Sampling interval".to_owned(), format!("{} ms", cx.interval_ms)),
            ("Last sample".to_owned(), format!("{:.0} ms", cx.snap.sample_ms)),
            ("History file".to_owned(), info.history_path.clone()),
            ("History size".to_owned(), size.map(fmt_bytes).unwrap_or_else(|| "not saved yet".to_owned())),
            ("Raw counters".to_owned(), cx.snap.raw.len().to_string()),
        ];
        kv_list(ui, "sys_app", &rows);
    });
}

// ---- raw tab ---------------------------------------------------------------

fn raw_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let snap = cx.snap;
    ui.horizontal(|ui| {
        ui.label(RichText::new("ALL LIVE COUNTERS").size(10.5).color(MUTED()).strong());
        search_field(ui, &mut state.raw_filter, "for example: gpu engine python", 260.0);
        ui.label(RichText::new(format!("{} values", snap.raw.len())).size(10.5).color(DIM()));
    });
    let words: Vec<String> = state.raw_filter.to_ascii_lowercase().split_whitespace().map(|s| s.to_owned()).collect();
    let rows: Vec<&(String, f64)> = snap
        .raw
        .iter()
        .filter(|(path, _)| {
            if words.is_empty() {
                return true;
            }
            let lower = path.to_ascii_lowercase();
            words.iter().all(|w| lower.contains(w))
        })
        .collect();
    if snap.raw.is_empty() {
        ui.label(RichText::new("Collecting the counters. The list is only made while this page is open.").size(11.0).color(DIM()));
    }
    ui.label(RichText::new(format!("{} shown", rows.len())).size(10.0).color(DIM()));
    let row_height = 16.0;
    egui::ScrollArea::vertical().id_salt("raw_scroll").auto_shrink([false, false]).show_rows(ui, row_height, rows.len(), |ui, range| {
        for i in range {
            let (path, value) = rows[i];
            ui.horizontal(|ui| {
                ui.set_height(row_height);
                ui.add(egui::Label::new(RichText::new(path).size(10.5).monospace().color(MUTED())).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format_raw(*value)).size(10.5).monospace());
                });
            });
        }
    });
}

fn format_raw(v: f64) -> String {
    if v.abs() >= 1e9 {
        format!("{:.3} G", v / 1e9)
    } else if v.abs() >= 1e6 {
        format!("{:.3} M", v / 1e6)
    } else if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.3}")
    }
}


// ---- FPS tab ---------------------------------------------------------------


/// Starts Pulse again as administrator (UAC prompt), on the given tab. This instance then
/// saves and quits without asking; the new one waits for it (`--takeover`) and comes up at
/// the same place, in the same view.
pub(crate) fn relaunch(ctx: &egui::Context, state: &mut TabState, args: &[String], tab: Tab, more: &[&str]) {
    let mut line: Vec<String> = Vec::new();
    let mut old = args.iter();
    while let Some(arg) = old.next() {
        if arg == "--tab" || arg == "--section" && more.contains(&"--section") {
            old.next();
        } else if !more.contains(&arg.as_str()) {
            line.push(arg.clone());
        }
    }
    line.extend(["--tab", tab.key()].iter().chain(more).map(|a| a.to_string()));
    if ctx.input(|i| i.raw.viewports.get(&egui::ViewportId::ROOT).and_then(|v| v.maximized)).unwrap_or(false) {
        line.push("--maximized".to_owned());
    }
    state.relaunch_failed = !crate::sources::etw::relaunch_elevated(&line);
    state.actions.quit_now = !state.relaunch_failed;
}

/// The switch of the frame and data-use capture with its state in plain words.
pub(crate) fn fps_controls(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    use std::sync::atomic::Ordering::Relaxed;
    let fps = &cx.snap.fps;
    let want = cx.want_fps.load(Relaxed);
    let (pill, color, text, button) = if fps.running {
        ("On", GREEN, here!("Every DirectX, Vulkan and OpenGL program is measured from Windows' own events; nothing is put into the games.").to_owned(), "Switch off")
    } else if want && fps.needs_admin {
        (here!("Needs administrator"), AMBER, here!("Windows shows these events to administrators only. Pulse closes and opens again at the same place.").to_owned(), here!("Restart as administrator"))
    } else if want {
        match fps.error {
            Some(code) => ("Not possible", RED, crate::words::here(format!("Windows refused the measurement (error {code}).")), "Switch off"),
            None => ("Starting", MUTED(), "One moment.".to_owned(), "Switch off"),
        }
    } else {
        let text = if cx.elevated {
            "Off keeps Pulse at its lightest."
        } else {
            here!("Off keeps Pulse at its lightest. To switch it on, Pulse opens again as administrator; Windows asks first.")
        };
        ("Off", DIM(), text.to_owned(), "Switch on")
    };
    ui.spacing_mut().interact_size.y = 26.0; // the pill stands in the middle of the button
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        status_pill(ui, pill, color, fps.running);
        let clicked = if button == "Switch off" {
            ghost_button(ui, None, button, MUTED()).clicked()
        } else {
            let icon = if cx.elevated { crate::icons::Icon::Play } else { crate::icons::Icon::Shield };
            action_button(ui, Some(icon), button, accent(), true).clicked()
        };
        if clicked {
            match button {
                "Switch off" => cx.want_fps.store(false, Relaxed),
                "Restart as administrator" => relaunch(ui.ctx(), state, cx.args, Tab::Fps, &["--fps"]),
                _ => {
                    cx.want_fps.store(true, Relaxed);
                    if !cx.elevated {
                        relaunch(ui.ctx(), state, cx.args, Tab::Fps, &["--fps"]);
                    }
                }
            }
        }
        if state.relaunch_failed {
            ui.label(RichText::new(here!("The Windows question was answered with No.")).size(10.5).color(RED));
        }
    });
    if ui.available_height() >= 30.0 {
        ui.add(egui::Label::new(RichText::new(text).size(10.5).color(MUTED())).wrap());
    }
}



// ---- FLOPS -----------------------------------------------------------------

fn flops_card(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    // collect a finished benchmark
    if state.bench_running {
        if let Ok(mut slot) = state.bench_slot.try_lock() {
            if let Some(result) = slot.take() {
                state.bench = Some(result);
                state.bench_running = false;
            }
        }
    }
    let cpu = &cx.snap.cpu;
    let cores = if cx.info.smbios.cpu_cores > 0 { cx.info.smbios.cpu_cores } else { cx.info.specs.topology.physical_cores }.max(1) as f64;
    let freq = cpu.freq_mhz.unwrap_or(cpu.base_mhz.unwrap_or(0.0)) as f64 * 1e6;
    #[cfg(target_arch = "x86_64")]
    let (avx512, avx2) = (std::is_x86_feature_detected!("avx512f"), std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma"));
    #[cfg(not(target_arch = "x86_64"))]
    let (avx512, avx2) = (false, false);
    let per_cycle = if avx512 { 32.0 } else if avx2 { 32.0 } else { 8.0 };
    let theoretical = cores * freq * per_cycle / 1e9;
    let bench_running = state.bench_running;
    let bench = state.bench.clone();
    let slot = Arc::clone(&state.bench_slot);
    let mut start = false;
    flow.card(|ui| {
        section(ui, "FLOPS", Some("calculations with FP32 numbers a second"));
        let kind = if avx512 { "AVX-512 FMA" } else if avx2 { "2× AVX2 FMA" } else { "SSE" };
        let possible = format!("{cores:.0} cores × {:.2} GHz × {per_cycle:.0} per clock ({kind})", freq / 1e9);
        let mut ways = vec![format!("Processor: {possible}.")];
        let measured = match &bench {
            Some(b) => (format!("{:.0} GFLOPS", b.gflops), "processor, measured", CYAN, format!("{} threads, {}, {} ms", b.threads, b.path, b.duration_ms)),
            None if bench_running => ("…".to_owned(), "processor, being measured", CYAN, String::new()),
            None => (dash(), "processor, not measured yet", CYAN, "The button below measures it.".to_owned()),
        };
        let mut tiles = vec![(format!("{theoretical:.0} GFLOPS"), "processor, possible now", brand::processor(), possible), measured];
        for gpu in &cx.snap.gpus {
            let Some(n) = &gpu.nvml else { continue };
            if let (Some(count), Some(now), Some(most)) = (n.cuda_cores, n.clk_graphics.or(gpu.asleep.then_some(0)), n.max_clk_graphics) {
                let teraflops = |mhz: u32| count as f64 * 2.0 * mhz as f64 * 1e6 / 1e12;
                let way = format!("{count} CUDA cores × 2 × clock");
                tiles.push((format!("{:.2} / {:.2} T", teraflops(now), teraflops(most)), "graphics card, now / boost", brand::card(0), format!("{}: {way}, in TFLOPS", gpu.name)));
                ways.push(format!("{}: {way}.", short_gpu_name(&gpu.name)));
            }
        }
        number_tiles(ui, 138.0, &tiles);
        ui.add_space(2.0);
        ui.label(RichText::new(ways.join(" ")).size(10.0).color(DIM()));
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            start = action_button(ui, Some(crate::icons::Icon::Play), "Measure the processor", BLUE, !bench_running).clicked();
            ui.label(RichText::new("One second with every core at full load.").size(10.0).color(DIM()));
        });
    });
    if start {
        state.bench_running = true;
        std::thread::spawn(move || {
            let result = crate::bench::measure_cpu(1000);
            if let Ok(mut s) = slot.lock() {
                *s = Some(result);
            }
        });
    }
}

// ---- settings tab ----------------------------------------------------------

fn settings_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    crate::tabs_settings::settings_panel(ui, cx, state);
}

// ---- energy / activity flow ------------------------------------------------

/// Builds the Phoenix-style flow diagram from the live snapshot. Every link
/// states which measurement drives it; unmetered links are drawn grey.
pub fn system_flow(ui: &mut Ui, rect: Rect, snap: &Snapshot) {
    let pw = &snap.power;
    let b = pw.battery.as_ref();
    let rate_w = b.and_then(|b| b.rate_mw).map(|r| r as f32 / 1000.0);
    let on_ac = pw.ac_online.unwrap_or(false);
    let charging = b.map(|b| b.charging).unwrap_or(false);

    let source = FlowNode {
        label: if on_ac { "AC ADAPTER".to_owned() } else { "BATTERY".to_owned() },
        value: match (on_ac, rate_w) {
            (true, Some(r)) if charging => format!("charging +{:.1} W", r.abs()),
            (true, _) => "mains power".to_owned(),
            (false, Some(r)) => format!("{:.1} W  ·  {}%", r.abs(), pw.battery_pct.unwrap_or(0)),
            (false, None) => "discharging".to_owned(),
        },
        color: if on_ac { GREEN } else { ORANGE },
    };
    let system = FlowNode {
        label: "SYSTEM".to_owned(),
        value: match (on_ac, rate_w) {
            (false, Some(r)) => format!("{:.1} W total draw", r.abs()),
            _ => "draw not metered on AC".to_owned(),
        },
        color: accent(),
    };
    let gpu = snap.gpus.first();
    let gpu_w = gpu.and_then(|g| g.nvml.as_ref()).and_then(|n| n.power_w);
    let gpu_limit = gpu.and_then(|g| g.nvml.as_ref()).and_then(|n| n.power_limit_w).unwrap_or(60.0);
    let gpu_load = gpu.and_then(gpu_load).unwrap_or(0.0);
    let cpu_util = snap.cpu.load.unwrap_or(0.0);
    let mem_frac = if snap.mem.total > 0 { snap.mem.used as f32 / snap.mem.total as f32 } else { 0.0 };
    let disk = snap.disks.iter().find(|d| d.name == "_Total");
    let disk_bps = disk.map(|d| d.read_bps.unwrap_or(0.0) + d.write_bps.unwrap_or(0.0)).unwrap_or(0.0);
    let net_bps: f64 = snap.nets.iter().map(|n| n.rx_bps.unwrap_or(0.0) + n.tx_bps.unwrap_or(0.0)).sum();
    let net_bw: f64 = snap.nets.iter().filter_map(|n| n.bandwidth_bps).fold(0.0, f64::max);

    let sinks = vec![
        FlowNode {
            label: gpu.map(|g| short_gpu_name(&g.name).to_uppercase()).unwrap_or_else(|| "GPU".to_owned()),
            value: match gpu_w {
                _ if gpu.is_some_and(|g| g.asleep) => "asleep".to_owned(),
                Some(w) => format!("{w:.0} W · {gpu_load:.0}%"),
                None => format!("{gpu_load:.0}% load"),
            },
            color: brand::card(0),
        },
        FlowNode {
            label: "CPU".to_owned(),
            value: format!("{cpu_util:.0}% · {}", snap.cpu.freq_mhz.map(|f| format!("{:.2} GHz", f / 1000.0)).unwrap_or_default()),
            color: brand::processor(),
        },
        FlowNode {
            label: "MEMORY".to_owned(),
            value: format!("{:.1} GiB · {:.0}%", snap.mem.used as f64 / 1_073_741_824.0, mem_frac * 100.0),
            color: PURPLE,
        },
        FlowNode {
            label: "STORAGE".to_owned(),
            value: format!("{} · {}", fmt_rate(disk_bps), disk.and_then(|d| d.busy_pct).map(|b| format!("{:.0}%", b.min(100.0))).unwrap_or_default()),
            color: AMBER,
        },
        FlowNode {
            label: "NETWORK".to_owned(),
            value: fmt_net_rate(net_bps),
            color: GREEN,
        },
    ];
    let columns = vec![vec![source], vec![system], sinks];
    let links = vec![
        FlowLink {
            from: 0,
            to: 1,
            label: match rate_w {
                Some(r) if r.abs() > 0.1 => format!("{:.1} W", r.abs()),
                _ => String::new(),
            },
            intensity: rate_w.map(|r| (r.abs() / 60.0).clamp(0.05, 1.0)).or(if on_ac { Some(0.25) } else { None }),
            color: if on_ac { GREEN } else { ORANGE },
        },
        FlowLink {
            from: 1,
            to: 2,
            label: gpu_w.map(|w| format!("{w:.0} W")).unwrap_or_else(|| format!("{gpu_load:.0}%")),
            intensity: Some(gpu_w.map(|w| w / gpu_limit).unwrap_or(gpu_load / 100.0)),
            color: brand::card(0),
        },
        FlowLink {
            from: 1,
            to: 3,
            label: format!("{cpu_util:.0}% (W not metered)"),
            intensity: Some(cpu_util / 100.0),
            color: brand::processor(),
        },
        FlowLink {
            from: 1,
            to: 4,
            label: format!("{:.0}% used", mem_frac * 100.0),
            intensity: Some(mem_frac),
            color: PURPLE,
        },
        FlowLink {
            from: 1,
            to: 5,
            label: fmt_rate(disk_bps),
            intensity: Some((disk_bps / (400.0 * 1_048_576.0)) as f32),
            color: AMBER,
        },
        FlowLink {
            from: 1,
            to: 6,
            label: fmt_net_rate(net_bps),
            intensity: Some(if net_bw > 0.0 { (net_bps / net_bw) as f32 * 4.0 } else { (net_bps / 12_500_000.0) as f32 }),
            color: GREEN,
        },
    ];
    flow_diagram(ui, rect, &columns, &links);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Shape, UiBuilder};

    #[test]
    fn a_search_looks_at_every_program_and_not_only_at_the_heaviest() {
        let processes: Vec<ProcSample> = (0..150).map(|n| ProcSample { pid: n, cpu_pct: if n < 120 { 1.0 + n as f32 / 200.0 } else { 0.0 }, ..Default::default() }).collect();
        let top = TopBy::Cpu.heaviest(&processes, false);
        assert_eq!((top.len(), top[0].pid, top[99].pid), (100, 119, 20));
        assert_eq!(TopBy::Cpu.heaviest(&processes, true).len(), 150);
        assert!(TopBy::Io.heaviest(&processes, false).is_empty());
        assert_eq!(TopBy::Io.heaviest(&processes, true).len(), 150);
    }

    #[test]
    fn a_tile_of_the_overview_uses_its_place_at_every_size() {
        let chip = |pair: bool| Chip {
            key: "network".to_owned(),
            title: "NETWORK".to_owned(),
            value: "880.6 Mb/s".to_owned(),
            line1: "26.1 / 31.7 GiB".to_owned(),
            line2: "commit 39.2 GiB".to_owned(),
            color: GREEN,
            spark: vec![1.0, 5.0, 3.0],
            spark_max: 10.0,
            frac: (!pair).then_some(0.5),
            pair: pair.then(|| ChipPair { value2: "115.7 Mb/s".to_owned(), spark2: vec![1.0, 2.0, 1.0], color2: BLUE }),
            picture: Some(Picture::of_traffic(CYAN, 1e6, 1e5)),
        };
        for pair in [false, true] {
            for width in [92.0, 112.0, 150.0, 220.0, 320.0] {
                for height in [38.0, 46.0, 57.0, 64.0, 80.0, 93.0, 94.0, 110.0, 160.0, 240.0] {
                    let (mut words, mut lowest, mut place) = (Vec::new(), 0.0_f32, Rect::NOTHING);
                    let _ = egui::Context::default().run(Default::default(), |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            place = Rect::from_min_size(ui.cursor().min, vec2(width, height));
                            let mut ui = ui.new_child(UiBuilder::new().max_rect(place));
                            draw_chip_in(&mut ui, place, &chip(pair), 0);
                            (words, lowest) = (Vec::new(), 0.0);
                            ui.painter().for_each_shape(|clipped| match &clipped.shape {
                                Shape::Text(text) => words.push((text.galley.text().to_owned(), text.visual_bounding_rect())),
                                Shape::Rect(rect) if place.shrink(3.0).contains_rect(rect.rect) => lowest = lowest.max(rect.rect.bottom()),
                                _ => {}
                            });
                        });
                    });
                    let at = format!("{width} x {height}, two values: {pair}");
                    for (i, (text, rect)) in words.iter().enumerate() {
                        assert!(place.expand(0.5).contains_rect(*rect), "{text} leaves the tile of {at}: {rect:?} in {place:?}");
                        assert!(!words[i + 1..].iter().any(|(_, other)| other.shrink(0.5).intersects(*rect)), "{text} is covered at {at}");
                    }
                    if height >= 94.0 {
                        assert!(place.bottom() - lowest < 12.0, "an empty place below the curve at {at}: {}", place.bottom() - lowest);
                    }
                }
            }
        }
    }
}
