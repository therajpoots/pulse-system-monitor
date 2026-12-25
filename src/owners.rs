//! Who an address on the internet belongs to: the big networks, from the lists they publish
//! themselves and from the routing data of RIPE (December 2026). Packed in the program and
//! unfolded at the first question.

use std::net::IpAddr;
use std::sync::OnceLock;

static PACKED: &[u8] = include_bytes!("../assets/owners.bin");

struct Book {
    names: Vec<&'static str>,
    /// First and last block of 256 addresses and the number of the name, in order.
    v4: Vec<(u32, u32, u8)>,
    /// The same for the first 48 bits of the long addresses.
    v6: Vec<(u64, u64, u8)>,
}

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

/// Every range is the gap since the last one, its length and its owner.
fn ranges(data: &[u8], at: &mut usize) -> Vec<(u64, u64, u8)> {
    let count = number(data, at) as usize;
    let mut next = 0u64;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let first = next + number(data, at);
        let last = first + number(data, at);
        let Some(owner) = data.get(*at) else { break };
        *at += 1;
        out.push((first, last, *owner));
        next = last + 1;
    }
    out
}

fn book() -> &'static Book {
    static BOOK: OnceLock<Book> = OnceLock::new();
    BOOK.get_or_init(|| {
        let mut at = 0;
        let words = number(PACKED, &mut at) as usize;
        let names = std::str::from_utf8(&PACKED[at..at + words]).unwrap_or("").split('\n').collect();
        at += words;
        let v4 = ranges(PACKED, &mut at).into_iter().map(|(a, b, owner)| (a as u32, b as u32, owner)).collect();
        let v6 = ranges(PACKED, &mut at);
        Book { names, v4, v6 }
    })
}

fn find<T: Copy + Ord>(ranges: &[(T, T, u8)], block: T) -> Option<u8> {
    let after = ranges.partition_point(|(first, _, _)| *first <= block);
    let (_, last, owner) = ranges[..after].last()?;
    (block <= *last).then_some(*owner)
}

/// The company whose network an address lies in; nothing for the many smaller ones.
pub fn of(ip: &IpAddr) -> Option<&'static str> {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(*ip, IpAddr::V4),
        IpAddr::V4(_) => *ip,
    };
    let book = book();
    let owner = match ip {
        IpAddr::V4(v4) => find(&book.v4, u32::from(v4) >> 8)?,
        IpAddr::V6(v6) => find(&book.v6, (u128::from(v6) >> 80) as u64)?,
    };
    book.names.get(owner as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_big_networks() {
        let of = |text: &str| of(&text.parse().unwrap());
        assert_eq!(of("1.1.1.1"), Some("Cloudflare"));
        assert_eq!(of("8.8.8.8"), Some("Google"));
        assert_eq!(of("::ffff:8.8.8.8"), Some("Google"));
        assert_eq!(of("2606:4700:4700::1111"), Some("Cloudflare"));
        assert_eq!(of("9.9.9.9"), Some("Quad9"));
        assert_eq!(of("157.240.1.1"), Some("Meta"));
        assert_eq!(of("140.82.112.3"), Some("GitHub"));
        assert_eq!(of("185.199.108.153"), Some("GitHub"));
        assert_eq!(of("149.154.167.99"), Some("Telegram"));
        for nobody in ["192.168.0.1", "127.0.0.1", "0.0.0.0", "255.255.255.255", "10.1.2.3", "::1", "fe80::1", "ffff:ffff:ffff:ffff::"] {
            assert_eq!(of(nobody), None, "{nobody}");
        }
    }

    #[test]
    fn the_ranges_are_in_order() {
        let book = book();
        assert!(book.names.len() > 40 && book.v4.len() > 10_000 && book.v6.len() > 1_000);
        assert!(book.v4.windows(2).all(|w| w[0].1 < w[1].0) && book.v4.iter().all(|r| r.0 <= r.1 && (r.2 as usize) < book.names.len()));
        assert!(book.v6.windows(2).all(|w| w[0].1 < w[1].0) && book.v6.iter().all(|r| r.0 <= r.1 && (r.2 as usize) < book.names.len()));
    }
}
