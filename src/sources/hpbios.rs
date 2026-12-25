//! HP laptops: one interface of the BIOS knows about charging, fans and temperatures. Only
//! administrators may use it.

use windows_sys::core::GUID;

use super::firmware::{Methods, FROM_FIRMWARE, NOT_SUPPORTED, NOT_UNDERSTOOD};
use super::win;
use crate::snapshot::SmbiosInfo;

const INTERFACE: GUID = GUID { data1: 0x5FB7_F034, data2: 0x2C63, data3: 0x45E9, data4: [0xBE, 0x91, 0x3D, 0x44, 0xE2, 0xC7, 0x07, 0xE4] };

const READ: u32 = 1;
const WRITE: u32 = 2;

pub fn is_hp(bios: &SmbiosInfo) -> bool {
    let name = bios.sys_manufacturer.trim().to_ascii_lowercase();
    name == "hp" || name.starts_with("hp ") || name.starts_with("hewlett")
}

/// Whether the ACPI code of this PC contains all these methods. Tells a program that may not ask the
/// BIOS what it would answer.
pub fn has(methods: &[&[u8; 4]]) -> bool {
    let code = win::acpi_table(b"DSDT");
    methods.iter().all(|method| code.windows(4).any(|name| name == *method))
}

/// Words of the interface: signature, command, type, size of the data, and 128 bytes or more for them.
fn question(command: u32, kind: u32, data: &[u8]) -> Vec<u8> {
    const SECU: u32 = 0x5543_4553;
    let mut bytes: Vec<u8> = [SECU, command, kind, data.len() as u32].iter().flat_map(|word| word.to_le_bytes()).collect();
    bytes.extend(data);
    bytes.resize(16 + data.len().max(128), 0);
    bytes
}

/// The data of an answer, or the code the BIOS gives instead.
fn read_answer(bytes: &[u8]) -> Result<&[u8], u32> {
    match bytes.get(4..8).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) {
        Some(0) => Ok(&bytes[8..]),
        // it knows neither the command nor the type
        Some(3 | 4) => Err(NOT_SUPPORTED),
        Some(code) => Err(FROM_FIRMWARE | (code & 0x7FFF)),
        None => Err(NOT_UNDERSTOOD),
    }
}

pub struct Bios(Methods);

impl Bios {
    pub fn open() -> Result<Bios, u32> {
        #[cfg(feature = "samples")]
        if super::sample_laptop::there() {
            return Ok(Bios(Methods::none()));
        }
        Methods::open(&INTERFACE).map(Bios)
    }

    /// `room`: the longest answer expected, in bytes.
    pub fn read(&mut self, kind: u32, data: &[u8], room: usize) -> Result<Vec<u8>, u32> {
        self.ask(READ, kind, data, room)
    }

    pub fn write(&mut self, kind: u32, data: &[u8]) -> Result<(), u32> {
        self.ask(WRITE, kind, data, 0).map(|_| ())
    }

    /// The number of the method stands for the longest answer.
    fn ask(&mut self, command: u32, kind: u32, data: &[u8], room: usize) -> Result<Vec<u8>, u32> {
        #[cfg(feature = "samples")]
        if let Some(told) = super::sample_laptop::answer(command == WRITE, kind, data) {
            return told;
        }
        let method = match room {
            0 => 1,
            1..=4 => 2,
            5..=128 => 3,
            129..=1024 => 4,
            _ => 5,
        };
        let bytes = self.0.call(method, &question(command, kind, data), 8 + room)?;
        read_answer(&bytes).map(<[u8]>::to_vec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_and_answers_of_the_bios() {
        let bytes = question(WRITE, 0x2B, &0x0500u32.to_le_bytes());
        assert_eq!(bytes.len(), 144);
        assert_eq!(&bytes[..4], b"SECU");
        assert_eq!(&bytes[4..20], [2, 0, 0, 0, 0x2B, 0, 0, 0, 4, 0, 0, 0, 0, 5, 0, 0]);
        assert_eq!(read_answer(b"PASS\0\0\0\0\x02\0\0\0"), Ok(&[2u8, 0, 0, 0][..]));
        assert_eq!(read_answer(b"FAIL\x04\0\0\0"), Err(NOT_SUPPORTED));
        assert_eq!(read_answer(b"FAIL\x34\0\0\0"), Err(FROM_FIRMWARE | 0x34));
        assert_eq!(read_answer(b"PASS"), Err(NOT_UNDERSTOOD));
    }
}
