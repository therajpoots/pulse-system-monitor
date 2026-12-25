//! The power profile of the desktop (power-profiles-daemon or tuned), else the platform profile of the
//! firmware, which only root may change.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{read, told};

pub const BEST: &str = "best";
pub const BALANCED: &str = "balanced";
pub const SAVER: &str = "saver";

const PLATFORM: &str = "/sys/firmware/acpi/platform_profile";

/// What is chosen, in the word of the system.
#[derive(Clone, PartialEq, Debug)]
pub struct Choice {
    profile: String,
}

impl Choice {
    pub fn text(&self) -> String {
        self.profile.clone()
    }

    pub fn parse(text: &str) -> Option<Choice> {
        let known = matches!(text, "performance" | "balanced" | "power-saver");
        known.then(|| Choice { profile: text.to_owned() })
    }

    pub fn mode(&self, _on_battery: bool) -> &'static str {
        match self.profile.as_str() {
            "performance" | "balanced-performance" => BEST,
            "balanced" => BALANCED,
            "power-saver" | "low-power" | "quiet" | "cool" => SAVER,
            _ => "",
        }
    }

    pub fn fits(&self, wanted: &str) -> bool {
        self.profile == wanted || self.mode(false) == wanted
    }
}

/// The name people know a mode by.
pub fn label(mode: &str) -> &'static str {
    match mode {
        BEST => "Performance",
        BALANCED => "Balanced",
        SAVER => "Power saver",
        _ => "Custom",
    }
}

pub fn chosen() -> Option<Choice> {
    static SEEN: Mutex<Option<(Instant, Option<Choice>)>> = Mutex::new(None);
    let mut seen = SEEN.lock().ok()?;
    if let Some((at, choice)) = seen.as_ref() {
        if at.elapsed() < Duration::from_secs(4) {
            return choice.clone();
        }
    }
    let profile = told("powerprofilesctl", &["get"]).or_else(|| read(PLATFORM));
    let choice = profile.map(|profile| Choice { profile });
    *seen = Some((Instant::now(), choice.clone()));
    choice
}

pub fn chosen_label() -> &'static str {
    chosen().map_or("", |choice| label(choice.mode(false)))
}

pub fn choose(wanted: &str) -> Result<(), String> {
    let profile = match wanted {
        BEST => "performance",
        BALANCED => "balanced",
        SAVER => "power-saver",
        other => other,
    };
    if Choice::parse(profile).is_none() {
        return Err("this is not a power mode".to_owned());
    }
    match told("powerprofilesctl", &["set", profile]) {
        Some(_) => Ok(()),
        None => Err("this Linux has no power profiles (package power-profiles-daemon)".to_owned()),
    }
}

pub struct Setting {
    pub name: &'static str,
    pub mains: String,
    pub battery: String,
}

/// When the screen goes off and the PC sleeps is a matter of the desktop.
pub fn plan_settings() -> Vec<Setting> {
    Vec::new()
}

pub fn value_of(_group: &str, _setting: &str) -> Option<(Option<u32>, Option<u32>)> {
    None
}

pub fn speed_limit() -> Option<(u32, u32)> {
    None
}

pub fn set_speed_limit(_mains: u32, _battery: u32) -> Result<(), String> {
    Err("only root may do that on Linux".to_owned())
}

pub fn energy_saver() -> Option<bool> {
    Some(false)
}

pub fn in_force() -> &'static str {
    chosen_label()
}

pub const SETTINGS_PAGE: &str = "";
