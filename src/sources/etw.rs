//! What Windows itself reports of every program while it happens (ETW), without going into any of them.
//! Needs administrator rights. There are three sessions, each only as long as it is wanted: the frames
//! (the DXGI / D3D9 / DxgKrnl "Present" events, the technique Intel PresentMon uses), the traffic (who
//! sends how much to where, and which names it looks up), and the files that are read.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ptr::null;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW, CONTROLTRACE_HANDLE, ENABLE_TRACE_PARAMETERS, EVENT_FILTER_DESCRIPTOR,
    EVENT_RECORD, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES, PROCESSTRACE_HANDLE,
};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};

use super::flows::{self, Endpoint};
use super::{nets, reads};
use crate::framestats::{self, Minute, Recent, SECONDS};

const EVENT_TRACE_REAL_TIME_MODE: u32 = 0x100;
const PROCESS_TRACE_MODE_REAL_TIME: u32 = 0x100;
const PROCESS_TRACE_MODE_EVENT_RECORD: u32 = 0x1000_0000;
const EVENT_TRACE_CONTROL_STOP: u32 = 1;
const EVENT_TRACE_CONTROL_FLUSH: u32 = 3;
const WNODE_FLAG_TRACED_GUID: u32 = 0x20000;
const EVENT_CONTROL_CODE_ENABLE_PROVIDER: u32 = 1;
const EVENT_FILTER_TYPE_EVENT_ID: u32 = 0x8000_0200;
const EVENT_HEADER_FLAG_32_BIT_HEADER: u16 = 0x20;
const TRACE_LEVEL_INFORMATION: u8 = 4;
const INVALID_PROCESSTRACE_HANDLE: u64 = u64::MAX;
const ERROR_ACCESS_DENIED: u32 = 5;
/// None of the programs' frames may be read; the trace cannot be opened; it ended by itself.
const NO_PROVIDER: u32 = 0xE000;
const NOT_OPENED: u32 = 0xE001;

const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> GUID {
    GUID {
        data1: d1,
        data2: d2,
        data3: d3,
        data4: d4,
    }
}

/// Microsoft-Windows-DXGI: Present_Start = 42, PresentMultiplaneOverlay_Start = 55
const DXGI: GUID = guid(0xCA11C036, 0x0102, 0x4A2D, [0xA6, 0xAD, 0xF0, 0x3C, 0xFE, 0xD5, 0xD3, 0xC9]);
/// Microsoft-Windows-D3D9: Present_Start = 1
const D3D9: GUID = guid(0x783ACA0A, 0x790E, 0x4D7F, [0x84, 0x51, 0xAA, 0x85, 0x05, 0x11, 0xC6, 0xB9]);
/// Microsoft-Windows-DxgKrnl: Present = 184 (kernel present for every API, incl. OpenGL / Vulkan)
const DXGKRNL: GUID = guid(0x802EC45A, 0x1E99, 0x4B83, [0x99, 0x20, 0x87, 0xC9, 0x82, 0x77, 0xBA, 0x9D]);
/// The present event belongs to the keywords "Base" and "Present".
const DXGKRNL_KEYWORDS: u64 = 0x1 | 0x800_0000;
/// Microsoft-Windows-Kernel-Network: per-process TCP / UDP send and receive sizes.
const KERNEL_NETWORK: GUID = guid(0x7DD42A49, 0x5329, 0x4832, [0x8D, 0xFD, 0x43, 0xD9, 0x79, 0x15, 0x3A, 0x88]);
const KERNEL_NETWORK_KEYWORDS: u64 = 0x10 | 0x20; // IPv4 | IPv6
/// Microsoft-Windows-Kernel-Process: a program that has ended after half a second has started, too.
const KERNEL_PROCESS: GUID = guid(0x22FB2CD6, 0x0E7B, 0x422B, [0xA0, 0xC7, 0x2F, 0xAD, 0x1F, 0xD0, 0xE7, 0x16]);
const KERNEL_PROCESS_KEYWORDS: u64 = 0x10;
/// Microsoft-Windows-DNS-Client: the names that programs look up, with the addresses they get.
const DNS_CLIENT: GUID = guid(0x1C95126E, 0x7EEA, 0x49A9, [0xA3, 0xFE, 0xA3, 0x78, 0xB0, 0x3D, 0xDB, 0x4D]);
/// Microsoft-Windows-Kernel-File: files that are opened and read.
const KERNEL_FILE: GUID = guid(0xEDD08927, 0x9CC4, 0x4E65, [0xB9, 0x70, 0xC2, 0x56, 0x0F, 0xB5, 0xC2, 0x89]);
const KERNEL_FILE_KEYWORDS: u64 = 0x80 | 0x100; // create | read

/// Name, provider, keywords and the only events of it that are wanted. The kernel writes ten thousands
/// of others per second while a game runs.
type Provider = (&'static str, &'static GUID, u64, &'static [u16]);

/// One kind of session: what it is called in Windows, who reports to it, and how it is doing.
struct Kind {
    name: &'static str,
    providers: &'static [Provider],
    /// Of so many of them, the first ones, at least one has to answer.
    needed: usize,
    take: unsafe extern "system" fn(*mut EVENT_RECORD),
    /// Seconds of silence that are taken for a fault.
    patience_s: f64,
    /// When the last event was heard of (own clock), and how the reading thread ended: code + 1.
    heard: AtomicI64,
    ended: AtomicU32,
}

impl Kind {
    const fn of(name: &'static str, providers: &'static [Provider], needed: usize, take: unsafe extern "system" fn(*mut EVENT_RECORD), patience_s: f64) -> Kind {
        Kind { name, providers, needed, take, patience_s, heard: AtomicI64::new(0), ended: AtomicU32::new(0) }
    }
}

static FRAMES: Kind = Kind::of(
    "GpuWidgetPresentTrace",
    &[("DXGI", &DXGI, u64::MAX, &[42, 55]), ("D3D9", &D3D9, u64::MAX, &[1]), ("DxgKrnl", &DXGKRNL, DXGKRNL_KEYWORDS, &[184])],
    3,
    on_frame,
    15.0,
);
static TRAFFIC: Kind = Kind::of(
    "PulseTrafficTrace",
    &[
        ("Kernel-Network", &KERNEL_NETWORK, KERNEL_NETWORK_KEYWORDS, &[10, 11, 26, 27, 42, 43, 58, 59]),
        ("Kernel-Process", &KERNEL_PROCESS, KERNEL_PROCESS_KEYWORDS, &[1]),
        ("DNS-Client", &DNS_CLIENT, u64::MAX, &[3008]),
    ],
    1,
    on_traffic,
    90.0,
);
static FILES: Kind = Kind::of("PulseFileTrace", &[("Kernel-File", &KERNEL_FILE, KERNEL_FILE_KEYWORDS, &[12, 15])], 1, on_file, 90.0);

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Dxgi,
    D3d9,
    Kernel,
}

/// Units of the event stamps per second.
const STAMPS_PER_S: f64 = framestats::PER_S as f64;
/// Stamps kept per program: a minute at 600 frames per second.
const KEPT: usize = 36_000;

fn counts_per_s() -> i64 {
    static PER_SECOND: OnceLock<i64> = OnceLock::new();
    *PER_SECOND.get_or_init(|| {
        let mut per_second = 0i64;
        unsafe {
            QueryPerformanceFrequency(&mut per_second);
        }
        per_second.max(1)
    })
}

/// The clock of this program: the performance counter in the unit of the event stamps.
pub(super) fn clock() -> i64 {
    let mut counter = 0i64;
    unsafe {
        QueryPerformanceCounter(&mut counter);
    }
    (counter as i128 * STAMPS_PER_S as i128 / counts_per_s() as i128) as i64
}

/// The performance counter at a time of that clock.
fn counter_at(clock: i64) -> i64 {
    (clock as i128 * counts_per_s() as i128 / STAMPS_PER_S as i128) as i64
}

/// Ties the stamps of the events to the clock of this program. Windows stamps them with a clock of
/// its own (dates, or a counter with another beginning), so the distance is measured: an event is
/// heard of after it happened, and the shortest delay seen is the truest.
#[derive(Default)]
struct Tie {
    distance: Option<i64>,
    /// Shortest delay of the stretch before, so that the tie follows a clock that drifts.
    before: Option<i64>,
    since: i64,
}

impl Tie {
    const STRETCH: i64 = 100_000_000;

    const fn new() -> Tie {
        Tie { distance: None, before: None, since: 0 }
    }

    fn note(&mut self, stamp: i64, heard: i64) {
        if heard - self.since > Self::STRETCH {
            self.before = self.distance.take();
            self.since = heard;
        }
        let distance = heard - stamp;
        self.distance = Some(self.distance.map_or(distance, |d| d.min(distance)));
    }

    /// When something with this stamp happened, on the clock of this program.
    fn place(&self, stamp: i64) -> i64 {
        stamp + self.distance.into_iter().chain(self.before).min().unwrap_or(0)
    }
}

#[derive(Default)]
struct PidPresents {
    api: VecDeque<i64>,
    kernel: VecDeque<i64>,
    api_source: Option<Source>,
    /// The record of the last minute and the second it was made for.
    minute: Option<(i64, Arc<Minute>)>,
}

/// The stamps after `from`, newest first. Windows hands them over in almost the right order.
fn newest_first(queue: &VecDeque<i64>, from: i64) -> impl Iterator<Item = i64> + '_ {
    queue.iter().rev().copied().take_while(move |stamp| *stamp > from - framestats::PER_S).filter(move |stamp| *stamp > from)
}

fn in_order(stamps: impl Iterator<Item = i64>) -> Vec<i64> {
    let mut stamps: Vec<i64> = stamps.collect();
    stamps.sort_unstable();
    stamps
}

impl PidPresents {
    /// Every frame is reported by the interface the program draws with and by the kernel. The first
    /// is the better one, unless it reports only some of the frames.
    fn leading(&self, from: i64) -> (Source, &VecDeque<i64>) {
        let api = newest_first(&self.api, from).count();
        let kernel = newest_first(&self.kernel, from).count();
        let by_kernel = if api < 2 { kernel >= 2 || self.api.is_empty() } else { kernel > 20 && kernel > 4 * api };
        if by_kernel {
            (Source::Kernel, &self.kernel)
        } else {
            (self.api_source.unwrap_or(Source::Dxgi), &self.api)
        }
    }
}

/// What is known of the events so far; the stamps are kept as Windows gave them.
#[derive(Default)]
struct Store {
    by_pid: HashMap<u32, PidPresents>,
    tie: Tie,
    /// Stamp of the newest frame of any program.
    newest: Option<i64>,
    /// Only while the capture is examined (`--probe-frames`): events by provider and number.
    seen: Option<BTreeMap<(u32, u16), Seen>>,
}

#[derive(Default)]
struct Seen {
    count: u64,
    stamp: i64,
    heard: i64,
    pids: HashMap<u32, u32>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
/// When the last transfer was heard of (own clock).
static MOVED: AtomicI64 = AtomicI64::new(0);
/// The clock of the traffic, which comes in a session of its own.
static TRAFFIC_TIE: Mutex<Tie> = Mutex::new(Tie::new());

fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

/// Test builds only: a frame that never was.
#[cfg(feature = "samples")]
pub(super) fn pretend(pid: u32, happened: i64) {
    PRETENDED.store(true, Relaxed);
    if let Ok(mut store) = store().lock() {
        store.newest = store.newest.max(Some(happened));
        let frames = store.by_pid.entry(pid).or_default();
        frames.api_source = Some(Source::Dxgi);
        frames.api.push_back(happened);
    }
}

#[cfg(feature = "samples")]
static PRETENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "samples")]
fn pretended() -> bool {
    PRETENDED.load(Relaxed)
}

#[cfg(not(feature = "samples"))]
fn pretended() -> bool {
    false
}

/// A transfer as the kernel reports it: process, size and, when complete, source and destination.
struct Transfer {
    pid: u32,
    bytes: u64,
    ends: Option<(Endpoint, Endpoint)>,
}

/// Layout: PID, size, destination address, source address (4 or 16 bytes each), destination port,
/// source port (network byte order).
fn read_transfer(data: &[u8], v6: bool, tcp: bool) -> Option<Transfer> {
    let number = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let width = if v6 { 16 } else { 4 };
    let end = |index: usize| -> Option<Endpoint> {
        let address = data.get(8 + index * width..8 + (index + 1) * width)?;
        let ip = if v6 {
            std::net::IpAddr::from(<[u8; 16]>::try_from(address).ok()?).to_canonical()
        } else {
            std::net::IpAddr::from(<[u8; 4]>::try_from(address).ok()?)
        };
        let port = 8 + 2 * width + index * 2;
        Some(Endpoint { ip, port: u16::from_be_bytes(data.get(port..port + 2)?.try_into().ok()?), tcp })
    };
    Some(Transfer { pid: number(0)?, bytes: number(4)? as u64, ends: end(1).zip(end(0)) })
}

fn on_transfer(id: u16, data: &[u8], happened: i64) {
    let (sent, v6, tcp) = match id {
        10 => (true, false, true),
        11 => (false, false, true),
        26 => (true, true, true),
        27 => (false, true, true),
        42 => (true, false, false),
        43 => (false, false, false),
        58 => (true, true, false),
        59 => (false, true, false),
        _ => return,
    };
    let Some(Transfer { pid, bytes, ends }) = read_transfer(data, v6, tcp) else {
        return;
    };
    MOVED.store(clock(), Relaxed);
    let at = flows::seconds(counter_at(happened));
    let first = match ends {
        Some((source, destination)) => flows::between(pid, sent, bytes, source, destination, at),
        None => flows::add(pid, sent, bytes, at),
    };
    // named at once: a short-lived program is gone before the next reading
    if first {
        if let Some(path) = super::win::process_image_name(pid).or_else(|| flows::file_of(pid)) {
            let file = path.rsplit('\\').next().unwrap_or(&path);
            flows::set_name(pid, file.strip_suffix(".exe").or(file.strip_suffix(".EXE")).unwrap_or(file).to_owned());
            flows::set_file(pid, path);
        }
    }
}

/// UTF-16 up to its zero, and what comes after it.
fn text_at(data: &[u8]) -> Option<(String, &[u8])> {
    let units: Vec<u16> = data.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|unit| *unit != 0).collect();
    let rest = data.get(units.len() * 2 + 2..)?;
    Some((String::from_utf16_lossy(&units), rest))
}

/// A new process: its number stands in front. Where the file stands depends on the version of Windows, but
/// it always begins with the name of a device.
fn read_start(data: &[u8]) -> Option<(u32, String)> {
    let pid = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
    let mark: Vec<u8> = "\\Device\\".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let at = data.windows(mark.len()).position(|part| part == mark)?;
    // a file that ends with the data has no zero behind it in some versions
    let path = text_at(&data[at..]).map(|(path, _)| path);
    let whole = || String::from_utf16_lossy(&data[at..].chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<u16>>());
    Some((pid, path.unwrap_or_else(whole)))
}

/// A name was looked up: the name, its kind, the wishes and the outcome (4, 8 and 4 bytes), and what was
/// found, like "type: 5 edge.example.net;::ffff:93.184.216.34;".
fn read_answer(data: &[u8]) -> Option<(String, Vec<std::net::IpAddr>)> {
    let (name, rest) = text_at(data)?;
    let found = rest.get(16..)?;
    let units: Vec<u16> = found.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|unit| *unit != 0).collect();
    let addresses: Vec<std::net::IpAddr> =
        String::from_utf16_lossy(&units).split(';').filter_map(|part| part.trim().parse::<std::net::IpAddr>().ok()).map(|ip| ip.to_canonical()).collect();
    (!name.is_empty() && !addresses.is_empty()).then(|| (name.trim_end_matches('.').to_ascii_lowercase(), addresses))
}

/// The bytes of an event.
unsafe fn bytes_of(record: &EVENT_RECORD) -> &[u8] {
    if record.UserData.is_null() { &[] } else { std::slice::from_raw_parts(record.UserData as *const u8, record.UserDataLength as usize) }
}

unsafe extern "system" fn on_traffic(record: *mut EVENT_RECORD) {
    let record = &*record;
    let header = &record.EventHeader;
    let (id, data, heard) = (header.EventDescriptor.Id, bytes_of(record), clock());
    TRAFFIC.heard.store(heard, Relaxed);
    if guid_eq(&header.ProviderId, &KERNEL_NETWORK) {
        let happened = {
            let Ok(mut tie) = TRAFFIC_TIE.lock() else { return };
            tie.note(header.TimeStamp, heard);
            tie.place(header.TimeStamp)
        };
        on_transfer(id, data, happened);
    } else if guid_eq(&header.ProviderId, &KERNEL_PROCESS) && id == 1 {
        if let Some((pid, path)) = read_start(data) {
            flows::set_file(pid, super::datause::file_of(&path));
        }
    } else if guid_eq(&header.ProviderId, &DNS_CLIENT) && id == 3008 {
        if let Some((name, addresses)) = read_answer(data) {
            nets::learn(header.ProcessId, &name, &addresses);
        }
    }
}

unsafe extern "system" fn on_file(record: *mut EVENT_RECORD) {
    let record = &*record;
    let header = &record.EventHeader;
    let data = bytes_of(record);
    FILES.heard.store(clock(), Relaxed);
    // the first form of these events, from before Windows 10, has its parts in another order
    if header.EventDescriptor.Version == 0 {
        return;
    }
    let number = |at: usize| data.get(at..at + 8).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes);
    match header.EventDescriptor.Id {
        // the request, the object, the thread, how it is opened, two more words, and the name
        12 => {
            let how = data.get(20..24).and_then(|bytes| bytes.try_into().ok()).map(u32::from_le_bytes);
            if let (Some(object), Some(how), Some(name)) = (number(8), how, data.get(32..)) {
                reads::opened(header.ProcessId, object, how, name);
            }
        }
        // the place in the file, the request, the object, the key, the thread, and how many bytes
        15 => {
            let size = data.get(36..40).and_then(|bytes| bytes.try_into().ok()).map(u32::from_le_bytes);
            if let (Some(object), Some(size)) = (number(16), size) {
                reads::read(header.ProcessId, object, size);
            }
        }
        _ => {}
    }
}

/// A present call that only asks whether the program is visible draws nothing.
fn only_a_test(data: &[u8], pointer: usize) -> bool {
    const DXGI_PRESENT_TEST: u32 = 1;
    data.get(pointer..pointer + 4).and_then(|b| b.try_into().ok()).is_some_and(|b| u32::from_le_bytes(b) & DXGI_PRESENT_TEST != 0)
}

unsafe extern "system" fn on_frame(record: *mut EVENT_RECORD) {
    let record = &*record;
    let header = &record.EventHeader;
    let id = header.EventDescriptor.Id;
    let data = bytes_of(record);
    let heard = clock();
    FRAMES.heard.store(heard, Relaxed);
    let Ok(mut store) = store().lock() else {
        return;
    };
    if let Some(seen) = &mut store.seen {
        let entry = seen.entry((header.ProviderId.data1, id)).or_default();
        entry.count += 1;
        entry.stamp = header.TimeStamp;
        entry.heard = heard;
        *entry.pids.entry(header.ProcessId).or_default() += 1;
    }
    let source = if guid_eq(&header.ProviderId, &DXGI) && (id == 42 || id == 55) {
        if only_a_test(data, if header.Flags & EVENT_HEADER_FLAG_32_BIT_HEADER != 0 { 4 } else { 8 }) {
            return;
        }
        Source::Dxgi
    } else if guid_eq(&header.ProviderId, &D3D9) && id == 1 {
        Source::D3d9
    } else if guid_eq(&header.ProviderId, &DXGKRNL) && id == 184 {
        Source::Kernel
    } else {
        return;
    };
    store.tie.note(header.TimeStamp, heard);
    let entry = store.by_pid.entry(header.ProcessId).or_default();
    let queue = if source == Source::Kernel {
        &mut entry.kernel
    } else {
        entry.api_source = Some(source);
        &mut entry.api
    };
    queue.push_back(header.TimeStamp);
    if queue.len() > KEPT {
        queue.pop_front();
    }
    store.newest = store.newest.max(Some(header.TimeStamp));
}

/// What a program draws: how much of it now, and how it did in the last minute.
#[derive(Clone, Debug)]
pub struct FpsSample {
    pub pid: u32,
    pub fps: f32,
    pub source: Source,
    pub minute: Arc<Minute>,
    /// When its newest frame came (unix time), and for how many seconds there has been none since.
    pub last: f64,
    pub rest: f32,
}

impl Store {
    /// Up to when the frames are complete, on the clock of the stamps: Windows hands them over in
    /// lumps, at the latest after a second.
    fn heard(&self, now: i64) -> i64 {
        let latest = now - 12 * framestats::PER_S / 10;
        self.newest.map_or(now, |newest| newest.clamp(latest, now))
    }

    /// Every program that has drawn within the last minute, in no order.
    fn samples(&mut self, now: i64, unix_now: f64, own_pid: u32) -> Vec<FpsSample> {
        const WINDOW: i64 = 2 * framestats::PER_S;
        let now = now - self.tie.place(0);
        let heard = self.heard(now);
        let oldest = heard - (SECONDS as i64 + 3) * framestats::PER_S;
        let second = heard.div_euclid(framestats::PER_S);
        let end = second * framestats::PER_S;
        let mut out = Vec::new();
        self.by_pid.retain(|pid, p| {
            for queue in [&mut p.api, &mut p.kernel] {
                // one older stamp stays: from it on, a second without a frame is known to be one
                while queue.get(1).is_some_and(|stamp| *stamp < oldest) {
                    queue.pop_front();
                }
            }
            let Some(newest) = p.api.back().max(p.kernel.back()).copied().filter(|stamp| *stamp >= oldest) else {
                return false;
            };
            if *pid == own_pid {
                return true;
            }
            let from = heard - WINDOW;
            let (source, queue) = p.leading(from);
            let fps = framestats::rate(&in_order(newest_first(queue, from)), from, heard);
            let minute = match &p.minute {
                Some((made_for, minute)) if *made_for == second => minute.clone(),
                _ => Arc::new(Minute::of(&in_order(queue.iter().copied()), end, unix_now - (now - end) as f64 / STAMPS_PER_S)),
            };
            p.minute = Some((second, minute.clone()));
            let last = unix_now - (now - newest) as f64 / STAMPS_PER_S;
            let rest = ((heard - newest) as f64 / STAMPS_PER_S).max(0.0) as f32;
            out.push(FpsSample { pid: *pid, fps, source, minute, last, rest });
            true
        });
        out
    }

    /// The frames of the last `seconds` before `until` (unix time), without it before the newest one
    /// known of any program.
    fn recent(&self, now: i64, unix_now: f64, pid: u32, seconds: f64, until: Option<f64>) -> Recent {
        // unix time is not exact to the last digit of a stamp
        const SLACK: i64 = framestats::PER_S / 1000;
        let now = now - self.tie.place(0);
        let unix = |stamp: i64| unix_now - (now - stamp) as f64 / STAMPS_PER_S;
        let heard = self.heard(now);
        let heard = until.map_or(heard, |until| heard.min(now - ((unix_now - until) * STAMPS_PER_S) as i64 + SLACK));
        let frames = self.by_pid.get(&pid).map_or(Vec::new(), |p| {
            let from = heard - (seconds * STAMPS_PER_S) as i64;
            let (_, queue) = p.leading(from);
            let stamps = in_order(newest_first(queue, from).filter(|stamp| *stamp <= heard));
            stamps.windows(2).map(|pair| (unix(pair[1]), ((pair[1] - pair[0]) as f64 * 1000.0 / STAMPS_PER_S) as f32)).collect()
        });
        Recent { until: unix(heard), frames }
    }
}

/// The frames of a program one by one: those of the last seconds, or of the seconds before `until`.
pub fn recent_frames(pid: u32, seconds: f64, until: Option<f64>) -> Recent {
    let unix_now = crate::when::now();
    store().lock().map(|store| store.recent(clock(), unix_now, pid, seconds, until)).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FpsStatus {
    Running,
    NeedsAdmin,
    Error(u32),
    Off,
}

/// Frames can be measured here.
pub const AVAILABLE: bool = true;

pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// Relaunches the current executable elevated (UAC prompt). Returns true if
/// the new process was started; this one then has to quit, the new one waits for it.
pub fn relaunch_elevated(args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe_w = wide(&exe.display().to_string());
    // arguments, not environment variables: an elevated process does not inherit ours
    let mut params: Vec<String> = args.iter().map(|a| super::helper::quote(a)).collect();
    params.push("--takeover".to_owned());
    params.push(std::process::id().to_string());
    let params = wide(&params.join(" "));
    // PULSE_RELAUNCH_PLAIN: the same hand-over without the UAC prompt (tests)
    let verb = wide(if std::env::var_os("PULSE_RELAUNCH_PLAIN").is_some() { "open" } else { "runas" });
    let result = unsafe { ShellExecuteW(0, verb.as_ptr(), exe_w.as_ptr(), params.as_ptr(), null(), 1) };
    result > 32
}

fn properties() -> Vec<u64> {
    let size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() + 2 * 1024;
    let mut buffer = vec![0u64; size.div_ceil(8)];
    let processors = std::thread::available_parallelism().map_or(8, |n| n.get()) as u32;
    unsafe {
        let props = &mut *(buffer.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES);
        props.Wnode.BufferSize = size as u32;
        props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        props.Wnode.ClientContext = 1; // stamped with the performance counter
        props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        props.BufferSize = 64;
        // every processor fills a buffer of its own
        props.MinimumBuffers = 2 * processors;
        props.MaximumBuffers = 4 * processors;
        props.FlushTimer = 1;
        props.LogFileNameOffset = 0;
        props.LoggerNameOffset = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() as u32;
    }
    buffer
}

fn control(session: u64, name: &str, command: u32) -> u32 {
    let mut properties = properties();
    let name = wide(name);
    unsafe { ControlTraceW(CONTROLTRACE_HANDLE { Value: session }, name.as_ptr(), properties.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES, command) }
}

/// Stops the sessions a killed Pulse has left behind.
pub fn stop_stale_session() {
    for kind in [&FRAMES, &TRAFFIC, &FILES] {
        control(0, kind.name, EVENT_TRACE_CONTROL_STOP);
    }
}

/// Listens to one provider, to the wanted events of it only where Windows can do that.
fn enable(session: u64, provider: &GUID, keywords: u64, events: &[u16]) -> u32 {
    // EVENT_FILTER_EVENT_ID: take these in, reserved, count, numbers
    let mut filter = vec![1u16, events.len() as u16];
    filter.extend(events);
    let mut descriptor = EVENT_FILTER_DESCRIPTOR { Ptr: filter.as_ptr() as u64, Size: (filter.len() * 2) as u32, Type: EVENT_FILTER_TYPE_EVENT_ID };
    let mut parameters: ENABLE_TRACE_PARAMETERS = unsafe { std::mem::zeroed() };
    parameters.Version = 2;
    parameters.EnableFilterDesc = &mut descriptor;
    parameters.FilterDescCount = 1;
    let ask = |parameters: *const ENABLE_TRACE_PARAMETERS| unsafe {
        EnableTraceEx2(CONTROLTRACE_HANDLE { Value: session }, provider, EVENT_CONTROL_CODE_ENABLE_PROVIDER, TRACE_LEVEL_INFORMATION, keywords, 0, 0, parameters)
    };
    match ask(&parameters) {
        0 => 0,
        _ => ask(null()),
    }
}

struct Capture {
    kind: &'static Kind,
    name: &'static str,
    session: u64,
    trace: u64,
    began: i64,
    /// Answers of the providers in their order.
    answers: Vec<u32>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    fn start(kind: &'static Kind, name: &'static str) -> Result<Self, FpsStatus> {
        let left_over = control(0, name, EVENT_TRACE_CONTROL_STOP);
        let mut properties = properties();
        let wide_name = wide(name);
        let mut session = CONTROLTRACE_HANDLE { Value: 0 };
        let status = unsafe { StartTraceW(&mut session, wide_name.as_ptr(), properties.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES) };
        if status != 0 {
            // what a Pulse with administrator rights has left behind can only be ended by another one
            let refused = status == ERROR_ACCESS_DENIED || left_over == ERROR_ACCESS_DENIED;
            return Err(if refused { FpsStatus::NeedsAdmin } else { FpsStatus::Error(status) });
        }
        let session = session.Value;
        let answers: Vec<u32> = kind.providers.iter().map(|(_, provider, keywords, events)| enable(session, provider, *keywords, events)).collect();
        if answers[..kind.needed].iter().all(|answer| *answer != 0) {
            control(session, name, EVENT_TRACE_CONTROL_STOP);
            return Err(FpsStatus::Error(NO_PROVIDER));
        }
        if std::ptr::eq(kind, &FRAMES) {
            if let Ok(mut store) = store().lock() {
                store.by_pid.clear();
                store.tie = Tie::default();
                store.newest = None;
            }
        } else if std::ptr::eq(kind, &TRAFFIC) {
            if let Ok(mut tie) = TRAFFIC_TIE.lock() {
                *tie = Tie::default();
            }
        }
        kind.ended.store(0, Relaxed);

        let mut logfile: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
        let mut logger_name = wide(name);
        logfile.LoggerName = logger_name.as_mut_ptr();
        logfile.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(kind.take);
        let trace = unsafe { OpenTraceW(&mut logfile) }.Value;
        if trace == INVALID_PROCESSTRACE_HANDLE {
            control(session, name, EVENT_TRACE_CONTROL_STOP);
            return Err(FpsStatus::Error(NOT_OPENED));
        }
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let handles = [PROCESSTRACE_HANDLE { Value: trace }];
                let answer = unsafe { ProcessTrace(handles.as_ptr(), 1, null(), null()) };
                kind.ended.store(answer.saturating_add(1), Relaxed);
            })
            .ok();
        Ok(Self { kind, name, session, trace, began: clock(), answers, thread })
    }

    /// Has Windows hand over the frames it still holds back (it does so once per second by itself).
    fn pull(&self) {
        control(self.session, self.name, EVENT_TRACE_CONTROL_FLUSH);
    }

    /// Seconds without a single event.
    fn silence(&self) -> f64 {
        (clock() - self.kind.heard.load(Relaxed).max(self.began)) as f64 / STAMPS_PER_S
    }

    fn heard(&self) -> bool {
        self.kind.heard.load(Relaxed) > self.began
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        control(self.session, self.name, EVENT_TRACE_CONTROL_STOP);
        unsafe {
            CloseTrace(PROCESSTRACE_HANDLE { Value: self.trace });
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Keeps a session going for as long as it is wanted: starts it, tries again after a refusal, and
/// starts it afresh when it has ended or no longer reports anything.
struct Session {
    kind: &'static Kind,
    capture: Option<Capture>,
    status: FpsStatus,
    wanted: bool,
    again: Option<Instant>,
    /// Silence that is taken for a fault; grows while a fresh start does not help.
    patience: f64,
}

impl Session {
    fn of(kind: &'static Kind) -> Session {
        Session { kind, capture: None, status: FpsStatus::Off, wanted: false, again: None, patience: kind.patience_s }
    }

    /// Once per reading. `fresh` asks Windows for the newest events at once.
    fn tend(&mut self, wanted: bool, fresh: bool) {
        if !wanted {
            if self.wanted {
                *self = Session::of(self.kind);
            }
            return;
        }
        self.wanted = true;
        if let Some(capture) = &self.capture {
            let ended = self.kind.ended.load(Relaxed);
            if ended == 0 && capture.silence() < self.patience {
                if capture.heard() {
                    self.patience = self.kind.patience_s;
                }
                if fresh {
                    capture.pull();
                }
                return;
            }
            self.patience = (self.patience * 2.0).min(600.0);
            self.capture = None;
        } else if self.again.is_some_and(|again| Instant::now() < again) {
            return;
        }
        match Capture::start(self.kind, self.kind.name) {
            Ok(capture) => {
                self.capture = Some(capture);
                self.status = FpsStatus::Running;
                self.again = None;
            }
            Err(status) => {
                // without the rights another try cannot help
                self.again = Some(Instant::now() + Duration::from_secs(if status == FpsStatus::NeedsAdmin { 3600 } else { 10 }));
                self.status = status;
            }
        }
    }

    fn heard(&self) -> bool {
        self.capture.as_ref().is_some_and(Capture::heard)
    }
}

/// The frames of all programs.
pub struct Frames(Session);

impl Default for Frames {
    fn default() -> Self {
        Frames(Session::of(&FRAMES))
    }
}

impl Frames {
    pub fn tend(&mut self, wanted: bool, fresh: bool) {
        self.0.tend(wanted, fresh);
    }

    pub fn running(&self) -> bool {
        self.0.capture.is_some() || (self.0.wanted && pretended())
    }

    pub fn status(&self) -> &FpsStatus {
        &self.0.status
    }

    /// Whether Windows has reported anything since the start.
    pub fn heard(&self) -> bool {
        self.0.heard() || pretended()
    }

    /// The programs that have drawn within the last minute, without this one.
    pub fn samples(&self, own_pid: u32) -> Vec<FpsSample> {
        if !self.running() {
            return Vec::new();
        }
        let unix_now = crate::when::now();
        store().lock().map(|mut store| store.samples(clock(), unix_now, own_pid)).unwrap_or_default()
    }
}

/// What the programs send and receive, to and from where.
pub struct Traffic(Session);

impl Default for Traffic {
    fn default() -> Self {
        Traffic(Session::of(&TRAFFIC))
    }
}

impl Traffic {
    pub fn tend(&mut self, wanted: bool) {
        self.0.tend(wanted, false);
    }

    /// Whether Windows has reported a transfer since the start.
    pub fn transfers(&self) -> bool {
        self.0.capture.as_ref().is_some_and(|capture| MOVED.load(Relaxed) > capture.began)
    }
}

/// The files that programs read; `reads` keeps the ones that belong to a person.
pub struct Files(Session);

impl Default for Files {
    fn default() -> Self {
        Files(Session::of(&FILES))
    }
}

impl Files {
    pub fn tend(&mut self, wanted: bool) {
        self.0.tend(wanted, false);
    }

    pub fn wanted(&self) -> bool {
        self.0.wanted
    }

    pub fn running(&self) -> bool {
        self.0.heard()
    }
}

/// `--probe-frames <file> <seconds>`: what the capture gets to see, in words, for finding a fault.
pub fn examine(seconds: u64) -> String {
    use std::fmt::Write;
    if let Ok(mut store) = store().lock() {
        store.seen = Some(BTreeMap::new());
    }
    let mut text = String::new();
    let capture = match Capture::start(&FRAMES, "PulseProbeTrace") {
        Ok(capture) => capture,
        Err(status) => return format!("start: {status:?}\n"),
    };
    let traffic = Capture::start(&TRAFFIC, "PulseProbeTraffic");
    let answers = capture.answers.iter().chain(traffic.iter().flat_map(|traffic| &traffic.answers));
    for ((name, ..), answer) in FRAMES.providers.iter().chain(TRAFFIC.providers).zip(answers) {
        let _ = writeln!(text, "provider {name}: answer {answer}");
    }
    let name_of = |pid: u32| super::win::process_image_name(pid).map_or("?".to_owned(), |path| path.rsplit('\\').next().unwrap_or(&path).to_owned());
    for second in 1..=seconds {
        std::thread::sleep(Duration::from_millis(900));
        capture.pull();
        std::thread::sleep(Duration::from_millis(100));
        let samples = store().lock().map(|mut store| store.samples(clock(), crate::when::now(), 0)).unwrap_or_default();
        let list: Vec<String> =
            samples.iter().take(6).map(|s| format!("{} {} {:.1} fps {:.2} ms {:?} {:?}", s.pid, name_of(s.pid), s.fps, s.minute.median_ms, s.minute.pace, s.source)).collect();
        let _ = writeln!(text, "{second} s, silence {:.2} s, ended {}: {}", capture.silence(), FRAMES.ended.load(Relaxed), if list.is_empty() { "nothing".to_owned() } else { list.join(" | ") });
    }
    let moved = flows::talkers();
    let _ = writeln!(text, "traffic: {} programs, {} bytes", moved.len(), moved.iter().map(|talker| talker.bytes.total()).sum::<u64>());
    drop(traffic);
    if let Ok(store) = store().lock() {
        let _ = writeln!(text, "own clock {}, {} counts per second, tie {:?} / {:?}", clock(), counts_per_s(), store.tie.distance, store.tie.before);
        for ((provider, id), seen) in store.seen.iter().flatten() {
            let mut pids: Vec<(u32, u32)> = seen.pids.iter().map(|(pid, count)| (*pid, *count)).collect();
            pids.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            let pids: Vec<String> = pids.iter().take(5).map(|(pid, count)| format!("{pid} {} {count}", name_of(*pid))).collect();
            let _ = writeln!(text, "event {provider:08x} {id}: {} times, last stamp {}, heard {} later by own clock; {}", seen.count, seen.stamp, seen.heard - seen.stamp, pids.join(", "));
        }
    }
    drop(capture);
    let _ = writeln!(text, "reading thread ended with {}", FRAMES.ended.load(Relaxed) as i64 - 1);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 10_000_000;

    /// A program that draws every 10 ms, heard of in lumps of one second, stamped by a clock with
    /// another beginning.
    fn drawn(origin: i64) -> Store {
        let mut store = Store::default();
        for frame in 0..1000i64 {
            let happened = 100 * S + frame * S / 100;
            let heard = (happened / S + 1) * S + frame % 7;
            let stamp = happened + origin;
            store.tie.note(stamp, heard);
            store.by_pid.entry(7).or_default().api.push_back(stamp);
            store.newest = Some(stamp);
        }
        store
    }

    #[test]
    fn any_beginning_of_the_event_clock_gives_the_same_frames() {
        for origin in [0, 134_000_000_000_000_000, -99 * S, 5 * S] {
            let mut store = drawn(origin);
            let samples = store.samples(110 * S + 10, 1000.0, 1);
            assert_eq!(samples.len(), 1, "origin {origin}");
            let (fps, minute) = (samples[0].fps, &samples[0].minute);
            assert!((fps - 100.0).abs() < 0.5, "{fps} fps with origin {origin}");
            assert!((minute.median_ms - 10.0).abs() < 0.01 && minute.stutters == 0);
            assert_eq!(minute.pace, framestats::Pace::Steady);
            assert!((999.0 - minute.until).abs() < 1.1, "{}", minute.until);
        }
    }

    #[test]
    fn the_latest_frames_one_by_one() {
        let store = drawn(5 * S);
        let recent = store.recent(110 * S + 10, 1000.0, 7, 3.0, None);
        // The clocks are tied by the quickest delivery seen, here 10 ms after the frame.
        assert!((recent.until - 999.99).abs() < 0.011, "{}", recent.until);
        assert!((295..=300).contains(&recent.frames.len()), "{} frames", recent.frames.len());
        assert!(recent.frames.iter().all(|(_, ms)| (ms - 10.0).abs() < 0.01));
        assert!((recent.frames.last().unwrap().0 - recent.until).abs() < 1e-6);
        assert!(store.recent(110 * S, 1000.0, 8, 3.0, None).frames.is_empty());
        // long after the program stopped, its last frames are still there
        let last = store.recent(150 * S + 10, 1040.0, 7, 3.0, Some(999.99));
        assert!((last.until - 999.99).abs() < 0.011, "{}", last.until);
        assert!((295..=300).contains(&last.frames.len()), "{} frames", last.frames.len());
        assert!(store.recent(150 * S + 10, 1040.0, 7, 3.0, None).frames.is_empty());
    }

    #[test]
    fn the_kernel_is_asked_when_the_interface_is_silent() {
        let mut p = PidPresents { api: (0..10).map(|i| i * S).collect(), api_source: Some(Source::D3d9), ..Default::default() };
        assert_eq!(p.leading(7 * S).0, Source::D3d9);
        p.kernel = (0..1000).map(|i| i * S / 100).collect();
        assert_eq!(p.leading(7 * S).0, Source::Kernel);
        p.api = p.kernel.iter().map(|stamp| stamp + 5).collect();
        assert_eq!(p.leading(7 * S).0, Source::D3d9);
        assert_eq!(PidPresents::default().leading(0).0, Source::Kernel);
    }

    #[test]
    fn a_program_that_stopped_drawing_leaves_the_list_after_a_minute() {
        let mut store = drawn(3 * S);
        let samples = store.samples(125 * S, 0.0, 1);
        assert_eq!((samples.len(), samples[0].fps, samples[0].minute.pace), (1, 0.0, framestats::Pace::Idle));
        assert!(samples[0].minute.seconds.iter().any(|second| second.fps > 99.0));
        // its last frame came 15 s ago, and all frames are known up to 1.2 s ago
        assert!((samples[0].last + 15.0).abs() < 0.1 && (samples[0].rest - 13.8).abs() < 0.1, "{} {}", samples[0].last, samples[0].rest);
        assert!(store.samples(176 * S, 0.0, 1).is_empty());
        assert!(store.by_pid.is_empty());
    }

    #[test]
    fn the_own_frames_are_left_out() {
        assert!(drawn(0).samples(110 * S, 0.0, 7).is_empty());
    }

    #[test]
    fn counter_and_clock_belong_together() {
        let now = clock();
        assert!((flows::seconds(counter_at(now)) - now as f64 / STAMPS_PER_S).abs() < 1e-3);
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn a_name_and_its_addresses_are_read() {
        let event = |name: &str, found: &str| [utf16(name), vec![0; 2 + 16], utf16(found), vec![0; 2]].concat();
        let (name, addresses) = read_answer(&event("Api.Example.com", "type: 5 edge.example.net;::ffff:93.184.216.34;2606:4700::1111;")).unwrap();
        assert_eq!(name, "api.example.com");
        assert_eq!(addresses, ["93.184.216.34".parse::<std::net::IpAddr>().unwrap(), "2606:4700::1111".parse().unwrap()]);
        // nothing was found, or the event is cut
        assert!(read_answer(&event("nowhere.example.com", "")).is_none());
        assert!(read_answer(&utf16("api")).is_none() && read_answer(&[]).is_none());
    }

    #[test]
    fn a_new_process_is_read() {
        let mut event = 4242u32.to_le_bytes().to_vec();
        // times, sessions and a sid in between, of an odd length
        event.extend([7u8; 45]);
        event.extend(utf16(r"\Device\HarddiskVolume3\Tools\short lived.exe"));
        let expected = Some((4242, r"\Device\HarddiskVolume3\Tools\short lived.exe".to_owned()));
        assert_eq!(read_start(&event), expected);
        event.extend([0, 0, 1, 2, 3, 4]);
        assert_eq!(read_start(&event), expected);
        assert_eq!(read_start(&event[..30]), None);
    }

    #[test]
    fn present_calls_that_only_ask_are_known() {
        let mut data = [0u8; 16];
        data[8] = 1;
        assert!(only_a_test(&data, 8));
        assert!(!only_a_test(&data, 4));
        assert!(!only_a_test(&data[..6], 4));
    }
}
