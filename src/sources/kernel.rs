//! What the core of Windows keeps: the kinds of its objects with their handles, the memory of its
//! drivers by their marks, and the drivers that are loaded. Everybody may read these sums.

use std::ffi::c_void;

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

use super::win::wide;
use crate::leaks::{Driver, Kind, Tag};

pub const AVAILABLE: bool = true;

type Query = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;
type QueryObject = unsafe extern "system" fn(isize, u32, *mut c_void, u32, *mut u32) -> i32;

/// STATUS_INFO_LENGTH_MISMATCH and STATUS_BUFFER_TOO_SMALL, STATUS_BUFFER_OVERFLOW
const TOO_SMALL: [i32; 3] = [0xC000_0004_u32 as i32, 0xC000_0023_u32 as i32, 0x8000_0005_u32 as i32];

pub fn function(name: &str) -> Option<unsafe extern "system" fn() -> isize> {
    let name = format!("{name}\0");
    // SAFETY: ntdll is loaded in every program; both names end with a zero.
    unsafe { GetProcAddress(GetModuleHandleW(wide("ntdll.dll").as_ptr()), name.as_ptr()) }
}

/// Asks with more and more room until everything fits. The answer lies on a multiple of 8.
fn ask(first: usize, most: usize, mut question: impl FnMut(*mut c_void, u32, *mut u32) -> i32) -> Option<Vec<u64>> {
    let mut room = first;
    while room <= most {
        let mut answer = vec![0u64; room.div_ceil(8)];
        let mut needed = 0u32;
        let code = question(answer.as_mut_ptr().cast(), (answer.len() * 8) as u32, &mut needed);
        if code >= 0 {
            return Some(answer);
        }
        if !TOO_SMALL.contains(&code) {
            return None;
        }
        // a little more than it says, because it grows meanwhile
        room = (needed as usize + needed as usize / 8).max(room * 2);
    }
    None
}

fn system(class: u32, first: usize, most: usize) -> Option<Vec<u64>> {
    // SAFETY: the function has this form since Windows NT; the room is as large as stated.
    let query: Query = unsafe { std::mem::transmute(function("NtQuerySystemInformation")?) };
    ask(first, most, |at, room, needed| unsafe { query(class, at, room, needed) })
}

/// Reads numbers and texts out of an answer, and nothing beyond its end.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn of(words: &'a [u64]) -> Bytes<'a> {
        // SAFETY: eight bytes for every word, all of them set.
        Bytes(unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), words.len() * 8) })
    }

    fn part<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.0.get(at..at + N)?.try_into().ok()
    }

    fn u16(&self, at: usize) -> Option<u16> {
        self.part(at).map(u16::from_le_bytes)
    }

    fn u32(&self, at: usize) -> Option<u32> {
        self.part(at).map(u32::from_le_bytes)
    }

    fn u64(&self, at: usize) -> Option<u64> {
        self.part(at).map(u64::from_le_bytes)
    }
}

/// Every kind of object with the number of objects and of handles to them.
pub fn kinds() -> Vec<Kind> {
    const ALL_KINDS: u32 = 3;
    /// Of the description of one kind, before its name.
    const ROW: usize = 0x68;
    let read = || {
        // SAFETY: as above; no handle is needed for the question about all kinds.
        let query: QueryObject = unsafe { std::mem::transmute(function("NtQueryObject")?) };
        let words = ask(32 << 10, 1 << 20, |at, room, needed| unsafe { query(0, ALL_KINDS, at, room, needed) })?;
        let bytes = Bytes::of(&words);
        let mut at = 8;
        let mut out = Vec::new();
        for _ in 0..bytes.u32(0)?.min(300) {
            let (length, room) = (bytes.u16(at)? as usize, bytes.u16(at + 2)? as usize);
            let name: Vec<u16> = (0..length / 2).map_while(|i| bytes.u16(at + ROW + i * 2)).collect();
            out.push(Kind { name: String::from_utf16_lossy(&name), objects: u64::from(bytes.u32(at + 0x10)?), handles: u64::from(bytes.u32(at + 0x14)?) });
            at += ROW + room.next_multiple_of(8);
        }
        Some(out)
    };
    read().unwrap_or_default()
}

/// The memory of the core and its drivers, by the four letters each writes on what it takes.
pub fn tags() -> Vec<Tag> {
    const ROW: usize = 40;
    let read = || {
        let words = system(22, 256 << 10, 8 << 20)?;
        let bytes = Bytes::of(&words);
        let mut out = Vec::new();
        for i in 0..bytes.u32(0)? as usize {
            let at = 8 + i * ROW;
            let name: [u8; 4] = bytes.part(at)?;
            let left = |taken: usize, given: usize| Some(u64::from(bytes.u32(at + taken)?.wrapping_sub(bytes.u32(at + given)?)));
            out.push(Tag { name, blocks: left(4, 8)? + left(24, 28)?, paged: bytes.u64(at + 16)?, fixed: bytes.u64(at + 32)? });
        }
        Some(out)
    };
    read().unwrap_or_default()
}

/// The files of all loaded drivers.
pub fn drivers() -> Vec<Driver> {
    const ROW: usize = 296;
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let read = || {
        let words = system(11, 128 << 10, 4 << 20)?;
        let bytes = Bytes::of(&words);
        let mut out = Vec::new();
        for i in 0..bytes.u32(0)? as usize {
            let at = 8 + i * ROW + 40;
            let path: Vec<u8> = (0..256).map_while(|n| bytes.part::<1>(at + n)).map(|[byte]| byte).take_while(|byte| *byte != 0).collect();
            let path = String::from_utf8_lossy(&path).replace(r"\SystemRoot", &windows).replace(r"\??\", "");
            let path = if path.starts_with(r"\Windows\") { format!("{}{}", &windows[..2.min(windows.len())], path) } else { path };
            out.push(Driver { name: path.rsplit('\\').next().unwrap_or("").to_owned(), path });
        }
        Some(out)
    };
    read().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_tells_its_sums() {
        let kinds = kinds();
        let of = |name: &str| kinds.iter().find(|kind| kind.name == name).unwrap_or_else(|| panic!("{name} in {kinds:?}"));
        assert!(of("Process").objects > 5 && of("Thread").objects > 50 && of("File").handles > 100);
        let tags = tags();
        let files = tags.iter().find(|tag| &tag.name == b"File").expect("the mark of open files");
        assert!(files.blocks > 100 && files.fixed > 10_000);
        let drivers = drivers();
        assert!(drivers.len() > 50);
        let ntfs = drivers.iter().find(|driver| driver.name.eq_ignore_ascii_case("ntfs.sys")).expect("the driver of the drives");
        assert!(std::path::Path::new(&ntfs.path).exists(), "{}", ntfs.path);
    }
}
