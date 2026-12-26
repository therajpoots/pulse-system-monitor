//! What starts with Windows: the registry lists, the two startup folders and the tasks of store
//! apps, together with the switch Task Manager uses for them. Everything is read when the list is
//! opened, nothing is watched.

use std::path::{Path, PathBuf};

use super::proc::file_version_text;
use super::package;
use super::reg::{Key, Value, MACHINE, USER};
use super::win::wide;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    User,
    Machine,
    Machine32,
    UserFolder,
    CommonFolder,
    StoreApp,
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const STORE_TASKS: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
const STORE_PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

impl Place {
    /// Where the entry is written, in words.
    pub fn label(self) -> &'static str {
        match self {
            Place::User => "registry, this user",
            Place::Machine => "registry, all users",
            Place::Machine32 => "registry, all users (32 bit)",
            Place::UserFolder => "startup folder",
            Place::CommonFolder => "startup folder, all users",
            Place::StoreApp => "store app",
        }
    }

    /// Entries for all users can only be switched with administrator rights.
    pub fn needs_admin(self) -> bool {
        matches!(self, Place::Machine | Place::Machine32 | Place::CommonFolder)
    }

    pub fn key(self) -> &'static str {
        match self {
            Place::User => "user",
            Place::Machine => "machine",
            Place::Machine32 => "machine32",
            Place::UserFolder => "folder",
            Place::CommonFolder => "commonfolder",
            Place::StoreApp => "app",
        }
    }

    pub fn from_key(key: &str) -> Option<Place> {
        [Place::User, Place::Machine, Place::Machine32, Place::UserFolder, Place::CommonFolder, Place::StoreApp].into_iter().find(|p| p.key() == key)
    }

    /// The registry key with the on / off marks of this list.
    fn marks(self) -> (super::reg::Root, String) {
        let list = match self {
            Place::User | Place::Machine => "Run",
            Place::Machine32 => "Run32",
            _ => "StartupFolder",
        };
        (if self.needs_admin() { MACHINE } else { USER }, format!(r"{APPROVED}\{list}"))
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub place: Place,
    /// Value name, file name, or `package\\task` of a store app.
    pub key: String,
    pub name: String,
    pub publisher: String,
    pub command: String,
    /// The program file; for a store app the folder it is installed in.
    pub path: String,
    pub on: bool,
    /// The program does not exist any more.
    pub missing: bool,
    /// Set by a company policy: the switch has no effect.
    pub locked: bool,
}

impl Item {
    /// Whether a running program belongs to this entry.
    pub fn is_program(&self, image: &str) -> bool {
        if self.path.is_empty() || image.is_empty() {
            return false;
        }
        let inside = |folder: &str| image.len() > folder.len() && image.is_char_boundary(folder.len()) && image[..folder.len()].eq_ignore_ascii_case(folder);
        if self.place == Place::StoreApp {
            return inside(&self.path);
        }
        // "update.exe" only starts the program that lies in a folder next to it (Discord, Slack, Teams)
        match self.path.rsplit_once('\\') {
            Some((folder, file)) if file.eq_ignore_ascii_case("update.exe") => inside(&format!(r"{folder}\")),
            _ => image.eq_ignore_ascii_case(&self.path),
        }
    }
}

/// Every entry, programs that are on first, by name.
pub fn list() -> Vec<Item> {
    #[cfg(feature = "samples")]
    if super::demo::on() {
        let entries = [("Discord", "Discord Inc.", true), ("Steam", "Valve Corporation", true), ("OneDrive", "Microsoft Corporation", true), ("Spotify", "Spotify AB", false), ("Slack", "Slack Technologies", false), ("OBS Studio", "OBS Project", false)];
        let item = |(name, publisher, on): (&str, &str, bool)| Item {
            place: Place::User,
            key: name.to_owned(),
            name: name.to_owned(),
            publisher: publisher.to_owned(),
            command: format!(r"C:\Program Files\{name}\{name}.exe"),
            path: format!(r"C:\Program Files\{name}\{name}.exe"),
            on,
            missing: false,
            locked: false,
        };
        return entries.map(item).to_vec();
    }
    let mut items = Vec::new();
    for (place, root, path) in [(Place::User, USER, RUN), (Place::Machine, MACHINE, RUN), (Place::Machine32, MACHINE, RUN32)] {
        let Some(key) = Key::read(root, path) else { continue };
        let marks = marks_of(place);
        for (name, value) in key.values() {
            let Some(command) = value.text().map(str::trim).filter(|c| !c.is_empty()) else { continue };
            if name.is_empty() {
                continue;
            }
            let program = program_of(command);
            items.push(describe(place, name.clone(), command.to_owned(), program, is_on(&marks, &name)));
        }
    }
    for (place, folder) in folders() {
        let marks = marks_of(place);
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if file.eq_ignore_ascii_case("desktop.ini") || entry.path().is_dir() {
                continue;
            }
            let full = entry.path();
            let link = if file.to_ascii_lowercase().ends_with(".lnk") { link_target(&full).unwrap_or_default() } else { Link { target: full.display().to_string(), ..Link::default() } };
            let (program, arguments) = (link.target, link.arguments);
            let command = if program.is_empty() { full.display().to_string() } else { format!("{program} {arguments}").trim().to_owned() };
            items.push(describe(place, file.clone(), command, program, is_on(&marks, &file)));
        }
    }
    items.extend(store_apps());
    // an app with several tasks: the task tells them apart
    let names: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
    for (index, item) in items.iter_mut().enumerate() {
        let twin = names.iter().enumerate().any(|(other, name)| other != index && *name == item.name);
        if let (true, Place::StoreApp, Some((_, task))) = (twin, item.place, item.key.rsplit_once('\\')) {
            let task = task.trim_end_matches("Id").trim_end_matches("StartupTask").trim_end_matches("Startup").trim_end_matches("Task");
            if !task.is_empty() {
                item.name = format!("{} ({})", spaced(task), item.name);
            }
        }
    }
    items.sort_by_key(|i| (!i.on, i.name.to_lowercase()));
    items
}

fn marks_of(place: Place) -> Vec<(String, Value)> {
    let (root, path) = place.marks();
    Key::read(root, &path).map(|k| k.values()).unwrap_or_default()
}

/// Windows marks an entry that is switched off with an odd first byte; no mark means on.
fn is_on(marks: &[(String, Value)], name: &str) -> bool {
    match marks.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        Some((_, Value::Bytes(bytes))) => bytes.first().map_or(true, |b| b & 1 == 0),
        _ => true,
    }
}

fn describe(place: Place, key: String, command: String, program: String, on: bool) -> Item {
    let plain = key.trim_end_matches(".lnk").to_owned();
    let description = file_version_text(&program, "FileDescription").unwrap_or_default();
    // the name of a helper (update.exe, rundll32.exe) says nothing about what it starts
    let file = Path::new(&program).file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let helper = matches!(file.as_str(), "rundll32" | "cmd" | "powershell" | "pwsh" | "wscript" | "cscript" | "update" | "conhost" | "explorer" | "python" | "pythonw" | "node" | "java" | "javaw" | "msiexec");
    let name = if helper || description.len() < 2 || description.eq_ignore_ascii_case("updater") { plain } else { description };
    let missing = !program.is_empty() && !Path::new(&program).exists();
    Item { place, key, name, publisher: file_version_text(&program, "CompanyName").unwrap_or_default(), command, path: program, on, missing, locked: false }
}

/// The program file in a command line, with or without quotes.
pub fn program_of(command: &str) -> String {
    let command = expand(command.trim());
    let program = if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").to_owned()
    } else {
        let lower = command.to_ascii_lowercase();
        let end = [".exe", ".com", ".bat", ".cmd", ".vbs"]
            .iter()
            .filter_map(|ext| lower.find(ext).map(|at| at + ext.len()))
            .filter(|end| command[*end..].chars().next().map_or(true, |c| c.is_whitespace() || c == ','))
            .min();
        match end {
            Some(end) => command[..end].to_owned(),
            None => command.split_whitespace().next().unwrap_or("").to_owned(),
        }
    };
    if program.is_empty() || program.contains('\\') {
        return program;
    }
    // a bare name such as rundll32.exe is looked up in the Windows folder
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    [format!(r"{system}\System32\{program}"), format!(r"{system}\{program}")].into_iter().find(|p| Path::new(p).exists()).unwrap_or(program)
}

/// `%NAME%` replaced by what it stands for.
pub fn expand(text: &str) -> String {
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    let source = wide(text);
    let mut out = vec![0u16; 4096];
    let len = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), out.as_mut_ptr(), out.len() as u32) } as usize;
    if len == 0 || len > out.len() {
        return text.to_owned();
    }
    String::from_utf16_lossy(&out[..len - 1])
}

fn folders() -> Vec<(Place, PathBuf)> {
    let tail = r"Microsoft\Windows\Start Menu\Programs\Startup";
    let mut out = Vec::new();
    if let Some(root) = std::env::var_os("APPDATA") {
        out.push((Place::UserFolder, PathBuf::from(root).join(tail)));
    }
    if let Some(root) = std::env::var_os("ProgramData") {
        out.push((Place::CommonFolder, PathBuf::from(root).join(tail)));
    }
    out
}

/// What a shortcut starts.
#[derive(Clone, Debug, Default)]
pub struct Link {
    pub target: String,
    pub arguments: String,
    /// The folder the program begins in.
    pub folder: String,
}

pub fn link_target(path: &Path) -> Option<Link> {
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let file = wide(&path.display().to_string());
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let read = || -> windows::core::Result<Link> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.cast::<IPersistFile>()?.Load(PCWSTR(file.as_ptr()), STGM_READ)?;
            let mut target = [0u16; 1024];
            link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
            let mut arguments = [0u16; 1024];
            link.GetArguments(&mut arguments)?;
            let mut folder = [0u16; 1024];
            let _ = link.GetWorkingDirectory(&mut folder);
            let text = |units: &[u16]| String::from_utf16_lossy(&units[..units.iter().position(|c| *c == 0).unwrap_or(units.len())]);
            Ok(Link { target: expand(&text(&target)), arguments: text(&arguments), folder: expand(&text(&folder)) })
        };
        let result = read().ok();
        if started {
            CoUninitialize();
        }
        result
    }
}

/// Store apps keep one key per startup task with its state.
fn store_apps() -> Vec<Item> {
    let Some(root) = Key::read(USER, STORE_TASKS) else { return Vec::new() };
    let mut out = Vec::new();
    let mut packages: Option<Vec<String>> = None;
    for family in root.subkeys() {
        let Some(package) = Key::read(USER, &format!(r"{STORE_TASKS}\{family}")) else { continue };
        for task in package.subkeys() {
            let key = format!(r"{family}\{task}");
            let Some(state) = Key::read(USER, &format!(r"{STORE_TASKS}\{key}")).and_then(|k| k.number("State")) else { continue };
            let packages = packages.get_or_insert_with(|| Key::read(USER, STORE_PACKAGES).map(|k| k.subkeys()).unwrap_or_default());
            let (short, hash) = family.rsplit_once('_').unwrap_or((family.as_str(), ""));
            // the main package has an empty resource part ("__"), language and scale packs do not
            let matches = |p: &&String| p.starts_with(&format!("{short}_")) && p.ends_with(&format!("_{hash}"));
            let full = packages.iter().filter(matches).find(|p| p.contains("__")).or_else(|| packages.iter().find(matches));
            let info = full.and_then(|p| Key::read(USER, &format!(r"{STORE_PACKAGES}\{p}")));
            // a package that was removed leaves its state behind
            let Some(info) = info else { continue };
            let title = info.text("DisplayName").map(|n| resource_text(&n)).filter(|n| !n.is_empty() && !n.starts_with('@') && !n.starts_with("ms-resource"));
            let folder = info.text("PackageRootFolder").unwrap_or_default();
            out.push(Item {
                place: Place::StoreApp,
                key,
                name: title.unwrap_or_else(|| spaced(short.rsplit('.').next().unwrap_or(short))).trim_end_matches(" Startup Id").to_owned(),
                publisher: short.split('.').next().filter(|p| *p != short && !p.chars().any(|c| c.is_ascii_digit())).unwrap_or("").to_owned(),
                command: format!("startup task \u{201c}{task}\u{201d} of {family}"),
                missing: !folder.is_empty() && !Path::new(&folder).exists(),
                path: folder,
                on: matches!(state, 2 | 4),
                locked: matches!(state, 3 | 4),
            });
        }
    }
    out
}

/// `WindowsTerminal` as `Windows Terminal`.
fn spaced(name: &str) -> String {
    let mut out = String::new();
    let mut last = ' ';
    for c in name.chars() {
        if c.is_uppercase() && last.is_lowercase() {
            out.push(' ');
        }
        out.push(c);
        last = c;
    }
    out
}

/// Text that is written as a pointer into the resources of a package (`@{...}`).
fn resource_text(text: &str) -> String {
    use windows_sys::Win32::UI::Shell::SHLoadIndirectString;
    if !text.starts_with('@') {
        return text.to_owned();
    }
    let source = wide(text);
    let mut out = [0u16; 512];
    if unsafe { SHLoadIndirectString(source.as_ptr(), out.as_mut_ptr(), out.len() as u32, std::ptr::null_mut()) } != 0 {
        return String::new();
    }
    String::from_utf16_lossy(&out[..out.iter().position(|c| *c == 0).unwrap_or(0)])
}

/// Switches an entry the way Task Manager does: it stays in its list and is only marked, so it can
/// be switched on again at any time. Entries for all users need administrator rights.
pub fn set(place: Place, key: &str, on: bool) -> Result<(), String> {
    if place == Place::StoreApp {
        let path = format!(r"{STORE_TASKS}\{key}");
        if Key::read(USER, &path).and_then(|k| k.number("State")).is_none() {
            return Err("this app has no startup task any more".to_owned());
        }
        return Key::write(USER, &path)?.set("State", &Value::Number(if on { 2 } else { 1 }));
    }
    let (root, path) = place.marks();
    Key::write(root, &path)?.set(key, &Value::Bytes(mark(on).to_vec()))
}

/// Twelve bytes: 2 = on, 3 = off with the time it was switched off.
fn mark(on: bool) -> [u8; 12] {
    let mut bytes = [0u8; 12];
    bytes[0] = if on { 2 } else { 3 };
    if !on {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() / 100).unwrap_or(0) as u64;
        bytes[4..].copy_from_slice(&(now + 116_444_736_000_000_000).to_le_bytes());
    }
    bytes
}

const OWN: &str = "Pulse";

/// Whether this copy of Pulse starts with Windows.
pub fn own_start() -> bool {
    if package::packaged() {
        return package::starts_with_windows();
    }
    let Some(command) = Key::read(USER, RUN).and_then(|k| k.text(OWN)) else { return false };
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    program_of(&command).eq_ignore_ascii_case(&exe) && is_on(&marks_of(Place::User), OWN)
}

/// The list of installed programs shows the version that the installer brought; after an update from
/// within Pulse it is corrected here.
pub fn note_version() {
    const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{7D0E3C0B-5A5F-4C39-9C0E-7B8F1D2A6E41}_is1";
    let version = env!("CARGO_PKG_VERSION");
    if !crate::settings::installed() || !Key::read(USER, ENTRY).and_then(|key| key.text("DisplayVersion")).is_some_and(|known| known != version) {
        return;
    }
    if let Ok(key) = Key::write(USER, ENTRY) {
        let _ = key.set("DisplayVersion", &Value::Text(version.to_owned()));
        let _ = key.set("DisplayName", &Value::Text(format!("Pulse {version}")));
    }
}

/// Pulse starts next to the clock, without a window and without administrator rights.
pub fn set_own_start(on: bool) -> Result<(), String> {
    if package::packaged() {
        return package::start_with_windows(on);
    }
    let run = Key::write(USER, RUN)?;
    let marks = Key::write(USER, &format!(r"{APPROVED}\Run"));
    if !on {
        if let Ok(marks) = marks {
            let _ = marks.remove(OWN);
        }
        return run.remove(OWN);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    run.set(OWN, &Value::Text(format!("\"{}\" --tray", exe.display())))?;
    // a mark left by Task Manager would keep it off
    marks.map_or(Ok(()), |marks| marks.set(OWN, &Value::Bytes(mark(true).to_vec())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program() {
        assert_eq!(program_of(r#""C:\Program Files\A b\c.exe" --tray"#), r"C:\Program Files\A b\c.exe");
        assert_eq!(program_of(r"C:\Program Files\A b\c.exe -s"), r"C:\Program Files\A b\c.exe");
        assert_eq!(program_of(r"C:\Tools\my.exe.folder\run.exe /x"), r"C:\Tools\my.exe.folder\run.exe");
        assert!(program_of(r"rundll32.exe something.dll,Start").to_ascii_lowercase().ends_with(r"system32\rundll32.exe"));
        assert!(program_of(r"%windir%\system32\SecurityHealthSystray.exe").to_ascii_lowercase().starts_with("c:"));
        assert_eq!(program_of(""), "");
        assert_eq!(spaced("WindowsTerminal"), "Windows Terminal");
    }

    #[test]
    fn marks_like_task_manager() {
        assert_eq!(mark(true), [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let off = mark(false);
        assert_eq!(off[0], 3);
        assert!(off[4..].iter().any(|b| *b != 0));
        let marks = vec![("One".to_owned(), Value::Bytes(off.to_vec())), ("Two".to_owned(), Value::Bytes(vec![6, 0, 0, 0]))];
        assert!(!is_on(&marks, "one"));
        assert!(is_on(&marks, "Two"));
        assert!(is_on(&marks, "Three"));
    }

    #[test]
    fn lists_this_pc() {
        for item in list() {
            println!("{:<5} {:<14} {:<38} {:<30} {}{}", item.on, item.place.key(), item.name, item.publisher, item.path, if item.missing { "  MISSING" } else { "" });
            assert!(!item.name.is_empty() && !item.key.is_empty());
        }
    }
}
