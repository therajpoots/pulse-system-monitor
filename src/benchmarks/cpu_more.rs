//! Further CPU workloads: AI kernels (SGEMM, 3×3 convolution, MLP inference), a prime sieve
//! (integer mathematics), a parallel sort (parallel compute), and the transform stages of video
//! (8×8 DCT + quantisation on 1080p frames) and audio (2048-point FFT band coding) encoders.
//! Everything is std-only Rust, multi-threaded with scoped threads. The two tests that draw are in
//! `cpu_scenes.rs`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use super::Reporter;

// ---- AI kernels --------------------------------------------------------------

/// C[m×n] += A[m×k] · B[k×n] on `threads` threads (row blocks); the inner loop vectorises.
fn sgemm(threads: usize, m: usize, k: usize, n: usize, a: &[f32], b: &[f32], c: &mut [f32]) {
    let rows_per = (m + threads - 1) / threads;
    std::thread::scope(|s| {
        for (t, c_block) in c.chunks_mut(rows_per * n).enumerate() {
            let r0 = t * rows_per;
            s.spawn(move || {
                for (i, c_row) in c_block.chunks_mut(n).enumerate() {
                    let a_row = &a[(r0 + i) * k..(r0 + i + 1) * k];
                    // k-blocked so a block of B rows stays in cache; zipped loops vectorise (no bounds checks)
                    for k0 in (0..k).step_by(64) {
                        let k1 = (k0 + 64).min(k);
                        for kk in k0..k1 {
                            let a_ik = a_row[kk];
                            let b_row = &b[kk * n..(kk + 1) * n];
                            for (c, bv) in c_row.iter_mut().zip(b_row) {
                                *c += a_ik * *bv;
                            }
                        }
                    }
                }
            });
        }
    });
}

/// 3×3 convolution, C_in → C_out channels over H×W, threads over output channels.
fn conv3x3(threads: usize, c_in: usize, c_out: usize, h: usize, w: usize, input: &[f32], weights: &[f32], output: &mut [f32]) {
    let per = (c_out + threads - 1) / threads;
    std::thread::scope(|s| {
        for (t, out_block) in output.chunks_mut(per * h * w).enumerate() {
            let o0 = t * per;
            s.spawn(move || {
                for (oi, out_plane) in out_block.chunks_mut(h * w).enumerate() {
                    let o = o0 + oi;
                    for ci in 0..c_in {
                        let plane = &input[ci * h * w..(ci + 1) * h * w];
                        for ky in 0..3 {
                            for kx in 0..3 {
                                let wgt = weights[((o * c_in + ci) * 3 + ky) * 3 + kx];
                                for y in 1..h - 1 {
                                    let base = (y + ky - 1) * w + kx;
                                    let src = &plane[base..base + (w - 2)];
                                    let dst = &mut out_plane[y * w + 1..y * w + 1 + (w - 2)];
                                    for (d, s) in dst.iter_mut().zip(src) {
                                        *d += wgt * *s;
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }
    });
}

/// AI kernels: (SGEMM GFLOPS, convolution GFLOPS, MLP inferences/s).
pub fn ai(reporter: &Reporter, threads: usize, secs: f64, fraction: (f32, f32)) -> (f64, f64, f64) {
    let threads = threads.max(1);
    let step = fraction.1 / 3.0;
    // SGEMM 512×512×512
    let n = 512;
    let a: Vec<f32> = (0..n * n).map(|i| ((i % 251) as f32) * 0.004 - 0.5).collect();
    let b: Vec<f32> = (0..n * n).map(|i| ((i % 241) as f32) * 0.004 - 0.5).collect();
    let mut c = vec![0f32; n * n];
    let started = Instant::now();
    let budget = secs / 3.0;
    let mut passes = 0u64;
    while started.elapsed().as_secs_f64() < budget && !reporter.cancelled() {
        c.iter_mut().for_each(|v| *v = 0.0);
        sgemm(threads, n, n, n, &a, &b, &mut c);
        passes += 1;
        let el = started.elapsed().as_secs_f64();
        let gflops = passes as f64 * 2.0 * (n as f64).powi(3) / el.max(1e-6) / 1e9;
        reporter.number(gflops, "GFLOPS", fraction.0 + step * (el / budget).min(1.0) as f32);
        reporter.push(gflops as f32);
        reporter.values(vec![("kernel".to_owned(), format!("SGEMM {n}×{n}×{n} FP32")), ("threads".to_owned(), threads.to_string()), ("passes".to_owned(), passes.to_string())]);
    }
    let gemm_gflops = passes as f64 * 2.0 * (n as f64).powi(3) / started.elapsed().as_secs_f64().max(1e-6) / 1e9;
    let checksum: f32 = c.iter().take(4096).sum();
    if reporter.cancelled() {
        return (gemm_gflops, 0.0, 0.0);
    }
    // 3×3 convolution 32 → 32 channels over 96×96
    let (c_in, c_out, h, w) = (32usize, 32usize, 96usize, 96usize);
    let input: Vec<f32> = (0..c_in * h * w).map(|i| ((i % 97) as f32) * 0.01).collect();
    let weights: Vec<f32> = (0..c_out * c_in * 9).map(|i| ((i % 23) as f32) * 0.01 - 0.11).collect();
    let mut output = vec![0f32; c_out * h * w];
    let started = Instant::now();
    let mut passes = 0u64;
    let flops_per = 2.0 * (c_in * c_out * 9 * (h - 2) * (w - 2)) as f64;
    while started.elapsed().as_secs_f64() < budget && !reporter.cancelled() {
        output.iter_mut().for_each(|v| *v = 0.0);
        conv3x3(threads, c_in, c_out, h, w, &input, &weights, &mut output);
        passes += 1;
        let el = started.elapsed().as_secs_f64();
        let gflops = passes as f64 * flops_per / el.max(1e-6) / 1e9;
        reporter.number(gflops, "GFLOPS", fraction.0 + step + step * (el / budget).min(1.0) as f32);
        reporter.push(gflops as f32);
        reporter.values(vec![("kernel".to_owned(), format!("conv 3×3 · {c_in}-{c_out} channels · {h}×{w}")), ("threads".to_owned(), threads.to_string()), ("passes".to_owned(), passes.to_string())]);
    }
    let conv_gflops = passes as f64 * flops_per / started.elapsed().as_secs_f64().max(1e-6) / 1e9;
    if reporter.cancelled() {
        return (gemm_gflops, conv_gflops, 0.0);
    }
    // MLP inference 784 → 256 → 10, batch 64 (ReLU between the layers)
    let (batch, d_in, hidden, d_out) = (64usize, 784usize, 256usize, 10usize);
    let x: Vec<f32> = (0..batch * d_in).map(|i| ((i % 255) as f32) / 255.0).collect();
    let w1: Vec<f32> = (0..d_in * hidden).map(|i| ((i % 101) as f32) * 0.002 - 0.1).collect();
    let w2: Vec<f32> = (0..hidden * d_out).map(|i| ((i % 89) as f32) * 0.002 - 0.09).collect();
    let mut hbuf = vec![0f32; batch * hidden];
    let mut out = vec![0f32; batch * d_out];
    let started = Instant::now();
    let mut batches = 0u64;
    while started.elapsed().as_secs_f64() < budget && !reporter.cancelled() {
        hbuf.iter_mut().for_each(|v| *v = 0.0);
        sgemm(threads, batch, d_in, hidden, &x, &w1, &mut hbuf);
        hbuf.iter_mut().for_each(|v| *v = v.max(0.0));
        out.iter_mut().for_each(|v| *v = 0.0);
        sgemm(threads.min(4), batch, hidden, d_out, &hbuf, &w2, &mut out);
        batches += 1;
        let el = started.elapsed().as_secs_f64();
        let per_s = batches as f64 * batch as f64 / el.max(1e-6);
        reporter.number(per_s, "inferences/s", fraction.0 + 2.0 * step + step * (el / budget).min(1.0) as f32);
        reporter.push(per_s as f32);
        reporter.values(vec![("model".to_owned(), "MLP 784 - 256 - 10 · batch 64 · FP32".to_owned()), ("threads".to_owned(), threads.to_string()), ("checksum".to_owned(), format!("{checksum:.1}"))]);
    }
    let inferences = batches as f64 * batch as f64 / started.elapsed().as_secs_f64().max(1e-6);
    (gemm_gflops, conv_gflops, inferences)
}

// ---- prime sieve -----------------------------------------------------------------

/// Odd-only sieve of Eratosthenes to 100 000 000 on one thread: (M numbers/s, primes found, verified).
pub fn primes(reporter: &Reporter, fraction: (f32, f32)) -> (f64, u64, bool) {
    const LIMIT: usize = 100_000_000;
    let started = Instant::now();
    let half = LIMIT / 2;
    let mut composite = vec![false; half]; // index i ↔ number 2i+1
    composite[0] = true; // 1
    let mut i = 1usize;
    let mut last_report = Instant::now();
    while (2 * i + 1) * (2 * i + 1) <= LIMIT {
        if !composite[i] {
            let p = 2 * i + 1;
            let mut j = (p * p) / 2;
            while j < half {
                composite[j] = true;
                j += p;
            }
        }
        i += 1;
        if last_report.elapsed().as_millis() >= 80 {
            last_report = Instant::now();
            let el = started.elapsed().as_secs_f64();
            reporter.number((2 * i + 1) as f64, "sieved to", fraction.0 + fraction.1 * (el / 1.5).min(0.9) as f32);
            reporter.push(((2 * i + 1) as f64 / el.max(1e-6) / 1e6) as f32);
        }
    }
    let count = 1 + composite.iter().filter(|c| !**c).count() as u64;
    let elapsed = started.elapsed().as_secs_f64().max(1e-6);
    let verified = count == 5_761_455;
    reporter.number(count as f64, "primes below 1e8", fraction.0 + fraction.1);
    reporter.values(vec![("numbers / s".to_owned(), format!("{:.0} M", LIMIT as f64 / elapsed / 1e6)), ("check".to_owned(), if verified { "5,761,455 primes, verified".to_owned() } else { format!("{count} (expected 5,761,455)") })]);
    (LIMIT as f64 / elapsed / 1e6, count, verified)
}

// ---- parallel sort ------------------------------------------------------------------

fn lcg_fill(n: usize, seed: u64) -> Vec<u32> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 33) as u32
        })
        .collect()
}

fn merge_into(a: &[u32], b: &[u32], out: &mut [u32]) {
    let (mut i, mut j, mut k) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if a[i] <= b[j] {
            out[k] = a[i];
            i += 1;
        } else {
            out[k] = b[j];
            j += 1;
        }
        k += 1;
    }
    out[k..k + a.len() - i].copy_from_slice(&a[i..]);
    k += a.len() - i;
    out[k..k + b.len() - j].copy_from_slice(&b[j..]);
}

/// Sorts `data` with `threads` threads: chunks sorted in parallel, then pairwise parallel merges.
fn parallel_sort(threads: usize, data: &mut Vec<u32>) {
    let n = data.len();
    let chunks = threads.max(1).next_power_of_two();
    let chunk = (n + chunks - 1) / chunks;
    std::thread::scope(|s| {
        for piece in data.chunks_mut(chunk) {
            s.spawn(move || piece.sort_unstable());
        }
    });
    let mut width = chunk;
    let mut src = std::mem::take(data);
    let mut dst = vec![0u32; n];
    while width < n {
        std::thread::scope(|s| {
            let mut src_rest: &[u32] = &src;
            let mut dst_rest: &mut [u32] = &mut dst;
            while !src_rest.is_empty() {
                let take = (2 * width).min(src_rest.len());
                let (pair, rest) = src_rest.split_at(take);
                let (out, drest) = std::mem::take(&mut dst_rest).split_at_mut(take);
                src_rest = rest;
                dst_rest = drest;
                s.spawn(move || {
                    let mid = width.min(pair.len());
                    merge_into(&pair[..mid], &pair[mid..], out);
                });
            }
        });
        std::mem::swap(&mut src, &mut dst);
        width *= 2;
    }
    *data = src;
}

/// 16 M 32-bit keys: (M keys/s one thread, M keys/s all threads, verified).
pub fn sort(reporter: &Reporter, threads: usize, fraction: (f32, f32)) -> (f64, f64, bool) {
    const N: usize = 16 << 20;
    let original = lcg_fill(N, 0x9E3779B97F4A7C15);
    let mut single = original.clone();
    reporter.number(N as f64, "keys · one thread", fraction.0);
    let t0 = Instant::now();
    single.sort_unstable();
    let single_rate = N as f64 / t0.elapsed().as_secs_f64().max(1e-6) / 1e6;
    reporter.number(single_rate, "M keys/s", fraction.0 + fraction.1 * 0.5);
    reporter.push(single_rate as f32);
    let mut multi = original;
    let t1 = Instant::now();
    parallel_sort(threads.max(1), &mut multi);
    let multi_rate = N as f64 / t1.elapsed().as_secs_f64().max(1e-6) / 1e6;
    let verified = multi == single;
    reporter.number(multi_rate, "M keys/s", fraction.0 + fraction.1);
    reporter.push(multi_rate as f32);
    reporter.values(vec![
        ("one thread".to_owned(), format!("{single_rate:.1} M keys/s")),
        ("all threads".to_owned(), format!("{multi_rate:.1} M keys/s")),
        ("scaling".to_owned(), format!("×{:.1}", multi_rate / single_rate.max(1e-9))),
        ("check".to_owned(), if verified { "parallel result identical".to_owned() } else { "MISMATCH".to_owned() }),
    ]);
    (single_rate, multi_rate, verified)
}

// ---- video transform coding (intra frame) ------------------------------------------------

const QUANT: [f32; 64] = [
    16.0, 11.0, 10.0, 16.0, 24.0, 40.0, 51.0, 61.0, 12.0, 12.0, 14.0, 19.0, 26.0, 58.0, 60.0, 55.0, 14.0, 13.0, 16.0, 24.0, 40.0, 57.0, 69.0, 56.0, 14.0, 17.0, 22.0, 29.0, 51.0, 87.0, 80.0, 62.0, 18.0, 22.0, 37.0, 56.0, 68.0, 109.0, 103.0, 77.0, 24.0, 35.0, 55.0, 64.0, 81.0, 104.0, 113.0, 92.0, 49.0, 64.0, 78.0, 87.0, 103.0, 121.0, 120.0, 101.0, 72.0, 92.0, 95.0, 98.0, 112.0, 100.0, 103.0, 99.0,
];

fn dct_table() -> [[f32; 8]; 8] {
    let mut t = [[0f32; 8]; 8];
    for u in 0..8 {
        let cu = if u == 0 { (0.5f32).sqrt() } else { 1.0 };
        for x in 0..8 {
            t[u][x] = 0.5 * cu * (((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI) / 16.0).cos();
        }
    }
    t
}

/// 8×8 DCT + quantisation of one block; returns the number of non-zero coefficients (entropy stage proxy).
fn code_block(block: &[f32; 64], table: &[[f32; 8]; 8]) -> u32 {
    let mut tmp = [0f32; 64];
    for u in 0..8 {
        for y in 0..8 {
            let mut s = 0.0;
            for x in 0..8 {
                s += table[u][x] * block[y * 8 + x];
            }
            tmp[y * 8 + u] = s;
        }
    }
    let mut nonzero = 0u32;
    for v in 0..8 {
        for u in 0..8 {
            let mut s = 0.0;
            for y in 0..8 {
                s += table[v][y] * tmp[y * 8 + u];
            }
            let q = (s / QUANT[v * 8 + u]).round();
            nonzero += (q != 0.0) as u32;
        }
    }
    nonzero
}

/// 1080p intra-frame transform coding (RGB → YUV 4:2:0 → 8×8 DCT → quantisation): (frames/s, M pixels/s).
pub fn video(reporter: &Reporter, threads: usize, secs: f64, fraction: (f32, f32)) -> (f64, f64) {
    const W: usize = 1920;
    const H: usize = 1080;
    let threads = threads.max(1);
    let table = dct_table();
    // synthetic RGB frame: gradients plus a moving pattern so blocks are not trivial
    let mut rgb = vec![0u8; W * H * 3];
    let started = Instant::now();
    let mut frames = 0u64;
    let rows_per = ((H / 16 + threads - 1) / threads) * 16;
    while started.elapsed().as_secs_f64() < secs && !reporter.cancelled() {
        let phase = frames as usize * 7;
        for y in 0..H {
            for x in 0..W {
                let o = (y * W + x) * 3;
                rgb[o] = ((x + phase) & 255) as u8;
                rgb[o + 1] = ((y * 3 + phase) & 255) as u8;
                rgb[o + 2] = (((x ^ y) + phase) & 255) as u8;
            }
        }
        let nonzero = AtomicU64::new(0);
        let rgb_ref = &rgb;
        let table_ref = &table;
        std::thread::scope(|s| {
            for band in 0..threads {
                let y0 = band * rows_per;
                let y1 = ((band + 1) * rows_per).min(H);
                if y0 >= y1 {
                    continue;
                }
                let nonzero = &nonzero;
                s.spawn(move || {
                    let rows = y1 - y0;
                    let mut yp = vec![0f32; W * rows];
                    let mut up = vec![0f32; (W / 2) * (rows / 2)];
                    let mut vp = vec![0f32; (W / 2) * (rows / 2)];
                    for y in 0..rows {
                        for x in 0..W {
                            let o = ((y0 + y) * W + x) * 3;
                            let (r, g, b) = (rgb_ref[o] as f32, rgb_ref[o + 1] as f32, rgb_ref[o + 2] as f32);
                            yp[y * W + x] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                            if y % 2 == 0 && x % 2 == 0 {
                                let ci = (y / 2) * (W / 2) + x / 2;
                                up[ci] = -0.1687 * r - 0.3313 * g + 0.5 * b;
                                vp[ci] = 0.5 * r - 0.4187 * g - 0.0813 * b;
                            }
                        }
                    }
                    let mut nz = 0u64;
                    let mut block = [0f32; 64];
                    for (plane, pw, ph) in [(&yp, W, rows), (&up, W / 2, rows / 2), (&vp, W / 2, rows / 2)] {
                        for by in 0..ph / 8 {
                            for bx in 0..pw / 8 {
                                for y in 0..8 {
                                    for x in 0..8 {
                                        block[y * 8 + x] = plane[(by * 8 + y) * pw + bx * 8 + x];
                                    }
                                }
                                nz += code_block(&block, table_ref) as u64;
                            }
                        }
                    }
                    nonzero.fetch_add(nz, Ordering::Relaxed);
                });
            }
        });
        frames += 1;
        let el = started.elapsed().as_secs_f64();
        let fps = frames as f64 / el.max(1e-6);
        reporter.number(fps, "frames/s · 1080p", fraction.0 + fraction.1 * (el / secs).min(1.0) as f32);
        reporter.push(fps as f32);
        reporter.values(vec![
            ("pixels / s".to_owned(), format!("{:.0} M", fps * (W * H) as f64 / 1e6)),
            ("stages".to_owned(), "RGB-YUV 4:2:0 · 8×8 DCT · quantisation (JPEG tables)".to_owned()),
            ("non-zero coefficients".to_owned(), format!("{:.1}%", nonzero.load(Ordering::Relaxed) as f64 / (W * H * 3 / 2) as f64 * 100.0)),
            ("threads".to_owned(), threads.to_string()),
        ]);
    }
    let el = started.elapsed().as_secs_f64().max(1e-6);
    (frames as f64 / el, frames as f64 * (W * H) as f64 / el / 1e6)
}

// ---- audio transform coding --------------------------------------------------------------

/// In-place iterative radix-2 FFT on interleaved (re, im) pairs.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        let mut i = 0;
        while i < n {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (ur, ui) = (re[i + k], im[i + k]);
                let (vr, vi) = (re[i + k + len / 2] * cr - im[i + k + len / 2] * ci, re[i + k + len / 2] * ci + im[i + k + len / 2] * cr);
                re[i + k] = ur + vr;
                im[i + k] = ui + vi;
                re[i + k + len / 2] = ur - vr;
                im[i + k + len / 2] = ui - vi;
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
            i += len;
        }
        len <<= 1;
    }
}

/// 48 kHz stereo transform coding (2048-point windowed FFT, 32 bands, energy-driven bit allocation):
/// (× realtime on one thread, × realtime on all threads).
pub fn audio(reporter: &Reporter, threads: usize, secs: f64, fraction: (f32, f32)) -> (f64, f64) {
    const N: usize = 2048;
    const HOP: usize = 1024;
    const RATE: f64 = 48_000.0;
    let threads = threads.max(1);
    // 10 s of synthetic stereo audio: chords + noise
    let samples = (RATE as usize) * 10;
    let mut pcm = vec![0f32; samples * 2];
    let mut s = 12345u64;
    for i in 0..samples {
        let t = i as f32 / RATE as f32;
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
        let noise = ((s >> 40) as f32 / (1u64 << 24) as f32) - 0.5;
        let l = 0.4 * (2.0 * std::f32::consts::PI * 220.0 * t).sin() + 0.3 * (2.0 * std::f32::consts::PI * 329.6 * t).sin() + 0.05 * noise;
        let r = 0.4 * (2.0 * std::f32::consts::PI * 261.6 * t).sin() + 0.3 * (2.0 * std::f32::consts::PI * 392.0 * t).sin() + 0.05 * noise;
        pcm[i * 2] = l;
        pcm[i * 2 + 1] = r;
    }
    let window: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect();
    let frames_total = (samples - N) / HOP;
    let code = |frame_range: std::ops::Range<usize>, pcm: &[f32], window: &[f32]| -> u64 {
        let mut re = vec![0f32; N];
        let mut im = vec![0f32; N];
        let mut bits = 0u64;
        for f in frame_range {
            for ch in 0..2 {
                for i in 0..N {
                    re[i] = pcm[(f * HOP + i) * 2 + ch] * window[i];
                    im[i] = 0.0;
                }
                fft(&mut re, &mut im);
                // 32 bands: energy → bits per coefficient (log2 of the band's RMS), a coarse allocation
                for band in 0..32 {
                    let lo = band * (N / 2) / 32;
                    let hi = (band + 1) * (N / 2) / 32;
                    let mut e = 0.0f32;
                    for k in lo..hi {
                        e += re[k] * re[k] + im[k] * im[k];
                    }
                    let rms = (e / (hi - lo) as f32).sqrt();
                    let alloc = (rms.max(1e-6).log2() + 12.0).clamp(0.0, 12.0) as u64;
                    bits += alloc * (hi - lo) as u64;
                }
            }
        }
        bits
    };
    let pcm_ref = &pcm;
    let window_ref = &window;
    // one thread
    let t0 = Instant::now();
    let mut done_frames = 0usize;
    let mut bits_single = 0u64;
    while t0.elapsed().as_secs_f64() < secs * 0.4 && !reporter.cancelled() {
        let n = 200.min(frames_total - done_frames % frames_total);
        let start = done_frames % frames_total;
        bits_single += code(start..start + n, pcm_ref, window_ref);
        done_frames += n;
        let el = t0.elapsed().as_secs_f64();
        let realtime = done_frames as f64 * HOP as f64 / RATE / el.max(1e-6);
        reporter.number(realtime, "× realtime · 1 thread", fraction.0 + fraction.1 * 0.4 * (el / (secs * 0.4)).min(1.0) as f32);
        reporter.push(realtime as f32);
    }
    let single = done_frames as f64 * HOP as f64 / RATE / t0.elapsed().as_secs_f64().max(1e-6);
    // all threads
    let t1 = Instant::now();
    let total_frames = AtomicU64::new(0);
    let bits_multi = AtomicU64::new(0);
    std::thread::scope(|s| {
        for t in 0..threads {
            let total_frames = &total_frames;
            let bits_multi = &bits_multi;
            s.spawn(move || {
                let mut start = (t * 97) % frames_total;
                while t1.elapsed().as_secs_f64() < secs * 0.6 && !reporter.cancelled() {
                    let n = 100.min(frames_total - start);
                    let b = code(start..start + n, pcm_ref, window_ref);
                    bits_multi.fetch_add(b, Ordering::Relaxed);
                    total_frames.fetch_add(n as u64, Ordering::Relaxed);
                    start = (start + n) % frames_total;
                    if t == 0 {
                        let el = t1.elapsed().as_secs_f64();
                        let realtime = total_frames.load(Ordering::Relaxed) as f64 * HOP as f64 / RATE / el.max(1e-6);
                        reporter.number(realtime, "× realtime · all threads", fraction.0 + fraction.1 * (0.4 + 0.6 * (el / (secs * 0.6)).min(1.0) as f32));
                        reporter.push(realtime as f32);
                    }
                }
            });
        }
    });
    let multi = total_frames.load(Ordering::Relaxed) as f64 * HOP as f64 / RATE / t1.elapsed().as_secs_f64().max(1e-6);
    let kbps = bits_multi.load(Ordering::Relaxed).max(bits_single) as f64 / (total_frames.load(Ordering::Relaxed).max(done_frames as u64) as f64 * HOP as f64 / RATE) / 1000.0;
    reporter.values(vec![
        ("one thread".to_owned(), format!("×{single:.0} realtime")),
        ("all threads".to_owned(), format!("×{multi:.0} realtime")),
        ("coder".to_owned(), "48 kHz stereo · Hann 2048 FFT · 32 bands · energy bit allocation".to_owned()),
        ("coded rate".to_owned(), format!("{kbps:.0} kb/s")),
    ]);
    (single, multi)
}
