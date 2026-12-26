//! The page "Devices" of the network window: who else is in this network, drawn around its router and
//! as a list, and what is known about each.

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Mesh, Pos2, Rect, RichText, Sense, Shape, Ui};

use crate::chart::{self, Readout};
use crate::dashboard::panel;
use crate::engine;
use crate::icons::{self, Icon};
use crate::makers;
use crate::neighbours::{self, mac_text, Device, Kind, Mac, Net, Place};
use crate::sources::win;
use crate::table::{words, Clicks, Column, Table};
use crate::tabs::{self, TabCtx};
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::when;
use crate::widgets::*;
use crate::zoom;

const GAP: f32 = 10.0;
/// From this width on the picture and the list stand side by side.
const WIDE: f32 = 860.0;
/// The card of a device with everything that can stand in it.
const DETAILS_H: f32 = 232.0;
/// An open page asks again after so many seconds.
const AGAIN_S: f64 = 180.0;

pub struct View {
    chosen: Option<Mac>,
    /// The name that is being typed for it.
    name: String,
    named: Option<Mac>,
    /// The switch on the first page.
    watch: bool,
    /// Which network the PC is in was looked up at this time.
    looked: f64,
    /// Copies of what is known, renewed when something has changed.
    version: Option<u64>,
    net: Option<Net>,
    place: Option<Place>,
    searching: Option<f32>,
    so_far: usize,
    trouble: Option<String>,
    said: Option<(String, f64)>,
}

impl Default for View {
    fn default() -> Self {
        View {
            chosen: None,
            name: String::new(),
            named: None,
            watch: true,
            looked: f64::NEG_INFINITY,
            version: None,
            net: None,
            place: None,
            searching: None,
            so_far: 0,
            trouble: None,
            said: None,
        }
    }
}

impl View {
    /// Called while the page is open.
    pub fn follow(&mut self, cx: &TabCtx) {
        let now = cx.snap.t_unix;
        if (now - self.looked).abs() > 5.0 {
            self.looked = now;
            neighbours::follow(cx.snap);
        }
        if let Ok(state) = neighbours::hub().lock() {
            (self.searching, self.so_far) = (state.searching, state.so_far);
            if self.version != Some(state.version) {
                self.version = Some(state.version);
                self.net = state.now.as_ref().map(|(net, _)| net.clone());
                self.place = state.place().cloned();
                self.trouble.clone_from(&state.trouble);
            }
        }
        if self.device().is_none() {
            self.chosen = self.place.as_ref().and_then(first_look);
        }
        let due = self.place.as_ref().is_some_and(|place| now - place.searched > AGAIN_S);
        if due && self.searching.is_none() && self.trouble.is_none() {
            self.search();
        }
    }

    fn search(&self) {
        #[cfg(feature = "samples")]
        if std::env::var_os("PULSE_SAMPLE_DEVICES").is_some() {
            return;
        }
        if let Some(services) = engine::get() {
            neighbours::search(services);
        }
    }

    fn device(&self) -> Option<&Device> {
        let mac = self.chosen?;
        self.place.as_ref()?.devices.iter().find(|device| device.mac == mac)
    }
}

/// The device to show before one was chosen: a new one, or else the router.
fn first_look(place: &Place) -> Option<Mac> {
    let find = |wanted: &dyn Fn(&&Device) -> bool| place.devices.iter().find(wanted);
    let device = find(&|device| device.here && !device.known).or_else(|| find(&|device| device.kind == Kind::Router)).or_else(|| find(&|device| device.here));
    device.map(|device| device.mac)
}

fn state_of(device: &Device, now: f64) -> (String, Color32) {
    match device.here {
        true if !device.known => ("new".to_owned(), AMBER),
        true => ("here".to_owned(), GREEN),
        false => (when::ago(device.last, now), DIM()),
    }
}

fn color_of(device: &Device) -> Color32 {
    match device {
        device if !device.here => DIM(),
        device if !device.known => AMBER,
        device => match device.kind {
            Kind::ThisPc => accent(),
            Kind::Router => BLUE,
            Kind::Phone => PINK,
            Kind::Tv | Kind::Speaker | Kind::Console => PURPLE,
            Kind::Smart | Kind::Camera => ORANGE,
            _ => TEAL,
        },
    }
}

/// The buttons above the page.
pub fn tools(ui: &mut Ui, view: &mut View) {
    let Some(place) = &view.place else { return };
    match view.searching {
        Some(share) => {
            ghost_button(ui, Some(Icon::Refresh), &format!("Asking everybody … {:.0} %", share * 100.0), MUTED());
        }
        None => {
            let tip = "Asks every address of this network once. It takes nine seconds.";
            if action_button(ui, Some(Icon::Search), "Search now", accent(), true).on_hover_text(tip).clicked() {
                view.search();
            }
        }
    }
    let tip = "Pulse then asks everybody every five minutes (every fifteen on battery) and tells you when a device joins that was never seen before.";
    if pill_button(ui, Some(Icon::Bell), "Tell me about new devices", place.watched, accent()).on_hover_text(tip).clicked() {
        neighbours::change(|place| place.watched = !place.watched);
    }
    let new = place.devices.iter().filter(|device| !device.known).count();
    if new > 0 && ghost_button(ui, Some(Icon::Check), if new == 1 { "I know the new one" } else { "I know all of them" }, GREEN).clicked() {
        neighbours::change(|place| place.devices.iter_mut().for_each(|device| device.known = true));
    }
    if sure_button(ui, Icon::Trash, "Forget this network", "Really forget it?") {
        neighbours::forget(&place.id);
    }
}

/// How many devices are here, for the button of the page.
pub fn count() -> String {
    neighbours::count().map(|(here, _)| here).filter(|here| *here > 0).map_or(String::new(), |here| format!("  {here}"))
}

pub fn page(ui: &mut Ui, cx: &TabCtx, view: &mut View, room: f32) {
    let (Some(net), place) = (view.net.clone(), view.place.clone()) else {
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), room.max(320.0)), Sense::hover());
        panel(ui, area, "WHO IS HERE", None, |ui| nothing_to_show(ui, Icon::Net, "No network", "This PC is in no network of its own, or only in one of a virtual machine or a tunnel."));
        return;
    };
    let Some(place) = place else {
        ask(ui, view, &net, room);
        return;
    };
    let width = ui.available_width();
    let wide = width >= WIDE;
    let (area, _) = ui.allocate_exact_size(vec2(width, room.max(if wide { 420.0 } else { 900.0 }).floor()), Sense::hover());
    let (picture, list, about) = if wide {
        let (left, right) = area.split_left_right_at_x((area.left() + width * 0.46).round());
        let right = right.with_min_x(right.left() + GAP);
        // the lower card shows all of a device, the list above scrolls
        let lower = (right.height() * 0.42).max(DETAILS_H).min(right.height() - 160.0);
        let (list, about) = right.split_top_bottom_at_y((right.bottom() - lower).round());
        (left, list, about.with_min_y(about.top() + GAP))
    } else {
        let (picture, rest) = area.split_top_bottom_at_y((area.top() + area.height() * 0.42).round());
        let rest = rest.with_min_y(rest.top() + GAP);
        let (list, about) = rest.split_top_bottom_at_y((rest.top() + rest.height() * 0.54).round());
        (picture, list, about.with_min_y(about.top() + GAP))
    };
    let title = format!("\u{201c}{}\u{201d}  \u{b7}  {}", net.name, net.words());
    panel(ui, picture, "WHO IS HERE", Some(&title), |ui| around_the_router(ui, cx, view, &net, &place));
    let note = summary(&place);
    panel(ui, list, "DEVICES", Some(&note), |ui| {
        let height = ui.available_height();
        devices(ui, cx, view, &place, height);
    });
    panel(ui, about, "THIS DEVICE", None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "this_device", height, |ui| details(ui, cx, view));
    });
}

/// "9 here, 2 away, 1 new"
fn summary(place: &Place) -> String {
    let (here, new) = (place.here(), place.devices.iter().filter(|device| !device.known).count());
    let mut text = format!("{here} here");
    if place.devices.len() > here {
        text += &format!(", {} away", place.devices.len() - here);
    }
    if new > 0 {
        text += &format!(", {new} new");
    }
    text
}

/// Nobody is asked before somebody has read this and said yes.
fn ask(ui: &mut Ui, view: &mut View, net: &Net, room: f32) {
    let width = ui.available_width().min(620.0);
    let side = (ui.available_width() - width) / 2.0;
    ui.add_space(((room - 360.0) * 0.4).max(0.0));
    ui.horizontal(|ui| {
        ui.add_space(side);
        ui.vertical(|ui| {
            ui.set_width(width);
            card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.add_space(6.0);
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 74.0), Sense::hover());
                let breath = if animations() { (ui.input(|i| i.time) * 1.8).sin() as f32 * 0.5 + 0.5 } else { 0.5 };
                ui.painter().circle_filled(head.center(), 32.0 + 3.0 * breath, accent().gamma_multiply(0.10 + 0.06 * breath));
                ui.painter().circle_filled(head.center(), 29.0, accent().gamma_multiply(0.20));
                icons::draw(ui.painter(), Rect::from_center_size(head.center(), vec2(30.0, 30.0)), Icon::Net, accent());
                anim_tick(ui.ctx());
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Who else is in this network?").size(18.0).strong().color(TEXT()));
                    let words = format!("Pulse can list every device in \u{201c}{}\u{201d} ({}) with its name and its maker.", net.name, net.words());
                    ui.add(egui::Label::new(RichText::new(words).size(12.0).color(MUTED())).wrap());
                });
                ui.add_space(4.0);
                let asked = format!("It asks each of the {} addresses once whether somebody is there. Do that only in your own network, or where you may.", net.count());
                for (icon, words) in [
                    (Icon::Search, asked.as_str()),
                    (Icon::Shield, "The list stays on this PC, in a small text file next to the settings. Nothing is sent to the internet."),
                    (Icon::Phone, "Phones make up a hardware address for every network, so their maker stays hidden."),
                ] {
                    let width = ui.available_width();
                    let galley = ui.painter().layout(words.to_owned(), FontId::proportional(11.5), TEXT(), width - 34.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y.max(18.0)), Sense::hover());
                    icons::draw(ui.painter(), Rect::from_center_size(pos2(rect.left() + 13.0, rect.top() + 9.0), vec2(14.0, 14.0)), icon, accent());
                    ui.painter().galley(pos2(rect.left() + 32.0, rect.top() + 1.0), galley, TEXT());
                }
                ui.add_space(4.0);
                switch_row(ui, &mut view.watch, "Tell me when a new device joins", "Then everybody is asked again every five minutes while Pulse runs");
                ui.vertical_centered(|ui| {
                    if action_button(ui, Some(Icon::Search), "Look who is here", accent(), true).clicked() {
                        neighbours::allow(view.watch);
                        view.search();
                    }
                });
                ui.add_space(4.0);
            });
        });
    });
}

// ---- the picture --------------------------------------------------------------------------

/// Places on one or more rings around the middle, as even as possible.
fn ring_places(count: usize, middle: Pos2, half: egui::Vec2) -> Vec<Pos2> {
    const RINGS: [(usize, &[f32]); 3] = [(12, &[1.0]), (30, &[1.0, 0.58]), (usize::MAX, &[1.0, 0.7, 0.4])];
    let shares = RINGS.iter().find(|(most, _)| count <= *most).map_or(&[1.0][..], |(_, shares)| *shares);
    let whole: f32 = shares.iter().sum();
    let mut out = Vec::with_capacity(count);
    for (n, share) in shares.iter().enumerate() {
        let left = count - out.len();
        let on_this = if n + 1 == shares.len() { left } else { ((count as f32 * share / whole).round() as usize).min(left) };
        for i in 0..on_this {
            // the first one stands at the top; every other ring is turned by half a step
            let angle = std::f32::consts::TAU * ((i as f32 + 0.5 * (n % 2) as f32) / on_this as f32 - 0.25);
            out.push(middle + vec2(half.x * share * angle.cos(), half.y * share * angle.sin()));
        }
    }
    out
}

fn around_the_router(ui: &mut Ui, cx: &TabCtx, view: &mut View, net: &Net, place: &Place) {
    let now = cx.snap.t_unix;
    let height = room_left(ui).unwrap_or(420.0).max(160.0);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect_filled(area, 8.0, chart_bg());
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    let middle = area.center() - vec2(0.0, 6.0);
    let half = vec2((area.width() / 2.0 - 58.0).max(40.0), (area.height() / 2.0 - 40.0).max(40.0));
    let circle = |share: f32| -> Vec<Pos2> {
        (0..=72).map(|i| std::f32::consts::TAU * i as f32 / 72.0).map(|angle| middle + vec2(half.x * share * angle.cos(), half.y * share * angle.sin())).collect()
    };
    for share in [0.34, 0.67, 1.0] {
        painter.add(Shape::line(circle(share), stroke(1.0, grid_color())));
    }
    if let Some(share) = view.searching {
        sweep(ui, &painter, middle, half);
        let words = format!("{} found, {:.0} %", view.so_far, share * 100.0);
        painter.text(pos2(area.center().x, area.bottom() - 12.0), Align2::CENTER_CENTER, words, FontId::proportional(10.5), accent());
    } else {
        let words = match &view.trouble {
            Some(trouble) => format!("The search did not work: {trouble}"),
            None if net.is_cut() => format!("asked {}, only the {} addresses around this PC", when::ago(place.searched, now), net.count()),
            None => format!("asked {}", when::ago(place.searched, now)),
        };
        let (words, font) = fit_text(&painter, &words, 10.0, 9.0, area.width() - 20.0, DIM());
        painter.text(pos2(area.center().x, area.bottom() - 12.0), Align2::CENTER_CENTER, words, font, if view.trouble.is_some() { RED } else { DIM() });
    }

    // the router in the middle, the others around it in the order in which they were first seen
    let router = place.devices.iter().find(|device| device.kind == Kind::Router);
    let mut others: Vec<&Device> = place.devices.iter().filter(|device| device.kind != Kind::Router).collect();
    others.sort_by(|a, b| a.first.total_cmp(&b.first).then(a.mac.cmp(&b.mac)));
    let places = ring_places(others.len(), middle, half);
    let around = std::f32::consts::TAU * (half.x + half.y) / 2.0;
    let label_w = (around / others.len().clamp(1, 12) as f32 - 10.0).clamp(46.0, 118.0);
    let mut nodes: Vec<(&Device, Pos2)> = router.map(|router| (router, middle)).into_iter().collect();
    for (device, target) in others.iter().zip(places) {
        // everybody glides to a new place when somebody joins
        let part = |axis: &str, value: f32| tabs::anim(ui, Id::new(("device_place", axis, device.mac)), value);
        nodes.push((device, pos2(part("x", target.x), part("y", target.y))));
    }
    for (device, at) in nodes.iter().filter(|(device, _)| device.kind != Kind::Router) {
        let color = if view.chosen == Some(device.mac) { accent() } else if device.here { color_of(device).gamma_multiply(0.45) } else { grid_color() };
        painter.line_segment([middle, *at], stroke(if view.chosen == Some(device.mac) { 1.8 } else { 1.2 }, color));
    }
    let mut told = None;
    let mut clicked = None;
    for (device, at) in &nodes {
        let radius = if device.kind == Kind::Router { 21.0 } else { 16.0 };
        let response = ui.interact(Rect::from_center_size(*at, vec2(radius * 2.0 + 6.0, radius * 2.0 + 14.0)), Id::new(("device_node", device.mac)), Sense::click());
        let color = color_of(device);
        let chosen = view.chosen == Some(device.mac);
        if !device.known && device.here && animations() {
            let wave = (ui.input(|i| i.time) as f32 * 0.7).fract();
            painter.circle_stroke(*at, radius + 12.0 * wave, stroke(1.5, AMBER.gamma_multiply(0.7 * (1.0 - wave))));
            anim_tick(ui.ctx());
        }
        painter.circle_filled(*at, radius, CARD());
        painter.circle_filled(*at, radius, color.gamma_multiply(if response.hovered() || chosen { 0.30 } else { 0.14 }));
        painter.circle_stroke(*at, radius, stroke(if chosen { 2.4 } else { 1.5 }, color));
        icons::draw(&painter, Rect::from_center_size(*at, vec2(radius, radius)), device.kind.icon(), color);
        let name = device.name();
        let ink = if device.here { TEXT() } else { DIM() };
        let (words, font) = fit_text(&painter, &name, 10.5, 9.0, label_w, ink);
        painter.text(*at + vec2(0.0, radius + 9.0), Align2::CENTER_CENTER, words, font, ink);
        if response.hovered() {
            told = Some((*device, *at));
        }
        if zoom::single_click(&named(response, &name).on_hover_cursor(egui::CursorIcon::PointingHand)) {
            clicked = Some(device.mac);
        }
    }
    if let Some((device, at)) = told {
        let (state, color) = state_of(device, now);
        let rows = [
            Readout::plain(device.name(), TEXT()),
            Readout::plain(format!("{}  \u{b7}  {}", device.kind.word(), device.ip), MUTED()),
            Readout::plain(format!("maker: {}", device.maker_words()), MUTED()),
            Readout { text: state, color: MUTED(), dot: Some(color) },
        ];
        chart::readout(ui, ui.id().with("device_tip"), area.with_min_y(at.y - 40.0), at.x + 12.0, &rows);
    }
    if clicked.is_some() {
        view.chosen = clicked;
    }
}

/// The beam that goes round while everybody is asked.
fn sweep(ui: &Ui, painter: &egui::Painter, middle: Pos2, half: egui::Vec2) {
    const STEPS: usize = 18;
    let turn = if animations() { (ui.input(|i| i.time) as f32 * 0.55).fract() } else { 0.0 };
    let edge = |back: f32| {
        let angle = std::f32::consts::TAU * (turn - back);
        middle + vec2(half.x * angle.cos(), half.y * angle.sin())
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(middle, accent().gamma_multiply(0.10));
    for i in 0..=STEPS {
        let back = i as f32 / STEPS as f32;
        mesh.colored_vertex(edge(back * 0.2), accent().gamma_multiply(0.32 * (1.0 - back)));
        if i > 0 {
            mesh.add_triangle(0, i as u32, i as u32 + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.line_segment([middle, edge(0.0)], stroke(1.6, accent().gamma_multiply(0.9)));
    anim_tick(ui.ctx());
}

// ---- the list -----------------------------------------------------------------------------

fn devices(ui: &mut Ui, cx: &TabCtx, view: &mut View, place: &Place, height: f32) {
    const COLUMNS: [Column; 5] = [
        words("Device", 0.0, 0, "What it calls itself, or the name you gave it. Click one to see more."),
        words("Address", 96.0, 1, "Its address in this network"),
        words("Maker", 112.0, 2, "Who the hardware address belongs to"),
        words("First seen", 96.0, 3, "When Pulse saw it for the first time"),
        words("State", 78.0, 0, "Here, or when it was seen last"),
    ];
    let now = cx.snap.t_unix;
    let mut table = Table::new("network_devices", &COLUMNS, height);
    // the name matters more than the maker where it gets narrow
    table.rest = 190.0;
    table.clicks = Clicks::Choose;
    let answer = table.show(ui, place.devices.len(), &mut |i, pen| {
        let device = &place.devices[i];
        let (state, color) = state_of(device, now);
        pen.about(device.mac, view.chosen == Some(device.mac));
        pen.quiet(!device.here);
        pen.tip(|| format!("{}\n{}  {}", device.name(), device.ip, mac_text(device.mac)));
        pen.signed(device.kind.icon(), color_of(device), &device.name(), device.kind.word());
        pen.text(&device.ip.to_string());
        pen.text(device.maker_words());
        pen.text(&when::ago(device.first, now));
        if device.here {
            pen.tag(&state, color);
        } else {
            pen.text(&state);
        }
    });
    if let Some(i) = answer.clicked {
        view.chosen = Some(place.devices[i].mac);
    }
}

// ---- one device ---------------------------------------------------------------------------

fn details(ui: &mut Ui, cx: &TabCtx, view: &mut View) {
    let Some(device) = view.device().cloned() else {
        nothing_to_show(ui, Icon::Phone, "Nothing chosen", "Click a device in the picture or in the list.");
        return;
    };
    let now = cx.snap.t_unix;
    if view.named != Some(device.mac) {
        view.named = Some(device.mac);
        view.name.clone_from(&device.named);
    }
    let color = color_of(&device);
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        let (sign, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
        ui.painter().circle_filled(sign.center(), 18.0, color.gamma_multiply(0.16));
        icons::draw(ui.painter(), sign.shrink(9.0), device.kind.icon(), color);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            one_line(ui, &device.name(), 14.0, TEXT());
            let model = if device.model.is_empty() || device.model == device.name() { String::new() } else { format!(", {}", device.model) };
            one_line(ui, &format!("{}{model}", device.kind.word()), 10.5, MUTED());
        });
    });
    let mut facts = vec![("Maker", if device.maker.is_empty() && makers::is_private(device.mac) { "hidden: its hardware address is made up, as phones do it".to_owned() } else { device.maker_words().to_owned() })];
    facts.push(("Address", device.ip.to_string()));
    facts.push(("Hardware", mac_text(device.mac)));
    if !device.offers.is_empty() {
        facts.push(("Offers", device.offers.join(", ")));
    }
    facts.push(("First seen", when::friendly(device.first, now, cx.utc_offset)));
    facts.push(("Last seen", if device.here { "here now".to_owned() } else { when::friendly(device.last, now, cx.utc_offset) }));
    let columns = if ui.available_width() > 440.0 { 2 } else { 1 };
    fact_rows(ui, &facts, columns, 66.0);
    field_row(ui, "Call it", |ui| {
        let field = egui::TextEdit::singleline(&mut view.name).hint_text(hint(&device.name())).desired_width(170.0).char_limit(40);
        let response = ui.add(field);
        if response.lost_focus() && view.name.trim() != device.named {
            let name = view.name.trim().to_owned();
            neighbours::change(|place| {
                if let Some(known) = place.devices.iter_mut().find(|known| known.mac == device.mac) {
                    known.named = name;
                }
            });
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if !device.known && action_button(ui, Some(Icon::Check), "I know it", GREEN, true).clicked() {
            neighbours::change(|place| place.devices.iter_mut().filter(|known| known.mac == device.mac).for_each(|known| known.known = true));
        }
        let has_page = matches!(device.kind, Kind::Router | Kind::Printer | Kind::Storage | Kind::Camera) || device.offers.iter().any(|offer| offer == "web page");
        if device.here && has_page && ghost_button(ui, Some(Icon::Globe), "Open its page", accent()).on_hover_text("The settings of the device, in your browser.").clicked() {
            win::shell_open(&format!("http://{}/", device.ip));
        }
        if ghost_button(ui, Some(Icon::Doc), "Copy addresses", accent()).clicked() {
            ui.ctx().copy_text(format!("{}  {}  {}", device.name(), device.ip, mac_text(device.mac)));
            view.said = Some(("Copied.".to_owned(), now));
        }
        if !device.here && !makers::is_private(device.mac) {
            let tip = "Sends the signal that switches a computer on. It has to be switched on in its firmware (Wake on LAN), and works best over a cable.";
            if ghost_button(ui, Some(Icon::Power), "Wake it up", accent()).on_hover_text(tip).clicked() {
                let words = match neighbours::wake(device.mac) {
                    Ok(()) => "The signal was sent.".to_owned(),
                    Err(error) => format!("Not sent: {error}"),
                };
                view.said = Some((words, now));
            }
        }
        if !device.here && ghost_button(ui, Some(Icon::Trash), "Forget it", MUTED()).clicked() {
            neighbours::change(|place| place.devices.retain(|known| known.mac != device.mac));
        }
        if let Some((words, _)) = view.said.as_ref().filter(|(_, at)| now - at < 6.0) {
            ui.label(RichText::new(words).size(10.5).color(MUTED()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everybody_has_a_place_of_his_own() {
        for count in [0, 1, 2, 9, 12, 13, 25, 60] {
            let places = ring_places(count, pos2(300.0, 200.0), vec2(240.0, 160.0));
            assert_eq!(places.len(), count);
            for (i, a) in places.iter().enumerate() {
                assert!((a.x - 300.0).abs() <= 240.1 && (a.y - 200.0).abs() <= 160.1);
                assert!(places[..i].iter().all(|b| a.distance(*b) > 5.0), "{count}");
            }
        }
    }
}
