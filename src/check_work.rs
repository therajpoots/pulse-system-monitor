//! The two tests of the check that let the PC work: patterns through the free memory, and a minute or two of
//! full load. Both leave room for everything else, run at a lower priority, and end at once when asked to.

use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::check::Heat;
use crate::snapshot::{MemSample, Snapshot};

const GIB: u64 = 1 << 30;

// ---- memory -----------------------------------------------------------------------------------------------

/// What is written: each finds other faults. `n` is the number of the place, `round` changes with every pass.
const PATTERNS: [(&str, fn(u64, u64) -> u64); 6] = [
    ("every second bit", |_, _| 0x5555_5555_5555_5555),
    ("the other bits", |_, _| 0xaaaa_aaaa_aaaa_aaaa),
    ("one bit that wanders", |n, round| 1 << ((n + round) % 64)),
    ("one gap that wanders", |n, round| !(1 << ((n + round) % 64))),
    ("the number of each place", |n, _| n.wrapping_mul(0x9e37_79b9_7f4a_7c15)),
    ("random numbers", |n, round| mixed(n ^ round.wrapping_mul(0xd1b5_4a32_d192_ed03))),
];

/// Scatters the bits of a number.
fn mixed(n: u64) -> u64 {
    let n = (n ^ n >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let n = (n ^ n >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    n ^ n >> 31
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryState {
    /// How much is tested.
    pub bytes: u64,
    /// How far it is, 0 to 1.
    pub done: f32,
    pub pattern: &'static str,
    pub passes: u32,
    pub wrong: u64,
    /// The bits that were wrong in the first bad place.
    pub bits: u64,
    pub over: bool,
    pub error: Option<String>,
}

pub struct MemoryTest {
    state: Arc<Mutex<MemoryState>>,
    stop: Arc<AtomicBool>,
}

/// How much can be tested without pushing anything else out: half of what is free, and half of what the
/// system would still hand out.
pub fn testable(mem: &MemSample) -> u64 {
    let promised = mem.commit_limit.saturating_sub(mem.commit_total);
    let room = if mem.commit_limit > 0 { mem.available.min(promised) } else { mem.available };
    let half = (room / 2).min(24 * GIB);
    if half < GIB / 4 { 0 } else { half }
}

impl MemoryTest {
    pub fn start(ctx: &egui::Context, bytes: u64, seconds: f64) -> MemoryTest {
        let test = MemoryTest { state: Arc::new(Mutex::new(MemoryState { bytes, ..MemoryState::default() })), stop: Default::default() };
        let (state, stop, ctx) = (Arc::clone(&test.state), Arc::clone(&test.stop), ctx.clone());
        let work = move || {
            let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 8);
            let error = patterns(bytes, seconds, threads, &state, &stop, &ctx).err();
            if let Ok(mut state) = state.lock() {
                state.error = error;
                state.over = true;
            }
            ctx.request_repaint();
        };
        let _ = std::thread::Builder::new().name("memory check".to_owned()).spawn(work);
        test
    }

    pub fn state(&self) -> MemoryState {
        self.state.lock().map(|state| state.clone()).unwrap_or_default()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for MemoryTest {
    fn drop(&mut self) {
        self.stop();
    }
}

fn patterns(bytes: u64, seconds: f64, threads: usize, state: &Mutex<MemoryState>, stop: &AtomicBool, ctx: &egui::Context) -> Result<(), String> {
    const PIECE: usize = 8 << 20;
    let count = (bytes / 8) as usize / PIECE;
    let mut pieces: Vec<Vec<u64>> = Vec::with_capacity(count);
    for _ in 0..count {
        let mut piece = Vec::new();
        // the system may have less to give than it said
        if piece.try_reserve_exact(PIECE).is_err() {
            break;
        }
        piece.resize(PIECE, 0);
        pieces.push(piece);
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
    }
    if pieces.is_empty() {
        return Err("There is too little free memory for a test. Close some programs first.".to_owned());
    }
    if let Ok(mut state) = state.lock() {
        state.bytes = (pieces.len() * PIECE * 8) as u64;
    }
    let began = Instant::now();
    let share = pieces.len().div_ceil(threads);
    for round in 0u64.. {
        for (n, (name, pattern)) in PATTERNS.into_iter().enumerate() {
            if let Ok(mut state) = state.lock() {
                state.pattern = name;
            }
            let (wrong, bits) = (AtomicU64::new(0), AtomicU64::new(0));
            std::thread::scope(|scope| {
                for (part, pieces) in pieces.chunks_mut(share).enumerate() {
                    let (wrong, bits) = (&wrong, &bits);
                    let first = (part * share * PIECE) as u64;
                    scope.spawn(move || {
                        crate::sources::win::step_back(false);
                        // all of it is written before any of it is read, so that nothing comes from a cache
                        for (n, piece) in pieces.iter_mut().enumerate() {
                            let first = first + (n * PIECE) as u64;
                            for (i, place) in piece.iter_mut().enumerate() {
                                *place = pattern(first + i as u64, round);
                            }
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                        }
                        for (n, piece) in pieces.iter().enumerate() {
                            let first = first + (n * PIECE) as u64;
                            let odd = black_box(piece).iter().enumerate().map(|(i, place)| *place ^ pattern(first + i as u64, round)).fold(0, |all, bits| all | bits);
                            if odd != 0 {
                                let count = piece.iter().enumerate().filter(|(i, place)| **place != pattern(first + *i as u64, round)).count();
                                wrong.fetch_add(count.max(1) as u64, Ordering::Relaxed);
                                bits.fetch_or(odd, Ordering::Relaxed);
                            }
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                        }
                    });
                }
            });
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let passes = round as u32 * PATTERNS.len() as u32 + n as u32 + 1;
            let done = (began.elapsed().as_secs_f64() / seconds).max(f64::from(passes) / PATTERNS.len() as f64 / 100.0) as f32;
            if let Ok(mut state) = state.lock() {
                state.passes = passes;
                state.wrong += wrong.load(Ordering::Relaxed);
                state.bits |= bits.load(Ordering::Relaxed);
                state.done = done.min(1.0);
            }
            ctx.request_repaint();
            // every pattern once at least, however slow the PC is
            if began.elapsed().as_secs_f64() >= seconds && passes as usize >= PATTERNS.len() {
                return Ok(());
            }
        }
    }
    Ok(())
}

// ---- load -------------------------------------------------------------------------------------------------

/// One reading during the load.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moment {
    pub at: f32,
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    /// Clock of the processor in percent of the one it is sold with.
    pub pace: Option<f32>,
    pub gpu_slowed: Option<f32>,
}

pub struct LoadTest {
    pub seconds: f32,
    began: Instant,
    stop: Arc<AtomicBool>,
    /// The graphics card takes part, or why it does not.
    pub card: Arc<Mutex<Option<String>>>,
    pub moments: Vec<Moment>,
    last: u64,
    over: Option<f32>,
    /// Nothing works: the curves are those of a picture for the guide.
    made_up: bool,
}

impl LoadTest {
    /// `card`: the graphics card that works along.
    pub fn start(seconds: f32, card: Option<String>) -> LoadTest {
        let test = LoadTest { seconds, began: Instant::now(), stop: Default::default(), card: Default::default(), moments: Vec::new(), last: 0, over: None, made_up: false };
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        for _ in 0..threads {
            let stop = Arc::clone(&test.stop);
            let work = move || {
                crate::sources::win::step_back(false);
                let mut value = 1.000_1f64;
                while !stop.load(Ordering::Relaxed) {
                    value = calculate(value);
                }
                black_box(value);
            };
            let _ = std::thread::Builder::new().name("load check".to_owned()).spawn(work);
        }
        if let Some(name) = card {
            let (stop, said) = (Arc::clone(&test.stop), Arc::clone(&test.card));
            let work = move || {
                let result = crate::benchmarks::gpu::Load::new(&name, Arc::clone(&stop)).and_then(|load| {
                    while !stop.load(Ordering::Relaxed) {
                        load.run(4.0)?;
                    }
                    Ok(())
                });
                if let (Err(why), Ok(mut said)) = (result, said.lock()) {
                    *said = Some(why);
                }
            };
            let _ = std::thread::Builder::new().name("card check".to_owned()).spawn(work);
        }
        test
    }

    /// Takes in the newest readings; true as long as it runs.
    pub fn follow(&mut self, snap: &Snapshot) -> bool {
        if self.over.is_some() {
            return false;
        }
        let at = self.began.elapsed().as_secs_f32();
        if snap.seq != self.last {
            self.last = snap.seq;
            self.moments.push(if self.made_up { made_up(at) } else { moment(at, snap) });
        }
        if at >= self.seconds {
            self.end();
        }
        self.over.is_none()
    }

    pub fn end(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.over.get_or_insert(self.began.elapsed().as_secs_f32().min(self.seconds));
    }

    pub fn runs(&self) -> bool {
        self.over.is_none()
    }

    pub fn done(&self) -> f32 {
        (self.over.unwrap_or_else(|| self.began.elapsed().as_secs_f32()) / self.seconds).clamp(0.0, 1.0)
    }

    pub fn heat(&self) -> Heat {
        heat(&self.moments)
    }
}

impl Drop for LoadTest {
    fn drop(&mut self) {
        self.end();
    }
}

/// Keeps the parts for numbers of a processor thread busy for about a millisecond.
fn calculate(mut value: f64) -> f64 {
    let mut lanes = [value, value * 1.1, value * 1.2, value * 1.3, value * 1.4, value * 1.5, value * 1.6, value * 1.7];
    for _ in 0..100_000 {
        for lane in &mut lanes {
            *lane = *lane * 0.999_999_7 + 0.000_000_31;
        }
    }
    value = lanes.iter().sum::<f64>() / 8.0;
    value.sqrt().abs() + 0.1
}

/// How a healthy laptop warms up.
fn made_up(at: f32) -> Moment {
    let warm = |from: f32, to: f32, pace: f32| from + (to - from) * (1.0 - (-at / pace).exp()) + 0.8 * (at * 0.9).sin();
    Moment { at, cpu: Some(warm(52.0, 91.0, 14.0)), gpu: Some(warm(44.0, 73.0, 30.0)), pace: Some(warm(172.0, 124.0, 25.0)), gpu_slowed: Some(0.0) }
}

#[cfg(feature = "samples")]
impl LoadTest {
    /// In the middle of a test that never was.
    pub fn sample() -> LoadTest {
        const PAST_S: f32 = 64.0;
        let began = Instant::now().checked_sub(std::time::Duration::from_secs_f32(PAST_S)).unwrap_or_else(Instant::now);
        LoadTest { seconds: 120.0, began, stop: Default::default(), card: Default::default(), moments: (0..PAST_S as usize).map(|at| made_up(at as f32)).collect(), last: 0, over: None, made_up: true }
    }
}

fn moment(at: f32, snap: &Snapshot) -> Moment {
    let zones = snap.thermal.iter().filter_map(|zone| zone.temp_c).filter(|celsius| (20.0..125.0).contains(celsius)).fold(None, |most: Option<f32>, celsius| Some(most.map_or(celsius, |most| most.max(celsius))));
    let nvidia = snap.gpus.iter().find_map(|gpu| gpu.nvml.as_ref());
    Moment {
        at,
        cpu: snap.cpu.temp_c.or(zones),
        gpu: nvidia.and_then(|card| card.temp).map(|celsius| celsius as f32),
        pace: snap.cpu.perf_pct.filter(|pace| *pace > 1.0),
        gpu_slowed: nvidia.and_then(|card| card.violation_thermal_pct),
    }
}

/// What the readings of a test come to. The pace counts in its last third, when everything is warm.
pub fn heat(moments: &[Moment]) -> Heat {
    let most = |value: fn(&Moment) -> Option<f32>| moments.iter().filter_map(value).fold(None, |most: Option<f32>, v| Some(most.map_or(v, |most| most.max(v))));
    let mean = |moments: &[Moment], value: fn(&Moment) -> Option<f32>| {
        let values: Vec<f32> = moments.iter().filter_map(value).collect();
        (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32)
    };
    let warm = &moments[moments.len() - moments.len().div_ceil(3)..];
    Heat {
        seconds: moments.last().map_or(0.0, |last| last.at),
        cpu_most: most(|moment| moment.cpu),
        gpu_most: most(|moment| moment.gpu),
        pace: mean(warm, |moment| moment.pace),
        gpu_slowed: mean(warm, |moment| moment.gpu_slowed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_of_what_is_free_is_tested() {
        let mem = |available: u64, promised: u64| MemSample { available: available * GIB, commit_limit: 40 * GIB, commit_total: (40 - promised) * GIB, ..MemSample::default() };
        assert_eq!(testable(&mem(10, 6)), 3 * GIB);
        assert_eq!(testable(&mem(4, 30)), 2 * GIB);
        assert_eq!(testable(&MemSample { available: GIB / 3, ..MemSample::default() }), 0);
        assert_eq!(testable(&MemSample { available: 200 * GIB, ..MemSample::default() }), 24 * GIB);
    }

    #[test]
    fn good_memory_has_no_errors_and_the_test_ends() {
        let state = Mutex::new(MemoryState::default());
        let began = Instant::now();
        patterns(128 << 20, 0.0, 2, &state, &AtomicBool::new(false), &egui::Context::default()).unwrap();
        let state = state.into_inner().unwrap();
        assert_eq!((state.wrong, state.passes, state.bytes, state.done), (0, 6, 128 << 20, 1.0));
        println!("128 MiB six times: {:.0} ms", began.elapsed().as_secs_f64() * 1000.0);
        let state = Mutex::new(MemoryState::default());
        assert!(patterns(1 << 20, 0.0, 2, &state, &AtomicBool::new(false), &egui::Context::default()).is_err(), "less than one piece");
    }

    #[test]
    fn patterns_are_different_in_each_place() {
        let wander = PATTERNS[2].1;
        assert_eq!((wander(0, 0), wander(63, 0), wander(64, 0), wander(0, 1)), (1, 1 << 63, 1, 2));
        let numbers = PATTERNS[4].1;
        assert_ne!(numbers(1, 0), numbers(2, 0));
        assert_ne!(PATTERNS[5].1(5, 0), PATTERNS[5].1(5, 1));
    }

    #[test]
    fn the_end_of_the_load_counts_for_the_pace() {
        let moments: Vec<Moment> = (0..30).map(|n| Moment { at: n as f32 * 4.0, cpu: Some(60.0 + n as f32), pace: Some(if n < 15 { 150.0 } else { 80.0 }), ..Moment::default() }).collect();
        let heat = heat(&moments);
        assert_eq!((heat.cpu_most, heat.pace, heat.gpu_most, heat.seconds), (Some(89.0), Some(80.0), None, 116.0));
        assert_eq!(super::heat(&[]), Heat::default());
    }

    #[test]
    fn one_round_takes_about_a_millisecond() {
        let began = Instant::now();
        let value = (0..5).fold(1.0, |value, _| calculate(value));
        println!("{:.1} ms, {value}", began.elapsed().as_secs_f64() * 200.0);
        assert!(value.is_finite() && value > 0.0);
    }
}
