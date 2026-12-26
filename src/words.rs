//! Things that every system calls differently. The words of Pulse are written for Windows; `here!` puts
//! what Linux calls it in their place, where a sentence is not written twice anyway.

/// Where deleted files wait.
pub const BIN: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };

/// Pulse can close and open again with more rights. A window as root is nothing a desktop of Linux
/// likes; there the single changes ask for themselves.
pub const CAN_RAISE: bool = cfg!(windows);

/// Said where the traffic of single programs would stand.
pub const TRAFFIC_UNKNOWN: &str = if cfg!(windows) {
    "How much each program moves is known when Pulse runs as administrator."
} else {
    "Linux does not count the traffic of each program; the connections below show who talks to whom."
};

/// Words for Windows and for Linux; the longer ones first.
#[cfg(any(not(windows), test))]
const OTHERWISE: &[(&str, &str)] = &[
    ("The Windows question was answered with No.", "It was not confirmed with the password."),
    ("Windows' question", "the question for the password"),
    ("a Windows notification", "a notification"),
    ("Windows notification", "Notification of the desktop"),
    ("Windows asks you first", "Linux asks you for the password first"),
    ("Windows asks first", "Linux asks for the password first"),
    ("Restart as administrator", "Restart as root"),
    ("needs administrator", "needs root"),
    ("an administrator", "root"),
    ("administrator rights", "the rights of root"),
    ("administrators", "root"),
    ("administrator", "root"),
    ("the Recycle Bin", "the trash"),
    ("Recycle Bin", "Trash"),
    ("Show in Explorer", "Show in the file manager"),
    ("Task Manager", "a system monitor"),
    ("page file", "swap"),
    ("Pulse.exe", "Pulse"),
    ("Windows'", "the system's"),
    ("Windows", "Linux"),
    // without an icon there a window is minimised instead
    ("while it is hidden next to the clock", "while it is minimised"),
    ("also next to the clock", "also minimised"),
    // the package manager keeps its own house
    ("leftovers of updates, ", ""),
];

/// The same words as they are said on Linux.
#[cfg(any(not(windows), test))]
fn otherwise(text: &str) -> String {
    let mut out = text.to_owned();
    for (windows, linux) in OTHERWISE {
        while let Some(at) = out.find(windows) {
            // a sentence begins with a capital letter; a piece of one that stood in lower case does not
            let begins = at == 0 || out[..at].ends_with(". ") || out[..at].ends_with(".\n");
            let first = begins && windows.starts_with(char::is_uppercase);
            let mut word = (*linux).to_owned();
            if first && !word.is_empty() {
                word[..1].make_ascii_uppercase();
            }
            out.replace_range(at..at + windows.len(), &word);
        }
    }
    out
}

/// A text that is put together while Pulse runs, in the words of this system.
#[cfg(windows)]
pub fn here(text: String) -> String {
    text
}

#[cfg(not(windows))]
pub fn here(text: String) -> String {
    otherwise(&text)
}

/// The same for a text that stands in a constant, where `here!` cannot.
#[cfg(windows)]
pub fn shown(text: &'static str) -> &'static str {
    text
}

/// Every text is worked out once.
#[cfg(not(windows))]
pub fn shown(text: &'static str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static KNOWN: Mutex<Option<HashMap<&'static str, &'static str>>> = Mutex::new(None);
    let Ok(mut known) = KNOWN.lock() else { return text };
    known.get_or_insert_with(HashMap::new).entry(text).or_insert_with(|| Box::leak(otherwise(text).into_boxed_str()))
}

/// For tests: "C:\\work\\a.py" the way this system writes it.
#[cfg(test)]
pub fn way(windows: &str) -> String {
    if cfg!(windows) {
        return windows.to_owned();
    }
    let mut out = String::new();
    let mut letters = windows.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            // the letter of a drive goes, in front of its root
            c if c.is_ascii_uppercase() && letters.peek() == Some(&':') => {
                letters.next();
            }
            '\\' => out.push('/'),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_are_written_like_here() {
        assert_eq!(way("a word"), "a word");
        if !cfg!(windows) {
            assert_eq!(way(r"python.exe -u C:\work\a.py --lr 1"), "python.exe -u /work/a.py --lr 1");
        }
    }

    /// A long dash glues two sentences together. The interface has none, and this keeps it so.
    #[test]
    fn no_long_dashes() {
        fn look(folder: &std::path::Path, found: &mut Vec<String>) {
            let long = [0x2013, 0x2014].map(|number| char::from_u32(number).unwrap());
            for path in std::fs::read_dir(folder).unwrap().flatten().map(|entry| entry.path()) {
                if path.is_dir() {
                    look(&path, found);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let is_bad = |line: &str| (line.contains(long) || long.iter().any(|c| line.contains(&format!("{}", c.escape_unicode())))) && !line.contains("Mozilla Firefox");
                found.extend(text.lines().enumerate().filter(|(_, line)| is_bad(line)).map(|(n, _)| format!("{}:{}", path.display(), n + 1)));
            }
        }
        let mut found = Vec::new();
        look(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn sentences_change_their_words() {
        assert_eq!(otherwise("The number Windows gave the process."), "The number Linux gave the process.");
        assert_eq!(otherwise("Windows' own counters. Windows' question was answered with no."), "The system's own counters. The question for the password was answered with no.");
        assert_eq!(otherwise("Restart Pulse as administrator, or ask an administrator."), "Restart Pulse as root, or ask root.");
        assert_eq!(otherwise("Move to the Recycle Bin…"), "Move to the trash…");
        assert_eq!(otherwise("nothing of that"), "nothing of that");
    }
}
