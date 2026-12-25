//! Programs that start with the desktop: the `.desktop` files of the autostart folders. A file of the
//! user with the same name covers one of the system, which is also how one is switched off.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::read;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    User,
    Machine,
    StoreApp,
}

impl Place {
    pub fn label(self) -> &'static str {
        match self {
            Place::User => "~/.config/autostart",
            Place::Machine => "/etc/xdg/autostart",
            Place::StoreApp => "store app",
        }
    }

    /// A copy in the folder of the user is enough.
    pub fn needs_admin(self) -> bool {
        false
    }

    pub fn key(self) -> &'static str {
        match self {
            Place::User => "user",
            Place::Machine => "machine",
            Place::StoreApp => "app",
        }
    }

    pub fn from_key(key: &str) -> Option<Place> {
        [Place::User, Place::Machine].into_iter().find(|p| p.key() == key)
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub place: Place,
    /// Name of the file.
    pub key: String,
    pub name: String,
    pub publisher: String,
    pub command: String,
    pub path: String,
    pub on: bool,
    pub missing: bool,
    pub locked: bool,
}

impl Item {
    pub fn is_program(&self, image: &str) -> bool {
        !self.path.is_empty() && !image.is_empty() && self.path == image
    }
}

fn own_folder() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    config.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")).join("autostart")
}

fn system_folders() -> Vec<PathBuf> {
    let folders = std::env::var("XDG_CONFIG_DIRS").unwrap_or_default();
    let folders: Vec<PathBuf> = folders.split(':').filter(|f| f.starts_with('/')).map(|f| Path::new(f).join("autostart")).collect();
    if folders.is_empty() {
        vec![PathBuf::from("/etc/xdg/autostart")]
    } else {
        folders
    }
}

/// The value of a key in the first group of a `.desktop` file.
fn value(text: &str, key: &str) -> Option<String> {
    let group = text.split_once("[Desktop Entry]")?.1;
    let group = group.split("\n[").next()?;
    group.lines().find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('=')).map(|v| v.trim().to_owned())
}

/// The program file of a command line.
fn program(command: &str) -> String {
    let mut words = command.split_whitespace().map(|w| w.trim_matches('"'));
    let mut word = words.next().unwrap_or_default();
    while word == "env" || word.contains('=') {
        word = words.next().unwrap_or_default();
    }
    if word.starts_with('/') {
        return std::fs::canonicalize(word).map(|p| p.display().to_string()).unwrap_or_else(|_| word.to_owned());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).map(|folder| folder.join(word)).find(|file| file.is_file());
    found.map(|file| std::fs::canonicalize(&file).unwrap_or(file).display().to_string()).unwrap_or_default()
}

fn is_on(text: &str) -> bool {
    value(text, "Hidden").as_deref() != Some("true") && value(text, "X-GNOME-Autostart-enabled").as_deref() != Some("false")
}

/// Whether this entry is meant for the desktop that runs.
fn meant_for_us(text: &str) -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let ours = |list: String| list.split(';').any(|name| !name.is_empty() && desktop.split(':').any(|d| d == name));
    value(text, "OnlyShowIn").is_none_or(ours) && !value(text, "NotShowIn").is_some_and(ours)
}

pub fn list() -> Vec<Item> {
    #[cfg(feature = "samples")]
    if crate::sources::demo::on() {
        return Vec::new();
    }
    let mut items: BTreeMap<String, Item> = BTreeMap::new();
    let folders = system_folders().into_iter().map(|f| (Place::Machine, f)).chain([(Place::User, own_folder())]);
    for (place, folder) in folders {
        for key in super::names(&folder).into_iter().filter(|name| name.ends_with(".desktop")) {
            let Some(text) = read(folder.join(&key)).filter(|text| meant_for_us(text)) else { continue };
            let command = value(&text, "Exec").unwrap_or_default();
            // a file that only switches one of the system off has nothing else in it
            if command.is_empty() {
                if let Some(covered) = items.get_mut(&key) {
                    covered.on = covered.on && is_on(&text);
                }
                continue;
            }
            let path = program(&command);
            let place = if items.contains_key(&key) { Place::Machine } else { place };
            let missing = path.is_empty();
            let name = value(&text, "Name").unwrap_or_else(|| key.trim_end_matches(".desktop").to_owned());
            items.insert(key.clone(), Item { place, key, name, publisher: String::new(), command, path, on: is_on(&text), missing, locked: false });
        }
    }
    let mut items: Vec<Item> = items.into_values().collect();
    items.sort_by(|a, b| b.on.cmp(&a.on).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    items
}

fn put(text: &str, key: &str, new: Option<&str>) -> String {
    let mut lines: Vec<String> = text.lines().filter(|line| line.split('=').next().map(str::trim) != Some(key)).map(str::to_owned).collect();
    if let Some(new) = new {
        let at = lines.iter().position(|line| line.trim() == "[Desktop Entry]").map_or(0, |i| i + 1);
        lines.insert(at, format!("{key}={new}"));
    }
    lines.join("\n") + "\n"
}

pub fn set(_place: Place, key: &str, on: bool) -> Result<(), String> {
    if key.contains('/') || !key.ends_with(".desktop") {
        return Err("There is no such entry.".to_owned());
    }
    let own = own_folder().join(key);
    let text = read(&own).or_else(|| system_folders().iter().find_map(|folder| read(folder.join(key)))).ok_or("The entry is gone.")?;
    let text = put(&text, "Hidden", (!on).then_some("true"));
    let text = put(&text, "X-GNOME-Autostart-enabled", Some(if on { "true" } else { "false" }));
    std::fs::create_dir_all(own_folder()).and_then(|()| std::fs::write(own, text)).map_err(|e| e.to_string())
}

const OWN: &str = "pulse-system-monitor.desktop";

/// The package manager knows the version.
pub fn note_version() {}

pub fn own_start() -> bool {
    read(own_folder().join(OWN)).is_some_and(|text| is_on(&text))
}

pub fn set_own_start(on: bool) -> Result<(), String> {
    let file = own_folder().join(OWN);
    if !on {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let text = format!("[Desktop Entry]\nType=Application\nName=Pulse\nComment=System monitor\nExec=\"{}\"\nTerminal=false\n", exe.display());
    std::fs::create_dir_all(own_folder()).and_then(|()| std::fs::write(file, text)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_files_are_read_and_switched() {
        let text = "[Desktop Entry]\nName=Chat\nExec=env A=b /usr/bin/true --quiet\nX-GNOME-Autostart-enabled=true\n\n[Desktop Action new]\nName=New\n";
        assert_eq!(value(text, "Name").as_deref(), Some("Chat"));
        assert!(is_on(text) && program(&value(text, "Exec").unwrap()).ends_with("true"));
        let off = put(text, "Hidden", Some("true"));
        assert!(!is_on(&off) && off.contains("Exec=env A=b"));
        assert_eq!(value(&off, "Name").as_deref(), Some("Chat"));
        assert!(is_on(&put(&off, "Hidden", None)));
        assert!(set(Place::User, "../evil.desktop", true).is_err());
    }
}
