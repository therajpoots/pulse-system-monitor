//! The sensors that recognise a person: which ones the PC has, and whether one notices a finger. Nothing is
//! compared and no fingerprint is read: Windows only tells that the sensor was touched.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use super::win::wide;

const FINGERPRINT: u32 = 0x8;
const FACE: u32 = 0x2;
/// The sensors that Windows itself uses, open to every program.
const SYSTEM_POOL: u32 = 1;

#[repr(C)]
struct Unit {
    id: u32,
    pool: u32,
    factor: u32,
    kind: u32,
    can: u32,
    device: [u16; 256],
    description: [u16; 256],
    maker: [u16; 256],
    model: [u16; 256],
    serial: [u16; 256],
    version: [u32; 2],
}

type Enumerate = unsafe extern "system" fn(u32, *mut *mut Unit, *mut usize) -> i32;
type Free = unsafe extern "system" fn(*mut c_void) -> i32;
type Open = unsafe extern "system" fn(u32, u32, u32, *const u32, usize, *const c_void, *mut u32) -> i32;
type Locate = unsafe extern "system" fn(u32, *mut u32) -> i32;
type WithSession = unsafe extern "system" fn(u32) -> i32;

struct Calls {
    enumerate: Enumerate,
    free: Free,
    open: Open,
    locate: Locate,
    cancel: WithSession,
    close: WithSession,
}

/// A server may come without the library, so nothing of it is linked.
fn calls() -> Option<&'static Calls> {
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    CALLS
        .get_or_init(|| unsafe {
            // SAFETY: the functions have these forms since Windows 7.
            let library = LoadLibraryExW(wide("winbio.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library == 0 {
                return None;
            }
            let find = |name: &std::ffi::CStr| GetProcAddress(library, name.as_ptr().cast());
            Some(Calls {
                enumerate: std::mem::transmute(find(c"WinBioEnumBiometricUnits")?),
                free: std::mem::transmute(find(c"WinBioFree")?),
                open: std::mem::transmute(find(c"WinBioOpenSession")?),
                locate: std::mem::transmute(find(c"WinBioLocateSensor")?),
                cancel: std::mem::transmute(find(c"WinBioCancel")?),
                close: std::mem::transmute(find(c"WinBioCloseSession")?),
            })
        })
        .as_ref()
}

fn text(units: &[u16]) -> String {
    let length = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..length]).trim().to_owned()
}

fn units(factor: u32) -> Vec<String> {
    let Some(calls) = calls() else { return Vec::new() };
    let (mut list, mut count) = (std::ptr::null_mut(), 0usize);
    // SAFETY: Windows makes the list, and it is given back after reading.
    unsafe {
        if (calls.enumerate)(factor, &mut list, &mut count) != 0 || list.is_null() {
            return Vec::new();
        }
        let names = std::slice::from_raw_parts(list, count)
            .iter()
            .map(|unit| {
                let (maker, model) = (text(&unit.maker), text(&unit.model));
                let name = format!("{maker} {model}").trim().to_owned();
                if name.is_empty() { text(&unit.description) } else { name }
            })
            .collect();
        (calls.free)(list.cast());
        names
    }
}

/// Fingerprint sensors by name.
pub fn finger_sensors() -> Vec<String> {
    units(FINGERPRINT)
}

/// Cameras that recognise a face.
pub fn face_sensors() -> Vec<String> {
    units(FACE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Touch {
    #[default]
    Waiting,
    Felt,
    /// The code of Windows for what went wrong.
    Failed(u32),
}

/// Waits until somebody touches the sensor. Ends when it is dropped.
pub struct Waiting {
    pub touch: Arc<Mutex<Touch>>,
    session: Arc<AtomicU32>,
}

impl Waiting {
    pub fn start() -> Waiting {
        let waiting = Waiting { touch: Default::default(), session: Default::default() };
        let (touch, session) = (Arc::clone(&waiting.touch), Arc::clone(&waiting.session));
        let work = move || {
            let result = wait(&session);
            if let Ok(mut touch) = touch.lock() {
                *touch = result;
            }
        };
        let _ = std::thread::Builder::new().name("fingerprint check".to_owned()).spawn(work);
        waiting
    }

    pub fn touch(&self) -> Touch {
        self.touch.lock().map(|touch| *touch).unwrap_or_default()
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let session = self.session.load(Ordering::Acquire);
        if let (Some(calls), true) = (calls(), session != 0) {
            // SAFETY: a session that is open; the thread that waits closes it.
            unsafe { (calls.cancel)(session) };
        }
    }
}

fn wait(slot: &AtomicU32) -> Touch {
    /// The database Windows uses by itself.
    const USUAL: *const c_void = 1 as *const c_void;
    let Some(calls) = calls() else { return Touch::Failed(0) };
    let (mut session, mut unit) = (0u32, 0u32);
    // SAFETY: room for one number each; the session is closed at the end.
    unsafe {
        let opened = (calls.open)(FINGERPRINT, SYSTEM_POOL, 0, std::ptr::null(), 0, USUAL, &mut session);
        if opened != 0 {
            return Touch::Failed(opened as u32);
        }
        slot.store(session, Ordering::Release);
        let answer = (calls.locate)(session, &mut unit);
        slot.store(0, Ordering::Release);
        (calls.close)(session);
        if answer == 0 { Touch::Felt } else { Touch::Failed(answer as u32) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which sensors there are is asked, but none is waited for.
    #[test]
    fn sensors_are_listed() {
        assert_eq!(std::mem::size_of::<Unit>(), 20 + 5 * 512 + 8);
        println!("fingers: {:?}, faces: {:?}", finger_sensors(), face_sensors());
    }
}
