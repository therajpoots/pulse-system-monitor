//! Where the programs of this PC send data: every program with the places it talked to, how much went there
//! and when, whether anybody was at the PC, and which files of the user it has read. How much each program
//! has used, Windows tells itself, also of the past (`datause`), but never where to. That is written down
//! here, in a small text file for each day next to the settings. It stays on this PC.
//!
//! Of browsers only the company is kept, never the website: private windows shall stay private.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::alerts::{self, Entry, Level};
use crate::datause::{self, spoken, Amount};
use crate::engine::Services;
use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::sources::flows::{self, Endpoint};
use crate::sources::{datause as system, etw, front, nets, reads, sleep, win};
use crate::{owners, privacy, when};

const DAY_S: f64 = 86_400.0;
/// Between two looks at what has moved.
const EVERY_S: f64 = 5.0;
const SAVE_EVERY_S: f64 = 120.0;
/// So many places and files of one program are kept for a day. What goes beyond is only added up.
const PLACES: usize = 300;
const FILES: usize = 500;

/// What was sent and received in each hour of a day.
pub type Hours = [Amount; 24];

/// Another computer a program has talked to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// The name the program looked up, or the one the address gives itself. Of a browser the company.
    pub host: String,
    /// The program itself asked for this name.
    pub asked: bool,
    /// The address it had last; none for the places of a browser and for the many small ones together.
    pub ip: Option<IpAddr>,
    pub port: u16,
    pub tcp: bool,
    pub amount: Amount,
    /// First and last time, in unix seconds.
    pub first: f64,
    pub last: f64,
    /// Seconds for which it was seen connected: without administrator rights this is all Windows tells.
    pub open_s: f32,
}

impl Place {
    pub fn add(&mut self, other: &Place) {
        self.amount += other.amount;
        self.first = if self.first > 0.0 { self.first.min(other.first) } else { other.first };
        if other.last >= self.last {
            self.last = other.last;
            self.port = other.port;
            self.tcp = other.tcp;
            self.ip = other.ip.or(self.ip);
        }
        self.open_s += other.open_s;
        self.asked |= other.asked;
        if self.host.is_empty() {
            self.host.clone_from(&other.host);
        }
    }

    /// The same place gets the same key on every day.
    pub fn key(&self) -> String {
        match self.ip {
            Some(ip) if !self.asked => ip.to_string(),
            _ => self.host.clone(),
        }
    }
}

/// Everything that found no line of its own.
pub const OTHERS: &str = "(smaller ones)";

/// What was read of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Read {
    pub bytes: u64,
    pub last: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub file: String,
    pub hours: Hours,
    pub places: BTreeMap<String, Place>,
    pub reads: BTreeMap<String, Read>,
    /// Files beyond the ones that are listed.
    pub more: Read,
}

impl Program {
    pub fn total(&self) -> Amount {
        self.hours.iter().copied().sum()
    }

    fn visit(&mut self, key: String, place: Place) {
        let full = self.places.len() >= PLACES && !self.places.contains_key(&key);
        let (key, place) = if full { (OTHERS.to_owned(), Place { host: OTHERS.to_owned(), ip: None, ..place }) } else { (key, place) };
        self.places.entry(key).or_default().add(&place);
    }

    fn read(&mut self, file: &str, bytes: u64, at: f64) {
        let full = self.reads.len() >= FILES && !self.reads.contains_key(file);
        let known = if full { &mut self.more } else { self.reads.entry(file.to_owned()).or_default() };
        known.bytes += bytes;
        known.last = known.last.max(at);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    /// Days since 1970, in the time of this place.
    pub number: i64,
    /// Seconds of each hour in which Pulse looked, and in which somebody used the mouse or the keyboard.
    pub watched: [f32; 24],
    pub touched: [f32; 24],
    /// By the family of the program, which is the same for all its versions.
    pub programs: BTreeMap<String, Program>,
}

fn clean(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

fn hours_text(hours: &Hours) -> String {
    hours.iter().map(|hour| format!("{},{}", hour.down, hour.up)).collect::<Vec<_>>().join(";")
}

fn read_hours(text: &str) -> Hours {
    let mut hours = Hours::default();
    for (hour, text) in hours.iter_mut().zip(text.split(';')) {
        if let Some((down, up)) = text.split_once(',') {
            *hour = Amount { down: down.parse().unwrap_or(0), up: up.parse().unwrap_or(0) };
        }
    }
    hours
}

impl Day {
    fn new(number: i64) -> Day {
        Day { number, ..Day::default() }
    }

    fn program(&mut self, file: &str) -> &mut Program {
        let program = self.programs.entry(datause::family(file)).or_default();
        if program.file != file {
            program.file = file.to_owned();
        }
        program
    }

    fn text(&self) -> String {
        let seconds = |hours: &[f32; 24]| hours.iter().map(|s| format!("{s:.0}")).collect::<Vec<_>>().join(",");
        let mut out = format!("hours\t{}\t{}\n", seconds(&self.watched), seconds(&self.touched));
        for program in self.programs.values() {
            out += &format!("program\t{}\t{}\n", clean(&program.file), hours_text(&program.hours));
            for place in program.places.values() {
                let ip = place.ip.map(|ip| ip.to_string()).unwrap_or_default();
                let (how, wire) = (if place.asked { "asked" } else { "" }, if place.tcp { "tcp" } else { "udp" });
                let Place { amount, first, last, open_s, port, .. } = place;
                out += &format!("place\t{}\t{how}\t{ip}\t{port}\t{wire}\t{}\t{}\t{first:.0}\t{last:.0}\t{open_s:.0}\n", clean(&place.host), amount.down, amount.up);
            }
            for (file, read) in &program.reads {
                out += &format!("file\t{}\t{:.0}\t{}\n", read.bytes, read.last, clean(file));
            }
            if program.more.bytes > 0 {
                out += &format!("files\t{}\t{:.0}\n", program.more.bytes, program.more.last);
            }
        }
        out
    }

    fn parse(number: i64, text: &str) -> Day {
        let mut day = Day::new(number);
        let mut last = String::new();
        let seconds = |text: &str| {
            let mut hours = [0.0; 24];
            hours.iter_mut().zip(text.split(',')).for_each(|(hour, text)| *hour = text.parse().unwrap_or(0.0));
            hours
        };
        for line in text.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts[..] {
                ["hours", watched, touched] => (day.watched, day.touched) = (seconds(watched), seconds(touched)),
                ["program", file, hours] => {
                    last = datause::family(file);
                    day.programs.insert(last.clone(), Program { file: file.to_owned(), hours: read_hours(hours), ..Program::default() });
                }
                ["place", host, how, ip, port, wire, down, up, first, end, open] => {
                    let Some(program) = day.programs.get_mut(&last) else { continue };
                    let place = Place {
                        host: host.to_owned(),
                        asked: how == "asked",
                        ip: ip.parse().ok(),
                        port: port.parse().unwrap_or(0),
                        tcp: wire == "tcp",
                        amount: Amount { down: down.parse().unwrap_or(0), up: up.parse().unwrap_or(0) },
                        first: first.parse().unwrap_or(0.0),
                        last: end.parse().unwrap_or(0.0),
                        open_s: open.parse().unwrap_or(0.0),
                    };
                    program.places.insert(place.key(), place);
                }
                ["file", bytes, at, file] => {
                    if let Some(program) = day.programs.get_mut(&last) {
                        program.reads.insert(file.to_owned(), Read { bytes: bytes.parse().unwrap_or(0), last: at.parse().unwrap_or(0.0) });
                    }
                }
                ["files", bytes, at] => {
                    if let Some(program) = day.programs.get_mut(&last) {
                        program.more = Read { bytes: bytes.parse().unwrap_or(0), last: at.parse().unwrap_or(0.0) };
                    }
                }
                _ => {}
            }
        }
        day
    }

    /// The name an address gives itself is found out in the background: whoever was seen only once gets it here.
    fn name_places(&mut self) {
        for place in self.programs.values_mut().flat_map(|program| program.places.values_mut()).filter(|place| place.host.is_empty()) {
            if let Some(name) = place.ip.and_then(nets::host_name) {
                place.host = name;
            }
        }
    }

    /// Whether anybody was at the PC in an hour; none when Pulse did not look.
    pub fn somebody(&self, hour: usize) -> Option<bool> {
        /// Pulse has to look for five minutes, and a hand on the mouse for a few seconds is enough.
        const LOOKED: f32 = 300.0;
        (self.watched[hour] >= LOOKED || self.touched[hour] > 0.0).then_some(self.touched[hour] > 0.0)
    }
}

// ---- the files ---------------------------------------------------------------------------------------

fn folder() -> PathBuf {
    crate::settings::data_dir().join("trail")
}

fn name_of(number: i64) -> String {
    when::date(number as f64 * DAY_S, 0)
}

fn file(number: i64) -> PathBuf {
    folder().join(format!("{}.txt", name_of(number)))
}

pub fn read_day(number: i64) -> Option<Day> {
    std::fs::read_to_string(file(number)).ok().map(|text| Day::parse(number, &text))
}

/// First beside it, so that a power cut never leaves half a file.
fn write(path: &PathBuf, text: &str) {
    let new = path.with_extension("new");
    if std::fs::create_dir_all(folder()).is_ok() && std::fs::write(&new, text).is_ok() {
        let _ = std::fs::rename(&new, path);
    }
}

fn write_day(day: &Day) {
    if day.watched.iter().any(|seconds| *seconds > 0.0) {
        write(&file(day.number), &day.text());
    }
}

/// Takes away the days that are older than wanted.
fn tidy(today: i64, keep: i64) {
    for entry in std::fs::read_dir(folder()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let day = name.trim_start_matches("hours-").split('.').next().and_then(when::parse_utc).map(|t| when::day_number(t, 0));
        if day.is_some_and(|day| today - day > keep) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ---- what is known now -------------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub today: Day,
    /// Goes up with every look that has found something, and with every day that was read.
    pub version: u64,
    /// Windows tells the ends of every transfer (administrator rights), and which files are read.
    pub exact: bool,
    pub files: bool,
    begun: bool,
    /// Hours that Windows tells of the past: how many days are read, and how many there are.
    pub reading: Option<(usize, usize)>,
    busy: bool,
}

impl State {
    /// The hours of a day are being read from Windows at this moment.
    pub fn reads(&self) -> bool {
        self.busy
    }
}

pub fn hub() -> MutexGuard<'static, State> {
    static HUB: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    HUB.get_or_init(Mutex::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Writes down what is only in the memory.
pub fn save_now() {
    let today = {
        let state = hub();
        state.begun.then(|| state.today.clone())
    };
    if let Some(day) = today {
        write_day(&day);
    }
}

/// Forgets everything that was written down.
pub fn delete_all() {
    let _ = std::fs::remove_dir_all(folder());
    let mut state = hub();
    state.today = Day::new(state.today.number);
    state.version += 1;
}

/// Bytes that a program has to send while nobody is there before Pulse says something.
const MUCH: u64 = 500_000_000;
/// Nobody has touched the PC for so long: nobody is there.
const AWAY_S: f64 = 300.0;

/// On the thread of the sampler, after every reading.
#[derive(Default)]
pub struct Keeper {
    begun: bool,
    looked: f64,
    saved: f64,
    /// Since when nobody has touched the PC, and what each program has sent since then.
    away: Option<f64>,
    sent: HashMap<String, u64>,
    /// Programs somebody was told about, with the day.
    told: HashMap<String, i64>,
    /// Looks in a row without a report of the transfers, although there should be one.
    blind: u32,
    waiting: Waiting,
    /// Paths that are known to be files.
    real: HashSet<Arc<str>>,
    files: etw::Files,
}

/// What has no program yet: the report of its start comes in another stream and may be late.
#[derive(Default)]
struct Waiting {
    moved: Vec<(u32, Endpoint, flows::Moved)>,
    read: Vec<(u32, Arc<str>, u64)>,
}

/// A transfer and a file that was read, both with the file of their program.
type Transfer = (String, u32, Endpoint, flows::Moved);
type Reading = (String, Arc<str>, u64);

/// Folders are read, too, and many programs only try whether a file is there at all.
fn is_a_file(path: &str, bytes: u64) -> bool {
    match std::fs::metadata(path) {
        Ok(about) => !about.is_dir(),
        // it may be gone by now
        Err(_) => bytes > 0,
    }
}

impl Keeper {
    /// Puts the file of its program to everything that was reported. What has none waits for one round, and
    /// then stands there without a name: nothing is left out.
    fn with_programs(&mut self, moved: Vec<(u32, Endpoint, flows::Moved)>, read: Vec<(u32, Arc<str>, u64)>) -> (Vec<Transfer>, Vec<Reading>) {
        let before = std::mem::take(&mut self.waiting);
        let mut transfers: Vec<Transfer> = before.moved.into_iter().map(|(pid, end, moved)| (file_of(pid).unwrap_or_default(), pid, end, moved)).collect();
        for (pid, end, moved) in moved {
            match file_of(pid) {
                Some(file) => transfers.push((file, pid, end, moved)),
                None => self.waiting.moved.push((pid, end, moved)),
            }
        }
        let mut readings: Vec<Reading> = before.read.into_iter().map(|(pid, path, bytes)| (file_of(pid).unwrap_or_default(), path, bytes)).collect();
        for (pid, path, bytes) in read {
            match file_of(pid) {
                Some(file) => readings.push((file, path, bytes)),
                None => self.waiting.read.push((pid, path, bytes)),
            }
        }
        /// So many paths are looked at in one round: a training opens thousands.
        const MOST: usize = 400;
        let mut looked = 0;
        if self.real.len() > 20_000 {
            self.real.clear();
        }
        readings.retain(|(file, path, bytes)| {
            if reads::is_own(file, path) {
                return false;
            }
            if self.real.contains(path) {
                return true;
            }
            if looked >= MOST {
                return *bytes > 0;
            }
            looked += 1;
            let real = is_a_file(path, *bytes);
            if real {
                self.real.insert(Arc::clone(path));
            }
            real
        });
        (transfers, readings)
    }

    pub fn tick(&mut self, services: &'static Services, snap: &Snapshot, set: &UserSettings) {
        if !set.trail_on {
            if self.begun {
                save_now();
                flows::keep_moved(false);
                hub().begun = false;
                *self = Keeper::default();
            }
            return;
        }
        let now = snap.t_unix;
        let number = when::day_number(now, services.utc_offset);
        if !self.begun {
            self.begun = true;
            flows::keep_moved(true);
            let mut state = hub();
            state.today = read_day(number).unwrap_or(Day::new(number));
            state.begun = true;
            state.version += 1;
            drop(state);
            tidy(number, set.trail_days as i64);
        }
        let passed = now - self.looked;
        if (0.0..EVERY_S).contains(&passed) {
            return;
        }
        self.looked = now;
        // a longer gap is a PC that slept
        let passed = if (0.0..30.0).contains(&passed) { passed as f32 } else { 0.0 };
        if hub().today.number != number {
            let old = std::mem::replace(&mut hub().today, Day::new(number));
            write_day(&old);
            tidy(number, set.trail_days as i64);
        }
        self.tend(set);

        let untouched = sleep::untouched_seconds();
        if untouched < AWAY_S {
            self.away = None;
            self.sent.clear();
        } else {
            self.away.get_or_insert(now - untouched);
        }
        let (moved, read) = self.with_programs(flows::take_moved(), reads::take());
        // the report begins a few seconds after Pulse does; until then nothing is made up
        self.blind = if snap.net_ends_available || !etw::is_elevated() { 0 } else { self.blind + 1 };
        let links = if snap.net_ends_available || (1..12).contains(&self.blind) { Vec::new() } else { links(snap) };
        let hour = ((now + services.utc_offset as f64).rem_euclid(DAY_S) / 3600.0) as usize % 24;
        let clock = flows::clock();
        let mut state = hub();
        state.exact = snap.net_ends_available;
        state.files = self.files.running();
        let today = &mut state.today;
        today.watched[hour] += passed;
        if untouched < 60.0 {
            today.touched[hour] += passed;
        }
        let something = !(moved.is_empty() && read.is_empty() && links.is_empty());
        for (file, pid, end, moved) in moved {
            let amount = Amount { down: moved.bytes.received, up: moved.bytes.sent };
            let at = |t: f64| now - (clock - t).max(0.0);
            let place = Place { amount, first: at(moved.first), last: at(moved.last), ..place_of(pid, &file, end) };
            if self.away.is_some() {
                *self.sent.entry(file.clone()).or_default() += amount.up;
            }
            let program = today.program(&file);
            program.hours[hour] += amount;
            program.visit(place.key(), place);
        }
        for (file, path, bytes) in read {
            today.program(&file).read(&path, bytes, now);
        }
        for (pid, end) in links {
            let Some(file) = file_of(pid) else { continue };
            let place = Place { first: now, last: now, open_s: passed, ..place_of(pid, &file, end) };
            today.program(&file).visit(place.key(), place);
        }
        if something {
            state.version += 1;
        }
        drop(state);
        self.warn(services, set, now, number);
        if (now - self.saved).abs() > SAVE_EVERY_S {
            self.saved = now;
            hub().today.name_places();
            save_now();
        }
    }

    /// The reports about files, as long as they are wanted and allowed.
    fn tend(&mut self, set: &UserSettings) {
        let wanted = set.trail_files && etw::is_elevated();
        if wanted && !self.files.wanted() {
            reads::begin();
        }
        self.files.tend(wanted);
    }

    /// Tells of a program that sends a lot while nobody is at the PC, once a day.
    fn warn(&mut self, services: &Services, set: &UserSettings, now: f64, today: i64) {
        let Some(since) = self.away else { return };
        let much: Vec<(String, u64)> = self.sent.iter().filter(|(file, sent)| **sent >= MUCH && self.told.get(*file) != Some(&today)).map(|(file, sent)| (file.clone(), *sent)).collect();
        for (file, sent) in much {
            self.told.insert(file.clone(), today);
            let (name, _) = datause::name_of(&file);
            let to = {
                let state = hub();
                let places = state.today.programs.get(&datause::family(&file)).map(|program| &program.places);
                let most = places.and_then(|places| places.values().max_by_key(|place| place.amount.up));
                most.map(|place| if place.host.is_empty() { place.ip.map(|ip| ip.to_string()).unwrap_or_default() } else { place.host.clone() }).unwrap_or_default()
            };
            let begun = when::time(since, services.utc_offset);
            let mut text = format!("{} went out since {begun}, and nobody has touched the PC since then.", spoken(sent));
            if !to.is_empty() {
                text += &format!(" Most of it went to {to}.");
            }
            let entry = Entry { t: now, rule: "sent_away".to_owned(), level: Level::Warn, title: format!("{name} sends a lot while nobody is here"), text, told: !privacy::is_known(set, &file) };
            alerts::push(&services.alerts, set, services.persist, entry);
        }
    }
}

/// The file of a process; "System" for the core of Windows, none when it is gone and nobody saw it start.
fn file_of(pid: u32) -> Option<String> {
    if pid <= 4 {
        return Some("System".to_owned());
    }
    flows::file_of(pid).or_else(|| win::process_image_name(pid)).filter(|file| !file.is_empty())
}

/// Open connections with other computers, read here because the widget alone needs none.
fn links(snap: &Snapshot) -> Vec<(u32, Endpoint)> {
    let read;
    let all = if snap.connections.is_empty() {
        read = crate::sources::net::connections();
        &read
    } else {
        &snap.connections
    };
    let own: Vec<IpAddr> = snap.adapters.iter().flat_map(|adapter| adapter.addresses.iter().copied()).collect();
    let mut found: Vec<(u32, Endpoint)> = all
        .iter()
        .filter(|link| link.established && link.pid != 0)
        .filter_map(|link| Some((link.pid, Endpoint { ip: link.remote?.to_canonical(), port: link.remote_port, tcp: link.tcp })))
        .filter(|(_, end)| !end.ip.is_loopback() && !own.contains(&end.ip))
        .collect();
    // two connections of a program to the same place do not make the time go faster
    found.sort_by_key(|(pid, end)| (*pid, end.ip, end.port));
    found.dedup_by_key(|(pid, end)| (*pid, end.ip));
    found
}

/// A message for all computers of a network.
pub fn for_everybody(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_multicast() || v4.is_broadcast() || v4.octets()[3] == 255 && v4.is_private(),
        IpAddr::V6(v6) => v6.is_multicast(),
    }
}

fn place_of(pid: u32, file: &str, end: Endpoint) -> Place {
    let place = Place { port: end.port, tcp: end.tcp, ip: Some(end.ip), ..Place::default() };
    if for_everybody(&end.ip) {
        return Place { host: "everybody in your network".to_owned(), asked: true, ..place };
    }
    if nets::is_local(&end.ip) {
        return place;
    }
    if front::is_browser(file) {
        return Place { host: owners::of(&end.ip).unwrap_or("other websites").to_owned(), asked: true, ip: None, ..place };
    }
    match nets::asked_name(pid, &end.ip) {
        Some(host) => Place { host, asked: true, ..place },
        None => Place { host: nets::host_name(end.ip).unwrap_or_default(), ..place },
    }
}

// ---- the hours of the past, from Windows ----------------------------------------------------------------

/// What every program has used in each hour of a day, as Windows has written it down.
#[derive(Clone, Debug, Default)]
pub struct Told {
    /// It was read when the day was over.
    pub over: bool,
    pub read_at: f64,
    pub programs: Vec<(String, Hours)>,
}

fn told_file(number: i64) -> PathBuf {
    folder().join(format!("hours-{}.txt", name_of(number)))
}

impl Told {
    fn text(&self) -> String {
        let head = format!("read\t{:.0}\t{}\n", self.read_at, self.over as u8);
        self.programs.iter().fold(head, |text, (id, hours)| text + &format!("{}\t{}\n", hours_text(hours), clean(id)))
    }

    fn parse(text: &str) -> Told {
        let mut told = Told::default();
        for line in text.lines() {
            if let Some((at, over)) = line.strip_prefix("read\t").and_then(|rest| rest.split_once('\t')) {
                (told.read_at, told.over) = (at.parse().unwrap_or(0.0), over == "1");
            } else if let Some((hours, id)) = line.split_once('\t') {
                told.programs.push((id.to_owned(), read_hours(hours)));
            }
        }
        told
    }

    fn put(&mut self, hour: usize, programs: Vec<(String, Amount)>) {
        for (id, amount) in programs {
            match self.programs.iter_mut().find(|(known, _)| *known == id) {
                Some((_, hours)) => hours[hour] += amount,
                None => {
                    let mut hours = Hours::default();
                    hours[hour] = amount;
                    self.programs.push((id, hours));
                }
            }
        }
    }
}

pub fn read_told(number: i64) -> Option<Told> {
    std::fs::read_to_string(told_file(number)).ok().map(|text| Told::parse(&text))
}

/// When the page was drawn last, in seconds since the start of the PC.
static WATCHED: AtomicU64 = AtomicU64::new(0);

/// The page is on the screen: the hours of so many days back are read from the record of Windows, one after
/// the other, the latest first. Each question takes it a third of a second.
pub fn watched(days: i64, utc_offset: i64) {
    WATCHED.store(win::uptime_seconds() as u64, Ordering::Relaxed);
    let mut state = hub();
    if state.busy || !state.begun {
        return;
    }
    let now = when::now();
    let today = when::day_number(now, utc_offset);
    let days = days.min(system::DAYS_KEPT - 1);
    let missing: Vec<i64> = (today - days + 1..=today).rev().filter(|number| wanted(*number, today, now)).collect();
    if missing.is_empty() {
        return;
    }
    state.busy = true;
    state.reading = (missing.len() > 1).then_some((0, missing.len()));
    drop(state);
    let begun = std::thread::Builder::new().name("hours of the past".to_owned()).stack_size(512 << 10).spawn(move || {
        read_past(&missing, today, utc_offset);
        let mut state = hub();
        state.busy = false;
        state.reading = None;
        state.version += 1;
    });
    if begun.is_err() {
        hub().busy = false;
    }
}

fn is_watched() -> bool {
    (win::uptime_seconds() as u64).saturating_sub(WATCHED.load(Ordering::Relaxed)) < 10
}

/// Old days are read once. Today is read again after ten minutes, and a day that was not over then, too.
fn wanted(number: i64, today: i64, now: f64) -> bool {
    /// Only the first line of the file is needed for this.
    fn head(number: i64) -> Option<(f64, bool)> {
        use std::io::BufRead;
        let mut line = String::new();
        std::io::BufReader::new(std::fs::File::open(told_file(number)).ok()?).read_line(&mut line).ok()?;
        let (at, over) = line.trim_end().strip_prefix("read\t")?.split_once('\t')?;
        Some((at.parse().ok()?, over == "1"))
    }
    match head(number) {
        None => true,
        Some((read_at, _)) if number == today => now - read_at > 600.0,
        Some((_, over)) => !over,
    }
}

fn read_past(missing: &[i64], today: i64, utc_offset: i64) {
    let Ok(sources) = system::sources() else { return };
    for (done, number) in missing.iter().enumerate() {
        let day = if *number == today { Some(datause::hub().today.clone()) } else { datause::read_day(*number) };
        let now = when::now();
        let midnight = *number as f64 * DAY_S - utc_offset as f64;
        let mut told = Told { over: *number < today, read_at: now, programs: Vec::new() };
        for hour in 0..24 {
            let from = midnight + hour as f64 * 3600.0;
            for source in &sources {
                let used = day.as_ref().and_then(|day| day.networks.get(&source.network.name)).map(|used| used.hours[hour].sum()).unwrap_or(0);
                if used == 0 || from >= now {
                    continue;
                }
                if !is_watched() {
                    return;
                }
                told.put(hour, source.programs(from, (from + 3600.0).min(now)).unwrap_or_default());
                // no hurry: nobody should notice this
                std::thread::sleep(Duration::from_millis(40));
            }
        }
        write(&told_file(*number), &told.text());
        let mut state = hub();
        state.reading = (missing.len() > 1).then_some((done + 1, missing.len()));
        state.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(host: &str, ip: &str, asked: bool, up: u64) -> Place {
        Place { host: host.to_owned(), asked, ip: ip.parse().ok(), port: 443, tcp: true, amount: Amount { down: 10, up }, first: 100.0, last: 200.0, open_s: 3.0 }
    }

    #[test]
    fn a_day_survives_its_file() {
        let mut day = Day::new(20_818);
        (day.watched[7], day.touched[7]) = (3600.0, 12.0);
        let program = day.program(r"C:\Users\Ada\AppData\Local\App\app-1.2.3\App.exe");
        program.hours[7] = Amount { down: 5, up: 900 };
        for place in [place("api.example.com", "93.184.216.34", true, 800), place("", "2606:4700::1111", false, 90), place("Cloudflare", "", true, 10)] {
            program.visit(place.key(), place);
        }
        program.read(r"E:\Photos\a b.jpg", 4096, 150.0);
        program.more = Read { bytes: 7, last: 151.0 };
        let read = Day::parse(20_818, &day.text());
        assert_eq!(read, day);
        // the next version of the program is the same one
        day.program(r"C:\Users\Ada\AppData\Local\App\app-1.2.4\App.exe").hours[8] = Amount { down: 0, up: 1 };
        assert_eq!((day.programs.len(), day.programs.values().next().unwrap().total().up), (1, 901));
        assert!(Day::parse(1, "place\tx\nfile\t1\nnonsense\nprogram").programs.is_empty());
    }

    #[test]
    fn whoever_is_late_waits_for_one_round() {
        // no process has this number
        const NOBODY: u32 = u32::MAX - 5;
        let file: Arc<str> = std::env::current_exe().unwrap().to_string_lossy().into();
        let folder: Arc<str> = std::env::temp_dir().to_string_lossy().trim_end_matches('\\').into();
        let mut keeper = Keeper::default();
        let (_, first) = keeper.with_programs(Vec::new(), vec![(NOBODY, Arc::clone(&file), 10)]);
        assert!(first.is_empty() && keeper.waiting.read.len() == 1);
        // now its start was reported, and somebody else has read a folder and looked for a file that is not there
        flows::set_file(NOBODY, r"C:\Tools\late.exe".to_owned());
        let nowhere: Arc<str> = r"C:\nowhere\a.txt".into();
        let (_, second) = keeper.with_programs(Vec::new(), vec![(NOBODY, folder, 4096), (NOBODY, Arc::clone(&nowhere), 0), (NOBODY, Arc::clone(&nowhere), 5)]);
        assert_eq!(second, [(r"C:\Tools\late.exe".to_owned(), file, 10), (r"C:\Tools\late.exe".to_owned(), nowhere, 5)]);
        // somebody nobody knows is not hidden
        keeper.with_programs(Vec::new(), vec![(NOBODY - 1, r"C:\nowhere\b.txt".into(), 7)]);
        assert_eq!(keeper.with_programs(Vec::new(), Vec::new()).1, [(String::new(), r"C:\nowhere\b.txt".into(), 7)]);
    }

    #[test]
    fn places_find_together() {
        let mut program = Program::default();
        let first = place("api.example.com", "1.2.3.4", true, 100);
        program.visit(first.key(), first);
        let later = Place { first: 300.0, last: 400.0, ..place("api.example.com", "1.2.3.5", true, 50) };
        program.visit(later.key(), later);
        let known = &program.places["api.example.com"];
        assert_eq!((known.amount.up, known.first, known.last, known.ip), (150, 100.0, 400.0, "1.2.3.5".parse().ok()));
        // an address that nobody has asked for keeps its line when its name is found out
        let bare = place("", "9.9.9.9", false, 1);
        program.visit(bare.key(), bare);
        let named = place("dns9.example.net", "9.9.9.9", false, 1);
        program.visit(named.key(), named);
        assert_eq!((program.places.len(), program.places["9.9.9.9"].host.as_str()), (2, "dns9.example.net"));
        for n in 0..400u32 {
            let one = place("", &format!("10.0.{}.{}", n / 250, n % 250 + 1), false, 1);
            program.visit(one.key(), one);
        }
        assert_eq!(program.places.len(), PLACES + 1);
        assert_eq!(program.places.values().map(|place| place.amount.up).sum::<u64>(), 152 + 400);
    }

    #[test]
    fn who_was_there() {
        let mut day = Day::new(1);
        (day.watched[3], day.watched[4], day.touched[4]) = (3600.0, 3600.0, 5.0);
        day.watched[5] = 20.0;
        assert_eq!([2, 3, 4, 5].map(|hour| day.somebody(hour)), [None, Some(false), Some(true), None]);
    }

    #[test]
    fn hours_of_the_past_survive_their_file() {
        let mut told = Told { over: true, read_at: 1000.0, programs: Vec::new() };
        told.put(5, vec![(r"C:\a b\c.exe".to_owned(), Amount { down: 1, up: 2 })]);
        told.put(5, vec![(r"C:\a b\c.exe".to_owned(), Amount { down: 1, up: 2 })]);
        told.put(6, vec![("System".to_owned(), Amount { down: 3, up: 4 })]);
        let read = Told::parse(&told.text());
        assert_eq!((read.programs, read.over, read.read_at), (told.programs, true, 1000.0));
        assert_eq!(read_hours("1,2;3,4")[1], Amount { down: 3, up: 4 });
    }

    #[test]
    fn a_browser_tells_the_company_only() {
        let end = |ip: &str| Endpoint { ip: ip.parse().unwrap(), port: 443, tcp: true };
        let place = place_of(0, r"C:\Program Files\Google\Chrome\Application\chrome.exe", end("140.82.112.3"));
        assert_eq!((place.host.as_str(), place.ip, place.key().as_str()), ("GitHub", None, "GitHub"));
        let near = place_of(0, r"C:\App\app.exe", end("192.168.1.20"));
        assert_eq!((near.host.as_str(), near.key().as_str()), ("", "192.168.1.20"));
        let all = place_of(0, r"C:\App\app.exe", end("239.255.255.250"));
        assert_eq!(all.key(), place_of(0, "", end("192.168.1.255")).key());
    }
}
