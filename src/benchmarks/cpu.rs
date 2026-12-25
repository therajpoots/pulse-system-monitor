//! CPU benchmark: hexadecimal digits of π with the Bailey–Borwein–Plouffe
//! digit-extraction formula (every digit is computed independently, so the
//! same work runs on one thread and on all of them), plus the FP32 FMA
//! throughput of one core and of all cores.
//!
//! The digit count in the time budget is what a person sees; the series-term
//! rate (how many BBP terms per second the CPU evaluates) is the score that
//! scales linearly with cores, because later digits cost more terms.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{now_unix, set_extra, set_preview, CpuResult, Kind, Options, Reporter, Slots, Test};

/// Known expansion 3.243F6A8885A308D313198A2E03707344… used as a self-check.
const KNOWN: &str = "243F6A8885A308D313198A2E03707344A4093822299F31D008";

/// 16^p mod ak by binary exponentiation in f64 (Bailey's method).
fn expm(p: f64, ak: f64) -> f64 {
    if ak == 1.0 {
        return 0.0;
    }
    let mut pt = 1.0f64;
    while pt * 2.0 <= p {
        pt *= 2.0;
    }
    let mut p1 = p;
    let mut r = 1.0f64;
    loop {
        if p1 >= pt {
            r *= 16.0;
            r -= (r / ak).floor() * ak;
            p1 -= pt;
        }
        pt *= 0.5;
        if pt >= 1.0 {
            r *= r;
            r -= (r / ak).floor() * ak;
        } else {
            break;
        }
    }
    r
}

/// Σ 16^(id−k) / (8k+m); returns (fractional sum, terms evaluated).
fn series(m: u32, id: u64) -> (f64, u64) {
    let mut s = 0.0f64;
    let mut terms = 0u64;
    for k in 0..id {
        let ak = (8 * k + m as u64) as f64;
        let p = (id - k) as f64;
        s += expm(p, ak) / ak;
        s -= s.floor();
        terms += 1;
    }
    for k in id..id + 100 {
        let ak = (8 * k + m as u64) as f64;
        let t = 16f64.powi(-((k - id) as i32)) / ak;
        if t < 1e-17 {
            break;
        }
        s += t;
        s -= s.floor();
        terms += 1;
    }
    (s, terms)
}

/// Hex digit of π at position `id` (0 = the first digit after "3.") and the terms it cost.
pub fn hex_digit(id: u64) -> (u8, u64) {
    let (s1, t1) = series(1, id);
    let (s4, t4) = series(4, id);
    let (s5, t5) = series(5, id);
    let (s6, t6) = series(6, id);
    let mut pid = 4.0 * s1 - 2.0 * s4 - s5 - s6;
    pid = pid - pid.floor() + 1.0;
    let frac = pid - pid.floor();
    let digit = (16.0 * frac).floor() as u8;
    (digit.min(15), t1 + t4 + t5 + t6)
}

fn hex_char(d: u8) -> char {
    b"0123456789ABCDEF"[d as usize] as char
}

struct Shared {
    next: AtomicU64,
    terms: AtomicU64,
    digits: Mutex<BTreeMap<u64, u8>>,
}

fn pi_run(reporter: &Reporter, threads: usize, seconds: u64, label: &str, base_fraction: f32, span: f32) -> (u64, f64, String) {
    let shared = Arc::new(Shared { next: AtomicU64::new(0), terms: AtomicU64::new(0), digits: Mutex::new(BTreeMap::new()) });
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let started = Instant::now();
    let workers: Vec<_> = (0..threads)
        .map(|_| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                while Instant::now() < deadline {
                    let id = shared.next.fetch_add(1, Ordering::Relaxed);
                    let (d, terms) = hex_digit(id);
                    shared.terms.fetch_add(terms, Ordering::Relaxed);
                    shared.digits.lock().unwrap().insert(id, d);
                }
            })
        })
        .collect();
    let mut text = String::new();
    let mut count = 0u64;
    while Instant::now() < deadline && !reporter.cancelled() {
        std::thread::sleep(Duration::from_millis(60));
        let elapsed = started.elapsed().as_secs_f64();
        let digits = shared.digits.lock().unwrap();
        count = digits.len() as u64;
        text.clear();
        let mut expect = 0u64;
        for (k, d) in digits.iter() {
            if *k != expect {
                break;
            }
            text.push(hex_char(*d));
            expect += 1;
        }
        drop(digits);
        let terms = shared.terms.load(Ordering::Relaxed) as f64;
        let fraction = base_fraction + span * (elapsed / seconds as f64) as f32;
        reporter.number(count as f64, "hex digits", fraction);
        reporter.text(text.clone());
        reporter.values(vec![
            ("mode".to_owned(), label.to_owned()),
            ("threads".to_owned(), threads.to_string()),
            ("series terms / s".to_owned(), format!("{:.1} M", terms / elapsed.max(1e-3) / 1e6)),
            ("time left".to_owned(), format!("{:.0} s", (seconds as f64 - elapsed).max(0.0))),
        ]);
        reporter.push((terms / elapsed.max(1e-3) / 1e6) as f32);
    }
    for w in workers {
        let _ = w.join();
    }
    let elapsed = started.elapsed().as_secs_f64();
    let digits = shared.digits.lock().unwrap();
    text.clear();
    let mut expect = 0u64;
    for (k, d) in digits.iter() {
        if *k != expect {
            break;
        }
        text.push(hex_char(*d));
        expect += 1;
    }
    let count = (digits.len() as u64).max(count);
    let rate = shared.terms.load(Ordering::Relaxed) as f64 / elapsed.max(1e-3);
    (count, rate, text)
}

pub fn run(reporter: &Reporter, o: &Options, old: Option<&CpuResult>) -> CpuResult {
    let threads = o.worker_threads().max(1);
    // tests that are switched off keep the numbers of the earlier run
    let mut r = old.cloned().unwrap_or_default();
    r.when = now_unix();
    if old.is_none() || o.has(Test::CpuPi) {
        r.threads = threads;
    }
    let mut slots = Slots::new(&Kind::Cpu.tests(), o, o.tests);
    for test in Kind::Cpu.tests() {
        if !o.has(test) || reporter.cancelled() {
            continue;
        }
        let (from, span) = slots.next(test, o);
        let title = test.scene().map_or_else(|| test.label(), |scene| scene.title);
        reporter.begin(test, title, from);
        reporter.note(test.help());
        let value = one(reporter, o, test, threads, (from, span), &mut r);
        if reporter.cancelled() {
            break;
        }
        // the next run may use another number of them and leave this test out
        set_extra(&mut r.extras, &format!("threads_{}", test.key()), threads as f64);
        reporter.done(test, value);
    }
    r
}

/// Runs one test, keeps its numbers and returns the most important one.
fn one(reporter: &Reporter, o: &Options, test: Test, threads: usize, (from, span): (f32, f32), r: &mut CpuResult) -> f64 {
    use super::{cpu_more, cpu_scenes};
    let half = span * 0.5;
    let place = (from, span);
    match test {
        Test::CpuRender | Test::CpuRaster => {
            let secs = test.seconds(o);
            let (played, keys) = if test == Test::CpuRender {
                (cpu_scenes::ray_tracing(reporter, threads, secs, place), ("render_mrays", "render_fps"))
            } else {
                (cpu_scenes::triangles(reporter, threads, secs, place), ("raster_mtris", "raster_fps"))
            };
            set_extra(&mut r.extras, keys.0, played.rate);
            set_extra(&mut r.extras, keys.1, played.fps);
            if let (Some((width, height, picture)), Some(scene)) = (played.last, test.scene()) {
                keep_picture(r, scene.file, (width as u32, height as u32), &picture);
            }
            played.rate
        }
        Test::CpuPi => {
            let seconds = o.pi_seconds;
            reporter.phase("π digits · one thread", from);
            let (single_digits, single_rate, text1) = pi_run(reporter, 1, seconds, "one thread", from, half);
            if reporter.cancelled() {
                return 0.0;
            }
            reporter.phase("π digits · all threads", from + half);
            let (multi_digits, multi_rate, text2) = pi_run(reporter, threads, seconds, "all threads", from + half, half);
            if reporter.cancelled() {
                return 0.0;
            }
            let hex_prefix = if text2.len() > text1.len() { text2 } else { text1 };
            r.verified = hex_prefix.len() >= 8 && KNOWN.starts_with(&hex_prefix[..hex_prefix.len().min(KNOWN.len())]);
            r.hex_prefix = hex_prefix.chars().take(64).collect();
            r.seconds = seconds as f64;
            r.single_digits = single_digits;
            r.single_terms_per_s = single_rate;
            r.multi_digits = multi_digits;
            r.multi_terms_per_s = multi_rate;
            multi_digits as f64
        }
        Test::CpuFma => {
            reporter.phase("FP32 FMA · one core", from);
            let single = crate::bench::measure_cpu_threads(1200, 1);
            reporter.number(single.gflops, "GFLOPS", from + span * 0.45);
            reporter.phase("FP32 FMA · all cores", from + span * 0.45);
            let multi = crate::bench::measure_cpu_threads(1500, threads);
            reporter.number(multi.gflops, "GFLOPS", from + span);
            r.single_gflops = single.gflops;
            r.multi_gflops = multi.gflops;
            multi.gflops
        }
        Test::CpuAi => {
            let (gemm, conv, inferences) = cpu_more::ai(reporter, threads, 3.0, place);
            set_extra(&mut r.extras, "ai_gemm_gflops", gemm);
            set_extra(&mut r.extras, "ai_conv_gflops", conv);
            set_extra(&mut r.extras, "ai_inferences", inferences);
            gemm
        }
        Test::CpuPrimes => {
            let (mnums, count, ok) = cpu_more::primes(reporter, place);
            set_extra(&mut r.extras, "primes_mnums", mnums);
            set_extra(&mut r.extras, "primes_count", count as f64);
            set_extra(&mut r.extras, "primes_ok", if ok { 1.0 } else { 0.0 });
            mnums
        }
        Test::CpuSort => {
            let (single, multi, ok) = cpu_more::sort(reporter, threads, place);
            set_extra(&mut r.extras, "sort_single", single);
            set_extra(&mut r.extras, "sort_multi", multi);
            set_extra(&mut r.extras, "sort_ok", if ok { 1.0 } else { 0.0 });
            multi
        }
        Test::CpuVideo => {
            let (fps, mpix) = cpu_more::video(reporter, threads, 2.5, place);
            set_extra(&mut r.extras, "video_fps", fps);
            set_extra(&mut r.extras, "video_mpix", mpix);
            fps
        }
        _ => {
            let (single, multi) = cpu_more::audio(reporter, threads, 2.0, place);
            set_extra(&mut r.extras, "audio_single_x", single);
            set_extra(&mut r.extras, "audio_multi_x", multi);
            multi
        }
    }
}

fn keep_picture(r: &mut CpuResult, name: &str, (width, height): (u32, u32), picture: &[u8]) {
    let folder = crate::settings::data_dir().join("benchmarks");
    let _ = std::fs::create_dir_all(&folder);
    let path = folder.join(format!("cpu-{}.png", name.replace(' ', "-")));
    if image::save_buffer(&path, picture, width, height, image::ColorType::Rgba8).is_ok() {
        set_preview(&mut r.previews, name, path.display().to_string());
    }
}
