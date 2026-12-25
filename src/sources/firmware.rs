//! Commands to the firmware of a laptop, the two ways its maker offers them: methods in the ACPI
//! tables, which Windows hands through to administrators, and a driver of the maker.

use std::ffi::c_void;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::reg::{self, Key};
use super::win::wide;

pub const ACCESS_DENIED: u32 = 5;
/// Windows' word for data that makes no sense.
pub const NOT_UNDERSTOOD: u32 = 13;
/// Windows' word for "this device cannot do that".
pub const NOT_SUPPORTED: u32 = 50;
/// Codes of the firmware itself are reported with this bit.
pub const FROM_FIRMWARE: u32 = 0x8000;
const BUFFER_TOO_SMALL: u32 = 122;
/// What Windows says about a device that does not own the group: group, instance or item not known.
const NOT_THIS_DEVICE: std::ops::RangeInclusive<u32> = 4200..=4202;

// Microsoft's own import library for this DLL leaves these four out
#[cfg_attr(target_env = "msvc", link(name = "advapi32", kind = "raw-dylib"))]
#[cfg_attr(not(target_env = "msvc"), link(name = "advapi32"))]
extern "system" {
    fn WmiOpenBlock(block: *const GUID, access: u32, handle: *mut *mut c_void) -> u32;
    fn WmiCloseBlock(handle: *mut c_void) -> u32;
    fn WmiQueryAllDataW(handle: *mut c_void, size: *mut u32, buffer: *mut c_void) -> u32;
    fn WmiExecuteMethodW(
        handle: *mut c_void,
        instance: *const u16,
        method: u32,
        in_size: u32,
        input: *const c_void,
        out_size: *mut u32,
        output: *mut c_void,
    ) -> u32;
}

/// Windows' words for a code, or ours when it comes from the firmware.
pub fn error_text(code: u32) -> String {
    match code {
        NOT_SUPPORTED => "The firmware of this PC does not let programs do that.".to_owned(),
        code if code & !0x7FFF == FROM_FIRMWARE => format!("The firmware of this PC refused (code {:#x}).", code & 0x7FFF),
        code => super::win::error_text(code),
    }
}

/// A group of firmware methods, known by its GUID.
pub struct Methods {
    handle: *mut c_void,
    /// The ACPI devices that may own the group; the right one is kept once it has answered.
    owners: Vec<String>,
}

impl Methods {
    pub fn open(group: &GUID) -> Result<Methods, u32> {
        const EXECUTE: u32 = 0x10;
        let mut handle = std::ptr::null_mut();
        match unsafe { WmiOpenBlock(group, EXECUTE, &mut handle) } {
            0 => Ok(Methods { handle, owners: acpi_devices() }),
            code => Err(code),
        }
    }

    /// For a pretended laptop, which answers without them.
    #[cfg(feature = "samples")]
    pub fn none() -> Methods {
        Methods { handle: std::ptr::null_mut(), owners: Vec::new() }
    }

    /// Calls a method; the answer may be up to `room` bytes long.
    pub fn call(&mut self, method: u32, input: &[u8], room: usize) -> Result<Vec<u8>, u32> {
        let mut answer = Err(*NOT_THIS_DEVICE.start());
        for at in 0..self.owners.len() {
            answer = self.call_at(&self.owners[at], method, input, room);
            if !answer.as_ref().is_err_and(|code| NOT_THIS_DEVICE.contains(code)) {
                self.owners = vec![self.owners[at].clone()];
                break;
            }
        }
        answer
    }

    fn call_at(&self, owner: &str, method: u32, input: &[u8], room: usize) -> Result<Vec<u8>, u32> {
        let owner = wide(owner);
        let mut output = vec![0u8; room.max(4)];
        for _ in 0..2 {
            let mut size = output.len() as u32;
            let code = unsafe {
                WmiExecuteMethodW(self.handle, owner.as_ptr(), method, input.len() as u32, input.as_ptr().cast(), &mut size, output.as_mut_ptr().cast())
            };
            match code {
                0 => {
                    output.truncate(size as usize);
                    return Ok(output);
                }
                BUFFER_TOO_SMALL if size as usize > output.len() && size < 1 << 20 => output.resize(size as usize, 0),
                code => return Err(code),
            }
        }
        Err(BUFFER_TOO_SMALL)
    }
}

impl Drop for Methods {
    fn drop(&mut self) {
        unsafe {
            WmiCloseBlock(self.handle);
        }
    }
}

/// What a group of data says, first instance.
pub fn data_block(group: &GUID) -> Result<Vec<u8>, u32> {
    const QUERY: u32 = 1;
    let mut handle = std::ptr::null_mut();
    match unsafe { WmiOpenBlock(group, QUERY, &mut handle) } {
        0 => {}
        code => return Err(code),
    }
    // Windows wants eight-byte steps
    let mut node = vec![0u64; 512];
    let mut told = Err(BUFFER_TOO_SMALL);
    for _ in 0..3 {
        let mut size = (node.len() * 8) as u32;
        match unsafe { WmiQueryAllDataW(handle, &mut size, node.as_mut_ptr().cast()) } {
            0 => {
                let bytes: Vec<u8> = node.iter().flat_map(|part| part.to_le_bytes()).take(size as usize).collect();
                told = first_instance(&bytes).map(<[u8]>::to_vec).ok_or(NOT_UNDERSTOOD);
                break;
            }
            BUFFER_TOO_SMALL if size < 1 << 20 => node.resize(size as usize / 8 + 1, 0),
            code => {
                told = Err(code);
                break;
            }
        }
    }
    unsafe {
        WmiCloseBlock(handle);
    }
    told
}

/// The first piece of data in a WNODE_ALL_DATA.
fn first_instance(node: &[u8]) -> Option<&[u8]> {
    const FLAGS: usize = 44;
    const DATA: usize = 48;
    const COUNT: usize = 52;
    const SIZES: usize = 60;
    const ALL_ONE_SIZE: u32 = 0x10;
    let word = |at: usize| node.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if word(COUNT)? == 0 {
        return None;
    }
    let (start, length) = if word(FLAGS)? & ALL_ONE_SIZE != 0 { (word(DATA)?, word(SIZES)?) } else { (word(SIZES)?, word(SIZES + 4)?) };
    node.get(start as usize..start as usize + length as usize)
}

/// Names of the ACPI devices with methods, as Windows numbers their instances.
fn acpi_devices() -> Vec<String> {
    let devices = Key::read(reg::MACHINE, r"SYSTEM\CurrentControlSet\Enum\ACPI\PNP0C14").map(|key| key.subkeys()).unwrap_or_default();
    devices.iter().map(|device| format!(r"ACPI\PNP0C14\{device}_0")).collect()
}

/// An open driver of the maker.
pub struct Driver(isize);

impl Driver {
    pub fn open(path: &str, write: bool) -> Result<Driver, u32> {
        let access = if write { GENERIC_READ | GENERIC_WRITE } else { GENERIC_READ };
        let handle = unsafe { CreateFileW(wide(path).as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, 0) };
        if handle == INVALID_HANDLE_VALUE {
            Err(unsafe { GetLastError() })
        } else {
            Ok(Driver(handle))
        }
    }

    pub fn ask(&self, code: u32, input: &[u8], room: usize) -> Result<Vec<u8>, u32> {
        let mut output = vec![0u8; room];
        let mut size = 0;
        let done = unsafe {
            DeviceIoControl(
                self.0,
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                output.as_mut_ptr().cast(),
                output.len() as u32,
                &mut size,
                std::ptr::null_mut(),
            )
        };
        if done == 0 {
            return Err(unsafe { GetLastError() });
        }
        output.truncate(size as usize);
        Ok(output)
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(flags: u32, words: &[u32], data: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 44];
        bytes.extend(flags.to_le_bytes());
        for word in words {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(data);
        bytes
    }

    #[test]
    fn the_first_instance_is_found() {
        // all of one size: where the data begins, how many, names, size
        assert_eq!(first_instance(&node(0x11, &[64, 2, 0, 3], b"abcdef")), Some(&b"abc"[..]));
        // each with a size of its own: where it begins and how long it is
        assert_eq!(first_instance(&node(0x01, &[0, 1, 0, 69, 2], b"-ab-")), Some(&b"ab"[..]));
        assert_eq!(first_instance(&node(0x11, &[64, 0, 0, 3], b"abc")), None);
        assert_eq!(first_instance(&node(0x11, &[64, 1, 0, 9], b"abc")), None);
        assert_eq!(first_instance(b"short"), None);
    }

    /// Windows' own copy of the BIOS data is such a group on every PC. Needs an administrator on some.
    #[test]
    #[ignore]
    fn windows_hands_out_a_group() {
        let smbios = GUID { data1: 0x8F68_0850, data2: 0xA584, data3: 0x11D1, data4: [0xBF, 0x38, 0x00, 0xA0, 0xC9, 0x06, 0x29, 0x10] };
        let told = data_block(&smbios);
        println!("{:?}", told.as_ref().map(|bytes| (bytes.len(), bytes.iter().take(16).copied().collect::<Vec<_>>())));
    }
}
