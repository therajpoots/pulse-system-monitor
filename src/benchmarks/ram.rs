//! Memory benchmark: streaming read / write / copy bandwidth of one thread and
//! of all threads over buffers far larger than the caches, and the latency of
//! a dependent pointer chase at working-set sizes that land in L1, L2, L3 and
//! DRAM. Buffers are private and freed afterwards.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{now_unix, Kind, Options, RamResult, Reporter, Slots, Test};

const PER_THREAD_BYTES: usize = 24 << 20; // 24 MiB per buffer, two buffers per thread
const SINGLE_BYTES: usize = 128 << 20; // 128 MiB for the one-thread run

#[inline(never)]
fn read_pass(buf: &[u64]) -> u64 {
    let mut a = [0u64; 4];
    for chunk in buf.chunks_exact(4) {
        a[0] = a[0].wrapping_add(chunk[0]);
        a[1] = a[1].wrapping_add(chunk[1]);
        a[2] = a[2].wrapping_add(chunk[2]);
        a[3] = a[3].wrapping_add(chunk[3]);
    }
    a[0] ^ a[1] ^ a[2] ^ a[3]
}

#[inline(never)]
fn write_pass(buf: &mut [u64], v: u64) {
    for x in buf.iter_mut() {
        *x = v;
    }
}

#[derive(Clone, Copy)]
enum Op {
    Read,
    Write,
    Copy,
}

/// Bytes moved per second across `threads` threads for `op`, measured for `secs`.
fn bandwidth(reporter: &Reporter, op: Op, threads: usize, bytes_each: usize, secs: f64, fraction: (f32, f32)) -> f64 {
    let total = Arc::new(AtomicU64::new(0));
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    let started = Instant::now();
    let workers: Vec<_> = (0..threads)
        .map(|t| {
            let total = Arc::clone(&total);
            std::thread::spawn(move || {
                let words = bytes_each / 8;
                let mut src: Vec<u64> = (0..words as u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ t as u64).collect();
                let mut dst: Vec<u64> = vec![0; if matches!(op, Op::Copy) { words } else { 1 }];
                let mut sink = 0u64;
                let mut v = 1u64;
                while Instant::now() < deadline {
                    match op {
                        Op::Read => {
                            sink ^= read_pass(&src);
                            total.fetch_add(bytes_each as u64, Ordering::Relaxed);
                        }
                        Op::Write => {
                            write_pass(&mut src, v);
                            v = v.wrapping_add(1);
                            total.fetch_add(bytes_each as u64, Ordering::Relaxed);
                        }
                        Op::Copy => {
                            dst.copy_from_slice(&src);
                            std::hint::black_box(&dst);
                            // read + write
                            total.fetch_add(2 * bytes_each as u64, Ordering::Relaxed);
                        }
                    }
                }
                std::hint::black_box(sink);
            })
        })
        .collect();
    let mut last = 0u64;
    let mut last_t = Instant::now();
    while Instant::now() < deadline && !reporter.cancelled() {
        std::thread::sleep(Duration::from_millis(100));
        let now = total.load(Ordering::Relaxed);
        let dt = last_t.elapsed().as_secs_f64();
        let inst = (now - last) as f64 / dt / 1e9;
        last = now;
        last_t = Instant::now();
        let elapsed = started.elapsed().as_secs_f64();
        reporter.number(now as f64 / elapsed / 1e9, "GB/s", fraction.0 + fraction.1 * (elapsed / secs) as f32);
        reporter.push(inst as f32);
    }
    for w in workers {
        let _ = w.join();
    }
    total.load(Ordering::Relaxed) as f64 / started.elapsed().as_secs_f64().max(1e-3) / 1e9
}

/// Dependent pointer chase over a random cycle of cache lines: ns per access.
fn latency(bytes: usize, secs: f64) -> f64 {
    let lines = (bytes / 64).max(16);
    // Sattolo's algorithm → one cycle through every line, in random order
    let mut next: Vec<u32> = (0..lines as u32).collect();
    let mut rng = 0x2545_F491_4F6C_DD1Du64 ^ bytes as u64;
    let mut xorshift = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    for i in (1..lines).rev() {
        let j = (xorshift() % i as u64) as usize;
        next.swap(i, j);
    }
    // the table holds one u32 per cache line, padded to 64 bytes
    let mut table: Vec<u64> = vec![0; lines * 8];
    for i in 0..lines {
        table[i * 8] = next[i] as u64;
    }
    let mut idx = 0usize;
    // warm up one full cycle
    for _ in 0..lines.min(1 << 20) {
        idx = table[idx * 8] as usize;
    }
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    let mut hops = 0u64;
    let started = Instant::now();
    while Instant::now() < deadline {
        for _ in 0..4096 {
            idx = table[idx * 8] as usize;
        }
        hops += 4096;
    }
    std::hint::black_box(idx);
    started.elapsed().as_secs_f64() * 1e9 / hops as f64
}

pub fn run(reporter: &Reporter, o: &Options, old: Option<&RamResult>) -> RamResult {
    let threads = o.worker_threads().max(1);
    let mut r = old.cloned().unwrap_or_default();
    r.when = now_unix();
    reporter.note("Streaming passes over buffers far larger than the caches; latency = one dependent load after another over a random cycle.");
    let mut slots = Slots::new(&Kind::Ram.tests(), o, o.tests);
    if o.has(Test::RamBandwidth) {
        let (from, span) = slots.next(Test::RamBandwidth, o);
        let at = |k: f32| from + span * k;
        r.threads = threads;
        reporter.begin(Test::RamBandwidth, "read · all threads", at(0.0));
        r.read_gbs = bandwidth(reporter, Op::Read, threads, PER_THREAD_BYTES, 1.5, (at(0.0), span * 0.22));
        reporter.phase("write · all threads", at(0.22));
        r.write_gbs = bandwidth(reporter, Op::Write, threads, PER_THREAD_BYTES, 1.5, (at(0.22), span * 0.22));
        reporter.phase("copy · all threads", at(0.44));
        r.copy_gbs = bandwidth(reporter, Op::Copy, threads, PER_THREAD_BYTES, 1.5, (at(0.44), span * 0.22));
        reporter.phase("read · one thread", at(0.66));
        r.single_read_gbs = bandwidth(reporter, Op::Read, 1, SINGLE_BYTES, 1.2, (at(0.66), span * 0.17));
        reporter.phase("write · one thread", at(0.83));
        r.single_write_gbs = bandwidth(reporter, Op::Write, 1, SINGLE_BYTES, 1.2, (at(0.83), span * 0.17));
        if reporter.cancelled() {
            return r;
        }
    }
    if o.has(Test::RamLatency) {
        let (from, span) = slots.next(Test::RamLatency, o);
        reporter.begin(Test::RamLatency, "latency", from);
        let mut latency_rows = Vec::new();
        let sets: [(&str, usize); 5] = [("16 KiB · L1", 16 << 10), ("256 KiB · L2", 256 << 10), ("4 MiB · L3", 4 << 20), ("32 MiB · L3 / RAM", 32 << 20), ("512 MiB · RAM", 512 << 20)];
        for (i, (label, bytes)) in sets.iter().enumerate() {
            reporter.phase(&format!("latency · {label}"), from + span * i as f32 / 5.0);
            let ns = latency(*bytes, 0.6);
            reporter.number(ns, "ns", from + span * (i as f32 + 1.0) / 5.0);
            latency_rows.push((label.to_string(), ns));
            reporter.values(latency_rows.iter().map(|(k, v)| (k.clone(), format!("{v:.1} ns"))).collect());
            if reporter.cancelled() {
                break;
            }
        }
        if !latency_rows.is_empty() {
            r.latency = latency_rows;
        }
    }
    r
}
