//! Multi-resolution history (1 s / 10 s / 60 s slots) for every tracked
//! metric, covering 24 h, with min/max/avg per slot and on-disk persistence.

use std::collections::VecDeque;
use std::path::Path;

use egui::Color32;

use crate::snapshot::Snapshot;
use crate::theme::*;

pub const MAX_GPUS: usize = 4;
pub const MAX_ZONES: usize = 12;

#[derive(Clone, Copy, Debug)]
pub struct MetricDef {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub group: &'static str,
    pub color: Color32,
    /// Fixed upper bound for the chart (None = auto-scale).
    pub max: Option<f32>,
}

const fn m(key: &'static str, label: &'static str, unit: &'static str, group: &'static str, color: Color32, max: Option<f32>) -> MetricDef {
    MetricDef { key, label, unit, group, color, max }
}

macro_rules! gpu_metrics {
    ($i:literal) => {
        [
            m(concat!("gpu", $i, ".load"), "Load", "%", "GPU", NV_GREEN, Some(100.0)),
            m(concat!("gpu", $i, ".vram"), "VRAM used", "GiB", "GPU", BLUE, None),
            m(concat!("gpu", $i, ".shared"), "Shared memory", "GiB", "GPU", PURPLE, None),
            m(concat!("gpu", $i, ".temp"), "Temperature", "°C", "GPU", AMBER, Some(100.0)),
            m(concat!("gpu", $i, ".power"), "Power", "W", "GPU", ORANGE, None),
            m(concat!("gpu", $i, ".clock"), "Graphics clock", "MHz", "GPU", CYAN, None),
            m(concat!("gpu", $i, ".memclk"), "Memory clock", "MHz", "GPU", TEAL, None),
            m(concat!("gpu", $i, ".memctrl"), "Memory controller", "%", "GPU", PURPLE, Some(100.0)),
            m(concat!("gpu", $i, ".3d"), "3D engine", "%", "GPU", BLUE, Some(100.0)),
            m(concat!("gpu", $i, ".compute"), "Compute / CUDA engine", "%", "GPU", NV_GREEN, Some(100.0)),
            m(concat!("gpu", $i, ".copy"), "Copy engine", "%", "GPU", CYAN, Some(100.0)),
            m(concat!("gpu", $i, ".decode"), "Video decode", "%", "GPU", PINK, Some(100.0)),
            m(concat!("gpu", $i, ".encode"), "Video encode", "%", "GPU", ORANGE, Some(100.0)),
            m(concat!("gpu", $i, ".fan"), "Fan", "%", "GPU", MUTED(), Some(100.0)),
            m(concat!("gpu", $i, ".pcie_rx"), "PCIe receive", "MB/s", "GPU", GREEN, None),
            m(concat!("gpu", $i, ".pcie_tx"), "PCIe transmit", "MB/s", "GPU", TEAL, None),
        ]
    };
}

pub const GPU_METRIC_COUNT: usize = 16;

pub fn metrics() -> &'static [MetricDef] {
    use std::sync::OnceLock;
    static TABLE: OnceLock<Vec<MetricDef>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut v = vec![
            m("cpu.util", "CPU load", "%", "CPU", BLUE, Some(100.0)),
            m("cpu.freq", "CPU frequency", "MHz", "CPU", CYAN, None),
            m("cpu.temp", "CPU zone temperature", "°C", "CPU", AMBER, Some(100.0)),
            m("cpu.kernel", "Kernel time", "%", "CPU", PURPLE, Some(100.0)),
            m("cpu.interrupt", "Interrupt + DPC time", "%", "CPU", PINK, Some(100.0)),
            m("cpu.queue", "Processor queue length", "", "CPU", MUTED(), None),
            m("mem.used", "Memory in use", "GiB", "Memory", BLUE, None),
            m("mem.pct", "Memory in use", "%", "Memory", BLUE, Some(100.0)),
            m("mem.commit", "Commit charge", "GiB", "Memory", PURPLE, None),
            m("mem.commit_pct", "Commit charge", "%", "Memory", PURPLE, Some(100.0)),
            m("mem.cache", "Standby cache", "GiB", "Memory", TEAL, None),
            m("mem.hard_faults", "Hard page faults", "/s", "Memory", RED, None),
            m("mem.page_faults", "Page faults", "/s", "Memory", AMBER, None),
            m("disk.busy", "Disk busy", "%", "Storage", AMBER, Some(100.0)),
            m("disk.read", "Disk read", "MB/s", "Storage", GREEN, None),
            m("disk.write", "Disk write", "MB/s", "Storage", ORANGE, None),
            m("disk.iops", "Disk IOPS", "/s", "Storage", CYAN, None),
            m("disk.latency", "Disk latency", "ms", "Storage", RED, None),
            m("disk.queue", "Disk queue", "", "Storage", MUTED(), None),
            m("net.rx", "Network receive", "Mb/s", "Network", GREEN, None),
            m("net.tx", "Network send", "Mb/s", "Network", BLUE, None),
            m("net.packets", "Packets", "/s", "Network", CYAN, None),
            m("net.tcp", "TCP connections", "", "Network", PURPLE, None),
            m("power.system", "Battery power, in or out", "W", "Power", ORANGE, None),
            m("power.battery", "Battery charge", "%", "Power", GREEN, Some(100.0)),
            m("power.voltage", "Battery voltage", "V", "Power", AMBER, None),
            m("power.capacity", "Battery capacity", "Wh", "Power", TEAL, None),
            m("power.meter", "Power meter", "W", "Power", RED, None),
            m("power.gpu", "GPU power (all)", "W", "Power", NV_GREEN, None),
            m("sys.processes", "Processes", "", "System", BLUE, None),
            m("sys.threads", "Threads", "", "System", CYAN, None),
            m("sys.handles", "Handles", "", "System", TEAL, None),
            m("sys.ctx", "Context switches", "/s", "System", PURPLE, None),
            m("sys.syscalls", "System calls", "/s", "System", PINK, None),
            m("sys.interrupts", "Interrupts", "/s", "System", AMBER, None),
            m("fps.top", "FPS (top presenting app)", "fps", "FPS", GREEN, None),
            m("fps.low", "1% low FPS (top app)", "fps", "FPS", AMBER, None),
            m("fps.frametime", "Average frame time (top app)", "ms", "FPS", CYAN, None),
        ];
        v.extend_from_slice(&gpu_metrics!("0"));
        v.extend_from_slice(&gpu_metrics!("1"));
        v.extend_from_slice(&gpu_metrics!("2"));
        v.extend_from_slice(&gpu_metrics!("3"));
        for zone in 0..MAX_ZONES {
            let key: &'static str = Box::leak(format!("tz{zone}").into_boxed_str());
            v.push(m(key, "Thermal zone", "°C", "Thermal", AMBER, Some(110.0)));
        }
        v
    })
}

pub fn metric_index(key: &str) -> Option<usize> {
    metrics().iter().position(|d| d.key == key)
}

pub fn gpu_metric(gpu: usize, offset: usize) -> Option<usize> {
    if gpu >= MAX_GPUS {
        return None;
    }
    metric_index("gpu0.load").map(|base| base + gpu * GPU_METRIC_COUNT + offset)
}

pub fn zone_metric(zone: usize) -> Option<usize> {
    if zone >= MAX_ZONES {
        return None;
    }
    metric_index("tz0").map(|base| base + zone)
}

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

fn opt(v: Option<f32>) -> f32 {
    v.unwrap_or(f32::NAN)
}

/// Builds the metric vector (table order) from a snapshot. NaN = unavailable.
pub fn extract(snapshot: &Snapshot) -> Vec<f32> {
    let table = metrics();
    let mut values = vec![f32::NAN; table.len()];
    let mut set = |key: &str, v: f32| {
        if let Some(i) = metric_index(key) {
            values[i] = v;
        }
    };
    let cpu = &snapshot.cpu;
    set("cpu.util", opt(cpu.load));
    set("cpu.freq", opt(cpu.freq_mhz));
    set("cpu.temp", opt(cpu.temp_c));
    set("cpu.kernel", opt(cpu.privileged));
    set(
        "cpu.interrupt",
        match (cpu.interrupt, cpu.dpc) {
            (Some(a), Some(b)) => a + b,
            (Some(a), None) | (None, Some(a)) => a,
            _ => f32::NAN,
        },
    );
    set("cpu.queue", opt(cpu.queue_len));
    let mem = &snapshot.mem;
    if mem.total > 0 {
        set("mem.used", (mem.used as f64 / GIB) as f32);
        set("mem.pct", mem.used as f32 / mem.total as f32 * 100.0);
    }
    if mem.commit_limit > 0 {
        set("mem.commit", (mem.commit_total as f64 / GIB) as f32);
        set("mem.commit_pct", mem.commit_total as f32 / mem.commit_limit as f32 * 100.0);
    }
    let standby = [mem.standby_core, mem.standby_normal, mem.standby_reserve];
    if standby.iter().any(|s| s.is_some()) {
        set("mem.cache", (standby.iter().flatten().sum::<f64>() / GIB) as f32);
    }
    set("mem.hard_faults", opt(mem.hard_faults_ps));
    set("mem.page_faults", opt(mem.page_faults_ps));

    let total_disk = snapshot.disks.iter().find(|d| d.name == "_Total");
    if let Some(d) = total_disk {
        set("disk.busy", opt(d.busy_pct.map(|b| b.min(100.0))));
        set("disk.read", opt(d.read_bps.map(|b| (b / 1_048_576.0) as f32)));
        set("disk.write", opt(d.write_bps.map(|b| (b / 1_048_576.0) as f32)));
        set(
            "disk.iops",
            match (d.reads_ps, d.writes_ps) {
                (Some(a), Some(b)) => a + b,
                _ => f32::NAN,
            },
        );
        set(
            "disk.latency",
            match (d.read_latency_ms, d.write_latency_ms) {
                (Some(a), Some(b)) => a.max(b),
                (Some(a), None) | (None, Some(a)) => a,
                _ => f32::NAN,
            },
        );
        set("disk.queue", opt(d.queue));
    }
    let rx: f64 = snapshot.nets.iter().filter_map(|n| n.rx_bps).sum();
    let tx: f64 = snapshot.nets.iter().filter_map(|n| n.tx_bps).sum();
    if !snapshot.nets.is_empty() {
        set("net.rx", (rx * 8.0 / 1_000_000.0) as f32);
        set("net.tx", (tx * 8.0 / 1_000_000.0) as f32);
        let packets: f32 = snapshot
            .nets
            .iter()
            .map(|n| n.packets_rx_ps.unwrap_or(0.0) + n.packets_tx_ps.unwrap_or(0.0))
            .sum();
        set("net.packets", packets);
    }
    set(
        "net.tcp",
        match (snapshot.system.tcp4_connections, snapshot.system.tcp6_connections) {
            (Some(a), Some(b)) => a + b,
            (Some(a), None) | (None, Some(a)) => a,
            _ => f32::NAN,
        },
    );
    let power = &snapshot.power;
    if let Some(b) = &power.battery {
        if let Some(rate) = b.rate_mw {
            set("power.system", (rate.unsigned_abs() as f32) / 1000.0);
        }
        set("power.voltage", opt(b.voltage_mv.map(|v| v as f32 / 1000.0)));
        set("power.capacity", opt(b.capacity_mwh.map(|c| c as f32 / 1000.0)));
    }
    set("power.battery", opt(power.battery_pct.map(|p| p as f32)));
    set("power.meter", opt(power.power_meter_w));
    set("power.gpu", opt(power.gpu_power_w));
    let sys = &snapshot.system;
    set("sys.processes", opt(sys.processes));
    set("sys.threads", opt(sys.threads));
    set("sys.handles", opt(sys.handles));
    set("sys.ctx", opt(sys.context_switches_ps));
    set("sys.syscalls", opt(sys.syscalls_ps));
    set("sys.interrupts", opt(cpu.interrupts_ps));
    // only while the program draws: a chat window that shows one frame per second says nothing
    let main = snapshot.fps.processes.iter().find(|p| !p.compositor).filter(|p| p.paused.is_none());
    if let Some((top, frame_ms)) = main.and_then(|p| Some((p, p.frame_ms()?))) {
        set("fps.top", top.fps);
        set("fps.low", opt(top.low_1pct()));
        set("fps.frametime", frame_ms);
    }

    for (g, gpu) in snapshot.gpus.iter().take(MAX_GPUS).enumerate() {
        let base = match gpu_metric(g, 0) {
            Some(b) => b,
            None => break,
        };
        let engine = |name: &str| -> f32 {
            let mut best = f32::NAN;
            for (e, v) in &gpu.engines {
                let e = e.to_ascii_lowercase();
                let hit = match name {
                    "compute" => e.starts_with("compute") || e == "cuda",
                    "3d" => e == "3d",
                    "copy" => e == "copy",
                    "decode" => e == "videodecode",
                    "encode" => e == "videoencode",
                    _ => false,
                };
                if hit {
                    best = if best.is_nan() { *v } else { best.max(*v) };
                }
            }
            best
        };
        let nv = gpu.nvml.as_ref();
        let load = nv.and_then(|n| n.gpu_util.map(|u| u as f32)).or(gpu.load);
        values[base] = opt(load);
        let vram = nv.and_then(|n| n.mem_used).or(gpu.dedicated_used);
        values[base + 1] = opt(vram.map(|v| (v as f64 / GIB) as f32));
        values[base + 2] = opt(gpu.shared_used.map(|v| (v as f64 / GIB) as f32));
        values[base + 3] = opt(nv.and_then(|n| n.temp.map(|t| t as f32)).or(gpu.zone_temp_c));
        values[base + 4] = opt(nv.and_then(|n| n.power_w));
        values[base + 5] = opt(nv.and_then(|n| n.clk_graphics.map(|c| c as f32)));
        values[base + 6] = opt(nv.and_then(|n| n.clk_mem.map(|c| c as f32)));
        values[base + 7] = opt(nv.and_then(|n| n.mem_util.map(|c| c as f32)));
        values[base + 8] = engine("3d");
        values[base + 9] = engine("compute");
        values[base + 10] = engine("copy");
        values[base + 11] = engine("decode");
        values[base + 12] = engine("encode");
        values[base + 13] = opt(nv.and_then(|n| n.fan.map(|f| f as f32)));
        values[base + 14] = opt(nv.and_then(|n| n.pcie_rx_kbs.map(|k| k as f32 / 1024.0)));
        values[base + 15] = opt(nv.and_then(|n| n.pcie_tx_kbs.map(|k| k as f32 / 1024.0)));
    }
    for (z, zone) in snapshot.thermal.iter().take(MAX_ZONES).enumerate() {
        if let Some(i) = zone_metric(z) {
            values[i] = opt(zone.temp_c);
        }
    }
    values
}

// ---- storage ---------------------------------------------------------------

/// Slots that are full are kept as 16-bit numbers on a logarithmic scale: 0.04 % apart, which no
/// graph can show, and a quarter of the memory of plain numbers.
pub mod pack {
    const SCALE: f32 = 2340.0;
    pub const NOTHING: u16 = u16::MAX;

    pub fn pack(v: f32) -> u16 {
        if v.is_nan() {
            NOTHING
        } else {
            (v.max(0.0).ln_1p() * SCALE).round().min(65_534.0) as u16
        }
    }

    pub fn unpack(v: u16) -> f32 {
        if v == NOTHING {
            f32::NAN
        } else {
            (v as f32 / SCALE).exp_m1()
        }
    }
}

/// Average, lowest and highest value of one metric in one slot, packed.
pub type Cell = [u16; 3];

const NO_CELL: Cell = [pack::NOTHING; 3];

#[derive(Clone, Copy, Debug)]
struct Agg {
    min: f32,
    max: f32,
    sum: f32,
    n: u32,
}

impl Agg {
    const EMPTY: Agg = Agg { min: 0.0, max: 0.0, sum: 0.0, n: 0 };

    fn add(&mut self, v: f32) {
        if v.is_nan() {
            return;
        }
        if self.n == 0 {
            *self = Agg { min: v, max: v, sum: v, n: 1 };
        } else {
            self.min = self.min.min(v);
            self.max = self.max.max(v);
            self.sum += v;
            self.n += 1;
        }
    }

    fn avg(&self) -> f32 {
        if self.n == 0 {
            f32::NAN
        } else {
            self.sum / self.n as f32
        }
    }

    fn point(&self, t: f64) -> Point {
        let (min, max) = if self.n == 0 { (f32::NAN, f32::NAN) } else { (self.min, self.max) };
        Point { t, min, max, avg: self.avg() }
    }

    fn cell(&self) -> Cell {
        if self.n == 0 {
            NO_CELL
        } else {
            [pack::pack(self.avg()), pack::pack(self.min), pack::pack(self.max)]
        }
    }
}

/// One resolution of the history.
struct Level {
    slot_secs: i64,
    capacity: usize,
    /// Start of every finished slot, oldest first.
    times: VecDeque<i64>,
    /// Their values: one row of `width` cells per slot.
    cells: VecDeque<Cell>,
    /// The slot being filled, with exact numbers.
    open: Option<(i64, Vec<Agg>)>,
}

impl Level {
    fn new(slot_secs: i64, capacity: usize) -> Self {
        Self { slot_secs, capacity, times: VecDeque::new(), cells: VecDeque::new(), open: None }
    }

    fn finish(&mut self, t: i64, row: impl Iterator<Item = Cell>, width: usize) {
        self.times.push_back(t);
        self.cells.extend(row);
        while self.times.len() > self.capacity {
            self.times.pop_front();
            self.cells.drain(..width);
        }
    }

    fn push(&mut self, t_unix: i64, values: &[f32], columns: &[usize]) {
        let slot_t = t_unix - t_unix.rem_euclid(self.slot_secs);
        if let Some((t, slot)) = &mut self.open {
            if slot_t < *t {
                return; // the clock was set back
            }
            if slot_t == *t {
                for (agg, v) in slot.iter_mut().zip(values) {
                    agg.add(*v);
                }
                return;
            }
        }
        if let Some((t, slot)) = self.open.take() {
            self.finish(t, columns.iter().map(|metric| slot[*metric].cell()), columns.len());
        }
        if self.times.back().is_some_and(|last| *last >= slot_t) {
            if self.times.back() != Some(&slot_t) {
                return;
            }
            // Pulse was started again within the same slot: go on with it
            self.times.pop_back();
            let row = self.cells.split_off(self.cells.len() - columns.len());
            let mut slot = vec![Agg::EMPTY; values.len()];
            for (cell, metric) in row.iter().zip(columns) {
                if cell[0] != pack::NOTHING {
                    let [avg, min, max] = cell.map(pack::unpack);
                    slot[*metric] = Agg { min, max, sum: avg, n: 1 };
                }
            }
            self.open = Some((slot_t, slot));
        } else {
            self.open = Some((slot_t, vec![Agg::EMPTY; values.len()]));
        }
        if let Some((_, slot)) = &mut self.open {
            for (agg, v) in slot.iter_mut().zip(values) {
                agg.add(*v);
            }
        }
    }

    /// Rewrites the rows for more columns; the new ones are empty so far.
    fn widen(&mut self, old: usize, new: usize) {
        if self.times.is_empty() || old == new {
            return;
        }
        let mut cells = VecDeque::with_capacity(self.times.len() * new);
        for (i, cell) in std::mem::take(&mut self.cells).into_iter().enumerate() {
            cells.push_back(cell);
            if (i + 1) % old.max(1) == 0 {
                cells.extend(std::iter::repeat_n(NO_CELL, new - old));
            }
        }
        if old == 0 {
            cells.extend(std::iter::repeat_n(NO_CELL, self.times.len() * new));
        }
        self.cells = cells;
    }

    fn len(&self) -> usize {
        self.times.len() + usize::from(self.open.is_some())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub t: f64,
    pub min: f32,
    pub max: f32,
    pub avg: f32,
}

pub struct History {
    levels: Vec<Level>,
    /// The metrics that have ever had a value on this PC, in the order of their columns. The
    /// others (a second NVIDIA card, a battery in a desktop) take no memory.
    columns: Vec<usize>,
    /// Column of each metric.
    column_of: Vec<Option<usize>>,
}

impl History {
    pub fn new() -> Self {
        Self {
            levels: vec![Level::new(1, 1200), Level::new(10, 1440), Level::new(60, 1500)],
            columns: Vec::new(),
            column_of: vec![None; metrics().len()],
        }
    }

    pub fn push(&mut self, t_unix: f64, values: &[f32]) {
        let old = self.columns.len();
        for (metric, v) in values.iter().enumerate() {
            if !v.is_nan() && self.column_of.get(metric) == Some(&None) {
                self.column_of[metric] = Some(self.columns.len());
                self.columns.push(metric);
            }
        }
        let t = t_unix.floor() as i64;
        for level in &mut self.levels {
            level.widen(old, self.columns.len());
            level.push(t, values, &self.columns);
        }
    }

    /// Picks the finest level that can cover `range_secs`.
    pub fn level_for_range(&self, range_secs: f64) -> usize {
        self.levels.iter().position(|l| (l.slot_secs as f64) * (l.capacity as f64) >= range_secs).unwrap_or(self.levels.len() - 1)
    }

    /// Seconds one slot of a level covers.
    pub fn slot_seconds(&self, level: usize) -> i64 {
        self.levels[level.min(self.levels.len() - 1)].slot_secs
    }

    pub fn series(&self, metric: usize, level: usize, from_t: f64, to_t: f64) -> Vec<Point> {
        let level = &self.levels[level.min(self.levels.len() - 1)];
        let half = level.slot_secs as f64 / 2.0;
        let inside = |t: i64| t as f64 + half >= from_t && t as f64 <= to_t;
        let column = self.column_of.get(metric).copied().flatten();
        let first = level.times.partition_point(|t| (*t as f64) + half < from_t);
        let mut points: Vec<Point> = (first..level.times.len())
            .take_while(|i| inside(level.times[*i]))
            .map(|i| {
                let cell = column.map(|c| level.cells[i * self.columns.len() + c]).unwrap_or(NO_CELL);
                let [avg, min, max] = cell.map(pack::unpack);
                Point { t: level.times[i] as f64 + half, min, max, avg }
            })
            .collect();
        if let Some((t, slot)) = level.open.as_ref().filter(|(t, _)| inside(*t)) {
            points.push(slot.get(metric).unwrap_or(&Agg::EMPTY).point(*t as f64 + half));
        }
        points
    }

    /// Last `n` one-second averages (for sparklines), oldest first.
    pub fn recent(&self, metric: usize, n: usize) -> Vec<f32> {
        let level = &self.levels[0];
        let column = self.column_of.get(metric).copied().flatten();
        let first = (level.times.len() + usize::from(level.open.is_some())).saturating_sub(n);
        let mut values: Vec<f32> = (first..level.times.len())
            .map(|i| column.map(|c| pack::unpack(level.cells[i * self.columns.len() + c][0])).unwrap_or(f32::NAN))
            .collect();
        if let Some((_, slot)) = &level.open {
            values.push(slot.get(metric).map(|a| a.avg()).unwrap_or(f32::NAN));
        }
        values
    }

    pub fn slot_count(&self) -> usize {
        self.levels.iter().map(|l| l.len()).sum()
    }

    /// The time of the newest value.
    pub fn newest(&self) -> Option<f64> {
        let level = &self.levels[0];
        level.open.as_ref().map(|(t, _)| *t).or(level.times.back().copied()).map(|t| t as f64)
    }

    // ---- persistence (tiny custom binary format) ----

    /// Everything as bytes; writing them is the slow part and needs no lock.
    pub fn encode(&self) -> Vec<u8> {
        let cells: usize = self.levels.iter().map(|l| l.len()).sum::<usize>() * self.columns.len();
        let mut out: Vec<u8> = Vec::with_capacity(cells * 6 + self.slot_count() * 8 + 4096);
        out.extend_from_slice(b"GPUW");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(self.columns.len() as u32).to_le_bytes());
        for metric in &self.columns {
            let key = metrics()[*metric].key;
            out.extend_from_slice(&(key.len() as u16).to_le_bytes());
            out.extend_from_slice(key.as_bytes());
        }
        out.extend_from_slice(&(self.levels.len() as u32).to_le_bytes());
        let put = |out: &mut Vec<u8>, cell: Cell| cell.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
        for level in &self.levels {
            out.extend_from_slice(&(level.slot_secs as u32).to_le_bytes());
            out.extend_from_slice(&(level.len() as u32).to_le_bytes());
            for t in level.times.iter().chain(level.open.iter().map(|(t, _)| t)) {
                out.extend_from_slice(&t.to_le_bytes());
            }
            for cell in &level.cells {
                put(&mut out, *cell);
            }
            if let Some((_, slot)) = &level.open {
                for metric in &self.columns {
                    put(&mut out, slot[*metric].cell());
                }
            }
        }
        out
    }

    pub fn load(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let mut cursor = Cursor { bytes: &bytes, pos: 0 };
        if cursor.take(4)? != b"GPUW" {
            return None;
        }
        let version = cursor.u32()?;
        let keys = cursor.u32()? as usize;
        let mut mapping: Vec<Option<usize>> = Vec::with_capacity(keys.min(4096));
        for _ in 0..keys {
            let len = cursor.u16()? as usize;
            mapping.push(metric_index(std::str::from_utf8(cursor.take(len)?).ok()?));
        }
        let mut history = History::new();
        match version {
            1 => history.read_plain(&mut cursor, &mapping)?,
            2 => history.read_packed(&mut cursor, &mapping)?,
            _ => return None,
        }
        Some(history)
    }

    fn read_packed(&mut self, cursor: &mut Cursor, mapping: &[Option<usize>]) -> Option<()> {
        self.set_columns(mapping.iter().flatten().copied().collect());
        for _ in 0..cursor.u32()? {
            let slot_secs = cursor.u32()? as i64;
            let n = cursor.u32()? as usize;
            let times: Vec<i64> = (0..n).map(|_| cursor.i64()).collect::<Option<_>>()?;
            let mut row: Vec<Cell> = Vec::with_capacity(mapping.len());
            let width = self.columns.len();
            for t in times {
                row.clear();
                for metric in mapping {
                    let cell = [cursor.u16()?, cursor.u16()?, cursor.u16()?];
                    if metric.is_some() {
                        row.push(cell);
                    }
                }
                if let Some(level) = self.levels.iter_mut().find(|l| l.slot_secs == slot_secs) {
                    level.finish(t, row.iter().copied(), width);
                }
            }
        }
        Some(())
    }

    /// The format up to version 0.3: four plain numbers per metric and slot, used or not.
    fn read_plain(&mut self, cursor: &mut Cursor, mapping: &[Option<usize>]) -> Option<()> {
        let levels = cursor.u32()?;
        let start = cursor.pos;
        // first pass: which metrics ever had a value
        let mut used = vec![false; mapping.len()];
        for pass in 0..2 {
            cursor.pos = start;
            if pass == 1 {
                self.set_columns(mapping.iter().zip(&used).filter(|(_, used)| **used).filter_map(|(m, _)| *m).collect());
            }
            for _ in 0..levels {
                let slot_secs = cursor.u32()? as i64;
                let _capacity = cursor.u32()?;
                for _ in 0..cursor.u32()? {
                    let t = cursor.i64()?;
                    let mut row: Vec<Cell> = Vec::with_capacity(self.columns.len());
                    for (i, metric) in mapping.iter().enumerate() {
                        let agg = Agg { min: cursor.f32()?, max: cursor.f32()?, sum: cursor.f32()?, n: cursor.u32()? };
                        if pass == 0 {
                            used[i] |= agg.n > 0 && metric.is_some();
                        } else if used[i] {
                            row.push(agg.cell());
                        }
                    }
                    if pass == 1 {
                        let width = self.columns.len();
                        if let Some(level) = self.levels.iter_mut().find(|l| l.slot_secs == slot_secs) {
                            level.finish(t, row.into_iter(), width);
                        }
                    }
                }
            }
        }
        Some(())
    }

    fn set_columns(&mut self, columns: Vec<usize>) {
        self.column_of = vec![None; metrics().len()];
        for (column, metric) in columns.iter().enumerate() {
            self.column_of[*metric] = Some(column);
        }
        self.columns = columns;
    }
}

/// Writes the bytes of `History::encode` next to the old file and swaps the two.
pub fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i64(&mut self) -> Option<i64> {
        self.take(8).map(|b| i64::from_le_bytes(b.try_into().unwrap()))
    }
    fn f32(&mut self) -> Option<f32> {
        self.take(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, f32)]) -> Vec<f32> {
        let mut v = vec![f32::NAN; metrics().len()];
        for (key, value) in pairs {
            v[metric_index(key).unwrap()] = *value;
        }
        v
    }

    fn close(a: f32, b: f32) -> bool {
        (a.is_nan() && b.is_nan()) || (a - b).abs() <= 0.001 + b.abs() * 0.0005
    }

    #[test]
    fn packed_numbers_stay_within_half_a_per_mille() {
        for v in [0.0, 0.01, 0.5, 1.0, 37.0, 99.6, 1234.5, 8_000_000.0] {
            assert!(close(pack::unpack(pack::pack(v)), v), "{v} became {}", pack::unpack(pack::pack(v)));
        }
        assert!(pack::unpack(pack::pack(f32::NAN)).is_nan());
        assert_eq!(pack::unpack(pack::pack(-3.0)), 0.0);
    }

    #[test]
    fn slots_keep_average_lowest_and_highest() {
        let mut h = History::new();
        let load = metric_index("gpu0.load").unwrap();
        let temp = metric_index("gpu0.temp").unwrap();
        for s in 0..180 {
            let mut v = values(&[("gpu0.load", (s % 60) as f32)]);
            if s >= 60 {
                v[temp] = 50.0; // appears later: the rows before it stay empty
            }
            h.push(1_000_000_020.0 + s as f64, &v);
        }
        let minutes = h.series(load, 2, 1_000_000_020.0, 1_000_000_300.0);
        assert_eq!(minutes.len(), 3);
        for p in &minutes {
            assert!(close(p.avg, 29.5) && close(p.min, 0.0) && close(p.max, 59.0), "{p:?}");
        }
        let temps = h.series(temp, 2, 1_000_000_020.0, 1_000_000_300.0);
        assert!(temps[0].avg.is_nan() && close(temps[1].avg, 50.0) && close(temps[2].avg, 50.0));
        assert_eq!(h.recent(load, 5).len(), 5);
        assert!(close(h.recent(load, 1)[0], 59.0));
        assert!(h.recent(metric_index("gpu3.load").unwrap(), 2).iter().all(|v| v.is_nan()));
        assert_eq!(h.newest(), Some(1_000_000_199.0));
    }

    #[test]
    fn old_slots_leave_and_the_clock_may_jump() {
        let mut h = History::new();
        let load = metric_index("cpu.util").unwrap();
        for s in 0..3000 {
            h.push(2_000_000_000.0 + s as f64, &values(&[("cpu.util", s as f32)]));
        }
        assert_eq!(h.levels[0].times.len(), 1200);
        assert_eq!(h.levels[0].cells.len(), 1200 * h.columns.len());
        let seconds = h.series(load, 0, 0.0, 3e9);
        assert!(close(seconds.last().unwrap().avg, 2999.0) && close(seconds[0].avg, 1799.0));
        h.push(2_000_000_100.0, &values(&[("cpu.util", 1.0)]));
        assert!(close(h.recent(load, 1)[0], 2999.0), "a clock set back is ignored");
    }

    #[test]
    fn survives_the_file() {
        let mut h = History::new();
        for s in 0..690 {
            h.push(1_700_000_000.0 + s as f64, &values(&[("cpu.util", 40.0), ("mem.used", 12.5 + s as f32 / 100.0)]));
        }
        let path = std::env::temp_dir().join(format!("pulse-history-{}.bin", std::process::id()));
        write_file(&path, &h.encode()).unwrap();
        let mut back = History::load(&path).unwrap();
        let used = metric_index("mem.used").unwrap();
        for level in 0..3 {
            let (a, b) = (h.series(used, level, 0.0, 3e9), back.series(used, level, 0.0, 3e9));
            assert_eq!(a.len(), b.len());
            assert!(a.iter().zip(&b).all(|(a, b)| a.t == b.t && close(a.avg, b.avg) && close(a.max, b.max)));
        }
        // goes on in the same minute without a second slot for it
        let slots = back.series(used, 2, 0.0, 3e9).len();
        back.push(1_700_000_695.0, &values(&[("cpu.util", 60.0), ("gpu0.load", 99.0)]));
        assert_eq!(back.series(used, 2, 0.0, 3e9).len(), slots);
        let _ = std::fs::remove_file(&path);
    }

    /// Files written by Pulse 0.3 are read once and then replaced.
    #[test]
    fn reads_the_files_of_older_versions() {
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(b"GPUW");
        out.extend_from_slice(&1u32.to_le_bytes());
        let keys = ["cpu.util", "gone.metric", "gpu3.load", "gpu0.temp"];
        out.extend_from_slice(&(keys.len() as u32).to_le_bytes());
        for key in keys {
            out.extend_from_slice(&(key.len() as u16).to_le_bytes());
            out.extend_from_slice(key.as_bytes());
        }
        out.extend_from_slice(&1u32.to_le_bytes());
        for v in [60u32, 1500, 2] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for (t, load, n) in [(1_700_000_040i64, 30.0f32, 2u32), (1_700_000_100, 80.0, 1)] {
            out.extend_from_slice(&t.to_le_bytes());
            for (value, n) in [(load, n), (5.0, 1), (0.0, 0), (61.0, 1)] {
                for f in [value, value, value * n as f32] {
                    out.extend_from_slice(&f.to_le_bytes());
                }
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
        let path = std::env::temp_dir().join(format!("pulse-history-old-{}.bin", std::process::id()));
        std::fs::write(&path, &out).unwrap();
        let h = History::load(&path).unwrap();
        assert_eq!(h.columns.len(), 2, "unknown and unused metrics take no column");
        let load = h.series(metric_index("cpu.util").unwrap(), 2, 0.0, 3e9);
        assert!(load.len() == 2 && close(load[0].avg, 30.0) && close(load[1].avg, 80.0));
        let _ = std::fs::remove_file(&path);
    }
}
