//! Windows' power mode ("Best performance" and so on), the plan under it, and the energy saver,
//! which overrules both.

use std::ptr::null_mut;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Once;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::System::Power::{PowerGetActiveScheme, PowerSetActiveScheme, PowerSettingRegisterNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING};
use windows_sys::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE};

use super::win::{error_text, wide};

pub const BEST: &str = "best";
pub const BALANCED: &str = "balanced";
pub const SAVER: &str = "saver";

const MODE_BEST: &str = "ded574b5-45a0-4f42-8737-46345c09c238";
const MODE_BETTER: &str = "3af9b8d9-7c97-431d-ad78-34a8bfea439f";
const MODE_BALANCED: &str = "00000000-0000-0000-0000-000000000000";
const MODE_SAVER: &str = "961cc777-2547-4f9d-8174-7d86181b8a7a";

const PLAN_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
const PLAN_FAST: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
const PLAN_ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
const PLAN_SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";

/// What somebody chose in Windows: the plan and the mode for mains and for battery.
#[derive(Clone, PartialEq, Debug)]
pub struct Choice {
    plan: String,
    mains: String,
    battery: String,
}

impl Choice {
    pub fn text(&self) -> String {
        format!("{}/{}/{}", self.plan, self.mains, self.battery)
    }

    pub fn parse(text: &str) -> Option<Choice> {
        let mut parts = text.split('/').map(str::to_owned);
        let choice = Choice { plan: parts.next()?, mains: parts.next()?, battery: parts.next()? };
        [&choice.plan, &choice.mains, &choice.battery].iter().all(|p| guid(p).is_some()).then_some(choice)
    }

    /// The mode in one word for one of the two sources; empty when it is none of the known ones.
    pub fn mode(&self, on_battery: bool) -> &'static str {
        match self.plan.as_str() {
            PLAN_FAST | PLAN_ULTIMATE => return BEST,
            PLAN_SAVER => return SAVER,
            _ => {}
        }
        match if on_battery { self.battery.as_str() } else { self.mains.as_str() } {
            MODE_BEST | MODE_BETTER => BEST,
            MODE_BALANCED => BALANCED,
            MODE_SAVER => SAVER,
            _ => "",
        }
    }

    /// Whether this is already what `wanted` stands for (a word, or a written-down choice).
    pub fn fits(&self, wanted: &str) -> bool {
        match Choice::parse(wanted) {
            Some(other) => *self == other,
            None => self.mode(false) == wanted && self.mode(true) == wanted,
        }
    }
}

/// The name Windows uses for a mode.
pub fn label(mode: &str) -> &'static str {
    match mode {
        BEST => "Best performance",
        BALANCED => "Balanced",
        SAVER => "Best power efficiency",
        _ => "Custom",
    }
}

fn guid(text: &str) -> Option<GUID> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if text.len() != 36 || hex.len() != 32 {
        return None;
    }
    let value = u128::from_str_radix(&hex, 16).ok()?;
    Some(GUID {
        data1: (value >> 96) as u32,
        data2: (value >> 80) as u16,
        data3: (value >> 64) as u16,
        data4: (value as u64).to_be_bytes(),
    })
}

fn words(id: &GUID) -> String {
    let tail = u64::from_be_bytes(id.data4);
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", id.data1, id.data2, id.data3, tail >> 48, tail & 0xFFFF_FFFF_FFFF)
}

type Read = unsafe extern "system" fn(*mut GUID) -> u32;
type Write = unsafe extern "system" fn(*const GUID) -> u32;
type WriteOne = unsafe extern "system" fn(GUID) -> u32;

/// A function of powrprof.dll that not every version of Windows has.
fn export(name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    debug_assert_eq!(name.last(), Some(&0));
    unsafe {
        let module = LoadLibraryExW(wide("powrprof.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module == 0 {
            return None;
        }
        GetProcAddress(module, name.as_ptr())
    }
}

fn read_mode(name: &[u8]) -> Option<String> {
    let read: Read = unsafe { std::mem::transmute(export(name)?) };
    let mut id: GUID = unsafe { std::mem::zeroed() };
    (unsafe { read(&mut id) } == 0).then(|| words(&id))
}

fn plan() -> Option<String> {
    let mut id: *mut GUID = null_mut();
    unsafe {
        if PowerGetActiveScheme(0, &mut id) != 0 || id.is_null() {
            return None;
        }
        let text = words(&*id);
        LocalFree(id as _);
        Some(text)
    }
}

/// What is chosen now.
pub fn chosen() -> Option<Choice> {
    let plan = plan()?;
    let one = || read_mode(b"PowerGetActualOverlayScheme\0").unwrap_or_else(|| MODE_BALANCED.to_owned());
    let mains = read_mode(b"PowerGetUserConfiguredACPowerMode\0").unwrap_or_else(one);
    let battery = read_mode(b"PowerGetUserConfiguredDCPowerMode\0").unwrap_or_else(one);
    Some(Choice { plan, mains, battery })
}

/// The name of the mode chosen for the source the PC runs on now; empty when Windows does not say.
pub fn chosen_label() -> &'static str {
    let on_battery = super::win::power_status().and_then(|s| s.ac_online) == Some(false);
    chosen().map_or("", |choice| label(choice.mode(on_battery)))
}

fn set_plan(plan: &str) -> Result<(), String> {
    let id = guid(plan).ok_or("this is not a power plan")?;
    match unsafe { PowerSetActiveScheme(0, &id) } {
        0 => Ok(()),
        code => Err(error_text(code)),
    }
}

fn set_modes(mains: &str, battery: &str) -> Result<(), String> {
    let (first, second) = (guid(mains).ok_or("this is not a power mode")?, guid(battery).ok_or("this is not a power mode")?);
    let both = (export(b"PowerSetUserConfiguredACPowerMode\0"), export(b"PowerSetUserConfiguredDCPowerMode\0"));
    let code = unsafe {
        if let (Some(ac), Some(dc)) = both {
            let (ac, dc): (Write, Write) = (std::mem::transmute(ac), std::mem::transmute(dc));
            match ac(&first) {
                0 => dc(&second),
                code => code,
            }
        } else if let Some(one) = export(b"PowerSetActiveOverlayScheme\0") {
            let one: WriteOne = std::mem::transmute(one);
            one(first)
        } else {
            return Err("this version of Windows has no power modes".to_owned());
        }
    };
    if code == 0 {
        Ok(())
    } else {
        Err(error_text(code))
    }
}

/// Chooses a mode by its word, or puts a written-down choice back.
pub fn choose(wanted: &str) -> Result<(), String> {
    let now = chosen().ok_or("Windows does not say which power plan is on")?;
    if now.fits(wanted) {
        return Ok(());
    }
    if let Some(before) = Choice::parse(wanted) {
        if before.plan != now.plan {
            set_plan(&before.plan)?;
        }
        return set_modes(&before.mains, &before.battery);
    }
    let (mode, old_plan) = match wanted {
        BEST => (MODE_BEST, PLAN_FAST),
        BALANCED => (MODE_BALANCED, PLAN_BALANCED),
        SAVER => (MODE_SAVER, PLAN_SAVER),
        _ => return Err("this is not a power mode".to_owned()),
    };
    // the modes only count on top of the balanced plan
    if matches!(now.plan.as_str(), PLAN_FAST | PLAN_ULTIMATE | PLAN_SAVER) {
        set_plan(PLAN_BALANCED)?;
    }
    set_modes(mode, mode).or_else(|why| set_plan(old_plan).map_err(|_| why))
}

// ---- what the plan does by itself ---------------------------------------------------------

/// One setting of the active plan in words, for mains and for battery.
pub struct Setting {
    pub name: &'static str,
    pub mains: String,
    pub battery: String,
}

/// When Windows switches the display off or goes to sleep, and what the lid and the button do.
pub fn plan_settings() -> Vec<Setting> {
    const SLEEP: &str = "238c9fa8-0aad-41ed-83f4-97be242c8f20";
    const BUTTONS: &str = "4f971e89-eebd-4455-a8de-9e59040e7347";
    const ALL: [(&str, &str, &str, bool); 5] = [
        ("Display off", "7516b95f-f776-4464-8c53-06167f40cc99", "3c0bc021-c8a8-4e07-a973-6b14cbcb2b7e", true),
        ("Sleep", SLEEP, "29f6c1db-86da-48c5-9fdb-f2b67b1f44da", true),
        ("Hibernate", SLEEP, "9d7815a6-7ee4-497e-8888-515a05f02364", true),
        ("Lid closed", BUTTONS, "5ca83367-6e45-459f-a27b-476b1d01c936", false),
        ("Power button", BUTTONS, "7648efa3-dd9c-4e3e-b566-50f929386280", false),
    ];
    let after = |seconds: u32| match seconds {
        0 => "never".to_owned(),
        // some plans say "never" with the highest number there is
        s if s > 30 * 86_400 => "never".to_owned(),
        s if s < 60 => format!("{s} s"),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s => format!("{} min", s / 60),
    };
    let does = |choice: u32| ["nothing", "sleep", "hibernate", "shut down", "display off"].get(choice as usize).map_or("other", |w| w).to_owned();
    ALL.iter()
        .filter_map(|(name, group, setting, timed)| {
            let (mains, battery) = value_of(group, setting)?;
            let words = |value: Option<u32>| value.map_or_else(String::new, |v| if *timed { after(v) } else { does(v) });
            Some(Setting { name, mains: words(mains), battery: words(battery) })
        })
        .collect()
}

/// A value of the active plan for mains and for battery; nothing when this PC does not have it.
pub fn value_of(group: &str, setting: &str) -> Option<(Option<u32>, Option<u32>)> {
    use windows_sys::Win32::System::Power::{PowerReadACValueIndex, PowerReadDCValueIndex};
    let (group, setting) = (guid(group)?, guid(setting)?);
    let mut plan: *mut GUID = null_mut();
    unsafe {
        if PowerGetActiveScheme(0, &mut plan) != 0 || plan.is_null() {
            return None;
        }
        let (mut mains, mut battery) = (0u32, 0u32);
        let first = PowerReadACValueIndex(0, plan, &group, &setting, &mut mains) == 0;
        let second = PowerReadDCValueIndex(0, plan, &group, &setting, &mut battery) == 0;
        LocalFree(plan as _);
        (first || second).then(|| (first.then_some(mains), second.then_some(battery)))
    }
}

/// "Maximum processor state" of the plan, the oldest of these settings and one that every PC follows.
const PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const HIGHEST: &str = "bc5038f7-23e0-4960-96da-33abaf5935ec";

/// The highest speed Windows gives the processor, in percent of its base clock, on mains and on
/// battery. 100 is everything, with the boost above the base clock; 99 is without the boost.
pub fn speed_limit() -> Option<(u32, u32)> {
    value_of(PROCESSOR, HIGHEST).and_then(|(mains, battery)| Some((mains?, battery?)))
}

pub fn set_speed_limit(mains: u32, battery: u32) -> Result<(), String> {
    use windows_sys::Win32::System::Power::{PowerWriteACValueIndex, PowerWriteDCValueIndex};
    const LEAST: u32 = 20;
    let (Some(group), Some(setting)) = (guid(PROCESSOR), guid(HIGHEST)) else { return Err(String::new()) };
    let mut plan: *mut GUID = null_mut();
    unsafe {
        let code = PowerGetActiveScheme(0, &mut plan);
        if code != 0 || plan.is_null() {
            return Err(error_text(code));
        }
        let mut code = PowerWriteACValueIndex(0, plan, &group, &setting, mains.clamp(LEAST, 100));
        if code == 0 {
            code = PowerWriteDCValueIndex(0, plan, &group, &setting, battery.clamp(LEAST, 100));
        }
        if code == 0 {
            // the active plan takes effect again with its new value
            code = PowerSetActiveScheme(0, plan);
        }
        LocalFree(plan as _);
        if code == 0 { Ok(()) } else { Err(error_text(code)) }
    }
}

// ---- energy saver -----------------------------------------------------------------------

/// 0 = Windows has not said, 1 = off, 2 = on, 3 = on with the strongest saving.
static SAVING: AtomicU8 = AtomicU8::new(0);

const ENERGY_SAVER_STATUS: GUID = GUID { data1: 0x550E_8400, data2: 0xE29B, data3: 0x41D4, data4: [0xA7, 0x16, 0x44, 0x66, 0x55, 0x44, 0x00, 0x00] };

unsafe extern "system" fn told(_context: *const std::ffi::c_void, kind: u32, setting: *const std::ffi::c_void) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
        let setting = &*(setting as *const POWERBROADCAST_SETTING);
        if setting.DataLength >= 1 {
            SAVING.store(setting.Data[0].saturating_add(1), Ordering::Relaxed);
        }
    }
    0
}

/// Whether Windows' energy saver is on, also while plugged in (Windows 11 24H2 and newer).
/// Windows reports every change by itself, so asking costs nothing.
pub fn energy_saver() -> Option<bool> {
    static LISTEN: Once = Once::new();
    LISTEN.call_once(|| {
        let recipient: &'static DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(told), Context: null_mut() }));
        let mut handle = null_mut();
        unsafe { PowerSettingRegisterNotification(&ENERGY_SAVER_STATUS, DEVICE_NOTIFY_CALLBACK, recipient as *const _ as isize, &mut handle) };
    });
    match SAVING.load(Ordering::Relaxed) {
        0 => None,
        1 => Some(false),
        _ => Some(true),
    }
}

/// The mode in force now as Windows last said it, 0xFF = it has not said anything yet.
static IN_FORCE: AtomicU8 = AtomicU8::new(0xFF);

unsafe extern "system" fn mode_told(mode: i32, _context: *const std::ffi::c_void) {
    IN_FORCE.store(mode.clamp(0, 0xFE) as u8, Ordering::Relaxed);
}

/// The power mode Windows works with at the moment, which is not always the chosen one; empty when it
/// does not say. Windows reports every change by itself: asking for the mode with
/// PowerGetEffectiveOverlayScheme takes a fifth of a second and more each time.
pub fn in_force() -> &'static str {
    type Told = unsafe extern "system" fn(i32, *const std::ffi::c_void);
    type Listen = unsafe extern "system" fn(u32, Option<Told>, *const std::ffi::c_void, *mut *mut std::ffi::c_void) -> i32;
    const WITH_GAME_MODE: u32 = 2;
    static LISTEN: Once = Once::new();
    LISTEN.call_once(|| {
        if let Some(listen) = export(b"PowerRegisterForEffectivePowerModeNotifications\0") {
            let mut handle = null_mut();
            unsafe {
                let listen: Listen = std::mem::transmute(listen);
                listen(WITH_GAME_MODE, Some(mode_told), std::ptr::null(), &mut handle);
            }
        }
    });
    mode_name(IN_FORCE.load(Ordering::Relaxed))
}

/// Windows' numbers for the modes (EFFECTIVE_POWER_MODE).
fn mode_name(mode: u8) -> &'static str {
    match mode {
        // the battery saver, and the best efficiency
        0 | 1 => "Best power efficiency",
        2 => "Balanced",
        3 => "Better performance",
        4 => "Best performance",
        5 => "Game mode",
        6 => "Mixed reality",
        _ => "",
    }
}

/// The page of Windows' settings with the energy saver and the power mode.
pub const SETTINGS_PAGE: &str = "ms-settings:powersleep";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_survive_the_round_trip() {
        for id in [MODE_BEST, MODE_BETTER, MODE_BALANCED, MODE_SAVER, PLAN_BALANCED, PLAN_FAST] {
            assert_eq!(words(&guid(id).unwrap()), id);
        }
        assert!(guid("best").is_none());
        assert!(guid("ded574b5-45a0-4f42-8737-46345c09c23").is_none());
    }

    #[test]
    fn a_choice_knows_its_mode() {
        let choice = |plan: &str, mains: &str, battery: &str| Choice { plan: plan.to_owned(), mains: mains.to_owned(), battery: battery.to_owned() };
        let mixed = choice(PLAN_BALANCED, MODE_BEST, MODE_SAVER);
        assert_eq!((mixed.mode(false), mixed.mode(true)), (BEST, SAVER));
        assert!(!mixed.fits(BEST), "the battery side differs");
        assert!(mixed.fits(&mixed.text()));
        assert!(choice(PLAN_BALANCED, MODE_BEST, MODE_BEST).fits(BEST));
        // a high-performance plan has no modes under it
        assert!(choice(PLAN_ULTIMATE, MODE_BALANCED, MODE_BALANCED).fits(BEST));
        assert_eq!(Choice::parse(&mixed.text()), Some(mixed));
        assert_eq!(Choice::parse("best"), None);
        assert_eq!(Choice::parse("a/b/c"), None);
    }

    /// Chooses what is chosen already, so nothing changes on the PC the test runs on.
    #[test]
    fn windows_answers() {
        let Some(now) = chosen() else { return };
        println!("chosen: {} (mains {}, battery {})", now.text(), label(now.mode(false)), label(now.mode(true)));
        assert_eq!(set_modes(&now.mains, &now.battery), Ok(()));
        assert_eq!(chosen(), Some(now.clone()));
        assert_eq!(choose(&now.text()), Ok(()));
        if let Some((mains, battery)) = speed_limit() {
            println!("processor at most {mains} % on mains, {battery} % on battery");
            assert_eq!(set_speed_limit(mains, battery), Ok(()));
            assert_eq!(speed_limit(), Some((mains, battery)));
        }
        energy_saver();
        in_force();
        std::thread::sleep(std::time::Duration::from_millis(400));
        println!("energy saver: {:?}, in force: {:?}", energy_saver(), in_force());
    }
}
