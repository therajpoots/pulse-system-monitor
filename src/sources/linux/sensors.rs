//! Camera and microphone on Linux: who holds the device files of the cameras open, and whether a
//! sound card is recording. The programs of other users stay unseen without more rights.

use std::time::Duration;

use super::{names, read};
use crate::privacy::{Seen, Sense};

pub const AVAILABLE: bool = true;

/// The desktops have no common page for this.
pub fn settings_page(_sense: Sense) -> &'static str {
    ""
}

/// Linux does not write down who used what: Pulse only knows what it sees itself.
pub fn listed() -> bool {
    cfg!(feature = "samples") && std::env::var_os("PULSE_SAMPLE_PRIVACY").is_some()
}

fn cameras() -> bool {
    names("/dev").iter().any(|name| name.starts_with("video"))
}

/// Programs that hold a camera, by the links to their open files.
fn on_camera() -> Vec<u32> {
    let mut found = Vec::new();
    for pid in names("/proc").into_iter().filter_map(|name| name.parse::<u32>().ok()) {
        let Ok(files) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        let holds = files.flatten().filter_map(|file| std::fs::read_link(file.path()).ok()).any(|link| link.to_string_lossy().starts_with("/dev/video"));
        if holds {
            found.push(pid);
        }
    }
    found
}

/// Owners of the recording side of the sound cards.
fn on_microphone() -> Vec<u32> {
    let mut found = Vec::new();
    for card in names("/proc/asound").into_iter().filter(|name| name.starts_with("card")) {
        for device in names(format!("/proc/asound/{card}")).into_iter().filter(|name| name.starts_with("pcm") && name.ends_with('c')) {
            for sub in names(format!("/proc/asound/{card}/{device}")).into_iter().filter(|name| name.starts_with("sub")) {
                found.extend(read(format!("/proc/asound/{card}/{device}/{sub}/status")).and_then(|status| owner(&status)));
            }
        }
    }
    found
}

/// The process in the status of a sound device that is running.
fn owner(status: &str) -> Option<u32> {
    let value = |name: &str| status.lines().find_map(|line| line.split_once(':').filter(|(key, _)| key.trim() == name).map(|(_, value)| value.trim()));
    (value("state")? == "RUNNING").then(|| value("owner_pid")?.parse().ok())?
}

/// The program file and its name. The sound servers record for others and cannot say for whom here.
fn program(pid: u32) -> Option<(String, String)> {
    let name = read(format!("/proc/{pid}/comm"))?;
    let file = std::fs::read_link(format!("/proc/{pid}/exe")).map(|path| path.to_string_lossy().into_owned()).unwrap_or_else(|_| name.clone());
    let shown = if ["pipewire", "pulseaudio", "wireplumber"].iter().any(|server| name.starts_with(server)) { format!("a program, through {name}") } else { name };
    Some((file, shown))
}

/// Linux does not wake anybody up for this, so somebody has to look now and then.
pub struct Watch;

impl Watch {
    pub fn new() -> Watch {
        Watch
    }

    pub fn look(&mut self) -> Seen {
        let mut holding = Vec::new();
        if cameras() {
            holding.extend(on_camera().into_iter().map(|pid| (Sense::Camera, pid)));
        }
        holding.extend(on_microphone().into_iter().map(|pid| (Sense::Microphone, pid)));
        let going_on = holding.into_iter().filter_map(|(sense, pid)| program(pid).map(|(file, name)| (sense, file, name))).collect();
        Seen { going_on, noted: Vec::new() }
    }

    pub fn wait(&mut self, patience: Duration) {
        std::thread::sleep(patience.min(Duration::from_secs(4)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_card_names_its_owner() {
        assert_eq!(owner("state: RUNNING\nowner_pid   : 1234\ntrigger_time: 1.0"), Some(1234));
        assert_eq!(owner("closed"), None);
        assert_eq!(owner("state: XRUN\nowner_pid   : 1234"), None);
    }
}
