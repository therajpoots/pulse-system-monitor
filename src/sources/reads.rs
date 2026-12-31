//! Which files of a person the programs read. Windows reports every file that is opened and every piece
//! that is read of it (`etw`); here is left out what is nobody's business: the files of Windows and of
//! the programs themselves. What stands in a file is never looked at, only its name and how much of it
//! was read.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// Open files and read ones that are remembered at a time.
const MOST: usize = 30_000;

/// Browsers and a mail program, which keep passwords, cookies and visited pages of a person in a profile below
/// the folder for the data of programs: that folder, where the profile lies in it, the beginning of the program
/// file, and the name. Nobody else has to do with what is in a profile.
const KEEPERS: [(&str, &str, &str, &str); 8] = [
    (r"\google\chrome\", r"user data\", "chrome", "Chrome"),
    (r"\microsoft\edge\", r"user data\", "msedge", "Edge"),
    (r"\bravesoftware\", "", "brave", "Brave"),
    (r"\vivaldi\", r"user data\", "vivaldi", "Vivaldi"),
    (r"\opera software\", "", "opera", "Opera"),
    (r"\chromium\", r"user data\", "chrom", "Chromium"),
    (r"\mozilla\firefox\", r"profiles\", "firefox", "Firefox"),
    (r"\thunderbird\", r"profiles\", "thunderbird", "Thunderbird"),
];
/// Parts of programs, wherever they lie.
const PARTS: [&str; 12] = ["dll", "exe", "sys", "mui", "ocx", "drv", "pdb", "pyc", "pyd", "node", "asar", "pak"];

/// Whose profile a file belongs to. What a browser only keeps to be quicker is nobody's secret.
fn keeper(path: &str) -> Option<&'static (&'static str, &'static str, &'static str, &'static str)> {
    let inside = |folder: &str, profile: &str| path.find(folder).is_some_and(|at| path[at + folder.len()..].starts_with(profile));
    let kept = path.split('\\').any(|part| part.contains("cache") || part.contains("crash"));
    KEEPERS.iter().find(|(folder, profile, ..)| !kept && inside(folder, profile))
}

/// The browser in whose profile a file lies.
pub fn secret_of(path: &str) -> Option<&'static str> {
    keeper(&path.to_lowercase()).map(|(_, _, _, name)| *name)
}

/// Whether a program reads there what belongs to itself: a browser its own profile, a game its own files.
/// The virus scanner of Windows reads everything there is and is left out as well.
pub fn is_own(program: &str, path: &str) -> bool {
    /// Folders inside of the one a program was installed to.
    const INSIDE: [&str; 10] = ["bin", "binaries", "x64", "x86", "win64", "win32", "release", "system", "app", "engine"];
    /// Parts of Windows that fetch files for others ahead of time, or look for words in them.
    const HELPERS: [&str; 4] = ["svchost.exe", "searchindexer.exe", "searchprotocolhost.exe", "searchfilterhost.exe"];
    let (program, path) = (program.to_lowercase(), path.to_lowercase());
    if program.contains(r"\windows defender\") {
        return true;
    }
    let mut folders: Vec<&str> = program.split('\\').collect();
    let stem = folders.pop().unwrap_or_default();
    if let Some((folder, _, file, _)) = keeper(&path) {
        return stem.starts_with(file) || program.contains(folder) || HELPERS.contains(&stem) && folders.last() == Some(&"system32");
    }
    while folders.last().is_some_and(|last| INSIDE.contains(last)) {
        folders.pop();
    }
    // whoever lies on the desktop itself does not own the desktop
    let least = if folders.get(1) == Some(&"users") { 5 } else { 2 };
    folders.len() >= least && path.starts_with(&(folders.join("\\") + "\\"))
}

/// Where a person keeps files.
#[derive(Default)]
struct Places {
    /// How the kernel calls the folder of the user, and that of the data of programs in it.
    home: Vec<u16>,
    data: Vec<u16>,
    home_folder: String,
    /// The other drives, with their letters.
    drives: Vec<(Vec<u16>, String)>,
}

/// UTF-16 in small letters, as far as they are Latin ones: the others stand in names as they were given.
fn small(text: &str) -> Vec<u16> {
    text.to_ascii_lowercase().encode_utf16().collect()
}

/// Whether the name of an event begins with this, whatever the size of its letters.
fn begins(name: &[u8], with: &[u16]) -> bool {
    !with.is_empty()
        && name.len() >= with.len() * 2
        && name.chunks_exact(2).zip(with).all(|(pair, wanted)| {
            let unit = u16::from_le_bytes([pair[0], pair[1]]);
            let unit = if (0x41..=0x5A).contains(&unit) { unit + 0x20 } else { unit };
            unit == *wanted
        })
}

fn words(name: &[u8]) -> String {
    let units: Vec<u16> = name.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|unit| *unit != 0).collect();
    String::from_utf16_lossy(&units)
}

fn is_part(path: &str) -> bool {
    /// What Windows writes into folders to remember how they look.
    const OF_WINDOWS: [&str; 2] = ["desktop.ini", "thumbs.db"];
    let file = path.rsplit('\\').next().unwrap_or(path);
    OF_WINDOWS.iter().any(|own| file.eq_ignore_ascii_case(own)) || file.rsplit_once('.').is_some_and(|(_, ending)| PARTS.iter().any(|part| ending.eq_ignore_ascii_case(part)))
}

impl Places {
    /// `drives`: how the kernel calls each drive, and its letter: "\\device\\harddiskvolume3\\" and "C:\\".
    fn of(drives: &[(String, String)], home: &str, system: &str) -> Places {
        let with_slash = |folder: &str| format!("{}\\", folder.trim_end_matches('\\'));
        let home = with_slash(home);
        let kernel = drives.iter().find(|(_, letter)| home.to_lowercase().starts_with(&letter.to_lowercase()));
        let kernel_home = kernel.map(|(device, letter)| device.clone() + &home[letter.len()..]).unwrap_or_default();
        let others = drives.iter().filter(|(_, letter)| !with_slash(system).to_lowercase().starts_with(&letter.to_lowercase()));
        Places {
            data: if kernel_home.is_empty() { Vec::new() } else { small(&(kernel_home.clone() + "AppData\\")) },
            home: small(&kernel_home),
            home_folder: home,
            drives: others.map(|(device, letter)| (small(device), letter.clone())).collect(),
        }
    }

    /// The file with its letter, when it belongs to a person.
    fn personal(&self, name: &[u8]) -> Option<String> {
        let after = |prefix: &[u16]| words(&name[prefix.len() * 2..]);
        if begins(name, &self.data) {
            let rest = after(&self.data);
            // with the slash that stands in front of it
            return secret_of(&format!("\\{rest}")).map(|_| format!("{}AppData\\{rest}", self.home_folder));
        }
        if begins(name, &self.home) {
            let rest = after(&self.home);
            // the settings of a program, not in the folder for them
            let settled = ["ntuser.dat", "ntuser.ini"].iter().any(|own| rest.to_lowercase().starts_with(own));
            return (!rest.is_empty() && !settled && !is_part(&rest)).then(|| self.home_folder.clone() + &rest);
        }
        let (device, letter) = self.drives.iter().find(|(device, _)| begins(name, device))?;
        let rest = after(device);
        // what Windows keeps on every drive
        let first = rest.split('\\').next().unwrap_or_default().to_lowercase();
        (!rest.is_empty() && !first.starts_with('$') && first != "system volume information" && !is_part(&rest)).then(|| letter.clone() + &rest)
    }
}

#[derive(Default)]
struct Store {
    places: Places,
    /// The open files that belong to a person, by the object of the kernel.
    open: HashMap<u64, Arc<str>>,
    /// Bytes read since the last question, by program and file.
    read: HashMap<(u32, Arc<str>), u64>,
}

impl Store {
    fn opened(&mut self, pid: u32, object: u64, how: u32, name: &[u8]) {
        /// The name has to be that of a file: whoever only wants to know its size or its date does not say so.
        const AS_A_FILE: u32 = 0x40;
        match self.places.personal(name) {
            Some(file) => {
                if self.open.len() >= MOST {
                    self.open.clear();
                }
                let file: Arc<str> = file.into();
                self.open.insert(object, Arc::clone(&file));
                // a file that is mapped into the memory of a program is never read in pieces: that it was opened
                // is all there is to see
                if how & AS_A_FILE != 0 && pid > 4 && self.read.len() < MOST {
                    self.read.entry((pid, file)).or_default();
                }
            }
            // the kernel uses the same place again for another file
            None => {
                self.open.remove(&object);
            }
        }
    }

    fn read(&mut self, pid: u32, object: u64, bytes: u32) {
        // the system reads ahead for others
        if pid <= 4 || bytes == 0 {
            return;
        }
        let Some(file) = self.open.get(&object) else { return };
        if self.read.len() < MOST || self.read.contains_key(&(pid, Arc::clone(file))) {
            *self.read.entry((pid, Arc::clone(file))).or_default() += u64::from(bytes);
        }
    }
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: std::sync::OnceLock<Mutex<Store>> = std::sync::OnceLock::new();
    STORE.get_or_init(Mutex::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Finds out where the files of the user lie. To be called before anything is reported.
pub fn begin() {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let places = Places::of(&super::datause::drives(), &home, &super::wincheck::windows_folder());
    *store() = Store { places, ..Store::default() };
}

/// A file was opened, or somebody tried to. `how`: the options of the kernel for that.
pub fn opened(pid: u32, object: u64, how: u32, name: &[u8]) {
    store().opened(pid, object, how, name);
}

/// A program has read so many bytes of it.
pub fn read(pid: u32, object: u64, bytes: u32) {
    store().read(pid, object, bytes);
}

/// What was opened and read since the last question: the number of the program, the file, the bytes.
pub fn take() -> Vec<(u32, Arc<str>, u64)> {
    std::mem::take(&mut store().read).into_iter().map(|((pid, file), bytes)| (pid, file, bytes)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    fn places() -> Places {
        let drives = [(r"\device\harddiskvolume3\".to_owned(), r"C:\".to_owned()), (r"\device\harddiskvolume5\".to_owned(), r"E:\".to_owned())];
        Places::of(&drives, r"C:\Users\Ada", r"C:\Windows")
    }

    #[test]
    fn only_files_of_a_person_count() {
        let places = places();
        let of = |path: &str| places.personal(&name(path));
        assert_eq!(of(r"\Device\HarddiskVolume3\Users\Ada\Documents\Taxes 2026.pdf").as_deref(), Some(r"C:\Users\Ada\Documents\Taxes 2026.pdf"));
        assert_eq!(of(r"\Device\HarddiskVolume5\Photos\a.jpg").as_deref(), Some(r"E:\Photos\a.jpg"));
        let secret = r"\Device\HarddiskVolume3\Users\ada\AppData\Local\Google\Chrome\User Data\Default\Login Data";
        assert_eq!(of(secret).as_deref(), Some(r"C:\Users\Ada\AppData\Local\Google\Chrome\User Data\Default\Login Data"));
        assert!(of(r"\Device\HarddiskVolume3\Users\Ada\AppData\Roaming\Mozilla\Firefox\Profiles\x1.default\key.db").is_some());
        for nobody in [
            r"\Device\HarddiskVolume3\Windows\System32\kernel32.dll",
            r"\Device\HarddiskVolume3\Program Files\App\app.dll",
            r"\Device\HarddiskVolume3\Users\Ada\AppData\Local\App\cache.bin",
            // a program of its own, built like a browser
            r"\Device\HarddiskVolume3\Users\Ada\AppData\Roaming\Chat\Network\Cookies",
            r"\Device\HarddiskVolume3\Users\Ada\AppData\Local\Chat\User Data\Default\Cookies",
            r"\Device\HarddiskVolume3\Users\Ada\AppData\Local\Google\Chrome\User Data\Default\Code Cache\js\1",
            r"\Device\HarddiskVolume3\Users\Ada\NTUSER.DAT",
            r"\Device\HarddiskVolume5\Tools\lib.DLL",
            r"\Device\HarddiskVolume3\Users\Ada\Documents\desktop.ini",
            r"\Device\HarddiskVolume5\pagefile.sys",
            r"\Device\HarddiskVolume3\Users\Ada\",
            r"\Device\HarddiskVolume5\$Extend\$UsnJrnl",
            r"\Device\HarddiskVolume5\System Volume Information\x",
            r"\Device\HarddiskVolume30\Users\Ada\Documents\a.txt",
            r"\Device\Mup\nas\share\a.txt",
        ] {
            assert_eq!(of(nobody), None, "{nobody}");
        }
    }

    #[test]
    fn what_belongs_to_a_program_itself() {
        let chrome = r"C:\Users\Ada\AppData\Local\Google\Chrome\User Data\Default\Login Data";
        assert!(is_own(r"C:\Program Files\Google\Chrome\Application\chrome.exe", chrome));
        assert!(!is_own(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", chrome));
        assert!(!is_own(r"C:\Users\Ada\Downloads\tool.exe", chrome));
        assert!(is_own(r"C:\ProgramData\Microsoft\Windows Defender\Platform\4.18\MsMpEng.exe", chrome));
        assert!(is_own(r"C:\Windows\System32\svchost.exe", chrome) && !is_own(r"C:\Users\Ada\svchost.exe", chrome) && !is_own(r"C:\Windows\System32\cmd.exe", chrome));
        assert_eq!((secret_of(chrome), secret_of(r"D:\Login Data")), (Some("Chrome"), None));

        let game = r"E:\Games\Racer\Binaries\Win64\Racer.exe";
        assert!(is_own(game, r"E:\Games\Racer\Content\track.bin") && !is_own(game, r"E:\Games\Other\a.txt") && !is_own(game, r"E:\Letters\a.txt"));
        assert!(!is_own(r"C:\Users\Ada\Desktop\tool.exe", r"C:\Users\Ada\Desktop\secret.txt"));
        assert!(is_own(r"C:\Users\Ada\Desktop\Tool\tool.exe", r"C:\Users\Ada\Desktop\Tool\set.txt"));
        assert!(!is_own(r"E:\tool.exe", r"E:\a.txt"));
    }

    #[test]
    fn bytes_go_to_the_program_and_the_file() {
        let mut store = Store { places: places(), ..Store::default() };
        store.opened(70, 1, 0, &name(r"\Device\HarddiskVolume5\a.txt"));
        store.opened(70, 2, 0x60, &name(r"\Device\HarddiskVolume3\Windows\b.dll"));
        store.read(70, 1, 4096);
        store.read(70, 1, 100);
        store.read(70, 2, 4096);
        store.read(4, 1, 4096);
        store.read(71, 3, 4096);
        assert_eq!(store.read, HashMap::from([((70, Arc::from(r"E:\a.txt")), 4196)]));
        // the same object is another file later
        store.opened(70, 1, 0x60, &name(r"\Device\HarddiskVolume3\Windows\c.dll"));
        store.read(70, 1, 4096);
        assert_eq!(store.read.len(), 1);
        // only opened, as a file, and not by the core of Windows
        store.opened(72, 5, 0x100_0060, &name(r"\Device\HarddiskVolume5\b.txt"));
        store.opened(4, 6, 0x60, &name(r"\Device\HarddiskVolume5\c.txt"));
        assert_eq!((store.read.len(), store.read[&(72, Arc::from(r"E:\b.txt"))]), (2, 0));
    }
}
