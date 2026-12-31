//! How much data this PC has used: down and up, by the hour, in every network and by every program.
//!
//! Windows keeps such a record itself and tells it, also for the two months before Pulse was there. Where the
//! system has none (Linux), Pulse counts with the counters of the adapters. Every day becomes a small text
//! file next to the settings, so the numbers reach back as far as Pulse has been on this PC. They stay there.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::alerts::{self, Entry, Level};
use crate::engine::Services;
use crate::settings::UserSettings;
use crate::snapshot::{NetSample, Snapshot};
use crate::sources::datause as system;
use crate::when;

const DAY_S: f64 = 86_400.0;
/// Between two looks into the record of Windows: while the page is open, and else.
const WATCHED_S: u64 = 60;
const UNWATCHED_S: u64 = 900;

/// Bytes that came down and went up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Amount {
    pub down: u64,
    pub up: u64,
}

impl Amount {
    pub fn sum(self) -> u64 {
        self.down + self.up
    }

    fn at_least(self, other: Amount) -> Amount {
        Amount { down: self.down.max(other.down), up: self.up.max(other.up) }
    }
}

impl std::ops::AddAssign for Amount {
    fn add_assign(&mut self, other: Amount) {
        self.down += other.down;
        self.up += other.up;
    }
}

impl std::iter::Sum for Amount {
    fn sum<I: Iterator<Item = Amount>>(all: I) -> Amount {
        let mut sum = Amount::default();
        all.for_each(|one| sum += one);
        sum
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Wifi,
    Cable,
    Mobile,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Wifi => "wifi",
            Kind::Cable => "cable",
            Kind::Mobile => "mobile",
        }
    }

    fn from_word(word: &str) -> Kind {
        [Kind::Cable, Kind::Mobile].into_iter().find(|kind| kind.word() == word).unwrap_or_default()
    }

    pub fn words(self) -> &'static str {
        match self {
            Kind::Wifi => "Wi-Fi",
            Kind::Cable => "Cable",
            Kind::Mobile => "Mobile data",
        }
    }
}

/// A network this PC knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    /// Windows was told that it costs or ends somewhere ("metered connection").
    pub limited: bool,
    /// The number of its adapter.
    pub adapter: u128,
}

/// What went through one network on one day.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Used {
    pub kind: Kind,
    pub hours: [Amount; 24],
    /// The programs by their files, the busiest first. Empty where the system does not tell.
    pub programs: Vec<(String, Amount)>,
}

impl Used {
    pub fn total(&self) -> Amount {
        self.hours.iter().copied().sum()
    }

    fn add(&mut self, other: Used) {
        self.hours.iter_mut().zip(other.hours).for_each(|(sum, more)| *sum += more);
        for (id, amount) in other.programs {
            match self.programs.iter_mut().find(|(known, _)| *known == id) {
                Some((_, sum)) => *sum += amount,
                None => self.programs.push((id, amount)),
            }
        }
        self.programs.sort_by_key(|(_, amount)| std::cmp::Reverse(amount.sum()));
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    /// Days since 1970, in the time of this place.
    pub number: i64,
    pub networks: BTreeMap<String, Used>,
}

impl Day {
    pub fn new(number: i64) -> Day {
        Day { number, ..Day::default() }
    }

    /// Of one network, or of all.
    pub fn of<'a>(&'a self, only: Option<&'a str>) -> impl Iterator<Item = (&'a String, &'a Used)> {
        self.networks.iter().filter(move |(name, _)| only.is_none_or(|only| only == name.as_str()))
    }

    pub fn past(&self, over: bool) -> Past {
        Past { over, networks: self.networks.iter().map(|(name, used)| (name.clone(), (used.kind, used.total()))).collect() }
    }

    pub fn text(&self) -> String {
        /// Less than this in a whole day is not worth a line.
        const WORTH: u64 = 4096;
        let mut out = String::new();
        for (name, used) in &self.networks {
            let hours: Vec<String> = used.hours.iter().map(|hour| format!("{},{}", hour.down, hour.up)).collect();
            out += &format!("network\t{}\t{name}\t{}\n", used.kind.word(), hours.join(";"));
            for (id, amount) in used.programs.iter().filter(|(_, amount)| amount.sum() >= WORTH) {
                out += &format!("program\t{}\t{}\t{id}\n", amount.down, amount.up);
            }
        }
        out
    }

    fn parse(number: i64, text: &str) -> Day {
        let mut day = Day::new(number);
        let mut last = String::new();
        for line in text.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts[..] {
                ["network", kind, name, hours] => {
                    let mut used = Used { kind: Kind::from_word(kind), ..Used::default() };
                    for (hour, text) in used.hours.iter_mut().zip(hours.split(';')) {
                        if let Some((down, up)) = text.split_once(',') {
                            *hour = Amount { down: down.parse().unwrap_or(0), up: up.parse().unwrap_or(0) };
                        }
                    }
                    last = name.to_owned();
                    day.networks.insert(last.clone(), used);
                }
                ["program", down, up, id] => {
                    if let Some(used) = day.networks.get_mut(&last) {
                        used.programs.push((id.to_owned(), Amount { down: down.parse().unwrap_or(0), up: up.parse().unwrap_or(0) }));
                    }
                }
                _ => {}
            }
        }
        day
    }
}

/// A day in short: what every network carried.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Past {
    /// It was read when it was over, so nothing will change any more.
    pub over: bool,
    pub networks: BTreeMap<String, (Kind, Amount)>,
}

impl Past {
    pub fn total(&self, only: Option<&str>) -> Amount {
        self.networks.iter().filter(|(name, _)| only.is_none_or(|only| only == name.as_str())).map(|(_, (_, amount))| *amount).sum()
    }
}

// ---- the files --------------------------------------------------------------------------------

fn folder() -> PathBuf {
    crate::settings::data_dir().join("data-use")
}

fn file(number: i64) -> PathBuf {
    folder().join(format!("{}.txt", when::date(number as f64 * DAY_S, 0)))
}

fn index_file() -> PathBuf {
    folder().join("days.txt")
}

pub fn read_day(number: i64) -> Option<Day> {
    std::fs::read_to_string(file(number)).ok().map(|text| Day::parse(number, &text))
}

/// First beside it, so that a power cut never leaves half a file.
fn write(path: PathBuf, text: &str) {
    let new = path.with_extension("new");
    if std::fs::create_dir_all(folder()).is_ok() && std::fs::write(&new, text).is_ok() {
        let _ = std::fs::rename(&new, &path);
    }
}

fn write_day(day: &Day) {
    if !day.networks.is_empty() {
        write(file(day.number), &day.text());
    }
}

fn index_text(days: &BTreeMap<i64, Past>) -> String {
    let mut out = String::new();
    for (number, past) in days {
        let date = when::date(*number as f64 * DAY_S, 0);
        if past.networks.is_empty() {
            out += &format!("{date}\t{}\n", past.over as u8);
        }
        for (name, (kind, amount)) in &past.networks {
            out += &format!("{date}\t{}\t{}\t{}\t{}\t{name}\n", past.over as u8, kind.word(), amount.down, amount.up);
        }
    }
    out
}

fn read_index(text: &str) -> BTreeMap<i64, Past> {
    let mut days: BTreeMap<i64, Past> = BTreeMap::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let (Some(t), Some(over)) = (parts.first().and_then(|date| when::parse_utc(date)), parts.get(1)) else { continue };
        let past = days.entry(when::day_number(t, 0)).or_default();
        past.over = *over == "1";
        if let [_, _, kind, down, up, name] = parts[..] {
            past.networks.insert(name.to_owned(), (Kind::from_word(kind), Amount { down: down.parse().unwrap_or(0), up: up.parse().unwrap_or(0) }));
        }
    }
    days
}

/// The days there are files of. Without the list of days it is made again from them.
fn load_index() -> BTreeMap<i64, Past> {
    if let Ok(text) = std::fs::read_to_string(index_file()) {
        return read_index(&text);
    }
    let names = std::fs::read_dir(folder()).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok());
    let numbers = names.filter_map(|name| Some(when::day_number(when::parse_utc(name.strip_suffix(".txt")?)?, 0)));
    numbers.filter_map(|number| Some((number, read_day(number)?.past(false)))).collect()
}

// ---- what is known ----------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    /// Changes whenever something was read, also of today.
    pub version: u64,
    /// Changes with every older day that was read.
    pub past: u64,
    pub networks: Vec<Network>,
    /// The days before today.
    pub days: BTreeMap<i64, Past>,
    /// As the system told it last, with everything since then.
    pub today: Day,
    /// How many of the old days are read, and how many there are.
    pub reading: Option<(usize, usize)>,
    /// Pulse counts by itself: the system keeps no record.
    pub own: bool,
    /// The system tells the networks but not the programs.
    pub silent: bool,
    /// When the record was read last.
    pub looked: f64,
    begun: bool,
    asked: bool,
}

static HUB: (Mutex<State>, Condvar) = (Mutex::new(State::new()), Condvar::new());
/// When the page was drawn last, in seconds since the start of the PC.
static WATCHED: AtomicU64 = AtomicU64::new(0);

impl State {
    const fn new() -> State {
        State {
            version: 0,
            past: 0,
            networks: Vec::new(),
            days: BTreeMap::new(),
            today: Day { number: 0, networks: BTreeMap::new() },
            reading: None,
            own: false,
            silent: false,
            looked: 0.0,
            begun: false,
            asked: false,
        }
    }

    fn past_changed(&mut self) {
        self.version += 1;
        self.past += 1;
    }

    /// The first day there is something of.
    pub fn oldest(&self) -> Option<i64> {
        self.days.iter().find(|(_, past)| past.total(None).sum() > 0).map(|(number, _)| *number).or((!self.today.networks.is_empty()).then_some(self.today.number))
    }

    /// Everything from one day up to and with another.
    pub fn between(&self, first: i64, last: i64, counts: &dyn Fn(&str) -> bool) -> Amount {
        if first > last {
            return Amount::default();
        }
        let past = self.days.range(first..=last).filter(|(number, _)| **number != self.today.number).flat_map(|(_, past)| &past.networks);
        let mut sum: Amount = past.filter(|(name, _)| counts(name)).map(|(_, (_, amount))| *amount).sum();
        if (first..=last).contains(&self.today.number) {
            sum += self.today.networks.iter().filter(|(name, _)| counts(name)).map(|(_, used)| used.total()).sum();
        }
        sum
    }

    /// Adds what an adapter has carried.
    fn count(&mut self, name: &str, kind: Kind, hour: usize, moved: Amount) {
        let used = self.today.networks.entry(name.to_owned()).or_insert_with(|| Used { kind, ..Used::default() });
        used.hours[hour.min(23)] += moved;
    }

    /// Takes over what Windows told about today. Its last minutes come late, so there the own count stays
    /// when it is higher.
    fn take_today(&mut self, mut told: Day, hour: usize) {
        for (name, had) in std::mem::take(&mut self.today.networks) {
            match told.networks.get_mut(&name) {
                Some(used) => {
                    for late in hour.saturating_sub(1)..=hour.min(23) {
                        used.hours[late] = used.hours[late].at_least(had.hours[late]);
                    }
                }
                // joined a moment ago, or not asked for this time
                None => {
                    told.networks.insert(name, had);
                }
            }
        }
        self.today = told;
        self.version += 1;
    }
}

pub fn hub() -> MutexGuard<'static, State> {
    HUB.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The page is on the screen: the numbers are renewed every minute.
pub fn watched() {
    let now = crate::sources::win::uptime_seconds() as u64;
    let before = WATCHED.swap(now, Ordering::Relaxed);
    if now.saturating_sub(before) > 2 * WATCHED_S {
        look_again();
    }
}

fn is_watched() -> bool {
    let now = crate::sources::win::uptime_seconds() as u64;
    let last = WATCHED.load(Ordering::Relaxed);
    last > 0 && now.saturating_sub(last) < 10
}

/// Wakes the reader, for example because the PC is in another network now.
fn look_again() {
    hub().asked = true;
    HUB.1.notify_all();
}

/// Forgets every day. What Windows knows itself stays with Windows and is read again only from today on.
pub fn delete_all(today: i64) {
    let _ = std::fs::remove_dir_all(folder());
    let mut state = hub();
    let first = today - system::DAYS_KEPT;
    state.days = (first..today).map(|number| (number, Past { over: true, ..Past::default() })).collect();
    state.past_changed();
    write(index_file(), &index_text(&state.days));
}

/// Writes down what is only in the memory.
pub fn save_now() {
    let state = hub();
    if state.begun {
        write_day(&state.today);
    }
}

// ---- reading the record of Windows ------------------------------------------------------------

fn follow(services: &'static Services) {
    /// Right after the start of the PC the service behind it may not be ready yet.
    const PATIENCE: Duration = Duration::from_secs(60);
    const AGAIN_S: u64 = 20;
    let mut failing: Option<Instant> = None;
    loop {
        match if crate::engine::settings().data_on { look(services) } else { Ok(()) } {
            Ok(()) => failing = None,
            Err(why) => {
                let since = *failing.get_or_insert_with(Instant::now);
                if since.elapsed() >= PATIENCE {
                    log::info!("no record of the data used: {why}");
                    let mut state = hub();
                    state.own = true;
                    state.reading = None;
                    return;
                }
            }
        }
        let patience = Duration::from_secs(if failing.is_some() { AGAIN_S } else if is_watched() { WATCHED_S } else { UNWATCHED_S });
        let mut state = hub();
        if !state.asked {
            state = HUB.1.wait_timeout(state, patience).map(|(state, _)| state).unwrap_or_else(|poisoned| poisoned.into_inner().0);
        }
        state.asked = false;
    }
}

/// Today again, and every older day that is not known yet.
fn look(services: &Services) -> Result<(), String> {
    let offset = services.utc_offset;
    let sources = system::sources()?;
    if sources.is_empty() {
        return Err("it lists no network".to_owned());
    }
    let now = when::now();
    let today = when::day_number(now, offset);
    let midnight = |number: i64| number as f64 * DAY_S - offset as f64;
    hub().networks = sources.iter().map(|source| source.network.clone()).collect();

    // the others have not moved since they were left
    let fresh = now - hub().looked < UNWATCHED_S as f64;
    let mut told = Day::new(today);
    let (mut answers, mut asked, mut told_hours) = (Vec::new(), 0, 0);
    for source in sources.iter().filter(|source| !fresh || source.network.connected) {
        let hours = source.hours(midnight(today), now);
        asked += 1;
        told_hours += usize::from(hours.is_some());
        let hours = hours.unwrap_or_default();
        if hours.iter().any(|hour| hour.sum() > 0) {
            let programs = source.programs(midnight(today), now);
            answers.push(programs.is_some());
            add(&mut told, source, &hours, programs.unwrap_or_default());
        }
    }
    // a Windows for servers lists its networks and has counted none of them
    if asked > 0 && told_hours == 0 {
        return Err("it tells no hours".to_owned());
    }
    let written = {
        let mut state = hub();
        state.looked = now;
        if !answers.is_empty() {
            state.silent = !answers.contains(&true);
        }
        // at midnight the keeper turns the page first
        if state.today.number == today {
            state.take_today(told, ((now + offset as f64).rem_euclid(DAY_S) / 3600.0) as usize);
        }
        state.today.clone()
    };
    write_day(&written);

    let missing: Vec<i64> = {
        let state = hub();
        (today - system::DAYS_KEPT + 1..today).rev().filter(|number| !state.days.get(number).is_some_and(|past| past.over)).collect()
    };
    let Some(first) = missing.last().copied() else { return Ok(()) };
    // all hours of a network are one question, so the sums are there within seconds
    let hours: Vec<Vec<Amount>> = sources.iter().map(|source| source.hours(midnight(first), midnight(today)).unwrap_or_default()).collect();
    let of_day = |i: usize, number: i64| hours[i].chunks(24).nth((number - first) as usize).filter(|day| day.iter().any(|hour| hour.sum() > 0));
    let mut days: Vec<Day> = missing
        .iter()
        .map(|number| {
            let mut day = Day::new(*number);
            for (i, source) in sources.iter().enumerate() {
                if let Some(hours) = of_day(i, *number) {
                    add(&mut day, source, hours, Vec::new());
                }
            }
            day
        })
        .collect();
    {
        let mut state = hub();
        for day in &days {
            // a day that Windows has forgotten may stand in a file of ours
            if !day.networks.is_empty() {
                state.days.insert(day.number, day.past(false));
            }
        }
        state.past_changed();
    }
    // the programs are a question for every day and network
    for (done, day) in days.iter_mut().enumerate() {
        hub().reading = Some((done, missing.len()));
        for (i, source) in sources.iter().enumerate() {
            if of_day(i, day.number).is_some() {
                let programs = source.programs(midnight(day.number), midnight(day.number) + DAY_S).unwrap_or_default();
                add(day, source, &[], programs);
            }
        }
        write_day(day);
        let mut state = hub();
        if day.networks.is_empty() {
            state.days.entry(day.number).or_default().over = true;
        } else {
            state.days.insert(day.number, day.past(true));
        }
        state.past_changed();
        if done % 5 == 4 || done + 1 == missing.len() {
            write(index_file(), &index_text(&state.days));
        }
        drop(state);
        // no hurry: nobody should notice this
        std::thread::sleep(Duration::from_millis(30));
    }
    hub().reading = None;
    Ok(())
}

fn add(day: &mut Day, source: &system::Source, hours: &[Amount], programs: Vec<(String, Amount)>) {
    let mut used = Used { kind: source.network.kind, programs, ..Used::default() };
    used.hours.iter_mut().zip(hours).for_each(|(hour, amount)| *hour = *amount);
    day.networks.entry(source.network.name.clone()).or_insert_with(|| Used { kind: used.kind, ..Used::default() }).add(used);
}

// ---- counting ---------------------------------------------------------------------------------

/// On the thread of the sampler, once per reading.
#[derive(Default)]
pub struct Keeper {
    begun: bool,
    /// The counters of the adapters at the last reading, and at the first one, with its time.
    before: HashMap<u64, Amount>,
    first: HashMap<u64, Amount>,
    began: f64,
    /// The Wi-Fi it was in.
    wifi: String,
    saved: f64,
    asked_plan: f64,
    /// The limit as it was at the last look.
    plan: Option<Wanted>,
    /// The own count has caught up with the time while Pulse was closed.
    caught_up: bool,
}

/// Everything about the limit that somebody can set.
type Wanted = (f32, String, i64, Vec<String>, bool);

/// What a counter has moved; one that is lower than before has begun again.
fn since(now: u64, before: u64) -> u64 {
    if now >= before { now - before } else { now }
}

impl Keeper {
    pub fn tick(&mut self, services: &'static Services, snap: &Snapshot, set: &UserSettings) {
        const SAVE_EVERY_S: f64 = 60.0;
        const PLAN_EVERY_S: f64 = 10.0;
        if !set.data_on {
            self.before.clear();
            return;
        }
        let (now, offset) = (snap.t_unix, services.utc_offset);
        let number = when::day_number(now, offset);
        if !self.begun {
            self.begun = true;
            self.began = now;
            let days = load_index();
            let mut state = hub();
            state.days = days;
            state.today = read_day(number).unwrap_or(Day::new(number));
            state.own = !system::KNOWS_THE_PAST;
            state.begun = true;
            if samples::wanted() {
                samples::fill(&mut state, number, when::civil(now, offset).hour as usize);
            }
            state.past_changed();
            let own = state.own || samples::wanted();
            drop(state);
            tidy(number, set.data_days as i64);
            if !own {
                let _ = std::thread::Builder::new().name("data use".to_owned()).stack_size(512 << 10).spawn(move || follow(services));
            }
        }
        let mut state = hub();
        if state.today.number != number {
            // the day is over; Windows is asked once more what it was
            let old = std::mem::replace(&mut state.today, Day::new(number));
            write_day(&old);
            let own = state.own;
            state.days.insert(old.number, old.past(own));
            state.past_changed();
            write(index_file(), &index_text(&state.days));
            state.asked = true;
            HUB.1.notify_all();
        }
        let wifi = snap.wifi.as_ref().map(|wifi| wifi.ssid.clone()).unwrap_or_default();
        if wifi != self.wifi {
            self.wifi = wifi;
            state.asked = true;
            HUB.1.notify_all();
        }
        if state.own && !self.caught_up {
            self.caught_up = true;
            // what came since the first reading is counted already
            let until = if self.first.is_empty() { now } else { self.began };
            catch_up(&mut state, snap, &self.first, until, offset);
        }
        let hour = ((now + offset as f64).rem_euclid(DAY_S) / 3600.0) as usize;
        for net in &snap.nets {
            let counted = Amount { down: net.rx_total, up: net.tx_total };
            self.first.entry(net.luid).or_insert(counted);
            let Some(before) = self.before.insert(net.luid, counted) else { continue };
            let moved = Amount { down: since(counted.down, before.down), up: since(counted.up, before.up) };
            if moved.sum() == 0 {
                continue;
            }
            if let Some((name, kind)) = network_of(&state, net, snap) {
                state.count(&name, kind, hour, moved);
            }
        }
        if state.own && now - self.saved >= SAVE_EVERY_S {
            self.saved = now;
            write_day(&state.today);
            write(counters_file(), &counters_text(&snap.nets, now));
        }
        if now - self.asked_plan >= PLAN_EVERY_S {
            self.asked_plan = now;
            let plan = Plan::of(set, &state, number);
            drop(state);
            let wanted: Wanted = (set.data_plan_gb, set.data_plan_every.clone(), set.data_plan_from, set.data_plan_nets.clone(), set.data_plan_down);
            let changed = self.plan.as_ref().is_some_and(|before| *before != wanted);
            self.plan = Some(wanted);
            if let Some(plan) = plan {
                warn(services, set, now, &plan, changed);
            }
        }
    }
}

/// The network an adapter is in. While Windows keeps the record only its names count, else it can also be the
/// name of the Wi-Fi or of the adapter.
fn network_of(state: &State, net: &NetSample, snap: &Snapshot) -> Option<(String, Kind)> {
    let known = state.networks.iter().find(|network| network.connected && network.adapter == net.guid && net.guid != 0);
    if known.is_some() || !state.own {
        return known.map(|network| (network.name.clone(), network.kind));
    }
    let adapter = snap.adapters.iter().find(|adapter| adapter.description == net.name || adapter.name == net.name);
    let wireless = snap.wifi.as_ref().filter(|wifi| !wifi.ssid.is_empty() && (wifi.interface == net.name || adapter.is_some_and(|a| a.name == wifi.interface || a.kind.to_lowercase().contains("wi-fi"))));
    if let Some(wifi) = wireless {
        return Some((wifi.ssid.clone(), Kind::Wifi));
    }
    let name = adapter.map(|a| a.name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| net.name.clone());
    let kind = if name.starts_with("ww") || name.starts_with("usb") { Kind::Mobile } else { Kind::Cable };
    Some((name.replace(['\t', '\n'], " "), kind))
}

fn tidy(today: i64, keep: i64) {
    let mut state = hub();
    let old: Vec<i64> = state.days.range(..today - keep).map(|(number, _)| *number).collect();
    if old.is_empty() {
        return;
    }
    for number in old {
        let _ = std::fs::remove_file(file(number));
        state.days.remove(&number);
    }
    write(index_file(), &index_text(&state.days));
}

// ---- the time while Pulse was closed, where nobody else counts ----------------------------------

fn counters_file() -> PathBuf {
    folder().join("counters.txt")
}

/// The time and the time of the start of the PC, then a line for every adapter.
fn counters_text(nets: &[NetSample], now: f64) -> String {
    let head = format!("{now:.0}\t{:.0}\n", now - crate::sources::win::uptime_seconds());
    nets.iter().fold(head, |text, net| text + &format!("{}\t{}\t{}\n", net.name.replace('\t', " "), net.rx_total, net.tx_total))
}

/// What the adapters have carried since they were read last, or since the PC was started. How much it was is
/// certain, at which hour is not: it is spread evenly. `first`: the counters from which on it is counted.
fn catch_up(state: &mut State, snap: &Snapshot, first: &HashMap<u64, Amount>, now: f64, offset: i64) {
    let started = now - crate::sources::win::uptime_seconds();
    let text = std::fs::read_to_string(counters_file()).unwrap_or_default();
    let mut lines = text.lines();
    let head = lines.next().and_then(|line| line.split_once('\t')).and_then(|(at, boot)| Some((at.parse::<f64>().ok()?, boot.parse::<f64>().ok()?)));
    let same_start = head.filter(|(_, boot)| (boot - started).abs() < 90.0);
    let known: HashMap<&str, Amount> = match same_start {
        Some(_) => lines
            .filter_map(|line| {
                let parts: Vec<&str> = line.split('\t').collect();
                let [name, down, up] = parts[..] else { return None };
                Some((name, Amount { down: down.parse().ok()?, up: up.parse().ok()? }))
            })
            .collect(),
        None => HashMap::new(),
    };
    let from = same_start.map_or(started, |(at, _)| at).min(now);
    for net in &snap.nets {
        let before = known.get(net.name.as_str()).copied().unwrap_or_default();
        let until = first.get(&net.luid).copied().unwrap_or(Amount { down: net.rx_total, up: net.tx_total });
        let moved = Amount { down: since(until.down, before.down), up: since(until.up, before.up) };
        let Some((name, kind)) = network_of(state, net, snap).filter(|_| moved.sum() > 0) else { continue };
        let mut older: BTreeMap<i64, Used> = BTreeMap::new();
        for (number, hour, part) in spread(moved, from, now, offset) {
            if number == state.today.number {
                state.count(&name, kind, hour, part);
            } else {
                older.entry(number).or_insert_with(|| Used { kind, ..Used::default() }).hours[hour] += part;
            }
        }
        for (number, used) in older {
            let mut day = read_day(number).unwrap_or(Day::new(number));
            day.networks.entry(name.clone()).or_insert_with(|| Used { kind, ..Used::default() }).add(used);
            write_day(&day);
            state.days.insert(number, day.past(true));
        }
    }
    state.past_changed();
}

/// Shares an amount out to the hours between two times: (day, hour, part).
fn spread(amount: Amount, from: f64, until: f64, offset: i64) -> Vec<(i64, usize, Amount)> {
    let (first, last) = (from + offset as f64, (until + offset as f64).max(from + offset as f64 + 1.0));
    let mut parts = Vec::new();
    let (mut at, mut left) = (first, amount);
    while at < last {
        let end = ((at / 3600.0).floor() * 3600.0 + 3600.0).min(last);
        let share = (end - at) / (last - at);
        let part = if end >= last { left } else { Amount { down: (left.down as f64 * share) as u64, up: (left.up as f64 * share) as u64 } };
        left = Amount { down: left.down - part.down, up: left.up - part.up };
        parts.push(((at / DAY_S).floor() as i64, (at.rem_euclid(DAY_S) / 3600.0) as usize % 24, part));
        at = end;
    }
    parts
}

// ---- the limit of the user ----------------------------------------------------------------------

/// So much data for so long, as the providers sell it.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub size: u64,
    pub used: u64,
    /// The first day of the present period, and the first one of the next.
    pub first: i64,
    pub next: i64,
}

impl Plan {
    pub fn of(set: &UserSettings, state: &State, today: i64) -> Option<Plan> {
        if set.data_plan_gb <= 0.0 {
            return None;
        }
        let (first, next) = period(&set.data_plan_every, set.data_plan_from, today);
        let counts = |name: &str| set.data_plan_nets.is_empty() || set.data_plan_nets.iter().any(|net| net == name);
        let used = state.between(first, today, &counts);
        Some(Plan { size: (set.data_plan_gb as f64 * 1e9) as u64, used: if set.data_plan_down { used.down } else { used.sum() }, first, next })
    }

    pub fn share(&self) -> f32 {
        self.used as f32 / self.size.max(1) as f32
    }

    pub fn left(&self) -> u64 {
        self.size.saturating_sub(self.used)
    }

    /// When it is used up at the pace of this period so far, in days since 1970. None: not in this period.
    pub fn ends(&self, now_in_days: f64) -> Option<f64> {
        let gone = now_in_days - self.first as f64;
        if gone < 0.04 || self.used == 0 {
            return None;
        }
        let end = self.first as f64 + gone * self.size as f64 / self.used as f64;
        (end < self.next as f64).then_some(end)
    }
}

/// First day of the period that `today` is in, and of the next one. `from` is any day on which one began.
pub fn period(every: &str, from: i64, today: i64) -> (i64, i64) {
    let of_days = |length: i64| {
        let first = today - (today - from).rem_euclid(length);
        (first, first + length)
    };
    match every {
        "day" => (today, today + 1),
        "week" => of_days(7),
        "30days" => of_days(30),
        _ => {
            let begins = when::civil(from as f64 * DAY_S, 0).day;
            let now = when::civil(today as f64 * DAY_S, 0);
            let start = |year: i64, month: i64| {
                let (year, month) = (year + (month - 1).div_euclid(12), (month - 1).rem_euclid(12) as u32 + 1);
                let day_one = |year: i64, month: u32| when::day_number(when::unix(year, month, 1, 0.0, 0), 0);
                let next = if month == 12 { day_one(year + 1, 1) } else { day_one(year, month + 1) };
                // the 31st of a short month is its last day
                (day_one(year, month) + begins as i64 - 1).min(next - 1)
            };
            let this = start(now.year, now.month as i64);
            if this <= today { (this, start(now.year, now.month as i64 + 1)) } else { (start(now.year, now.month as i64 - 1), this) }
        }
    }
}

/// How far a limit is used: 0, 1 for most of it, 2 for all of it.
fn stage_of(plan: &Plan) -> i32 {
    const NEARLY: f32 = 0.8;
    match plan.share() {
        share if share >= 1.0 => 2,
        share if share >= NEARLY => 1,
        _ => 0,
    }
}

/// Tells once that most of the limit is used, and once that it is over. Whoever has just changed the limit
/// (`changed`) sees that on the page and needs no message about it.
fn warn(services: &Services, set: &UserSettings, now: f64, plan: &Plan, changed: bool) {
    let stage = stage_of(plan);
    let file = folder().join("told.txt");
    let told = std::fs::read_to_string(&file).unwrap_or_default();
    let before = told.trim().split_once('\t').filter(|(first, _)| first.parse() == Ok(plan.first)).and_then(|(_, stage)| stage.parse().ok()).unwrap_or(0);
    let known = if changed { before == stage } else { before >= stage };
    if known {
        return;
    }
    write(file, &format!("{}\t{stage}\n", plan.first));
    if changed {
        return;
    }
    let next = when::day(plan.next as f64 * DAY_S, 0);
    let (level, title, text) = if stage == 2 {
        (Level::Bad, "Your data is used up", format!("{} of {} are used. The next period begins on {next}.", spoken(plan.used), spoken(plan.size)))
    } else {
        (Level::Warn, "Most of your data is used", format!("{} of {} are used, {} are left until {next}.", spoken(plan.used), spoken(plan.size), spoken(plan.left())))
    };
    alerts::push(&services.alerts, set, services.persist, Entry { t: now, rule: "data_plan".to_owned(), level, title: title.to_owned(), text, told: true });
}

/// "640 MB", "3.21 GB", "62.4 GB", "1.32 TB": as the providers count, a gigabyte has a thousand megabytes.
pub fn spoken(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let decimals = match value {
        _ if unit < 3 => 0,
        v if v < 9.995 => 2,
        v if v < 99.95 => 1,
        _ => 0,
    };
    format!("{value:.decimals$} {}", UNITS[unit])
}

// ---- programs -----------------------------------------------------------------------------------

/// The same for every version of a program: many lie in a new folder after each update.
pub fn family(id: &str) -> String {
    let numbered = |text: &str| text.contains('.') && text.starts_with(|c: char| c.is_ascii_digit()) && text.chars().all(|c| c.is_ascii_digit() || c == '.');
    let part = |name: &str| {
        let bare = name.strip_prefix("app-").or_else(|| name.strip_prefix('v')).unwrap_or(name);
        if numbered(bare) {
            return "*".to_owned();
        }
        // an app of the Store: "Paint_1.2.3.0_x64__pzs8sxrjxfjjc"
        let pieces: Vec<&str> = name.split('_').map(|piece| if numbered(piece) { "*" } else { piece }).collect();
        pieces.join("_")
    };
    let (folders, file) = match id.rfind(['\\', '/']) {
        Some(at) => id.split_at(at),
        None => return id.to_lowercase(),
    };
    let folders: Vec<String> = folders.split(['\\', '/']).map(part).collect();
    (folders.join("\\") + file).to_lowercase()
}

/// "GamingServices" as "Gaming Services", the way Microsoft names its apps.
fn in_words(name: &str) -> String {
    let mut out = String::new();
    let mut before = ' ';
    for letter in name.chars() {
        if letter.is_uppercase() && before.is_lowercase() {
            out.push(' ');
        }
        out.push(letter);
        before = letter;
    }
    out
}

/// How a program is called when its file says nothing better, and what tells it from others of that name.
pub fn name_of(id: &str) -> (String, String) {
    if id.is_empty() {
        return (crate::words::here("Windows and others".to_owned()), String::new());
    }
    if !id.contains(['\\', '/']) {
        /// Behind the name of an app from the Store stands its publisher: Windows itself, and Microsoft.
        const WINDOWS: &str = "cw5n1h2txyewy";
        const MICROSOFT: &str = "8wekyb3d8bbwe";
        // a part of Windows: "System", "Mobile hotspot"
        let Some((name, publisher)) = id.rsplit_once('_') else { return (id.to_owned(), "part of Windows".to_owned()) };
        if name.eq_ignore_ascii_case("MicrosoftWindows.Client.CBS") {
            return ("Windows Feature Experience".to_owned(), "part of Windows".to_owned());
        }
        // "5319275A.WhatsAppDesktop_cv1g1gvanyjgm"
        let name = name.rsplit('.').next().unwrap_or(name);
        let short = name.strip_suffix("Desktop").filter(|short| short.len() > 3).unwrap_or(name);
        return match publisher {
            WINDOWS => (in_words(short), "part of Windows".to_owned()),
            MICROSOFT => (in_words(short), "Store".to_owned()),
            _ => (short.to_owned(), "Store".to_owned()),
        };
    }
    let parts: Vec<&str> = id.split(['\\', '/']).filter(|part| !part.is_empty()).collect();
    let file = parts.last().copied().unwrap_or(id);
    let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file);
    // the first folder that is not the same for everybody
    const COMMON: [&str; 13] = ["program files", "program files (x86)", "programdata", "windowsapps", "users", "appdata", "local", "roaming", "programs", "usr", "bin", "opt", "home"];
    let lower: Vec<String> = parts.iter().map(|part| part.to_lowercase()).collect();
    let folders = &parts[..parts.len().saturating_sub(1)];
    let person = lower.iter().position(|part| part == "users").map(|at| at + 1);
    let own = folders.iter().enumerate().find(|(at, part)| !part.ends_with(':') && Some(*at) != person && !COMMON.contains(&lower[*at].as_str()));
    let folder = own.map(|(_, part)| part.split('_').next().unwrap_or(part).to_owned()).unwrap_or_default();
    (stem.to_owned(), folder)
}

// ---- made-up weeks for the pictures in the guide ----------------------------------------------

/// A copy that only takes a picture counts nothing, unless `PULSE_SAMPLE_DATA` asks for it: `real` for the
/// days of this PC, anything else for those of nobody.
pub fn for_a_picture() -> bool {
    cfg!(feature = "samples") && std::env::var_os("PULSE_SAMPLE_DATA").is_some()
}

/// The same with the numbers of this PC.
pub fn for_a_real_picture() -> bool {
    cfg!(feature = "samples") && std::env::var("PULSE_SAMPLE_DATA").is_ok_and(|which| which == "real")
}

/// The days of nobody, written as files like the real ones. Windows is not asked.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    pub fn wanted() -> bool {
        std::env::var("PULSE_SAMPLE_DATA").is_ok_and(|which| which != "real")
    }

    /// Always the same number from 0 to 1 for the same day and thing.
    fn chance(day: i64, thing: u64) -> f64 {
        let mut x = (day as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ thing.wrapping_mul(0xD1B5_4A32_D192_ED03);
        x ^= x >> 31;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 29;
        (x % 100_000) as f64 / 100_000.0
    }

    const HOME: (&str, Kind) = ("Home", Kind::Wifi);
    const OFFICE: (&str, Kind) = ("Office", Kind::Cable);
    const PHONE: (&str, Kind) = ("Phone", Kind::Mobile);

    /// Program, gigabytes of a usual day at home, part that goes up, and how often it is used.
    const PROGRAMS: [(&str, f64, f64, f64); 9] = [
        (r"C:\Program Files\Google\Chrome\Application\chrome.exe", 1.9, 0.06, 1.0),
        (r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", 0.7, 0.08, 0.9),
        (r"C:\Program Files (x86)\Steam\steam.exe", 11.0, 0.01, 0.16),
        (r"C:\Program Files\Python312\python.exe", 5.2, 0.22, 0.45),
        (r"C:\Program Files\Microsoft OneDrive\OneDrive.exe", 0.5, 0.85, 0.8),
        (r"C:\Program Files\obs-studio\bin\64bit\obs64.exe", 1.6, 0.97, 0.14),
        (r"C:\Windows\System32\svchost.exe", 0.35, 0.05, 1.0),
        ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0", 0.12, 0.02, 0.85),
        ("", 0.04, 0.45, 1.0),
    ];

    fn made_up(number: i64, until_hour: usize) -> Day {
        let mut day = Day::new(number);
        let weekend = when::civil(number as f64 * DAY_S, 0).weekday >= 5;
        let busy = 0.45 + 1.1 * chance(number, 1) + if weekend { 0.5 } else { 0.0 };
        // a day that is not over yet is spent at home, whatever time it is
        let at_home = if until_hour < 24 { 0..24 } else if weekend { 9..24 } else { 17..24 };
        let places = [(HOME, 1.0, at_home), (OFFICE, if weekend || until_hour < 24 { 0.0 } else { 0.35 }, 8..17), (PHONE, if chance(number, 2) < 0.3 { 0.07 } else { 0.0 }, 12..20)];
        for (place, ((name, kind), part, hours)) in places.into_iter().enumerate() {
            let hours: Vec<usize> = hours.filter(|hour| *hour < until_hour).collect();
            if part == 0.0 || hours.is_empty() {
                continue;
            }
            let mut used = Used { kind, ..Used::default() };
            for (n, (id, gigabytes, up, often)) in PROGRAMS.into_iter().enumerate() {
                let salt = (place * 100 + n) as u64;
                if chance(number, salt + 10) > often || kind == Kind::Mobile && gigabytes > 2.0 {
                    continue;
                }
                let bytes = gigabytes * 1e9 * busy * part * (0.4 + 1.2 * chance(number, salt + 400));
                let weights: Vec<f64> = hours.iter().map(|hour| 0.1 + chance(number * 31 + *hour as i64, salt + 900).powi(2)).collect();
                let whole: f64 = weights.iter().sum::<f64>().max(0.1);
                let mut sum = Amount::default();
                for (hour, weight) in hours.iter().zip(&weights) {
                    let moved = bytes * weight / whole;
                    let part = Amount { down: (moved * (1.0 - up)) as u64, up: (moved * up) as u64 };
                    used.hours[*hour] += part;
                    sum += part;
                }
                used.programs.push((id.to_owned(), sum));
            }
            used.programs.sort_by_key(|(_, amount)| std::cmp::Reverse(amount.sum()));
            day.networks.insert(name.to_owned(), used);
        }
        day
    }

    pub fn fill(state: &mut State, today: i64, hour: usize) {
        state.days = (today - 330..today)
            .map(|number| {
                let day = made_up(number, 24);
                write_day(&day);
                (number, day.past(true))
            })
            .collect();
        state.today = made_up(today, hour.max(1));
        state.networks = [HOME, OFFICE, PHONE]
            .into_iter()
            .map(|(name, kind)| Network { name: name.to_owned(), kind, connected: name == "Home", limited: kind == Kind::Mobile, adapter: 0 })
            .collect();
    }
}

#[cfg(not(feature = "samples"))]
mod samples {
    pub fn wanted() -> bool {
        false
    }

    pub fn fill(_state: &mut super::State, _today: i64, _hour: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    fn amount(down: u64, up: u64) -> Amount {
        Amount { down: down * MB, up: up * MB }
    }

    fn day(number: i64, networks: &[(&str, Kind, usize, Amount)]) -> Day {
        let mut day = Day::new(number);
        for (name, kind, hour, amount) in networks {
            let used = day.networks.entry((*name).to_owned()).or_insert_with(|| Used { kind: *kind, ..Used::default() });
            used.hours[*hour] += *amount;
        }
        day
    }

    #[test]
    fn a_day_survives_its_file() {
        let mut one = day(20_000, &[("Home", Kind::Wifi, 9, amount(120, 8)), ("Home", Kind::Wifi, 23, amount(1, 0)), ("Phone of A", Kind::Mobile, 10, amount(3, 2))]);
        one.networks.get_mut("Home").unwrap().programs = vec![(r"C:\Program Files\A B\a.exe".to_owned(), amount(100, 5)), (String::new(), amount(20, 3))];
        assert_eq!(Day::parse(20_000, &one.text()), one);
        assert_eq!(Day::parse(20_000, "nonsense\nprogram\t1\t2\talone\n"), Day::new(20_000));

        let days: BTreeMap<i64, Past> = [(20_000, one.past(true)), (20_001, Past { over: true, ..Past::default() }), (20_002, one.past(false))].into();
        assert_eq!(read_index(&index_text(&days)), days);
        assert_eq!(days[&20_000].total(None), amount(124, 10));
        assert_eq!(days[&20_000].total(Some("Home")), amount(121, 8));
    }

    #[test]
    fn today_never_falls_back() {
        let mut state = State::new();
        state.today = day(100, &[("Home", Kind::Wifi, 8, amount(50, 5)), ("Home", Kind::Wifi, 14, amount(30, 3))]);
        // Windows knows the morning better, and the last minutes not yet
        state.take_today(day(100, &[("Home", Kind::Wifi, 8, amount(52, 5)), ("Home", Kind::Wifi, 14, amount(28, 4))]), 14);
        let hours = state.today.networks["Home"].hours;
        assert_eq!((hours[8], hours[14]), (amount(52, 5), amount(30, 4)));
        // a network that was only just joined
        state.count("Phone", Kind::Mobile, 14, amount(1, 1));
        assert_eq!(state.between(100, 100, &|_| true), amount(83, 10));
    }

    #[test]
    fn days_add_up_for_some_networks() {
        let mut state = State::new();
        state.days = [(98, day(98, &[("Home", Kind::Wifi, 1, amount(10, 1))]).past(true)), (99, day(99, &[("Phone", Kind::Mobile, 1, amount(5, 5))]).past(true))].into();
        state.today = day(100, &[("Phone", Kind::Mobile, 3, amount(2, 1))]);
        assert_eq!(state.between(90, 100, &|_| true), amount(17, 7));
        assert_eq!(state.between(99, 100, &|name| name == "Phone"), amount(7, 6));
        assert_eq!(state.between(98, 98, &|_| true), amount(10, 1));
        assert_eq!(state.between(101, 100, &|_| true), Amount::default());
        assert_eq!(state.oldest(), Some(98));
    }

    #[test]
    fn periods_of_a_plan() {
        let number = |text: &str| when::day_number(when::parse_utc(text).unwrap(), 0);
        let of = |every: &str, from: &str, today: &str| {
            let (first, next) = period(every, number(from), number(today));
            (when::date(first as f64 * DAY_S, 0), when::date(next as f64 * DAY_S, 0))
        };
        let expect = |first: &str, next: &str| (first.to_owned(), next.to_owned());
        assert_eq!(of("month", "2026-12-01", "2026-12-31"), expect("2026-12-01", "2027-01-01"));
        assert_eq!(of("month", "2026-10-15", "2026-12-31"), expect("2026-12-15", "2027-01-15"));
        assert_eq!(of("month", "2026-10-15", "2027-01-14"), expect("2026-12-15", "2027-01-15"));
        // the 31st of a month without one
        assert_eq!(of("month", "2026-10-31", "2027-02-28"), expect("2027-02-28", "2027-03-31"));
        assert_eq!(of("month", "2026-10-31", "2027-03-30"), expect("2027-02-28", "2027-03-31"));
        assert_eq!(of("week", "2026-12-28", "2026-12-31"), expect("2026-12-28", "2027-01-04"));
        assert_eq!(of("week", "2027-01-04", "2026-12-31"), expect("2026-12-28", "2027-01-04"));
        assert_eq!(of("30days", "2026-12-01", "2026-12-31"), expect("2026-12-31", "2027-01-30"));
        assert_eq!(of("day", "2026-12-01", "2026-12-31"), expect("2026-12-31", "2027-01-01"));
    }

    #[test]
    fn a_plan_knows_when_it_ends() {
        let plan = Plan { size: 100_000 * MB, used: 50_000 * MB, first: 1000, next: 1030 };
        assert_eq!((plan.share(), plan.left()), (0.5, 50_000 * MB));
        // half of it in ten days: over after twenty
        assert_eq!(plan.ends(1010.0), Some(1020.0));
        // half of it in twenty days lasts for the month
        assert_eq!(plan.ends(1020.0), None);
        assert_eq!(Plan { used: 0, ..plan.clone() }.ends(1010.0), None);
        assert_eq!(Plan { used: 120_000 * MB, ..plan.clone() }.left(), 0);
        assert_eq!([79_000, 80_000, 99_999, 100_000].map(|used| stage_of(&Plan { used: used * MB, ..plan.clone() })), [0, 1, 1, 2]);
    }

    #[test]
    fn what_was_missed_is_spread_over_the_hours() {
        // from 22:30 to 01:30 of the next day
        let parts = spread(amount(180, 18), 22.5 * 3600.0, 25.5 * 3600.0, 0);
        assert_eq!(parts.iter().map(|(day, hour, _)| (*day, *hour)).collect::<Vec<_>>(), [(0, 22), (0, 23), (1, 0), (1, 1)]);
        assert_eq!(parts.iter().map(|(.., part)| *part).sum::<Amount>(), amount(180, 18));
        assert!(parts[0].2.down.abs_diff(30 * MB) < 10 && parts[1].2.down.abs_diff(60 * MB) < 10, "{parts:?}");
        assert_eq!(spread(amount(1, 1), 100.0, 100.0, 0), [(0, 0, amount(1, 1))]);
        assert_eq!((since(10, 4), since(3, 10)), (6, 3));
    }

    #[test]
    fn amounts_as_the_providers_say_them() {
        let words = [0, 999, 640 * MB, 999_600_000, 3_214 * MB, 62_430 * MB, 214_000 * MB, 1_320_000 * MB].map(spoken);
        assert_eq!(words, ["0 B", "999 B", "640 MB", "1.00 GB", "3.21 GB", "62.4 GB", "214 GB", "1.32 TB"]);
    }

    #[test]
    fn versions_are_one_program() {
        assert_eq!(family(r"C:\Users\A\AppData\Local\Discord\app-1.0.9275\Discord.exe"), family(r"c:\users\a\appdata\local\discord\app-1.0.9281\discord.exe"));
        assert_eq!(family(r"C:\Program Files\WindowsApps\Paint_1.2.3.0_x64__pz\app\paint.exe"), family(r"C:\Program Files\WindowsApps\Paint_1.3.0.0_x64__pz\app\paint.exe"));
        assert_ne!(family(r"C:\Python311\python.exe"), family(r"C:\Python312\python.exe"));
        assert_eq!(name_of(r"C:\Users\A\AppData\Local\Discord\app-1.0.9275\Discord.exe"), ("Discord".to_owned(), "Discord".to_owned()));
        assert_eq!(name_of(r"D:\Models\tools\python312\python.exe"), ("python".to_owned(), "Models".to_owned()));
        assert_eq!(name_of(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"), ("msedge".to_owned(), "Microsoft".to_owned()));
        let store = |id: &str| name_of(id);
        assert_eq!(store("5319275A.WhatsAppDesktop_cv1g1gvanyjgm"), ("WhatsApp".to_owned(), "Store".to_owned()));
        assert_eq!(store("Microsoft.GamingServices_8wekyb3d8bbwe"), ("Gaming Services".to_owned(), "Store".to_owned()));
        assert_eq!(store("Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy"), ("Start Menu Experience Host".to_owned(), "part of Windows".to_owned()));
        assert_eq!(store("Mobile hotspot"), ("Mobile hotspot".to_owned(), "part of Windows".to_owned()));
        assert_eq!(name_of("/usr/bin/curl"), ("curl".to_owned(), String::new()));
    }
}
