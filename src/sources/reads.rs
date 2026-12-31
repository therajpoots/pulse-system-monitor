//! Which files of a person the programs read. Windows reports every file that is opened and every piece
//! that is read of it (`etw`); here is left out what is nobody's business: the files of Windows and of
//! the programs themselves. What stands in a file is never looked at, only its name and how much of it
//! was read.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// Open files and read ones that are remembered at a time.
const MOST: usize = 30_000;

/// What browsers keep of a person, below the folder for the data of programs: parts of the folders, and the
/// names of the files with passwords, cookies, addresses and visited pages.
const BROWSERS: [&str; 4] = ["\\user data\\", "\\opera software\\", "\\mozilla\\", "\\thunderbird\\"];
const SECRETS: [&str; 11] =
    ["login data", "login data for account", "cookies", "web data", "history", "local state", "logins.json", "key4.db", "cookies.sqlite", "places.sqlite", "formhistory.sqlite"];

/// Passwords, cookies and the like of a browser, or a wallet.
pub fn is_secret(path: &str) -> bool {
    let path = path.to_lowercase();
    let file = path.rsplit('\\').next().unwrap_or_default();
    file == "wallet.dat" || SECRETS.contains(&file) && BROWSERS.iter().any(|folder| path.contains(folder))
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
            return is_secret(&rest).then(|| format!("{}AppData\\{rest}", self.home_folder));
        }
        if begins(name, &self.home) {
            let rest = after(&self.home);
            // the settings of a program, not in the folder for them
            let settled = ["ntuser.dat", "ntuser.ini"].iter().any(|own| rest.to_lowercase().starts_with(own));
            return (!rest.is_empty() && !settled).then(|| self.home_folder.clone() + &rest);
        }
        let (device, letter) = self.drives.iter().find(|(device, _)| begins(name, device))?;
        let rest = after(device);
        // what Windows keeps on every drive
        let first = rest.split('\\').next().unwrap_or_default().to_lowercase();
        (!rest.is_empty() && !first.starts_with('$') && first != "system volume information" && first != "pagefile.sys").then(|| letter.clone() + &rest)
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
    fn opened(&mut self, object: u64, name: &[u8]) {
        match self.places.personal(name) {
            Some(file) => {
                if self.open.len() >= MOST {
                    self.open.clear();
                }
                self.open.insert(object, file.into());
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

/// A file was opened, or somebody tried to.
pub fn opened(object: u64, name: &[u8]) {
    store().opened(object, name);
}

/// A program has read so many bytes of it.
pub fn read(pid: u32, object: u64, bytes: u32) {
    store().read(pid, object, bytes);
}

/// What was read since the last question: the number of the program, the file, the bytes.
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
        for nobody in [
            r"\Device\HarddiskVolume3\Windows\System32\kernel32.dll",
            r"\Device\HarddiskVolume3\Program Files\App\app.dll",
            r"\Device\HarddiskVolume3\Users\Ada\AppData\Local\App\cache.bin",
            // a program of its own, built like a browser
            r"\Device\HarddiskVolume3\Users\Ada\AppData\Roaming\Chat\Network\Cookies",
            r"\Device\HarddiskVolume3\Users\Ada\NTUSER.DAT",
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
    fn bytes_go_to_the_program_and_the_file() {
        let mut store = Store { places: places(), ..Store::default() };
        store.opened(1, &name(r"\Device\HarddiskVolume5\a.txt"));
        store.opened(2, &name(r"\Device\HarddiskVolume3\Windows\b.dll"));
        store.read(70, 1, 4096);
        store.read(70, 1, 100);
        store.read(70, 2, 4096);
        store.read(4, 1, 4096);
        store.read(71, 3, 4096);
        assert_eq!(store.read, HashMap::from([((70, Arc::from(r"E:\a.txt")), 4196)]));
        // the same object is another file later
        store.opened(1, &name(r"\Device\HarddiskVolume3\Windows\c.dll"));
        store.read(70, 1, 4096);
        assert_eq!(store.read.len(), 1);
    }
}
