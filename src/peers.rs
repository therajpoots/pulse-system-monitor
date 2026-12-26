//! The other PCs of the user: which ones there are, and what they say about themselves (`share`). Pulse
//! only asks them while somebody looks at their page.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::secret;
use crate::share::{self, Trouble, CALL, HERE, PORT};
use crate::snapshot::AdapterInfo;
use crate::vitals::Vitals;

/// So many seconds of the past are drawn.
pub const PAST: usize = 300;
/// The conversation goes on this long after the page was drawn last.
const LINGER: Duration = Duration::from_secs(15);

/// One PC as the settings keep it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peer {
    /// What the user calls it; the name it gives itself when this is empty.
    pub name: String,
    /// "192.168.0.20:47617" or "trainer.local:47617"
    pub address: String,
    /// Made from the code, in hex.
    pub key: String,
}

fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() && !matches!(c, '|' | ';')).collect::<String>().trim().to_owned()
}

/// "name|address|key;name|address|key"
pub fn read(text: &str) -> Vec<Peer> {
    let one = |part: &str| {
        let mut words = part.split('|');
        let peer = Peer { name: words.next()?.to_owned(), address: words.next()?.to_owned(), key: words.next()?.to_owned() };
        (!peer.address.is_empty() && secret::from_hex(&peer.key).is_some()).then_some(peer)
    };
    text.split(';').filter_map(one).collect()
}

pub fn write(peers: &[Peer]) -> String {
    peers.iter().map(|peer| format!("{}|{}|{}", clean(&peer.name), clean(&peer.address), peer.key)).collect::<Vec<_>>().join(";")
}

/// The address the way it is kept: with a port, without spaces. None when it cannot be one.
pub fn read_address(text: &str) -> Option<String> {
    let text = clean(text);
    let (host, port) = match text.rsplit_once(':') {
        // more than one colon: a long address, which stands in brackets when it has a port
        Some((host, port)) if !host.contains(':') || host.ends_with(']') => (host.to_owned(), port.parse::<u16>().ok()?),
        Some(_) => (format!("[{}]", text.trim_matches(['[', ']'])), PORT),
        None => (text, PORT),
    };
    let good = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']' | '%');
    (!host.is_empty() && host.len() <= 200 && host.chars().all(good)).then(|| format!("{host}:{port}"))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    Asking,
    Live,
    Trouble(Trouble),
}

/// What is known about one PC. The points are the load of the processor, the card and the memory in
/// percent, and the traffic in bytes per second, one for each reading.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub link: Link,
    pub vitals: Option<Arc<Vitals>>,
    pub at: f64,
    pub past: VecDeque<[f32; 4]>,
    wanted: Option<Instant>,
    asked: bool,
}

impl Seen {
    pub fn take(&mut self, vitals: Vitals, now: f64) {
        let value = |value: Option<f32>| value.unwrap_or(f32::NAN);
        if self.past.len() == PAST {
            self.past.pop_front();
        }
        self.past.push_back([value(vitals.cpu), value(vitals.main_card().and_then(|card| card.load)), value(vitals.memory_pct()), (vitals.down + vitals.up) as f32]);
        self.vitals = Some(Arc::new(vitals));
        self.at = now;
        self.link = Link::Live;
    }
}

pub type Hub = Mutex<HashMap<String, Seen>>;

pub fn hub() -> &'static Hub {
    static HUB: OnceLock<Hub> = OnceLock::new();
    HUB.get_or_init(Hub::default)
}

pub fn of(peer: &Peer) -> Seen {
    hub().lock().ok().and_then(|hub| hub.get(&peer.address).cloned()).unwrap_or_default()
}

fn change<R>(address: &str, what: impl FnOnce(&mut Seen) -> R) -> Option<R> {
    hub().lock().ok().map(|mut hub| what(hub.entry(address.to_owned()).or_default()))
}

/// Called with every picture of the page: whoever is on it is asked.
pub fn follow(peers: &[Peer], ctx: &egui::Context) {
    if let Ok(mut hub) = hub().lock() {
        hub.retain(|address, seen| seen.asked || peers.iter().any(|peer| peer.address == *address));
    }
    for peer in peers {
        let begin = change(&peer.address, |seen| {
            seen.wanted = Some(Instant::now());
            !std::mem::replace(&mut seen.asked, true)
        });
        if begin == Some(true) {
            let (peer, ctx) = (peer.clone(), ctx.clone());
            let address = peer.address.clone();
            let begun = std::thread::Builder::new().name("another PC".to_owned()).spawn(move || keep_asking(&peer, &ctx));
            if begun.is_err() {
                change(&address, |seen| seen.asked = false);
            }
        }
    }
}

fn is_wanted(address: &str) -> bool {
    change(address, |seen| seen.wanted.is_some_and(|at| at.elapsed() < LINGER)).unwrap_or(false)
}

fn keep_asking(peer: &Peer, ctx: &egui::Context) {
    const PAUSE: Duration = Duration::from_secs(5);
    while is_wanted(&peer.address) {
        let trouble = talk(peer, ctx);
        change(&peer.address, |seen| {
            if let Some(trouble) = trouble {
                seen.link = Link::Trouble(trouble);
            }
        });
        ctx.request_repaint();
        let since = Instant::now();
        while since.elapsed() < PAUSE && is_wanted(&peer.address) {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    change(&peer.address, |seen| {
        seen.asked = false;
        seen.link = Link::Asking;
        // a line through a pause would be a lie
        seen.past.clear();
    });
}

/// One conversation; None when nobody looks any more.
fn talk(peer: &Peer, ctx: &egui::Context) -> Option<Trouble> {
    let address: Option<SocketAddr> = peer.address.to_socket_addrs().ok().and_then(|mut all| all.next());
    let (Some(address), Some(key)) = (address, secret::from_hex(&peer.key)) else { return Some(Trouble::NoAnswer) };
    let mut line = match share::call(address, &key, &crate::sources::win::host_name()) {
        Ok(line) => line,
        Err(trouble) => return Some(trouble),
    };
    // a hidden Pulse reads every two seconds, and a PC that sleeps says nothing at all
    line.wait_at_most(Duration::from_secs(12));
    while is_wanted(&peer.address) {
        match line.receive() {
            Ok(text) => {
                let Some(vitals) = Vitals::parse(&text) else { return Some(Trouble::Stranger) };
                change(&peer.address, |seen| seen.take(vitals, crate::when::now()));
                ctx.request_repaint();
            }
            Err(why) if why.kind() == std::io::ErrorKind::PermissionDenied => return Some(Trouble::WrongCode),
            Err(_) => return Some(Trouble::Cut),
        }
    }
    None
}

// ---- who else is there ----------------------------------------------------------------------

/// A Pulse in this network that shows its PC to others.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub host: String,
    pub address: String,
}

#[derive(Clone, Debug, Default)]
pub struct Search {
    pub under_way: bool,
    pub found: Vec<Found>,
}

pub type SearchHub = Arc<Mutex<Search>>;

/// The address everybody in a network hears.
fn everybody(ip: Ipv4Addr, bits: u8) -> Ipv4Addr {
    let hosts = if bits >= 32 { 0 } else { u32::MAX >> bits };
    Ipv4Addr::from(u32::from(ip) | hosts)
}

fn read_answer(text: &[u8], from: SocketAddr) -> Option<Found> {
    let text = std::str::from_utf8(text).ok()?;
    let (port, host) = text.strip_prefix(HERE)?.split_once(' ')?;
    let host: String = clean(host).chars().take(64).collect();
    (!host.is_empty()).then(|| Found { host, address: format!("{}:{}", from.ip(), port.parse::<u16>().unwrap_or(PORT)) })
}

/// Asks into the networks of this PC who shows itself; takes two seconds.
pub fn search(hub: &SearchHub, adapters: &[AdapterInfo], ctx: &egui::Context) {
    let Ok(mut state) = hub.lock() else { return };
    if state.under_way {
        return;
    }
    let mut targets = vec![Ipv4Addr::BROADCAST];
    let networks = adapters.iter().filter(|a| a.up).flat_map(|a| &a.networks);
    targets.extend(networks.filter(|(_, bits)| (16..31).contains(bits)).map(|(ip, bits)| everybody(*ip, *bits)));
    let own: Vec<Ipv4Addr> = adapters.iter().flat_map(|a| a.networks.iter().map(|(ip, _)| *ip)).collect();
    let (shared, ctx) = (Arc::clone(hub), ctx.clone());
    state.under_way = std::thread::Builder::new()
        .name("looks for other PCs".to_owned())
        .spawn(move || {
            let mut found: Vec<Found> = Vec::new();
            let begun = Instant::now();
            if let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
                let _ = socket.set_broadcast(true);
                let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
                let mut asked = 0;
                let mut buffer = [0u8; 200];
                while begun.elapsed() < Duration::from_secs(2) {
                    // a question can get lost in the air
                    if asked <= begun.elapsed().as_millis() / 600 {
                        asked += 1;
                        targets.iter().for_each(|target| drop(socket.send_to(CALL, (*target, PORT))));
                    }
                    let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
                    if own.iter().any(|ip| from.ip() == *ip) || !share::is_near(from.ip()) {
                        continue;
                    }
                    if let Some(answer) = read_answer(&buffer[..length], from).filter(|answer| !found.contains(answer)) {
                        found.push(answer);
                    }
                }
            }
            if let Ok(mut state) = shared.lock() {
                *state = Search { under_way: false, found };
            }
            ctx.request_repaint();
        })
        .is_ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vitals::samples;

    #[test]
    fn the_list_survives_the_settings_file() {
        let key = secret::hex(&[9u8; 32]);
        let peers = vec![Peer { name: "Trainer".to_owned(), address: "192.168.0.20:47617".to_owned(), key: key.clone() }, Peer { name: String::new(), address: "nas.local:5000".to_owned(), key: key.clone() }];
        assert_eq!(read(&write(&peers)), peers);
        assert!(read("").is_empty() && read("a|b").is_empty() && read("a|1.2.3.4:5|zz").is_empty() && read(&format!("a||{key}")).is_empty());
        let odd = Peer { name: "a|b;c\n".to_owned(), address: "10.0.0.1:1".to_owned(), key };
        assert_eq!(read(&write(&[odd]))[0].name, "abc");
    }

    #[test]
    fn addresses_as_people_type_them() {
        let address = |text: &str| read_address(text).unwrap_or_default();
        assert_eq!(address(" 192.168.0.20 "), "192.168.0.20:47617");
        assert_eq!(address("trainer:5000"), "trainer:5000");
        assert_eq!(address("fe80::1"), "[fe80::1]:47617");
        assert_eq!(address("[fe80::1]:80"), "[fe80::1]:80");
        for wrong in ["", "a b", "host:port", "host:99999", "http://x/y", ":80"] {
            assert_eq!(read_address(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn answers_and_networks() {
        assert_eq!(everybody("192.168.1.20".parse().unwrap(), 24), "192.168.1.255".parse::<Ipv4Addr>().unwrap());
        assert_eq!(everybody("10.1.2.3".parse().unwrap(), 20), "10.1.15.255".parse::<Ipv4Addr>().unwrap());
        let from: SocketAddr = "192.168.1.30:47617".parse().unwrap();
        assert_eq!(read_answer(b"PULSE-PCS here 47617 TRAINER", from), Some(Found { host: "TRAINER".to_owned(), address: "192.168.1.30:47617".to_owned() }));
        assert_eq!(read_answer(b"PULSE-PCS here 47617 ", from), None);
        assert_eq!(read_answer(CALL, from), None);
    }

    #[test]
    fn the_past_has_an_end() {
        let mut seen = Seen::default();
        for t in 0..400 {
            seen.take(samples::trainer(), f64::from(t));
        }
        assert_eq!((seen.past.len(), seen.at, seen.link), (PAST, 399.0, Link::Live));
        assert_eq!(seen.past[0][..2], [37.0, 98.0]);
    }
}
