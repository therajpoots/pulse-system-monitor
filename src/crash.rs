//! When Pulse ends by a fault of its own, it writes down what happened. The next one tells it on the page
//! Diagnosis, and one click makes a report of it, which the user reads before anything is sent.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::diagnostics::{Finding, More, Severity};
use crate::{settings, sources, when};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// So long it is worth telling.
const WORTH_S: f64 = 14.0 * 86_400.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub at: f64,
    pub version: String,
    /// The line of the source, and what went wrong there.
    pub place: String,
    pub words: String,
}

impl Fault {
    fn write(&self) -> String {
        format!("{:.0}\n{}\n{}\n{}\n", self.at, self.version, self.place, self.words)
    }

    fn read(text: &str) -> Option<Fault> {
        let mut lines = text.lines();
        let at = lines.next()?.trim().parse().ok().filter(|at: &f64| at.is_finite())?;
        let (version, place) = (lines.next()?.to_owned(), lines.next()?.to_owned());
        Some(Fault { at, version, place, words: lines.collect::<Vec<_>>().join(" ") })
    }

    /// Everything, for the person whose PC it is.
    pub fn text(&self) -> String {
        format!("Pulse {} at {}: {}", self.version, self.place, self.words)
    }

    /// The page on which a report is written, filled in as far as it goes.
    pub fn report(&self, system: &str) -> String {
        let title = format!("Pulse {} ends at {}", self.version, self.place);
        let body = format!("Pulse {} on {system} ended by itself.\n\n    {}\n    {}\n\nWhat I did at that moment: ", self.version, self.place, without_quotes(&self.words));
        format!("https://github.com/therajpoots/pulse-system-monitor/issues/new?title={}&body={}", sources::in_address(&title), sources::in_address(&body))
    }
}

/// Texts of the user, a path or the title of a window, stand in quotes in such a message. They are
/// nobody else's business.
fn without_quotes(words: &str) -> String {
    let mut text = String::new();
    let mut inside: Option<char> = None;
    for letter in words.chars() {
        match inside {
            Some(end) if letter == end => inside = None,
            Some(_) => {}
            None if matches!(letter, '`' | '"') => {
                inside = Some(letter);
                text.push('\u{2026}');
            }
            None => text.push(letter),
        }
    }
    text
}

/// The path of a source file without the folders of the PC it was built on.
fn short(path: &str) -> String {
    let path = path.replace('\\', "/");
    match path.split_once("/registry/src/") {
        Some((_, library)) => library.split_once('/').map_or(library, |(_, rest)| rest).to_owned(),
        None => path,
    }
}

fn file() -> PathBuf {
    settings::data_dir().join("fault.txt")
}

/// From here on a fault leaves a note.
pub fn watch() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let said = info.payload();
        let words = said.downcast_ref::<&str>().map(|words| (*words).to_owned()).or_else(|| said.downcast_ref::<String>().cloned()).unwrap_or_default();
        let place = info.location().map_or_else(|| "an unknown place".to_owned(), |at| format!("{}:{}", short(at.file()), at.line()));
        let words = words.lines().collect::<Vec<_>>().join(" ").chars().take(400).collect();
        let _ = std::fs::write(file(), Fault { at: when::now(), version: VERSION.to_owned(), place, words }.write());
        before(info);
    }));
}

fn known() -> &'static Mutex<Option<Fault>> {
    static KNOWN: OnceLock<Mutex<Option<Fault>>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let found = std::fs::read_to_string(file()).ok().and_then(|text| Fault::read(&text));
        Mutex::new(found.filter(|fault| (0.0..WORTH_S).contains(&(when::now() - fault.at))))
    })
}

/// What the Pulse before this one died of, as long as nobody has seen it.
pub fn last() -> Option<Fault> {
    known().lock().ok()?.clone()
}

pub fn forget() {
    if let Ok(mut fault) = known().lock() {
        *fault = None;
    }
    let _ = std::fs::remove_file(file());
}

pub fn finding(now: f64, utc_offset: i64) -> Option<Finding> {
    let fault = last()?;
    let detail = format!(
        "It happened {} in version {}, by a fault of its own at {}: {}. Your settings and your history are not touched. A report helps to repair it.",
        when::friendly(fault.at, now, utc_offset),
        fault.version,
        fault.place,
        fault.words
    );
    Some(Finding { severity: Severity::Warn, area: "System", title: "Pulse has ended by itself".to_owned(), detail, over_s: 0.0, more: More::Fault })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_can_be_read_again() {
        let fault = Fault { at: 1_798_000_000.0, version: "0.8.0".to_owned(), place: "src/shell.rs:751".to_owned(), words: "min > max".to_owned() };
        assert_eq!(Fault::read(&fault.write()), Some(fault));
        assert_eq!(Fault::read(""), None);
        assert_eq!(Fault::read("not a time\n1\n2\n3"), None);
    }

    #[test]
    fn a_report_keeps_what_is_private() {
        let words = "byte index 5 is not a char boundary; it is inside 'e' of `C:\\Users\\Anna\\Taxes.pdf`";
        let fault = Fault { at: 0.0, version: "0.8.0".to_owned(), place: "src/words.rs:7".to_owned(), words: words.to_owned() };
        let page = fault.report("Windows 11");
        assert!(page.starts_with("https://github.com/therajpoots/pulse-system-monitor/issues/new?title="));
        assert!(!page.contains("Anna") && page.contains("boundary"));
        assert!(fault.text().contains("Anna"));
        assert_eq!(without_quotes("no `end"), "no \u{2026}");
    }

    #[test]
    fn places_say_nothing_about_the_pc_that_built_it() {
        assert_eq!(short(r"src\shell.rs"), "src/shell.rs");
        assert_eq!(short(r"C:\Users\me\.cargo\registry\src\index.crates.io-1949\egui-0.31.1\src\ui.rs"), "egui-0.31.1/src/ui.rs");
    }
}
