//! A PC without anybody's name on it, for the pictures in the guide (feature `samples`, `PULSE_DEMO`):
//! the readings are the real ones, but names, addresses, serial numbers and the programs of the
//! person at the PC are replaced.

use std::borrow::Cow;
use std::net::IpAddr;

use crate::snapshot::{Snapshot, StaticInfo};

pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PULSE_DEMO").is_some())
}

pub fn info(info: &mut StaticInfo) {
    if !on() {
        return;
    }
    info.host = "STUDIO-PC".to_owned();
    info.user = "demo".to_owned();
    info.history_path = r"C:\Users\demo\Desktop\Pulse-data\history.bin".to_owned();
    for module in &mut info.smbios.memory {
        module.serial = "2F41A0C7".to_owned();
    }
}

const PROGRAMS: [&str; 16] = [
    "Code", "blender", "Spotify", "steam", "obs64", "OneDrive", "node", "git", "Notion", "Slack", "Figma", "WindowsTerminal", "Photoshop", "powershell", "java", "Everything",
];
/// Parts of Windows and programs that nearly every PC has keep their names.
const COMMON: [&str; 44] = [
    "system", "registry", "svchost", "explorer", "dwm", "csrss", "lsass", "services", "winlogon", "wininit", "smss", "chrome", "msedge", "msedgewebview2", "discord", "searchhost",
    "shellexperiencehost", "startmenuexperiencehost", "runtimebroker", "msmpeng", "audiodg", "fontdrvhost", "conhost", "securityhealthsystray", "taskhostw", "sihost", "ctfmon", "dllhost",
    "wmiprvse", "spoolsv", "idle", "system idle process", "memory compression", "pulse", "python", "nvdisplay.container", "wudfhost", "searchindexer", "textinputhost", "systemsettings",
    "applicationframehost", "taskmgr", "secure system", "lockapp",
];

/// `PULSE_DEMO` may name further programs that keep their names, with commas between them.
fn kept(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| std::env::var("PULSE_DEMO").unwrap_or_default().split(',').map(|n| n.trim().to_lowercase()).collect());
    names.iter().any(|n| *n == name.to_lowercase())
}

/// The same program always gets the same other name.
pub fn program(name: &str) -> String {
    if !on() || COMMON.contains(&name.to_ascii_lowercase().as_str()) || PROGRAMS.contains(&name) || kept(name) {
        return name.to_owned();
    }
    let sum = name.bytes().fold(7u32, |sum, b| sum.wrapping_mul(31).wrapping_add(b.to_ascii_lowercase() as u32));
    PROGRAMS[sum as usize % PROGRAMS.len()].to_owned()
}

/// The program file of a process as the pictures may show it: no folder of a person, and a made-up
/// one for a made-up name.
pub fn file(real: String) -> String {
    if !on() {
        return real;
    }
    let lower = real.to_lowercase();
    let public = lower.starts_with(r"c:\windows\") || lower.starts_with(r"c:\program files");
    let stem = real.rsplit('\\').next().unwrap_or_default();
    let stem = stem.strip_suffix(".exe").unwrap_or(stem);
    let name = program(stem);
    if public && name == stem && !kept(stem) {
        return real;
    }
    format!(r"C:\Program Files\{name}\{name}.exe")
}

/// Command lines name files and accounts: only what tells the parts of a browser apart is left.
pub fn command_line(real: String) -> String {
    if !on() {
        return real;
    }
    if real.to_lowercase().contains("python") {
        return "python.exe train.py --epochs 40".to_owned();
    }
    let words = real.split_whitespace().filter(|word| ["--type=", "--extension-process", "--utility-sub-type="].iter().any(|start| word.starts_with(start)));
    words.fold("program.exe".to_owned(), |line, word| line + " " + word)
}

/// Throwaway folders stand in for those of a person: `PULSE_DEMO_HOME` and `PULSE_CLEAN_ROOT` are
/// written the way they would look on another PC.
pub fn shown(words: String) -> String {
    if !on() {
        return words;
    }
    let places = [("PULSE_DEMO_HOME", r"C:\Users\demo"), ("PULSE_CLEAN_ROOT", r"C:\Users\demo\AppData\Local\Temp")];
    for (variable, instead) in places {
        if let Some(rest) = std::env::var(variable).ok().and_then(|folder| words.strip_prefix(&folder).map(str::to_owned)) {
            return instead.to_owned() + &rest;
        }
    }
    words
}

pub fn folder(real: &str) -> &str {
    if on() {
        r"C:\Users\demo\Projects\image-model"
    } else {
        real
    }
}

/// The time zone and the country of a PC in Berlin.
pub fn whereabouts() -> (String, String) {
    if std::env::var_os("PULSE_SAMPLE_NOWHERE").is_some() {
        return ("Etc/UTC".to_owned(), String::new());
    }
    ("(UTC+01:00) Amsterdam, Berlin, Bern, Rome, Stockholm, Vienna".to_owned(), "DE".to_owned())
}

fn address(real: IpAddr, last: u8) -> IpAddr {
    match real {
        IpAddr::V4(v4) if v4.is_loopback() => real,
        IpAddr::V6(v6) if v6.is_loopback() => real,
        _ => IpAddr::from([192, 168, 1, last]),
    }
}

pub fn snapshot(snap: &mut Snapshot) {
    if !on() {
        return;
    }
    const FAR: [[u8; 4]; 6] = [[1, 1, 1, 1], [8, 8, 8, 8], [140, 82, 121, 4], [104, 16, 132, 229], [151, 101, 1, 140], [13, 107, 42, 14]];
    for process in &mut snap.processes {
        process.name = program(&process.name);
    }
    for gpu in &mut snap.gpus {
        gpu.procs.iter_mut().for_each(|p| p.name = program(&p.name));
    }
    snap.net_apps.iter_mut().for_each(|app| app.name = program(&app.name));
    // the adapter moves what the made-up programs move
    if std::env::var_os("PULSE_SAMPLE_NET").is_some() {
        if let Some(adapter) = snap.nets.first_mut() {
            adapter.rx_bps = Some(snap.net_apps.iter().map(|app| app.down_bps).sum());
            adapter.tx_bps = Some(snap.net_apps.iter().map(|app| app.up_bps).sum());
        }
    }
    for adapter in &mut snap.adapters {
        adapter.mac = "00-15-5D-01-02-03".to_owned();
        adapter.dns_suffix = "home".to_owned();
        adapter.addresses = adapter.addresses.iter().take(1).map(|real| address(*real, 20)).collect();
        adapter.networks = adapter.networks.iter().take(1).map(|_| (std::net::Ipv4Addr::new(192, 168, 1, 20), 24)).collect();
        adapter.gateways = adapter.gateways.iter().take(1).map(|real| address(*real, 1)).collect();
        adapter.dns_servers = adapter.dns_servers.iter().take(1).map(|real| address(*real, 1)).collect();
        adapter.dhcp_server = adapter.dhcp_server.map(|real| address(real, 1));
    }
    if let Some(wifi) = &mut snap.wifi {
        wifi.ssid = "Home".to_owned();
        wifi.bssid = "00:15:5d:0a:0b:0c".to_owned();
    }
    for (i, probe) in snap.net_quality.iter_mut().enumerate().skip(1) {
        probe.target = format!("192.168.1.{i}");
    }
    for (i, link) in snap.connections.iter_mut().enumerate() {
        link.local = address(link.local, 20);
        link.remote = link.remote.map(|real| if address(real, 0) == real { real } else { IpAddr::from(FAR[i % FAR.len()]) });
    }
    // whether this PC saves energy just now says nothing about Pulse
    snap.power.energy_saver = false;
    (snap.power.overlay_mode, snap.power.mode_chosen) = ("Balanced".to_owned(), "Balanced");
    for disk in &mut snap.disks {
        if let Some(health) = &mut disk.health {
            health.serial = "S4DXNX0M000000".to_owned();
        }
    }
}

/// The disk map reads a folder with made-up files and takes it for the drive of Windows.
pub fn real_folder(folder: &str) -> Cow<'_, str> {
    match (std::env::var("PULSE_DEMO_DRIVE"), folder.strip_prefix(r"C:\").or_else(|| folder.strip_prefix(r"c:\"))) {
        (Ok(root), Some(rest)) => Cow::Owned(format!(r"{root}\{rest}").trim_end_matches('\\').to_owned()),
        _ => Cow::Borrowed(folder),
    }
}

pub fn has_drive() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PULSE_DEMO_DRIVE").is_some())
}
