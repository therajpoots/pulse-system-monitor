//! Benchmarks: every test is real work measured with the monotonic clock,
//! runs on its own thread so the window keeps animating, is bounded in time
//! and size, and never touches anything but its own buffers and one temporary
//! file. Results are kept in `benchmarks.txt` in the data folder so runs can
//! be compared.

pub mod cpu;
pub mod cpu_more;
pub mod cpu_scenes;
#[cfg(windows)]
pub mod gpu;
pub mod marks;
pub mod network;
pub mod ram;
pub mod storage;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The scenes and the arithmetic of the graphics tests are written for Direct3D, so Linux has none yet.
#[cfg(not(windows))]
pub mod gpu {
    use super::{GpuResult, Options, Reporter};

    pub fn adapter_names() -> Vec<String> {
        Vec::new()
    }

    pub fn run_all(_reporter: &Reporter, _o: &Options, _loads: &[(String, f32)], _old: &[GpuResult]) -> Vec<GpuResult> {
        Vec::new()
    }

    pub struct Load;

    impl Load {
        pub fn new(_card: &str, _cancel: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Result<Load, String> {
            Err("This is not measured on Linux.".to_owned())
        }

        pub fn run(&self, _seconds: f64) -> Result<f64, String> {
            Err(String::new())
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Cpu,
    Ram,
    Storage,
    Gpu,
    Lan,
    Web,
}

impl Kind {
    #[cfg(windows)]
    pub const ALL: [Kind; 6] = [Kind::Cpu, Kind::Ram, Kind::Storage, Kind::Gpu, Kind::Lan, Kind::Web];
    #[cfg(not(windows))]
    pub const ALL: [Kind; 5] = [Kind::Cpu, Kind::Ram, Kind::Storage, Kind::Lan, Kind::Web];
    pub fn label(self) -> &'static str {
        match self {
            Kind::Cpu => "CPU",
            Kind::Ram => "Memory",
            Kind::Storage => "Storage",
            Kind::Gpu => "GPU",
            Kind::Lan => "Local network",
            Kind::Web => "Internet",
        }
    }
    /// Its name on the command line.
    pub fn from_key(key: &str) -> Option<Kind> {
        let kind = match key.trim().to_ascii_lowercase().as_str() {
            "cpu" => Kind::Cpu,
            "ram" | "memory" => Kind::Ram,
            "storage" | "disk" => Kind::Storage,
            "gpu" => Kind::Gpu,
            "lan" => Kind::Lan,
            "web" | "internet" => Kind::Web,
            _ => return None,
        };
        Kind::ALL.contains(&kind).then_some(kind)
    }
    /// Its place among the sections.
    pub fn index(self) -> usize {
        Kind::ALL.iter().position(|kind| *kind == self).unwrap_or(0)
    }
    /// The individual tests of this section, in running order.
    pub fn tests(self) -> Vec<Test> {
        Test::ALL.iter().copied().filter(|t| t.kind() == self).collect()
    }
}

/// One selectable test. The selection is a bit mask (`Options::tests`); a section runs
/// only the tests that are switched on and keeps the earlier numbers of the others.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Test {
    CpuPi,
    CpuFma,
    CpuRender,
    CpuRaster,
    CpuAi,
    CpuPrimes,
    CpuSort,
    CpuVideo,
    CpuAudio,
    RamBandwidth,
    RamLatency,
    StorageSeq,
    StorageRandom,
    GpuPeak,
    GpuAi,
    GpuGame,
    GpuTrace,
    GpuRender,
    GpuFill,
    GpuVram,
    GpuFp64,
    GpuNbody,
    GpuConv,
    GpuReduce,
    GpuDct,
    LanPing,
    LanTcp,
    LanDns,
    LanLoopback,
    WebDns,
    WebPing,
    WebDownload,
    WebUpload,
}

impl Test {
    /// In the order in which they run: those with something to watch come first.
    pub const ALL: [Test; 33] = [
        Test::CpuRender,
        Test::CpuRaster,
        Test::CpuPi,
        Test::CpuFma,
        Test::CpuAi,
        Test::CpuPrimes,
        Test::CpuSort,
        Test::CpuVideo,
        Test::CpuAudio,
        Test::RamBandwidth,
        Test::RamLatency,
        Test::StorageSeq,
        Test::StorageRandom,
        Test::GpuGame,
        Test::GpuTrace,
        Test::GpuRender,
        Test::GpuFill,
        Test::GpuNbody,
        Test::GpuPeak,
        Test::GpuAi,
        Test::GpuConv,
        Test::GpuVram,
        Test::GpuFp64,
        Test::GpuReduce,
        Test::GpuDct,
        Test::LanPing,
        Test::LanTcp,
        Test::LanDns,
        Test::LanLoopback,
        Test::WebDns,
        Test::WebPing,
        Test::WebDownload,
        Test::WebUpload,
    ];
    pub const EVERYTHING: u64 = (1u64 << Test::ALL.len()) - 1;

    pub fn bit(self) -> u64 {
        1u64 << (self as u64)
    }
    pub fn kind(self) -> Kind {
        match self {
            Test::CpuPi | Test::CpuFma | Test::CpuRender | Test::CpuRaster | Test::CpuAi | Test::CpuPrimes | Test::CpuSort | Test::CpuVideo | Test::CpuAudio => Kind::Cpu,
            Test::RamBandwidth | Test::RamLatency => Kind::Ram,
            Test::StorageSeq | Test::StorageRandom => Kind::Storage,
            Test::GpuPeak | Test::GpuAi | Test::GpuGame | Test::GpuTrace | Test::GpuRender | Test::GpuFill | Test::GpuVram | Test::GpuFp64 | Test::GpuNbody | Test::GpuConv | Test::GpuReduce | Test::GpuDct => Kind::Gpu,
            Test::LanPing | Test::LanTcp | Test::LanDns | Test::LanLoopback => Kind::Lan,
            Test::WebDns | Test::WebPing | Test::WebDownload | Test::WebUpload => Kind::Web,
        }
    }
    /// Stable name used in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Test::CpuPi => "cpu_pi",
            Test::CpuFma => "cpu_fma",
            Test::CpuRender => "cpu_render",
            Test::CpuRaster => "cpu_raster",
            Test::CpuAi => "cpu_ai",
            Test::CpuPrimes => "cpu_primes",
            Test::CpuSort => "cpu_sort",
            Test::CpuVideo => "cpu_video",
            Test::CpuAudio => "cpu_audio",
            Test::RamBandwidth => "ram_bandwidth",
            Test::RamLatency => "ram_latency",
            Test::StorageSeq => "storage_seq",
            Test::StorageRandom => "storage_random",
            Test::GpuPeak => "gpu_peak",
            Test::GpuAi => "gpu_ai",
            Test::GpuGame => "gpu_game",
            Test::GpuTrace => "gpu_trace",
            Test::GpuRender => "gpu_render",
            Test::GpuFill => "gpu_fill",
            Test::GpuVram => "gpu_vram",
            Test::GpuFp64 => "gpu_fp64",
            Test::GpuNbody => "gpu_nbody",
            Test::GpuConv => "gpu_conv",
            Test::GpuReduce => "gpu_reduce",
            Test::GpuDct => "gpu_dct",
            Test::LanPing => "lan_ping",
            Test::LanTcp => "lan_tcp",
            Test::LanDns => "lan_dns",
            Test::LanLoopback => "lan_loopback",
            Test::WebDns => "web_dns",
            Test::WebPing => "web_ping",
            Test::WebDownload => "web_download",
            Test::WebUpload => "web_upload",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Test::CpuPi => "π digits",
            Test::CpuFma => "FMA peak",
            Test::CpuRender => "ray tracing",
            Test::CpuRaster => "3D scene",
            Test::CpuAi => "AI kernels",
            Test::CpuPrimes => "prime sieve",
            Test::CpuSort => "parallel sort",
            Test::CpuVideo => "video encode",
            Test::CpuAudio => "audio encode",
            Test::RamBandwidth => "bandwidth",
            Test::RamLatency => "latency",
            Test::StorageSeq => "sequential",
            Test::StorageRandom => "random 4 KiB",
            Test::GpuPeak => "FP32 peak",
            Test::GpuAi => "AI matrix multiply",
            Test::GpuGame => "3D game",
            Test::GpuTrace => "ray tracing",
            Test::GpuRender => "landscape",
            Test::GpuFill => "fill rate",
            Test::GpuVram => "VRAM copy",
            Test::GpuFp64 => "FP64 maths",
            Test::GpuNbody => "N-body",
            Test::GpuConv => "convolution",
            Test::GpuReduce => "reduction",
            Test::GpuDct => "video DCT",
            Test::LanPing => "gateway ping",
            Test::LanTcp => "TCP connect",
            Test::LanDns => "DNS resolver",
            Test::LanLoopback => "loopback stack",
            Test::WebDns => "DNS lookups",
            Test::WebPing => "ping 1.1.1.1",
            Test::WebDownload => "download",
            Test::WebUpload => "upload",
        }
    }
    /// Hover explanation.
    pub fn help(self) -> &'static str {
        match self {
            Test::CpuPi => "Hexadecimal digits of π (Bailey–Borwein–Plouffe) for the chosen seconds, one thread then all threads; verified against the known expansion.",
            Test::CpuFma => "Peak FP32 fused multiply-add rate of one core and of all cores (8-wide AVX2 loop).",
            Test::CpuRender => "A flower of 1,200 mirrors by ray tracing at 800×450: shadows and up to five reflections, every thread.",
            Test::CpuRaster => "An island of 41,000 triangles the way games draw it, by the processor alone: shadows, depth and four points for each pixel.",
            Test::CpuAi => "512³ FP32 matrix multiply, a 3×3 convolution layer and an MLP forward pass — the kernels behind training and inference.",
            Test::CpuPrimes => "Odd-only sieve of Eratosthenes to 100 000 000 on one thread, checked against the known prime count.",
            Test::CpuSort => "16 million 32-bit keys sorted on one thread and in parallel; results compared.",
            Test::CpuVideo => "Transform stage of a video encoder on 1080p frames: RGB-YUV 4:2:0, 8×8 DCT, quantisation.",
            Test::CpuAudio => "Analysis stage of a transform audio coder: 2048-point FFTs of 48 kHz stereo and band bit allocation.",
            Test::RamBandwidth => "Streaming read, write and copy over buffers far larger than the caches, all threads and one thread.",
            Test::RamLatency => "Dependent loads over a random cycle in 16 KiB … 512 MiB working sets: L1, L2, L3 and DRAM latency.",
            Test::StorageSeq => here!("Sequential write then read of the test file in 1 MiB blocks with the Windows cache bypassed. (The file is written in any case — the random tests need it.)"),
            Test::StorageRandom => "Random 4 KiB reads and writes at queue depth 1 for one second each: IOPS and latency.",
            Test::GpuPeak => "FP32 FMA peak of the shader cores from timestamp queries.",
            Test::GpuAi => "2048×2048 FP32 and FP16 matrix multiplies — the AI training / inference load.",
            Test::GpuGame => "A flight through a city at dusk in 1920×1080, built like a game: 800,000 triangles for each picture, shadows, reflections, smooth edges.",
            Test::GpuTrace => "Paths of light through a studio with mirrors, glass and gold: ray tracing in the shader cores, on every graphics card.",
            Test::GpuRender => "Mountains by a lake: every pixel feels its way along rays to the ground, the sun and the water.",
            Test::GpuFill => "24 alpha-blended full-screen layers: pixel fill rate.",
            Test::GpuVram => "128 MiB device-to-device copies: video memory bandwidth.",
            Test::GpuFp64 => "Double-precision peak (skipped on GPUs without FP64 shader support).",
            Test::GpuNbody => "All-pairs gravitational N-body with 16 384 bodies: parallel compute.",
            Test::GpuConv => "3×3 convolution layer, 64-64 channels at 128²: the AI layer type behind vision models.",
            Test::GpuReduce => "Parallel reduction of 16 M values: memory-bound compute.",
            Test::GpuDct => "8×8 DCT and quantisation of 1080p frames on the shader cores (not the video encoder block).",
            Test::LanPing => "40 ICMP echoes to the gateway every 100 ms: latency, jitter and loss on the local hop.",
            Test::LanTcp => "TCP connect time to the gateway (first open port of 80, 443, 53, 8080, 22).",
            Test::LanDns => "One raw DNS query per name to the configured resolver.",
            Test::LanLoopback => "Throughput of the TCP stack itself over 127.0.0.1 (bounded by CPU and stack, not by any link).",
            Test::WebDns => "Lookups of five well-known names: resolver speed.",
            Test::WebPing => "20 ICMP echoes to 1.1.1.1: Internet latency, jitter and loss.",
            Test::WebDownload => "Parallel streams from speed.cloudflare.com for the configured seconds; first-byte time comes from here too.",
            Test::WebUpload => "Parallel streams of random data to speed.cloudflare.com for the configured seconds.",
        }
    }
    /// Its most important number with the unit.
    pub fn words(self, value: f64) -> String {
        if !(value.is_finite() && value > 0.0) {
            return "none".to_owned();
        }
        match self {
            Test::CpuPi => format!("{} digits", crate::widgets::group_thousands(value as u64)),
            Test::CpuRender => format!("{} M rays/s", short(value)),
            Test::CpuRaster => format!("{} M tri/s", short(value)),
            Test::CpuPrimes => format!("{value:.0} M/s"),
            Test::CpuSort => format!("{value:.0} M keys/s"),
            Test::CpuAudio => format!("{value:.0} × realtime"),
            Test::CpuFma | Test::CpuAi | Test::GpuFp64 | Test::GpuNbody | Test::GpuConv => format!("{} GFLOPS", short(value)),
            Test::GpuPeak | Test::GpuAi => format!("{value:.2} TFLOPS"),
            Test::GpuTrace => format!("{} M paths/s", short(value)),
            Test::GpuGame | Test::GpuRender | Test::GpuDct | Test::CpuVideo => format!("{} fps", short(value)),
            Test::GpuFill => format!("{value:.1} Gpix/s"),
            Test::RamBandwidth | Test::GpuVram | Test::GpuReduce => format!("{} GB/s", short(value)),
            Test::LanLoopback => format!("{} Gb/s", short(value)),
            Test::RamLatency => format!("{} ns", short(value)),
            Test::StorageSeq => format!("{value:.0} MB/s"),
            Test::StorageRandom => format!("{} IOPS", crate::widgets::group_thousands(value as u64)),
            Test::LanPing | Test::LanTcp | Test::LanDns | Test::WebDns | Test::WebPing => format!("{value:.1} ms"),
            Test::WebDownload | Test::WebUpload => format!("{value:.0} Mbit/s"),
        }
    }
    /// Times: the shorter the better.
    pub fn less_is_better(self) -> bool {
        matches!(self, Test::RamLatency | Test::LanPing | Test::LanTcp | Test::LanDns | Test::WebDns | Test::WebPing)
    }
    /// The test that draws this picture.
    pub fn of_scene(file: &str) -> Option<Test> {
        Test::ALL.into_iter().find(|test| test.scene().is_some_and(|scene| scene.file == file))
    }
    /// What is to be seen while it runs.
    pub fn scene(self) -> Option<Scene> {
        let scene = |title, text, file| Some(Scene { title, text, file });
        match self {
            Test::CpuRender => scene("Flower of mirrors", "Ray tracing by the processor: every ball mirrors all the others, up to five times over", "ray tracer"),
            Test::CpuRaster => scene("Island", "3D by the processor: 41,000 triangles, drawn twice for each picture, once for the shadows", "rasterizer"),
            Test::GpuGame => scene("City at dusk", "Built like a game: shadows, reflections on the wet street, 800,000 triangles for each picture", "game"),
            Test::GpuTrace => scene("Studio", "Ray tracing: every step sends one more path of light through each pixel, and the noise clears", "rays"),
            Test::GpuRender => scene("Mountain lake", "Every pixel feels its way to the ground, from there to the sun, and over the water", "render"),
            Test::GpuFill => scene("City lights", "Fill rate: 24 layers over the whole picture, each blended with those below", "fill"),
            Test::GpuNbody => scene("Two galaxies", "N-body: each of 16,384 stars is pulled by all the others, nothing is a recording", "galaxy"),
            _ => None,
        }
    }
    /// Rough duration in seconds with the given options (per GPU adapter for GPU tests).
    pub fn seconds(self, o: &Options) -> f64 {
        let g = o.gpu_seconds;
        match self {
            Test::CpuPi => 2.0 * o.pi_seconds as f64,
            Test::CpuFma => 2.7,
            Test::CpuRender | Test::CpuRaster => 6.0,
            Test::CpuAi => 3.0,
            Test::CpuPrimes => 1.0,
            Test::CpuSort => 2.5,
            Test::CpuVideo => 2.5,
            Test::CpuAudio => 4.0,
            Test::RamBandwidth => 7.0,
            Test::RamLatency => 3.5,
            Test::StorageSeq => 0.5 + o.file_mb as f64 / 400.0,
            Test::StorageRandom => 2.2,
            Test::GpuPeak => g.min(2.0),
            Test::GpuAi => 2.0 * g,
            // long enough to be watched
            Test::GpuGame | Test::GpuTrace | Test::GpuRender | Test::GpuNbody => (g * 2.4).clamp(4.0, 16.0),
            Test::GpuFill => (g * 1.2).clamp(2.0, 6.0),
            Test::GpuVram => g.min(2.0),
            Test::GpuFp64 => g.min(1.5),
            Test::GpuConv => g.min(2.0),
            Test::GpuReduce => g.min(1.5),
            Test::GpuDct => g.min(1.5),
            Test::LanPing => 4.0,
            Test::LanTcp => 0.5,
            Test::LanDns => 0.5,
            Test::LanLoopback => 1.3,
            Test::WebDns => 0.5,
            Test::WebPing => 2.0,
            Test::WebDownload => o.net_seconds,
            Test::WebUpload => o.net_seconds,
        }
    }
    /// Mask from the settings' list of switched-off tests (comma separated keys).
    pub fn mask_from_skip(skip: &str) -> u64 {
        let mut mask = Test::EVERYTHING;
        for key in skip.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            if let Some(t) = Test::ALL.iter().find(|t| t.key() == key) {
                mask &= !t.bit();
            }
        }
        mask
    }
    /// The settings' list for a mask.
    pub fn skip_from_mask(mask: u64) -> String {
        Test::ALL.iter().filter(|t| mask & t.bit() == 0).map(|t| t.key()).collect::<Vec<_>>().join(",")
    }
}

/// "4.7", "27.3", "284": small numbers with a decimal.
fn short(value: f64) -> String {
    if value < 99.95 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    }
}

/// A test that draws something.
#[derive(Clone, Copy)]
pub struct Scene {
    pub title: &'static str,
    pub text: &'static str,
    /// Part of the name of the picture that is kept.
    pub file: &'static str,
}

/// The name of a kept picture.
pub fn scene_title(file: &str) -> &str {
    Test::ALL.iter().filter_map(|t| t.scene()).find(|s| s.file == file).map_or(file, |s| s.title)
}

/// Estimated seconds for the selected tests of `kinds` (GPU tests once per adapter).
pub fn estimate(kinds: &[Kind], o: &Options, gpu_adapters: usize) -> f64 {
    Test::ALL
        .iter()
        .filter(|t| kinds.contains(&t.kind()) && o.has(**t))
        .map(|t| if t.kind() == Kind::Gpu { t.seconds(o) * gpu_adapters.max(1) as f64 } else { t.seconds(o) })
        .sum()
}

/// Progress-bar bookkeeping for a run: each test gets a slice proportional to its estimate.
pub struct Slots {
    total: f64,
    used: f64,
}

impl Slots {
    pub fn new(tests: &[Test], o: &Options, mask: u64) -> Slots {
        let total: f64 = tests.iter().filter(|t| mask & t.bit() != 0).map(|t| t.seconds(o)).sum();
        Slots { total: total.max(1e-3), used: 0.0 }
    }
    /// (start, span) of the next test as fractions of the whole bar.
    pub fn next(&mut self, test: Test, o: &Options) -> (f32, f32) {
        let start = (self.used / self.total) as f32;
        let span = (test.seconds(o) / self.total) as f32;
        self.used += test.seconds(o);
        (start.min(1.0), span.min(1.0 - start.min(1.0)))
    }
}

/// Replaces or appends a keyed extra value.
pub fn set_extra(list: &mut Vec<(String, f64)>, key: &str, value: f64) {
    match list.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 = value,
        None => list.push((key.to_owned(), value)),
    }
}

/// Replaces or appends a labelled preview path.
pub fn set_preview(list: &mut Vec<(String, String)>, label: &str, path: String) {
    match list.iter_mut().find(|(l, _)| l == label) {
        Some(e) => e.1 = path,
        None => list.push((label.to_owned(), path)),
    }
}

/// What the running test is doing right now (drawn live by the UI).
#[derive(Clone, Default)]
pub struct Live {
    pub kind: Option<Kind>,
    pub test: Option<Test>,
    /// The tests of this run that are through, with their results in words.
    pub done: Vec<(Test, String, String)>,
    pub phase: String,
    /// 0..1 of the whole run.
    pub fraction: f32,
    /// Headline live number + unit (gauges / counters).
    pub number: f64,
    pub unit: String,
    /// Secondary readouts (label, value).
    pub values: Vec<(String, String)>,
    /// CPU: digits produced so far; GPU: adapter in test.
    pub text: String,
    /// Recent per-step measurements for a live sparkline.
    pub series: Vec<f32>,
    pub note: String,
    /// The picture that was drawn last (width, height, RGBA) and a change counter.
    pub frame: Option<Arc<(usize, usize, Vec<u8>)>>,
    pub frame_seq: u64,
}

#[derive(Clone, Default, Debug)]
pub struct CpuResult {
    pub when: f64,
    pub seconds: f64,
    pub threads: usize,
    pub single_digits: u64,
    pub single_terms_per_s: f64,
    pub multi_digits: u64,
    pub multi_terms_per_s: f64,
    pub single_gflops: f64,
    pub multi_gflops: f64,
    pub hex_prefix: String,
    pub verified: bool,
    /// Further workloads by key (render_mrays, render_fps, raster_mtris, raster_fps, ai_gemm_gflops,
    /// ai_conv_gflops, ai_inferences, primes_mnums, primes_ok, sort_single, sort_multi, sort_ok,
    /// video_fps, video_mpix, audio_single_x, audio_multi_x).
    pub extras: Vec<(String, f64)>,
    /// Saved frames of the CPU scenes (label, PNG path).
    pub previews: Vec<(String, String)>,
}

impl CpuResult {
    /// The threads with which a test ran.
    pub fn threads_of(&self, test: Test) -> usize {
        extra(&self.extras, &format!("threads_{}", test.key())).map_or(self.threads, |n| n as usize)
    }
}

#[derive(Clone, Default, Debug)]
pub struct RamResult {
    pub when: f64,
    pub threads: usize,
    pub read_gbs: f64,
    pub write_gbs: f64,
    pub copy_gbs: f64,
    pub single_read_gbs: f64,
    pub single_write_gbs: f64,
    /// (working-set label, ns per dependent access)
    pub latency: Vec<(String, f64)>,
}

#[derive(Clone, Default, Debug)]
pub struct StorageResult {
    pub when: f64,
    pub volume: String,
    pub file_mb: u64,
    pub seq_write_mbs: f64,
    pub seq_read_mbs: f64,
    pub rand_read_iops: f64,
    pub rand_read_us: f64,
    pub rand_write_iops: f64,
    pub rand_write_us: f64,
    pub error: String,
}

#[derive(Clone, Default, Debug)]
pub struct GpuResult {
    pub when: f64,
    pub name: String,
    pub fma_tflops: f64,
    pub fp32_tflops: f64,
    pub fp16_tflops: f64,
    pub game_fps: f64,
    pub game_mtris_s: f64,
    pub render_fps: f64,
    pub render_gsamples_s: f64,
    pub vram_gbs: f64,
    pub fill_gpix_s: f64,
    pub busy_note: String,
    pub error: String,
    /// (label, PNG path) of the scenes the adapter rendered during the run.
    pub previews: Vec<(String, String)>,
    /// Further workloads by key (fp64_gflops, nbody_gflops, nbody_ginter, conv_gflops, reduce_gbs, dct_fps).
    pub extras: Vec<(String, f64)>,
}

#[derive(Clone, Default, Debug)]
pub struct LanResult {
    pub when: f64,
    pub gateway: String,
    pub sent: u32,
    pub received: u32,
    pub ping_min: f64,
    pub ping_avg: f64,
    pub ping_max: f64,
    pub jitter: f64,
    pub tcp_port: u16,
    pub tcp_connect_ms: f64,
    pub dns_server: String,
    pub dns_ms: f64,
    pub loopback_gbs: f64,
    pub link_mbps: f64,
    pub adapter: String,
    pub error: String,
}

#[derive(Clone, Default, Debug)]
pub struct WebResult {
    pub when: f64,
    pub dns_ms: f64,
    pub ping_target: String,
    pub ping_avg: f64,
    pub ping_min: f64,
    pub jitter: f64,
    pub loss_pct: f64,
    pub ttfb_ms: f64,
    pub download_mbps: f64,
    pub upload_mbps: f64,
    pub download_mb: f64,
    pub upload_mb: f64,
    pub server: String,
    pub error: String,
    /// Adapter the sockets were bound to ("" = Windows' own route) and the protocol used.
    pub adapter: String,
    pub protocol: String,
}

#[derive(Clone, Default)]
pub struct Results {
    pub cpu: Option<CpuResult>,
    pub ram: Option<RamResult>,
    pub storage: Vec<StorageResult>,
    pub gpu: Vec<GpuResult>,
    pub lan: Option<LanResult>,
    pub web: Option<WebResult>,
}

impl Results {
    /// The most important number of a test, for each device it ran on.
    pub fn of(&self, test: Test) -> Vec<(String, f64)> {
        let cpu = |value: fn(&CpuResult) -> f64| self.cpu.iter().map(value).map(|v| (String::new(), v)).collect();
        let more = |key: &str| self.cpu.iter().filter_map(|r| extra(&r.extras, key)).map(|v| (String::new(), v)).collect();
        let gpu = |value: fn(&GpuResult) -> f64| self.gpu.iter().map(|r| (r.name.clone(), value(r))).collect();
        let gpu_more = |key: &str| self.gpu.iter().map(|r| (r.name.clone(), extra(&r.extras, key).unwrap_or(0.0))).collect();
        let one = |value: Option<f64>| value.map(|v| (String::new(), v)).into_iter().collect();
        let found: Vec<(String, f64)> = match test {
            Test::CpuPi => cpu(|r| r.multi_digits as f64),
            Test::CpuFma => cpu(|r| r.multi_gflops),
            Test::CpuRender => more("render_mrays"),
            Test::CpuRaster => more("raster_mtris"),
            Test::CpuAi => more("ai_gemm_gflops"),
            Test::CpuPrimes => more("primes_mnums"),
            Test::CpuSort => more("sort_multi"),
            Test::CpuVideo => more("video_fps"),
            Test::CpuAudio => more("audio_multi_x"),
            Test::RamBandwidth => one(self.ram.as_ref().map(|r| r.read_gbs)),
            Test::RamLatency => one(self.ram.as_ref().and_then(|r| r.latency.last()).map(|(_, ns)| *ns)),
            Test::StorageSeq => self.storage.iter().map(|r| (r.volume.clone(), r.seq_read_mbs)).collect(),
            Test::StorageRandom => self.storage.iter().map(|r| (r.volume.clone(), r.rand_read_iops)).collect(),
            Test::GpuPeak => gpu(|r| r.fma_tflops),
            Test::GpuAi => gpu(|r| r.fp32_tflops),
            Test::GpuGame => gpu(|r| r.game_fps),
            Test::GpuTrace => gpu_more("trace_mpaths"),
            Test::GpuRender => gpu(|r| r.render_fps),
            Test::GpuFill => gpu(|r| r.fill_gpix_s),
            Test::GpuVram => gpu(|r| r.vram_gbs),
            Test::GpuFp64 => gpu_more("fp64_gflops"),
            Test::GpuNbody => gpu_more("nbody_gflops"),
            Test::GpuConv => gpu_more("conv_gflops"),
            Test::GpuReduce => gpu_more("reduce_gbs"),
            Test::GpuDct => gpu_more("dct_fps"),
            Test::LanPing => one(self.lan.as_ref().map(|r| r.ping_avg)),
            Test::LanTcp => one(self.lan.as_ref().map(|r| r.tcp_connect_ms)),
            Test::LanDns => one(self.lan.as_ref().map(|r| r.dns_ms)),
            Test::LanLoopback => one(self.lan.as_ref().map(|r| r.loopback_gbs)),
            Test::WebDns => one(self.web.as_ref().map(|r| r.dns_ms)),
            Test::WebPing => one(self.web.as_ref().map(|r| r.ping_avg)),
            Test::WebDownload => one(self.web.as_ref().map(|r| r.download_mbps)),
            Test::WebUpload => one(self.web.as_ref().map(|r| r.upload_mbps)),
        };
        found
    }

    /// When a section was run last, on this volume or graphics card.
    pub fn when(&self, kind: Kind, on: &str) -> f64 {
        self.about(kind, on).0
    }

    /// Why the last run of a section came to nothing; empty when all went well.
    pub fn error(&self, kind: Kind, on: &str) -> &str {
        self.about(kind, on).1
    }

    fn about(&self, kind: Kind, on: &str) -> (f64, &str) {
        let found = match kind {
            Kind::Cpu => self.cpu.as_ref().map(|r| (r.when, "")),
            Kind::Ram => self.ram.as_ref().map(|r| (r.when, "")),
            Kind::Storage => self.storage.iter().find(|r| r.volume == on).map(|r| (r.when, r.error.as_str())),
            Kind::Gpu => self.gpu.iter().find(|r| r.name == on).map(|r| (r.when, r.error.as_str())),
            Kind::Lan => self.lan.as_ref().map(|r| (r.when, r.error.as_str())),
            Kind::Web => self.web.as_ref().map(|r| (r.when, r.error.as_str())),
        };
        found.unwrap_or((0.0, ""))
    }

    /// The same in words; a test without a result is left out.
    pub fn words(&self, test: Test) -> Vec<(String, String)> {
        self.of(test).into_iter().filter(|(_, v)| *v > 0.0).map(|(on, v)| (on, test.words(v))).collect()
    }
}

#[derive(Clone, Copy)]
pub struct Options {
    /// Seconds for each of the two π runs (single / multi).
    pub pi_seconds: u64,
    /// Seconds per GPU test.
    pub gpu_seconds: f64,
    /// Storage test file size in MB.
    pub file_mb: u64,
    /// Internet test: seconds per direction and parallel streams.
    pub net_seconds: f64,
    pub down_streams: usize,
    pub up_streams: usize,
    /// Worker threads for the CPU / memory tests (0 = every logical processor).
    pub threads: usize,
    /// Selected tests (`Test::bit`); a section runs only these.
    pub tests: u64,
}

impl Options {
    pub fn from_settings(s: &crate::settings::UserSettings) -> Options {
        Options {
            pi_seconds: s.bench_pi_seconds.clamp(3, 120),
            gpu_seconds: (s.bench_gpu_seconds as f64).clamp(1.0, 8.0),
            file_mb: s.bench_file_mb.clamp(10, 1000),
            net_seconds: (s.bench_net_seconds as f64).clamp(3.0, 30.0),
            down_streams: s.bench_down_streams.clamp(1, 8),
            up_streams: s.bench_up_streams.clamp(1, 4),
            threads: s.bench_threads,
            tests: Test::mask_from_skip(&s.bench_skip),
        }
    }
    pub fn has(&self, t: Test) -> bool {
        self.tests & t.bit() != 0
    }
    pub fn worker_threads(&self) -> usize {
        let all = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        if self.threads == 0 { all } else { self.threads.min(all).max(1) }
    }
}

pub struct State {
    pub live: Live,
    pub results: Results,
    pub previous: Results,
    /// Every number so far, and which of them are new.
    pub marks: Arc<marks::Marks>,
    pub running: bool,
    /// How many runs there have been since the start of Pulse, and the sections of the newest one.
    pub runs: u64,
    pub plan: Vec<Kind>,
    pub queue: Vec<Kind>,
    pub cancel: Arc<AtomicBool>,
    pub log: Vec<String>,
    pub volume: String,
    pub options: Options,
    pub volumes: Vec<storage::Volume>,
    pub gpu_adapters: Vec<String>,
    /// Current load of every GPU when the run started (name, %), for the honesty note.
    pub gpu_loads: Vec<(String, f32)>,
    /// Network adapter the Internet / local tests are bound to (None = Windows' own route).
    pub net_adapter: Option<crate::snapshot::AdapterInfo>,
}

pub type Hub = Arc<Mutex<State>>;

pub fn new_hub() -> Hub {
    let (results, previous) = load();
    let marks = Arc::new(marks::Marks::load(&results, &previous));
    let volumes = storage::volumes();
    let volume = volumes.first().map(|v| v.letter.clone()).unwrap_or_else(|| "C:".to_owned());
    Arc::new(Mutex::new(State {
        live: Live::default(),
        results,
        previous,
        marks,
        running: false,
        runs: 0,
        plan: Vec::new(),
        queue: Vec::new(),
        cancel: Arc::new(AtomicBool::new(false)),
        log: Vec::new(),
        volume,
        options: Options { pi_seconds: 30, gpu_seconds: 2.5, file_mb: 50, net_seconds: 8.0, down_streams: 4, up_streams: 2, threads: 0, tests: Test::EVERYTHING },
        volumes,
        gpu_adapters: gpu::adapter_names(),
        gpu_loads: Vec::new(),
        net_adapter: None,
    }))
}

/// Progress channel for the running test.
pub struct Reporter {
    /// None when nobody watches.
    hub: Option<Hub>,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
    last_paint: Mutex<Instant>,
}

impl Reporter {
    /// For a load that is measured somewhere else.
    pub fn quiet(cancel: Arc<AtomicBool>) -> Reporter {
        Reporter { hub: None, ctx: egui::Context::default(), cancel, last_paint: Mutex::new(Instant::now()) }
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn paint(&self) {
        let mut last = self.last_paint.lock().unwrap();
        if last.elapsed().as_millis() >= 40 {
            *last = Instant::now();
            self.ctx.request_repaint();
        }
    }
    pub fn update(&self, f: impl FnOnce(&mut Live)) {
        let Some(hub) = &self.hub else { return };
        if let Ok(mut s) = hub.lock() {
            f(&mut s.live);
        }
        self.paint();
    }
    pub fn phase(&self, phase: &str, fraction: f32) {
        self.update(|l| {
            l.phase = phase.to_owned();
            l.fraction = fraction;
            l.series.clear();
            l.number = 0.0;
        });
    }
    /// The next test begins: what the last one showed goes.
    pub fn begin(&self, test: Test, phase: &str, fraction: f32) {
        self.update(|l| {
            l.test = Some(test);
            l.frame = None;
            l.values.clear();
        });
        self.phase(phase, fraction);
    }
    /// A test is through; its most important number.
    pub fn done(&self, test: Test, value: f64) {
        self.update(|l| {
            let on = if test.kind() == Kind::Gpu { l.text.clone() } else { String::new() };
            l.done.push((test, on, test.words(value)));
        });
    }
    pub fn number(&self, number: f64, unit: &str, fraction: f32) {
        self.update(|l| {
            l.number = number;
            l.unit = unit.to_owned();
            l.fraction = fraction;
        });
    }
    pub fn push(&self, sample: f32) {
        self.update(|l| {
            l.series.push(sample);
            if l.series.len() > 240 {
                l.series.remove(0);
            }
        });
    }
    pub fn values(&self, values: Vec<(String, String)>) {
        self.update(|l| l.values = values);
    }
    pub fn text(&self, text: String) {
        self.update(|l| l.text = text);
    }
    pub fn note(&self, note: &str) {
        self.update(|l| l.note = note.to_owned());
    }
    pub fn frame(&self, w: usize, h: usize, rgba: Vec<u8>) {
        self.update(|l| {
            l.frame = Some(Arc::new((w, h, rgba)));
            l.frame_seq += 1;
        });
    }
}

/// Starts the given tests on a worker thread (ignored while a run is active).
pub fn start(hub: &Hub, kinds: Vec<Kind>, ctx: egui::Context) {
    let (cancel, options, volume, gpu_loads, adapter, earlier) = {
        let mut s = hub.lock().unwrap();
        // sections without a single selected test are left out
        let kinds: Vec<Kind> = kinds.into_iter().filter(|k| k.tests().iter().any(|t| s.options.has(*t))).collect();
        if s.running || kinds.is_empty() {
            return;
        }
        s.running = true;
        s.runs += 1;
        s.plan = kinds.clone();
        s.queue = kinds.clone();
        s.cancel = Arc::new(AtomicBool::new(false));
        s.live = Live { frame_seq: s.live.frame_seq, ..Live::default() };
        s.log.clear();
        Arc::make_mut(&mut s.marks).begin(kinds.len());
        (Arc::clone(&s.cancel), s.options, s.volume.clone(), s.gpu_loads.clone(), s.net_adapter.clone(), s.results.clone())
    };
    let kinds: Vec<Kind> = { hub.lock().unwrap().queue.clone() };
    let hub2 = Arc::clone(hub);
    let reporter = Reporter { hub: Some(Arc::clone(hub)), ctx: ctx.clone(), cancel, last_paint: Mutex::new(Instant::now()) };
    let _ = std::thread::Builder::new().name("pulse-bench".into()).spawn(move || {
        for kind in kinds {
            if reporter.cancelled() {
                break;
            }
            {
                let mut s = hub2.lock().unwrap();
                s.live = Live { kind: Some(kind), done: std::mem::take(&mut s.live.done), frame_seq: s.live.frame_seq, ..Default::default() };
                s.queue.retain(|k| *k != kind);
            }
            let started = Instant::now();
            let selected = kind.tests().iter().filter(|t| options.has(**t)).count();
            match kind {
                Kind::Cpu => {
                    let r = cpu::run(&reporter, &options, earlier.cpu.as_ref());
                    let mut s = hub2.lock().unwrap();
                    s.previous.cpu = s.results.cpu.take();
                    s.results.cpu = Some(r);
                }
                Kind::Ram => {
                    let r = ram::run(&reporter, &options, earlier.ram.as_ref());
                    let mut s = hub2.lock().unwrap();
                    s.previous.ram = s.results.ram.take();
                    s.results.ram = Some(r);
                }
                Kind::Storage => {
                    let r = storage::run(&reporter, &volume, &options, earlier.storage.iter().find(|x| x.volume == volume));
                    let mut s = hub2.lock().unwrap();
                    if let Some(old) = s.results.storage.iter().position(|x| x.volume == r.volume) {
                        let old = s.results.storage.remove(old);
                        s.previous.storage.retain(|x| x.volume != old.volume);
                        s.previous.storage.push(old);
                    }
                    s.results.storage.push(r);
                }
                Kind::Gpu => {
                    let list = gpu::run_all(&reporter, &options, &gpu_loads, &earlier.gpu);
                    let mut s = hub2.lock().unwrap();
                    if !list.is_empty() {
                        s.previous.gpu = std::mem::take(&mut s.results.gpu);
                        s.results.gpu = list;
                    }
                }
                Kind::Lan => {
                    let r = network::run_lan(&reporter, &options, adapter.as_ref(), earlier.lan.as_ref());
                    let mut s = hub2.lock().unwrap();
                    s.previous.lan = s.results.lan.take();
                    s.results.lan = Some(r);
                }
                Kind::Web => {
                    let r = network::run_web(&reporter, &options, adapter.as_ref(), earlier.web.as_ref());
                    let mut s = hub2.lock().unwrap();
                    s.previous.web = s.results.web.take();
                    s.results.web = Some(r);
                }
            }
            {
                let mut s = hub2.lock().unwrap();
                let all = kind.tests().len();
                let which = if selected == all { String::new() } else { format!(" · {selected} of {all} tests") };
                s.log.push(format!("{} finished in {:.1} s{which}", kind.label(), started.elapsed().as_secs_f64()));
                let (ran, marks) = marks::measured(&earlier, &s.results, kind, &options, &volume, reporter.cancelled());
                Arc::make_mut(&mut s.marks).add(kind, ran, marks);
                s.marks.save();
                if !reporter.cancelled() {
                    // now with the numbers that are kept
                    let through: Vec<(Test, String, String)> = kind
                        .tests()
                        .into_iter()
                        .filter(|t| options.has(*t))
                        .flat_map(|t| {
                            let mut words = s.results.words(t);
                            words.retain(|(on, _)| kind != Kind::Storage || *on == s.volume);
                            if words.is_empty() {
                                words.push((String::new(), "none".to_owned()));
                            }
                            words.into_iter().map(move |(on, words)| (t, on, words))
                        })
                        .collect();
                    s.live.done.retain(|(t, ..)| t.kind() != kind);
                    s.live.done.extend(through);
                }
                let text = serialize(&s.results, &s.previous);
                let _ = std::fs::write(path(), text);
            }
        }
        let mut s = hub2.lock().unwrap();
        s.running = false;
        s.queue.clear();
        s.live.kind = None;
        s.live.phase = "done".to_owned();
        ctx.request_repaint();
    });
}

pub fn now_unix() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

// ---- persistence (one line per result, `|`-separated fields) ----------------------

fn path() -> std::path::PathBuf {
    crate::settings::data_dir().join("benchmarks.txt")
}

fn esc(s: &str) -> String {
    s.replace('|', "/").replace('\n', " ")
}

/// The scenes have changed when this number goes up: speeds measured with other ones are not
/// comparable and are dropped.
const SCENES: u32 = 2;

fn forget_scenes(results: &mut Results) {
    if let Some(cpu) = &mut results.cpu {
        cpu.previews.clear();
        cpu.extras.retain(|(key, _)| !key.starts_with("render_") && !key.starts_with("raster_"));
    }
    for gpu in &mut results.gpu {
        gpu.previews.clear();
        (gpu.game_fps, gpu.game_mtris_s, gpu.render_fps, gpu.render_gsamples_s) = (0.0, 0.0, 0.0, 0.0);
    }
}

fn serialize(results: &Results, previous: &Results) -> String {
    let mut out = format!("scenes={SCENES}\n");
    for (prefix, r) in [("", results), ("prev.", previous)] {
        if let Some(c) = &r.cpu {
            let extras: Vec<String> = c.extras.iter().map(|(k, v)| format!("{}:{v}", esc(k))).collect();
            let previews: Vec<String> = c.previews.iter().map(|(l, p)| format!("{}:{}", esc(l), esc(p))).collect();
            out.push_str(&format!(
                "{prefix}cpu={}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
                c.when, c.seconds, c.threads, c.single_digits, c.single_terms_per_s, c.multi_digits, c.multi_terms_per_s, c.single_gflops, c.multi_gflops, esc(&c.hex_prefix), c.verified, extras.join(","), previews.join(",")
            ));
        }
        if let Some(m) = &r.ram {
            let lat: Vec<String> = m.latency.iter().map(|(k, v)| format!("{}:{v}", esc(k))).collect();
            out.push_str(&format!("{prefix}ram={}|{}|{}|{}|{}|{}|{}|{}\n", m.when, m.threads, m.read_gbs, m.write_gbs, m.copy_gbs, m.single_read_gbs, m.single_write_gbs, lat.join(",")));
        }
        for s in &r.storage {
            out.push_str(&format!(
                "{prefix}storage={}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
                s.when, esc(&s.volume), s.file_mb, s.seq_write_mbs, s.seq_read_mbs, s.rand_read_iops, s.rand_read_us, s.rand_write_iops, s.rand_write_us, esc(&s.error)
            ));
        }
        for g in &r.gpu {
            let previews: Vec<String> = g.previews.iter().map(|(l, p)| format!("{}:{}", esc(l), esc(p))).collect();
            let extras: Vec<String> = g.extras.iter().map(|(k, v)| format!("{}:{v}", esc(k))).collect();
            out.push_str(&format!(
                "{prefix}gpu={}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
                g.when, esc(&g.name), g.fp32_tflops, g.fp16_tflops, g.game_fps, g.game_mtris_s, g.render_fps, g.render_gsamples_s, g.vram_gbs, g.fill_gpix_s, esc(&g.busy_note), esc(&g.error), g.fma_tflops, previews.join(","), extras.join(",")
            ));
        }
        if let Some(l) = &r.lan {
            out.push_str(&format!(
                "{prefix}lan={}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
                l.when, esc(&l.gateway), l.sent, l.received, l.ping_min, l.ping_avg, l.ping_max, l.jitter, l.tcp_port, l.tcp_connect_ms, esc(&l.dns_server), l.dns_ms, l.loopback_gbs, l.link_mbps, esc(&l.adapter), esc(&l.error)
            ));
        }
        if let Some(w) = &r.web {
            out.push_str(&format!(
                "{prefix}web={}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
                w.when, w.dns_ms, esc(&w.ping_target), w.ping_avg, w.ping_min, w.jitter, w.loss_pct, w.ttfb_ms, w.download_mbps, w.upload_mbps, w.download_mb, w.upload_mb, esc(&w.server), esc(&w.error), esc(&w.adapter), esc(&w.protocol)
            ));
        }
    }
    out
}

fn parse_extras(field: &str) -> Vec<(String, f64)> {
    field
        .split(',')
        .filter_map(|p| p.rsplit_once(':').and_then(|(k, v)| v.parse::<f64>().ok().map(|v| (k.to_owned(), v))))
        .collect()
}

fn parse_previews(field: &str) -> Vec<(String, String)> {
    field
        .split(',')
        .filter_map(|p| p.split_once(':').map(|(l, path)| (l.to_owned(), path.to_owned())))
        .filter(|(_, p)| std::path::Path::new(p).exists())
        .collect()
}

/// Value of an extra workload result by key.
pub fn extra(list: &[(String, f64)], key: &str) -> Option<f64> {
    list.iter().find(|(k, _)| k == key).map(|(_, v)| *v).filter(|v| v.is_finite() && *v != 0.0)
}

fn load() -> (Results, Results) {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    let mut results = Results::default();
    let mut previous = Results::default();
    let mut scenes = 1;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let (target, key) = match key.strip_prefix("prev.") {
            Some(k) => (&mut previous, k),
            None => (&mut results, key),
        };
        let f: Vec<&str> = value.split('|').collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let int = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let txt = |i: usize| f.get(i).map(|v| v.to_string()).unwrap_or_default();
        match key {
            "scenes" => scenes = int(0) as u32,
            "cpu" if f.len() >= 11 => {
                target.cpu = Some(CpuResult {
                    when: num(0),
                    seconds: num(1),
                    threads: int(2) as usize,
                    single_digits: int(3),
                    single_terms_per_s: num(4),
                    multi_digits: int(5),
                    multi_terms_per_s: num(6),
                    single_gflops: num(7),
                    multi_gflops: num(8),
                    hex_prefix: txt(9),
                    verified: f.get(10).map(|v| *v == "true").unwrap_or(false),
                    extras: parse_extras(f.get(11).copied().unwrap_or("")),
                    previews: parse_previews(f.get(12).copied().unwrap_or("")),
                });
            }
            "ram" if f.len() >= 8 => {
                let latency = f[7]
                    .split(',')
                    .filter_map(|p| p.split_once(':').and_then(|(k, v)| v.parse::<f64>().ok().map(|v| (k.to_owned(), v))))
                    .collect();
                target.ram = Some(RamResult { when: num(0), threads: int(1) as usize, read_gbs: num(2), write_gbs: num(3), copy_gbs: num(4), single_read_gbs: num(5), single_write_gbs: num(6), latency });
            }
            "storage" if f.len() >= 10 => target.storage.push(StorageResult {
                when: num(0),
                volume: txt(1),
                file_mb: int(2),
                seq_write_mbs: num(3),
                seq_read_mbs: num(4),
                rand_read_iops: num(5),
                rand_read_us: num(6),
                rand_write_iops: num(7),
                rand_write_us: num(8),
                error: txt(9),
            }),
            "gpu" if f.len() >= 12 => target.gpu.push(GpuResult {
                when: num(0),
                name: txt(1),
                fp32_tflops: num(2),
                fp16_tflops: num(3),
                game_fps: num(4),
                game_mtris_s: num(5),
                render_fps: num(6),
                render_gsamples_s: num(7),
                vram_gbs: num(8),
                fill_gpix_s: num(9),
                busy_note: txt(10),
                error: txt(11),
                fma_tflops: num(12),
                previews: parse_previews(f.get(13).copied().unwrap_or("")),
                extras: parse_extras(f.get(14).copied().unwrap_or("")),
            }),
            "lan" if f.len() >= 16 => {
                target.lan = Some(LanResult {
                    when: num(0),
                    gateway: txt(1),
                    sent: int(2) as u32,
                    received: int(3) as u32,
                    ping_min: num(4),
                    ping_avg: num(5),
                    ping_max: num(6),
                    jitter: num(7),
                    tcp_port: int(8) as u16,
                    tcp_connect_ms: num(9),
                    dns_server: txt(10),
                    dns_ms: num(11),
                    loopback_gbs: num(12),
                    link_mbps: num(13),
                    adapter: txt(14),
                    error: txt(15),
                });
            }
            "web" if f.len() >= 14 => {
                target.web = Some(WebResult {
                    when: num(0),
                    dns_ms: num(1),
                    ping_target: txt(2),
                    ping_avg: num(3),
                    ping_min: num(4),
                    jitter: num(5),
                    loss_pct: num(6),
                    ttfb_ms: num(7),
                    download_mbps: num(8),
                    upload_mbps: num(9),
                    download_mb: num(10),
                    upload_mb: num(11),
                    server: txt(12),
                    error: txt(13),
                    adapter: txt(14),
                    protocol: txt(15),
                });
            }
            _ => {}
        }
    }
    if scenes != SCENES {
        forget_scenes(&mut results);
        forget_scenes(&mut previous);
    }
    (results, previous)
}
