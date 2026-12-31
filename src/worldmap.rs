//! The world map of the network: a line from this PC to every place it talks to, with light that runs the
//! way the data goes. Where a server stands is looked up on this PC (`geo`); nobody is asked. To see
//! whether the lists are right Pulse measures how fast a server answers: light needs a millisecond for a
//! hundred kilometres and back, so a quick answer cannot come from far away.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use egui::emath::GuiRounding as _;
use egui::{pos2, vec2, Align2, Color32, FontId, Id, Pos2, Rect, RichText, Sense, Shape, Ui, Vec2};

use crate::geo::{self, kilometres, Book, How, Place};
use crate::icons::{self, Icon};
use crate::mapart::{self, Window};
use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::sources::flows::{self, Endpoint, NetBytes};
use crate::sources::icmp::Icmp;
use crate::sources::net::is_local;
use crate::sources::nets::{host_name, service_name};
use crate::sources::win;
use crate::table::{numbers, unless_zero, words, Clicks, Column, Table};
use crate::tabs::{TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;
use crate::{owners, zoom};

/// The lists are made anew this often.
const EVERY_S: f64 = 0.95;
/// A line without an open connection stays this long after its last byte.
const LINGERS_S: f64 = 40.0;
/// Seconds of speed that are kept for each line.
const TRACK: usize = 120;
/// From this speed on a line glows, in bytes per second.
const ACTIVE: f64 = 200.0;
/// The world map is not wider than this many times its frame.
const CLOSEST: f32 = 40.0;
/// The part of the world that is shown: from Tierra del Fuego to the north of Greenland, and some more ice
/// at both ends where the frame is taller than that.
const NORTH: [f32; 2] = [81.0, 84.0];
const SOUTH: [f32; 2] = [-57.0, -72.0];

// ---- what goes where -----------------------------------------------------------------------------

/// What a line leads to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    At(Place),
    /// The nearest server of a network whose addresses answer in many cities.
    Near(&'static str),
}

/// One program and one other end.
struct Seen {
    bytes: NetBytes,
    down: f64,
    up: f64,
    /// When the last byte moved.
    moved: f64,
    open: bool,
}

struct Peer {
    end: Endpoint,
    pid: u32,
    program: String,
    host: Option<String>,
    owner: Option<&'static str>,
    bytes: NetBytes,
    down: f64,
    up: f64,
    open: bool,
}

struct Route {
    key: Key,
    title: String,
    /// City or company, for the map.
    short: String,
    how: How,
    /// Latitude and longitude; None for the servers near this PC.
    at: Option<(f32, f32)>,
    peers: Vec<Peer>,
    bytes: NetBytes,
    down: f64,
    up: f64,
    /// The quickest answer, in milliseconds; or nobody answered.
    ping: Option<f32>,
    silent: bool,
}

impl Route {
    fn busy(&self) -> bool {
        self.down + self.up >= ACTIVE
    }

    fn owners(&self) -> Vec<&'static str> {
        let mut found = Vec::new();
        for owner in self.peers.iter().filter_map(|peer| peer.owner) {
            if !found.contains(&owner) {
                found.push(owner);
            }
        }
        found
    }

    /// The programs with their speeds, the busiest first.
    fn programs(&self) -> Vec<(u32, &str, f64, f64, u64)> {
        let mut found: Vec<(u32, &str, f64, f64, u64)> = Vec::new();
        for peer in &self.peers {
            match found.iter_mut().find(|(_, name, ..)| *name == peer.program) {
                Some((_, _, down, up, bytes)) => {
                    *down += peer.down;
                    *up += peer.up;
                    *bytes += peer.bytes.total();
                }
                None => found.push((peer.pid, &peer.program, peer.down, peer.up, peer.bytes.total())),
            }
        }
        found.sort_by(|a, b| (b.2 + b.3).total_cmp(&(a.2 + a.3)).then(b.4.cmp(&a.4)));
        found
    }

    fn color(&self) -> Color32 {
        match () {
            _ if !self.busy() => quiet_color(),
            _ if self.up > self.down => BLUE,
            _ => GREEN,
        }
    }
}

/// A line on which nothing moves.
fn quiet_color() -> Color32 {
    lerp_color(MUTED(), BLUE, 0.45)
}

struct Home {
    at: (f32, f32),
    name: String,
}

#[derive(Default)]
pub struct Model {
    book: Option<Arc<Book>>,
    built: f64,
    seen: HashMap<(u32, Endpoint), Seen>,
    /// What the programs behind the traffic are called.
    names: HashMap<u32, String>,
    routes: Vec<Route>,
    tracks: HashMap<Key, VecDeque<(f32, f32)>>,
    /// The speeds of all lines together.
    whole: VecDeque<(f32, f32)>,
    home: Option<Home>,
    /// The setting the home was made from.
    home_set: Option<String>,
    pings: Pings,
}

/// When a map was on the screen last, in seconds of `flows::clock`.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Whether somebody looks at a map: then the open connections are read also while only the widget is there.
pub fn on_screen() -> bool {
    let at = SHOWN.load(Relaxed);
    at > 0 && (flows::clock() as u64).abs_diff(at) < 5
}

impl Model {
    /// Brings the lines up to date while a map is on the screen.
    fn follow(&mut self, snap: &Snapshot, set: &UserSettings) {
        SHOWN.store((flows::clock() as u64).max(1), Relaxed);
        let span = snap.t_unix - self.built;
        if span.abs() < EVERY_S && self.home_set.as_ref() == Some(&set.map_home) {
            return;
        }
        self.built = snap.t_unix;
        let book = Arc::clone(self.book.get_or_insert_with(geo::book));
        self.find_home(&book, set);
        self.count(snap, span);
        self.group(&book, snap, set);
    }

    fn find_home(&mut self, book: &Book, set: &UserSettings) {
        if self.home_set.as_ref() == Some(&set.map_home) {
            return;
        }
        self.home_set = Some(set.map_home.clone());
        let chosen = set.map_home.split_once(',').and_then(|(lat, lon)| Some((lat.trim().parse().ok()?, lon.trim().parse().ok()?)));
        let place = match chosen {
            Some((lat, lon)) => book.nearest(lat, lon),
            None => {
                let (words, country) = win::whereabouts();
                book.home(&words, &country)
            }
        };
        self.home = place.and_then(|place| Some(Home { at: chosen.or_else(|| book.position(place))?, name: book.short_name(place).to_owned() }));
    }

    /// What every program moved to every other end since the last look.
    fn count(&mut self, snap: &Snapshot, span: f64) {
        let now = snap.t_unix;
        let steady = span > 0.0 && span < 10.0;
        let mut seen = HashMap::with_capacity(self.seen.len() + 16);
        if snap.net_ends_available {
            let names = &mut self.names;
            flows::each_end(|pid, name, end, bytes| {
                if is_local(&end.ip) {
                    return;
                }
                if names.get(&pid).is_none_or(|known| known != name) {
                    names.insert(pid, name.to_owned());
                }
                let mut new = Seen { bytes, down: 0.0, up: 0.0, moved: f64::NEG_INFINITY, open: false };
                match self.seen.get(&(pid, end)) {
                    Some(old) => {
                        new.moved = if old.bytes == bytes { old.moved } else { now };
                        if steady {
                            let rate = |before: f64, new: u64, old: u64| before * 0.5 + new.saturating_sub(old) as f64 / span * 0.5;
                            new.down = rate(old.down, bytes.received, old.bytes.received);
                            new.up = rate(old.up, bytes.sent, old.bytes.sent);
                        }
                    }
                    // it was not there a moment ago
                    None if steady && !self.seen.is_empty() => new.moved = now,
                    None => {}
                }
                seen.insert((pid, end), new);
            });
        }
        for link in snap.connections.iter().filter(|link| link.pid != 0 && link.tcp && link.state == "established") {
            let Some(ip) = link.remote.filter(|ip| !is_local(ip)) else { continue };
            let end = Endpoint { ip, port: link.remote_port, tcp: true };
            let new = seen.entry((link.pid, end)).or_insert(Seen { bytes: NetBytes::default(), down: 0.0, up: 0.0, moved: f64::NEG_INFINITY, open: true });
            new.open = true;
        }
        self.seen = seen;
        let there: HashSet<u32> = self.seen.keys().map(|(pid, _)| *pid).collect();
        self.names.retain(|pid, _| there.contains(pid));
    }

    /// Puts together what goes to the same place.
    fn group(&mut self, book: &Book, snap: &Snapshot, set: &UserSettings) {
        let now = snap.t_unix;
        let names: HashMap<u32, &str> = snap.processes.iter().map(|process| (process.pid, process.name.as_str())).collect();
        let home = self.home.as_ref().map(|home| home.at);
        let mut routes: HashMap<Key, Route> = HashMap::new();
        for ((pid, end), seen) in &self.seen {
            if !seen.open && now - seen.moved > LINGERS_S {
                continue;
            }
            let host = host_name(end.ip);
            let Some((mut place, mut how)) = book.locate(&end.ip, host.as_deref()) else { continue };
            let owner = owners::of(&end.ip);
            let ping = self.pings.of(&end.ip);
            if let (Some(ms), Some(at), Some(home)) = (ping, book.position(place), home) {
                if how != How::Name && kilometres(home, at) > ms * 100.0 + 400.0 {
                    (place, how) = (Place::Everywhere, How::TooQuick);
                }
            }
            let key = match place {
                Place::Everywhere => Key::Near(owner.unwrap_or("Others")),
                place => Key::At(place),
            };
            let route = routes.entry(key.clone()).or_insert_with(|| Route {
                title: match &key {
                    Key::At(place) => book.name(*place),
                    Key::Near("Others") => "Servers near you".to_owned(),
                    Key::Near(owner) => format!("{owner}, near you"),
                },
                short: match &key {
                    Key::At(place) => book.short_name(*place).to_owned(),
                    Key::Near(owner) => (*owner).to_owned(),
                },
                how,
                at: book.position(place),
                key,
                peers: Vec::new(),
                bytes: NetBytes::default(),
                down: 0.0,
                up: 0.0,
                ping: None,
                silent: false,
            });
            route.silent |= self.pings.silent(&end.ip);
            route.down += seen.down;
            route.up += seen.up;
            route.bytes.sent += seen.bytes.sent;
            route.bytes.received += seen.bytes.received;
            route.ping = match (route.ping, ping) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let program = flows::shown_name(*pid, names.get(pid).copied().or(self.names.get(pid).map(String::as_str)).unwrap_or(""));
            route.peers.push(Peer { end: *end, pid: *pid, program, host, owner, bytes: seen.bytes, down: seen.down, up: seen.up, open: seen.open });
        }
        let mut routes: Vec<Route> = routes.into_values().collect();
        let whole = routes.iter().fold((0.0, 0.0), |(down, up), route| (down + route.down, up + route.up));
        note(&mut self.whole, whole);
        for route in &mut routes {
            route.peers.sort_by(|a, b| (b.down + b.up).total_cmp(&(a.down + a.up)).then(b.bytes.total().cmp(&a.bytes.total())).then(a.end.ip.cmp(&b.end.ip)));
            note(self.tracks.entry(route.key.clone()).or_default(), (route.down, route.up));
        }
        routes.sort_by(|a, b| (b.down + b.up).total_cmp(&(a.down + a.up)).then(b.bytes.total().cmp(&a.bytes.total())).then(a.title.cmp(&b.title)));
        let there: HashSet<&Key> = routes.iter().map(|route| &route.key).collect();
        self.tracks.retain(|key, _| there.contains(key));
        if set.ping_enabled {
            for route in &routes {
                let v4 = route.peers.iter().filter_map(|peer| if let IpAddr::V4(ip) = peer.end.ip { Some(ip) } else { None });
                v4.take(2).for_each(|ip| self.pings.want(ip));
            }
        }
        self.routes = routes;
    }

    fn route(&self, key: &Key) -> Option<&Route> {
        self.routes.iter().find(|route| route.key == *key)
    }

    /// "14 places in 6 countries".
    fn sentence(&self) -> String {
        let book = self.book.as_ref();
        let countries: HashSet<&str> = self.routes.iter().filter_map(|route| if let Key::At(place) = &route.key { book?.country(*place) } else { None }).collect();
        let places = self.routes.iter().filter(|route| route.at.is_some()).count();
        let near = self.routes.len() - places;
        let count = |n: usize, one: &str, more: &str| format!("{n} {}", if n == 1 { one } else { more });
        match (places, near) {
            (0, 0) => "Nothing goes out at the moment".to_owned(),
            (0, near) => count(near, "network near you", "networks near you"),
            (places, 0) => format!("{} in {}", count(places, "place", "places"), count(countries.len(), "country", "countries")),
            (places, near) => format!("{} in {}, {}", count(places, "place", "places"), count(countries.len(), "country", "countries"), count(near, "network near you", "networks near you")),
        }
    }
}

/// Adds the newest speeds, down and up, to those of the last minutes.
fn note(track: &mut VecDeque<(f32, f32)>, (down, up): (f64, f64)) {
    if track.len() == TRACK {
        track.pop_front();
    }
    track.push_back((down as f32, up as f32));
}

/// Forgets everything when no map has been on the screen for a while: the lists of places need some
/// memory, and the servers need not be asked.
pub fn rest(state: &mut TabState, now: f64) {
    if state.world.book.is_some() && (now - state.world.built).abs() > 20.0 {
        state.world = Model::default();
        state.world_eyes.clear();
        state.network.forget_map();
    }
}

// ---- how fast they answer ------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Echo {
    ms: Option<f32>,
    at: Instant,
    waits: bool,
    /// Questions without an answer, one after the other.
    silent: u32,
}

/// Asks one server after the other, on a thread that is only there while a map is.
#[derive(Default)]
struct Pings {
    answers: Arc<Mutex<HashMap<Ipv4Addr, Echo>>>,
    ask: Option<mpsc::Sender<Ipv4Addr>>,
}

impl Pings {
    fn of(&self, ip: &IpAddr) -> Option<f32> {
        let IpAddr::V4(ip) = ip else { return None };
        self.answers.lock().ok()?.get(ip)?.ms
    }

    /// Whether it was asked and did not answer.
    fn silent(&self, ip: &IpAddr) -> bool {
        let IpAddr::V4(ip) = ip else { return false };
        self.answers.lock().is_ok_and(|answers| answers.get(ip).is_some_and(|echo| echo.ms.is_none() && echo.silent > 0))
    }

    fn want(&mut self, ip: Ipv4Addr) {
        const AGAIN: Duration = Duration::from_secs(20);
        let Ok(mut answers) = self.answers.lock() else { return };
        let old = answers.get(&ip).copied();
        // a server that never answers is asked less and less
        if old.is_some_and(|echo| echo.waits || echo.at.elapsed() < AGAIN * (1 << echo.silent.min(6))) {
            return;
        }
        if answers.len() > 400 {
            answers.retain(|_, echo| echo.at.elapsed() < Duration::from_secs(300));
        }
        let begun = Echo { ms: None, at: Instant::now(), waits: true, silent: 0 };
        answers.entry(ip).and_modify(|echo| (echo.waits, echo.at) = (true, Instant::now())).or_insert(begun);
        drop(answers);
        let answers = Arc::clone(&self.answers);
        let ask = self.ask.get_or_insert_with(|| {
            let (ask, asked) = mpsc::channel::<Ipv4Addr>();
            let _ = std::thread::Builder::new().name("answers of servers".to_owned()).stack_size(256 << 10).spawn(move || {
                let Some(mut icmp) = Icmp::open() else { return };
                while let Ok(ip) = asked.recv() {
                    let ms = icmp.echo(None, ip, 900);
                    if let Some(echo) = answers.lock().ok().as_mut().and_then(|answers| answers.get_mut(&ip)) {
                        let silent = if ms.is_some() { 0 } else { echo.silent + 1 };
                        *echo = Echo { ms: ms.or(echo.ms.filter(|_| silent < 3)), at: Instant::now(), waits: false, silent };
                    }
                }
            });
            ask
        });
        if ask.send(ip).is_err() {
            self.ask = None;
        }
    }
}

// ---- the picture under the lines --------------------------------------------------------------------

/// A painted part of the world, in pixels.
struct Painted<Picture> {
    /// From one end of the world to the other.
    width: f32,
    /// The first pixel, counted from the north-western corner of the world.
    from: [f32; 2],
    size: [usize; 2],
    dark: bool,
    picture: Picture,
}

/// How somebody looks at the map: where, how close, and at which line.
pub struct Eye {
    /// None = the whole world.
    middle: Option<[f32; 2]>,
    zoom: f32,
    /// Where the middle of the whole world is from west to east, and where it is going to be: a frame that is
    /// too narrow for all of it shows the part with the lines.
    balance: f32,
    goal: f32,
    painted: Option<Painted<egui::TextureHandle>>,
    job: Option<mpsc::Receiver<Painted<egui::ColorImage>>>,
    pub chosen: Option<Key>,
    /// The next click says where this PC stands.
    sets_home: bool,
    /// Where the names of the lines stood in the last picture: they can be clicked as well.
    names: Vec<(Key, Rect)>,
    /// The line that is under the pointer in the list beside the map.
    pointed: Option<Key>,
}

impl Default for Eye {
    fn default() -> Self {
        Eye { middle: None, zoom: 1.0, balance: 0.5, goal: 0.5, painted: None, job: None, chosen: None, sets_home: false, names: Vec::new(), pointed: None }
    }
}

impl Eye {
    /// Lets go of the picture, but keeps what was looked at.
    pub fn rest(&mut self) {
        (self.painted, self.job) = (None, None);
    }

    /// The part of the world in a frame of this size, in pixels.
    fn window(&self, size: [f32; 2]) -> Window {
        let ([top, highest], [bottom, lowest]) = (NORTH.map(edge), SOUTH.map(edge));
        let more = ((size[1] / size[0] - (bottom - top)) / (lowest - highest - (bottom - top))).clamp(0.0, 1.0);
        let (top, bottom) = (top + (highest - top) * more, bottom + (lowest - bottom) * more);
        // the world covers the frame, whatever its shape
        let width = size[0].max(size[1] / (bottom - top)) * self.zoom;
        let half = [size[0] / width / 2.0, size[1] / width / 2.0];
        let [x, y] = self.middle.unwrap_or([self.balance, (top + bottom) / 2.0]);
        let within = |value: f32, low: f32, high: f32| if low < high { value.clamp(low, high) } else { (low + high) / 2.0 };
        // whole pixels keep the picture sharp
        let whole = |middle: f32, side: f32| ((middle * width - side / 2.0).round() + side / 2.0) / width;
        Window { middle: [whole(within(x, half[0], 1.0 - half[0]), size[0]), whole(within(y, top + half[1], bottom - half[1]), size[1])], width }
    }

    /// Finds the part of the world with the most of the `ends` of the lines, and with `home`, when the frame
    /// is too narrow for all of it. It stays where it is as long as nothing is gained by moving.
    fn settle(&mut self, ends: &[f32], home: f32, size: [f32; 2]) {
        let half = size[0] / self.window(size).width * self.zoom / 2.0;
        if half > 0.49 {
            self.goal = 0.5;
            return;
        }
        let reach = half - 0.03;
        let seen = |middle: f32| if (home - middle).abs() > reach { 0 } else { 1 + ends.iter().filter(|x| (**x - middle).abs() <= reach).count() };
        let within = |middle: f32| middle.clamp(half, 1.0 - half);
        // the part that begins at one of the ends, or that has the home in its middle
        let mut best = (seen(self.goal), self.goal);
        for from in ends.iter().copied().chain([home, home - reach]) {
            let covered = ends.iter().copied().chain([home]).filter(|x| (from..=from + 2.0 * reach).contains(x));
            let to = covered.fold(from, f32::max);
            let middle = within((from + to) / 2.0);
            if seen(middle) > best.0 {
                best = (seen(middle), middle);
            }
        }
        self.goal = within(best.1);
    }

    /// Goes closer by `factor`; the point under `at` stays where it is.
    fn closer(&mut self, factor: f32, at: [f32; 2], size: [f32; 2]) {
        let before = self.window(size);
        let point = before.point(at, size);
        self.zoom = (self.zoom * factor).clamp(1.0, CLOSEST);
        let width = before.width / before.width.max(1.0) * self.window(size).width;
        self.middle = Some([point[0] - (at[0] - size[0] / 2.0) / width, point[1] - (at[1] - size[1] / 2.0) / width]);
        if self.zoom <= 1.001 {
            (self.zoom, self.middle) = (1.0, None);
        }
    }

    /// Fetches what was painted, and has the present part painted when it is not all there. A map that can
    /// move gets some of what lies around its frame, too, so that it is there when it moves.
    fn paint(&mut self, ctx: &egui::Context, window: Window, size: [f32; 2]) {
        if let Some(job) = &self.job {
            match job.try_recv() {
                Ok(Painted { width, from, size, dark, picture }) => {
                    let picture = ctx.load_texture("world map", picture, egui::TextureOptions::LINEAR);
                    self.painted = Some(Painted { width, from, size, dark, picture });
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.job = None,
            }
        }
        let (dark, width, corner) = (dark(), window.width, window.corner(size));
        let ends = [[0.0, width], [edge(89.0) * width, edge(-89.0) * width]];
        let most = ctx.input(|i| i.max_texture_side) as f32;
        let moves = self.middle.is_some() || self.balance != self.goal;
        // from where to where it has to be painted, with a share of the frame around it, in the world only
        let part = |i: usize, around: f32| {
            let around = if moves && size[i] * 1.5 < most { around * size[i] } else { 0.0 };
            let (first, last) = (corner[i], corner[i] + size[i]);
            ((first - around).max(ends[i][0].min(first)).floor(), (last + around).min(ends[i][1].max(last)).ceil())
        };
        let there = |painted: &Painted<egui::TextureHandle>| {
            let covers = |i: usize| {
                let (from, to) = part(i, 0.06);
                painted.from[i] <= from && painted.from[i] + painted.size[i] as f32 >= to
            };
            painted.width == width && painted.dark == dark && covers(0) && covers(1)
        };
        if self.painted.as_ref().is_some_and(there) {
            return;
        }
        let [(left, right), (top, bottom)] = [part(0, 0.22), part(1, 0.22)];
        let size = [(right - left) as usize, (bottom - top) as usize];
        let window = Window { middle: [(left + right) / 2.0 / width, (top + bottom) / 2.0 / width], width };
        let (done, job) = mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new().name("world map".to_owned()).spawn(move || {
            let picture = mapart::paint(&mapart::world(), &window, size, dark);
            let _ = done.send(Painted { width, from: [left, top], size, dark, picture });
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
        self.job = started.is_ok().then_some(job);
    }
}

/// Where a latitude lies on the map, from the top down.
fn edge(lat: f32) -> f32 {
    mapart::place(lat, 0.0)[1]
}

// ---- drawing ------------------------------------------------------------------------------------------

/// Points along a line that rises towards the north, like the way of a plane.
struct Arc2 {
    from: Pos2,
    bend: Pos2,
    to: Pos2,
}

impl Arc2 {
    fn between(from: Pos2, to: Pos2) -> Self {
        let way = to - from;
        let side = vec2(way.y, -way.x);
        let up = if side.y > 0.0 || (side.y == 0.0 && side.x < 0.0) { -side } else { side };
        Arc2 { from, bend: from + way * 0.5 + up * 0.36, to }
    }

    fn at(&self, t: f32) -> Pos2 {
        let (a, b, c) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
        pos2(self.from.x * a + self.bend.x * b + self.to.x * c, self.from.y * a + self.bend.y * b + self.to.y * c)
    }

    fn points(&self) -> Vec<Pos2> {
        let steps = ((self.to - self.from).length() / 9.0).clamp(8.0, 56.0) as usize;
        (0..=steps).map(|i| self.at(i as f32 / steps as f32)).collect()
    }
}

/// How far a point is from a line of points.
fn away(points: &[Pos2], at: Pos2) -> f32 {
    let from = |a: Pos2, b: Pos2| {
        let way = b - a;
        let t = if way.length_sq() > 0.0 { ((at - a).dot(way) / way.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
        (at - a - way * t).length()
    };
    points.windows(2).map(|pair| from(pair[0], pair[1])).fold(f32::MAX, f32::min)
}

/// A line on the screen.
struct Drawn<'a> {
    route: &'a Route,
    arc: Arc2,
    points: Vec<Pos2>,
}

/// 0..1 by the speed, from hardly anything to some hundred Mb/s.
fn strength(bytes_per_s: f64) -> f32 {
    ((bytes_per_s.max(1.0).log10() - 2.0) / 5.5).clamp(0.0, 1.0) as f32
}

/// What a click on the map means.
enum Click {
    Line(Key),
    Empty,
    /// The user stands here: latitude and longitude.
    Home(f32, f32),
}

/// Draws the map with its lines. `small`: a picture in a card, which neither moves nor scrolls.
fn draw(ui: &mut Ui, rect: Rect, model: &Model, eye: &mut Eye, small: bool) -> Option<Click> {
    let density = ui.ctx().pixels_per_point();
    let rect = rect.round_to_pixels(density);
    let size = [rect.width() * density, rect.height() * density];
    let response = named(ui.interact(rect, ui.id().with(("world map", small)), if small { Sense::click() } else { Sense::click_and_drag() }), "World map");
    let pointer = zoom::pointer(ui).filter(|at| rect.contains(*at) && response.hovered());
    if !small {
        move_about(ui, rect, eye, &response, pointer, density);
    }
    if let (None, Some(home)) = (eye.middle, &model.home) {
        let ends: Vec<f32> = model.routes.iter().filter_map(|route| Some(mapart::place(0.0, route.at?.1)[0])).collect();
        eye.settle(&ends, mapart::place(0.0, home.at.1)[0], size);
        let time = if animations() { 0.8 } else { 0.0 };
        eye.balance = ui.ctx().animate_value_with_time(ui.id().with(("map balance", small)), eye.goal, time);
    }
    let window = eye.window(size);
    eye.paint(ui.ctx(), window, size);

    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let round = 8.0;
    painter.rect_filled(rect, round, if dark() { Color32::from_rgb(9, 15, 28) } else { Color32::from_rgb(205, 219, 235) });
    if let Some(painted) = &eye.painted {
        // while a new part is being painted the old one is moved and stretched to fit
        let (stretch, corner) = (window.width / painted.width, window.corner(size));
        let [x, y] = [0, 1].map(|i| painted.from[i] * stretch - corner[i]);
        let [wide, high] = painted.size.map(|side| side as f32 * stretch);
        let picture = Rect::from_min_size(rect.min + vec2(x, y) / density, vec2(wide, high) / density);
        let share = |at: Pos2| pos2((at.x - picture.left()) / picture.width(), (at.y - picture.top()) / picture.height());
        let (shown, round) = if picture.expand(0.3 / density).contains_rect(rect) { (rect, round) } else { (picture, 0.0) };
        let part = Rect::from_min_max(share(shown.min), share(shown.max));
        painter.add(egui::epaint::RectShape::filled(shown, round, Color32::WHITE).with_texture(painted.picture.id(), part));
    }
    let on_screen = |(lat, lon): (f32, f32)| {
        let [x, y] = window.pixel(mapart::place(lat, lon), size);
        rect.min + vec2(x, y) / density
    };
    let time = ui.input(|i| i.time);
    let Some(home) = &model.home else {
        // the servers are known all the same, only where their lines begin is not
        for route in &model.routes {
            if let Some(at) = route.at.map(on_screen).filter(|at| rect.contains(*at)) {
                painter.circle_filled(at, 5.0, route.color().gamma_multiply(0.35));
                painter.circle_filled(at, 2.6, route.color());
            }
        }
        if small {
            chip(&painter, rect.center(), "Click to say where this PC stands", accent());
        }
        return clicked(&response, eye, rect, window, size, density, None);
    };
    let here = on_screen(home.at);

    // the servers near this PC stand around it, whatever the scale
    let ring = if small { 17.0 } else { 34.0 };
    let near = |route: &&Route| route.at.is_none_or(|at| (on_screen(at) - here).length() < ring * 0.8);
    let around: Vec<&Route> = model.routes.iter().filter(near).take(9).collect();
    // those with a known place in its direction, the others where there is room
    let mut turns: Vec<(&Route, f32)> = Vec::new();
    for route in &around {
        if let Some(way) = route.at.map(|at| on_screen(at) - here).filter(|way| way.length() > 1.5) {
            turns.push((route, way.angle()));
        }
    }
    for route in around.iter().filter(|route| !turns.iter().any(|(other, _)| other.key == route.key)).collect::<Vec<_>>() {
        turns.push((route, freest(turns.iter().map(|(_, turn)| *turn))));
    }
    let mut lines: Vec<Drawn> = Vec::new();
    for (route, turn) in turns {
        let arc = Arc2::between(here, here + Vec2::angled(turn) * ring);
        lines.push(Drawn { route, points: arc.points(), arc });
    }
    for route in model.routes.iter().filter(|route| !near(route)) {
        if let Some(at) = route.at {
            let arc = Arc2::between(here, on_screen(at));
            lines.push(Drawn { route, points: arc.points(), arc });
        }
    }

    // the line under the pointer, or the one whose name is there
    let hovered: Option<&Drawn> = pointer.filter(|_| !eye.sets_home).and_then(|at| {
        let named = eye.names.iter().find(|(_, place)| place.contains(at)).and_then(|(key, _)| lines.iter().find(|line| line.route.key == *key));
        let near = |line: &&Drawn| (line.arc.to - at).length().min(away(&line.points, at) + 3.0);
        named.or_else(|| lines.iter().min_by(|a, b| near(a).total_cmp(&near(b))).filter(|line| near(line) < 11.0))
    });
    let pointed = eye.pointed.take();
    let lit = |line: &Drawn| hovered.is_some_and(|hovered| hovered.route.key == line.route.key) || [&eye.chosen, &pointed].iter().any(|key| key.as_ref() == Some(&line.route.key));
    // the quiet ones first, so that the busy ones lie on top
    for line in lines.iter().rev() {
        draw_line(&painter, line, lit(line), eye.chosen.is_some() && !lit(line), time, small);
    }
    draw_home(&painter, here, time, small);
    let names = labels(&painter, rect, &lines, here, &home.name, small, &|line| lit(line));
    if animations() && model.routes.iter().any(Route::busy) {
        anim_tick(ui.ctx());
    }

    if let Some(line) = hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let route = line.route;
        response.clone().on_hover_ui_at_pointer(|ui| tip(ui, route));
    } else if eye.sets_home && pointer.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if small {
        response.clone().on_hover_text("Click to see the map large. A click on a line shows what goes there.");
    }
    let key = hovered.map(|line| line.route.key.clone());
    eye.names = names;
    clicked(&response, eye, rect, window, size, density, key)
}

/// The direction with the most room between the ones that are taken.
fn freest(taken: impl Iterator<Item = f32> + Clone) -> f32 {
    const WAYS: usize = 24;
    let from_taken = |turn: f32| taken.clone().map(|other| (turn - other).cos()).fold(-1.0f32, f32::max);
    let turn = |i: usize| -2.2 + i as f32 * std::f32::consts::TAU / WAYS as f32;
    (0..WAYS).map(turn).min_by(|a, b| (from_taken(*a) * 1e3).round().total_cmp(&(from_taken(*b) * 1e3).round())).unwrap_or(-2.2)
}

fn clicked(response: &egui::Response, eye: &mut Eye, rect: Rect, window: Window, size: [f32; 2], density: f32, key: Option<Key>) -> Option<Click> {
    if !response.clicked() {
        return None;
    }
    let at = response.interact_pointer_pos()?;
    if std::mem::take(&mut eye.sets_home) {
        let pixel = (at - rect.min) * density;
        let (lat, lon) = mapart::unplace(window.point([pixel.x, pixel.y], size));
        return Some(Click::Home(lat, lon));
    }
    Some(key.map_or(Click::Empty, Click::Line))
}

/// The wheel goes closer, dragging moves, a double click goes closer as well.
fn move_about(ui: &mut Ui, rect: Rect, eye: &mut Eye, response: &egui::Response, pointer: Option<Pos2>, density: f32) {
    let size = [rect.width() * density, rect.height() * density];
    if let Some(at) = pointer {
        let turned = ui.input(|i| i.smooth_scroll_delta.y);
        let pinched = ui.input(|i| i.zoom_delta());
        let at = (at - rect.min) * density;
        if turned != 0.0 {
            // the page around it stays where it is
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
            eye.closer((turned * 0.0045).exp(), [at.x, at.y], size);
        }
        if pinched != 1.0 {
            eye.closer(pinched, [at.x, at.y], size);
        }
        if response.double_clicked() {
            eye.closer(2.0, [at.x, at.y], size);
        }
    }
    if response.dragged() && eye.zoom > 1.0 {
        let window = eye.window(size);
        let step = response.drag_delta() * density / window.width;
        eye.middle = Some([window.middle[0] - step.x, window.middle[1] - step.y]);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
}

fn draw_line(painter: &egui::Painter, line: &Drawn, lit: bool, faded: bool, time: f64, small: bool) {
    let route = line.route;
    let color = route.color();
    let speed = strength(route.down + route.up);
    let fade = if faded { 0.35 } else { 1.0 };
    let wide = (if small { 0.8 } else { 1.1 }) + speed * if small { 1.2 } else { 2.0 } + if lit { 0.9 } else { 0.0 };
    let path = |width: f32, part: f32| Shape::line(line.points.clone(), stroke(width, color.gamma_multiply(part * fade)));
    if route.busy() || lit {
        painter.add(path(wide + 6.0, 0.08 + if lit { 0.06 } else { 0.0 }));
        painter.add(path(wide + 2.6, 0.18));
    }
    painter.add(path(wide, if route.busy() || lit { 0.95 } else { 0.62 }));

    // light that runs with the data, in both directions when both are used
    let length = line.arc.points().windows(2).map(|pair| (pair[1] - pair[0]).length()).sum::<f32>().max(1.0);
    let moving = animations();
    for (bps, ink, inward) in [(route.down, GREEN, true), (route.up, BLUE, false)] {
        if bps < ACTIVE {
            continue;
        }
        let power = strength(bps);
        let count = ((1.0 + power * 5.0) * (length / 260.0).clamp(0.4, 2.2)).ceil().max(1.0) as usize;
        let pace = f64::from((46.0 + power * 90.0) / length);
        for i in 0..count {
            let begun = i as f64 / count as f64 + if inward { 0.0 } else { 0.13 };
            let part = if moving { (time * pace + begun).fract() as f32 } else { ((begun + 0.35) % 1.0) as f32 };
            let at = line.arc.at(if inward { 1.0 - part } else { part });
            // it comes and goes softly at both ends
            let soft = (part * 9.0).min((1.0 - part) * 9.0).min(1.0) * fade;
            let dot = (if small { 1.1 } else { 1.5 }) + power * 1.3;
            painter.circle_filled(at, dot * 2.3, ink.gamma_multiply(0.28 * soft));
            painter.circle_filled(at, dot, lerp_color(ink, Color32::WHITE, 0.65).gamma_multiply(soft));
        }
    }

    let end = line.arc.to;
    let dot = (if small { 1.9 } else { 2.8 }) + speed * 2.4;
    painter.circle_filled(end, dot + 3.0, color.gamma_multiply(0.22 * fade));
    painter.circle_filled(end, dot, color.gamma_multiply(fade));
    painter.circle_filled(end, dot * 0.45, Color32::WHITE.gamma_multiply(0.85 * fade));
    if lit {
        painter.circle_stroke(end, dot + 4.5, stroke(1.4, color));
    }
}

fn draw_home(painter: &egui::Painter, at: Pos2, time: f64, small: bool) {
    let size = if small { 3.2 } else { 4.6 };
    if animations() {
        let breath = ((time * 0.55).fract()) as f32;
        painter.circle_stroke(at, size + breath * size * 3.2, stroke(1.4, accent().gamma_multiply((1.0 - breath) * 0.7)));
    }
    painter.circle_filled(at, size + 1.8, if dark() { Color32::from_black_alpha(170) } else { Color32::WHITE });
    painter.circle_filled(at, size, accent());
    painter.circle_filled(at, size * 0.42, Color32::WHITE);
}

/// Names and speeds next to the ends of the lines, as many as fit without covering each other; tells where
/// they stand.
fn labels(painter: &egui::Painter, rect: Rect, lines: &[Drawn], here: Pos2, home: &str, small: bool, lit: &dyn Fn(&Drawn) -> bool) -> Vec<(Key, Rect)> {
    let mut names = Vec::new();
    let mut taken = vec![Rect::from_center_size(here, Vec2::splat(if small { 16.0 } else { 24.0 }))];
    let font = |size: f32| FontId::proportional(if small { size - 1.5 } else { size });
    let mut put = |at: Pos2, reach: f32, name: &str, speed: Option<(String, Color32)>, must: bool| {
        let name = painter.layout_no_wrap(name.to_owned(), font(11.0), if dark() { Color32::from_rgb(236, 240, 248) } else { Color32::from_rgb(24, 30, 44) });
        // this font has the arrows
        let speed = speed.map(|(words, color)| painter.layout_no_wrap(words, FontId::monospace(if small { 8.0 } else { 9.5 }), color));
        let wide = name.size().x.max(speed.as_ref().map_or(0.0, |speed| speed.size().x));
        let high = name.size().y + speed.as_ref().map_or(0.0, |speed| speed.size().y - 1.0);
        let size = vec2(wide + 10.0, high + 5.0);
        let places = [
            pos2(at.x + reach, at.y - size.y / 2.0),
            pos2(at.x - reach - size.x, at.y - size.y / 2.0),
            pos2(at.x - size.x / 2.0, at.y - reach - size.y),
            pos2(at.x - size.x / 2.0, at.y + reach),
        ];
        let inside = rect.shrink(3.0);
        let free = |corner: &Pos2, taken: &[Rect]| {
            let box_ = Rect::from_min_size(*corner, size);
            inside.contains_rect(box_) && !taken.iter().any(|other| other.intersects(box_))
        };
        let Some(corner) = places.iter().copied().find(|corner| free(corner, &taken)).or(must.then_some(places[0])) else { return None };
        let box_ = Rect::from_min_size(corner, size);
        painter.rect_filled(box_, 5.0, if dark() { Color32::from_rgba_unmultiplied(8, 13, 24, 190) } else { Color32::from_rgba_unmultiplied(255, 255, 255, 215) });
        let name_high = name.size().y;
        painter.galley(corner + vec2(5.0, 2.0), name, TEXT());
        if let Some(speed) = speed {
            painter.galley(corner + vec2(5.0, 1.0 + name_high), speed, TEXT());
        }
        taken.push(box_);
        Some(box_)
    };
    let words = |route: &Route| {
        let (bps, color) = if route.up > route.down { (route.up, BLUE) } else { (route.down, GREEN) };
        let sign = if route.up > route.down { "\u{25b2}" } else { "\u{25bc}" };
        route.busy().then(|| (format!("{sign} {}", fmt_net_rate(bps)), color))
    };
    // the one that matters, the busy ones, then the others as far as there is room
    for line in lines.iter().filter(|line| lit(line)) {
        names.extend(put(line.arc.to, 9.0, &line.route.short, words(line.route), true).map(|place| (line.route.key.clone(), place)));
    }
    let most = if small { 5 } else { 16 };
    let mut rest: Vec<&Drawn> = lines.iter().filter(|line| !lit(line)).collect();
    rest.sort_by(|a, b| (b.route.down + b.route.up).total_cmp(&(a.route.down + a.route.up)));
    for line in rest.into_iter().filter(|line| rect.contains(line.arc.to) && (line.route.busy() || !small)).take(most) {
        names.extend(put(line.arc.to, 8.0, &line.route.short, words(line.route), false).map(|place| (line.route.key.clone(), place)));
    }
    if !small && rect.contains(here) {
        put(here, 11.0, home, None, false);
    }
    names
}

/// What the pointer tells about a line.
fn tip(ui: &mut Ui, route: &Route) {
    ui.set_max_width(290.0);
    ui.spacing_mut().item_spacing.y = 3.0;
    ui.label(RichText::new(&route.title).size(13.0).color(TEXT()));
    let owners = route.owners();
    if !owners.is_empty() && !matches!(route.key, Key::Near(_)) {
        ui.label(RichText::new(owners.iter().take(4).copied().collect::<Vec<_>>().join(", ")).size(11.0).color(MUTED()));
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("\u{25bc} {}", fmt_net_rate(route.down))).size(11.0).monospace().color(GREEN));
        ui.label(RichText::new(format!("\u{25b2} {}", fmt_net_rate(route.up))).size(11.0).monospace().color(BLUE));
        if let Some(ms) = route.ping {
            ui.label(RichText::new(format!("answers in {ms:.0} ms")).size(11.0).color(MUTED()));
        }
    });
    let programs: Vec<&str> = route.programs().iter().map(|(_, name, ..)| *name).take(5).collect();
    ui.label(RichText::new(programs.join(", ")).size(11.0).color(TEXT()));
    ui.label(RichText::new("Click for everything about it").size(10.0).color(DIM()));
}

// ---- the card on the page and the page in the window -------------------------------------------------

/// The map in a card. A click opens the network window with it.
pub fn card(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    state.world.follow(cx.snap, cx.settings);
    section_icon(ui, Icon::Globe, "WORLD MAP", Some(&state.world.sentence()));
    // the shape of the world; on a full screen what the card has left for it, but not so high that
    // half of the world is outside of the picture
    let natural = (ui.available_width() * shape()).max(150.0);
    let high = room_left(ui).map_or(natural, |room| {
        flow_flex(ui, ui.min_rect().height() + natural * 0.6);
        room.min(natural * 1.45)
    });
    picture(ui, state, "card", high);
}

/// The map in a tile of the dashboard or the widget.
pub fn tile(ui: &mut Ui, rect: Rect, cx: &TabCtx, state: &mut TabState) {
    state.world.follow(cx.snap, cx.settings);
    let words = state.world.sentence();
    crate::dashboard::panel(ui, rect, "WORLD MAP", Some(&words), |ui| {
        let high = room_left(ui).unwrap_or(ui.available_width() * shape());
        picture(ui, state, "tile", high);
    });
}

/// The small picture of the map, with an eye of its own for every place where it is.
fn picture(ui: &mut Ui, state: &mut TabState, name: &str, high: f32) {
    let place = Id::new(("world map", ui.ctx().viewport_id(), name));
    let mut eye = state.world_eyes.remove(&place).unwrap_or_default();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), high.max(50.0).floor()), Sense::hover());
    match draw(ui, rect, &state.world, &mut eye, true) {
        Some(Click::Line(key)) => open_large(ui, Some(key)),
        Some(_) => open_large(ui, None),
        None => {}
    }
    state.world_eyes.insert(place, eye);
}

/// Height of the world for a width of 1.
fn shape() -> f32 {
    edge(SOUTH[0]) - edge(NORTH[0])
}

fn wanted() -> Id {
    Id::new("open_world_map")
}

/// Opens the network window with the map, and the details of a line.
fn open_large(ui: &Ui, key: Option<Key>) {
    crate::tabs::state_open_network(ui);
    ui.ctx().data_mut(|data| data.insert_temp(wanted(), Wanted(key)));
}

#[derive(Clone, Default)]
struct Wanted(Option<Key>);

/// Whether the map was asked for from the main window, once; the line comes with it.
pub fn take_wanted(ctx: &egui::Context, eye: &mut Eye) -> bool {
    let asked = ctx.data_mut(|data| {
        let found = data.get_temp::<Wanted>(wanted());
        data.remove::<Wanted>(wanted());
        found
    });
    match asked {
        Some(Wanted(key)) => {
            eye.chosen = key;
            true
        }
        None => false,
    }
}

/// The page of the network window: the map, and beside it the places or everything about one of them.
pub fn page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, eye: &mut Eye, area: Rect, measure: impl FnOnce(&mut Ui, &mut TabState)) {
    let mut model = std::mem::take(&mut state.world);
    model.follow(cx.snap, cx.settings);
    if eye.chosen.as_ref().is_some_and(|key| model.route(key).is_none()) {
        // the line is gone
        eye.chosen = None;
    }
    // the clock of this PC does not say where it stands: the first click on the map does
    eye.sets_home |= model.home.is_none();
    const SIDE: f32 = 330.0;
    const GAP: f32 = 10.0;
    let beside = area.width() >= 760.0;
    let (map_area, side_area) = if beside {
        let cut = area.right() - SIDE;
        (Rect::from_min_max(area.min, pos2(cut - GAP, area.bottom())), Rect::from_min_max(pos2(cut, area.top()), area.max))
    } else {
        let cut = area.top() + (area.height() * 0.52).max(200.0);
        (Rect::from_min_max(area.min, pos2(area.right(), cut - GAP)), Rect::from_min_max(pos2(area.left(), cut), area.max))
    };

    let click = draw(ui, map_area, &model, eye, false);
    tools(ui, map_area, eye, &model);
    if !cx.snap.net_ends_available {
        explain(ui, map_area, cx, state, measure);
    }
    match click {
        Some(Click::Line(key)) => eye.chosen = Some(key),
        Some(Click::Empty) => eye.chosen = None,
        Some(Click::Home(lat, lon)) => {
            state.settings.map_home = format!("{lat:.2},{lon:.2}");
            state.actions.settings_changed = true;
        }
        None => {}
    }
    let chosen = eye.chosen.clone();
    let note = chosen.as_ref().map_or_else(|| model.sentence(), |_| String::new());
    crate::dashboard::panel(ui, side_area, if chosen.is_some() { "THIS LINE" } else { "PLACES" }, Some(note.as_str()).filter(|note| !note.is_empty()), |ui| {
        match chosen.as_ref().and_then(|key| model.route(key)) {
            Some(route) => details(ui, cx, &model, route, eye),
            None => places(ui, cx, &model, eye),
        }
    });
    state.world = model;
}

/// The buttons on the map.
fn tools(ui: &mut Ui, area: Rect, eye: &mut Eye, model: &Model) {
    let button = |ui: &mut Ui, at: Pos2, icon: Icon, on: bool, name: &str, tip: &str| {
        let rect = Rect::from_min_size(at, vec2(28.0, 28.0));
        let response = named(ui.interact(rect, ui.id().with(("map tool", name)), Sense::click()), name);
        let painter = ui.painter();
        painter.rect_filled(rect, 7.0, if on { accent() } else { CARD().gamma_multiply(if response.hovered() { 1.0 } else { 0.86 }) });
        painter.rect_stroke(rect, 7.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
        icons::draw(painter, rect.shrink(7.0), icon, if on { Color32::BLACK } else { TEXT() });
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
    };
    let size = [area.width(), area.height()];
    let middle = [size[0] / 2.0, size[1] / 2.0];
    let corner = area.min + vec2(10.0, 10.0);
    if button(ui, corner, Icon::Plus, false, "Closer", "Closer, like the wheel of the mouse") {
        eye.closer(1.7, middle, size);
    }
    if button(ui, corner + vec2(0.0, 33.0), Icon::Minus, false, "Farther", "Farther away") {
        eye.closer(1.0 / 1.7, middle, size);
    }
    if button(ui, corner + vec2(0.0, 66.0), Icon::Globe, false, "Whole world", "The whole world") {
        (eye.middle, eye.zoom) = (None, 1.0);
    }
    let home = model.home.as_ref().map_or("not known", |home| home.name.as_str());
    let tip = format!("This PC stands in {home}, going by its time zone and region or by what you chose. If that is wrong: click here, then on your place on the map.");
    if button(ui, corner + vec2(0.0, 99.0), Icon::Target, eye.sets_home, "I am here", &tip) {
        eye.sets_home = !eye.sets_home;
    }
    let painter = ui.painter();
    if eye.sets_home {
        chip(painter, pos2(area.center().x, area.top() + 24.0), "Click on the place where this PC stands", accent());
    }
    // what the colours mean
    let mut x = area.left() + 14.0;
    let y = area.bottom() - 15.0;
    for (color, words) in [(GREEN, "download"), (BLUE, "upload"), (quiet_color(), "open, quiet")] {
        painter.circle_filled(pos2(x, y), 3.4, color);
        let ink = if dark() { Color32::from_rgb(206, 214, 228) } else { Color32::from_rgb(50, 60, 80) };
        x = painter.text(pos2(x + 8.0, y), Align2::LEFT_CENTER, words, FontId::proportional(10.5), ink).right() + 16.0;
    }
}

fn chip(painter: &egui::Painter, middle: Pos2, words: &str, color: Color32) {
    let words = painter.layout_no_wrap(words.to_owned(), FontId::proportional(12.0), Color32::BLACK);
    let rect = Rect::from_center_size(middle, words.size() + vec2(24.0, 12.0));
    painter.rect_filled(rect, 9.0, color);
    painter.galley(rect.center() - words.size() / 2.0, words, Color32::BLACK);
}

/// Without an administrator only the open connections are known.
fn explain(ui: &mut Ui, area: Rect, cx: &TabCtx, state: &mut TabState, measure: impl FnOnce(&mut Ui, &mut TabState)) {
    if !cfg!(windows) || cx.snap.net_ends_available || cx.elevated && cx.want_fps.load(Relaxed) && cx.snap.fps.error.is_none() {
        return;
    }
    let rect = Rect::from_min_max(pos2(area.right() - 318.0_f32.min(area.width() - 60.0), area.top() + 10.0), pos2(area.right() - 10.0, area.top() + 110.0));
    // the box ends where its words end
    let (back, edge) = (ui.painter().add(Shape::Noop), ui.painter().add(Shape::Noop));
    let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(10.0)));
    inside.spacing_mut().item_spacing.y = 6.0;
    inside.label(RichText::new(here!("These are the open connections. How much goes through each of them Windows tells only to an administrator.")).size(10.5).color(MUTED()));
    measure(&mut inside, state);
    let rect = rect.with_max_y(inside.min_rect().bottom() + 10.0);
    ui.painter().set(back, egui::epaint::RectShape::filled(rect, 9.0, CARD().gamma_multiply(0.94)));
    ui.painter().set(edge, egui::epaint::RectShape::stroke(rect, 9.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside));
}

const PLACES: [Column; 3] = [
    words("Place", 0.0, 0, "Where the server stands, as far as it can be known without asking anybody."),
    numbers("Down", 74.0, 0, "What comes from there now."),
    numbers("Up", 74.0, 0, "What goes there now."),
];

/// The same while only the open connections are known.
const PLACES_OPEN: [Column; 2] = [
    words("Place", 0.0, 0, "Where the server stands, as far as it can be known without asking anybody."),
    numbers("Connections", 84.0, 0, "How many connections lead there."),
];

/// All places, the busiest first.
fn places(ui: &mut Ui, cx: &TabCtx, model: &Model, eye: &mut Eye) {
    if model.routes.is_empty() {
        small(ui, "No program is connected to the internet at the moment.");
        return;
    }
    let measured = cx.snap.net_ends_available;
    const HIGH: f32 = 36.0;
    const GRAPHS: f32 = 96.0;
    // when the list leaves room below it, the speeds of all lines stand there
    let room = ui.available_height();
    let list = 26.0 + model.routes.len() as f32 * HIGH;
    let graphs = measured && room.is_finite() && room - list >= GRAPHS;
    let height = if graphs { list } else { room };
    let table = Table { clicks: Clicks::Choose, row: HIGH, rest: 120.0, least: 300.0, ..Table::new("map_places", if measured { &PLACES } else { &PLACES_OPEN }, height) };
    let answer = table.show(ui, model.routes.len(), &mut |line, pen| {
        let route = &model.routes[line];
        pen.about(&route.key, false);
        pen.quiet(!route.busy() && measured);
        let programs = route.programs();
        let names: Vec<&str> = programs.iter().map(|(_, name, ..)| *name).take(6).collect();
        pen.stacked(&route.title, &names.join(", "));
        if measured {
            pen.colored_number(&unless_zero(route.down.floor(), || fmt_net_rate(route.down)), GREEN);
            pen.colored_number(&unless_zero(route.up.floor(), || fmt_net_rate(route.up)), BLUE);
        } else {
            pen.number(&route.peers.len().to_string());
        }
        if pen.near {
            eye.pointed = Some(route.key.clone());
        }
    });
    if let Some(line) = answer.clicked {
        eye.chosen = model.routes.get(line).map(|route| route.key.clone());
    }
    if graphs {
        ui.add_space(4.0);
        section_icon(ui, Icon::Chart, "ALL LINES", Some("2 minutes"));
        speeds(ui, (ui.available_height() - 2.0).clamp(50.0, 220.0), &model.whole);
    }
}

const SERVERS: [Column; 3] = [
    words("Server", 0.0, 0, "The name of the server when it has one, otherwise the company or the address."),
    words("Service", 58.0, 1, "What the port is normally used for."),
    numbers("Data", 66.0, 0, "Sent and received since Pulse began to measure."),
];

/// Everything about one line.
fn details(ui: &mut Ui, cx: &TabCtx, model: &Model, route: &Route, eye: &mut Eye) {
    let measured = cx.snap.net_ends_available;
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ghost_button(ui, Some(Icon::Back), "All places", TEXT()).clicked() {
            eye.chosen = None;
        }
        if let Some(at) = route.at {
            if ghost_button(ui, Some(Icon::Search), "Look closer", TEXT()).on_hover_text("Goes to this place on the map").clicked() {
                (eye.middle, eye.zoom) = (Some(mapart::place(at.0, at.1)), eye.zoom.max(9.0));
            }
        }
    });
    let (title, font) = fit_text(ui.painter(), &route.title, 17.0, 12.0, ui.available_width(), TEXT());
    ui.label(RichText::new(title).font(font).color(TEXT()));
    let owners = route.owners();
    if !owners.is_empty() {
        ui.label(RichText::new(format!("In the network of {}", owners.iter().take(5).copied().collect::<Vec<_>>().join(", "))).size(11.0).color(MUTED()));
    }
    let far = route.at.zip(model.home.as_ref()).map(|(at, home)| kilometres(at, home.at));
    let (ping, caption) = match route.ping {
        Some(ms) => (format!("{ms:.0} ms"), "answers in"),
        None if route.silent => ("silent".to_owned(), "to a ping"),
        None => (crate::table::NOTHING.to_owned(), "answers in"),
    };
    let tiles = vec![
        (ping, caption, TEXT(), "How long a question takes to there and back. Many servers do not answer such questions.".to_owned()),
        (
            far.map_or("near".to_owned(), |km| if km < 50.0 { "near".to_owned() } else { format!("{:.0} km", (km / 10.0).round() * 10.0) }),
            "away",
            TEXT(),
            "Along the surface of the earth; the cable takes a longer way.".to_owned(),
        ),
        (fmt_bytes(route.bytes.received), "received", GREEN, "Since Pulse began to measure.".to_owned()),
        (fmt_bytes(route.bytes.sent), "sent", BLUE, "Since Pulse began to measure.".to_owned()),
    ];
    number_tiles(ui, 68.0, if measured { &tiles } else { &tiles[..2] });
    small(ui, route.how.words());
    let programs = route.programs();
    if let Some(track) = model.tracks.get(&route.key).filter(|_| measured) {
        // the graphs take the height that the lists below them do not need
        let lists = programs.len().min(6) as f32 * 30.0 + Table::natural(route.peers.len(), 12, false) + 76.0;
        let room = ui.available_height();
        speeds(ui, if room.is_finite() { (room - lists).clamp(58.0, 190.0) } else { 58.0 }, track);
    }

    section(ui, "PROGRAMS", Some(&programs.len().to_string()));
    for (pid, name, down, up, _) in programs.iter().take(6) {
        let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
        let response = named(response, name);
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(row, 6.0, HOVER());
        }
        let picture = Rect::from_center_size(pos2(row.left() + 12.0, row.center().y), Vec2::splat(16.0));
        crate::appicon::draw_process(ui, picture, *pid, name, TEXT());
        let mut right = row.right() - 6.0;
        if measured {
            for (bps, sign, color) in [(*up, "\u{25b2}", BLUE), (*down, "\u{25bc}", GREEN)] {
                let ink = if bps < 1.0 { DIM() } else { color };
                right = painter.text(pos2(right, row.center().y), Align2::RIGHT_CENTER, format!("{sign} {}", fmt_net_rate(bps)), FontId::monospace(10.0), ink).left() - 10.0;
            }
        }
        let (words, font) = fit_text(painter, name, 12.0, 9.0, right - row.left() - 28.0, TEXT());
        painter.text(pos2(row.left() + 26.0, row.center().y), Align2::LEFT_CENTER, words, font, TEXT());
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Everything this program does on the network").clicked() {
            crate::tabs::open_network_at(ui, *pid, (*name).to_owned());
        }
    }

    section(ui, "SERVERS", Some(&route.peers.len().to_string()));
    let room = ui.available_height();
    let natural = Table::natural(route.peers.len(), route.peers.len(), false);
    let height = if room.is_finite() { natural.min(room.max(90.0)) } else { natural };
    let table = Table { rest: 110.0, least: 280.0, ..Table::new("map_servers", if measured { &SERVERS } else { &SERVERS[..2] }, height) };
    table.show(ui, route.peers.len(), &mut |line, pen| {
        let peer = &route.peers[line];
        pen.about((peer.pid, peer.end), false);
        pen.quiet(!peer.open && peer.down + peer.up < 1.0);
        pen.tip(|| {
            let mut words = vec![peer.host.clone().unwrap_or_default(), format!("{} port {} {}", peer.end.ip, peer.end.port, if peer.end.tcp { "TCP" } else { "UDP" })];
            words.push(peer.program.clone());
            words.push(if peer.open { "connected" } else { "no open connection" }.to_owned());
            words.retain(|part| !part.is_empty());
            words.join("\n")
        });
        match (&peer.host, peer.owner) {
            (Some(host), _) => pen.host(host, TEXT()),
            (None, Some(owner)) => pen.name(owner, &peer.end.ip.to_string()),
            (None, None) => pen.host(&peer.end.ip.to_string(), TEXT()),
        }
        pen.text(&service_name(peer.end.port, peer.end.tcp).map_or_else(|| peer.end.port.to_string(), str::to_owned));
        if measured {
            pen.number(&unless_zero(peer.bytes.total() as f64, || fmt_bytes(peer.bytes.total())));
        }
    });
}

/// Download and upload of the last two minutes, side by side.
fn speeds(ui: &mut Ui, high: f32, track: &VecDeque<(f32, f32)>) {
    const GAP: f32 = 6.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
    let wide = (area.width() - GAP) / 2.0;
    let (down, up) = track.back().copied().unwrap_or_default();
    for (i, (name, bps, color)) in [("Down", f64::from(down), GREEN), ("Up", f64::from(up), BLUE)].into_iter().enumerate() {
        let rect = Rect::from_min_size(area.min + vec2(i as f32 * (wide + GAP), 0.0), vec2(wide, area.height()));
        let painter = ui.painter();
        painter.rect_filled(rect, 7.0, faint(5));
        let y = rect.top() + 12.0;
        painter.text(pos2(rect.left() + 8.0, y), Align2::LEFT_CENTER, name, FontId::proportional(10.0), MUTED());
        painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, fmt_net_rate(bps), FontId::monospace(11.0), if bps < 1.0 { DIM() } else { TEXT() });
        let values: Vec<f32> = track.iter().map(|(down, up)| if i == 0 { *down } else { *up }).collect();
        let top = values.iter().copied().fold(2e3f32, f32::max) * 1.05;
        let below = Rect::from_min_max(pos2(rect.left() + 4.0, rect.top() + 21.0), pos2(rect.right() - 4.0, rect.bottom() - 2.0));
        sparkline_in(painter, below, &values, top, color, TRACK, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_closer_keeps_the_point_under_the_pointer() {
        let size = [1200.0, 540.0];
        let mut eye = Eye::default();
        let whole = eye.window(size);
        assert!((whole.width - 1200.0).abs() < 1.0, "{whole:?}");
        let berlin = mapart::place(52.5, 13.4);
        let at = whole.pixel(berlin, size);
        eye.closer(6.0, at, size);
        let there = eye.window(size).pixel(berlin, size);
        assert!((there[0] - at[0]).abs() < 1.0 && (there[1] - at[1]).abs() < 1.0, "{at:?} {there:?}");
        // back to the whole world, never beyond it
        eye.closer(0.001, at, size);
        assert_eq!((eye.zoom, eye.middle), (1.0, None));
        // a tall frame is filled as well, first with more ice
        assert!(Eye::default().window([400.0, 900.0]).width > 1500.0);
        let taller = Eye::default().window([1000.0, 540.0]);
        assert!((taller.width - 1000.0).abs() < 1.0, "{taller:?}");
    }

    #[test]
    fn a_narrow_frame_shows_the_part_with_the_lines() {
        let size = [600.0, 600.0];
        let across = |lon: f32| mapart::place(0.0, lon)[0];
        let mut eye = Eye::default();
        // from Karachi to Tokyo, Frankfurt and Virginia
        let ends = [across(139.7), across(8.7), across(-77.5)];
        let home = across(67.0);
        eye.settle(&ends, home, size);
        eye.balance = eye.goal;
        let window = eye.window(size);
        let sees = |x: f32| (0.0..600.0).contains(&window.pixel([x, 0.4], size)[0]);
        assert!(sees(home) && ends.iter().filter(|x| sees(**x)).count() >= 2, "{window:?}");
        // it does not move for nothing, but it does when that shows more
        let before = eye.goal;
        eye.settle(&ends[1..], home, size);
        assert_eq!(eye.goal, before);
        eye.settle(&ends[..2], home, size);
        assert!(eye.goal > before);
        // everything fits into a wide one
        eye.settle(&ends, home, [1200.0, 540.0]);
        assert_eq!(eye.goal, 0.5);
    }

    #[test]
    fn lines_rise_to_the_north() {
        let arc = Arc2::between(pos2(100.0, 200.0), pos2(500.0, 220.0));
        assert!(arc.at(0.5).y < 160.0);
        assert_eq!((arc.at(0.0), arc.at(1.0)), (pos2(100.0, 200.0), pos2(500.0, 220.0)));
        let back = Arc2::between(pos2(500.0, 220.0), pos2(100.0, 200.0));
        assert!((back.at(0.5) - arc.at(0.5)).length() < 0.1);
        assert!(away(&arc.points(), arc.at(0.37)) < 1.0 && away(&arc.points(), pos2(300.0, 400.0)) > 100.0);
    }

    #[test]
    fn traffic_becomes_lines() {
        let book = geo::book();
        let home = Home { at: (24.9, 67.0), name: "Karachi".to_owned() };
        let mut model = Model { book: Some(Arc::clone(&book)), home: Some(home), home_set: Some(String::new()), ..Model::default() };
        let end = |ip: &str| Endpoint { ip: ip.parse().unwrap(), port: 443, tcp: true };
        let seen = |down: f64, up: f64, open: bool, moved: f64| Seen { bytes: NetBytes { sent: up as u64 * 9, received: down as u64 * 9 }, down, up, moved, open };
        model.seen = HashMap::from([
            ((10, end("3.120.0.1")), seen(9e5, 1e3, true, 100.0)),
            ((11, end("18.184.0.1")), seen(1e3, 5e4, true, 100.0)),
            ((10, end("1.1.1.1")), seen(10.0, 5.0, true, 100.0)),
            // long over
            ((12, end("13.76.0.1")), seen(0.0, 0.0, false, 20.0)),
        ]);
        let set = UserSettings { ping_enabled: false, ..UserSettings::default() };
        let snap = Snapshot { t_unix: 101.0, ..Snapshot::default() };
        model.group(&book, &snap, &set);
        let titles: Vec<&str> = model.routes.iter().map(|route| route.title.as_str()).collect();
        assert_eq!(titles, ["Frankfurt, Germany", "Cloudflare, near you"]);
        let first = &model.routes[0];
        assert_eq!((first.peers.len(), first.programs().len(), first.busy()), (2, 2, true));
        assert!(first.down > 9e5 && first.up > 5e4 && first.color() == GREEN);
        assert_eq!(model.sentence(), "1 place in 1 country, 1 network near you");
        // three milliseconds are not enough for the way to Frankfurt
        for ip in ["3.120.0.1", "18.184.0.1"] {
            model.pings.answers.lock().unwrap().insert(ip.parse().unwrap(), Echo { ms: Some(3.0), at: Instant::now(), waits: false, silent: 0 });
        }
        model.group(&book, &snap, &set);
        assert!(model.routes.iter().all(|route| route.at.is_none()));
        assert_eq!(model.routes[0].how, How::TooQuick);
    }
}
