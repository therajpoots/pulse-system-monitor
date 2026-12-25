//! Screen time: how long every program and every website was in front while somebody used the PC.
//!
//! It counts only after the user has switched it on, only while Pulse runs, and keeps everything in
//! small text files next to the settings, one for each day. Of a website only the name is kept
//! ("youtube.com"), never the page; private windows and programs the user leaves out are not counted.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::settings::UserSettings;
use crate::sources::front::{self, Eyes, Seen};
use crate::when;

/// Seconds in each hour of a day.
type Hours = [f32; 24];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Program,
    Site,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Program => "program",
            Kind::Site => "site",
        }
    }
}

/// How long one program or website was in front.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Use {
    /// As it is shown: "Visual Studio Code", "github.com".
    pub name: String,
    /// The program file, or the browser of a website.
    pub from: String,
    /// How often it came to the front.
    pub times: u32,
    pub hours: Hours,
}

impl Use {
    pub fn seconds(&self) -> f32 {
        self.hours.iter().sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    /// Days since 1970.
    pub number: i64,
    pub uses: BTreeMap<(Kind, String), Use>,
    /// First and last use, in seconds of the day.
    pub first: Option<f32>,
    pub last: f32,
    /// The longest time without a break, in seconds.
    pub longest: f32,
}

impl PartialOrd for Day {
    fn partial_cmp(&self, other: &Day) -> Option<std::cmp::Ordering> {
        self.number.partial_cmp(&other.number)
    }
}

impl Day {
    pub fn of(&self, kind: Kind) -> impl Iterator<Item = &Use> {
        self.uses.iter().filter(move |((k, _), _)| *k == kind).map(|(_, used)| used)
    }

    pub fn seconds(&self) -> f32 {
        self.of(Kind::Program).map(Use::seconds).sum()
    }

    pub fn text(&self) -> String {
        let mut out = format!("day\t{}\t{:.0}\t{:.0}\n", self.first.map(|t| format!("{t:.0}")).unwrap_or_default(), self.last, self.longest);
        for ((kind, _), used) in &self.uses {
            let hours: Vec<String> = used.hours.iter().map(|s| format!("{s:.0}")).collect();
            out += &format!("{}\t{}\t{}\t{}\t{}\n", kind.word(), used.name, used.from, used.times, hours.join(","));
        }
        out
    }

    fn parse(number: i64, text: &str) -> Day {
        let mut day = Day { number, ..Day::default() };
        for line in text.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts[..] {
                ["day", first, last, longest] => {
                    day.first = first.parse().ok();
                    day.last = last.parse().unwrap_or(0.0);
                    day.longest = longest.parse().unwrap_or(0.0);
                }
                [kind @ ("program" | "site"), name, from, times, hours] if !name.is_empty() => {
                    let kind = if kind == "site" { Kind::Site } else { Kind::Program };
                    let mut used = Use { name: name.to_owned(), from: from.to_owned(), times: times.parse().unwrap_or(0), hours: [0.0; 24] };
                    for (hour, text) in used.hours.iter_mut().zip(hours.split(',')) {
                        *hour = text.parse::<f32>().unwrap_or(0.0).clamp(0.0, 3600.0);
                    }
                    day.uses.insert((kind, name.to_lowercase()), used);
                }
                _ => {}
            }
        }
        day
    }
}

// ---- the files ----------------------------------------------------------------------------

fn folder() -> PathBuf {
    crate::settings::data_dir().join("screentime")
}

fn file(number: i64) -> PathBuf {
    folder().join(format!("{}.txt", when::date(number as f64 * 86_400.0, 0)))
}

pub fn read_day(number: i64) -> Option<Day> {
    std::fs::read_to_string(file(number)).ok().map(|text| Day::parse(number, &text))
}

fn write_day(day: &Day) {
    if day.uses.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(folder());
    let path = file(day.number);
    let new = path.with_extension("new");
    if std::fs::write(&new, day.text()).is_ok() {
        let _ = std::fs::rename(&new, &path);
    }
}

/// The days there are files of, oldest first.
pub fn days_kept() -> Vec<i64> {
    let names = std::fs::read_dir(folder()).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok());
    let mut days: Vec<i64> = names
        .filter_map(|name| {
            let t = when::parse_utc(name.strip_suffix(".txt")?)?;
            Some(when::day_number(t, 0))
        })
        .collect();
    days.sort_unstable();
    days
}

// ---- what is going on now -----------------------------------------------------------------

/// What the page shows beside the files.
#[derive(Clone, Debug, Default)]
pub struct Now {
    pub today: Day,
    /// Somebody uses the PC.
    pub counting: bool,
    /// Seconds since the last break.
    pub stretch: f32,
    /// What is in front, and the website in it.
    pub program: String,
    pub site: String,
}

pub type Hub = Arc<Mutex<Now>>;

pub fn hub() -> &'static Hub {
    static HUB: std::sync::OnceLock<Hub> = std::sync::OnceLock::new();
    // for pictures: "Visual Studio Code|github.com" stands in front
    #[cfg(feature = "samples")]
    if let Some((program, site)) = std::env::var("PULSE_SAMPLE_FRONT_NOW").ok().as_deref().and_then(|text| text.split_once('|')) {
        return HUB.get_or_init(|| Arc::new(Mutex::new(Now { counting: true, program: program.to_owned(), site: site.to_owned(), ..Now::default() })));
    }
    HUB.get_or_init(Hub::default)
}

/// Deletes everything that was counted.
pub fn delete_all() {
    for day in days_kept() {
        let _ = std::fs::remove_file(file(day));
    }
    let _ = std::fs::remove_dir(folder());
    if let Ok(mut now) = hub().lock() {
        now.today = Day { number: now.today.number, ..Day::default() };
        now.stretch = 0.0;
    }
}

/// Takes one program or website out of every day.
pub fn forget(kind: Kind, name: &str) {
    let key = (kind, name.to_lowercase());
    for number in days_kept() {
        if let Some(mut day) = read_day(number) {
            if day.uses.remove(&key).is_some() {
                write_day(&day);
            }
        }
    }
    if let Ok(mut now) = hub().lock() {
        now.today.uses.remove(&key);
    }
}

/// Without a touch for this long somebody has taken a break.
const BREAK_S: f32 = 300.0;

/// Counts on the thread of the sampler, once per reading.
#[derive(Default)]
pub struct Keeper {
    eyes: Eyes,
    last: f64,
    saved: f64,
    /// Seconds without use.
    away: f32,
    before: (String, String),
    /// Day numbers on which the reminder of the daily goal has come, and the stretch at the last one
    /// about a break.
    goal_told: i64,
    break_told: f32,
    begun: bool,
    /// Something was counted since the last time on disk.
    changed: bool,
}

/// What to remind the user of.
#[derive(Debug, PartialEq)]
pub enum Reminder {
    Goal(f32),
    Break(f32),
}

impl Keeper {
    pub fn tick(&mut self, now: f64, set: &UserSettings, offset: i64) {
        if !set.screen_on {
            if self.begun {
                save_now();
                *self = Keeper::default();
                if let Ok(mut state) = hub().lock() {
                    state.counting = false;
                }
            }
            return;
        }
        let seen = self.eyes.look(set.screen_sites);
        let Ok(mut state) = hub().lock() else { return };
        let today = when::day_number(now, offset);
        if !self.begun || state.today.number != today {
            if self.begun {
                write_day(&state.today);
            }
            state.today = read_day(today).unwrap_or(Day { number: today, ..Day::default() });
            tidy(today, set.screen_days as i64);
            self.begun = true;
        }
        let second = (now + offset as f64).rem_euclid(86_400.0);
        let reminder = self.count(&mut state, seen, now, second, set);
        self.changed |= state.counting;
        drop(state);
        match reminder {
            Some(Reminder::Goal(seconds)) => {
                let words = format!("{} at the screen today. That is the time you have set for a day.", crate::widgets::fmt_duration(seconds as f64));
                crate::tray::notify("Enough for today?", &words, crate::alerts::Level::Info);
            }
            Some(Reminder::Break(seconds)) => {
                let words = format!("{} without a break. Look into the distance, stretch, drink something.", crate::widgets::fmt_duration(seconds as f64));
                crate::tray::notify("Time for a break", &words, crate::alerts::Level::Info);
            }
            None => {}
        }
        const SAVE_EVERY_S: f64 = 60.0;
        if self.changed && (now - self.saved).abs() > SAVE_EVERY_S {
            self.changed = false;
            self.saved = now;
            save_now();
        }
    }

    /// Adds the time since the last look.
    fn count(&mut self, state: &mut Now, seen: Option<Seen>, now: f64, second: f64, set: &UserSettings) -> Option<Reminder> {
        /// A longer gap is a PC that slept.
        const GAP_S: f64 = 20.0;
        let gap = now - std::mem::replace(&mut self.last, now);
        let passed = if (0.0..GAP_S).contains(&gap) { gap as f32 } else { 0.0 };
        let away = if passed == 0.0 && gap > GAP_S { gap as f32 } else { passed };
        let used = seen.filter(|seen| seen.held || seen.untouched < set.screen_idle_min as f32 * 60.0);
        state.counting = used.is_some();
        let Some(seen) = used else {
            self.away += away;
            if self.away >= BREAK_S {
                state.stretch = 0.0;
                self.break_told = 0.0;
            }
            state.program.clear();
            state.site.clear();
            self.before = Default::default();
            return None;
        };
        if away > passed {
            // it slept in between
            state.stretch = 0.0;
        }
        self.away = 0.0;
        state.stretch += passed;
        let left_out = |name: &str| set.screen_not.iter().any(|not| not.eq_ignore_ascii_case(name));
        let day = &mut state.today;
        day.first.get_or_insert(second as f32);
        day.last = second as f32;
        day.longest = day.longest.max(state.stretch);
        let hour = (second / 3600.0) as usize % 24;
        let mut add = |kind: Kind, name: &str, from: &str, before: &str| {
            if name.is_empty() || left_out(name) {
                return;
            }
            let used = day.uses.entry((kind, name.to_lowercase())).or_insert_with(|| Use { name: name.to_owned(), from: from.to_owned(), ..Use::default() });
            used.hours[hour] = (used.hours[hour] + passed).min(3600.0);
            used.times += (before != name) as u32;
            if used.from.is_empty() {
                used.from = from.to_owned();
            }
        };
        add(Kind::Program, &seen.program, &seen.path, &self.before.0);
        add(Kind::Site, &seen.site, &seen.program, &self.before.1);
        self.before = (seen.program.clone(), seen.site.clone());
        state.program = seen.program;
        state.site = seen.site;

        let total = state.today.seconds();
        if set.screen_goal_min > 0 && total >= set.screen_goal_min as f32 * 60.0 && self.goal_told != state.today.number {
            self.goal_told = state.today.number;
            return Some(Reminder::Goal(total));
        }
        let pause = set.screen_break_min as f32 * 60.0;
        if pause > 0.0 && state.stretch - self.break_told >= pause {
            self.break_told = state.stretch;
            return Some(Reminder::Break(state.stretch));
        }
        None
    }

}

/// Writes today to disk; also when Pulse or Windows is closing.
pub fn save_now() {
    let today = hub().lock().map(|state| state.today.clone());
    if let Ok(day) = today {
        write_day(&day);
    }
}

/// Removes the days that are older than wanted.
fn tidy(today: i64, keep: i64) {
    for day in days_kept().into_iter().filter(|day| today - day > keep) {
        let _ = std::fs::remove_file(file(day));
    }
}

pub fn can_see_sites() -> bool {
    front::CAN_SEE_SITES
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(program: &str, site: &str) -> Option<Seen> {
        Some(Seen { program: program.to_owned(), path: format!("C:\\{program}.exe"), site: site.to_owned(), untouched: 1.0, held: false })
    }

    fn settings() -> UserSettings {
        UserSettings { screen_on: true, screen_idle_min: 3, ..UserSettings::default() }
    }

    /// Lets time pass in steps of two seconds.
    fn pass(keeper: &mut Keeper, state: &mut Now, from: f64, seconds: f64, set: &UserSettings, what: impl Fn() -> Option<Seen>) -> Vec<Reminder> {
        let steps = (seconds / 2.0) as usize;
        (1..=steps).filter_map(|i| keeper.count(state, what(), from + i as f64 * 2.0, (from + i as f64 * 2.0).rem_euclid(86_400.0), set)).collect()
    }

    #[test]
    fn time_goes_to_what_is_in_front() {
        let (mut keeper, mut state, set) = (Keeper::default(), Now::default(), settings());
        let ten = 10.0 * 3600.0;
        keeper.last = ten;
        pass(&mut keeper, &mut state, ten, 600.0, &set, || seen("Code", ""));
        pass(&mut keeper, &mut state, ten + 600.0, 300.0, &set, || seen("Chrome", "github.com"));
        pass(&mut keeper, &mut state, ten + 900.0, 60.0, &set, || seen("Code", ""));
        let of = |kind: Kind, name: &str| state.today.uses.get(&(kind, name.to_owned())).cloned().unwrap_or_default();
        assert_eq!((of(Kind::Program, "code").seconds(), of(Kind::Program, "code").times), (660.0, 2));
        assert_eq!((of(Kind::Program, "chrome").seconds(), of(Kind::Site, "github.com").seconds()), (300.0, 300.0));
        assert_eq!((state.today.seconds(), of(Kind::Program, "code").hours[10], state.today.longest), (960.0, 660.0, 960.0));
        assert_eq!((state.today.first, state.today.last), (Some(ten as f32 + 2.0), ten as f32 + 960.0));
    }

    #[test]
    fn breaks_and_sleep_are_not_counted() {
        let (mut keeper, mut state, set) = (Keeper::default(), Now::default(), settings());
        keeper.last = 1000.0;
        pass(&mut keeper, &mut state, 1000.0, 100.0, &set, || seen("Code", ""));
        // nobody has touched anything for longer than three minutes
        let alone = || seen("Code", "").map(|seen| Seen { untouched: 200.0, ..seen });
        pass(&mut keeper, &mut state, 1100.0, 100.0, &set, alone);
        assert_eq!((state.today.seconds(), state.counting, state.stretch), (100.0, false, 100.0));
        // a film keeps the screen on
        let film = || alone().map(|seen| Seen { held: true, ..seen });
        pass(&mut keeper, &mut state, 1200.0, 50.0, &set, film);
        assert_eq!((state.today.seconds(), state.counting, state.stretch), (150.0, true, 150.0));
        // the lock screen, for longer than a break takes
        pass(&mut keeper, &mut state, 1250.0, 400.0, &set, || None);
        assert_eq!((state.today.seconds(), state.stretch), (150.0, 0.0));
        // the PC slept for an hour: nothing of it counts, and it was a break
        pass(&mut keeper, &mut state, 1650.0, 60.0, &set, || seen("Code", ""));
        keeper.count(&mut state, seen("Code", ""), 1710.0 + 3600.0, 5310.0, &set);
        assert_eq!((state.today.seconds(), state.stretch, state.today.longest), (210.0, 0.0, 150.0));
    }

    #[test]
    fn what_is_left_out_stays_out() {
        let (mut keeper, mut state) = (Keeper::default(), Now::default());
        let set = UserSettings { screen_not: vec!["secret.org".to_owned(), "KeePass".to_owned()], ..settings() };
        pass(&mut keeper, &mut state, 0.0, 100.0, &set, || seen("keepass", ""));
        pass(&mut keeper, &mut state, 100.0, 100.0, &set, || seen("Firefox", "secret.org"));
        let names: Vec<&str> = state.today.uses.values().map(|used| used.name.as_str()).collect();
        assert_eq!(names, ["Firefox"]);
    }

    #[test]
    fn reminders_come_once() {
        let (mut keeper, mut state) = (Keeper::default(), Now::default());
        state.today.number = 20_812;
        let set = UserSettings { screen_goal_min: 5, screen_break_min: 2, ..settings() };
        let told = pass(&mut keeper, &mut state, 0.0, 420.0, &set, || seen("Code", ""));
        let goals = told.iter().filter(|r| matches!(r, Reminder::Goal(_))).count();
        assert_eq!((goals, told.len()), (1, 4), "{told:?}");
    }

    #[test]
    fn a_day_survives_its_file() {
        let mut day = Day { number: 20_812, first: Some(30_000.0), last: 60_000.0, longest: 4_000.0, ..Day::default() };
        let mut hours = [0.0; 24];
        (hours[8], hours[23]) = (3600.0, 12.0);
        for (kind, name, from) in [(Kind::Program, "Code", "C:\\Code.exe"), (Kind::Site, "github.com", "Chrome")] {
            day.uses.insert((kind, name.to_lowercase()), Use { name: name.to_owned(), from: from.to_owned(), times: 3, hours });
        }
        assert_eq!(Day::parse(20_812, &day.text()), day);
        // broken lines are left out
        assert_eq!(Day::parse(1, "day\t\t0\t0\nprogram\tx\nnonsense").uses.len(), 0);
        assert!(file(20_812).to_string_lossy().ends_with("2026-12-25.txt"));
    }
}
