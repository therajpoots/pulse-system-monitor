//! Who uses the camera and the microphone, from two sides: who is at it right now, by the sessions of
//! the sound system and the reports about the cameras, and what Windows has written down, the last use
//! of each program in the part of the registry that belongs to its privacy settings. Newer versions of
//! Windows 11 write their list where only administrators can read it; there the first has to do.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};

use super::capture::{Cameras, Microphones};
use super::reg::{self, Key, Root, Value};
use super::{front, proc, win};
use crate::privacy::{Seen, Sense, Use};

pub const AVAILABLE: bool = true;

const STORE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
/// Programs that did not come from the Store stand below this name, with "#" for "\".
const PLAIN: &str = "NonPackaged";

fn part(sense: Sense) -> &'static str {
    match sense {
        Sense::Camera => "webcam",
        Sense::Microphone => "microphone",
        Sense::Place => "location",
    }
}

/// The page of Windows' settings that says who may use it.
pub fn settings_page(sense: Sense) -> &'static str {
    match sense {
        Sense::Camera => "ms-settings:privacy-webcam",
        Sense::Microphone => "ms-settings:privacy-microphone",
        Sense::Place => "ms-settings:privacy-location",
    }
}

/// 100 ns since 1601 as seconds since 1970.
fn unix(filetime: u64) -> f64 {
    filetime as f64 / 1e7 - 11_644_473_600.0
}

fn moment(key: &Key, name: &str) -> Option<u64> {
    match key.get(name)? {
        Value::Bytes(bytes) => Some(u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?)),
        _ => None,
    }
}

/// Whether Windows writes its list where programs can read it. If not, nobody can say who asked for
/// the place, and what happened while Pulse was closed stays unknown.
pub fn listed() -> bool {
    static LISTED: OnceLock<bool> = OnceLock::new();
    *LISTED.get_or_init(|| {
        #[cfg(feature = "samples")]
        if std::env::var_os("PULSE_SAMPLE_PRIVACY").is_some() {
            return true;
        }
        let build = win::registry_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber").and_then(|text| text.trim().parse().ok()).unwrap_or(0);
        let newest = noted().iter().map(|used| used.since).fold(0.0, f64::max);
        still_written(build, newest, crate::when::now())
    })
}

/// Before Windows 11 it always is. Later, as long as something was added lately: a PC on which no
/// program asks for the place for two weeks is rare.
fn still_written(build: u32, newest: f64, now: f64) -> bool {
    build < 22_000 || now - newest < 14.0 * 86_400.0
}

/// The last use of every program, as far as Windows lets programs read it.
fn noted() -> Vec<Use> {
    let mut found = Vec::new();
    for root in [reg::USER, reg::MACHINE] {
        for sense in Sense::ALL {
            let path = format!(r"{STORE}\{}", part(sense));
            let Some(key) = Key::read(root, &path) else { continue };
            for app in key.subkeys() {
                if app != PLAIN {
                    found.extend(last_use(root, &format!(r"{path}\{app}"), sense, &app));
                    continue;
                }
                let path = format!(r"{path}\{PLAIN}");
                for file in Key::read(root, &path).map(|key| key.subkeys()).unwrap_or_default() {
                    found.extend(last_use(root, &format!(r"{path}\{file}"), sense, &file.replace('#', r"\")));
                }
            }
        }
    }
    // after a crash the mark "in use" stays although the program is gone
    if found.iter().any(|used| used.until.is_none()) {
        let running = programs();
        let booted = crate::when::now() - win::uptime_seconds();
        for used in found.iter_mut().filter(|used| used.until.is_none()) {
            if used.since < booted || !running.iter().any(|path| belongs(path, &used.program)) {
                used.until = Some(used.since);
            }
        }
    }
    found
}

fn last_use(root: Root, path: &str, sense: Sense, program: &str) -> Option<Use> {
    let key = Key::read(root, path)?;
    let began = moment(&key, "LastUsedTimeStart").filter(|began| *began > 0)?;
    let ended = moment(&key, "LastUsedTimeStop").unwrap_or(0);
    Some(Use {
        sense,
        program: program.to_owned(),
        name: name_of(program),
        since: unix(began),
        // 0 while it goes on
        until: (ended >= began).then(|| unix(ended)),
    })
}

/// The files of all running programs.
fn programs() -> Vec<String> {
    let mut pids: Vec<u32> = win::process_table(&mut Vec::new()).iter().map(|row| row.pid).collect();
    pids.sort_unstable();
    pids.into_iter().filter_map(win::process_image_name).collect()
}

/// Whether a running file is the program, or lies in the folder of the app.
fn belongs(path: &str, program: &str) -> bool {
    if program.contains('\\') {
        return path.eq_ignore_ascii_case(program);
    }
    // the family "Name_publisher" lies in "WindowsApps\Name_version_x64__publisher"
    let Some((name, publisher)) = program.rsplit_once('_') else { return false };
    let folder = path.to_lowercase();
    folder.contains(&format!(r"\{}_", name.to_lowercase())) && folder.contains(&publisher.to_lowercase())
}

fn name_of(program: &str) -> String {
    match program.rsplit_once('\\') {
        Some((_, file)) => {
            let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file);
            front::title(stem, program)
        }
        None => app_name(program),
    }
}

/// "Microsoft.WindowsCamera_8wekyb3d8bbwe" is "Windows Camera".
fn app_name(family: &str) -> String {
    let name = family.rsplit_once('_').map_or(family, |(name, _)| name);
    let name = name.rsplit('.').next().unwrap_or(name);
    // what these are called inside of Windows, nobody knows
    match name {
        "immersivecontrolpanel" => return "Windows Settings".to_owned(),
        "ScreenSketch" => return "Snipping Tool".to_owned(),
        "MSTeams" => return "Microsoft Teams".to_owned(),
        _ => {}
    }
    let mut words = String::new();
    let mut before = ' ';
    for c in name.chars() {
        // "WhatsAppDesktop", but not "MSPaint"
        if c.is_uppercase() && before.is_lowercase() {
            words.push(' ');
        }
        words.push(c);
        before = c;
    }
    // names that everybody knows better in one word
    words.replace("Whats App", "WhatsApp").trim_end_matches(" Desktop").to_owned()
}

/// The program of a process, named as in the registry, and what it is called.
fn program_of(pid: u32) -> Option<(String, String)> {
    let Some(path) = win::process_image_name(pid) else {
        // of a few protected ones only the name is told
        let name = win::process_table(&mut Vec::new()).into_iter().find(|row| row.pid == pid)?.name;
        return Some((name.clone(), name));
    };
    if path.to_ascii_lowercase().ends_with(r"\system32\svchost.exe") {
        let service = proc::services().remove(&pid).and_then(|names| names.into_iter().next());
        let name = service.map_or_else(|| "A service of Windows".to_owned(), |service| format!("Windows: {service}"));
        return Some((path, name));
    }
    let program = family_of(&path).unwrap_or(path);
    let name = name_of(&program);
    Some((program, name))
}

/// "...\WindowsApps\Name_1.2.3.0_x64__publisher\File.exe" belongs to "Name_publisher".
fn family_of(path: &str) -> Option<String> {
    const APPS: &str = r"\windowsapps\";
    let at = path.to_ascii_lowercase().find(APPS)? + APPS.len();
    let folder = path.get(at..)?.split_once('\\')?.0;
    let mut parts = folder.split('_');
    let (name, publisher) = (parts.next()?, parts.next_back()?);
    Some(format!("{name}_{publisher}"))
}

/// Looks who is at it, and sleeps until somebody begins or ends.
pub struct Watch {
    keys: Vec<(Key, HANDLE)>,
    microphones: Option<Microphones>,
    cameras: Option<Cameras>,
    camera_news: HANDLE,
    /// The processes at the last look: those that recorded, and those that got pictures.
    recording: Vec<u32>,
    watching: Vec<u32>,
}

fn event() -> HANDLE {
    // SAFETY: an event without a name, closed when the watch ends.
    unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) }
}

impl Watch {
    /// The sound system calls nobody without a lot of ceremony. Asking it takes a millisecond or two.
    const EVERY: Duration = Duration::from_millis(2500);

    pub fn new() -> Watch {
        let keys = [reg::USER, reg::MACHINE].into_iter().filter_map(|root| {
            let key = Key::read(root, STORE)?;
            let event = event();
            (event != 0).then_some((key, event))
        });
        let keys: Vec<(Key, HANDLE)> = keys.collect();
        keys.iter().for_each(|(key, event)| {
            key.tell_of_changes(*event);
        });
        // the microphones first, they start COM for this thread
        let microphones = Microphones::new();
        let camera_news = event();
        let cameras = if camera_news == 0 { None } else { Cameras::new(camera_news) };
        Watch { keys, microphones, cameras, camera_news, recording: Vec::new(), watching: Vec::new() }
    }

    pub fn look(&mut self) -> Seen {
        self.ask();
        let holding = self.recording.iter().map(|pid| (Sense::Microphone, *pid)).chain(self.watching.iter().map(|pid| (Sense::Camera, *pid)));
        let going_on = holding.filter_map(|(sense, pid)| program_of(pid).map(|(program, name)| (sense, program, name))).collect();
        // the list comes last: what has ended in between stands there as ended
        Seen { going_on, noted: noted() }
    }

    /// Whether somebody else is at it than the last time.
    fn ask(&mut self) -> bool {
        let recording = self.microphones.as_ref().map(Microphones::recording).unwrap_or_default();
        let watching = self.cameras.as_ref().map(Cameras::watching).unwrap_or_default();
        let news = recording != self.recording || watching != self.watching;
        (self.recording, self.watching) = (recording, watching);
        news
    }

    pub fn wait(&mut self, patience: Duration) {
        let end = Instant::now() + patience;
        let events: Vec<HANDLE> = self.keys.iter().map(|(_, event)| *event).chain((self.camera_news != 0).then_some(self.camera_news)).collect();
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let step = if self.microphones.is_some() { left.min(Self::EVERY) } else { left };
            // SAFETY: handles this watch owns.
            let first = if events.is_empty() { WAIT_FAILED } else { unsafe { WaitForMultipleObjects(events.len() as u32, events.as_ptr(), 0, step.as_millis() as u32) } };
            match first {
                WAIT_TIMEOUT => {}
                WAIT_FAILED => std::thread::sleep(step),
                _ => {
                    if let Some((key, event)) = self.keys.get(first as usize) {
                        // several values change one after the other
                        std::thread::sleep(Duration::from_millis(150));
                        key.tell_of_changes(*event);
                    }
                    return;
                }
            }
            if self.ask() || left <= step {
                return;
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // the cameras report through their event, so they go first
        self.cameras = None;
        for event in self.keys.iter().map(|(_, event)| *event).chain([self.camera_news]).filter(|event| *event != 0) {
            // SAFETY: made in `new`, closed once.
            unsafe { CloseHandle(event) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_have_readable_names() {
        assert_eq!(app_name("Microsoft.WindowsCamera_8wekyb3d8bbwe"), "Windows Camera");
        assert_eq!(app_name("5319275A.WhatsAppDesktop_cv1g1gvanyjgm"), "WhatsApp");
        assert_eq!(app_name("MSTeams_8wekyb3d8bbwe"), "Microsoft Teams");
        assert_eq!(app_name("Microsoft.ScreenSketch_8wekyb3d8bbwe"), "Snipping Tool");
        assert_eq!(app_name("Microsoft.XboxTV_8wekyb3d8bbwe"), "Xbox TV");
        assert_eq!(app_name("Microsoft.MSPaint_8wekyb3d8bbwe"), "MSPaint");
        assert_eq!(app_name("nothing"), "nothing");
    }

    #[test]
    fn a_running_file_is_found_again() {
        let file = r"C:\Program Files\WindowsApps\5319275A.WhatsAppDesktop_2.2.1.0_x64__cv1g1gvanyjgm\WhatsApp.exe";
        assert!(belongs(file, "5319275A.WhatsAppDesktop_cv1g1gvanyjgm"));
        assert!(!belongs(file, "Microsoft.WindowsCamera_8wekyb3d8bbwe"));
        assert!(belongs(r"C:\a\B.exe", r"c:\A\b.exe") && !belongs(r"C:\a\b.exe", r"C:\a\c.exe"));
    }

    #[test]
    fn times_are_read() {
        // 2026-12-25 18:27:01 UTC
        assert_eq!(unix(134_426_968_210_000_000), 1_798_223_221.0);
        // whatever this PC knows, every use has an order
        assert!(noted().iter().all(|used| !used.name.is_empty() && used.until.is_none_or(|until| until >= used.since)));
    }

    #[test]
    fn a_silent_list_is_noticed() {
        let day = 86_400.0;
        assert!(still_written(19_045, 0.0, 1000.0 * day));
        assert!(still_written(26_100, 990.0 * day, 1000.0 * day));
        assert!(!still_written(26_300, 906.0 * day, 1000.0 * day));
    }

    #[test]
    fn apps_are_named_like_in_the_registry() {
        let file = r"C:\Program Files\WindowsApps\5319275A.WhatsAppDesktop_2.2.1.0_x64__cv1g1gvanyjgm\WhatsApp.exe";
        assert_eq!(family_of(file).as_deref(), Some("5319275A.WhatsAppDesktop_cv1g1gvanyjgm"));
        assert_eq!(family_of(r"C:\Program Files\Zoom\Zoom.exe"), None);
        let own = program_of(std::process::id()).unwrap();
        assert!(own.0.to_lowercase().ends_with(".exe") && !own.1.is_empty());
        assert_eq!(program_of(0xffff_fff0), None);
    }

    /// `cargo test --release --features samples -- --ignored --nocapture who_is_at_it`, while something records.
    #[test]
    #[ignore = "needs a program that records"]
    fn who_is_at_it() {
        let begun = Instant::now();
        let mut watch = Watch::new();
        println!("microphones {}, cameras {}, list {}", watch.microphones.is_some(), watch.cameras.is_some(), listed());
        let seconds = std::env::var("PULSE_TEST_SECONDS").ok().and_then(|text| text.parse().ok()).unwrap_or(20);
        while begun.elapsed() < Duration::from_secs(seconds) {
            let asked = Instant::now();
            let seen = watch.look();
            println!("{:6.1} s, asked for {:.1} ms: {:?}", begun.elapsed().as_secs_f32(), asked.elapsed().as_secs_f32() * 1000.0, seen.going_on);
            println!("          in the list {:?}", seen.noted.iter().filter(|used| crate::when::now() - used.since < 300.0).collect::<Vec<_>>());
            watch.wait(Duration::from_secs(10));
        }
    }

    #[test]
    fn waiting_ends_by_itself() {
        let begun = std::time::Instant::now();
        Watch::new().wait(Duration::from_millis(30));
        assert!(begun.elapsed() < Duration::from_secs(3));
    }
}
