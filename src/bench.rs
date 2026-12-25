//! Measured CPU FP32 throughput: every logical core runs an FMA loop for a
//! fixed time; the result is real arithmetic throughput, not a datasheet value.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct BenchResult {
    pub gflops: f64,
    pub threads: usize,
    pub path: &'static str,
    pub duration_ms: u64,
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn fma_loop_avx2(deadline: Instant) -> u64 {
    use std::arch::x86_64::*;
    let b = _mm256_set1_ps(1.000_000_1);
    let c = _mm256_set1_ps(0.999_999_9);
    let mut acc = [_mm256_set1_ps(1.0); 8];
    let mut iterations: u64 = 0;
    loop {
        for _ in 0..2048 {
            for a in acc.iter_mut() {
                *a = _mm256_fmadd_ps(*a, b, c);
            }
        }
        iterations += 2048;
        if Instant::now() >= deadline {
            break;
        }
    }
    let mut sink = 0.0f32;
    for a in acc {
        let mut lanes = [0.0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), a);
        sink += lanes.iter().sum::<f32>();
    }
    std::hint::black_box(sink);
    // 8 accumulators × 8 lanes × 2 flops (mul + add) per iteration
    iterations * 8 * 8 * 2
}

fn fma_loop_scalar(deadline: Instant) -> u64 {
    let mut acc = [1.0f32; 16];
    let (b, c) = (1.000_000_1f32, 0.999_999_9f32);
    let mut iterations: u64 = 0;
    loop {
        for _ in 0..2048 {
            for a in acc.iter_mut() {
                *a = a.mul_add(b, c);
            }
        }
        iterations += 2048;
        if Instant::now() >= deadline {
            break;
        }
    }
    std::hint::black_box(acc.iter().sum::<f32>());
    iterations * 16 * 2
}

/// Runs the benchmark on all logical processors for `duration_ms`.
pub fn measure_cpu(duration_ms: u64) -> BenchResult {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    measure_cpu_threads(duration_ms, threads)
}

/// Runs the FMA loop on `threads` threads for `duration_ms`.
pub fn measure_cpu_threads(duration_ms: u64, threads: usize) -> BenchResult {
    let threads = threads.max(1);
    #[cfg(target_arch = "x86_64")]
    let avx2 = std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma");
    #[cfg(not(target_arch = "x86_64"))]
    let avx2 = false;
    let total = Arc::new(AtomicU64::new(0));
    let start = Instant::now();
    let deadline = start + Duration::from_millis(duration_ms);
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let total = Arc::clone(&total);
            std::thread::spawn(move || {
                let flops = if avx2 {
                    #[cfg(target_arch = "x86_64")]
                    unsafe {
                        fma_loop_avx2(deadline)
                    }
                    #[cfg(not(target_arch = "x86_64"))]
                    fma_loop_scalar(deadline)
                } else {
                    fma_loop_scalar(deadline)
                };
                total.fetch_add(flops, Ordering::Relaxed);
            })
        })
        .collect();
    for h in handles {
        let _ = h.join();
    }
    let secs = start.elapsed().as_secs_f64().max(1e-6);
    BenchResult {
        gflops: total.load(Ordering::Relaxed) as f64 / secs / 1e9,
        threads,
        path: if avx2 { "AVX2 + FMA (8-wide FP32)" } else { "scalar FMA" },
        duration_ms,
    }
}
