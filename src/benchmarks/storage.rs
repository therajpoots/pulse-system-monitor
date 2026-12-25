//! Storage benchmark: one 50 MB temporary file on the chosen volume, written and
//! read sequentially in 1 MiB blocks past the cache of the system, then one second
//! each of random 4 KiB reads and writes at queue depth 1. The file disappears even
//! if Pulse is killed mid-run (`sources::rawfile`).

use std::time::{Duration, Instant};

use super::{now_unix, Options, Reporter, StorageResult, Test};
use crate::sources::rawfile::RawFile;
pub use crate::sources::rawfile::volumes;

const BLOCK: usize = 1 << 20; // 1 MiB sequential block
const SMALL: usize = 4096; // random I/O size

#[derive(Clone, Debug)]
pub struct Volume {
    pub letter: String,
    pub label: String,
    pub fs: String,
    pub free: u64,
    /// Physical drive number behind the volume (first extent), when known.
    pub disk_index: Option<u32>,
}

/// `volumes()` evaluated once (for spec cards drawn every frame).
pub fn volumes_cached() -> Vec<Volume> {
    static CACHE: std::sync::OnceLock<Vec<Volume>> = std::sync::OnceLock::new();
    CACHE.get_or_init(volumes).clone()
}

struct AlignedBuffer {
    data: Vec<u8>,
    offset: usize,
    len: usize,
}

impl AlignedBuffer {
    fn new(len: usize) -> Self {
        let data = vec![0u8; len + 4096];
        let offset = (4096 - (data.as_ptr() as usize % 4096)) % 4096;
        Self { data, offset, len }
    }
    fn block(&mut self, len: usize) -> &mut [u8] {
        &mut self.data[self.offset..self.offset + len.min(self.len)]
    }
    fn fill(&mut self, seed: u64) {
        let mut x = seed | 1;
        for chunk in self.data[self.offset..self.offset + self.len].chunks_exact_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            chunk.copy_from_slice(&x.to_le_bytes());
        }
    }
}

pub fn run(reporter: &Reporter, volume: &str, o: &Options, old: Option<&StorageResult>) -> StorageResult {
    let blocks = o.file_mb.clamp(10, 1000) as usize;
    // switched-off tests keep the earlier numbers; the file is always written because the other tests need it
    let mut result = old.cloned().unwrap_or_default();
    result.when = now_unix();
    result.volume = volume.to_owned();
    result.file_mb = blocks as u64;
    result.error.clear();
    let seq = o.has(Test::StorageSeq);
    let random = o.has(Test::StorageRandom);
    reporter.note(&format!("1 MiB blocks with {}; random 4 KiB at queue depth 1. The file deletes itself.", RawFile::WAY));
    let mut file = match RawFile::create(volume) {
        Ok(file) => file,
        Err(why) => {
            result.error = why;
            return result;
        }
    };
    let mut buf = AlignedBuffer::new(BLOCK);
    buf.fill(0x1234_5678_9ABC_DEF0);
    let file_bytes = (BLOCK * blocks) as u64;

    // sequential write
    reporter.begin(Test::StorageSeq, "sequential write · 1 MiB blocks", 0.0);
    let started = Instant::now();
    for i in 0..blocks {
        let t = Instant::now();
        if let Err(why) = file.write(buf.block(BLOCK)) {
            result.error = format!("write failed ({why})");
            return result;
        }
        let dt = t.elapsed().as_secs_f64().max(1e-6);
        reporter.push((BLOCK as f64 / dt / 1e6) as f32);
        let elapsed = started.elapsed().as_secs_f64();
        reporter.number(((i + 1) * BLOCK) as f64 / elapsed / 1e6, "MB/s", 0.3 * (i + 1) as f32 / blocks as f32);
        if reporter.cancelled() {
            break;
        }
    }
    file.flush();
    let write_secs = started.elapsed().as_secs_f64();
    if seq {
        result.seq_write_mbs = file_bytes as f64 / write_secs / 1e6;
    }

    // sequential read
    if seq && !reporter.cancelled() {
        reporter.phase("sequential read · 1 MiB blocks", 0.3);
        let _ = file.seek(0);
        let started = Instant::now();
        for i in 0..blocks {
            let t = Instant::now();
            if let Err(why) = file.read(buf.block(BLOCK)) {
                result.error = format!("read failed ({why})");
                break;
            }
            let dt = t.elapsed().as_secs_f64().max(1e-6);
            reporter.push((BLOCK as f64 / dt / 1e6) as f32);
            let elapsed = started.elapsed().as_secs_f64();
            reporter.number(((i + 1) * BLOCK) as f64 / elapsed / 1e6, "MB/s", 0.3 + 0.3 * (i + 1) as f32 / blocks as f32);
            if reporter.cancelled() {
                break;
            }
        }
        result.seq_read_mbs = file_bytes as f64 / started.elapsed().as_secs_f64().max(1e-6) / 1e6;
    }
    if !random || reporter.cancelled() {
        reporter.number(result.seq_read_mbs, "MB/s", 1.0);
        return result;
    }

    // random 4 KiB reads, queue depth 1
    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut next_offset = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng % (file_bytes / SMALL as u64)) * SMALL as u64
    };
    reporter.begin(Test::StorageRandom, "random 4 KiB read · QD1", 0.6);
    let deadline = Instant::now() + Duration::from_secs(1);
    let started = Instant::now();
    let mut ops = 0u64;
    while Instant::now() < deadline && !reporter.cancelled() {
        if file.seek(next_offset()).and_then(|()| file.read(buf.block(SMALL))).is_err() {
            break;
        }
        ops += 1;
        if ops % 64 == 0 {
            let el = started.elapsed().as_secs_f64();
            reporter.number(ops as f64 / el, "IOPS", 0.6 + 0.2 * el as f32);
            reporter.push((ops as f64 / el) as f32);
        }
    }
    let secs = started.elapsed().as_secs_f64().max(1e-6);
    result.rand_read_iops = ops as f64 / secs;
    result.rand_read_us = if ops > 0 { secs * 1e6 / ops as f64 } else { 0.0 };

    // random 4 KiB writes, queue depth 1 (write-through: each one reaches the device)
    reporter.phase("random 4 KiB write · QD1", 0.8);
    let deadline = Instant::now() + Duration::from_secs(1);
    let started = Instant::now();
    let mut ops = 0u64;
    while Instant::now() < deadline && !reporter.cancelled() {
        if file.seek(next_offset()).and_then(|()| file.write(buf.block(SMALL))).is_err() {
            break;
        }
        ops += 1;
        if ops % 32 == 0 {
            let el = started.elapsed().as_secs_f64();
            reporter.number(ops as f64 / el, "IOPS", 0.8 + 0.2 * el as f32);
            reporter.push((ops as f64 / el) as f32);
        }
    }
    let secs = started.elapsed().as_secs_f64().max(1e-6);
    result.rand_write_iops = ops as f64 / secs;
    result.rand_write_us = if ops > 0 { secs * 1e6 / ops as f64 } else { 0.0 };

    reporter.number(result.seq_read_mbs, "MB/s", 1.0);
    result
}
