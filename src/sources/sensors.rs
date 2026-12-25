//! What Windows notes about the camera, the microphone and the place: the last use of each program,
//! in the part of the registry that its own privacy settings show.

use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};

use super::reg::{self, Key, Root, Value};
use super::{front, win};
use crate::privacy::{Sense, Use};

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

/// The last use of every program.
pub fn uses() -> Vec<Use> {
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
    let mut words = String::new();
    let mut before = ' ';
    for c in name.chars() {
        // "WhatsAppDesktop", but not "MSTeams" or "XboxTV"
        if c.is_uppercase() && before.is_lowercase() {
            words.push(' ');
        }
        words.push(c);
        before = c;
    }
    // names that everybody knows better in one word
    words.replace("Whats App", "WhatsApp").trim_end_matches(" Desktop").to_owned()
}

/// Sleeps until Windows writes something down.
pub struct Watch {
    keys: Vec<(Key, HANDLE)>,
}

impl Watch {
    pub fn new() -> Watch {
        let keys = [reg::USER, reg::MACHINE].into_iter().filter_map(|root| {
            let key = Key::read(root, STORE)?;
            // SAFETY: an event without a name, closed when the watch ends.
            let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
            (event != 0).then_some((key, event))
        });
        let watch = Watch { keys: keys.collect() };
        watch.keys.iter().for_each(|(key, event)| {
            key.tell_of_changes(*event);
        });
        watch
    }

    pub fn wait(&mut self, patience: Duration) {
        if self.keys.is_empty() {
            std::thread::sleep(patience);
            return;
        }
        let events: Vec<HANDLE> = self.keys.iter().map(|(_, event)| *event).collect();
        // SAFETY: handles this watch owns.
        let first = unsafe { WaitForMultipleObjects(events.len() as u32, events.as_ptr(), 0, patience.as_millis() as u32) };
        if first == WAIT_TIMEOUT {
            return;
        }
        // several values change one after the other
        std::thread::sleep(Duration::from_millis(150));
        if let Some((key, event)) = self.keys.get(first as usize) {
            key.tell_of_changes(*event);
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        for (_, event) in &self.keys {
            // SAFETY: made in `new`, closed once.
            unsafe { CloseHandle(*event) };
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
        assert_eq!(app_name("MSTeams_8wekyb3d8bbwe"), "MSTeams");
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
        assert!(uses().iter().all(|used| !used.name.is_empty() && used.until.is_none_or(|until| until >= used.since)));
    }

    #[test]
    fn waiting_ends_by_itself() {
        let begun = std::time::Instant::now();
        Watch::new().wait(Duration::from_millis(30));
        assert!(begun.elapsed() < Duration::from_secs(3));
    }
}
