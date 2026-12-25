//! A pretended HP laptop, for looking at pages and testing the keeper without touching the real one
//! (feature `samples`). `PULSE_SAMPLE_LAPTOP` names a file with one `key=value` per line; what the
//! BIOS is told is written back into it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::win::PowerStatus;
use crate::snapshot::BatterySample;

fn file() -> Option<PathBuf> {
    std::env::var_os("PULSE_SAMPLE_LAPTOP").map(PathBuf::from)
}

pub fn there() -> bool {
    file().is_some()
}

fn read() -> Option<BTreeMap<String, u32>> {
    let text = std::fs::read_to_string(file()?).ok()?;
    Some(text.lines().filter_map(|line| line.split_once('=')).filter_map(|(key, value)| Some((key.trim().to_owned(), value.trim().parse().ok()?))).collect())
}

fn note(changes: &[(&str, u32)]) {
    let (Some(path), Some(mut values)) = (file(), read()) else { return };
    for (key, value) in changes {
        values.insert((*key).to_owned(), *value);
    }
    let text: String = values.iter().map(|(key, value)| format!("{key}={value}\n")).collect();
    let _ = std::fs::write(path, text);
}

pub fn power(real: PowerStatus) -> PowerStatus {
    let Some(values) = read() else { return real };
    let value = |key: &str, usual: u32| values.get(key).copied().unwrap_or(usual);
    let (mains, percent) = (value("mains", 1) == 1, value("percent", 50));
    PowerStatus { ac_online: Some(mains), battery_present: true, charging: mains && value("paused", 0) == 0 && percent < 100, percent: Some(percent as u8), ..real }
}

/// What the battery itself says, in step with the above.
pub fn battery(real: Option<BatterySample>) -> Option<BatterySample> {
    if !there() {
        return real;
    }
    let power = power(PowerStatus::default());
    let discharging = power.ac_online == Some(false);
    let rate = if power.charging { 41_000 } else if discharging { -14_500 } else { 0 };
    let capacity_mwh = power.percent.map(|percent| percent as u32 * 570);
    Some(BatterySample { charging: power.charging, discharging, rate_mw: Some(rate), capacity_mwh, ..real.unwrap_or_default() })
}

/// The answer of the BIOS; None when there is no pretended laptop.
pub fn answer(write: bool, kind: u32, data: &[u8]) -> Option<Result<Vec<u8>, u32>> {
    const CHARGE: u32 = 0x2B;
    const THERMAL: u32 = 0x28;
    let values = read()?;
    let value = |key: &str, usual: u32| values.get(key).copied().unwrap_or(usual);
    let byte = |at: usize| data.get(at).copied().unwrap_or(0) as u32;
    if let Some(code) = values.get("fails").filter(|code| **code != 0) {
        return Some(Err(*code));
    }
    Some(Ok(match (write, kind, byte(0)) {
        (true, CHARGE, _) => {
            note(&[("paused", (byte(1) == 5) as u32)]);
            Vec::new()
        }
        (false, CHARGE, _) => {
            let state = if value("mains", 1) == 0 { 2 } else { value("paused", 0) * 4 };
            vec![state as u8, 0xFF, 0, 0]
        }
        (true, THERMAL, 0x30) => {
            note(&[("target1", byte(2)), ("target2", byte(4))]);
            Vec::new()
        }
        (false, THERMAL, what) => {
            let ticks = |key: &str| if value(key, 255) == 255 { value("own", 100) as u8 } else { value(key, 255) as u8 };
            let mut bytes = vec![0u8; 128];
            match what {
                0..=2 | 4 => bytes[..3].copy_from_slice(&[1, value("celsius", 45) as u8, 40]),
                3 => bytes[..2].copy_from_slice(&[1, (245_760 * 100 / ticks("target1").max(1) as u32 / 5_200) as u8]),
                7 => bytes[..5].copy_from_slice(&[2, 0, ticks("target1"), 0, ticks("target2")]),
                8 => bytes[..5].copy_from_slice(&[2, 0, value("target1", 255) as u8, 0, value("target2", 255) as u8]),
                _ => {}
            }
            bytes
        }
        _ => return Some(Err(super::firmware::NOT_SUPPORTED)),
    }))
}
