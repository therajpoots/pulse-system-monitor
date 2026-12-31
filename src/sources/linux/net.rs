//! Interfaces, connections and the Wi-Fi link, from `/proc/net` and `/sys/class/net`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::{names, number, read, told};
use crate::snapshot::{AdapterInfo, ConnSample, WifiInfo};

pub use crate::sources::nets::*;

const CLASS: &str = "/sys/class/net";

fn is_wireless(name: &str) -> bool {
    std::path::Path::new(&format!("{CLASS}/{name}/wireless")).exists() || std::path::Path::new(&format!("{CLASS}/{name}/phy80211")).exists()
}

/// Made by a program, not plugged in: bridges, tunnels, containers.
fn is_made(name: &str) -> bool {
    std::fs::canonicalize(format!("{CLASS}/{name}")).map(|p| p.display().to_string().contains("/virtual/")).unwrap_or(true)
}

/// Mb/s of the link; Wi-Fi has none here.
fn speed_mbits(name: &str) -> f64 {
    number(format!("{CLASS}/{name}/speed")).filter(|s| *s > 0.0 && *s < 1e6).unwrap_or(0.0)
}

fn is_up(name: &str) -> bool {
    match read(format!("{CLASS}/{name}/operstate")).as_deref() {
        Some("up") => true,
        Some("unknown") => number(format!("{CLASS}/{name}/carrier")) == Some(1.0),
        _ => false,
    }
}

pub fn if_table() -> Vec<IfRow> {
    let text = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
    let mut out: Vec<IfRow> = Vec::new();
    for line in text.lines().skip(2) {
        let Some((name, numbers)) = line.split_once(':') else { continue };
        let name = name.trim();
        if name == "lo" {
            continue;
        }
        let n: Vec<u64> = numbers.split_whitespace().map(|v| v.parse().unwrap_or(0)).collect();
        if n.len() < 16 {
            continue;
        }
        out.push(IfRow {
            luid: number(format!("{CLASS}/{name}/ifindex")).unwrap_or(0.0) as u64,
            guid: 0,
            description: name.to_owned(),
            up: is_up(name),
            hardware: !is_made(name),
            in_octets: n[0],
            in_packets: n[1],
            in_errors: n[2],
            in_discards: n[3],
            out_octets: n[8],
            out_packets: n[9],
            out_queue: 0,
            rx_speed_bps: (speed_mbits(name) * 1e6) as u64,
        });
    }
    // what a bridge carries also passes a plug; a machine without any keeps what there is
    if out.iter().any(|r| r.hardware) {
        out.retain(|r| r.hardware);
    }
    out
}

// ---- connections --------------------------------------------------------------------------------

/// "0100007F:1F90": the bytes of an address are in the order of the processor, word by word.
fn address(text: &str) -> Option<(IpAddr, u16)> {
    let (ip, port) = text.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let word = |at: usize| u32::from_str_radix(ip.get(at..at + 8)?, 16).ok().map(u32::to_ne_bytes);
    if ip.len() == 8 {
        return Some((IpAddr::V4(Ipv4Addr::from(word(0)?)), port));
    }
    let mut bytes = [0u8; 16];
    for i in 0..4 {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&word(i * 8)?);
    }
    let v6 = Ipv6Addr::from(bytes);
    Some((v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4), port))
}

fn state_name(state: u8) -> &'static str {
    match state {
        1 => "established",
        2 => "syn sent",
        3 => "syn received",
        4 => "fin wait 1",
        5 => "fin wait 2",
        6 => "time wait",
        7 => "closed",
        8 => "close wait",
        9 => "last ack",
        10 => "listening",
        11 => "closing",
        _ => "?",
    }
}

/// Which process owns which socket; only the programs of this user can be asked.
fn owners() -> HashMap<u64, u32> {
    let mut out = HashMap::new();
    for pid in names("/proc").iter().filter_map(|name| name.parse::<u32>().ok()) {
        let Ok(files) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        for file in files.flatten() {
            let Ok(target) = std::fs::read_link(file.path()) else { continue };
            let inode = target.to_str().and_then(|t| t.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok());
            if let Some(inode) = inode {
                out.insert(inode, pid);
            }
        }
    }
    out
}

pub fn connections() -> Vec<ConnSample> {
    let owners = owners();
    let mut out = Vec::new();
    for (file, tcp) in [("tcp", true), ("tcp6", true), ("udp", false), ("udp6", false)] {
        let text = std::fs::read_to_string(format!("/proc/net/{file}")).unwrap_or_default();
        for line in text.lines().skip(1) {
            let words: Vec<&str> = line.split_whitespace().collect();
            let (Some(local), Some(remote), Some(state), Some(inode)) = (words.get(1), words.get(2), words.get(3), words.get(9)) else { continue };
            let (Some((local, local_port)), Some((remote, remote_port))) = (address(local), address(remote)) else { continue };
            let state = u8::from_str_radix(state, 16).unwrap_or(0);
            let connected = !remote.is_unspecified();
            out.push(ConnSample {
                pid: inode.parse().ok().and_then(|inode: u64| owners.get(&inode)).copied().unwrap_or(0),
                tcp,
                local,
                local_port,
                remote: connected.then_some(remote),
                remote_port: if connected { remote_port } else { 0 },
                state: if tcp { state_name(state) } else { "udp" }.to_owned(),
                established: tcp && state == 1,
            });
        }
    }
    out
}

/// The name of an address, from the name servers. Waits for the answer.
pub fn reverse_lookup(ip: IpAddr) -> Option<String> {
    let mut host = [0 as libc::c_char; 256];
    let result = unsafe {
        match ip {
            IpAddr::V4(v4) => {
                let mut at: libc::sockaddr_in = std::mem::zeroed();
                at.sin_family = libc::AF_INET as u16;
                at.sin_addr.s_addr = u32::from_ne_bytes(v4.octets());
                let size = std::mem::size_of_val(&at) as u32;
                libc::getnameinfo((&at as *const libc::sockaddr_in).cast(), size, host.as_mut_ptr(), host.len() as u32, std::ptr::null_mut(), 0, libc::NI_NAMEREQD)
            }
            IpAddr::V6(v6) => {
                let mut at: libc::sockaddr_in6 = std::mem::zeroed();
                at.sin6_family = libc::AF_INET6 as u16;
                at.sin6_addr.s6_addr = v6.octets();
                let size = std::mem::size_of_val(&at) as u32;
                libc::getnameinfo((&at as *const libc::sockaddr_in6).cast(), size, host.as_mut_ptr(), host.len() as u32, std::ptr::null_mut(), 0, libc::NI_NAMEREQD)
            }
        }
    };
    if result != 0 {
        return None;
    }
    let bytes: Vec<u8> = host.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    Some(String::from_utf8_lossy(&bytes).into_owned()).filter(|name| !name.is_empty())
}

// ---- adapters -----------------------------------------------------------------------------------

/// Addresses by interface, the short ones with the number of bits that name their network.
fn addresses() -> HashMap<String, Vec<(IpAddr, u8)>> {
    let mut out: HashMap<String, Vec<(IpAddr, u8)>> = HashMap::new();
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut at = list;
        while !at.is_null() {
            let entry = &*at;
            at = entry.ifa_next;
            if entry.ifa_addr.is_null() {
                continue;
            }
            let ip = match (*entry.ifa_addr).sa_family as i32 {
                libc::AF_INET => IpAddr::V4(Ipv4Addr::from((*entry.ifa_addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr.to_ne_bytes())),
                libc::AF_INET6 => IpAddr::V6(Ipv6Addr::from((*entry.ifa_addr.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr)),
                _ => continue,
            };
            let bits = if ip.is_ipv4() && !entry.ifa_netmask.is_null() { (*entry.ifa_netmask.cast::<libc::sockaddr_in>()).sin_addr.s_addr.count_ones() as u8 } else { 0 };
            let name = std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy().into_owned();
            out.entry(name).or_default().push((ip, bits));
        }
        libc::freeifaddrs(list);
    }
    // the address people know first
    for list in out.values_mut() {
        list.sort_by_key(|(ip, _)| !ip.is_ipv4());
    }
    out
}

/// The interface that has this address, as the kernel wants to hear its name.
pub fn adapter_with(ip: Ipv4Addr) -> Option<std::ffi::CString> {
    let (name, _) = addresses().into_iter().find(|(_, list)| list.iter().any(|(own, _)| *own == IpAddr::V4(ip)))?;
    std::ffi::CString::new(name).ok()
}

/// Default gateways: interface, address, how dear the way is.
pub fn gateways() -> Vec<(String, Ipv4Addr, u32)> {
    let text = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let mut out: Vec<(String, Ipv4Addr, u32)> = text
        .lines()
        .skip(1)
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let hex = |i: usize| u32::from_str_radix(words.get(i)?, 16).ok();
            let gateway = hex(2)?;
            (hex(1)? == 0 && gateway != 0).then(|| (words[0].to_owned(), Ipv4Addr::from(gateway.to_ne_bytes()), words.get(6).and_then(|m| m.parse().ok()).unwrap_or(0)))
        })
        .collect();
    out.sort_by_key(|(_, _, metric)| *metric);
    out
}

fn dns_servers() -> Vec<IpAddr> {
    let servers = |file: &str| -> Vec<IpAddr> {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.lines().filter_map(|line| line.strip_prefix("nameserver")?.trim().parse().ok()).collect()
    };
    // the real ones, not the local helper that asks them
    let real = servers("/run/systemd/resolve/resolv.conf");
    if real.is_empty() {
        servers("/etc/resolv.conf")
    } else {
        real
    }
}

pub fn adapters() -> Vec<AdapterInfo> {
    let (addresses, gateways, dns) = (addresses(), gateways(), dns_servers());
    let mut out: Vec<AdapterInfo> = names(CLASS)
        .into_iter()
        .map(|name| {
            let made = is_made(&name);
            let kind = match () {
                _ if name == "lo" => "loopback",
                _ if is_wireless(&name) => "Wi-Fi",
                _ if name.starts_with("tun") || name.starts_with("wg") || name.starts_with("tap") => "VPN",
                _ if name.starts_with("ww") => "mobile",
                _ => "Ethernet",
            };
            let speed = (speed_mbits(&name) * 1e6) as u64;
            let driver = std::fs::read_link(format!("{CLASS}/{name}/device/driver")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
            let own = addresses.get(&name).cloned().unwrap_or_default();
            let ways: Vec<IpAddr> = gateways.iter().filter(|(on, ..)| *on == name).map(|(_, ip, _)| IpAddr::V4(*ip)).collect();
            AdapterInfo {
                description: match (&driver, made) {
                    (Some(driver), _) => format!("{kind} ({driver})"),
                    (None, true) => "virtual adapter".to_owned(),
                    (None, false) => kind.to_owned(),
                },
                kind: kind.to_owned(),
                up: is_up(&name),
                mac: read(format!("{CLASS}/{name}/address")).unwrap_or_default().to_uppercase().replace(':', "-"),
                tx_speed_bps: speed,
                rx_speed_bps: speed,
                dhcp: false,
                dns_suffix: String::new(),
                addresses: own.iter().map(|(ip, _)| *ip).collect(),
                networks: own.iter().filter_map(|(ip, bits)| if let IpAddr::V4(ip) = ip { Some((*ip, *bits)) } else { None }).collect(),
                dns_servers: if ways.is_empty() { Vec::new() } else { dns.clone() },
                gateways: ways,
                dhcp_server: None,
                name,
            }
        })
        .collect();
    out.sort_by_key(|a| (!a.up, a.gateways.is_empty(), a.name.clone()));
    out
}

/// The Wi-Fi link, as far as `iw` is installed; else only its strength.
pub fn wifi() -> Option<WifiInfo> {
    let name = names(CLASS).into_iter().find(|name| is_wireless(name) && is_up(name))?;
    let strength = std::fs::read_to_string("/proc/net/wireless").ok().and_then(|text| {
        let line = text.lines().find(|line| line.trim_start().starts_with(&format!("{name}:")))?.to_owned();
        line.split_whitespace().nth(2)?.trim_end_matches('.').parse::<f32>().ok()
    });
    let mut wifi = WifiInfo { interface: name.clone(), signal_pct: strength.map(|q| (q / 70.0 * 100.0).clamp(0.0, 100.0) as u32).unwrap_or(0), ..WifiInfo::default() };
    if let Some(link) = told("iw", &["dev", &name, "link"]) {
        let value = |key: &str| link.lines().find_map(|line| line.trim().strip_prefix(key)).map(|v| v.trim().to_owned()).unwrap_or_default();
        let rate = |key: &str| value(key).split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        wifi.ssid = value("SSID:");
        wifi.bssid = link.strip_prefix("Connected to ").and_then(|rest| rest.split_whitespace().next()).unwrap_or_default().to_owned();
        (wifi.rx_rate_mbps, wifi.tx_rate_mbps) = (rate("rx bitrate:"), rate("tx bitrate:"));
        let both = value("rx bitrate:") + &value("tx bitrate:");
        let known = [("EHT", "802.11be (Wi-Fi 7)"), ("HE-", "802.11ax (Wi-Fi 6)"), ("VHT", "802.11ac (Wi-Fi 5)"), ("MCS", "802.11n (Wi-Fi 4)")];
        wifi.phy = known.iter().find(|(mark, _)| both.contains(mark)).map(|(_, name)| (*name).to_owned()).unwrap_or_default();
    }
    Some(wifi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn addresses_of_the_kernel_are_read() {
        assert_eq!(address("0100007F:1F90"), Some((IpAddr::from([127, 0, 0, 1]), 8080)));
        assert_eq!(address("00000000000000000000000001000000:0016"), Some(("::1".parse().unwrap(), 22)));
        assert_eq!(address("nonsense"), None);
    }

    #[test]
    fn sees_its_own_sockets() {
        let waiting = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = waiting.local_addr().unwrap().port();
        let asking = TcpStream::connect(("127.0.0.1", at)).unwrap();
        let from = asking.local_addr().unwrap().port();
        let _answered = waiting.accept().unwrap();
        let mine: Vec<ConnSample> = connections().into_iter().filter(|c| c.pid == std::process::id()).collect();
        let listener = mine.iter().find(|c| c.tcp && c.local_port == at && c.remote.is_none()).expect("the waiting port");
        assert_eq!((listener.state.as_str(), listener.established), ("listening", false));
        let link = mine.iter().find(|c| c.local_port == from && c.remote.is_some()).expect("the open connection");
        assert_eq!((link.remote_port, link.established), (at, true));
    }

    #[test]
    fn lists_adapters() {
        let adapters = adapters();
        let own = adapters.iter().find(|a| a.kind == "loopback").unwrap();
        assert!(own.addresses.contains(&IpAddr::from([127, 0, 0, 1])));
        println!("{:#?}\n{:?}\n{:?}", adapters, if_table(), gateways());
    }
}
