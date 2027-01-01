//! User settings: typed view over the key=value store, with defaults.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const CHIP_KEYS: &[(&str, &str)] = &[
    ("cpu", "CPU"),
    ("memory", "Memory"),
    ("gpu", "GPU (every adapter)"),
    ("fps", "FPS"),
    ("power", "Power / battery"),
    ("disk", "Disk"),
    ("network", "Network"),
    ("data", "Data used today and this month"),
];
/// This one is there when somebody wants it.
const CHIP_OFF: &str = "data";

pub const OVERLAY_ITEMS: &[(&str, &str)] = &[
    ("fps", "FPS + frame time"),
    ("lows", "1 % and 0.1 % low"),
    ("gpu", "GPU load · temp · power"),
    ("vram", "VRAM"),
    ("cpu", "CPU load · GHz · temp"),
    ("ram", "RAM"),
    ("net", "Network"),
    ("ping", "Ping · packet loss"),
    ("clock", "Clock"),
];

/// Overlay anchors, 3×3 like a screen: index = row * 3 + column.
pub const ANCHORS: &[&str] = &["top-left", "top", "top-right", "left", "centre", "right", "bottom-left", "bottom", "bottom-right"];

/// The accent colour in effect: a preset, or the custom colour when the index points past them.
pub fn accent_rgb_of(s: &UserSettings) -> [u8; 3] {
    ACCENTS.get(s.accent).map(|(_, rgb)| *rgb).unwrap_or(s.accent_rgb)
}

pub const ACCENTS: &[(&str, [u8; 3])] = &[
    ("NVIDIA green", [118, 185, 0]),
    ("Cyan", [40, 191, 214]),
    ("Electric blue", [88, 166, 255]),
    ("Violet", [124, 92, 255]),
    ("Phoenix orange", [243, 120, 44]),
    ("Amber", [227, 179, 65]),
    ("Magenta", [255, 123, 178]),
    ("Teal", [46, 196, 160]),
];

/// Diagnosis thresholds: every rule that has a number reads it from here.
#[derive(Clone, Debug, PartialEq)]
pub struct Thresholds {
    pub gpu_hot_c: f32,
    pub gpu_vram_warn_pct: f32,
    pub gpu_starved_util_pct: f32,
    pub cpu_hot_c: f32,
    pub cpu_saturated_pct: f32,
    pub cpu_irq_dpc_pct: f32,
    pub mem_warn_pct: f32,
    pub commit_warn_pct: f32,
    pub hard_faults_ps: f32,
    pub leak_mb_per_10min: f32,
    pub disk_latency_ms: f32,
    pub volume_free_warn_pct: f32,
    pub ssd_wear_warn_pct: f32,
    pub battery_health_warn_pct: f32,
    /// Late frames within a minute.
    pub fps_stutters: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            gpu_hot_c: 85.0,
            gpu_vram_warn_pct: 90.0,
            gpu_starved_util_pct: 40.0,
            cpu_hot_c: 88.0,
            cpu_saturated_pct: 95.0,
            cpu_irq_dpc_pct: 10.0,
            mem_warn_pct: 92.0,
            commit_warn_pct: 90.0,
            hard_faults_ps: 200.0,
            leak_mb_per_10min: 512.0,
            disk_latency_ms: 30.0,
            volume_free_warn_pct: 10.0,
            ssd_wear_warn_pct: 90.0,
            battery_health_warn_pct: 60.0,
            fps_stutters: 10,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserSettings {
    pub interval_ms: u64,
    pub always_on_top: bool,
    pub animations: bool,
    /// Frames per second of the continuous animations (10 … 60).
    pub anim_fps: u32,
    pub ui_scale: f32,
    pub accent: usize,
    /// Custom accent (any colour from the picker); used when `accent` points past the presets.
    pub accent_rgb: [u8; 3],
    /// What the close button does: "ask" | "close" | "tray" (hide, only the tray icon stays)
    /// | "widget" (keep the widget running, lean sampling).
    pub close_action: String,
    /// Widget / board window look: custom background colour and opacity (0.2 … 1).
    pub widget_bg_custom: bool,
    pub widget_bg: [u8; 3],
    pub widget_opacity: f32,
    /// Pictures per second of the widget, the board and the bar.
    pub widget_fps: u32,
    /// "dark" | "light" | "system"
    pub theme: String,
    pub texture: bool,
    pub show_3d: bool,
    pub show_flow: bool,
    pub fahrenheit: bool,
    pub bits_per_second: bool,
    pub chips: Vec<String>,
    pub top_n: usize,
    /// 0..9, see [`ANCHORS`].
    pub overlay_anchor: usize,
    /// Pixel offset from the anchor (positive = towards the screen centre).
    pub overlay_dx: f32,
    pub overlay_dy: f32,
    /// Position the user dragged the overlay to (screen pixels); overrides the anchor.
    pub overlay_custom: Option<(f32, f32)>,
    pub overlay_visible: bool,
    /// The widget window (own tile layout) is shown.
    pub widget_visible: bool,
    pub widget_on_top: bool,
    pub overlay_items: Vec<String>,
    pub overlay_scale: f32,
    pub overlay_opacity: f32,
    pub overlay_click_through: bool,
    /// One line for each watched program instead of the main one only.
    pub overlay_all_fps: bool,
    /// Ticks taken from programs so that the overlay shows over them, as `fullscreen::untick` answers.
    pub fullscreen_undo: String,
    /// Tile layouts ("kind:x:y:w:h,…"); empty = built-in default.
    pub board_widget: String,
    pub board_dash: String,
    pub board_bar: String,
    /// Card columns of the widget tabs: 0 = automatic from the width, 1..4 = locked.
    pub overview_columns: usize,
    pub bar_w: f32,
    pub bar_h: f32,
    /// Cell pitch of the board window in points.
    pub board_cell: f32,
    pub board_w: f32,
    pub board_h: f32,
    pub fps_capture: bool,
    /// Program whose FPS the tile, the card and the overlay show ("" = the game in front).
    pub fps_app: String,
    pub save_history: bool,
    /// ICMP link-quality probe (1 echo/s): on/off and internet target (IP or host name).
    pub ping_enabled: bool,
    pub ping_target: String,
    /// Benchmark settings: π seconds per run, seconds per GPU test, storage file MB,
    /// Internet test seconds and streams, worker threads (0 = every logical processor).
    pub bench_pi_seconds: u64,
    pub bench_gpu_seconds: f32,
    /// The scene opens large by itself while a processor or graphics test runs.
    pub bench_show: bool,
    pub bench_file_mb: u64,
    pub bench_net_seconds: u64,
    pub bench_down_streams: usize,
    pub bench_up_streams: usize,
    pub bench_threads: usize,
    pub bench_volume: String,
    /// Benchmark tests switched off (comma-separated `Test::key`s); empty = everything runs.
    pub bench_skip: String,
    /// Network adapter the network benchmarks bind to ("" = Windows' own route).
    pub bench_adapter: String,
    pub start_mode: String,
    pub remember_position: bool,

    /// Icon in the notification area and the number drawn in it:
    /// "gpu" | "cpu" | "temp" | "vram" | "ram" | "logo".
    pub tray_icon: bool,
    pub tray_value: String,
    /// The one-time note "Pulse keeps running next to the clock" was shown.
    pub tray_hint: bool,
    /// Ask Windows for administrator rights at every start.
    pub start_admin: bool,

    /// Training tracker: record GPU jobs on their own; a job counts from this GPU load on.
    pub train_track: bool,
    pub train_min_load: f32,
    /// Price of one kWh and its currency sign, for the cost of a run.
    pub energy_price: f32,
    pub currency: String,
    /// "off" | "training" (only while a job runs) | "always"
    pub keep_awake: String,
    /// GPU jobs stand still on battery (`batteryrest`): 0 = never, 100 = at once, else from this charge
    /// down; and the names of other programs that do the same.
    pub rest_below: u32,
    pub rest_programs: Vec<String>,
    /// What happens when training is over: "none" | "sleep" | "hibernate" | "shutdown".
    pub after_finish: String,
    /// Keep the choice for every following run (off = one time).
    pub after_finish_every: bool,
    /// Minutes without a new GPU job before the countdown starts.
    pub after_finish_wait: u32,
    /// Look for progress in the terminal window and the log files of the job.
    pub train_log_auto: bool,
    /// Log file picked by the user ("" = find it).
    pub train_log_path: String,

    /// Alert rules that are switched on (see `alerts::RULES`) and their limits.
    pub alert_rules: Vec<String>,
    pub alert_notify: bool,
    /// "chime" | "bell" | "alarm" | "off"
    pub alert_sound: String,
    pub alert_volume: f32,
    pub alert_vram_pct: f32,
    pub alert_gpu_c: f32,
    pub alert_cpu_c: f32,
    pub alert_ram_pct: f32,
    pub alert_disk_gb: f32,
    pub alert_net_secs: f32,
    pub alert_stall_min: f32,
    /// Hours without sound (from, to); equal = never quiet.
    pub alert_quiet_from: u32,
    pub alert_quiet_to: u32,
    pub ntfy_on: bool,
    pub ntfy_server: String,
    pub ntfy_topic: String,
    pub telegram_on: bool,
    pub telegram_token: String,
    pub telegram_chat: String,
    pub discord_on: bool,
    pub discord_url: String,

    /// How much data was used (`datause`): whether that is kept, and for how many days.
    pub data_on: bool,
    pub data_days: u32,
    /// The limit of the user in gigabytes (0 = none), for every "month" | "30days" | "week" | "day", and a
    /// day on which such a period began.
    pub data_plan_gb: f32,
    pub data_plan_every: String,
    pub data_plan_from: i64,
    /// The networks that count (none = all), and whether only what comes down does.
    pub data_plan_nets: Vec<String>,
    pub data_plan_down: bool,
    /// Where the programs send data (`trail`): whether that is written down, for how many days, and whether
    /// the files they read are, too.
    pub trail_on: bool,
    pub trail_days: u32,
    pub trail_files: bool,

    /// Active profile ("" = none), automatic switching, the three definitions and what
    /// was set before a profile was switched on (see `profiles`).
    pub profile: String,
    pub profile_auto: bool,
    pub profile_training: String,
    pub profile_gaming: String,
    pub profile_quiet: String,
    pub profile_restore: String,

    /// Ten-minute averages kept for this many days.
    pub long_history: bool,
    pub long_history_days: u32,
    /// The graphs of the History tab, by metric key.
    pub history_graphs: Vec<String>,

    /// Scheduled cleaning: "off" | "daily" | "weekly" | "monthly", hour of day and kinds.
    pub clean_schedule: String,
    pub clean_hour: u32,
    pub clean_kinds: Vec<String>,
    pub clean_in_training: bool,
    /// When it was switched on, or changed last (unix time).
    pub clean_since: f64,
    /// Limits of programs that are remembered, as `limits::text` writes them.
    pub program_limits: String,

    /// Shutting down by plan (see `offtimer`): whether there is a plan, what is done
    /// ("shutdown" | "restart" | "sleep" | "hibernate"), and when: "in" some minutes, "at" a minute of
    /// the day, when a "program" ends, a "download" is through, or the PC is "idle".
    pub off_on: bool,
    pub off_action: String,
    pub off_when: String,
    pub off_minutes: u32,
    pub off_at: u32,
    /// Weekdays, Monday is the lowest bit; 0 = only once.
    pub off_days: u8,
    pub off_program: String,
    /// The download is through below this many KB/s for `off_quiet` minutes.
    pub off_speed: u32,
    pub off_quiet: u32,
    /// Minutes without mouse and keyboard.
    pub off_idle: u32,
    /// The plans that do not go by the clock: every time instead of once.
    pub off_every: bool,
    /// Also ends programs with unsaved work.
    pub off_force: bool,
    /// When the plan was made (unix time).
    pub off_from: f64,

    /// Charge the battery up to `charge_limit` percent and not again until below `charge_resume`.
    pub charge_on: bool,
    pub charge_limit: u8,
    pub charge_resume: u8,
    /// The laptop on which the limit has worked, and the ones whose firmware refused the limit or the fans.
    pub charge_known: String,
    pub charge_refused: String,
    pub fans_refused: String,
    pub clocks_refused: String,
    /// This PC shows itself to the other PCs of the user, with this code, at this port.
    pub share_on: bool,
    pub share_code: String,
    pub share_port: u16,
    /// Also from anywhere (`afar`), and the server with the mailbox in which the two find each other.
    pub share_far: bool,
    pub far_server: String,
    /// The other PCs that are shown here (`peers`).
    pub peers: String,
    /// The small battery next to the clock, the keys that switch the limit, and the program file for
    /// which Windows was asked once to keep that icon in sight.
    pub charge_icon: bool,
    pub charge_keys: bool,
    pub charge_icon_placed: String,

    /// Screen time: count it, also for websites; minutes without a touch before nobody is there;
    /// days that are kept; programs and websites that are left out; minutes a day and minutes in a
    /// row after which to remind (0 = never).
    pub screen_on: bool,
    pub screen_sites: bool,
    pub screen_idle_min: u32,
    pub screen_days: u32,
    pub screen_not: Vec<String>,
    pub screen_goal_min: u32,
    pub screen_break_min: u32,

    /// Write down which program uses camera and microphone; check the signatures of the
    /// programs that run; and the programs the user knows and does not want to hear about.
    pub privacy_on: bool,
    pub signatures_on: bool,
    pub known_programs: Vec<String>,

    /// Look once a day whether something is broken in Windows.
    pub windows_on: bool,

    /// Take memory back from programs at rest when more than this share of it is in use.
    pub room_auto: bool,
    pub room_from: f32,
    /// Programs in the background step back while the processor is busier than this, and also run at
    /// low clocks when that is wanted.
    pub step_on: bool,
    pub step_from: f32,
    pub step_saving: bool,
    /// Programs that both leave alone.
    pub optimize_never: Vec<String>,

    /// Keep a record of every game session, and the programs that are left out.
    pub fps_log: bool,
    pub fps_not: Vec<String>,

    /// Where this PC stands on the world map, "52.52,13.40"; empty = going by its time zone.
    pub map_home: String,

    /// Ask GitHub once a day for a new version, and the version the user does not want.
    pub update_check: bool,
    pub update_skip: String,

    /// Write the health report once a week.
    pub weekly_report: bool,

    pub thresholds: Thresholds,
}

/// Longest text a one-line setting may have, and never a line break: the store is one
/// `key=value` per line.
fn one_line(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(2048).collect::<String>().trim().to_owned()
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            interval_ms: 1000,
            always_on_top: false,
            animations: true,
            anim_fps: 12,
            ui_scale: 1.0,
            accent: 0,
            accent_rgb: [118, 185, 0],
            close_action: "ask".to_owned(),
            widget_bg_custom: false,
            widget_bg: [9, 11, 17],
            widget_opacity: 1.0,
            widget_fps: 30,
            theme: "dark".to_owned(),
            texture: true,
            show_3d: true,
            show_flow: true,
            fahrenheit: false,
            bits_per_second: true,
            chips: CHIP_KEYS.iter().filter(|(k, _)| *k != CHIP_OFF).map(|(k, _)| (*k).to_owned()).collect(),
            top_n: 6,
            overlay_anchor: 0,
            overlay_dx: 12.0,
            overlay_dy: 12.0,
            overlay_custom: None,
            overlay_visible: false,
            widget_visible: false,
            widget_on_top: true,
            overlay_items: vec!["fps".into(), "gpu".into(), "vram".into(), "cpu".into(), "ram".into()],
            overlay_scale: 1.0,
            overlay_opacity: 0.85,
            overlay_click_through: true,
            overlay_all_fps: true,
            fullscreen_undo: String::new(),
            board_widget: String::new(),
            board_dash: String::new(),
            board_bar: String::new(),
            overview_columns: 0,
            bar_w: 0.0,
            bar_h: 0.0,
            board_cell: 80.0,
            board_w: 980.0,
            board_h: 800.0,
            fps_capture: false,
            fps_app: String::new(),
            save_history: true,
            ping_enabled: true,
            ping_target: "1.1.1.1".to_owned(),
            bench_pi_seconds: 30,
            bench_gpu_seconds: 2.5,
            bench_show: true,
            bench_file_mb: 50,
            bench_net_seconds: 8,
            bench_down_streams: 4,
            bench_up_streams: 2,
            bench_threads: 0,
            bench_volume: String::new(),
            bench_skip: String::new(),
            bench_adapter: String::new(),
            start_mode: "full".to_owned(),
            remember_position: true,
            tray_icon: true,
            tray_value: "gpu".to_owned(),
            tray_hint: false,
            start_admin: false,
            train_track: true,
            train_min_load: 30.0,
            energy_price: 0.0,
            currency: "$".to_owned(),
            keep_awake: "training".to_owned(),
            rest_below: 0,
            rest_programs: Vec::new(),
            after_finish: "none".to_owned(),
            after_finish_every: false,
            after_finish_wait: 5,
            train_log_auto: true,
            train_log_path: String::new(),
            alert_rules: crate::alerts::default_rules(),
            alert_notify: true,
            alert_sound: "chime".to_owned(),
            alert_volume: 0.6,
            alert_vram_pct: 97.0,
            alert_gpu_c: 87.0,
            alert_cpu_c: 95.0,
            alert_ram_pct: 95.0,
            alert_disk_gb: 5.0,
            alert_net_secs: 20.0,
            alert_stall_min: 10.0,
            alert_quiet_from: 0,
            alert_quiet_to: 0,
            ntfy_on: false,
            ntfy_server: "https://ntfy.sh".to_owned(),
            ntfy_topic: String::new(),
            telegram_on: false,
            telegram_token: String::new(),
            telegram_chat: String::new(),
            discord_on: false,
            discord_url: String::new(),
            profile: String::new(),
            profile_auto: false,
            profile_training: String::new(),
            profile_gaming: String::new(),
            profile_quiet: String::new(),
            profile_restore: String::new(),
            long_history: true,
            long_history_days: 90,
            history_graphs: ["gpu0.load", "gpu0.temp", "cpu.util", "mem.pct", "net.rx"].map(str::to_owned).to_vec(),
            clean_schedule: "off".to_owned(),
            clean_hour: 3,
            clean_kinds: crate::cleaner::scheduled_default(),
            clean_in_training: false,
            clean_since: 0.0,
            program_limits: String::new(),
            off_on: false,
            off_action: "shutdown".to_owned(),
            off_when: "in".to_owned(),
            off_minutes: 60,
            off_at: 23 * 60 + 30,
            off_days: 0,
            off_program: String::new(),
            off_speed: 100,
            off_quiet: 5,
            off_idle: 60,
            off_every: false,
            off_force: false,
            off_from: 0.0,
            charge_on: false,
            charge_limit: 50,
            charge_resume: 45,
            charge_known: String::new(),
            charge_refused: String::new(),
            fans_refused: String::new(),
            clocks_refused: String::new(),
            share_on: false,
            share_code: String::new(),
            share_port: crate::share::PORT,
            share_far: false,
            far_server: crate::afar::POST.to_owned(),
            peers: String::new(),
            charge_icon: true,
            charge_keys: true,
            charge_icon_placed: String::new(),
            screen_on: false,
            screen_sites: true,
            screen_idle_min: 3,
            screen_days: 365,
            screen_not: Vec::new(),
            screen_goal_min: 0,
            screen_break_min: 0,
            privacy_on: true,
            signatures_on: true,
            windows_on: true,
            room_auto: false,
            room_from: 85.0,
            step_on: false,
            step_from: 80.0,
            step_saving: false,
            optimize_never: Vec::new(),
            known_programs: Vec::new(),
            fps_log: true,
            fps_not: Vec::new(),
            data_on: true,
            data_days: 800,
            data_plan_gb: 0.0,
            data_plan_every: "month".to_owned(),
            data_plan_from: 0,
            data_plan_nets: Vec::new(),
            data_plan_down: false,
            trail_on: true,
            trail_days: 60,
            trail_files: false,
            map_home: String::new(),
            update_check: true,
            update_skip: String::new(),
            weekly_report: true,
            thresholds: Thresholds::default(),
        }
    }
}

/// Tiny key=value file store.
#[derive(Default, Clone)]
pub struct Store {
    values: Vec<(String, String)>,
    /// The text on disk, so an unchanged store is not written again.
    saved: String,
}

/// Where settings, the 24 h history and reports live. Pulse is portable: the
/// data folder is `Pulse-data` next to the exe whenever that location can be
/// written, so exe + folder can be moved to any PC or USB stick together. A
/// read-only location (Program Files, a locked share) falls back to
/// %LOCALAPPDATA%\Pulse. Data from an earlier per-user install is copied into
/// the portable folder the first time it is created. On Linux programs keep
/// their data in ~/.local/share, so that comes first there; a folder
/// `Pulse-data` that somebody has made next to the program is used all the same.
pub fn data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(resolve_data_dir).clone()
}

/// True when the data folder sits next to the exe.
pub fn is_portable() -> bool {
    let dir = data_dir();
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("Pulse-data") == dir)).unwrap_or(false)
}

/// Put in place by the installer: its uninstaller lies beside the program. The data then belongs to the
/// user, not next to the program.
pub fn installed() -> bool {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("unins000.exe")));
    cfg!(windows) && beside.is_some_and(|uninstaller| uninstaller.exists())
}

#[cfg(windows)]
const DATA_FILES: [&str; 2] = ["settings.txt", "history.bin"];

#[cfg(not(windows))]
fn resolve_data_dir() -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("Pulse-data")));
    if let Some(dir) = beside.filter(|dir| dir.is_dir() && writable(dir)) {
        return dir;
    }
    let own = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|dir| dir.is_absolute());
    let base = own.or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("pulse");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(windows)]
fn resolve_data_dir() -> PathBuf {
    let portable = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("Pulse-data")));
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let appdata = base.join("Pulse");
    if let Some(dir) = &portable {
        if dir.join("settings.txt").exists() {
            return dir.clone();
        }
        if !installed() && !crate::sources::package::packaged() && std::fs::create_dir_all(dir).is_ok() && writable(dir) {
            // first start here: carry an earlier per-user install's settings and history over
            for name in DATA_FILES {
                let old = appdata.join(name);
                if old.exists() && !dir.join(name).exists() {
                    let _ = std::fs::copy(old, dir.join(name));
                }
            }
            return dir.clone();
        }
        let _ = std::fs::remove_dir(dir);
    }
    // migrate from the first version's folder
    let old = base.join("gpu-widget");
    if !appdata.exists() && old.exists() {
        let _ = std::fs::create_dir_all(&appdata);
        for name in DATA_FILES {
            let _ = std::fs::copy(old.join(name), appdata.join(name));
        }
    }
    appdata
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

impl Store {
    pub fn path() -> PathBuf {
        data_dir().join("settings.txt")
    }
    pub fn load() -> Self {
        let text = std::fs::read_to_string(Self::path()).unwrap_or_default();
        Self {
            values: text
                .lines()
                .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())))
                .collect(),
            saved: text,
        }
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    pub fn set(&mut self, key: &str, value: String) {
        match self.values.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.values.push((key.to_owned(), value)),
        }
    }
    /// Writes the settings when they changed. The new file replaces the old one in one step:
    /// a power cut leaves either the old or the new settings, never half a file.
    pub fn save(&mut self) {
        let text: String = self.values.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        if text == self.saved {
            return;
        }
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let fresh = path.with_extension("new");
        let written = std::fs::write(&fresh, &text).and_then(|()| std::fs::rename(&fresh, &path)).or_else(|_| std::fs::write(&path, &text));
        if written.is_ok() {
            self.saved = text;
        }
    }
}

/// The most programs whose frame rate can be watched at the same time.
pub const FPS_SLOTS: usize = 6;

/// Name of a program without the ending of its file.
fn bare(name: &str) -> &str {
    let name = name.trim();
    match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".exe") => &name[..at],
        _ => name,
    }
}

/// The programs whose frame rate is watched stand in `fps_app`, one per place and a `|` in between.
/// A place that was given up stays empty, so that the other programs keep theirs and with it their
/// colour. No program at all means the game in front.
impl UserSettings {
    pub fn fps_watched(&self) -> Vec<(usize, &str)> {
        self.fps_app.split('|').map(bare).enumerate().take(FPS_SLOTS).filter(|(_, name)| !name.is_empty()).collect()
    }

    pub fn fps_slot(&self, name: &str) -> Option<usize> {
        self.fps_watched().iter().find(|(_, watched)| watched.eq_ignore_ascii_case(bare(name))).map(|(slot, _)| *slot)
    }

    /// Watches a program, or no longer. False when every place is taken.
    pub fn fps_toggle(&mut self, name: &str) -> bool {
        let name = bare(name);
        if name.is_empty() {
            return false;
        }
        let mut places: Vec<&str> = self.fps_app.split('|').map(bare).take(FPS_SLOTS).collect();
        if let Some(at) = places.iter().position(|place| place.eq_ignore_ascii_case(name)) {
            places[at] = "";
        } else if let Some(free) = places.iter().position(|place| place.is_empty()) {
            places[free] = name;
        } else if places.len() < FPS_SLOTS {
            places.push(name);
        } else {
            return false;
        }
        while places.last().is_some_and(|place| place.is_empty()) {
            places.pop();
        }
        self.fps_app = places.join("|");
        true
    }
}

impl UserSettings {
    pub fn from_store(store: &Store) -> Self {
        let d = Self::default();
        let list = |key: &str, default: &Vec<String>| -> Vec<String> {
            match store.get(key) {
                Some(v) => v.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
                None => default.clone(),
            }
        };
        let f = |key: &str, default: f32| -> f32 { store.get(key).and_then(|v| v.parse().ok()).unwrap_or(default) };
        let b = |key: &str, default: bool| -> bool { store.get(key).map(|v| v != "0").unwrap_or(default) };
        let text = |key: &str, default: &str| -> String { store.get(key).unwrap_or(default).to_owned() };
        let t = Thresholds::default();
        // the first versions stored one of four corners
        let legacy_anchor = store.get("overlay_corner").and_then(|v| v.parse::<usize>().ok()).map(|c| [0, 2, 6, 8][c.min(3)]);
        let custom = store.get("overlay_custom").and_then(|v| {
            let (x, y) = v.split_once(',')?;
            Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
        });
        Self {
            interval_ms: store.get("interval").and_then(|v| v.parse().ok()).unwrap_or(d.interval_ms),
            always_on_top: b("on_top", d.always_on_top),
            animations: b("animations", d.animations),
            anim_fps: match (store.get("anim_fps").and_then(|v| v.parse::<u32>().ok()), store.get("anim_fps_chosen")) {
                // builds before the lighter default saved 20 fps on their own; a value the user picked is marked
                (Some(20), None) | (None, _) => d.anim_fps,
                (Some(v), _) => v,
            },
            ui_scale: f("ui_scale", d.ui_scale).clamp(0.7, 2.0),
            accent: store.get("accent").and_then(|v| v.parse().ok()).unwrap_or(d.accent),
            close_action: store.get("close_action").map(|v| v.to_owned()).unwrap_or(d.close_action),
            widget_bg_custom: b("widget_bg_custom", d.widget_bg_custom),
            widget_bg: store
                .get("widget_bg")
                .and_then(|v| {
                    let p: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    (p.len() == 3).then(|| [p[0], p[1], p[2]])
                })
                .unwrap_or(d.widget_bg),
            widget_opacity: f("widget_opacity", d.widget_opacity).clamp(0.2, 1.0),
            widget_fps: store.get("widget_fps").and_then(|v| v.parse().ok()).unwrap_or(d.widget_fps).clamp(4, 60),
            accent_rgb: store
                .get("accent_rgb")
                .and_then(|v| {
                    let p: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    (p.len() == 3).then(|| [p[0], p[1], p[2]])
                })
                .unwrap_or(d.accent_rgb),
            theme: store.get("theme").map(|v| v.to_owned()).unwrap_or(d.theme),
            texture: b("texture", d.texture),
            show_3d: b("show_3d", d.show_3d),
            show_flow: b("show_flow", d.show_flow),
            fahrenheit: b("fahrenheit", d.fahrenheit),
            bits_per_second: b("bits", d.bits_per_second),
            chips: list("chips", &d.chips),
            top_n: store.get("top_n").and_then(|v| v.parse().ok()).unwrap_or(d.top_n),
            overlay_anchor: store.get("overlay_anchor").and_then(|v| v.parse().ok()).or(legacy_anchor).unwrap_or(d.overlay_anchor).min(8),
            overlay_dx: f("overlay_dx", d.overlay_dx),
            overlay_dy: f("overlay_dy", d.overlay_dy),
            overlay_custom: custom,
            overlay_visible: b("overlay_on", d.overlay_visible),
            widget_visible: b("widget_on", d.widget_visible),
            widget_on_top: b("widget_on_top", d.widget_on_top),
            overlay_items: list("overlay_items", &d.overlay_items),
            overlay_scale: f("overlay_scale", d.overlay_scale).clamp(0.7, 2.5),
            overlay_opacity: f("overlay_opacity", d.overlay_opacity).clamp(0.2, 1.0),
            overlay_click_through: b("overlay_click_through", d.overlay_click_through),
            overlay_all_fps: b("overlay_all_fps", d.overlay_all_fps),
            fullscreen_undo: store.get("fullscreen_undo").unwrap_or_default().to_owned(),
            board_widget: store.get("board_widget").unwrap_or_default().to_owned(),
            board_dash: store.get("board_dash").unwrap_or_default().to_owned(),
            board_bar: store.get("board_bar").unwrap_or_default().to_owned(),
            overview_columns: store.get("overview_cols").and_then(|v| v.parse().ok()).unwrap_or(d.overview_columns).min(4),
            bar_w: f("bar_w", d.bar_w),
            bar_h: f("bar_h", d.bar_h),
            board_cell: f("board_cell", d.board_cell).clamp(56.0, 140.0),
            board_w: f("board_w", d.board_w).max(200.0),
            board_h: f("board_h", d.board_h).max(80.0),
            fps_capture: store.get("fps").map(|v| v == "1").unwrap_or(d.fps_capture),
            fps_app: store.get("fps_app").map(|v| v.to_owned()).unwrap_or_default(),
            save_history: b("save_history", d.save_history),
            ping_enabled: b("ping", d.ping_enabled),
            ping_target: store.get("ping_target").filter(|v| !v.trim().is_empty()).map(|v| v.to_owned()).unwrap_or(d.ping_target),
            bench_pi_seconds: store.get("bench_pi_seconds").and_then(|v| v.parse().ok()).unwrap_or(d.bench_pi_seconds),
            bench_gpu_seconds: store.get("bench_gpu_seconds").and_then(|v| v.parse().ok()).unwrap_or(d.bench_gpu_seconds),
            bench_show: store.get("bench_show").map_or(d.bench_show, |v| v == "1"),
            bench_file_mb: store.get("bench_file_mb").and_then(|v| v.parse().ok()).unwrap_or(d.bench_file_mb),
            bench_net_seconds: store.get("bench_net_seconds").and_then(|v| v.parse().ok()).unwrap_or(d.bench_net_seconds),
            bench_down_streams: store.get("bench_down_streams").and_then(|v| v.parse().ok()).unwrap_or(d.bench_down_streams),
            bench_up_streams: store.get("bench_up_streams").and_then(|v| v.parse().ok()).unwrap_or(d.bench_up_streams),
            bench_threads: store.get("bench_threads").and_then(|v| v.parse().ok()).unwrap_or(d.bench_threads),
            bench_volume: store.get("bench_volume").map(|v| v.to_owned()).unwrap_or_default(),
            bench_skip: store.get("bench_skip").map(|v| v.to_owned()).unwrap_or_default(),
            bench_adapter: store.get("bench_adapter").map(|v| v.to_owned()).unwrap_or_default(),
            start_mode: store
                .get("mode")
                .map(|v| if v == "overlay" { "full".to_owned() } else { v.to_owned() })
                .unwrap_or(d.start_mode),
            remember_position: b("remember_position", d.remember_position),
            tray_icon: b("tray_icon", d.tray_icon),
            tray_value: text("tray_value", &d.tray_value),
            tray_hint: b("tray_hint", d.tray_hint),
            start_admin: b("start_admin", d.start_admin),
            train_track: b("train_track", d.train_track),
            train_min_load: f("train_min_load", d.train_min_load).clamp(5.0, 95.0),
            energy_price: f("energy_price", d.energy_price).clamp(0.0, 1000.0),
            currency: text("currency", &d.currency),
            keep_awake: text("keep_awake", &d.keep_awake),
            rest_below: f("rest_below", 0.0).clamp(0.0, 100.0) as u32,
            rest_programs: store.get("rest_programs").map(|v| v.split('|').filter(|name| !name.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            after_finish: text("after_finish", &d.after_finish),
            after_finish_every: b("after_finish_every", d.after_finish_every),
            after_finish_wait: f("after_finish_wait", d.after_finish_wait as f32).clamp(1.0, 120.0) as u32,
            train_log_auto: b("train_log_auto", d.train_log_auto),
            train_log_path: text("train_log_path", &d.train_log_path),
            alert_rules: crate::alerts::with_new_rules(list("alert_rules", &d.alert_rules), store.get("alert_rules_known")),
            alert_notify: b("alert_notify", d.alert_notify),
            alert_sound: text("alert_sound", &d.alert_sound),
            alert_volume: f("alert_volume", d.alert_volume).clamp(0.0, 1.0),
            alert_vram_pct: f("alert_vram", d.alert_vram_pct).clamp(50.0, 100.0),
            alert_gpu_c: f("alert_gpu_c", d.alert_gpu_c).clamp(40.0, 120.0),
            alert_cpu_c: f("alert_cpu_c", d.alert_cpu_c).clamp(40.0, 120.0),
            alert_ram_pct: f("alert_ram", d.alert_ram_pct).clamp(50.0, 100.0),
            alert_disk_gb: f("alert_disk_gb", d.alert_disk_gb).clamp(0.5, 1000.0),
            alert_net_secs: f("alert_net_secs", d.alert_net_secs).clamp(5.0, 3600.0),
            alert_stall_min: f("alert_stall_min", d.alert_stall_min).clamp(1.0, 240.0),
            alert_quiet_from: f("alert_quiet_from", d.alert_quiet_from as f32).clamp(0.0, 23.0) as u32,
            alert_quiet_to: f("alert_quiet_to", d.alert_quiet_to as f32).clamp(0.0, 23.0) as u32,
            ntfy_on: b("ntfy_on", d.ntfy_on),
            ntfy_server: text("ntfy_server", &d.ntfy_server),
            ntfy_topic: text("ntfy_topic", &d.ntfy_topic),
            telegram_on: b("telegram_on", d.telegram_on),
            telegram_token: text("telegram_token", &d.telegram_token),
            telegram_chat: text("telegram_chat", &d.telegram_chat),
            discord_on: b("discord_on", d.discord_on),
            discord_url: text("discord_url", &d.discord_url),
            profile: text("profile", &d.profile),
            profile_auto: b("profile_auto", d.profile_auto),
            profile_training: text("profile_training", &d.profile_training),
            profile_gaming: text("profile_gaming", &d.profile_gaming),
            profile_quiet: text("profile_quiet", &d.profile_quiet),
            profile_restore: text("profile_restore", &d.profile_restore),
            long_history: b("long_history", d.long_history),
            long_history_days: f("long_history_days", d.long_history_days as f32).clamp(7.0, 730.0) as u32,
            history_graphs: list("history_graphs", &d.history_graphs),
            clean_schedule: text("clean_schedule", &d.clean_schedule),
            clean_hour: f("clean_hour", d.clean_hour as f32).clamp(0.0, 23.0) as u32,
            clean_kinds: list("clean_kinds", &d.clean_kinds),
            clean_in_training: b("clean_in_training", d.clean_in_training),
            clean_since: store.get("clean_since").and_then(|v| v.parse().ok()).unwrap_or(d.clean_since),
            program_limits: text("program_limits", &d.program_limits),
            off_on: b("off_on", d.off_on),
            off_action: text("off_action", &d.off_action),
            off_when: text("off_when", &d.off_when),
            off_minutes: f("off_minutes", d.off_minutes as f32).clamp(1.0, 1440.0) as u32,
            off_at: f("off_at", d.off_at as f32).clamp(0.0, 1439.0) as u32,
            off_days: f("off_days", d.off_days as f32).clamp(0.0, 127.0) as u8,
            off_program: text("off_program", &d.off_program),
            off_speed: f("off_speed", d.off_speed as f32).clamp(1.0, 100_000.0) as u32,
            off_quiet: f("off_quiet", d.off_quiet as f32).clamp(1.0, 240.0) as u32,
            off_idle: f("off_idle", d.off_idle as f32).clamp(5.0, 1440.0) as u32,
            off_every: b("off_every", d.off_every),
            off_force: b("off_force", d.off_force),
            off_from: store.get("off_from").and_then(|v| v.parse().ok()).unwrap_or(d.off_from),
            charge_on: b("charge_on", d.charge_on),
            charge_limit: f("charge_limit", d.charge_limit as f32).clamp(20.0, 95.0) as u8,
            charge_resume: f("charge_resume", d.charge_resume as f32).clamp(15.0, 90.0) as u8,
            charge_known: text("charge_known", &d.charge_known),
            charge_refused: text("charge_refused", &d.charge_refused),
            fans_refused: text("fans_refused", &d.fans_refused),
            clocks_refused: text("clocks_refused", &d.clocks_refused),
            share_on: b("share_on", d.share_on),
            share_far: b("share_far", d.share_far),
            far_server: text("far_server", &d.far_server),
            share_code: text("share_code", &d.share_code),
            share_port: store.get("share_port").and_then(|v| v.parse().ok()).filter(|port| *port >= 1024).unwrap_or(d.share_port),
            peers: text("peers", &d.peers),
            charge_icon: b("charge_icon", d.charge_icon),
            charge_keys: b("charge_keys", d.charge_keys),
            charge_icon_placed: text("charge_icon_placed", &d.charge_icon_placed),
            screen_on: b("screen_on", d.screen_on),
            screen_sites: b("screen_sites", d.screen_sites),
            screen_idle_min: f("screen_idle_min", d.screen_idle_min as f32).clamp(1.0, 60.0) as u32,
            screen_days: f("screen_days", d.screen_days as f32).clamp(1.0, 3650.0) as u32,
            screen_not: store.get("screen_not").map(|v| v.split('|').filter(|name| !name.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            screen_goal_min: f("screen_goal_min", 0.0).clamp(0.0, 1440.0) as u32,
            screen_break_min: f("screen_break_min", 0.0).clamp(0.0, 600.0) as u32,
            privacy_on: b("privacy_on", d.privacy_on),
            signatures_on: b("signatures_on", d.signatures_on),
            windows_on: b("windows_on", d.windows_on),
            room_auto: b("room_auto", d.room_auto),
            room_from: f("room_from", d.room_from).clamp(60.0, 95.0),
            step_on: b("step_on", d.step_on),
            step_from: f("step_from", d.step_from).clamp(50.0, 95.0),
            step_saving: b("step_saving", d.step_saving),
            optimize_never: store.get("optimize_never").map(|v| v.split('|').filter(|name| !name.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            known_programs: store.get("known_programs").map(|v| v.split('|').filter(|name| !name.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            fps_log: b("fps_log", d.fps_log),
            data_on: b("data_on", d.data_on),
            data_days: f("data_days", d.data_days as f32).clamp(60.0, 4000.0) as u32,
            data_plan_gb: f("data_plan_gb", 0.0).clamp(0.0, 1e6),
            data_plan_every: text("data_plan_every", &d.data_plan_every),
            data_plan_from: store.get("data_plan_from").and_then(|v| v.parse().ok()).unwrap_or(0),
            data_plan_nets: store.get("data_plan_nets").map(|v| v.split('|').filter(|name| !name.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            data_plan_down: b("data_plan_down", false),
            trail_on: b("trail_on", d.trail_on),
            trail_days: f("trail_days", d.trail_days as f32).clamp(7.0, 4000.0) as u32,
            trail_files: b("trail_files", d.trail_files),
            fps_not: store.get("fps_not").map(|v| v.split('|').filter(|name| !name.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
            map_home: text("map_home", &d.map_home),
            update_check: b("update_check", d.update_check),
            update_skip: text("update_skip", &d.update_skip),
            weekly_report: b("weekly_report", d.weekly_report),
            thresholds: Thresholds {
                gpu_hot_c: f("th_gpu_hot", t.gpu_hot_c),
                gpu_vram_warn_pct: f("th_vram", t.gpu_vram_warn_pct),
                gpu_starved_util_pct: f("th_gpu_starved", t.gpu_starved_util_pct),
                cpu_hot_c: f("th_cpu_hot", t.cpu_hot_c),
                cpu_saturated_pct: f("th_cpu_sat", t.cpu_saturated_pct),
                cpu_irq_dpc_pct: f("th_irq", t.cpu_irq_dpc_pct),
                mem_warn_pct: f("th_mem", t.mem_warn_pct),
                commit_warn_pct: f("th_commit", t.commit_warn_pct),
                hard_faults_ps: f("th_faults", t.hard_faults_ps),
                leak_mb_per_10min: f("th_leak", t.leak_mb_per_10min),
                disk_latency_ms: f("th_disk_latency", t.disk_latency_ms),
                volume_free_warn_pct: f("th_volume_free", t.volume_free_warn_pct),
                ssd_wear_warn_pct: f("th_ssd_wear", t.ssd_wear_warn_pct),
                battery_health_warn_pct: f("th_battery_health", t.battery_health_warn_pct),
                fps_stutters: f("th_late_frames", t.fps_stutters as f32) as u32,
            },
        }
    }

    pub fn write_to(&self, store: &mut Store) {
        let flag = |v: bool| if v { "1" } else { "0" }.to_owned();
        store.set("interval", self.interval_ms.to_string());
        store.set("on_top", flag(self.always_on_top));
        store.set("animations", flag(self.animations));
        store.set("anim_fps", self.anim_fps.to_string());
        store.set("anim_fps_chosen", "1".to_owned());
        store.set("ui_scale", format!("{:.2}", self.ui_scale));
        store.set("accent", self.accent.to_string());
        store.set("accent_rgb", format!("{},{},{}", self.accent_rgb[0], self.accent_rgb[1], self.accent_rgb[2]));
        store.set("close_action", self.close_action.clone());
        store.set("widget_bg_custom", flag(self.widget_bg_custom));
        store.set("widget_bg", format!("{},{},{}", self.widget_bg[0], self.widget_bg[1], self.widget_bg[2]));
        store.set("widget_opacity", format!("{:.2}", self.widget_opacity));
        store.set("widget_fps", self.widget_fps.to_string());
        store.set("theme", self.theme.clone());
        store.set("texture", flag(self.texture));
        store.set("show_3d", flag(self.show_3d));
        store.set("show_flow", flag(self.show_flow));
        store.set("fahrenheit", flag(self.fahrenheit));
        store.set("bits", flag(self.bits_per_second));
        store.set("chips", self.chips.join(","));
        store.set("top_n", self.top_n.to_string());
        store.set("overlay_anchor", self.overlay_anchor.to_string());
        store.set("overlay_dx", format!("{:.0}", self.overlay_dx));
        store.set("overlay_dy", format!("{:.0}", self.overlay_dy));
        store.set(
            "overlay_custom",
            self.overlay_custom.map(|(x, y)| format!("{x:.0},{y:.0}")).unwrap_or_default(),
        );
        store.set("overlay_on", flag(self.overlay_visible));
        store.set("widget_on", flag(self.widget_visible));
        store.set("widget_on_top", flag(self.widget_on_top));
        store.set("overlay_items", self.overlay_items.join(","));
        store.set("overlay_scale", format!("{:.2}", self.overlay_scale));
        store.set("overlay_opacity", format!("{:.2}", self.overlay_opacity));
        store.set("overlay_click_through", flag(self.overlay_click_through));
        store.set("overlay_all_fps", flag(self.overlay_all_fps));
        store.set("fullscreen_undo", self.fullscreen_undo.clone());
        store.set("board_widget", self.board_widget.clone());
        store.set("board_dash", self.board_dash.clone());
        store.set("board_bar", self.board_bar.clone());
        store.set("overview_cols", self.overview_columns.to_string());
        store.set("bar_w", format!("{:.0}", self.bar_w));
        store.set("bar_h", format!("{:.0}", self.bar_h));
        store.set("board_cell", format!("{:.0}", self.board_cell));
        store.set("board_w", format!("{:.0}", self.board_w));
        store.set("board_h", format!("{:.0}", self.board_h));
        store.set("fps", flag(self.fps_capture));
        store.set("fps_app", self.fps_app.clone());
        store.set("save_history", flag(self.save_history));
        store.set("ping", flag(self.ping_enabled));
        store.set("ping_target", self.ping_target.clone());
        store.set("bench_pi_seconds", self.bench_pi_seconds.to_string());
        store.set("bench_gpu_seconds", format!("{:.1}", self.bench_gpu_seconds));
        store.set("bench_show", if self.bench_show { "1" } else { "0" }.to_owned());
        store.set("bench_file_mb", self.bench_file_mb.to_string());
        store.set("bench_net_seconds", self.bench_net_seconds.to_string());
        store.set("bench_down_streams", self.bench_down_streams.to_string());
        store.set("bench_up_streams", self.bench_up_streams.to_string());
        store.set("bench_threads", self.bench_threads.to_string());
        store.set("bench_volume", self.bench_volume.clone());
        store.set("bench_skip", self.bench_skip.clone());
        store.set("bench_adapter", self.bench_adapter.clone());
        store.set("mode", self.start_mode.clone());
        store.set("remember_position", flag(self.remember_position));
        store.set("tray_icon", flag(self.tray_icon));
        store.set("tray_value", self.tray_value.clone());
        store.set("tray_hint", flag(self.tray_hint));
        store.set("start_admin", flag(self.start_admin));
        store.set("train_track", flag(self.train_track));
        store.set("train_min_load", format!("{:.0}", self.train_min_load));
        store.set("energy_price", format!("{:.4}", self.energy_price));
        store.set("currency", one_line(&self.currency));
        store.set("keep_awake", self.keep_awake.clone());
        store.set("rest_below", self.rest_below.to_string());
        store.set("rest_programs", one_line(&self.rest_programs.join("|")));
        store.set("after_finish", self.after_finish.clone());
        store.set("after_finish_every", flag(self.after_finish_every));
        store.set("after_finish_wait", self.after_finish_wait.to_string());
        store.set("train_log_auto", flag(self.train_log_auto));
        store.set("train_log_path", one_line(&self.train_log_path));
        store.set("alert_rules", self.alert_rules.join(","));
        store.set("alert_rules_known", crate::alerts::default_rules().join(","));
        store.set("alert_notify", flag(self.alert_notify));
        store.set("alert_sound", self.alert_sound.clone());
        store.set("alert_volume", format!("{:.2}", self.alert_volume));
        store.set("alert_vram", format!("{:.0}", self.alert_vram_pct));
        store.set("alert_gpu_c", format!("{:.0}", self.alert_gpu_c));
        store.set("alert_cpu_c", format!("{:.0}", self.alert_cpu_c));
        store.set("alert_ram", format!("{:.0}", self.alert_ram_pct));
        store.set("alert_disk_gb", format!("{:.1}", self.alert_disk_gb));
        store.set("alert_net_secs", format!("{:.0}", self.alert_net_secs));
        store.set("alert_stall_min", format!("{:.0}", self.alert_stall_min));
        store.set("alert_quiet_from", self.alert_quiet_from.to_string());
        store.set("alert_quiet_to", self.alert_quiet_to.to_string());
        store.set("ntfy_on", flag(self.ntfy_on));
        store.set("ntfy_server", one_line(&self.ntfy_server));
        store.set("ntfy_topic", one_line(&self.ntfy_topic));
        store.set("telegram_on", flag(self.telegram_on));
        store.set("telegram_token", one_line(&self.telegram_token));
        store.set("telegram_chat", one_line(&self.telegram_chat));
        store.set("discord_on", flag(self.discord_on));
        store.set("discord_url", one_line(&self.discord_url));
        store.set("profile", self.profile.clone());
        store.set("profile_auto", flag(self.profile_auto));
        store.set("profile_training", self.profile_training.clone());
        store.set("profile_gaming", self.profile_gaming.clone());
        store.set("profile_quiet", self.profile_quiet.clone());
        store.set("profile_restore", self.profile_restore.clone());
        store.set("long_history", flag(self.long_history));
        store.set("long_history_days", self.long_history_days.to_string());
        store.set("history_graphs", self.history_graphs.join(","));
        store.set("clean_schedule", self.clean_schedule.clone());
        store.set("clean_hour", self.clean_hour.to_string());
        store.set("clean_kinds", self.clean_kinds.join(","));
        store.set("clean_in_training", flag(self.clean_in_training));
        store.set("clean_since", format!("{:.0}", self.clean_since));
        store.set("program_limits", self.program_limits.clone());
        store.set("off_on", flag(self.off_on));
        store.set("off_action", self.off_action.clone());
        store.set("off_when", self.off_when.clone());
        store.set("off_minutes", self.off_minutes.to_string());
        store.set("off_at", self.off_at.to_string());
        store.set("off_days", self.off_days.to_string());
        store.set("off_program", one_line(&self.off_program));
        store.set("off_speed", self.off_speed.to_string());
        store.set("off_quiet", self.off_quiet.to_string());
        store.set("off_idle", self.off_idle.to_string());
        store.set("off_every", flag(self.off_every));
        store.set("off_force", flag(self.off_force));
        store.set("off_from", format!("{:.0}", self.off_from));
        store.set("charge_on", flag(self.charge_on));
        store.set("charge_limit", self.charge_limit.to_string());
        store.set("charge_resume", self.charge_resume.to_string());
        store.set("charge_known", self.charge_known.clone());
        store.set("charge_refused", self.charge_refused.clone());
        store.set("fans_refused", self.fans_refused.clone());
        store.set("clocks_refused", self.clocks_refused.clone());
        store.set("share_on", flag(self.share_on));
        store.set("share_far", flag(self.share_far));
        store.set("far_server", one_line(&self.far_server));
        store.set("share_code", one_line(&self.share_code));
        store.set("share_port", self.share_port.to_string());
        store.set("peers", one_line(&self.peers));
        store.set("charge_icon", flag(self.charge_icon));
        store.set("charge_keys", flag(self.charge_keys));
        store.set("charge_icon_placed", self.charge_icon_placed.clone());
        store.set("screen_on", flag(self.screen_on));
        store.set("screen_sites", flag(self.screen_sites));
        store.set("screen_idle_min", self.screen_idle_min.to_string());
        store.set("screen_days", self.screen_days.to_string());
        store.set("screen_not", self.screen_not.join("|"));
        store.set("screen_goal_min", self.screen_goal_min.to_string());
        store.set("screen_break_min", self.screen_break_min.to_string());
        store.set("privacy_on", flag(self.privacy_on));
        store.set("signatures_on", flag(self.signatures_on));
        store.set("windows_on", flag(self.windows_on));
        store.set("room_auto", flag(self.room_auto));
        store.set("room_from", format!("{:.0}", self.room_from));
        store.set("step_on", flag(self.step_on));
        store.set("step_from", format!("{:.0}", self.step_from));
        store.set("step_saving", flag(self.step_saving));
        store.set("optimize_never", one_line(&self.optimize_never.join("|")));
        store.set("known_programs", one_line(&self.known_programs.join("|")));
        store.set("fps_log", flag(self.fps_log));
        store.set("fps_not", one_line(&self.fps_not.join("|")));
        store.set("data_on", flag(self.data_on));
        store.set("data_days", self.data_days.to_string());
        store.set("data_plan_gb", format!("{}", self.data_plan_gb));
        store.set("data_plan_every", self.data_plan_every.clone());
        store.set("data_plan_from", self.data_plan_from.to_string());
        store.set("data_plan_nets", one_line(&self.data_plan_nets.join("|")));
        store.set("data_plan_down", flag(self.data_plan_down));
        store.set("trail_on", flag(self.trail_on));
        store.set("trail_days", self.trail_days.to_string());
        store.set("trail_files", flag(self.trail_files));
        store.set("map_home", one_line(&self.map_home));
        store.set("update_check", flag(self.update_check));
        store.set("update_skip", self.update_skip.clone());
        store.set("weekly_report", flag(self.weekly_report));
        let t = &self.thresholds;
        store.set("th_gpu_hot", format!("{:.0}", t.gpu_hot_c));
        store.set("th_vram", format!("{:.0}", t.gpu_vram_warn_pct));
        store.set("th_gpu_starved", format!("{:.0}", t.gpu_starved_util_pct));
        store.set("th_cpu_hot", format!("{:.0}", t.cpu_hot_c));
        store.set("th_cpu_sat", format!("{:.0}", t.cpu_saturated_pct));
        store.set("th_irq", format!("{:.0}", t.cpu_irq_dpc_pct));
        store.set("th_mem", format!("{:.0}", t.mem_warn_pct));
        store.set("th_commit", format!("{:.0}", t.commit_warn_pct));
        store.set("th_faults", format!("{:.0}", t.hard_faults_ps));
        store.set("th_leak", format!("{:.0}", t.leak_mb_per_10min));
        store.set("th_disk_latency", format!("{:.0}", t.disk_latency_ms));
        store.set("th_volume_free", format!("{:.0}", t.volume_free_warn_pct));
        store.set("th_ssd_wear", format!("{:.0}", t.ssd_wear_warn_pct));
        store.set("th_battery_health", format!("{:.0}", t.battery_health_warn_pct));
        store.set("th_late_frames", t.fps_stutters.to_string());
    }

    pub fn chip_on(&self, key: &str) -> bool {
        measured(key) && self.chips.iter().any(|c| c == key)
    }
    pub fn overlay_on(&self, key: &str) -> bool {
        self.overlay_items.iter().any(|c| c == key)
    }
}

/// Whether there is anything to show for a tile: Linux measures no frames.
pub fn measured(key: &str) -> bool {
    crate::sources::etw::AVAILABLE || !matches!(key, "fps" | "chip/fps")
}

pub fn toggle(list: &mut Vec<String>, key: &str, on: bool) {
    if on {
        if !list.iter().any(|k| k == key) {
            list.push(key.to_owned());
        }
    } else {
        list.retain(|k| k != key);
    }
}
