//! What a program can say about networks without asking the system: addresses, services, names.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Condvar, Mutex, Once, OnceLock};

/// Counters of one network interface from the kernel's interface table
/// (`GetIfTable2`): cumulative bytes and packets, errors, queue, link speed.
#[derive(Clone, Debug, Default)]
pub struct IfRow {
    pub luid: u64,
    /// The number Windows gives an adapter for good; 0 on Linux.
    pub guid: u128,
    pub description: String,
    pub up: bool,
    /// A physical adapter; virtual switches and VPN adapters carry traffic that also
    /// passes a physical one, so adding them up would count it twice.
    pub hardware: bool,
    pub in_octets: u64,
    pub out_octets: u64,
    pub in_packets: u64,
    pub out_packets: u64,
    pub in_errors: u64,
    pub in_discards: u64,
    pub out_queue: u64,
    pub rx_speed_bps: u64,
}

/// Adapter rows worth listing: connected ones, and physical ones that are unplugged.
pub fn worth_listing(a: &crate::snapshot::AdapterInfo) -> bool {
    let d = a.description.to_ascii_lowercase();
    a.kind != "loopback" && (a.up || !["virtual", "bluetooth", "miniport", "debug"].iter().any(|w| d.contains(w)))
}

/// Private / loopback / link-local addresses are "local", everything else is "internet".
pub fn is_local(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

// ---- names that were asked for --------------------------------------------------

/// The names programs have looked up, with the addresses they got. They say where a program wanted to go,
/// while the name an address gives itself often only tells whose computer it is.
#[derive(Default)]
struct Asked {
    /// Many names can share an address, so it counts who asked.
    by_program: HashMap<(u32, IpAddr), String>,
    by_address: HashMap<IpAddr, String>,
}

static ASKED: Mutex<Option<Asked>> = Mutex::new(None);

/// A program has looked up a name and got these addresses.
pub fn learn(pid: u32, name: &str, addresses: &[IpAddr]) {
    /// They are learned again soon enough.
    const MOST: usize = 10_000;
    let Ok(mut asked) = ASKED.lock() else { return };
    let asked = asked.get_or_insert_with(Asked::default);
    if asked.by_program.len() > MOST {
        *asked = Asked::default();
    }
    for ip in addresses.iter().filter(|ip| !is_local(ip)) {
        asked.by_program.insert((pid, *ip), name.to_owned());
        asked.by_address.insert(*ip, name.to_owned());
    }
}

/// The name under which a program looked this address up, or else any program.
pub fn asked_name(pid: u32, ip: &IpAddr) -> Option<String> {
    let asked = ASKED.lock().ok()?;
    let asked = asked.as_ref()?;
    asked.by_program.get(&(pid, *ip)).or_else(|| asked.by_address.get(ip)).cloned()
}

// ---- reverse DNS ------------------------------------------------------------

#[derive(Default)]
struct Names {
    known: HashMap<IpAddr, Option<String>>,
    queue: VecDeque<IpAddr>,
}

static NAMES: OnceLock<(Mutex<Names>, Condvar)> = OnceLock::new();
static WORKER: Once = Once::new();

/// Answers the questions one after the other and sleeps while there are none.
fn look_up_names(names: &'static (Mutex<Names>, Condvar)) {
    let (list, asked) = names;
    let Ok(mut list_now) = list.lock() else {
        return;
    };
    loop {
        if let Some(ip) = list_now.queue.pop_front() {
            drop(list_now);
            let name = if is_local(&ip) { None } else { super::net::reverse_lookup(ip) };
            match list.lock() {
                Ok(again) => list_now = again,
                Err(_) => return,
            }
            list_now.known.insert(ip, name);
        } else {
            match asked.wait(list_now) {
                Ok(again) => list_now = again,
                Err(_) => return,
            }
        }
    }
}

/// The host name of an address on the internet, once it is known: the first question starts a
/// search in the background.
pub fn host_name(ip: IpAddr) -> Option<String> {
    if is_local(&ip) {
        return None;
    }
    if let Some(name) = asked_name(0, &ip) {
        return Some(name);
    }
    let names = NAMES.get_or_init(Default::default);
    WORKER.call_once(|| {
        let _ = std::thread::Builder::new().name("rdns".into()).spawn(|| look_up_names(names));
    });
    let mut list = names.0.lock().ok()?;
    if let Some(name) = list.known.get(&ip) {
        return name.clone();
    }
    if !list.queue.contains(&ip) && list.queue.len() < 200 {
        list.queue.push_back(ip);
        names.1.notify_one();
    }
    None
}

// ---- helpers used by the UI -------------------------------------------------

/// Well-known service for a port.
pub fn service_name(port: u16, tcp: bool) -> Option<&'static str> {
    Some(match (port, tcp) {
        (20, true) | (21, true) => "ftp",
        (22, true) => "ssh",
        (23, true) => "telnet",
        (25, true) => "smtp",
        (53, _) => "dns",
        (67, false) | (68, false) => "dhcp",
        (80, true) => "http",
        (88, _) => "kerberos",
        (110, true) => "pop3",
        (123, false) => "ntp",
        (135, true) => "rpc",
        (137, false) | (138, false) => "netbios",
        (139, true) | (445, true) => "smb",
        (143, true) => "imap",
        (161, false) => "snmp",
        (389, _) => "ldap",
        (443, true) => "https",
        (443, false) => "quic / http3",
        (465, true) | (587, true) => "smtp tls",
        (500, false) | (4500, false) => "ipsec",
        (514, false) => "syslog",
        (636, true) => "ldaps",
        (853, _) => "dns over tls",
        (993, true) => "imaps",
        (995, true) => "pop3s",
        (1194, _) => "openvpn",
        (1433, true) => "mssql",
        (1883, true) | (8883, true) => "mqtt",
        (1900, false) => "ssdp",
        (3306, true) => "mysql",
        (3389, _) => "rdp",
        (3478, _) | (3479, _) => "stun / turn",
        (5353, false) => "mdns",
        (5432, true) => "postgres",
        (5900, true) => "vnc",
        (5938, _) => "teamviewer",
        (6379, true) => "redis",
        (8080, true) | (8000, true) | (8008, true) => "http alt",
        (8443, true) => "https alt",
        (9100, true) => "printer",
        (27017, true) => "mongodb",
        (51820, false) => "wireguard",
        _ => return None,
    })
}

/// Where a program runs from: the first thing to check for an unknown uploader.
pub fn program_origin(path: &str) -> &'static str {
    if !cfg!(windows) {
        let below = |places: &[&str]| places.iter().any(|place| path.starts_with(place));
        return match () {
            _ if path.is_empty() => "unknown",
            _ if below(&["/tmp/", "/var/tmp/", "/dev/shm/"]) => "TEMP folder",
            _ if below(&["/snap/", "/var/lib/flatpak/", "/app/"]) => "snap or flatpak",
            _ if below(&["/usr/", "/bin/", "/sbin/", "/lib"]) => "installed by the system",
            _ if below(&["/opt/"]) => "installed in /opt",
            _ if path.contains("/Downloads/") => "Downloads / Desktop",
            _ if below(&["/home/", "/root/"]) => "your home folder",
            _ => "other drive / folder",
        };
    }
    let p = path.to_ascii_lowercase();
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned()).to_ascii_lowercase();
    if p.is_empty() {
        "unknown"
    } else if p.starts_with(&windir) {
        "Windows"
    } else if p.contains("\\windowsapps\\") {
        "Microsoft Store app"
    } else if p.contains("\\program files") {
        "Program Files"
    } else if p.contains("\\temp\\") || p.contains("\\tmp\\") {
        "TEMP folder"
    } else if p.contains("\\appdata\\local\\") || p.contains("\\appdata\\roaming\\") {
        "user profile (AppData)"
    } else if p.contains("\\downloads\\") || p.contains("\\desktop\\") {
        "Downloads / Desktop"
    } else if p.starts_with("c:\\users\\") {
        "user profile"
    } else if p.starts_with("\\\\") {
        "network share"
    } else {
        "other drive / folder"
    }
}

