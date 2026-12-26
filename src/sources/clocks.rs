//! The highest clock of NVIDIA graphics cards. The driver lets an administrator set it (as
//! `nvidia-smi -lgc` does), so the keeper (`sources::keeper`) carries it out. Below that the card
//! still goes up and down by itself, and gives way to heat as ever.

use std::ffi::c_void;

use super::firmware::{ACCESS_DENIED, NOT_SUPPORTED};
use super::win::wide;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    /// The highest clock, in MHz.
    pub chosen: u16,
    /// Windows' code; 0 = all is well.
    pub error: u32,
}

impl State {
    pub fn text(&self) -> String {
        format!("{} {}", self.chosen, self.error)
    }

    pub fn parse(text: &str) -> Option<State> {
        let (chosen, error) = text.split_once(' ')?;
        Some(State { chosen: chosen.parse().ok()?, error: error.parse().ok()? })
    }
}

type Device = *mut c_void;

/// NVIDIA's library, open only for the moment of a change, so that a laptop's card may sleep.
struct Library {
    module: isize,
    cards: Vec<Device>,
    lock: unsafe extern "C" fn(Device, u32, u32) -> i32,
    free: unsafe extern "C" fn(Device) -> i32,
    close: unsafe extern "C" fn() -> i32,
}

/// NVIDIA's codes in Windows' words.
fn told(code: i32) -> Result<(), u32> {
    match code {
        0 => Ok(()),
        4 => Err(ACCESS_DENIED),
        _ => Err(NOT_SUPPORTED),
    }
}

impl Library {
    fn open() -> Option<Library> {
        use windows_sys::Win32::Foundation::FreeLibrary;
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
        // SAFETY: the functions have had these forms since the driver knows them; the library is
        // closed when this is dropped.
        unsafe {
            let module = LoadLibraryExW(wide("nvml.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module == 0 {
                return None;
            }
            macro_rules! function {
                ($name:literal) => {
                    GetProcAddress(module, concat!($name, "\0").as_ptr()).map(|f| std::mem::transmute(f))
                };
            }
            let begin: Option<unsafe extern "C" fn() -> i32> = function!("nvmlInit_v2");
            let count: Option<unsafe extern "C" fn(*mut u32) -> i32> = function!("nvmlDeviceGetCount_v2");
            let by_index: Option<unsafe extern "C" fn(u32, *mut Device) -> i32> = function!("nvmlDeviceGetHandleByIndex_v2");
            let lock = function!("nvmlDeviceSetGpuLockedClocks");
            let free = function!("nvmlDeviceResetGpuLockedClocks");
            let close: Option<unsafe extern "C" fn() -> i32> = function!("nvmlShutdown");
            let (Some(begin), Some(count), Some(by_index), Some(lock), Some(free), Some(close)) = (begin, count, by_index, lock, free, close) else {
                FreeLibrary(module);
                return None;
            };
            if begin() != 0 {
                FreeLibrary(module);
                return None;
            }
            let mut all = 0;
            count(&mut all);
            let mut cards = Vec::new();
            for index in 0..all {
                let mut device = std::ptr::null_mut();
                if by_index(index, &mut device) == 0 {
                    cards.push(device);
                }
            }
            Some(Library { module, cards, lock, free, close })
        }
    }

    /// The same for every card; one that does not know it does not spoil it for the others.
    fn each(&self, change: impl Fn(Device) -> i32) -> Result<(), u32> {
        let results: Vec<Result<(), u32>> = self.cards.iter().map(|card| told(change(*card))).collect();
        match results.iter().find(|result| result.is_ok()) {
            Some(_) => Ok(()),
            None => results.into_iter().next().unwrap_or(Err(NOT_SUPPORTED)),
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe {
            (self.close)();
            windows_sys::Win32::Foundation::FreeLibrary(self.module);
        }
    }
}

/// Holds a clock until it is dropped; then the driver decides alone again.
pub struct Watch {
    state: State,
}

impl Watch {
    pub fn new(chosen: u16) -> Watch {
        let mut watch = Watch { state: State::default() };
        watch.set(chosen);
        watch
    }

    pub fn set(&mut self, chosen: u16) {
        self.state.chosen = chosen;
        self.look();
    }

    /// Sets it (again): the driver forgets it when the card was switched off or the PC slept.
    pub fn look(&mut self) {
        /// The driver takes its own lowest step for anything below it.
        const LOWEST: u32 = 0;
        let chosen = u32::from(self.state.chosen);
        // SAFETY: devices of the open library.
        let result = Library::open().map_or(Err(NOT_SUPPORTED), |library| library.each(|card| unsafe { (library.lock)(card, LOWEST, chosen) }));
        self.state.error = result.err().unwrap_or(0);
    }

    pub fn state(&self) -> State {
        self.state
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(library) = Library::open() {
            // SAFETY: as above.
            let _ = library.each(|card| unsafe { (library.free)(card) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_travels_as_words() {
        for state in [State { chosen: 1200, error: 0 }, State { chosen: 0, error: 50 }] {
            assert_eq!(State::parse(&state.text()), Some(state));
        }
        assert_eq!((State::parse("1200"), State::parse("x 0")), (None, None));
    }
}
