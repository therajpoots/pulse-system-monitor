//! Reading and writing one file past the cache of Windows, for the storage benchmark, and the volumes it
//! can run on.

use std::ffi::c_void;
use std::io::{Error, Result};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, DeleteFileW, FlushFileBuffers, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, ReadFile, RemoveDirectoryW,
    SetFilePointerEx, WriteFile, CREATE_ALWAYS, FILE_ATTRIBUTE_TEMPORARY, FILE_BEGIN, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH,
};

use super::win::wide;
use crate::benchmarks::storage::Volume;

/// Fixed volumes with at least 300 MB free, system drive first.
pub fn volumes() -> Vec<Volume> {
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned()).to_uppercase();
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = format!("{}:", (b'A' + i as u8) as char);
        let root = wide(&format!("{letter}\\"));
        if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
            continue;
        }
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, &mut total_free) } == 0 || free < 300 << 20 {
            continue;
        }
        let mut label = [0u16; 64];
        let mut fs = [0u16; 32];
        let (mut serial, mut max_len, mut flags) = (0u32, 0u32, 0u32);
        unsafe { GetVolumeInformationW(root.as_ptr(), label.as_mut_ptr(), 64, &mut serial, &mut max_len, &mut flags, fs.as_mut_ptr(), 32) };
        let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]);
        out.push(Volume { letter: letter.clone(), label: text(&label), fs: text(&fs), free, disk_index: disk_index_of(&letter) });
    }
    out.sort_by_key(|v| v.letter != system);
    out
}

/// Physical drive number of a volume (IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, first extent).
fn disk_index_of(letter: &str) -> Option<u32> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
    let path = wide(&format!("\\\\.\\{letter}"));
    let handle = unsafe { CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, 0) };
    if handle == INVALID_HANDLE_VALUE || handle == 0 {
        return None;
    }
    let mut buf = [0u8; 8 + 24 * 8];
    let mut returned = 0u32;
    let ok = unsafe { DeviceIoControl(handle, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, null(), 0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut returned, null_mut()) } != 0;
    unsafe { CloseHandle(handle) };
    // the call also "fails" with ERROR_MORE_DATA for spanned volumes but the first extent is filled in
    let count = u32::from_le_bytes(buf[0..4].try_into().unwrap());
    (ok || count > 0).then(|| u32::from_le_bytes(buf[8..12].try_into().unwrap()))
}

/// One file in a folder of its own; both disappear with it, even when Pulse is killed.
pub struct RawFile {
    handle: isize,
    file: Vec<u16>,
    folder: Vec<u16>,
}

impl RawFile {
    /// The name of the way past the cache, for the page.
    pub const WAY: &'static str = "the Windows cache bypassed (no buffering, write-through)";

    /// The error names the file.
    pub fn create(volume: &str) -> std::result::Result<RawFile, String> {
        // files cannot be created in the root of a system volume without elevation, folders can:
        // the test file lies in <volume>\Pulse-bench\, removed again afterwards
        let folder = format!("{}\\Pulse-bench", volume.trim_end_matches('\\'));
        let path = format!("{folder}\\Pulse-bench-{}.tmp", std::process::id());
        let (folder, file) = (wide(&folder), wide(&path));
        const FLAGS: u32 = FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH | FILE_FLAG_DELETE_ON_CLOSE | FILE_ATTRIBUTE_TEMPORARY;
        unsafe {
            CreateDirectoryW(folder.as_ptr(), null());
            let handle = CreateFileW(file.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, null(), CREATE_ALWAYS, FLAGS, 0);
            if handle == INVALID_HANDLE_VALUE || handle == 0 {
                let why = Error::last_os_error();
                RemoveDirectoryW(folder.as_ptr());
                return Err(format!("cannot create {path} ({why})"));
            }
            Ok(RawFile { handle, file, folder })
        }
    }

    pub fn seek(&mut self, offset: u64) -> Result<()> {
        let mut now = 0i64;
        done(unsafe { SetFilePointerEx(self.handle, offset as i64, &mut now, FILE_BEGIN) } != 0)
    }

    /// The block has to begin at a multiple of 4 KiB, in memory too.
    pub fn write(&mut self, block: &[u8]) -> Result<()> {
        let mut written = 0u32;
        done(unsafe { WriteFile(self.handle, block.as_ptr(), block.len() as u32, &mut written, null_mut()) } != 0 && written as usize == block.len())
    }

    pub fn read(&mut self, block: &mut [u8]) -> Result<()> {
        let mut read = 0u32;
        done(unsafe { ReadFile(self.handle, block.as_mut_ptr(), block.len() as u32, &mut read, null_mut()) } != 0 && read as usize == block.len())
    }

    pub fn flush(&mut self) {
        unsafe { FlushFileBuffers(self.handle) };
    }
}

fn done(worked: bool) -> Result<()> {
    if worked { Ok(()) } else { Err(Error::last_os_error()) }
}

impl Drop for RawFile {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
            DeleteFileW(self.file.as_ptr());
            RemoveDirectoryW(self.folder.as_ptr());
        }
    }
}
