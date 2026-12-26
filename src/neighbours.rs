//! Who else is in the network of this PC: every device with its name and its maker, and a message when
//! a new one joins. Pulse sends one small question to every address of the network. Whoever is there
//! has to answer at least with its hardware address; many also say what they are called. Nothing is
//! asked before the user has agreed for this network, and nothing leaves it.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::alerts::{self, Level};
use crate::engine::{self, Services};
use crate::icons::Icon;
use crate::snapshot::{AdapterInfo, Snapshot, WifiInfo};
use crate::sources::{lan, net};
use crate::{makers, when};

pub type Mac = [u8; 6];

pub fn parse_mac(text: &str) -> Option<Mac> {
    let mut parts = text.split([':', '-']);
    let mut mac = [0; 6];
    for byte in &mut mac {
        *byte = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    parts.next().is_none().then_some(mac)
}

pub fn mac_text(mac: Mac) -> String {
    mac.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(":")
}

/// One line of the table of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub ip: Ipv4Addr,
    pub mac: Mac,
    /// Whether it is there right now, as far as that is known.
    pub answers: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Router,
    ThisPc,
    Computer,
    Phone,
    Tv,
    Speaker,
    Printer,
    Storage,
    Camera,
    Console,
    Smart,
    Virtual,
    #[default]
    Unknown,
}

impl Kind {
    const ALL: [(Kind, &'static str, &'static str, Icon); 13] = [
        (Kind::Router, "router", "router", Icon::Net),
        (Kind::ThisPc, "this", "this PC", Icon::Windows),
        (Kind::Computer, "computer", "computer", Icon::Fps),
        (Kind::Phone, "phone", "phone or tablet", Icon::Phone),
        (Kind::Tv, "tv", "TV", Icon::Tv),
        (Kind::Speaker, "speaker", "speaker", Icon::Speaker),
        (Kind::Printer, "printer", "printer", Icon::Printer),
        (Kind::Storage, "storage", "network drive", Icon::Database),
        (Kind::Camera, "camera", "camera", Icon::Camera),
        (Kind::Console, "console", "game console", Icon::Gamepad),
        (Kind::Smart, "smart", "smart home", Icon::Bulb),
        (Kind::Virtual, "virtual", "virtual machine", Icon::Cube),
        (Kind::Unknown, "", "device", Icon::Dot),
    ];

    fn row(self) -> (Kind, &'static str, &'static str, Icon) {
        Self::ALL.into_iter().find(|row| row.0 == self).unwrap_or(Self::ALL[12])
    }

    fn key(self) -> &'static str {
        self.row().1
    }

    fn from_key(key: &str) -> Kind {
        Self::ALL.into_iter().find(|row| row.1 == key).map_or(Kind::Unknown, |row| row.0)
    }

    pub fn word(self) -> &'static str {
        self.row().2
    }

    pub fn icon(self) -> Icon {
        self.row().3
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub mac: Mac,
    pub ip: Ipv4Addr,
    pub kind: Kind,
    /// What it calls itself, and what the user calls it.
    pub says: String,
    pub named: String,
    pub model: String,
    pub maker: String,
    /// What it offers to others, in words.
    pub offers: Vec<String>,
    pub first: f64,
    pub last: f64,
    pub here: bool,
    /// Was there at the first look, or the user has said so.
    pub known: bool,
}

impl Default for Device {
    fn default() -> Self {
        Device {
            mac: [0; 6],
            ip: Ipv4Addr::UNSPECIFIED,
            kind: Kind::Unknown,
            says: String::new(),
            named: String::new(),
            model: String::new(),
            maker: String::new(),
            offers: Vec::new(),
            first: 0.0,
            last: 0.0,
            here: false,
            known: false,
        }
    }
}

impl Device {
    pub fn name(&self) -> String {
        let own = [&self.named, &self.says].into_iter().find(|name| !name.is_empty());
        match own {
            Some(name) => name.clone(),
            None if !self.model.is_empty() => self.model.clone(),
            None if !self.maker.is_empty() && self.kind == Kind::Unknown => format!("{} device", self.maker),
            None if !self.maker.is_empty() => format!("{} {}", self.maker, self.kind.word()),
            None if makers::is_private(self.mac) => "Hidden phone or tablet".to_owned(),
            None => "Unknown device".to_owned(),
        }
    }

    pub fn maker_words(&self) -> &str {
        match self.maker.as_str() {
            "" if makers::is_private(self.mac) => "hides it",
            "" => "not listed",
            maker => maker,
        }
    }
}

/// A network the user has let Pulse look into.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// The hardware address of its router, else its range.
    pub id: String,
    pub name: String,
    /// Tell when a new device joins.
    pub watched: bool,
    /// When all of its addresses were asked last.
    pub searched: f64,
    pub devices: Vec<Device>,
}

impl Place {
    pub fn here(&self) -> usize {
        self.devices.iter().filter(|device| device.here).count()
    }

    fn sort(&mut self) {
        let rank = |device: &Device| (!device.here, !matches!(device.kind, Kind::Router), device.kind != Kind::ThisPc);
        self.devices.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| u32::from(a.ip).cmp(&u32::from(b.ip))));
    }
}

/// The part of the network this PC can ask.
#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    pub own: Ipv4Addr,
    pub bits: u8,
    pub mac: Mac,
    pub gateway: Option<Ipv4Addr>,
    /// The name of the Wi-Fi, else of the adapter.
    pub name: String,
}

impl Net {
    /// The network with the way to the internet; adapters of virtual machines and tunnels are none.
    pub fn of(adapters: &[AdapterInfo], wifi: Option<&WifiInfo>) -> Option<Net> {
        const MADE_UP: [&str; 9] = ["virtual", "hyper-v", "vpn", "tap-", "wireguard", "tunnel", "vmware", "virtualbox", "docker"];
        adapters.iter().filter(|adapter| adapter.up && !adapter.gateways.is_empty()).find_map(|adapter| {
            let words = adapter.description.to_lowercase();
            if adapter.kind == "VPN" || MADE_UP.iter().any(|word| words.contains(word)) {
                return None;
            }
            let gateway = adapter.gateways.iter().find_map(|ip| if let IpAddr::V4(ip) = ip { Some(*ip) } else { None });
            let (own, bits) = adapter.networks.iter().copied().find(|(ip, bits)| net::is_local(&IpAddr::V4(*ip)) && (8..=30).contains(bits))?;
            let wifi = wifi.filter(|wifi| wifi.interface == adapter.description || wifi.interface == adapter.name).map(|wifi| wifi.ssid.trim()).filter(|name| !name.is_empty());
            Some(Net { own, bits, mac: parse_mac(&adapter.mac)?, gateway, name: wifi.unwrap_or(&adapter.name).to_owned() })
        })
    }

    /// A very large network is only asked around the address of this PC.
    fn part(&self) -> u8 {
        if self.bits < 22 { 24 } else { self.bits }
    }

    pub fn is_cut(&self) -> bool {
        self.part() != self.bits
    }

    fn range(&self) -> (u32, u32) {
        let hosts = (1u32 << (32 - self.part())) - 1;
        let first = u32::from(self.own) & !hosts;
        (first + 1, first + hosts - 1)
    }

    /// How many addresses are asked.
    pub fn count(&self) -> u32 {
        let (first, last) = self.range();
        last - first + 1
    }

    fn hosts(&self) -> impl Iterator<Item = Ipv4Addr> {
        let (first, last) = self.range();
        (first..=last).map(Ipv4Addr::from)
    }

    fn contains(&self, ip: Ipv4Addr) -> bool {
        let mask = u32::MAX << (32 - u32::from(self.bits));
        u32::from(ip) & mask == u32::from(self.own) & mask
    }

    /// "192.168.1.0/24"
    pub fn words(&self) -> String {
        let mask = u32::MAX << (32 - u32::from(self.bits));
        format!("{}/{}", Ipv4Addr::from(u32::from(self.own) & mask), self.bits)
    }

    fn id(&self, table: &[Entry]) -> String {
        let router = self.gateway.and_then(|gateway| table.iter().find(|entry| entry.ip == gateway));
        router.map_or_else(|| self.words(), |entry| mac_text(entry.mac))
    }
}

// ---- what the devices say -----------------------------------------------------------------

/// What one address has answered.
#[derive(Clone, Debug, Default, PartialEq)]
struct Found {
    /// The name in the Windows network, in Apple's way of finding things, from the router, and the one
    /// written for people.
    netbios: String,
    host: String,
    dns: String,
    title: String,
    model: String,
    maker: String,
    services: Vec<String>,
    /// Where it describes itself.
    description: Option<String>,
}

impl Found {
    fn says(&self) -> String {
        // "KITCHEN-PC" is the name somebody gave it; "Samsung TV [Living room]" is even better
        [&self.title, &self.netbios, &self.host, &self.dns].into_iter().find(|name| !name.is_empty()).cloned().unwrap_or_default()
    }

    fn serves(&mut self, service: &str) {
        if !self.services.iter().any(|known| known == service) {
            self.services.push(service.to_owned());
        }
    }
}

/// "What are you called?" in the way of old Windows networks; every address gets this one.
const NAME_QUESTION: [u8; 50] = {
    let mut question = [0u8; 50];
    (question[0], question[1]) = (0x50, 0x4C);
    question[5] = 1;
    question[12] = 32;
    // the name "*" written in half bytes
    (question[13], question[14]) = (b'C', b'K');
    let mut at = 15;
    while at < 45 {
        question[at] = b'A';
        at += 1;
    }
    (question[47], question[49]) = (0x21, 1);
    question
};

/// The name of the computer in its answer.
fn netbios_name(answer: &[u8]) -> Option<String> {
    if answer.get(..2)? != [0x50, 0x4C] || answer.get(46..48)? != [0, 0x21] {
        return None;
    }
    let count = *answer.get(56)? as usize;
    (0..count).find_map(|n| {
        let entry = answer.get(57 + n * 18..75 + n * 18)?;
        // the plain name of the machine, not that of its group
        let single = entry[16] & 0x80 == 0;
        let name = String::from_utf8_lossy(&entry[..15]).trim_matches(['\0', ' ']).to_owned();
        (entry[15] == 0 && single && !name.is_empty()).then_some(name)
    })
}

/// What is asked for in Apple's way (mDNS), and the words for it.
const OFFERS: [(&str, &str); 19] = [
    ("_googlecast", "Google Cast"),
    ("_airplay", "AirPlay"),
    ("_raop", "AirPlay sound"),
    ("_androidtvremote2", "Android TV"),
    ("_amzn-wplay", "Fire TV"),
    ("_spotify-connect", "Spotify"),
    ("_sonos", "Sonos"),
    ("_ipp", "printing"),
    ("_ipps", "printing"),
    ("_printer", "printing"),
    ("_pdl-datastream", "printing"),
    ("_hap", "HomeKit"),
    ("_matter", "Matter"),
    ("_companion-link", "Apple device"),
    ("_workstation", "computer"),
    ("_smb", "shared folders"),
    ("_ssh", "SSH"),
    ("_http", "web page"),
    ("_device-info", ""),
];

/// One question for all of them; the answers come straight back to this PC.
fn service_question() -> Vec<u8> {
    let mut question = vec![0, 0, 0, 0, 0, OFFERS.len() as u8, 0, 0, 0, 0, 0, 0];
    for (service, _) in OFFERS {
        for label in [service, "_tcp", "local"] {
            question.push(label.len() as u8);
            question.extend(label.as_bytes());
        }
        // asks for names (12), in the net (1), with the answer only to the one who asks (0x80)
        question.extend([0, 0, 12, 0x80, 1]);
    }
    question
}

/// A name in a DNS message as its parts. Names may point back to where they stood before.
fn dns_name(message: &[u8], at: &mut usize) -> Option<Vec<String>> {
    let (mut parts, mut here, mut jumped) = (Vec::new(), *at, false);
    for _ in 0..64 {
        let length = *message.get(here)? as usize;
        match length {
            0 => {
                if !jumped {
                    *at = here + 1;
                }
                return Some(parts);
            }
            0xC0.. => {
                let to = (length & 0x3F) << 8 | *message.get(here + 1)? as usize;
                if !jumped {
                    *at = here + 2;
                }
                jumped = true;
                here = to;
            }
            _ => {
                parts.push(String::from_utf8_lossy(message.get(here + 1..here + 1 + length)?).into_owned());
                here += 1 + length;
            }
        }
    }
    None
}

/// Reads what a device says about its services into `found`.
fn read_services(message: &[u8], found: &mut Found) -> Option<()> {
    let pair = |at: usize| Some(u16::from_be_bytes([*message.get(at)?, *message.get(at + 1)?]) as usize);
    if pair(2)? & 0x8000 == 0 {
        return None;
    }
    let mut at = 12;
    for _ in 0..pair(4)? {
        dns_name(message, &mut at)?;
        at += 4;
    }
    for _ in 0..(pair(6)? + pair(8)? + pair(10)?).min(400) {
        let name = dns_name(message, &mut at)?;
        let (kind, length) = (pair(at)?, pair(at + 8)?);
        let mut data = at + 10;
        at = data + length;
        if at > message.len() {
            return None;
        }
        match kind {
            // a service and who offers it
            12 => {
                let offered = dns_name(message, &mut data)?;
                if let (Some(service), Some(who)) = (name.first().filter(|name| name.starts_with('_')), offered.first()) {
                    found.serves(service);
                    if found.title.is_empty() && matches!(service.as_str(), "_airplay" | "_companion-link" | "_ipp" | "_ipps" | "_printer" | "_smb" | "_androidtvremote2" | "_sonos" | "_hap") {
                        found.title = who.clone();
                    }
                }
            }
            // "key=value" pairs
            16 => {
                let mut rest = message.get(data..at)?;
                while let Some((length, after)) = rest.split_first() {
                    let Some(words) = after.get(..*length as usize) else { break };
                    rest = &after[*length as usize..];
                    let words = String::from_utf8_lossy(words);
                    let Some((key, value)) = words.split_once('=').filter(|(_, value)| !value.is_empty()) else { continue };
                    match key {
                        // a name for people beats every other
                        "fn" => found.title = value.to_owned(),
                        "ty" | "md" | "am" | "model" if found.model.is_empty() => found.model = value.to_owned(),
                        _ => {}
                    }
                }
            }
            // the name of the computer
            1 | 28 => {
                if let Some(host) = name.first().filter(|_| name.last().is_some_and(|end| end == "local")) {
                    found.host.clone_from(host);
                }
            }
            _ => {}
        }
    }
    Some(())
}

/// Media devices and routers answer to this with the place of their description.
const DEVICE_QUESTION: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: upnp:rootdevice\r\n\r\n";

fn description_place(answer: &[u8], from: Ipv4Addr) -> Option<String> {
    let text = std::str::from_utf8(answer).ok()?;
    let place = text.lines().find_map(|line| line.split_once(':').filter(|(key, _)| key.trim().eq_ignore_ascii_case("location")).map(|(_, value)| value.trim()))?;
    // nobody sends Pulse to somebody else
    place.strip_prefix("http://")?.starts_with(&from.to_string()).then(|| place.to_owned())
}

/// The text between `<tag>` and `</tag>`.
fn between(text: &str, tag: &str) -> Option<String> {
    let (_, rest) = text.split_once(&format!("<{tag}>"))?;
    let (inside, _) = rest.split_once(&format!("</{tag}>"))?;
    let words = inside.trim().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&");
    (!words.is_empty() && words.len() < 200).then_some(words)
}

/// Reads the description a device offers in its own network.
fn read_description(place: &str) -> Option<String> {
    let rest = place.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let to: SocketAddr = if host.contains(':') { host.parse().ok()? } else { format!("{host}:80").parse().ok()? };
    let patience = Duration::from_millis(1200);
    let mut line = TcpStream::connect_timeout(&to, patience).ok()?;
    line.set_read_timeout(Some(patience)).ok()?;
    line.set_write_timeout(Some(patience)).ok()?;
    line.write_all(format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let (mut text, mut part, begun) = (Vec::new(), [0u8; 4096], Instant::now());
    while text.len() < 64 << 10 && begun.elapsed() < Duration::from_secs(3) {
        match line.read(&mut part) {
            Ok(length @ 1..) => text.extend_from_slice(&part[..length]),
            _ => break,
        }
    }
    Some(String::from_utf8_lossy(&text).into_owned())
}

fn is_name_of(text: &str, words: &[&str]) -> bool {
    let text = text.to_lowercase();
    words.iter().any(|word| text.contains(word))
}

/// What a device is, from what it offers, what it is called and who made it.
fn kind_of(net: &Net, ip: Ipv4Addr, mac: Mac, maker: &str, found: &Found) -> Kind {
    let serves = |names: &[&str]| found.services.iter().any(|service| names.contains(&service.as_str()));
    let called = format!("{} {} {} {} {}", found.title, found.model, found.netbios, found.host, found.dns);
    if ip == net.own {
        return Kind::ThisPc;
    }
    if net.gateway == Some(ip) {
        return Kind::Router;
    }
    let by_words = [
        (Kind::Printer, serves(&["_ipp", "_ipps", "_printer", "_pdl-datastream"]) || is_name_of(&called, &["printer", "laserjet", "officejet", "deskjet", "epson", "pixma"])),
        (Kind::Console, is_name_of(&called, &["playstation", "xbox", "nintendo", "ps4", "ps5"])),
        (Kind::Speaker, serves(&["_sonos"]) || is_name_of(&called, &["homepod", "speaker", "soundbar", "echo dot", "sonos", "google home", "nest mini"])),
        (Kind::Tv, serves(&["_androidtvremote2", "_amzn-wplay"]) || is_name_of(&called, &["tv", "chromecast", "bravia", "shield", "roku", "set-top"])),
        (Kind::Phone, is_name_of(&called, &["iphone", "ipad", "galaxy", "android", "pixel", "redmi", "oneplus", "oppo", "vivo", "phone", "realme"])),
        (Kind::Computer, is_name_of(&called, &["macbook", "imac", "laptop", "desktop", "-pc", "pc-", "notebook", "thinkpad", "workstation"])),
        (Kind::Storage, is_name_of(&called, &["nas", "diskstation", "synology", "qnap", "mycloud"])),
        (Kind::Smart, serves(&["_hap", "_matter"]) || is_name_of(&called, &["shelly", "tasmota", "esp_", "esp-", "smartplug", "bulb", "hue bridge"])),
        (Kind::Speaker, serves(&["_spotify-connect", "_raop"]) && !serves(&["_companion-link"])),
        (Kind::Tv, serves(&["_googlecast"])),
        (Kind::Computer, serves(&["_workstation", "_smb", "_ssh"]) || !found.netbios.is_empty()),
    ];
    if let Some((kind, _)) = by_words.into_iter().find(|(_, fits)| *fits) {
        return kind;
    }
    const BY_MAKER: [(Kind, &[&str]); 10] = [
        (Kind::Virtual, &["(virtual)"]),
        (Kind::Smart, &["Espressif", "Tuya", "Shelly", "Midea", "Haier", "Philips Hue", "AltoBeam", "Bouffalo", "Beken", "Allterco", "Broadlink", "Gree"]),
        (Kind::Camera, &["Hikvision", "Dahua", "EZVIZ", "Reolink", "Axis Communications", "Uniview"]),
        (Kind::Storage, &["Synology", "QNAP", "Western Digital", "Asustor"]),
        (Kind::Printer, &["Canon", "Epson", "Brother", "Lexmark", "Kyocera", "Ricoh", "Xerox", "Konica"]),
        (Kind::Console, &["Nintendo", "Sony PlayStation"]),
        (Kind::Speaker, &["Sonos", "Bose", "Harman"]),
        (Kind::Tv, &["Roku", "TCL", "Hisense", "Vizio", "Skyworth", "Humax"]),
        (Kind::Router, &["TP-Link", "D-Link", "NETGEAR", "Tenda", "ZTE", "FiberHome", "Ubiquiti", "MikroTik", "Fritz!Box", "Zyxel", "Ruijie", "Mercury", "Sagemcom", "Arcadyan", "eero"]),
        (Kind::Phone, &["Apple", "Samsung", "Xiaomi", "OPPO", "vivo", "realme", "Honor", "TECNO", "Infinix", "itel", "Motorola", "OnePlus", "HMD", "Google", "Huawei"]),
    ];
    const COMPUTERS: [&str; 18] = [
        "Dell", "HP", "Lenovo", "ASUS", "MSI", "Gigabyte", "Intel", "AzureWave", "Lite-On", "Realtek", "Foxconn", "Compal", "Quanta", "Wistron", "Pegatron", "Acer", "Raspberry Pi", "Microsoft",
    ];
    if let Some((kind, _)) = BY_MAKER.into_iter().find(|(_, makers)| makers.iter().any(|word| maker.contains(word))) {
        return kind;
    }
    if COMPUTERS.iter().any(|word| maker.starts_with(word)) {
        return Kind::Computer;
    }
    if makers::is_private(mac) { Kind::Phone } else { Kind::Unknown }
}

// ---- the search ---------------------------------------------------------------------------

/// How long the answers are waited for, and how long the table of the system needs to be sure.
const LISTEN: Duration = Duration::from_secs(4);
const CERTAIN: Duration = Duration::from_secs(9);
/// Somebody who does not answer at once may only be asleep.
const PATIENCE_S: f64 = 900.0;

/// Asks everybody and listens. `tell` hears how far it is and who is there so far.
fn ask_around(net: &Net, mut tell: impl FnMut(f32, &[Entry])) -> std::io::Result<HashMap<Ipv4Addr, Found>> {
    let socket = UdpSocket::bind((net.own, 0))?;
    socket.set_nonblocking(true)?;
    let mut found: HashMap<Ipv4Addr, Found> = HashMap::new();
    let mut packet = [0u8; 9000];
    let mut listen = |found: &mut HashMap<Ipv4Addr, Found>| loop {
        match socket.recv_from(&mut packet) {
            Ok((length, SocketAddr::V4(from))) if net.contains(*from.ip()) => {
                let (answer, ip) = (&packet[..length], *from.ip());
                let known = found.entry(ip).or_default();
                match from.port() {
                    137 => known.netbios = netbios_name(answer).unwrap_or_default(),
                    5353 => {
                        read_services(answer, known);
                    }
                    _ => known.description = description_place(answer, ip).or(known.description.take()),
                }
            }
            Ok(_) => {}
            // "nobody listens there" comes back this way on Windows: the next answer may be fine
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            Err(_) => break,
        }
    };
    let begun = Instant::now();
    let everybody = |socket: &UdpSocket| {
        let _ = socket.send_to(&service_question(), (Ipv4Addr::new(224, 0, 0, 251), 5353));
        let _ = socket.send_to(DEVICE_QUESTION.as_bytes(), (Ipv4Addr::new(239, 255, 255, 250), 1900));
    };
    everybody(&socket);
    for (n, host) in net.hosts().filter(|host| *host != net.own).enumerate() {
        let _ = socket.send_to(&NAME_QUESTION, (host, 137));
        if n % 8 == 7 {
            listen(&mut found);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let mut again = false;
    while begun.elapsed() < LISTEN {
        listen(&mut found);
        if !again && begun.elapsed() > Duration::from_millis(1500) {
            again = true;
            everybody(&socket);
        }
        tell(begun.elapsed().as_secs_f32() / CERTAIN.as_secs_f32(), &lan::table());
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(found)
}

/// Names from the router, and the descriptions that devices offer; both may take long.
fn look_up(found: &mut HashMap<Ipv4Addr, Found>, there: &[Ipv4Addr], until: Instant) {
    enum Answer {
        Name(Ipv4Addr, String),
        About(Ipv4Addr, String),
    }
    let (tell, answers) = mpsc::channel();
    let jobs: Vec<(Ipv4Addr, Option<String>)> = there
        .iter()
        .map(|ip| (*ip, None))
        .chain(found.iter().filter_map(|(ip, known)| Some((*ip, Some(known.description.clone()?)))))
        .collect();
    let jobs = Arc::new(Mutex::new(jobs));
    for _ in 0..12 {
        let (jobs, tell) = (Arc::clone(&jobs), tell.clone());
        let _ = std::thread::Builder::new().name("names of devices".to_owned()).stack_size(256 << 10).spawn(move || loop {
            let Some((ip, place)) = jobs.lock().ok().and_then(|mut jobs| jobs.pop()) else { return };
            if Instant::now() > until {
                return;
            }
            let answer = match place {
                Some(place) => read_description(&place).map(|text| Answer::About(ip, text)),
                None => net::reverse_lookup(IpAddr::V4(ip)).map(|name| Answer::Name(ip, name)),
            };
            if answer.is_some_and(|answer| tell.send(answer).is_err()) {
                return;
            }
        });
    }
    drop(tell);
    while let Ok(answer) = answers.recv_timeout(until.saturating_duration_since(Instant::now())) {
        match answer {
            Answer::Name(ip, name) => {
                // "galaxy-s21.home" is "galaxy-s21"; an address written out is no name
                let first = name.split('.').next().unwrap_or("").to_owned();
                if !first.is_empty() && !first.bytes().all(|b| b.is_ascii_digit()) {
                    found.entry(ip).or_default().dns = first;
                }
            }
            Answer::About(ip, text) => {
                let known = found.entry(ip).or_default();
                if known.title.is_empty() {
                    known.title = between(&text, "friendlyName").unwrap_or_default();
                }
                if known.model.is_empty() {
                    known.model = between(&text, "modelName").unwrap_or_default();
                }
                known.maker = between(&text, "manufacturer").unwrap_or_default();
            }
        }
    }
}

/// Makes a device of what is known; `before` is what was known of it.
fn device(net: &Net, entry: Entry, maker: Option<String>, found: &Found, before: Option<&Device>, now: f64) -> Device {
    let mut one = before.cloned().unwrap_or(Device { mac: entry.mac, first: now, ..Device::default() });
    one.ip = entry.ip;
    one.maker = maker.or_else(|| Some(found.maker.clone()).filter(|maker| !maker.is_empty())).unwrap_or(one.maker);
    let says = found.says();
    if !says.is_empty() {
        one.says = says;
    }
    if !found.model.is_empty() {
        one.model.clone_from(&found.model);
    }
    let kind = kind_of(net, entry.ip, entry.mac, &one.maker, found);
    // a guess from fewer answers than last time is no better one
    if one.kind == Kind::Unknown || !found.services.is_empty() || !found.says().is_empty() || matches!(kind, Kind::Router | Kind::ThisPc) {
        one.kind = kind;
    }
    for word in OFFERS.iter().filter(|(service, word)| !word.is_empty() && found.services.iter().any(|known| known == service)).map(|(_, word)| *word) {
        if !one.offers.iter().any(|known| known == word) {
            one.offers.push(word.to_owned());
        }
    }
    one.last = now;
    one.here = true;
    one
}

/// Takes over who has answered; returns the ones that were never there before.
fn conclude(place: &mut Place, net: &Net, table: &[Entry], found: &HashMap<Ipv4Addr, Found>, own_name: &str, now: f64) -> Vec<Device> {
    let first_time = place.searched == 0.0;
    let mut there: Vec<Entry> = vec![Entry { ip: net.own, mac: net.mac, answers: Some(true) }];
    // the router comes first: some answer for others with their own address
    let mut answering: Vec<Entry> = table.iter().copied().filter(|entry| net.contains(entry.ip) && (entry.answers == Some(true) || found.contains_key(&entry.ip))).collect();
    answering.sort_by_key(|entry| (net.gateway != Some(entry.ip), u32::from(entry.ip)));
    for entry in answering {
        let real = entry.mac != [0; 6] && entry.mac[0] & 1 == 0;
        if real && !there.iter().any(|known| known.mac == entry.mac) {
            there.push(entry);
        }
    }
    let makers = makers::of(&there.iter().map(|entry| entry.mac).collect::<Vec<_>>());
    let mut new = Vec::new();
    let nothing = Found::default();
    let own = Found { host: own_name.to_owned(), ..Found::default() };
    for (entry, maker) in there.into_iter().zip(makers) {
        let answers = if entry.ip == net.own { &own } else { found.get(&entry.ip).unwrap_or(&nothing) };
        let at = place.devices.iter().position(|device| device.mac == entry.mac);
        let mut one = device(net, entry, maker, answers, at.map(|at| &place.devices[at]), now);
        match at {
            Some(at) => place.devices[at] = one,
            None => {
                one.known = first_time || one.kind == Kind::ThisPc;
                if !one.known {
                    new.push(one.clone());
                }
                place.devices.push(one);
            }
        }
    }
    for device in &mut place.devices {
        device.here = now - device.last < PATIENCE_S && (device.last == now || device.here);
    }
    place.name.clone_from(&net.name);
    place.searched = now;
    place.sort();
    new
}

// ---- what is known ------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub places: Vec<Place>,
    /// The network this PC is in right now, and by what it is known.
    pub now: Option<(Net, String)>,
    /// How far a search is (0 to 1), and who has answered so far.
    pub searching: Option<f32>,
    pub so_far: usize,
    pub trouble: Option<String>,
    /// Goes up with every change.
    pub version: u64,
}

impl State {
    pub fn place(&self) -> Option<&Place> {
        let (_, id) = self.now.as_ref()?;
        self.places.iter().find(|place| place.id == *id)
    }

    fn place_mut(&mut self) -> Option<&mut Place> {
        let id = &self.now.as_ref()?.1;
        self.places.iter_mut().find(|place| place.id == *id)
    }
}

pub fn hub() -> &'static Arc<Mutex<State>> {
    static HUB: OnceLock<Arc<Mutex<State>>> = OnceLock::new();
    HUB.get_or_init(|| {
        #[cfg(feature = "samples")]
        if std::env::var_os("PULSE_SAMPLE_DEVICES").is_some() {
            return Arc::new(Mutex::new(samples::state()));
        }
        let places = std::fs::read_to_string(file()).map(|text| parse(&text)).unwrap_or_default();
        Arc::new(Mutex::new(State { places, ..State::default() }))
    })
}

fn file() -> PathBuf {
    crate::settings::data_dir().join("devices.txt")
}

fn text_of(places: &[Place]) -> String {
    let clean = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    let mut out = String::new();
    for place in places {
        out += &format!("N\t{}\t{}\t{}\t{:.0}\n", clean(&place.id), clean(&place.name), place.watched as u8, place.searched);
        for d in &place.devices {
            let words = [&d.says, &d.named, &d.model, &d.maker, &d.offers.join(",")].map(|text| clean(text)).join("\t");
            out += &format!("D\t{}\t{}\t{}\t{:.0}\t{:.0}\t{}\t{words}\n", mac_text(d.mac), d.ip, d.kind.key(), d.first, d.last, d.known as u8);
        }
    }
    out
}

fn parse(text: &str) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        match parts[..] {
            ["N", id, name, watched, searched] => {
                places.push(Place { id: id.to_owned(), name: name.to_owned(), watched: watched == "1", searched: searched.parse().unwrap_or(0.0), devices: Vec::new() });
            }
            ["D", mac, ip, kind, first, last, known, says, named, model, maker, offers] => {
                let (Some(place), Some(mac), Ok(ip)) = (places.last_mut(), parse_mac(mac), ip.parse()) else { continue };
                place.devices.push(Device {
                    mac,
                    ip,
                    kind: Kind::from_key(kind),
                    says: says.to_owned(),
                    named: named.to_owned(),
                    model: model.to_owned(),
                    maker: maker.to_owned(),
                    offers: offers.split(',').filter(|word| !word.is_empty()).map(str::to_owned).collect(),
                    first: first.parse().unwrap_or(0.0),
                    last: last.parse().unwrap_or(0.0),
                    here: false,
                    known: known == "1",
                });
            }
            _ => {}
        }
    }
    places
}

fn save(state: &State) {
    if !engine::get().is_some_and(|services| services.persist) {
        return;
    }
    let (path, new) = (file(), file().with_extension("new"));
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    if std::fs::write(&new, text_of(&state.places)).is_ok() {
        let _ = std::fs::rename(&new, &path);
    }
}

/// Changes something about the present network and writes it down.
pub fn change(what: impl FnOnce(&mut Place)) {
    if let Ok(mut state) = hub().lock() {
        if let Some(place) = state.place_mut() {
            what(place);
        }
        state.version += 1;
        save(&state);
    }
}

/// Forgets a network and everybody in it.
pub fn forget(id: &str) {
    if let Ok(mut state) = hub().lock() {
        state.places.retain(|place| place.id != id);
        state.version += 1;
        save(&state);
    }
}

/// Finds out which network the PC is in. Cheap: it reads one table of the system.
pub fn follow(snap: &Snapshot) {
    #[cfg(feature = "samples")]
    if std::env::var_os("PULSE_SAMPLE_DEVICES").is_some() {
        return;
    }
    let net = Net::of(&snap.adapters, snap.wifi.as_ref());
    let now = net.map(|net| {
        let id = net.id(&lan::table());
        (net, id)
    });
    if let Ok(mut state) = hub().lock() {
        if state.now != now {
            state.now = now;
            state.trouble = None;
            state.version += 1;
        }
    }
}

/// The user agrees that Pulse looks into this network.
pub fn allow(watched: bool) {
    if let Ok(mut state) = hub().lock() {
        let Some((net, id)) = state.now.clone() else { return };
        if state.place().is_none() {
            state.places.push(Place { id, name: net.name, watched, ..Place::default() });
            state.version += 1;
        }
    }
}

/// Asks everybody in the present network once, in the background. Only where the user has agreed.
pub fn search(services: &'static Services) {
    let Ok(mut state) = hub().lock() else { return };
    let Some((net, id)) = state.now.clone() else { return };
    if state.searching.is_some() || state.place().is_none() {
        return;
    }
    (state.searching, state.so_far, state.trouble) = (Some(0.0), 0, None);
    state.version += 1;
    drop(state);
    let started = std::thread::Builder::new().name("devices".to_owned()).spawn(move || {
        let done = run(&net, services);
        let Ok(mut state) = hub().lock() else { return };
        state.searching = None;
        state.version += 1;
        match done {
            Ok((table, found)) => {
                let now = when::now();
                let own_name = crate::sources::win::host_name();
                let Some(place) = state.places.iter_mut().find(|place| place.id == id) else { return };
                let new = conclude(place, &net, &table, &found, &own_name, now);
                let watched = place.watched;
                save(&state);
                drop(state);
                if watched {
                    tell(services, &net, &new, now);
                }
            }
            Err(error) => state.trouble = Some(error.to_string()),
        }
        services.ctx.request_repaint();
    });
    if started.is_err() {
        if let Ok(mut state) = hub().lock() {
            state.searching = None;
        }
    }
}

fn run(net: &Net, services: &Services) -> std::io::Result<(Vec<Entry>, HashMap<Ipv4Addr, Found>)> {
    let begun = Instant::now();
    let present = |table: &[Entry]| -> Vec<Ipv4Addr> { table.iter().filter(|entry| entry.answers == Some(true) && net.contains(entry.ip) && entry.mac[0] & 1 == 0).map(|entry| entry.ip).collect() };
    let show = |share: f32, table: &[Entry]| {
        if let Ok(mut state) = hub().lock() {
            (state.searching, state.so_far) = (Some(share.min(0.99)), present(table).len() + 1);
            state.version += 1;
        }
        services.ctx.request_repaint();
    };
    let mut found = ask_around(net, show)?;
    let there: Vec<Ipv4Addr> = present(&lan::table()).into_iter().filter(|ip| found.get(ip).is_none_or(|known| known.says().is_empty())).collect();
    look_up(&mut found, &there, begun + CERTAIN);
    while begun.elapsed() < CERTAIN {
        show(begun.elapsed().as_secs_f32() / CERTAIN.as_secs_f32(), &lan::table());
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok((lan::table(), found))
}

fn tell(services: &Services, net: &Net, new: &[Device], now: f64) {
    let set = engine::settings();
    for device in new.iter().take(5) {
        let maker = if device.maker.is_empty() { String::new() } else { format!(", made by {}", device.maker) };
        let hidden = if makers::is_private(device.mac) { " It uses a made-up hardware address, as phones do." } else { "" };
        let text = format!("A {} that was never seen before joined \u{201c}{}\u{201d}{maker}. Address {}, {}.{hidden}", device.kind.word(), net.name, device.ip, mac_text(device.mac));
        let title = format!("New in your network: {}", device.name());
        let entry = alerts::Entry { t: now, rule: "lan_new".to_owned(), level: Level::Warn, title, text, told: true };
        alerts::push(&services.alerts, &set, services.persist, entry);
    }
}

/// A switched-off computer that listens for it wakes up when its own address comes by sixteen times.
pub fn wake(mac: Mac) -> std::io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    let mut packet = vec![0xFF; 6];
    for _ in 0..16 {
        packet.extend(mac);
    }
    for _ in 0..3 {
        socket.send_to(&packet, (Ipv4Addr::BROADCAST, 9))?;
    }
    Ok(())
}

/// Looks now and then for new devices in the networks the user wants to hear about.
#[derive(Default)]
pub struct Watcher {
    looked: f64,
}

impl Watcher {
    pub fn tick(&mut self, services: &'static Services, snap: &Snapshot) {
        const LOOK_S: f64 = 30.0;
        if (snap.t_unix - self.looked).abs() < LOOK_S {
            return;
        }
        self.looked = snap.t_unix;
        let wanted = hub().lock().is_ok_and(|state| state.places.iter().any(|place| place.watched));
        if !wanted {
            return;
        }
        follow(snap);
        let every = if snap.power.ac_online == Some(false) { 900.0 } else { 300.0 };
        let due = hub().lock().is_ok_and(|state| state.place().is_some_and(|place| place.watched && (snap.t_unix - place.searched).abs() >= every));
        if due {
            search(services);
        }
    }
}

/// How many devices are here, for the button on the Network page; None before anybody has looked.
pub fn count() -> Option<(usize, usize)> {
    let state = hub().lock().ok()?;
    let place = state.place()?;
    Some((place.here(), place.devices.iter().filter(|device| !device.known).count()))
}

/// A made-up home for pictures.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    pub fn state() -> State {
        let now = when::now();
        let rows: [(&str, u8, Kind, &str, &str, &str, &str, f64, f64, bool); 12] = [
            ("3C:84:6A:10:20:30", 1, Kind::Router, "Archer AX55", "TP-Link", "", "web page", 200.0, 0.0, true),
            ("D8:BB:C1:22:33:44", 20, Kind::ThisPc, "STUDIO-PC", "MSI", "", "", 200.0, 0.0, true),
            ("F0:18:98:11:22:33", 21, Kind::Computer, "MacBook Air", "Apple", "", "AirPlay,shared folders", 120.0, 0.0, true),
            ("DA:3F:55:66:77:88", 34, Kind::Phone, "Pixel 9", "", "", "", 90.0, 0.0, true),
            ("7A:10:42:9C:01:5E", 35, Kind::Phone, "", "", "", "", 0.01, 0.0, false),
            ("54:60:09:AB:CD:EF", 40, Kind::Tv, "Living room TV", "Google", "Chromecast Ultra", "Google Cast", 180.0, 0.0, true),
            ("5C:AA:FD:01:02:03", 41, Kind::Speaker, "Kitchen", "Sonos", "Sonos One", "Sonos,Spotify", 150.0, 0.0, true),
            ("00:1B:A9:0A:0B:0C", 50, Kind::Printer, "HL-L2350DW", "Brother", "", "printing,web page", 170.0, 0.0, true),
            ("00:11:32:5A:5B:5C", 60, Kind::Storage, "DiskStation", "Synology", "DS220+", "shared folders,web page", 199.0, 0.0, true),
            ("24:0A:C4:77:88:99", 70, Kind::Smart, "", "Espressif", "", "", 100.0, 0.0, true),
            ("98:B6:E9:12:34:56", 80, Kind::Console, "Nintendo Switch", "Nintendo", "", "", 60.0, 9.0, true),
            ("8C:85:90:AA:BB:CC", 22, Kind::Computer, "Old laptop", "Apple", "", "", 190.0, 80.0, true),
        ];
        let devices = rows.map(|(mac, last, kind, says, maker, model, offers, days, hours, known)| Device {
            mac: parse_mac(mac).unwrap_or_default(),
            ip: Ipv4Addr::new(192, 168, 1, last),
            kind,
            says: says.to_owned(),
            maker: maker.to_owned(),
            model: model.to_owned(),
            offers: offers.split(',').filter(|word| !word.is_empty()).map(str::to_owned).collect(),
            first: now - days * 86_400.0,
            last: now - hours * 3600.0,
            here: hours == 0.0,
            known,
            named: String::new(),
        });
        let mut place = Place { id: "sample".to_owned(), name: "Home".to_owned(), watched: true, searched: now - 40.0, devices: devices.to_vec() };
        place.sort();
        let net = Net { own: Ipv4Addr::new(192, 168, 1, 20), bits: 24, mac: [0; 6], gateway: Some(Ipv4Addr::new(192, 168, 1, 1)), name: "Home".to_owned() };
        let places = if std::env::var("PULSE_SAMPLE_DEVICES").is_ok_and(|which| which == "ask") { Vec::new() } else { vec![place] };
        State { places, now: Some((net, "sample".to_owned())), version: 1, ..State::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> Net {
        Net { own: Ipv4Addr::new(192, 168, 1, 20), bits: 24, mac: [0xD8, 0xBB, 0xC1, 1, 1, 1], gateway: Some(Ipv4Addr::new(192, 168, 1, 1)), name: "Home".to_owned() }
    }

    #[test]
    fn hardware_addresses_are_read_and_written() {
        let mac = [0xAA, 0xBB, 0x0C, 0, 1, 0xFF];
        assert_eq!(mac_text(mac), "AA:BB:0C:00:01:FF");
        assert_eq!((parse_mac("aa-bb-0c-00-01-ff"), parse_mac("AA:BB:0C:00:01:FF")), (Some(mac), Some(mac)));
        assert_eq!((parse_mac("AA:BB"), parse_mac("AA:BB:0C:00:01:FF:02"), parse_mac("")), (None, None, None));
    }

    #[test]
    fn only_the_own_network_is_asked() {
        let net = home();
        assert_eq!((net.count(), net.is_cut(), net.words().as_str()), (254, false, "192.168.1.0/24"));
        assert_eq!((net.hosts().next(), net.hosts().last()), (Some(Ipv4Addr::new(192, 168, 1, 1)), Some(Ipv4Addr::new(192, 168, 1, 254))));
        assert!(net.contains(Ipv4Addr::new(192, 168, 1, 254)) && !net.contains(Ipv4Addr::new(192, 168, 2, 1)));
        // of a very large one only the neighbourhood
        let large = Net { own: Ipv4Addr::new(10, 20, 30, 40), bits: 16, ..home() };
        assert_eq!((large.count(), large.is_cut(), large.words().as_str()), (254, true, "10.20.0.0/16"));
        assert_eq!(large.hosts().next(), Some(Ipv4Addr::new(10, 20, 30, 1)));
        let small = Net { bits: 30, ..home() };
        assert_eq!(small.count(), 2);
    }

    #[test]
    fn the_adapter_with_the_way_out_counts() {
        let adapter = |name: &str, description: &str, ip: [u8; 4], gateway: bool| AdapterInfo {
            name: name.to_owned(),
            description: description.to_owned(),
            kind: "Ethernet".to_owned(),
            up: true,
            mac: "00:11:22:33:44:55".to_owned(),
            networks: vec![(Ipv4Addr::from(ip), 24)],
            gateways: if gateway { vec![IpAddr::from([192, 168, 1, 1])] } else { Vec::new() },
            ..AdapterInfo::default()
        };
        let list = [
            adapter("vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter", [172, 20, 0, 1], true),
            adapter("Ethernet 2", "Some Adapter", [169, 254, 1, 1], false),
            adapter("Ethernet", "Intel(R) Ethernet Connection", [192, 168, 1, 20], true),
        ];
        let net = Net::of(&list, None).unwrap();
        assert_eq!((net.name.as_str(), net.own, net.gateway), ("Ethernet", Ipv4Addr::new(192, 168, 1, 20), Some(Ipv4Addr::new(192, 168, 1, 1))));
        assert_eq!(net.id(&[]), "192.168.1.0/24");
        assert_eq!(net.id(&[Entry { ip: Ipv4Addr::new(192, 168, 1, 1), mac: [1, 2, 3, 4, 5, 6], answers: None }]), "01:02:03:04:05:06");
        assert_eq!(Net::of(&list[..2], None), None);
    }

    #[test]
    fn a_windows_name_is_read() {
        let mut answer = vec![0x50, 0x4C, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        answer.extend(&NAME_QUESTION[12..46]);
        answer.extend([0, 0x21, 0, 1, 0, 0, 0, 0, 0, 101, 3]);
        for (name, suffix, flags) in [("WORKGROUP      ", 0u8, 0x84u8), ("KITCHEN-PC     ", 0, 0x04), ("KITCHEN-PC     ", 0x20, 0x04)] {
            answer.extend(name.as_bytes());
            answer.extend([suffix, flags, 0]);
        }
        assert_eq!(netbios_name(&answer).as_deref(), Some("KITCHEN-PC"));
        assert_eq!(netbios_name(&answer[..60]), None);
        assert_eq!(netbios_name(&NAME_QUESTION), None);
    }

    fn dns(name: &[&str]) -> Vec<u8> {
        let mut out: Vec<u8> = name.iter().flat_map(|label| std::iter::once(label.len() as u8).chain(label.bytes())).collect();
        out.push(0);
        out
    }

    #[test]
    fn a_device_describes_its_services() {
        let mut message = vec![0, 0, 0x84, 0, 0, 0, 0, 3, 0, 0, 0, 0];
        let record = |name: Vec<u8>, kind: u8, data: Vec<u8>| -> Vec<u8> {
            let mut out = name;
            out.extend([0, kind, 0, 1, 0, 0, 0, 60, (data.len() >> 8) as u8, data.len() as u8]);
            out.extend(data);
            out
        };
        // the first name stands at byte 12, the others point back to it
        let service = dns(&["_googlecast", "_tcp", "local"]);
        message.extend(record(service, 12, [vec![7], b"Chrome1".to_vec(), vec![0xC0, 12]].concat()));
        let text = |words: &str| [vec![words.len() as u8], words.as_bytes().to_vec()].concat();
        message.extend(record(vec![0xC0, 12], 16, [text("id=abc"), text("fn=Living room"), text("md=Chromecast")].concat()));
        message.extend(record(dns(&["abc-def", "local"]), 1, vec![192, 168, 1, 40]));
        let mut found = Found::default();
        assert_eq!(read_services(&message, &mut found), Some(()));
        assert_eq!((found.title.as_str(), found.model.as_str(), found.host.as_str()), ("Living room", "Chromecast", "abc-def"));
        assert_eq!(found.services, ["_googlecast"]);
        assert_eq!(found.says(), "Living room");
        // cut messages, questions and endless pointers do no harm
        for length in 0..message.len() {
            read_services(&message[..length], &mut Found::default());
        }
        assert_eq!(read_services(&service_question(), &mut Found::default()), None);
        let mut endless = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0xC0, 12];
        endless.extend([0; 12]);
        assert_eq!(read_services(&endless, &mut Found::default()), None);
    }

    #[test]
    fn descriptions_come_only_from_the_device_itself() {
        let from = Ipv4Addr::new(192, 168, 1, 40);
        let answer = |place: &str| format!("HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLocation: {place}\r\nST: upnp:rootdevice\r\n\r\n").into_bytes();
        assert_eq!(description_place(&answer("http://192.168.1.40:8008/about.xml"), from).as_deref(), Some("http://192.168.1.40:8008/about.xml"));
        assert_eq!(description_place(&answer("http://example.com/x"), from), None);
        assert_eq!(description_place(&answer("file:///x"), from), None);
        let text = "<device><friendlyName>Bob &amp; Eve</friendlyName><modelName> X1 </modelName><empty></empty></device>";
        assert_eq!((between(text, "friendlyName").as_deref(), between(text, "modelName").as_deref()), (Some("Bob & Eve"), Some("X1")));
        assert_eq!((between(text, "empty"), between(text, "manufacturer")), (None, None));
    }

    #[test]
    fn devices_are_told_apart() {
        let net = home();
        let at = |last: u8| Ipv4Addr::new(192, 168, 1, last);
        let (real, private) = ([0xF0, 1, 2, 3, 4, 5], [0xDA, 1, 2, 3, 4, 5]);
        let kind = |last: u8, mac: Mac, maker: &str, found: &Found| kind_of(&net, at(last), mac, maker, found);
        let nothing = Found::default();
        let named = |name: &str| Found { dns: name.to_owned(), ..Found::default() };
        let serving = |service: &str| Found { services: vec![service.to_owned()], ..Found::default() };
        assert_eq!((kind(1, real, "TP-Link", &nothing), kind(20, real, "MSI", &nothing)), (Kind::Router, Kind::ThisPc));
        assert_eq!((kind(5, private, "", &nothing), kind(5, real, "", &nothing)), (Kind::Phone, Kind::Unknown));
        assert_eq!((kind(5, real, "Espressif", &nothing), kind(5, real, "Dell", &nothing)), (Kind::Smart, Kind::Computer));
        assert_eq!((kind(5, real, "Apple", &nothing), kind(5, real, "Apple", &named("Anna-MacBook-Pro"))), (Kind::Phone, Kind::Computer));
        assert_eq!((kind(5, real, "HP", &serving("_ipp")), kind(5, real, "Google", &serving("_googlecast"))), (Kind::Printer, Kind::Tv));
        assert_eq!(kind(5, real, "", &Found { netbios: "OFFICE".to_owned(), ..Found::default() }), Kind::Computer);
    }

    #[test]
    fn new_devices_are_new_only_once() {
        let net = home();
        let entry = |last: u8, answers: Option<bool>| Entry { ip: Ipv4Addr::new(192, 168, 1, last), mac: [0xDA, 0, 0, 0, 0, last], answers };
        let mut place = Place { id: "x".to_owned(), ..Place::default() };
        let mut found = HashMap::new();
        found.insert(Ipv4Addr::new(192, 168, 1, 5), Found { netbios: "KITCHEN-PC".to_owned(), ..Found::default() });
        // whoever is there at the first look belongs here
        let table = [entry(1, Some(true)), entry(5, None), entry(9, Some(false)), Entry { ip: Ipv4Addr::new(192, 168, 1, 255), mac: [0xFF; 6], answers: Some(true) }];
        assert!(conclude(&mut place, &net, &table, &found, "OWN", 1000.0).is_empty());
        let names: Vec<(String, bool, bool)> = place.devices.iter().map(|device| (device.name(), device.known, device.here)).collect();
        let row = |name: &str, known: bool, here: bool| (name.to_owned(), known, here);
        assert_eq!(names, [row("Hidden phone or tablet", true, true), row("OWN", true, true), row("KITCHEN-PC", true, true)]);
        // one comes, one has gone but may only be asleep
        let new = conclude(&mut place, &net, &[entry(1, Some(true)), entry(7, Some(true))], &HashMap::new(), "OWN", 1300.0);
        assert_eq!(new.iter().map(|device| device.ip).collect::<Vec<_>>(), [Ipv4Addr::new(192, 168, 1, 7)]);
        assert_eq!((place.devices.len(), place.here()), (4, 4));
        assert!(conclude(&mut place, &net, &[entry(1, Some(true)), entry(7, Some(true))], &HashMap::new(), "OWN", 2000.0).is_empty());
        let gone: Vec<String> = place.devices.iter().filter(|device| !device.here).map(Device::name).collect();
        assert_eq!(gone, ["KITCHEN-PC"]);
        // a router that answers for everybody is one device
        let same = |last: u8| Entry { mac: [0xDA, 0, 0, 0, 0, 1], ..entry(last, Some(true)) };
        assert!(conclude(&mut place, &net, &[same(30), same(1), same(31)], &HashMap::new(), "OWN", 2100.0).is_empty());
        assert_eq!(place.devices.iter().find(|device| device.kind == Kind::Router).map(|device| device.ip), Some(Ipv4Addr::new(192, 168, 1, 1)));
    }

    #[test]
    fn the_file_is_read_back() {
        let device = Device {
            mac: [1, 2, 3, 4, 5, 6],
            ip: Ipv4Addr::new(10, 0, 0, 7),
            kind: Kind::Tv,
            says: "Living room".to_owned(),
            named: "My TV".to_owned(),
            model: "X".to_owned(),
            maker: "Google".to_owned(),
            offers: vec!["Google Cast".to_owned(), "web page".to_owned()],
            first: 5.0,
            last: 9.0,
            here: false,
            known: true,
        };
        let places = [Place { id: "a".to_owned(), name: "Home".to_owned(), watched: true, searched: 12.0, devices: vec![device, Device::default()] }, Place { id: "b".to_owned(), ..Place::default() }];
        assert_eq!(parse(&text_of(&places)), places);
        assert!(parse("D\tx\nnothing\nN\ta").is_empty());
        for (kind, key, ..) in Kind::ALL {
            assert_eq!(Kind::from_key(key), kind);
        }
    }

    #[test]
    fn devices_have_a_name_whatever_is_known() {
        let mut device = Device { mac: [0xF0, 0, 0, 0, 0, 1], ..Device::default() };
        assert_eq!((device.name().as_str(), device.maker_words()), ("Unknown device", "not listed"));
        device.maker = "Espressif".to_owned();
        assert_eq!(device.name(), "Espressif device");
        device.kind = Kind::Smart;
        assert_eq!(device.name(), "Espressif smart home");
        device.says = "plug-3".to_owned();
        assert_eq!(device.name(), "plug-3");
        device.named = "Lamp".to_owned();
        assert_eq!(device.name(), "Lamp");
    }
}
