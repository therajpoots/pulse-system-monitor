//! From PC to PC over the internet, with nobody in between who could read along.
//!
//! The two first have to find each other. For that each of them leaves a short sealed letter in a mailbox at
//! ntfy, whose name is made from the code of the PC that shows itself. In the letter stands where its writer
//! can be reached: the addresses it has itself, and the one it has for the rest of the world, which a mirror
//! (a STUN server) tells it. Then both knock at each other's doors at the same time. A router takes that for
//! the answer to what its own PC has sent, and lets it through: nothing has to be opened in it. From then on
//! the numbers go directly from one PC to the other.
//!
//! Some networks let nobody through that way. Then the numbers come through the mailbox, sealed as well, but
//! only once a minute, because ntfy carries letters and not streams.
//!
//! This PC answers only to letters that were sealed with its code, and only while "Over the internet" is on.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::json::{json_string, Json};
use crate::secret::{self, Key, Once, Seal};
use crate::share::{self, Looking, Trouble};
use crate::sources::http;

/// Where the letters are left, unless the user has a server of his own.
pub const POST: &str = "https://ntfy.sh";
/// They tell a PC which address it has for the rest of the world. Whoever answers first is enough.
#[cfg(not(test))]
const MIRRORS: [&str; 3] = ["stun.l.google.com:19302", "stun.cloudflare.com:3478", "stun.nextcloud.com:3478"];
#[cfg(test)]
const MIRRORS: [&str; 0] = [];

/// So long both sides knock before they take the slow way.
const KNOCKING: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(12) };
/// From one letter with numbers to the next on the slow way.
const SLOW: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(60) };
/// On the slow way the side that looks says so often that it still does.
const STILL_THERE: Duration = Duration::from_secs(240);
/// The side that is looked at ends when it has heard nothing for so long.
const SILENCE: Duration = Duration::from_secs(20);
/// So many doors are knocked at, and so many letters are answered within ten minutes.
const DOORS: usize = 10;
const ANSWERED: usize = 30;

// ---- the mailbox ----------------------------------------------------------------------------

/// A mailbox that only somebody with the code can know, and the key of the letters in it.
struct Mailbox {
    url: String,
    key: Key,
}

enum Mail {
    /// The line stands.
    Open,
    Nothing,
    Letter(Vec<u8>),
}

impl Mailbox {
    fn new(server: &str, key: &Key, purpose: &[u8], who: &[u8]) -> Mailbox {
        let name = secret::hex(&secret::key_for(key, &[b"the name of the mailbox for ", purpose, who]));
        Mailbox { url: format!("{}/pulse-pcs-{}", server.trim().trim_end_matches('/'), &name[..40]), key: secret::key_for(key, &[b"the letters in the mailbox for ", purpose, who]) }
    }

    /// For those who want to look at a PC.
    fn of_asks(server: &str, key: &Key) -> Mailbox {
        Mailbox::new(server, key, b"asks", &[])
    }

    /// For the answers to one of them.
    fn of_answers(server: &str, key: &Key, to: &Once) -> Mailbox {
        Mailbox::new(server, key, b"answers", to)
    }

    fn drop_in(&self, text: &[u8]) -> Result<(), String> {
        let sealed = secret::seal(&self.key, text).ok_or("the system gives no random numbers")?;
        // the server hands it on and keeps nothing
        let reply = http::post_json(&format!("{}?cache=no&firebase=no", self.url), &secret::to_signs(&sealed)).map_err(|why| why.text)?;
        match reply.status {
            200..=299 => Ok(()),
            429 => Err("the mailbox takes no more letters from this line for now".to_owned()),
            other => Err(format!("the mailbox answered {other}")),
        }
    }

    /// Reads what comes until `take` says no or the line ends. The server says every 45 seconds that it is there.
    fn watch(&self, take: &mut dyn FnMut(Mail) -> bool) -> Result<(), String> {
        http::follow(&format!("{}/json", self.url), 100, &mut |line| {
            let json = Json::parse(line);
            let field = |key: &str| json.as_ref().and_then(|json| json.get(key)).and_then(Json::text);
            take(match field("event") {
                Some("open") => Mail::Open,
                // what was not sealed with the code is nobody's business here
                Some("message") => field("message").and_then(secret::from_signs).and_then(|sealed| secret::unseal(&self.key, &sealed)).map_or(Mail::Nothing, Mail::Letter),
                _ => Mail::Nothing,
            })
        })
    }
}

/// Who writes, the number that makes this conversation another one than all before, and the doors at which the
/// writer can be reached. Without doors it only says "I am still looking".
#[derive(Clone, Debug, PartialEq)]
struct Letter {
    once: Once,
    name: String,
    doors: Vec<SocketAddr>,
}

impl Letter {
    fn write(&self) -> String {
        let once: String = self.once.iter().map(|byte| format!("{byte:02x}")).collect();
        let doors: Vec<String> = self.doors.iter().map(|door| format!("\"{door}\"")).collect();
        format!("{{\"pulse\":1,\"once\":\"{once}\",\"name\":{},\"doors\":[{}]}}", json_string(&self.name), doors.join(","))
    }

    fn read(text: &[u8]) -> Option<Letter> {
        let json = Json::parse(std::str::from_utf8(text).ok()?)?;
        let digits = json.get("once")?.text().filter(|digits| digits.len() == 32 && digits.is_ascii())?;
        let mut once = [0u8; 16];
        for (byte, at) in once.iter_mut().zip((0..32).step_by(2)) {
            *byte = u8::from_str_radix(&digits[at..at + 2], 16).ok()?;
        }
        let name = json.get("name").and_then(Json::text).unwrap_or("").chars().filter(|c| !c.is_control()).take(64).collect();
        let doors = json.get("doors").map(Json::list).unwrap_or_default().iter().filter_map(|door| door.text()?.parse().ok()).take(DOORS).collect();
        Some(Letter { once, name, doors })
    }
}

// ---- doors ----------------------------------------------------------------------------------

/// One socket for the short addresses and one for the long ones, as far as this PC has them.
struct Doors {
    sockets: Vec<UdpSocket>,
}

impl Doors {
    fn open() -> Option<Doors> {
        let places = [SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)), SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))];
        let sockets: Vec<UdpSocket> = places.iter().filter_map(|place| UdpSocket::bind(place).ok().filter(|socket| socket.set_nonblocking(true).is_ok())).collect();
        (!sockets.is_empty()).then_some(Doors { sockets })
    }

    fn socket_for(&self, to: &SocketAddr) -> Option<&UdpSocket> {
        self.sockets.iter().find(|socket| socket.local_addr().is_ok_and(|own| own.is_ipv4() == to.is_ipv4()))
    }

    fn send(&self, to: &SocketAddr, bytes: &[u8]) {
        if let Some(socket) = self.socket_for(to) {
            let _ = socket.send_to(bytes, to);
        }
    }

    /// Something that has arrived; does not wait.
    fn take(&self, buffer: &mut [u8]) -> Option<(usize, SocketAddr)> {
        self.sockets.iter().find_map(|socket| socket.recv_from(buffer).ok())
    }

    /// The address this PC has for the rest of the world.
    fn from_outside(&self) -> Vec<SocketAddr> {
        const PATIENCE: Duration = Duration::from_millis(1300);
        let Some(number) = secret::random::<12>() else { return Vec::new() };
        let mut targets: Vec<SocketAddr> = Vec::new();
        for name in MIRRORS {
            let all: Vec<SocketAddr> = name.to_socket_addrs().map(Iterator::collect).unwrap_or_default();
            targets.extend(all.iter().find(|address| address.is_ipv4()));
            targets.extend(all.iter().find(|address| address.is_ipv6()));
        }
        targets.retain(|target| self.socket_for(target).is_some());
        let (began, mut asked) = (Instant::now(), 0);
        let (mut seen, mut answers) = (Vec::new(), 0);
        let mut buffer = [0u8; 600];
        while !targets.is_empty() && answers < targets.len() && began.elapsed() < PATIENCE {
            // a question can get lost
            if began.elapsed().as_millis() / 400 >= asked {
                asked += 1;
                targets.iter().for_each(|target| self.send(target, &question(&number)));
            }
            while let Some((length, _)) = self.take(&mut buffer) {
                if let Some(address) = mirrored(&buffer[..length], &number) {
                    answers += 1;
                    if !seen.contains(&address) {
                        seen.push(address);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        seen
    }

    /// Every address at which this PC may be reached.
    fn own(&self) -> Vec<SocketAddr> {
        let mut doors = self.from_outside();
        let port = |four: bool| self.sockets.iter().filter_map(|socket| socket.local_addr().ok()).find(|own| own.is_ipv4() == four).map(|own| own.port());
        for ip in crate::sources::net::adapters().iter().filter(|adapter| adapter.up).flat_map(|adapter| &adapter.addresses) {
            let of_no_use = match ip {
                IpAddr::V4(ip) => ip.is_loopback() || ip.is_link_local(),
                IpAddr::V6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xffc0) == 0xfe80,
            };
            if let Some(port) = port(ip.is_ipv4()).filter(|_| !of_no_use || cfg!(test)) {
                let door = SocketAddr::new(*ip, port);
                if !doors.contains(&door) {
                    doors.push(door);
                }
            }
        }
        doors.truncate(DOORS);
        doors
    }
}

/// "Which address do I have?", the way STUN asks it (RFC 8489).
fn question(number: &[u8; 12]) -> [u8; 20] {
    let mut question = [0u8; 20];
    question[1] = 1;
    question[4..8].copy_from_slice(&MAGIC);
    question[8..].copy_from_slice(number);
    question
}

const MAGIC: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];

/// The address in the answer to `question`.
fn mirrored(answer: &[u8], number: &[u8; 12]) -> Option<SocketAddr> {
    if answer.get(..2)? != [1, 1] || answer.get(4..8)? != MAGIC || answer.get(8..20)? != number {
        return None;
    }
    let mask = [&MAGIC[..], number].concat();
    let mut rest = &answer[20..];
    while let Some((head, after)) = rest.split_at_checked(4) {
        let (kind, length) = (u16::from_be_bytes([head[0], head[1]]), usize::from(u16::from_be_bytes([head[2], head[3]])));
        let value = after.get(..length)?;
        // the address with a pattern laid over it, or the plain one of older servers
        if (kind == 0x0020 || kind == 0x0001) && length >= 8 {
            let plain = |at: usize| value[4 + at] ^ if kind == 0x0020 { mask[at] } else { 0 };
            let port = u16::from_be_bytes([value[2], value[3]]) ^ if kind == 0x0020 { 0x2112 } else { 0 };
            return match (value[1], length) {
                (1, 8) => Some(SocketAddr::from((Ipv4Addr::from(std::array::from_fn::<u8, 4, _>(plain)), port))),
                (2, 20) => Some(SocketAddr::from((Ipv6Addr::from(std::array::from_fn::<u8, 16, _>(plain)), port))),
                _ => None,
            };
        }
        rest = after.get(length.next_multiple_of(4)..)?;
    }
    None
}

// ---- the conversation -----------------------------------------------------------------------

const KNOCK: u8 = b'K';
/// "I have heard you": the way works in both directions.
const HEARD: u8 = b'H';
const NUMBERS: u8 = b'N';
const LOOKING: u8 = b'L';
const BYE: u8 = b'B';

/// Which numbers have been there already: every packet counts once, in whatever order they come.
#[derive(Default)]
struct Window {
    highest: u64,
    /// The one with the highest number and the 63 before it.
    seen: u64,
}

impl Window {
    fn is_new(&self, number: u64) -> bool {
        number > self.highest || (self.highest - number < 64 && (self.seen >> (self.highest - number)) & 1 == 0)
    }

    fn mark(&mut self, number: u64) {
        if number > self.highest {
            self.seen = self.seen.checked_shl((number - self.highest).min(64) as u32).unwrap_or(0) | 1;
            self.highest = number;
        } else {
            self.seen |= 1 << (self.highest - number);
        }
    }
}

/// The sealed packets of one conversation.
struct Talk {
    write: Seal,
    read: Seal,
    sent: u64,
    window: Window,
}

impl Talk {
    fn new(write: Seal, read: Seal) -> Talk {
        Talk { write, read, sent: 0, window: Window::default() }
    }

    fn close(&mut self, kind: u8, content: &[u8]) -> Option<Vec<u8>> {
        self.sent += 1;
        let sealed = self.write.close_as(self.sent, &[&[kind], content].concat())?;
        Some([&self.sent.to_le_bytes()[..], &sealed].concat())
    }

    fn open(&mut self, packet: &[u8]) -> Option<(u8, Vec<u8>)> {
        let (number, sealed) = packet.split_at_checked(8)?;
        let number = u64::from_le_bytes(number.try_into().ok()?);
        if !self.window.is_new(number) {
            return None;
        }
        let mut text = self.read.open_as(number, sealed)?;
        self.window.mark(number);
        let content = text.split_off(1.min(text.len()));
        Some((*text.first()?, content))
    }
}

/// The way that works: the socket, and the address of the other side as it is at the moment.
struct Path {
    socket: UdpSocket,
    to: SocketAddr,
}

impl Path {
    fn send(&self, talk: &mut Talk, kind: u8, content: &[u8]) {
        if let Some(packet) = talk.close(kind, content) {
            let _ = self.socket.send_to(&packet, self.to);
        }
    }

    /// Waits at most as long as the socket was told. Whoever moves to another network is followed.
    fn receive(&mut self, talk: &mut Talk) -> Option<(u8, Vec<u8>)> {
        let mut buffer = [0u8; 2048];
        let (length, from) = self.socket.recv_from(&mut buffer).ok()?;
        let (kind, content) = talk.open(&buffer[..length])?;
        self.to = from;
        if kind == KNOCK {
            self.send(talk, HEARD, &[]);
        }
        Some((kind, content))
    }
}

/// Knocks at all doors of the other side until one way works.
fn meet(doors: Doors, talk: &mut Talk, theirs: &[SocketAddr], over: &AtomicBool) -> Option<Path> {
    const EVERY: Duration = Duration::from_millis(200);
    let began = Instant::now();
    let mut knocked: Option<Instant> = None;
    let mut buffer = [0u8; 2048];
    while began.elapsed() < KNOCKING && !theirs.is_empty() && !over.load(Ordering::Relaxed) {
        if knocked.is_none_or(|at| at.elapsed() >= EVERY) {
            knocked = Some(Instant::now());
            for door in theirs {
                if let Some(packet) = talk.close(KNOCK, &[]) {
                    doors.send(door, &packet);
                }
            }
        }
        while let Some((length, from)) = doors.take(&mut buffer) {
            match talk.open(&buffer[..length]) {
                Some((KNOCK, _)) => {
                    if let Some(packet) = talk.close(HEARD, &[]) {
                        doors.send(&from, &packet);
                    }
                }
                // an answer to something of ours: it works there and back
                Some(_) => {
                    let socket = doors.socket_for(&from)?.try_clone().ok()?;
                    socket.set_nonblocking(false).ok()?;
                    return Some(Path { socket, to: from });
                }
                None => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// Numbers that are packed and cut so that each part goes into one packet of every network.
fn parts_of(number: u32, text: &str) -> Vec<Vec<u8>> {
    const ROOM: usize = 1100;
    let packed = miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 6);
    let count = packed.len().div_ceil(ROOM).clamp(1, 255) as u8;
    packed.chunks(ROOM).take(255).enumerate().map(|(at, part)| [&number.to_le_bytes()[..], &[at as u8, count], part].concat()).collect()
}

fn unpacked(packed: &[u8]) -> Option<String> {
    const MOST: usize = 256 << 10;
    String::from_utf8(miniz_oxide::inflate::decompress_to_vec_with_limit(packed, MOST).ok()?).ok()
}

/// Puts the parts together again. What is not complete when the next numbers come is left out.
#[derive(Default)]
struct Puzzle {
    number: u32,
    parts: Vec<Option<Vec<u8>>>,
}

impl Puzzle {
    fn add(&mut self, packet: &[u8]) -> Option<String> {
        let (head, part) = packet.split_at_checked(6)?;
        let number = u32::from_le_bytes(head[..4].try_into().ok()?);
        let (at, count) = (usize::from(head[4]), usize::from(head[5]));
        if number < self.number || at >= count {
            return None;
        }
        if number > self.number || self.parts.len() != count {
            (self.number, self.parts) = (number, vec![None; count]);
        }
        self.parts[at] = Some(part.to_vec());
        let whole: Option<Vec<&[u8]>> = self.parts.iter().map(Option::as_deref).collect();
        let text = unpacked(&whole?.concat());
        // the same numbers do not come twice
        (self.number, self.parts) = (number + 1, Vec::new());
        text
    }
}

// ---- the side that is looked at -------------------------------------------------------------

/// Who looks the slow way, and when they said so last.
type Renewed = Arc<Mutex<HashMap<Once, Instant>>>;

/// This PC listens for letters while this lives.
pub struct Open {
    server: String,
    code: String,
    over: Arc<AtomicBool>,
}

impl Open {
    pub fn new(server: &str, code: &str) -> Open {
        let over = Arc::new(AtomicBool::new(false));
        share::note(|status| status.afar = Afar::Opening);
        let (to, with, stop) = (server.to_owned(), code.to_owned(), Arc::clone(&over));
        let _ = std::thread::Builder::new().name("listens for letters".to_owned()).spawn(move || listen(&to, &secret::key_of(&with), &stop));
        Open { server: server.to_owned(), code: code.to_owned(), over }
    }

    pub fn is_for(&self, server: &str, code: &str) -> bool {
        self.server == server && self.code == code
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        share::note(|status| status.afar = Afar::Off);
    }
}

/// How it stands with the way over the internet.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Afar {
    #[default]
    Off,
    Opening,
    /// A letter would be read.
    Ready,
    Trouble(String),
}

fn listen(server: &str, key: &Key, over: &Arc<AtomicBool>) {
    const PAUSES: [u64; 5] = [3, 10, 30, 60, 120];
    let mailbox = Mailbox::of_asks(server, key);
    let renewed = Renewed::default();
    // letters that were answered: none of them counts a second time
    let mut known: VecDeque<(Once, Instant)> = VecDeque::new();
    let mut failed = 0;
    while !over.load(Ordering::Relaxed) {
        let mut stood = false;
        let ended = mailbox.watch(&mut |mail| {
            if over.load(Ordering::Relaxed) {
                return false;
            }
            match mail {
                Mail::Open => {
                    stood = true;
                    share::note(|status| status.afar = Afar::Ready);
                }
                Mail::Nothing => {}
                Mail::Letter(text) => {
                    let Some(letter) = Letter::read(&text) else { return true };
                    known.retain(|(_, at)| at.elapsed() < Duration::from_secs(600));
                    if known.iter().any(|(once, _)| *once == letter.once) {
                        if let Some(at) = renewed.lock().ok().as_mut().and_then(|renewed| renewed.get_mut(&letter.once)) {
                            *at = Instant::now();
                        }
                        return true;
                    }
                    if known.len() >= ANSWERED || letter.doors.is_empty() || !share::has_room() {
                        return true;
                    }
                    known.push_back((letter.once, Instant::now()));
                    let (server, key, over, renewed) = (server.to_owned(), *key, Arc::clone(over), Arc::clone(&renewed));
                    let _ = std::thread::Builder::new().name("another PC looks from afar".to_owned()).spawn(move || serve(&server, &key, &letter, &renewed, &over));
                }
            }
            true
        });
        if over.load(Ordering::Relaxed) {
            return;
        }
        failed = if stood { 0 } else { failed + 1 };
        // a line that was cut comes back in a moment; only one that does not come back is worth a word
        if let (Err(why), true) = (ended, failed > 1) {
            share::note(|status| status.afar = Afar::Trouble(why));
        } else if failed == 0 {
            share::note(|status| status.afar = Afar::Opening);
        }
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(PAUSES[failed.min(PAUSES.len() - 1)]) && !over.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// Answers one letter and tells its writer the numbers as long as he looks.
fn serve(server: &str, key: &Key, letter: &Letter, renewed: &Renewed, over: &AtomicBool) {
    let Some((doors, once)) = Doors::open().zip(secret::random::<16>()) else { return };
    let answers = Mailbox::of_answers(server, key, &letter.once);
    let own = Letter { once, name: crate::sources::win::host_name(), doors: doors.own() };
    if let Err(why) = answers.drop_in(own.write().as_bytes()) {
        share::note(|status| status.afar = Afar::Trouble(why));
        return;
    }
    let [read, write] = secret::conversation(key, &letter.once, &once);
    let mut talk = Talk::new(write, read);
    let _here = Looking::new(&format!("{} (internet)", letter.name));
    match meet(doors, &mut talk, &letter.doors, over) {
        Some(path) => tell(path, talk, over),
        None => tell_by_letter(&answers, &letter.once, renewed, over),
    }
}

/// Sends every reading directly until the other side is gone.
fn tell(mut path: Path, mut talk: Talk, over: &AtomicBool) {
    let _ = path.socket.set_read_timeout(Some(Duration::from_millis(150)));
    let (mut told, mut number, mut heard) = (share::news_now(), 0u32, Instant::now());
    while !over.load(Ordering::Relaxed) && heard.elapsed() < SILENCE {
        match path.receive(&mut talk) {
            Some((BYE, _)) => return,
            Some(_) => heard = Instant::now(),
            None => {
                let Some((next, text)) = share::news_after(told) else { continue };
                told = next;
                number += 1;
                parts_of(number, &text).iter().for_each(|part| path.send(&mut talk, NUMBERS, part));
            }
        }
    }
    path.send(&mut talk, BYE, &[]);
}

/// The slow way: a letter with numbers every minute.
fn tell_by_letter(answers: &Mailbox, who: &Once, renewed: &Renewed, over: &AtomicBool) {
    if let Ok(mut renewed) = renewed.lock() {
        renewed.insert(*who, Instant::now());
    }
    let (mut told, mut last) = (share::news_now(), None::<Instant>);
    while !over.load(Ordering::Relaxed) {
        let still = renewed.lock().is_ok_and(|renewed| renewed.get(who).is_some_and(|at| at.elapsed() < STILL_THERE * 3 / 2));
        if !still {
            break;
        }
        if last.is_none_or(|at| at.elapsed() >= SLOW) {
            if let Some((next, text)) = share::news_after(told) {
                (told, last) = (next, Some(Instant::now()));
                let _ = answers.drop_in(&[&[NUMBERS], &miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 9)[..]].concat());
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Ok(mut renewed) = renewed.lock() {
        renewed.remove(who);
    }
}

// ---- the side that looks --------------------------------------------------------------------

/// A conversation with a PC somewhere else.
pub struct Look {
    talk: Talk,
    /// `None`: no direct way was found.
    path: Option<Path>,
    puzzle: Puzzle,
    /// When this side said last that it is there.
    said: Instant,
    asks: Mailbox,
    once: Once,
    mail: Receiver<Mail>,
    _ended: Ended,
}

/// Tells the thread that reads the answers that nobody waits for them any more.
struct Ended(Arc<AtomicBool>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// So long the side that looks waits for an answer to each of its letters. The other one may just be
/// opening its mailbox again.
const WAITS: [Duration; 2] = if cfg!(test) { [Duration::from_secs(2); 2] } else { [Duration::from_secs(7), Duration::from_secs(9)] };

/// Looks for the PC that shows itself with this key, wherever it is.
pub fn look(server: &str, key: &Key, name: &str) -> Result<Look, Trouble> {
    let (doors, once) = Doors::open().zip(secret::random::<16>()).ok_or(Trouble::NoMailbox)?;
    let ended = Ended(Arc::new(AtomicBool::new(false)));
    let answers = Mailbox::of_answers(server, key, &once);
    let (tell, mail) = mpsc::channel();
    let stop = Arc::clone(&ended.0);
    let reading = std::thread::Builder::new().name("reads the answers".to_owned());
    reading.spawn(move || answers.watch(&mut |mail| !stop.load(Ordering::Relaxed) && tell.send(mail).is_ok())).map_err(|_| Trouble::NoMailbox)?;
    if !matches!(mail.recv_timeout(Duration::from_secs(15)), Ok(Mail::Open)) {
        return Err(Trouble::NoMailbox);
    }
    let asks = Mailbox::of_asks(server, key);
    let letter = Letter { once, name: name.to_owned(), doors: doors.own() };
    let mut answer = None;
    for wait in WAITS {
        asks.drop_in(letter.write().as_bytes()).map_err(|_| Trouble::NoMailbox)?;
        let since = Instant::now();
        while answer.is_none() && since.elapsed() < wait {
            if let Ok(Mail::Letter(text)) = mail.recv_timeout(Duration::from_millis(200)) {
                answer = Letter::read(&text);
            }
        }
        if answer.is_some() {
            break;
        }
    }
    let answer = answer.ok_or(Trouble::NotThere)?;
    let [write, read] = secret::conversation(key, &once, &answer.once);
    let mut talk = Talk::new(write, read);
    let path = meet(doors, &mut talk, &answer.doors, &ended.0);
    if let Some(path) = &path {
        let _ = path.socket.set_read_timeout(Some(Duration::from_millis(500)));
        path.send(&mut talk, LOOKING, &[]);
    }
    Ok(Look { talk, path, puzzle: Puzzle::default(), said: Instant::now(), asks, once, mail, _ended: ended })
}

impl Look {
    pub fn is_direct(&self) -> bool {
        self.path.is_some()
    }

    /// The next numbers. Waits for them as long as it may take on this way.
    pub fn receive(&mut self) -> io::Result<String> {
        const DIRECT: Duration = Duration::from_secs(12);
        let (since, patience) = (Instant::now(), if self.is_direct() { DIRECT } else { SLOW * 3 });
        while since.elapsed() < patience {
            let text = match &mut self.path {
                Some(path) => {
                    if self.said.elapsed() > Duration::from_secs(4) {
                        self.said = Instant::now();
                        path.send(&mut self.talk, LOOKING, &[]);
                    }
                    match path.receive(&mut self.talk) {
                        Some((NUMBERS, part)) => self.puzzle.add(&part),
                        Some((BYE, _)) => return Err(io::ErrorKind::ConnectionAborted.into()),
                        _ => None,
                    }
                }
                None => {
                    if self.said.elapsed() > STILL_THERE {
                        self.said = Instant::now();
                        let _ = self.asks.drop_in(Letter { once: self.once, name: String::new(), doors: Vec::new() }.write().as_bytes());
                    }
                    match self.mail.recv_timeout(Duration::from_millis(500)) {
                        Ok(Mail::Letter(text)) => text.split_first().filter(|(kind, _)| **kind == NUMBERS).and_then(|(_, packed)| unpacked(packed)),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::ConnectionAborted.into()),
                        _ => None,
                    }
                }
            };
            if let Some(text) = text {
                return Ok(text);
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            path.send(&mut self.talk, BYE, &[]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vitals::{samples, Vitals};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn letters_survive_the_way() {
        let letter = Letter { once: [0xa7; 16], name: "DESK \"2\"".to_owned(), doors: vec!["203.0.113.9:5000".parse().unwrap(), "[2001:db8::7]:5001".parse().unwrap()] };
        assert_eq!(Letter::read(letter.write().as_bytes()), Some(letter.clone()));
        let many = Letter { doors: vec!["10.0.0.1:1".parse().unwrap(); 40], ..letter };
        assert_eq!(Letter::read(many.write().as_bytes()).unwrap().doors.len(), DOORS);
        for wrong in ["", "{}", "{\"once\":\"12\"}", "{\"once\":\"zz345678901234567890123456789012\"}"] {
            assert_eq!(Letter::read(wrong.as_bytes()), None, "{wrong}");
        }
    }

    #[test]
    fn every_code_and_purpose_has_a_mailbox_of_its_own() {
        let (one, other) = ([1u8; 32], [2u8; 32]);
        let boxes = [Mailbox::of_asks(POST, &one), Mailbox::of_asks(POST, &other), Mailbox::of_answers(POST, &one, &[1; 16]), Mailbox::of_answers(POST, &one, &[2; 16])];
        for (n, mailbox) in boxes.iter().enumerate() {
            let name = mailbox.url.strip_prefix("https://ntfy.sh/").unwrap();
            assert!(name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'), "{name}");
            assert!(boxes[..n].iter().all(|before| before.url != mailbox.url && before.key != mailbox.key));
        }
        assert_eq!(Mailbox::of_asks(" https://post.example/ ", &one).url.matches("//").count(), 1);
    }

    /// The examples of RFC 5769, and one with the plain address.
    #[test]
    fn a_mirror_is_read() {
        let number = [0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae];
        let answer = |attributes: &[u8]| [&[1, 1, 0, attributes.len() as u8][..], &MAGIC, &number, attributes].concat();
        let name = [&[0x80, 0x22, 0, 0x0b][..], b"test vector "].concat();
        let short = answer(&[&name[..], &[0, 0x20, 0, 8, 0, 1, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]].concat());
        assert_eq!(mirrored(&short, &number), Some("192.0.2.1:32853".parse().unwrap()));
        let long = answer(&[&name[..], &[0, 0x20, 0, 0x14, 0, 2, 0xa1, 0x47, 1, 0x13, 0xa9, 0xfa, 0xa5, 0xd3, 0xf1, 0x79, 0xbc, 0x25, 0xf4, 0xb5, 0xbe, 0xd2, 0xb9, 0xd9]].concat());
        assert_eq!(mirrored(&long, &number), Some("[2001:db8:1234:5678:11:2233:4455:6677]:32853".parse().unwrap()));
        assert_eq!(mirrored(&answer(&[0, 1, 0, 8, 0, 1, 0x12, 0x34, 10, 0, 0, 9]), &number), Some("10.0.0.9:4660".parse().unwrap()));
        assert_eq!((mirrored(&short, &[0; 12]), mirrored(&short[..30], &number), mirrored(&[], &number)), (None, None, None));
        assert_eq!(question(&number)[..8], [0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
    }

    #[test]
    fn no_packet_counts_twice() {
        let mut window = Window::default();
        for (number, new) in [(1, true), (1, false), (4, true), (2, true), (2, false), (3, true), (70, true), (4, false), (7, true), (7, false), (500, true), (300, false)] {
            assert_eq!(window.is_new(number), new, "{number}");
            if new {
                window.mark(number);
            }
        }
    }

    #[test]
    fn numbers_are_put_together_in_any_order() {
        // letters without any order, which cannot be packed much
        let mut dice = 7u32;
        let text: String = (0..6_000)
            .map(|_| {
                dice ^= dice << 13;
                dice ^= dice >> 17;
                dice ^= dice << 5;
                char::from(b' ' + (dice % 90) as u8)
            })
            .collect();
        let parts = parts_of(3, &text);
        assert!(parts.len() > 2 && parts.iter().all(|part| part.len() < 1200));
        let mut puzzle = Puzzle::default();
        // one part of the numbers before got lost
        assert_eq!(puzzle.add(&parts_of(2, &text)[1]), None);
        let mut seen: Vec<Option<String>> = parts.iter().rev().map(|part| puzzle.add(part)).collect();
        assert_eq!(seen.pop(), Some(Some(text)));
        assert!(seen.iter().all(Option::is_none));
        assert_eq!((puzzle.add(&parts[0]), puzzle.add(&[1, 2]), puzzle.add(&[9, 0, 0, 0, 5, 5, 1])), (None, None, None));
    }

    /// Does what ntfy does: hands a letter to everybody who reads the same mailbox at that moment.
    fn post_office() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let readers: Arc<Mutex<Vec<(String, TcpStream)>>> = Arc::default();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let readers = Arc::clone(&readers);
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let mut lines = BufReader::new(stream.try_clone().unwrap());
                    let mut head = Vec::new();
                    loop {
                        let mut line = String::new();
                        if lines.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                            break;
                        }
                        head.push(line.trim().to_owned());
                    }
                    let path = head.first().and_then(|line| line.split(' ').nth(1)).unwrap_or_default().to_owned();
                    let name = path.trim_start_matches('/').split(['/', '?']).next().unwrap_or_default().to_owned();
                    let chunk = |line: &str| format!("{:x}\r\n{line}\n\r\n", line.len() + 1);
                    if head.first().is_some_and(|line| line.starts_with("GET")) {
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{}", chunk("{\"event\":\"open\"}"));
                        readers.lock().unwrap().push((name, stream));
                        return;
                    }
                    let length = head.iter().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
                    let mut body = vec![0u8; length];
                    lines.read_exact(&mut body).unwrap();
                    assert!(length <= 4096, "{length}");
                    let line = chunk(&format!("{{\"event\":\"message\",\"message\":{}}}", json_string(&String::from_utf8(body).unwrap())));
                    readers.lock().unwrap().iter_mut().filter(|(of, _)| *of == name).for_each(|(_, reader)| drop(reader.write_all(line.as_bytes())));
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
                });
            }
        });
        address
    }

    /// Everything on this PC: the letters, the knocking, the numbers, and the slow way without doors.
    #[test]
    fn a_pc_is_found_over_the_mailbox() {
        let _alone = share::ALONE.lock().unwrap_or_else(|broken| broken.into_inner());
        let (server, code) = (post_office(), "k7mq-3xwe-pd52");
        let key = secret::key_of(code);
        let open = Open::new(&server, code);
        let handing = Arc::new(AtomicBool::new(true));
        let more = Arc::clone(&handing);
        let hands = std::thread::spawn(move || {
            while more.load(Ordering::Relaxed) {
                share::hand_out(&samples::trainer());
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        for _ in 0..200 {
            if share::status().afar == Afar::Ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(share::status().afar, Afar::Ready);

        let mut line = look(&server, &key, "DESK").unwrap();
        assert!(line.is_direct());
        assert_eq!(line.receive().ok().and_then(|text| Vitals::parse(&text)), Some(samples::trainer()));
        assert!(share::status().viewers.contains(&"DESK (internet)".to_owned()));
        drop(line);

        // nobody answers to another code
        assert_eq!(look(&server, &secret::key_of("aaaa-aaaa-aaaa"), "THIEF").err(), Some(Trouble::NotThere));

        // a side that cannot be reached gets its numbers by letter
        let once = [5u8; 16];
        let (tell, mail) = mpsc::channel();
        let answers = Mailbox::of_answers(&server, &key, &once);
        std::thread::spawn(move || answers.watch(&mut |mail| tell.send(mail).is_ok()));
        assert!(matches!(mail.recv_timeout(Duration::from_secs(15)), Ok(Mail::Open)));
        let nowhere = Letter { once, name: "AWAY".to_owned(), doors: vec!["127.0.0.1:9".parse().unwrap()] };
        Mailbox::of_asks(&server, &key).drop_in(nowhere.write().as_bytes()).unwrap();
        let numbers = (0..60).find_map(|_| match mail.recv_timeout(Duration::from_secs(1)) {
            Ok(Mail::Letter(text)) if text[0] == NUMBERS => unpacked(&text[1..]),
            _ => None,
        });
        assert_eq!(numbers.and_then(|text| Vitals::parse(&text)), Some(samples::trainer()));

        drop(open);
        assert_eq!(share::status().afar, Afar::Off);
        handing.store(false, Ordering::Relaxed);
        hands.join().unwrap();
    }
}
