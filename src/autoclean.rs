//! Cleaning on a schedule: at the chosen hour the chosen caches go, without a question and without a
//! window. When the PC is off at that hour it happens some minutes after the next start of Pulse; a game
//! that fills the screen and, unless the user wants otherwise, a GPU job are waited for.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use crate::alerts::{self, Entry, Level};
use crate::cleaner::{self, CleanResult, Kind};
use crate::engine::{self, Services};
use crate::settings::UserSettings;
use crate::widgets::{fmt_bytes, group_thousands};
use crate::when;

/// Pulse has just started, and so perhaps has the PC: everybody wants the drive then.
const SETTLE_S: f64 = 240.0;
/// How often to ask whether it is time.
const LOOK_S: f64 = 20.0;
/// Cleanings that are remembered.
const KEEP: usize = 100;

/// One cleaning, by itself or by hand.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub t: f64,
    pub by_itself: bool,
    pub freed: u64,
    pub files: u32,
    /// Bytes for each kind, the largest first.
    pub parts: Vec<(Kind, u64)>,
}

impl Done {
    fn of(result: &CleanResult, t: f64, by_itself: bool) -> Done {
        let mut parts: Vec<(Kind, u64)> = result.per_kind.iter().filter(|(_, bytes, _)| *bytes > 0).map(|(kind, bytes, _)| (*kind, *bytes)).collect();
        parts.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        Done { t, by_itself, freed: result.freed, files: result.removed, parts }
    }

    fn line(&self) -> String {
        let parts: Vec<String> = self.parts.iter().map(|(kind, bytes)| format!("{}={bytes}", kind.key())).collect();
        format!("{:.0}\t{}\t{}\t{}\t{}", self.t, if self.by_itself { "itself" } else { "hand" }, self.freed, self.files, parts.join(","))
    }

    fn parse(line: &str) -> Option<Done> {
        let words: Vec<&str> = line.split('\t').collect();
        let [t, way, freed, files, parts] = words[..] else { return None };
        let parts = parts.split(',').filter_map(|part| part.split_once('=')).filter_map(|(kind, bytes)| Some((Kind::from_key(kind)?, bytes.parse().ok()?)));
        Some(Done { t: t.parse().ok()?, by_itself: way == "itself", freed: freed.parse().ok()?, files: files.parse().ok()?, parts: parts.collect() })
    }

    /// "Temporary files 3.1 GiB, browser caches 1.1 GiB"
    pub fn in_words(&self) -> String {
        let parts: Vec<String> = self.parts.iter().enumerate().map(|(i, (kind, bytes))| format!("{} {}", if i == 0 { kind.label().to_owned() } else { kind.label().to_lowercase() }, fmt_bytes(*bytes))).collect();
        parts.join(", ")
    }
}

// ---- what was done ------------------------------------------------------------------------------

/// Newest first; None until the file has been read.
static PAST: Mutex<Option<Vec<Done>>> = Mutex::new(None);

fn file() -> PathBuf {
    crate::settings::data_dir().join("clean.txt")
}

fn with_past<T>(act: impl FnOnce(&mut Vec<Done>) -> T) -> Option<T> {
    let mut past = PAST.lock().ok()?;
    let past = past.get_or_insert_with(|| {
        let text = std::fs::read_to_string(file()).unwrap_or_default();
        text.lines().filter_map(Done::parse).collect()
    });
    Some(act(past))
}

/// The newest cleanings.
pub fn past(count: usize) -> Vec<Done> {
    with_past(|past| past.iter().take(count).cloned().collect()).unwrap_or_default()
}

/// Writes a cleaning down; also one that was started by hand.
pub fn note(result: &CleanResult, by_itself: bool) -> Done {
    let done = Done::of(result, when::now(), by_itself);
    if !engine::get().is_some_and(|services| services.persist) {
        return done;
    }
    let lines = with_past(|past| {
        past.insert(0, done.clone());
        past.truncate(KEEP);
        past.iter().map(Done::line).collect::<Vec<_>>().join("\n")
    });
    if let Some(lines) = lines {
        let new = file().with_extension("new");
        if std::fs::write(&new, lines + "\n").is_ok() {
            let _ = std::fs::rename(&new, file());
        }
    }
    done
}

// ---- when ---------------------------------------------------------------------------------------

/// Days from one cleaning to the next; None when it is switched off.
pub fn days(schedule: &str) -> Option<i64> {
    match schedule {
        "daily" => Some(1),
        "weekly" => Some(7),
        "monthly" => Some(30),
        _ => None,
    }
}

/// When the next one is due. `since`: when the schedule was switched on.
fn due(schedule: &str, hour: u32, last: Option<f64>, since: f64, utc_offset: i64) -> Option<f64> {
    let days = days(schedule)?;
    let at = |day: i64| (day * 86_400 - utc_offset) as f64 + hour as f64 * 3600.0;
    match last.filter(|last| *last >= since) {
        Some(last) => Some(at(when::day_number(last, utc_offset) + days)),
        // the first time the clock shows that hour
        None => Some(at(when::day_number(since, utc_offset))).map(|today| if today > since { today } else { today + 86_400.0 }),
    }
}

/// The next cleaning as the settings are now.
pub fn next(set: &UserSettings, utc_offset: i64) -> Option<f64> {
    let last = with_past(|past| past.iter().find(|done| done.by_itself).map(|done| done.t)).flatten();
    due(&set.clean_schedule, set.clean_hour, last, set.clean_since, utc_offset)
}

pub fn kinds(set: &UserSettings) -> Vec<Kind> {
    Kind::ALL.into_iter().filter(|kind| kind.may_go_by_itself() && set.clean_kinds.iter().any(|key| key == kind.key())).collect()
}

// ---- doing it -----------------------------------------------------------------------------------

/// The run that is under way: its own hub, so that the page keeps what it has found.
static RUN: Mutex<Option<cleaner::Hub>> = Mutex::new(None);

pub fn running() -> bool {
    RUN.lock().is_ok_and(|run| run.is_some())
}

/// Asked with every reading; looks now and then.
#[derive(Default)]
pub struct Keeper {
    begun: f64,
    looked: f64,
}

impl Keeper {
    pub fn tick(&mut self, services: &'static Services, set: &UserSettings, gpu_job: bool) {
        let now = when::now();
        if self.begun == 0.0 {
            self.begun = now;
        }
        if days(&set.clean_schedule).is_none() || now - self.looked < LOOK_S {
            return;
        }
        self.looked = now;
        let settle = std::env::var("PULSE_CLEAN_SETTLE").ok().and_then(|s| s.parse().ok()).unwrap_or(SETTLE_S);
        let held_up = now - self.begun < settle || (gpu_job && !set.clean_in_training) || crate::sources::win::full_screen_program().is_some();
        let is_due = next(set, services.utc_offset).is_some_and(|due| now >= due);
        let kinds = kinds(set);
        if is_due && !held_up && !kinds.is_empty() {
            start(services, kinds);
        }
    }
}

/// Cleans these kinds on a thread of its own and says how it went.
pub fn start(services: &'static Services, kinds: Vec<Kind>) {
    let hub = cleaner::new_hub();
    {
        let Ok(mut run) = RUN.lock() else { return };
        if run.is_some() {
            return;
        }
        *run = Some(hub.clone());
    }
    let work = move || {
        let calm = |busy: &dyn Fn(&cleaner::State) -> bool| {
            while hub.lock().is_ok_and(|state| busy(&state)) {
                std::thread::sleep(Duration::from_millis(250));
            }
        };
        cleaner::start_scan_of(&hub, services.ctx.clone(), kinds.clone());
        calm(&|state| state.scanning);
        if let Ok(mut state) = hub.lock() {
            for kind in Kind::ALL {
                state.on.insert(kind, kinds.contains(&kind));
            }
        }
        cleaner::start_clean(&hub, services.ctx.clone(), false);
        calm(&|state| state.cleaning);
        // nothing to clean is a result, too
        let result = hub.lock().ok().and_then(|state| state.last_clean.clone()).unwrap_or_default();
        let done = note(&result, true);
        let text = if done.files == 0 {
            "There was nothing to clean.".to_owned()
        } else {
            format!("{} freed, {} files. {}.", fmt_bytes(done.freed), group_thousands(done.files as u64), done.in_words())
        };
        let entry = Entry { t: done.t, rule: "clean_done".to_owned(), level: Level::Good, title: "Scheduled cleaning finished".to_owned(), text, told: done.files > 0, ..Entry::default() };
        alerts::push(&services.alerts, &engine::settings(), services.persist, entry);
        if let Ok(mut run) = RUN.lock() {
            *run = None;
        }
        services.ctx.request_repaint();
    };
    if std::thread::Builder::new().name("clean by itself".to_owned()).spawn(work).is_err() {
        if let Ok(mut run) = RUN.lock() {
            *run = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-23, a Wednesday, at this hour of a place five hours ahead of Greenwich.
    fn at(day: u32, hour: f64) -> f64 {
        when::unix(2026, 12, day, hour * 3600.0, 5 * 3600)
    }

    #[test]
    fn the_next_time_is_worked_out() {
        const HERE: i64 = 5 * 3600;
        // switched on at noon: tonight for an hour that is still ahead, else tomorrow
        assert_eq!(due("daily", 21, None, at(23, 12.0), HERE), Some(at(23, 21.0)));
        assert_eq!(due("daily", 3, None, at(23, 12.0), HERE), Some(at(24, 3.0)));
        assert_eq!(due("weekly", 3, Some(at(24, 3.01)), at(23, 12.0), HERE), Some(at(31, 3.0)));
        // caught up in the afternoon: the day after that counts from then
        assert_eq!(due("daily", 3, Some(at(25, 15.0)), at(23, 12.0), HERE), Some(at(26, 3.0)));
        // switched off and on again since the last one
        assert_eq!(due("monthly", 3, Some(at(1, 3.0)), at(23, 12.0), HERE), Some(at(24, 3.0)));
        assert_eq!(due("off", 3, None, at(23, 12.0), HERE), None);
    }

    #[test]
    fn cleanings_survive_the_file() {
        let result = CleanResult { freed: 5 << 20, removed: 12, per_kind: vec![(Kind::Temp, 1 << 20, 4), (Kind::Browser, 4 << 20, 8), (Kind::Shader, 0, 0)], ..CleanResult::default() };
        let done = Done::of(&result, 1000.0, true);
        assert_eq!(done.parts, [(Kind::Browser, 4 << 20), (Kind::Temp, 1 << 20)]);
        assert_eq!(Done::parse(&done.line()), Some(done.clone()));
        assert_eq!(done.in_words(), "Browser caches 4 MiB, temporary files 1 MiB");
        assert_eq!(Done::parse("nonsense"), None);
    }

    #[test]
    fn nothing_that_needs_eyes_goes_by_itself() {
        let set = UserSettings { clean_kinds: Kind::ALL.iter().map(|kind| kind.key().to_owned()).collect(), ..UserSettings::default() };
        let kinds = kinds(&set);
        assert!(kinds.contains(&Kind::Temp) && !kinds.contains(&Kind::Duplicates) && !kinds.contains(&Kind::Installers) && !kinds.contains(&Kind::Dumps));
    }
}
