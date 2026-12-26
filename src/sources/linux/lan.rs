//! The table of the devices this PC has spoken with in its own network, from the kernel.

use crate::neighbours::{self, Entry};

pub fn table() -> Vec<Entry> {
    // `ip` also says whether the device still answers
    if let Some(text) = super::told("ip", &["-4", "neigh"]) {
        return text.lines().filter_map(from_ip).collect();
    }
    std::fs::read_to_string("/proc/net/arp").unwrap_or_default().lines().skip(1).filter_map(from_arp).collect()
}

/// "192.168.1.1 dev wlan0 lladdr aa:bb:cc:dd:ee:ff REACHABLE"
fn from_ip(line: &str) -> Option<Entry> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let mac = words.iter().position(|word| *word == "lladdr").and_then(|at| words.get(at + 1))?;
    let answers = match *words.last()? {
        "REACHABLE" | "PERMANENT" => Some(true),
        "FAILED" | "INCOMPLETE" => Some(false),
        _ => None,
    };
    Some(Entry { ip: words.first()?.parse().ok()?, mac: neighbours::parse_mac(mac)?, answers })
}

/// Address, type, flags, hardware address, mask, device.
fn from_arp(line: &str) -> Option<Entry> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let whole = u32::from_str_radix(words.get(2)?.trim_start_matches("0x"), 16).ok()? & 2 != 0;
    whole.then_some(())?;
    Some(Entry { ip: words[0].parse().ok()?, mac: neighbours::parse_mac(words.get(3)?)?, answers: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_both_tables_are_read() {
        let mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff];
        let ip = "192.168.1.1".parse().unwrap();
        assert_eq!(from_ip("192.168.1.1 dev wlan0 lladdr aa:bb:cc:dd:ee:ff REACHABLE"), Some(Entry { ip, mac, answers: Some(true) }));
        assert_eq!(from_ip("192.168.1.1 dev wlan0 lladdr aa:bb:cc:dd:ee:ff router STALE"), Some(Entry { ip, mac, answers: None }));
        assert_eq!(from_ip("192.168.1.9 dev wlan0 FAILED"), None);
        assert_eq!(from_arp("192.168.1.1      0x1         0x2         aa:bb:cc:dd:ee:ff     *        eth0"), Some(Entry { ip, mac, answers: None }));
        assert_eq!(from_arp("192.168.1.7      0x1         0x0         00:00:00:00:00:00     *        eth0"), None);
    }
}
