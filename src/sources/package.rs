//! Pulse as a package, from the Microsoft Store or as an MSIX file. Windows then gives it an identity and
//! keeps its files and its part of the registry to itself, and the Store brings new versions. Some ways of
//! a plain program do not work there; what takes their place is here.

use std::sync::OnceLock;

use windows::core::HSTRING;
use windows::ApplicationModel::{Package, PackageSignatureKind, StartupTask, StartupTaskState};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows_sys::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;

/// The start with Windows, by its name in the manifest of the package.
const TASK: &str = "PulseStart";

/// The name under which the Store knows this package; None for a plain program.
fn family() -> Option<&'static str> {
    static FAMILY: OnceLock<Option<String>> = OnceLock::new();
    let read = || unsafe {
        let mut length = 0;
        if GetCurrentPackageFamilyName(&mut length, std::ptr::null_mut()) != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut name = vec![0u16; length as usize];
        (GetCurrentPackageFamilyName(&mut length, name.as_mut_ptr()) == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&name).trim_end_matches('\0').to_owned())
    };
    FAMILY.get_or_init(read).as_deref()
}

/// Whether this copy came as such a package.
pub fn packaged() -> bool {
    family().is_some()
}

/// Whether the Store brought it, which then brings the new versions, too.
pub fn from_store() -> bool {
    static STORE: OnceLock<bool> = OnceLock::new();
    packaged() && *STORE.get_or_init(|| Package::Current().and_then(|own| own.SignatureKind()).is_ok_and(|kind| kind == PackageSignatureKind::Store))
}

/// The page of Pulse in the Store.
pub fn store_page() -> String {
    format!("ms-windows-store://pdp/?PFN={}", family().unwrap_or_default())
}

/// Asks Windows about the start task. It answers on a thread of its own: the thread of a window may not
/// wait for such an answer.
fn with_task<T: Send + 'static>(work: impl FnOnce(StartupTask) -> windows::core::Result<T> + Send + 'static) -> Result<T, String> {
    let asked = std::thread::spawn(move || StartupTask::GetAsync(&HSTRING::from(TASK))?.get().and_then(work));
    asked.join().map_err(|_| "Windows gave no answer".to_owned())?.map_err(|e| e.message().to_string())
}

pub fn starts_with_windows() -> bool {
    with_task(|task| task.State()).is_ok_and(|state| matches!(state, StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy))
}

pub fn start_with_windows(on: bool) -> Result<(), String> {
    let state = with_task(move |task| {
        if on {
            return task.RequestEnableAsync()?.get();
        }
        task.Disable()?;
        task.State()
    })?;
    match state {
        StartupTaskState::DisabledByUser if on => Err("It was switched off in Windows' own list, and only there it can be switched on again: Settings, Apps, Startup.".to_owned()),
        StartupTaskState::DisabledByPolicy if on => Err("A rule of this PC does not allow it.".to_owned()),
        _ => Ok(()),
    }
}

/// `--probe`: what Windows says about the package, with the start switched on and off once.
pub fn examine() -> String {
    let Some(family) = family() else { return "package: none\n".to_owned() };
    let before = starts_with_windows();
    let try_out = |on: bool| start_with_windows(on).map(|()| starts_with_windows()).map_or_else(|why| why, |now| now.to_string());
    let (on, off) = (try_out(true), try_out(false));
    if before {
        let _ = start_with_windows(true);
    }
    format!("package: {family}, from the Store {}, starts with Windows {before}, on: {on}, off: {off}, data in {}\n", from_store(), crate::settings::data_dir().display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_program_is_no_package() {
        assert!(!packaged() && !from_store());
        // without an identity there is no such task, and nothing hangs
        assert!(!starts_with_windows());
        assert!(start_with_windows(false).is_err());
    }
}
