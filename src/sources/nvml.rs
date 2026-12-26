//! NVIDIA deep metrics through NVML (same data as `nvidia-smi`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{
    Clock, PcieUtilCounter, PerformancePolicy, PerformanceState, TemperatureSensor, TemperatureThreshold,
};
use nvml_wrapper::enums::device::UsedGpuMemory;
use nvml_wrapper::struct_wrappers::device::ProcessUtilizationSample;
use nvml_wrapper::{Device, Nvml};

use crate::snapshot::{NvmlProc, NvmlSample};

/// How long a card that nothing works on is left in peace between two looks. A laptop's card falls asleep
/// about a second after the last question, one that is asked all the time never does.
const PEACE: Duration = Duration::from_secs(4);
/// Work comes in bursts: only a card without any for this long counts as idle.
const IDLE_AFTER: Duration = Duration::from_secs(5);

/// What stands in the place of the performance state while a card is switched off.
pub const ASLEEP: &str = "asleep";

struct DeviceState {
    static_sample: NvmlSample,
    name: String,
    /// Fans of its own; a laptop's card has none.
    fans: u32,
    /// Readings taken so far: sets the cadence of the expensive calls.
    reads: u64,
    /// The newest reading and when it was taken.
    last: Option<(NvmlSample, Instant)>,
    /// When something last worked on the card.
    worked: Instant,
    energy_mj: Option<u64>,
    last_proc_ts: u64,
    proc_util: HashMap<u32, (ProcessUtilizationSample, Instant)>,
    /// Cached results of the expensive calls (PCIe throughput polls the
    /// driver for ~20 ms per direction; process lists are slow too).
    pcie_cache: (Option<u32>, Option<u32>),
    procs_cache: Vec<NvmlProc>,
    /// Last (reference_time, violation_time) per performance policy.
    violations: HashMap<&'static str, (u64, u64)>,
    /// Slowly changing readings refreshed every other tick (each NVML call costs
    /// about a millisecond of CPU in the driver): the previous sample's values.
    slow_cache: Option<NvmlSample>,
    throttle_cache: Option<Option<Vec<(&'static str, u8)>>>,
}

pub struct NvmlSource {
    nvml: Nvml,
    devices: Vec<DeviceState>,
    pub driver: String,
}

impl NvmlSource {
    pub fn new() -> Option<Self> {
        let nvml = Nvml::init().ok()?;
        let count = nvml.device_count().ok()?;
        let driver = nvml.sys_driver_version().unwrap_or_default();
        let cuda = nvml
            .sys_cuda_driver_version()
            .ok()
            .map(|v| {
                format!(
                    "{}.{}",
                    nvml_wrapper::cuda_driver_version_major(v),
                    nvml_wrapper::cuda_driver_version_minor(v)
                )
            })
            .unwrap_or_else(crate::widgets::dash);
        let mut devices = Vec::new();
        for index in 0..count {
            let Ok(device) = nvml.device_by_index(index) else {
                continue;
            };
            let name = device.name().unwrap_or_else(|_| "NVIDIA GPU".to_owned());
            let static_sample = NvmlSample {
                driver: driver.clone(),
                cuda: cuda.clone(),
                vbios: device.vbios_version().unwrap_or_default(),
                arch: device.architecture().map(|a| format!("{a:?}")).unwrap_or_default(),
                cuda_cores: device.num_cores().ok(),
                compute_capability: device
                    .cuda_compute_capability()
                    .map(|c| format!("{}.{}", c.major, c.minor))
                    .unwrap_or_default(),
                mem_bus_width: device.memory_bus_width().ok(),
                bus_id: device.pci_info().map(|p| p.bus_id).unwrap_or_default(),
                mem_total: device.memory_info().map(|m| m.total).unwrap_or(0),
                temp_slowdown: device.temperature_threshold(TemperatureThreshold::Slowdown).ok(),
                temp_shutdown: device.temperature_threshold(TemperatureThreshold::Shutdown).ok(),
                power_limit_w: device
                    .enforced_power_limit()
                    .ok()
                    .or_else(|| device.power_management_limit().ok())
                    .map(|mw| mw as f32 / 1000.0),
                max_clk_graphics: device.max_clock_info(Clock::Graphics).ok(),
                max_clk_sm: device.max_clock_info(Clock::SM).ok(),
                max_clk_mem: device.max_clock_info(Clock::Memory).ok(),
                max_clk_video: device.max_clock_info(Clock::Video).ok(),
                pcie_max_gen: device.max_pcie_link_gen().ok(),
                pcie_max_width: device.max_pcie_link_width().ok(),
                ..Default::default()
            };
            devices.push(DeviceState {
                static_sample,
                name,
                fans: device.num_fans().unwrap_or(0),
                reads: 0,
                last: None,
                worked: Instant::now(),
                energy_mj: None,
                last_proc_ts: 0,
                proc_util: HashMap::new(),
                pcie_cache: (None, None),
                slow_cache: None,
                throttle_cache: None,
                procs_cache: Vec::new(),
                violations: HashMap::new(),
            });
        }
        Some(Self {
            nvml,
            devices,
            driver,
        })
    }

    pub fn device_count(&self) -> usize {
        self.devices.len()
    }

    pub fn has_fans(&self) -> bool {
        self.devices.iter().any(|device| device.fans > 0)
    }

    /// The clocks the first card can run at with its fastest memory, in MHz, the fastest first.
    pub fn clock_steps(&self) -> Vec<u32> {
        let steps = || {
            let device = self.nvml.device_by_index(0).ok()?;
            let memory = device.supported_memory_clocks().ok()?.into_iter().max()?;
            device.supported_graphics_clocks(memory).ok()
        };
        let mut steps = steps().unwrap_or_default();
        steps.sort_unstable_by(|a, b| b.cmp(a));
        steps.dedup();
        steps
    }

    pub fn device_name(&self, index: usize) -> &str {
        &self.devices[index].name
    }

    /// What is known about a card that is switched off, without waking it.
    pub fn resting(&mut self, index: usize) -> Option<NvmlSample> {
        let state = self.devices.get_mut(index)?;
        state.last = None;
        state.slow_cache = None;
        state.throttle_cache = None;
        state.pcie_cache = (None, None);
        state.procs_cache.clear();
        state.violations.clear();
        Some(NvmlSample {
            gpu_util: Some(0),
            mem_util: Some(0),
            enc_util: Some(0),
            dec_util: Some(0),
            pstate: Some(ASLEEP.to_owned()),
            throttle: Some(vec![("switched off to save power", 0)]),
            energy_mj: state.energy_mj,
            ..state.static_sample.clone()
        })
    }

    /// The newest reading. It is a fresh one, unless nothing works on the card: then it is asked only now
    /// and then, so that it can fall asleep. `working` = Windows sees work on it.
    pub fn sample(&mut self, index: usize, working: bool) -> Option<NvmlSample> {
        let state = self.devices.get_mut(index)?;
        if working {
            state.worked = Instant::now();
        }
        if let Some((last, at)) = &state.last {
            if state.worked.elapsed() > IDLE_AFTER && at.elapsed() < PEACE {
                return Some(last.clone());
            }
        }
        let sample = self.read(index)?;
        let state = self.devices.get_mut(index)?;
        if works(&sample) {
            state.worked = Instant::now();
        }
        state.energy_mj = sample.energy_mj.or(state.energy_mj);
        state.last = Some((sample.clone(), Instant::now()));
        Some(sample)
    }

    fn read(&mut self, index: usize) -> Option<NvmlSample> {
        let timing = std::env::var_os("GPU_WIDGET_TIMING").is_some();
        let mut marks: Vec<(&'static str, f64)> = Vec::new();
        let mut clock = Instant::now();
        let mut mark = |name: &'static str, clock: &mut Instant| {
            if timing {
                marks.push((name, clock.elapsed().as_secs_f64() * 1000.0));
                *clock = Instant::now();
            }
        };
        let device = self.nvml.device_by_index(index as u32).ok()?;
        mark("handle", &mut clock);
        let state = self.devices.get_mut(index)?;
        let tick = state.reads;
        state.reads += 1;
        let mut sample = state.static_sample.clone();

        // every tick: the readings that move fast
        let util = device.utilization_rates().ok();
        mark("util", &mut clock);
        sample.gpu_util = util.as_ref().map(|u| u.gpu);
        sample.mem_util = util.as_ref().map(|u| u.memory);
        if let Ok(mem) = device.memory_info() {
            sample.mem_used = Some(mem.used);
            sample.mem_total = mem.total;
        }
        mark("mem", &mut clock);
        sample.temp = device.temperature(TemperatureSensor::Gpu).ok();
        mark("temp", &mut clock);
        sample.power_w = device.power_usage().ok().map(|mw| mw as f32 / 1000.0);
        mark("power", &mut clock);
        sample.clk_graphics = device.clock_info(Clock::Graphics).ok();
        sample.clk_mem = device.clock_info(Clock::Memory).ok();
        mark("clocks", &mut clock);
        // the throttle-reason query costs ~18 ms in the driver: every fourth tick is plenty
        if tick % 4 == 0 || state.throttle_cache.is_none() {
            state.throttle_cache = Some(device.current_throttle_reasons().ok().map(throttle_labels));
        }
        sample.throttle = state.throttle_cache.clone().flatten();
        mark("throttle", &mut clock);

        // every other tick: the slow movers (fan, P-state, encoder / decoder, link,
        // energy, violation counters, the other clocks); the cached values in between
        let slow_now = tick % 2 == 0 || state.slow_cache.is_none();
        if slow_now {
            sample.clk_sm = device.clock_info(Clock::SM).ok();
            sample.clk_video = device.clock_info(Clock::Video).ok();
            sample.fan = device.fan_speed(0).ok();
            sample.pstate = device.performance_state().ok().map(pstate_label);
            sample.enc_util = device.encoder_utilization().ok().map(|u| u.utilization);
            sample.dec_util = device.decoder_utilization().ok().map(|u| u.utilization);
            sample.pcie_gen = device.current_pcie_link_gen().ok();
            sample.pcie_width = device.current_pcie_link_width().ok();
            sample.energy_mj = device.total_energy_consumption().ok();
            sample.violation_power_pct = violation_pct(&device, state, PerformancePolicy::Power, "power");
            sample.violation_thermal_pct = violation_pct(&device, state, PerformancePolicy::Thermal, "thermal");
            sample.violation_board_pct = violation_pct(&device, state, PerformancePolicy::BoardLimit, "board");
            sample.violation_low_util_pct = violation_pct(&device, state, PerformancePolicy::LowUtilization, "lowutil");
            sample.violation_reliability_pct = violation_pct(&device, state, PerformancePolicy::Reliability, "reliability");
        } else if let Some(c) = &state.slow_cache {
            sample.clk_sm = c.clk_sm;
            sample.clk_video = c.clk_video;
            sample.fan = c.fan;
            sample.pstate = c.pstate.clone();
            sample.enc_util = c.enc_util;
            sample.dec_util = c.dec_util;
            sample.pcie_gen = c.pcie_gen;
            sample.pcie_width = c.pcie_width;
            sample.energy_mj = c.energy_mj;
            sample.violation_power_pct = c.violation_power_pct;
            sample.violation_thermal_pct = c.violation_thermal_pct;
            sample.violation_board_pct = c.violation_board_pct;
            sample.violation_low_util_pct = c.violation_low_util_pct;
            sample.violation_reliability_pct = c.violation_reliability_pct;
        }
        if tick % 4 == 0 || state.pcie_cache == (None, None) {
            state.pcie_cache = (
                device.pcie_throughput(PcieUtilCounter::Send).ok(),
                device.pcie_throughput(PcieUtilCounter::Receive).ok(),
            );
        }
        sample.pcie_tx_kbs = state.pcie_cache.0;
        sample.pcie_rx_kbs = state.pcie_cache.1;
        mark("slow+pcie", &mut clock);
        if tick % 2 == 0 || state.procs_cache.is_empty() {
            state.procs_cache = collect_processes(&device, state);
        }
        mark("procs", &mut clock);
        sample.procs = state.procs_cache.clone();
        if slow_now {
            state.slow_cache = Some(sample.clone());
        }
        if timing {
            let line = format!("nvml tick {tick}: {}\n", marks.iter().map(|(k, v)| format!("{k}={v:.1}")).collect::<Vec<_>>().join(" "));
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("gpu-widget-timing.log")).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
        Some(sample)
    }
}

/// Whether anything uses the card: load, video, or a program that computes on it.
fn works(sample: &NvmlSample) -> bool {
    let busy = |share: Option<u32>| share.is_some_and(|pct| pct > 0);
    busy(sample.gpu_util) || busy(sample.enc_util) || busy(sample.dec_util) || sample.procs.iter().any(|p| p.compute && !p.graphics)
}

/// Percentage of the interval since the previous call during which the policy
/// forced clocks below target (NVML violation status counters).
fn violation_pct(device: &Device, state: &mut DeviceState, policy: PerformancePolicy, key: &'static str) -> Option<f32> {
    let now = device.violation_status(policy).ok()?;
    let prev = state.violations.insert(key, (now.reference_time, now.violation_time));
    let (ref0, viol0) = prev?;
    let d_ref = now.reference_time.checked_sub(ref0)?;
    if d_ref == 0 {
        return None;
    }
    let d_viol = now.violation_time.saturating_sub(viol0);
    // reference time is in microseconds, violation time in nanoseconds
    Some((d_viol as f64 / 1000.0 / d_ref as f64 * 100.0).clamp(0.0, 100.0) as f32)
}

fn collect_processes(device: &Device, state: &mut DeviceState) -> Vec<NvmlProc> {
    if let Ok(samples) = device.process_utilization_stats(state.last_proc_ts) {
        let now = Instant::now();
        for s in samples {
            state.last_proc_ts = state.last_proc_ts.max(s.timestamp);
            let newer = state
                .proc_util
                .get(&s.pid)
                .map(|(old, _)| s.timestamp >= old.timestamp)
                .unwrap_or(true);
            if newer {
                state.proc_util.insert(s.pid, (s, now));
            }
        }
    }
    state.proc_util.retain(|_, (_, seen)| seen.elapsed() < Duration::from_secs(6));

    let mut rows: HashMap<u32, NvmlProc> = HashMap::new();
    let compute = device.running_compute_processes().unwrap_or_default();
    let graphics = device.running_graphics_processes().unwrap_or_default();
    for (list, is_compute) in [(compute, true), (graphics, false)] {
        for p in list {
            let entry = rows.entry(p.pid).or_insert_with(|| NvmlProc {
                pid: p.pid,
                ..Default::default()
            });
            if is_compute {
                entry.compute = true;
            } else {
                entry.graphics = true;
            }
            if let UsedGpuMemory::Used(bytes) = p.used_gpu_memory {
                entry.vram = Some(bytes);
            }
        }
    }
    for row in rows.values_mut() {
        if let Some((u, _)) = state.proc_util.get(&row.pid) {
            row.sm = Some(u.sm_util);
            row.mem = Some(u.mem_util);
            row.enc = Some(u.enc_util);
            row.dec = Some(u.dec_util);
        }
    }
    let mut out: Vec<NvmlProc> = rows.into_values().collect();
    out.sort_by(|a, b| b.compute.cmp(&a.compute).then(b.sm.cmp(&a.sm)).then(a.pid.cmp(&b.pid)));
    out
}

pub fn pstate_label(state: PerformanceState) -> String {
    let n = match state {
        PerformanceState::Zero => 0,
        PerformanceState::One => 1,
        PerformanceState::Two => 2,
        PerformanceState::Three => 3,
        PerformanceState::Four => 4,
        PerformanceState::Five => 5,
        PerformanceState::Six => 6,
        PerformanceState::Seven => 7,
        PerformanceState::Eight => 8,
        PerformanceState::Nine => 9,
        PerformanceState::Ten => 10,
        PerformanceState::Eleven => 11,
        PerformanceState::Twelve => 12,
        PerformanceState::Thirteen => 13,
        PerformanceState::Fourteen => 14,
        PerformanceState::Fifteen => 15,
        PerformanceState::Unknown => return "P?".to_owned(),
    };
    format!("P{n}")
}

pub fn throttle_labels(reasons: ThrottleReasons) -> Vec<(&'static str, u8)> {
    let table = [
        (ThrottleReasons::GPU_IDLE, "GPU idle", 0u8),
        (ThrottleReasons::APPLICATIONS_CLOCKS_SETTING, "App clock setting", 0),
        (ThrottleReasons::DISPLAY_CLOCK_SETTING, "Display clock setting", 0),
        (ThrottleReasons::SYNC_BOOST, "Sync boost", 0),
        (ThrottleReasons::SW_POWER_CAP, "Power cap", 1),
        (ThrottleReasons::SW_THERMAL_SLOWDOWN, "Thermal slowdown (SW)", 2),
        (ThrottleReasons::HW_THERMAL_SLOWDOWN, "Thermal slowdown (HW)", 2),
        (ThrottleReasons::HW_POWER_BRAKE_SLOWDOWN, "Power brake (HW)", 2),
        (ThrottleReasons::HW_SLOWDOWN, "HW slowdown", 2),
    ];
    table
        .into_iter()
        .filter(|(flag, _, _)| reasons.contains(*flag))
        .map(|(_, label, severity)| (label, severity))
        .collect()
}
