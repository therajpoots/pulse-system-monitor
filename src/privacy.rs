//! Camera, microphone and place: which program used them, when and for how long, and a message the
//! moment one begins. The system itself remembers at most the last use of every program; Pulse writes
//! down each one it sees, in a small text file next to the settings. Nothing of what a camera or a
//! microphone picks up is ever touched.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::alerts::{self, Entry, Level};
use crate::engine::{self, Services};
use crate::icons::Icon;
use crate::settings::UserSettings;
use crate::sources::sensors;
use crate::when;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sense {
    Camera,
    Microphone,
    Place,
}

impl Sense {
    pub const ALL: [Sense; 3] = [Sense::Camera, Sense::Microphone, Sense::Place];

    pub fn key(self) -> &'static str {
        match self {
            Sense::Camera => "camera",
            Sense::Microphone => "microphone",
            Sense::Place => "place",
        }
    }

    fn from_key(key: &str) -> Option<Sense> {
        Sense::ALL.into_iter().find(|sense| sense.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Sense::Camera => "Camera",
            Sense::Microphone => "Microphone",
            Sense::Place => "Location",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Sense::Camera => Icon::Camera,
            Sense::Microphone => Icon::Microphone,
            Sense::Place => Icon::Pin,
        }
    }
}

/// One program used one of them once.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub sense: Sense,
    /// The program file, or the family name of an app from the Store.
    pub program: String,
    /// As it is shown.
    pub name: String,
    pub since: f64,
    /// None while it goes on.
    pub until: Option<f64>,
}

impl Use {
    pub fn seconds(&self, now: f64) -> f64 {
        (self.until.unwrap_or(now) - self.since).max(0.0)
    }

    fn same(&self, other: &Use) -> bool {
        self.sense == other.sense && self.program.eq_ignore_ascii_case(&other.program)
    }

    /// One that still goes on stands there with the time of the last look, marked by "~".
    fn line(&self, looked: f64) -> String {
        let clean = |text: &str| text.replace(['\t', '\n', '\r'], " ");
        let until = self.until.map_or_else(|| format!("~{looked:.1}"), |t| format!("{t:.1}"));
        format!("{}\t{:.1}\t{until}\t{}\t{}\n", self.sense.key(), self.since, clean(&self.name), clean(&self.program))
    }

    fn parse(line: &str) -> Option<Use> {
        let mut parts = line.splitn(5, '\t');
        Some(Use {
            sense: Sense::from_key(parts.next()?)?,
            since: parts.next()?.parse().ok()?,
            until: parts.next()?.parse().ok(),
            name: parts.next()?.to_owned(),
            program: parts.next()?.to_owned(),
        })
    }
}

/// What one look at the system shows.
#[derive(Debug, Default)]
pub struct Seen {
    /// Who uses what at this moment: the program as in [`Use`], and what it is called.
    pub going_on: Vec<(Sense, String, String)>,
    /// What the system itself has written down, where it does: the last use of every program.
    pub noted: Vec<Use>,
}

/// Every use that is known of, the oldest first.
#[derive(Clone, Debug, Default)]
pub struct Book {
    pub uses: Vec<Use>,
    /// When it was looked last.
    looked: f64,
    /// Nothing from before comes back, although the system still knows it.
    forgotten: f64,
}

/// What has changed since the last look.
#[derive(Clone, Debug, PartialEq)]
enum News {
    Began(Use),
    Changed,
}

impl Book {
    /// So many uses and so many days are kept.
    const MOST: usize = 4_000;
    const DAYS: f64 = 365.0;
    /// Two beginnings that mean the same one: what is only seen is seen a little later.
    const SAME: f64 = 5.0;
    /// After a longer gap Pulse was closed or the PC slept, and nobody knows what happened then.
    const GAP: f64 = 400.0;
    const FORGOTTEN: &'static str = "forgotten\t";

    fn parse(text: &str) -> Book {
        let number = |text: &str| text.trim().parse::<f64>().ok();
        let looked = text.lines().filter_map(|line| number(line.split('\t').nth(2)?.strip_prefix('~')?)).fold(0.0, f64::max);
        let forgotten = text.lines().find_map(|line| number(line.strip_prefix(Self::FORGOTTEN)?)).unwrap_or(0.0);
        Book { uses: text.lines().filter_map(Use::parse).collect(), looked, forgotten }
    }

    fn text(&self) -> String {
        let first = if self.forgotten > 0.0 { format!("{}{:.1}\n", Self::FORGOTTEN, self.forgotten) } else { String::new() };
        first + &self.uses.iter().map(|used| used.line(self.looked)).collect::<String>()
    }

    pub fn now(&self) -> impl Iterator<Item = &Use> {
        self.uses.iter().filter(|used| used.until.is_none())
    }

    fn forget(&mut self, now: f64) {
        self.uses.retain(|used| used.until.is_none());
        self.forgotten = now;
    }

    /// Takes over what a look at the system has shown.
    fn follow(&mut self, seen: Seen, now: f64) -> Vec<News> {
        let mut news = Vec::new();
        let mut alive: Vec<(Sense, String)> = Vec::new();
        for used in seen.noted {
            if used.until.is_none() {
                alive.push((used.sense, used.program.clone()));
            }
            let last = self.uses.iter_mut().rev().find(|known| known.same(&used));
            match last {
                Some(known) if (known.since - used.since).abs() < Self::SAME => {
                    if known.until != used.until {
                        news.push(News::Changed);
                        known.until = used.until;
                    }
                    known.name = used.name;
                    continue;
                }
                // an older one than the last that is known
                Some(known) if known.since > used.since => continue,
                // its end was missed: it cannot have been later than the beginning of the next
                Some(known) if known.until.is_none() => known.until = Some(used.since),
                _ => {}
            }
            if used.until.is_none() {
                news.push(News::Began(used.clone()));
            } else if used.since < self.forgotten {
                continue;
            } else {
                news.push(News::Changed);
            }
            self.uses.push(used);
        }
        for (sense, program, name) in seen.going_on {
            let used = Use { sense, program, name, since: now, until: None };
            alive.push((used.sense, used.program.clone()));
            let last = self.uses.iter().rev().find(|known| known.same(&used));
            // it goes on, or the system has just written down its end
            if last.is_none_or(|known| known.until.is_some_and(|until| now - until > Self::SAME)) {
                news.push(News::Began(used.clone()));
                self.uses.push(used);
            }
        }
        // whatever nobody confirms has ended: just now, or at the last look before the gap
        let ended = if now - self.looked < Self::GAP { now } else { self.looked };
        for used in self.uses.iter_mut().filter(|used| used.until.is_none()) {
            if !alive.iter().any(|(sense, program)| *sense == used.sense && program.eq_ignore_ascii_case(&used.program)) {
                used.until = Some(ended.max(used.since));
                news.push(News::Changed);
            }
        }
        self.looked = now;
        if !news.is_empty() {
            self.uses.retain(|used| used.until.is_none_or(|until| now - until < Self::DAYS * 86_400.0));
            self.uses.sort_by(|a, b| a.since.total_cmp(&b.since));
            let over = self.uses.len().saturating_sub(Self::MOST);
            self.uses.drain(..over);
        }
        news
    }
}

#[derive(Default)]
pub struct State {
    pub book: Book,
    /// Goes up with every change.
    pub version: u64,
}

pub fn hub() -> &'static Arc<Mutex<State>> {
    static HUB: OnceLock<Arc<Mutex<State>>> = OnceLock::new();
    HUB.get_or_init(|| {
        #[cfg(feature = "samples")]
        if std::env::var_os("PULSE_SAMPLE_PRIVACY").is_some() {
            return Arc::new(Mutex::new(State { book: samples::book(when::now()), version: 1 }));
        }
        let mut book = std::fs::read_to_string(file()).map(|text| Book::parse(&text)).unwrap_or_default();
        if !sensors::listed() {
            // from before the system closed its list; nobody can add to it any more
            book.uses.retain(|used| used.sense != Sense::Place);
        }
        Arc::new(Mutex::new(State { book, version: 0 }))
    })
}

fn file() -> PathBuf {
    crate::settings::data_dir().join("privacy.txt")
}

fn save(book: &Book) {
    let (path, new) = (file(), file().with_extension("new"));
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    if std::fs::write(&new, book.text()).is_ok() {
        let _ = std::fs::rename(&new, &path);
    }
}

/// Deletes everything that was written down.
pub fn forget_all() {
    if let Ok(mut state) = hub().lock() {
        state.book.forget(when::now());
        state.version += 1;
        save(&state.book);
    }
}

/// Whether the user knows this program and does not want to hear about it.
pub fn is_known(set: &UserSettings, program: &str) -> bool {
    set.known_programs.iter().any(|known| known.eq_ignore_ascii_case(program))
}

pub fn know(set: &mut UserSettings, program: &str, on: bool) {
    set.known_programs.retain(|known| !known.eq_ignore_ascii_case(program));
    if on {
        set.known_programs.push(program.to_owned());
    }
}

/// Whether something is in use right now that the user should see at a glance.
pub fn in_use() -> bool {
    hub().lock().is_ok_and(|state| state.book.now().any(|used| used.sense != Sense::Place))
}

/// The same program switches the camera off and on again within a call: one message is enough.
const QUIET_S: f64 = 600.0;

/// What can be used here: nobody tells about the place where the system keeps its list to itself.
pub fn senses() -> &'static [Sense] {
    if sensors::listed() { &Sense::ALL } else { &[Sense::Camera, Sense::Microphone] }
}

/// While something is in use, the file is written anew after so many seconds, so that the end is
/// known when the PC loses its power.
const SAVE_S: f64 = 110.0;

/// Waits for changes as long as Pulse runs. Between them the thread sleeps inside the system.
pub fn start_watching(services: &'static Services) {
    if !sensors::AVAILABLE {
        return;
    }
    #[cfg(feature = "samples")]
    if std::env::var_os("PULSE_SAMPLE_PRIVACY").is_some() {
        return;
    }
    let work = move || {
        let mut told: HashMap<(Sense, String), f64> = HashMap::new();
        let mut watch = None;
        let mut first = true;
        let mut saved = 0.0;
        loop {
            let set = engine::settings();
            if !set.privacy_on {
                watch = None;
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
            let watch = watch.get_or_insert_with(sensors::Watch::new);
            let (mut seen, now) = (watch.look(), when::now());
            seen.noted.retain(|used| senses().contains(&used.sense));
            let news = match hub().lock() {
                Ok(mut state) => {
                    let news = state.book.follow(seen, now);
                    if !news.is_empty() {
                        state.version += 1;
                    }
                    if !news.is_empty() || now - saved > SAVE_S && state.book.now().next().is_some() {
                        saved = now;
                        save(&state.book);
                    }
                    news
                }
                Err(_) => return,
            };
            if !news.is_empty() {
                services.ctx.request_repaint();
            }
            for began in news.into_iter().filter_map(|news| if let News::Began(used) = news { Some(used) } else { None }) {
                // what began long before Pulse did is no news
                if !first || now - began.since < 60.0 {
                    tell(services, &set, &began, &mut told, now);
                }
            }
            first = false;
            watch.wait(Duration::from_secs(120));
        }
    };
    let _ = std::thread::Builder::new().name("camera and microphone".to_owned()).spawn(work);
}

fn tell(services: &Services, set: &UserSettings, used: &Use, told: &mut HashMap<(Sense, String), f64>, now: f64) {
    let rule = match used.sense {
        Sense::Camera => "camera",
        Sense::Microphone => "microphone",
        Sense::Place => return,
    };
    // the check of a PC records for five seconds when somebody presses "Record": written down, but no news
    if std::env::current_exe().is_ok_and(|own| own.display().to_string().eq_ignore_ascii_case(&used.program)) {
        return;
    }
    let key = (used.sense, used.program.to_lowercase());
    let again = told.insert(key, now).is_some_and(|before| now - before < QUIET_S);
    let title = format!("{} on: {}", used.sense.name(), used.name);
    let text = format!("{} uses the {} since {}. {}", used.name, used.sense.name().to_lowercase(), when::time(used.since, services.utc_offset), used.program);
    let entry = Entry { t: now, rule: rule.to_owned(), level: Level::Warn, title, text, told: !again && !is_known(set, &used.program) };
    alerts::push(&services.alerts, set, services.persist, entry);
}

/// Made-up uses for pictures.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    pub fn book(now: f64) -> Book {
        const PROGRAMS: [(&str, &str); 6] = [
            ("Zoom", r"C:\Users\demo\AppData\Roaming\Zoom\bin\Zoom.exe"),
            ("Discord", r"C:\Users\demo\AppData\Local\Discord\Discord.exe"),
            ("Microsoft Edge", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            ("WhatsApp", "5319275A.WhatsAppDesktop_cv1g1gvanyjgm"),
            ("OBS Studio", r"C:\Program Files\obs-studio\bin\64bit\obs64.exe"),
            ("Weather", "Microsoft.BingWeather_8wekyb3d8bbwe"),
        ];
        let hour = 3600.0;
        // program, what it used, hours ago, minutes long
        let uses: [(usize, Sense, f64, f64); 22] = [
            (0, Sense::Camera, 0.35, 0.0), (0, Sense::Microphone, 0.36, 0.0), (1, Sense::Microphone, 3.2, 95.0), (3, Sense::Microphone, 5.1, 4.0),
            (2, Sense::Camera, 7.4, 1.0), (2, Sense::Microphone, 7.4, 12.0), (5, Sense::Place, 8.0, 0.1), (4, Sense::Microphone, 21.0, 40.0),
            (0, Sense::Camera, 26.5, 52.0), (0, Sense::Microphone, 26.5, 53.0), (1, Sense::Microphone, 29.0, 180.0), (5, Sense::Place, 32.0, 0.1),
            (3, Sense::Camera, 44.0, 9.0), (3, Sense::Microphone, 44.0, 9.0), (1, Sense::Microphone, 52.0, 130.0), (0, Sense::Camera, 74.0, 61.0),
            (0, Sense::Microphone, 74.0, 61.0), (4, Sense::Camera, 80.0, 25.0), (1, Sense::Microphone, 99.0, 210.0), (2, Sense::Camera, 118.0, 6.0),
            (0, Sense::Camera, 122.0, 47.0), (0, Sense::Microphone, 122.0, 47.0),
        ];
        let made = uses.iter().rev().map(|(program, sense, ago, minutes)| {
            let (name, file) = PROGRAMS[*program];
            let since = now - ago * hour;
            Use { sense: *sense, program: file.to_owned(), name: name.to_owned(), since, until: (*minutes > 0.0).then_some(since + minutes * 60.0) }
        });
        Book { uses: made.collect(), ..Book::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(program: &str, since: f64, until: Option<f64>) -> Use {
        Use { sense: Sense::Camera, program: program.to_owned(), name: program.to_owned(), since, until }
    }

    fn noted(uses: Vec<Use>) -> Seen {
        Seen { noted: uses, going_on: Vec::new() }
    }

    fn going_on(program: &str) -> Seen {
        Seen { going_on: vec![(Sense::Camera, program.to_owned(), program.to_owned())], noted: Vec::new() }
    }

    #[test]
    fn every_use_is_written_down_once() {
        let mut book = Book::default();
        // on the first look the system knows of an old use
        assert_eq!(book.follow(noted(vec![used("a", 100.0, Some(150.0))]), 1000.0), [News::Changed]);
        assert_eq!(book.follow(noted(vec![used("a", 100.2, Some(150.0))]), 1010.0), []);
        // it begins, goes on and ends
        assert_eq!(book.follow(noted(vec![used("A", 1020.0, None)]), 1020.0), [News::Began(used("A", 1020.0, None))]);
        assert_eq!(book.follow(noted(vec![used("a", 1020.0, None)]), 1030.0), []);
        assert_eq!(book.now().count(), 1);
        assert_eq!(book.follow(noted(vec![used("a", 1020.0, Some(1080.0))]), 1080.0), [News::Changed]);
        assert_eq!((book.uses.len(), book.now().count()), (2, 0));
    }

    #[test]
    fn a_missed_end_is_not_later_than_the_next_beginning() {
        let mut book = Book { uses: vec![used("a", 100.0, None)], ..Book::default() };
        book.follow(noted(vec![used("a", 500.0, None)]), 510.0);
        assert_eq!(book.uses, [used("a", 100.0, Some(500.0)), used("a", 500.0, None)]);
        // an answer from before is not taken for a new use
        assert_eq!(book.follow(noted(vec![used("a", 300.0, Some(310.0)), used("a", 500.0, None)]), 520.0), []);
    }

    #[test]
    fn a_use_that_is_only_seen_has_a_beginning_and_an_end() {
        let mut book = Book::default();
        assert_eq!(book.follow(going_on("a"), 1000.0), [News::Began(used("a", 1000.0, None))]);
        assert_eq!(book.follow(going_on("A"), 1002.5), []);
        assert_eq!(book.follow(Seen::default(), 1100.0), [News::Changed]);
        assert_eq!(book.uses, [used("a", 1000.0, Some(1100.0))]);
        // and the next one is another
        assert_eq!(book.follow(going_on("a"), 1200.0).len(), 1);
        assert_eq!(book.uses.len(), 2);
    }

    #[test]
    fn a_use_that_is_seen_and_noted_counts_once() {
        let mut book = Book::default();
        let both = |uses: Vec<Use>| Seen { noted: uses, ..going_on("a") };
        assert_eq!(book.follow(both(vec![used("a", 998.0, None)]), 1000.0), [News::Began(used("a", 998.0, None))]);
        // the system writes down the end while the program is still in the list of the present
        assert_eq!(book.follow(both(vec![used("a", 998.0, Some(1059.0))]), 1060.0), [News::Changed]);
        assert_eq!(book.follow(noted(vec![used("a", 998.0, Some(1059.0))]), 1062.5), []);
        assert_eq!(book.uses, [used("a", 998.0, Some(1059.0))]);
        // seen first, noted later
        book.follow(going_on("b"), 2000.0);
        assert_eq!(book.follow(Seen { noted: vec![used("b", 1998.0, None)], ..going_on("b") }, 2002.5), []);
        assert_eq!(book.uses.len(), 2);
    }

    #[test]
    fn a_use_ends_at_the_last_look_when_pulse_was_closed() {
        let mut book = Book::default();
        book.follow(going_on("a"), 1000.0);
        book.follow(going_on("a"), 1100.0);
        // a new start in the middle of the use: it goes on
        let mut again = Book::parse(&book.text());
        assert_eq!(again.follow(going_on("a"), 1130.0), []);
        // the next one is hours later, and the program is gone
        let mut late = Book::parse(&again.text());
        assert_eq!(late.follow(Seen::default(), 90_000.0), [News::Changed]);
        assert_eq!(late.uses, [used("a", 1000.0, Some(1130.0))]);
    }

    #[test]
    fn what_was_forgotten_stays_so() {
        let old = used("a", 100.0, Some(150.0));
        let mut book = Book::default();
        book.follow(noted(vec![old.clone()]), 1000.0);
        book.forget(1010.0);
        let mut again = Book::parse(&book.text());
        assert_eq!(again.follow(noted(vec![old]), 1020.0), []);
        assert!(again.uses.is_empty());
        assert_eq!(again.follow(noted(vec![used("a", 1100.0, Some(1101.0))]), 1200.0), [News::Changed]);
    }

    #[test]
    fn the_file_is_read_back() {
        let book = Book { uses: vec![used(r"C:\a b\c.exe", 100.5, Some(101.0)), used("App_x", 200.0, None)], looked: 260.0, forgotten: 50.0 };
        let read = Book::parse(&book.text());
        assert_eq!((read.uses, read.looked, read.forgotten), (book.uses, 260.0, 50.0));
        assert!(Book::parse("camera\tx\t\ta\tb\nnothing\n").uses.is_empty());
    }

    #[test]
    fn old_uses_go() {
        let day = 86_400.0;
        let mut book = Book { uses: vec![used("old", 0.0, Some(10.0))], ..Book::default() };
        book.follow(noted(vec![used("new", 400.0 * day, None)]), 400.0 * day);
        assert_eq!(book.uses.len(), 1);
        assert_eq!(book.uses[0].program, "new");
    }
}
