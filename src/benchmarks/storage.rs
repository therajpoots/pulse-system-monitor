//! Storage benchmark: one 50 MB temporary file on the chosen volume, written and
//! read sequentially in 1 MiB blocks with the Windows cache bypassed
//! (FILE_FLAG_NO_BUFFERING + WRITE_THROUGH), then one second each of random
//! 4 KiB reads and writes at queue depth 1. The file is created with
//! delete-on-close, so it disappears even if Pulse is killed mid-run.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, DeleteFileW, FlushFileBuffers, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, ReadFile, RemoveDirectoryW,
    SetFilePointerEx, WriteFile, CREATE_ALWAYS, FILE_ATTRIBUTE_TEMPORARY, FILE_BEGIN, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH,
};

use super::{now_unix, Options, Reporter, StorageResult, Test};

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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `volumes()` evaluated once (for spec cards drawn every frame).
pub fn volumes_cached() -> Vec<Volume> {
    static CACHE: std::sync::OnceLock<Vec<Volume>> = std::sync::OnceLock::new();
    CACHE.get_or_init(volumes).clone()
}

/// Fixed volumes with at least 300 MB free, system drive first.
pub fn volumes() -> Vec<Volume> {
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned()).to_uppercase();
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = format!("{}:", (b'A' + i as u8) as char);
        let root = wide(&format!("{letter}\\"));
        if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
            continue;
        }
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, &mut total_free) } == 0 || free < 300 << 20 {
            continue;
        }
        let mut label = [0u16; 64];
        let mut fs = [0u16; 32];
        let (mut serial, mut max_len, mut flags) = (0u32, 0u32, 0u32);
        unsafe { GetVolumeInformationW(root.as_ptr(), label.as_mut_ptr(), 64, &mut serial, &mut max_len, &mut flags, fs.as_mut_ptr(), 32) };
        let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]);
        out.push(Volume { letter: letter.clone(), label: text(&label), fs: text(&fs), free, disk_index: disk_index_of(&letter) });
    }
    out.sort_by_key(|v| v.letter != system);
    out
}

/// Physical drive number of a volume (IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, first extent).
fn disk_index_of(letter: &str) -> Option<u32> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
    let path = wide(&format!("\\\\.\\{letter}"));
    let handle = unsafe { CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, 0) };
    if handle == INVALID_HANDLE_VALUE || handle == 0 {
        return None;
    }
    let mut buf = [0u8; 8 + 24 * 8];
    let mut returned = 0u32;
    let ok = unsafe { DeviceIoControl(handle, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, null(), 0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut returned, null_mut()) } != 0;
    unsafe { CloseHandle(handle) };
    // the call also "fails" with ERROR_MORE_DATA for spanned volumes but the first extent is filled in
    let count = u32::from_le_bytes(buf[0..4].try_into().unwrap());
    (ok || count > 0).then(|| u32::from_le_bytes(buf[8..12].try_into().unwrap()))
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
    fn ptr(&mut self) -> *mut u8 {
        unsafe { self.data.as_mut_ptr().add(self.offset) }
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

fn seek(handle: isize, offset: u64) -> bool {
    let mut new_pos = 0i64;
    unsafe { SetFilePointerEx(handle, offset as i64, &mut new_pos, FILE_BEGIN) != 0 }
}

fn write_block(handle: isize, buf: &mut AlignedBuffer, len: usize) -> bool {
    let mut written = 0u32;
    unsafe { WriteFile(handle, buf.ptr(), len as u32, &mut written, null_mut()) != 0 && written as usize == len }
}

fn read_block(handle: isize, buf: &mut AlignedBuffer, len: usize) -> bool {
    let mut read = 0u32;
    unsafe { ReadFile(handle, buf.ptr(), len as u32, &mut read, null_mut()) != 0 && read as usize == len }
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
    reporter.note("1 MiB blocks with the Windows cache bypassed (no buffering, write-through); random 4 KiB at queue depth 1. The file deletes itself.");
    // files cannot be created in the root of a system volume without elevation, folders can:
    // the test file lives in <volume>\Pulse-bench\, removed again afterwards
    let folder = format!("{}\\Pulse-bench", volume.trim_end_matches('\\'));
    let wfolder = wide(&folder);
    unsafe { CreateDirectoryW(wfolder.as_ptr(), null()) };
    let path = format!("{folder}\\Pulse-bench-{}.tmp", std::process::id());
    let wpath = wide(&path);
    let handle = unsafe {
        CreateFileW(
            wpath.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            CREATE_ALWAYS,
            FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH | FILE_FLAG_DELETE_ON_CLOSE | FILE_ATTRIBUTE_TEMPORARY,
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle == 0 {
        result.error = format!("cannot create {path} ({})", std::io::Error::last_os_error());
        unsafe { RemoveDirectoryW(wfolder.as_ptr()) };
        return result;
    }
    let cleanup = || unsafe {
        DeleteFileW(wpath.as_ptr());
        RemoveDirectoryW(wfolder.as_ptr());
    };
    let mut buf = AlignedBuffer::new(BLOCK);
    buf.fill(0x1234_5678_9ABC_DEF0);
    let file_bytes = (BLOCK * blocks) as u64;

    // sequential write
    reporter.begin(Test::StorageSeq, "sequential write · 1 MiB blocks", 0.0);
    let started = Instant::now();
    let mut ok = true;
    for i in 0..blocks {
        let t = Instant::now();
        if !write_block(handle, &mut buf, BLOCK) {
            ok = false;
            break;
        }
        let dt = t.elapsed().as_secs_f64().max(1e-6);
        reporter.push((BLOCK as f64 / dt / 1e6) as f32);
        let elapsed = started.elapsed().as_secs_f64();
        reporter.number(((i + 1) * BLOCK) as f64 / elapsed / 1e6, "MB/s", 0.3 * (i + 1) as f32 / blocks as f32);
        if reporter.cancelled() {
            break;
        }
    }
    unsafe { FlushFileBuffers(handle) };
    let write_secs = started.elapsed().as_secs_f64();
    if !ok {
        result.error = format!("write failed ({})", std::io::Error::last_os_error());
        unsafe { CloseHandle(handle) };
        cleanup();
        return result;
    }
    if seq {
        result.seq_write_mbs = file_bytes as f64 / write_secs / 1e6;
    }

    // sequential read
    if seq && !reporter.cancelled() {
        reporter.phase("sequential read · 1 MiB blocks", 0.3);
        seek(handle, 0);
        let started = Instant::now();
        for i in 0..blocks {
            let t = Instant::now();
            if !read_block(handle, &mut buf, BLOCK) {
                result.error = format!("read failed ({})", std::io::Error::last_os_error());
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
        unsafe { CloseHandle(handle) };
        cleanup();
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
        if !seek(handle, next_offset()) || !read_block(handle, &mut buf, SMALL) {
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
        if !seek(handle, next_offset()) || !write_block(handle, &mut buf, SMALL) {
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

    unsafe { CloseHandle(handle) };
    cleanup();
    reporter.number(result.seq_read_mbs, "MB/s", 1.0);
    result
}
