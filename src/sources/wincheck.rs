//! What Windows can say about its own health without an administrator: missing libraries, dead entries of
//! the registry, tasks that start nothing, and whether its protection is on. Everything here only reads.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::reg::{Key, Root, MACHINE, USER};
use super::startup::{self, expand};
use super::win;

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";

/// The folder of Windows.
pub fn windows_folder() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned())
}

// ---- dead entries -------------------------------------------------------------------------

/// Which list of the registry an entry stands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum List {
    /// Programs that start with Windows, for this user, for all, and 32 bit.
    StartUser,
    StartAll,
    StartAll32,
    /// Programs in "Installed apps".
    InstalledUser,
    InstalledAll,
    InstalledAll32,
    /// Names that Windows finds without their folder.
    PathUser,
    PathAll,
    Service,
    /// Not in the registry, but the same kind of leftover.
    Task,
}

impl List {
    pub const ALL: [List; 10] = [
        List::StartUser, List::StartAll, List::StartAll32, List::InstalledUser, List::InstalledAll, List::InstalledAll32, List::PathUser, List::PathAll, List::Service, List::Task,
    ];

    pub fn key(self) -> &'static str {
        match self {
            List::StartUser => "start-user",
            List::StartAll => "start-all",
            List::StartAll32 => "start-all32",
            List::InstalledUser => "installed-user",
            List::InstalledAll => "installed-all",
            List::InstalledAll32 => "installed-all32",
            List::PathUser => "path-user",
            List::PathAll => "path-all",
            List::Service => "service",
            List::Task => "task",
        }
    }

    pub fn from_key(key: &str) -> Option<List> {
        List::ALL.into_iter().find(|list| list.key() == key)
    }

    /// Entries for all users are taken out with administrator rights.
    pub fn needs_admin(self) -> bool {
        !matches!(self, List::StartUser | List::InstalledUser | List::PathUser)
    }

    /// Where it stands; the entry is a value of this key when `true`, else a key below it.
    pub fn place(self) -> (Root, &'static str, bool) {
        const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
        match self {
            List::StartUser => (USER, RUN, true),
            List::StartAll => (MACHINE, RUN, true),
            List::StartAll32 => (MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run", true),
            List::InstalledUser => (USER, UNINSTALL, false),
            List::InstalledAll => (MACHINE, UNINSTALL, false),
            List::InstalledAll32 => (MACHINE, UNINSTALL32, false),
            List::PathUser => (USER, APP_PATHS, false),
            List::PathAll => (MACHINE, APP_PATHS, false),
            List::Service => (MACHINE, SERVICES, false),
            List::Task => (MACHINE, "", false),
        }
    }
}

/// An entry that points to something that does not exist any more.
#[derive(Clone, Debug, PartialEq)]
pub struct Dead {
    pub list: List,
    /// The name of the value or of the key; of a task its way in the scheduler.
    pub key: String,
    /// As it is shown.
    pub name: String,
    /// The file or folder that is gone.
    pub gone: String,
    /// Nothing of the program is left. Else only its uninstaller is gone, and it may still be in use.
    pub certain: bool,
}

/// The program file at the beginning of a command, also of one without quotes and with spaces.
fn file_of(command: &str) -> String {
    let command = expand(command.trim());
    if command.starts_with('"') || Path::new(&command).is_file() {
        return command.trim_matches('"').split('"').next().unwrap_or_default().to_owned();
    }
    // "C:\Program Files\A b\c.exe -x": the longest beginning that exists, else the one Windows would take
    let ends: Vec<usize> = command.match_indices(' ').map(|(at, _)| at).chain([command.len()]).collect();
    let there = ends.iter().rev().map(|end| &command[..*end]).find(|part| Path::new(part).is_file());
    there.map_or_else(|| startup::program_of(&command), str::to_owned)
}

/// The full way of the file of a service: drivers are named in several old ways.
fn service_file(image: &str) -> String {
    let windows = windows_folder();
    let image = image.trim();
    let lower = image.to_ascii_lowercase();
    let full = if let Some(rest) = lower.strip_prefix(r"\systemroot\") {
        format!(r"{windows}\{}", &image[image.len() - rest.len()..])
    } else if lower.starts_with(r"system32\") || lower.starts_with(r"syswow64\") {
        format!(r"{windows}\{image}")
    } else {
        image.trim_start_matches(r"\??\").to_owned()
    };
    let file = file_of(&full);
    if file.contains('\\') && Path::new(&file).extension().is_none() { file + ".exe" } else { file }
}

/// Only a full way on a drive that is there can be judged. Another drive may just be unplugged.
fn is_gone(path: &str) -> bool {
    let path = path.trim().trim_matches('"');
    let on_a_drive = path.len() > 3 && path.as_bytes()[1..3] == *b":\\" && path.is_char_boundary(3);
    // what may not be looked at is there
    let is_there = |path: &str| Path::new(path).try_exists().unwrap_or(true);
    if !on_a_drive || !is_there(&path[..3]) || is_there(path) {
        return false;
    }
    // a program of 32 bit says System32 and means another folder
    let lower = path.to_ascii_lowercase();
    !lower.find(r"\system32\").is_some_and(|at| is_there(&format!(r"{}\SysWOW64\{}", &path[..at], &path[at + 10..])))
}

/// Whether this one is dead at this moment; None when it is not, or not there.
pub fn dead(list: List, key: &str) -> Option<Dead> {
    let (root, base, is_value) = list.place();
    let entry = |name: String, gone: String| Dead { list, key: key.to_owned(), name, gone, certain: true };
    if list == List::Task {
        return tasks::dead().into_iter().find(|task| task.key == key);
    }
    if is_value {
        let command = Key::read(root, base)?.text(key)?;
        let file = file_of(&command);
        return is_gone(&file).then(|| entry(key.to_owned(), file));
    }
    if key.is_empty() || key.contains('\\') {
        return None;
    }
    let item = Key::read(root, &format!(r"{base}\{key}"))?;
    match list {
        List::Service => {
            let file = service_file(&item.text("ImagePath")?);
            let name = item.text("DisplayName").filter(|name| !name.starts_with('@') && !name.is_empty()).unwrap_or_else(|| key.to_owned());
            is_gone(&file).then(|| entry(name, file))
        }
        List::PathUser | List::PathAll => {
            let file = expand(&item.text("")?);
            is_gone(&file).then(|| entry(key.to_owned(), file.trim_matches('"').to_owned()))
        }
        _ => {
            let name = item.text("DisplayName").filter(|name| !name.trim().is_empty())?;
            if item.number("SystemComponent") == Some(1) || item.number("WindowsInstaller") == Some(1) {
                return None;
            }
            let command = item.text("UninstallString").unwrap_or_default();
            let place = item.text("InstallLocation").map(|place| expand(place.trim().trim_matches('"'))).unwrap_or_default();
            let place = place.trim_end_matches('\\');
            let program = if command.is_empty() { String::new() } else { file_of(&command) };
            if is_gone(&program) {
                // installers that keep a copy of themselves elsewhere say nothing about the program
                let lower = program.to_ascii_lowercase();
                let stored = [r"\package cache\", r"\programdata\", r"\installshield installation information\"].iter().any(|store| lower.contains(store));
                let folder = program.rsplit_once('\\').map_or("", |(folder, _)| folder);
                let certain = if place.is_empty() { !stored && is_gone(folder) } else { is_gone(place) };
                return Some(Dead { certain, ..entry(name, program) });
            }
            // an uninstaller of its own that is there can still tidy up; a script that Windows runs cannot
            let own = program.contains('\\') && !program.to_ascii_lowercase().starts_with(&windows_folder().to_ascii_lowercase());
            (!own && is_gone(place)).then(|| entry(name, place.to_owned()))
        }
    }
}

/// Every dead entry of this PC.
pub fn dead_entries() -> Vec<Dead> {
    let mut found = Vec::new();
    for list in List::ALL {
        if list == List::Task {
            found.extend(tasks::dead());
            continue;
        }
        let (root, base, is_value) = list.place();
        let Some(key) = Key::read(root, base) else { continue };
        let names: Vec<String> = if is_value { key.values().into_iter().map(|(name, _)| name).filter(|name| !name.is_empty()).collect() } else { key.subkeys() };
        found.extend(names.iter().filter_map(|name| dead(list, name)));
    }
    found
}

/// Every installed program with its folder, as "Installed apps" shows them.
pub fn installed() -> Vec<(String, String)> {
    let mut found = Vec::new();
    for list in [List::InstalledUser, List::InstalledAll, List::InstalledAll32] {
        let (root, base, _) = list.place();
        let Some(key) = Key::read(root, base) else { continue };
        for name in key.subkeys() {
            let Some(item) = Key::read(root, &format!(r"{base}\{name}")) else { continue };
            let Some(shown) = item.text("DisplayName").filter(|shown| !shown.trim().is_empty() && item.number("SystemComponent") != Some(1)) else { continue };
            let place = item.text("InstallLocation").map(|place| expand(place.trim().trim_matches('"'))).filter(|place| !place.is_empty());
            // many name only the file with their picture, which lies beside the program
            let beside = || item.text("DisplayIcon").and_then(|icon| expand(icon.trim_start_matches('"').split([',', '"']).next()?).rsplit_once('\\').map(|(folder, _)| folder.to_owned()));
            if let Some(folder) = place.or_else(beside) {
                found.push((shown, folder.trim_end_matches('\\').to_owned()));
            }
        }
    }
    found
}

/// The installed program whose folder holds this file, and the innermost of several.
pub fn owner<'a>(installed: &'a [(String, String)], file: &str) -> Option<&'a str> {
    let inside = |folder: &str| {
        // "C:\Program Files" itself belongs to nobody
        let deep = folder.matches('\\').count() >= 2 && !folder.to_ascii_lowercase().starts_with(&windows_folder().to_ascii_lowercase());
        deep && file.len() > folder.len() && file.is_char_boundary(folder.len()) && file[..folder.len()].eq_ignore_ascii_case(folder) && file.as_bytes()[folder.len()] == b'\\'
    };
    installed.iter().filter(|(_, folder)| inside(folder)).max_by_key(|(_, folder)| folder.len()).map(|(name, _)| name.as_str())
}

/// Tasks of the scheduler that start a program which is gone.
pub mod tasks {
    use super::{expand, is_gone, startup, Dead, List};
    use windows::core::{BSTR, VARIANT};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::System::TaskScheduler::{ITaskFolder, ITaskService, TaskScheduler};

    /// Also the hidden ones.
    const HIDDEN: i32 = 1;

    /// Does something with the root of the scheduler.
    fn with_root<R>(work: impl FnOnce(&ITaskFolder) -> windows::core::Result<R>) -> Result<R, u32> {
        // SAFETY: plain calls of COM; it is left again when this thread had none before.
        unsafe {
            let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let go = || -> windows::core::Result<R> {
                let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                let empty = VARIANT::default();
                service.Connect(&empty, &empty, &empty, &empty)?;
                let root = service.GetFolder(&BSTR::from("\\"))?;
                work(&root)
            };
            let result = go();
            if started {
                CoUninitialize();
            }
            result.map_err(|e| e.code().0 as u32)
        }
    }

    fn walk(folder: &ITaskFolder, depth: usize, each: &mut dyn FnMut(String, String)) {
        // SAFETY: plain calls of COM. The lists count from one.
        unsafe {
            if let Ok(tasks) = folder.GetTasks(HIDDEN) {
                for n in 1..=tasks.Count().unwrap_or(0) {
                    let Ok(task) = tasks.get_Item(&VARIANT::from(n)) else { continue };
                    if let (Ok(path), Ok(xml)) = (task.Path(), task.Xml()) {
                        each(path.to_string(), xml.to_string());
                    }
                }
            }
            if depth == 0 {
                return;
            }
            if let Ok(folders) = folder.GetFolders(0) {
                for n in 1..=folders.Count().unwrap_or(0) {
                    if let Ok(inner) = folders.get_Item(&VARIANT::from(n)) {
                        walk(&inner, depth - 1, each);
                    }
                }
            }
        }
    }

    /// The programs in the description of a task.
    pub(super) fn commands(xml: &str) -> Vec<String> {
        let decode = |text: &str| text.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
        xml.split("<Command>").skip(1).filter_map(|rest| rest.split_once("</Command>")).map(|(command, _)| decode(command.trim())).collect()
    }

    /// The tasks for which not one of their programs is there any more.
    pub fn dead() -> Vec<Dead> {
        let mut found = Vec::new();
        let _ = with_root(|root| {
            walk(root, 6, &mut |path, xml| {
                let files: Vec<String> = commands(&xml).iter().map(|command| startup::program_of(&expand(command))).collect();
                if !files.is_empty() && files.iter().all(|file| is_gone(file)) {
                    let name = path.rsplit('\\').next().unwrap_or(&path).to_owned();
                    found.push(Dead { list: List::Task, key: path, name, gone: files[0].clone(), certain: true });
                }
            });
            Ok(())
        });
        found
    }

    /// Its description, to be able to make it again.
    pub fn description(path: &str) -> Option<String> {
        // SAFETY: as above.
        with_root(|root| unsafe { root.GetTask(&BSTR::from(path))?.Xml() }).ok().map(|xml| xml.to_string())
    }

    pub fn remove(path: &str) -> Result<(), u32> {
        // SAFETY: as above.
        with_root(|root| unsafe { root.DeleteTask(&BSTR::from(path), 0) })
    }
}

// ---- things that something has changed ----------------------------------------------------

/// A setting that keeps the user out of a part of Windows, as many a pest does it.
pub fn locks() -> Vec<(&'static str, bool)> {
    const LOCKS: [(&str, &str); 5] = [("System", "DisableTaskMgr"), ("System", "DisableRegistryTools"), ("Explorer", "NoControlPanel"), ("Explorer", "NoRun"), ("Explorer", "NoFolderOptions")];
    let mut found = Vec::new();
    for (part, name) in LOCKS {
        for (root, all) in [(USER, false), (MACHINE, true)] {
            let key = Key::read(root, &format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\{part}"));
            if key.and_then(|key| key.number(name)).is_some_and(|value| value != 0) {
                found.push((name, all));
            }
        }
    }
    found
}

/// Kinds of files that every program start depends on, and how they are opened when nobody has
/// meddled: the ending, what Windows calls it, and its command.
const OPENED: [(&str, &str, &str); 5] = [
    (".exe", "exefile", "\"%1\" %*"),
    (".bat", "batfile", "\"%1\" %*"),
    (".cmd", "cmdfile", "\"%1\" %*"),
    (".com", "comfile", "\"%1\" %*"),
    (".lnk", "lnkfile", ""),
];

/// Endings that no longer open the way they should: the ending and what opens it now.
pub fn wrong_kinds() -> Vec<(&'static str, String)> {
    let classes = |path: &str, name: &str| Key::read(windows_sys::Win32::System::Registry::HKEY_CLASSES_ROOT, path).and_then(|key| key.text(name));
    let mut found = Vec::new();
    for (ending, kind, command) in OPENED {
        let now = classes(ending, "").unwrap_or_default();
        if !now.eq_ignore_ascii_case(kind) {
            found.push((ending, if now.is_empty() { "nothing".to_owned() } else { now }));
            continue;
        }
        let opens = classes(&format!(r"{kind}\shell\open\command"), "").unwrap_or_default();
        if !command.is_empty() && opens.trim() != command {
            found.push((ending, opens));
        }
    }
    found
}

/// Programs that Windows starts in the place of others: the one that is meant and the one that comes.
pub fn stand_ins() -> Vec<(String, String)> {
    const OPTIONS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";
    let Some(options) = Key::read(MACHINE, OPTIONS) else { return Vec::new() };
    let debugger = |name: String| {
        let command = Key::read(MACHINE, &format!(r"{OPTIONS}\{name}"))?.text("Debugger")?;
        (!command.trim().is_empty()).then_some((name, command))
    };
    options.subkeys().into_iter().filter_map(debugger).collect()
}

/// What starts together with the desktop although it does not belong there: where it stands and what it is.
pub fn uninvited() -> Vec<(&'static str, String)> {
    const LOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let mut found = Vec::new();
    for root in [MACHINE, USER] {
        if let Some(shell) = Key::read(root, LOGON).and_then(|key| key.text("Shell")).filter(|shell| !shell.trim().is_empty()) {
            let own = [r"explorer.exe".to_owned(), format!(r"{}\explorer.exe", windows_folder().to_ascii_lowercase())];
            if !own.contains(&shell.trim().to_ascii_lowercase()) {
                found.push(("the desktop", shell));
            }
        }
    }
    if let Some(first) = Key::read(MACHINE, LOGON).and_then(|key| key.text("Userinit")) {
        let foreign = first.split(',').map(str::trim).find(|part| !part.is_empty() && !part.to_ascii_lowercase().ends_with(r"\userinit.exe") && !part.eq_ignore_ascii_case("userinit.exe"));
        if let Some(foreign) = foreign {
            found.push(("the sign-in", foreign.to_owned()));
        }
    }
    let windows = Key::read(MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Windows");
    if let Some(key) = windows.filter(|key| key.number("LoadAppInit_DLLs") == Some(1)) {
        if let Some(files) = key.text("AppInit_DLLs").filter(|files| !files.trim().is_empty()) {
            found.push(("every program", files));
        }
    }
    found
}

/// The lines of the hosts file that send a name elsewhere, and those that only block it.
pub fn hosts() -> (Vec<(String, String)>, usize) {
    let file = format!(r"{}\System32\drivers\etc\hosts", windows_folder());
    parse_hosts(&std::fs::read(file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default())
}

fn parse_hosts(text: &str) -> (Vec<(String, String)>, usize) {
    let (mut sent, mut blocked) = (Vec::new(), 0);
    for line in text.lines().map(|line| line.split('#').next().unwrap_or_default().trim()) {
        let mut parts = line.split_whitespace();
        let Some(Ok(address)) = parts.next().map(str::parse::<std::net::IpAddr>) else { continue };
        for name in parts.filter(|name| !name.eq_ignore_ascii_case("localhost")) {
            let private = match address {
                std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
                std::net::IpAddr::V6(ip) => ip.segments()[0] & 0xfe00 == 0xfc00,
            };
            if address.is_loopback() || address.is_unspecified() {
                blocked += 1;
            } else if !private {
                sent.push((name.to_owned(), address.to_string()));
            }
        }
    }
    (sent, blocked)
}

// ---- protection ---------------------------------------------------------------------------

/// A program that Windows' Security Center knows.
#[derive(Clone, Debug, PartialEq)]
pub struct Guard {
    pub name: String,
    pub on: bool,
    /// Its list of pests is up to date.
    pub fresh: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Safety {
    /// None where Windows has no Security Center, as on a server.
    pub antivirus: Option<Vec<Guard>>,
    /// The firewall of the network kinds in use: the name of the kind and whether it is on.
    pub firewall: Vec<(&'static str, bool)>,
    /// The firewall of another maker that does this work instead.
    pub other_firewall: Option<String>,
    /// Windows asks before a program gets the rights of an administrator.
    pub asks: Option<bool>,
    /// Only signed systems start.
    pub secure_boot: Option<bool>,
    /// The core only loads checked drivers, guarded by the processor.
    pub core_guard: Option<bool>,
    /// Drivers without a signature are let in, for tests.
    pub test_drivers: bool,
    /// The drive of Windows: 1 encrypted, 2 not, others on their way.
    pub encryption: Option<i32>,
    /// Others may take over the desktop over the network.
    pub remote_desktop: bool,
    /// The password of an account lies readable in the registry.
    pub open_password: bool,
    /// The proxy all web traffic goes through.
    pub proxy: Option<String>,
    /// When Windows Update last found nothing wrong with looking, and last installed something, unix seconds.
    pub looked: Option<f64>,
    pub updated: Option<f64>,
    /// When the last monthly update of Windows itself went in.
    pub monthly: Option<f64>,
    /// Windows waits for a restart to finish an update.
    pub restart: bool,
    /// Windows makes restore points.
    pub restore: Option<bool>,
    pub build: u32,
}

pub fn safety() -> Safety {
    let number = |path: &str, name: &str| Key::read(MACHINE, path).and_then(|key| key.number(name));
    let logon = Key::read(MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon");
    let automatic = logon.as_ref().and_then(|key| key.text("AutoAdminLogon")).is_some_and(|on| on.trim() == "1");
    let internet = Key::read(USER, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings");
    let proxy = internet.and_then(|key| {
        let script = key.text("AutoConfigURL").filter(|script| !script.trim().is_empty());
        let server = key.text("ProxyServer").filter(|server| key.number("ProxyEnable") == Some(1) && !server.trim().is_empty());
        script.or(server)
    });
    let (asked, updated, restart) = com::updates();
    let code = core_state();
    // the word of a company comes before the setting
    let no_desktop = number(r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services", "fDenyTSConnections").or_else(|| number(r"SYSTEM\CurrentControlSet\Control\Terminal Server", "fDenyTSConnections"));
    Safety {
        antivirus: com::guards(com::VIRUSES),
        firewall: com::firewall(),
        other_firewall: com::guards(com::DOORS).unwrap_or_default().into_iter().find(|guard| guard.on).map(|guard| guard.name),
        asks: number(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System", "EnableLUA").map(|on| on != 0),
        secure_boot: number(r"SYSTEM\CurrentControlSet\Control\SecureBoot\State", "UEFISecureBootEnabled").map(|on| on != 0),
        core_guard: code.map(|code| code & 0x400 != 0),
        test_drivers: code.is_some_and(|code| code & 0x2 != 0),
        encryption: com::encryption(),
        remote_desktop: no_desktop == Some(0),
        open_password: automatic && logon.is_some_and(|key| key.text("DefaultPassword").is_some_and(|password| !password.is_empty())),
        proxy,
        looked: asked,
        updated,
        monthly: monthly(),
        restart: restart || win::pending_reboot(),
        restore: number(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore", "RPSessionInterval").map(|on| on != 0),
        build: win::registry_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber").and_then(|text| text.trim().parse().ok()).unwrap_or(0),
    }
}

/// When the newest monthly update was installed. Every one of them is a package in Windows' own list.
fn monthly() -> Option<f64> {
    const PACKAGES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\Packages";
    /// Replaced by a newer one, installed, or there for good.
    const WENT_IN: [u32; 3] = [0x50, 0x70, 0x80];
    let of = |name: String| {
        let item = Key::read(MACHINE, &format!(r"{PACKAGES}\{name}"))?;
        let state = item.number("CurrentState")?;
        let time = u64::from(item.number("InstallTimeHigh")?) << 32 | u64::from(item.number("InstallTimeLow")?);
        // steps of 100 nanoseconds since the year 1601
        WENT_IN.contains(&state).then_some(time as f64 / 1e7 - 11_644_473_600.0)
    };
    let names = Key::read(MACHINE, PACKAGES)?.subkeys();
    names.into_iter().filter(|name| name.starts_with("Package_for_RollupFix") || name.contains("Hotpatch")).filter_map(of).reduce(f64::max)
}

/// How the core of Windows checks its drivers, a set of flags.
fn core_state() -> Option<u32> {
    #[repr(C)]
    struct Answer {
        length: u32,
        options: u32,
    }
    type Ask = unsafe extern "system" fn(u32, *mut Answer, u32, *mut u32) -> i32;
    const CODE_INTEGRITY: u32 = 103;
    let size = std::mem::size_of::<Answer>() as u32;
    let mut answer = Answer { length: size, options: 0 };
    let mut used = 0;
    // SAFETY: the function has this form since Windows NT; the room is as large as stated.
    let ask: Ask = unsafe { std::mem::transmute(super::kernel::function("NtQuerySystemInformation")?) };
    (unsafe { ask(CODE_INTEGRITY, &mut answer, size, &mut used) } >= 0).then_some(answer.options)
}

/// What Windows only tells through its objects.
mod com {
    use super::Guard;
    use windows::core::{w, PCWSTR};
    use windows::Win32::NetworkManagement::WindowsFirewall::{INetFwPolicy2, NetFwPolicy2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::SecurityCenter::{
        IWSCProductList, WSCProductList, WSC_SECURITY_PRODUCT_STATE_ON, WSC_SECURITY_PRODUCT_UP_TO_DATE, WSC_SECURITY_PROVIDER, WSC_SECURITY_PROVIDER_ANTIVIRUS, WSC_SECURITY_PROVIDER_FIREWALL,
    };
    use windows::Win32::System::UpdateAgent::{AutomaticUpdates, IAutomaticUpdates2, ISystemInformation, SystemInformation};
    use windows::Win32::UI::Shell::PropertiesSystem::{PSGetPropertyKeyFromName, PROPERTYKEY};
    use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};

    fn within<R>(work: impl FnOnce() -> windows::core::Result<R>) -> Option<R> {
        // SAFETY: COM is left again when this thread had none before.
        unsafe {
            let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let result = work().ok();
            if started {
                CoUninitialize();
            }
            result
        }
    }

    pub const VIRUSES: WSC_SECURITY_PROVIDER = WSC_SECURITY_PROVIDER_ANTIVIRUS;
    pub const DOORS: WSC_SECURITY_PROVIDER = WSC_SECURITY_PROVIDER_FIREWALL;

    pub fn guards(kind: WSC_SECURITY_PROVIDER) -> Option<Vec<Guard>> {
        // SAFETY: plain calls of COM.
        within(|| unsafe {
            let list: IWSCProductList = CoCreateInstance(&WSCProductList, None, CLSCTX_ALL)?;
            list.Initialize(kind)?;
            let mut found = Vec::new();
            for n in 0..list.Count()? {
                let guard = list.get_Item(n as u32)?;
                found.push(Guard {
                    name: guard.ProductName()?.to_string(),
                    on: guard.ProductState()? == WSC_SECURITY_PRODUCT_STATE_ON,
                    // a firewall has no list of pests
                    fresh: kind == DOORS || guard.SignatureStatus()? == WSC_SECURITY_PRODUCT_UP_TO_DATE,
                });
            }
            Ok(found)
        })
    }

    pub fn firewall() -> Vec<(&'static str, bool)> {
        // SAFETY: plain calls of COM.
        within(|| unsafe {
            let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_ALL)?;
            let current = policy.CurrentProfileTypes()?;
            let kinds = [(NET_FW_PROFILE2_DOMAIN, "company"), (NET_FW_PROFILE2_PRIVATE, "private"), (NET_FW_PROFILE2_PUBLIC, "public")];
            Ok(kinds.into_iter().filter(|(kind, _)| current & kind.0 != 0).filter_map(|(kind, name)| policy.get_FirewallEnabled(kind).ok().map(|on| (name, on.as_bool()))).collect())
        })
        .unwrap_or_default()
    }

    /// Days since the end of 1899 as unix seconds.
    fn unix(days: f64) -> f64 {
        (days - 25_569.0) * 86_400.0
    }

    /// When Windows Update looked and installed with success, and whether it waits for a restart.
    pub fn updates() -> (Option<f64>, Option<f64>, bool) {
        let day = |value: windows::core::VARIANT| f64::try_from(&value).ok().or_else(|| date_of(&value)).filter(|days| *days > 30_000.0).map(unix);
        // SAFETY: plain calls of COM.
        within(|| unsafe {
            let agent: IAutomaticUpdates2 = CoCreateInstance(&AutomaticUpdates, None, CLSCTX_ALL)?;
            let results = agent.Results()?;
            let restart = CoCreateInstance::<_, ISystemInformation>(&SystemInformation, None, CLSCTX_ALL).and_then(|system| system.RebootRequired()).is_ok_and(|yes| yes.as_bool());
            Ok((results.LastSearchSuccessDate().ok().and_then(day), results.LastInstallationSuccessDate().ok().and_then(day), restart))
        })
        .unwrap_or_default()
    }

    /// A date is kept as a number, but under a type of its own.
    fn date_of(value: &windows::core::VARIANT) -> Option<f64> {
        const VT_DATE: u16 = 7;
        // SAFETY: a VARIANT begins with its type, and the value lies at byte 8.
        unsafe {
            let raw = (value as *const windows::core::VARIANT).cast::<u8>();
            (raw.cast::<u16>().read_unaligned() == VT_DATE).then(|| raw.add(8).cast::<f64>().read_unaligned())
        }
    }

    /// What Explorer knows about the lock on the drive of Windows.
    pub fn encryption() -> Option<i32> {
        // SAFETY: plain calls of COM.
        within(|| unsafe {
            let mut key = PROPERTYKEY::default();
            PSGetPropertyKeyFromName(w!("System.Volume.BitLockerProtection"), &mut key)?;
            let drive = super::win::wide(&format!("{}\\", super::windows_folder().get(..2).unwrap_or("C:")));
            let item: IShellItem2 = SHCreateItemFromParsingName(PCWSTR(drive.as_ptr()), None)?;
            item.GetInt32(&key)
        })
    }
}

// ---- libraries ----------------------------------------------------------------------------

/// What a program file needs before it can start.
#[derive(Clone, Debug, PartialEq)]
pub struct Needs {
    pub wide: bool,
    pub libraries: Vec<String>,
}

/// The libraries a program names in its head, without starting it.
pub fn needs(path: &Path) -> Option<Needs> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut at = |offset: u64, length: usize| -> Option<Vec<u8>> {
        let mut bytes = vec![0; length];
        file.seek(SeekFrom::Start(offset)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    read_needs(&mut at)
}

fn read_needs(at: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>) -> Option<Needs> {
    let half = |bytes: &[u8], place: usize| bytes.get(place..place + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let word = |bytes: &[u8], place: usize| bytes.get(place..place + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let start = at(0, 64)?;
    if &start[..2] != b"MZ" {
        return None;
    }
    let head_at = u64::from(word(&start, 60)?);
    let head = at(head_at, 24)?;
    if &head[..4] != b"PE\0\0" {
        return None;
    }
    let (sections, optional_size) = (half(&head, 6)? as usize, half(&head, 20)? as usize);
    let optional = at(head_at + 24, optional_size.clamp(112, 512))?;
    let wide = match half(&optional, 0)? {
        0x20b => true,
        0x10b => false,
        _ => return None,
    };
    let table = word(&optional, if wide { 120 } else { 104 })?;
    if table == 0 {
        return Some(Needs { wide, libraries: Vec::new() });
    }
    let parts = at(head_at + 24 + optional_size as u64, sections.min(96) * 40)?;
    // where a place in memory lies in the file
    let in_file = |place: u32| {
        parts.chunks_exact(40).find_map(|part| {
            let (size, from, raw_size, raw) = (word(part, 8)?, word(part, 12)?, word(part, 16)?, word(part, 20)?);
            (place >= from && place < from + size.max(raw_size)).then(|| u64::from(raw) + u64::from(place - from))
        })
    };
    let mut libraries = Vec::new();
    for n in 0..400u32 {
        let row = at(in_file(table + n * 20)?, 20)?;
        let name = word(&row, 12)?;
        if name == 0 {
            break;
        }
        let from = in_file(name)?;
        // the name may stand at the very end of the file
        let text = (1..=4).rev().find_map(|quarters| at(from, quarters * 32))?;
        let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
        libraries.push(String::from_utf8_lossy(&text[..end]).into_owned());
    }
    Some(Needs { wide, libraries })
}

/// Finds libraries the way Windows does when a program starts.
pub struct Finder {
    windows: String,
    path: Vec<PathBuf>,
    known: HashMap<(bool, String), bool>,
}

impl Finder {
    pub fn new() -> Finder {
        let path = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
        Finder { windows: windows_folder(), path, known: HashMap::new() }
    }

    /// Whether a library is in the folders of Windows or in the search path.
    pub fn in_windows(&mut self, name: &str, wide: bool) -> bool {
        let lower = name.to_ascii_lowercase();
        if let Some(found) = self.known.get(&(wide, lower.clone())) {
            return *found;
        }
        let folder = if wide { "System32" } else { "SysWOW64" };
        let own = [format!(r"{}\{folder}\{lower}", self.windows), format!(r"{}\{lower}", self.windows)];
        let found = own.iter().any(|file| Path::new(file).is_file()) || self.path.iter().any(|folder| folder.join(&lower).is_file());
        self.known.insert((wide, lower), found);
        found
    }

    /// The libraries this program will not find. `more` is another folder Windows looks into for it.
    pub fn missing(&mut self, program: &Path, more: Option<&Path>) -> Vec<String> {
        /// Libraries that a description beside the program finds in a store of their own.
        const DESCRIBED: [&str; 13] = ["msvcr80", "msvcp80", "msvcm80", "mfc80", "atl80", "msvcr90", "msvcp90", "msvcm90", "mfc90", "atl90", "vcomp90", "comctl32", "gdiplus"];
        let (Some(needs), Some(folder)) = (needs(program), program.parent()) else { return Vec::new() };
        let mut missing = Vec::new();
        for name in needs.libraries {
            let lower = name.to_ascii_lowercase();
            // the first two are names that stand for a part of Windows, not files
            let is_known = lower.starts_with("api-ms-") || lower.starts_with("ext-ms-") || DESCRIBED.iter().any(|start| lower.starts_with(start));
            let is_near = |place: &Path| place.join(&name).is_file();
            if is_known || is_near(folder) || more.is_some_and(is_near) || self.in_windows(&name, needs.wide) {
                continue;
            }
            // browsers keep it in a folder named after their version
            let below = std::fs::read_dir(folder).into_iter().flatten().flatten().take(400).map(|entry| entry.path());
            if !below.filter(|path| path.is_dir()).any(|path| is_near(&path)) {
                missing.push(name);
            }
        }
        missing
    }
}

/// The program files behind the entries of the start menu and the names Windows knows, each with the
/// other folder it may take libraries from.
pub fn programs() -> Vec<(PathBuf, Option<PathBuf>)> {
    const MOST: usize = 600;
    let mut found: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |file: PathBuf, more: Option<PathBuf>| {
        // apps of the Store share libraries in packages of their own
        let of_the_store = file.to_string_lossy().to_ascii_lowercase().contains(r"\windowsapps\");
        let is_program = !of_the_store && file.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("exe")) && file.is_file();
        if is_program && found.len() < MOST && seen.insert(file.to_string_lossy().to_lowercase()) {
            found.push((file, more));
        }
    };
    for root in [USER, MACHINE] {
        for name in Key::read(root, APP_PATHS).map(|key| key.subkeys()).unwrap_or_default() {
            let Some(key) = Key::read(root, &format!(r"{APP_PATHS}\{name}")) else { continue };
            let Some(file) = key.text("") else { continue };
            let more = key.text("Path").map(|path| PathBuf::from(expand(path.split(';').next().unwrap_or_default()).trim_matches('"')));
            add(PathBuf::from(expand(&file).trim_matches('"')), more);
        }
    }
    let menus = [("APPDATA", r"Microsoft\Windows\Start Menu\Programs"), ("ProgramData", r"Microsoft\Windows\Start Menu\Programs")];
    for (root, tail) in menus {
        let Some(root) = std::env::var_os(root) else { continue };
        let mut folders = vec![(PathBuf::from(root).join(tail), 5)];
        while let Some((folder, depth)) = folders.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth > 0 {
                        folders.push((path, depth - 1));
                    }
                } else if path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("lnk")) {
                    if let Some(link) = startup::link_target(&path) {
                        add(PathBuf::from(link.target), (!link.folder.is_empty()).then(|| PathBuf::from(link.folder)));
                    }
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_names_its_libraries() {
        let own = needs(&std::env::current_exe().unwrap()).unwrap();
        assert_eq!(own.wide, cfg!(target_pointer_width = "64"));
        assert!(own.libraries.iter().any(|name| name.eq_ignore_ascii_case("kernel32.dll")), "{:?}", own.libraries);
        assert!(needs(Path::new(r"C:\Windows\win.ini")).is_none());
        assert!(Finder::new().missing(&std::env::current_exe().unwrap(), None).is_empty());
    }

    #[test]
    fn a_missing_library_is_noticed() {
        // the smallest head that names one library: "gone-for-good.dll"
        let mut file = vec![0u8; 1024];
        file[..2].copy_from_slice(b"MZ");
        file[60] = 64;
        file[64..68].copy_from_slice(b"PE\0\0");
        file[70] = 1; // one section
        file[84..86].copy_from_slice(&240u16.to_le_bytes());
        file[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        file[88 + 120..88 + 124].copy_from_slice(&0x1000u32.to_le_bytes());
        let section = 88 + 240;
        for (place, value) in [(8, 0x200u32), (12, 0x1000), (16, 0x200), (20, 0x200)] {
            file[section + place..section + place + 4].copy_from_slice(&value.to_le_bytes());
        }
        file[0x200 + 12..0x200 + 16].copy_from_slice(&0x1100u32.to_le_bytes());
        file[0x300..0x300 + 17].copy_from_slice(b"gone-for-good.dll");
        let folder = std::env::temp_dir().join(format!("pulse-needs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("test.exe");
        std::fs::write(&program, &file).unwrap();
        assert_eq!(needs(&program), Some(Needs { wide: true, libraries: vec!["gone-for-good.dll".to_owned()] }));
        assert_eq!(Finder::new().missing(&program, None), ["gone-for-good.dll"]);
        std::fs::write(folder.join("gone-for-good.dll"), b"x").unwrap();
        assert!(Finder::new().missing(&program, None).is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_a_full_way_can_be_gone() {
        assert!(is_gone(r"C:\there is\no such\file.exe") && is_gone("\"C:\\no such folder\""));
        assert!(!is_gone("cmd.exe") && !is_gone("") && !is_gone(r"\\server\share\x.exe") && !is_gone(&windows_folder()));
    }

    #[test]
    fn services_name_their_files_in_many_ways() {
        let windows = windows_folder();
        assert_eq!(service_file(r"\SystemRoot\System32\drivers\disk.sys"), format!(r"{windows}\System32\drivers\disk.sys"));
        assert_eq!(service_file(r"System32\drivers\disk.sys"), format!(r"{windows}\System32\drivers\disk.sys"));
        assert_eq!(service_file(r"\??\C:\gone\x.sys"), r"C:\gone\x.sys");
        assert_eq!(service_file(r"%SystemRoot%\system32\svchost.exe -k netsvcs -p").to_lowercase(), format!(r"{windows}\system32\svchost.exe").to_lowercase());
        assert_eq!(service_file("\"C:\\gone for good\\x y.exe\" --service"), r"C:\gone for good\x y.exe");
    }

    #[test]
    fn a_file_belongs_to_the_innermost_program() {
        let installed = [("Suite", r"C:\Program Files\Suite"), ("Part of it", r"C:\Program Files\Suite\Part"), ("Nonsense", r"C:\Program Files")].map(|(name, folder)| (name.to_owned(), folder.to_owned()));
        assert_eq!(owner(&installed, r"c:\program files\suite\part\bin\x.exe"), Some("Part of it"));
        assert_eq!(owner(&installed, r"C:\Program Files\Suite\x.exe"), Some("Suite"));
        assert_eq!(owner(&installed, r"C:\Program Files\Suite 2\x.exe"), None);
        assert_eq!(owner(&installed, ""), None);
    }

    #[test]
    fn hosts_are_sorted() {
        let (sent, blocked) = parse_hosts("# comment\n127.0.0.1 localhost\n0.0.0.0 ads.example tracker.example # two\n192.168.1.5 nas\n109.1.2.3 bank.example\n\nnonsense line\n");
        assert_eq!(sent, [("bank.example".to_owned(), "109.1.2.3".to_owned())]);
        assert_eq!(blocked, 2);
    }

    #[test]
    fn tasks_name_their_programs() {
        assert_eq!(tasks::commands("<Actions><Exec><Command>\"C:\\a &amp; b\\c.exe\"</Command><Arguments>x</Arguments></Exec></Actions>"), ["\"C:\\a & b\\c.exe\""]);
        assert!(tasks::commands("<Actions><ComHandler/></Actions>").is_empty());
    }

    /// Whatever this PC says, it is said without a fault, and nothing that is there counts as dead.
    #[test]
    fn this_pc_answers() {
        let entries = dead_entries();
        assert!(entries.iter().all(|entry| !entry.name.is_empty() && is_gone(&entry.gone)), "{entries:?}");
        let safety = safety();
        assert!(safety.build > 10_000);
        assert!(wrong_kinds().is_empty(), "{:?}", wrong_kinds());
        println!("{entries:#?}\n{safety:#?}\n{:?}\n{:?}\n{:?}\n{} installed", locks(), stand_ins(), uninvited(), installed().len());
        let mut finder = Finder::new();
        let programs = programs();
        for (program, more) in &programs {
            let missing = finder.missing(program, more.as_deref());
            if !missing.is_empty() {
                println!("{} misses {missing:?}", program.display());
            }
        }
        println!("{} programs", programs.len());
    }
}
