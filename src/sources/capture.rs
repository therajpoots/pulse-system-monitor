//! Who records at this moment: the recording sessions of the sound system, and what Windows reports
//! about its cameras. Both only name programs. Neither opens a microphone or a camera, and neither
//! needs an administrator.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use windows::core::{Interface, GUID};
use windows::Win32::Media::Audio::{eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::System::Threading::SetEvent;

use super::win::wide;

/// The microphones of this PC and everything that records from them.
pub struct Microphones(IMMDeviceEnumerator);

impl Microphones {
    /// For the thread that asks; it keeps COM until it ends.
    pub fn new() -> Option<Microphones> {
        // SAFETY: plain calls of COM.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok().map(Microphones)
        }
    }

    /// The processes that record now.
    pub fn recording(&self) -> Vec<u32> {
        let mut pids = self.sessions().unwrap_or_default();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    fn sessions(&self) -> windows::core::Result<Vec<u32>> {
        let mut pids = Vec::new();
        // SAFETY: plain calls of COM, on the thread that made the list of devices.
        unsafe {
            let devices = self.0.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..devices.GetCount()? {
                // asked anew each time: an old manager does not hear of new sessions
                let Ok(sessions) = devices.Item(i).and_then(|device| device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)).and_then(|manager| manager.GetSessionEnumerator()) else { continue };
                for n in 0..sessions.GetCount().unwrap_or(0) {
                    let Ok(session) = sessions.GetSession(n) else { continue };
                    if session.GetState().is_ok_and(|state| state == AudioSessionStateActive) {
                        pids.extend(session.cast::<IAudioSessionControl2>().and_then(|session| session.GetProcessId()).ok().filter(|pid| *pid != 0));
                    }
                }
            }
        }
        Ok(pids)
    }
}

// ---- cameras: the interfaces of mfidl.h that are needed, by hand ---------------------------

type Raw = *mut c_void;
type Answer = i32;

const S_OK: Answer = 0;
const E_NOINTERFACE: Answer = 0x8000_4002_u32 as i32;
const IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const CALLBACK: GUID = GUID::from_u128(0xde5072ee_dbe3_46dc_8a87_b6f631194751);
/// MF_VERSION, and without the network parts
const MEDIA_FOUNDATION: (u32, u32) = (0x0002_0070, 1);

/// Function `n` of a COM object, counted from QueryInterface.
///
/// # Safety
/// `object` is a living COM object, and `F` is the type of that function.
unsafe fn call<F: Copy>(object: Raw, n: usize) -> F {
    let table = *(object as *const *const usize);
    std::mem::transmute_copy(&*table.add(n))
}

/// A COM object that this side has to give back.
struct Held(Raw);

impl Held {
    /// The object that function `n` hands out for a number.
    ///
    /// # Safety
    /// Function `n` of `object` takes a number and a place for an object.
    unsafe fn item(object: Raw, n: usize, index: u32) -> Option<Held> {
        let mut made: Raw = std::ptr::null_mut();
        let get: unsafe extern "system" fn(Raw, u32, *mut Raw) -> Answer = call(object, n);
        (get(object, index, &mut made) == S_OK && !made.is_null()).then_some(Held(made))
    }

    /// The number that function `n` answers with.
    ///
    /// # Safety
    /// Function `n` of the object takes only a place for 32 bits.
    unsafe fn number(&self, n: usize) -> u32 {
        number(self.0, n)
    }
}

/// See [`Held::number`].
unsafe fn number(object: Raw, n: usize) -> u32 {
    let mut value = 0u32;
    let get: unsafe extern "system" fn(Raw, *mut u32) -> Answer = call(object, n);
    if get(object, &mut value) == S_OK { value } else { 0 }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: the object was handed over with one reference, which goes back here.
        unsafe {
            let release: unsafe extern "system" fn(Raw) -> u32 = call(self.0, 2);
            release(self.0);
        }
    }
}

/// Windows calls this whenever a camera begins or ends to deliver pictures.
#[repr(C)]
struct Listener {
    table: *const ListenerTable,
    references: AtomicU32,
    on: Mutex<Vec<u32>>,
    changed: HANDLE,
}

#[repr(C)]
struct ListenerTable {
    query: unsafe extern "system" fn(*mut Listener, *const GUID, *mut Raw) -> Answer,
    add: unsafe extern "system" fn(*mut Listener) -> u32,
    release: unsafe extern "system" fn(*mut Listener) -> u32,
    report: unsafe extern "system" fn(*mut Listener, Raw) -> Answer,
}

static LISTENER: ListenerTable = ListenerTable { query, add, release, report };

unsafe extern "system" fn query(this: *mut Listener, id: *const GUID, out: *mut Raw) -> Answer {
    if *id == IUNKNOWN || *id == CALLBACK {
        add(this);
        *out = this.cast();
        return S_OK;
    }
    *out = std::ptr::null_mut();
    E_NOINTERFACE
}

unsafe extern "system" fn add(this: *mut Listener) -> u32 {
    (*this).references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release(this: *mut Listener) -> u32 {
    let left = (*this).references.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        drop(Box::from_raw(this));
    }
    left
}

unsafe extern "system" fn report(this: *mut Listener, activities: Raw) -> Answer {
    if !activities.is_null() {
        let on = streaming(activities);
        if let Ok(mut now) = (*this).on.lock() {
            *now = on;
        }
        SetEvent((*this).changed);
    }
    S_OK
}

/// The processes that get pictures from any camera, out of an IMFSensorActivitiesReport.
unsafe fn streaming(activities: Raw) -> Vec<u32> {
    let mut pids = Vec::new();
    for i in 0..number(activities, 3) {
        // IMFSensorActivityReport: name, link, how many processes, one of them
        let Some(camera) = Held::item(activities, 4, i) else { continue };
        for n in 0..camera.number(5) {
            // IMFSensorProcessActivity: process, whether it streams
            let Some(activity) = Held::item(camera.0, 6, n) else { continue };
            if activity.number(4) != 0 {
                pids.push(activity.number(3));
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// What Windows reports about its cameras, for as long as this lives.
pub struct Cameras {
    monitor: Held,
    listener: *mut Listener,
}

impl Cameras {
    /// `changed` is set with every report. None before Windows 10 1809, and where Windows comes
    /// without its media parts.
    pub fn new(changed: HANDLE) -> Option<Cameras> {
        type Startup = unsafe extern "system" fn(u32, u32) -> Answer;
        type Make = unsafe extern "system" fn(Raw, *mut Raw) -> Answer;
        // SAFETY: both functions have these forms since they exist; the listener lives until the
        // last reference to it is gone, and one of them is ours.
        unsafe {
            let startup: Startup = std::mem::transmute(export("mfplat.dll", b"MFStartup\0")?);
            let make: Make = std::mem::transmute(export("mfsensorgroup.dll", b"MFCreateSensorActivityMonitor\0")?);
            if startup(MEDIA_FOUNDATION.0, MEDIA_FOUNDATION.1) != S_OK {
                return None;
            }
            let listener = Box::into_raw(Box::new(Listener { table: &LISTENER, references: AtomicU32::new(1), on: Mutex::new(Vec::new()), changed }));
            let mut monitor: Raw = std::ptr::null_mut();
            let made = make(listener.cast(), &mut monitor) == S_OK && !monitor.is_null();
            if !made {
                release(listener);
                return None;
            }
            let cameras = Cameras { monitor: Held(monitor), listener };
            let start: unsafe extern "system" fn(Raw) -> Answer = call(monitor, 3);
            (start(monitor) == S_OK).then_some(cameras)
        }
    }

    /// The processes that get pictures now.
    pub fn watching(&self) -> Vec<u32> {
        // SAFETY: our reference keeps the listener alive.
        unsafe { (*self.listener).on.lock().map(|on| on.clone()).unwrap_or_default() }
    }
}

impl Drop for Cameras {
    fn drop(&mut self) {
        // SAFETY: after the stop no more reports come; then our own reference goes.
        unsafe {
            let stop: unsafe extern "system" fn(Raw) -> Answer = call(self.monitor.0, 4);
            stop(self.monitor.0);
            release(self.listener);
        }
    }
}

/// A function of a file that belongs to Windows, but not to every version of it.
fn export(file: &str, name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    debug_assert_eq!(name.last(), Some(&0));
    // SAFETY: only from the folder of Windows itself; the file stays loaded.
    unsafe {
        let module = LoadLibraryExW(wide(file).as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module == 0 { None } else { GetProcAddress(module, name.as_ptr()) }
    }
}
