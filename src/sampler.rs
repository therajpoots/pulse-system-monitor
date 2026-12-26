//! Background sampler: reads every source once per interval and publishes a
//! `Snapshot`, feeding the 24 h history.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::fpshold::{Holder, World};
use crate::history::{self, History};
use crate::snapshot::*;
use crate::sources::cardpower::Cards;
use crate::sources::dxgi::{vendor_name, Dxgi, MemoryInfo};
use crate::sources::etw::{self, FpsStatus, Frames, Source};
use crate::sources::flows;
use crate::sources::nvml::NvmlSource;
use crate::sources::pdh::{CounterId, PdhQuery};
use crate::sources::{charge, fans, keeper, powermode, win};

pub struct Shared {
    pub latest: Arc<Snapshot>,
    pub info: Arc<StaticInfo>,
    pub history: History,
    pub error: Option<String>,
    pub status: String,
    pub utc_offset: i64,
}

pub struct Sampler {
    pub shared: Arc<Mutex<Shared>>,
    pub interval_ms: Arc<AtomicU64>,
    /// Build the raw counter dump (only while the Raw tab is visible).
    pub want_raw: Arc<std::sync::atomic::AtomicBool>,
    /// Widget-only mode: processes / GPU-per-process every 10 s, slow counters every 30 s, no connection table.
    pub lean: Arc<std::sync::atomic::AtomicBool>,
    /// Run the ETW present trace for FPS (opt-in; needs administrator).
    pub want_fps: Arc<std::sync::atomic::AtomicBool>,
    /// Nothing of Pulse is on screen: samples do not wake the window thread.
    pub quiet: Arc<std::sync::atomic::AtomicBool>,
    /// Persist the history file (every half hour and when Pulse or Windows closes).
    pub save_history: Arc<std::sync::atomic::AtomicBool>,
    /// ICMP link-quality probe (target + enable flag live in settings).
    pub probe: Arc<crate::sources::ping::Probe>,
}

impl Sampler {
    pub fn interval(&self) -> u64 {
        self.interval_ms.load(Ordering::Relaxed)
    }
    pub fn set_interval(&self, ms: u64) {
        self.interval_ms.store(ms.clamp(250, 10_000), Ordering::Relaxed);
    }
}

/// The file is up to 2 MB. Closing Pulse, signing out and a restart as administrator save it as
/// well, and the black box covers a power cut or a blue screen, so this can be rare.
const HISTORY_SAVE_EVERY: Duration = Duration::from_secs(1800);

pub fn history_path() -> PathBuf {
    crate::settings::data_dir().join("history.bin")
}

pub fn spawn(interval_ms: u64, ctx: egui::Context, ping_target: &str, ping_enabled: bool) -> Sampler {
    let path = history_path();
    let probe = crate::sources::ping::Probe::new(ping_target);
    probe.enabled.store(ping_enabled, Ordering::Relaxed);
    crate::sources::ping::spawn(Arc::clone(&probe));
    let mut history = History::load(&path).unwrap_or_else(History::new);
    crate::longterm::restore(&mut history, crate::when::now());
    #[cfg(feature = "samples")]
    if let Some(day) = crate::sources::history_samples::day(crate::when::now()) {
        history = day;
    }
    let shared = Arc::new(Mutex::new(Shared {
        latest: Arc::new(Snapshot::default()),
        info: Arc::new(StaticInfo::default()),
        history,
        error: None,
        status: "Starting collectors…".to_owned(),
        utc_offset: win::local_utc_offset_seconds(),
    }));
    let interval = Arc::new(AtomicU64::new(interval_ms));
    let want_raw = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let lean = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let want_fps = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let quiet = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let save_history = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let thread_shared = Arc::clone(&shared);
    let thread_interval = Arc::clone(&interval);
    let flags = Flags {
        want_raw: Arc::clone(&want_raw),
        lean: Arc::clone(&lean),
        want_fps: Arc::clone(&want_fps),
        quiet: Arc::clone(&quiet),
        save_history: Arc::clone(&save_history),
        probe: Arc::clone(&probe),
    };
    std::thread::Builder::new()
        .name("sampler".into())
        .spawn(move || run(thread_shared, thread_interval, ctx, path, flags))
        .expect("failed to spawn sampler thread");
    Sampler {
        shared,
        interval_ms: interval,
        want_raw,
        lean,
        want_fps,
        quiet,
        save_history,
        probe,
    }
}

struct Flags {
    want_raw: Arc<std::sync::atomic::AtomicBool>,
    lean: Arc<std::sync::atomic::AtomicBool>,
    want_fps: Arc<std::sync::atomic::AtomicBool>,
    quiet: Arc<std::sync::atomic::AtomicBool>,
    save_history: Arc<std::sync::atomic::AtomicBool>,
    probe: Arc<crate::sources::ping::Probe>,
}

/// Saves history now (called on exit).
pub fn save_history(shared: &Arc<Mutex<Shared>>) {
    let bytes = shared.lock().ok().map(|guard| guard.history.encode());
    if let Some(bytes) = bytes {
        let _ = history::write_file(&history_path(), &bytes);
    }
}

// ---- counter registry ------------------------------------------------------

/// Three PDH queries: `light` is collected every tick, `heavy` (per-process
/// and per-GPU-engine counters, thousands of instances) every ≥ 2 s and
/// `slow` (volumes, thermal zones, TCP) every ≥ 10 s.
struct Pdhs {
    light: PdhQuery,
    heavy: PdhQuery,
    slow: PdhQuery,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tier {
    Light,
    Heavy,
    Slow,
}

impl Pdhs {
    fn query(&self, tier: Tier) -> &PdhQuery {
        match tier {
            Tier::Light => &self.light,
            Tier::Heavy => &self.heavy,
            Tier::Slow => &self.slow,
        }
    }
    fn query_mut(&mut self, tier: Tier) -> &mut PdhQuery {
        match tier {
            Tier::Light => &mut self.light,
            Tier::Heavy => &mut self.heavy,
            Tier::Slow => &mut self.slow,
        }
    }
}

#[derive(Default)]
struct Counters {
    singles: Vec<(String, Tier, CounterId)>,
    arrays: Vec<(String, Tier, CounterId)>,
    by_key: HashMap<&'static str, (Tier, CounterId)>,
}

impl Counters {
    fn single(&mut self, pdh: &mut Pdhs, tier: Tier, key: &'static str, path: &str) {
        if let Some(id) = pdh.query_mut(tier).add(path) {
            self.singles.push((path.to_owned(), tier, id));
            self.by_key.insert(key, (tier, id));
        }
    }
    fn array(&mut self, pdh: &mut Pdhs, tier: Tier, key: &'static str, path: &str) {
        if let Some(id) = pdh.query_mut(tier).add(path) {
            self.arrays.push((path.to_owned(), tier, id));
            self.by_key.insert(key, (tier, id));
        }
    }
    fn get(&self, pdh: &Pdhs, key: &str) -> Option<f64> {
        self.by_key.get(key).and_then(|(tier, id)| pdh.query(*tier).value(*id))
    }
    fn getf(&self, pdh: &Pdhs, key: &str) -> Option<f32> {
        self.get(pdh, key).map(|v| v as f32)
    }
    fn arr(&self, pdh: &Pdhs, key: &str) -> Vec<(String, f64)> {
        self.by_key.get(key).map(|(tier, id)| pdh.query(*tier).array(*id)).unwrap_or_default()
    }
}

fn register(pdh: &mut Pdhs) -> Counters {
    let mut c = Counters::default();
    let singles: &[(&'static str, &str)] = &[
        ("cpu_utility", r"\Processor Information(_Total)\% Processor Utility"),
        ("cpu_time", r"\Processor Information(_Total)\% Processor Time"),
        ("cpu_perf", r"\Processor Information(_Total)\% Processor Performance"),
        ("cpu_freq", r"\Processor Information(_Total)\Processor Frequency"),
        ("cpu_user", r"\Processor Information(_Total)\% User Time"),
        ("cpu_priv", r"\Processor Information(_Total)\% Privileged Time"),
        ("cpu_irq", r"\Processor Information(_Total)\% Interrupt Time"),
        ("cpu_dpc", r"\Processor Information(_Total)\% DPC Time"),
        ("cpu_irq_rate", r"\Processor Information(_Total)\Interrupts/sec"),
        ("cpu_dpc_rate", r"\Processor Information(_Total)\DPC Rate"),
        ("cpu_c1", r"\Processor Information(_Total)\% C1 Time"),
        ("cpu_c2", r"\Processor Information(_Total)\% C2 Time"),
        ("cpu_c3", r"\Processor Information(_Total)\% C3 Time"),
        ("mem_cache", r"\Memory\Cache Bytes"),
        ("mem_page_faults", r"\Memory\Page Faults/sec"),
        ("mem_pages", r"\Memory\Pages/sec"),
        ("mem_pages_in", r"\Memory\Pages Input/sec"),
        ("mem_page_reads", r"\Memory\Page Reads/sec"),
        ("mem_page_writes", r"\Memory\Page Writes/sec"),
        ("mem_modified", r"\Memory\Modified Page List Bytes"),
        ("mem_standby_core", r"\Memory\Standby Cache Core Bytes"),
        ("mem_standby_normal", r"\Memory\Standby Cache Normal Priority Bytes"),
        ("mem_standby_reserve", r"\Memory\Standby Cache Reserve Bytes"),
        ("mem_free_zero", r"\Memory\Free & Zero Page List Bytes"),
        ("mem_sys_code", r"\Memory\System Code Total Bytes"),
        ("mem_sys_driver", r"\Memory\System Driver Total Bytes"),
        ("pagefile", r"\Paging File(_Total)\% Usage"),
    ];
    for (key, path) in singles {
        c.single(pdh, Tier::Light, key, path);
    }
    // the System object enumerates every process and thread on each collection (~5 ms):
    // its rates are fine as 2 s averages, so it rides with the heavy tier
    let heavy_singles: &[(&'static str, &str)] = &[
        ("sys_processes", r"\System\Processes"),
        ("sys_threads", r"\System\Threads"),
        ("sys_ctx", r"\System\Context Switches/sec"),
        ("sys_calls", r"\System\System Calls/sec"),
        ("sys_uptime", r"\System\System Up Time"),
        ("sys_queue", r"\System\Processor Queue Length"),
        ("sys_file_read", r"\System\File Read Bytes/sec"),
        ("sys_file_write", r"\System\File Write Bytes/sec"),
        ("sys_exceptions", r"\System\Exception Dispatches/sec"),
    ];
    for (key, path) in heavy_singles {
        c.single(pdh, Tier::Heavy, key, path);
    }
    let slow_singles: &[(&'static str, &str)] = &[
        ("tcp4_conn", r"\TCPv4\Connections Established"),
        ("tcp6_conn", r"\TCPv6\Connections Established"),
        ("tcp_retrans", r"\TCPv4\Segments Retransmitted/sec"),
        ("tcp_segments", r"\TCPv4\Segments/sec"),
        ("power_meter", r"\Power Meter(_Total)\Power"),
    ];
    for (key, path) in slow_singles {
        c.single(pdh, Tier::Slow, key, path);
    }
    let arrays: &[(&'static str, &str)] = &[
        ("cores", r"\Processor Information(*)\% Processor Time"),
        ("cores_perf", r"\Processor Information(*)\% Processor Performance"),
        ("disk_time", r"\PhysicalDisk(*)\% Disk Time"),
        ("disk_idle", r"\PhysicalDisk(*)\% Idle Time"),
        ("disk_read", r"\PhysicalDisk(*)\Disk Read Bytes/sec"),
        ("disk_write", r"\PhysicalDisk(*)\Disk Write Bytes/sec"),
        ("disk_reads", r"\PhysicalDisk(*)\Disk Reads/sec"),
        ("disk_writes", r"\PhysicalDisk(*)\Disk Writes/sec"),
        ("disk_queue", r"\PhysicalDisk(*)\Current Disk Queue Length"),
        ("disk_sec_read", r"\PhysicalDisk(*)\Avg. Disk sec/Read"),
        ("disk_sec_write", r"\PhysicalDisk(*)\Avg. Disk sec/Write"),
    ];
    for (key, path) in arrays {
        c.array(pdh, Tier::Light, key, path);
    }
    // the GPU performance provider is slow to collect (it walks every adapter segment and
    // process): its counters belong to the heavy tier, DXGI gives the live VRAM numbers
    // per-process numbers come from the kernel process table (one call), not from
    // eight wildcard counters that cost ~50 ms per collection
    let heavy: &[(&'static str, &str)] = &[
        ("gpu_dedicated", r"\GPU Adapter Memory(*)\Dedicated Usage"),
        ("gpu_shared", r"\GPU Adapter Memory(*)\Shared Usage"),
        ("gpu_committed", r"\GPU Adapter Memory(*)\Total Committed"),
        ("gpu_engine", r"\GPU Engine(*)\Utilization Percentage"),
        ("gpu_proc_dedicated", r"\GPU Process Memory(*)\Dedicated Usage"),
        // "Shared Usage" counts gigabytes for the window manager that no adapter total knows;
        // what a process really has is what it uses inside and outside the graphics card
        ("gpu_proc_local", r"\GPU Process Memory(*)\Local Usage"),
        ("gpu_proc_nonlocal", r"\GPU Process Memory(*)\Non Local Usage"),
    ];
    for (key, path) in heavy {
        c.array(pdh, Tier::Heavy, key, path);
    }
    let slow: &[(&'static str, &str)] = &[
        ("tz_temp", r"\Thermal Zone Information(*)\High Precision Temperature"),
        ("tz_temp_k", r"\Thermal Zone Information(*)\Temperature"),
        ("tz_passive", r"\Thermal Zone Information(*)\% Passive Limit"),
        ("tz_throttle", r"\Thermal Zone Information(*)\Throttle Reasons"),
        ("vol_free_pct", r"\LogicalDisk(*)\% Free Space"),
        ("vol_free_mb", r"\LogicalDisk(*)\Free Megabytes"),
    ];
    for (key, path) in slow {
        c.array(pdh, Tier::Slow, key, path);
    }
    c
}

// ---- helpers ---------------------------------------------------------------

use crate::when::now as now_unix;

fn zone_friendly(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    let hit = [
        ("CPU", "CPU"),
        ("GFX", "GPU"),
        ("GPU", "GPU"),
        ("PCH", "Chipset (PCH)"),
        ("BAT", "Battery"),
        ("CHG", "Charger"),
        ("SK1", "Skin 1"),
        ("SK2", "Skin 2"),
        ("SKN", "Skin"),
        ("EXT", "External"),
        ("LOC", "Local"),
        ("MSH", "Mesh"),
        ("DDR", "Memory"),
        ("MEM", "Memory"),
        ("VRM", "VRM"),
        ("SSD", "SSD"),
        ("NVM", "NVMe"),
        ("WIF", "Wi-Fi"),
        ("AMB", "Ambient"),
        ("FAN", "Fan"),
    ];
    for (needle, label) in hit {
        if upper.contains(needle) {
            return label.to_owned();
        }
    }
    name.to_owned()
}

fn parse_engine_instance(name: &str) -> Option<(u32, String, String)> {
    // pid_10808_luid_0x00000000_0x00015A3E_phys_0_eng_0_engtype_3D
    let parts: Vec<&str> = name.split('_').collect();
    if parts.len() < 10 || parts[0] != "pid" || parts[2] != "luid" {
        return None;
    }
    let pid = parts[1].parse().ok()?;
    let luid = format!("{}_{}", parts[3], parts[4]).to_ascii_lowercase();
    let engtype = if parts.len() > 10 { parts[10..].join("_") } else { String::new() };
    let engtype = if engtype.is_empty() { "Other".to_owned() } else { engtype };
    Some((pid, luid, engtype))
}

fn parse_proc_mem_instance(name: &str) -> Option<(u32, String)> {
    // pid_10808_luid_0x00000000_0x00015A3E_phys_0
    let parts: Vec<&str> = name.split('_').collect();
    if parts.len() < 5 || parts[0] != "pid" || parts[2] != "luid" {
        return None;
    }
    Some((parts[1].parse().ok()?, format!("{}_{}", parts[3], parts[4]).to_ascii_lowercase()))
}

fn parse_adapter_instance(name: &str) -> Option<String> {
    // luid_0x00000000_0x00015A3E_phys_0
    let parts: Vec<&str> = name.split('_').collect();
    if parts.len() < 3 || parts[0] != "luid" {
        return None;
    }
    Some(format!("{}_{}", parts[1], parts[2]).to_ascii_lowercase())
}

fn by_name(list: &[(String, f64)]) -> HashMap<&str, f64> {
    list.iter().map(|(k, v)| (k.as_str(), *v)).collect()
}

thread_local! {
    static STAGES: std::cell::RefCell<Vec<(&'static str, f64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn stage(name: &'static str, since: &mut Instant) {
    let ms = since.elapsed().as_secs_f64() * 1000.0;
    STAGES.with(|st| st.borrow_mut().push((name, ms)));
    *since = Instant::now();
}

// ---- main loop -------------------------------------------------------------

fn run(shared: Arc<Mutex<Shared>>, interval_ms: Arc<AtomicU64>, ctx: egui::Context, path: PathBuf, flags: Flags) {
    let mut pdh = match (PdhQuery::new(), PdhQuery::new(), PdhQuery::new()) {
        (Some(light), Some(heavy), Some(slow)) => Pdhs { light, heavy, slow },
        _ => {
            shared.lock().unwrap().error = Some("Could not open a PDH performance-counter query.".to_owned());
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
    };
    let counters = register(&mut pdh);
    let mut nvml = NvmlSource::new();
    let dxgi = Dxgi::new();
    let mut battery = win::Battery::open();
    let logical_cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let mut frames = Frames::default();
    // the program in front that draws: the one a person means who has not chosen any
    let mut fps_front = String::new();
    // what is kept of programs that have stopped drawing
    let mut fps_hold = Holder::default();
    let mut net_meter = flows::Meter::default();
    let mut net_counters = flows::Counters::default();
    let mut connections_cache: Vec<ConnSample> = Vec::new();
    let mut connections_at: Option<Instant> = None;
    let mut adapters_cache: Vec<AdapterInfo> = Vec::new();
    let mut wifi_cache: Option<WifiInfo> = None;
    let mut adapters_at: Option<Instant> = None;
    let own_pid = std::process::id();
    #[cfg(feature = "samples")]
    let sample_traffic = crate::sources::flow_samples::start();
    #[cfg(all(feature = "samples", windows))]
    crate::sources::frame_samples::start();
    #[cfg(not(feature = "samples"))]
    let sample_traffic = false;

    let smbios = win::smbios_info().without_fillers();
    let os = win::os();
    // what the counters, the cards, the battery and the board are read from
    let [from_counters, from_cards, from_battery, from_board] = if cfg!(windows) {
        ["Performance counters (PDH)", "DXGI", "Battery class driver", "SMBIOS"]
    } else {
        ["Counters of the kernel (/proc, /sys)", "Graphics drivers (/sys/class/drm)", "Battery (/sys/class/power_supply)", "Board (/sys/class/dmi)"]
    };
    let mut sources = Vec::new();
    sources.push((from_counters.to_owned(), format!("{} single + {} wildcard counters in 3 tiers (1 s / 2 s / 10 s)", counters.singles.len(), counters.arrays.len())));
    match &nvml {
        Some(n) => sources.push(("NVML".to_owned(), format!("driver {} · {} device(s)", n.driver, n.device_count()))),
        None => sources.push(("NVML".to_owned(), "not available (no NVIDIA driver)".to_owned())),
    }
    match &dxgi {
        Some(d) => sources.push((from_cards.to_owned(), format!("{} adapter(s)", d.adapters.len()))),
        None => sources.push((from_cards.to_owned(), "not available".to_owned())),
    }
    sources.push((
        from_battery.to_owned(),
        match &battery {
            Some(b) => format!("{} {}", b.info.manufacturer, b.info.name).trim().to_owned(),
            None => "no battery device".to_owned(),
        },
    ));
    let modules = if smbios.memory.is_empty() && !cfg!(windows) { "the memory modules are for root only".to_owned() } else { format!("{} memory module(s)", smbios.memory.len()) };
    sources.push((from_board.to_owned(), modules));
    if etw::AVAILABLE {
        sources.push(("ETW present trace (FPS)".to_owned(), "opt-in from the FPS tab (needs administrator)".to_owned()));
    }

    let (minidumps, memory_dmp_unix) = win::crash_dumps();
    let charge = {
        let set = crate::engine::settings();
        charge::offer(&smbios, &set.charge_known, &set.charge_refused)
    };
    let info = StaticInfo {
        charge,
        card_fans: nvml.as_ref().is_some_and(|n| n.has_fans()),
        card_clocks: nvml.as_ref().filter(|_| crate::hold::KEEPER).map(|n| n.clock_steps()).unwrap_or_default(),
        own_fans: fans::readable(&smbios),
        pending_reboot: win::pending_reboot(),
        minidumps,
        memory_dmp_unix,
        host: win::host_name(),
        user: std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default(),
        os_name: os.name,
        os_version: os.version,
        os_build: os.build,
        logical_cpus,
        cpu_name: Some(win::cpu_name()).filter(|name| !name.is_empty()).unwrap_or_else(|| smbios.cpu_version.clone()),
        battery: battery.as_ref().map(|b| b.info.clone()).unwrap_or_default(),
        boot_unix: Some(now_unix() - win::uptime_seconds()),
        history_path: path.display().to_string(),
        smbios,
        specs: crate::specs::collect(),
        sources,
    };
    #[cfg(feature = "samples")]
    let info = {
        let mut info = info;
        crate::sources::demo::info(&mut info);
        info
    };
    let info = Arc::new(info);
    {
        let mut guard = shared.lock().unwrap();
        guard.info = Arc::clone(&info);
        guard.status = "Live".to_owned();
    }

    let mut seq: u64 = 0;
    let mut first = true;
    let mut last_save = Instant::now();
    let mut name_cache: HashMap<u32, String> = HashMap::new();
    let mut plan_cache = (String::new(), "");
    let mut plan_at: Option<Instant> = None;
    let mut heavy_cache = HeavyCache { cards: Cards::list(), ..Default::default() };
    let mut own_fans = if info.own_fans { fans::Own::open().ok() } else { None };
    let (mut turns, mut turns_at): (Option<[u16; 2]>, Option<Instant>) = (None, None);
    let timing_log = std::env::var_os("GPU_WIDGET_TIMING").is_some();
    let mut worker = crate::engine::Worker::default();
    let mut keeper = crate::longterm::Keeper::default();
    // without NVML the GPU load itself comes from the per-engine counters: keep it moving
    let lean_heavy_ms = if nvml.is_some() { 10_000 } else { 4000 };

    loop {
        let started = Instant::now();
        let interval_now = interval_ms.load(Ordering::Relaxed);
        let lean = flags.lean.load(Ordering::Relaxed);
        // in the background and in widget-only mode the expensive tiers are read far less often
        let heavy_every = ((if lean { lean_heavy_ms } else { 2000 }) / interval_now.max(250)).max(1);
        let slow_every = ((if lean { 30_000 } else { 10_000 }) / interval_now.max(250)).max(1);
        let heavy = first || seq % heavy_every == 0;
        let slow = first || seq % slow_every == 0;
        let t_collect = Instant::now();
        pdh.light.collect();
        let light_ms = t_collect.elapsed().as_secs_f64() * 1000.0;
        if heavy {
            pdh.heavy.collect();
        }
        let heavy_ms = t_collect.elapsed().as_secs_f64() * 1000.0 - light_ms;
        if slow {
            pdh.slow.collect();
        }
        let slow_ms = t_collect.elapsed().as_secs_f64() * 1000.0 - light_ms - heavy_ms;
        if timing_log && (heavy || slow) {
            let line = format!("pdh seq {seq}: light {light_ms:.1} ms, heavy {heavy_ms:.1} ms, slow {slow_ms:.1} ms\n");
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("gpu-widget-timing.log")).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
        // FPS capture is opt-in: it runs while the UI wants it
        frames.tend(flags.want_fps.load(Ordering::Relaxed), !first);
        if first {
            // Rate counters need two collections.
            first = false;
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        if plan_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
            plan_cache = (win::power_plan_name().unwrap_or_default(), powermode::chosen_label());
            plan_at = Some(Instant::now());
        }
        let t_collect = started.elapsed();
        let want_raw = flags.want_raw.load(Ordering::Relaxed);
        let mut snapshot = build_snapshot(&pdh, &counters, &mut nvml, dxgi.as_ref(), &mut battery, logical_cpus, &mut name_cache, heavy, slow, want_raw, &mut heavy_cache);
        if timing_log {
            let line = format!(
                "seq {seq} heavy {heavy}: collect {:.1} ms, build {:.1} ms, stages {}\n",
                t_collect.as_secs_f64() * 1000.0,
                (started.elapsed() - t_collect).as_secs_f64() * 1000.0,
                STAGES.with(|st| st.borrow().iter().map(|(n, ms)| format!("{n}={ms:.1}")).collect::<Vec<_>>().join(" "))
            );
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("gpu-widget-timing.log")).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
        snapshot.seq = seq;
        snapshot.fps = read_frames(&frames, &mut fps_front, &mut fps_hold, own_pid, &snapshot.processes, &mut name_cache, &heavy_cache.thread_pct);
        heavy_cache.drawing = snapshot.fps.processes.iter().filter(|p| !p.compositor && p.paused.is_none()).map(|p| p.pid).collect();
        // link quality from the probe thread
        snapshot.net_quality = flags.probe.stats.lock().map(|s| s.clone()).unwrap_or_default();
        // what each program moves: from the ETW capture once it reports, else from Windows' own counters
        snapshot.net_ends_available = frames.transfers() || sample_traffic;
        snapshot.net_apps_available = if snapshot.net_ends_available || lean {
            net_counters = flows::Counters::default();
            snapshot.net_ends_available
        } else {
            net_counters.read(&snapshot.processes, &connections_cache)
        };
        if snapshot.net_apps_available {
            snapshot.net_apps = net_meter.read(12);
            if heavy {
                flows::tidy(&snapshot.processes);
            }
        }
        // connection table every 2 s (no administrator needed)
        if (!lean || crate::worldmap::on_screen()) && connections_at.map(|t| t.elapsed() >= Duration::from_millis(1900)).unwrap_or(true) {
            connections_cache = crate::sources::net::connections();
            connections_at = Some(Instant::now());
        }
        snapshot.connections = connections_cache.clone();
        // adapter inventory + Wi-Fi link every 10 s
        if adapters_at.map(|t| t.elapsed() >= Duration::from_secs(10)).unwrap_or(true) {
            adapters_cache = crate::sources::net::adapters();
            flows::set_own(adapters_cache.iter().flat_map(|a| a.addresses.iter().copied()).collect());
            wifi_cache = crate::sources::net::wifi();
            adapters_at = Some(Instant::now());
        }
        snapshot.adapters = adapters_cache.clone();
        snapshot.wifi = wifi_cache.clone();
        snapshot.power.plan_name = plan_cache.0.clone();
        snapshot.power.overlay_mode = powermode::in_force().to_owned();
        snapshot.power.mode_chosen = plan_cache.1;
        if info.charge.is_some() || info.card_fans || !info.card_clocks.is_empty() {
            snapshot.keeper = keeper::state();
        }
        if info.own_fans {
            if !lean && turns_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(5)) {
                turns_at = Some(Instant::now());
                // Pulse asks itself when it has the rights, else the keeper answers for the next reading
                match &mut own_fans {
                    Some(own) => turns = own.speeds().ok(),
                    None => {
                        turns = snapshot.keeper.as_ref().and_then(|keeper| keeper.turns);
                        if snapshot.keeper.is_some() && crate::engine::get().is_some_and(|s| s.persist) {
                            keeper::send(keeper::Order::Turns);
                        }
                    }
                }
            }
            snapshot.fan_turns = turns;
        }
        snapshot.sample_ms = started.elapsed().as_secs_f32() * 1000.0;
        #[cfg(feature = "samples")]
        crate::sources::demo::snapshot(&mut snapshot);
        worker.tick(&snapshot, &info);
        let values = history::extract(&snapshot);
        let (now, on_battery) = (snapshot.t_unix, snapshot.power.ac_online == Some(false));
        let mut to_save = None;
        {
            let mut guard = shared.lock().unwrap();
            guard.history.push(snapshot.t_unix, &values);
            guard.latest = Arc::new(snapshot);
            if last_save.elapsed() > HISTORY_SAVE_EVERY {
                if flags.save_history.load(Ordering::Relaxed) {
                    to_save = Some(guard.history.encode());
                }
                last_save = Instant::now();
            }
        }
        if let Some(bytes) = to_save {
            let _ = history::write_file(&path, &bytes);
        }
        if crate::engine::get().is_some_and(|s| s.persist) {
            let set = crate::engine::settings();
            let rules = crate::longterm::Rules {
                black_box: set.save_history,
                days: set.long_history.then_some(set.long_history_days),
                sparing: on_battery,
            };
            keeper.tick(now, &values, &shared, rules);
        }
        // new readings show at once, wherever something of Pulse is on the screen
        crate::sources::osd::wake();
        if !flags.quiet.load(Ordering::Relaxed) {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            if crate::engine::settings().widget_visible {
                ctx.request_repaint_of(crate::widget_window::viewport_id());
            }
        }
        seq += 1;

        let interval = Duration::from_millis(interval_ms.load(Ordering::Relaxed));
        let elapsed = started.elapsed();
        if elapsed < interval {
            std::thread::sleep(interval - elapsed);
        }
    }
}

/// The main one of several programs: the one in front, unless it draws only now and then while another
/// one draws all the time, or did so until it was minimised (a game behind a chat window). It stays
/// the main one for as long as nothing better comes along.
fn meant(programs: &[&FpsProcess], in_front: Option<String>, meant: &str) -> String {
    let weight_of = |name: &str| programs.iter().filter(|p| p.name == name).map(|p| p.weight()).max();
    let mut best = meant.to_owned();
    if let Some(name) = in_front.filter(|name| weight_of(name).is_some() && weight_of(name) >= weight_of(&best)) {
        best = name;
    }
    let weight = weight_of(&best);
    if weight < Some(2) {
        let better = programs.iter().filter(|p| weight.is_none() || p.weight() >= 2);
        if let Some(program) = better.max_by(|a, b| a.weight().cmp(&b.weight()).then(a.fps.total_cmp(&b.fps))) {
            best = program.name.clone();
        }
    }
    best
}

/// The programs one of which is the main one: the watched ones that have numbers, else all but the
/// desktop itself and those that come to the front without being meant (taskbar, menus, search).
fn candidates<'a>(list: &'a [FpsProcess], settings: &crate::settings::UserSettings) -> Vec<&'a FpsProcess> {
    const SHELL: [&str; 6] = ["explorer", "SearchHost", "StartMenuExperienceHost", "ShellExperienceHost", "ShellHost", "TextInputHost"];
    let watched: Vec<&FpsProcess> = list.iter().filter(|p| settings.fps_slot(&p.name).is_some()).collect();
    if !watched.is_empty() {
        return watched;
    }
    list.iter().filter(|p| !p.compositor && !SHELL.iter().any(|shell| shell.eq_ignore_ascii_case(&p.name))).collect()
}

/// What the capture of the frames has to say.
fn read_frames(
    frames: &Frames,
    front: &mut String,
    hold: &mut Holder,
    own_pid: u32,
    processes: &[ProcSample],
    names: &mut HashMap<u32, String>,
    threads: &HashMap<u32, f32>,
) -> FpsState {
    let mut name_of = |pid: u32| {
        processes.iter().find(|p| p.pid == pid).map(|p| p.name.clone()).unwrap_or_else(|| {
            names
                .entry(pid)
                .or_insert_with(|| {
                    win::process_image_name(pid)
                        .map(|p| p.rsplit(['\\', '/']).next().unwrap_or(&p).trim_end_matches(".exe").to_owned())
                        .unwrap_or_else(|| format!("PID {pid}"))
                })
                .clone()
        })
    };
    let mut list: Vec<FpsProcess> = frames
        .samples(own_pid)
        .into_iter()
        .map(|s| {
            let name = name_of(s.pid);
            FpsProcess {
                pid: s.pid,
                compositor: name.eq_ignore_ascii_case("dwm"),
                name,
                fps: s.fps,
                source: match s.source {
                    Source::Dxgi => "DXGI",
                    Source::D3d9 => "D3D9",
                    Source::Kernel => "kernel",
                },
                thread_pct: threads.get(&s.pid).copied(),
                minute: s.minute,
                last: s.last,
                rest: s.rest,
                paused: None,
            }
        })
        .collect();
    let settings = crate::engine::settings();
    let world = World {
        watched: &|name| settings.fps_slot(name).is_some(),
        runs: &|pid, name| processes.is_empty() || processes.iter().any(|p| p.pid == pid && p.name.eq_ignore_ascii_case(name)),
        frames: &|pid, until| etw::recent_frames(pid, 10.0, Some(until)),
    };
    hold.settle(frames.running(), crate::when::now(), &mut list, &world);
    if frames.running() {
        // by name: the window of a browser belongs to another process than its frames
        let in_front = win::program_in_front().filter(|pid| *pid != own_pid).map(&mut name_of);
        *front = meant(&candidates(&list, &settings), in_front, front);
    }
    let place = |p: &FpsProcess| {
        let watched = settings.fps_slot(&p.name).is_some();
        (p.name != *front, !watched, p.compositor, std::cmp::Reverse(p.weight()))
    };
    list.sort_by(|a, b| place(a).cmp(&place(b)).then(b.fps.total_cmp(&a.fps)));
    FpsState {
        running: frames.running(),
        heard: frames.heard(),
        needs_admin: *frames.status() == FpsStatus::NeedsAdmin,
        error: match frames.status() {
            FpsStatus::Error(code) if !frames.running() => Some(*code),
            _ => None,
        },
        processes: list,
    }
}

#[derive(Default)]
struct HeavyCache {
    processes: HashMap<String, ProcSample>,
    raw: Vec<(String, f64)>,
    /// Physical drive index -> health (refreshed every ~30 s).
    drive_health: HashMap<u32, Option<DriveHealth>>,
    drive_health_at: Option<Instant>,
    /// pid -> (t_unix, private bytes) samples over the last 10 minutes.
    proc_history: HashMap<u32, std::collections::VecDeque<(f64, u64)>>,
    /// Previous kernel process table (for the per-process rates) and when it was read.
    proc_prev: HashMap<u32, crate::sources::win::ProcRow>,
    proc_table_at: Option<Instant>,
    proc_buffer: Vec<u8>,
    /// The programs that draw, what each of their threads has used so far (100 ns) and how busy the
    /// busiest one was, in % of one processor thread.
    drawing: Vec<u32>,
    thread_times: HashMap<(u32, u32), u64>,
    thread_pct: HashMap<u32, f32>,
    /// Previous interface table (for the network rates) and when it was read.
    if_prev: HashMap<u64, crate::sources::net::IfRow>,
    if_table_at: Option<Instant>,
    adapter_engines: HashMap<String, HashMap<String, f32>>,
    proc_engines: HashMap<(String, u32), HashMap<String, f32>>,
    proc_mem: HashMap<(String, u32), (u64, u64)>,
    /// Tells which graphics cards are switched off at the moment.
    cards: Cards,
    /// Adapter -> how much of its memory one program may use.
    budgets: HashMap<String, MemoryInfo>,
}

#[allow(clippy::too_many_arguments)]
fn build_snapshot(
    pdh: &Pdhs,
    c: &Counters,
    nvml: &mut Option<NvmlSource>,
    dxgi: Option<&Dxgi>,
    battery: &mut Option<win::Battery>,
    logical_cpus: usize,
    name_cache: &mut HashMap<u32, String>,
    heavy: bool,
    slow: bool,
    want_raw: bool,
    heavy_cache: &mut HeavyCache,
) -> Snapshot {
    let mut snap = Snapshot {
        t_unix: now_unix(),
        ..Default::default()
    };
    STAGES.with(|st| st.borrow_mut().clear());
    let mut clock = Instant::now();

    // ---- thermal zones (slow tier; PDH returns the last collected values) ----
    let tz_hp = c.arr(pdh, "tz_temp");
    let tz_k = c.arr(pdh, "tz_temp_k");
    let tz_passive_raw = c.arr(pdh, "tz_passive");
    let tz_throttle_raw = c.arr(pdh, "tz_throttle");
    let tz_passive = by_name(&tz_passive_raw);
    let tz_throttle = by_name(&tz_throttle_raw);
    let tz_k_map = by_name(&tz_k);
    let zone_source: Vec<(String, f64)> = if !tz_hp.is_empty() {
        tz_hp.iter().map(|(n, v)| (n.clone(), v / 10.0)).collect()
    } else {
        tz_k.clone()
    };
    let mut zones: Vec<ThermalZone> = zone_source
        .iter()
        .map(|(inst, kelvin)| {
            let kelvin = if *kelvin <= 0.0 { tz_k_map.get(inst.as_str()).copied().unwrap_or(0.0) } else { *kelvin };
            let celsius = kelvin as f32 - 273.15;
            let name = inst.trim_start_matches('\\').trim_start_matches("_TZ.").to_owned();
            ThermalZone {
                friendly: zone_friendly(&name),
                name,
                temp_c: (celsius > 1.0 && celsius < 200.0).then_some(celsius),
                passive_limit: tz_passive.get(inst.as_str()).map(|v| *v as f32),
                throttle_reasons: tz_throttle.get(inst.as_str()).map(|v| *v as f32),
            }
        })
        .collect();
    zones.sort_by(|a, b| a.name.cmp(&b.name));
    let zone_temp = |needle: &str| -> Option<f32> {
        zones
            .iter()
            .find(|z| z.name.to_ascii_uppercase().contains(needle))
            .and_then(|z| z.temp_c)
    };

    stage("thermal", &mut clock);
    // ---- CPU ----
    let base_mhz = c.getf(pdh, "cpu_freq");
    let perf = c.getf(pdh, "cpu_perf");
    let mut core_rows: Vec<(u32, u32, f32)> = c
        .arr(pdh, "cores")
        .iter()
        .filter_map(|(n, v)| {
            let (g, i) = n.split_once(',')?;
            Some((g.parse().ok()?, i.parse().ok()?, *v as f32))
        })
        .collect();
    core_rows.sort_by_key(|(g, i, _)| (*g, *i));
    let perf_raw = c.arr(pdh, "cores_perf");
    let perf_map = by_name(&perf_raw);
    let cores_perf: Vec<f32> = core_rows
        .iter()
        .map(|(g, i, _)| perf_map.get(format!("{g},{i}").as_str()).map(|v| *v as f32).unwrap_or(f32::NAN))
        .collect();
    snap.cpu = CpuSample {
        load: c.getf(pdh, "cpu_time").or_else(|| c.getf(pdh, "cpu_utility")).map(|v| v.min(100.0)),
        // counted from the base clock, so turbo goes past 100
        utility: c.getf(pdh, "cpu_utility"),
        perf_pct: perf,
        base_mhz,
        freq_mhz: match (base_mhz, perf) {
            (Some(b), Some(p)) => Some(b * p / 100.0),
            _ => None,
        },
        user: c.getf(pdh, "cpu_user"),
        privileged: c.getf(pdh, "cpu_priv"),
        interrupt: c.getf(pdh, "cpu_irq"),
        dpc: c.getf(pdh, "cpu_dpc"),
        interrupts_ps: c.getf(pdh, "cpu_irq_rate"),
        dpc_rate: c.getf(pdh, "cpu_dpc_rate"),
        c1: c.getf(pdh, "cpu_c1"),
        c2: c.getf(pdh, "cpu_c2"),
        c3: c.getf(pdh, "cpu_c3"),
        queue_len: c.getf(pdh, "sys_queue"),
        cores: core_rows.iter().map(|(_, _, v)| v.min(100.0)).collect(),
        cores_perf,
        temp_c: zone_temp("CPU"),
    };

    stage("cpu", &mut clock);
    // ---- memory ----
    let status = win::memory_status();
    let perf_info = win::performance_info();
    let mut mem = MemSample::default();
    if let Some(s) = status {
        mem.total = s.total;
        mem.available = s.available;
        mem.used = s.total.saturating_sub(s.available);
        mem.load_pct = s.load_pct as f32;
        mem.pagefile_total = s.pagefile_total;
        mem.pagefile_available = s.pagefile_available;
    }
    if let Some(p) = perf_info {
        mem.commit_total = p.commit_total;
        mem.commit_limit = p.commit_limit;
        mem.commit_peak = p.commit_peak;
        mem.system_cache = p.system_cache;
        mem.kernel_total = p.kernel_total;
        mem.kernel_paged = p.kernel_paged;
        mem.kernel_nonpaged = p.kernel_nonpaged;
        mem.page_size = p.page_size;
        mem.handles = p.handles;
        mem.processes = p.processes;
        mem.threads = p.threads;
    }
    mem.cache_bytes = c.get(pdh, "mem_cache");
    mem.modified = c.get(pdh, "mem_modified");
    mem.standby_core = c.get(pdh, "mem_standby_core");
    mem.standby_normal = c.get(pdh, "mem_standby_normal");
    mem.standby_reserve = c.get(pdh, "mem_standby_reserve");
    mem.free_zero = c.get(pdh, "mem_free_zero");
    mem.sys_code = c.get(pdh, "mem_sys_code");
    mem.sys_driver = c.get(pdh, "mem_sys_driver");
    mem.page_faults_ps = c.getf(pdh, "mem_page_faults");
    mem.pages_ps = c.getf(pdh, "mem_pages");
    mem.hard_faults_ps = c.getf(pdh, "mem_pages_in");
    mem.page_reads_ps = c.getf(pdh, "mem_page_reads");
    mem.page_writes_ps = c.getf(pdh, "mem_page_writes");
    mem.pagefile_pct = c.getf(pdh, "pagefile");
    snap.mem = mem;

    // ---- system counters ----
    snap.system = SystemCounters {
        processes: c.getf(pdh, "sys_processes"),
        threads: c.getf(pdh, "sys_threads"),
        // summed from the kernel process table (the PDH _Total counter walks every process: ~9 ms)
        handles: Some(heavy_cache.proc_prev.values().map(|p| p.handles as f32).sum::<f32>()).filter(|v| *v > 0.0),
        context_switches_ps: c.getf(pdh, "sys_ctx"),
        syscalls_ps: c.getf(pdh, "sys_calls"),
        uptime_s: c.get(pdh, "sys_uptime").or(Some(win::uptime_seconds())),
        file_read_bps: c.get(pdh, "sys_file_read"),
        file_write_bps: c.get(pdh, "sys_file_write"),
        exceptions_ps: c.getf(pdh, "sys_exceptions"),
        tcp4_connections: c.getf(pdh, "tcp4_conn"),
        tcp6_connections: c.getf(pdh, "tcp6_conn"),
        tcp_retransmits_ps: c.getf(pdh, "tcp_retrans"),
        tcp_segments_ps: c.getf(pdh, "tcp_segments"),
    };

    stage("mem+sys", &mut clock);
    // ---- disks ----
    let mut disks: HashMap<String, DiskSample> = HashMap::new();
    let mut disk_field = |key: &str, set: fn(&mut DiskSample, f64)| {
        for (name, v) in c.arr(pdh, key) {
            let entry = disks.entry(name.clone()).or_insert_with(|| DiskSample {
                name: name.clone(),
                ..Default::default()
            });
            set(entry, v);
        }
    };
    disk_field("disk_time", |d, v| d.busy_pct = Some(v as f32));
    disk_field("disk_idle", |d, v| d.idle_pct = Some(v as f32));
    disk_field("disk_read", |d, v| d.read_bps = Some(v));
    disk_field("disk_write", |d, v| d.write_bps = Some(v));
    disk_field("disk_reads", |d, v| d.reads_ps = Some(v as f32));
    disk_field("disk_writes", |d, v| d.writes_ps = Some(v as f32));
    disk_field("disk_queue", |d, v| d.queue = Some(v as f32));
    disk_field("disk_sec_read", |d, v| d.read_latency_ms = Some((v * 1000.0) as f32));
    disk_field("disk_sec_write", |d, v| d.write_latency_ms = Some((v * 1000.0) as f32));
    let mut disks: Vec<DiskSample> = disks.into_values().collect();
    disks.sort_by(|a, b| (a.name == "_Total").cmp(&(b.name == "_Total")).then(a.name.cmp(&b.name)));
    let refresh_health = heavy_cache.drive_health_at.map(|t| t.elapsed() > Duration::from_secs(30)).unwrap_or(true);
    if refresh_health {
        heavy_cache.drive_health_at = Some(Instant::now());
        for d in &disks {
            if let Some(index) = d.name.split_whitespace().next().and_then(|n| n.parse::<u32>().ok()) {
                heavy_cache.drive_health.insert(index, win::drive_health(index));
            }
        }
    }
    for d in disks.iter_mut() {
        if let Some(index) = d.name.split_whitespace().next().and_then(|n| n.parse::<u32>().ok()) {
            d.health = heavy_cache.drive_health.get(&index).cloned().flatten();
        }
    }
    snap.disks = disks;

    let free_pct_raw = c.arr(pdh, "vol_free_pct");
    let free_pct = by_name(&free_pct_raw);
    let mut volumes: Vec<VolumeSample> = c
        .arr(pdh, "vol_free_mb")
        .into_iter()
        .filter(|(n, _)| win::is_volume(n))
        .map(|(n, mb)| VolumeSample {
            free_pct: free_pct.get(n.as_str()).map(|v| *v as f32),
            free_mb: Some(mb),
            name: n,
        })
        .collect();
    volumes.sort_by(|a, b| a.name.cmp(&b.name));
    snap.volumes = volumes;

    stage("disks", &mut clock);
    // ---- network: the kernel interface table (one cheap call) instead of the PDH
    // "Network Interface" object, which costs ~20 ms per collection ----
    let rows = crate::sources::net::if_table();
    let now_wall = Instant::now();
    let dt = heavy_cache.if_table_at.map(|t| now_wall.duration_since(t).as_secs_f64()).unwrap_or(0.0);
    let mut nets: Vec<NetSample> = Vec::with_capacity(rows.len());
    for r in &rows {
        let prev = heavy_cache.if_prev.get(&r.luid);
        let rate = |cur: u64, old: u64| if dt > 0.05 { Some(cur.saturating_sub(old) as f64 / dt) } else { None };
        nets.push(NetSample {
            name: r.description.clone(),
            rx_bps: prev.and_then(|p| rate(r.in_octets, p.in_octets)),
            tx_bps: prev.and_then(|p| rate(r.out_octets, p.out_octets)),
            bandwidth_bps: (r.rx_speed_bps > 0 || !r.up).then_some(r.rx_speed_bps as f64 / 8.0),
            packets_rx_ps: prev.and_then(|p| rate(r.in_packets, p.in_packets)).map(|v| v as f32),
            packets_tx_ps: prev.and_then(|p| rate(r.out_packets, p.out_packets)).map(|v| v as f32),
            errors_rx: Some(r.in_errors as f32),
            discards_rx: Some(r.in_discards as f32),
            out_queue: Some(r.out_queue as f32),
            ..Default::default()
        });
    }
    heavy_cache.if_prev = rows.into_iter().map(|r| (r.luid, r)).collect();
    heavy_cache.if_table_at = Some(now_wall);
    nets.sort_by(|a, b| {
        let ta = a.rx_bps.unwrap_or(0.0) + a.tx_bps.unwrap_or(0.0);
        let tb = b.rx_bps.unwrap_or(0.0) + b.tx_bps.unwrap_or(0.0);
        tb.partial_cmp(&ta).unwrap().then(a.name.cmp(&b.name))
    });
    snap.nets = nets;

    stage("net", &mut clock);
    // ---- processes ----
    let mut procs: HashMap<String, ProcSample> = if heavy { HashMap::new() } else { heavy_cache.processes.clone() };
    if heavy {
        // rates are differences against the previous table (cpu time, I/O bytes, faults)
        let cpus = logical_cpus.max(1) as f64;
        let now_wall = Instant::now();
        let dt = heavy_cache.proc_table_at.map(|t| now_wall.duration_since(t).as_secs_f64()).unwrap_or(0.0).max(1e-3);
        let rows = crate::sources::win::process_table(&mut heavy_cache.proc_buffer);
        let mut prev = std::mem::take(&mut heavy_cache.proc_prev);
        // a limit pauses programs for moments; that is not what "paused" means
        let held_back = crate::limits::pausing();
        for r in rows {
            if r.pid == 0 {
                continue;
            }
            let key = format!("{}:{}", r.name, r.pid);
            let (cpu_pct, io_read_bps, io_write_bps) = match prev.remove(&r.pid) {
                Some(p) if heavy_cache.proc_table_at.is_some() => (
                    ((r.cpu_100ns.saturating_sub(p.cpu_100ns)) as f64 / 1e7 / dt / cpus * 100.0) as f32,
                    r.read_bytes.saturating_sub(p.read_bytes) as f64 / dt,
                    r.write_bytes.saturating_sub(p.write_bytes) as f64 / dt,
                ),
                _ => (0.0, 0.0, 0.0),
            };
            procs.insert(
                key,
                ProcSample {
                    name: r.name.clone(),
                    pid: r.pid,
                    parent_pid: Some(r.parent_pid),
                    cpu_pct,
                    ws_private: r.working_set_private,
                    ws: r.working_set,
                    private_bytes: r.private_bytes,
                    io_read_bps,
                    io_write_bps,
                    threads: r.threads,
                    handles: r.handles,
                    elapsed_s: if r.created_unix > 0.0 { (snap.t_unix - r.created_unix).max(0.0) } else { 0.0 },
                    suspended: r.suspended && !held_back.contains(&r.pid),
                    ..Default::default()
                },
            );
            heavy_cache.proc_prev.insert(r.pid, r);
        }
        heavy_cache.proc_table_at = Some(now_wall);
        let mut used = HashMap::new();
        heavy_cache.thread_pct.clear();
        for (pid, thread, time) in win::thread_times(&heavy_cache.proc_buffer, &heavy_cache.drawing) {
            if let Some(before) = heavy_cache.thread_times.get(&(pid, thread)) {
                let pct = (time.saturating_sub(*before) as f64 / 1e7 / dt * 100.0).min(100.0) as f32;
                let busiest = heavy_cache.thread_pct.entry(pid).or_default();
                *busiest = busiest.max(pct);
            }
            used.insert((pid, thread), time);
        }
        heavy_cache.thread_times = used;
        let now = snap.t_unix;
        for p in procs.values_mut() {
            p.gpu_pct = 0.0;
            p.gpu_engine.clear();
            p.gpu_dedicated = 0;
            p.gpu_shared = 0;
            let hist = heavy_cache.proc_history.entry(p.pid).or_default();
            if hist.back().map(|(t, _)| now - t >= 10.0).unwrap_or(true) {
                hist.push_back((now, p.private_bytes));
            }
            while hist.front().map(|(t, _)| now - t > 600.0).unwrap_or(false) {
                hist.pop_front();
            }
            if let (Some((t0, b0)), Some((t1, b1))) = (hist.front(), hist.back()) {
                if t1 - t0 >= 60.0 {
                    p.private_growth = Some(*b1 as i64 - *b0 as i64);
                    p.growth_span_s = (t1 - t0) as f32;
                }
            }
        }
        let live: std::collections::HashSet<u32> = procs.values().map(|p| p.pid).collect();
        heavy_cache.proc_history.retain(|pid, _| live.contains(pid));
        heavy_cache.processes = procs.clone();
    }
    let mut pid_names: HashMap<u32, String> = procs.values().map(|p| (p.pid, p.name.clone())).collect();

    stage("procs", &mut clock);
    // ---- GPU (vendor independent) ----
    if heavy {
        let mut adapter_engines: HashMap<String, HashMap<String, f32>> = HashMap::new();
        let mut proc_engines: HashMap<(String, u32), HashMap<String, f32>> = HashMap::new();
        for (inst, v) in c.arr(pdh, "gpu_engine") {
            let Some((pid, luid, engtype)) = parse_engine_instance(&inst) else {
                continue;
            };
            let v = v as f32;
            *adapter_engines.entry(luid.clone()).or_default().entry(engtype.clone()).or_default() += v;
            *proc_engines.entry((luid, pid)).or_default().entry(engtype).or_default() += v;
        }
        // (dedicated, shared) per adapter and process
        let mut proc_mem: HashMap<(String, u32), (u64, u64)> = HashMap::new();
        for key in ["gpu_proc_local", "gpu_proc_nonlocal", "gpu_proc_dedicated"] {
            for (inst, v) in c.arr(pdh, key) {
                if let Some((pid, luid)) = parse_proc_mem_instance(&inst) {
                    let entry = proc_mem.entry((luid, pid)).or_default();
                    if key == "gpu_proc_dedicated" {
                        // read last: the rest of the sum is what lies in shared memory
                        entry.0 = v as u64;
                        entry.1 = entry.1.saturating_sub(entry.0);
                    } else {
                        entry.1 += v as u64;
                    }
                }
            }
        }
        heavy_cache.adapter_engines = adapter_engines;
        heavy_cache.proc_engines = proc_engines;
        heavy_cache.proc_mem = proc_mem;
    }
    let adapter_engines = &heavy_cache.adapter_engines;
    let proc_engines = &heavy_cache.proc_engines;
    let proc_mem = &heavy_cache.proc_mem;
    let mut adapter_mem: HashMap<String, (Option<u64>, Option<u64>, Option<u64>)> = HashMap::new();
    for (key, slot) in [("gpu_dedicated", 0usize), ("gpu_shared", 1), ("gpu_committed", 2)] {
        for (inst, v) in c.arr(pdh, key) {
            if let Some(luid) = parse_adapter_instance(&inst) {
                let entry = adapter_mem.entry(luid).or_default();
                match slot {
                    0 => entry.0 = Some(v as u64),
                    1 => entry.1 = Some(v as u64),
                    _ => entry.2 = Some(v as u64),
                }
            }
        }
    }
    stage("gpu-pdh", &mut clock);
    let mut gpus: Vec<GpuSample> = Vec::new();
    if let Some(d) = dxgi {
        for (i, a) in d.adapters.iter().enumerate() {
            if a.software {
                continue;
            }
            // a card that sleeps is left alone: every question would switch it on
            let asleep = heavy_cache.cards.asleep(a.vendor_id, a.device_id);
            if slow && !asleep {
                if let Some(budget) = d.memory(i) {
                    heavy_cache.budgets.insert(a.luid.clone(), budget);
                }
            }
            let mem = heavy_cache.budgets.get(&a.luid);
            gpus.push(GpuSample {
                asleep,
                name: a.name.clone(),
                vendor: vendor_name(a.vendor_id).to_owned(),
                vendor_id: a.vendor_id,
                device_id: a.device_id,
                luid: a.luid.clone(),
                dedicated_total: a.dedicated_video,
                shared_total: a.shared_system,
                local_budget: mem.map(|m| m.local_budget),
                nonlocal_budget: mem.map(|m| m.nonlocal_budget),
                ..Default::default()
            });
        }
    }
    for luid in adapter_engines.keys().chain(adapter_mem.keys()) {
        if !gpus.iter().any(|g| &g.luid == luid) && adapter_mem.get(luid).map(|m| m.0.unwrap_or(0) + m.1.unwrap_or(0) > 1 << 20).unwrap_or(true) {
            gpus.push(GpuSample {
                name: format!("GPU {}", luid),
                vendor: "Unknown vendor".to_owned(),
                luid: luid.clone(),
                ..Default::default()
            });
        }
    }
    // NVIDIA deep data: match NVML devices to adapters by name.
    let mut nvml_used: Vec<bool> = Vec::new();
    if let Some(n) = nvml.as_mut() {
        nvml_used = vec![false; n.device_count()];
        for gpu in gpus.iter_mut() {
            if gpu.vendor_id != 0x10DE && !gpu.name.to_ascii_uppercase().contains("NVIDIA") {
                continue;
            }
            let mut matched = (0..n.device_count())
                .find(|i| !nvml_used[*i] && n.device_name(*i).trim().eq_ignore_ascii_case(gpu.name.trim()));
            if matched.is_none() {
                matched = (0..n.device_count()).find(|i| !nvml_used[*i]);
            }
            if let Some(i) = matched {
                nvml_used[i] = true;
                let working = adapter_engines.get(&gpu.luid).is_some_and(|engines| engines.values().any(|pct| *pct >= 0.5));
                gpu.nvml = if gpu.asleep { n.resting(i) } else { n.sample(i, working) };
            }
        }
    }
    let _ = nvml_used;
    stage("dxgi+nvml", &mut clock);
    for gpu in gpus.iter_mut() {
        if let Some(engines) = adapter_engines.get(&gpu.luid) {
            let mut list: Vec<(String, f32)> = engines.iter().map(|(k, v)| (k.clone(), v.min(100.0))).collect();
            list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
            gpu.load = list.iter().map(|(_, v)| *v).fold(None, |acc: Option<f32>, v| Some(acc.map_or(v, |a| a.max(v))));
            gpu.engines = list;
        } else {
            gpu.load = Some(0.0);
        }
        if let Some((ded, sh, com)) = adapter_mem.get(&gpu.luid) {
            gpu.dedicated_used = *ded;
            gpu.shared_used = *sh;
            gpu.committed = *com;
        }
        if let (true, Some(n)) = (gpu.asleep, gpu.nvml.as_mut()) {
            // Windows' own count, which does not wake the card
            n.mem_used = gpu.dedicated_used;
        }
        #[cfg(windows)]
        if gpu.nvml.is_none() {
            gpu.zone_temp_c = zone_temp("GFX").or_else(|| zone_temp("GPU"));
        }
        #[cfg(not(windows))]
        crate::sources::dxgi::complete(gpu);
        // per-process rows on this adapter
        let mut rows: HashMap<u32, GpuProc> = HashMap::new();
        for ((luid, pid), engines) in proc_engines.iter() {
            if luid != &gpu.luid {
                continue;
            }
            let (engine, pct) = engines
                .iter()
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
                .map(|(k, v)| (k.clone(), *v))
                .unwrap_or_default();
            let row = rows.entry(*pid).or_insert_with(|| GpuProc {
                pid: *pid,
                ..Default::default()
            });
            row.pct = pct.min(100.0);
            row.engine = engine;
        }
        for ((luid, pid), (ded, sh)) in proc_mem.iter() {
            if luid != &gpu.luid {
                continue;
            }
            let row = rows.entry(*pid).or_insert_with(|| GpuProc {
                pid: *pid,
                ..Default::default()
            });
            row.dedicated = *ded;
            row.shared = *sh;
        }
        if let Some(n) = &gpu.nvml {
            for np in &n.procs {
                let row = rows.entry(np.pid).or_insert_with(|| GpuProc {
                    pid: np.pid,
                    ..Default::default()
                });
                if let Some(sm) = np.sm {
                    if sm as f32 > row.pct {
                        row.pct = sm as f32;
                        row.engine = "CUDA (NVML)".to_owned();
                    }
                } else if np.compute && row.pct <= 0.05 {
                    row.engine = "CUDA".to_owned();
                }
                if row.dedicated == 0 {
                    if let Some(v) = np.vram {
                        row.dedicated = v;
                    }
                }
            }
        }
        let mut list: Vec<GpuProc> = rows
            .into_values()
            .filter(|r| r.pct > 0.05 || r.dedicated > 0 || r.shared > 0)
            .collect();
        for row in list.iter_mut() {
            row.name = match pid_names.get(&row.pid) {
                Some(n) => n.clone(),
                None => name_cache
                    .entry(row.pid)
                    .or_insert_with(|| {
                        win::process_image_name(row.pid)
                            .map(|p| p.rsplit(['\\', '/']).next().unwrap_or(&p).trim_end_matches(".exe").to_owned())
                            .unwrap_or_else(|| format!("PID {}", row.pid))
                    })
                    .clone(),
            };
        }
        list.sort_by(|a, b| b.pct.partial_cmp(&a.pct).unwrap().then(b.dedicated.cmp(&a.dedicated)).then(a.pid.cmp(&b.pid)));
        gpu.procs = list;
    }
    gpus.sort_by(|a, b| {
        let score = |g: &GpuSample| (g.nvml.is_some() as u8, g.dedicated_total);
        score(b).cmp(&score(a))
    });
    name_cache.retain(|pid, _| gpus.iter().any(|g| g.procs.iter().any(|p| p.pid == *pid)));
    pid_names.clear();

    // attach GPU usage to the process list
    let mut proc_gpu: HashMap<u32, (f32, String, u64, u64)> = HashMap::new();
    for gpu in &gpus {
        for p in &gpu.procs {
            let entry = proc_gpu.entry(p.pid).or_insert_with(|| (0.0, String::new(), 0, 0));
            if p.pct > entry.0 {
                entry.0 = p.pct;
                entry.1 = p.engine.clone();
            }
            entry.2 += p.dedicated;
            entry.3 += p.shared;
        }
    }
    let mut processes: Vec<ProcSample> = procs.into_values().collect();
    for p in processes.iter_mut() {
        if let Some((pct, engine, ded, sh)) = proc_gpu.get(&p.pid) {
            p.gpu_pct = *pct;
            p.gpu_engine = engine.clone();
            p.gpu_dedicated = *ded;
            p.gpu_shared = *sh;
        }
    }
    processes.sort_by(|a, b| b.cpu_pct.partial_cmp(&a.cpu_pct).unwrap().then(b.ws_private.cmp(&a.ws_private)));
    snap.processes = processes;

    stage("gpu-merge", &mut clock);
    // ---- power ----
    let status = win::power_status();
    let battery_sample = battery.as_ref().and_then(|b| b.status());
    if battery.is_some() && battery_sample.is_none() {
        *battery = win::Battery::open();
    }
    #[cfg(feature = "samples")]
    let battery_sample = crate::sources::sample_laptop::battery(battery_sample);
    let gpu_power: Vec<f32> = gpus.iter().filter_map(|g| g.nvml.as_ref().and_then(|n| n.power_w)).collect();
    snap.power = PowerSample {
        ac_online: status.and_then(|s| s.ac_online),
        battery_present: status.map(|s| s.battery_present).unwrap_or(false) || battery.is_some(),
        battery_pct: status.and_then(|s| s.percent),
        battery_life_s: status.and_then(|s| s.life_s),
        energy_saver: status.is_some_and(|s| s.battery_saver) || powermode::energy_saver() == Some(true),
        battery: battery_sample,
        power_meter_w: c.get(pdh, "power_meter").filter(|v| *v > 0.0).map(|mw| (mw / 1000.0) as f32),
        plan_name: String::new(),
        overlay_mode: String::new(),
        mode_chosen: "",
        gpu_power_w: (!gpu_power.is_empty()).then(|| gpu_power.iter().sum()),
    };
    snap.gpus = gpus;
    snap.thermal = zones;

    stage("power", &mut clock);
    // ---- raw dump (only while the Raw tab is open) ----
    if want_raw && heavy {
        let mut raw: Vec<(String, f64)> = Vec::with_capacity(4096);
        for (path, tier, id) in &c.singles {
            if let Some(v) = pdh.query(*tier).value(*id) {
                raw.push((path.clone(), v));
            }
        }
        for (path, tier, id) in &c.arrays {
            for (inst, v) in pdh.query(*tier).array(*id) {
                raw.push((path.replace("(*)", &format!("({inst})")), v));
            }
        }
        raw.sort_by(|a, b| a.0.cmp(&b.0));
        heavy_cache.raw = raw;
    } else if !want_raw {
        heavy_cache.raw = Vec::new();
    }
    snap.raw = heavy_cache.raw.clone();
    stage("raw", &mut clock);
    snap
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framestats::{Minute, Pace};
    use std::sync::Arc;

    fn program(name: &str, fps: f32, pace: Pace, paused: bool) -> FpsProcess {
        let minute = Arc::new(Minute { pace, ..Default::default() });
        FpsProcess { name: name.to_owned(), fps, minute, paused: paused.then(Arc::default), ..Default::default() }
    }

    #[test]
    fn a_minimised_game_stays_the_main_program() {
        let game = program("Game", 0.0, Pace::Steady, true);
        let chat = program("Discord", 1.0, Pace::Idle, false);
        let video = program("msedge", 60.0, Pace::Steady, false);
        let in_front = |name: &str| Some(name.to_owned());

        // a look at the chat while the game is minimised
        assert_eq!(meant(&[&game, &chat], in_front("Discord"), "Game"), "Game");
        // a video in front draws all the time and takes over; so does the game when it is back
        assert_eq!(meant(&[&game, &video], in_front("msedge"), "Game"), "msedge");
        let back = program("Game", 143.0, Pace::Steady, false);
        assert_eq!(meant(&[&back, &video], in_front("Game"), "msedge"), "Game");
        // it was closed
        assert_eq!(meant(&[&chat], None, "Game"), "Discord");
    }
}
