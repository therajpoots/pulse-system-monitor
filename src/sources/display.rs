//! Refresh rate of the displays.

use super::win::wide;
use windows_sys::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplaySettingsW, DEVMODEW, DISPLAY_DEVICEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY,
    DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
};

pub const MAX: &str = "max";

#[derive(Clone, PartialEq, Debug)]
pub struct Display {
    /// Windows' own name, such as `\\.\DISPLAY1`.
    pub device: String,
    pub hz: u32,
    /// What it can do at the resolution it has now, slowest first.
    pub rates: Vec<u32>,
}

impl Display {
    /// The rate `wanted` stands for: the highest, or the nearest one that is not above it.
    fn rate(&self, wanted: &str) -> u32 {
        let highest = self.rates.last().copied().unwrap_or(self.hz);
        match wanted.parse::<u32>() {
            Ok(hz) => self.rates.iter().rev().copied().find(|r| *r <= hz).or(self.rates.first().copied()).unwrap_or(self.hz),
            Err(_) => highest,
        }
    }
}

fn mode_of(device: &[u16], number: u32) -> Option<DEVMODEW> {
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    (unsafe { EnumDisplaySettingsW(device.as_ptr(), number, &mut mode) } != 0).then_some(mode)
}

/// Every display the desktop is shown on.
pub fn displays() -> Vec<Display> {
    let mut out = Vec::new();
    for index in 0..16 {
        let mut found: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        found.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut found, 0) } == 0 {
            break;
        }
        if found.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
            continue;
        }
        let length = found.DeviceName.iter().position(|c| *c == 0).unwrap_or(found.DeviceName.len());
        let device = String::from_utf16_lossy(&found.DeviceName[..length]);
        let name = wide(&device);
        let Some(now) = mode_of(&name, ENUM_CURRENT_SETTINGS) else { continue };
        let mut rates: Vec<u32> = (0..)
            .map_while(|number| mode_of(&name, number))
            .filter(|m| (m.dmPelsWidth, m.dmPelsHeight) == (now.dmPelsWidth, now.dmPelsHeight) && m.dmDisplayFrequency > 1)
            .map(|m| m.dmDisplayFrequency)
            .collect();
        rates.sort_unstable();
        rates.dedup();
        out.push(Display { device, hz: now.dmDisplayFrequency, rates });
    }
    out
}

/// The rates in use, written down so that they can be put back.
pub fn text(displays: &[Display]) -> String {
    displays.iter().map(|d| format!("{}:{}", d.device, d.hz)).collect::<Vec<_>>().join(",")
}

/// What `wanted` means for each display: a number, `max`, or rates that were written down.
fn plan<'a>(wanted: &str, displays: &'a [Display]) -> Vec<(&'a Display, u32)> {
    let written: Vec<(&str, u32)> = wanted.split(',').filter_map(|part| part.rsplit_once(':')).filter_map(|(device, hz)| Some((device, hz.parse().ok()?))).collect();
    displays
        .iter()
        .filter_map(|d| {
            let hz = if written.is_empty() { d.rate(wanted) } else { written.iter().find(|(device, _)| *device == d.device)?.1 };
            Some((d, hz))
        })
        .collect()
}

pub fn fits(wanted: &str, displays: &[Display]) -> bool {
    plan(wanted, displays).iter().all(|(d, hz)| d.hz == *hz)
}

/// Changes the rates until Windows signs out; takes a second or two, and the picture goes black
/// for a moment.
pub fn set(wanted: &str) -> Result<(), String> {
    let displays = displays();
    for (display, hz) in plan(wanted, &displays) {
        if display.hz == hz || !display.rates.contains(&hz) {
            continue;
        }
        let name = wide(&display.device);
        let Some(mut mode) = mode_of(&name, ENUM_CURRENT_SETTINGS) else { continue };
        mode.dmDisplayFrequency = hz;
        mode.dmFields = DM_DISPLAYFREQUENCY | DM_PELSWIDTH | DM_PELSHEIGHT;
        let answer = unsafe { ChangeDisplaySettingsExW(name.as_ptr(), &mode, 0, 0, std::ptr::null()) };
        if answer != DISP_CHANGE_SUCCESSFUL {
            return Err(format!("the display does not take {hz} Hz"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> Vec<Display> {
        vec![
            Display { device: r"\\.\DISPLAY1".to_owned(), hz: 60, rates: vec![40, 60] },
            Display { device: r"\\.\DISPLAY2".to_owned(), hz: 60, rates: vec![50, 59, 60, 120, 144] },
        ]
    }

    #[test]
    fn a_wish_means_something_for_every_display() {
        let displays = pair();
        let rates = |wanted: &str| plan(wanted, &displays).iter().map(|(_, hz)| *hz).collect::<Vec<_>>();
        assert_eq!(rates(MAX), [60, 144]);
        assert_eq!(rates("60"), [60, 60]);
        assert_eq!(rates("100"), [60, 60]);
        assert_eq!(rates("30"), [40, 50], "slower than it can: the slowest");
        assert_eq!(rates(r"\\.\DISPLAY2:120"), [120], "only what was written down");
        assert!(fits("60", &displays) && !fits(MAX, &displays));
        assert!(fits(&text(&displays), &displays));
    }

    #[test]
    fn reads_this_pc() {
        for d in displays() {
            println!("{} {} Hz of {:?}", d.device, d.hz, d.rates);
            assert!(d.rates.contains(&d.hz));
        }
    }
}
