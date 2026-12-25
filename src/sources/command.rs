//! What the list "Send a command" can do to a running program besides ending it, pausing it and
//! changing its priority: to its windows, its terminal, its sound and its use of drive and memory,
//! and starting it again. Everything happens after a click; programs Windows needs are refused.

use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, RedrawWindow, HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, RDW_ALLCHILDREN, RDW_ERASE,
    RDW_FRAME, RDW_INVALIDATE,
};
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GenerateConsoleCtrlEvent, GetConsoleWindow, SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
};
use windows_sys::Win32::System::ProcessStatus::{K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetProcessInformation, ProcessMemoryPriority, SetProcessInformation, CREATE_NEW_CONSOLE, MEMORY_PRIORITY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FlashWindowEx, GetClassNameW, GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowPlacement, IsIconic, IsWindow, IsWindowVisible, IsZoomed, PostMessageW,
    SendMessageTimeoutW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindowAsync, FLASHWINFO,
    FLASHW_ALL, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA, SMTO_ABORTIFHUNG, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWNA, SW_SHOWNOACTIVATE, WINDOWPLACEMENT, WM_CLOSE, WM_NULL, WPF_ASYNCWINDOWPLACEMENT,
    WS_EX_LAYERED, WS_EX_TOPMOST,
};

use super::{proc, win};

/// What the commands could work on, and how that is now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reach {
    /// Windows a person can see.
    pub windows: usize,
    /// Windows that were hidden from here.
    pub hidden: usize,
    pub on_top: bool,
    pub see_through: bool,
    /// It has a terminal, so Ctrl+C reaches it.
    pub terminal: bool,
    /// Whether it is muted; `None` when it makes no sound.
    pub muted: Option<bool>,
    /// Its place in the queue at the drive, 0 to 2, and how long its memory stays, 1 to 5.
    pub drive: Option<u32>,
    pub memory: Option<u32>,
    pub screens: usize,
}

pub fn reach(pids: &[u32]) -> Reach {
    let windows = windows_of(pids);
    let style = |window: &isize| unsafe { GetWindowLongPtrW(*window, GWL_EXSTYLE) } as u32;
    let first = pids.first().copied().unwrap_or(0);
    Reach {
        on_top: !windows.is_empty() && windows.iter().all(|w| style(w) & WS_EX_TOPMOST != 0),
        see_through: windows.iter().any(|w| style(w) & WS_EX_LAYERED != 0 && alpha(*w).is_some_and(|a| a < 250)),
        windows: windows.len(),
        hidden: hidden_of(pids).len(),
        terminal: pids.iter().any(|pid| has_terminal(*pid)),
        muted: muted(pids),
        drive: drive_priority(first),
        memory: memory_priority(first),
        screens: screens().len(),
    }
}

// ---- windows ----------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnWindow {
    Front,
    Minimise,
    Maximise,
    Restore,
    Top(bool),
    Hide,
    Show,
    SeeThrough(bool),
    Middle,
    NextScreen,
    Redraw,
    Blink,
}

/// Windows that Pulse has hidden, with the process they belong to and the time. They come back when
/// Pulse ends.
static HIDDEN: Mutex<Vec<(isize, u32, Instant)>> = Mutex::new(Vec::new());

fn is_hidden(window: isize) -> bool {
    unsafe { IsWindow(window) != 0 && IsWindowVisible(window) == 0 }
}

fn windows_of(pids: &[u32]) -> Vec<isize> {
    win::app_windows().iter().filter(|w| pids.contains(&w.pid)).map(|w| w.handle).collect()
}

fn hidden_of(pids: &[u32]) -> Vec<isize> {
    let Ok(mut hidden) = HIDDEN.lock() else { return Vec::new() };
    // one that was told a moment ago may still be there
    hidden.retain(|(window, _, since)| is_hidden(*window) || since.elapsed() < Duration::from_secs(5));
    hidden.iter().filter(|(window, pid, _)| pids.contains(pid) && is_hidden(*window)).map(|(window, ..)| *window).collect()
}

/// Shows the windows again that were hidden from here.
pub fn show_all_again() {
    let hidden = HIDDEN.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default();
    for (window, ..) in hidden {
        if is_hidden(window) {
            unsafe { ShowWindowAsync(window, SW_SHOWNA) };
        }
    }
}

/// How solid a window was made, 0 to 255.
fn alpha(window: isize) -> Option<u8> {
    let (mut key, mut alpha, mut flags) = (0u32, 0u8, 0u32);
    let told = unsafe { GetLayeredWindowAttributes(window, &mut key, &mut alpha, &mut flags) } != 0;
    (told && flags & LWA_ALPHA != 0).then_some(alpha)
}

/// Does something to the windows of these processes; the calls do not wait for a window that hangs.
/// Returns how many windows it reached.
pub fn window(pids: &[u32], what: OnWindow) -> Result<usize, String> {
    const STAY: u32 = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    let list = if what == OnWindow::Show { hidden_of(pids) } else { windows_of(pids) };
    // only the one that lies highest comes to the front
    let list = if what == OnWindow::Front { list.into_iter().take(1).collect() } else { list };
    if list.is_empty() {
        return Err("It has no window.".to_owned());
    }
    let mut reached = 0;
    let mut trouble = 0;
    for window in list {
        let done = unsafe {
            match what {
                OnWindow::Front => {
                    if IsIconic(window) != 0 {
                        ShowWindowAsync(window, SW_RESTORE);
                    }
                    SetForegroundWindow(window)
                }
                OnWindow::Minimise => ShowWindowAsync(window, SW_MINIMIZE),
                OnWindow::Maximise => ShowWindowAsync(window, SW_MAXIMIZE),
                OnWindow::Restore => ShowWindowAsync(window, SW_RESTORE),
                OnWindow::Top(on) => SetWindowPos(window, if on { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, STAY),
                OnWindow::Hide => {
                    let owner = win::app_windows().iter().find(|w| w.handle == window).map_or(0, |w| w.pid);
                    let hidden = ShowWindowAsync(window, SW_HIDE);
                    if let (true, Ok(mut list)) = (hidden != 0, HIDDEN.lock()) {
                        list.push((window, owner, Instant::now()));
                    }
                    hidden
                }
                OnWindow::Show => ShowWindowAsync(window, SW_SHOWNA),
                OnWindow::SeeThrough(on) => see_through(window, on),
                OnWindow::Middle | OnWindow::NextScreen => place(window, what == OnWindow::NextScreen),
                OnWindow::Redraw => RedrawWindow(window, std::ptr::null(), 0, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN),
                OnWindow::Blink => {
                    let blink = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: window, dwFlags: FLASHW_ALL, uCount: 6, dwTimeout: 0 };
                    // it answers how the window was before, not whether it worked
                    FlashWindowEx(&blink);
                    1
                }
            }
        };
        if done != 0 {
            reached += 1;
        } else {
            trouble = unsafe { GetLastError() };
        }
    }
    if reached == 0 {
        return Err(if trouble == 0 { "Its window does not allow that.".to_owned() } else { proc::explain(trouble) });
    }
    Ok(reached)
}

unsafe fn see_through(window: isize, on: bool) -> i32 {
    let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
    if style as u32 & WS_EX_LAYERED == 0 {
        if !on {
            return 1;
        }
        SetWindowLongPtrW(window, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
    }
    SetLayeredWindowAttributes(window, 0, if on { 150 } else { 255 }, LWA_ALPHA)
}

/// Every screen: all of it and the part without the task bar.
fn screens() -> Vec<(HMONITOR, RECT, RECT)> {
    unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> i32 {
        let list = &mut *(list as *mut Vec<(HMONITOR, RECT, RECT)>);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            list.push((monitor, info.rcMonitor, info.rcWork));
        }
        1
    }
    let mut list: Vec<(HMONITOR, RECT, RECT)> = Vec::new();
    unsafe { EnumDisplayMonitors(0, std::ptr::null(), Some(visit), &mut list as *mut _ as LPARAM) };
    // from left to right, as they stand on the desk
    list.sort_by_key(|(_, whole, _)| (whole.left, whole.top));
    list
}

/// Where a window of this size stands in the middle of a place, smaller when it does not fit.
fn middle(size: (i32, i32), room: &RECT) -> RECT {
    let (width, height) = (size.0.min(room.right - room.left), size.1.min(room.bottom - room.top));
    let left = room.left + (room.right - room.left - width) / 2;
    let top = room.top + (room.bottom - room.top - height) / 2;
    RECT { left, top, right: left + width, bottom: top + height }
}

/// Puts a window into the middle of its screen or of the next one. On the next screen a maximised
/// window is maximised again.
unsafe fn place(window: HWND, next: bool) -> i32 {
    let screens = screens();
    let here = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
    let Some(at) = screens.iter().position(|(monitor, ..)| *monitor == here) else { return 0 };
    if next && screens.len() < 2 {
        return 0;
    }
    let (_, whole, room) = &screens[if next { (at + 1) % screens.len() } else { at }];
    let mut placement: WINDOWPLACEMENT = std::mem::zeroed();
    placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
    if GetWindowPlacement(window, &mut placement) == 0 {
        return 0;
    }
    let normal = placement.rcNormalPosition;
    let mut wanted = middle((normal.right - normal.left, normal.bottom - normal.top), room);
    // Windows counts these places from the corner that the task bar leaves free
    let (x, y) = (room.left - whole.left, room.top - whole.top);
    wanted = RECT { left: wanted.left - x, top: wanted.top - y, right: wanted.right - x, bottom: wanted.bottom - y };
    let large = IsZoomed(window) != 0;
    placement.rcNormalPosition = wanted;
    placement.ptMinPosition = POINT { x: -1, y: -1 };
    placement.flags = WPF_ASYNCWINDOWPLACEMENT;
    placement.showCmd = SW_SHOWNOACTIVATE as u32;
    let done = SetWindowPlacement(window, &placement);
    if done != 0 && next && large {
        ShowWindowAsync(window, SW_SHOWMAXIMIZED);
    }
    done
}

/// Whether the windows of a program still answer, like `kill -0`.
pub fn answers(pids: &[u32]) -> Result<String, String> {
    const PATIENCE_MS: u32 = 3000;
    let windows = windows_of(pids);
    if windows.is_empty() {
        return Ok("It runs. It has no window that could answer.".to_owned());
    }
    let mut slowest = Duration::ZERO;
    for window in &windows {
        let asked = Instant::now();
        let mut answer = 0usize;
        if unsafe { SendMessageTimeoutW(*window, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, PATIENCE_MS, &mut answer) } == 0 {
            return Err("Its window does not answer. It may be working hard, or it hangs.".to_owned());
        }
        slowest = slowest.max(asked.elapsed());
    }
    let ms = slowest.as_secs_f64() * 1000.0;
    Ok(if ms < 1.0 { "It answers at once.".to_owned() } else { format!("It answers after {ms:.0} ms.") })
}

// ---- terminal ---------------------------------------------------------------------------

/// What a terminal can tell the programs in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Signal {
    /// Ctrl+C
    Interrupt,
    /// Ctrl+Break
    Break,
    /// The terminal is closed.
    Hangup,
}

impl Signal {
    const ALL: [(Signal, &'static str); 3] = [(Signal::Interrupt, "interrupt"), (Signal::Break, "break"), (Signal::Hangup, "hangup")];

    fn key(self) -> &'static str {
        Self::ALL.iter().find(|(signal, _)| *signal == self).map_or("", |(_, key)| key)
    }
    pub fn from_key(key: &str) -> Option<Signal> {
        Self::ALL.iter().find(|(_, known)| *known == key).map(|(signal, _)| *signal)
    }
}

/// Exit code of the short run: the terminal is a tab in a larger window.
const ONLY_A_TAB: u32 = 0x2000_0001;

pub fn has_terminal(pid: u32) -> bool {
    /// `ProcessConsoleHostProcess`: the process that draws its terminal, and two marks.
    const TERMINAL: u32 = 49;
    let Ok(handle) = proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    let mut host = 0usize;
    let size = std::mem::size_of::<usize>() as u32;
    let status = unsafe { proc::NtQueryInformationProcess(handle.0, TERMINAL, (&mut host as *mut usize).cast(), size, std::ptr::null_mut()) };
    status == 0 && host & !3 != 0
}

/// Sends it through a short second run of Pulse: whoever sends has to sit in the same terminal.
pub fn signal(pid: u32, signal: Signal) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let status = std::process::Command::new(exe).args(["--helper", "signal", &pid.to_string(), signal.key()]).status().map_err(|e| e.to_string())?;
    match status.code().unwrap_or(-1) as u32 {
        0 => Ok(()),
        6 => Err("It has no terminal.".to_owned()),
        31 | 87 => Err("It has already ended.".to_owned()),
        ONLY_A_TAB => Err("Its terminal is a tab of a larger window. Close the tab there, or end the program.".to_owned()),
        code => Err(proc::explain(code)),
    }
}

/// The short run itself: sits down in the terminal of the process and says it there. Every program
/// in that terminal hears it, as when the keys are pressed.
pub fn signal_from_here(pid: u32, signal: Signal) -> Result<(), u32> {
    unsafe extern "system" fn deaf(_: u32) -> i32 {
        1
    }
    let done = |worked: i32| if worked != 0 { Ok(()) } else { Err(unsafe { GetLastError() }) };
    unsafe {
        FreeConsole();
        done(AttachConsole(pid))?;
        SetConsoleCtrlHandler(Some(deaf), 1);
        let sent = match signal {
            Signal::Interrupt => done(GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)),
            // a program that leads a group of its own gets it alone
            Signal::Break => done(GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid)).or_else(|_| done(GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0))),
            Signal::Hangup => {
                let window = GetConsoleWindow();
                let mut class = [0u16; 64];
                let length = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
                if window != 0 && String::from_utf16_lossy(&class[..length]) == "ConsoleWindowClass" {
                    done(PostMessageW(window, WM_CLOSE, 0, 0))
                } else {
                    Err(ONLY_A_TAB)
                }
            }
        };
        // it is delivered by threads that Windows starts in the other programs
        std::thread::sleep(Duration::from_millis(120));
        FreeConsole();
        sent
    }
}

// ---- drive and memory -----------------------------------------------------------------------

const IO_PRIORITY: u32 = 33;

#[link(name = "ntdll")]
extern "system" {
    fn NtSetInformationProcess(process: isize, class: u32, info: *const c_void, length: u32) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}

fn drive_priority(pid: u32) -> Option<u32> {
    let handle = proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut level = 0u32;
    let status = unsafe { proc::NtQueryInformationProcess(handle.0, IO_PRIORITY, (&mut level as *mut u32).cast(), 4, std::ptr::null_mut()) };
    (status == 0).then_some(level)
}

/// 0: after everything else, 1: low, 2: like every program.
pub fn set_drive_priority(pid: u32, level: u32) -> Result<(), String> {
    let handle = proc::open(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION)?;
    let status = unsafe { NtSetInformationProcess(handle.0, IO_PRIORITY, (&level as *const u32).cast(), 4) };
    if status < 0 {
        return Err(proc::explain(unsafe { RtlNtStatusToDosError(status) }));
    }
    Ok(())
}

fn memory_priority(pid: u32) -> Option<u32> {
    let handle = proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut told = MEMORY_PRIORITY_INFORMATION { MemoryPriority: 0 };
    let size = std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32;
    let done = unsafe { GetProcessInformation(handle.0, ProcessMemoryPriority, (&mut told as *mut MEMORY_PRIORITY_INFORMATION).cast(), size) };
    (done != 0).then_some(told.MemoryPriority)
}

/// 1: its memory goes to the page file first, 5: like every program.
pub fn set_memory_priority(pid: u32, level: u32) -> Result<(), String> {
    let handle = proc::open(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION)?;
    let wanted = MEMORY_PRIORITY_INFORMATION { MemoryPriority: level };
    let size = std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32;
    if unsafe { SetProcessInformation(handle.0, ProcessMemoryPriority, (&wanted as *const MEMORY_PRIORITY_INFORMATION).cast(), size) } == 0 {
        return Err(proc::explain(unsafe { GetLastError() }));
    }
    Ok(())
}

/// Takes the memory out of the RAM that the program does not use at the moment. Returns how much.
pub fn give_back(pid: u32) -> Result<u64, String> {
    let handle = proc::open(pid, PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION)?;
    let used = || {
        let mut told: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        unsafe { K32GetProcessMemoryInfo(handle.0, &mut told, size) };
        told.WorkingSetSize as u64
    };
    let before = used();
    if unsafe { K32EmptyWorkingSet(handle.0) } == 0 {
        return Err(proc::explain(unsafe { GetLastError() }));
    }
    Ok(before.saturating_sub(used()))
}

// ---- sound --------------------------------------------------------------------------------

/// Goes through the sounds of these processes on every speaker and headphone, as the volume mixer
/// lists them.
fn sounds(pids: &[u32], mut visit: impl FnMut(&windows::Win32::Media::Audio::ISimpleAudioVolume)) -> windows::core::Result<()> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
    unsafe {
        let ours = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mut go = || -> windows::core::Result<()> {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let speakers = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..speakers.GetCount()? {
                let Ok(manager) = speakers.Item(i).and_then(|speaker| speaker.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else { continue };
                let list = manager.GetSessionEnumerator()?;
                for n in 0..list.GetCount()? {
                    let Ok(session) = list.GetSession(n) else { continue };
                    let owner = session.cast::<IAudioSessionControl2>().and_then(|session| session.GetProcessId());
                    if owner.is_ok_and(|pid| pids.contains(&pid)) {
                        if let Ok(volume) = session.cast::<ISimpleAudioVolume>() {
                            visit(&volume);
                        }
                    }
                }
            }
            Ok(())
        };
        let result = go();
        if ours {
            CoUninitialize();
        }
        result
    }
}

/// `None`: these processes make no sound.
fn muted(pids: &[u32]) -> Option<bool> {
    let mut states = Vec::new();
    sounds(pids, |volume| states.extend(unsafe { volume.GetMute() }.ok().map(|state| state.as_bool()))).ok()?;
    (!states.is_empty()).then(|| states.iter().all(|muted| *muted))
}

pub fn mute(pids: &[u32], on: bool) -> Result<(), String> {
    let mut reached = 0;
    let done = sounds(pids, |volume| {
        if unsafe { volume.SetMute(on, std::ptr::null()) }.is_ok() {
            reached += 1;
        }
    });
    match (done, reached) {
        (Err(e), 0) => Err(e.message()),
        (_, 0) => Err("It makes no sound at the moment.".to_owned()),
        _ => Ok(()),
    }
}

// ---- pause for a while -----------------------------------------------------------------------

struct Nap {
    pid: u32,
    started: f64,
    until: Instant,
}

static NAPS: Mutex<Vec<Nap>> = Mutex::new(Vec::new());

/// The process is paused; it goes on by itself after this time, or when Pulse ends.
pub fn nap(pid: u32, started: f64, seconds: u64) {
    if let Ok(mut naps) = NAPS.lock() {
        naps.retain(|nap| nap.pid != pid);
        naps.push(Nap { pid, started, until: Instant::now() + Duration::from_secs(seconds) });
    }
}

/// Somebody else decides about this process now.
pub fn forget_nap(pid: u32) {
    if let Ok(mut naps) = NAPS.lock() {
        naps.retain(|nap| nap.pid != pid);
    }
}

/// Lets those go on whose time is over; all of them when Pulse ends.
pub fn wake(all: bool) {
    let now = Instant::now();
    let due: Vec<Nap> = match NAPS.lock() {
        Ok(mut naps) => {
            let (due, rest) = std::mem::take(&mut *naps).into_iter().partition(|nap| all || nap.until <= now);
            *naps = rest;
            due
        }
        Err(_) => return,
    };
    for nap in due {
        if proc::still_runs(nap.pid, nap.started) {
            let _ = proc::resume(nap.pid);
        }
    }
}

// ---- starting again ----------------------------------------------------------------------------

/// How a program was started: enough to start it once more.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub path: String,
    arguments: String,
    folder: String,
    environment: Option<Vec<(OsString, OsString)>>,
    terminal: bool,
    /// It runs with administrator rights.
    raised: bool,
}

/// Everything of a command line behind the name of the program, as it was typed.
fn arguments<'a>(line: &'a str, path: &str) -> &'a str {
    let line = line.trim_start();
    if !path.is_empty() && line.get(..path.len()).is_some_and(|start| start.eq_ignore_ascii_case(path)) {
        return line[path.len()..].trim_start();
    }
    let end = match line.strip_prefix('"') {
        Some(rest) => rest.find('"').map_or(line.len(), |at| at + 2),
        None => line.find([' ', '\t']).unwrap_or(line.len()),
    };
    line[end..].trim_start()
}

/// The environment block of Windows as pairs: "PATH=C:\\Windows", each with a zero at its end.
fn pairs(block: &[u16]) -> Vec<(OsString, OsString)> {
    let mut out = Vec::new();
    for entry in block.split(|c| *c == 0) {
        // the folders of the drives stand there as "=C:=C:\Work"
        let Some(at) = entry.iter().skip(1).position(|c| *c == b'=' as u16) else { continue };
        if entry[0] != b'=' as u16 {
            out.push((OsString::from_wide(&entry[..at + 1]), OsString::from_wide(&entry[at + 2..])));
        }
    }
    out
}

impl Start {
    pub fn of(pid: u32, name: &str) -> Result<Start, String> {
        proc::guard(pid, name)?;
        let path = win::process_image_name(pid).ok_or("Windows does not tell where its file is.")?;
        let line = proc::command_line(pid).ok_or("Windows does not tell how it was started.")?;
        Ok(Start {
            arguments: arguments(&line, &path).to_owned(),
            folder: proc::working_folder(pid).unwrap_or_default(),
            environment: proc::environment(pid).map(|block| pairs(&block)),
            terminal: has_terminal(pid),
            raised: win::is_elevated_process(pid).unwrap_or(false),
            path,
        })
    }

    /// Starts it with the same words in the same folder.
    pub fn go(&self) -> Result<(), String> {
        if super::etw::is_elevated() && !self.raised {
            // the desktop has no administrator rights to pass on
            return through_the_desktop(&self.path, &self.arguments, &self.folder).map_err(|e| e.message());
        }
        let mut command = std::process::Command::new(&self.path);
        command.raw_arg(&self.arguments);
        if Path::new(&self.folder).is_dir() {
            command.current_dir(&self.folder);
        }
        if let Some(environment) = self.environment.as_ref().filter(|list| !list.is_empty()) {
            command.env_clear().envs(environment.iter().map(|(name, value)| (name, value)));
        }
        if self.terminal {
            command.creation_flags(CREATE_NEW_CONSOLE);
        }
        command.spawn().map(|_| ()).map_err(|e| match e.raw_os_error() {
            Some(740) => "It needs administrator rights to start.".to_owned(),
            Some(5) => "Windows does not let other programs start it. Open it from the Start menu.".to_owned(),
            _ => e.to_string(),
        })
    }

    /// The same with administrator rights: Windows asks the user first.
    pub fn go_as_administrator(&self, owner: isize) -> Result<(), String> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let words = [win::wide("runas"), win::wide(&self.path), win::wide(&self.arguments), win::wide(&self.folder)];
        let result = unsafe { ShellExecuteW(owner, words[0].as_ptr(), words[1].as_ptr(), words[2].as_ptr(), words[3].as_ptr(), 1) };
        if result > 32 {
            return Ok(());
        }
        Err(match result {
            5 => "You said no to Windows' question.".to_owned(),
            code => proc::explain(code as u32),
        })
    }
}

/// Lets the desktop start a program, so that it does not get the rights of Pulse.
fn through_the_desktop(path: &str, arguments: &str, folder: &str) -> windows::core::Result<()> {
    use windows::core::{Interface, BSTR, VARIANT};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, IServiceProvider, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser, ShellWindows, CSIDL_DESKTOP, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
    };
    unsafe {
        let ours = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let go = || -> windows::core::Result<()> {
            let open: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut window = 0;
            let desktop = open.FindWindowSW(&VARIANT::from(CSIDL_DESKTOP as i32), &VARIANT::new(), SWC_DESKTOP, &mut window, SWFO_NEEDDISPATCH)?;
            let browser: IShellBrowser = desktop.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
            let background: IDispatch = browser.QueryActiveShellView()?.GetItemObject(SVGIO_BACKGROUND)?;
            let shell: IShellDispatch2 = background.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
            shell.ShellExecute(&BSTR::from(path), &VARIANT::from(arguments), &VARIANT::from(folder), &VARIANT::from(""), &VARIANT::from(1i32))
        };
        let result = go();
        if ours {
            CoUninitialize();
        }
        result
    }
}

/// Ends the given processes and starts the programs again they were started as. One with a window is
/// asked to close and may take its time; when it stays open nothing happens to it.
pub fn restart(members: &[(u32, f64, String)], roots: &[u32], raise: Option<isize>) -> Result<(), String> {
    let mut starts = Vec::new();
    for (pid, _, name) in members.iter().filter(|(pid, ..)| roots.contains(pid)) {
        starts.push(Start::of(*pid, name)?);
    }
    if starts.is_empty() {
        return Err("It has already ended.".to_owned());
    }
    let pids: Vec<u32> = members.iter().map(|(pid, ..)| *pid).collect();
    let running = || members.iter().any(|(pid, started, _)| proc::still_runs(*pid, *started));
    let wait = |seconds: u64| {
        let since = Instant::now();
        while running() && since.elapsed() < Duration::from_secs(seconds) {
            std::thread::sleep(Duration::from_millis(100));
        }
        !running()
    };
    if win::ask_to_close(&pids) > 0 {
        if !wait(20) {
            return Err("It is still open. Look whether it asks you something, for example to save; nothing was ended.".to_owned());
        }
    } else {
        for (pid, started, name) in members {
            if proc::still_runs(*pid, *started) {
                proc::end(*pid, name)?;
            }
        }
        if !wait(5) {
            return Err("It did not end within 5 seconds.".to_owned());
        }
    }
    for start in &starts {
        match raise {
            Some(owner) => {
                if let Err(why) = start.go_as_administrator(owner) {
                    // without the rights is better than not at all
                    start.go()?;
                    return Err(format!("{why} It runs again as before."));
                }
            }
            None => start.go()?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_stay_as_they_were_typed() {
        let python = "C:\\Python\\python.exe";
        assert_eq!(arguments("python train.py --lr 0.1", python), "train.py --lr 0.1");
        assert_eq!(arguments("\"C:\\Python\\python.exe\"  -m \"my module\"", python), "-m \"my module\"");
        assert_eq!(arguments("C:\\My Tools\\a.exe -x", "c:\\my tools\\A.exe"), "-x");
        assert_eq!(arguments("notepad", "C:\\Windows\\notepad.exe"), "");
        assert_eq!(arguments("", ""), "");
        assert_eq!(arguments("\"no end", ""), "");
    }

    #[test]
    fn environment_is_read_in_pairs() {
        let block: Vec<u16> = "=C:=C:\\Work\0PATH=C:\\a;C:\\b=c\0EMPTY=\0\0".encode_utf16().collect();
        let list = pairs(&block);
        let text: Vec<(&str, &str)> = list.iter().map(|(a, b)| (a.to_str().unwrap(), b.to_str().unwrap())).collect();
        assert_eq!(text, [("PATH", "C:\\a;C:\\b=c"), ("EMPTY", "")]);
    }

    #[test]
    fn the_own_environment_is_found() {
        let block = proc::environment(std::process::id()).expect("block");
        let list = pairs(&block);
        let path = list.iter().find(|(name, _)| name.eq_ignore_ascii_case("PATH")).map(|(_, value)| value.clone());
        assert_eq!(path, std::env::var_os("PATH"));
    }

    #[test]
    fn a_window_fits_the_middle() {
        let room = RECT { left: 1920, top: 0, right: 3840, bottom: 1040 };
        let at = middle((800, 600), &room);
        assert_eq!((at.left, at.top, at.right, at.bottom), (2480, 220, 3280, 820));
        // too large: it takes all the room there is
        let at = middle((4000, 600), &room);
        assert_eq!((at.left, at.right), (1920, 3840));
    }

    #[test]
    fn naps_are_forgotten() {
        nap(4_000_001, 0.0, 3600);
        assert!(NAPS.lock().unwrap().iter().any(|n| n.pid == 4_000_001));
        forget_nap(4_000_001);
        assert!(!NAPS.lock().unwrap().iter().any(|n| n.pid == 4_000_001));
    }

    #[test]
    fn signals_have_names() {
        for (signal, key) in Signal::ALL {
            assert_eq!(Signal::from_key(key), Some(signal));
            assert_eq!(signal.key(), key);
        }
        assert_eq!(Signal::from_key("kill"), None);
    }

    #[test]
    fn the_own_process_can_be_looked_at() {
        let reach = reach(&[std::process::id()]);
        assert_eq!(reach.windows, 0);
        assert!(reach.drive.is_some() && reach.memory.is_some());
        assert!(reach.screens >= 1);
    }

    /// Need a desktop that nobody looks at; `PULSE_TARGET` is a program with a window.
    mod live {
        use super::*;
        use std::process::Command;

        const HIDDEN: u32 = 0x0800_0000;

        fn soon(what: &str, mut is_so: impl FnMut() -> bool) {
            for _ in 0..60 {
                if is_so() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            panic!("{what}: not within 6 seconds");
        }

        fn named(name: &str) -> Vec<(u32, f64)> {
            let rows = win::process_table(&mut Vec::new());
            rows.iter().filter(|row| row.name.trim_end_matches(".exe").eq_ignore_ascii_case(name)).map(|row| (row.pid, row.created_unix)).collect()
        }

        #[test]
        #[ignore]
        fn live_windows() {
            let target = std::env::var("PULSE_TARGET").expect("PULSE_TARGET");
            let mut child = Command::new(&target).env("PULSE_ALLOW_MULTIPLE", "1").spawn().expect("starts");
            let pids = [child.id()];
            soon("a window", || reach(&pids).windows == 1);
            std::thread::sleep(Duration::from_millis(1500));
            let handle = windows_of(&pids)[0];
            let shown = reach(&pids);
            eprintln!("{shown:?}");
            assert!(!shown.on_top && !shown.see_through && shown.hidden == 0);

            window(&pids, OnWindow::Minimise).unwrap();
            soon("minimised", || unsafe { IsIconic(handle) != 0 });
            window(&pids, OnWindow::Restore).unwrap();
            soon("restored", || unsafe { IsIconic(handle) == 0 });
            window(&pids, OnWindow::Maximise).unwrap();
            soon("maximised", || unsafe { IsZoomed(handle) != 0 });
            window(&pids, OnWindow::Middle).unwrap();
            soon("in the middle", || unsafe { IsZoomed(handle) == 0 });
            window(&pids, OnWindow::Top(true)).unwrap();
            soon("on top", || reach(&pids).on_top);
            window(&pids, OnWindow::Top(false)).unwrap();
            soon("not on top", || !reach(&pids).on_top);
            window(&pids, OnWindow::SeeThrough(true)).unwrap();
            soon("see-through", || reach(&pids).see_through);
            window(&pids, OnWindow::SeeThrough(false)).unwrap();
            soon("solid", || !reach(&pids).see_through);
            window(&pids, OnWindow::Hide).unwrap();
            soon("hidden", || reach(&pids).windows == 0 && reach(&pids).hidden == 1);
            assert!(window(&pids, OnWindow::Minimise).is_err());
            window(&pids, OnWindow::Show).unwrap();
            soon("there again", || reach(&pids).windows == 1 && reach(&pids).hidden == 0);
            window(&pids, OnWindow::Hide).unwrap();
            soon("hidden once more", || reach(&pids).windows == 0);
            show_all_again();
            soon("back at the end", || reach(&pids).windows == 1);
            window(&pids, OnWindow::Redraw).unwrap();
            window(&pids, OnWindow::Blink).unwrap();
            eprintln!("next screen: {:?}", window(&pids, OnWindow::NextScreen));
            eprintln!("{:?}", answers(&pids));
            for level in [0, 1, 2] {
                set_drive_priority(pids[0], level).unwrap();
                assert_eq!(reach(&pids).drive, Some(level));
            }
            for level in [1, 5] {
                set_memory_priority(pids[0], level).unwrap();
                assert_eq!(reach(&pids).memory, Some(level));
            }
            eprintln!("gave back {} MiB", give_back(pids[0]).unwrap() >> 20);

            // closes it like its X and starts it again
            let name = Path::new(&target).file_stem().unwrap().to_str().unwrap().to_owned();
            let started = proc::started_unix(pids[0]).unwrap();
            restart(&[(pids[0], started, name.clone())], &pids, None).unwrap();
            let _ = child.wait();
            soon("started again", || !named(&name).is_empty());
            let again = named(&name);
            assert_eq!(again.len(), 1);
            soon("a window again", || reach(&[again[0].0]).windows == 1);
            proc::end(again[0].0, &name).unwrap();
        }

        #[test]
        #[ignore]
        fn live_restart() {
            let folder = std::env::temp_dir();
            let mut child = Command::new("ping")
                .args(["-n", "40", "127.0.0.1"])
                .env("PULSE_MARK", "kept = yes")
                .current_dir(&folder)
                .creation_flags(HIDDEN)
                .stdout(std::process::Stdio::null())
                .spawn()
                .expect("ping");
            let pid = child.id();
            let started = proc::started_unix(pid).unwrap();
            assert!(has_terminal(pid));
            let others: Vec<u32> = named("ping").iter().map(|(pid, _)| *pid).collect();
            restart(&[(pid, started, "PING".to_owned())], &[pid], None).unwrap();
            let _ = child.wait();
            soon("a new one", || named("ping").iter().any(|(pid, _)| !others.contains(pid)));
            let (new, _) = named("ping").into_iter().find(|(pid, _)| !others.contains(pid)).unwrap();
            let line = proc::command_line(new).unwrap();
            let same_folder = proc::working_folder(new);
            let kept = proc::environment(new).map(|block| pairs(&block)).unwrap_or_default();
            let kept = kept.into_iter().find(|(name, _)| name == "PULSE_MARK").map(|(_, value)| value);
            let _ = proc::end(new, "PING");
            assert!(line.ends_with("-n 40 127.0.0.1"), "{line}");
            assert_eq!(kept, Some("kept = yes".into()));
            assert_eq!(same_folder.map(|f| f.to_lowercase()), folder.to_str().map(|f| f.trim_end_matches('\\').to_lowercase()));
        }

        #[test]
        #[ignore]
        fn live_desktop_starts_programs() {
            // a run without a window that ends at once
            let target = std::env::var("PULSE_TARGET").expect("PULSE_TARGET");
            through_the_desktop(&target, "--helper nothing", "").unwrap();
        }

        #[test]
        #[ignore]
        fn live_sounds() {
            let everyone: Vec<u32> = win::process_table(&mut Vec::new()).iter().map(|row| row.pid).collect();
            let since = Instant::now();
            let mut count = 0;
            sounds(&everyone, |_| count += 1).unwrap();
            eprintln!("{count} sounds of programs, read in {:.1} ms", since.elapsed().as_secs_f64() * 1000.0);
        }
    }
}
