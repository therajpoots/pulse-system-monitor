//! Whose PC this is, as far as Linux knows: neither companies nor licences leave a trace here that every
//! program may read.

use std::path::Path;

use super::{names, number, read};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ties {
    pub domain: Option<String>,
    pub cloud: Option<String>,
    pub managed: Option<String>,
    pub autopilot: Option<String>,
    pub tracker: bool,
    pub start_password: Option<bool>,
    pub setup_password: Option<bool>,
    pub genuine: Option<bool>,
    pub key_server: Option<String>,
    pub key_inside: bool,
    pub chip: Option<bool>,
    pub serial: String,
    pub portable: bool,
    pub set_up: Option<f64>,
}

impl Ties {
    pub fn belongs_to(&self) -> Option<&str> {
        [&self.domain, &self.cloud, &self.managed, &self.autopilot].into_iter().find_map(|who| who.as_deref())
    }
}

pub fn ties() -> Ties {
    Ties {
        key_inside: Path::new("/sys/firmware/acpi/tables/MSDM").exists(),
        chip: Some(number("/sys/class/tpm/tpm0/tpm_version_major").is_some_and(|version| version >= 2.0)),
        // only root may read it on most systems
        serial: read("/sys/class/dmi/id/product_serial").unwrap_or_default(),
        portable: number("/sys/class/dmi/id/chassis_type").is_some_and(|kind| matches!(kind as u32, 8..=12 | 14 | 30..=32)),
        ..Ties::default()
    }
}

pub fn touch_points() -> u32 {
    let list = read("/proc/bus/input/devices").unwrap_or_default().to_lowercase();
    if list.contains("touchscreen") || list.contains("touch screen") { 10 } else { 0 }
}

/// None when there is none, otherwise whether it is switched on.
pub fn bluetooth() -> Option<bool> {
    let blocked = |name: &String| {
        let folder = format!("/sys/class/rfkill/{name}");
        (read(format!("{folder}/type")).as_deref() == Some("bluetooth")).then(|| number(format!("{folder}/state")) != Some(1.0))
    };
    if names("/sys/class/bluetooth").is_empty() {
        return None;
    }
    Some(names("/sys/class/rfkill").iter().find_map(blocked) != Some(true))
}

pub fn has_camera() -> bool {
    names("/dev").iter().any(|name| name.starts_with("video"))
}
