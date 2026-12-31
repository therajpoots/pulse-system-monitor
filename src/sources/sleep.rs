//! Holding sleep off, how long nobody has touched the PC, and putting it to sleep or switching it off.

use crate::awake::Caps;

/// The request belongs to the thread that makes it.
pub fn hold(on: bool) {
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
    unsafe {
        SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
    }
}

pub fn untouched_seconds() -> f64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if GetLastInputInfo(&mut info) == 0 {
            return 0.0;
        }
        GetTickCount().wrapping_sub(info.dwTime) as f64 / 1000.0
    }
}

pub fn capabilities() -> Caps {
    use windows_sys::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};
    unsafe {
        let mut caps: SYSTEM_POWER_CAPABILITIES = std::mem::zeroed();
        if GetPwrCapabilities(&mut caps) == 0 {
            return Caps::default();
        }
        let modern = caps.AoAc != 0;
        Caps {
            sleep: modern || caps.SystemS3 != 0 || caps.SystemS1 != 0,
            modern: modern && caps.SystemS3 == 0,
            hibernate: caps.SystemS4 != 0 && caps.HiberFilePresent != 0,
        }
    }
}

/// "Put the computer to sleep after" of the active plan: mains, battery.
pub fn timeouts() -> (Option<u32>, Option<u32>) {
    super::powermode::value_of("238c9fa8-0aad-41ed-83f4-97be242c8f20", "29f6c1db-86da-48c5-9fdb-f2b67b1f44da").unwrap_or_default()
}

/// `/t 0` without `/f`: a program with unsaved work can still stop it. Any delay in the
/// command itself would force programs to close.
pub fn shut_down(restart: bool, force: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// Windows is closing already.
    const UNDER_WAY: [i32; 2] = [1115, 1190];
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let mut command = std::process::Command::new(format!(r"{root}\System32\shutdown.exe"));
    command.args([if restart { "/r" } else { "/s" }, "/t", "0"]);
    if force {
        command.arg("/f");
    }
    command.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    match command.status().map_err(|e| e.to_string())?.code().unwrap_or(-1) {
        code if code == 0 || UNDER_WAY.contains(&code) => Ok(()),
        code => Err(format!("Windows error {code}.")),
    }
}

pub fn suspend(hibernate: bool) {
    use windows_sys::Win32::System::Power::SetSuspendState;
    super::win::switch_on(super::win::Right::ShutDown);
    unsafe {
        SetSuspendState(hibernate as u8, 0, 0);
    }
}
