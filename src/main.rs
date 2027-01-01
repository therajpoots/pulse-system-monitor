//! Pulse: lightweight system vitals on real Windows telemetry: any GPU
//! (NVIDIA / AMD / Intel), CPU, memory, storage, network, power, thermal
//! zones, processes, FPS, fault diagnosis and a 24 h history.
//!
//! Usage:
//!   pulse                           run (last mode)
//!   pulse --widget | --board | --bar | --dashboard
//!   pulse --overlay                 start with the gaming overlay window shown
//!   pulse --edit                    start in layout-edit mode (board / dashboard)
//!   pulse --settings                open the settings window at start
//!   pulse --network                 open the detailed network window at start
//!   pulse --bench cpu,ram,storage,gpu,lan,web | all   start the benchmarks (opens the tab)
//!   pulse --pi-seconds 10           seconds per π run in the CPU benchmark (10 / 30 / 60)
//!   pulse --bench-view gpu          open the benchmarks tab on a section without running (check: the check of a PC)
//!   pulse --software                draw with the processor instead of OpenGL (troubleshooting)
//!   pulse --wgpu                    render with DirectX 12 instead of OpenGL (troubleshooting)
//!   pulse --fps                     switch the FPS capture on (needs administrator)
//!   pulse --interval 500            sampling interval in ms
//!   pulse --size 1100x800           initial window size
//!   pulse --tab history             start on a tab
//!   pulse --screenshot out.png --delay 12
//!
//! Keys: F11 full-screen dashboard · Esc leaves it / edit mode · Ctrl+Shift+O gaming overlay

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// parts of Windows that Linux does not have (firmware of laptops, frames of games, …) stay unused there
#![cfg_attr(not(windows), allow(dead_code))]

/// The name of the system, for words that are put together when Pulse is built.
#[cfg(windows)]
macro_rules! system {
    () => {
        "Windows"
    };
}
#[cfg(not(windows))]
macro_rules! system {
    () => {
        "Linux"
    };
}

/// A text in the words of this system (`words`).
#[cfg(windows)]
macro_rules! here {
    ($text:literal) => {
        $text
    };
}
#[cfg(not(windows))]
macro_rules! here {
    ($text:literal) => {
        crate::words::shown($text)
    };
}

mod afar;
mod alerts;
mod appicon;
mod autoclean;
mod awake;
mod batteryrest;
mod bench;
mod bench_card;
mod bench_past;
mod bench_pictures;
mod bench_stage;
mod benchmarks;
mod blocklist;
mod board;
mod brand;
mod charge_card;
mod charge_sign;
mod chart;
mod check;
mod check_art;
mod check_report;
mod check_screen;
mod check_steps;
mod check_work;
mod chime;
mod clean_start;
mod cleaner;
mod commands;
mod dashboard;
mod datause;
mod dataview;
mod components;
mod courier;
mod crash;
mod diagnostics;
mod diskmap;
mod drive_card;
mod drives;
mod edid;
mod engine;
mod finder;
mod flash;
mod flow;
mod footer;
mod fpshold;
mod fps_past;
mod fpsruns;
mod framestats;
mod geo;
mod health;
mod hearing;
mod heavy;
mod history;
mod hold;
mod icons;
mod ink;
mod json;
mod keyboard;
mod layoutlog;
mod leaks;
mod limit_panel;
mod limits;
mod longterm;
mod makers;
mod mapart;
mod neighbours;
mod netapps;
mod netwindow;
mod off_card;
mod offscreen;
mod offtimer;
#[cfg(windows)]
mod optimize;
mod outage;
mod overlay;
mod owners;
mod part_art;
mod peers;
mod plot;
mod privacy;
mod profiles;
mod program_notes;
mod program_panel;
#[cfg(feature = "samples")]
mod recorder;
mod reliability;
mod report;
mod sampler;
mod savetable;
mod screentime;
mod widget_window;
mod secret;
mod settings;
mod sha256;
mod share;
mod shell;
mod snapshot;
mod sources;
mod sockets;
mod sounds;
mod specs;
mod starts;
mod strip;
mod table;
mod tabs;
mod tabs_alerts;
mod tabs_bench;
mod tabs_check;
mod tabs_clean;
mod tabs_control;
mod tabs_devices;
mod tabs_diagnosis;
mod tabs_disk;
mod tabs_fps;
mod tabs_history;
mod tabs_leaks;
#[cfg(windows)]
mod tabs_optimize;
mod tabs_pcs;
mod tabs_privacy;
mod tabs_processes;
mod tabs_reliability;
mod tabs_data;
mod tabs_screen;
mod tabs_settings;
mod tabs_starts;
#[cfg(windows)]
mod tabs_trail;
mod tabs_training;
mod tabs_tune;
#[cfg(windows)]
mod tabs_windows;
mod testinput;
mod theme;
mod tile_art;
#[cfg(windows)]
mod trail;
#[cfg(windows)]
mod trailview;
mod training;
mod trainlog;
#[cfg(windows)]
mod tray;
#[cfg(not(windows))]
#[path = "tray_linux.rs"]
mod tray;
mod treemap;
mod trust;
mod tune;
mod update;
mod update_panel;
mod vitals;
#[cfg(windows)]
mod waysin;
mod when;
mod widgets;
#[cfg(windows)]
mod winhealth;
mod words;
mod worldmap;
mod zoom;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{
    pos2, vec2, Align, Align2, ColorImage, CursorIcon, Event, FontId, Id, Layout, PointerButton, Pos2, Rect,
    ResizeDirection, RichText, Sense, Ui, UserData, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, WindowLevel,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use board::BoardKind;
use sampler::Shared;
use settings::{Store, UserSettings};
use snapshot::{Snapshot, StaticInfo};
use tabs::{Tab, TabState};
use theme::*;
use widgets::*;

const FULL_W: f32 = 700.0;
const FULL_H: f32 = 840.0;
const APP_NAME: &str = "Pulse";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Full,
    Bar,
    /// Free-form window of user-arranged tiles (any shape).
    Board,
    /// Borderless full screen with the no-scroll dashboard grid.
    Dashboard,
}

impl Mode {
    fn key(self) -> &'static str {
        match self {
            Mode::Full => "full",
            Mode::Bar => "bar",
            Mode::Board => "board",
            Mode::Dashboard => "dashboard",
        }
    }
    fn from_key(key: &str) -> Option<Mode> {
        match key {
            "full" => Some(Mode::Full),
            "bar" => Some(Mode::Bar),
            "board" => Some(Mode::Board),
            "dashboard" => Some(Mode::Dashboard),
            _ => None,
        }
    }
}

struct Options {
    interval_ms: Option<u64>,
    screenshot: Option<PathBuf>,
    screenshot_delay: Duration,
    mode: Option<Mode>,
    fps: bool,
    overlay: bool,
    edit: bool,
    settings_window: bool,
    network_window: bool,
    /// Open the page with all PCs.
    pcs: bool,
    /// No window: only show this PC to the others.
    share: bool,
    /// With `--share`: also over the internet.
    internet: bool,
    bench: Option<String>,
    pi_seconds: Option<u64>,
    bench_view: Option<String>,
    /// Section of the settings (by its name on the row of sections).
    section: Option<String>,
    wgpu: bool,
    software: bool,
    tab: Option<Tab>,
    size: Option<egui::Vec2>,
    theme: Option<String>,
    /// Restart as administrator: process id of the Pulse that started this one and is
    /// about to quit.
    takeover: Option<u32>,
    maximized: bool,
    /// Start hidden, with only the tray icon (start with Windows).
    tray: bool,
}

fn parse_args() -> Options {
    let mut opts = Options {
        interval_ms: None,
        screenshot: None,
        screenshot_delay: Duration::from_secs(12),
        mode: None,
        fps: false,
        overlay: false,
        edit: false,
        settings_window: false,
        network_window: false,
        pcs: false,
        share: false,
        internet: false,
        bench: None,
        pi_seconds: None,
        bench_view: None,
        section: None,
        wgpu: false,
        software: false,
        tab: None,
        size: None,
        theme: None,
        takeover: None,
        maximized: false,
        tray: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--interval" | "-i" => opts.interval_ms = args.next().and_then(|v| v.parse().ok()),
            "--screenshot" => opts.screenshot = args.next().map(PathBuf::from),
            "--delay" => {
                if let Some(v) = args.next().and_then(|v| v.parse::<f32>().ok()) {
                    opts.screenshot_delay = Duration::from_secs_f32(v);
                }
            }
            "--bar" => opts.mode = Some(Mode::Bar),
            "--board" => opts.mode = Some(Mode::Board),
            "--dashboard" | "--fullscreen" => opts.mode = Some(Mode::Dashboard),
            "--overlay" => opts.overlay = true,
            "--edit" => opts.edit = true,
            "--settings" => opts.settings_window = true,
            "--network" => opts.network_window = true,
            "--pcs" => opts.pcs = true,
            "--share" => opts.share = true,
            "--internet" => opts.internet = true,
            "--bench" => opts.bench = args.next(),
            "--bench-view" => opts.bench_view = args.next(),
            "--section" => opts.section = args.next(),
            "--pi-seconds" => opts.pi_seconds = args.next().and_then(|v| v.parse().ok()),
            "--wgpu" => opts.wgpu = true,
            "--software" => opts.software = true,
            "--widget" | "--full" => opts.mode = Some(Mode::Full),
            "--fps" => opts.fps = true,
            "--size" => {
                opts.size = args.next().and_then(|v| {
                    let (w, h) = v.split_once('x')?;
                    Some(vec2(w.parse().ok()?, h.parse().ok()?))
                });
            }
            "--tab" => opts.tab = args.next().and_then(|t| if t.trim().eq_ignore_ascii_case("raw") { Some(Tab::Raw) } else { Tab::from_key(&t) }),
            "--theme" => opts.theme = args.next(),
            "--takeover" => opts.takeover = args.next().and_then(|v| v.parse().ok()),
            "--maximized" => opts.maximized = true,
            "--tray" => opts.tray = true,
            _ => {}
        }
    }
    opts
}

/// Command line handed to a relaunched Pulse (restart as administrator): one-off
/// switches - screenshots, benchmark starts, window modes - are dropped with their
/// values, what is left (`--interval`, `--theme`, `--fps`, `--tab`) carries over.
fn relaunch_args() -> Vec<String> {
    const FLAGS: [&str; 10] = ["--maximized", "--tray", "--overlay", "--bar", "--dashboard", "--board", "--edit", "--settings", "--network", "--fullscreen"];
    const WITH_VALUE: [&str; 7] = ["--takeover", "--screenshot", "--delay", "--bench", "--pi-seconds", "--bench-view", "--size"];
    let mut kept = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if WITH_VALUE.contains(&arg.as_str()) {
            args.next();
        } else if !FLAGS.contains(&arg.as_str()) {
            kept.push(arg);
        }
    }
    kept
}

/// PULSE_DEBUG=1 writes eframe / winit / glutin log messages to %TEMP%\pulse-debug.log.
struct FileLogger;

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Debug
    }
    fn log(&self, record: &log::Record) {
        use std::io::Write;
        if !self.enabled(record.metadata()) {
            return;
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("pulse-debug.log")) {
            let _ = writeln!(f, "{} {}: {}", record.level(), record.target(), record.args());
        }
    }
    fn flush(&self) {}
}

static FILE_LOGGER: FileLogger = FileLogger;

/// One Pulse at a time: a second start brings the running one to the front and leaves. A start
/// as administrator takes over from a running Pulse that does not have those rights.
fn claim(opts: &Options) -> bool {
    use sources::win;
    let try_for = |tries: u32| {
        (0..tries).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
            win::claim_single_instance()
        })
    };
    let old = opts.takeover;
    if old.is_none() && try_for(1) {
        return true;
    }
    let old = old.or_else(|| sources::etw::is_elevated().then(tray::ask_to_hand_over).flatten());
    if let Some(pid) = old {
        // it still saves and quits
        win::take_over(pid, Duration::from_secs(10));
        if try_for(50) {
            return true;
        }
    }
    if !opts.tray && !tray::raise_running() {
        win::raise_existing(APP_NAME);
    }
    false
}

fn main() -> eframe::Result {
    // the short run with administrator rights that makes one change and ends
    let line: Vec<String> = std::env::args().skip(1).collect();
    if line.first().is_some_and(|a| a == "--helper") {
        std::process::exit(sources::helper::run(&line[1..]));
    }
    // the installer wants the file for itself, and at the end everything as it was
    if let [order @ ("--quit" | "--leave")] = &line.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        let gone = tray::quit_running();
        if *order == "--leave" {
            hold::leave();
        }
        std::process::exit(if gone { 0 } else { 1 });
    }
    // the small run that holds the charge limit and the fan speed
    if line.first().is_some_and(|a| a == "--keeper") {
        std::process::exit(sources::keeper::run(&line[1..]));
    }
    // what the frame measurement and the battery's firmware answer, written to a file
    if let [probe, file, seconds] = &line[..] {
        if probe == "--probe" {
            let firmware = sources::package::examine() + &sources::datause::examine() + &sources::charge::examine() + &sources::fans::examine();
            let _ = std::fs::write(file, firmware + "\n" + &sources::etw::examine(seconds.parse().unwrap_or(10)));
            return Ok(());
        }
    }
    if std::env::var_os("PULSE_DEBUG").is_some() {
        let _ = log::set_logger(&FILE_LOGGER).map(|()| log::set_max_level(log::LevelFilter::Debug));
    }
    #[allow(unused_mut)]
    let mut opts = parse_args();
    // automation runs that only take a screenshot or run a benchmark may coexist
    let automation = opts.screenshot.is_some() || std::env::var_os("PULSE_ALLOW_MULTIPLE").is_some();
    if !automation && !claim(&opts) {
        if opts.share {
            println!("Pulse runs on this PC already. Click the name of the PC at the top left of its window, and choose there from where it may be seen.");
        }
        return Ok(());
    }
    crash::watch();
    // what an update has left behind
    update::tidy();
    sources::startup::note_version();
    #[allow(unused_mut)]
    let mut store = Store::load();
    let mut user = UserSettings::from_store(&store);
    if opts.share {
        user.share_on = true;
        // without a window nobody could switch it off again
        user.share_far = opts.internet || (cfg!(windows) && user.share_far);
        if secret::read_code(&user.share_code).is_none() {
            user.share_code = secret::new_code().unwrap_or_default();
        }
        #[cfg(not(windows))]
        return share_only(user, store);
        // there is always a desktop on Windows: Pulse waits next to the clock
        #[cfg(windows)]
        {
            opts.tray = true;
        }
    }
    // "always start as administrator": this copy hands over right away
    if user.start_admin && !automation && !opts.tray && opts.takeover.is_none() && !sources::etw::is_elevated() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if sources::etw::relaunch_elevated(&args) {
            return Ok(());
        }
    }
    if opts.tray {
        // the icon is all there is to see
        user.tray_icon = true;
    }
    if let Some(ms) = opts.interval_ms {
        user.interval_ms = ms;
    }
    if opts.fps {
        user.fps_capture = true;
    }
    if opts.overlay {
        user.overlay_visible = true;
    }
    if let Some(t) = &opts.theme {
        user.theme = t.clone();
    }
    let mode = opts.mode.or_else(|| Mode::from_key(&user.start_mode)).unwrap_or(Mode::Full);
    apply_global_settings(&user);

    let initial = opts.size.unwrap_or(vec2(FULL_W, FULL_H));
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([initial.x, initial.y])
        .with_min_inner_size([240.0, 60.0])
        .with_decorations(false)
        .with_transparent(false)
        .with_always_on_top()
        .with_active(!opts.tray)
        .with_resizable(true)
        .with_icon(Arc::new(make_icon()));
    if user.remember_position && mode == Mode::Full {
        if let (Some(x), Some(y)) = (
            store.get("pos_x").and_then(|v| v.parse::<f32>().ok()),
            store.get("pos_y").and_then(|v| v.parse::<f32>().ok()),
        ) {
            viewport = viewport.with_position([x, y]);
        }
    }
    if mode == Mode::Board && opts.size.is_none() {
        viewport = viewport.with_inner_size([user.board_w, user.board_h]);
    }
    // OpenGL by default (≈ 85 MB). A build with `--features dx12` adds `--wgpu`:
    // DirectX 12 as a fallback for machines whose OpenGL driver misbehaves; the
    // low-power preference keeps it on the integrated GPU, away from the training GPU.
    #[allow(unused_mut)]
    // no vsync: frames are paced by the sampler and the animation timer anyway, and a
    // vsync wait in the OpenGL driver burns CPU for nothing (the desktop compositor
    // presents the window without tearing regardless)
    let mut native_options = eframe::NativeOptions {
        viewport,
        vsync: false,
        ..Default::default()
    };
    // the check of a PC asks which key it was exactly
    #[cfg(windows)]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        native_options.event_loop_builder = Some(Box::new(|builder| {
            builder.with_msg_hook(sources::keys::pass);
        }));
    }
    #[cfg(feature = "dx12")]
    if opts.wgpu {
        native_options.renderer = eframe::Renderer::Wgpu;
        native_options.wgpu_options = eframe::egui_wgpu::WgpuConfiguration {
            present_mode: eframe::wgpu::PresentMode::AutoVsync,
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(eframe::egui_wgpu::WgpuSetupCreateNew {
                instance_descriptor: eframe::wgpu::InstanceDescriptor {
                    backends: eframe::wgpu::Backends::DX12,
                    ..Default::default()
                },
                power_preference: eframe::wgpu::PowerPreference::LowPower,
                ..Default::default()
            }),
            ..Default::default()
        };
    }
    #[cfg(not(feature = "dx12"))]
    if opts.wgpu {
        eprintln!("--wgpu needs a build with `--features dx12`; using OpenGL");
    }
    if opts.software {
        native_options.hardware_acceleration = eframe::HardwareAcceleration::Off;
    }
    let result = eframe::run_native(APP_NAME, native_options, Box::new(move |cc| Ok(Box::new(App::new(cc, opts, store, user, mode)))));
    if let (Err(why), false) = (&result, automation) {
        // without a window of its own there is no other way to say it
        let advice = "Usually the driver of the graphics card is missing or broken. Install the newest one from the maker of the card or of the PC, then start Pulse again.";
        sources::win::message_box("Pulse cannot open its window", &format!("{why}\n\n{advice}"));
    }
    result
}

/// `pulse-system-monitor --share` on a PC without a screen: no window, only the numbers for the other PCs of the user, and
/// the alerts as ever.
#[cfg(not(windows))]
fn share_only(user: UserSettings, mut store: Store) -> eframe::Result {
    user.write_to(&mut store);
    store.save();
    let ctx = egui::Context::default();
    engine::start(&ctx, &user, true);
    let sampler = sampler::spawn(user.interval_ms.max(1000), ctx, &user.ping_target, user.ping_enabled);
    // the first reading knows the networks
    let addresses = || -> Vec<String> {
        let snap = sampler.shared.lock().map(|shared| Arc::clone(&shared.latest)).ok();
        let adapters = snap.map(|snap| snap.adapters.clone()).unwrap_or_default();
        adapters.iter().filter(|a| a.up && !a.gateways.is_empty()).flat_map(|a| a.networks.iter().map(|(ip, _)| ip.to_string())).collect()
    };
    for _ in 0..40 {
        if !addresses().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    // the terminal can be gone long before this ends: what it does not take is not missed
    let say = |words: String| {
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "{words}");
    };
    let known = addresses();
    let place = if known.is_empty() { "the address of this PC".to_owned() } else { known.join(" or ") };
    say(format!("Pulse {} shows this PC to your other PCs.\n", env!("CARGO_PKG_VERSION")));
    say(format!("  Address  {place}{}", if user.share_port == share::PORT { String::new() } else { format!(":{}", user.share_port) }));
    say(format!("  Code     {}\n", user.share_code));
    say("On the other PC open Pulse, click its name at the top left, choose \"Add a PC\" and type both.".to_owned());
    say(format!("Port {} (TCP and UDP) has to be open in the firewall of this PC.", user.share_port));
    say(if user.share_far {
        "From anywhere else the code alone is enough: choose \"Over the internet\" there.".to_owned()
    } else {
        "Only for PCs in your own network. With --internet as well it can be seen from anywhere, with the same code.".to_owned()
    });
    say("Ctrl+C ends it.\n".to_owned());
    let mut before = share::Status::default();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let status = share::status();
        if status.trouble != before.trouble {
            status.trouble.iter().for_each(|why| say(why.clone()));
        }
        if status.afar != before.afar {
            match &status.afar {
                afar::Afar::Ready => say("Ready for the internet.".to_owned()),
                afar::Afar::Trouble(why) => say(format!("Not to be reached over the internet: {why}")),
                _ => {}
            }
        }
        if status.viewers != before.viewers {
            let time = when::time(when::now(), sources::win::local_utc_offset_seconds());
            say(if status.viewers.is_empty() { format!("{time}  nobody looks any more") } else { format!("{time}  {} looks at this PC", status.viewers.join(" and ")) });
        }
        before = status;
    }
}

fn apply_global_settings(user: &UserSettings) {
    let dark = match user.theme.as_str() {
        "light" => false,
        "system" => !sources::win::system_light_theme(),
        _ => true,
    };
    theme::set_dark(dark);
    theme::set_texture(user.texture);
    theme::set_animations(user.animations);
    theme::set_anim_fps(user.anim_fps);
    theme::set_units(user.fahrenheit, user.bits_per_second);
    theme::set_accent(settings::accent_rgb_of(user));
}

/// Procedural 32×32 window icon: dark rounded tile with a pulse line.
fn make_icon() -> egui::IconData {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    let pulse = [16usize, 16, 16, 16, 14, 10, 6, 10, 16, 20, 24, 18, 16, 16, 16, 16, 16, 16, 12, 8, 14, 18, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16];
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - 15.5).abs();
            let dy = (y as f32 - 15.5).abs();
            let corner = (dx - 10.5).max(0.0).hypot((dy - 10.5).max(0.0));
            if corner > 5.0 {
                continue;
            }
            let idx = (y * size + x) * 4;
            let on = (y as i32 - pulse[x] as i32).abs() <= 1 && (3..29).contains(&x);
            let px = if on { [118u8, 185, 0, 255] } else { [13, 17, 23, 255] };
            rgba[idx..idx + 4].copy_from_slice(&px);
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

struct App {
    sampler: sampler::Sampler,
    store: Store,
    args: Vec<String>,
    elevated: bool,
    mode: Mode,
    tab: Tab,
    tab_state: TabState,
    hwnd: Option<isize>,
    placed: bool,
    fixed_size: Option<egui::Vec2>,
    /// Maximise once the window is placed (it was maximised before a restart).
    start_maximized: bool,
    started: Instant,
    screenshot: Option<PathBuf>,
    screenshot_delay: Duration,
    screenshot_requested: bool,
    test_input: Option<testinput::Script>,
    #[cfg(feature = "samples")]
    recorder: Option<recorder::Recorder>,
    last_settings_save: Instant,
    last_outer: Option<Rect>,
    last_chip_count: usize,
    utc_offset: i64,
    hotkey: Arc<AtomicBool>,
    show_settings_window: bool,
    show_network_window: bool,
    /// The network details above the page.
    network_page: zoom::Above,
    /// The page with all PCs of the user.
    pcs_page: zoom::Above,
    /// Detail tab shown instead of the grid while full screen / maximised (None = the grid).
    dash_tab: Option<Tab>,
    /// Whether the last frame was drawn like that.
    was_large: bool,
    /// Close button pressed: "Close Pulse?" is shown.
    close_dialog: bool,
    /// Its "always do this" box.
    close_remember: bool,
    /// The countdown window before the PC goes to sleep is shown.
    finish_shown: bool,
    plan_shown: bool,
    /// The window is put away, only the tray icon is there.
    hidden: bool,
    /// The reading at which the keeper was looked at last, whether its question was asked since the
    /// start, and whether a notification announced it.
    update: update_panel::Panel,
    keeper_seq: u64,
    asked_to_hold: bool,
    keeper_announced: bool,
    /// Frames drawn since the start.
    frames: u32,
    /// Frames to draw before a window that was put away is shown again.
    reveal: u8,
    /// Since when nothing of Pulse is on screen, and whether its memory was handed back since.
    unseen_since: Option<Instant>,
    trimmed: bool,
    /// Set once the user chose to quit, so the next close request is not intercepted.
    closing: bool,
    /// Widget-only mode: the main window shows the widget layout and sampling is lean.
    widget_only: bool,
    mode_since: Instant,
    /// Bar window fit-to-layout: extent of the tiles and settle detection.
    /// The size of the bar that shows all of its tiles.
    bar_wanted: Option<egui::Vec2>,
    bar_fit: board::Fit,
    applied_scale: f32,
    /// Theme, accent and custom colour in use; None = set them again.
    applied_theme: Option<(String, usize, [u8; 3])>,
    applied_on_top: bool,
    last_system_theme_check: Instant,
    /// Start of the previous frame (redraw-rate cap).
    last_frame: Instant,
    /// Shared with the widget window (own tile layout, own viewport).
    widget: Arc<Mutex<widget_window::WidgetShared>>,
    icon: Arc<egui::IconData>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, opts: Options, store: Store, mut user: UserSettings, mode: Mode) -> Self {
        if let Some(gl) = &cc.gl {
            use eframe::glow::HasContext as _;
            theme::set_drawn_by_cpu(gl.version().major < 2);
        }
        cc.egui_ctx.set_fonts(theme::fonts());
        theme::apply(&cc.egui_ctx);
        ink::install(&cc.egui_ctx);
        cc.egui_ctx.set_zoom_factor(user.ui_scale);
        let mut hwnd = None;
        if let Ok(handle) = cc.window_handle() {
            if let RawWindowHandle::Win32(h) = handle.as_raw() {
                hwnd = Some(h.hwnd.get());
                sources::win::style_window(h.hwnd.get(), (BORDER().r(), BORDER().g(), BORDER().b()));
            }
        }
        // before the sampler, which works for them from its first reading on
        let services = engine::start(&cc.egui_ctx, &user, opts.screenshot.is_none());
        let sampler = sampler::spawn(user.interval_ms, cc.egui_ctx.clone(), &user.ping_target, user.ping_enabled);
        sampler.want_fps.store(user.fps_capture, Ordering::Relaxed);
        {
            let shared = Arc::clone(&sampler.shared);
            let wanted = Arc::clone(&sampler.save_history);
            services.also_save(move || {
                if wanted.load(Ordering::Relaxed) {
                    sampler::save_history(&shared);
                }
            });
        }
        let hotkey = Arc::new(AtomicBool::new(false));
        // the keeper ends when it does not find this window: a picture of a measurement needs it, too
        if services.persist || cfg!(feature = "samples") && std::env::var_os("PULSE_TEST_COMPANY").is_some() {
            tray::start(Arc::clone(&hotkey));
        }
        if services.persist {
            profiles::begin(&mut user);
        }
        // a film shows limits at work
        let act = services.persist || cfg!(feature = "samples") && std::env::var_os("PULSE_RECORD").is_some();
        limits::begin(&user.program_limits, act, services.persist.then(|| settings::data_dir().join("limits-active.txt")));
        // start with Windows: only the icon, or the widget when that is all that was left open
        let hidden = opts.tray && tray::AVAILABLE && mode != Mode::Board;
        if opts.tray && !tray::AVAILABLE && mode != Mode::Board {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if let (true, Some(hwnd)) = (hidden, hwnd) {
            sources::win::cloak(hwnd, true);
        }
        let args = relaunch_args();
        let tab = opts.tab.or_else(|| store.get("tab").and_then(Tab::from_key)).unwrap_or(Tab::Overview);
        let mut tab_state = TabState::default();
        if let Some(section) = &opts.section {
            tab_state.settings_view.open(section);
            tab_state.reliability.show(&section.to_lowercase());
            tab_state.disk.show(&section.to_lowercase());
            tab_state.network.open_page(section);
            tab_state.fps.open(section);
            tab_state.privacy.show(&section.to_lowercase());
        }
        let mut tab = tab;
        let mut dash_tab = None;
        if opts.tab.is_some() && (mode == Mode::Dashboard || opts.maximized) {
            dash_tab = opts.tab;
        }
        if let Some(view) = &opts.bench_view {
            tab_state.check.on = view == "check";
            tab_state.bench_section = benchmarks::Kind::from_key(view).map_or(0, |kind| kind.index());
            tab = Tab::Bench;
            dash_tab = Some(Tab::Bench);
        }
        if let Some(list) = &opts.bench {
            use benchmarks::Kind;
            let kinds: Vec<Kind> = if list == "all" { Kind::ALL.to_vec() } else { list.split(',').filter_map(Kind::from_key).collect() };
            if let Ok(mut hub) = tab_state.bench_hub.lock() {
                hub.options = benchmarks::Options::from_settings(&user);
                if let Some(secs) = opts.pi_seconds {
                    hub.options.pi_seconds = secs.clamp(3, 120);
                }
            }
            if let Some(first) = kinds.first() {
                tab_state.bench_section = first.index();
                tab = Tab::Bench;
                dash_tab = Some(Tab::Bench);
            }
            benchmarks::start(&tab_state.bench_hub, kinds, cc.egui_ctx.clone());
        }
        if opts.network_window {
            tabs::ask_for_network(&cc.egui_ctx, ViewportId::ROOT);
        }
        if opts.pcs {
            tabs_pcs::ask(&cc.egui_ctx);
        }
        let applied_theme = Some((user.theme.clone(), user.accent, user.accent_rgb));
        // the viewport builder creates the window always-on-top; apply_settings corrects it on the first frame
        let on_top = true;
        let scale = user.ui_scale;
        let mut widget_shared = widget_window::WidgetShared::new(user.clone(), Arc::clone(&sampler.want_fps), args.clone(), sources::etw::is_elevated());
        if let (Some(x), Some(y)) = (
            store.get("board_x").and_then(|v| v.parse::<f32>().ok()),
            store.get("board_y").and_then(|v| v.parse::<f32>().ok()),
        ) {
            widget_shared.pos = Some(pos2(x, y));
        }
        let widget = Arc::new(Mutex::new(widget_shared));
        tab_state.settings = user;
        tab_state.board_edit = opts.edit && matches!(mode, Mode::Board | Mode::Dashboard | Mode::Bar);
        Self {
            sampler,
            store,
            args,
            elevated: sources::etw::is_elevated(),
            mode,
            tab,
            tab_state,
            hwnd,
            placed: false,
            fixed_size: opts.size,
            start_maximized: opts.maximized,
            started: Instant::now(),
            test_input: (opts.screenshot.is_some() || cfg!(feature = "samples") && ["PULSE_RECORD", "PULSE_WIDGET_PICTURE"].iter().any(|name| std::env::var_os(name).is_some())).then(testinput::Script::from_env).flatten(),
            #[cfg(feature = "samples")]
            recorder: recorder::Recorder::from_env(),
            screenshot: opts.screenshot,
            screenshot_delay: opts.screenshot_delay,
            screenshot_requested: false,
            last_settings_save: Instant::now(),
            last_outer: None,
            last_chip_count: 0,
            utc_offset: 0,
            hotkey,
            show_settings_window: opts.settings_window,
            show_network_window: false,
            network_page: Default::default(),
            pcs_page: Default::default(),
            dash_tab,
            was_large: false,
            close_dialog: false,
            close_remember: false,
            finish_shown: false,
            plan_shown: false,
            hidden,
            update: Default::default(),
            keeper_seq: 0,
            asked_to_hold: false,
            keeper_announced: false,
            frames: 0,
            reveal: 0,
            unseen_since: None,
            trimmed: false,
            closing: false,
            widget_only: opts.tray && mode == Mode::Board,
            mode_since: Instant::now(),
            bar_wanted: None,
            bar_fit: Default::default(),
            applied_scale: scale,
            applied_theme,
            applied_on_top: on_top,
            last_system_theme_check: Instant::now(),
            last_frame: Instant::now(),
            widget,
            icon: Arc::new(make_icon()),
        }
    }

    fn settings(&self) -> &UserSettings {
        &self.tab_state.settings
    }

    /// Always-on-top is dropped while the window is maximised or full screen: a
    /// topmost window covering the whole screen would sit above the snipping
    /// tool, other overlays and dialogs.
    fn effective_on_top(&self, ctx: &egui::Context) -> bool {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        self.settings().always_on_top && !maximized && self.mode != Mode::Dashboard
    }

    fn monitor(&self, ctx: &egui::Context) -> Option<egui::Vec2> {
        ctx.input(|i| i.viewport().monitor_size).filter(|m| m.x > 200.0 && m.y > 200.0)
    }

    fn full_size(&self, ctx: &egui::Context) -> egui::Vec2 {
        match self.monitor(ctx) {
            Some(m) => vec2(FULL_W.min(m.x - 32.0), FULL_H.min(m.y - 64.0)),
            None => vec2(FULL_W, FULL_H),
        }
    }

    fn bar_size(&self, ctx: &egui::Context, _chips: usize) -> egui::Vec2 {
        let st = self.settings();
        let gpus = self.sampler.shared.lock().map(|s| s.latest.gpus.len()).unwrap_or(1);
        let wanted = if st.bar_w > 100.0 && st.bar_h > 40.0 { vec2(st.bar_w, st.bar_h) } else { board::preset_window_size(BoardKind::Bar, "row", st.board_cell, gpus) };
        match self.monitor(ctx) {
            Some(m) => vec2(wanted.x.min(m.x - 16.0), wanted.y.min(m.y - 48.0)),
            None => wanted,
        }
    }

    fn board_size(&self, ctx: &egui::Context) -> egui::Vec2 {
        let st = self.settings();
        match self.monitor(ctx) {
            Some(m) => vec2(st.board_w.min(m.x - 16.0), st.board_h.min(m.y - 48.0)),
            None => vec2(st.board_w, st.board_h),
        }
    }

    /// Full-screen dashboard without a real full-screen window: the window is laid
    /// over the whole monitor but one point taller than it. A window that matches
    /// the display exactly makes the compositor hand the display to it directly
    /// ("fullscreen optimisation" / independent flip, also used by the NVIDIA
    /// OpenGL-on-DXGI present path): the screen blanks for a moment on every
    /// switch in and out. A window that is not the exact display size stays
    /// composed and the switch is seamless. The shell is told it is full screen
    /// so the taskbar drops below it.
    fn enter_fullscreen(&mut self, ctx: &egui::Context) {
        if !cfg!(windows) {
            // the desktops of Linux place windows themselves
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
            return;
        }
        let ppp = ctx.pixels_per_point().max(0.1);
        let (origin, size) = match self.hwnd.and_then(sources::win::window_monitor_rect) {
            Some((l, t, r, b)) => (pos2(l as f32 / ppp, t as f32 / ppp), vec2((r - l) as f32 / ppp, (b - t) as f32 / ppp)),
            None => (pos2(0.0, 0.0), self.monitor(ctx).unwrap_or(vec2(1920.0, 1080.0))),
        };
        ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(origin));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(size.x, size.y + 1.0)));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
        self.applied_on_top = false;
        if let Some(h) = self.hwnd {
            sources::win::mark_fullscreen(h, true);
        }
    }

    fn leave_fullscreen(&mut self, ctx: &egui::Context) {
        if !cfg!(windows) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        if let Some(h) = self.hwnd {
            sources::win::mark_fullscreen(h, false);
        }
    }

    fn set_mode(&mut self, ctx: &egui::Context, mode: Mode, chips: usize) {
        if mode == self.mode {
            return;
        }
        let was = self.mode;
        self.remember_window();
        self.mode = mode;
        if mode != Mode::Board {
            self.widget_only = false;
        }
        self.mode_since = Instant::now();
        self.tab_state.board_edit = false;
        self.tab_state.board_drag = None;
        if was == Mode::Dashboard {
            self.leave_fullscreen(ctx);
        }
        match mode {
            Mode::Dashboard => self.enter_fullscreen(ctx),
            Mode::Bar | Mode::Full | Mode::Board => {
                let size = match mode {
                    Mode::Bar => self.bar_size(ctx, chips),
                    Mode::Board => self.board_size(ctx),
                    _ => self.full_size(ctx),
                };
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                if let Some(m) = self.monitor(ctx) {
                    let pos = match mode {
                        Mode::Bar => self.saved_position("bar", m, size).unwrap_or_else(|| pos2(((m.x - size.x) / 2.0).max(0.0), 8.0)),
                        Mode::Board => self.saved_position("board", m, size).unwrap_or_else(|| pos2((m.x - size.x - 16.0).max(0.0), 16.0)),
                        _ => pos2((m.x - size.x - 16.0).max(0.0), 16.0),
                    };
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
                }
                let level = if self.settings().always_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
                self.applied_on_top = self.settings().always_on_top;
            }
        }
        self.tab_state.settings.start_mode = mode.key().to_owned();
    }

    /// Saved outer position of a mode's window, if it is still on the monitor.
    fn saved_position(&self, prefix: &str, monitor: egui::Vec2, size: egui::Vec2) -> Option<Pos2> {
        if !self.settings().remember_position {
            return None;
        }
        let x = self.store.get(&format!("{prefix}_x"))?.parse::<f32>().ok()?;
        let y = self.store.get(&format!("{prefix}_y"))?.parse::<f32>().ok()?;
        (x > -size.x * 0.5 && y > -40.0 && x < monitor.x - 60.0 && y < monitor.y - 60.0)
            .then_some(pos2(x.max(0.0), y.max(0.0)))
    }

    /// Stores the position of the current window for the next start.
    fn remember_window(&mut self) {
        let Some(rect) = self.last_outer else {
            return;
        };
        match self.mode {
            Mode::Full => {
                self.store.set("pos_x", format!("{:.0}", rect.min.x));
                self.store.set("pos_y", format!("{:.0}", rect.min.y));
            }
            Mode::Board => {
                self.store.set("board_x", format!("{:.0}", rect.min.x));
                self.store.set("board_y", format!("{:.0}", rect.min.y));
            }
            Mode::Bar => {
                self.store.set("bar_x", format!("{:.0}", rect.min.x));
                self.store.set("bar_y", format!("{:.0}", rect.min.y));
            }
            _ => {}
        }
    }

    fn place_on_screen(&mut self, ctx: &egui::Context, chips: usize) {
        if self.placed {
            return;
        }
        let Some(m) = self.monitor(ctx) else {
            return;
        };
        self.placed = true;
        match self.mode {
            Mode::Dashboard => self.enter_fullscreen(ctx),
            Mode::Bar => {
                let size = self.fixed_size.unwrap_or_else(|| self.bar_size(ctx, chips));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                let pos = self.saved_position("bar", m, size).unwrap_or_else(|| pos2(((m.x - size.x) / 2.0).max(0.0), 8.0));
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
            }
            Mode::Board => {
                let size = self.fixed_size.unwrap_or_else(|| self.board_size(ctx));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                let pos = self.saved_position("board", m, size).unwrap_or_else(|| pos2((m.x - size.x - 16.0).max(0.0), 16.0));
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
            }
            Mode::Full => {
                let size = self.fixed_size.unwrap_or_else(|| self.full_size(ctx));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                let saved = self.settings().remember_position && self.store.get("pos_x").is_some() && self.fixed_size.is_none();
                if !saved {
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2((m.x - size.x - 16.0).max(0.0), 16.0)));
                }
            }
        }
        if self.start_maximized && self.mode != Mode::Dashboard {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
    }

    fn save_settings(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let user = self.tab_state.settings.clone();
        user.write_to(&mut self.store);
        if let Some(rect) = self.last_outer {
            match self.mode {
                Mode::Full => {
                    self.store.set("pos_x", format!("{:.0}", rect.min.x));
                    self.store.set("pos_y", format!("{:.0}", rect.min.y));
                }
                Mode::Board => {
                    self.store.set("board_x", format!("{:.0}", rect.min.x));
                    self.store.set("board_y", format!("{:.0}", rect.min.y));
                }
                Mode::Bar => {
                    self.store.set("bar_x", format!("{:.0}", rect.min.x));
                    self.store.set("bar_y", format!("{:.0}", rect.min.y));
                }
                _ => {}
            }
        }
        // the page that was seen last, also on a large window
        let seen = if self.was_large && self.mode == Mode::Full { self.dash_tab.unwrap_or(Tab::Overview) } else { self.tab };
        self.store.set("tab", seen.key().to_owned());
        self.store.save();
    }

    /// Pushes changed settings into the theme, the sampler, the window and the services.
    fn apply_settings(&mut self, ctx: &egui::Context) {
        // the FPS controls write the switch directly; keep the setting in step
        self.tab_state.settings.fps_capture = self.sampler.want_fps.load(Ordering::Relaxed);
        if let Some(services) = engine::get() {
            services.update_settings(&self.tab_state.settings);
        }
        let st = engine::settings();
        theme::set_texture(st.texture);
        theme::set_animations(st.animations);
        theme::set_anim_fps(st.anim_fps);
        theme::set_units(st.fahrenheit, st.bits_per_second);
        if st.theme == "system" && self.last_system_theme_check.elapsed() > Duration::from_secs(30) {
            self.last_system_theme_check = Instant::now();
            self.applied_theme = None;
        }
        let current = self.applied_theme.as_ref().is_some_and(|(theme, accent, rgb)| *theme == st.theme && *accent == st.accent && *rgb == st.accent_rgb);
        if !current {
            apply_global_settings(&st);
            theme::apply(ctx);
            if let Some(h) = self.hwnd {
                sources::win::style_window(h, (BORDER().r(), BORDER().g(), BORDER().b()));
            }
            self.applied_theme = Some((st.theme.clone(), st.accent, st.accent_rgb));
        }
        if (st.ui_scale - self.applied_scale).abs() > 0.001 {
            ctx.set_zoom_factor(st.ui_scale);
            self.applied_scale = st.ui_scale;
        }
        let on_top = self.effective_on_top(ctx);
        if on_top != self.applied_on_top {
            let level = if on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
            self.applied_on_top = on_top;
        }
        self.sampler.save_history.store(st.save_history, Ordering::Relaxed);
        self.sampler.probe.enabled.store(st.ping_enabled, Ordering::Relaxed);
        if let Ok(mut target) = self.sampler.probe.target.lock() {
            if *target != st.ping_target {
                *target = st.ping_target.clone();
            }
        }
    }

    /// Switches the overlay's own window on or off and writes down where the user dragged it to.
    fn overlay_window(&mut self) {
        let shared = &self.sampler.shared;
        sources::osd::set(self.tab_state.settings.overlay_visible, self.hwnd.unwrap_or(0), || {
            let shared = Arc::clone(shared);
            Box::new(move || {
                let (snap, utc_offset) = shared.lock().ok().map(|shared| (Arc::clone(&shared.latest), shared.utc_offset))?;
                let set = engine::settings();
                Some((overlay::rows(&snap, &set, utc_offset), set))
            })
        });
        if let Some(place) = sources::osd::take_drag() {
            self.tab_state.settings.overlay_custom = Some(place);
            self.tab_state.actions.settings_changed = true;
        }
    }

    /// Keeps the widget window registered while it is switched on; takes its
    /// layout edits, geometry and close requests back into the main settings.
    fn widget_window(&mut self, ctx: &egui::Context) {
        if !self.settings().widget_visible {
            if let Ok(mut w) = self.widget.lock() {
                w.forget_window();
            }
            return;
        }
        let monitor = self.monitor(ctx).unwrap_or(vec2(1920.0, 1080.0));
        let mut close = false;
        {
            let mut w = self.widget.lock().unwrap();
            if w.layout_dirty {
                self.tab_state.settings.board_widget = w.state.settings.board_widget.clone();
                self.tab_state.settings.board_cell = w.state.settings.board_cell;
                w.layout_dirty = false;
                self.tab_state.actions.settings_changed = true;
            }
            if let Some(size) = w.inner_size.take() {
                if size.x > 100.0 && size.y > 40.0 {
                    self.tab_state.settings.board_w = size.x;
                    self.tab_state.settings.board_h = size.y;
                }
            }
            if let Some(p) = w.outer_pos.take() {
                if p.x > -10_000.0 && p.y > -10_000.0 {
                    self.store.set("board_x", format!("{:.0}", p.x));
                    self.store.set("board_y", format!("{:.0}", p.y));
                    w.pos = Some(p);
                }
            }
            if w.close_requested {
                w.close_requested = false;
                close = true;
            }
            if let Some(on_top) = w.on_top_changed.take() {
                self.tab_state.settings.widget_on_top = on_top;
                self.tab_state.actions.settings_changed = true;
            }
            if w.settings != self.tab_state.settings {
                w.settings = self.tab_state.settings.clone();
            }
            if !w.state.board_edit && w.state.board_drag.is_none() && w.state.settings != self.tab_state.settings {
                w.state.settings = self.tab_state.settings.clone();
            }
            w.findings = self.tab_state.findings.clone();
            w.utc_offset = self.utc_offset;
            w.interval_ms = self.sampler.interval();
            w.monitor = monitor;
        }
        if close {
            self.tab_state.settings.widget_visible = false;
            self.tab_state.actions.settings_changed = true;
            if let Ok(mut w) = self.widget.lock() {
                w.forget_window();
            }
            return;
        }
        widget_window::show(ctx, &self.sampler.shared, &self.widget);
    }

    /// Bar mode: once the user stops resizing, the window shrinks to its tiles
    /// (the chosen width decides how they wrap; the height always fits).
    fn fit_bar(&mut self, ctx: &egui::Context) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if self.mode != Mode::Bar || maximized || self.tab_state.board_edit || !self.placed || self.mode_since.elapsed() < Duration::from_secs(1) {
            self.bar_fit.forget();
            return;
        }
        let size = ctx.input(|i| i.viewport().inner_rect).map(|r| r.size());
        let (Some(size), Some(wanted)) = (size, self.bar_wanted) else { return };
        let least = vec2(240.0, 60.0);
        let most = (self.monitor(ctx).unwrap_or(vec2(1920.0, 1080.0)) - vec2(16.0, 60.0)).max(least);
        if let Some(size) = self.bar_fit.next(size, wanted.clamp(least, most), Instant::now()) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
    }

    fn toggle_widget(&mut self) {
        let on = !self.tab_state.settings.widget_visible;
        self.tab_state.settings.widget_visible = on;
        self.tab_state.actions.settings_changed = true;
    }

    fn toggle_overlay(&mut self) {
        let on = !self.tab_state.settings.overlay_visible;
        if on {
            profiles::overlay_by_hand(&mut self.tab_state.settings);
        }
        self.tab_state.settings.overlay_visible = on;
        self.tab_state.actions.settings_changed = true;
    }

    fn handle_actions(&mut self, ctx: &egui::Context, chips: usize) {
        let actions = std::mem::take(&mut self.tab_state.actions);
        if actions.clear_history {
            if let Ok(mut shared) = self.sampler.shared.lock() {
                shared.history = history::History::new();
            }
            let _ = std::fs::remove_file(sampler::history_path());
        }
        if actions.reset_settings {
            // a profile ends with the settings that describe it, and gives Windows its own back
            profiles::switch(&mut self.tab_state.settings, "");
            limits::lift_all();
            let old = std::mem::take(&mut self.tab_state.settings);
            self.tab_state.settings.fps_capture = old.fps_capture;
            self.applied_theme = None;
        }
        if actions.open_data_folder {
            sources::win::shell_open(&settings::data_dir().display().to_string());
        }
        if let Some(mode) = actions.go_mode.and_then(Mode::from_key) {
            self.set_mode(ctx, mode, chips);
        }
        if actions.edit_layout && matches!(self.mode, Mode::Board | Mode::Dashboard | Mode::Bar) {
            self.tab_state.board_edit = true;
        }
        if actions.toggle_overlay {
            self.toggle_overlay();
            self.save_settings();
        }
        if actions.toggle_widget {
            self.toggle_widget();
            self.save_settings();
        }
        if actions.open_settings {
            self.show_settings_window = true;
        }
        if let Some(tab) = actions.open_tab {
            self.open_tab(ctx, tab, chips);
        }
        if actions.open_network {
            tabs::ask_for_network(ctx, ViewportId::ROOT);
        }
        if actions.open_update {
            self.bring_back(ctx, chips);
            self.update.open(ctx);
        }
        if actions.open_notes {
            self.bring_back(ctx, chips);
            self.update.open_notes(ctx);
        }
        if actions.quit_now {
            self.quit(ctx);
        }
        if let Some(size) = actions.resize_window {
            match self.mode {
                Mode::Board => {
                    self.tab_state.settings.board_w = size.x;
                    self.tab_state.settings.board_h = size.y;
                }
                Mode::Bar => {
                    self.tab_state.settings.bar_w = size.x;
                    self.tab_state.settings.bar_h = size.y;
                }
                _ => {}
            }
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
        if actions.settings_changed {
            self.save_settings();
        }
    }

    // ---- chrome -----------------------------------------------------------

    fn title_bar(&mut self, ui: &mut Ui, ctx: &egui::Context, info: &StaticInfo, snap: &Snapshot, chips: usize) {
        let compact = self.mode == Mode::Bar;
        let dashboard = self.mode == Mode::Dashboard;
        let height = if compact { 20.0 } else { 56.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        if response.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let painter = ui.painter();
        let editable = matches!(self.mode, Mode::Board | Mode::Dashboard | Mode::Bar);
        // a narrow window leaves out what also has a key or a place in the settings
        const BUTTON_W: f32 = 26.0;
        let all = 8 + editable as usize + sources::osd::AVAILABLE as usize;
        let mut missing = all.saturating_sub(((rect.width() - 38.0) / BUTTON_W) as usize);
        let mut keep = |there: bool| {
            let left_out = there && missing > 0;
            missing -= left_out as usize;
            there && !left_out
        };
        let (with_overlay, with_bar, with_full) = (keep(sources::osd::AVAILABLE), compact || keep(true), keep(true));
        let buttons = 6 + editable as usize + with_overlay as usize + with_bar as usize + with_full as usize;
        // where the row of buttons at the right begins; the clock stands before it
        const CLOCK_W: f32 = 66.0;
        let buttons_left = rect.right() - 21.0 - BUTTON_W * buttons as f32;
        let mut clock_fits = true;
        // where the row of facts about the computer ends
        let mut chips_end = rect.left();
        let gpu_load = snap
            .gpus
            .first()
            .and_then(|g| g.nvml.as_ref().and_then(|n| n.gpu_util.map(|u| u as f32)).or(g.load))
            .unwrap_or(0.0);
        let dot = if snap.seq == 0 {
            DIM()
        } else if gpu_load >= 50.0 {
            accent()
        } else if gpu_load > 0.0 {
            AMBER
        } else {
            MUTED()
        };
        let cy = rect.top() + if compact { 10.0 } else { 16.0 };
        if compact {
            painter.circle_filled(pos2(rect.left() + 7.0, cy), 4.0, dot);
            painter.text(
                pos2(rect.left() + 18.0, cy),
                Align2::LEFT_CENTER,
                format!("{APP_NAME}  ·  {}  ·  {}", info.host, info.os_name),
                FontId::proportional(10.0),
                MUTED(),
            );
        } else {
            // logo mark: the pulse waveform, breathing with the GPU load
            let logo = Rect::from_center_size(pos2(rect.left() + 22.0, cy), vec2(26.0, 26.0));
            painter.rect_filled(logo, 7.0, dot.gamma_multiply(0.16));
            if gpu_load >= 50.0 && animations() {
                let t = ui.input(|i| i.time);
                let k = ((t * 2.5).sin() as f32 * 0.5 + 0.5) * 0.25;
                painter.rect_filled(logo.expand(3.0), 9.0, dot.gamma_multiply(k));
                theme::anim_tick(ctx);
            }
            icons::draw(painter, logo.shrink(4.0), icons::Icon::Pulse, if snap.seq == 0 { DIM() } else { accent() });
            let gpu_name = snap.gpus.first().map(|g| g.name.clone()).unwrap_or_else(|| "system vitals".to_owned());
            // the name of the card gets the room between the app name and the clock, or none
            let name = painter.layout_no_wrap(APP_NAME.to_owned(), FontId::proportional(17.0), TEXT());
            let sep_x = rect.left() + 42.0 + name.size().x + 12.0;
            if sep_x < buttons_left + BUTTON_W {
                painter.galley(pos2(rect.left() + 42.0, cy - name.size().y / 2.0), name, TEXT());
            }
            let room = buttons_left - CLOCK_W - 14.0 - (sep_x + 12.0);
            if room >= 60.0 {
                painter.line_segment([pos2(sep_x, cy - 8.0), pos2(sep_x, cy + 8.0)], stroke(1.0, CARD_BORDER()));
                let (shown, font) = widgets::fit_text(painter, &gpu_name, 14.0, 11.0, room, MUTED());
                painter.text(pos2(sep_x + 12.0, cy), Align2::LEFT_CENTER, shown, font, MUTED());
            }
            clock_fits = buttons_left - CLOCK_W > sep_x;
            // info chips
            let chips_y = rect.top() + 42.0;
            let chip_font = FontId::proportional(9.5);
            let mut x = rect.left() + 10.0;
            let max_x = if dashboard { rect.right() - 560.0 } else { rect.right() - 4.0 };
            if let Some(release) = update_panel::wanted(self.settings()) {
                let (width, clicked) = update_panel::title_pill(ui, pos2(x, chips_y - 9.0), &release);
                if clicked {
                    self.update.open(ctx);
                }
                x += width + 6.0;
            }
            let uptime = snap.system.uptime_s.map(fmt_duration).unwrap_or_default();
            let items = [
                (icons::Icon::User, tabs_pcs::button_words(&info.host, &self.settings().peers)),
                (icons::Icon::Chip, info.cpu_name.clone()),
                (icons::Icon::Windows, format!("{} {}", info.os_name, info.os_version)),
                (icons::Icon::Clock, format!("{} cores · up {}", info.logical_cpus, uptime)),
            ];
            for (n, (icon, text)) in items.into_iter().enumerate() {
                let galley = painter.layout_no_wrap(text, chip_font.clone(), if n == 0 { TEXT() } else { MUTED() });
                let w = galley.size().x + 32.0;
                if x + w > max_x {
                    continue;
                }
                let r = Rect::from_min_size(pos2(x, chips_y - 9.0), vec2(w, 18.0));
                // the first one is a button: this PC, and the others of the user
                let pcs = (n == 0).then(|| named(ui.interact(r, Id::new("my pcs"), Sense::click()), "My PCs"));
                let near = pcs.as_ref().is_some_and(|pcs| pcs.hovered());
                painter.rect_filled(r, 6.0, if near { HOVER() } else { faint(4) });
                painter.rect_stroke(r, 6.0, stroke(1.0, if near { accent() } else { CARD_BORDER() }), egui::StrokeKind::Inside);
                icons::draw(painter, Rect::from_min_size(pos2(r.left() + 7.0, chips_y - 6.0), vec2(12.0, 12.0)), icon, if n == 0 { accent() } else { MUTED() });
                painter.galley(pos2(r.left() + 24.0, r.top() + 4.0), galley, MUTED());
                if let Some(pcs) = pcs {
                    let tip = "All your PCs in this window: the one that trains, the server, the laptop of the family.";
                    if pcs.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                        tabs_pcs::ask(ctx);
                    }
                }
                x += w + 6.0;
            }
            chips_end = x;
        }

        let y = cy;
        let mut x = rect.right() - 11.0;
        let mut next = |ui: &Ui, name: &str| -> (Rect, egui::Response) {
            let r = Rect::from_center_size(pos2(x, y), vec2(22.0, 20.0));
            let resp = named(ui.interact(r, Id::new(("title_button", name)), Sense::click()), name);
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(r, 5.0, HOVER());
            }
            x -= BUTTON_W;
            (r, resp)
        };
        let board = self.mode == Mode::Board;
        let (close_rect, close) = next(ui, "Close");
        let (max_rect, maximise) = next(ui, "Maximise");
        let (min_rect, minimise) = next(ui, "Minimise");
        let bar_or_full = with_bar.then(|| next(ui, if compact { "Full view" } else { "Bar mode" }));
        let (board_rect, board_btn) = next(ui, "Widget");
        let full_screen = with_full.then(|| next(ui, "Full screen"));
        let edit = editable.then(|| next(ui, "Edit layout"));
        let overlay = with_overlay.then(|| next(ui, "Overlay"));
        let (pin_rect, pin) = next(ui, "Always on top");
        let (gear_rect, gear) = next(ui, "Settings");
        let painter = ui.painter();
        let icon = stroke(1.5, if close.hovered() { RED } else { MUTED() });
        let c = close_rect.center();
        painter.line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], icon);
        painter.line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], icon);
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        painter.rect_stroke(Rect::from_center_size(max_rect.center(), vec2(9.0, 9.0)), 1.0, stroke(1.5, if maximized { accent() } else { MUTED() }), egui::StrokeKind::Middle);
        let m = min_rect.center();
        painter.line_segment([m + vec2(-4.0, 2.0), m + vec2(4.0, 2.0)], stroke(1.5, MUTED()));
        if let Some((at, _)) = &bar_or_full {
            let shape = if compact { vec2(9.0, 11.0) } else { vec2(12.0, 5.0) };
            painter.rect_stroke(Rect::from_center_size(at.center(), shape), 1.0, stroke(1.5, MUTED()), egui::StrokeKind::Middle);
        }
        // widget window: four tiles, filled while it is on
        let b = board_rect.center();
        let widget_on = self.settings().widget_visible;
        let bs = stroke(1.5, if widget_on || board { accent() } else { MUTED() });
        for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let tile = Rect::from_center_size(b + vec2(3.0 * sx, 3.0 * sy), vec2(4.5, 4.5));
            if widget_on {
                painter.rect_filled(tile, 0.5, accent());
            } else {
                painter.rect_stroke(tile, 0.5, bs, egui::StrokeKind::Middle);
            }
        }
        if let Some((at, _)) = &full_screen {
            let corner_stroke = stroke(1.5, if dashboard { accent() } else { MUTED() });
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let c = at.center() + vec2(5.0 * sx, 5.0 * sy);
                painter.line_segment([c, c + vec2(-3.0 * sx, 0.0)], corner_stroke);
                painter.line_segment([c, c + vec2(0.0, -3.0 * sy)], corner_stroke);
            }
        }
        // edit: pencil
        if let Some((edit_rect, _)) = &edit {
            let e = edit_rect.center();
            let es = stroke(2.0, if self.tab_state.board_edit { accent() } else { MUTED() });
            painter.line_segment([e + vec2(-4.0, 4.0), e + vec2(3.0, -3.0)], es);
            painter.line_segment([e + vec2(-5.0, 5.5), e + vec2(-3.0, 5.0)], stroke(1.5, es.color));
            painter.circle_filled(e + vec2(4.5, -4.5), 1.6, es.color);
        }
        // overlay: screen with an OSD box
        let on = self.settings().overlay_visible;
        if let Some((at, _)) = &overlay {
            let o = at.center();
            painter.rect_stroke(Rect::from_center_size(o, vec2(13.0, 10.0)), 1.5, stroke(1.5, if on { accent() } else { MUTED() }), egui::StrokeKind::Middle);
            painter.rect_filled(Rect::from_min_size(o + vec2(-4.5, -3.0), vec2(5.0, 3.0)), 0.5, if on { accent() } else { MUTED() });
        }
        let p = pin_rect.center();
        if self.settings().always_on_top {
            painter.circle_filled(p, 4.0, accent());
            painter.circle_stroke(p, 6.0, stroke(1.0, accent().gamma_multiply(0.5)));
        } else {
            painter.circle_stroke(p, 4.0, stroke(1.5, MUTED()));
        }
        // gear
        let g = gear_rect.center();
        painter.circle_stroke(g, 4.0, stroke(1.5, if self.tab == Tab::Settings || self.show_settings_window { accent() } else { MUTED() }));
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::TAU / 8.0;
            painter.line_segment([g + vec2(a.cos() * 5.0, a.sin() * 5.0), g + vec2(a.cos() * 7.0, a.sin() * 7.0)], stroke(1.5, MUTED()));
        }

        if close.clicked() {
            self.request_close(ctx);
        }
        if maximise.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        if minimise.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if let Some((_, button)) = bar_or_full {
            if button.clicked() {
                self.set_mode(ctx, if compact { Mode::Full } else { Mode::Bar }, chips);
            }
            button.on_hover_text(if compact { "Full view" } else { "Bar mode (overview strip only)" });
        }
        if board_btn.clicked() {
            self.toggle_widget();
            self.save_settings();
        }
        if let Some((_, button)) = full_screen {
            if button.clicked() {
                self.set_mode(ctx, if dashboard { Mode::Full } else { Mode::Dashboard }, chips);
            }
            button.on_hover_text(if dashboard { "Leave full screen (Esc)" } else { "Full-screen dashboard (F11)" });
        }
        if let Some((_, edit_btn)) = &edit {
            if edit_btn.clicked() {
                self.tab_state.board_edit = !self.tab_state.board_edit;
                self.tab_state.board_drag = None;
            }
            edit_btn.clone().on_hover_text(if self.tab_state.board_edit { "Finish editing the layout" } else { "Edit the layout: add, remove, drag and resize tiles" });
        }
        if let Some((_, button)) = overlay {
            if button.clicked() {
                self.toggle_overlay();
                self.save_settings();
            }
            button.on_hover_text(if on { "Hide the gaming overlay (Ctrl+Shift+O)" } else { "Show the gaming overlay window (Ctrl+Shift+O)" });
        }
        if pin.clicked() {
            self.tab_state.settings.always_on_top = !self.tab_state.settings.always_on_top;
        }
        if gear.clicked() {
            self.show_settings_window = !self.show_settings_window;
        }
        pin.on_hover_text(if self.settings().always_on_top { "Always on top: on" } else { "Always on top: off" });
        board_btn.on_hover_text(if widget_on { "The widget is on. Click to hide it" } else { "Widget window: show your own tile layout as a separate window (its pencil arranges it)" });
        maximise.on_hover_text(if maximized { "Restore" } else { "Maximise" });
        minimise.on_hover_text("Minimise");
        close.on_hover_text("Close");
        gear.on_hover_text("Settings (separate window)");
        if !compact {
            // clock left of the buttons, the full-screen hint under it
            let clock = chart::clock(snap.t_unix, self.utc_offset, true);
            let right = x - 10.0;
            if clock_fits {
                ui.painter().text(pos2(right, cy), Align2::RIGHT_CENTER, clock, FontId::proportional(15.0), TEXT());
            }
            if dashboard {
                let mut keys = "double-click a card to open it · F11 / Esc leave full screen · pencil = edit layout".to_owned();
                if sources::osd::AVAILABLE {
                    keys += " · Ctrl+Shift+O overlay";
                }
                // on a small screen the computer's own chips come first
                let room = right - chips_end - 12.0;
                if room >= 150.0 {
                    let (keys, font) = widgets::fit_text(ui.painter(), &keys, 9.5, 9.0, room, DIM());
                    ui.painter().text(pos2(right, rect.top() + 42.0), Align2::RIGHT_CENTER, keys, font, DIM());
                }
            }
            response.on_hover_text("Drag to move");
        }
    }

    /// The row of tabs; in full screen it starts with the dashboard grid.
    fn tab_strip(&mut self, ui: &mut Ui, full_screen: bool) {
        let (alerts, training) = match engine::get() {
            Some(s) => (
                s.alerts.lock().map(|a| a.unseen).unwrap_or(0),
                s.training.lock().map(|t| t.active.iter().any(|r| !r.idle())).unwrap_or(false),
            ),
            None => (0, false),
        };
        let watched = privacy::in_use();
        let results = self.tab_state.bench_hub.lock().map(|hub| hub.marks.unseen()).unwrap_or(0);
        let shown = if full_screen { self.dash_tab } else { Some(self.tab) };
        let mut items = Vec::with_capacity(Tab::shown().len() + 1);
        if full_screen {
            items.push(strip::Item {
                icon: icons::Icon::Home,
                label: "Dashboard",
                hint: "Every reading at a glance, in your own layout. Esc comes back here.",
                selected: shown.is_none(),
                count: 0,
                color: AMBER,
                live: false,
                group: false,
            });
        }
        for tab in Tab::shown() {
            items.push(strip::Item {
                icon: tab_icon(*tab),
                label: tab.label(),
                hint: tab.hint(),
                selected: shown == Some(*tab),
                count: match tab {
                    Tab::Alerts => alerts,
                    Tab::Bench => results,
                    _ => 0,
                },
                color: if *tab == Tab::Bench { GREEN } else { AMBER },
                live: *tab == Tab::Training && training || *tab == Tab::Privacy && watched,
                group: full_screen && *tab == Tab::Overview || tab.starts_group(),
            });
        }
        let Some(index) = strip::show(ui, &items) else { return };
        let tab = index.checked_sub(full_screen as usize).and_then(|i| Tab::shown().get(i).copied());
        if full_screen {
            self.dash_tab = tab;
        } else if let Some(tab) = tab {
            self.tab = tab;
        }
    }

    /// Bottom-right resize handle.
    fn resize_grip(&self, ui: &mut Ui, ctx: &egui::Context, grip: Rect) {
        let grip_resp = ui.interact(grip, Id::new("resize_grip"), Sense::drag());
        if grip_resp.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(ResizeDirection::SouthEast));
        }
        grip_resp.on_hover_cursor(CursorIcon::ResizeNwSe);
        let painter = ui.painter();
        for i in 0..3 {
            let off = 4.0 * i as f32;
            painter.line_segment(
                [pos2(grip.right() - off, grip.bottom() - 11.0 + off), pos2(grip.right() - 11.0 + off, grip.bottom() - off)],
                stroke(1.0, DIM()),
            );
        }
    }

    fn is_filmed(&self) -> bool {
        #[cfg(feature = "samples")]
        return self.recorder.is_some();
        #[cfg(not(feature = "samples"))]
        false
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "samples")]
        if let Some(recorder) = &mut self.recorder {
            recorder.work(ctx);
        }
        let Some(path) = self.screenshot.clone() else {
            return;
        };
        let now = !self.screenshot_requested && self.started.elapsed() >= self.screenshot_delay;
        layoutlog::end_frame(ctx, now);
        if now {
            self.screenshot_requested = true;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                // the pictures of a film carry a mark
                Event::Screenshot { image, user_data, .. } if user_data.data.is_none() => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            if let Err(err) = save_png(&image, &path) {
                eprintln!("could not save screenshot: {err}");
            }
            self.closing = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}

fn save_png(image: &ColorImage, path: &std::path::Path) -> Result<(), String> {
    let [w, h] = image.size;
    let mut bytes = Vec::with_capacity(w * h * 4);
    for px in &image.pixels {
        bytes.extend_from_slice(&px.to_srgba_unmultiplied());
    }
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
}

fn tab_icon(tab: Tab) -> icons::Icon {
    match tab {
        Tab::Overview => icons::Icon::Grid,
        Tab::Diagnostics => icons::Icon::Search,
        Tab::Fps => icons::Icon::Fps,
        Tab::Gpu => icons::Icon::Card,
        Tab::Cpu => icons::Icon::Chip,
        Tab::Memory => icons::Icon::Ram,
        Tab::Storage => icons::Icon::Disk,
        Tab::Clean => icons::Icon::Clean,
        Tab::Optimize => icons::Icon::Bolt,
        Tab::Network => icons::Icon::Globe,
        Tab::Power => icons::Icon::Battery,
        Tab::Processes => icons::Icon::List,
        Tab::History => icons::Icon::Chart,
        Tab::Screen => icons::Icon::Clock,
        Tab::Data => icons::Icon::Data,
        Tab::Bench => icons::Icon::Gauge,
        Tab::Training => icons::Icon::Brain,
        Tab::Alerts => icons::Icon::Bell,
        Tab::Reliability => icons::Icon::Shield,
        Tab::Windows => icons::Icon::Windows,
        Tab::Privacy => icons::Icon::Eye,
        Tab::Control => icons::Icon::Power,
        Tab::System => icons::Icon::Gear,
        Tab::Raw => icons::Icon::Doc,
        Tab::Settings => icons::Icon::Sliders,
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let bg = BG();
        [bg.r() as f32 / 255.0, bg.g() as f32 / 255.0, bg.b() as f32 / 255.0, 1.0]
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(script) = &mut self.test_input {
            script.play(ctx, raw);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(services) = engine::get() {
            services.save_all();
        }
        self.remember_window();
        self.save_settings();
        limits::finish();
        batteryrest::finish();
        sources::command::wake(true);
        #[cfg(windows)]
        {
            optimize::finish();
            sources::command::show_all_again();
        }
        profiles::put_back(&self.tab_state.settings, true);
        if engine::get().is_some_and(|s| s.persist) {
            // it goes on alone and shows an icon of its own
            sources::keeper::send(sources::keeper::Order::Pulse { there: false, keys: self.tab_state.settings.charge_keys });
        }
        sources::etw::stop_stale_session();
        tray::remove();
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // the widget has a pace of its own, also when the main window itself is the widget or the bar
        let small = matches!(self.mode, Mode::Board | Mode::Bar);
        theme::set_own_pace(small.then_some(self.tab_state.settings.widget_fps));
        // cap on the redraw rate (vsync is off): while the pointer is over the window or
        // input arrives, up to 40 fps so it feels immediate; otherwise exactly the
        // animation rate - egui's "a widget moved, draw again" frames then merge into the
        // next animation frame instead of doubling the work
        {
            let busy = self.tab_state.bench_hub.lock().map(|b| b.running).unwrap_or(false);
            let min_frame = Duration::from_millis(if self.reveal > 0 {
                10
            } else if busy || self.in_use(ctx) || self.is_filmed() {
                25
            } else if self.tab_state.settings.widget_visible {
                // the widget is drawn by this same thread and must not wait for the main window
                12
            } else {
                theme::anim_period_ms(ctx).unwrap_or(250).max(25)
            });
            let elapsed = self.last_frame.elapsed();
            if elapsed < min_frame {
                std::thread::sleep(min_frame - elapsed);
            }
            self.last_frame = Instant::now();
        }
        // GPU_WIDGET_TIMING=1: frame statistics next to the sampler's stage times
        if std::env::var_os("GPU_WIDGET_TIMING").is_some() {
            let frame_cpu = frame.info().cpu_usage.unwrap_or(0.0) * 1000.0;
            let now = ctx.input(|i| i.time);
            let stats = ctx.data_mut(|d| {
                let mut s: (u32, f32, f32, f64) = d.get_temp(Id::new("frame_stats")).unwrap_or((0, 0.0, 0.0, now));
                s.0 += 1;
                s.1 += frame_cpu;
                s.2 = s.2.max(frame_cpu);
                let out = if now - s.3 >= 5.0 { Some((s.0, s.1 / s.0.max(1) as f32, s.2, now - s.3)) } else { None };
                if out.is_some() {
                    s = (0, 0.0, 0.0, now);
                }
                d.insert_temp(Id::new("frame_stats"), s);
                out
            });
            // who asked for this frame (file:line of the request), counted over the window
            let causes: Vec<String> = ctx.repaint_causes().iter().map(|c| format!("{}:{}", c.file, c.line)).collect();
            ctx.data_mut(|d| {
                let mut counts: Vec<(String, u32)> = d.get_temp(Id::new("frame_causes")).unwrap_or_default();
                for c in causes {
                    match counts.iter_mut().find(|(k, _)| *k == c) {
                        Some(e) => e.1 += 1,
                        None => counts.push((c, 1)),
                    }
                }
                d.insert_temp(Id::new("frame_causes"), counts);
            });
            let pass_nr = ctx.cumulative_pass_nr();
            let discard_reasons: Vec<String> = ctx.output(|o| o.request_discard_reasons.iter().map(|c| format!("{}:{}", c.file, c.line)).collect());
            if !discard_reasons.is_empty() {
                ctx.data_mut(|d| {
                    let mut counts: Vec<(String, u32)> = d.get_temp(Id::new("frame_causes")).unwrap_or_default();
                    for c in discard_reasons {
                        let key = format!("discard@{c}");
                        match counts.iter_mut().find(|(k, _)| *k == key) {
                            Some(e) => e.1 += 1,
                            None => counts.push((key, 1)),
                        }
                    }
                    d.insert_temp(Id::new("frame_causes"), counts);
                });
            }
            if let Some((frames, avg_ms, max_ms, secs)) = stats {
                let passes = ctx.data_mut(|d| {
                    let last: u64 = d.get_temp(Id::new("frame_pass_nr")).unwrap_or(pass_nr);
                    d.insert_temp(Id::new("frame_pass_nr"), pass_nr);
                    pass_nr - last
                });
                let _ = passes;
                let counts: Vec<(String, u32)> = ctx.data_mut(|d| {
                    let c: Vec<(String, u32)> = d.get_temp(Id::new("frame_causes")).unwrap_or_default();
                    d.insert_temp(Id::new("frame_causes"), Vec::<(String, u32)>::new());
                    c
                });
                let mut counts = counts;
                counts.sort_by(|a, b| b.1.cmp(&a.1));
                let top: Vec<String> = counts.iter().take(6).map(|(k, n)| format!("{k}={n}")).collect();
                let line = format!("ui frames {frames} (passes {passes}) in {secs:.1} s = {:.1} fps, cpu per frame avg {avg_ms:.2} ms max {max_ms:.2} ms; causes {}\n", frames as f64 / secs, top.join(" "));
                let _ = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("gpu-widget-timing.log")).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
            }
        }
        let minimized = self.hidden || ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.apply_settings(ctx);
        self.set_pace(ctx, minimized);

        let (snap, info, error, status, utc_offset, history_slots) = {
            let shared = self.sampler.shared.lock().unwrap();
            (
                Arc::clone(&shared.latest),
                Arc::clone(&shared.info),
                shared.error.clone(),
                shared.status.clone(),
                shared.utc_offset,
                shared.history.slot_count(),
            )
        };
        self.utc_offset = utc_offset;
        let chips = tabs::chip_count(&snap, self.settings());
        self.last_chip_count = chips;
        self.settle_window(ctx);

        // global hotkey: overlay on / off, even while minimised
        if self.hotkey.swap(false, Ordering::Relaxed) {
            self.toggle_overlay();
            self.save_settings();
        }
        self.run_commands(ctx, chips);
        tabs_check::rest(ctx, &mut self.tab_state);
        self.look_after_the_keeper(ctx, &snap, &info, minimized);
        self.look_after_updates(ctx, minimized);
        // the overlay and the widget are their own windows and keep running while this one is minimised
        self.overlay_window();
        self.widget_window(ctx);

        // close requests (title-bar X, Alt+F4, taskbar) ask what should stay behind
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            if self.hidden {
                // nobody can answer a question of a window that is not there
                self.closing = true;
                self.save_settings();
            } else {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.request_close(ctx);
            }
        }
        if !minimized {
            self.place_on_screen(ctx, chips);
        }

        let shared: Arc<Mutex<Shared>> = Arc::clone(&self.sampler.shared);
        let want_fps = Arc::clone(&self.sampler.want_fps);
        let args = self.args.clone();
        let user = engine::settings();
        let monitor = self.monitor(ctx).unwrap_or(vec2(1920.0, 1080.0));
        let fit_tabs = self.mode == Mode::Dashboard || (ctx.input(|i| i.viewport().maximized.unwrap_or(false)) && monitor.x >= 900.0);
        let tab_ctx = tabs::TabCtx {
            snap: &snap,
            info: &info,
            shared: &shared,
            utc_offset,
            interval_ms: self.sampler.interval(),
            want_fps: &want_fps,
            elevated: self.elevated,
            args: &args,
            settings: &user,
            monitor,
            fit: fit_tabs,
        };
        if self.settings().widget_visible {
            tabs_diagnosis::refresh_findings(&tab_ctx, &mut self.tab_state);
        }
        self.side_windows(ctx, &tab_ctx);
        worldmap::rest(&mut self.tab_state, snap.t_unix);
        // for pictures: questions stand inside the window, not in windows of their own
        #[cfg(feature = "samples")]
        if std::env::var_os("PULSE_EMBED").is_some() {
            ctx.set_embed_viewports(true);
        }
        #[cfg(feature = "samples")]
        tile_art::gallery::show(ctx);
        self.finish_question(ctx);
        self.plan_question(ctx);
        if minimized {
            self.handle_actions(ctx, chips);
            self.autosave();
            return;
        }

        let asking = self.close_dialog;
        self.close_question(ctx);
        // keyboard
        if !asking && ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            let mode = if self.mode == Mode::Dashboard { Mode::Full } else { Mode::Dashboard };
            self.set_mode(ctx, mode, chips);
        }
        if !zoom::escape(ctx) && !asking && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.tab_state.board_edit {
                self.tab_state.board_edit = false;
                self.tab_state.board_drag = None;
            } else if self.dash_tab.is_some() {
                self.dash_tab = None;
            } else if self.mode == Mode::Dashboard {
                self.set_mode(ctx, Mode::Full, chips);
            }
        }

        let frame = egui::Frame::new().fill(BG()).inner_margin(egui::Margin::symmetric(10, 8));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            self.title_bar(ui, ctx, &info, &snap, chips);
            zoom::keep_free(ctx, ui.cursor().top());
            if let Some(err) = error {
                card(ui, |ui| {
                    ui.label(RichText::new("Monitoring unavailable").size(14.0).color(RED));
                    ui.label(RichText::new(err).size(11.5).color(MUTED()));
                });
                return;
            }
            if snap.seq == 0 && self.mode != Mode::Bar {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    // a small painted arc instead of egui's spinner (that one redraws at full speed)
                    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    let t = ui.input(|i| i.time) as f32;
                    let pts: Vec<Pos2> = (0..=24).map(|i| rect.center() + 9.0 * egui::Vec2::angled(t * 4.0 + i as f32 * 0.17)).collect();
                    ui.painter().add(egui::Shape::line(pts, stroke(2.5, accent())));
                    theme::anim_tick(ctx);
                    ui.label(RichText::new(status).color(MUTED()));
                });
                return;
            }
            // only this window can be photographed, so a picture of the settings is drawn into it
            if self.screenshot.is_some() && self.show_settings_window {
                shell::side_body(ui, &tab_ctx, &mut self.tab_state, true);
                return;
            }
            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            // maximised (also by Windows' own title double-click) = the full dashboard grid, in every mode
            let use_dashboard = self.mode == Mode::Dashboard || (maximized && ui.available_width() >= 900.0);
            if self.mode == Mode::Full && use_dashboard != self.was_large {
                // the page that is open stays open; only the overview grows to the dashboard
                if !use_dashboard {
                    self.tab = self.dash_tab.take().unwrap_or(self.tab);
                } else if self.dash_tab.is_none() && self.tab != Tab::Overview {
                    self.dash_tab = Some(self.tab);
                }
            }
            self.was_large = use_dashboard;
            match self.mode {
                Mode::Bar if !use_dashboard => {
                    tabs_diagnosis::refresh_findings(&tab_ctx, &mut self.tab_state);
                    let body = Rect::from_min_size(ui.cursor().min + vec2(0.0, 2.0), vec2(ui.available_width(), (ui.available_height() - 2.0).max(40.0)));
                    let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
                    let findings = self.tab_state.findings.clone();
                    let extent = board::show(&mut body_ui, body, BoardKind::Bar, &tab_ctx, &mut self.tab_state, &findings);
                    self.bar_wanted = Some(extent.window(ctx.screen_rect().size(), body.size()));
                    ui.allocate_rect(body, Sense::hover());
                    self.resize_grip(ui, ctx, Rect::from_min_size(pos2(body.right() - 14.0, body.bottom() - 14.0), vec2(14.0, 14.0)));
                }
                Mode::Board if !use_dashboard => {
                    tabs_diagnosis::refresh_findings(&tab_ctx, &mut self.tab_state);
                    let footer_height = 18.0;
                    let body_h = (ui.available_height() - footer_height - 4.0).max(60.0);
                    let body = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), body_h));
                    let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
                    let findings = self.tab_state.findings.clone();
                    board::show(&mut body_ui, body, BoardKind::Widget, &tab_ctx, &mut self.tab_state, &findings);
                    ui.allocate_rect(body, Sense::hover());
                    self.footer(ui, ctx, &snap, history_slots);
                }
                _ if use_dashboard => {
                    tabs_diagnosis::refresh_findings(&tab_ctx, &mut self.tab_state);
                    // the grid, or any detail tab at full size
                    self.tab_strip(ui, true);
                    ui.add_space(2.0);
                    let footer_height = 18.0;
                    let body_h = (ui.available_height() - footer_height - 4.0).max(100.0);
                    match self.dash_tab {
                        None => {
                            let body = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), body_h));
                            let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
                            let findings = self.tab_state.findings.clone();
                            board::show(&mut body_ui, body, BoardKind::Dashboard, &tab_ctx, &mut self.tab_state, &findings);
                            ui.allocate_rect(body, Sense::hover());
                        }
                        Some(Tab::Settings) => {
                            egui::ScrollArea::vertical().id_salt("dash_settings").auto_shrink([false, false]).max_height(body_h).show(ui, |ui| {
                                tabs::show_tab(ui, Tab::Settings, &tab_ctx, &mut self.tab_state);
                            });
                        }
                        Some(tab) => {
                            // the body is a fixed rectangle: card flows fill it and only a card
                            // with more content than its slot scrolls, inside the card
                            let body = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), body_h));
                            let mut body_ui = ui.new_child(egui::UiBuilder::new().id_salt(("dash_body", tab.key())).max_rect(body).layout(Layout::top_down(Align::Min)));
                            body_ui.set_clip_rect(ui.clip_rect().intersect(body));
                            tabs::show_tab(&mut body_ui, tab, &tab_ctx, &mut self.tab_state);
                            ui.allocate_rect(body, Sense::hover());
                        }
                    }
                    self.footer(ui, ctx, &snap, history_slots);
                }
                _ => {
                    tabs::overview_bar(ui, &tab_ctx, &mut self.tab_state);
                    ui.add_space(2.0);
                    self.tab_strip(ui, false);
                    ui.add_space(2.0);
                    let footer_height = 20.0;
                    let scroll_height = (ui.available_height() - footer_height - 6.0).max(50.0);
                    egui::ScrollArea::vertical()
                        .id_salt(self.tab.key())
                        .auto_shrink([false, false])
                        .max_height(scroll_height)
                        .show(ui, |ui| {
                            tabs::show_tab(ui, self.tab, &tab_ctx, &mut self.tab_state);
                        });
                    ui.add_space(2.0);
                    self.footer(ui, ctx, &snap, history_slots);
                }
            }
        });

        self.pages_above(ctx, &tab_ctx);
        let mut page = std::mem::take(&mut self.tab_state.limits);
        if matches!(self.mode, Mode::Board | Mode::Bar) {
            page.leave(ctx.viewport_id());
        }
        page.show(ctx, &tab_ctx, &mut self.tab_state);
        self.tab_state.limits = page;
        tabs_leaks::show(ctx, &tab_ctx, &mut self.tab_state);
        tabs_tune::show(ctx, &tab_ctx, &mut self.tab_state);
        self.update.show(ctx, &mut self.tab_state.settings);
        zoom::finish(ctx);
        self.handle_actions(ctx, chips);
        self.fit_bar(ctx);
        if let Some(rect) = ctx.input(|i| i.viewport().outer_rect) {
            if rect.min.x > -10_000.0 && rect.min.y > -10_000.0 {
                self.last_outer = Some(rect);
            }
        }
        if matches!(self.mode, Mode::Board | Mode::Bar) && self.placed && self.mode_since.elapsed() > Duration::from_secs(1) {
            if let Some(inner) = ctx.input(|i| i.viewport().inner_rect) {
                if inner.width() > 100.0 && inner.height() > 40.0 {
                    let st = &mut self.tab_state.settings;
                    if self.mode == Mode::Board {
                        st.board_w = inner.width();
                        st.board_h = inner.height();
                    } else {
                        st.bar_w = inner.width();
                        st.bar_h = inner.height();
                    }
                }
            }
        }
        self.autosave();
        self.handle_screenshot(ctx);
    }
}

