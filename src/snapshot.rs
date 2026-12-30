//! Plain data produced by the sampler thread and consumed by the UI.
//! Every field that a machine may not report is an `Option`.

use std::sync::Arc;

use crate::framestats::{Minute, Pace, Recent};

#[derive(Clone, Debug, Default)]
pub struct CpuSample {
    /// How busy the processors are together, in % of their time.
    pub load: Option<f32>,
    /// Work done compared with every core at its base clock, in %: a slowed-down
    /// processor shows a high load and little work.
    pub utility: Option<f32>,
    pub perf_pct: Option<f32>,
    pub base_mhz: Option<f32>,
    pub freq_mhz: Option<f32>,
    pub user: Option<f32>,
    pub privileged: Option<f32>,
    pub interrupt: Option<f32>,
    pub dpc: Option<f32>,
    pub interrupts_ps: Option<f32>,
    pub dpc_rate: Option<f32>,
    pub c1: Option<f32>,
    pub c2: Option<f32>,
    pub c3: Option<f32>,
    pub queue_len: Option<f32>,
    /// Per logical core load %, index = core number.
    pub cores: Vec<f32>,
    /// Per logical core % of base frequency.
    pub cores_perf: Vec<f32>,
    /// ACPI thermal-zone temperature of the CPU zone, if present.
    pub temp_c: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct MemSample {
    pub total: u64,
    pub available: u64,
    pub used: u64,
    pub load_pct: f32,
    pub commit_total: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    pub pagefile_total: u64,
    pub pagefile_available: u64,
    pub system_cache: u64,
    pub kernel_total: u64,
    pub kernel_paged: u64,
    pub kernel_nonpaged: u64,
    pub page_size: u64,
    pub handles: u32,
    pub processes: u32,
    pub threads: u32,
    pub cache_bytes: Option<f64>,
    pub modified: Option<f64>,
    pub standby_core: Option<f64>,
    pub standby_normal: Option<f64>,
    pub standby_reserve: Option<f64>,
    pub free_zero: Option<f64>,
    pub sys_code: Option<f64>,
    pub sys_driver: Option<f64>,
    pub page_faults_ps: Option<f32>,
    pub pages_ps: Option<f32>,
    pub hard_faults_ps: Option<f32>,
    pub page_reads_ps: Option<f32>,
    pub page_writes_ps: Option<f32>,
    pub pagefile_pct: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct NvmlSample {
    pub driver: String,
    pub cuda: String,
    pub vbios: String,
    pub arch: String,
    pub cuda_cores: Option<u32>,
    pub compute_capability: String,
    pub mem_bus_width: Option<u32>,
    pub bus_id: String,
    pub gpu_util: Option<u32>,
    pub mem_util: Option<u32>,
    pub mem_used: Option<u64>,
    pub mem_total: u64,
    pub temp: Option<u32>,
    pub temp_slowdown: Option<u32>,
    pub temp_shutdown: Option<u32>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub clk_graphics: Option<u32>,
    pub clk_sm: Option<u32>,
    pub clk_mem: Option<u32>,
    pub clk_video: Option<u32>,
    pub max_clk_graphics: Option<u32>,
    pub max_clk_sm: Option<u32>,
    pub max_clk_mem: Option<u32>,
    pub max_clk_video: Option<u32>,
    pub fan: Option<u32>,
    pub pstate: Option<String>,
    pub enc_util: Option<u32>,
    pub dec_util: Option<u32>,
    pub pcie_tx_kbs: Option<u32>,
    pub pcie_rx_kbs: Option<u32>,
    pub pcie_gen: Option<u32>,
    pub pcie_width: Option<u32>,
    pub pcie_max_gen: Option<u32>,
    pub pcie_max_width: Option<u32>,
    /// (label, severity 0..2)
    pub throttle: Option<Vec<(&'static str, u8)>>,
    pub energy_mj: Option<u64>,
    /// pid -> (sm %, mem %, enc %, dec %, vram bytes)
    pub procs: Vec<NvmlProc>,
    /// Share of the last interval spent below target clocks for each reason (NVML violation status).
    pub violation_power_pct: Option<f32>,
    pub violation_thermal_pct: Option<f32>,
    pub violation_board_pct: Option<f32>,
    pub violation_low_util_pct: Option<f32>,
    pub violation_reliability_pct: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct NvmlProc {
    pub pid: u32,
    pub compute: bool,
    pub graphics: bool,
    pub vram: Option<u64>,
    pub sm: Option<u32>,
    pub mem: Option<u32>,
    pub enc: Option<u32>,
    pub dec: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct GpuProc {
    pub pid: u32,
    pub name: String,
    /// Highest engine utilisation of this process on this adapter.
    pub pct: f32,
    pub engine: String,
    pub dedicated: u64,
    pub shared: u64,
}

#[derive(Clone, Debug, Default)]
pub struct GpuSample {
    pub name: String,
    pub vendor: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub luid: String,
    /// Task-Manager style load: highest engine utilisation across all processes.
    pub load: Option<f32>,
    /// (engine type, utilisation %) summed over processes, sorted by name.
    pub engines: Vec<(String, f32)>,
    pub dedicated_used: Option<u64>,
    pub shared_used: Option<u64>,
    pub committed: Option<u64>,
    pub dedicated_total: u64,
    pub shared_total: u64,
    pub local_budget: Option<u64>,
    pub nonlocal_budget: Option<u64>,
    pub software: bool,
    /// Windows has switched the card off because nothing uses it. It is not asked for anything then,
    /// because every question would switch it on again.
    pub asleep: bool,
    pub nvml: Option<NvmlSample>,
    pub procs: Vec<GpuProc>,
    /// Thermal zone temperature attributed to this adapter (iGPU "GFX" zone), if any.
    pub zone_temp_c: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct NvmeSmart {
    pub critical_warning: u8,
    pub available_spare: u8,
    pub spare_threshold: u8,
    pub percentage_used: u8,
    pub data_read_bytes: u128,
    pub data_written_bytes: u128,
    pub controller_busy_min: u64,
    pub power_cycles: u64,
    pub power_on_hours: u64,
    pub unsafe_shutdowns: u64,
    pub media_errors: u64,
    pub error_log_entries: u64,
    pub warning_temp_minutes: u32,
    pub critical_temp_minutes: u32,
}

/// What a drive for SATA has counted; every maker counts something else.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AtaSmart {
    /// The drive itself expects to fail.
    pub failing: bool,
    pub hours: Option<u64>,
    pub starts: Option<u64>,
    /// Places that were replaced, wait to be replaced, and could not be read.
    pub reallocated: Option<u64>,
    pub pending: Option<u64>,
    pub uncorrectable: Option<u64>,
    /// Percent of its life that are left, for SSDs.
    pub left: Option<u8>,
    pub written: Option<u64>,
    pub temperature: Option<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct DriveHealth {
    pub index: u32,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub bus_type: String,
    pub temperature_c: Option<f32>,
    pub warning_temp_c: Option<f32>,
    pub critical_temp_c: Option<f32>,
    pub nvme: Option<NvmeSmart>,
    pub ata: Option<AtaSmart>,
}

#[derive(Clone, Debug, Default)]
pub struct DiskSample {
    pub name: String,
    pub health: Option<DriveHealth>,
    pub busy_pct: Option<f32>,
    pub idle_pct: Option<f32>,
    pub read_bps: Option<f64>,
    pub write_bps: Option<f64>,
    pub reads_ps: Option<f32>,
    pub writes_ps: Option<f32>,
    pub queue: Option<f32>,
    pub read_latency_ms: Option<f32>,
    pub write_latency_ms: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct VolumeSample {
    pub name: String,
    pub free_pct: Option<f32>,
    pub free_mb: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct NetSample {
    pub name: String,
    /// The numbers of the adapter, now and for good (0 on Linux).
    pub luid: u64,
    pub guid: u128,
    /// Bytes since the PC was started.
    pub rx_total: u64,
    pub tx_total: u64,
    pub rx_bps: Option<f64>,
    pub tx_bps: Option<f64>,
    /// What the link could carry: 0 while it is down, None when it is up and nobody tells its speed.
    pub bandwidth_bps: Option<f64>,
    pub packets_rx_ps: Option<f32>,
    pub packets_tx_ps: Option<f32>,
    pub errors_rx: Option<f32>,
    pub discards_rx: Option<f32>,
    pub out_queue: Option<f32>,
}

/// Per-process network throughput (ETW kernel-network events; administrator).
#[derive(Clone, Debug, Default)]
pub struct NetApp {
    pub pid: u32,
    pub name: String,
    pub down_bps: f64,
    pub up_bps: f64,
}

/// One row of the connection table.
#[derive(Clone, Debug)]
pub struct ConnSample {
    pub pid: u32,
    pub tcp: bool,
    pub local: std::net::IpAddr,
    pub local_port: u16,
    pub remote: Option<std::net::IpAddr>,
    pub remote_port: u16,
    pub state: String,
    pub established: bool,
}

/// Network adapter inventory (GetAdaptersAddresses).
#[derive(Clone, Debug, Default)]
pub struct AdapterInfo {
    pub name: String,
    pub description: String,
    pub kind: String,
    pub up: bool,
    pub mac: String,
    pub tx_speed_bps: u64,
    pub rx_speed_bps: u64,
    pub dhcp: bool,
    pub dns_suffix: String,
    pub addresses: Vec<std::net::IpAddr>,
    /// The short addresses among them, each with the number of bits that name its network.
    pub networks: Vec<(std::net::Ipv4Addr, u8)>,
    pub gateways: Vec<std::net::IpAddr>,
    pub dns_servers: Vec<std::net::IpAddr>,
    pub dhcp_server: Option<std::net::IpAddr>,
}

/// Current Wi-Fi association.
#[derive(Clone, Debug, Default)]
pub struct WifiInfo {
    pub interface: String,
    pub ssid: String,
    pub bssid: String,
    pub signal_pct: u32,
    pub rx_rate_mbps: f32,
    pub tx_rate_mbps: f32,
    pub phy: String,
    pub security: String,
}

#[derive(Clone, Debug, Default)]
pub struct BatterySample {
    pub on_ac: bool,
    pub charging: bool,
    pub discharging: bool,
    pub critical: bool,
    pub capacity_mwh: Option<u32>,
    pub voltage_mv: Option<u32>,
    /// Positive = charging, negative = discharging (mW).
    pub rate_mw: Option<i32>,
    pub estimated_time_s: Option<u32>,
    pub temperature_c: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct PowerSample {
    pub ac_online: Option<bool>,
    pub battery_present: bool,
    pub battery_pct: Option<u8>,
    pub battery_life_s: Option<u32>,
    /// Windows' energy saver, which can also be on while plugged in.
    pub energy_saver: bool,
    pub battery: Option<BatterySample>,
    pub power_meter_w: Option<f32>,
    pub plan_name: String,
    /// The power mode at work; the energy saver overrules the chosen one.
    pub overlay_mode: String,
    /// The power mode chosen in Windows for the present source (empty = unknown).
    pub mode_chosen: &'static str,
    pub gpu_power_w: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct ThermalZone {
    pub name: String,
    pub friendly: String,
    pub temp_c: Option<f32>,
    pub passive_limit: Option<f32>,
    pub throttle_reasons: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct ProcSample {
    pub name: String,
    pub pid: u32,
    pub parent_pid: Option<u32>,
    /// Normalised to all logical CPUs (0..100).
    pub cpu_pct: f32,
    pub ws_private: u64,
    pub ws: u64,
    pub private_bytes: u64,
    pub io_read_bps: f64,
    pub io_write_bps: f64,
    pub threads: u32,
    pub handles: u32,
    pub elapsed_s: f64,
    pub gpu_pct: f32,
    pub gpu_engine: String,
    pub gpu_dedicated: u64,
    pub gpu_shared: u64,
    /// Change of private bytes over `growth_span_s` seconds (leak detection).
    pub private_growth: Option<i64>,
    pub growth_span_s: f32,
    /// Every thread is suspended (paused by Pulse, a debugger, or Windows for a sleeping store app).
    pub suspended: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SystemCounters {
    pub processes: Option<f32>,
    pub threads: Option<f32>,
    pub handles: Option<f32>,
    pub context_switches_ps: Option<f32>,
    pub syscalls_ps: Option<f32>,
    pub uptime_s: Option<f64>,
    pub file_read_bps: Option<f64>,
    pub file_write_bps: Option<f64>,
    pub exceptions_ps: Option<f32>,
    pub tcp4_connections: Option<f32>,
    pub tcp6_connections: Option<f32>,
    pub tcp_retransmits_ps: Option<f32>,
    pub tcp_segments_ps: Option<f32>,
}

/// A program that has drawn within the last minute.
#[derive(Clone, Debug, Default)]
pub struct FpsProcess {
    pub pid: u32,
    pub name: String,
    /// Frames per second in the last two seconds.
    pub fps: f32,
    /// What it draws with: "DXGI", "D3D9" or "kernel" for everything else.
    pub source: &'static str,
    /// The desktop itself.
    pub compositor: bool,
    /// How busy its busiest thread is, in % of one processor thread.
    pub thread_pct: Option<f32>,
    pub minute: Arc<Minute>,
    /// When its newest frame came (unix time), and for how many seconds there has been none since.
    pub last: f64,
    pub rest: f32,
    /// It runs but has stopped drawing, as a minimised game does. Everything here is from the time
    /// before (see `fpshold`); these are its last frames one by one.
    pub paused: Option<Arc<Recent>>,
}

impl FpsProcess {
    /// Draws frame after frame: only then a low, a slow frame or a stutter means something. For a
    /// paused program: it did so before.
    pub fn steady(&self) -> bool {
        self.minute.pace == Pace::Steady
    }

    /// How it draws now.
    pub fn pace_now(&self) -> Pace {
        if self.paused.is_some() {
            Pace::Idle
        } else {
            self.minute.pace
        }
    }

    /// How much it counts when one program has to be chosen: first what draws all the time, then
    /// what did so until it was paused, then what draws for moments.
    pub fn weight(&self) -> u8 {
        match (self.minute.pace, self.paused.is_some()) {
            (Pace::Steady, false) => 3,
            (Pace::Steady, true) => 2,
            (Pace::Bursts, false) => 1,
            _ => 0,
        }
    }

    /// Time between two frames now, in ms.
    pub fn frame_ms(&self) -> Option<f32> {
        (self.minute.pace != Pace::Idle && self.fps > 0.0).then(|| 1000.0 / self.fps)
    }

    /// The rate that 99 % (99.9 %) of the frames of the last minute reach.
    pub fn low_1pct(&self) -> Option<f32> {
        self.minute.low_1pct_ms.filter(|_| self.steady()).map(|ms| 1000.0 / ms.max(0.01))
    }

    pub fn low_01pct(&self) -> Option<f32> {
        self.minute.low_01pct_ms.filter(|_| self.steady()).map(|ms| 1000.0 / ms.max(0.01))
    }
}

#[derive(Clone, Debug, Default)]
pub struct FpsState {
    pub running: bool,
    /// Windows has reported at least one event since the measurement began.
    pub heard: bool,
    pub needs_admin: bool,
    pub error: Option<u32>,
    /// The chosen program first, then the one that is taken without a choice, the desktop last.
    pub processes: Vec<FpsProcess>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub t_unix: f64,
    pub fps: FpsState,
    pub seq: u64,
    pub sample_ms: f32,
    pub cpu: CpuSample,
    pub mem: MemSample,
    pub gpus: Vec<GpuSample>,
    pub disks: Vec<DiskSample>,
    pub volumes: Vec<VolumeSample>,
    pub nets: Vec<NetSample>,
    /// ICMP probes: internet target + default gateway (ping, jitter, loss).
    pub net_quality: Vec<crate::sources::ping::ProbeStats>,
    /// Top processes by network throughput.
    pub net_apps: Vec<NetApp>,
    pub net_apps_available: bool,
    /// Every transfer is captured, so the other ends and the services of Windows are known too
    /// (needs administrator rights).
    pub net_ends_available: bool,
    /// Connection table, read every two seconds.
    pub connections: Vec<ConnSample>,
    /// Adapter inventory and Wi-Fi link (slow tier).
    pub adapters: Vec<AdapterInfo>,
    pub wifi: Option<WifiInfo>,
    pub power: PowerSample,
    /// What the keeper holds: the charge limit and the fans.
    pub keeper: Option<crate::sources::keeper::State>,
    /// Turns per minute of the laptop's own fans; needs administrator rights somewhere.
    pub fan_turns: Option<[u16; 2]>,
    pub thermal: Vec<ThermalZone>,
    pub processes: Vec<ProcSample>,
    /// When the processes were read; between two readings the list stays the same.
    pub processes_at: f64,
    pub system: SystemCounters,
    /// Every counter the sampler read, as "\\Set(instance)\\Counter" -> value.
    pub raw: Vec<(String, f64)>,
}

impl Snapshot {
    /// The level at which charging stops, while a limit is held.
    pub fn charge_limit(&self) -> Option<u8> {
        use crate::sources::charge::Doing;
        self.keeper.as_ref()?.charge.filter(|charge| !matches!(charge.doing, Doing::Full | Doing::Trouble)).map(|charge| charge.plan.limit)
    }
}

#[derive(Clone, Debug, Default)]
pub struct MemModule {
    pub locator: String,
    pub bank: String,
    pub size_bytes: u64,
    pub speed_mts: u32,
    pub configured_mts: u32,
    pub type_name: String,
    pub form_factor: String,
    pub manufacturer: String,
    pub part_number: String,
    pub configured_mv: u32,
    /// Bus widths in bits (total > data means ECC bits), ranks, serial, voltages, technology.
    pub total_width: u32,
    pub data_width: u32,
    pub ranks: u32,
    pub serial: String,
    pub min_mv: u32,
    pub max_mv: u32,
    pub technology: String,
}

/// One cache level as the firmware describes it (SMBIOS type 7).
#[derive(Clone, Debug, Default)]
pub struct SmbiosCache {
    pub designation: String,
    pub size_bytes: u64,
    pub associativity: String,
    pub kind: String,
}

#[derive(Clone, Debug, Default)]
pub struct SmbiosInfo {
    pub bios_vendor: String,
    pub bios_version: String,
    pub bios_date: String,
    pub sys_manufacturer: String,
    pub sys_product: String,
    pub sys_version: String,
    pub board_manufacturer: String,
    pub board_product: String,
    pub cpu_socket: String,
    pub cpu_version: String,
    pub cpu_max_mhz: u32,
    pub cpu_current_mhz: u32,
    pub cpu_cores: u32,
    pub cpu_threads: u32,
    pub memory: Vec<MemModule>,
    pub cpu_family: String,
    pub cpu_voltage_v: f32,
    pub cpu_external_mhz: u32,
    pub cpu_id: u64,
    pub cpu_characteristics: Vec<String>,
    pub caches: Vec<SmbiosCache>,
    /// Physical memory array (SMBIOS type 16): slots, maximum capacity, error correction.
    pub mem_slots: u32,
    pub mem_max_capacity: u64,
    pub mem_error_correction: String,
}

/// What makers leave in fields that nobody has filled in.
fn is_filler(text: &str) -> bool {
    const WORDS: [&str; 13] = [
        "unknown", "none", "not specified", "not available", "not provided", "undefined", "n/a", "<out of spec>", "to be filled by o.e.m.", "default string", "system product name", "system manufacturer",
        "o.e.m.",
    ];
    let text = text.trim().to_ascii_lowercase();
    WORDS.contains(&text.as_str()) || text.chars().all(|c| matches!(c, '0' | 'x' | '-' | ' '))
}

impl SmbiosInfo {
    /// Fields that say nothing become empty.
    pub fn without_fillers(mut self) -> SmbiosInfo {
        let of_pc = [&mut self.sys_manufacturer, &mut self.sys_product, &mut self.sys_version, &mut self.board_manufacturer, &mut self.board_product];
        let of_modules = self.memory.iter_mut().flat_map(|m| [&mut m.bank, &mut m.type_name, &mut m.form_factor, &mut m.manufacturer, &mut m.part_number, &mut m.serial, &mut m.technology]);
        for text in of_pc.into_iter().chain(of_modules) {
            if is_filler(text) {
                text.clear();
            }
        }
        self
    }

    /// Maker and model of the computer. Many makers repeat their name in the model.
    pub fn machine(&self) -> String {
        let (maker, model) = (self.sys_manufacturer.trim(), self.sys_product.trim());
        if model.to_lowercase().starts_with(&maker.to_lowercase()) {
            model.to_owned()
        } else {
            format!("{maker} {model}").trim().to_owned()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BatteryStatic {
    pub present: bool,
    pub name: String,
    pub manufacturer: String,
    pub chemistry: String,
    pub designed_mwh: Option<u32>,
    pub full_charged_mwh: Option<u32>,
    pub cycle_count: Option<u32>,
    pub relative_units: bool,
    /// Year and month in which it was made; many batteries keep it to themselves.
    pub made: Option<(u16, u8)>,
}

#[derive(Clone, Debug, Default)]
pub struct StaticInfo {
    pub host: String,
    pub user: String,
    pub os_name: String,
    pub os_version: String,
    pub os_build: String,
    pub logical_cpus: usize,
    pub cpu_name: String,
    pub smbios: SmbiosInfo,
    /// CPUID, topology / caches, PCIe links, NVMe identify.
    pub specs: crate::specs::Specs,
    pub battery: BatteryStatic,
    /// The charge limit, where this PC lets programs choose it.
    pub charge: Option<crate::sources::charge::Offer>,
    /// There is a graphics card whose fans a program may set, and a BIOS that knows how fast the
    /// fans of the PC turn.
    pub card_fans: bool,
    /// The clocks the first NVIDIA card can run at, in MHz, the fastest first.
    pub card_clocks: Vec<u32>,
    pub own_fans: bool,
    pub boot_unix: Option<f64>,
    pub history_path: String,
    pub sources: Vec<(String, String)>,
    pub pending_reboot: bool,
    /// (file name, modified unix time) of crash dumps in %SystemRoot%\Minidump.
    pub minidumps: Vec<(String, f64)>,
    pub memory_dmp_unix: Option<f64>,
}
