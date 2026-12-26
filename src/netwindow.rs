//! The network details, above the page or in a window of their own: speeds over time, how fast the
//! internet answers, the world map, the programs behind the traffic, every open connection, the devices,
//! the adapters, and the programs that are kept off the internet.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use egui::{pos2, vec2, Align, Color32, Id, Layout, Rect, RichText, Sense, Ui};

use crate::blocklist::Blocker;
use crate::chart::{self, ChartStyle};
use crate::dashboard::panel;
use crate::history::{self, Point};
use crate::icons::Icon;
use crate::netapps::Lists;
use crate::plot::{Across, Line, Plot};
use crate::snapshot::{AdapterInfo, Snapshot, WifiInfo};
use crate::sources::net::{is_local, worth_listing};
use crate::sources::ping::ProbeStats;
use crate::sources::{firewall, win};
use crate::table::{words, Column, Table, NOTHING};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_history::stretches;
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::widgets::*;
use crate::{tabs_devices, worldmap};

const RANGES: [(&str, f64); 5] = [("5 min", 300.0), ("15 min", 900.0), ("1 h", 3600.0), ("6 h", 21_600.0), ("24 h", 86_400.0)];
const GAP: f32 = 10.0;
/// From this width on two columns stand side by side.
const WIDE: f32 = 860.0;
/// Points of the graph of an adapter: two minutes.
const POINTS: usize = 120;
/// Seconds a message about a saved file stays.
const SAID_S: f64 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Traffic,
    Map,
    Apps,
    Connections,
    Devices,
    Adapters,
    Blocked,
}

const PAGES: [(Page, Icon, &str, &str); 7] = [
    (Page::Traffic, Icon::Chart, "Traffic", "Speeds over time, how fast the internet answers, and who uses it."),
    (Page::Map, Icon::Globe, "Map", "Where in the world the data goes and comes from."),
    (Page::Apps, Icon::List, "Apps", "Every program that uses the network: how much, how often and with whom."),
    (Page::Connections, Icon::Net, "Connections", "Every open connection with its program, the other computer and its state."),
    (Page::Devices, Icon::Phone, "Devices", "Everybody else in this network, with name and maker, and a message when somebody new joins."),
    (Page::Adapters, Icon::Chip, "Adapters", "Wi-Fi, cable and virtual adapters with their addresses."),
    (Page::Blocked, Icon::Block, "Blocked", "Programs that may not use the internet."),
];

pub struct View {
    page: Page,
    range: usize,
    curves: Curves,
    /// Receive and send rates of every connected adapter, one per second.
    tracks: HashMap<String, VecDeque<(f64, f64, f64)>>,
    tracked: f64,
    said: Option<(bool, String, f64)>,
    people: Lists,
    eye: worldmap::Eye,
    devices: tabs_devices::View,
}

impl Default for View {
    fn default() -> Self {
        Self {
            page: Page::Traffic,
            range: 1,
            curves: Curves::default(),
            tracks: HashMap::new(),
            tracked: 0.0,
            said: None,
            people: Lists::default(),
            eye: Default::default(),
            devices: Default::default(),
        }
    }
}

impl View {
    /// Opens the page with this name.
    pub fn open_page(&mut self, name: &str) {
        if let Some((page, ..)) = PAGES.iter().find(|(_, _, title, _)| title.eq_ignore_ascii_case(name)) {
            self.page = *page;
        }
    }

    /// The picture of the map is not needed while nobody looks at it.
    pub fn forget_map(&mut self) {
        self.eye.rest();
    }

    /// Notes the speed of every adapter once per second while the window is open.
    fn track(&mut self, snap: &Snapshot) {
        let pause = snap.t_unix - self.tracked;
        if pause.abs() < 0.95 {
            return;
        }
        if pause > 10.0 {
            self.tracks.clear();
        }
        self.tracked = snap.t_unix;
        self.tracks.retain(|name, _| snap.nets.iter().any(|n| n.name == *name));
        for n in &snap.nets {
            let track = self.tracks.entry(n.name.clone()).or_default();
            if track.len() == POINTS {
                track.pop_front();
            }
            track.push_back((snap.t_unix, n.rx_bps.unwrap_or(0.0), n.tx_bps.unwrap_or(0.0)));
        }
    }
}

pub fn show(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut view = std::mem::take(&mut state.network);
    let mut blocker = std::mem::take(&mut state.blocker);
    let now = cx.snap.t_unix;
    view.track(cx.snap);
    view.people.follow(ui.ctx(), cx, view.page == Page::Connections);
    if view.people.take_wanted(ui.ctx(), cx.snap) {
        view.page = Page::Apps;
    }
    if worldmap::take_wanted(ui.ctx(), &mut view.eye) {
        view.page = Page::Map;
    }
    if let Some(page) = tabs::take_network_page(ui.ctx()) {
        view.open_page(page);
    }
    if view.page == Page::Devices {
        view.devices.follow(cx);
    }

    let room = ui.available_height();
    egui::ScrollArea::vertical().id_salt("network_window").auto_shrink([false, false]).show(ui, |ui| {
        let top = ui.cursor().top();
        card(ui, |ui| hero(ui, cx, state, &mut view, &blocker));
        if view.page != Page::Blocked && !view.people.popup_open() && blocker.speaks(now) {
            blocker.message(ui, now);
        }
        ui.add_space(GAP);
        let room = room - (ui.cursor().top() - top) - 1.0;
        match view.page {
            Page::Traffic => traffic(ui, cx, state, &mut view, room),
            Page::Map => {
                let area = area(ui, room.max(420.0));
                worldmap::page(ui, cx, state, &mut view.eye, area, |ui, state| measure_button(ui, cx, state, "map"));
            }
            Page::Apps => apps(ui, cx, state, &mut view, &mut blocker, room),
            Page::Connections => {
                let area = area(ui, room.max(320.0));
                panel(ui, area, "OPEN CONNECTIONS", Some("read every 2 s"), |ui| view.people.connections(ui, cx));
            }
            Page::Devices => tabs_devices::page(ui, cx, &mut view.devices, room),
            Page::Adapters => adapters(ui, cx, &view, room),
            Page::Blocked => {
                let area = area(ui, room.max(320.0));
                panel(ui, area, "PROGRAMS WITHOUT INTERNET", None, |ui| blocker.list(ui, now));
            }
        }
    });
    view.people.show_popup(ui.ctx(), cx, state, &mut blocker);
    state.network = view;
    state.blocker = blocker;
}

fn area(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height.floor()), Sense::hover()).0
}

/// Cuts a rectangle into rows (`down`) or columns with these shares.
fn split<const N: usize>(area: Rect, down: bool, shares: [f32; N]) -> [Rect; N] {
    let length = if down { area.height() } else { area.width() };
    let room = length - GAP * (N as f32 - 1.0);
    let whole: f32 = shares.iter().sum();
    let mut from = if down { area.top() } else { area.left() };
    shares.map(|share| {
        let to = from + room * share / whole;
        let part = if down {
            Rect::from_min_max(pos2(area.left(), from.round()), pos2(area.right(), to.round()))
        } else {
            Rect::from_min_max(pos2(from.round(), area.top()), pos2(to.round(), area.bottom()))
        };
        from = to + GAP;
        part
    })
}

// ---- the band at the top ------------------------------------------------------------------

/// The probe that asks a computer on the internet.
fn internet(snap: &Snapshot) -> Option<&ProbeStats> {
    snap.net_quality.iter().find(|q| q.label == "internet").or(snap.net_quality.first())
}

/// How good the connection is, from the answers of the last seconds and minutes.
fn verdict(cx: &TabCtx) -> (&'static str, Color32, bool) {
    if !cx.settings.ping_enabled {
        return ("answer times not measured", DIM(), false);
    }
    let Some(q) = internet(cx.snap) else {
        return ("measuring", MUTED(), true);
    };
    let (ping, jitter) = (q.avg_ms.unwrap_or(0.0), q.jitter_ms.unwrap_or(0.0));
    let loss = q.steady_loss_pct();
    if q.error.is_some() {
        ("no answer", RED, false)
    } else if q.sent < 5 && q.last_ms.is_none() {
        ("measuring", MUTED(), true)
    } else if q.silent_for() >= 4 {
        ("no internet", RED, false)
    } else if loss >= 10.0 {
        ("loses packets", RED, true)
    } else if loss >= 2.0 {
        ("loses packets", AMBER, true)
    } else if ping > 150.0 {
        ("slow answers", AMBER, true)
    } else if jitter > 30.0 {
        ("unsteady", AMBER, true)
    } else {
        ("good connection", GREEN, true)
    }
}

/// "1 Gb/s" from bits per second; nothing when Windows does not say.
fn link_speed(bits_per_s: u64) -> Option<String> {
    (bits_per_s > 0).then(|| fmt_link(bits_per_s as f64 / 8.0))
}

fn wifi_of<'a>(snap: &'a Snapshot, adapter: &AdapterInfo) -> Option<&'a WifiInfo> {
    snap.wifi.as_ref().filter(|w| w.interface == adapter.description)
}

/// How the PC is connected, who is busy, and what cannot be told.
fn sentence(cx: &TabCtx, people: &Lists, blocked: usize) -> String {
    let snap = cx.snap;
    let mut text = match snap.adapters.iter().find(|a| a.up && !a.gateways.is_empty()) {
        Some(a) => {
            let link = link_speed(a.rx_speed_bps).map_or(String::new(), |speed| format!(", link {speed}"));
            match wifi_of(snap, a) {
                Some(w) => format!("On Wi-Fi “{}”{link}.", w.ssid.trim()),
                None => format!("On {}{link}.", a.name),
            }
        }
        None if snap.adapters.is_empty() => String::new(),
        None => "Not connected to any network.".to_owned(),
    };
    let mut add = |words: String| {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&words);
    };
    if snap.net_apps_available {
        if let Some((name, rate, loads)) = people.busiest() {
            add(format!("{name} is {} {}.", if loads { "downloading" } else { "uploading" }, fmt_net_rate(rate)));
        }
        if let Some((name, seconds)) = people.nonstop() {
            add(format!("{name} has been sending without a pause for {}.", fmt_duration(seconds as f64)));
        }
    } else {
        add(crate::words::TRAFFIC_UNKNOWN.to_owned());
    }
    match blocked {
        0 => {}
        1 => add("One program is blocked.".to_owned()),
        n => add(format!("{n} programs are blocked.")),
    }
    text
}

fn numbers(cx: &TabCtx) -> [(String, &'static str, Color32, String); 6] {
    let snap = cx.snap;
    let down: f64 = snap.nets.iter().filter_map(|n| n.rx_bps).sum();
    let up: f64 = snap.nets.iter().filter_map(|n| n.tx_bps).sum();
    let probe = internet(snap).filter(|q| cx.settings.ping_enabled && q.sent > 0);
    let open = snap.connections.iter().filter(|c| c.established);
    let outside = open.clone().filter(|c| c.remote.is_some_and(|ip| !is_local(&ip))).count();
    let open = open.count();
    let waiting = snap.connections.iter().filter(|c| c.tcp && c.state == "listening").count();
    let loss_color = |loss: f32| if loss >= 10.0 { RED } else if loss >= 2.0 { AMBER } else { GREEN };
    let jitter = probe.and_then(|q| q.jitter_ms);
    let target = probe.map_or("", |q| &q.target);
    let router = snap.net_quality.iter().find(|q| q.label == "gateway" && cx.settings.ping_enabled).and_then(|q| q.avg_ms);
    [
        (fmt_net_rate(down), "download", GREEN, "What all adapters receive together.".to_owned()),
        (fmt_net_rate(up), "upload", BLUE, "What all adapters send together.".to_owned()),
        (
            probe.map_or_else(dash, |q| format!("{:.0} %", q.loss_pct)),
            "packets lost",
            probe.map_or(DIM(), |q| loss_color(q.loss_pct)),
            format!("How many of the last 30 questions to {target} stayed without an answer."),
        ),
        (
            jitter.map_or_else(dash, |ms| format!("{ms:.1} ms")),
            "jitter",
            jitter.map_or(DIM(), |ms| if ms > 30.0 { AMBER } else { TEAL }),
            "How much the answer times change from one to the next. Calls and games suffer above 30 ms.".to_owned(),
        ),
        (
            router.map_or_else(dash, |ms| if ms < 1.0 { "< 1 ms".to_owned() } else { format!("{ms:.0} ms") }),
            "to the router",
            router.map_or(DIM(), |ms| if ms > 30.0 { AMBER } else { GREEN }),
            "How fast your own router answers. When this is slow too, the trouble is inside your home, not with the provider.".to_owned(),
        ),
        (
            open.to_string(),
            "connections",
            PURPLE,
            format!("{outside} lead to the internet, {} stay in this PC and your own network. {waiting} ports wait for others to connect.", open - outside),
        ),
    ]
}

fn hero(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, blocker: &Blocker) {
    let now = cx.snap.t_unix;
    let (word, color, alive) = verdict(cx);
    let blocked = if firewall::AVAILABLE { blocker.count(ui.ctx(), now) } else { 0 };
    let tiles = numbers(cx);
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let probe = internet(cx.snap).filter(|_| cx.settings.ping_enabled);
            let share = probe.and_then(|q| q.avg_ms).map_or(0.0, |ms| (1.0 - ms / 200.0).clamp(0.03, 1.0));
            let share = tabs::anim(ui, Id::new("network_ring"), share);
            let value = probe.and_then(|q| q.last_ms).map_or_else(dash, |ms| format!("{ms:.0} ms"));
            progress_ring(ui, 84.0, share, color, &value, "ping");
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let words = |ui: &mut Ui, people: &Lists| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Network").size(18.0).strong().color(TEXT()));
                    status_pill(ui, word, color, alive);
                });
                ui.add(egui::Label::new(RichText::new(sentence(cx, people, blocked)).size(11.5).color(MUTED())).wrap());
            };
            // two rows of three numbers beside the words, when those keep enough room
            const BETWEEN: f32 = 14.0;
            let room = ui.available_width();
            let tile = ((room - 450.0 - BETWEEN - 16.0) / 3.0).min(132.0);
            if tile >= 96.0 {
                let grid = 3.0 * tile + 16.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = BETWEEN;
                    ui.allocate_ui_with_layout(vec2(room - grid - BETWEEN, 104.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(room - grid - BETWEEN);
                        words(ui, &view.people);
                        // the pages stand at the lower edge of the numbers, next to their own tools
                        ui.add_space((ui.available_height() - 30.0).max(0.0));
                        pages(ui, view, blocked);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(grid);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        number_tiles(ui, 90.0, &tiles);
                    });
                });
            } else {
                words(ui, &view.people);
                number_tiles(ui, 84.0, &tiles);
                pages(ui, view, blocked);
            }
            tools(ui, cx, state, view);
        });
    });
}

fn pages(ui: &mut Ui, view: &mut View, blocked: usize) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (page, icon, name, tip) in PAGES {
            if page == Page::Blocked && !firewall::AVAILABLE {
                continue;
            }
            let name = match page {
                Page::Blocked if blocked > 0 => format!("{name}  {blocked}"),
                Page::Devices => format!("{name}{}", tabs_devices::count()),
                _ => name.to_owned(),
            };
            if pill_button(ui, Some(icon), &name, view.page == page, accent()).on_hover_text(tip).clicked() {
                view.page = page;
                view.people.changed();
            }
        }
    });
}

/// What can be chosen on the page that is shown.
fn tools(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    if matches!(view.page, Page::Map | Page::Adapters | Page::Blocked) {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        match view.page {
            Page::Traffic => {
                for (i, (name, _)) in RANGES.iter().enumerate() {
                    if pill_button(ui, None, name, view.range == i, accent()).clicked() {
                        view.range = i;
                    }
                }
            }
            Page::Apps => view.people.picks(ui),
            Page::Devices => {
                tabs_devices::tools(ui, &mut view.devices);
                return;
            }
            _ => view.people.sides(ui),
        }
        if view.page != Page::Traffic {
            if search_field(ui, &mut view.people.search, "program, address or port", 190.0).changed() {
                view.people.changed();
            }
            save_button(ui, cx, view);
        }
        if view.page != Page::Connections && !cx.snap.net_ends_available {
            measure_button(ui, cx, state, if view.page == Page::Apps { "apps" } else { "traffic" });
        }
    });
}

/// Saves the programs, their other ends and the connections as a table.
fn save_button(ui: &mut Ui, cx: &TabCtx, view: &mut View) {
    let now = cx.snap.t_unix;
    let tip = "Programs, where they send to, and every connection, as a table for Excel. The folder opens afterwards.";
    if ghost_button(ui, Some(Icon::Doc), "Save as CSV", TEXT()).on_hover_text(tip).clicked() {
        view.said = Some(match crate::report::network_csv(cx.snap, cx.utc_offset) {
            Ok(path) => {
                win::show_in_folder(&path);
                (true, format!("Saved as {}", path.file_name().unwrap_or_default().to_string_lossy()), now)
            }
            Err(error) => (false, format!("Not saved: {error}"), now),
        });
    }
    if let Some((worked, words, _)) = view.said.as_ref().filter(|(_, _, since)| now - since < SAID_S) {
        ui.label(RichText::new(words).size(10.5).color(if *worked { GREEN } else { RED }));
    }
}

/// Switches the measurement per program on, which needs an administrator; Pulse then opens on `page` again.
fn measure_button(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &str) {
    if !crate::sources::etw::AVAILABLE {
        return;
    }
    let fps = &cx.snap.fps;
    if cx.elevated && cx.want_fps.load(Relaxed) {
        let words = match fps.error {
            Some(code) => crate::words::here(format!("Windows refused the measurement per program (error {code}).")),
            None => "The measurement per program starts …".to_owned(),
        };
        ui.label(RichText::new(words).size(10.5).color(MUTED()));
        return;
    }
    let (icon, words) = if cx.elevated { (Icon::Play, "Measure each program") } else { (Icon::Shield, here!("Restart as administrator")) };
    // most of it works without; then the button only offers the rest
    let clicked = if cx.snap.net_apps_available {
        let tip = here!("Then Pulse can also tell how much goes to which address, and what the services of Windows move.");
        ghost_button(ui, Some(icon), words, TEXT()).on_hover_text(tip).clicked()
    } else {
        let tip = "Then Pulse can tell how much every program sends and receives, how often and where to.";
        action_button(ui, Some(icon), words, accent(), true).on_hover_text(tip).clicked()
    };
    if clicked {
        if cx.elevated {
            cx.want_fps.store(true, Relaxed);
        } else {
            tabs::relaunch(ui.ctx(), state, cx.args, Tab::Network, &["--fps", "--network", "--section", page]);
        }
    }
    if state.relaunch_failed {
        ui.label(RichText::new(here!("The Windows question was answered with No.")).size(10.5).color(RED));
    }
}

// ---- traffic ----------------------------------------------------------------------------------

/// Speed over time with its highest value and the amount.
#[derive(Default)]
struct Curve {
    points: Vec<Point>,
    /// Bytes per second.
    most: f64,
    bytes: u64,
}

impl Curve {
    /// `points` are in Mb/s, each standing for `slot` seconds.
    fn new(mut points: Vec<Point>, slot: f64, bits: bool) -> Self {
        const BYTES: f64 = 1e6 / 8.0;
        let most = points.iter().map(|p| p.max).filter(|v| v.is_finite()).fold(0.0f32, f32::max) as f64 * BYTES;
        let bytes = (stretches(&points, slot).map(|(seconds, p)| p.avg as f64 * seconds).sum::<f64>() * BYTES) as u64;
        if !bits {
            let factor = (BYTES / (1024.0 * 1024.0)) as f32;
            for p in &mut points {
                (p.min, p.avg, p.max) = (p.min * factor, p.avg * factor, p.max * factor);
            }
        }
        Self { points, most, bytes }
    }

    fn note(&self, now: f64) -> String {
        format!("now {}  ·  most {}  ·  {}", fmt_net_rate(now), fmt_net_rate(self.most), fmt_bytes(self.bytes))
    }

    fn draw(&self, ui: &mut Ui, cx: &TabCtx, name: &str, color: Color32, until: f64, range: f64) {
        let unit = if bits_per_second() { " Mb/s" } else { " MB/s" };
        let height = fill_height(ui, 120.0, 1000.0);
        let style = ChartStyle { color, unit, height, decimals: 2, band: true, ..Default::default() };
        chart::time_chart(ui, Id::new(("network_curve", name)), &self.points, range, until, cx.utc_offset, &style);
    }
}

#[derive(Default)]
struct Curves {
    range: f64,
    bits: bool,
    read_at: f64,
    down: Curve,
    up: Curve,
    /// Packets per second and open connections.
    flow: Vec<Line>,
}

impl Curves {
    fn follow(&mut self, cx: &TabCtx, range: f64) {
        let now = cx.snap.t_unix;
        let every = if range <= 3600.0 { 0.95 } else { 5.0 };
        let bits = bits_per_second();
        if self.range == range && self.bits == bits && (now - self.read_at).abs() < every {
            return;
        }
        (self.range, self.bits, self.read_at) = (range, bits, now);
        if let Ok(shared) = cx.shared.lock() {
            let history = &shared.history;
            let level = history.level_for_range(range);
            let slot = history.slot_seconds(level) as f64;
            let read = |key: &str| history::metric_index(key).map(|i| history.series(i, level, now - range, now)).unwrap_or_default();
            self.down = Curve::new(read("net.rx"), slot, bits);
            self.up = Curve::new(read("net.tx"), slot, bits);
            let line = |key: &str, name: &str, color: Color32, unit: &'static str| {
                let points = chart::averages(&read(key));
                let most = points.iter().map(|p| p.1).filter(|v| v.is_finite()).fold(0.0, f64::max);
                Line::new(name, color, points, unit).decimals(0).own_top(most.max(4.0) * 1.12)
            };
            self.flow = vec![line("net.packets", "Packets", CYAN, "/s").area(), line("net.tcp", "Open TCP connections", PURPLE, "")];
        }
    }
}

/// How long the internet and the router took to answer, and where they did not.
struct Answers {
    lines: Vec<Line>,
    lost: Vec<(f64, Color32, String)>,
}

impl Answers {
    fn read(snap: &Snapshot) -> Self {
        let (mut lines, mut gaps) = (Vec::new(), Vec::new());
        for q in snap.net_quality.iter().filter(|q| q.long.len() > 1) {
            let (name, color) = if q.label == "gateway" { ("Router", TEAL) } else { ("Internet", AMBER) };
            let first = snap.t_unix - (q.long.len() - 1) as f64;
            let points = q.long.iter().enumerate().map(|(i, ms)| (first + i as f64, *ms as f64)).collect();
            lines.push(Line::new(name, color, points, "ms").decimals(0));
            gaps.extend(lost(&q.long, first, name));
        }
        // the latest ones, when a line is bad enough to have more than fit
        let extra = gaps.len().saturating_sub(60);
        gaps.drain(..extra);
        Self { lines, lost: gaps }
    }
}

/// The answers of the last quarter of an hour as a graph that fills the rest of the card.
pub fn answer_times(ui: &mut Ui, cx: &TabCtx) {
    let answers = kept(ui, "answer_times", 0.95, || Arc::new(Answers::read(cx.snap)));
    if answers.lines.is_empty() {
        return;
    }
    ui.add_space(2.0);
    let plot = Plot {
        across: Across::Time { utc_offset: cx.utc_offset },
        height: fill_height(ui, 130.0, 1000.0),
        marks: answers.lost.clone(),
        ..Plot::default()
    };
    plot.show(ui, Id::new("answer_times"), &answers.lines);
}

/// Every stretch without an answer, for a mark in the graph.
fn lost(answers: &[f32], first: f64, name: &str) -> Vec<(f64, Color32, String)> {
    let mut marks = Vec::new();
    let mut at = 0;
    while at < answers.len() {
        let gap = answers[at..].iter().take_while(|ms| ms.is_nan()).count();
        if gap > 0 {
            let words = if gap == 1 { "one packet lost".to_owned() } else { format!("no answer for {}", fmt_duration(gap as f64)) };
            marks.push((first + at as f64, RED, format!("{name}: {words}")));
        }
        at += gap.max(1);
    }
    marks
}

fn traffic(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, room: f32) {
    let width = ui.available_width();
    let (name, range) = RANGES[view.range.min(RANGES.len() - 1)];
    view.curves.follow(cx, range);
    let [down, up, flow, answers, programs] = if width >= WIDE {
        let [left, right] = split(area(ui, room.max(400.0)), false, [0.58, 0.42]);
        let [down, up, flow] = split(left, true, [1.0; 3]);
        let [answers, programs] = split(right, true, [0.54, 0.46]);
        [down, up, flow, answers, programs]
    } else if width >= 560.0 {
        let [top, middle, bottom] = split(area(ui, room.max(560.0)), true, [0.28, 0.36, 0.36]);
        let [down, up] = split(top, false, [1.0; 2]);
        let [flow, programs] = split(bottom, false, [1.0; 2]);
        [down, up, flow, middle, programs]
    } else {
        let [down, up, answers, programs, flow] = split(area(ui, room.max(900.0)), true, [0.15, 0.15, 0.28, 0.25, 0.17]);
        [down, up, flow, answers, programs]
    };

    let snap = cx.snap;
    let sum = |of: &dyn Fn(&crate::snapshot::NetSample) -> Option<f64>| snap.nets.iter().filter_map(of).sum::<f64>();
    let curves = &view.curves;
    let until = curves.read_at;
    panel(ui, down, "DOWNLOAD", Some(&curves.down.note(sum(&|n| n.rx_bps))), |ui| curves.down.draw(ui, cx, "down", GREEN, until, range));
    panel(ui, up, "UPLOAD", Some(&curves.up.note(sum(&|n| n.tx_bps))), |ui| curves.up.draw(ui, cx, "up", BLUE, until, range));

    let twice = match (snap.system.tcp_retransmits_ps, snap.system.tcp_segments_ps) {
        (Some(again), Some(all)) if all > 0.0 => format!("{:.1} % had to be sent twice", (again / all * 100.0).min(100.0)),
        _ => format!("last {name}"),
    };
    panel(ui, flow, "PACKETS AND CONNECTIONS", Some(&twice), |ui| {
        let height = fill_height(ui, 120.0, 1000.0);
        let plot = Plot { across: Across::Time { utc_offset: cx.utc_offset }, height, x_range: Some((until - range, until)), ..Plot::default() };
        plot.show(ui, Id::new("network_packets"), &curves.flow);
    });

    panel(ui, answers, "ANSWER TIMES", Some("one question per second"), |ui| {
        if !cx.settings.ping_enabled {
            nothing_to_show(ui, Icon::Clock, "Not measured", "The ping is switched off in the settings, section Readings.");
            return;
        }
        tabs::link_quality(ui, cx, false);
        answer_times(ui, cx);
    });

    if snap.net_apps_available {
        panel(ui, programs, "BUSIEST PROGRAMS", Some("click one for its details"), |ui| {
            // the three busiest each way, and under them everybody
            let all = !(ui.available_height() < 180.0);
            let rows = if all { 3 } else { ((ui.available_height() - 16.0) / 20.0).floor().max(1.0) as usize };
            if let Some((pid, name)) = tabs::top_net_apps(ui, cx, rows, false) {
                view.people.open(ui.ctx(), pid, &name, snap);
            }
            if all {
                ui.add_space(4.0);
                view.people.programs(ui, cx, state, false);
            }
        });
    } else {
        panel(ui, programs, "PROGRAMS ONLINE", Some("by open connections"), |ui| view.people.programs(ui, cx, state, false));
    }
}

// ---- programs ---------------------------------------------------------------------------------

fn apps(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, blocker: &mut Blocker, room: f32) {
    let area = area(ui, room.max(340.0));
    let beside = area.width() >= WIDE;
    let side = (area.width() * 0.34).clamp(320.0, 440.0);
    let left = if beside { Rect::from_min_max(area.min, pos2(area.right() - side - GAP, area.bottom())) } else { area };
    let note = if cx.snap.net_apps_available { "measured since Pulse started" } else { "by open connections" };
    panel(ui, left, "PROGRAMS", Some(note), |ui| view.people.programs(ui, cx, state, beside));
    if beside {
        view.people.choose_first(cx.snap);
        let right = Rect::from_min_max(pos2(area.right() - side, area.top()), area.max);
        let above = view.people.popup_open();
        panel(ui, right, "DETAILS", None, |ui| {
            if !above {
                view.people.details(ui, cx, state, blocker);
            }
        });
    }
}

// ---- adapters ---------------------------------------------------------------------------------

const OTHERS: [Column; 5] = [
    words("Adapter", 0.0, 0, ""),
    words("Kind", 84.0, 3, ""),
    words("State", 104.0, 0, ""),
    words("Address", 150.0, 1, "The address of this PC on that network."),
    words("Hardware address", 130.0, 2, "The number of the adapter itself (MAC)."),
];

fn adapters(ui: &mut Ui, cx: &TabCtx, view: &View, room: f32) {
    let snap = cx.snap;
    // the ones with traffic of their own get a card; switches inside the PC go to the list below
    let connected = |a: &AdapterInfo| a.up && worth_listing(a);
    let measured = |a: &AdapterInfo| snap.nets.iter().any(|n| n.name == a.description);
    let any = snap.adapters.iter().any(|a| connected(a) && measured(a));
    let (live, others): (Vec<&AdapterInfo>, Vec<&AdapterInfo>) =
        snap.adapters.iter().filter(|a| a.kind != "loopback").partition(|a| connected(a) && (measured(a) || !any));
    if snap.adapters.is_empty() {
        let area = area(ui, room.max(200.0));
        panel(ui, area, "ADAPTERS", None, |ui| nothing_to_show(ui, Icon::Net, "One moment", here!("Windows is asked for the adapters every ten seconds.")));
        return;
    }
    let width = ui.available_width();
    let columns = ((width + GAP) / (340.0 + GAP)).floor().clamp(1.0, 3.0) as usize;
    let columns = columns.min(live.len().max(1));
    let rows = live.len().div_ceil(columns);
    let below = if others.is_empty() { 0.0 } else { Table::natural(others.len(), if live.is_empty() { 30 } else { 5 }, false) + 42.0 };
    let gaps = GAP * (rows + usize::from(below > 0.0)).saturating_sub(1) as f32;
    let least = 262.0 * rows as f32 + below + gaps;
    let area = area(ui, room.max(least));
    let height = (area.height() - below - gaps) / rows.max(1) as f32;
    let column_w = (width - GAP * (columns as f32 - 1.0)) / columns as f32;
    for (i, a) in live.iter().enumerate() {
        let (row, column) = (i / columns, i % columns);
        // the last row shares its width among fewer
        let in_row = if row + 1 == rows { live.len() - row * columns } else { columns };
        let w = if in_row < columns { (width - GAP * (in_row as f32 - 1.0)) / in_row as f32 } else { column_w };
        let at = area.min + vec2(column as f32 * (w + GAP), row as f32 * (height + GAP));
        let speed = link_speed(a.rx_speed_bps).map(|speed| format!("link {speed}"));
        panel(ui, Rect::from_min_size(at, vec2(w, height)), &a.name.to_uppercase(), speed.as_deref(), |ui| adapter(ui, cx, a, view));
    }
    if !others.is_empty() {
        let top = if live.is_empty() { area.top() } else { area.bottom() - below };
        let place = Rect::from_min_max(pos2(area.left(), top), area.max);
        panel(ui, place, "OTHER ADAPTERS", Some("virtual or without a connection"), |ui| {
            let table = Table { rest: 160.0, least: 330.0, ..Table::new("other_adapters", &OTHERS, ui.available_height().min(4000.0)) };
            table.show(ui, others.len(), &mut |line, pen| {
                let a = others[line];
                pen.about(&a.description, false);
                pen.tip(|| a.description.clone());
                pen.name(&a.name, &a.description);
                pen.text(&a.kind);
                let (state, color) = if a.up { ("connected", GREEN) } else { ("not connected", DIM()) };
                pen.colored(state, color);
                let address = addresses(&a.addresses);
                pen.text(if address.is_empty() || !a.up { NOTHING } else { &address });
                pen.text(if a.mac.is_empty() { NOTHING } else { &a.mac });
            });
        });
    }
}

/// Addresses that lead somewhere; link-local ones only when there is nothing else.
fn addresses(all: &[IpAddr]) -> String {
    let near = |ip: &IpAddr| match ip {
        IpAddr::V6(v6) => matches!(v6.segments()[0] & 0xffc0, 0xfe80 | 0xfec0),
        IpAddr::V4(v4) => v4.is_link_local(),
    };
    let join = |ips: Vec<&IpAddr>| ips.iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join(", ");
    let far: Vec<&IpAddr> = all.iter().filter(|ip| !near(ip)).collect();
    join(if far.is_empty() { all.iter().collect() } else { far })
}

fn adapter(ui: &mut Ui, cx: &TabCtx, a: &AdapterInfo, view: &View) {
    let snap = cx.snap;
    let wifi = wifi_of(snap, a);
    let given = if a.dhcp { ("address from the router", MUTED(), "The router hands out the address (DHCP).") } else { ("fixed address", MUTED(), "The address was typed in by hand (no DHCP).") };
    tag_row_tips(ui, &[("connected", GREEN, ""), (&a.kind, CYAN, &a.description), given]);
    if let Some(w) = wifi {
        let color = if w.signal_pct >= 60 { GREEN } else if w.signal_pct >= 35 { AMBER } else { RED };
        hbar(ui, &format!("Signal of {}", w.ssid.trim()), &format!("{} %", w.signal_pct), Some(w.signal_pct as f32 / 100.0), color);
    }
    let sample = snap.nets.iter().find(|n| n.name == a.description);
    if let Some(n) = sample {
        let share = |rate: f64, link: u64| (link > 0).then(|| (rate * 8.0 / link as f64) as f32);
        let (down, up) = (n.rx_bps.unwrap_or(0.0), n.tx_bps.unwrap_or(0.0));
        hbar(ui, "Receives", &fmt_net_rate(down), share(down, a.rx_speed_bps), GREEN);
        hbar(ui, "Sends", &fmt_net_rate(up), share(up, a.tx_speed_bps), BLUE);
    }

    let or_none = |text: String| if text.is_empty() { "none".to_owned() } else { text };
    let mut facts: Vec<(&'static str, String)> = vec![
        ("Address", or_none(addresses(&a.addresses))),
        ("Router", or_none(addresses(&a.gateways))),
        ("Name server", or_none(addresses(&a.dns_servers))),
        ("Hardware", or_none(a.mac.clone())),
    ];
    if let Some(w) = wifi {
        facts.push(("Standard", w.phy.clone()));
        facts.push(("Security", w.security.clone()));
        facts.push(("Rates", format!("{:.0} down, {:.0} up Mb/s", w.rx_rate_mbps, w.tx_rate_mbps)));
        facts.push(("Access point", w.bssid.clone()));
    } else if let Some(speed) = link_speed(a.tx_speed_bps) {
        facts.push(("Link", speed));
    }
    if let Some(n) = sample {
        let per_s = |v: Option<f32>| v.map_or_else(dash, |v| if v > 0.0 { format!("{v:.1} per second") } else { "none".to_owned() });
        facts.push(("Errors", per_s(n.errors_rx)));
        facts.push(("Dropped", per_s(n.discards_rx)));
    }
    let columns = if ui.available_width() >= 400.0 { 2 } else { 1 };
    fact_rows(ui, &facts, columns, 78.0);

    // what is left of the card shows the last two minutes
    let track = view.tracks.get(&a.description).filter(|t| t.len() > 2);
    let height = fill_height(ui, 90.0, 1000.0);
    if let Some(track) = track.filter(|_| height >= 64.0) {
        let (unit, factor) = if bits_per_second() { ("Mb/s", 8.0 / 1e6) } else { ("MB/s", 1.0 / (1024.0 * 1024.0)) };
        let line = |name: &str, color: Color32, of: fn(&(f64, f64, f64)) -> f64| {
            Line::new(name, color, track.iter().map(|p| (p.0, of(p) * factor)).collect(), unit).decimals(2)
        };
        let most = track.iter().map(|p| p.1.max(p.2) * factor).fold(0.05, f64::max);
        let until = view.tracked;
        let plot = Plot {
            across: Across::Time { utc_offset: cx.utc_offset },
            height,
            range: Some((0.0, most * 1.08)),
            x_range: Some((until - POINTS as f64, until)),
            ..Plot::default()
        };
        plot.show(ui, Id::new(("adapter_track", &a.description)), &[line("Receives", GREEN, |p| p.1).area(), line("Sends", BLUE, |p| p.2)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netwindow_marks_every_stretch_without_an_answer() {
        let n = f32::NAN;
        let marks = lost(&[7.0, n, 8.0, n, n, n, 9.0, n], 100.0, "Router");
        let at: Vec<(f64, &str)> = marks.iter().map(|m| (m.0, m.2.as_str())).collect();
        assert_eq!(at, [(101.0, "Router: one packet lost"), (103.0, "Router: no answer for 3s"), (107.0, "Router: one packet lost")]);
        assert!(lost(&[7.0, 8.0], 0.0, "Router").is_empty());
    }

    #[test]
    fn netwindow_adds_up_a_curve() {
        let points: Vec<Point> = (0..10).map(|i| Point { t: i as f64, min: 8.0, max: 16.0, avg: 8.0 }).collect();
        let curve = Curve::new(points, 1.0, false);
        // 8 Mb/s for ten seconds are ten million bytes
        assert_eq!(curve.bytes, 10_000_000);
        assert_eq!(curve.most, 2e6);
        assert!((curve.points[0].avg - 1e6 / 1_048_576.0).abs() < 1e-4);
    }

    #[test]
    fn netwindow_cuts_an_area_into_parts() {
        let whole = Rect::from_min_size(pos2(5.0, 10.0), vec2(320.0, 200.0));
        let [a, b, c] = split(whole, false, [1.0, 1.0, 1.0]);
        assert_eq!((a.left(), a.width(), b.left(), c.right()), (5.0, 100.0, 115.0, 325.0));
        assert_eq!((a.top(), a.bottom()), (10.0, 210.0));
    }

    #[test]
    fn netwindow_leaves_link_local_addresses_out() {
        let ips: Vec<IpAddr> = ["fe80::1", "192.168.0.102", "2a02::5"].iter().map(|s| s.parse().unwrap()).collect();
        assert_eq!(addresses(&ips), "192.168.0.102, 2a02::5");
        assert_eq!(addresses(&ips[..1]), "fe80::1");
    }
}
