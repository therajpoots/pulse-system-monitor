//! Which program sends and receives how much, to where, and in what rhythm.
//!
//! Whatever captures the traffic (on Windows the kernel's own events) reports every transfer here.
//! A transfer carries its own time, so the rhythm of a program does not depend on how often Pulse
//! takes its readings, and a silent program costs nothing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, OnceLock};

use super::limit;
use crate::snapshot::{ConnSample, NetApp, ProcSample};

/// The shares of active seconds look back this far.
const RECENT_S: i64 = 120;
/// Silence that ends a stretch of sending or receiving without pause.
const PAUSE_S: f64 = 5.0;
/// Silence after which the next upload counts as a new one.
const GAP_S: f64 = 1.0;
/// The events arrive about once per second, so the newest two seconds are not complete yet.
const DELAY_S: f64 = 2.0;
/// Upload starts remembered for the rhythm, and the fewest that make one.
const STARTS: usize = 25;
const STARTS_NEEDED: usize = 4;
/// Other ends remembered per program.
const ENDS: usize = 512;
/// A program that has ended stays listed this long.
const KEPT_S: f64 = 600.0;

/// One end of a connection.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Endpoint {
    pub ip: IpAddr,
    pub port: u16,
    pub tcp: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct NetBytes {
    pub sent: u64,
    pub received: u64,
}

impl NetBytes {
    fn add(&mut self, sent: bool, bytes: u64) {
        if sent {
            self.sent += bytes;
        } else {
            self.received += bytes;
        }
    }

    pub fn total(&self) -> u64 {
        self.sent + self.received
    }
}

/// What one program does on the network, seen since its first transfer.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Talker {
    pub pid: u32,
    /// Empty when the program ended before it could be named.
    pub name: String,
    pub bytes: NetBytes,
    /// Seconds since its first transfer.
    pub seen_s: f32,
    /// Share of the last two minutes in which it sent or received, in percent.
    pub up_pct: f32,
    pub down_pct: f32,
    /// For how long it has been sending or receiving without a pause.
    pub sending_s: Option<f32>,
    pub receiving_s: Option<f32>,
    /// Seconds from one upload to the next, and how much that varies (0 = like clockwork).
    pub every_s: Option<f32>,
    pub unsteady: Option<f32>,
    pub bursts_per_min: f32,
    pub last_upload_s: Option<f32>,
    pub ended: bool,
}

/// Which of the last 128 seconds carried traffic. The lowest bit is the newest second.
#[derive(Clone, Copy, Default, Debug)]
struct Past {
    newest: i64,
    bits: u128,
}

impl Past {
    fn mark(&mut self, second: i64) {
        let ahead = second - self.newest;
        if self.bits == 0 || ahead >= 128 {
            self.newest = second;
            self.bits = 1;
        } else if ahead > 0 {
            self.newest = second;
            self.bits = (self.bits << ahead) | 1;
        } else if ahead > -128 {
            self.bits |= 1 << -ahead;
        }
    }

    /// The active ones of the `span` seconds that end with the second `last`.
    fn window(&self, last: i64, span: i64) -> u128 {
        let below = |bit: i64| if bit >= 128 { u128::MAX } else { (1u128 << bit.max(0)) - 1 };
        let newer = self.newest - last;
        self.bits & below(newer + span) & !below(newer)
    }

    fn active(&self, last: i64, span: i64) -> u32 {
        self.window(last, span).count_ones()
    }

    /// How many stretches of traffic began in that time.
    fn bursts(&self, last: i64, span: i64) -> u32 {
        (self.window(last, span) & !(self.bits >> 1)).count_ones()
    }
}

/// One direction of a program's traffic.
#[derive(Clone, Copy, Debug)]
struct Way {
    past: Past,
    /// Start of the present stretch without a pause.
    since: f64,
    last: f64,
}

impl Default for Way {
    fn default() -> Self {
        Self { past: Past::default(), since: f64::NEG_INFINITY, last: f64::NEG_INFINITY }
    }
}

impl Way {
    /// Notes a transfer and tells how long it had been silent before.
    fn mark(&mut self, at: f64) -> f64 {
        let silence = at - self.last;
        if silence > PAUSE_S {
            self.since = at;
        }
        self.last = self.last.max(at);
        self.past.mark(at.floor() as i64);
        silence
    }

    /// The same for traffic that was only counted: some of it in the `span` seconds up to `at`.
    fn mark_span(&mut self, at: f64, span: f64) -> f64 {
        let from = at - span;
        let silence = from - self.last;
        if silence > PAUSE_S {
            self.since = from;
        }
        self.last = self.last.max(at);
        for second in from.floor() as i64 + 1..=at.floor() as i64 {
            self.past.mark(second);
        }
        silence
    }

    fn without_pause(&self, now: f64) -> Option<f32> {
        (now - self.last <= PAUSE_S + DELAY_S).then_some((self.last - self.since) as f32)
    }
}

struct Flow {
    name: String,
    bytes: NetBytes,
    ends: HashMap<Endpoint, NetBytes>,
    first: f64,
    up: Way,
    down: Way,
    /// When the last uploads began, oldest first.
    starts: VecDeque<f64>,
    ended: Option<f64>,
}

impl Flow {
    fn new(at: f64) -> Self {
        Self {
            name: String::new(),
            bytes: NetBytes::default(),
            ends: HashMap::new(),
            first: at,
            up: Way::default(),
            down: Way::default(),
            starts: VecDeque::new(),
            ended: None,
        }
    }

    fn upload_began(&mut self, at: f64) {
        if self.starts.len() == STARTS {
            self.starts.pop_front();
        }
        self.starts.push_back(at);
    }

    /// Seconds from one upload to the next and how much that varies; nothing once it fell silent.
    fn rhythm(&self, now: f64) -> Option<(f32, f32)> {
        if self.starts.len() < STARTS_NEEDED {
            return None;
        }
        let gaps: Vec<f64> = self.starts.iter().zip(self.starts.iter().skip(1)).map(|(a, b)| b - a).collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
        if mean <= 0.0 || now - self.starts.back()? > 3.0 * mean + PAUSE_S {
            return None;
        }
        let spread = (gaps.iter().map(|gap| (gap - mean).powi(2)).sum::<f64>() / gaps.len() as f64).sqrt();
        Some((mean as f32, (spread / mean) as f32))
    }

    fn talker(&self, pid: u32, now: f64) -> Talker {
        let last = (now - DELAY_S).floor() as i64;
        let span = (last - self.first.floor() as i64 + 1).clamp(1, RECENT_S);
        let share = |way: &Way| way.past.active(last, span) as f32 / span as f32 * 100.0;
        let rhythm = self.rhythm(now);
        Talker {
            pid,
            name: self.name.clone(),
            bytes: self.bytes,
            seen_s: (now - self.first).max(0.0) as f32,
            up_pct: share(&self.up),
            down_pct: share(&self.down),
            sending_s: self.up.without_pause(now),
            receiving_s: self.down.without_pause(now),
            every_s: rhythm.map(|(every, _)| every),
            unsteady: rhythm.map(|(_, unsteady)| unsteady),
            bursts_per_min: self.up.past.bursts(last, span) as f32 * 60.0 / span as f32,
            last_upload_s: self.up.last.is_finite().then_some((now - self.up.last).max(0.0) as f32),
            ended: self.ended.is_some(),
        }
    }
}

/// What went between a program and another end since the last time somebody asked, with the times of the
/// first and the last transfer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved {
    pub bytes: NetBytes,
    pub first: f64,
    pub last: f64,
}

/// The file of a program that was seen starting, and when that was heard of.
struct Started {
    file: String,
    at: f64,
}

#[derive(Default)]
struct Store {
    flows: HashMap<u32, Flow>,
    /// The addresses of this PC.
    own: Vec<IpAddr>,
    /// Programs whose traffic Windows does not tell [`Counters`].
    refused: HashSet<u32>,
    /// Everything since the last [`take_moved`]; nothing while nobody keeps a record.
    moved: Option<HashMap<(u32, Endpoint), Moved>>,
    /// The files of programs, by their number: one that lives for half a second is gone before anybody
    /// can ask.
    files: HashMap<u32, Started>,
}

impl Store {
    fn is_own(&self, ip: &IpAddr) -> bool {
        ip.is_loopback() || ip.is_unspecified() || self.own.contains(ip)
    }

    /// The end of a transfer that is another computer, nothing when both are this PC.
    fn other_end(&self, sent: bool, source: Endpoint, destination: Endpoint) -> Option<Endpoint> {
        match (self.is_own(&source.ip), self.is_own(&destination.ip)) {
            (true, true) => None,
            (true, false) => Some(destination),
            (false, true) => Some(source),
            // an address of this PC that is not known yet: go by the direction
            (false, false) => Some(if sent { destination } else { source }),
        }
    }

    /// Programs with open connections that all stay inside this PC.
    fn inside_only(&self, links: &[ConnSample]) -> HashSet<u32> {
        let (mut inside, mut outside) = (HashSet::new(), HashSet::new());
        for link in links {
            match link.remote {
                Some(ip) if self.is_own(&ip) => inside.insert(link.pid),
                Some(_) => outside.insert(link.pid),
                // an open UDP port may talk to anybody
                None => !link.tcp && !link.local.is_loopback() && outside.insert(link.pid),
            };
        }
        &inside - &outside
    }

    /// Tells whether this is the first transfer of the program.
    fn add(&mut self, pid: u32, sent: bool, bytes: u64, end: Option<Endpoint>, at: f64) -> bool {
        if bytes == 0 {
            return false;
        }
        let known = self.flows.len();
        let flow = self.flows.entry(pid).or_insert_with(|| Flow::new(at));
        flow.bytes.add(sent, bytes);
        if let Some(end) = end {
            if flow.ends.len() < ENDS || flow.ends.contains_key(&end) {
                flow.ends.entry(end).or_default().add(sent, bytes);
            }
            if let Some(moved) = &mut self.moved {
                let new = Moved { bytes: NetBytes::default(), first: at, last: at };
                let one = moved.entry((pid, end)).or_insert(new);
                one.bytes.add(sent, bytes);
                one.first = one.first.min(at);
                one.last = one.last.max(at);
            }
        }
        if !sent {
            flow.down.mark(at);
        } else if flow.up.mark(at) > GAP_S {
            flow.upload_began(at);
        }
        self.flows.len() > known
    }

    /// Takes in what Windows counted for a program in the `span` seconds up to `at`.
    fn counted(&mut self, pid: u32, name: &str, bytes: NetBytes, at: f64, span: f64) {
        let flow = self.flows.entry(pid).or_insert_with(|| Flow { name: name.to_owned(), ..Flow::new(at - span) });
        flow.bytes.sent += bytes.sent;
        flow.bytes.received += bytes.received;
        if bytes.received > 0 {
            flow.down.mark_span(at, span);
        }
        // a reading without any upload in between makes the next one a new upload
        if bytes.sent > 0 && flow.up.mark_span(at, span) > span * 0.5 {
            flow.upload_began(at);
        }
    }

    fn tidy(&mut self, running: &[ProcSample], now: f64) {
        if running.is_empty() {
            return;
        }
        if self.files.len() > 1_000 {
            let alive: HashSet<u32> = running.iter().map(|p| p.pid).collect();
            self.files.retain(|pid, started| now - started.at < KEPT_S || alive.contains(pid));
        }
        self.flows.retain(|pid, flow| {
            let Some(process) = running.iter().find(|p| p.pid == *pid) else {
                // the made-up programs of a picture run for ever
                if cfg!(feature = "samples") && *pid >= 990_000 {
                    return true;
                }
                // transfers without an owner are the system's own
                return *pid == 0 || now - *flow.ended.get_or_insert(now) < KEPT_S;
            };
            flow.ended = None;
            if flow.name.is_empty() {
                flow.name = process.name.clone();
            }
            // Windows gives the numbers of ended programs to new ones: such a program started
            // after the first transfer (the process list may be a few seconds old)
            process.elapsed_s <= 0.0 || now - process.elapsed_s < flow.first + 15.0
        });
    }
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(Mutex::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Notes a transfer between two addresses. Traffic that stays inside the PC is left out: nobody
/// uploads anything that way. Returns true for the first transfer of a program.
pub fn between(pid: u32, sent: bool, bytes: u64, source: Endpoint, destination: Endpoint, at: f64) -> bool {
    let mut store = store();
    let end = store.other_end(sent, source, destination);
    end.is_some() && store.add(pid, sent, bytes, end, at)
}

/// Notes a transfer whose other end is not known.
pub fn add(pid: u32, sent: bool, bytes: u64, at: f64) -> bool {
    store().add(pid, sent, bytes, None, at)
}

pub fn set_name(pid: u32, name: String) {
    if let Some(flow) = store().flows.get_mut(&pid) {
        flow.name = name;
    }
}

/// The file of a program, from the moment it starts or sends something for the first time.
pub fn set_file(pid: u32, file: String) {
    store().files.insert(pid, Started { file, at: clock() });
}

pub fn file_of(pid: u32) -> Option<String> {
    store().files.get(&pid).map(|started| started.file.clone())
}

/// Begins the record that [`take_moved`] hands out, or ends it.
pub fn keep_moved(on: bool) {
    let mut store = store();
    if store.moved.is_some() != on {
        store.moved = on.then(HashMap::new);
    }
}

/// Everything that has moved since the last question: the number of the program, the other end, the bytes.
/// Only of the transfers whose other end is known.
pub fn take_moved() -> Vec<(u32, Endpoint, Moved)> {
    match &mut store().moved {
        Some(moved) => std::mem::take(moved).into_iter().map(|((pid, end), moved)| (pid, end, moved)).collect(),
        None => Vec::new(),
    }
}

/// The addresses of this PC, to tell which end of a transfer is the other one.
pub fn set_own(addresses: Vec<IpAddr>) {
    store().own = addresses;
}

/// Names what is still unnamed, marks the programs that have ended and forgets them later.
pub fn tidy(running: &[ProcSample]) {
    store().tidy(running, clock());
}

/// Every program that moved something, in no order.
pub fn talkers() -> Vec<Talker> {
    let now = clock();
    store().flows.iter().map(|(pid, flow)| flow.talker(*pid, now)).collect()
}

/// What a program exchanged with each other end, the biggest first.
pub fn endpoints(pid: u32) -> Vec<(Endpoint, NetBytes)> {
    let mut ends: Vec<(Endpoint, NetBytes)> = match store().flows.get(&pid) {
        Some(flow) => flow.ends.iter().map(|(end, bytes)| (*end, *bytes)).collect(),
        None => Vec::new(),
    };
    ends.sort_by_key(|(_, bytes)| std::cmp::Reverse(bytes.total()));
    ends
}

/// Hands over what every program exchanged with every other end, in no order: its number and name, the end
/// and the bytes.
pub fn each_end(mut take: impl FnMut(u32, &str, Endpoint, NetBytes)) {
    for (pid, flow) in &store().flows {
        for (end, bytes) in &flow.ends {
            take(*pid, &flow.name, *end, *bytes);
        }
    }
}

/// What the programs move per second right now, the busiest first.
#[derive(Default)]
pub struct Meter {
    before: HashMap<u32, NetBytes>,
    at: Option<f64>,
    apps: Vec<NetApp>,
}

impl Meter {
    pub fn read(&mut self, most: usize) -> Vec<NetApp> {
        self.step(&store(), clock(), most);
        self.apps.clone()
    }

    /// The events arrive once per second: reading more often would only show gaps and spikes.
    fn step(&mut self, store: &Store, now: f64, most: usize) {
        let passed = self.at.map(|at| now - at);
        if passed.is_some_and(|passed| passed < 0.95) {
            return;
        }
        self.at = Some(now);
        self.apps.clear();
        for (pid, flow) in &store.flows {
            let before = self.before.insert(*pid, flow.bytes).unwrap_or_default();
            let Some(passed) = passed else {
                continue;
            };
            let up_bps = flow.bytes.sent.saturating_sub(before.sent) as f64 / passed;
            let down_bps = flow.bytes.received.saturating_sub(before.received) as f64 / passed;
            if up_bps + down_bps >= 1.0 {
                self.apps.push(NetApp { pid: *pid, name: shown_name(*pid, &flow.name), down_bps, up_bps });
            }
        }
        self.before.retain(|pid, _| store.flows.contains_key(pid));
        self.apps.sort_by(|a, b| (b.down_bps + b.up_bps).total_cmp(&(a.down_bps + a.up_bps)));
        self.apps.truncate(most);
    }
}

/// What Windows itself counts for each program. Pulse goes by that while nothing captures the
/// traffic: it needs no administrator, but tells neither the other ends nor what the services
/// of Windows move.
#[derive(Default)]
pub struct Counters {
    seen: HashMap<u32, Seen>,
    /// Programs that may not be looked at, and when to ask again.
    refused: HashMap<u32, f64>,
    at: Option<f64>,
}

struct Seen {
    traffic: limit::Traffic,
    since: f64,
    before: NetBytes,
}

impl Counters {
    /// Reads the counters once per second. `links`: the open connections, to leave out programs
    /// that only talk to others on this PC. Tells whether there is anything to go by.
    pub fn read(&mut self, running: &[ProcSample], links: &[ConnSample]) -> bool {
        let now = clock();
        let passed = self.at.map(|at| now - at);
        if passed.is_some_and(|passed| passed < 0.95) {
            return !self.seen.is_empty();
        }
        self.at = Some(now);
        // after a break the difference belongs to no particular moment
        let span = passed.filter(|passed| *passed < 15.0);
        self.refused.retain(|_, until| now < *until);
        let mut present = HashMap::with_capacity(self.seen.len() + 8);
        let mut moved = Vec::new();
        for process in running.iter().filter(|p| p.pid > 4) {
            if self.refused.contains_key(&process.pid) {
                continue;
            }
            // Windows gives the numbers of ended programs to new ones
            let known = self.seen.remove(&process.pid).filter(|seen| process.elapsed_s <= 0.0 || now - process.elapsed_s < seen.since + 4.0);
            let mut seen = match known {
                Some(seen) => seen,
                None => {
                    let Some(traffic) = limit::Traffic::of(process.pid) else {
                        self.refused.insert(process.pid, now + 60.0);
                        continue;
                    };
                    // of a program that has only just started everything is new
                    let just_started = process.elapsed_s > 0.0 && process.elapsed_s < 4.0;
                    let (received, sent) = traffic.totals().filter(|_| !just_started).unwrap_or_default();
                    Seen { traffic, since: now, before: NetBytes { sent, received } }
                }
            };
            let Some((received, sent)) = seen.traffic.totals() else {
                continue;
            };
            let bytes = NetBytes { sent: sent.saturating_sub(seen.before.sent), received: received.saturating_sub(seen.before.received) };
            seen.before = NetBytes { sent, received };
            present.insert(process.pid, seen);
            if let Some(span) = span.filter(|_| bytes.total() > 0) {
                moved.push((process, bytes, span));
            }
        }
        // the views on ended programs are closed here
        self.seen = present;
        let mut store = store();
        if !self.refused.keys().all(|pid| store.refused.contains(pid)) || store.refused.len() != self.refused.len() {
            store.refused = self.refused.keys().copied().collect();
        }
        if !moved.is_empty() {
            let inside = store.inside_only(links);
            for (process, bytes, span) in moved.into_iter().filter(|(p, ..)| !inside.contains(&p.pid)) {
                store.counted(process.pid, &process.name, bytes, now, span);
            }
        }
        !self.seen.is_empty()
    }
}

/// Windows tells the traffic of this program only to an administrator.
pub fn refused(pid: u32) -> bool {
    store().refused.contains(&pid)
}

/// What to call a program, also when it ended before Pulse learned its name.
pub fn shown_name(pid: u32, name: &str) -> String {
    match (pid, name) {
        (0 | 4, _) => "System".to_owned(),
        (_, "") => format!("Ended program (PID {pid})"),
        _ => name.to_owned(),
    }
}

/// Seconds on the clock that stamps the transfers.
#[cfg(windows)]
pub fn clock() -> f64 {
    let mut ticks = 0i64;
    unsafe {
        windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut ticks);
    }
    seconds(ticks)
}

/// The performance counter's value as seconds of [`clock`].
#[cfg(windows)]
pub fn seconds(ticks: i64) -> f64 {
    static PER_SECOND: OnceLock<f64> = OnceLock::new();
    let per_second = PER_SECOND.get_or_init(|| {
        let mut frequency = 0i64;
        unsafe {
            windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut frequency);
        }
        frequency.max(1) as f64
    });
    ticks as f64 / per_second
}

#[cfg(not(windows))]
pub fn clock() -> f64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(ip: &str, port: u16) -> Endpoint {
        Endpoint { ip: ip.parse().unwrap(), port, tcp: true }
    }

    fn running(pid: u32, name: &str, elapsed_s: f64) -> ProcSample {
        ProcSample { pid, name: name.to_owned(), elapsed_s, ..Default::default() }
    }

    #[test]
    fn seconds_are_counted_exactly() {
        let mut past = Past::default();
        for second in [100, 101, 102, 110, 110, 111, 105] {
            past.mark(second);
        }
        assert_eq!(past.active(111, 12), 6);
        assert_eq!(past.active(111, 2), 2);
        assert_eq!(past.active(109, 10), 4);
        assert_eq!(past.active(120, 9), 0);
        assert_eq!(past.bursts(111, 12), 3);
        // far ahead: nothing old is left
        past.mark(1000);
        assert_eq!(past.active(1000, 120), 1);
        past.mark(800);
        assert_eq!(past.active(1000, 128), 1);
    }

    #[test]
    fn nonstop_upload_is_seen_as_such() {
        let mut store = Store::default();
        for step in 0..400 {
            store.add(7, true, 1000, Some(end("8.8.8.8", 443)), 1000.0 + step as f64 * 0.5);
        }
        let talker = store.flows[&7].talker(7, 1200.4);
        assert_eq!(talker.bytes.sent, 400_000);
        assert!(talker.up_pct > 99.0, "{}", talker.up_pct);
        assert!(talker.sending_s.unwrap() > 195.0);
        assert_eq!(talker.down_pct, 0.0);
        assert_eq!(talker.receiving_s, None);
        assert_eq!(talker.every_s, None);
        // silent for a while: the stretch is over
        assert_eq!(store.flows[&7].talker(7, 1220.0).sending_s, None);
    }

    #[test]
    fn regular_signal_has_a_rhythm() {
        let mut store = Store::default();
        for signal in 0..10 {
            let at = 500.0 + signal as f64 * 30.0;
            store.add(9, true, 200, None, at);
            store.add(9, true, 200, None, at + 0.3);
            store.add(9, false, 90, None, at + 0.4);
        }
        let talker = store.flows[&9].talker(9, 775.0);
        assert!((talker.every_s.unwrap() - 30.0).abs() < 0.01);
        assert!(talker.unsteady.unwrap() < 0.01);
        assert!((talker.bursts_per_min - 2.0).abs() < 0.01, "{}", talker.bursts_per_min);
        assert!(talker.up_pct < 5.0);
        // no signal for much longer than usual: no rhythm any more
        assert_eq!(store.flows[&9].talker(9, 900.0).every_s, None);
    }

    #[test]
    fn what_has_moved_is_handed_over_once() {
        let mut store = Store::default();
        let (a, b) = (end("8.8.8.8", 443), end("1.1.1.1", 443));
        store.add(7, true, 100, Some(a), 10.0);
        store.moved = Some(HashMap::new());
        store.add(7, true, 1000, Some(a), 11.0);
        store.add(7, false, 50, Some(a), 13.0);
        store.add(7, true, 5, Some(b), 12.0);
        store.add(7, true, 5, None, 12.0);
        let moved = store.moved.as_mut().map(std::mem::take).unwrap();
        assert_eq!(moved.len(), 2);
        assert_eq!(moved[&(7, a)], Moved { bytes: NetBytes { sent: 1000, received: 50 }, first: 11.0, last: 13.0 });
        assert!(store.moved.as_ref().is_some_and(HashMap::is_empty));
        // the sums since the start know nothing of it
        assert_eq!(store.flows[&7].bytes.sent, 1110);
    }

    #[test]
    fn counted_traffic_keeps_its_rhythm() {
        let mut store = Store::default();
        let bytes = |sent, received| NetBytes { sent, received };
        for second in 1..=100 {
            store.counted(7, "backup", bytes(5000, 0), 1000.0 + second as f64 * 1.01, 1.01);
        }
        let backup = store.flows[&7].talker(7, 1101.2);
        assert_eq!((backup.name.as_str(), backup.bytes.sent), ("backup", 500_000));
        assert!(backup.up_pct > 98.0, "{}", backup.up_pct);
        assert!((backup.sending_s.unwrap() - 101.0).abs() < 1.5, "{:?}", backup.sending_s);
        assert_eq!((backup.receiving_s, backup.every_s), (None, None));

        // a short signal every ten seconds, the seconds between without any traffic
        for signal in 1..=8 {
            store.counted(9, "signal", bytes(200, 90), 1000.3 + signal as f64 * 10.0, 1.0);
        }
        let signal = store.flows[&9].talker(9, 1082.0);
        assert!((signal.every_s.unwrap() - 10.0).abs() < 0.01, "{:?}", signal.every_s);
        assert!(signal.unsteady.unwrap() < 0.01);
        assert!(signal.up_pct < 15.0, "{}", signal.up_pct);
    }

    #[test]
    fn programs_that_stay_inside_this_pc_are_found() {
        let store = Store { own: vec!["192.168.0.102".parse().unwrap()], ..Default::default() };
        let link = |pid, tcp, local: &str, remote: Option<&str>| ConnSample {
            pid,
            tcp,
            local: local.parse().unwrap(),
            local_port: 1,
            remote: remote.map(|ip| ip.parse().unwrap()),
            remote_port: 2,
            state: String::new(),
            established: true,
        };
        let links = [
            link(1, true, "127.0.0.1", Some("127.0.0.1")),
            link(1, true, "0.0.0.0", None),
            link(2, true, "127.0.0.1", Some("127.0.0.1")),
            link(2, true, "192.168.0.102", Some("142.250.1.1")),
            link(3, true, "192.168.0.102", Some("192.168.0.102")),
            // an open port for anybody
            link(3, false, "0.0.0.0", None),
            link(4, true, "0.0.0.0", None),
        ];
        assert_eq!(store.inside_only(&links), HashSet::from([1]));
    }

    /// Which programs Windows tells the traffic of, and what one reading costs.
    #[test]
    #[ignore = "reads this PC"]
    fn live_counters() {
        let started = std::time::Instant::now();
        let mut rows = Vec::new();
        for row in crate::sources::win::process_table(&mut Vec::new()) {
            rows.push(ProcSample { pid: row.pid, name: row.name, elapsed_s: 100.0, ..Default::default() });
        }
        println!("{} programs listed in {:?}", rows.len(), started.elapsed());
        let links = crate::sources::net::connections();
        let mut counters = Counters::default();
        let mut meter = Meter::default();
        for round in 0..6 {
            let started = std::time::Instant::now();
            let works = counters.read(&rows, &links);
            let took = started.elapsed();
            let apps = meter.read(6);
            println!("round {round}: works {works}, {} readable, {} refused, {took:?}", counters.seen.len(), counters.refused.len());
            for app in apps {
                println!("    {:>6} {:<28} down {:>10.0} B/s, up {:>10.0} B/s", app.pid, app.name, app.down_bps, app.up_bps);
            }
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
    }

    #[test]
    fn the_other_computer_is_found_in_both_directions() {
        let store = Store { own: vec!["192.168.0.102".parse().unwrap()], ..Default::default() };
        let (own, other) = (end("192.168.0.102", 50000), end("142.250.1.1", 443));
        // Windows names this PC as the source of received transfers too
        assert_eq!(store.other_end(true, own, other), Some(other));
        assert_eq!(store.other_end(false, own, other), Some(other));
        assert_eq!(store.other_end(false, other, own), Some(other));
        assert_eq!(store.other_end(false, own, own), None);
        assert_eq!(store.other_end(true, end("127.0.0.1", 1), end("127.0.0.1", 2)), None);
        assert_eq!(store.other_end(true, end("0.0.0.0", 5353), other), Some(other));
        // neither address is known: by direction
        let stranger = end("10.9.9.9", 7);
        assert_eq!(store.other_end(true, stranger, other), Some(other));
        assert_eq!(store.other_end(false, stranger, other), Some(stranger));
    }

    #[test]
    fn ended_and_replaced_programs_are_told_apart() {
        let mut store = Store::default();
        assert!(store.add(20, true, 10, None, 100.0));
        assert!(!store.add(20, true, 10, None, 101.0));
        store.add(30, true, 10, None, 100.0);
        store.tidy(&[running(20, "alpha", 50.0)], 110.0);
        assert_eq!(store.flows[&20].name, "alpha");
        assert!(store.flows[&30].talker(30, 111.0).ended);
        // the number 20 now belongs to a program that started long after the first transfer
        store.tidy(&[running(20, "beta", 5.0)], 300.0);
        assert!(!store.flows.contains_key(&20));
        assert!(store.flows.contains_key(&30));
        store.tidy(&[running(20, "beta", 500.0)], 800.0);
        assert!(!store.flows.contains_key(&30));
    }

    #[test]
    fn rates_come_from_the_time_between_two_readings() {
        let mut store = Store::default();
        let mut meter = Meter::default();
        store.add(5, true, 1_000_000, None, 10.0);
        meter.step(&store, 10.0, 12);
        assert!(meter.apps.is_empty());
        store.add(5, true, 4000, None, 10.5);
        store.add(6, false, 9000, None, 11.0);
        meter.step(&store, 10.4, 12);
        assert!(meter.apps.is_empty());
        meter.step(&store, 12.0, 12);
        assert_eq!(meter.apps.len(), 2);
        assert_eq!((meter.apps[0].pid, meter.apps[0].down_bps), (6, 4500.0));
        assert_eq!((meter.apps[1].pid, meter.apps[1].up_bps), (5, 2000.0));
    }
}
