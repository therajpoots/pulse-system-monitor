//! The picture of a program: its file has none here, but the entry that brings it into the menu of the
//! desktop names one, and the themes keep it as a file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use egui::Color32;

use super::names;

/// Folders with menus and pictures: those of the user, of the system, of flatpaks and of snaps.
fn shares() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut out = vec![home.join(".local/share"), PathBuf::from("/usr/share"), PathBuf::from("/usr/local/share")];
    out.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    out.push(home.join(".local/share/flatpak/exports/share"));
    out
}

/// Name of the program file and of its picture in an entry of the menu.
fn read_entry(text: &str) -> Option<(String, String)> {
    let value = |key: &str| text.lines().find_map(|line| line.strip_prefix(key)).map(str::trim);
    let line = value("Exec=")?;
    let words = line.split_whitespace().map(|word| word.trim_matches('"'));
    // "env NAME=value program": the first word that is neither
    let program = words.filter(|word| !word.contains('=') && !word.starts_with('-')).find(|word| !word.ends_with("/env") && *word != "env")?;
    let program = program.rsplit('/').next()?.to_owned();
    Some((program, value("Icon=")?.to_owned()))
}

/// Which picture belongs to which program, read once.
fn entries() -> &'static HashMap<String, String> {
    static ENTRIES: OnceLock<HashMap<String, String>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let mut out = HashMap::new();
        for folder in shares().iter().map(|share| share.join("applications")).chain([PathBuf::from("/var/lib/snapd/desktop/applications")]) {
            for name in names(&folder).iter().filter(|name| name.ends_with(".desktop")) {
                let text = std::fs::read_to_string(folder.join(name)).unwrap_or_default();
                if let Some((program, icon)) = read_entry(&text) {
                    out.entry(program).or_insert(icon);
                }
            }
        }
        out
    })
}

/// The file of a picture that is at least as large as wanted, in the theme every desktop falls back to.
fn file_of(icon: &str) -> Option<PathBuf> {
    if icon.starts_with('/') {
        return Some(PathBuf::from(icon)).filter(|path| path.extension().is_some_and(|e| e == "png") && path.exists());
    }
    let sizes = ["48x48", "64x64", "96x96", "128x128", "256x256", "512x512", "32x32"];
    let in_theme = |share: &PathBuf| sizes.iter().map(|size| share.join("icons/hicolor").join(size).join("apps").join(format!("{icon}.png"))).find(|path| path.exists());
    let plain = || Some(Path::new("/usr/share/pixmaps").join(format!("{icon}.png"))).filter(|path| path.exists());
    shares().iter().find_map(in_theme).or_else(plain)
}

/// The picture of a program file as `side` x `side` pixels.
pub fn extract(path: &str, side: usize) -> Option<Vec<Color32>> {
    let program = path.rsplit('/').next().filter(|name| !name.is_empty())?;
    // "firefox-bin" and "chrome" belong to "firefox" and "google-chrome"
    let short = program.trim_end_matches("-bin").trim_end_matches(".bin");
    let folder = Path::new(path).parent()?.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let icon = [program, short, folder.as_str()].into_iter().find_map(|name| entries().get(name));
    let file = icon.and_then(|icon| file_of(icon)).or_else(|| file_of(short))?;
    let picture = image::open(file).ok()?;
    let picture = image::imageops::resize(&picture.to_rgba8(), side as u32, side as u32, image::imageops::FilterType::Triangle);
    Some(picture.pixels().map(|p| Color32::from_rgba_unmultiplied(p.0[0], p.0[1], p.0[2], p.0[3])).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_of_the_menu_are_read() {
        let entry = |line: &str| read_entry(&format!("[Desktop Entry]\nName=X\nExec={line}\nIcon=some-icon\n")).map(|(program, _)| program);
        assert_eq!(entry("firefox %u").unwrap(), "firefox");
        assert_eq!(entry("/usr/bin/google-chrome-stable %U").unwrap(), "google-chrome-stable");
        assert_eq!(entry("env BAMF_HINT=/a/b.desktop /snap/bin/code --unity-launch %F").unwrap(), "code");
        assert_eq!(read_entry("Exec=x\n"), None);
    }

    #[test]
    fn a_program_without_a_picture_has_none() {
        assert!(extract("/usr/bin/there-is-no-such-program", 48).is_none());
        assert!(extract("", 48).is_none());
    }
}
