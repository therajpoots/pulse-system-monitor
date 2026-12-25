//! Reading and writing one file past the cache of the kernel, for the storage benchmark, and the volumes
//! it can run on.

use std::fs::{File, OpenOptions};
use std::io::{Read, Result, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use super::win::{self, drive_of, drive_room, drives, mount_of, mounts};
use crate::benchmarks::storage::Volume;

const LEAST: u64 = 300 << 20;

/// A folder on this mount in which Pulse may write: the mount itself, or the home folder when that is
/// where it lies.
fn place_on(mount: &str) -> Option<PathBuf> {
    let same = |folder: &Path| mount_of(folder).is_some_and(|(place, ..)| place == mount);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let folders = home.into_iter().chain([PathBuf::from(mount), std::env::temp_dir()]);
    folders.into_iter().find(|folder| folder.is_dir() && same(folder) && may_write(folder))
}

fn may_write(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(folder.as_os_str().as_bytes()).is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

/// Mounts of real drives with at least 300 MB free where Pulse may write, the one with the home folder
/// first.
pub fn volumes() -> Vec<Volume> {
    let drives = drives();
    let home = std::env::var("HOME").ok().and_then(|home| mount_of(Path::new(&home))).map(|(place, ..)| place);
    let mut out: Vec<Volume> = mounts()
        .into_iter()
        .filter_map(|(place, device)| {
            let (free, _) = drive_room(&place).filter(|(free, _)| *free >= LEAST)?;
            place_on(&place)?;
            let fs = mount_of(Path::new(&place)).map(|(_, _, kind)| kind).unwrap_or_default();
            let drive = drive_of(&device);
            let disk_index = drive.and_then(|drive| drives.iter().position(|known| *known == drive)).map(|i| i as u32);
            Some(Volume { letter: place, label: String::new(), fs, free, disk_index })
        })
        .collect();
    out.sort_by_key(|volume| Some(&volume.letter) != home.as_ref());
    out
}

/// One file without a name: it is gone as soon as nobody holds it open, even when Pulse is killed.
pub struct RawFile(File);

impl RawFile {
    /// The name of the way past the cache, for the page.
    pub const WAY: &'static str = "the cache of Linux bypassed (O_DIRECT, O_DSYNC)";

    /// The error names the file.
    pub fn create(volume: &str) -> std::result::Result<RawFile, String> {
        let folder = place_on(volume).ok_or_else(|| format!("Pulse may not write on {volume}"))?;
        let path = folder.join(format!(".pulse-bench-{}.tmp", win::uptime_seconds() as u64));
        let open = |flags: i32| OpenOptions::new().read(true).write(true).create_new(true).custom_flags(flags).open(&path);
        // some file systems (tmpfs, some of the network) know no way past the cache
        let file = open(libc::O_DIRECT | libc::O_DSYNC).or_else(|_| {
            let _ = std::fs::remove_file(&path);
            open(libc::O_DSYNC)
        });
        let file = file.map_err(|why| format!("cannot create {} ({why})", path.display()))?;
        let _ = std::fs::remove_file(&path);
        Ok(RawFile(file))
    }

    pub fn seek(&mut self, offset: u64) -> Result<()> {
        self.0.seek(SeekFrom::Start(offset)).map(|_| ())
    }

    /// The block has to begin at a multiple of 4 KiB, in memory too.
    pub fn write(&mut self, block: &[u8]) -> Result<()> {
        self.0.write_all(block)
    }

    pub fn read(&mut self, block: &mut [u8]) -> Result<()> {
        self.0.read_exact(block)
    }

    pub fn flush(&mut self) {
        let _ = self.0.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_is_read_back() {
        let Some(volume) = volumes().into_iter().next() else { return };
        let mut memory = vec![0u8; 3 * 4096];
        let start = memory.as_ptr().align_offset(4096);
        let block = &mut memory[start..start + 4096];
        block.fill(7);
        let mut file = RawFile::create(&volume.letter).unwrap();
        file.write(block).unwrap();
        file.write(block).unwrap();
        file.flush();
        block.fill(0);
        file.seek(4096).unwrap();
        file.read(block).unwrap();
        assert!(block.iter().all(|b| *b == 7));
    }
}
