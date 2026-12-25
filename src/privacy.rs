//! Camera, microphone and place: which program used them, when and for how long, and a message the
//! moment one begins. The system itself only remembers the last use of every program; Pulse writes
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

    fn line(&self) -> String {
        let clean = |text: &str| text.replace(['\t', '\n', '\r'], " ");
        let until = self.until.map(|t| format!("{t:.1}")).unwrap_or_default();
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

/// Every use that is known of, the oldest first.
#[derive(Clone, Debug, Default)]
pub struct Book {
    pub uses: Vec<Use>,
}

/// What has changed since the last look.
#[derive(Clone, Debug, PartialEq)]
enum News {
    Began(Use),
    Ended,
}

impl Book {
    /// So many uses and so many days are kept.
    const MOST: usize = 4_000;
    const DAYS: f64 = 90.0;
    /// Two times that mean the same moment.
    const SAME: f64 = 1.0;

    fn parse(text: &str) -> Book {
        Book { uses: text.lines().filter_map(Use::parse).collect() }
    }

    fn text(&self) -> String {
        self.uses.iter().map(Use::line).collect()
    }

    pub fn now(&self) -> impl Iterator<Item = &Use> {
        self.uses.iter().filter(|used| used.until.is_none())
    }

    /// Takes over what the system says about the last use of every program.
    fn follow(&mut self, seen: Vec<Use>, now: f64) -> Vec<News> {
        let mut news = Vec::new();
        for used in seen {
            let last = self.uses.iter_mut().rev().find(|known| known.same(&used));
            match last {
                Some(known) if (known.since - used.since).abs() < Self::SAME => {
                    if known.until != used.until {
                        if known.until.is_none() {
                            news.push(News::Ended);
                        }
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
            } else {
                news.push(News::Ended);
            }
            self.uses.push(used);
        }
        if !news.is_empty() {
            self.uses.retain(|used| used.until.is_none_or(|until| now - until < Self::DAYS * 86_400.0));
            self.uses.sort_by(|a, b| a.since.total_cmp(&b.since));
            let over = self.uses.len().saturating_sub(Self::MOST);
            self.uses.drain(..over);
        }
        news
    }

    /// Seconds of use of one kind since a moment, by all programs together.
    pub fn seconds(&self, sense: Sense, from: f64, now: f64) -> f64 {
        self.uses.iter().filter(|used| used.sense == sense).map(|used| (used.until.unwrap_or(now) - used.since.max(from)).max(0.0)).sum()
    }

    pub fn count(&self, sense: Sense, from: f64) -> usize {
        self.uses.iter().filter(|used| used.sense == sense && used.until.is_none_or(|until| until >= from)).count()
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
        let book = std::fs::read_to_string(file()).map(|text| Book::parse(&text)).unwrap_or_default();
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
        state.book.uses.retain(|used| used.until.is_none());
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

/// Waits for changes as long as Pulse runs. Between them the thread sleeps inside the system.
pub fn start_watching(services: &'static Services) {
    if !sensors::AVAILABLE {
        return;
    }
    let work = move || {
        let mut told: HashMap<(Sense, String), f64> = HashMap::new();
        let mut watch = sensors::Watch::new();
        let mut first = true;
        loop {
            let set = engine::settings();
            if set.privacy_on {
                let (seen, now) = (sensors::uses(), when::now());
                let news = match hub().lock() {
                    Ok(mut state) => {
                        let news = state.book.follow(seen, now);
                        if !news.is_empty() {
                            state.version += 1;
                            save(&state.book);
                        }
                        news
                    }
                    Err(_) => return,
                };
                for began in news.into_iter().filter_map(|news| if let News::Began(used) = news { Some(used) } else { None }) {
                    // what began long before Pulse did is no news
                    if !first || now - began.since < 60.0 {
                        tell(services, &set, &began, &mut told, now);
                    }
                }
                first = false;
                services.ctx.request_repaint();
            }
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
        Book { uses: made.collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(program: &str, since: f64, until: Option<f64>) -> Use {
        Use { sense: Sense::Camera, program: program.to_owned(), name: program.to_owned(), since, until }
    }

    #[test]
    fn every_use_is_written_down_once() {
        let mut book = Book::default();
        // on the first look the system knows of an old use
        assert_eq!(book.follow(vec![used("a", 100.0, Some(150.0))], 1000.0), [News::Ended]);
        assert_eq!(book.follow(vec![used("a", 100.2, Some(150.0))], 1010.0), []);
        // it begins, goes on and ends
        assert_eq!(book.follow(vec![used("A", 1020.0, None)], 1020.0), [News::Began(used("A", 1020.0, None))]);
        assert_eq!(book.follow(vec![used("a", 1020.0, None)], 1030.0), []);
        assert_eq!(book.now().count(), 1);
        assert_eq!(book.follow(vec![used("a", 1020.0, Some(1080.0))], 1080.0), [News::Ended]);
        assert_eq!((book.uses.len(), book.now().count()), (2, 0));
        assert_eq!(book.seconds(Sense::Camera, 0.0, 2000.0), 110.0);
        assert_eq!(book.seconds(Sense::Camera, 1050.0, 2000.0), 30.0);
        assert_eq!((book.count(Sense::Camera, 1000.0), book.count(Sense::Microphone, 0.0)), (1, 0));
    }

    #[test]
    fn a_missed_end_is_not_later_than_the_next_beginning() {
        let mut book = Book { uses: vec![used("a", 100.0, None)] };
        book.follow(vec![used("a", 500.0, None)], 510.0);
        assert_eq!(book.uses, [used("a", 100.0, Some(500.0)), used("a", 500.0, None)]);
        // an answer from before is not taken for a new use
        assert_eq!(book.follow(vec![used("a", 300.0, Some(310.0))], 520.0), []);
    }

    #[test]
    fn the_file_is_read_back() {
        let book = Book { uses: vec![used(r"C:\a b\c.exe", 100.5, Some(101.0)), used("App_x", 200.0, None)] };
        assert_eq!(Book::parse(&book.text()).uses, book.uses);
        assert!(Book::parse("camera\tx\t\ta\tb\nnothing\n").uses.is_empty());
    }

    #[test]
    fn old_uses_go() {
        let mut book = Book { uses: vec![used("old", 0.0, Some(10.0))] };
        book.follow(vec![used("new", 100.0 * 86_400.0, None)], 100.0 * 86_400.0);
        assert_eq!(book.uses.len(), 1);
        assert_eq!(book.uses[0].program, "new");
    }
}
