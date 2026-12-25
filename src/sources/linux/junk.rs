//! Where the programs of Linux leave their junk, and the trash of the desktop.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::told;
use crate::cleaner::Kind;

/// A folder from the environment, when it is there.
pub fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_dir())
}

/// A folder of the desktop: `variable`, or its usual place in the home folder.
fn own_folder(variable: &str, usual: &str) -> Option<PathBuf> {
    env_path(variable).or_else(|| env_path("HOME").map(|home| home.join(usual)).filter(|p| p.is_dir()))
}

/// What a kind of junk is, and what happens without it.
pub fn describe(kind: Kind) -> &'static str {
    match kind {
        Kind::Temp => "Your files in the folder for temporary files that nobody has changed for two days. Programs recreate what they need.",
        Kind::Browser => "Page, code and GPU caches of Chrome, Chromium, Edge, Brave, Vivaldi, Opera and Firefox. Pages load from the network once more; cookies, logins, passwords, history and bookmarks are never touched.",
        Kind::Apps => "Caches of Discord, Slack, Teams, VS Code, Spotify (not its offline songs), pip, npm, yarn, Go and the pictures of the file manager. Rebuilt on use; sign-ins and settings stay.",
        Kind::Shader => "Compiled shader caches of Mesa, NVIDIA and Steam. Games and apps recompile them on the next start (a short stutter once).",
        Kind::Dumps => "What crashed programs have left behind. Only worth keeping while a crash is being investigated.",
        Kind::Windows => "",
        Kind::RecycleBin => "Everything in the trash of your home folder.",
        Kind::Installers => "Packages and archives in Downloads older than 30 days (*.deb, *.rpm, *.AppImage, *.iso, *.zip, *.tar.gz, …). Tick the ones you no longer need; they go to the trash.",
        Kind::Duplicates => "Files of 1 MiB or more that exist more than once in Documents, Pictures, Videos, Music, Desktop and Downloads (same size and content). Tick the copies that may go to the trash; one copy always stays.",
    }
}

/// Root folders per category: (folder, minimum age of a file in seconds, description).
pub fn roots(kind: Kind) -> Vec<(PathBuf, u64, &'static str)> {
    let mut out: Vec<(PathBuf, u64, &'static str)> = Vec::new();
    let mut push = |folder: PathBuf, age: u64, what: &'static str| {
        if folder.exists() {
            out.push((folder, age, what));
        }
    };
    let cache = own_folder("XDG_CACHE_HOME", ".cache").unwrap_or_default();
    let config = own_folder("XDG_CONFIG_HOME", ".config").unwrap_or_default();
    let home = env_path("HOME").unwrap_or_default();
    if home.as_os_str().is_empty() && kind != Kind::Temp {
        return Vec::new();
    }
    // the caches of programs that come as a snap or a flatpak lie elsewhere
    let boxed = |snap: &str, flatpak: &str| [home.join("snap").join(snap).join("common/.cache"), home.join(".var/app").join(flatpak).join("cache")];
    const INSIDE: [&str; 9] = [
        "Cache", "Code Cache", "GPUCache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "Service Worker/CacheStorage", "Service Worker/ScriptCache", "CachedData",
    ];
    match kind {
        Kind::Temp => {
            // test hook: PULSE_CLEAN_ROOT points this category at a folder of throwaway files
            match env_path("PULSE_CLEAN_ROOT") {
                Some(test) => push(test, 0, "test folder"),
                None => push(std::env::temp_dir(), 2 * 86_400, "temporary files"),
            }
        }
        Kind::Browser => {
            for name in ["google-chrome", "chromium", "microsoft-edge", "BraveSoftware", "vivaldi", "opera", "mozilla/firefox"] {
                push(cache.join(name), 0, "browser cache");
            }
            for folder in boxed("firefox", "org.mozilla.firefox") {
                push(folder.join("mozilla/firefox"), 0, "browser cache");
            }
            for folder in boxed("chromium", "org.chromium.Chromium").into_iter().chain(boxed("google-chrome", "com.google.Chrome")) {
                push(folder.join("chromium"), 0, "browser cache");
                push(folder.join("google-chrome"), 0, "browser cache");
            }
            // some caches lie next to the settings of each profile
            for name in ["google-chrome", "chromium", "microsoft-edge", "BraveSoftware/Brave-Browser", "vivaldi", "opera"] {
                let Ok(profiles) = std::fs::read_dir(config.join(name)) else { continue };
                for profile in profiles.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()) {
                    for sub in INSIDE {
                        push(profile.join(sub), 0, "browser cache");
                    }
                }
                for sub in ["ShaderCache", "GrShaderCache", "GraphiteDawnCache"] {
                    push(config.join(name).join(sub), 0, "browser shader cache");
                }
            }
        }
        Kind::Apps => {
            for app in ["discord", "Slack", "Code", "VSCodium", "Microsoft/Microsoft Teams", "teams-for-linux", "obs-studio", "zoom"] {
                for sub in INSIDE.iter().chain(&["CachedExtensionVSIXs", "logs"]) {
                    push(config.join(app).join(sub), 0, "app cache");
                }
            }
            for name in ["pip", "yarn", "go-build", "thumbnails", "spotify/Data", "spotify/Browser"] {
                push(cache.join(name), 0, "app cache");
            }
            push(home.join(".npm/_cacache"), 0, "app cache");
        }
        Kind::Shader => {
            for name in ["mesa_shader_cache", "mesa_shader_cache_db", "nvidia/GLCache"] {
                push(cache.join(name), 0, "shader cache");
            }
            push(home.join(".nv/GLCache"), 0, "shader cache");
            push(home.join(".nv/ComputeCache"), 0, "shader cache");
            push(home.join(".local/share/Steam/steamapps/shadercache"), 0, "shader cache of Steam");
        }
        Kind::Dumps => {
            push(PathBuf::from("/var/crash"), 0, "crash reports");
            push(cache.join("apport"), 0, "crash reports");
        }
        Kind::Windows | Kind::RecycleBin | Kind::Installers | Kind::Duplicates => {}
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|(folder, ..)| seen.insert(folder.clone()));
    out
}

/// The file system that is cleaned.
pub fn system_root() -> PathBuf {
    env_path("HOME").unwrap_or_else(|| PathBuf::from("/"))
}

/// The folders of the desktop, which carry names in the language of the user.
fn desktop_folders() -> &'static [(String, PathBuf)] {
    static FOLDERS: OnceLock<Vec<(String, PathBuf)>> = OnceLock::new();
    FOLDERS.get_or_init(|| {
        let home = env_path("HOME").unwrap_or_default();
        let list = own_folder("XDG_CONFIG_HOME", ".config").and_then(|config| std::fs::read_to_string(config.join("user-dirs.dirs")).ok()).unwrap_or_default();
        read_folders(&list, &home)
    })
}

/// Lines like `XDG_DOWNLOAD_DIR="$HOME/Downloads"`; the usual names where there are none.
fn read_folders(list: &str, home: &Path) -> Vec<(String, PathBuf)> {
    const USUAL: [(&str, &str); 6] =
        [("DOCUMENTS", "Documents"), ("PICTURES", "Pictures"), ("VIDEOS", "Videos"), ("MUSIC", "Music"), ("DESKTOP", "Desktop"), ("DOWNLOAD", "Downloads")];
    USUAL
        .iter()
        .map(|(key, usual)| {
            let told = list.lines().find_map(|line| line.trim().strip_prefix(&format!("XDG_{key}_DIR="))).map(|value| value.trim_matches('"').replace("$HOME", &home.display().to_string()));
            // a folder that was given up points at the home folder itself
            let folder = told.map(PathBuf::from).filter(|folder| folder != home && folder.is_absolute()).unwrap_or_else(|| home.join(usual));
            ((*key).to_owned(), folder)
        })
        .collect()
}

/// Where a person keeps files.
pub fn user_folders() -> Vec<PathBuf> {
    desktop_folders().iter().map(|(_, folder)| folder.clone()).filter(|folder| folder.is_dir()).collect()
}

pub fn downloads() -> Option<PathBuf> {
    desktop_folders().iter().find(|(key, _)| key == "DOWNLOAD").map(|(_, folder)| folder.clone()).filter(|folder| folder.is_dir())
}

/// Something that was needed once, to set a program up.
pub fn is_installer(path: &Path) -> bool {
    let name = path.file_name().map(|name| name.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    [".deb", ".rpm", ".appimage", ".flatpak", ".snap", ".run", ".iso", ".img", ".zip", ".7z", ".rar", ".tar", ".tgz", ".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".exe", ".msi"]
        .iter()
        .any(|ending| name.ends_with(ending))
}

/// Whether a file belongs to this user: others must not be touched, even where Linux would allow it.
pub fn is_ours(meta: &std::fs::Metadata) -> bool {
    let me = unsafe { libc::geteuid() };
    me == 0 || meta.uid() == me
}

/// A link, which is never followed.
pub fn is_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Folders only root may write to.
pub fn system_owned(path: &Path) -> bool {
    path.starts_with("/var") && path != Path::new("/var/crash")
}

// ---- the trash ----------------------------------------------------------------------------------

fn trash() -> Option<PathBuf> {
    Some(own_folder("XDG_DATA_HOME", ".local/share")?.join("Trash"))
}

/// Bytes and files below a folder; links are counted as what they are.
fn weigh(folder: &Path) -> (u64, u64) {
    let (mut bytes, mut files) = (0, 0);
    let mut stack = vec![folder.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                bytes += meta.len();
                files += 1;
            }
        }
    }
    (bytes, files)
}

/// Size and number of the files in the trash.
pub fn recycle_bin() -> (u64, u64) {
    trash().map(|trash| weigh(&trash.join("files"))).unwrap_or_default()
}

pub fn empty_recycle_bin() -> bool {
    trash().is_some_and(|trash| empty(&trash))
}

fn empty(trash: &Path) -> bool {
    let mut all = true;
    for folder in ["files", "info"] {
        for entry in std::fs::read_dir(trash.join(folder)).into_iter().flatten().flatten() {
            let path = entry.path();
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            all &= if is_folder { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) }.is_ok();
        }
    }
    all
}

/// Moves a file to the trash, from where the file manager can bring it back.
pub fn recycle(path: &Path) -> bool {
    let into_own = trash().is_some_and(|trash| into(&trash, path));
    // on another drive the desktop knows the trash of that drive
    into_own || told("gio", &["trash", &path.display().to_string()]).is_some()
}

fn into(trash: &Path, path: &Path) -> bool {
    use std::io::Write;
    let (files, info) = (trash.join("files"), trash.join("info"));
    let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else { return false };
    if !path.is_absolute() || std::fs::create_dir_all(&files).is_err() || std::fs::create_dir_all(&info).is_err() {
        return false;
    }
    let mut way = String::new();
    for byte in std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()) {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => way.push(*byte as char),
            _ => way += &format!("%{byte:02X}"),
        }
    }
    let c = crate::when::civil(crate::when::now(), super::win::local_utc_offset_seconds());
    let when = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", c.year, c.month, c.day, c.hour, c.minute, c.second);
    for number in 1..1000 {
        let own = if number == 1 { name.clone() } else { format!("{name}.{number}") };
        // the note is there first: whoever makes it owns the name
        let note = info.join(format!("{own}.trashinfo"));
        let Ok(mut file) = std::fs::OpenOptions::new().write(true).create_new(true).open(&note) else { continue };
        let written = writeln!(file, "[Trash Info]\nPath={way}\nDeletionDate={when}").is_ok();
        if written && !files.join(&own).exists() && std::fs::rename(path, files.join(&own)).is_ok() {
            return true;
        }
        let _ = std::fs::remove_file(&note);
        return false;
    }
    false
}

/// What the system can clean itself, and only root may start: the command and what it does.
pub fn commands() -> &'static [(&'static str, &'static str)] {
    static KNOWN: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    const ALL: [(&str, &str, &str); 7] = [
        ("apt-get", "sudo apt-get clean", "Packages that were loaded and are installed by now"),
        ("apt-get", "sudo apt-get autoremove --purge", "Programs and kernels that nothing needs any more; it asks first"),
        ("dnf", "sudo dnf clean all", "Packages and lists that were loaded"),
        ("pacman", "sudo pacman -Sc", "Packages of versions that are no longer installed; it asks first"),
        ("journalctl", "sudo journalctl --vacuum-size=200M", "Old messages of the system's log"),
        ("flatpak", "flatpak uninstall --unused", "Parts of flatpaks that nothing needs any more; it asks first"),
        ("fstrim", "sudo fstrim -av", "Tells the SSD which places are free, as most systems do once a week"),
    ];
    KNOWN.get_or_init(|| ALL.iter().filter(|(program, ..)| super::has(program)).map(|(_, command, what)| (*command, *what)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_goes_to_the_trash_and_the_trash_can_be_emptied() {
        let place = std::env::temp_dir().join(format!("pulse-trash-{}", std::process::id()));
        let trash = place.join("Trash");
        std::fs::create_dir_all(&place).unwrap();
        let file = place.join("two words %.txt");
        for _ in 0..2 {
            std::fs::write(&file, "hello").unwrap();
            assert!(into(&trash, &file));
            assert!(!file.exists());
        }
        let note = std::fs::read_to_string(trash.join("info/two words %.txt.trashinfo")).unwrap();
        assert!(note.starts_with("[Trash Info]\nPath=/") && note.contains("/two%20words%20%25.txt\nDeletionDate=20"), "{note}");
        assert!(trash.join("files/two words %.txt.2").exists());
        assert_eq!(weigh(&trash.join("files")), (10, 2));
        assert!(empty(&trash));
        assert_eq!(weigh(&trash), (0, 0));
        let _ = std::fs::remove_dir_all(&place);
    }

    #[test]
    fn folders_may_have_names_of_their_own() {
        let home = Path::new("/home/anna");
        let list = read_folders("# made by a program\nXDG_DOWNLOAD_DIR=\"$HOME/Hentet\"\nXDG_MUSIC_DIR=\"$HOME\"\n", home);
        let folder = |key: &str| list.iter().find(|(known, _)| known == key).unwrap().1.clone();
        assert_eq!(folder("DOWNLOAD"), home.join("Hentet"));
        assert_eq!(folder("MUSIC"), home.join("Music"));
        assert_eq!(folder("DESKTOP"), home.join("Desktop"));
    }

    #[test]
    fn packages_are_recognised() {
        assert!(is_installer(Path::new("/x/tool_1.2_amd64.deb")) && is_installer(Path::new("Game.AppImage")) && is_installer(Path::new("a.tar.gz")));
        assert!(!is_installer(Path::new("letter.pdf")) && !is_installer(Path::new("deb")));
    }
}
