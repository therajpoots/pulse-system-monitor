//! What lies in one folder, read in the fastest way the system offers. Windows hands out whole
//! pages of names, sizes, dates and file numbers at once; no file is opened for it.

/// One line of a folder.
#[derive(Debug)]
pub struct Item<'a> {
    pub name: &'a str,
    pub folder: bool,
    /// A junction, a link, or something that lies elsewhere: not followed.
    pub link: bool,
    /// Room it takes on the drive.
    pub bytes: u64,
    /// Number of the file on its drive: files with several names have one number. 0 = not known.
    pub id: u64,
    /// Seconds since 1970; 0 = not known.
    pub created: i64,
    pub changed: i64,
}

/// Keeps its memory from folder to folder.
#[derive(Default)]
pub struct Reader {
    #[cfg(windows)]
    page: Vec<u64>,
    #[cfg(windows)]
    name: String,
}

#[cfg(windows)]
impl Reader {
    /// Calls `each` for everything in the folder; false when the folder cannot be read.
    pub fn list(&mut self, folder: &str, each: &mut dyn FnMut(&Item)) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::*;
        const PAGE: usize = 64 * 1024;
        const NO_MORE_FILES: u32 = 18;
        const FILE_NOT_FOUND: u32 = 2;
        const LINKS_ELSEWHERE: u32 = 0x2000_0000; // the bit of tags that stand for another place

        // The form that also brings the short names (FileIdBothDirectoryInfo) must not be used:
        // Windows needs half a minute for them in a folder with 37,000 files, instead of 13 ms.
        let mut form = FileIdExtdDirectoryInfo;

        self.page.resize(PAGE / 8, 0);
        #[cfg(feature = "samples")]
        let folder = &*super::demo::real_folder(folder);
        let long = if folder.starts_with(r"\\") { folder.to_owned() } else { format!(r"\\?\{folder}") };
        let wide: Vec<u16> = long.encode_utf16().chain([0]).collect();
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let handle = unsafe { CreateFileW(wide.as_ptr(), FILE_LIST_DIRECTORY, share, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, 0) };
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut pages = 0;
        let readable = loop {
            if unsafe { GetFileInformationByHandleEx(handle, form, self.page.as_mut_ptr().cast(), PAGE as u32) } == 0 {
                break match unsafe { GetLastError() } {
                    NO_MORE_FILES | FILE_NOT_FOUND => true,
                    // a file system without numbers for its files
                    _ if pages == 0 && form == FileIdExtdDirectoryInfo => {
                        form = FileFullDirectoryInfo;
                        continue;
                    }
                    _ if pages == 0 => list_slowly(folder, each),
                    _ => true,
                };
            }
            pages += 1;
            let mut at = 0usize;
            loop {
                // every entry starts on a multiple of 8, inside the page Windows just filled; both
                // forms are the same up to the name, or the tag and number in front of it
                let start = unsafe { self.page.as_ptr().cast::<u8>().add(at) };
                let entry = unsafe { &*start.cast::<FILE_FULL_DIR_INFO>() };
                let more = (form == FileIdExtdDirectoryInfo).then(|| unsafe { &*start.cast::<FILE_ID_EXTD_DIR_INFO>() });
                let name = more.map_or(entry.FileName.as_ptr(), |m| m.FileName.as_ptr());
                let name = unsafe { std::slice::from_raw_parts(name, entry.FileNameLength as usize / 2) };
                if !matches!(name, [DOT] | [DOT, DOT]) {
                    self.name.clear();
                    self.name.extend(char::decode_utf16(name.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
                    let has = |what: u32| entry.FileAttributes & what != 0;
                    let elsewhere = has(FILE_ATTRIBUTE_REPARSE_POINT) && more.map_or(entry.EaSize, |m| m.ReparsePointTag) & LINKS_ELSEWHERE != 0;
                    #[cfg(feature = "samples")]
                    let taken = if super::demo::has_drive() { entry.EndOfFile } else { entry.AllocationSize };
                    #[cfg(not(feature = "samples"))]
                    let taken = entry.AllocationSize;
                    each(&Item {
                        name: &self.name,
                        folder: has(FILE_ATTRIBUTE_DIRECTORY),
                        link: elsewhere || has(FILE_ATTRIBUTE_RECALL_ON_OPEN),
                        bytes: taken.max(0) as u64,
                        id: more.map_or(0, |m| number(m.FileId.Identifier)),
                        created: unix(entry.CreationTime),
                        changed: unix(entry.LastWriteTime),
                    });
                }
                if entry.NextEntryOffset == 0 {
                    break;
                }
                at += entry.NextEntryOffset as usize;
            }
        };
        unsafe { CloseHandle(handle) };
        readable
    }
}

#[cfg(windows)]
const DOT: u16 = b'.' as u16;

/// NTFS numbers its files with 8 of the 16 bytes, ReFS uses all of them.
#[cfg(windows)]
fn number(id: [u8; 16]) -> u64 {
    let id = u128::from_le_bytes(id);
    id as u64 ^ ((id >> 64) as u64).rotate_left(32)
}

/// Seconds since 1970 of a time stamp of Windows (tenths of microseconds since 1601).
#[cfg(windows)]
fn unix(stamp: i64) -> i64 {
    if stamp <= 0 {
        0
    } else {
        stamp / 10_000_000 - 11_644_473_600
    }
}

#[cfg(windows)]
fn list_slowly(folder: &str, each: &mut dyn FnMut(&Item)) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else { return false };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        each(&Item {
            name: &entry.file_name().to_string_lossy(),
            folder: meta.is_dir(),
            link: meta.file_type().is_symlink(),
            bytes: if meta.is_dir() { 0 } else { meta.len() },
            id: 0,
            created: seconds(meta.created()),
            changed: seconds(meta.modified()),
        });
    }
    true
}

fn seconds(time: std::io::Result<std::time::SystemTime>) -> i64 {
    time.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(not(windows))]
impl Reader {
    /// Calls `each` for everything in the folder; false when the folder cannot be read. What lies
    /// on another drive counts as a link.
    pub fn list(&mut self, folder: &str, each: &mut dyn FnMut(&Item)) -> bool {
        use std::os::unix::fs::MetadataExt;
        let (Ok(entries), Ok(own)) = (std::fs::read_dir(folder), std::fs::symlink_metadata(folder)) else { return false };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let changed = meta.mtime();
            each(&Item {
                name: &entry.file_name().to_string_lossy(),
                folder: meta.is_dir(),
                link: meta.file_type().is_symlink() || meta.dev() != own.dev(),
                bytes: if meta.is_dir() { 0 } else { meta.blocks() * 512 },
                id: if meta.nlink() > 1 { meta.ino() } else { 0 },
                created: match seconds(meta.created()) {
                    0 => changed,
                    known => known,
                },
                changed,
            });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Name -> (folder, link, bytes, id, changed).
    fn listed(folder: &str) -> Option<BTreeMap<String, (bool, bool, u64, u64, i64)>> {
        let mut found = BTreeMap::new();
        let readable = Reader::default().list(folder, &mut |i| {
            found.insert(i.name.to_owned(), (i.folder, i.link, i.bytes, i.id, i.changed));
        });
        readable.then_some(found)
    }

    #[test]
    fn a_folder_with_everything() {
        let place = std::env::temp_dir().join(format!("pulse-folder-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&place);
        std::fs::create_dir_all(place.join("inner")).unwrap();
        std::fs::write(place.join("big.bin"), vec![7u8; 300_000]).unwrap();
        std::fs::write(place.join("name with \u{fc} and \u{1f600}.txt"), b"x").unwrap();
        let twice = std::fs::hard_link(place.join("big.bin"), place.join("again.bin")).is_ok();
        // more than one page of names
        for i in 0..900 {
            std::fs::write(place.join(format!("one of many files with a long name, number {i:04}.dat")), b"").unwrap();
        }
        let found = listed(&place.to_string_lossy()).expect("readable");
        let real: Vec<String> = std::fs::read_dir(&place).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(found.len(), real.len());
        assert!(real.iter().all(|name| found.contains_key(name)));
        let big = found["big.bin"];
        assert!(!big.0 && !big.1 && (300_000..400_000).contains(&big.2), "{big:?}");
        let now = seconds(Ok(std::time::SystemTime::now()));
        assert!((now - big.4).abs() < 120, "{} is not now", big.4);
        assert!(found["inner"].0 && !found["inner"].1);
        if twice {
            assert_ne!(big.3, 0);
            assert_eq!(big.3, found["again.bin"].3);
        }
        std::fs::remove_dir_all(&place).unwrap();
        assert!(listed(&place.to_string_lossy()).is_none());
    }
}
