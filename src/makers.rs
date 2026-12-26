//! Who made a network device, from the beginning of its hardware address: the public list of the IEEE
//! (June 2026), packed by `assets/make_makers.py`. It is unfolded for a question and thrown away
//! again, because questions are rare.

static PACKED: &[u8] = include_bytes!("../assets/makers.bin");

/// How many bits of an address the three parts of the list go by.
const LENGTHS: [u32; 3] = [24, 28, 36];

/// Seven bits at a time, the smallest first; the highest bit says that more follows.
fn number(data: &[u8], at: &mut usize) -> u64 {
    let (mut value, mut shift) = (0u64, 0);
    while let Some(byte) = data.get(*at) {
        *at += 1;
        value |= u64::from(byte & 0x7F) << shift;
        shift += 7;
        if byte & 0x80 == 0 || shift > 56 {
            break;
        }
    }
    value
}

/// The address was made up by the device itself: phones do that so that nobody can follow them.
pub fn is_private(mac: [u8; 6]) -> bool {
    mac[0] & 0x02 != 0
}

fn whole(mac: [u8; 6]) -> u64 {
    mac.iter().fold(0, |all, byte| all << 8 | u64::from(*byte))
}

/// The makers of several devices; nothing for private addresses and for makers that are not listed.
pub fn of(addresses: &[[u8; 6]]) -> Vec<Option<String>> {
    if addresses.iter().all(|mac| is_private(*mac)) {
        return vec![None; addresses.len()];
    }
    let data = miniz_oxide::inflate::decompress_to_vec_zlib(PACKED).unwrap_or_default();
    let mut at = 0;
    let words = number(&data, &mut at) as usize;
    let names: Vec<&str> = std::str::from_utf8(data.get(at..at + words).unwrap_or_default()).unwrap_or("").split('\n').collect();
    at += words;
    let mut found = vec![None; addresses.len()];
    // longer beginnings stand later and are more exact
    for bits in LENGTHS {
        let wanted: Vec<u64> = addresses.iter().map(|mac| if is_private(*mac) { u64::MAX } else { whole(*mac) >> (48 - bits) }).collect();
        let mut beginning = 0;
        for _ in 0..number(&data, &mut at) {
            beginning += number(&data, &mut at);
            let name = number(&data, &mut at) as usize;
            for (found, _) in found.iter_mut().zip(&wanted).filter(|(_, wanted)| **wanted == beginning) {
                *found = names.get(name).map(|name| (*name).to_owned());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_are_found() {
        let of = |mac: [u8; 6]| of(&[mac]).remove(0).unwrap_or_default();
        assert_eq!(of([0x00, 0x03, 0x93, 1, 2, 3]), "Apple");
        assert_eq!(of([0xB8, 0x27, 0xEB, 1, 2, 3]), "Raspberry Pi");
        assert_eq!(of([0x24, 0x0A, 0xC4, 1, 2, 3]), "Espressif");
        assert_eq!(of([0x00, 0x15, 0x5D, 1, 2, 3]), "Microsoft");
        // beginnings that are cut into smaller ones
        assert_eq!(of([0x8C, 0x1F, 0x64, 0xAF, 0xA1, 0x23]), "DATA Electronic Devices");
        assert_eq!(of([0xB8, 0x4C, 0x87, 0x9A, 1, 2]), "Airgain");
        // made up by a phone, and one that belongs to nobody
        assert_eq!(of([0xDA, 0xA1, 0x19, 1, 2, 3]), "");
        assert!(is_private([0xDA, 0xA1, 0x19, 1, 2, 3]) && !is_private([0xB8, 0x27, 0xEB, 1, 2, 3]));
    }

    #[test]
    fn the_list_is_whole() {
        let data = miniz_oxide::inflate::decompress_to_vec_zlib(PACKED).unwrap();
        let mut at = 0;
        let words = number(&data, &mut at) as usize;
        let names = std::str::from_utf8(&data[at..at + words]).unwrap().split('\n').count();
        at += words;
        let mut all = 0;
        for bits in LENGTHS {
            let mut last = 0;
            for _ in 0..number(&data, &mut at) {
                last += number(&data, &mut at);
                assert!((number(&data, &mut at) as usize) < names && last < 1 << bits);
                all += 1;
            }
        }
        assert_eq!(at, data.len());
        assert!(all > 40_000 && names > 20_000);
    }
}
