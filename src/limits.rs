//! Limits for single programs: how much of the processor, the memory, the internet line and
//! the graphics card they may use. The rules live here. One thread, which sleeps while there
//! is no rule, finds the processes a rule means, shares the limit out among them and holds
//! them back through `sources::limit`. Everything is lifted again when Pulse closes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::sources::limit::{Cards, Grip, Group, Hold};
use crate::sources::win::{self, ProcRow};
use crate::sources::{net, proc};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Every process of this program file. A name without a folder means every program of
    /// that name, wherever its file lies.
    Program(String),
    /// One process: its number and when it was started (unix seconds).
    Process(u32, f64),
}

impl Target {
    /// Whether the name alone decides.
    pub fn by_name(&self) -> bool {
        matches!(self, Target::Program(file) if !file.contains(['\\', '/']))
    }
}

/// What one program may use. `None` = no limit.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// 0 until the rule is in force.
    pub id: u32,
    pub target: Target,
    pub name: String,
    /// Percent of the whole processor.
    pub cpu: Option<f32>,
    pub memory: Option<u64>,
    /// Refuse the program more memory instead of moving the rest to the page file.
    pub strict: bool,
    /// Bytes per second.
    pub down: Option<u64>,
    pub up: Option<u64>,
    /// Percent of the busiest graphics card.
    pub gpu: Option<f32>,
    /// Programs it starts share the limits.
    pub family: bool,
    /// Limit it again each time it is started.
    pub keep: bool,
    /// Hold back connections from before the limit with short pauses.
    pub hold_old: bool,
}

impl Rule {
    pub fn new(target: Target, name: &str) -> Rule {
        Rule {
            id: 0,
            target,
            name: name.to_owned(),
            cpu: None,
            memory: None,
            strict: false,
            down: None,
            up: None,
            gpu: None,
            family: false,
            keep: false,
            hold_old: true,
        }
    }

    pub fn limits_anything(&self) -> bool {
        self.cpu.is_some() || self.memory.is_some() || self.online() || self.gpu.is_some()
    }

    fn online(&self) -> bool {
        self.down.is_some() || self.up.is_some()
    }

    /// Needs a group of Windows.
    fn grouped(&self) -> bool {
        self.cpu.is_some() || self.online() || (self.memory.is_some() && self.strict)
    }

    /// `path>name>cpu>memory>strict>down>up>gpu>family>hold_old`; neither sign can be part
    /// of a file name.
    fn text(&self) -> Option<String> {
        fn number<T: ToString>(value: Option<T>) -> String {
            value.map(|v| v.to_string()).unwrap_or_default()
        }
        let Target::Program(path) = &self.target else { return None };
        let flag = |on: bool| if on { "1" } else { "0" }.to_owned();
        let name: String = self.name.chars().filter(|c| !matches!(c, '>' | '|' | '\n' | '\r')).collect();
        Some(
            [
                path.clone(),
                name,
                number(self.cpu),
                number(self.memory),
                flag(self.strict),
                number(self.down),
                number(self.up),
                number(self.gpu),
                flag(self.family),
                flag(self.hold_old),
            ]
            .join(">"),
        )
    }

    fn parse(text: &str) -> Option<Rule> {
        let fields: Vec<&str> = text.split('>').collect();
        let [path, name, cpu, memory, strict, down, up, gpu, family, hold_old] = fields[..] else { return None };
        let percent = |text: &str| text.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(0.1, 100.0));
        let bytes = |text: &str| text.parse::<u64>().ok().filter(|v| *v > 0);
        let rule = Rule {
            id: 0,
            target: Target::Program(path.to_owned()),
            name: name.to_owned(),
            cpu: percent(cpu),
            memory: bytes(memory),
            strict: strict == "1",
            down: bytes(down),
            up: bytes(up),
            gpu: percent(gpu),
            family: family == "1",
            keep: true,
            hold_old: hold_old != "0",
        };
        (!path.is_empty() && rule.limits_anything()).then_some(rule)
    }
}

/// What a rule does at the moment.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub pids: Vec<u32>,
    /// Percent of the whole processor.
    pub cpu: f64,
    /// Bytes in the RAM; what the program asked for when the limit is strict.
    pub memory: u64,
    pub down: Option<f64>,
    pub up: Option<f64>,
    /// Only known while the graphics card is limited.
    pub gpu: Option<f64>,
    /// Held back with short pauses right now.
    pub pausing: bool,
    /// Connections from before the limit that are still open.
    pub old_links: usize,
    pub trouble: Option<String>,
}

// ---- the rules -------------------------------------------------------------------

#[derive(Default)]
struct Hub {
    rules: Vec<Rule>,
    live: HashMap<u32, Live>,
    held: Arc<HashSet<u32>>,
    pausing: Arc<HashSet<u32>>,
    last_id: u32,
    changed: bool,
    /// False in screenshot runs: the programs are only measured.
    act: bool,
    running: bool,
    stop: bool,
    /// Where the processes held back are written down, for the case that Pulse is ended by force.
    notes: Option<PathBuf>,
    left_over: Vec<String>,
}

static HUB: LazyLock<(Mutex<Hub>, Condvar)> = LazyLock::new(Default::default);

fn hub() -> MutexGuard<'static, Hub> {
    HUB.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Puts the remembered rules in force. Without `act` the programs are only measured.
pub fn begin(text: &str, act: bool, notes: Option<PathBuf>) {
    let left_over = match &notes {
        Some(file) if act => clean_up(file),
        _ => Vec::new(),
    };
    let mut hub = hub();
    hub.act = act;
    hub.notes = notes;
    hub.left_over = left_over;
    for mut rule in text.split('|').filter_map(Rule::parse) {
        hub.last_id += 1;
        rule.id = hub.last_id;
        hub.rules.push(rule);
    }
    wake(&mut hub);
}

/// Lets the keeper look at the rules, and starts it when there is something to keep.
fn wake(hub: &mut Hub) {
    hub.changed = true;
    if !hub.running && !hub.rules.is_empty() && !hub.stop {
        hub.running = std::thread::Builder::new().name("limits".into()).stack_size(256 << 10).spawn(keep).is_ok();
    }
    HUB.1.notify_all();
}

/// The rules in the order they were made, with what they do now.
pub fn rules() -> Vec<(Rule, Live)> {
    let hub = hub();
    hub.rules.iter().map(|r| (r.clone(), hub.live.get(&r.id).cloned().unwrap_or_default())).collect()
}

/// The rule for one process: its own, that of its program file, or that of its name.
pub fn rule_for(pid: u32, started: f64, name: &str, path: &str) -> Option<(Rule, Live)> {
    let hub = hub();
    let own = |r: &&Rule| matches!(&r.target, Target::Process(p, t) if *p == pid && (t - started).abs() < 1.0);
    let program = |r: &&Rule| matches!(&r.target, Target::Program(p) if !path.is_empty() && p.eq_ignore_ascii_case(path));
    let named = |r: &&Rule| matches!(&r.target, Target::Program(n) if n.eq_ignore_ascii_case(name));
    let find = |wanted: &dyn Fn(&&Rule) -> bool| hub.rules.iter().find(wanted);
    let rule = find(&own).or_else(|| find(&program)).or_else(|| find(&named))?;
    Some((rule.clone(), hub.live.get(&rule.id).cloned().unwrap_or_default()))
}

/// The rule for all programs of a name, or the one for a program file with that name.
pub fn rule_of_name(name: &str) -> Option<(Rule, Live)> {
    let hub = hub();
    let named = |r: &&Rule| matches!(r.target, Target::Program(_)) && r.name.eq_ignore_ascii_case(name);
    let rule = hub.rules.iter().filter(named).min_by_key(|r| !r.target.by_name())?;
    Some((rule.clone(), hub.live.get(&rule.id).cloned().unwrap_or_default()))
}

/// The rule that holds this process back: its own, or that of the program that started it.
pub fn holder(pid: u32) -> Option<Rule> {
    let hub = hub();
    hub.rules.iter().find(|r| hub.live.get(&r.id).is_some_and(|live| live.pids.contains(&pid))).cloned()
}

/// Puts a rule in force, or changes the one with the same number. A rule without any limit
/// is taken away. Gives back the number of the rule, 0 when there is none.
pub fn set(mut rule: Rule) -> u32 {
    let mut hub = hub();
    if !rule.limits_anything() {
        hub.rules.retain(|r| r.id != rule.id);
        hub.live.remove(&rule.id);
        wake(&mut hub);
        return 0;
    }
    // one rule for one target
    let same = hub.rules.iter().position(|r| r.id == rule.id || r.target == rule.target);
    let id = match same {
        Some(at) => {
            rule.id = hub.rules[at].id;
            hub.rules[at] = rule;
            hub.rules[at].id
        }
        None => {
            hub.last_id += 1;
            rule.id = hub.last_id;
            // the new rule is for all of them together: older ones for a part would add to it
            let part = |r: &Rule| rule.target.by_name() && r.name.eq_ignore_ascii_case(&rule.name);
            hub.rules.retain(|r| !part(r));
            hub.rules.push(rule);
            hub.last_id
        }
    };
    wake(&mut hub);
    id
}

pub fn remove(id: u32) {
    let mut hub = hub();
    hub.rules.retain(|r| r.id != id);
    hub.live.remove(&id);
    wake(&mut hub);
}

pub fn lift_all() {
    let mut hub = hub();
    hub.rules.clear();
    hub.live.clear();
    wake(&mut hub);
}

/// The remembered rules as they stand in the settings.
pub fn text() -> String {
    let hub = hub();
    let rules: Vec<String> = hub.rules.iter().filter(|r| r.keep).filter_map(Rule::text).collect();
    rules.join("|")
}

/// Processes that are held back at the moment.
pub fn held() -> Arc<HashSet<u32>> {
    Arc::clone(&hub().held)
}

/// Processes that are being paused for moments. They do not count as paused.
pub fn pausing() -> Arc<HashSet<u32>> {
    Arc::clone(&hub().pausing)
}

/// Programs that kept a limit because Pulse was ended by force; empty after the first call.
pub fn left_over() -> Vec<String> {
    std::mem::take(&mut hub().left_over)
}

/// Lifts everything and waits until that is done (Pulse is closing).
pub fn finish() {
    let mut guard = hub();
    guard.stop = true;
    HUB.1.notify_all();
    let end = Instant::now() + Duration::from_secs(2);
    while guard.running {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        guard = HUB.1.wait_timeout(guard, left).map(|(g, _)| g).unwrap_or_else(|p| p.into_inner().0);
    }
}

/// Why this process is never limited, if so.
pub fn off_limits(pid: u32, name: &str) -> Option<String> {
    if pid <= 4 || proc::protected_name(name) {
        return Some(crate::words::here(format!("{name} is part of Windows. Holding it back would slow down or stop the whole PC, so Pulse does not limit it.")));
    }
    if pid == std::process::id() {
        return Some("That is Pulse itself.".to_owned());
    }
    if stem(name).eq_ignore_ascii_case("explorer") {
        return Some("Explorer is the desktop, the taskbar and the folder windows. Pulse does not limit it.".to_owned());
    }
    None
}

/// File name without folder and without ".exe", as the process table has it.
pub(crate) fn stem(path: &str) -> &str {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match file.len().checked_sub(4) {
        Some(at) if at > 0 && file.is_char_boundary(at) && file[at..].eq_ignore_ascii_case(".exe") => &file[..at],
        _ => file,
    }
}

// ---- sharing and steering --------------------------------------------------------

/// Shares `limit` out among several takers. Everyone gets what he wants when it is enough,
/// and an equal part of the rest; otherwise the modest ones get all they want and the
/// others the same as each other. Nobody gets less than `least`.
fn divide(limit: f64, wants: &[f64], least: f64) -> Vec<f64> {
    let count = wants.len() as f64;
    let total: f64 = wants.iter().sum();
    if total <= limit {
        let rest = (limit - total) / count.max(1.0);
        return wants.iter().map(|w| (w + rest).max(least)).collect();
    }
    let mut sorted = wants.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mut left = limit;
    let mut level = 0.0;
    for (served, want) in sorted.iter().enumerate() {
        level = left / (count - served as f64);
        if *want > level {
            break;
        }
        left -= want;
    }
    wants.iter().map(|w| w.min(level).max(least)).collect()
}

/// What a taker wants next: one that uses up its share is asking for more.
fn wants(used: f64, share: Option<f64>, limit: f64, takers: usize) -> f64 {
    let fair = limit / takers.max(1) as f64;
    if share.is_some_and(|s| used > s * 0.85) {
        (used * 2.0).max(fair)
    } else {
        used * 1.2 + fair * 0.1
    }
}

/// As good as no limit for a sending rate.
const FREE: f64 = 1e10;
const LEAST_SENDING: f64 = 500.0;
/// A download of 54 bytes needs about one byte of confirmations.
const CONFIRMATIONS: f64 = 54.0;

fn first_sending(down: Option<f64>, up: Option<f64>) -> f64 {
    let top = up.unwrap_or(FREE);
    down.map_or(top, |d| (d / CONFIRMATIONS).max(LEAST_SENDING).min(top))
}

/// The next sending rate of a program. Windows can only limit what a program sends, but a
/// download goes no faster than its confirmations: a download limit is reached by steering
/// the sending rate until the right amount comes in. Windows does not count confirmations:
/// `sent` is only what the program sends on its own.
fn next_sending(cap: f64, sent: f64, received: f64, down: Option<f64>, up: Option<f64>) -> f64 {
    let top = up.unwrap_or(FREE);
    let Some(limit) = down else { return top };
    let start = first_sending(down, up);
    let most = start * 4.0;
    let next = if received > limit * 1.05 {
        // the part of the rate that can have been in use
        cap.min(sent + received / 25.0) * (limit / received).powf(0.8).max(0.3)
    } else if received > limit * 0.95 {
        cap
    } else if sent > cap * 0.4 {
        // its own uploads need the room
        cap * 2.0
    } else if cap > most {
        (cap * 0.6).max(most)
    } else if received > limit * 0.1 {
        (cap * (limit / received).sqrt().min(1.5)).min(most)
    } else {
        // little is going on: be ready for the next download
        cap + (start - cap) * 0.3
    };
    next.max(LEAST_SENDING).min(top)
}

/// Holds a rate with pauses: every moment earns what may flow in it, and the program stands
/// still while more has come than was earned. Windows goes on receiving for a program that
/// stands still until the buffer of the connection is full, and the program empties that in
/// an instant: the more comes that way, the shorter it may run in one go.
struct Credit {
    down: Option<f64>,
    up: Option<f64>,
    have: [f64; 2],
    paused: bool,
    /// Running or standing still since then.
    since: Instant,
    /// Seconds it may run in one go.
    run: f64,
    /// Seconds the last run took, and the deepest debt after it, in seconds of the limit.
    ran: f64,
    deepest: f64,
    /// Bytes so far, and when they were read.
    seen: Option<((u64, u64), Instant)>,
    last_pause: Instant,
}

impl Credit {
    /// Runs of this length are as good as no pauses.
    const LONGEST_RUN: f64 = 1.0;
    const SHORTEST_RUN: f64 = 0.002;
    /// What a run let in needs this long to arrive.
    const SHORTEST_PAUSE: f64 = 0.2;
    /// Seconds a program stands still at most for what has come too early.
    const MOST_DEBT: f64 = 12.0;

    fn new(down: Option<f64>, up: Option<f64>, now: Instant) -> Credit {
        Credit {
            down,
            up,
            have: [0.0; 2],
            paused: false,
            since: now,
            run: Credit::LONGEST_RUN,
            ran: 0.0,
            deepest: 0.0,
            seen: None,
            last_pause: now,
        }
    }

    fn change(&mut self, down: Option<f64>, up: Option<f64>) {
        (self.down, self.up) = (down, up);
        for (have, limit) in self.have.iter_mut().zip([down, up]) {
            *have = limit.map_or(0.0, |l| have.max(-l));
        }
    }

    /// Takes in how much has come and gone, and gives back when to ask again.
    fn step(&mut self, bytes: (u64, u64), now: Instant) -> Instant {
        let mut debt: f64 = 0.0;
        let before = self.seen.replace((bytes, now));
        for (at, limit) in [self.down, self.up].into_iter().enumerate() {
            let Some(limit) = limit else { continue };
            if let Some((old, read)) = before {
                let moved = if at == 0 { bytes.0.saturating_sub(old.0) } else { bytes.1.saturating_sub(old.1) } as f64;
                let earned = limit * now.duration_since(read).as_secs_f64();
                // no more than a quarter second in advance
                self.have[at] = (self.have[at] + earned - moved).clamp(-Credit::MOST_DEBT * limit, 0.25 * limit);
            }
            debt = debt.max(-self.have[at] / limit);
        }
        self.deepest = self.deepest.max(debt);
        let time = now.duration_since(self.since).as_secs_f64();
        if self.paused {
            self.last_pause = now;
            if debt <= 0.0 && time >= Credit::SHORTEST_PAUSE {
                let part = (1.0 / self.deepest.max(0.01)).clamp(0.05, 2.0);
                self.run = (self.ran.min(self.run) * part).clamp(Credit::SHORTEST_RUN, Credit::LONGEST_RUN);
                (self.paused, self.since, self.deepest) = (false, now, 0.0);
            }
        } else if debt > 0.0 || (self.run < Credit::LONGEST_RUN && time >= self.run) {
            (self.paused, self.since, self.ran) = (true, now, time);
            self.last_pause = now;
        }
        if self.paused || self.run >= Credit::LONGEST_RUN {
            now + CREDIT_STEP
        } else {
            let left = self.run - now.duration_since(self.since).as_secs_f64();
            now + CREDIT_STEP.min(Duration::from_secs_f64(left.max(0.0005)))
        }
    }
}

/// The smallest part of the time a program is left to run.
const LEAST_SHARE: f64 = 0.002;

/// Holds the load of the graphics card down by letting the program run only part of the
/// time. A training hands its card seconds of work in advance, so the pauses only show
/// once that stock is used up: a card at full load is first left to run dry.
struct Duty {
    /// Part of the time the program runs.
    share: f64,
    /// The share that kept the limit last time.
    good: f64,
    /// Standing still since then until the card has run dry.
    dry: Option<Instant>,
    runs: bool,
    until: Instant,
}

impl Duty {
    fn new(now: Instant) -> Duty {
        Duty { share: 1.0, good: 0.1, dry: None, runs: true, until: now }
    }

    fn at_work(&self) -> bool {
        self.dry.is_some() || self.share < 0.99
    }

    /// The limit was changed: what was learned so far still tells roughly how long to run.
    fn scale(&mut self, ratio: f64) {
        self.share = (self.share * ratio).clamp(LEAST_SHARE, 1.0);
        self.good = (self.good * ratio).clamp(LEAST_SHARE, 1.0);
    }

    /// A new reading of the load, both in percent.
    fn learn(&mut self, limit: f64, load: f64, now: Instant) {
        if let Some(since) = self.dry {
            if load < limit * 0.5 || now.duration_since(since) > Duration::from_secs(12) {
                self.dry = None;
                self.share = self.good;
            }
            return;
        }
        if load > 95.0 && limit < 90.0 {
            if self.share < 0.99 {
                // even this little time is enough to fill the card
                self.good = (self.share * 0.3).max(LEAST_SHARE);
            }
            self.dry = Some(now);
            return;
        }
        if load < 2.0 {
            self.share = (self.share * 1.5).min(1.0);
            return;
        }
        let ratio = limit / load;
        if (0.85..1.15).contains(&ratio) {
            self.good = self.share;
        }
        self.share = (self.share * ratio.clamp(0.2, 4.0).powf(0.6)).clamp(LEAST_SHARE, 1.0);
    }

    /// Whether the program has to stand still now, and when to ask again.
    fn step(&mut self, now: Instant) -> (bool, Instant) {
        if self.dry.is_some() {
            return (true, now + Duration::from_millis(100));
        }
        if self.share >= 0.99 {
            self.runs = true;
            return (false, now + Duration::from_secs(1));
        }
        if now >= self.until {
            self.runs = !self.runs;
            // a run shorter than ten milliseconds gets little done
            let round = (0.010 / self.share.min(1.0 - self.share)).clamp(0.040, 1.0);
            let part = if self.runs { self.share } else { 1.0 - self.share };
            self.until = now + Duration::from_secs_f64((round * part).max(0.001));
        }
        (!self.runs, self.until)
    }
}

/// Which rule every process belongs to. A rule for one process comes before that of its
/// program, and both before a rule that includes what a program starts.
fn owners(rules: &[Rule], rows: &[ProcRow], inherited: &HashMap<u32, u32>, path_of: &mut dyn FnMut(&ProcRow) -> Option<String>) -> Vec<Option<usize>> {
    let mut owner: Vec<Option<usize>> = vec![None; rows.len()];
    for (index, rule) in rules.iter().enumerate() {
        if let Target::Process(pid, started) = rule.target {
            if let Some(at) = rows.iter().position(|r| r.pid == pid && (r.created_unix - started).abs() < 1.0) {
                owner[at].get_or_insert(index);
            }
        }
    }
    for (index, rule) in rules.iter().enumerate().filter(|(_, r)| !r.target.by_name()) {
        let Target::Program(path) = &rule.target else { continue };
        let name = stem(path);
        for (at, row) in rows.iter().enumerate() {
            let same = |found: String| found.eq_ignore_ascii_case(path);
            if owner[at].is_none() && row.name.eq_ignore_ascii_case(name) && path_of(row).is_some_and(same) {
                owner[at] = Some(index);
            }
        }
    }
    // the narrower rules have taken theirs
    for (index, rule) in rules.iter().enumerate().filter(|(_, r)| r.target.by_name()) {
        let Target::Program(name) = &rule.target else { continue };
        for (at, row) in rows.iter().enumerate() {
            if owner[at].is_none() && row.name.eq_ignore_ascii_case(name) && off_limits(row.pid, &row.name).is_none() {
                owner[at] = Some(index);
            }
        }
    }
    if rules.iter().any(|r| r.family) {
        let table: Vec<(u32, u32, f64)> = rows.iter().map(|r| (r.pid, r.parent_pid, r.created_unix)).collect();
        for (index, rule) in rules.iter().enumerate().filter(|(_, r)| r.family) {
            let roots: Vec<u32> = rows.iter().zip(&owner).filter(|(_, o)| **o == Some(index)).map(|(r, _)| r.pid).collect();
            let mut wanted: HashSet<u32> = roots.iter().flat_map(|root| proc::tree(*root, &table)).collect();
            // started by a program that has ended meanwhile
            wanted.extend(inherited.iter().filter(|(_, id)| **id == rule.id).map(|(pid, _)| *pid));
            for (at, row) in rows.iter().enumerate() {
                if owner[at].is_none() && wanted.contains(&row.pid) && off_limits(row.pid, &row.name).is_none() {
                    owner[at] = Some(index);
                }
            }
        }
    }
    owner
}

// ---- the keeper ------------------------------------------------------------------

const TICK: Duration = Duration::from_secs(1);
/// While no limited program runs.
const IDLE_TICK: Duration = Duration::from_secs(3);
/// Readings closer together than this say nothing about a rate.
const LEAST_SPAN: f64 = 0.6;
const RETRY: Duration = Duration::from_secs(15);
const CREDIT_STEP: Duration = Duration::from_millis(15);
const MIB: f64 = 1024.0 * 1024.0;

/// A process and its start time: numbers are used again by Windows.
type Key = (u32, u64);
/// Own port and the other end of a connection.
type Link = (u16, Option<std::net::IpAddr>, u16);

struct Member {
    name: String,
    grip: Grip,
    hold: Option<Hold>,
    cap: Option<f64>,
    // readings so far
    cpu_100ns: u64,
    bytes: Option<(u64, u64)>,
    card_time: Vec<u64>,
    // and what they say
    cpu: f64,
    memory: u64,
    private: u64,
    working: u64,
    down: f64,
    up: f64,
    card: f64,
    /// When it last used the graphics card, and when it last carried much of the traffic.
    on_card: Option<Instant>,
    on_line: Option<Instant>,
}

impl Member {
    fn release(&mut self) {
        self.hold = None;
        if self.cap.take().is_some() {
            let _ = self.grip.cap_memory(None);
        }
    }

    fn pause(&mut self, on: bool, trouble: &mut Option<String>) {
        if on && self.hold.is_none() {
            match Hold::new(&self.grip) {
                Ok(hold) => self.hold = Some(hold),
                Err(why) => *trouble = Some(why),
            }
        }
        if let Some(hold) = &mut self.hold {
            hold.pause(&self.grip, on);
        }
    }
}

struct Job {
    group: Group,
    /// The rule it serves; none after that rule is gone.
    rule: Option<u32>,
    family: bool,
    pids: Vec<u32>,
    cpu: Option<f64>,
    memory: Option<f64>,
    /// A sending rate is in force: it reaches every connection opened from then on.
    rated: bool,
    sending: Option<f64>,
    /// Processes that have joined since the connections were looked at.
    joined: Vec<u32>,
    /// Connections the sending rate does not reach.
    old_links: HashMap<u32, HashSet<Link>>,
}

impl Job {
    /// Takes the limits away. The sending rate stays switched on but without effect, so that
    /// a later limit reaches the connections opened until then.
    fn free(&mut self) {
        self.rule = None;
        if self.cpu.take().is_some() {
            let _ = self.group.set_cpu(None);
        }
        if self.memory.take().is_some() {
            let _ = self.group.set_memory(None);
        }
        if self.sending.take().is_some() {
            let _ = self.group.set_sending(None);
        }
    }
}

/// A rule at work.
struct Unit {
    rule: Rule,
    members: HashMap<Key, Member>,
    refused: HashMap<Key, (String, Instant)>,
    /// Connections from before the limit that are still open, and when they were counted.
    old_links: usize,
    links_read: Option<Instant>,
    sending: f64,
    /// What was sent, evened out, and the part of the upload limit that keeps it there.
    sent: f64,
    trim: f64,
    credit: Option<Credit>,
    duty: Option<Duty>,
    /// Load on NVIDIA cards by their own count, and when it was read.
    nvidia: Option<(f64, Instant)>,
    card: f64,
    trouble: Option<String>,
}

/// Whether a share differs enough to tell Windows about it.
fn differs(old: Option<f64>, new: Option<f64>) -> bool {
    match (old, new) {
        (Some(a), Some(b)) => (a - b).abs() > b * 0.03,
        (None, None) => false,
        _ => true,
    }
}

impl Unit {
    fn new(rule: Rule) -> Unit {
        Unit {
            sending: first_sending(rule.down.map(|v| v as f64), rule.up.map(|v| v as f64)),
            rule,
            members: HashMap::new(),
            refused: HashMap::new(),
            old_links: 0,
            links_read: None,
            sent: 0.0,
            trim: 1.0,
            credit: None,
            duty: None,
            nvidia: None,
            card: 0.0,
            trouble: None,
        }
    }

    fn change(&mut self, rule: &Rule) {
        if self.rule == *rule {
            return;
        }
        if (self.rule.down, self.rule.up) != (rule.down, rule.up) {
            let (down, up) = (rule.down.map(|v| v as f64), rule.up.map(|v| v as f64));
            self.sending = first_sending(down, up);
            self.trim = 1.0;
            if let Some(credit) = &mut self.credit {
                credit.change(down, up);
            }
        }
        if self.rule.gpu != rule.gpu {
            match (&mut self.duty, self.rule.gpu, rule.gpu) {
                (Some(duty), Some(old), Some(new)) => duty.scale(f64::from(new / old)),
                (duty, ..) => *duty = None,
            }
        }
        self.rule = rule.clone();
        self.refused.clear();
        self.trouble = None;
    }

    fn release(&mut self) {
        for member in self.members.values_mut() {
            member.release();
        }
    }

    fn sum(&self, value: impl Fn(&Member) -> f64) -> f64 {
        self.members.values().map(value).sum()
    }

    /// Takes in the processes that belong to the rule now. `span` is the time since the last
    /// reading, or none when that was a moment ago.
    fn follow(&mut self, rows: &[&ProcRow], span: Option<f64>, cards: Option<&Cards>, now: Instant) {
        let alive: HashSet<Key> = rows.iter().map(|r| key(r)).collect();
        self.members.retain(|k, member| {
            let stays = alive.contains(k);
            if !stays {
                member.release();
            }
            stays
        });
        self.refused.retain(|k, (_, at)| alive.contains(k) && now.duration_since(*at) < RETRY);
        for row in rows {
            let k = key(row);
            if self.refused.contains_key(&k) {
                continue;
            }
            let bytes_and_time = |grip: &Grip| (grip.network(), cards.map(|c| c.time_of(grip)).unwrap_or_default());
            if let Some(member) = self.members.get_mut(&k) {
                if let Some(span) = span {
                    let (bytes, card_time) = bytes_and_time(&member.grip);
                    member.cpu = row.cpu_100ns.saturating_sub(member.cpu_100ns) as f64 / 1e7 / span * 100.0 / processors();
                    if let (Some(new), Some(old)) = (bytes, member.bytes) {
                        member.down = new.0.saturating_sub(old.0) as f64 / span;
                        member.up = new.1.saturating_sub(old.1) as f64 / span;
                    }
                    let busiest = card_time.iter().zip(&member.card_time).map(|(new, old)| new.saturating_sub(*old)).max().unwrap_or(0);
                    member.card = busiest as f64 / 1e7 / span * 100.0;
                    if member.card > 1.0 {
                        member.on_card = Some(now);
                    }
                    member.cpu_100ns = row.cpu_100ns;
                    member.bytes = bytes;
                    member.card_time = card_time;
                }
                (member.memory, member.private, member.working) = (row.working_set_private, row.private_bytes, row.working_set);
                continue;
            }
            match Grip::open(row.pid, row.created_unix) {
                Ok(grip) => {
                    let (bytes, card_time) = bytes_and_time(&grip);
                    self.members.insert(
                        k,
                        Member {
                            name: row.name.clone(),
                            grip,
                            hold: None,
                            cap: None,
                            cpu_100ns: row.cpu_100ns,
                            bytes,
                            card_time,
                            cpu: 0.0,
                            memory: row.working_set_private,
                            private: row.private_bytes,
                            working: row.working_set,
                            down: 0.0,
                            up: 0.0,
                            card: 0.0,
                            on_card: None,
                            on_line: None,
                        },
                    );
                }
                Err(why) => {
                    self.refused.insert(k, (why, now));
                }
            }
        }
    }

    /// Memory the program may keep in the RAM, shared out among its processes.
    fn hold_memory(&mut self) {
        let limit = self.rule.memory.filter(|_| !self.rule.strict);
        let Some(limit) = limit else {
            for member in self.members.values_mut() {
                if member.cap.take().is_some() {
                    let _ = member.grip.cap_memory(None);
                }
            }
            return;
        };
        let needs: Vec<f64> = self.members.values().map(|m| m.working.max(m.private) as f64 * 1.05 + 2.0 * MIB).collect();
        let shares = divide(limit as f64, &needs, 8.0 * MIB);
        for (member, share) in self.members.values_mut().zip(shares) {
            // Windows drops the cap whenever the limits of a group change
            let lost = member.cap.is_some() && member.grip.memory_cap().is_none();
            if lost || differs(member.cap, Some(share)) {
                match member.grip.cap_memory(Some(share as u64)) {
                    Ok(()) => member.cap = Some(share),
                    Err(why) => self.trouble = Some(why),
                }
            }
        }
    }

    /// Steers the sending rate after a new reading, and decides whether connections from
    /// before the limit have to be held back with pauses.
    fn steer_network(&mut self, now: Instant) {
        if !self.rule.online() {
            self.credit = None;
            return;
        }
        let (down, up) = (self.rule.down.map(|v| v as f64), self.rule.up.map(|v| v as f64));
        let (received, sent) = (self.sum(|m| m.down), self.sum(|m| m.up));
        for member in self.members.values_mut() {
            if member.down + member.up > ((received + sent) * 0.05).max(1000.0) {
                member.on_line = Some(now);
            }
        }
        // Windows lets a little more through than asked for
        self.sent += (sent - self.sent) * 0.4;
        if let Some(limit) = up {
            if self.sent > limit * 1.03 {
                self.trim = (self.trim * (limit / self.sent).sqrt()).max(0.5);
            } else if self.sent < limit * 0.97 {
                self.trim = (self.trim * 1.02).min(1.0);
            }
        }
        self.sending = next_sending(self.sending, sent, received, down, up.map(|limit| limit * self.trim));
        let too_much = down.is_some_and(|l| received > l * 1.1) || up.is_some_and(|l| sent > l * 1.1);
        if !self.rule.hold_old || self.old_links == 0 {
            self.credit = None;
        } else if self.credit.is_none() && too_much {
            self.credit = Some(Credit::new(down, up, now));
        } else if self.credit.as_ref().is_some_and(|c| now.duration_since(c.last_pause) > Duration::from_secs(6)) {
            self.credit = None;
        }
    }

    /// Steers the pauses for the graphics card after a new reading.
    fn steer_card(&mut self, loads: &[Vec<(u32, u32)>], now: Instant) {
        let Some(limit) = self.rule.gpu else {
            self.duty = None;
            return;
        };
        let mut news = false;
        for load in loads {
            let mut sum = 0;
            for member in self.members.values_mut() {
                if let Some((_, part)) = load.iter().find(|(pid, _)| *pid == member.grip.pid) {
                    news = true;
                    sum += part;
                    if *part > 0 {
                        member.on_card = Some(now);
                    }
                }
            }
            if news {
                let before = self.nvidia.filter(|(_, at)| *at == now).map_or(0.0, |(v, _)| v);
                self.nvidia = Some((before.max(f64::from(sum.min(100))), now));
            }
        }
        // a program without news from the driver does nothing there
        self.nvidia = self.nvidia.filter(|(_, at)| now.duration_since(*at) < Duration::from_millis(2500));
        let windows = self.sum(|m| m.card).min(100.0);
        let nvidia = self.nvidia.map_or(0.0, |(v, _)| v);
        self.card = windows.max(nvidia);
        // a load only the driver sees has changed only when the driver says so
        if news || windows >= nvidia {
            let duty = self.duty.get_or_insert_with(|| Duty::new(now));
            duty.learn(f64::from(limit), self.card, now);
        }
    }

    /// Pauses or continues what has to be held back this way. Gives back when to come again.
    fn step(&mut self, now: Instant) -> Option<Instant> {
        let mut next = None;
        let mut soonest = |at: Instant| next = Some(next.map_or(at, |n: Instant| n.min(at)));
        let mut for_card = false;
        if let Some(duty) = self.duty.as_mut().filter(|d| d.at_work()) {
            let (paused, at) = duty.step(now);
            for_card = paused;
            soonest(at);
        }
        let mut for_network = false;
        if let Some(credit) = &mut self.credit {
            let mut bytes = (0, 0);
            for member in self.members.values() {
                let (down, up) = member.grip.network().or(member.bytes).unwrap_or_default();
                bytes = (bytes.0 + down, bytes.1 + up);
            }
            let again = credit.step(bytes, now);
            for_network = credit.paused;
            soonest(again);
        }
        for member in self.members.values_mut() {
            let lately = |at: Option<Instant>| at.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(30));
            let still = (for_card && lately(member.on_card)) || (for_network && lately(member.on_line));
            if still || member.hold.is_some() {
                member.pause(still, &mut self.trouble);
            }
        }
        next
    }

    fn pausing(&self) -> bool {
        self.members.values().any(|m| m.hold.is_some()) && (self.credit.is_some() || self.duty.as_ref().is_some_and(Duty::at_work))
    }

    fn live(&self) -> Live {
        let known = self.members.values().any(|m| m.bytes.is_some());
        let trouble = self.trouble.clone().or_else(|| {
            let (why, _) = self.refused.values().next()?;
            Some(if self.members.is_empty() { why.clone() } else { format!("{} of its processes cannot be limited. {why}", self.refused.len()) })
        });
        let mut pids: Vec<u32> = self.members.values().map(|m| m.grip.pid).collect();
        pids.sort_unstable();
        Live {
            pids,
            cpu: self.sum(|m| m.cpu),
            memory: self.sum(|m| if self.rule.strict { m.private } else { m.memory } as f64) as u64,
            down: known.then(|| self.sum(|m| m.down)),
            up: known.then(|| self.sum(|m| m.up)),
            gpu: self.rule.gpu.map(|_| self.card),
            pausing: self.pausing(),
            old_links: self.old_links,
            trouble,
        }
    }
}

fn key(row: &ProcRow) -> Key {
    (row.pid, row.created_unix.to_bits())
}

fn processors() -> f64 {
    static COUNT: LazyLock<f64> = LazyLock::new(|| std::thread::available_parallelism().map_or(1.0, |n| n.get() as f64));
    *COUNT
}

#[derive(Default)]
struct Keeper {
    act: bool,
    table: Vec<u8>,
    paths: HashMap<Key, Option<String>>,
    units: Vec<Unit>,
    jobs: Vec<Job>,
    cards: Option<Cards>,
    read: Option<Instant>,
}

impl Keeper {
    /// Looks at all processes and brings the limits up to date.
    fn tick(&mut self, rules: &[Rule], now: Instant) {
        for job in &mut self.jobs {
            job.pids = job.group.pids();
        }
        self.jobs.retain(|job| !job.pids.is_empty());
        let rows = win::process_table(&mut self.table);
        if rows.is_empty() {
            return;
        }
        let span = self.read.map(|at| now.duration_since(at).as_secs_f64());
        let fresh = span.is_none_or(|s| s >= LEAST_SPAN);
        if fresh {
            self.read = Some(now);
        }
        let inherited: HashMap<u32, u32> = self.jobs.iter().filter_map(|j| Some((j.rule?, j))).flat_map(|(id, j)| j.pids.iter().map(move |p| (*p, id))).collect();
        let paths = &mut self.paths;
        let owner = owners(rules, &rows, &inherited, &mut |row| paths.entry(key(row)).or_insert_with(|| win::process_image_name(row.pid)).clone());
        let alive: HashSet<Key> = rows.iter().map(key).collect();
        paths.retain(|k, _| alive.contains(k));

        // rules that are gone
        self.units.retain_mut(|unit| {
            let stays = rules.iter().any(|r| r.id == unit.rule.id);
            if !stays {
                unit.release();
            }
            stays
        });
        let limits_cards = rules.iter().any(|r| r.gpu.is_some());
        if limits_cards && self.cards.is_none() {
            self.cards = Some(Cards::new());
        }
        let loads = match &mut self.cards {
            Some(cards) if limits_cards && fresh => cards.nvidia_loads(),
            _ => Vec::new(),
        };
        for (index, rule) in rules.iter().enumerate() {
            let at = match self.units.iter().position(|u| u.rule.id == rule.id) {
                Some(at) => at,
                None => {
                    self.units.push(Unit::new(rule.clone()));
                    self.units.len() - 1
                }
            };
            let unit = &mut self.units[at];
            unit.change(rule);
            let mine: Vec<&ProcRow> = rows.iter().zip(&owner).filter(|(_, o)| **o == Some(index)).map(|(r, _)| r).collect();
            let cards = self.cards.as_ref().filter(|_| rule.gpu.is_some());
            unit.follow(&mine, span.filter(|_| fresh), cards, now);
            if fresh {
                unit.steer_network(now);
                unit.steer_card(&loads, now);
            }
            if !self.act {
                (unit.credit, unit.duty) = (None, None);
            }
        }
        if self.act {
            let known: HashSet<u32> = rows.iter().map(|r| r.pid).collect();
            for job in &mut self.jobs {
                let fits = self.units.iter().any(|u| {
                    let serves = Some(u.rule.id) == job.rule && u.rule.grouped();
                    serves && job.pids.iter().all(|p| !known.contains(p) || u.members.keys().any(|(pid, _)| pid == p))
                });
                if !fits && job.rule.is_some() {
                    job.free();
                }
            }
            for at in 0..self.units.len() {
                if self.units[at].rule.grouped() {
                    self.group_up(at, &known);
                    self.share_out(at);
                }
                // joining a group takes a cap away, so this comes last
                self.units[at].hold_memory();
                self.watch_old_links(at, now);
            }
        }
    }

    /// Puts every process of a rule into a group of that rule.
    fn group_up(&mut self, at: usize, known: &HashSet<u32>) {
        let unit = &mut self.units[at];
        let id = unit.rule.id;
        let family = unit.rule.family;
        let mine: HashSet<u32> = unit.members.keys().map(|(pid, _)| *pid).collect();
        for job in self.jobs.iter_mut().filter(|j| j.rule == Some(id) && j.family != family) {
            job.family = family;
            let _ = job.group.set_family(family);
        }
        let mut refused = Vec::new();
        for (k, member) in &mut unit.members {
            let pid = member.grip.pid;
            if self.jobs.iter().any(|j| j.rule == Some(id) && j.pids.contains(&pid)) {
                continue;
            }
            // a group left from an earlier limit, when nobody else is in it
            let left = self.jobs.iter_mut().find(|j| j.rule.is_none() && j.pids.contains(&pid) && j.pids.iter().all(|p| !known.contains(p) || mine.contains(p)));
            if let Some(job) = left {
                job.rule = Some(id);
                job.family = family;
                let _ = job.group.set_family(family);
                continue;
            }
            if let Some(job) = self.jobs.iter_mut().filter(|j| j.rule == Some(id)).find(|j| j.group.add(&member.grip).is_ok()) {
                job.pids.push(pid);
                job.joined.push(pid);
                continue;
            }
            let made = Group::new(family).and_then(|group| match group.add(&member.grip) {
                Ok(()) => Ok(group),
                Err(5) => Err(here!("Windows does not let this program be grouped, so its processor, its internet speed and its memory requests cannot be limited.").to_owned()),
                Err(code) => Err(proc::explain(code)),
            });
            match made {
                Ok(group) => self.jobs.push(Job {
                    group,
                    rule: Some(id),
                    family,
                    pids: vec![pid],
                    cpu: None,
                    memory: None,
                    rated: false,
                    sending: None,
                    joined: vec![pid],
                    old_links: HashMap::new(),
                }),
                Err(why) => refused.push((*k, why)),
            }
        }
        for (k, why) in refused {
            if let Some(mut member) = unit.members.remove(&k) {
                member.release();
            }
            unit.refused.insert(k, (why, Instant::now()));
        }
    }

    /// Shares the limits of a rule out among its groups.
    fn share_out(&mut self, at: usize) {
        let unit = &mut self.units[at];
        let id = unit.rule.id;
        let jobs: Vec<&mut Job> = self.jobs.iter_mut().filter(|j| j.rule == Some(id)).collect();
        if jobs.is_empty() {
            return;
        }
        let used = |job: &Job, value: &dyn Fn(&Member) -> f64| -> f64 { unit.members.values().filter(|m| job.pids.contains(&m.grip.pid)).map(value).sum() };
        let count = jobs.len();
        let shares = |limit: Option<f64>, least: f64, now: &dyn Fn(&Job) -> Option<f64>, value: &dyn Fn(&Member) -> f64| -> Vec<Option<f64>> {
            let Some(limit) = limit else { return vec![None; count] };
            let needs: Vec<f64> = jobs.iter().map(|j| wants(used(j, value), now(j), limit, count)).collect();
            divide(limit, &needs, least).into_iter().map(Some).collect()
        };
        let cpu = shares(unit.rule.cpu.map(f64::from), 0.05, &|j| j.cpu, &|m| m.cpu);
        let sending = shares(unit.rule.online().then_some(unit.sending), LEAST_SENDING / 2.0, &|j| j.sending, &|m| m.up);
        let strict = unit.rule.memory.filter(|_| unit.rule.strict).map(|v| v as f64);
        let asked: Vec<f64> = jobs.iter().map(|j| used(j, &|m| m.private as f64)).collect();
        let memory: Vec<Option<f64>> = match strict {
            // what a program already has cannot be taken away
            Some(limit) => divide(limit, &asked, 0.0).iter().zip(&asked).map(|(share, has)| Some(share.max(*has))).collect(),
            None => vec![None; count],
        };
        let mut trouble = None;
        for (index, job) in jobs.into_iter().enumerate() {
            let mut note = |done: Result<(), String>| trouble = trouble.take().or(done.err());
            if differs(job.cpu, cpu[index]) {
                note(job.group.set_cpu(cpu[index]));
                job.cpu = cpu[index];
            }
            if differs(job.memory, memory[index]) {
                note(job.group.set_memory(memory[index].map(|v| v as u64)));
                job.memory = memory[index];
            }
            if unit.rule.online() && !job.rated {
                note(job.group.set_sending(None));
                job.rated = true;
                job.joined.clone_from(&job.pids);
            }
            if differs(job.sending, sending[index]) {
                note(job.group.set_sending(sending[index].map(|v| v as u64)));
                job.sending = sending[index];
            }
        }
        if trouble.is_some() {
            unit.trouble = trouble;
        }
    }

    /// Counts the connections the sending rate does not reach: those that were open before
    /// their process came under it. They are forgotten once they are closed.
    fn watch_old_links(&mut self, at: usize, now: Instant) {
        const EVERY: Duration = Duration::from_secs(4);
        let unit = &mut self.units[at];
        if !unit.rule.online() {
            unit.old_links = 0;
            return;
        }
        let mut jobs: Vec<&mut Job> = self.jobs.iter_mut().filter(|j| j.rule == Some(unit.rule.id) && j.rated).collect();
        let new = jobs.iter().any(|j| !j.joined.is_empty());
        let due = unit.links_read.is_none_or(|t| now.saturating_duration_since(t) >= EVERY);
        if new || (due && unit.old_links > 0) {
            let pids: Vec<u32> = jobs.iter().flat_map(|j| j.joined.iter().chain(j.old_links.keys()).copied()).collect();
            let mut open = open_links(&pids);
            for job in &mut jobs {
                job.old_links.retain(|pid, links| {
                    let still = open.get(pid);
                    links.retain(|link| still.is_some_and(|open| open.contains(link)));
                    !links.is_empty()
                });
                for pid in job.joined.drain(..) {
                    if let Some(links) = open.remove(&pid) {
                        job.old_links.insert(pid, links);
                    }
                }
            }
            unit.links_read = Some(now);
        }
        unit.old_links = jobs.iter().flat_map(|j| j.old_links.values()).map(HashSet::len).sum();
    }

    /// The short pauses of all rules. Gives back when to come again.
    fn step(&mut self, now: Instant) -> Option<Instant> {
        self.units.iter_mut().filter_map(|unit| unit.step(now)).min()
    }

    fn publish(&self) {
        let mut hub = hub();
        let mut held = HashSet::new();
        let mut pausing = HashSet::new();
        for unit in &self.units {
            // the rule may have been taken away meanwhile
            if hub.rules.iter().any(|r| r.id == unit.rule.id) {
                let live = unit.live();
                held.extend(live.pids.iter().copied());
                if live.pausing {
                    pausing.extend(unit.members.values().filter(|m| m.hold.is_some()).map(|m| m.grip.pid));
                }
                hub.live.insert(unit.rule.id, live);
            }
        }
        if *hub.held != held {
            hub.held = Arc::new(held);
        }
        if *hub.pausing != pausing {
            hub.pausing = Arc::new(pausing);
        }
    }

    /// What is in force, one process per line: number, start, name, and whether the limit
    /// outlives Pulse.
    fn notes(&self) -> String {
        let mut text = String::new();
        for unit in &self.units {
            for (k, member) in &unit.members {
                let grouped = self.jobs.iter().any(|j| j.rule == Some(unit.rule.id) && j.pids.contains(&k.0));
                if grouped || member.cap.is_some() {
                    text += &format!("{}\t{}\t{}\t{}\n", k.0, f64::from_bits(k.1), member.name, if grouped { 1 } else { 0 });
                }
            }
        }
        text
    }

    fn lift(&mut self) {
        for unit in &mut self.units {
            unit.release();
        }
        for job in &mut self.jobs {
            job.free();
            job.group.end_sending();
        }
        self.units.clear();
    }
}

/// Connections to other computers that these processes have open.
fn open_links(pids: &[u32]) -> HashMap<u32, HashSet<Link>> {
    let mut links: HashMap<u32, HashSet<Link>> = HashMap::new();
    for row in net::connections() {
        if row.established && pids.contains(&row.pid) && row.remote.is_some_and(|ip| !ip.is_loopback()) {
            links.entry(row.pid).or_default().insert((row.local_port, row.remote, row.remote_port));
        }
    }
    links
}

/// The thread behind the rules.
fn keep() {
    let mut keeper = Keeper::default();
    let mut rules: Vec<Rule> = Vec::new();
    let mut next = Instant::now();
    let mut written = String::new();
    win::step_forward();
    loop {
        let (changed, notes) = {
            let mut hub = hub();
            // nothing to keep: sleep until a rule comes
            while hub.rules.is_empty() && keeper.units.is_empty() && !hub.stop {
                hub = HUB.1.wait(hub).unwrap_or_else(|p| p.into_inner());
            }
            if hub.stop {
                drop(hub);
                keeper.lift();
                let mut hub = self::hub();
                if let Some(file) = &hub.notes {
                    if !written.is_empty() {
                        let _ = std::fs::remove_file(file);
                    }
                }
                hub.running = false;
                hub.live.clear();
                HUB.1.notify_all();
                return;
            }
            keeper.act = hub.act;
            let changed = std::mem::take(&mut hub.changed);
            if changed {
                rules = hub.rules.clone();
            }
            (changed, hub.notes.clone().filter(|_| hub.act))
        };
        let now = Instant::now();
        if changed || now >= next {
            keeper.tick(&rules, now);
            keeper.publish();
            let busy = keeper.units.iter().any(|u| !u.members.is_empty());
            next = now + if busy { TICK } else { IDLE_TICK };
            if let Some(file) = notes {
                let text = keeper.notes();
                if text != written && (text.is_empty() && std::fs::remove_file(&file).is_ok() || std::fs::write(&file, &text).is_ok()) {
                    written = text;
                }
            }
        }
        let step = keeper.step(Instant::now());
        let wait = step.map_or(next, |at| at.min(next)).saturating_duration_since(Instant::now());
        if step.is_some() {
            // this sleep is exact to about half a millisecond, a wait for a signal is not
            std::thread::sleep(wait.min(Duration::from_millis(50)));
        } else {
            let hub = hub();
            if !hub.changed && !hub.stop && !wait.is_zero() {
                drop(HUB.1.wait_timeout(hub, wait));
            }
        }
    }
}

/// After Pulse was ended by force: memory caps are lifted, and the programs whose other
/// limits can no longer be reached are named.
fn clean_up(file: &std::path::Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    let _ = std::fs::remove_file(file);
    let mut names = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [pid, started, name, grouped] = fields[..] else { continue };
        let (Ok(pid), Ok(started)) = (pid.parse(), started.parse()) else { continue };
        if let Ok(grip) = Grip::open(pid, started) {
            if grip.memory_cap().is_some() {
                let _ = grip.cap_memory(None);
            }
            if grouped == "1" && !names.contains(&name.to_owned()) {
                names.push(name.to_owned());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_survive_the_settings_file() {
        let mut rule = Rule::new(Target::Program(r"C:\Program Files\A & B\tool=1.exe".into()), "tool");
        rule.cpu = Some(12.5);
        rule.down = Some(1_500_000);
        rule.family = true;
        rule.hold_old = false;
        rule.keep = true;
        assert_eq!(Rule::parse(&rule.text().unwrap()).unwrap(), rule);
        rule.memory = Some(3 << 30);
        rule.strict = true;
        rule.gpu = Some(40.0);
        rule.up = Some(1000);
        assert_eq!(Rule::parse(&rule.text().unwrap()).unwrap(), rule);
        assert!(Rule::parse("").is_none());
        assert!(Rule::parse(r"C:\x.exe>x>>>0>>>>0>1").is_none(), "limits nothing");
        assert!(Rule::parse("nonsense").is_none());
        let single = Rule { cpu: Some(5.0), ..Rule::new(Target::Process(12, 3.0), "x") };
        assert!(single.text().is_none(), "one process is never remembered");
    }

    #[test]
    fn a_limit_is_shared_out() {
        let near = |a: &[f64], b: &[f64]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9) && a.len() == b.len();
        assert!(near(&divide(10.0, &[2.0, 4.0], 0.0), &[4.0, 6.0]), "the rest is shared");
        assert!(near(&divide(10.0, &[2.0, 50.0, 90.0], 0.0), &[2.0, 4.0, 4.0]), "the modest one gets what it wants");
        assert!(near(&divide(10.0, &[50.0, 50.0], 0.0), &[5.0, 5.0]));
        assert!(near(&divide(10.0, &[7.0], 0.0), &[10.0]));
        assert!(near(&divide(1.0, &[0.0, 9.0], 0.3), &[0.3, 1.0]));
        assert!(divide(10.0, &[], 0.0).is_empty());
    }

    /// A line that delivers what is confirmed: the sending rate ends where the limit is met.
    #[test]
    fn a_download_settles_at_its_limit() {
        for (line, bytes_per_confirmation) in [(3e6_f64, 54.0), (30e6, 54.0), (12e6, 400.0), (3e6, 20.0), (1.2e6, 54.0)] {
            let limit = 1e6;
            let mut cap = first_sending(Some(limit), None);
            let mut received = 0.0;
            for _ in 0..25 {
                received = line.min(cap * bytes_per_confirmation);
                cap = next_sending(cap, 0.0, received, Some(limit), None);
            }
            assert!((received / limit - 1.0).abs() < 0.06, "{line} {bytes_per_confirmation}: {received}");
        }
    }

    #[test]
    fn an_upload_is_not_slowed_by_a_download_limit() {
        let mut cap = first_sending(Some(1e6), None);
        for _ in 0..20 {
            let sent = 5e6_f64.min(cap);
            cap = next_sending(cap, sent, sent / 54.0, Some(1e6), None);
        }
        assert!(cap > 5e6);
        // and when it is over, the next download starts slowly again
        for _ in 0..40 {
            cap = next_sending(cap, 0.0, 0.0, Some(1e6), None);
        }
        assert!(cap <= first_sending(Some(1e6), None) * 1.1);
        assert_eq!(next_sending(123.0, 1.0, 1.0, None, Some(4e5)), 4e5);
    }

    /// What a paused program receives: its line fills the buffer of the connection, and the
    /// program empties that with `reading` bytes per second as soon as it runs.
    fn receive(limit: f64, buffer: f64, reading: f64, seconds: f64) -> (f64, f64) {
        let start = Instant::now();
        let mut now = start;
        let mut credit = Credit::new(Some(limit), None, start);
        let (mut total, mut waiting, mut longest) = (0.0_f64, 0.0_f64, 0.0_f64);
        let mut opened = std::collections::VecDeque::from([buffer; 1]);
        let step = 0.0005;
        let mut again = start;
        let mut stands = 0.0;
        let mut room = 0.0;
        while now.duration_since(start).as_secs_f64() < seconds {
            if now >= again {
                again = credit.step((total as u64, 0), now);
            }
            // what the program reads makes room, which the other end hears of later
            let read = if credit.paused { 0.0 } else { waiting.min(reading * step) };
            waiting -= read;
            opened.push_back(read);
            if opened.len() > (0.15 / step) as usize {
                room += opened.pop_front().unwrap_or(0.0);
            }
            let more = (3e6 * step).min(room);
            room -= more;
            waiting += more;
            total += more;
            stands = if credit.paused { stands + step } else { 0.0 };
            longest = longest.max(stands);
            now += Duration::from_secs_f64(step);
        }
        (total / seconds, longest)
    }

    #[test]
    fn credit_holds_the_average() {
        for (limit, buffer) in [(1e6, 5e5), (5e5, 5e6), (1e6, 5e6)] {
            let (rate, _) = receive(limit, buffer, 5e9, 90.0);
            assert!((rate / limit - 1.0).abs() < 0.12, "{limit} {buffer}: {rate}");
        }
        // a program that does not read faster than this only stands still for moments
        let (rate, longest) = receive(5e5, 5e6, 2e8, 90.0);
        assert!((rate / 5e5 - 1.0).abs() < 0.12, "{rate}");
        assert!(longest < 12.1, "{longest}");
    }

    /// Load of the card for a training that hands over work in advance.
    fn train(limit: f64, work_per_run: f64, seconds: usize) -> Vec<f64> {
        let mut now = Instant::now();
        let mut duty = Duty::new(now);
        let mut stock: f64 = 2.0;
        let mut loads = Vec::new();
        for _ in 0..seconds {
            let mut busy = 0.0;
            let end = now + Duration::from_secs(1);
            while now < end {
                let (paused, _) = duty.step(now);
                let step = 0.001;
                if !paused {
                    stock = (stock + work_per_run * step).min(3.0);
                }
                let done = stock.min(step);
                stock -= done;
                busy += done;
                now += Duration::from_secs_f64(step);
            }
            loads.push(busy * 100.0);
            duty.learn(limit, busy * 100.0, now);
        }
        loads
    }

    #[test]
    fn a_training_settles_at_the_limit_of_the_card() {
        for (limit, work) in [(50.0, 10.0), (30.0, 5.0), (70.0, 25.0), (50.0, 1.05), (20.0, 60.0)] {
            let loads = train(limit, work, 60);
            let mean = loads[25..].iter().sum::<f64>() / (loads.len() - 25) as f64;
            assert!((mean - limit).abs() < limit * 0.2, "{limit} {work}: {mean} {loads:.0?}");
        }
    }

    #[test]
    fn an_idle_program_is_let_go() {
        let now = Instant::now();
        let mut duty = Duty::new(now);
        duty.learn(50.0, 80.0, now);
        assert!(duty.at_work());
        for _ in 0..12 {
            duty.learn(50.0, 0.0, now);
        }
        assert!(!duty.at_work());
    }

    /// A program the system cannot do without.
    const PART: &str = if cfg!(windows) { "svchost" } else { "systemd" };

    fn row(pid: u32, parent_pid: u32, name: &str, created_unix: f64) -> ProcRow {
        ProcRow { pid, parent_pid, name: name.into(), created_unix, ..Default::default() }
    }

    #[test]
    fn every_process_has_one_rule() {
        let rows = [row(10, 1, "game", 100.0), row(11, 10, "helper", 101.0), row(12, 1, "game", 102.0), row(13, 11, PART, 103.0), row(14, 1, "other", 104.0)];
        let mut path_of = |r: &ProcRow| Some(format!(r"C:\{}\{}.exe", if r.pid == 12 { "copy" } else { "games" }, r.name));
        let mut program = Rule::new(Target::Program(r"c:\games\GAME.exe".into()), "game");
        program.id = 1;
        let owner = owners(&[program.clone()], &rows, &HashMap::new(), &mut path_of);
        assert_eq!(owner, [Some(0), None, None, None, None], "the other one lies in another folder");
        program.family = true;
        let mut single = Rule::new(Target::Process(11, 101.0), "helper");
        single.id = 2;
        let owner = owners(&[program.clone()], &rows, &HashMap::new(), &mut path_of);
        assert_eq!(owner, [Some(0), Some(0), None, None, None], "parts of Windows are left out");
        let owner = owners(&[program.clone(), single], &rows, &HashMap::new(), &mut path_of);
        assert_eq!(owner, [Some(0), Some(1), None, None, None]);
        let owner = owners(&[program], &rows, &HashMap::from([(14, 1)]), &mut path_of);
        assert_eq!(owner[4], Some(0), "came into the group by a program that has ended");
    }

    /// The list shows all programs of one name as one line, so a limit on that line has to
    /// reach each of them, wherever its file lies.
    #[test]
    fn a_name_means_every_program_of_that_name() {
        let rows = [row(10, 1, "python", 100.0), row(11, 10, "python", 101.0), row(12, 11, "Python", 102.0), row(13, 1, "other", 103.0)];
        let mut path_of = |r: &ProcRow| (r.pid != 12).then(|| format!(r"C:\{}\python.exe", r.pid));
        let named = Rule { id: 1, ..Rule::new(Target::Program("python".into()), "python") };
        assert!(named.target.by_name());
        let owner = owners(&[named.clone()], &rows, &HashMap::new(), &mut path_of);
        assert_eq!(owner, [Some(0), Some(0), Some(0), None]);
        let file = Rule { id: 2, ..Rule::new(Target::Program(r"c:\11\Python.exe".into()), "python") };
        assert!(!file.target.by_name());
        let owner = owners(&[named.clone(), file], &rows, &HashMap::new(), &mut path_of);
        assert_eq!(owner, [Some(0), Some(1), Some(0), None], "a rule for the file comes first");
        let kept = Rule { id: 0, cpu: Some(29.0), keep: true, ..named };
        assert_eq!(Rule::parse(&kept.text().unwrap()).unwrap(), kept);
        let windows = Rule { id: 3, ..Rule::new(Target::Program(PART.into()), PART) };
        assert_eq!(owners(&[windows], &[row(20, 1, PART, 1.0)], &HashMap::new(), &mut path_of), [None]);
    }

    #[test]
    fn names_of_files() {
        assert_eq!(stem(r"C:\a\Game.EXE"), "Game");
        assert_eq!(stem("/usr/bin/python3"), "python3");
        assert_eq!(stem("tool.com"), "tool.com");
        assert!(off_limits(99, "Explorer").is_some());
        assert!(off_limits(std::process::id(), "pulse").is_some());
        assert!(off_limits(4711, "chrome").is_none());
    }

    /// Trials with real programs: they need the throwaway programs in the folder `PULSE_PROBES`
    /// and are only run on request.
    #[cfg(windows)]
    mod live {
        use super::*;
        use std::process::{Child, Command, Stdio};

        struct Trial(Child);

        impl Drop for Trial {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        fn probe(name: &str) -> String {
            format!("{}\\{name}", std::env::var("PULSE_PROBES").expect("PULSE_PROBES names the folder of the probes"))
        }

        fn start(program: &str, args: &[&str]) -> Trial {
            Trial(Command::new(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap())
        }

        fn rule_of(trial: &Trial, name: &str) -> Rule {
            let pid = trial.0.id();
            Rule::new(Target::Process(pid, proc::started_unix(pid).unwrap()), name)
        }

        /// Prints what the rule does and gives back the readings.
        fn watch(id: u32, seconds: usize, words: &str) -> Vec<Live> {
            println!("-- {words}");
            let mut readings = Vec::new();
            for second in 1..=seconds {
                std::thread::sleep(TICK);
                let Some((_, live)) = rules().into_iter().find(|(r, _)| r.id == id) else { break };
                let rate = |v: Option<f64>| v.map_or("-".into(), |v| format!("{:.0} KiB/s", v / 1024.0));
                println!(
                    "{second:3}: {} processes, CPU {:.1} %, {:.0} MiB, down {}, up {}, GPU {:.0} %, pausing {}, old {}, {}",
                    live.pids.len(),
                    live.cpu,
                    live.memory as f64 / MIB,
                    rate(live.down),
                    rate(live.up),
                    live.gpu.unwrap_or(-1.0),
                    live.pausing,
                    live.old_links,
                    live.trouble.clone().unwrap_or_default()
                );
                readings.push(live);
            }
            readings
        }

        fn mean(readings: &[Live], value: impl Fn(&Live) -> f64) -> f64 {
            readings.iter().map(value).sum::<f64>() / readings.len().max(1) as f64
        }

        #[test]
        #[ignore]
        fn live_processor() {
            begin("", true, None);
            let burner = start(&probe("limitprobe.exe"), &["cpu", "4", "60"]);
            let mut rule = rule_of(&burner, "limitprobe");
            rule.cpu = Some(10.0);
            let id = set(rule.clone());
            let ten = watch(id, 7, "10 %");
            rule.id = id;
            rule.cpu = Some(3.0);
            set(rule.clone());
            let three = watch(id, 6, "3 %");
            rule.cpu = Some(100.0);
            set(rule);
            let free = watch(id, 5, "100 %");
            finish();
            assert!((mean(&ten[2..], |l| l.cpu) - 10.0).abs() < 3.0);
            assert!((mean(&three[2..], |l| l.cpu) - 3.0).abs() < 1.5);
            assert!(mean(&free[2..], |l| l.cpu) > 15.0);
        }

        #[test]
        #[ignore]
        fn live_family() {
            begin("", true, None);
            let parent = start(&probe("limitprobe.exe"), &["tree", "3", "30"]);
            std::thread::sleep(Duration::from_millis(500));
            let mut rule = rule_of(&parent, "limitprobe");
            rule.cpu = Some(6.0);
            rule.family = true;
            let id = set(rule);
            let together = watch(id, 9, "a program and the three it started, 6 % together");
            finish();
            assert_eq!(together.last().unwrap().pids.len(), 4);
            assert!((mean(&together[4..], |l| l.cpu) - 6.0).abs() < 2.0);
        }

        /// Two program files of one name, as with the pythons of several environments.
        #[test]
        #[ignore]
        fn live_name() {
            begin("", true, None);
            for folder in ["one", "two"] {
                std::fs::create_dir_all(probe(folder)).unwrap();
                std::fs::copy(probe("limitprobe.exe"), probe(&format!("{folder}\\Pulsetwin.exe"))).unwrap();
            }
            let _idle: Vec<Trial> = (0..2).map(|_| start(&probe("one\\Pulsetwin.exe"), &["idle", "1", "60"])).collect();
            let _busy: Vec<Trial> = (0..4).map(|_| start(&probe("two\\Pulsetwin.exe"), &["cpu", "2", "60"])).collect();
            std::thread::sleep(Duration::from_millis(500));
            let mut rule = Rule::new(Target::Program("pulsetwin".into()), "Pulsetwin");
            rule.cpu = Some(12.0);
            let id = set(rule);
            let all = watch(id, 8, "all six of both files, 12 % together");
            // one that starts later belongs to them too
            let _late = start(&probe("one\\Pulsetwin.exe"), &["cpu", "2", "60"]);
            let later = watch(id, 7, "and one that starts later");
            finish();
            assert_eq!(all.last().unwrap().pids.len(), 6);
            assert!((mean(&all[3..], |l| l.cpu) - 12.0).abs() < 2.5);
            assert_eq!(later.last().unwrap().pids.len(), 7);
            assert!((mean(&later[3..], |l| l.cpu) - 12.0).abs() < 2.5);
        }

        /// A script with eight workers, started by the launcher of its environment: the launcher
        /// puts what it starts into a group of its own, the workers are in none.
        #[test]
        #[ignore]
        fn live_workers() {
            begin("", true, None);
            let _script = start(&probe("pyenv\\Scripts\\pulsep.exe"), &[&probe("workers.py"), "8", "40"]);
            std::thread::sleep(Duration::from_secs(4));
            let mut rule = Rule::new(Target::Program("pulsep".into()), "pulsep");
            rule.cpu = Some(29.0);
            let id = set(rule.clone());
            let held = watch(id, 9, "launcher, script and eight workers, 29 % together");
            rule.id = id;
            rule.cpu = Some(8.0);
            set(rule);
            let less = watch(id, 8, "8 % together");
            remove(id);
            finish();
            assert_eq!(held.last().unwrap().pids.len(), 10);
            assert!((mean(&held[3..], |l| l.cpu) - 29.0).abs() < 3.0);
            assert!((mean(&less[3..], |l| l.cpu) - 8.0).abs() < 2.0);
        }

        #[test]
        #[ignore]
        fn live_memory() {
            begin("", true, None);
            let holder = start(&probe("limitprobe.exe"), &["ram", "600", "60"]);
            std::thread::sleep(Duration::from_secs(2));
            let mut rule = rule_of(&holder, "limitprobe");
            rule.memory = Some(200 << 20);
            let id = set(rule);
            let held = watch(id, 6, "200 MiB at most in the RAM");
            remove(id);
            std::thread::sleep(Duration::from_secs(3));
            let grip = Grip::open(holder.0.id(), 0.0).unwrap();
            assert!(grip.memory_cap().is_none(), "the cap is lifted");
            finish();
            assert!(held.last().unwrap().memory <= 201 << 20);
        }

        #[test]
        #[ignore]
        fn live_memory_and_processor() {
            begin("", true, None);
            let holder = start(&probe("limitprobe.exe"), &["ram", "600", "60"]);
            std::thread::sleep(Duration::from_secs(2));
            let mut rule = rule_of(&holder, "limitprobe");
            rule.memory = Some(200 << 20);
            rule.cpu = Some(10.0);
            let id = set(rule.clone());
            assert!(watch(id, 6, "200 MiB at most, together with a share of the processor").last().unwrap().memory <= 201 << 20);
            rule.id = id;
            rule.cpu = Some(5.0);
            rule.family = !rule.family;
            let held = watch(set(rule), 4, "still after the group has changed");
            finish();
            assert!(held.last().unwrap().memory <= 201 << 20);
        }

        #[test]
        #[ignore]
        fn live_strict_memory() {
            begin("", true, None);
            // the shell waits a moment, so that the limit is there before the program asks
            let line = format!("ping -n 3 127.0.0.1 >nul & \"{}\" ram 600 8 > \"{}\"", probe("limitprobe.exe"), probe("strict.txt"));
            let mut shell = Command::new("cmd.exe");
            use std::os::windows::process::CommandExt;
            shell.raw_arg(format!("/c \"{line}\"")).stdout(Stdio::null()).stderr(Stdio::null());
            let shell = Trial(shell.spawn().unwrap());
            let mut rule = rule_of(&shell, "cmd");
            rule.memory = Some(300 << 20);
            rule.strict = true;
            rule.family = true;
            let id = set(rule);
            watch(id, 9, "no more than 300 MiB on request");
            finish();
            println!("{}", std::fs::read_to_string(probe("strict.txt")).unwrap_or_default());
        }

        const DOWN: &str = "https://fsn1-speed.hetzner.com/100MB.bin";
        const UP: &str = "https://speed.cloudflare.com/__up";

        #[test]
        #[ignore]
        fn live_download_already_running() {
            begin("", true, None);
            let load = start("curl.exe", &["-s", "-o", "NUL", DOWN]);
            std::thread::sleep(Duration::from_secs(4));
            let mut rule = rule_of(&load, "curl");
            rule.down = Some(500 << 10);
            let id = set(rule.clone());
            let held = watch(id, 22, "500 KiB/s for a download that is running already");
            rule.id = id;
            rule.down = Some(1000 << 10);
            set(rule);
            let more = watch(id, 12, "1,000 KiB/s");
            remove(id);
            finish();
            println!("mean {:.0} and {:.0} KiB/s", mean(&held[8..], |l| l.down.unwrap()) / 1024.0, mean(&more[4..], |l| l.down.unwrap()) / 1024.0);
        }

        #[test]
        #[ignore]
        fn live_download_started_later() {
            begin("", true, None);
            let line = format!("/c ping -n 4 127.0.0.1 >nul & curl.exe -s -o NUL {DOWN}");
            let shell = start("cmd.exe", &line.split(' ').collect::<Vec<_>>());
            let mut rule = rule_of(&shell, "cmd");
            rule.down = Some(500 << 10);
            rule.family = true;
            let id = set(rule.clone());
            let held = watch(id, 24, "500 KiB/s for a download that starts under the limit");
            rule.id = id;
            rule.down = Some(1500 << 10);
            set(rule.clone());
            let more = watch(id, 12, "1,500 KiB/s");
            finish();
            println!("mean {:.0} and {:.0} KiB/s", mean(&held[10..], |l| l.down.unwrap()) / 1024.0, mean(&more[4..], |l| l.down.unwrap()) / 1024.0);
        }

        #[test]
        #[ignore]
        fn live_upload() {
            begin("", true, None);
            let file = format!("@{}\\..\\upload.bin", std::env::var("PULSE_PROBES").unwrap());
            let load = start("curl.exe", &["-s", "-o", "NUL", "-X", "POST", "--data-binary", &file, UP]);
            let mut rule = rule_of(&load, "curl");
            rule.up = Some(300 << 10);
            let id = set(rule);
            let held = watch(id, 16, "300 KiB/s up");
            finish();
            println!("mean {:.0} KiB/s", mean(&held[4..], |l| l.up.unwrap_or(0.0)) / 1024.0);
        }

        #[test]
        #[ignore]
        fn live_graphics_card() {
            begin("", true, None);
            let kind = std::env::var("PULSE_GPU_KIND").unwrap_or("free".into());
            let training = start(&std::env::var("PULSE_PYTHON").unwrap(), &[&probe("gpu_load.py"), "75", &kind]);
            std::thread::sleep(Duration::from_secs(12));
            let mut rule = rule_of(&training, "python");
            rule.gpu = Some(50.0);
            // the interpreter of a virtual environment starts the real one
            rule.family = true;
            let id = set(rule.clone());
            let half = watch(id, 30, "50 % of the graphics card");
            rule.id = id;
            rule.gpu = Some(25.0);
            set(rule);
            let quarter = watch(id, 22, "25 %");
            finish();
            println!("mean {:.0} and {:.0} %", mean(&half[12..], |l| l.gpu.unwrap()), mean(&quarter[10..], |l| l.gpu.unwrap()));
        }
    }
}
