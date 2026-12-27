//! What puts Windows right again: takes dead entries out of its lists, with a copy that brings them back,
//! and runs the repairs that Windows itself has on board. What needs an administrator happens in the
//! short run with those rights (`helper.rs`). The title of its hidden window says how far it is.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::reg;
use super::win::wide;
use super::wincheck::{self, tasks, windows_folder, Dead, List};
use crate::tray;

const INVALID: u32 = 87;
/// Windows' code for "somebody else is at it".
const BUSY: u32 = 170;
const STOPPED: u32 = 1223;

// ---- dead entries -------------------------------------------------------------------------

/// Whether entries can be taken out here: a program from a package only changes a copy of the registry
/// that nobody else sees.
pub fn can_take_out() -> bool {
    !super::package::packaged()
}

/// Takes entries out. Each one is looked at again first, so that only what is dead can go.
pub fn take_out(entries: &[(List, String)]) -> Result<(), u32> {
    let mut result = Ok(());
    for (list, key) in entries {
        let Some(entry) = wincheck::dead(*list, key) else { continue };
        let (root, base, is_value) = list.place();
        let done = match list {
            List::Task => tasks::remove(&entry.key),
            List::Service => delete_service(&entry.key),
            _ if is_value => reg::remove_value(root, base, &entry.key),
            _ => reg::remove_tree(root, base, &entry.key),
        };
        result = result.and(done);
    }
    result
}

fn delete_service(name: &str) -> Result<(), u32> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Services::{CloseServiceHandle, DeleteService, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT};
    const DELETE: u32 = 0x1_0000;
    // SAFETY: zero-terminated names; both handles are closed.
    unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if manager == 0 {
            return Err(GetLastError());
        }
        let service = OpenServiceW(manager, wide(name).as_ptr(), DELETE);
        let result = if service == 0 || DeleteService(service) == 0 { Err(GetLastError()) } else { Ok(()) };
        if service != 0 {
            CloseServiceHandle(service);
        }
        CloseServiceHandle(manager);
        result
    }
}

/// Writes down what is about to go: one file that Registry Editor puts back with a double click, and one
/// more for every task. Returns the first of them.
pub fn copy(entries: &[Dead], folder: &Path, stamp: &str) -> Result<PathBuf, String> {
    let cannot = |e: std::io::Error| format!("The copy could not be written into {}: {e}", folder.display());
    std::fs::create_dir_all(folder).map_err(cannot)?;
    let mut text = reg::HEAD.to_owned();
    let mut files = Vec::new();
    for entry in entries {
        let (root, base, is_value) = entry.list.place();
        if entry.list == List::Task {
            let xml = tasks::description(&entry.key).ok_or_else(|| format!("The task {} could not be read, so it stays.", entry.name))?;
            let plain: String = entry.name.chars().map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { '_' }).collect();
            let file = folder.join(format!("{stamp} task {plain}.xml"));
            std::fs::write(&file, in_utf16(&xml)).map_err(cannot)?;
            files.push(file);
            continue;
        }
        let part = if is_value {
            let values = reg::Key::read(root, base).map(|key| key.raw_values()).unwrap_or_default();
            let line = values.iter().find(|(name, ..)| *name == entry.key).map(|(name, kind, data)| reg::value_line(name, *kind, data));
            line.map(|line| format!("\r\n[{}\\{base}]\r\n{line}", reg::root_name(root)))
        } else {
            reg::tree_text(root, &format!(r"{base}\{}", entry.key))
        };
        text += &part.ok_or_else(|| format!("{} could not be read, so it stays.", entry.name))?;
    }
    if text.len() > reg::HEAD.len() {
        let file = folder.join(format!("{stamp}.reg"));
        std::fs::write(&file, in_utf16(&text)).map_err(cannot)?;
        files.insert(0, file);
    }
    files.into_iter().next().ok_or_else(|| "There was nothing to copy.".to_owned())
}

/// The way Windows writes its own text files.
fn in_utf16(text: &str) -> Vec<u8> {
    [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect()
}

// ---- the repairs ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    /// A point to go back to.
    Point,
    /// The system files, compared with Windows' own store, which is put right first.
    Files,
    /// The file system on the drive of Windows.
    Drive,
    /// Windows Update begins with an empty store.
    Updates,
    /// The network as after the installation of Windows.
    Network,
}

impl Tool {
    /// In the order they run.
    pub const ALL: [Tool; 5] = [Tool::Point, Tool::Files, Tool::Drive, Tool::Updates, Tool::Network];

    pub fn key(self) -> &'static str {
        match self {
            Tool::Point => "point",
            Tool::Files => "files",
            Tool::Drive => "drive",
            Tool::Updates => "updates",
            Tool::Network => "network",
        }
    }

    pub fn from_key(key: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|tool| tool.key() == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing was wrong.
    Clean,
    /// It was wrong and is right again, or it was done.
    Done,
    /// The rest happens at the next start of Windows.
    AfterRestart,
    /// Something is wrong that this tool could not repair.
    Remains,
    /// The tool itself did not work.
    Failed,
    /// Switched off in Windows.
    Off,
    Stopped,
}

impl Outcome {
    pub const ALL: [Outcome; 7] = [Outcome::Clean, Outcome::Done, Outcome::AfterRestart, Outcome::Remains, Outcome::Failed, Outcome::Off, Outcome::Stopped];

    pub fn number(self) -> u32 {
        Outcome::ALL.iter().position(|one| *one == self).unwrap_or(0) as u32 + 1
    }

    pub fn from_number(number: u32) -> Option<Outcome> {
        Outcome::ALL.get((number as usize).checked_sub(1)?).copied()
    }
}

/// Marks an exit code that carries results: a bit that no code of Windows has.
const RESULTS: u32 = 0x2000_0000;

fn pack(results: &[(Tool, Outcome)]) -> u32 {
    let place = |tool: Tool| Tool::ALL.iter().position(|one| *one == tool).unwrap_or(0) * 4;
    results.iter().fold(RESULTS, |code, (tool, outcome)| code | outcome.number() << place(*tool))
}

/// The results in an exit code; None when it is an error of Windows.
pub fn unpack(code: u32) -> Option<Vec<(Tool, Outcome)>> {
    (code & RESULTS != 0).then(|| Tool::ALL.iter().enumerate().filter_map(|(n, tool)| Some((*tool, Outcome::from_number(code >> (n * 4) & 0xf)?))).collect())
}

/// How far a repair is.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub tool: Tool,
    /// 0 to 1; None while it cannot be said.
    pub share: Option<f32>,
    pub words: String,
}

impl Progress {
    fn title(&self) -> String {
        format!("{TITLE}|{}|{}|{}", self.tool.key(), self.share.map_or(-1.0, |share| (share * 1000.0).round() / 1000.0), self.words)
    }

    fn parse(title: &str) -> Option<Progress> {
        let mut parts = title.splitn(4, '|');
        (parts.next()? == TITLE).then_some(())?;
        let tool = Tool::from_key(parts.next()?)?;
        let share: f32 = parts.next()?.parse().ok()?;
        Some(Progress { tool, share: (share >= 0.0).then_some(share), words: parts.next()?.to_owned() })
    }
}

const TITLE: &str = "Pulse mends 1";
const CLASS: &str = "PulseMender";
static STOP: AtomicBool = AtomicBool::new(false);
/// The window of this run, when it is the helper.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The same news without a window, when Pulse itself has the rights.
static NEWS: Mutex<Option<Progress>> = Mutex::new(None);

fn stop_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    tray::message_id(&ID, "Pulse.Mender")
}

fn other_window() -> Option<HWND> {
    // SAFETY: a zero-terminated name.
    let hwnd = unsafe { FindWindowW(wide(CLASS).as_ptr(), null()) };
    (hwnd != 0).then_some(hwnd)
}

/// How far the repair is that runs now, in this program or in the helper. Costs nothing to ask.
pub fn progress() -> Option<Progress> {
    if let Some(news) = NEWS.lock().ok().and_then(|news| news.clone()) {
        return Some(news);
    }
    let mut title = [0u16; 400];
    // SAFETY: the room is as large as stated.
    let length = unsafe { GetWindowTextW(other_window()?, title.as_mut_ptr(), title.len() as i32) };
    Progress::parse(&String::from_utf16_lossy(&title[..length.max(0) as usize]))
}

/// Asks the repair to end. What it has done so far stays.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
    if let Some(hwnd) = other_window() {
        // SAFETY: a message without any memory behind it.
        unsafe { PostMessageW(hwnd, stop_message(), 1, 0) };
    }
}

/// `mend point,files`: runs the tools one after the other. Returns the exit code with the results.
pub fn run(list: &str) -> u32 {
    let wanted: Option<Vec<Tool>> = list.split(',').map(Tool::from_key).collect();
    let Some(wanted) = wanted.filter(|wanted| !wanted.is_empty()) else { return INVALID };
    if other_window().is_some() || NEWS.lock().map_or(true, |news| news.is_some()) {
        return BUSY;
    }
    STOP.store(false, Ordering::Relaxed);
    let has_window = open_window();
    let mut results = Vec::new();
    for tool in Tool::ALL.into_iter().filter(|tool| wanted.contains(tool)) {
        let outcome = if STOP.load(Ordering::Relaxed) { Outcome::Stopped } else { one(tool, &|share, words| tell(Progress { tool, share, words: words.to_owned() })) };
        results.push((tool, outcome));
    }
    if let Ok(mut news) = NEWS.lock() {
        *news = None;
    }
    if has_window {
        let hwnd = WINDOW.swap(0, Ordering::AcqRel);
        // SAFETY: the window belongs to a thread of this program that waits for messages.
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    }
    pack(&results)
}

fn tell(news: Progress) {
    match WINDOW.load(Ordering::Acquire) {
        0 => {
            if let Ok(mut slot) = NEWS.lock() {
                *slot = Some(news);
            }
        }
        // SAFETY: a window of this program.
        hwnd => unsafe {
            SetWindowTextW(hwnd, wide(&news.title()).as_ptr());
        },
    }
}

/// The helper has no window of its own; Pulse inside of its own process needs none.
fn open_window() -> bool {
    let is_helper = std::env::args().nth(1).is_some_and(|argument| argument == "--helper");
    if !is_helper {
        return false;
    }
    let (ready, there) = mpsc::channel();
    let work = move || {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        // SAFETY: the usual way to a window that is never shown; it lives on this thread.
        unsafe {
            let module = GetModuleHandleW(null());
            let class = wide(CLASS);
            let mut wc: WNDCLASSEXW = std::mem::zeroed();
            wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            wc.lpfnWndProc = Some(window_proc);
            wc.hInstance = module;
            wc.lpszClassName = class.as_ptr();
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), wide(TITLE).as_ptr(), WS_POPUP, 0, 0, 0, 0, 0, 0, module, null());
            if hwnd != 0 {
                // Pulse has fewer rights than this program
                ChangeWindowMessageFilterEx(hwnd, stop_message(), MSGFLT_ALLOW, std::ptr::null_mut());
            }
            let _ = ready.send(hwnd);
            let mut message: MSG = std::mem::zeroed();
            while hwnd != 0 && GetMessageW(&mut message, 0, 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    };
    if std::thread::Builder::new().name("window of the repair".to_owned()).spawn(work).is_err() {
        return false;
    }
    let hwnd = there.recv_timeout(Duration::from_secs(5)).unwrap_or(0);
    WINDOW.store(hwnd, Ordering::Release);
    hwnd != 0
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == stop_message() {
        STOP.store(true, Ordering::Relaxed);
        return 0;
    }
    if message == WM_DESTROY {
        PostQuitMessage(0);
        return 0;
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

type Tell<'a> = &'a dyn Fn(Option<f32>, &str);

fn one(tool: Tool, tell: Tell) -> Outcome {
    match tool {
        Tool::Point => restore_point(tell),
        Tool::Files => system_files(tell),
        Tool::Drive => drive(tell),
        Tool::Updates => updates(tell),
        Tool::Network => network(tell),
    }
}

/// Runs a program of Windows without a window and hands over every percentage it prints. Returns its exit
/// code and what it said.
fn listen(file: &str, arguments: &[&str], percent: impl FnMut(f32)) -> Result<(u32, String), u32> {
    let program = Path::new(&windows_folder()).join("System32").join(file);
    let (code, said) = listen_to(&program, arguments, &|| STOP.load(Ordering::Relaxed), percent)?;
    // one of them writes two bytes for every letter
    Ok((code, said.iter().filter(|byte| **byte != 0).map(|byte| if byte.is_ascii() { *byte as char } else { '?' }).collect()))
}

fn listen_to(program: &Path, arguments: &[&str], stop: &dyn Fn() -> bool, mut percent: impl FnMut(f32)) -> Result<(u32, Vec<u8>), u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL: u32 = 0x0000_4000;
    let mut command = std::process::Command::new(program);
    command.args(arguments).creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL);
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let mut child = command.spawn().map_err(|e| e.raw_os_error().unwrap_or(INVALID as i32) as u32)?;
    let mut output = child.stdout.take().ok_or(INVALID)?;
    let (send, pieces) = mpsc::channel();
    std::thread::spawn(move || {
        let mut piece = [0u8; 512];
        while let Ok(length) = output.read(&mut piece) {
            if length == 0 || send.send(piece[..length].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut said = Vec::new();
    loop {
        if stop() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(STOPPED);
        }
        match pieces.recv_timeout(Duration::from_millis(300)) {
            Ok(piece) => {
                said.extend(piece);
                let last: String = said[said.len().saturating_sub(320)..].iter().filter(|byte| byte.is_ascii() && **byte != 0).map(|byte| *byte as char).collect();
                if let Some(share) = last_percent(&last) {
                    percent(share);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let code = child.wait().ok().and_then(|status| status.code()).unwrap_or(-1);
    Ok((code as u32, said))
}

/// The last "45%", "45.3%" or "45 percent" of a text, 0 to 1. The line that is just being written does
/// not count: one of the tools names the share of the step first and that of the whole behind it.
fn last_percent(text: &str) -> Option<f32> {
    let lines: Vec<&str> = text.split(['\r', '\n']).collect();
    let (now, before) = lines.split_last()?;
    before.iter().rev().find_map(|line| percent_in(line)).or_else(|| percent_in(now).filter(|_| before.is_empty()))
}

fn percent_in(text: &str) -> Option<f32> {
    let signs = text.match_indices('%').map(|(at, _)| at).chain(text.match_indices(" percent").map(|(at, _)| at));
    let number = |at: usize| -> Option<f32> {
        let digits = text[..at].trim_end();
        let from = digits.rfind(|c: char| !c.is_ascii_digit() && c != '.' && c != ',').map_or(0, |place| place + 1);
        digits[from..].replace(',', ".").parse::<f32>().ok().filter(|value| (0.0..=100.0).contains(value))
    };
    signs.max().and_then(number).map(|value| value / 100.0)
}

/// Windows' own store of parts first, because the check of the files takes its good copies from there.
fn system_files(tell: Tell) -> Outcome {
    let begun = std::time::SystemTime::now();
    const STORE: &str = "Compares the store of Windows' parts with Microsoft";
    const FILES: &str = "Checks every file of Windows";
    tell(Some(0.0), STORE);
    let store = listen("Dism.exe", &["/Online", "/English", "/Cleanup-Image", "/RestoreHealth"], |share| tell(Some(share * 0.5), STORE));
    if store == Err(STOPPED) {
        return Outcome::Stopped;
    }
    tell(Some(0.5), FILES);
    let files = listen("sfc.exe", &["/scannow"], |share| tell(Some(0.5 + share * 0.5), FILES));
    if files == Err(STOPPED) {
        return Outcome::Stopped;
    }
    let mended_store = store.as_ref().is_ok_and(|(_, said)| said.contains("corruption was repaired"));
    let store_works = store.as_ref().is_ok_and(|(code, _)| *code == 0 || *code == 3010);
    let (mended, remaining) = files_mended(begun);
    match () {
        _ if remaining > 0 => Outcome::Remains,
        _ if files.is_err() => Outcome::Failed,
        _ if mended > 0 || mended_store => Outcome::Done,
        _ if !store_works => Outcome::Remains,
        _ => Outcome::Clean,
    }
}

/// What the check of the files wrote into its log since `begun`: files put right, and files it could not.
fn files_mended(begun: std::time::SystemTime) -> (usize, usize) {
    let log = Path::new(&windows_folder()).join(r"Logs\CBS\CBS.log");
    let text = super::win::open_through(&log).ok().and_then(|mut file| {
        use std::io::{Seek, SeekFrom};
        let length = file.metadata().ok()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(24 << 20))).ok()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    });
    let since = begun.duration_since(std::time::UNIX_EPOCH).map(|time| time.as_secs_f64()).unwrap_or(0.0);
    count_mended(&text.unwrap_or_default(), &crate::when::date_time(since, super::win::local_utc_offset_seconds()))
}

/// Lines like "2026-12-27 04:31:12, Info  CSI  000001d8 [SR] Cannot repair member file [l:24]'x.dll' of ...".
fn count_mended(log: &str, since: &str) -> (usize, usize) {
    let mut mended = std::collections::HashSet::new();
    let mut remaining = std::collections::HashSet::new();
    for line in log.lines().filter(|line| line.contains("[SR]") && line.get(..since.len()).is_some_and(|time| time >= since)) {
        let file = line.split('\'').nth(1).unwrap_or(line).to_owned();
        if line.contains("Cannot repair member file") {
            remaining.insert(file);
        } else if line.contains("Repairing file") || line.contains("Repaired file") || line.contains("Repairing corrupted file") {
            mended.insert(file);
        }
    }
    // it tries some of them twice, and the second time works
    let rest = remaining.iter().filter(|file| !mended.contains(*file)).count();
    (mended.len(), rest)
}

/// Looks through the drive of Windows while it is in use. What cannot be put right that way is left to the
/// check that Windows makes when it starts and finds the drive marked for it.
fn drive(tell: Tell) -> Outcome {
    const WORDS: &str = "Looks through the file system";
    tell(Some(0.0), WORDS);
    let windows = windows_folder();
    let drive = windows.get(..2).unwrap_or("C:");
    match listen("chkdsk.exe", &[drive, "/scan"], |share| tell(Some(share), WORDS)) {
        // 2 means that there was nothing but a little to tidy up
        Ok((0 | 2, _)) => Outcome::Clean,
        Ok((1, _)) => Outcome::Done,
        Err(STOPPED) => Outcome::Stopped,
        _ => match listen("fsutil.exe", &["dirty", "set", drive], |_| {}) {
            Ok((0, _)) => Outcome::AfterRestart,
            _ => Outcome::Failed,
        },
    }
}

/// Windows loads the list of updates again. What was loaded but not installed is loaded again, too.
fn updates(tell: Tell) -> Outcome {
    const SERVICES: [&str; 2] = ["wuauserv", "bits"];
    tell(None, "Gives Windows Update an empty store");
    let folder = Path::new(&windows_folder()).join("SoftwareDistribution");
    let aside = folder.with_file_name("SoftwareDistribution.old");
    let _ = std::fs::remove_dir_all(&aside);
    let stopped = SERVICES.map(|name| service(name, false));
    // whoever still has a file open there lets go within seconds
    let moved = (0..20).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        std::fs::rename(&folder, &aside).is_ok()
    });
    for name in SERVICES {
        let _ = service(name, true);
    }
    let _ = std::fs::remove_dir_all(&aside);
    if moved { Outcome::Done } else if stopped.iter().any(Result::is_err) { Outcome::Failed } else { Outcome::Remains }
}

/// Starts or stops a service and waits until it is so.
fn service(name: &str, on: bool) -> Result<(), u32> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, StartServiceW, SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_STATUS,
        SERVICE_STOP, SERVICE_STOPPED,
    };
    // SAFETY: zero-terminated names, room for the answers, and both handles are closed.
    unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if manager == 0 {
            return Err(GetLastError());
        }
        let handle = OpenServiceW(manager, wide(name).as_ptr(), SERVICE_QUERY_STATUS | SERVICE_START | SERVICE_STOP);
        let error = GetLastError();
        CloseServiceHandle(manager);
        if handle == 0 {
            return Err(error);
        }
        let mut status: SERVICE_STATUS = std::mem::zeroed();
        if on {
            StartServiceW(handle, 0, null());
        } else {
            ControlService(handle, SERVICE_CONTROL_STOP, &mut status);
        }
        let wanted = if on { SERVICE_RUNNING } else { SERVICE_STOPPED };
        let begun = Instant::now();
        let mut there = false;
        while begun.elapsed() < Duration::from_secs(if on { 5 } else { 30 }) {
            there = QueryServiceStatus(handle, &mut status) != 0 && status.dwCurrentState == wanted;
            if there {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        CloseServiceHandle(handle);
        if there { Ok(()) } else { Err(1053) }
    }
}

fn network(tell: Tell) -> Outcome {
    tell(None, "Sets the network back to how Windows brought it");
    let steps: [&[&str]; 2] = [&["winsock", "reset"], &["int", "ip", "reset"]];
    let results = steps.map(|arguments| listen("netsh.exe", arguments, |_| {}));
    // the second one says 1 when it may not change a single old value, which is common and harmless
    match &results[0] {
        Ok((0, _)) => Outcome::AfterRestart,
        Err(STOPPED) => Outcome::Stopped,
        _ => Outcome::Failed,
    }
}

/// Asks Windows for a restore point. It makes at most one a day and then says that all is well.
fn restore_point(tell: Tell) -> Outcome {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    #[repr(C, packed(1))]
    struct Info {
        event: u32,
        kind: u32,
        number: i64,
        words: [u16; 256],
    }
    #[repr(C, packed(1))]
    struct Status {
        code: u32,
        number: i64,
    }
    type Set = unsafe extern "system" fn(*const Info, *mut Status) -> i32;
    const BEGIN: u32 = 100;
    const END: u32 = 101;
    const MODIFY_SETTINGS: u32 = 12;
    const SERVICE_DISABLED: u32 = 1058;
    tell(None, "Makes a restore point");
    let mut words = [0u16; 256];
    for (place, unit) in words.iter_mut().zip("Pulse: before a repair".encode_utf16()) {
        *place = unit;
    }
    // SAFETY: the function and its two structures have this form since Windows XP.
    unsafe {
        let module = LoadLibraryExW(wide("srclient.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module == 0 {
            return Outcome::Off;
        }
        let Some(set) = GetProcAddress(module, c"SRSetRestorePointW".as_ptr().cast()) else { return Outcome::Off };
        let set: Set = std::mem::transmute(set);
        let mut status = Status { code: 0, number: 0 };
        let made = set(&Info { event: BEGIN, kind: MODIFY_SETTINGS, number: 0, words }, &mut status) != 0;
        let (code, number) = (status.code, status.number);
        if made {
            set(&Info { event: END, kind: MODIFY_SETTINGS, number, words }, &mut status);
            return Outcome::Done;
        }
        if code == SERVICE_DISABLED { Outcome::Off } else { Outcome::Failed }
    }
}

// ---- without an administrator --------------------------------------------------------------

/// Windows forgets the addresses it has looked up and asks for them anew.
pub fn forget_names() -> Result<(), String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    type Flush = unsafe extern "system" fn() -> i32;
    // SAFETY: the function takes nothing and has been there since Windows 2000.
    let done = unsafe {
        let module = LoadLibraryExW(wide("dnsapi.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        let flush = if module == 0 { None } else { GetProcAddress(module, c"DnsFlushResolverCache".as_ptr().cast()) };
        flush.is_some_and(|flush| std::mem::transmute::<unsafe extern "system" fn() -> isize, Flush>(flush)() != 0)
    };
    if done { Ok(()) } else { Err("Windows did not do it.".to_owned()) }
}

/// Installs a package of Microsoft with the installer for packages that Windows brings. Takes as long as
/// it takes; Windows asks before the package changes anything.
pub fn fetch(package: &str) -> Result<String, String> {
    match winget(&["install", "--id", package, "--exact", "--source", "winget", "--accept-package-agreements"])? {
        Answer::Done => Ok("Installed.".to_owned()),
        Answer::Restart => Ok("Installed. A restart finishes it.".to_owned()),
        Answer::Newest => Ok("The newest one is on this PC already.".to_owned()),
        Answer::Unknown => Err("Microsoft's list does not have this package any more.".to_owned()),
    }
}

/// Whether the name of a program can be handed on as it is.
pub fn can_update(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || " .-_()+&'".contains(c)) && !name.starts_with('-')
}

/// Looks for a newer version of an installed program and installs it.
pub fn update(name: &str) -> Result<String, String> {
    if !can_update(name) {
        return Err("Windows' installer does not know a program of this name.".to_owned());
    }
    match winget(&["upgrade", "--name", name, "--exact", "--source", "winget", "--accept-package-agreements"])? {
        Answer::Done => Ok(format!("{name} is up to date now.")),
        Answer::Restart => Ok(format!("{name} is up to date after a restart.")),
        Answer::Newest => Ok(format!("There is no newer version of {name}.")),
        Answer::Unknown => Err(format!("Windows' installer does not know {name}. Look for an update in the program itself or on the page of its maker.")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Done,
    /// It is there, and nothing newer exists.
    Newest,
    Restart,
    /// No package of this name.
    Unknown,
}

fn answer(code: u32) -> Option<Answer> {
    match code {
        0 => Some(Answer::Done),
        0x8A15_002B | 0x8A15_0061 | 0x8A15_010D | 0x8A15_010E => Some(Answer::Newest),
        0x8A15_0109 | 0x8A15_010B => Some(Answer::Restart),
        0x8A15_0014 => Some(Answer::Unknown),
        _ => None,
    }
}

fn winget(arguments: &[&str]) -> Result<Answer, String> {
    const NOT_THERE: [u32; 2] = [2, 3];
    let arguments: Vec<&str> = arguments.iter().copied().chain(["--accept-source-agreements", "--disable-interactivity"]).collect();
    let (code, said) = listen_to(Path::new("winget.exe"), &arguments, &|| false, |_| {}).map_err(|code| {
        if NOT_THERE.contains(&code) { "Windows' installer for packages (winget) is not on this PC. The Microsoft Store has it under the name \"App Installer\".".to_owned() } else { super::win::error_text(code) }
    })?;
    answer(code).ok_or_else(|| match last_words(&String::from_utf8_lossy(&said)) {
        Some(words) => format!("It did not work: {words}"),
        None => format!("It did not work (0x{code:08X})."),
    })
}

/// The last thing a program said that is a sentence, not a moving bar.
fn last_words(said: &str) -> Option<String> {
    let is_sentence = |line: &&str| line.chars().filter(|c| c.is_alphabetic()).count() > 8 && !line.contains(['\u{2588}', '\u{2592}']);
    said.split(['\n', '\r']).map(str::trim).filter(is_sentence).last().map(|line| line.chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_travel_in_the_exit_code() {
        let results = vec![(Tool::Point, Outcome::Off), (Tool::Files, Outcome::Done), (Tool::Network, Outcome::AfterRestart)];
        assert_eq!(unpack(pack(&results)), Some(results));
        assert_eq!(unpack(pack(&[])), Some(Vec::new()));
        assert_eq!((unpack(5), unpack(INVALID), unpack(0x8007_0005)), (None, None, None));
        assert_eq!(run(""), INVALID);
        assert_eq!(run("files,everything"), INVALID);
    }

    #[test]
    fn progress_travels_in_a_title() {
        let news = Progress { tool: Tool::Files, share: Some(0.42), words: "Checks | every file".to_owned() };
        assert_eq!(Progress::parse(&news.title()), Some(news.clone()));
        let unknown = Progress { share: None, ..news };
        assert_eq!(Progress::parse(&unknown.title()), Some(unknown));
        assert_eq!(Progress::parse("Pulse"), None);
    }

    #[test]
    fn percentages_are_read_out_of_the_talk() {
        assert_eq!(last_percent("[==      20.0%      ] \r[====    43.7%"), Some(0.2));
        assert_eq!(last_percent("Progress: 7 of 9 done; Stage: 66%; Total: 12%; ETA: 0:01\rProgress: 8 of 9 done; Stage: 77%"), Some(0.12));
        assert_eq!(last_percent("Verification 45% complete."), Some(0.45));
        assert_eq!(last_percent("Fortschritt: 7 von 9 fertig; Phase: 12,5%"), Some(0.125));
        assert_eq!(last_percent("Stage 1: 33 percent"), Some(0.33));
        assert_eq!((last_percent("nothing"), last_percent("% odd"), last_percent("900%")), (None, None, None));
    }

    #[test]
    fn the_log_of_the_check_is_counted() {
        let log = "2026-12-26 04:31:12, Info                  CSI    000001d8 [SR] Cannot repair member file [l:24]'old.dll' of X\n\
                   2026-12-27 04:31:12, Info                  CSI    000001d8 [SR] Cannot repair member file [l:24]'a.dll' of X\n\
                   2026-12-27 04:31:13, Info                  CSI    000001d9 [SR] Cannot repair member file [l:24]'b.dll' of X\n\
                   2026-12-27 04:32:12, Info                  CSI    000001da [SR] Repaired file \\??\\C:\\Windows\\[l:24]'a.dll' from store\n\
                   2026-12-27 04:32:13, Info                  CSI    000001db [SR] Verify complete\n";
        assert_eq!(count_mended(log, "2026-12-27 04:00"), (1, 1));
        assert_eq!(count_mended("", "2026-12-27 04:00"), (0, 0));
    }

    #[test]
    fn a_program_of_windows_is_heard() {
        let mut shares = Vec::new();
        let (code, said) = listen("cmd.exe", &["/c", "echo 10%% & echo 20 percent & exit 3"], |share| shares.push(share)).unwrap();
        assert_eq!(code, 3);
        assert!(said.contains("20 percent"), "{said}");
        assert_eq!(shares.last(), Some(&0.2), "{shares:?}");
        assert!(listen("no such program.exe", &[], |_| {}).is_err());
    }

    #[test]
    fn the_installer_of_packages_is_understood() {
        assert_eq!((answer(0), answer(0x8A15_002B), answer(0x8A15_0014), answer(1)), (Some(Answer::Done), Some(Answer::Newest), Some(Answer::Unknown), None));
        let said = "   - \r   \\ \r  \u{2588}\u{2588}\u{2592}  1024 KB / 13 MB\r\nInstaller hash does not match.\r\n  \u{2588}\u{2588}\u{2588}  a long moving bar\r\n\r\n";
        assert_eq!(last_words(said).as_deref(), Some("Installer hash does not match."));
        assert_eq!(last_words(" 45% \r\n"), None);
        assert!(can_update("KiCad 10.0") && can_update("7-Zip 24.08 (x64)") && !can_update("--all") && !can_update("a \"b\"") && !can_update(""));
    }

    /// The real thing, for a PC that is thrown away afterwards: `cargo test -- --ignored on_a_throwaway_pc`.
    #[test]
    #[ignore = "changes the PC"]
    fn on_a_throwaway_pc() {
        if std::env::var_os("PULSE_THROWAWAY").is_none() {
            return;
        }
        println!("addresses: {:?}", forget_names());
        for _ in 0..2 {
            println!("package: {:?}", fetch("Microsoft.VCRedist.2013.x64"));
        }
        println!("unknown: {:?}", update("No such program at all"));
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut said = String::new();
                while !done.load(Ordering::Relaxed) {
                    let news = progress().map(|news| format!("{:?} {:?} {}", news.tool, news.share.map(|share| (share * 10.0).floor() / 10.0), news.words)).unwrap_or_default();
                    if news != said && !news.is_empty() {
                        println!("    {news}");
                    }
                    said = news;
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            for tool in [Tool::Point, Tool::Drive, Tool::Updates, Tool::Files, Tool::Network] {
                let begun = Instant::now();
                let code = run(tool.key());
                println!("{tool:?}: {:?} after {:.0} s", unpack(code), begun.elapsed().as_secs_f32());
            }
            done.store(true, Ordering::Relaxed);
        });
        assert!(progress().is_none());
    }

    /// Dead entries of its own making: copied, taken out, and nothing else is touched.
    #[test]
    fn dead_entries_go_and_leave_a_copy() {
        if !can_take_out() {
            return;
        }
        use super::super::reg::{Key, Value, USER};
        const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
        let name = format!("PulseTest{}", std::process::id());
        let path = format!(r"{UNINSTALL}\{name}");
        let key = Key::write(USER, &path).expect("own key");
        key.set("DisplayName", &Value::Text("Pulse test entry".to_owned())).unwrap();
        key.set("UninstallString", &Value::Text(r#""C:\gone for good\un install.exe" /x"#.to_owned())).unwrap();
        drop(key);
        let entry = wincheck::dead(List::InstalledUser, &name).expect("it is dead");
        assert_eq!((entry.name.as_str(), entry.gone.as_str()), ("Pulse test entry", r"C:\gone for good\un install.exe"));
        let folder = std::env::temp_dir().join(&name);
        let file = copy(std::slice::from_ref(&entry), &folder, "copy").unwrap();
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(&bytes[..2], [0xff, 0xfe]);
        let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let text = String::from_utf16(&units).unwrap();
        assert!(text.contains(&format!(r"[HKEY_CURRENT_USER\{path}]")) && text.contains(r#""UninstallString"="\"C:\\gone for good\\un install.exe\" /x""#), "{text}");
        std::fs::remove_dir_all(&folder).unwrap();
        // one that is alive stays, whatever is asked for
        let alive = format!("{name}alive");
        let key = Key::write(USER, &format!(r"{UNINSTALL}\{alive}")).unwrap();
        key.set("DisplayName", &Value::Text("alive".to_owned())).unwrap();
        key.set("UninstallString", &Value::Text(format!(r"{}\System32\cmd.exe", windows_folder()))).unwrap();
        drop(key);
        assert_eq!(take_out(&[(List::InstalledUser, name.clone()), (List::InstalledUser, alive.clone())]), Ok(()));
        assert!(Key::read(USER, &path).is_none());
        assert!(Key::read(USER, &format!(r"{UNINSTALL}\{alive}")).is_some());
        reg::remove_tree(USER, UNINSTALL, &alive).unwrap();
    }
}
