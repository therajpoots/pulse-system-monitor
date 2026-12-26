//! The charge limit. The drivers of most laptop makers hand the level to the firmware, which keeps it by
//! itself: two small files say from where to where it charges. Only root may write them, so a helper
//! asks once (`pkexec`); nothing has to keep running.

use super::{number, win};
use crate::sources::charge::{self, Doing, Plan};
use crate::sources::{clocks, fans};

const LIMIT: &str = "charge_control_end_threshold";
const RESUME: &str = "charge_control_start_threshold";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    pub charge: Option<charge::State>,
    pub fans: Option<fans::State>,
    pub turns: Option<[u16; 2]>,
    pub clock: Option<clocks::State>,
    pub old: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Leave,
    Limit(Plan),
    NoLimit,
    Full(bool),
    Fans(u8),
    Pulse { there: bool, keys: bool },
    Turns,
    Clock(u16),
}

/// Whether the battery has such a file, and whether there is one for the lower level too.
pub fn offered() -> Option<bool> {
    let folder = win::battery_folder()?;
    folder.join(LIMIT).exists().then(|| folder.join(RESUME).exists())
}

/// Whether Pulse may write it without a question.
pub fn open_to_us() -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Some(file) = win::battery_folder().map(|folder| folder.join(LIMIT)) else { return false };
    std::ffi::CString::new(file.as_os_str().as_bytes()).is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

/// What the firmware holds now; None while it charges to the end.
pub fn state() -> Option<State> {
    let folder = win::battery_folder()?;
    let limit = number(folder.join(LIMIT))?.clamp(0.0, 100.0) as u8;
    if limit == 0 || limit >= 100 {
        return None;
    }
    let resume = number(folder.join(RESUME)).map_or(limit, |level| (level.clamp(0.0, 100.0) as u8).min(limit));
    let power = win::power_status()?;
    let percent = power.percent.unwrap_or(0);
    let doing = match () {
        _ if power.ac_online == Some(false) => Doing::OnBattery,
        _ if power.charging => Doing::Charging,
        _ => Doing::Resting,
    };
    Some(State { charge: Some(charge::State { doing, plan: Plan { limit, resume }, percent, full: false, error: 0 }), ..State::default() })
}

fn write(plan: Plan) -> Result<(), u32> {
    let folder = win::battery_folder().ok_or(super::firmware::NOT_SUPPORTED)?;
    let put = |file: &str, level: u8| std::fs::write(folder.join(file), level.to_string()).map_err(|e| e.raw_os_error().unwrap_or(5) as u32);
    let lower = folder.join(RESUME).exists();
    // the firmware refuses a lower level above the upper one, so the order depends on the way
    if lower {
        let _ = put(RESUME, plan.resume);
    }
    put(LIMIT, plan.limit)?;
    if lower {
        put(RESUME, plan.resume)?;
    }
    Ok(())
}

pub fn start(plan: Option<Plan>, _least: u8, _clock: u16) -> Result<(), u32> {
    plan.map_or(Ok(()), write)
}

/// Charges to the end again.
pub fn release() -> Result<(), u32> {
    write(Plan { limit: 100, resume: 95 })
}

/// Orders work only where the file is open to everybody; elsewhere the helper asks.
pub fn send(order: Order) -> bool {
    match order {
        Order::Limit(plan) => open_to_us() && write(plan).is_ok(),
        Order::NoLimit => open_to_us() && release().is_ok(),
        _ => false,
    }
}

pub fn run(_args: &[String]) -> i32 {
    0
}
