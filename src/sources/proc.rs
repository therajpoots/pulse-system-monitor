//! One process in detail and what can be done with it: command line, working folder,
//! priority, efficiency mode, processor affinity, and end / pause / resume. Reading is
//! passive; every change is started by the user from the Processes tab and refused for
//! processes Windows cannot run without.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetPriorityClass, GetProcessAffinityMask, GetProcessInformation, GetProcessTimes, IsProcessCritical, OpenProcess,
    ProcessPowerThrottling, SetPriorityClass, SetProcessAffinityMask, SetProcessInformation, TerminateProcess, WaitForSingleObject, ABOVE_NORMAL_PRIORITY_CLASS,
    BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, PROCESS_SUSPEND_RESUME, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, PROCESS_VM_READ, REALTIME_PRIORITY_CLASS,
};

#[link(name = "ntdll")]
extern "system" {
    pub(super) fn NtQueryInformationProcess(process: HANDLE, class: u32, info: *mut c_void, length: u32, return_length: *mut u32) -> i32;
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}

/// Process handle that closes itself.
pub(super) struct Handle(pub(super) HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

// a kernel handle may be used from any thread
unsafe impl Send for Handle {}

pub(super) fn open(pid: u32, access: u32) -> Result<Handle, String> {
    let mut handle = unsafe { OpenProcess(access, 0, pid) };
    let mut code = unsafe { GetLastError() };
    if handle == 0 && code == ERROR_ACCESS_DENIED && reaches_services() {
        handle = unsafe { OpenProcess(access, 0, pid) };
        code = unsafe { GetLastError() };
    }
    if handle == 0 {
        Err(explain(code))
    } else {
        Ok(Handle(handle))
    }
}

/// As administrator Pulse may also change services and the programs of other users, once this
/// right is switched on. It stays off until the first program that needs it.
fn reaches_services() -> bool {
    static REACHES: OnceLock<bool> = OnceLock::new();
    *REACHES.get_or_init(|| super::etw::is_elevated() && super::win::switch_on(super::win::Right::Debug))
}

/// Windows error code in plain words.
pub fn explain(code: u32) -> String {
    match code {
        5 if super::etw::is_elevated() => "Windows refused: it protects this program from every change, also by administrators.".to_owned(),
        5 => "Windows refused: the process belongs to the system or runs as administrator. Restart Pulse as administrator to change it.".to_owned(),
        87 => "The process has already ended.".to_owned(),
        _ => format!("Windows error {code}."),
    }
}

// ---- reading -----------------------------------------------------------------

/// Full command line (`ProcessCommandLineInformation`), readable for the user's own processes.
pub fn command_line(pid: u32) -> Option<String> {
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    let mut needed = 0u32;
    // u64 storage keeps the UNICODE_STRING header aligned
    let mut buffer = vec![0u64; 1024];
    for _ in 0..2 {
        let bytes = (buffer.len() * 8) as u32;
        let status = unsafe { NtQueryInformationProcess(handle.0, PROCESS_COMMAND_LINE_INFORMATION, buffer.as_mut_ptr() as *mut c_void, bytes, &mut needed) };
        if status == 0 {
            let base = buffer.as_ptr() as *const u8;
            let length = unsafe { *(base as *const u16) } as usize / 2;
            let text = unsafe { *(base.add(8) as *const *const u16) };
            let end = base as usize + buffer.len() * 8;
            if text.is_null() || (text as usize) < base as usize || text as usize + length * 2 > end {
                return None;
            }
            let line = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
            #[cfg(feature = "samples")]
            let line = super::demo::command_line(line);
            return Some(line);
        }
        if needed as usize <= buffer.len() * 8 || needed > 1 << 20 {
            return None;
        }
        buffer.resize(needed as usize / 8 + 2, 0);
    }
    None
}

/// Folder the process was started in / works in: relative paths on its command line
/// (`python scripts\train.py`) and its log files are relative to this folder.
pub fn working_folder(pid: u32) -> Option<String> {
    let handle = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ).ok()?;
    let parameters = parameters(&handle)?;
    let mut length = 0u16;
    read_memory(&handle, parameters + 0x38, &mut length)?;
    let mut text = 0usize;
    read_memory(&handle, parameters + 0x40, &mut text)?;
    if text == 0 || length == 0 || length > 4096 {
        return None;
    }
    let folder = String::from_utf16_lossy(&read_words(&handle, text, length as usize / 2)?);
    let folder = folder.trim_end_matches('\0');
    #[cfg(feature = "samples")]
    let folder = super::demo::folder(folder);
    let trimmed = if folder.len() > 3 { folder.trim_end_matches('\\') } else { folder };
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// The environment variables of a process, one after the other with a zero at the end of each. Read
/// only to start the program again the way it was started.
pub(super) fn environment(pid: u32) -> Option<Vec<u16>> {
    let handle = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ).ok()?;
    let parameters = parameters(&handle)?;
    let mut text = 0usize;
    read_memory(&handle, parameters + 0x80, &mut text)?;
    let mut size = 0usize;
    read_memory(&handle, parameters + 0x3F0, &mut size)?;
    if text == 0 || size < 4 || size > 1 << 20 {
        return None;
    }
    read_words(&handle, text, size / 2)
}

/// Where the 64-bit process keeps what it was started with (`RTL_USER_PROCESS_PARAMETERS`: the
/// working folder at 0x38, the environment at 0x80, its size at 0x3F0).
fn parameters(handle: &Handle) -> Option<usize> {
    #[repr(C)]
    #[derive(Default)]
    struct BasicInformation {
        exit_status: usize,
        peb: usize,
        affinity: usize,
        base_priority: usize,
        pid: usize,
        parent: usize,
    }
    let mut basic = BasicInformation::default();
    let mut returned = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(handle.0, 0, &mut basic as *mut BasicInformation as *mut c_void, std::mem::size_of::<BasicInformation>() as u32, &mut returned)
    };
    if status != 0 || basic.peb == 0 {
        return None;
    }
    // the address stands at 0x20 of the 64-bit PEB
    let mut parameters = 0usize;
    read_memory(handle, basic.peb + 0x20, &mut parameters)?;
    (parameters != 0).then_some(parameters)
}

fn read_words(handle: &Handle, address: usize, count: usize) -> Option<Vec<u16>> {
    let mut buffer = vec![0u16; count];
    let mut read = 0usize;
    let ok = unsafe { ReadProcessMemory(handle.0, address as *const c_void, buffer.as_mut_ptr() as *mut c_void, count * 2, &mut read) };
    (ok != 0 && read == count * 2).then_some(buffer)
}

fn read_memory<T>(handle: &Handle, address: usize, out: &mut T) -> Option<()> {
    let size = std::mem::size_of::<T>();
    let mut read = 0usize;
    let ok = unsafe { ReadProcessMemory(handle.0, address as *const c_void, out as *mut T as *mut c_void, size, &mut read) };
    (ok != 0 && read == size).then_some(())
}

/// Start of the process as unix seconds: with the pid this identifies a process for good
/// (Windows reuses pids).
pub fn started_unix(pid: u32) -> Option<f64> {
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let zero = windows_sys::Win32::Foundation::FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    if unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let ticks = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
    Some(ticks as f64 / 1e7 - 11_644_473_600.0)
}

/// Whether the number still belongs to the process that started then. One that may not be opened
/// counts as there: the change itself then says what is in the way.
pub fn still_runs(pid: u32, started: f64) -> bool {
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle == 0 {
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let watch = Watch { handle: Handle(handle) };
    watch.exit_code().is_none() && started_unix(pid).is_some_and(|t| (t - started).abs() < 5.0)
}

/// Keeps hold of a running process to learn when and how it ended.
pub struct Watch {
    handle: Handle,
}

impl Watch {
    pub fn new(pid: u32) -> Option<Self> {
        let handle = open(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
        Some(Self { handle })
    }
    /// Exit code once the process has ended.
    pub fn exit_code(&self) -> Option<u32> {
        if unsafe { WaitForSingleObject(self.handle.0, 0) } != WAIT_OBJECT_0 {
            return None;
        }
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.handle.0, &mut code) };
        Some(code)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Priority {
    Idle,
    Below,
    Normal,
    Above,
    High,
    Realtime,
}

impl Priority {
    /// The levels offered for setting; real time can freeze the PC and is only displayed.
    pub const OFFERED: [Priority; 5] = [Priority::Idle, Priority::Below, Priority::Normal, Priority::Above, Priority::High];
    pub fn label(self) -> &'static str {
        match self {
            Priority::Idle => "Lowest",
            Priority::Below => "Low",
            Priority::Normal => "Normal",
            Priority::Above => "Raised",
            Priority::High => "High",
            Priority::Realtime => "Real time",
        }
    }
    fn class(self) -> u32 {
        match self {
            Priority::Idle => IDLE_PRIORITY_CLASS,
            Priority::Below => BELOW_NORMAL_PRIORITY_CLASS,
            Priority::Normal => NORMAL_PRIORITY_CLASS,
            Priority::Above => ABOVE_NORMAL_PRIORITY_CLASS,
            Priority::High => HIGH_PRIORITY_CLASS,
            Priority::Realtime => REALTIME_PRIORITY_CLASS,
        }
    }
}

/// Everything the detail panel of the Processes tab shows about one process.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub path: String,
    pub company: String,
    pub description: String,
    pub command_line: String,
    pub folder: String,
    pub priority: Option<Priority>,
    pub efficiency: Option<bool>,
    /// Processors the process may use and processors of the PC.
    pub affinity: Option<(usize, usize)>,
    /// Names of the Windows services that live in this process.
    pub services: Vec<String>,
    /// Why Pulse does not end or pause it, whatever its rights.
    pub refused: Option<String>,
    /// The process cannot be opened for changes with the current rights.
    pub locked: bool,
}

pub fn details(pid: u32, name: &str) -> Details {
    let path = super::win::process_image_name(pid).unwrap_or_default();
    let mut out = Details {
        company: file_version_text(&path, "CompanyName").unwrap_or_default(),
        description: file_version_text(&path, "FileDescription").unwrap_or_default(),
        path,
        command_line: command_line(pid).unwrap_or_default(),
        folder: working_folder(pid).unwrap_or_default(),
        services: services().remove(&pid).unwrap_or_default(),
        refused: guard(pid, name).err(),
        ..Details::default()
    };
    if let Ok(handle) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        out.priority = priority_of(&handle);
        out.efficiency = efficiency_of(&handle);
        let (mut mask, mut system) = (0usize, 0usize);
        if unsafe { GetProcessAffinityMask(handle.0, &mut mask, &mut system) } != 0 {
            out.affinity = Some((mask, system));
        }
    }
    out.locked = open(pid, PROCESS_SET_INFORMATION | PROCESS_TERMINATE).is_err();
    out
}

/// The running Windows services by the process they live in, with the names Windows shows for
/// them. This is what tells the many `svchost` apart.
pub fn services() -> HashMap<u32, Vec<String>> {
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, ENUM_SERVICE_STATUS_PROCESSW, SC_ENUM_PROCESS_INFO, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE,
        SERVICE_WIN32,
    };
    let mut out: HashMap<u32, Vec<String>> = HashMap::new();
    let manager = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ENUMERATE_SERVICE) };
    if manager == 0 {
        return out;
    }
    let (mut needed, mut count) = (0u32, 0u32);
    // u64 storage keeps the pointers inside aligned
    let mut buffer: Vec<u64> = Vec::new();
    for _ in 0..4 {
        let mut resume = 0u32;
        let bytes = (buffer.len() * 8) as u32;
        let ok = unsafe {
            EnumServicesStatusExW(
                manager,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                buffer.as_mut_ptr() as *mut u8,
                bytes,
                &mut needed,
                &mut count,
                &mut resume,
                std::ptr::null(),
            )
        };
        if ok != 0 || needed == 0 {
            break;
        }
        count = 0;
        buffer.resize((bytes as usize + needed as usize) / 8 + 512, 0);
    }
    unsafe { CloseServiceHandle(manager) };
    let rows = buffer.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW;
    let end = rows as usize + buffer.len() * 8;
    for index in 0..count as usize {
        let row = unsafe { &*rows.add(index) };
        let text = row.lpDisplayName;
        if text.is_null() || text as usize >= end || row.ServiceStatusProcess.dwProcessId == 0 {
            continue;
        }
        let length = (0..(end - text as usize) / 2).take_while(|i| unsafe { *text.add(*i) } != 0).count();
        let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
        // "Clipboard User Service_1a2b3c": the tail only names the session
        let name = match name.rsplit_once('_') {
            Some((front, tail)) if tail.len() >= 4 && tail.chars().all(|c| c.is_ascii_hexdigit()) => front.to_owned(),
            _ => name,
        };
        out.entry(row.ServiceStatusProcess.dwProcessId).or_default().push(name);
    }
    for names in out.values_mut() {
        names.sort_by_key(|n| n.to_lowercase());
    }
    out
}

fn priority_of(handle: &Handle) -> Option<Priority> {
    match unsafe { GetPriorityClass(handle.0) } {
        IDLE_PRIORITY_CLASS => Some(Priority::Idle),
        BELOW_NORMAL_PRIORITY_CLASS => Some(Priority::Below),
        NORMAL_PRIORITY_CLASS => Some(Priority::Normal),
        ABOVE_NORMAL_PRIORITY_CLASS => Some(Priority::Above),
        HIGH_PRIORITY_CLASS => Some(Priority::High),
        REALTIME_PRIORITY_CLASS => Some(Priority::Realtime),
        _ => None,
    }
}

fn efficiency_of(handle: &Handle) -> Option<bool> {
    let mut state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: 0, StateMask: 0 };
    let ok = unsafe {
        GetProcessInformation(
            handle.0,
            ProcessPowerThrottling,
            &mut state as *mut PROCESS_POWER_THROTTLING_STATE as *mut c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    (ok != 0).then_some(state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0)
}

pub(super) fn critical(handle: &Handle) -> bool {
    let mut value = 0i32;
    unsafe { IsProcessCritical(handle.0, &mut value) != 0 && value != 0 }
}

/// One string of the version resource of an exe or dll ("CompanyName", "FileDescription").
pub fn file_version_text(path: &str, key: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    if path.is_empty() {
        return None;
    }
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let file = wide(path);
    let mut ignored = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(file.as_ptr(), &mut ignored) };
    if size == 0 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(file.as_ptr(), 0, size, block.as_mut_ptr() as *mut c_void) } == 0 {
        return None;
    }
    let mut value: *mut c_void = std::ptr::null_mut();
    let mut length = 0u32;
    let translation = wide("\\VarFileInfo\\Translation");
    let mut languages: Vec<(u16, u16)> = Vec::new();
    if unsafe { VerQueryValueW(block.as_ptr() as *const c_void, translation.as_ptr(), &mut value, &mut length) } != 0 && !value.is_null() && length >= 4 {
        let pair = unsafe { std::slice::from_raw_parts(value as *const u16, 2) };
        languages.push((pair[0], pair[1]));
    }
    languages.extend([(0x0409, 0x04B0), (0x0409, 0x04E4), (0x0000, 0x04B0)]);
    for (language, codepage) in languages {
        let query = wide(&format!("\\StringFileInfo\\{language:04x}{codepage:04x}\\{key}"));
        if unsafe { VerQueryValueW(block.as_ptr() as *const c_void, query.as_ptr(), &mut value, &mut length) } != 0 && !value.is_null() && length > 0 {
            let text = unsafe { std::slice::from_raw_parts(value as *const u16, length as usize) };
            let text = String::from_utf16_lossy(text);
            let text = text.trim_end_matches('\0').trim().to_owned();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

// ---- changing ----------------------------------------------------------------

/// Processes that must never be ended or paused, whatever rights Pulse has: without them
/// Windows stops working or shuts down.
pub fn protected_name(name: &str) -> bool {
    const NAMES: [&str; 17] = [
        "system", "idle", "registry", "memory compression", "secure system", "smss", "csrss", "wininit", "winlogon", "services", "lsass", "lsaiso", "svchost",
        "fontdrvhost", "dwm", "sihost", "msmpeng",
    ];
    NAMES.contains(&name.trim_end_matches(".exe").to_ascii_lowercase().as_str())
}

pub(super) fn guard(pid: u32, name: &str) -> Result<(), String> {
    if pid <= 4 || protected_name(name) {
        return Err(format!("{name} is part of Windows: ending or pausing it would crash the PC."));
    }
    if pid == std::process::id() {
        return Err("That is Pulse itself: use its close button.".to_owned());
    }
    if name.trim_end_matches(".exe").eq_ignore_ascii_case("explorer") {
        return Err("Explorer is the desktop, the taskbar and the folder windows. Pulse does not end or pause it.".to_owned());
    }
    if let Ok(handle) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        if critical(&handle) {
            return Err(format!("Windows marks {name} as critical: ending it would crash the PC."));
        }
    }
    Ok(())
}

pub fn set_priority(pid: u32, priority: Priority) -> Result<(), String> {
    let handle = open(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION)?;
    if unsafe { SetPriorityClass(handle.0, priority.class()) } == 0 {
        return Err(explain(unsafe { GetLastError() }));
    }
    Ok(())
}

/// Windows 11 efficiency mode: the process runs at low clocks, on efficiency cores when
/// the processor has them.
pub fn set_efficiency(pid: u32, on: bool) -> Result<(), String> {
    let handle = open(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION)?;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    let ok = unsafe {
        SetProcessInformation(
            handle.0,
            ProcessPowerThrottling,
            &state as *const PROCESS_POWER_THROTTLING_STATE as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    if ok == 0 {
        return Err(explain(unsafe { GetLastError() }));
    }
    Ok(())
}

/// Limits the process to the logical processors in `mask`.
pub fn set_affinity(pid: u32, mask: usize) -> Result<(), String> {
    if mask == 0 {
        return Err("At least one processor must stay on.".to_owned());
    }
    let handle = open(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION)?;
    if unsafe { SetProcessAffinityMask(handle.0, mask) } == 0 {
        return Err(explain(unsafe { GetLastError() }));
    }
    Ok(())
}

pub fn end(pid: u32, name: &str) -> Result<(), String> {
    guard(pid, name)?;
    let handle = open(pid, PROCESS_TERMINATE)?;
    if unsafe { TerminateProcess(handle.0, 1) } == 0 {
        return Err(explain(unsafe { GetLastError() }));
    }
    Ok(())
}

/// Freezes every thread of the process; its memory and GPU memory stay allocated.
pub fn pause(pid: u32, name: &str) -> Result<(), String> {
    guard(pid, name)?;
    let handle = open(pid, PROCESS_SUSPEND_RESUME)?;
    let status = unsafe { NtSuspendProcess(handle.0) };
    if status == 0 {
        Ok(())
    } else {
        Err(format!("Windows status 0x{:08X}.", status as u32))
    }
}

pub fn resume(pid: u32) -> Result<(), String> {
    let handle = open(pid, PROCESS_SUSPEND_RESUME)?;
    let status = unsafe { NtResumeProcess(handle.0) };
    if status == 0 {
        Ok(())
    } else {
        Err(format!("Windows status 0x{:08X}.", status as u32))
    }
}

/// `pid` and everything it started; `table` holds (pid, parent, start time). The starters come
/// first: ended in this order, none is left to start its helpers again.
/// A child must be younger than its parent: Windows reuses pids, so an old process can
/// carry the number of a parent that is long gone.
pub fn tree(pid: u32, table: &[(u32, u32, f64)]) -> Vec<u32> {
    let mut order = vec![pid];
    let mut index = 0;
    while index < order.len() && order.len() < 512 {
        let parent = order[index];
        let born = table.iter().find(|(p, _, _)| *p == parent).map(|(_, _, t)| *t).unwrap_or(0.0);
        for (child, of, started) in table {
            if *of == parent && *child != parent && *started + 1.0 >= born && !order.contains(child) {
                order.push(*child);
            }
        }
        index += 1;
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_are_switched_on_when_the_account_has_them() {
        use crate::sources::win::{switch_on, Right};
        assert!(switch_on(Right::ShutDown));
        // only administrators have this one, and only when the program runs with their rights
        assert_eq!(switch_on(Right::Debug), crate::sources::etw::is_elevated());
    }

    #[test]
    fn reads_the_own_process() {
        let pid = std::process::id();
        assert!(command_line(pid).is_some());
        let folder = working_folder(pid).expect("working folder");
        let expected = std::env::current_dir().unwrap().display().to_string();
        assert!(folder.eq_ignore_ascii_case(expected.trim_end_matches('\\')), "{folder} != {expected}");
        assert!(started_unix(pid).unwrap() > 1.0e9);
    }

    #[test]
    fn tree_lists_the_starters_first() {
        let table = [(12, 11, 102.0), (10, 1, 100.0), (11, 10, 101.0), (13, 10, 50.0)];
        assert_eq!(tree(10, &table), vec![10, 11, 12]);
    }

    #[test]
    fn a_reused_number_is_told_apart() {
        let pid = std::process::id();
        let started = started_unix(pid).unwrap();
        assert!(still_runs(pid, started + 1.0));
        assert!(!still_runs(pid, started - 60.0));
        assert!(!still_runs(4_000_001, started));
    }

    #[test]
    fn system_processes_are_refused() {
        assert!(end(4, "System").is_err());
        assert!(pause(std::process::id(), "pulse").is_err());
        assert!(protected_name("csrss.exe"));
        assert!(end(4_000_000, "explorer").is_err());
    }

    #[test]
    fn services_are_listed_by_process() {
        let services = services();
        let names: Vec<&String> = services.values().flatten().collect();
        assert!(names.len() > 20, "{} services", names.len());
        assert!(names.iter().all(|n| !n.is_empty()));
        assert!(services.values().any(|names| names.len() > 1), "some processes hold several services");
    }
}
