//! The programs behind the traffic and every open connection: two pages of the network details, and
//! what one program does on the network. The lists are put together once per second, and only
//! while they are open. Here is also the field of the Network tab that looks a program up.

use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;

use egui::{pos2, vec2, Align2, Color32, Context, FontId, Id, Rect, RichText, Sense, Ui};

use crate::appicon;
use crate::blocklist::Blocker;
use crate::engine::{self, UiCmd};
use crate::icons::Icon;
use crate::limit_panel::Aim;
use crate::program_notes::Notes;
use crate::program_panel::menu_row;
use crate::shell::Popup;
use crate::snapshot::{ConnSample, ProcSample, Snapshot};
use crate::sources::flows::{self, NetBytes, Talker};
use crate::sources::net::{host_name, is_local, program_origin, service_name};
use crate::sources::win;
use crate::table::{numbers, unless_zero, words, Clicks, Column, Pen, Sort, Table, NOTHING};
use crate::tabs::{anim, TabCtx, TabState};
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::trust::{self, Seal};
use crate::widgets::*;
use crate::{owners, zoom};

/// Seconds between two readings of the lists.
const EVERY_S: f64 = 0.95;
/// The order stays as it is this long after the pointer last moved over a table.
const HOLD_S: f32 = 10.0;
/// Points of the small graphs: two minutes.
const POINTS: usize = 120;
/// Bytes per second from which a program counts as active.
const ACTIVE: f64 = 100.0;

// ---- how a program uses the network ----------------------------------------------------------

/// The rhythm of a program, the ones worth a look first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Habit {
    Uploads,
    Signal,
    Downloads,
    Bursts,
    Active,
    Quiet,
}

impl Habit {
    pub fn of(t: &Talker) -> Self {
        /// Shorter than this nothing is called "nonstop" or "regular".
        const LEAST_S: f32 = 45.0;
        let nonstop = |way: Option<f32>, share: f32| way.is_some_and(|s| s >= LEAST_S) && share >= 70.0;
        if nonstop(t.sending_s, t.up_pct) && t.bytes.sent > 64 << 10 {
            Habit::Uploads
        } else if t.seen_s >= LEAST_S && t.every_s.is_some_and(|s| s >= 3.0) && t.unsteady.is_some_and(|u| u < 0.35) {
            Habit::Signal
        } else if nonstop(t.receiving_s, t.down_pct) && t.bytes.received > 1 << 20 {
            Habit::Downloads
        } else if t.bursts_per_min >= 6.0 {
            Habit::Bursts
        } else if t.up_pct < 5.0 && t.down_pct < 5.0 {
            Habit::Quiet
        } else {
            Habit::Active
        }
    }

    fn word(self) -> &'static str {
        match self {
            Habit::Uploads => "Uploads nonstop",
            Habit::Signal => "Regular signal",
            Habit::Downloads => "Downloads nonstop",
            Habit::Bursts => "Bursts",
            Habit::Active => "Active",
            Habit::Quiet => "Quiet",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Habit::Uploads => RED,
            Habit::Signal | Habit::Downloads => AMBER,
            Habit::Bursts => BLUE,
            Habit::Active => GREEN,
            Habit::Quiet => DIM(),
        }
    }

    fn meaning(self) -> &'static str {
        match self {
            Habit::Uploads => "Normal for a backup, a cloud sync or a video call. A program you do not know should not do this.",
            Habit::Signal => "Update checks, chat programs, telemetry and cloud sync behave like this, and so does spyware that reports home. Look at who made it and where it sends to.",
            Habit::Downloads => "A download, a stream or a large sync.",
            Habit::Bursts => "Typical for browsers, games and chat programs while they are used.",
            Habit::Active => "It uses the network now and then, neither without a pause nor at a steady interval.",
            Habit::Quiet => "It hardly uses the network.",
        }
    }

    /// What was measured, in words.
    fn sentence(self, t: &Talker) -> String {
        let long = |s: Option<f32>| fmt_duration(s.unwrap_or(0.0) as f64);
        match self {
            Habit::Uploads => format!("It has been sending without a pause for {}.", long(t.sending_s)),
            Habit::Signal => {
                let every = t.every_s.unwrap_or(0.0);
                let give = t.unsteady.unwrap_or(0.0) * every;
                format!("It sends something every {}, give or take {}.", seconds_text(every), seconds_text(give.max(0.1)))
            }
            Habit::Downloads => format!("It has been receiving without a pause for {}.", long(t.receiving_s)),
            Habit::Bursts => format!("It sends in short bursts, about {:.0} per minute.", t.bursts_per_min),
            Habit::Active => format!("In the last two minutes it sent in {:.0} % and received in {:.0} % of the seconds.", t.up_pct, t.down_pct),
            Habit::Quiet => "Hardly anything in the last two minutes.".to_owned(),
        }
    }
}

/// "0.4 s", "12 s", "3 min 20 s"
fn seconds_text(s: f32) -> String {
    match s {
        s if s < 9.95 => format!("{s:.1} s"),
        s if s < 99.5 => format!("{s:.0} s"),
        s => {
            let s = s.round() as u32;
            match s % 60 {
                0 => format!("{} min", s / 60),
                rest => format!("{} min {rest} s", s / 60),
            }
        }
    }
}

/// How long ago, for a narrow column.
fn since_text(s: f32) -> String {
    match s {
        s if s < 3.0 => "now".to_owned(),
        s if s < 100.0 => format!("{s:.0} s"),
        s if s < 6000.0 => format!("{:.0} min", s / 60.0),
        s => format!("{:.1} h", s / 3600.0),
    }
}

/// Places that programs normally do not run from.
fn unusual(origin: &str) -> bool {
    matches!(origin, "TEMP folder" | "Downloads / Desktop" | "network share")
}

fn origin_color(origin: &str) -> Color32 {
    match origin {
        "TEMP folder" | "Downloads / Desktop" => RED,
        "user profile (AppData)" | "user profile" | "network share" => AMBER,
        "Windows" | "Microsoft Store app" | "Program Files" | "snap or flatpak" | "installed by the system" => DIM(),
        _ => MUTED(),
    }
}

fn origin_tip(origin: &str) -> &'static str {
    match origin {
        "Windows" => "Part of Windows.",
        "Microsoft Store app" => "Installed from the Microsoft Store.",
        "Program Files" => "Installed for everybody on this PC, where programs belong.",
        "TEMP folder" => "It runs from the folder for temporary files. Setups do that for a short time; anything else there deserves a second look.",
        "Downloads / Desktop" => "It runs from Downloads or the Desktop: it was not installed, somebody started the file directly.",
        "user profile (AppData)" => here!("Installed for you alone, without asking an administrator. Many normal programs do that (Discord, VS Code), and unwanted ones too."),
        "user profile" => "It runs from your own folders.",
        "network share" => "It runs from another computer.",
        "snap or flatpak" => "Installed from a store of programs, and shut off from most of the PC.",
        "installed by the system" => "Installed by the package manager, for everybody on this PC.",
        "installed in /opt" => "Installed for everybody on this PC, outside of the package manager or by a package of its maker.",
        "your home folder" => "It runs from your own folders: installed for you alone, or started as a file.",
        _ => "It runs from a folder of its own.",
    }
}

// ---- one line per program ---------------------------------------------------------------------

struct App {
    pid: u32,
    name: String,
    /// Lowercase name for the order and the search.
    key: String,
    path: String,
    origin: &'static str,
    /// The signature of its file, once it has been read.
    seal: Option<Seal>,
    /// Open connections, the ones to the internet among them, and ports that wait for somebody.
    links: usize,
    internet: usize,
    listening: usize,
    /// Only when the traffic is measured.
    talker: Option<Talker>,
    habit: Option<Habit>,
    /// Windows tells its traffic only to an administrator.
    closed: bool,
    down: f64,
    up: f64,
}

impl App {
    fn new(pid: u32, name: &str) -> Self {
        let name = flows::shown_name(pid, name);
        Self {
            pid,
            key: name.to_lowercase(),
            name,
            path: String::new(),
            origin: "",
            seal: None,
            links: 0,
            internet: 0,
            listening: 0,
            talker: None,
            habit: None,
            closed: false,
            down: 0.0,
            up: 0.0,
        }
    }

    fn ended(&self) -> bool {
        self.talker.as_ref().is_some_and(|t| t.ended)
    }

    fn bytes(&self) -> NetBytes {
        self.talker.as_ref().map(|t| t.bytes).unwrap_or_default()
    }

    /// What is wrong with its signature; nothing as long as that is not known.
    fn doubt(&self) -> &'static str {
        match &self.seal {
            Some(Seal::None) => "not signed",
            Some(Seal::Broken(..)) => "signature not valid",
            _ => "",
        }
    }

    fn matches(&self, words: &str) -> bool {
        words.is_empty() || self.key.contains(words) || self.path.to_lowercase().contains(words) || self.pid.to_string() == words
    }

    /// One line of the measured table.
    fn draw_live(&self, pen: &mut Pen) {
        let t = self.talker.as_ref();
        pen.process(self.pid, &self.name, self.doubt());
        match self.habit {
            _ if self.ended() => pen.tag("ended", DIM()),
            Some(habit) => pen.tag(habit.word(), habit.color()),
            None => pen.colored(if self.closed { "needs admin" } else { NOTHING }, DIM()),
        }
        let every = t.and_then(|t| t.every_s).filter(|_| self.habit == Some(Habit::Signal));
        match every {
            Some(s) => pen.text(&format!("every {}", if s < 99.5 { format!("{s:.0} s") } else { format!("{:.0} min", s / 60.0) })),
            None => pen.colored(NOTHING, DIM()),
        }
        for (bps, color) in [(self.down, GREEN), (self.up, BLUE)] {
            if bps < 1.0 {
                pen.colored_number(NOTHING, DIM());
            } else {
                pen.colored_number(&fmt_net_rate(bps), color);
            }
        }
        let bytes = self.bytes();
        pen.number(&unless_zero(bytes.received as f64, || fmt_bytes(bytes.received)));
        pen.number(&unless_zero(bytes.sent as f64, || fmt_bytes(bytes.sent)));
        pen.number(&unless_zero(self.internet as f64, || self.internet.to_string()));
        pen.number(&t.and_then(|t| t.last_upload_s).map_or(NOTHING.to_owned(), since_text));
    }

    /// One line when only the connections are known.
    fn draw_plain(&self, pen: &mut Pen) {
        pen.process(self.pid, &self.name, self.doubt());
        pen.colored(if self.origin.is_empty() { NOTHING } else { self.origin }, origin_color(self.origin));
        for n in [self.links, self.internet, self.listening] {
            pen.number(&unless_zero(n as f64, || n.to_string()));
        }
    }

    fn tip(&self) -> String {
        let mut tip = format!("{} (ID {})", self.name, self.pid);
        if !self.path.is_empty() {
            tip += &format!("\n{}", self.path);
        }
        match &self.seal {
            Some(Seal::Good(signer)) if !signer.is_empty() => tip += &format!("\nSigned by {signer}"),
            Some(Seal::None) => tip += "\nNot signed: nobody vouches for this file. Many small tools are harmless all the same.",
            Some(seal @ Seal::Broken(..)) => tip += &format!("\nSignature: {}", seal.words()),
            _ => {}
        }
        if let (Some(habit), Some(t)) = (self.habit.filter(|_| !self.ended()), &self.talker) {
            tip += &format!("\n{}\n{}", habit.sentence(t), habit.meaning());
        } else if self.closed {
            tip += &format!("\n{}", crate::words::shown(CLOSED));
        }
        tip + "\nDouble click: where it sends to and receives from."
    }
}

const CLOSED: &str = "Windows tells how much it sends and receives only to an administrator.";

const LIVE: [Column; 9] = [
    words("Program", 0.0, 0, ""),
    words("Pattern", 126.0, 0, "How it uses the network, from the last two minutes. Point at a line to read what it means."),
    words("Rhythm", 84.0, 5, "The time from one upload to the next, when they come at a steady interval."),
    numbers("Down now", 82.0, 2, "What it receives per second, averaged over about three seconds."),
    numbers("Up now", 82.0, 1, "What it sends per second, averaged over about three seconds."),
    numbers("Received", 78.0, 4, "Since Pulse began to measure."),
    numbers("Sent", 78.0, 3, "Since Pulse began to measure."),
    numbers("Internet", 64.0, 7, "Open connections to computers outside your own network."),
    numbers("Last upload", 82.0, 8, "How long ago it last sent something."),
];

const PLAIN: [Column; 5] = [
    words("Program", 0.0, 0, ""),
    words("Runs from", 150.0, 2, "The kind of folder the program file lies in. Red places are unusual."),
    numbers("Connections", 92.0, 0, "Open connections to other computers."),
    numbers("Internet", 76.0, 1, "The ones to computers outside your own network."),
    numbers("Listening", 76.0, 3, "Ports on which it waits for somebody to connect."),
];

/// The order that a first click on a heading gives: what is most, or most worth a look, first.
fn compare(measured: bool, sort: Sort, a: &App, b: &App) -> Ordering {
    let last = |app: &App| app.talker.as_ref().and_then(|t| t.last_upload_s).unwrap_or(f32::MAX);
    let every = |app: &App| app.talker.as_ref().filter(|_| app.habit == Some(Habit::Signal)).and_then(|t| t.every_s).unwrap_or(f32::MAX);
    let habit = |app: &App| app.habit.filter(|_| !app.ended()).map_or(9, |h| h as u8);
    let by = match (measured, sort.column) {
        (true, 1) => habit(a).cmp(&habit(b)),
        (true, 2) => every(a).total_cmp(&every(b)),
        (true, 3) => b.down.total_cmp(&a.down),
        (true, 4) => b.up.total_cmp(&a.up),
        (true, 5) => b.bytes().received.cmp(&a.bytes().received),
        (true, 6) => b.bytes().sent.cmp(&a.bytes().sent),
        (true, 7) | (false, 3) => b.internet.cmp(&a.internet),
        (true, 8) => last(a).total_cmp(&last(b)),
        (false, 1) => (Reverse(unusual(a.origin)), a.origin).cmp(&(Reverse(unusual(b.origin)), b.origin)),
        (false, 2) => b.links.cmp(&a.links),
        (false, 4) => b.listening.cmp(&a.listening),
        _ => a.key.cmp(&b.key),
    };
    let by = if sort.reversed { by.reverse() } else { by };
    by.then_with(|| a.key.cmp(&b.key)).then(a.pid.cmp(&b.pid))
}

/// Which programs are listed.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Pick {
    #[default]
    All,
    Now,
    Uploads,
    Signals,
    Internet,
    Listening,
    Unusual,
    Unsigned,
}

impl Pick {
    const ALL: [(Pick, &'static str, &'static str); 8] = [
        (Pick::All, "All", "Every program with traffic or an open connection."),
        (Pick::Now, "Active now", "Programs that send or receive at this moment."),
        (Pick::Uploads, "Uploads nonstop", "Programs that have been sending for at least 45 seconds without a pause."),
        (Pick::Signals, "Regular signal", "Programs that send something at a steady interval."),
        (Pick::Internet, "On the internet", "Programs with an open connection outside your own network."),
        (Pick::Listening, "Listening", "Programs that wait for others to connect to this PC."),
        (Pick::Unusual, "Unusual place", "Programs that run from TEMP, Downloads, the Desktop or another computer."),
        (Pick::Unsigned, "Not signed", "Programs without a valid signature: nobody vouches for their files."),
    ];

    fn shows(self, app: &App) -> bool {
        match self {
            Pick::All => true,
            Pick::Now => app.down + app.up >= ACTIVE,
            Pick::Uploads => app.habit == Some(Habit::Uploads) && !app.ended(),
            Pick::Signals => app.habit == Some(Habit::Signal) && !app.ended(),
            Pick::Internet => app.internet > 0,
            Pick::Listening => app.listening > 0,
            Pick::Unusual => unusual(app.origin),
            Pick::Unsigned => !app.doubt().is_empty() && !app.ended(),
        }
    }
}

// ---- one line per connection --------------------------------------------------------------------

struct Link {
    name: String,
    key: String,
    side: Side,
    at: ConnSample,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Side {
    #[default]
    Internet,
    Local,
    Waiting,
    All,
}

impl Side {
    const ALL: [(Side, &'static str, &'static str); 4] = [
        (Side::Internet, "Internet", "Connections to computers outside your own network."),
        (Side::Local, "Own network", "Connections inside this PC and to other devices at home or in the office."),
        (Side::Waiting, "Waiting", "Ports on which a program waits for others to connect or to send something."),
        (Side::All, "All", "Also the ones that are only being closed."),
    ];

    fn of(c: &ConnSample) -> Self {
        match c.remote {
            None => Side::Waiting,
            // closed by its program, Windows only waits for late packets
            Some(_) if c.pid == 0 => Side::All,
            Some(ip) if is_local(&ip) => Side::Local,
            Some(_) => Side::Internet,
        }
    }

    fn shows(self, link: &Link) -> bool {
        self == Side::All || self == link.side
    }
}

const LINKS: [Column; 7] = [
    words("Program", 160.0, 0, ""),
    words("Where to", 0.0, 0, "The name of the other computer, when it has one."),
    words("Address", 176.0, 3, "Address and port of the other computer."),
    words("Service", 88.0, 2, "What the port is normally used for."),
    words("Protocol", 66.0, 5, "TCP keeps a connection open; UDP only sends single packets."),
    numbers("Local port", 80.0, 4, "The port on this PC."),
    words("State", 92.0, 1, ""),
];

/// Word, colour and explanation of a connection's state.
fn state_words(state: &str) -> (&'static str, Color32, &'static str) {
    match state {
        "established" => ("connected", GREEN, "Open: data can go both ways."),
        "listening" => ("waits", TEAL, "Waits for somebody to connect."),
        "syn sent" => ("asking", AMBER, "This PC asked for a connection and has no answer yet."),
        "syn received" => ("asking", AMBER, "The other computer asked for a connection."),
        "udp" => ("open", MUTED(), "Can send and receive single packets."),
        _ => ("closing", DIM(), "One of the two sides has closed it."),
    }
}

fn address(ip: &IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V6(_) => format!("[{ip}]:{port}"),
        IpAddr::V4(_) => format!("{ip}:{port}"),
    }
}

/// Who may connect to a waiting port.
fn open_to(ip: &IpAddr) -> &'static str {
    if ip.is_unspecified() {
        "any computer may connect"
    } else if ip.is_loopback() {
        "only this PC"
    } else {
        "computers in this network"
    }
}

impl Link {
    fn new(c: &ConnSample, running: &HashMap<u32, &ProcSample>) -> Self {
        let name = match c.pid {
            0 => "already closed".to_owned(),
            pid => flows::shown_name(pid, running.get(&pid).map_or("", |p| &p.name)),
        };
        Self { key: name.to_lowercase(), name, side: Side::of(c), at: c.clone() }
    }

    fn service(&self) -> Option<&'static str> {
        let port = if self.at.remote.is_some() { self.at.remote_port } else { self.at.local_port };
        service_name(port, self.at.tcp)
    }

    fn matches(&self, words: &str) -> bool {
        if words.is_empty() || self.key.contains(words) || self.at.pid.to_string() == words {
            return true;
        }
        let ends = [self.at.remote.map(|ip| address(&ip, self.at.remote_port)), Some(address(&self.at.local, self.at.local_port))];
        ends.iter().flatten().any(|text| text.contains(words))
            || self.service().is_some_and(|s| s.to_lowercase().contains(words))
            || self.at.remote.and_then(host_name).is_some_and(|host| host.to_lowercase().contains(words))
            || self.owner().is_some_and(|owner| owner.to_lowercase().contains(words))
    }

    fn owner(&self) -> Option<&'static str> {
        self.at.remote.and_then(|ip| owners::of(&ip))
    }

    fn draw(&self, pen: &mut Pen) {
        let c = &self.at;
        if c.pid == 0 {
            pen.quiet(true);
        }
        pen.process(c.pid, &self.name, "");
        // a narrow table has no column for the address: then it stands where the name would
        let narrow = !pen.shows(1);
        match c.remote {
            Some(ip) => {
                match (host_name(ip), owners::of(&ip)) {
                    (Some(host), _) => pen.host(&host, MUTED()),
                    (None, Some(owner)) if narrow => pen.text(&format!("{owner} · {}", address(&ip, c.remote_port))),
                    (None, Some(owner)) => pen.colored(owner, MUTED()),
                    (None, None) if narrow => pen.text(&address(&ip, c.remote_port)),
                    (None, None) if is_local(&ip) => pen.colored(if ip.is_loopback() { "this PC" } else { "your own network" }, DIM()),
                    (None, None) => pen.colored("no name", DIM()),
                }
                pen.text(&address(&ip, c.remote_port));
            }
            None => {
                let color = if c.local.is_unspecified() { TEXT() } else { DIM() };
                let who = open_to(&c.local);
                if narrow {
                    pen.colored(&format!("port {} · {who}", c.local_port), color);
                } else {
                    pen.colored(who, color);
                }
                pen.colored(&address(&c.local, c.local_port), DIM());
            }
        }
        pen.text(self.service().unwrap_or(NOTHING));
        pen.colored(if c.tcp { "TCP" } else { "UDP" }, MUTED());
        pen.number(&c.local_port.to_string());
        let (word, color, _) = state_words(&c.state);
        pen.tag(word, color);
    }

    fn tip(&self) -> String {
        let c = &self.at;
        let (_, _, meaning) = state_words(&c.state);
        let mut tip = format!("{} (ID {})\nfrom {}", self.name, c.pid, address(&c.local, c.local_port));
        if let Some(ip) = c.remote {
            tip += &format!("\nto {}", address(&ip, c.remote_port));
            for more in [host_name(ip), self.owner().map(|o| format!("in the network of {o}"))].into_iter().flatten() {
                tip += &format!("\n{more}");
            }
        }
        tip + &format!("\n{} ({}): {meaning}", if c.tcp { "TCP" } else { "UDP" }, c.state)
    }
}

fn compare_links(sort: Sort, a: &Link, b: &Link) -> Ordering {
    // names of computers after the ones without
    let host = |l: &Link| l.at.remote.and_then(host_name).or_else(|| l.owner().map(str::to_owned)).map_or((1, String::new()), |h| (0, h.to_lowercase()));
    let by = match sort.column {
        1 => host(a).cmp(&host(b)),
        2 => a.at.remote.cmp(&b.at.remote),
        3 => a.service().unwrap_or("~").cmp(b.service().unwrap_or("~")),
        4 => b.at.tcp.cmp(&a.at.tcp),
        5 => a.at.local_port.cmp(&b.at.local_port),
        6 => state_words(&a.at.state).0.cmp(state_words(&b.at.state).0),
        _ => a.key.cmp(&b.key),
    };
    let by = if sort.reversed { by.reverse() } else { by };
    by.then_with(|| a.key.cmp(&b.key)).then_with(|| (a.at.pid, a.at.remote, a.at.remote_port, a.at.local_port).cmp(&(b.at.pid, b.at.remote, b.at.remote_port, b.at.local_port)))
}

// ---- the lists ------------------------------------------------------------------------------------

/// Bytes of a program at the last reading, and what it moves per second.
#[derive(Clone, Copy, Default)]
struct Rate {
    bytes: NetBytes,
    down: f64,
    up: f64,
}

struct Chosen {
    pid: u32,
    name: String,
}

/// The other end of the chosen program's traffic.
struct End {
    ip: IpAddr,
    port: u16,
    tcp: bool,
    bytes: NetBytes,
    /// Connections that are open to it.
    open: usize,
    state: String,
}

/// A port on which a program waits for others.
struct Port {
    number: u16,
    tcp: bool,
    /// Other computers can reach it, not only programs on this PC.
    outside: bool,
}

pub struct Lists {
    built: f64,
    dirty: bool,
    held: bool,
    pub search: String,
    pick: Pick,
    side: Side,
    by: Sort,
    by_plain: Sort,
    by_link: Sort,
    rates: HashMap<u32, Rate>,
    apps: Vec<App>,
    rows: Vec<usize>,
    order: Vec<u32>,
    counts: [usize; 8],
    links: Vec<Link>,
    link_rows: Vec<usize>,
    side_counts: [usize; 4],
    with_links: bool,
    chosen: Option<Chosen>,
    ends: Vec<End>,
    ports: Vec<Port>,
    /// Download and upload of the chosen program, once per second.
    track: VecDeque<(f32, f32)>,
    popup: Popup,
    notes: Notes,
}

impl Default for Lists {
    fn default() -> Self {
        Self {
            built: 0.0,
            dirty: false,
            held: false,
            search: String::new(),
            pick: Pick::All,
            side: Side::Internet,
            by: Sort::by(5),
            by_plain: Sort::by(2),
            by_link: Sort::by(0),
            rates: HashMap::new(),
            apps: Vec::new(),
            rows: Vec::new(),
            order: Vec::new(),
            counts: [0; 8],
            links: Vec::new(),
            link_rows: Vec::new(),
            side_counts: [0; 4],
            with_links: false,
            chosen: None,
            ends: Vec::new(),
            ports: Vec::new(),
            track: VecDeque::new(),
            popup: Popup::default(),
            notes: Notes::default(),
        }
    }
}

impl Lists {
    /// Brings the lists up to date. `with_links`: the page with every connection is shown.
    pub fn follow(&mut self, ctx: &Context, cx: &TabCtx, with_links: bool) {
        let fresh = (cx.snap.t_unix - self.built).abs() >= EVERY_S;
        if !fresh && !self.dirty && self.with_links == with_links {
            return;
        }
        self.dirty = false;
        self.with_links = with_links;
        if fresh {
            self.read(ctx, cx.snap);
        }
        self.arrange(cx.snap.net_apps_available);
        if with_links {
            self.read_links(cx.snap);
        } else {
            self.links = Vec::new();
        }
        self.notes.read_wanted(ctx);
    }

    /// Something in the search or the filters changed.
    pub fn changed(&mut self) {
        self.dirty = true;
        self.held = false;
    }

    /// The details of a program lie above the page.
    pub fn popup_open(&self) -> bool {
        self.popup.is_open()
    }

    /// Who has traffic, and who has connections.
    fn read(&mut self, ctx: &Context, snap: &Snapshot) {
        let span = snap.t_unix - self.built;
        self.built = snap.t_unix;
        let running: HashMap<u32, &ProcSample> = snap.processes.iter().map(|p| (p.pid, p)).collect();
        let mut apps: HashMap<u32, App> = HashMap::new();
        let mut rates = HashMap::new();
        let talkers = if snap.net_apps_available { flows::talkers() } else { Vec::new() };
        for t in talkers {
            let mut rate = Rate { bytes: t.bytes, ..Rate::default() };
            if let Some(old) = self.rates.get(&t.pid).filter(|_| span > 0.0 && span < 10.0) {
                let smooth = |old_rate: f64, new: u64, old: u64| old_rate * 0.6 + new.saturating_sub(old) as f64 / span * 0.4;
                rate.down = smooth(old.down, t.bytes.received, old.bytes.received);
                rate.up = smooth(old.up, t.bytes.sent, old.bytes.sent);
            }
            rates.insert(t.pid, rate);
            let mut app = App::new(t.pid, &t.name);
            (app.down, app.up) = (rate.down, rate.up);
            app.habit = Some(Habit::of(&t));
            app.talker = Some(t);
            apps.insert(app.pid, app);
        }
        self.rates = rates;
        for c in snap.connections.iter().filter(|c| c.pid != 0) {
            let app = apps.entry(c.pid).or_insert_with(|| App::new(c.pid, running.get(&c.pid).map_or("", |p| &p.name)));
            match c.remote {
                Some(ip) => {
                    app.links += 1;
                    app.internet += usize::from(!is_local(&ip));
                }
                None => app.listening += usize::from(c.tcp),
            }
        }
        // without an administrator Windows only counts for the programs of the user
        let counted = snap.net_apps_available && !snap.net_ends_available;
        for app in apps.values_mut().filter(|app| !app.ended()) {
            app.closed = counted && app.talker.is_none() && (app.pid <= 4 || flows::refused(app.pid));
            if matches!(app.pid, 0 | 4) {
                app.origin = here!("Windows");
            } else if let Some(path) = appicon::path_of(ctx, app.pid, &app.name) {
                app.origin = program_origin(&path);
                app.seal = trust::seal_of(&path);
                app.path = path;
            }
        }
        self.apps = apps.into_values().collect();

        let subject = self.chosen.as_ref().and_then(|c| self.apps.iter().find(|a| a.pid == c.pid));
        if let Some(app) = subject {
            if self.track.len() == POINTS {
                self.track.pop_front();
            }
            self.track.push_back((app.down as f32, app.up as f32));
            self.ends = ends(app.pid, snap);
            self.ports = ports(app.pid, snap);
        }
    }

    /// Filters and sorts the programs.
    fn arrange(&mut self, measured: bool) {
        self.counts = Pick::ALL.map(|(pick, ..)| self.apps.iter().filter(|app| pick.shows(app)).count());
        let words = self.search.trim().to_lowercase();
        let sort = if measured { self.by } else { self.by_plain };
        let apps = &self.apps;
        let mut rows: Vec<usize> = (0..apps.len()).filter(|&i| self.pick.shows(&apps[i]) && apps[i].matches(&words)).collect();
        rows.sort_by(|&a, &b| compare(measured, sort, &apps[a], &apps[b]));
        if self.held {
            // while somebody points at a line it stays where it is
            let place: HashMap<u32, usize> = self.order.iter().enumerate().map(|(at, pid)| (*pid, at)).collect();
            rows.sort_by_key(|&i| place.get(&apps[i].pid).copied().unwrap_or(usize::MAX));
        }
        self.order = rows.iter().map(|&i| apps[i].pid).collect();
        self.rows = rows;
    }

    fn read_links(&mut self, snap: &Snapshot) {
        let running: HashMap<u32, &ProcSample> = snap.processes.iter().map(|p| (p.pid, p)).collect();
        let mut links: Vec<Link> = snap.connections.iter().map(|c| Link::new(c, &running)).collect();
        links.sort_by(|a, b| compare_links(self.by_link, a, b));
        self.side_counts = Side::ALL.map(|(side, ..)| links.iter().filter(|l| side.shows(l)).count());
        let words = self.search.trim().to_lowercase();
        self.link_rows = (0..links.len()).filter(|&i| self.side.shows(&links[i]) && links[i].matches(&words)).collect();
        self.links = links;
    }

    fn choose(&mut self, pid: u32, name: &str, snap: &Snapshot) {
        if self.chosen.as_ref().is_some_and(|c| c.pid == pid && c.name == name) {
            return;
        }
        self.chosen = Some(Chosen { pid, name: name.to_owned() });
        self.track.clear();
        self.ends = ends(pid, snap);
        self.ports = ports(pid, snap);
    }

    /// Shows the details of a program above the page.
    pub fn open(&mut self, ctx: &Context, pid: u32, name: &str, snap: &Snapshot) {
        self.choose(pid, name, snap);
        self.popup.open(ctx);
    }

    /// A program that was clicked in the main window (`tabs::open_network_at`).
    pub fn take_wanted(&mut self, ctx: &Context, snap: &Snapshot) -> bool {
        let Some((pid, name)) = crate::tabs::take_network_program(ctx) else {
            return false;
        };
        self.open(ctx, pid, &name, snap);
        true
    }

    /// Something to read right away: the first program of the list.
    pub fn choose_first(&mut self, snap: &Snapshot) {
        if self.chosen.is_none() {
            if let Some((pid, name)) = self.rows.first().map(|&i| (self.apps[i].pid, self.apps[i].name.clone())) {
                self.choose(pid, &name, snap);
            }
        }
    }

    /// The program that moves most, when it is worth a word: name, bytes per second, downloads.
    pub fn busiest(&self) -> Option<(&str, f64, bool)> {
        let most = self.apps.iter().max_by(|a, b| a.down.max(a.up).total_cmp(&b.down.max(b.up)))?;
        let rate = most.down.max(most.up);
        (rate >= 50e3).then_some((most.name.as_str(), rate, most.down >= most.up))
    }

    /// The program that has been sending for the longest time without a pause.
    pub fn nonstop(&self) -> Option<(&str, f32)> {
        let sending = |app: &App| app.talker.as_ref().and_then(|t| t.sending_s).unwrap_or(0.0);
        let app = self.apps.iter().filter(|app| Pick::Uploads.shows(app)).max_by(|a, b| sending(a).total_cmp(&sending(b)))?;
        Some((app.name.as_str(), sending(app)))
    }

    /// The filters of the page with the programs.
    pub fn picks(&mut self, ui: &mut Ui) {
        for ((pick, word, tip), n) in Pick::ALL.into_iter().zip(self.counts) {
            let selected = self.pick == pick;
            if n == 0 && !selected && pick != Pick::All {
                continue;
            }
            if pill_button(ui, None, &format!("{word}  {n}"), selected, accent()).on_hover_text(tip).clicked() {
                self.pick = pick;
                self.changed();
            }
        }
    }

    /// The filters of the page with the connections.
    pub fn sides(&mut self, ui: &mut Ui) {
        for ((side, word, tip), n) in Side::ALL.into_iter().zip(self.side_counts) {
            if pill_button(ui, None, &format!("{word}  {n}"), self.side == side, accent()).on_hover_text(tip).clicked() {
                self.side = side;
                self.changed();
            }
        }
    }

    /// The table of programs. `beside`: their details stand next to it.
    pub fn programs(&mut self, ui: &mut Ui, cx: &TabCtx, state: &mut TabState, beside: bool) {
        let measured = cx.snap.net_apps_available;
        if self.rows.is_empty() {
            let words = if self.apps.is_empty() { "Programs appear here as soon as they use the network." } else { "No program fits the search and the filter." };
            nothing_to_show(ui, Icon::Globe, "Nothing to show", words);
            return;
        }
        let sort = if measured { self.by } else { self.by_plain };
        let columns: &[Column] = if measured { &LIVE } else { &PLAIN };
        let height = zoom::list_height(ui, Table::natural(self.rows.len(), 1000, false), f32::INFINITY);
        let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
        let table = Table {
            clicks: Clicks::Open,
            sort: Some(sort),
            rest: 150.0,
            least: if measured { 640.0 } else { 460.0 },
            ..Table::new("network_programs", columns, height)
        };
        let (apps, rows) = (&self.apps, &self.rows);
        let chosen = self.chosen.as_ref().map(|c| c.pid);
        let answer = table.show(ui, rows.len(), &mut |line, pen| {
            let app = &apps[rows[line]];
            pen.about(app.pid, chosen == Some(app.pid));
            pen.quiet(app.ended());
            pen.tip(|| app.tip());
            if measured {
                app.draw_live(pen);
            } else {
                app.draw_plain(pen);
            }
        });
        self.hold(ui, place);
        for (line, response) in &answer.rows {
            let app = &self.apps[self.rows[*line]];
            response.context_menu(|ui| {
                ui.set_min_width(200.0);
                if app.pid > 4 && !app.ended() && menu_row(ui, Icon::List, TEXT(), true, "Open in Processes") {
                    open_in_processes(state, &app.name);
                    ui.close_menu();
                }
                if !app.path.is_empty() && menu_row(ui, Icon::Folder, TEXT(), true, "Show the file") {
                    win::show_in_folder(std::path::Path::new(&app.path));
                    ui.close_menu();
                }
                if menu_row(ui, Icon::Search, accent(), true, "Look it up online") {
                    look_up_online(&app.name, &app.path);
                    ui.close_menu();
                }
            });
        }
        let by = if measured { &mut self.by } else { &mut self.by_plain };
        if by.click(answer.heading) {
            self.changed();
        }
        if let Some(line) = answer.opened.or(answer.clicked) {
            let app = &self.apps[self.rows[line]];
            let (pid, name) = (app.pid, app.name.clone());
            self.choose(pid, &name, cx.snap);
            if answer.opened.is_some() || !beside || zoom::in_sheet() {
                self.popup.open(ui.ctx());
            }
        }
    }

    /// The table with every connection.
    pub fn connections(&mut self, ui: &mut Ui, cx: &TabCtx) {
        if self.link_rows.is_empty() {
            nothing_to_show(ui, Icon::Globe, "Nothing to show", "No open connection fits the search and the filter.");
            return;
        }
        let height = zoom::list_height(ui, Table::natural(self.link_rows.len(), 1000, false), f32::INFINITY);
        let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
        let table = Table {
            clicks: Clicks::Open,
            sort: Some(self.by_link),
            rest: 170.0,
            least: 700.0,
            ..Table::new("network_connections", &LINKS, height)
        };
        let (links, rows) = (&self.links, &self.link_rows);
        let chosen = self.chosen.as_ref().map(|c| c.pid);
        let answer = table.show(ui, rows.len(), &mut |line, pen| {
            let link = &links[rows[line]];
            pen.about((link.at.pid, link.at.local_port, link.at.remote_port, line), chosen == Some(link.at.pid));
            pen.tip(|| link.tip());
            link.draw(pen);
        });
        self.hold(ui, place);
        if self.by_link.click(answer.heading) {
            self.changed();
        }
        if let Some(line) = answer.opened.or(answer.clicked) {
            let link = &self.links[self.link_rows[line]];
            let (pid, name) = (link.at.pid, link.name.clone());
            if pid != 0 {
                self.choose(pid, &name, cx.snap);
                if answer.opened.is_some() {
                    self.popup.open(ui.ctx());
                }
            }
        }
    }

    /// Keeps the order while the pointer is at work in the table.
    fn hold(&mut self, ui: &Ui, place: Rect) {
        let resting = ui.input(|i| i.pointer.time_since_last_movement()) > HOLD_S;
        let held = ui.rect_contains_pointer(place) && !resting;
        self.dirty |= self.held && !held;
        self.held = held;
    }

    // ---- one program ---------------------------------------------------------------------------

    /// The details above the page, while they are open.
    pub fn show_popup(&mut self, ctx: &Context, cx: &TabCtx, state: &mut TabState, blocker: &mut Blocker) {
        let mut popup = std::mem::take(&mut self.popup);
        let mut left = false;
        let stays = state.limits.is_open(ctx);
        popup.show(ctx, "network_program", vec2(720.0, 660.0), stays, |ui| {
            blocker.message(ui, cx.snap.t_unix);
            left = self.details(ui, cx, state, blocker);
        });
        if left {
            popup.close();
        }
        self.popup = popup;
    }

    /// What the chosen program is, what it does and where it sends to. True when it was opened
    /// somewhere else.
    pub fn details(&mut self, ui: &mut Ui, cx: &TabCtx, state: &mut TabState, blocker: &mut Blocker) -> bool {
        let Some(chosen) = &self.chosen else {
            nothing_to_show(ui, Icon::Globe, "Nothing chosen", "Click a program to see where it sends to and receives from.");
            return false;
        };
        let Some(app) = self.apps.iter().find(|a| a.pid == chosen.pid) else {
            let title = format!("{} is silent", chosen.name);
            nothing_to_show(ui, Icon::Globe, &title, "It has no open connection at the moment, or it has ended.");
            let mut left = false;
            ui.vertical_centered(|ui| {
                if cx.snap.processes.iter().any(|p| p.pid == chosen.pid) && ghost_button(ui, Some(Icon::List), "Open in Processes", TEXT()).clicked() {
                    open_in_processes(state, &chosen.name);
                    left = true;
                }
            });
            return left;
        };
        let (track, ends, ports, notes) = (&self.track, &self.ends, &self.ports, &self.notes);
        let mut content = |ui: &mut Ui| about(ui, cx, state, blocker, app, track, ends, ports, notes);
        if ui.available_height() < 430.0 {
            let height = ui.available_height();
            zoom::scroll(ui, "network_program_details", height, content)
        } else {
            content(ui)
        }
    }
}

fn open_in_processes(state: &mut TabState, name: &str) {
    state.processes.find(name);
    if let Some(services) = engine::get() {
        services.send(UiCmd::OpenTab("processes"));
    }
}

/// Asks the web what a program is, by the name of its file.
fn look_up_online(name: &str, path: &str) {
    let file = path.rsplit(['\\', '/']).next().filter(|file| !file.is_empty()).unwrap_or(name);
    win::search_web(&crate::words::here(format!("what is {file} in Windows")));
}

// ---- looking a program up ----------------------------------------------------------------------

/// A program that fits what somebody typed.
#[derive(Clone, Debug, Default, PartialEq)]
struct Hit {
    pid: u32,
    name: String,
    /// Open connections, the ones to the internet among them, and ports that wait for somebody.
    links: usize,
    internet: usize,
    listening: usize,
    bytes: u64,
}

impl Hit {
    fn is_silent(&self) -> bool {
        self.links + self.listening == 0 && self.bytes == 0
    }

    fn words(&self) -> String {
        let one_or = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        let links = match (self.internet, self.links, self.listening) {
            _ if self.is_silent() => return "not on the network now".to_owned(),
            (0, 0, 0) => String::new(),
            (0, 0, waiting) => format!("waits on {}", one_or(waiting, "port", "ports")),
            (0, links, _) => one_or(links, "connection", "connections"),
            (internet, ..) => format!("{internet} to the internet"),
        };
        together([links, if self.bytes > 0 { fmt_bytes(self.bytes) } else { String::new() }])
    }
}

/// The programs that fit: by name or process id, by a port, or by the address of another computer. What
/// is on the network comes first.
fn hits(snap: &Snapshot, words: &str, talkers: &[Talker]) -> Vec<Hit> {
    let words = words.trim().to_lowercase();
    if words.is_empty() {
        return Vec::new();
    }
    let number: Option<u32> = words.parse().ok();
    let is_address = words.len() >= 3 && words.contains(['.', ':']);
    let mut found: HashMap<u32, Hit> = HashMap::new();
    for p in snap.processes.iter().filter(|p| p.pid != 0) {
        let name = flows::shown_name(p.pid, &p.name);
        if name.to_lowercase().contains(&words) || number == Some(p.pid) {
            found.insert(p.pid, Hit { pid: p.pid, name, ..Hit::default() });
        }
    }
    for c in snap.connections.iter().filter(|c| c.pid != 0) {
        let port = number.is_some_and(|n| n == u32::from(c.local_port) || n == u32::from(c.remote_port));
        if port || (is_address && c.remote.is_some_and(|ip| ip.to_string().contains(&words))) {
            let name = || snap.processes.iter().find(|p| p.pid == c.pid).map_or("", |p| &p.name);
            found.entry(c.pid).or_insert_with(|| Hit { pid: c.pid, name: flows::shown_name(c.pid, name()), ..Hit::default() });
        }
    }
    for c in &snap.connections {
        let Some(hit) = found.get_mut(&c.pid) else { continue };
        match c.remote {
            Some(ip) => {
                hit.links += 1;
                hit.internet += usize::from(!is_local(&ip));
            }
            None => hit.listening += usize::from(c.tcp),
        }
    }
    for t in talkers {
        if let Some(hit) = found.get_mut(&t.pid) {
            hit.bytes = t.bytes.total();
        }
    }
    let mut hits: Vec<Hit> = found.into_values().collect();
    hits.sort_by_key(|hit| (Reverse(hit.internet), Reverse(hit.links), Reverse(hit.bytes), Reverse(hit.listening), hit.name.to_lowercase(), hit.pid));
    // a browser runs in many processes of which one talks: the silent ones are worth a line only when
    // there is no other of their name, or when somebody asks for this very one
    let mut names: Vec<String> = Vec::new();
    hits.retain(|hit| {
        let new = !names.contains(&hit.name);
        if new {
            names.push(hit.name.clone());
        }
        new || !hit.is_silent() || number == Some(hit.pid)
    });
    hits
}

/// The field "Look up a program" of the Network tab. What fits comes below it; a click, or Enter for the
/// first one, returns the program.
pub fn look_up(ui: &mut Ui, cx: &TabCtx, text: &mut String, width: f32) -> Option<(u32, String)> {
    const MOST: usize = 8;
    const LINE: f32 = 26.0;
    let list = Id::new("programs that fit");
    let field = search_field(ui, text, "Look up a program", width);
    let field = field.on_hover_text("A name, an address, a port or a process id: Pulse shows where that program sends to and what it receives.");
    if text.trim().is_empty() {
        if ui.memory(|m| m.is_popup_open(list)) {
            ui.memory_mut(|m| m.close_popup());
        }
        return None;
    }
    if field.changed() || field.gained_focus() || field.clicked() {
        ui.memory_mut(|m| m.open_popup(list));
    }
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if !entered && !ui.memory(|m| m.is_popup_open(list)) {
        return None;
    }
    let talkers = if cx.snap.net_apps_available { flows::talkers() } else { Vec::new() };
    let hits = hits(cx.snap, text, &talkers);
    let mut chosen = hits.first().filter(|_| entered).map(|hit| (hit.pid, hit.name.clone()));

    let shown = hits.len().min(MOST);
    let high = (shown.max(1) + usize::from(hits.len() > MOST)) as f32 * LINE + 20.0;
    let below = ui.ctx().screen_rect().bottom() - field.rect.bottom() > high;
    let side = if below { egui::AboveOrBelow::Below } else { egui::AboveOrBelow::Above };
    egui::popup_above_or_below_widget(ui, list, &field, side, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
        ui.set_min_width(300.0);
        for hit in hits.iter().take(MOST) {
            let (line, answer) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::click());
            if answer.hovered() || answer.has_focus() {
                ui.painter().rect_filled(line, 5.0, HOVER());
            }
            let sign = Rect::from_center_size(pos2(line.left() + 14.0, line.center().y), vec2(16.0, 16.0));
            appicon::draw_process(ui, sign, hit.pid, &hit.name, MUTED());
            let words = ui.painter().text(line.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, hit.words(), FontId::proportional(10.0), MUTED());
            let (name, font) = fit_text(ui.painter(), &hit.name, 11.5, 9.5, words.left() - sign.right() - 16.0, TEXT());
            ui.painter().text(pos2(sign.right() + 8.0, line.center().y), Align2::LEFT_CENTER, name, font, TEXT());
            let answer = named(answer, &hit.name).on_hover_text(format!("{} (ID {})", hit.name, hit.pid));
            if answer.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                chosen = Some((hit.pid, hit.name.clone()));
            }
        }
        let rest = hits.len() - shown;
        if hits.is_empty() || rest > 0 {
            let words = if hits.is_empty() { "No program fits.".to_owned() } else { format!("and {rest} more; type more of the name") };
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::hover());
            ui.painter().text(line.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, words, FontId::proportional(10.5), DIM());
        }
    });
    if chosen.is_some() {
        ui.memory_mut(|m| m.close_popup());
        text.clear();
    }
    chosen
}

/// The other ends of a program's traffic together with its open connections, the busiest first.
fn ends(pid: u32, snap: &Snapshot) -> Vec<End> {
    let mut ends: Vec<End> = Vec::new();
    if snap.net_ends_available {
        let measured = flows::endpoints(pid).into_iter();
        ends.extend(measured.map(|(e, bytes)| End { ip: e.ip, port: e.port, tcp: e.tcp, bytes, open: 0, state: String::new() }));
    }
    let mut places: HashMap<(IpAddr, u16, bool), usize> = ends.iter().enumerate().map(|(i, e)| ((e.ip, e.port, e.tcp), i)).collect();
    for c in snap.connections.iter().filter(|c| c.pid == pid) {
        let Some(ip) = c.remote else { continue };
        let at = *places.entry((ip, c.remote_port, c.tcp)).or_insert(ends.len());
        if at == ends.len() {
            ends.push(End { ip, port: c.remote_port, tcp: c.tcp, bytes: NetBytes::default(), open: 0, state: String::new() });
        }
        ends[at].open += 1;
        if ends[at].state != "established" {
            ends[at].state = c.state.clone();
        }
    }
    ends.sort_by_key(|e| (Reverse(e.bytes.total()), Reverse(e.open), is_local(&e.ip)));
    ends
}

/// Where a program waits for others, the ports that other computers can reach first.
fn ports(pid: u32, snap: &Snapshot) -> Vec<Port> {
    /// From here on Windows hands out numbers for a program's own questions.
    const PASSING: u16 = 49152;
    let mut ports: Vec<Port> = Vec::new();
    for c in snap.connections.iter().filter(|c| c.pid == pid && c.remote.is_none() && (c.tcp || c.local_port < PASSING)) {
        let outside = !c.local.is_loopback();
        match ports.iter_mut().find(|p| (p.number, p.tcp) == (c.local_port, c.tcp)) {
            Some(port) => port.outside |= outside,
            None => ports.push(Port { number: c.local_port, tcp: c.tcp, outside }),
        }
    }
    ports.sort_by_key(|p| (Reverse(p.outside), Reverse(p.tcp), p.number));
    ports
}

const ENDS: [Column; 5] = [
    words("Where to", 0.0, 0, "The name of the other computer when it has one, otherwise its address."),
    words("Service", 78.0, 3, "What the port is normally used for."),
    words("State", 84.0, 2, ""),
    numbers("Sent", 74.0, 0, "What this program sent there."),
    numbers("Received", 74.0, 0, "What this program received from there."),
];

const ENDS_PLAIN: [Column; 3] = [
    words("Where to", 0.0, 0, "The name of the other computer when it has one, otherwise its address."),
    words("Service", 78.0, 1, "What the port is normally used for."),
    words("State", 84.0, 0, ""),
];

#[allow(clippy::too_many_arguments)]
fn about(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, blocker: &mut Blocker, app: &App, track: &VecDeque<(f32, f32)>, ends: &[End], ports: &[Port], notes: &Notes) -> bool {
    let measured = cx.snap.net_apps_available && !app.closed;
    let now = cx.snap.t_unix;
    ui.spacing_mut().item_spacing.y = 7.0;
    head(ui, app, notes);
    tags(ui, app, blocker, now);

    let mut text = match (&app.talker, app.habit) {
        _ if app.ended() => "It has ended. What it moved stays here for ten minutes.".to_owned(),
        (Some(t), Some(habit)) => format!("{} {}", habit.sentence(t), habit.meaning()),
        _ if measured => "It has open connections, but moved nothing since Pulse began to measure.".to_owned(),
        _ if app.closed => crate::words::shown(CLOSED).to_owned(),
        _ => here!("How much it sends and receives is known when Pulse runs as administrator.").to_owned(),
    };
    let reads = cx.snap.processes.iter().find(|p| p.pid == app.pid).map_or(0.0, |p| p.io_read_bps);
    if app.habit == Some(Habit::Uploads) && reads >= 10e3 {
        text += &format!(" At the moment it reads {} from files, network and devices together.", fmt_rate(reads));
    }
    if measured && !cx.snap.net_ends_available && !ends.is_empty() {
        text += here!(" How much goes to which address is known when Pulse runs as administrator.");
    }
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(MUTED())).wrap());

    // how high the list of ports was the last time it was drawn
    let ports_height = Id::new("network_ports_height");
    let ports_room: f32 = if ports.is_empty() { 0.0 } else { ui.data(|d| d.get_temp(ports_height)).unwrap_or(54.0) + 7.0 };

    if measured {
        // the room that the tiles, the buttons and the list of addresses leave
        let room = ui.available_height();
        let below = 133.0 + ports_room + if ends.is_empty() { 18.0 } else { Table::natural(ends.len(), 14, false) };
        let height = if room.is_finite() { (room - below).clamp((room * 0.16).clamp(52.0, 90.0), 200.0) } else { 56.0 };
        speeds(ui, app, track, anim(ui, Id::new("network_speeds"), height));
    }
    let count = |n: usize| if n == 0 { DIM() } else { PURPLE };
    let bytes = app.bytes();
    let tiles = if measured {
        let last = app.talker.as_ref().and_then(|t| t.last_upload_s);
        vec![
            (fmt_bytes(bytes.received), "received", GREEN, "Since Pulse began to measure.".to_owned()),
            (fmt_bytes(bytes.sent), "sent", BLUE, "Since Pulse began to measure.".to_owned()),
            (app.internet.to_string(), "internet", count(app.internet), "Open connections to computers outside your own network.".to_owned()),
            (last.map_or("never".to_owned(), since_text), "last upload", TEXT(), "How long ago it last sent something.".to_owned()),
        ]
    } else {
        vec![
            (app.internet.to_string(), "internet", count(app.internet), "Open connections to computers outside your own network.".to_owned()),
            ((app.links - app.internet).to_string(), "own network", count(app.links - app.internet), "Open connections inside this PC and your own network.".to_owned()),
            (app.listening.to_string(), "listening", count(app.listening), "Ports on which it waits for somebody to connect.".to_owned()),
        ]
    };
    number_tiles(ui, 68.0, &tiles);

    let mut left = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        blocker.button(ui, &app.path, now);
        if !app.path.is_empty() && ghost_button(ui, Some(Icon::Folder), "Show the file", TEXT()).on_hover_text(&app.path).clicked() {
            win::show_in_folder(std::path::Path::new(&app.path));
        }
        if !app.ended() && app.pid > 4 {
            let tip = "What else it uses, and how to pause or end it.";
            if ghost_button(ui, Some(Icon::List), "Open in Processes", TEXT()).on_hover_text(tip).clicked() {
                open_in_processes(state, &app.name);
                left = true;
            }
            let tip = "How fast it may download and upload, and how much else it may use.";
            if !app.path.is_empty() && ghost_button(ui, Some(Icon::Sliders), "Limit its speed…", accent()).on_hover_text(tip).clicked() {
                state.limits.open(ui.ctx(), app.pid, &app.name, &app.path, Aim::File);
            }
        }
        if app.pid > 4 && ghost_button(ui, Some(Icon::Search), "Look it up", TEXT()).on_hover_text("Searches the web for the name of the file.").clicked() {
            look_up_online(&app.name, &app.path);
        }
    });

    section(ui, "WHERE IT SENDS TO", Some(&in_short(ends)));
    if ends.is_empty() {
        ui.label(RichText::new("No open connection to another computer.").size(10.5).color(DIM()));
    } else {
        ends_table(ui, ends, cx.snap.net_ends_available, ports_room);
    }
    if !ports.is_empty() {
        let top = ui.cursor().top();
        waiting_ports(ui, ports);
        let height = ui.cursor().top() - top - ui.spacing().item_spacing.y;
        ui.data_mut(|d| d.insert_temp(ports_height, height));
    }
    left
}

/// "12 addresses: Google, Cloudflare, Microsoft": the networks with the most traffic first.
fn in_short(ends: &[End]) -> String {
    let mut found: Vec<&str> = Vec::new();
    for owner in ends.iter().filter_map(|e| owners::of(&e.ip)) {
        if !found.contains(&owner) {
            found.push(owner);
        }
    }
    let more = if found.len() > 3 { " …" } else { "" };
    found.truncate(3);
    let names = if found.is_empty() { String::new() } else { format!(": {}{more}", found.join(", ")) };
    format!("{} {}{names}", ends.len(), if ends.len() == 1 { "address" } else { "addresses" })
}

/// The addresses in a table that leaves `below` free for what follows.
fn ends_table(ui: &mut Ui, ends: &[End], measured: bool, below: f32) {
    let room = room_left(ui).map(|room| (room - below).max(70.0));
    let height = room.map_or_else(|| Table::natural(ends.len(), 14, false), |room| Table::natural(ends.len(), ends.len(), false).min(room));
    let columns: &[Column] = if measured { &ENDS } else { &ENDS_PLAIN };
    let table = Table { rest: 110.0, least: 400.0, ..Table::new("network_ends", columns, height) };
    let shown = if room.is_some() || zoom::in_sheet() { ends.len() } else { ends.len().min(14) };
    table.show(ui, shown, &mut |line, pen| {
        let end = &ends[line];
        let (host, owner) = (host_name(end.ip), owners::of(&end.ip));
        let local = is_local(&end.ip);
        let service = service_name(end.port, end.tcp);
        let (word, color, meaning) = if end.open == 0 { ("closed", DIM(), "There is no open connection to it any more.") } else { state_words(&end.state) };
        pen.about((end.ip, end.port, end.tcp), false);
        pen.tip(|| {
            let kind = match owner {
                Some(owner) => format!("in the network of {owner}"),
                None => if local { "in your own network" } else { "on the internet" }.to_owned(),
            };
            let mut tip = format!("{}\n{} · {kind}", host.clone().unwrap_or_default(), address(&end.ip, end.port));
            if end.open > 1 {
                tip += &format!("\n{} connections at the same time", end.open);
            }
            format!("{}\n{word}: {meaning}", tip.trim())
        });
        match (&host, owner) {
            (Some(host), _) => pen.host(host, TEXT()),
            (None, Some(owner)) => pen.name(owner, &end.ip.to_string()),
            (None, None) => pen.host(&end.ip.to_string(), if local { MUTED() } else { TEXT() }),
        }
        pen.text(&service.map_or_else(|| end.port.to_string(), str::to_owned));
        pen.tag(word, color);
        if measured {
            pen.colored_number(&unless_zero(end.bytes.sent as f64, || fmt_bytes(end.bytes.sent)), BLUE);
            pen.colored_number(&unless_zero(end.bytes.received as f64, || fmt_bytes(end.bytes.received)), GREEN);
        }
    });
}

/// The ports on which the program waits for others.
fn waiting_ports(ui: &mut Ui, ports: &[Port]) {
    const MOST: usize = 24;
    section(ui, "WAITS FOR CONNECTIONS ON", Some(&format!("{} {}", ports.len(), if ports.len() == 1 { "port" } else { "ports" })));
    let shown = if zoom::in_sheet() { ports.len() } else { ports.len().min(MOST) };
    let mut words: Vec<(String, Color32, String)> = ports[..shown]
        .iter()
        .map(|port| {
            let protocol = if port.tcp { "TCP" } else { "UDP" };
            let service = service_name(port.number, port.tcp);
            let text = format!("{}{}{}", port.number, if port.tcp { "" } else { " UDP" }, service.map(|s| format!(" · {s}")).unwrap_or_default());
            let who = if port.outside { here!("Other computers in your network can ask here, as far as Windows' firewall lets them.") } else { "Only programs on this PC can ask here." };
            let name = service.map(|s| format!(" ({s})")).unwrap_or_default();
            (text, if port.outside { PURPLE } else { MUTED() }, format!("{protocol} port {}{name}\n{who}", port.number))
        })
        .collect();
    if shown < ports.len() {
        words.push((format!("{} more", ports.len() - shown), DIM(), String::new()));
    }
    let tags: Vec<(&str, Color32, &str)> = words.iter().map(|(text, color, tip)| (text.as_str(), *color, tip.as_str())).collect();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        tag_row_tips(ui, &tags);
    });
}

/// Picture, name, what it is and where its file lies.
fn head(ui: &mut Ui, app: &App, notes: &Notes) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let painter = ui.painter();
    let left = rect.left() + 52.0;
    let room = rect.right() - left;
    let what = notes.of(app.pid, &app.name).unwrap_or_default();
    let place = if app.path.is_empty() { format!("process {}", app.pid) } else { app.path.clone() };
    let mut lines = vec![(app.name.as_str(), 16.0, 11.5, TEXT(), 19.0)];
    if !what.is_empty() {
        lines.push((what.as_str(), 11.0, 10.0, TEXT().gamma_multiply(0.85), 14.0));
    }
    lines.push((place.as_str(), 10.0, 9.0, DIM(), 13.0));
    let mut top = rect.center().y - lines.iter().map(|l| l.4).sum::<f32>() / 2.0;
    for (text, size, least, color, step) in lines {
        let (shown, font) = fit_text(painter, text, size, least, room, color);
        painter.text(pos2(left, top + step / 2.0), Align2::LEFT_CENTER, shown, font, color);
        top += step;
    }
    appicon::draw_large(ui, Rect::from_min_size(rect.min + vec2(0.0, 2.0), vec2(40.0, 40.0)), &app.path, &app.name, Color32::WHITE);
    response.on_hover_text(format!("{} (ID {})\n{place}", app.name, app.pid));
}

fn tags(ui: &mut Ui, app: &App, blocker: &Blocker, now: f64) {
    let mut tags: Vec<(&str, Color32, &str)> = Vec::new();
    match app.habit {
        _ if app.ended() => tags.push(("ended", DIM(), "The program does not run any more.")),
        Some(habit) => tags.push((habit.word(), habit.color(), habit.meaning())),
        None => {}
    }
    if !app.origin.is_empty() {
        tags.push((app.origin, origin_color(app.origin), origin_tip(app.origin)));
    }
    if let Some(rule) = blocker.rules(ui.ctx(), now).as_ref().and_then(|rules| rules.of(&app.path)) {
        let tip = if rule.by_pulse { here!("Blocked here. The rule stands in Windows' firewall.") } else { here!("A rule in Windows' firewall blocks it. It was not made by Pulse.") };
        tags.push(("no internet", RED, tip));
    }
    if !tags.is_empty() {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            tag_row_tips(ui, &tags);
        });
    }
}

/// Download and upload of the last two minutes, side by side.
fn speeds(ui: &mut Ui, app: &App, track: &VecDeque<(f32, f32)>, height: f32) {
    const GAP: f32 = 6.0;
    let width = ui.available_width();
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let cell_w = (width - GAP) / 2.0;
    let cells = [("Download now", app.down, GREEN), ("Upload now", app.up, BLUE)];
    for (i, (name, bps, color)) in cells.into_iter().enumerate() {
        let rect = Rect::from_min_size(area.min + vec2(i as f32 * (cell_w + GAP), 0.0), vec2(cell_w, height));
        ui.interact(rect, Id::new(("network_speed", i)), Sense::hover()).on_hover_text("The graph shows the last two minutes, from the moment you chose this program.");
        let painter = ui.painter();
        painter.rect_filled(rect, 7.0, faint(5));
        let y = rect.top() + 12.0;
        let end = painter.text(pos2(rect.left() + 8.0, y), Align2::LEFT_CENTER, name, FontId::proportional(10.0), MUTED()).right();
        let ink = if bps < 1.0 { DIM() } else { TEXT() };
        let (value, font) = fit_mono(painter, &fmt_net_rate(bps), 11.5, 8.5, rect.right() - 14.0 - end, ink);
        painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, value, font, ink);
        let values: Vec<f32> = track.iter().map(|(down, up)| if i == 0 { *down } else { *up }).collect();
        let top = values.iter().copied().fold(2e3f32, f32::max) * 1.05;
        let below = Rect::from_min_max(pos2(rect.left() + 4.0, rect.top() + 21.0), pos2(rect.right() - 4.0, rect.bottom() - 2.0));
        sparkline_in(painter, below, &values, top, color, POINTS, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talker() -> Talker {
        Talker { seen_s: 300.0, bytes: NetBytes { sent: 10 << 20, received: 10 << 20 }, ..Talker::default() }
    }

    #[test]
    fn habits_go_by_what_was_measured() {
        let uploads = Talker { sending_s: Some(60.0), up_pct: 100.0, every_s: Some(4.0), unsteady: Some(0.1), ..talker() };
        assert_eq!(Habit::of(&uploads), Habit::Uploads);
        let short = Talker { sending_s: Some(20.0), up_pct: 100.0, down_pct: 50.0, ..talker() };
        assert_eq!(Habit::of(&short), Habit::Active);
        let signal = Talker { every_s: Some(41.0), unsteady: Some(0.04), up_pct: 3.0, ..talker() };
        assert_eq!(Habit::of(&signal), Habit::Signal);
        let unsteady = Talker { every_s: Some(41.0), unsteady: Some(0.8), up_pct: 3.0, ..talker() };
        assert_eq!(Habit::of(&unsteady), Habit::Quiet);
        let stream = Talker { receiving_s: Some(90.0), down_pct: 95.0, bursts_per_min: 9.0, ..talker() };
        assert_eq!(Habit::of(&stream), Habit::Downloads);
        let browser = Talker { bursts_per_min: 9.0, up_pct: 30.0, ..talker() };
        assert_eq!(Habit::of(&browser), Habit::Bursts);
    }

    #[test]
    fn the_first_click_shows_the_most_first() {
        let app = |name: &str, received: u64| {
            let mut app = App::new(100 + received as u32, name);
            app.talker = Some(Talker { bytes: NetBytes { sent: 0, received }, ..Talker::default() });
            app
        };
        let (small, large) = (app("a", 1), app("b", 2));
        assert_eq!(compare(true, Sort::by(5), &small, &large), Ordering::Greater);
        assert_eq!(compare(true, Sort { column: 5, reversed: true }, &small, &large), Ordering::Less);
        assert_eq!(compare(true, Sort::by(0), &small, &large), Ordering::Less);
        // the same value: by name
        assert_eq!(compare(true, Sort::by(6), &small, &large), Ordering::Less);
    }

    #[test]
    fn a_program_is_found_by_whatever_is_known_of_it() {
        let link = |pid: u32, local_port: u16, remote: Option<&str>, remote_port: u16| ConnSample {
            pid,
            tcp: true,
            local: "192.168.0.9".parse().unwrap(),
            local_port,
            remote: remote.map(|ip| ip.parse().unwrap()),
            remote_port,
            state: "established".to_owned(),
            established: remote.is_some(),
        };
        let process = |pid: u32, name: &str| ProcSample { pid, name: name.to_owned(), ..ProcSample::default() };
        let snap = Snapshot {
            processes: vec![process(40, "msedge"), process(41, "msedge"), process(50, "python"), process(60, "sshd")],
            connections: vec![link(41, 51000, Some("142.250.1.1"), 443), link(41, 51001, Some("192.168.0.1"), 53), link(50, 51002, Some("10.0.0.7"), 8080), link(60, 22, None, 0)],
            ..Snapshot::default()
        };
        let found = |words: &str| hits(&snap, words, &[]).into_iter().map(|hit| (hit.pid, hit.words())).collect::<Vec<_>>();
        // the process of the browser that talks comes before the others
        // and the silent ones of the same name are left out
        assert_eq!(found("Edge"), [(41, "1 to the internet".to_owned())]);
        assert_eq!(found("40"), [(40, "not on the network now".to_owned())]);
        assert_eq!(found("8080"), [(50, "1 connection".to_owned())]);
        assert_eq!(found("142.250"), [(41, "1 to the internet".to_owned())]);
        assert_eq!(found("22"), [(60, "waits on 1 port".to_owned())]);
        assert_eq!(found("50")[0].0, 50);
        assert!(found("").is_empty() && found("  ").is_empty() && found("nothing like it").is_empty());
        let moved = Talker { pid: 50, bytes: NetBytes { sent: 1 << 20, received: 1 << 20 }, ..talker() };
        let words = hits(&snap, "python", &[moved])[0].words();
        assert!(words.starts_with("1 connection") && words.contains(&fmt_bytes(2 << 20)), "{words}");
    }

    #[test]
    fn times_are_short_words() {
        assert_eq!(seconds_text(0.44), "0.4 s");
        assert_eq!(seconds_text(41.2), "41 s");
        assert_eq!(seconds_text(200.0), "3 min 20 s");
        assert_eq!(seconds_text(300.0), "5 min");
        assert_eq!(since_text(1.0), "now");
        assert_eq!(since_text(125.0), "2 min");
    }
}
