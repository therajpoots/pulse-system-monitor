//! Shows this PC to the other PCs of its user: off until somebody switches it on, for the own network or
//! also over the internet (`afar`), only with the code, and only to look: nothing can be changed from outside.
//!
//! A conversation: the one that looks sends a greeting and a number, this one answers with a number, and
//! from then on everything is sealed with keys made from the code and both numbers (`secret`). The first
//! sealed message has to come from the other side; whoever does not know the code gets nothing.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::afar::{self, Afar};
use crate::diagnostics::{self, Finding};
use crate::engine::Services;
use crate::secret::{self, Key, Seal};
use crate::settings::UserSettings;
use crate::snapshot::{Snapshot, StaticInfo};
use crate::sources::firewall;
use crate::vitals::{job_now, Vitals};

pub const PORT: u16 = 47_617;
/// The greeting; the number goes up when the way of talking changes.
const HELLO: &[u8; 12] = b"PULSE-PCS 1\n";
/// The question to everybody in the network, and the beginning of the answer.
pub const CALL: &[u8] = b"PULSE-PCS who?";
pub const HERE: &str = "PULSE-PCS here ";
/// Larger messages are nonsense.
const LONGEST: u32 = 256 << 10;
const REFUSED: u32 = u32::MAX;
/// So many PCs may look at the same time.
const MOST: usize = 8;
const GREETING: Duration = Duration::from_secs(5);

// ---- how both sides talk --------------------------------------------------------------------

/// Why there is no conversation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trouble {
    /// Nobody answers at this address.
    NoAnswer,
    /// Something answers, but it is no Pulse, or one that talks differently.
    Stranger,
    WrongCode,
    Cut,
    /// The mailbox in which two PCs find each other over the internet does not answer.
    NoMailbox,
    /// It answers, but takes no more letters today.
    NoLetters,
    /// Nobody has answered the letter in it.
    NotThere,
}

impl Trouble {
    pub fn words(self) -> &'static str {
        match self {
            Trouble::NoAnswer => "No answer. Is the PC on, does Pulse run there, and is it shown to others?",
            Trouble::Stranger => "Something else answers there, or a Pulse of a version that talks differently.",
            Trouble::WrongCode => "The code is not the one that this PC shows.",
            Trouble::Cut => "The connection was cut. Trying again.",
            Trouble::NoMailbox => "The mailbox in which the two find each other does not answer. Is this PC online?",
            Trouble::NoLetters => "The mailbox in which the two find each other takes only so many letters a day, and those of today are used up. In your own network it works all the same.",
            Trouble::NotThere => "No answer over the internet. Is the PC on, is its code still the same, and is \"Over the internet\" switched on there?",
        }
    }
}

pub struct Line {
    stream: TcpStream,
    write: Seal,
    read: Seal,
}

impl Line {
    pub fn send(&mut self, text: &str) -> io::Result<()> {
        let sealed = self.write.close(text.as_bytes()).ok_or(io::ErrorKind::InvalidData)?;
        let mut message = (sealed.len() as u32).to_le_bytes().to_vec();
        message.extend(sealed);
        self.stream.write_all(&message)
    }

    pub fn receive(&mut self) -> io::Result<String> {
        let mut length = [0u8; 4];
        self.stream.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length);
        if length == REFUSED {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if length > LONGEST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut sealed = vec![0u8; length as usize];
        self.stream.read_exact(&mut sealed)?;
        let text = self.read.open(&sealed).ok_or(io::ErrorKind::PermissionDenied)?;
        String::from_utf8(text).map_err(|_| io::ErrorKind::InvalidData.into())
    }

    pub fn wait_at_most(&self, time: Duration) {
        let _ = self.stream.set_read_timeout(Some(time));
    }
}

/// Asks another PC for its numbers. `name`: what it may write down about who looks.
pub fn call(address: SocketAddr, key: &Key, name: &str) -> Result<Line, Trouble> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(4)).map_err(|_| Trouble::NoAnswer)?;
    let _ = stream.set_read_timeout(Some(GREETING));
    let _ = stream.set_write_timeout(Some(GREETING));
    let _ = stream.set_nodelay(true);
    let mine = secret::random::<16>().ok_or(Trouble::Stranger)?;
    stream.write_all(&[&HELLO[..], &mine].concat()).map_err(|_| Trouble::Cut)?;
    let mut answer = [0u8; 28];
    stream.read_exact(&mut answer).map_err(|_| Trouble::Stranger)?;
    if answer[..12] != HELLO[..] {
        return Err(Trouble::Stranger);
    }
    let theirs: [u8; 16] = answer[12..].try_into().map_err(|_| Trouble::Stranger)?;
    let [write, read] = secret::conversation(key, &mine, &theirs);
    let mut line = Line { stream, write, read };
    line.send(name).map_err(|_| Trouble::Cut)?;
    Ok(line)
}

/// The other side of `call`: the conversation, and the name of the PC that looks.
fn greet(mut stream: TcpStream, key: &Key) -> Option<(Line, String)> {
    stream.set_read_timeout(Some(GREETING)).ok()?;
    stream.set_write_timeout(Some(GREETING)).ok()?;
    let _ = stream.set_nodelay(true);
    let mut hello = [0u8; 28];
    stream.read_exact(&mut hello).ok()?;
    if hello[..12] != HELLO[..] {
        return None;
    }
    let theirs: [u8; 16] = hello[12..].try_into().ok()?;
    let mine = secret::random::<16>()?;
    stream.write_all(&[&HELLO[..], &mine].concat()).ok()?;
    let [read, write] = secret::conversation(key, &theirs, &mine);
    let mut line = Line { stream, write, read };
    match line.receive() {
        Ok(name) => Some((line, name.chars().filter(|c| !c.is_control()).take(64).collect())),
        Err(why) => {
            if why.kind() == io::ErrorKind::PermissionDenied {
                // nobody tries many codes this way
                std::thread::sleep(Duration::from_secs(1));
                let _ = line.stream.write_all(&REFUSED.to_le_bytes());
            }
            None
        }
    }
}

/// Addresses of the own network, of a private tunnel, and of this PC. Everybody else is not even greeted.
pub fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            // 100.64.0.0/10 is what tunnels such as Tailscale use
            ip.is_private() || ip.is_loopback() || ip.is_link_local() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64)
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => is_near(IpAddr::V4(ip)),
            None => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        },
    }
}

// ---- the side that is looked at -------------------------------------------------------------

#[derive(Default)]
struct News {
    /// Goes up with every reading.
    number: u64,
    text: Arc<str>,
}

/// What the page shows about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The door for the own network.
    pub open: bool,
    /// Why it could not be opened.
    pub trouble: Option<String>,
    /// How it stands with the way over the internet.
    pub afar: Afar,
    /// Who looks at the moment.
    pub viewers: Vec<String>,
}

#[derive(Default)]
struct Server {
    news: Mutex<News>,
    fresh: Condvar,
    status: Mutex<Status>,
    looking: AtomicUsize,
}

fn server() -> &'static Server {
    static SERVER: OnceLock<Server> = OnceLock::new();
    SERVER.get_or_init(Server::default)
}

pub fn status() -> Status {
    server().status.lock().map(|status| status.clone()).unwrap_or_default()
}

pub fn note(change: impl FnOnce(&mut Status)) {
    if let Ok(mut status) = server().status.lock() {
        change(&mut status);
    }
}

/// Somebody looks at this PC while this lives: it counts, and his name stands on the page.
pub struct Looking(String);

impl Looking {
    pub fn new(name: &str) -> Looking {
        server().looking.fetch_add(1, Ordering::Relaxed);
        note(|status| status.viewers.push(name.to_owned()));
        Looking(name.to_owned())
    }
}

impl Drop for Looking {
    fn drop(&mut self) {
        note(|status| {
            if let Some(at) = status.viewers.iter().position(|viewer| *viewer == self.0) {
                status.viewers.remove(at);
            }
        });
        server().looking.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn has_room() -> bool {
    server().looking.load(Ordering::Relaxed) < MOST
}

/// Whoever begins to look waits for the next reading: the last one can be from yesterday.
pub fn news_now() -> u64 {
    server().news.lock().map_or(0, |news| news.number)
}

/// The newest reading, when there is one after the one with this number.
pub fn news_after(told: u64) -> Option<(u64, Arc<str>)> {
    let news = server().news.lock().ok()?;
    (news.number != told && !news.text.is_empty()).then(|| (news.number, Arc::clone(&news.text)))
}

/// One door that is open: the port and the code it goes with.
struct Door {
    port: u16,
    code: String,
    over: Arc<AtomicBool>,
}

impl Door {
    fn open(port: u16, code: &str) -> Door {
        let over = Arc::new(AtomicBool::new(false));
        let door = Door { port, code: code.to_owned(), over: Arc::clone(&over) };
        // a door that was closed just now needs a moment to give the port back
        let mut bound = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port));
        for _ in 0..8 {
            if bound.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(60));
            bound = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port));
        }
        match bound {
            Ok(listener) => {
                note(|status| (status.open, status.trouble) = (true, None));
                let (code, stop) = (code.to_owned(), Arc::clone(&over));
                let _ = std::thread::Builder::new().name("shown to other PCs".to_owned()).spawn(move || listen(&listener, &secret::key_of(&code), &stop));
                let _ = std::thread::Builder::new().name("answers who is here".to_owned()).spawn(move || answer_calls(port, &over));
            }
            Err(why) => note(|status| (status.open, status.trouble) = (false, Some(format!("Port {port} is taken by another program ({why}).")))),
        }
        door
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        // both threads wait for somebody: this wakes them
        let own = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let _ = TcpStream::connect_timeout(&own, Duration::from_millis(300));
        if let Ok(socket) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
            let _ = socket.send_to(b"over", own);
        }
        server().fresh.notify_all();
        note(|status| (status.open, status.trouble) = (false, None));
    }
}

fn listen(listener: &TcpListener, key: &Key, over: &Arc<AtomicBool>) {
    // who has come in, with the code or without it
    let greeted = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        if over.load(Ordering::Relaxed) {
            return;
        }
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let near = stream.peer_addr().is_ok_and(|from| is_near(from.ip()));
        if !near || greeted.load(Ordering::Relaxed) >= MOST || !has_room() {
            continue;
        }
        let (key, over, now) = (*key, Arc::clone(over), Arc::clone(&greeted));
        now.fetch_add(1, Ordering::Relaxed);
        let begun = std::thread::Builder::new().name("another PC looks".to_owned()).spawn(move || {
            if let Some((line, name)) = greet(stream, &key) {
                let _here = Looking::new(&name);
                tell(line, &over);
            }
            now.fetch_sub(1, Ordering::Relaxed);
        });
        if begun.is_err() {
            greeted.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Sends every reading until the other side is gone.
fn tell(mut line: Line, over: &AtomicBool) {
    let Ok(mut news) = server().news.lock() else { return };
    let mut told = news.number;
    loop {
        let Ok((next, _)) = server().fresh.wait_timeout_while(news, Duration::from_secs(20), |news| news.number == told && !over.load(Ordering::Relaxed)) else { return };
        if over.load(Ordering::Relaxed) {
            return;
        }
        let text = Arc::clone(&next.text);
        told = next.number;
        drop(next);
        if !text.is_empty() && line.send(&text).is_err() {
            return;
        }
        let Ok(again) = server().news.lock() else { return };
        news = again;
    }
}

/// Answers the question of a Pulse that looks for others: only the name of the PC, no code and no numbers.
fn answer_calls(port: u16, over: &AtomicBool) {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)) else { return };
    let host = crate::sources::win::host_name();
    let mut buffer = [0u8; 64];
    while !over.load(Ordering::Relaxed) {
        match socket.recv_from(&mut buffer) {
            Ok((length, from)) if &buffer[..length] == CALL && is_near(from.ip()) => {
                let _ = socket.send_to(format!("{HERE}{port} {host}").as_bytes(), from);
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// Opens and closes the door as the settings say, on the thread of the sampler, and hands out the numbers
/// while somebody looks.
#[derive(Default)]
pub struct Keeper {
    door: Option<Door>,
    afar: Option<afar::Open>,
    findings: Vec<Finding>,
    looked: Option<Instant>,
    /// The port the firewall lets the own network in at, and when it was asked last.
    let_in: Option<u16>,
    asked: Option<Instant>,
}

impl Keeper {
    /// Without a rule in Windows' firewall nobody could come in, and opening the door would only bring up
    /// Windows' own question: the page asks for the rule instead.
    fn may_open(&mut self, port: u16) -> bool {
        if self.let_in == Some(port) {
            return true;
        }
        if self.asked.is_some_and(|at| at.elapsed() < Duration::from_secs(3)) {
            return false;
        }
        self.asked = Some(Instant::now());
        let exe = std::env::current_exe().map(|exe| exe.display().to_string()).unwrap_or_default();
        self.let_in = firewall::lets_in(&exe, port).then_some(port);
        self.let_in.is_some()
    }

    pub fn tick(&mut self, services: &Services, snap: &Snapshot, info: &StaticInfo, set: &UserSettings) {
        let wanted = set.share_on && secret::read_code(&set.share_code).is_some() && self.may_open(set.share_port);
        let wanted = wanted.then_some((set.share_port, set.share_code.as_str()));
        if self.door.as_ref().map(|door| (door.port, door.code.as_str())) != wanted {
            // the old one is closed before the new one opens
            self.door = None;
            self.door = wanted.map(|(port, code)| Door::open(port, code));
        }
        let wanted = secret::read_code(&set.share_code).filter(|_| set.share_far);
        if !self.afar.as_ref().map_or(wanted.is_none(), |open| wanted.as_ref().is_some_and(|code| open.is_for(&set.far_server, code))) {
            self.afar = None;
            self.afar = wanted.map(|code| afar::Open::new(&set.far_server, &code));
        }
        if server().looking.load(Ordering::Relaxed) == 0 {
            return;
        }
        if self.looked.is_none_or(|at| at.elapsed() > Duration::from_secs(3)) {
            self.looked = Some(Instant::now());
            self.findings = diagnostics::diagnose(snap, info, &set.thresholds);
        }
        let vitals = Vitals::of(snap, info, job_now(&services.training, snap.t_unix), &self.findings);
        hand_out(&vitals);
    }
}

/// A copy that only takes a picture is not shown to anybody, unless `PULSE_SAMPLE_SHARE` asks for it.
pub fn for_a_picture() -> bool {
    cfg!(feature = "samples") && std::env::var_os("PULSE_SAMPLE_SHARE").is_some()
}

pub fn hand_out(vitals: &Vitals) {
    if let Ok(mut news) = server().news.lock() {
        news.number += 1;
        news.text = vitals.json().into();
    }
    server().fresh.notify_all();
}

/// There is only one server, and two tests look at who looks.
#[cfg(test)]
pub static ALONE: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vitals::samples;

    #[test]
    fn only_the_own_network_is_near() {
        for near in ["192.168.1.20", "10.0.0.7", "172.20.3.4", "127.0.0.1", "169.254.3.3", "100.101.2.3", "fe80::1", "fd12::5", "::1", "::ffff:192.168.0.3"] {
            assert!(is_near(near.parse().unwrap()), "{near}");
        }
        for far in ["8.8.8.8", "172.32.0.1", "100.20.0.1", "100.128.0.1", "2606:4700::1111", "::ffff:1.1.1.1"] {
            assert!(!is_near(far.parse().unwrap()), "{far}");
        }
    }

    /// Two ends on this PC: the right code, a wrong one, and somebody who only shouts.
    #[test]
    fn a_pc_is_seen_with_the_code_only() {
        let _alone = ALONE.lock().unwrap_or_else(|broken| broken.into_inner());
        let code = "k7mq-3xwe-pd52";
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let over = Arc::new(AtomicBool::new(false));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (key, stop) = (secret::key_of(code), Arc::clone(&over));
        let serving = std::thread::spawn(move || listen(&listener, &key, &stop));
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));

        let mut line = call(address, &key, "DESK").unwrap();
        let trainer = samples::trainer();
        let mut seen = None;
        for _ in 0..50 {
            hand_out(&trainer);
            line.wait_at_most(Duration::from_millis(200));
            if let Ok(text) = line.receive() {
                seen = Vitals::parse(&text);
                break;
            }
        }
        assert_eq!(seen, Some(trainer));
        assert_eq!(status().viewers, ["DESK"]);

        let mut wrong = call(address, &secret::key_of("aaaa-aaaa-aaaa"), "THIEF").unwrap();
        assert_eq!(wrong.receive().unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(status().viewers, ["DESK"]);

        let mut stranger = TcpStream::connect(address).unwrap();
        stranger.write_all(b"GET / HTTP/1.1\r\nHost: somewhere\r\n\r\n").unwrap();
        stranger.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        assert!(matches!(stranger.read(&mut [0u8; 8]), Ok(0) | Err(_)));

        // the one that looked is gone: the next reading finds out
        drop(line);
        for _ in 0..100 {
            hand_out(&samples::server());
            std::thread::sleep(Duration::from_millis(20));
            if status().viewers.is_empty() {
                break;
            }
        }
        assert!(status().viewers.is_empty());
        over.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(address);
        serving.join().unwrap();
        assert_eq!(call(address, &key, "DESK").err(), Some(Trouble::NoAnswer));
    }
}
