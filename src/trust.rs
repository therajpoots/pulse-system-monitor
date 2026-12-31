//! Programs that deserve a second look: whether their files carry a signature that holds, where they
//! run from, and whether they keep sending data. None of this proves anything bad; it only says where
//! to look first. Every file is read once, in the background, and then remembered.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::alerts::{self, Entry, Level};
use crate::engine::{self, Services};
use crate::netapps::Habit;
use crate::settings::UserSettings;
use crate::sources::net::program_origin;
use crate::sources::{flows, front, signature, startup, win};
use crate::{privacy, when};

/// What is wrong with a signature that is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flaw {
    /// The file is not the one that was signed.
    Changed,
    /// The signer lost the right to sign.
    Withdrawn,
    Expired,
    /// Signed by somebody this PC does not know.
    Stranger,
    Other(u32),
}

/// The signature of a program file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Seal {
    /// It holds; the name of who signed.
    Good(String),
    #[default]
    None,
    Broken(Flaw, String),
    /// The file could not be read.
    Unread,
}

impl Seal {
    pub fn words(&self) -> String {
        match self {
            Seal::Good(signer) if signer.is_empty() => "valid".to_owned(),
            Seal::Good(signer) => signer.clone(),
            Seal::None => "none".to_owned(),
            Seal::Broken(flaw, signer) => {
                let what = match flaw {
                    Flaw::Changed => "broken, the file was changed afterwards".to_owned(),
                    Flaw::Withdrawn => "withdrawn by its issuer".to_owned(),
                    Flaw::Expired => "expired".to_owned(),
                    Flaw::Stranger => "from an issuer this PC does not know".to_owned(),
                    Flaw::Other(code) => format!("not accepted (error 0x{code:08X})"),
                };
                if signer.is_empty() { what } else { format!("{signer}, {what}") }
            }
            Seal::Unread => "could not be read".to_owned(),
        }
    }

    fn key(&self) -> String {
        match self {
            Seal::Good(_) => "good".to_owned(),
            Seal::None => "none".to_owned(),
            Seal::Broken(Flaw::Changed, _) => "changed".to_owned(),
            Seal::Broken(Flaw::Withdrawn, _) => "withdrawn".to_owned(),
            Seal::Broken(Flaw::Expired, _) => "expired".to_owned(),
            Seal::Broken(Flaw::Stranger, _) => "stranger".to_owned(),
            Seal::Broken(Flaw::Other(code), _) => format!("{code:x}"),
            Seal::Unread => "unread".to_owned(),
        }
    }

    fn from_key(key: &str, signer: &str) -> Option<Seal> {
        let broken = |flaw| Some(Seal::Broken(flaw, signer.to_owned()));
        match key {
            "good" => Some(Seal::Good(signer.to_owned())),
            "none" => Some(Seal::None),
            "unread" => Some(Seal::Unread),
            "changed" => broken(Flaw::Changed),
            "withdrawn" => broken(Flaw::Withdrawn),
            "expired" => broken(Flaw::Expired),
            "stranger" => broken(Flaw::Stranger),
            code => broken(Flaw::Other(u32::from_str_radix(code, 16).ok()?)),
        }
    }

    fn signer(&self) -> &str {
        match self {
            Seal::Good(signer) | Seal::Broken(_, signer) => signer,
            _ => "",
        }
    }
}

/// How a program was seen sending.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sends {
    Nonstop,
    /// Every so many seconds.
    Steadily(f32),
}

/// What speaks for a second look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reason {
    NotSigned,
    Flawed(Flaw),
    /// Called like a part of Windows, but lies somewhere else.
    Disguised,
    /// "invoice.pdf.exe"
    TwoEndings,
    FromTemp,
    FromDownloads,
    FromShare,
    Sends(Sends),
    StartsItself,
}

impl Reason {
    pub fn weight(self) -> u32 {
        match self {
            Reason::Disguised | Reason::Flawed(Flaw::Withdrawn) => 8,
            Reason::TwoEndings | Reason::Flawed(Flaw::Changed) => 6,
            Reason::FromTemp => 3,
            Reason::NotSigned | Reason::Flawed(_) | Reason::Sends(_) => 2,
            Reason::FromDownloads | Reason::FromShare | Reason::StartsItself => 1,
        }
    }

    pub fn word(self) -> String {
        match self {
            Reason::NotSigned => "not signed".to_owned(),
            Reason::Flawed(Flaw::Changed) => "file was changed".to_owned(),
            Reason::Flawed(Flaw::Withdrawn) => "signature withdrawn".to_owned(),
            Reason::Flawed(Flaw::Expired) => "signature expired".to_owned(),
            Reason::Flawed(Flaw::Stranger) => "unknown signer".to_owned(),
            Reason::Flawed(Flaw::Other(_)) => "signature not accepted".to_owned(),
            Reason::Disguised => "name of a part of Windows".to_owned(),
            Reason::TwoEndings => "two file endings".to_owned(),
            Reason::FromTemp => "runs from TEMP".to_owned(),
            Reason::FromDownloads => "runs from Downloads".to_owned(),
            Reason::FromShare => "runs from the network".to_owned(),
            Reason::Sends(Sends::Nonstop) => "sends nonstop".to_owned(),
            Reason::Sends(Sends::Steadily(every)) if every < 99.5 => format!("sends every {every:.0} s"),
            Reason::Sends(Sends::Steadily(every)) => format!("sends every {:.0} min", every / 60.0),
            Reason::StartsItself => "starts with Windows".to_owned(),
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Reason::NotSigned => "Nobody vouches for this file. Many small, free and self-made programs are like that, and nearly all unwanted ones.",
            Reason::Flawed(Flaw::Changed) => "The file is no longer the one its maker signed. A damaged disk, a patch or a virus can do that. Install the program again.",
            Reason::Flawed(Flaw::Withdrawn) => "The issuer took the right to sign away from this maker, usually because it was abused.",
            Reason::Flawed(Flaw::Expired) => "It was signed, but the certificate ran out and nobody confirmed the date of the signature.",
            Reason::Flawed(Flaw::Stranger) => "It is signed, but by somebody this PC has no reason to trust, for example by the maker itself.",
            Reason::Flawed(Flaw::Other(_)) => "Windows does not accept its signature.",
            Reason::Disguised => "It is called like a part of Windows but does not lie in the folder of Windows. Unwanted programs hide like this.",
            Reason::TwoEndings => "Its name pretends to be a document. Unwanted programs from mails are often named like this.",
            Reason::FromTemp => "It runs from the folder for temporary files. Setups do that for a short time; anything else there is unusual.",
            Reason::FromDownloads => "It was not installed: somebody started the file directly from Downloads or the Desktop.",
            Reason::FromShare => "It runs from another computer.",
            Reason::Sends(Sends::Nonstop) => "It sent data without a pause. Normal for a backup, a cloud sync or a call; a program you do not know should not do it.",
            Reason::Sends(Sends::Steadily(_)) => "It sends something at a steady interval. Update checks and chat programs do that, and so does spyware that reports home.",
            Reason::StartsItself => "It starts with Windows.",
        }
    }
}

/// Parts of Windows whose names are borrowed most often.
const PARTS_OF_WINDOWS: [&str; 18] = [
    "svchost", "lsass", "csrss", "winlogon", "services", "smss", "wininit", "explorer", "dwm", "spoolsv", "taskhostw", "runtimebroker", "sihost", "conhost", "ctfmon", "dllhost", "rundll32", "audiodg",
];

/// "invoice.pdf.exe"
fn has_two_endings(file: &str) -> bool {
    const HARMLESS: [&str; 14] = ["pdf", "doc", "docx", "xls", "xlsx", "jpg", "jpeg", "png", "txt", "mp3", "mp4", "zip", "html", "csv"];
    let mut parts = file.trim().rsplit('.');
    let last = parts.next().unwrap_or("");
    let before = parts.next().unwrap_or("");
    parts.next().is_some() && ["exe", "scr", "com", "pif"].contains(&last) && HARMLESS.contains(&before.trim())
}

/// What is known about one file.
#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    path: String,
    name: String,
    size: u64,
    /// Time of the last change, in unix seconds.
    changed: i64,
    seal: Seal,
    /// When it ran last.
    seen: f64,
    sends: Option<Sends>,
    /// The user has heard of it.
    told: bool,
}

impl Known {
    fn line(&self) -> String {
        let clean = |text: &str| text.replace(['\t', '\n', '\r'], " ");
        let sends = match self.sends {
            None => String::new(),
            Some(Sends::Nonstop) => "nonstop".to_owned(),
            Some(Sends::Steadily(every)) => format!("{every:.0}"),
        };
        let (path, name, signer) = (clean(&self.path), clean(&self.name), clean(self.seal.signer()));
        format!("{path}\t{}\t{}\t{:.0}\t{}\t{sends}\t{}\t{signer}\t{name}\n", self.size, self.changed, self.seen, self.told as u8, self.seal.key())
    }

    fn parse(line: &str) -> Option<Known> {
        let parts: Vec<&str> = line.split('\t').collect();
        let [path, size, changed, seen, told, sends, seal, signer, name] = parts[..] else { return None };
        Some(Known {
            path: path.to_owned(),
            name: name.to_owned(),
            size: size.parse().ok()?,
            changed: changed.parse().ok()?,
            seal: Seal::from_key(seal, signer)?,
            seen: seen.parse().ok()?,
            sends: if sends == "nonstop" { Some(Sends::Nonstop) } else { sends.parse().ok().map(Sends::Steadily) },
            told: told == "1",
        })
    }

    fn reasons(&self, starts: bool) -> Vec<Reason> {
        let file = self.path.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
        let stem = file.strip_suffix(".exe").unwrap_or(&file);
        let origin = program_origin(&self.path);
        let mut out = Vec::new();
        if PARTS_OF_WINDOWS.contains(&stem) && origin != "Windows" && !self.seal.signer().contains("Microsoft") {
            out.push(Reason::Disguised);
        }
        match &self.seal {
            Seal::None => out.push(Reason::NotSigned),
            Seal::Broken(flaw, _) => out.push(Reason::Flawed(*flaw)),
            // nothing else counts against a program somebody vouches for
            Seal::Good(_) | Seal::Unread => return out,
        }
        if has_two_endings(&file) {
            out.push(Reason::TwoEndings);
        }
        out.extend(match origin {
            "TEMP folder" => Some(Reason::FromTemp),
            "Downloads / Desktop" => Some(Reason::FromDownloads),
            "network share" => Some(Reason::FromShare),
            _ => None,
        });
        out.extend(self.sends.map(Reason::Sends));
        if starts {
            out.push(Reason::StartsItself);
        }
        out
    }
}

/// A program that is worth a look.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub path: String,
    pub name: String,
    pub seal: Seal,
    pub reasons: Vec<Reason>,
    pub weight: u32,
    /// Its processes; none when it does not run any more.
    pub pids: Vec<u32>,
    pub seen: f64,
}

impl Look {
    pub fn level(&self) -> Level {
        match self.weight {
            6.. => Level::Bad,
            4.. => Level::Warn,
            _ => Level::Info,
        }
    }

    fn worth_a_message(&self) -> bool {
        self.weight >= 6 || self.reasons.iter().any(|reason| matches!(reason, Reason::Sends(_)))
    }
}

/// Everything that is known, for the pages.
#[derive(Default)]
pub struct State {
    /// What is worth a look, the most first.
    pub looks: Vec<Look>,
    /// Seals by the path in small letters.
    seals: HashMap<String, Seal>,
    /// Those of programs that do not run now and that a page has asked for; none while the file is being read.
    asked: HashMap<String, Option<Seal>>,
    /// Program files that run now: all of them, and the ones whose signature holds.
    pub running: usize,
    pub signed: usize,
    /// Files that are still to be read.
    pub waiting: usize,
    /// Goes up with every change.
    pub version: u64,
}

pub fn hub() -> &'static Arc<Mutex<State>> {
    static HUB: OnceLock<Arc<Mutex<State>>> = OnceLock::new();
    HUB.get_or_init(|| {
        #[cfg(feature = "samples")]
        if std::env::var_os("PULSE_SAMPLE_PRIVACY").is_some() {
            return Arc::new(Mutex::new(samples::state()));
        }
        Arc::default()
    })
}

/// The signature of a file, once it has been read.
pub fn seal_of(path: &str) -> Option<Seal> {
    let key = path.to_lowercase();
    let state = hub().lock().ok()?;
    state.seals.get(&key).or_else(|| state.asked.get(&key)?.as_ref()).cloned()
}

/// Has the signatures read of programs that may not run now, one after the other. `seal_of` knows them a
/// moment later.
#[cfg(windows)]
pub fn ask_for<'a>(paths: impl Iterator<Item = &'a str>) {
    let mut wanted: Vec<String> = Vec::new();
    {
        let Ok(mut state) = hub().lock() else { return };
        for path in paths {
            let key = path.to_lowercase();
            if !state.seals.contains_key(&key) && !state.asked.contains_key(&key) {
                state.asked.insert(key, None);
                wanted.push(path.to_owned());
            }
        }
    }
    if wanted.is_empty() {
        return;
    }
    let read = move || {
        win::step_back(false);
        for path in wanted {
            let begun = Instant::now();
            let seal = examine(&path);
            if let Ok(mut state) = hub().lock() {
                state.asked.insert(path.to_lowercase(), Some(seal));
            }
            std::thread::sleep(begun.elapsed().min(Duration::from_secs(1)));
        }
    };
    let _ = std::thread::Builder::new().name("more signatures".to_owned()).spawn(read);
}

fn file() -> PathBuf {
    crate::settings::data_dir().join("signatures.txt")
}

/// What was read so far, by the path in small letters.
#[derive(Default)]
struct Book(HashMap<String, Known>);

impl Book {
    /// So many files are remembered, and so many seconds after they ran last.
    const MOST: usize = 3_000;
    const DAYS_S: f64 = 60.0 * 86_400.0;

    fn parse(text: &str) -> Book {
        Book(text.lines().filter_map(Known::parse).map(|known| (known.path.to_lowercase(), known)).collect())
    }

    fn save(&self) {
        let mut lines: Vec<String> = self.0.values().map(Known::line).collect();
        lines.sort();
        let (path, new) = (file(), file().with_extension("new"));
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        if std::fs::write(&new, lines.concat()).is_ok() {
            let _ = std::fs::rename(&new, &path);
        }
    }

    fn tidy(&mut self, now: f64) {
        self.0.retain(|_, known| now - known.seen < Self::DAYS_S);
        if self.0.len() > Self::MOST {
            let mut times: Vec<f64> = self.0.values().map(|known| known.seen).collect();
            times.sort_by(f64::total_cmp);
            let oldest = times[times.len() - Self::MOST];
            self.0.retain(|_, known| known.seen >= oldest);
        }
    }

    /// The programs worth a look that run, or ran in the last week.
    fn looks(&self, running: &Running, starts: &HashSet<String>, now: f64) -> Vec<Look> {
        const RECENT_S: f64 = 7.0 * 86_400.0;
        let mut looks: Vec<Look> = Vec::new();
        for (key, known) in &self.0 {
            let pids = running.get(key).map(|(_, pids)| pids.clone()).unwrap_or_default();
            if pids.is_empty() && now - known.seen > RECENT_S {
                continue;
            }
            let reasons = known.reasons(starts.contains(key));
            if reasons.is_empty() {
                continue;
            }
            looks.push(Look {
                path: known.path.clone(),
                name: known.name.clone(),
                seal: known.seal.clone(),
                weight: reasons.iter().map(|reason| reason.weight()).sum(),
                reasons,
                pids,
                seen: known.seen,
            });
        }
        looks.sort_by(|a, b| b.weight.cmp(&a.weight).then(a.pids.is_empty().cmp(&b.pids.is_empty())).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        looks
    }
}

/// The program files that run now: the path as it is written, and the processes.
type Running = HashMap<String, (String, Vec<u32>)>;

/// Asks for the file of every process, but only once for each.
#[derive(Default)]
struct Processes(HashMap<u32, (f64, Option<String>)>);

impl Processes {
    fn running(&mut self) -> Running {
        let own = std::env::current_exe().map(|path| path.to_string_lossy().to_lowercase()).unwrap_or_default();
        let mut before = std::mem::take(&mut self.0);
        let mut running = Running::new();
        for row in win::process_table(&mut Vec::new()).into_iter().filter(|row| row.pid > 4) {
            let known = before.remove(&row.pid).filter(|(started, _)| (started - row.created_unix).abs() < 1.0);
            let (started, path) = known.unwrap_or_else(|| (row.created_unix, win::process_image_name(row.pid)));
            if let Some(path) = path.as_ref().filter(|path| !path.is_empty()) {
                let key = path.to_lowercase();
                if key != own {
                    running.entry(key).or_insert_with(|| (path.clone(), Vec::new())).1.push(row.pid);
                }
            }
            self.0.insert(row.pid, (started, path));
        }
        running
    }
}

/// Size and time of the last change.
fn stamp(path: &str) -> Option<(u64, i64)> {
    let about = std::fs::metadata(path).ok()?;
    let changed = about.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or(0);
    Some((about.len(), changed))
}

fn examine(path: &str) -> Seal {
    // the files of an app package need no signature of their own: Windows checks the package and keeps
    // everybody out of its folder
    if program_origin(path) == "Microsoft Store app" {
        return Seal::Good("App package, checked by Windows".to_owned());
    }
    signature::check(path)
}

/// How the running programs were seen sending in the last minutes.
fn sending() -> HashMap<u32, Sends> {
    let habit = |talker: flows::Talker| {
        let sends = match Habit::of(&talker) {
            Habit::Uploads => Sends::Nonstop,
            Habit::Signal => Sends::Steadily(talker.every_s?),
            _ => return None,
        };
        (!talker.ended).then_some((talker.pid, sends))
    };
    flows::talkers().into_iter().filter_map(habit).collect()
}

/// Files that start with Windows, in small letters.
fn starting() -> HashSet<String> {
    startup::list().into_iter().filter(|item| item.on && !item.path.is_empty()).map(|item| item.path.to_lowercase()).collect()
}

/// Between two looks at what runs.
const ROUND: Duration = Duration::from_secs(30);

static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// The page is open: look now.
pub fn wake() {
    if let Ok(mut asked) = WAKE.0.lock() {
        *asked = true;
        WAKE.1.notify_one();
    }
}

fn wait(patience: Duration) {
    let Ok(asked) = WAKE.0.lock() else { return };
    if let Ok((mut asked, _)) = WAKE.1.wait_timeout_while(asked, patience, |asked| !*asked) {
        *asked = false;
    }
}

/// Looks at the programs as long as Pulse runs, on a thread that waits for everybody else.
pub fn start_watching(services: &'static Services) {
    if !signature::AVAILABLE {
        return;
    }
    let work = move || {
        win::step_back(true);
        let mut book = std::fs::read_to_string(file()).map(|text| Book::parse(&text)).unwrap_or_default();
        let mut processes = Processes::default();
        let mut starts: (Option<Instant>, HashSet<String>) = (None, HashSet::new());
        let mut saved = Instant::now();
        loop {
            let set = engine::settings();
            if !set.signatures_on {
                wait(ROUND);
                continue;
            }
            if starts.0.is_none_or(|at| at.elapsed() > Duration::from_secs(900)) {
                starts = (Some(Instant::now()), starting());
            }
            let running = processes.running();
            let mut news = read_new(&mut book, &running, &starts.1);
            let (now, sends) = (when::now(), sending());
            for (key, (_, pids)) in &running {
                let Some(known) = book.0.get_mut(key) else { continue };
                known.seen = now;
                let seen = pids.iter().find_map(|pid| sends.get(pid)).copied();
                if seen.is_some() && known.sends.map(|s| std::mem::discriminant(&s)) != seen.map(|s| std::mem::discriminant(&s)) {
                    known.sends = seen;
                    news = true;
                }
            }
            let looks = publish(&book, &running, &starts.1, 0);
            for look in looks.iter().filter(|look| look.worth_a_message() && !look.pids.is_empty()) {
                let Some(known) = book.0.get_mut(&look.path.to_lowercase()).filter(|known| !known.told) else { continue };
                known.told = true;
                news = true;
                tell(services, &set, look, now);
            }
            // when a program ran last changes all the time: that can wait
            if news || saved.elapsed() > Duration::from_secs(3600) {
                book.tidy(now);
                book.save();
                saved = Instant::now();
            }
            wait(ROUND);
        }
    };
    let _ = std::thread::Builder::new().name("signatures".to_owned()).spawn(work);
}

/// Reads the files that are new or have changed, one after the other. Tells whether there were any.
fn read_new(book: &mut Book, running: &Running, starts: &HashSet<String>) -> bool {
    let mut wanted = Vec::new();
    for (key, (path, _)) in running {
        let Some((size, changed)) = stamp(path) else { continue };
        if !book.0.get(key).is_some_and(|known| (known.size, known.changed) == (size, changed)) {
            wanted.push((key, path, size, changed));
        }
    }
    // the small ones first: something is to be seen soon
    wanted.sort_by_key(|(_, _, size, _)| *size);
    let count = wanted.len();
    for (n, (key, path, size, changed)) in wanted.into_iter().enumerate() {
        let begun = Instant::now();
        let seal = examine(path);
        let stem = path.rsplit(['\\', '/']).next().unwrap_or(path);
        let stem = stem.strip_suffix(".exe").or_else(|| stem.strip_suffix(".EXE")).unwrap_or(stem);
        let name = front::title(stem, path);
        let known = Known { path: path.clone(), name, size, changed, seal, seen: when::now(), sends: None, told: false };
        book.0.insert(key.clone(), known);
        if n % 8 == 7 || n + 1 == count {
            publish(book, running, starts, count - n - 1);
        }
        // at most half of the time of one processor, and never in the way
        std::thread::sleep(begun.elapsed().clamp(Duration::from_millis(15), Duration::from_secs(2)));
    }
    count > 0
}

/// Hands the pages what is known now.
fn publish(book: &Book, running: &Running, starts: &HashSet<String>, waiting: usize) -> Vec<Look> {
    let looks = book.looks(running, starts, when::now());
    if let Ok(mut state) = hub().lock() {
        let signed = running.keys().filter(|key| book.0.get(*key).is_some_and(|known| matches!(known.seal, Seal::Good(_)))).count();
        if state.looks != looks || (state.running, state.signed, state.waiting) != (running.len(), signed, waiting) || state.seals.len() != book.0.len() {
            state.version += 1;
        }
        state.seals = book.0.iter().map(|(key, known)| (key.clone(), known.seal.clone())).collect();
        state.looks.clone_from(&looks);
        (state.running, state.signed, state.waiting) = (running.len(), signed, waiting);
    }
    looks
}

fn tell(services: &Services, set: &UserSettings, look: &Look, now: f64) {
    let words: Vec<String> = look.reasons.iter().map(|reason| reason.word()).collect();
    let title = format!("Worth a look: {}", look.name);
    let text = format!("{}. {} This is no proof of anything bad. {}", sentence(&words), look.reasons[0].text(), look.path);
    let level = if look.level() == Level::Bad { Level::Bad } else { Level::Warn };
    let entry = Entry { t: now, rule: "suspect".to_owned(), level, title, text, told: !privacy::is_known(set, &look.path) };
    alerts::push(&services.alerts, set, services.persist, entry);
}

/// "Not signed, sends nonstop"
fn sentence(words: &[String]) -> String {
    let all = words.join(", ");
    let mut letters = all.chars();
    letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default()
}

/// Asks VirusTotal, in the browser of the user, what others know about a file. Only its sum goes there.
pub fn ask_the_world(path: &str) {
    let path = path.to_owned();
    let work = move || {
        use std::io::Read;
        win::step_back(false);
        let Ok(mut file) = std::fs::File::open(&path) else { return };
        let mut sum = crate::sha256::Sha256::default();
        let mut part = vec![0u8; 1 << 20];
        while let Ok(length @ 1..) = file.read(&mut part) {
            sum.add(&part[..length]);
        }
        win::shell_open(&format!("https://www.virustotal.com/gui/file/{}", sum.finish()));
    };
    let _ = std::thread::Builder::new().name("sum of a file".to_owned()).spawn(work);
}

/// Made-up programs for pictures.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    pub fn state() -> State {
        let now = when::now();
        let known = |path: &str, name: &str, seal: Seal, sends: Option<Sends>, hours: f64| Known {
            path: path.to_owned(),
            name: name.to_owned(),
            size: 1,
            changed: 1,
            seal,
            seen: now - hours * 3600.0,
            sends,
            told: true,
        };
        let files = [
            known(r"C:\Users\demo\AppData\Local\Temp\7zS4A2\helper.exe", "helper", Seal::None, Some(Sends::Steadily(30.0)), 0.0),
            known(r"C:\Users\demo\Downloads\photo-viewer.exe", "Photo Viewer", Seal::None, Some(Sends::Nonstop), 0.0),
            known(r"C:\Tools\ffmpeg\bin\ffmpeg.exe", "ffmpeg", Seal::None, None, 0.0),
            known(r"C:\Program Files\OldScanner\scan.exe", "Old Scanner", Seal::Broken(Flaw::Expired, "Scan Makers Ltd".to_owned()), None, 0.0),
            known(r"C:\Users\demo\.cargo\bin\rust-analyzer.exe", "rust-analyzer", Seal::None, None, 5.0),
            known(r"D:\Games\Mods\launcher.exe", "Mod Launcher", Seal::Broken(Flaw::Stranger, "mod-team".to_owned()), None, 30.0),
        ];
        let book = Book(files.into_iter().map(|known| (known.path.to_lowercase(), known)).collect());
        let mut running = Running::new();
        for (n, known) in book.0.values().filter(|known| known.seen > now - 60.0).enumerate() {
            running.insert(known.path.to_lowercase(), (known.path.clone(), vec![4000 + n as u32]));
        }
        let starts = HashSet::from([r"c:\program files\oldscanner\scan.exe".to_owned()]);
        // the programs of the example about where the data goes
        let signed = |path: &str, who: &str| (path.to_owned(), Some(Seal::Good(who.to_owned())));
        let asked = HashMap::from([
            signed(r"c:\program files\microsoft onedrive\onedrive.exe", "Microsoft Corporation"),
            signed(r"c:\program files\python312\python.exe", "Python Software Foundation"),
            signed(r"c:\users\demo\appdata\local\discord\app-1.0.9180\discord.exe", "Discord Inc."),
            signed(r"c:\program files\google\chrome\application\chrome.exe", "Google LLC"),
            signed(r"c:\program files (x86)\steam\steam.exe", "Valve Corp."),
            signed(r"c:\windows\system32\svchost.exe", "Microsoft Windows Publisher"),
            signed(r"c:\program files (x86)\microsoft\edge\application\msedge.exe", "Microsoft Corporation"),
            signed(r"c:\program files\obs-studio\bin\64bit\obs64.exe", "OBS Project"),
            signed(r"c:\users\demo\appdata\local\programs\microsoft vs code\code.exe", "Microsoft Corporation"),
            signed(r"c:\program files\git\mingw64\bin\git-remote-https.exe", "The Git Development Community"),
            signed(r"c:\program files\zoom\bin\zoom.exe", "Zoom Communications, Inc."),
            signed(r"c:\program files\nvidia corporation\nvidia app\cef\nvidia app.exe", "NVIDIA Corporation"),
            (r"c:\users\demo\appdata\local\temp\7zs4a2\helper.exe".to_owned(), Some(Seal::None)),
        ]);
        State { asked, looks: book.looks(&running, &starts, now), running: 118, signed: 114, waiting: 0, version: 1, ..State::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(path: &str, seal: Seal) -> Known {
        Known { path: path.to_owned(), name: "x".to_owned(), size: 5, changed: 7, seal, seen: 1000.0, sends: None, told: false }
    }

    #[cfg(windows)]
    #[test]
    fn a_signed_program_is_left_alone() {
        let good = Seal::Good("Somebody".to_owned());
        assert!(known(r"C:\Users\a\Downloads\setup.exe", good.clone()).reasons(true).is_empty());
        assert!(known(r"C:\Windows\System32\svchost.exe", Seal::Good("Microsoft Windows".to_owned())).reasons(false).is_empty());
        // the name of a part of Windows somewhere else is odd whoever signed it, except Microsoft
        assert_eq!(known(r"C:\Users\a\svchost.exe", good).reasons(false), [Reason::Disguised]);
        assert!(known(r"D:\Kits\explorer.exe", Seal::Good("Microsoft Corporation".to_owned())).reasons(false).is_empty());
        assert!(known(r"C:\x\y.exe", Seal::Unread).reasons(true).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn reasons_add_up() {
        let mut one = known(r"C:\Users\a\AppData\Local\Temp\b.exe", Seal::None);
        one.sends = Some(Sends::Steadily(30.0));
        assert_eq!(one.reasons(true), [Reason::NotSigned, Reason::FromTemp, Reason::Sends(Sends::Steadily(30.0)), Reason::StartsItself]);
        let two = known(r"C:\Users\a\Downloads\invoice.pdf.exe", Seal::Broken(Flaw::Changed, "Somebody".to_owned()));
        assert_eq!(two.reasons(false), [Reason::Flawed(Flaw::Changed), Reason::TwoEndings, Reason::FromDownloads]);

        let three = known(r"C:\tools\c.exe", Seal::None);
        let book = Book([one, two, three].into_iter().map(|known| (known.path.to_lowercase(), known)).collect());
        let running = Running::from([(r"c:\tools\c.exe".to_owned(), (r"C:\tools\c.exe".to_owned(), vec![9]))]);
        let looks = book.looks(&running, &HashSet::new(), 1000.0);
        let summary: Vec<(u32, Level, bool, usize)> = looks.iter().map(|look| (look.weight, look.level(), look.worth_a_message(), look.pids.len())).collect();
        assert_eq!(summary, [(13, Level::Bad, true, 0), (7, Level::Bad, true, 0), (2, Level::Info, false, 1)]);
        // what has not run for a week is not mentioned any more
        assert_eq!(book.looks(&running, &HashSet::new(), 1000.0 + 8.0 * 86_400.0).len(), 1);
    }

    #[test]
    fn names_that_pretend() {
        assert!(has_two_endings("invoice.pdf.exe") && has_two_endings("my photo.jpg .scr"));
        assert!(!has_two_endings("setup.exe") && !has_two_endings("node.v20.exe") && !has_two_endings(".pdf") && !has_two_endings("report.pdf"));
    }

    #[test]
    fn the_file_is_read_back() {
        let seals = [
            Seal::Good("A \u{e4} B".to_owned()),
            Seal::None,
            Seal::Unread,
            Seal::Broken(Flaw::Changed, String::new()),
            Seal::Broken(Flaw::Withdrawn, "x".to_owned()),
            Seal::Broken(Flaw::Expired, "x".to_owned()),
            Seal::Broken(Flaw::Stranger, "x".to_owned()),
            Seal::Broken(Flaw::Other(0x800b_0110), "x".to_owned()),
        ];
        for (seal, sends) in seals.into_iter().zip([None, Some(Sends::Nonstop), Some(Sends::Steadily(12.0))].into_iter().cycle()) {
            let mut one = known(r"C:\a b\c.exe", seal);
            (one.sends, one.told) = (sends, sends.is_some());
            assert_eq!(Known::parse(one.line().trim_end_matches('\n')), Some(one));
        }
        assert_eq!(Known::parse("nothing"), None);
    }

    #[test]
    fn old_files_are_forgotten() {
        let mut book = Book::parse(&format!("{}{}", known("a", Seal::None).line(), Known { seen: 9e6, ..known("b", Seal::None) }.line()));
        assert_eq!(book.0.len(), 2);
        book.tidy(9e6);
        assert_eq!(book.0.keys().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn what_runs_here_is_found() {
        let mut processes = Processes::default();
        let first = processes.running();
        // on some test machines only a few files may be looked at, but never none
        assert!(!first.is_empty());
        let own = std::env::current_exe().unwrap().to_string_lossy().to_lowercase();
        assert!(!first.contains_key(&own));
        assert!(processes.running().len() * 10 > first.len() * 7);
    }
}
