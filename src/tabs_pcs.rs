//! "My PCs": this PC and the others of the user on one page, above whatever is shown. A card for each,
//! everything about the chosen one beside them; adding another PC, and showing this one to it.

use std::collections::VecDeque;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui, UiBuilder};

use crate::brand::{self, Maker};
use crate::icons::{self, Icon};
use crate::peers::{self, Link, Peer, SearchHub, Seen};
use crate::secret;
use crate::share;
use crate::shell::notice;
use crate::sources::firewall;
use crate::sources::helper::Job;
use crate::tabs::{metric_row_h, TabCtx, TabState};
use crate::tabs_leaks::step as numbered;
use crate::theme::*;
use crate::vitals::{job_now, Vitals};
use crate::when;
use crate::widgets::*;
use crate::{engine, zoom};

const GAP: f32 = 10.0;
/// From this width on the details stand beside the cards.
const WIDE: f32 = 900.0;
const CARD_W: f32 = 290.0;
const CARD_H: f32 = 196.0;
/// A card grows up to this height where there is room; from this much more on it shows its curves.
const CARD_TALL: f32 = 330.0;
const CURVES_H: f32 = 40.0;
const HOT: f32 = 87.0;
/// Room for the three steps under the cards.
const STEPS_H: f32 = 150.0;

/// So many readings stand in the curves of a card.
const SHOWN: usize = 90;

/// What the right side is about.
#[derive(Clone, Debug, Default, PartialEq)]
enum Chosen {
    #[default]
    ThisPc,
    Other(String),
    New,
}

#[derive(Default)]
pub struct View {
    chosen: Chosen,
    own: Seen,
    address: String,
    code: String,
    said: Option<(bool, String)>,
    search: SearchHub,
    /// The name of a PC that is being typed.
    naming: Option<(String, String)>,
    firewall: Job,
    copied: f64,
}

/// Opens the page from anywhere.
pub fn ask(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(Id::new("open_my_pcs"), true));
}

pub fn take_asked(ctx: &egui::Context) -> bool {
    ctx.data_mut(|data| data.remove_temp::<bool>(Id::new("open_my_pcs"))).is_some()
}

/// The words of the button in the title.
pub fn button_words(host: &str, peers: &str) -> String {
    match peers::read(peers).len() {
        0 => format!("{host}  \u{b7}  my PCs"),
        1 => format!("{host}  \u{b7}  and 1 PC"),
        n => format!("{host}  \u{b7}  and {n} PCs"),
    }
}

impl View {
    /// The numbers of this PC, taken like those of the others.
    fn follow(&mut self, cx: &TabCtx, state: &TabState) {
        if cx.snap.seq == 0 || cx.snap.t_unix == self.own.at {
            return;
        }
        if cx.snap.t_unix - self.own.at > 30.0 {
            self.own.past.clear();
        }
        let job = engine::get().and_then(|services| job_now(&services.training, cx.snap.t_unix));
        self.own.take(Vitals::of(cx.snap, cx.info, job, &state.findings), cx.snap.t_unix);
    }
}

pub fn page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    crate::tabs_diagnosis::refresh_findings(cx, state);
    let mut view = std::mem::take(&mut state.pcs);
    view.follow(cx, state);
    let others = peers::read(&state.settings.peers);
    #[cfg(feature = "samples")]
    let others = samples::or(others);
    #[cfg(feature = "samples")]
    let asks = std::env::var_os("PULSE_SAMPLE_PCS").is_none();
    #[cfg(not(feature = "samples"))]
    let asks = true;
    if asks {
        peers::follow(&others, ui.ctx());
    }
    let seen: Vec<Seen> = others.iter().map(peers::of).collect();
    if matches!(&view.chosen, Chosen::Other(address) if !others.iter().any(|peer| peer.address == *address)) {
        view.chosen = Chosen::ThisPc;
    }

    head(ui, &view, &others, &seen);
    ui.add_space(GAP);
    let area = ui.available_rect_before_wrap();
    let wide = area.width() >= WIDE;
    if wide {
        let side = (area.width() * 0.36).clamp(330.0, 480.0);
        let left = Rect::from_min_max(area.min, pos2(area.right() - side - GAP, area.bottom()));
        let right = Rect::from_min_max(pos2(area.right() - side, area.top()), area.max);
        let mut cards_ui = ui.new_child(UiBuilder::new().id_salt("pcs cards").max_rect(left).layout(Layout::top_down(Align::Min)));
        cards_ui.set_clip_rect(ui.clip_rect().intersect(left.expand(3.0)));
        egui::ScrollArea::vertical().id_salt("pcs").auto_shrink([false, false]).max_height(left.height()).show(&mut cards_ui, |ui| cards(ui, cx, &mut view, &others, &seen, left.height()));
        let (title, note) = title_of(&view, &others, &seen);
        crate::dashboard::panel(ui, right, title, note.as_deref(), |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "one_pc", height, |ui| details(ui, cx, state, &mut view, &others, &seen));
        });
        ui.allocate_rect(area, Sense::hover());
    } else {
        egui::ScrollArea::vertical().id_salt("pcs").auto_shrink([false, false]).show(ui, |ui| {
            cards(ui, cx, &mut view, &others, &seen, 0.0);
            ui.add_space(GAP);
            card(ui, |ui| {
                let (title, note) = title_of(&view, &others, &seen);
                section_icon(ui, icons::for_title(title), title, note.as_deref());
                details(ui, cx, state, &mut view, &others, &seen);
            });
        });
    }
    state.pcs = view;
}

/// The name the user gave it, or the one it has itself.
fn name_of(peer: &Peer, seen: &Seen) -> String {
    let own = || seen.vitals.as_ref().map(|vitals| vitals.host.clone());
    Some(peer.name.clone()).filter(|name| !name.is_empty()).or_else(own).unwrap_or_else(|| peer.address.clone())
}

/// The title of the right side, and what stands at its end.
fn title_of(view: &View, others: &[Peer], seen: &[Seen]) -> (&'static str, Option<String>) {
    match &view.chosen {
        Chosen::ThisPc => ("THIS PC", None),
        Chosen::New => ("ADD A PC", None),
        Chosen::Other(address) => ("DETAILS", others.iter().zip(seen).find(|(peer, _)| peer.address == *address).map(|(peer, seen)| name_of(peer, seen))),
    }
}

fn head(ui: &mut Ui, view: &View, others: &[Peer], seen: &[Seen]) {
    let live = seen.iter().filter(|seen| seen.link == Link::Live).count();
    let status = share::status();
    let worst = seen.iter().chain([&view.own]).filter_map(|seen| seen.vitals.as_ref()).flat_map(|vitals| vitals.findings.iter().map(|(level, ..)| *level)).max();
    card(ui, |ui| {
        ui.horizontal(|ui| {
            let (sign, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
            ui.painter().circle_filled(sign.center(), 21.0, accent().gamma_multiply(0.14));
            ui.painter().circle_stroke(sign.center(), 21.0, stroke(2.0, accent().gamma_multiply(0.6)));
            icons::draw(ui.painter(), sign.shrink(13.0), Icon::Tv, accent());
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("My PCs").size(18.0).strong().color(TEXT()));
                    let (words, color) = match (others.len(), live) {
                        (0, _) => ("only this one yet".to_owned(), MUTED()),
                        (all, live) if live == all => (format!("{live} of {all} answer"), GREEN),
                        (all, live) => (format!("{live} of {all} answer"), AMBER),
                    };
                    status_pill(ui, &words, color, live > 0);
                    if worst == Some(2) {
                        status_pill(ui, "something is wrong", RED, false);
                    }
                    if !status.viewers.is_empty() {
                        status_pill(ui, &format!("seen by {}", status.viewers.join(", ")), BLUE, true);
                    }
                });
                let text = "See the PC that trains, the one in the living room or the server without leaving this window. They talk directly to each other in your own network, sealed with a code. No account, no cloud.";
                ui.add(egui::Label::new(RichText::new(text).size(11.5).color(MUTED())).wrap());
            });
        });
    });
}

// ---- the cards ------------------------------------------------------------------------------

/// How many cards stand beside each other in this room, and how large each is: as many as fit, or
/// fewer where that leaves no hole in the last row. Few cards grow, many keep their size and scroll.
fn grid_of(all: usize, width: f32, height: f32) -> (usize, egui::Vec2) {
    let most = (((width + GAP) / (CARD_W + GAP)) as usize).clamp(1, 4).min(all.max(1));
    let high = |columns: usize| (height + GAP) / all.div_ceil(columns) as f32 - GAP;
    let holes = |columns: usize| all.div_ceil(columns) * columns - all;
    let columns = (1..=most).rev().filter(|columns| high(*columns) >= CARD_H && (*columns > 1 || most == 1)).min_by_key(|columns| holes(*columns)).unwrap_or(most);
    let wide = ((width - GAP * (columns - 1) as f32) / columns as f32).floor();
    (columns, vec2(wide, high(columns).clamp(CARD_H, CARD_TALL).floor()))
}

fn cards(ui: &mut Ui, cx: &TabCtx, view: &mut View, others: &[Peer], seen: &[Seen], height: f32) {
    let width = ui.available_width() - 2.0;
    let all = others.len() + 2;
    let (columns, size) = grid_of(all, width, height);
    let used = all.div_ceil(columns) as f32 * (size.y + GAP) - GAP;
    let steps = height - used - GAP >= STEPS_H;
    let (area, _) = ui.allocate_exact_size(vec2(width, if steps { height } else { used }), Sense::hover());
    if steps {
        how_to(ui, Rect::from_min_max(pos2(area.left(), area.top() + used + GAP), area.max));
    }
    let place = |n: usize| Rect::from_min_size(area.min + vec2((n % columns) as f32 * (size.x + GAP), (n / columns) as f32 * (size.y + GAP)), size);
    if pc_card(ui, place(0), &cx.info.host, &view.own, true, view.chosen == Chosen::ThisPc) {
        view.chosen = Chosen::ThisPc;
    }
    for (n, (peer, seen)) in others.iter().zip(seen).enumerate() {
        let chosen = view.chosen == Chosen::Other(peer.address.clone());
        if pc_card(ui, place(n + 1), &name_of(peer, seen), seen, false, chosen) {
            view.chosen = Chosen::Other(peer.address.clone());
        }
    }
    // the last one takes what is left of its row
    let last = place(all - 1);
    if new_card(ui, last.with_max_x(area.right().max(last.right())), view.chosen == Chosen::New) {
        view.chosen = Chosen::New;
        peers::search(&view.search, &cx.snap.adapters, ui.ctx());
    }
}

/// The colours of the processor and of the main graphics card of a PC, by who made them.
fn colors(vitals: &Vitals) -> [Color32; 2] {
    let maker = vitals.main_card().map_or(Maker::Other, |card| card.maker);
    [Maker::of_processor(&vitals.processor).color(BLUE), maker.color(CYAN)]
}

/// Draws one PC; true when it was clicked.
fn pc_card(ui: &mut Ui, rect: Rect, name: &str, seen: &Seen, own: bool, chosen: bool) -> bool {
    let response = named(ui.interact(rect, ui.id().with(("pc", name, own)), Sense::click()), name).on_hover_cursor(egui::CursorIcon::PointingHand);
    let near = ui.ctx().animate_bool_with_time(response.id, response.hovered() || chosen, 0.12);
    ui.painter().rect_filled(rect, 11.0, CARD());
    ui.painter().rect_stroke(rect, 11.0, stroke(if chosen { 1.6 } else { 1.0 }, lerp_color(CARD_BORDER(), accent(), near)), egui::StrokeKind::Inside);
    let inner = rect.shrink2(vec2(13.0, 11.0));
    let mut ui = ui.new_child(UiBuilder::new().id_salt(("pc card", name, own)).max_rect(inner).layout(Layout::top_down(Align::Min)));
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 0.0;
    let vitals = seen.vitals.as_deref();
    // a PC that no longer answers keeps its last numbers, pale
    let stale = !own && seen.link != Link::Live;

    let (row, _) = ui.allocate_exact_size(vec2(inner.width(), 20.0), Sense::hover());
    let (words, color) = match (&seen.link, own) {
        (_, true) => ("this PC", accent()),
        (Link::Live, _) => ("live", GREEN),
        (Link::Asking, _) => ("asking \u{2026}", MUTED()),
        (Link::Trouble(_), _) => ("no answer", AMBER),
    };
    let words = ui.painter().layout_no_wrap(words.to_owned(), FontId::proportional(10.0), color);
    let words_w = words.size().x;
    ui.painter().galley(pos2(row.right() - words_w, row.center().y - words.size().y / 2.0), words, color);
    ui.painter().circle_filled(pos2(row.right() - words_w - 8.0, row.center().y), 3.0, color);
    let sign = Rect::from_center_size(pos2(row.left() + 8.0, row.center().y), vec2(14.0, 14.0));
    let system = vitals.map_or("", |vitals| vitals.system.as_str());
    icons::draw(ui.painter(), sign, if system.contains("Windows") { Icon::Windows } else { Icon::Chip }, if stale { DIM() } else { accent() });
    let (shown, font) = fit_text(ui.painter(), name, 14.0, 11.0, row.width() - words_w - 44.0, TEXT());
    ui.painter().text(pos2(row.left() + 23.0, row.center().y), Align2::LEFT_CENTER, shown, font, if stale { MUTED() } else { TEXT() });

    let Some(vitals) = vitals else {
        let text = match &seen.link {
            Link::Trouble(trouble) => trouble.words(),
            _ => "Asking for its numbers \u{2026}",
        };
        let middle = pos2(inner.center().x, (inner.top() + 20.0 + inner.bottom()) / 2.0);
        let words = ui.painter().layout(text.to_owned(), FontId::proportional(11.0), MUTED(), (inner.width() - 20.0).min(300.0));
        ui.painter().circle_filled(middle - vec2(0.0, 24.0), 19.0, MUTED().gamma_multiply(0.14));
        icons::draw(ui.painter(), Rect::from_center_size(middle - vec2(0.0, 24.0), vec2(16.0, 16.0)), Icon::Tv, DIM());
        for (n, row) in words.rows.iter().enumerate() {
            ui.painter().text(middle + vec2(0.0, 10.0 + n as f32 * 14.0), Align2::CENTER_CENTER, row.glyphs.iter().map(|glyph| glyph.chr).collect::<String>().trim(), FontId::proportional(11.0), MUTED());
        }
        return response.clicked();
    };
    let (line, _) = ui.allocate_exact_size(vec2(inner.width(), 17.0), Sense::hover());
    let about = together([vitals.system.clone(), format!("up {}", fmt_duration(vitals.up_s))]);
    let (shown, font) = fit_text(ui.painter(), &about, 10.0, 9.0, line.width(), MUTED());
    ui.painter().text(pos2(line.left(), line.center().y), Align2::LEFT_CENTER, shown, font, DIM());
    ui.add_space(5.0);

    if stale {
        ui.set_opacity(0.45);
    }
    // what a taller card has more than a small one: larger dials first, the curves with the rest
    let more = rect.height() - CARD_H;
    let quarter = inner.width() / 4.0;
    let size = (quarter - 4.5).min(72.0 + (more * 0.3).min(24.0));
    let dials = (size + 32.0).max(84.0);
    let curves = more - (dials - 84.0) - 3.0;
    let hottest = vitals.cards.iter().filter_map(|card| card.celsius).chain(vitals.cpu_celsius).reduce(f32::max);
    let main = vitals.main_card();
    let [processor, graphics] = colors(vitals);
    ui.allocate_ui_with_layout(vec2(inner.width(), dials), Layout::left_to_right(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.x = quarter - size;
        ui.add_space((quarter - size) / 2.0);
        let share = |value: Option<f32>| (value.map(|pct| pct / 100.0), value.map_or_else(dash, |pct| format!("{pct:.0}%")));
        let rings = [
            (share(vitals.cpu), processor, "CPU"),
            (share(main.and_then(|card| card.load)), graphics, "GPU"),
            (share(vitals.memory_pct()), PURPLE, "MEMORY"),
            ((hottest.map(|celsius| celsius / 100.0), hottest.map_or_else(dash, |celsius| fmt_temp(celsius, 0))), temp_color(hottest.unwrap_or(0.0), HOT), "HOTTEST"),
        ];
        for ((fraction, value), color, label) in rings {
            ring_gauge(ui, size, fraction, color, &value, label, "");
        }
    });

    if curves >= CURVES_H {
        ui.add_space(3.0);
        let (chart, _) = ui.allocate_exact_size(vec2(inner.width(), curves), Sense::hover());
        // all in one picture: two parts from one maker must not look the same
        let [processor, graphics] = brand::apart(processor, graphics);
        for (of, color) in [(2, PURPLE), (0, processor), (1, graphics)] {
            let values: Vec<f32> = seen.past.iter().rev().take(SHOWN).rev().map(|point| point[of]).collect();
            sparkline_in(ui.painter(), chart, &values, 100.0, color, SHOWN, of == 2);
        }
        ui.add_space(9.0);
    }
    let (line, _) = ui.allocate_exact_size(vec2(inner.width(), 18.0), Sense::hover());
    let traffic = [("\u{25bc}", vitals.down, GREEN), ("\u{25b2}", vitals.up, BLUE)];
    let mut x = line.left();
    for (arrow, rate, color) in traffic {
        let at = ui.painter().text(pos2(x, line.center().y), Align2::LEFT_CENTER, format!("{arrow}{}", fmt_net_rate(rate)), FontId::monospace(10.5), color);
        x = at.right() + 10.0;
    }
    if let Some(watts) = main.and_then(|card| card.watts) {
        let all: f32 = vitals.cards.iter().filter_map(|card| card.watts).sum();
        ui.painter().text(line.right_center(), Align2::RIGHT_CENTER, format!("{:.0} W", all.max(watts)), FontId::monospace(10.5), ORANGE);
    }

    let (line, _) = ui.allocate_exact_size(vec2(inner.width(), 20.0), Sense::hover());
    let worst = vitals.findings.iter().max_by_key(|(level, ..)| *level).filter(|(level, ..)| *level > 0);
    let (icon, color, words) = match (&vitals.job, worst) {
        (_, Some((2, title, _))) => (Icon::Warn, RED, title.clone()),
        (Some(job), _) => {
            let left = job.left_s.map_or(String::new(), |left| format!("{} left", fmt_duration(left)));
            let loss = job.loss.map_or(String::new(), |loss| format!("loss {loss:.4}"));
            (Icon::Brain, NV_GREEN, together([job.title.clone(), fmt_duration(job.seconds), loss, left]))
        }
        (None, Some((_, title, _))) => (Icon::Warn, AMBER, title.clone()),
        (None, None) => (Icon::Check, GREEN, "Nothing to worry about".to_owned()),
    };
    icons::draw(ui.painter(), Rect::from_center_size(pos2(line.left() + 6.0, line.center().y), vec2(12.0, 12.0)), icon, color);
    let (shown, font) = fit_text(ui.painter(), &words, 11.0, 9.5, line.width() - 18.0, TEXT());
    ui.painter().text(pos2(line.left() + 18.0, line.center().y), Align2::LEFT_CENTER, shown, font, TEXT());
    response.clicked()
}

/// The three steps, each with its picture, in the room the cards leave.
fn how_to(ui: &mut Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 11.0, CARD());
    ui.painter().rect_stroke(rect, 11.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
    let inner = rect.shrink2(vec2(16.0, 12.0));
    ui.painter().text(inner.left_top() + vec2(0.0, 7.0), Align2::LEFT_CENTER, "THREE STEPS TO THE NEXT PC", FontId::proportional(11.0), MUTED());
    let steps = [
        (Icon::Tv, "Start Pulse there", "On Windows or Linux. Click its name at the top left and switch \"Show this PC to my other PCs\" on. Without a screen: pulse-system-monitor\u{a0}--share"),
        (Icon::Key, "Read its code", "Twelve letters and digits. Everything between the two PCs is sealed with it, and nobody without it gets a number."),
        (Icon::Plus, "Add it here", "Click \"Add a PC\", choose the one that was found and type the code. From then on it stands beside this one."),
    ];
    let each = inner.width() / steps.len() as f32;
    let top = inner.top() + 22.0;
    let words = steps.map(|(_, _, text)| ui.painter().layout(text.to_owned(), FontId::proportional(11.5), MUTED(), each - 22.0));
    let longest = words.iter().map(|words| words.size().y).fold(0.0, f32::max);
    let first = (top + inner.bottom() - (44.0 + 12.0 + 20.0 + longest)) / 2.0;
    for (n, ((icon, title, _), words)) in steps.into_iter().zip(words).enumerate() {
        let left = inner.left() + each * n as f32;
        let sign = pos2(left + 22.0, first + 22.0);
        ui.painter().circle_filled(sign, 22.0, accent().gamma_multiply(0.14));
        icons::draw(ui.painter(), Rect::from_center_size(sign, vec2(20.0, 20.0)), icon, accent());
        if n + 1 < steps.len() {
            let line = [pos2(sign.x + 32.0, sign.y), pos2(left + each - 10.0, sign.y)];
            ui.painter().extend(egui::Shape::dashed_line(&line, stroke(1.2, accent().gamma_multiply(0.45)), 5.0, 5.0));
        }
        let y = first + 44.0 + 12.0;
        ui.painter().text(pos2(left, y + 6.0), Align2::LEFT_CENTER, format!("{}  {title}", n + 1), FontId::proportional(13.5), TEXT());
        ui.painter().galley(pos2(left, y + 20.0), words, MUTED());
    }
}

fn new_card(ui: &mut Ui, rect: Rect, chosen: bool) -> bool {
    let response = named(ui.interact(rect, ui.id().with("new pc"), Sense::click()), "Add a PC").on_hover_cursor(egui::CursorIcon::PointingHand);
    let near = ui.ctx().animate_bool_with_time(response.id, response.hovered() || chosen, 0.12);
    let ink = lerp_color(MUTED(), accent(), near);
    let edge = rect.shrink(1.0);
    let corners = [edge.left_top(), edge.right_top(), edge.right_bottom(), edge.left_bottom(), edge.left_top()];
    ui.painter().rect_filled(rect, 11.0, accent().gamma_multiply(0.05 * near));
    ui.painter().extend(egui::Shape::dashed_line(&corners, stroke(1.2, ink.gamma_multiply(0.7)), 6.0, 5.0));
    let middle = rect.center();
    ui.painter().circle_filled(middle - vec2(0.0, 24.0), 19.0, ink.gamma_multiply(0.16));
    icons::draw(ui.painter(), Rect::from_center_size(middle - vec2(0.0, 24.0), vec2(16.0, 16.0)), Icon::Plus, ink);
    ui.painter().text(middle + vec2(0.0, 12.0), Align2::CENTER_CENTER, "Add a PC", FontId::proportional(13.5), TEXT());
    ui.painter().text(middle + vec2(0.0, 31.0), Align2::CENTER_CENTER, "Windows or Linux, in your own network", FontId::proportional(10.5), MUTED());
    response.clicked()
}

// ---- the chosen one -------------------------------------------------------------------------

fn details(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, others: &[Peer], seen: &[Seen]) {
    ui.spacing_mut().item_spacing.y = 6.0;
    match view.chosen.clone() {
        Chosen::New => add_one(ui, cx, state, view, others),
        Chosen::ThisPc => {
            show_this(ui, cx, state, view);
            ui.add_space(4.0);
            numbers(ui, &view.own);
        }
        Chosen::Other(address) => {
            let Some((peer, seen)) = others.iter().zip(seen).find(|(peer, _)| peer.address == address) else { return };
            another(ui, cx, state, view, peer, seen);
            if seen.vitals.is_some() {
                numbers(ui, seen);
            }
        }
    }
}

fn another(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, peer: &Peer, seen: &Seen) {
    if let Link::Trouble(trouble) = &seen.link {
        notice(ui, Icon::Warn, AMBER, trouble.words());
    }
    let mut facts = vec![("Address", peer.address.clone())];
    if let Some(vitals) = &seen.vitals {
        facts.insert(0, ("Its name", vitals.host.clone()));
        facts.push(("Processor", format!("{}, {} threads", vitals.processor, vitals.cores)));
        facts.push(("System", vitals.system.clone()));
        facts.push(("Pulse", vitals.pulse.clone()));
        if seen.link != Link::Live {
            facts.push(("Last heard", when::friendly(seen.at, cx.snap.t_unix, cx.utc_offset)));
        }
    }
    fact_rows(ui, &facts, 1, 72.0);
    let typed = view.naming.get_or_insert_with(|| (peer.address.clone(), peer.name.clone()));
    if typed.0 != peer.address {
        *typed = (peer.address.clone(), peer.name.clone());
    }
    let mut changed = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let own = seen.vitals.as_ref().map_or("a name", |vitals| vitals.host.as_str()).to_owned();
        let field = ui.add(egui::TextEdit::singleline(&mut typed.1).hint_text(hint(&own)).desired_width(150.0).char_limit(40));
        if field.on_hover_text("What you call it").lost_focus() && typed.1.trim() != peer.name {
            changed = Some(Some(typed.1.trim().to_owned()));
        }
        if sure_button(ui, Icon::Trash, "Remove", "Really remove it?") {
            changed = Some(None);
        }
    });
    if let Some(change) = changed {
        let mut all = peers::read(&state.settings.peers);
        match change {
            Some(name) => all.iter_mut().filter(|other| other.address == peer.address).for_each(|other| other.name = name.clone()),
            None => all.retain(|other| other.address != peer.address),
        }
        state.settings.peers = peers::write(&all);
        state.actions.settings_changed = true;
    }
}

/// The curves, the graphics cards, the programs, the drives and what is wrong.
fn numbers(ui: &mut Ui, seen: &Seen) {
    let Some(vitals) = &seen.vitals else { return };
    section_icon(ui, Icon::Chart, "THE LAST MINUTES", None);
    let past = |of: usize| -> Vec<f32> { seen.past.iter().map(|point| point[of]).collect() };
    let share = |value: Option<f32>| value.map_or_else(dash, |pct| format!("{pct:.0}%"));
    let traffic = past(3);
    let top = traffic.iter().copied().filter(|v| v.is_finite()).fold(1.0, f32::max) * 1.1;
    let [processor, graphics] = colors(vitals);
    let rows = [
        ("Processor", share(vitals.cpu), past(0), 100.0, processor),
        ("Graphics card", share(vitals.main_card().and_then(|card| card.load)), past(1), 100.0, graphics),
        ("Memory", share(vitals.memory_pct()), past(2), 100.0, PURPLE),
        ("Network", fmt_net_rate(vitals.down + vitals.up), traffic, top, GREEN),
    ];
    for (name, value, values, top, color) in rows {
        // the newest reading stands at the right edge
        let mut padded: VecDeque<f32> = values.into();
        while padded.len() < SHOWN {
            padded.push_front(f32::NAN);
        }
        metric_row_h(ui, 27.0, name, &value, padded.make_contiguous(), top, color);
    }

    if let Some(job) = &vitals.job {
        ui.add_space(4.0);
        section_icon(ui, Icon::Brain, "GPU JOB", None);
        let mut facts = vec![("Job", job.title.clone()), ("Running for", fmt_duration(job.seconds))];
        facts.extend(job.load.map(|load| ("Average load", format!("{load:.0} %"))));
        facts.extend(job.loss.map(|loss| ("Loss", format!("{loss:.4}"))));
        facts.extend(job.left_s.map(|left| ("Still to go", format!("about {}", fmt_duration(left)))));
        fact_rows(ui, &facts, if ui.available_width() > 360.0 { 2 } else { 1 }, 80.0);
    }
    if !vitals.cards.is_empty() {
        ui.add_space(4.0);
        section_icon(ui, Icon::Card, "GRAPHICS CARDS", None);
        for card in &vitals.cards {
            let memory = if card.total > 0 { format!("{} of {}", fmt_bytes(card.used), fmt_bytes(card.total)) } else { String::new() };
            let words = together([card.celsius.map_or(String::new(), |celsius| fmt_temp(celsius, 0)), card.watts.map_or(String::new(), |watts| format!("{watts:.0} W")), memory]);
            graphics_card(ui, &card.name, &words, &share(card.load), card.load, card.maker.color(CYAN));
        }
    }
    if !vitals.findings.is_empty() {
        ui.add_space(4.0);
        section_icon(ui, Icon::Search, "WHAT PULSE FOUND THERE", None);
        for (level, title, text) in &vitals.findings {
            let color = [BLUE, AMBER, RED][(*level).min(2) as usize];
            notice(ui, if *level == 0 { Icon::Info } else { Icon::Warn }, color, &if text.is_empty() { title.clone() } else { format!("{title}\n{text}") });
        }
    }
    if !vitals.programs.is_empty() {
        ui.add_space(4.0);
        section_icon(ui, Icon::List, "BUSIEST PROGRAMS", Some("CPU \u{b7} GPU \u{b7} memory"));
        for program in &vitals.programs {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
            let numbers = [(fmt_bytes(program.memory), PURPLE), (format!("{:.0}%", program.gpu), graphics), (format!("{:.1}%", program.cpu), processor)];
            let mut x = line.right();
            for (n, (value, color)) in numbers.into_iter().enumerate() {
                ui.painter().text(pos2(x, line.center().y), Align2::RIGHT_CENTER, value, FontId::monospace(10.5), color);
                x -= if n == 0 { 74.0 } else { 48.0 };
            }
            let (shown, font) = fit_text(ui.painter(), &program.name, 11.0, 9.5, x - line.left() - 4.0, TEXT());
            ui.painter().text(line.left_center(), Align2::LEFT_CENTER, shown, font, TEXT());
        }
    }
    if !vitals.drives.is_empty() {
        ui.add_space(4.0);
        section_icon(ui, Icon::Disk, "DRIVES", None);
        for drive in vitals.drives.iter().filter(|drive| drive.total > 0) {
            let used = 1.0 - drive.free as f32 / drive.total as f32;
            let color = if used > 0.95 { RED } else if used > 0.88 { AMBER } else { TEAL };
            hbar(ui, &drive.name, &format!("{} free of {}", fmt_bytes(drive.free), fmt_bytes(drive.total)), Some(used), color);
        }
    }
}

/// Its name with the rest of its numbers behind it, and its load as a bar underneath.
fn graphics_card(ui: &mut Ui, name: &str, about: &str, load: &str, share: Option<f32>, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let painter = ui.painter();
    let y = rect.top() + 7.0;
    let value = painter.text(pos2(rect.right(), y), Align2::RIGHT_CENTER, load, FontId::monospace(11.5), TEXT());
    let room = value.left() - rect.left() - 8.0;
    let (shown, font) = fit_text(painter, name, 11.5, 10.0, room, TEXT());
    let name = painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, shown, font, TEXT());
    let left = value.left() - name.right() - 18.0;
    if left > 40.0 {
        let (shown, font) = fit_text(painter, about, 10.5, 9.0, left, MUTED());
        painter.text(pos2(name.right() + 10.0, y), Align2::LEFT_CENTER, shown, font, MUTED());
    }
    let bar = Rect::from_min_max(pos2(rect.left(), rect.top() + 17.0), pos2(rect.right(), rect.top() + 21.0));
    painter.rect_filled(bar, 2.0, TRACK());
    if let Some(share) = share.map(|pct| (pct / 100.0).clamp(0.0, 1.0)).filter(|share| *share > 0.0) {
        painter.rect_filled(Rect::from_min_size(bar.min, vec2((bar.width() * share).max(4.0), 4.0)), 2.0, color);
    }
}

/// The switch that lets the other PCs see this one, the code, and who looks.
fn show_this(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    let set = &mut state.settings;
    let mut on = set.share_on;
    if switch_row(ui, &mut on, "Show this PC to my other PCs", "Only to PCs in your own network that know the code. They can look, not change anything.") {
        if on && secret::read_code(&set.share_code).is_none() {
            set.share_code = secret::new_code().unwrap_or_default();
        }
        set.share_on = on;
        state.actions.settings_changed = true;
    }
    if !set.share_on {
        return;
    }
    let status = share::status();
    if let Some(why) = &status.trouble {
        notice(ui, Icon::Warn, AMBER, why);
    }
    let code = set.share_code.clone();
    egui::Frame::new().fill(faint(5)).corner_radius(9.0).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new("THE CODE OF THIS PC").size(9.5).color(accent()));
        ui.label(RichText::new(&code).monospace().size(22.0).color(TEXT()));
        let addresses: Vec<String> = cx.snap.adapters.iter().filter(|a| a.up && !a.gateways.is_empty()).flat_map(|a| a.networks.iter().map(|(ip, _)| ip.to_string())).collect();
        let place = if addresses.is_empty() { "no network at the moment".to_owned() } else { addresses.join(" or ") };
        small(ui, &format!("Address: {place}{}", if set.share_port == share::PORT { String::new() } else { format!(", port {}", set.share_port) }));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let just_copied = cx.snap.t_unix - view.copied < 3.0;
            if ghost_button(ui, Some(if just_copied { Icon::Check } else { Icon::Doc }), if just_copied { "Copied" } else { "Copy" }, accent()).clicked() {
                ui.ctx().copy_text(code.clone());
                view.copied = cx.snap.t_unix;
            }
            if sure_button(ui, Icon::Refresh, "New code", "The old one stops working") {
                set.share_code = secret::new_code().unwrap_or_default();
                state.actions.settings_changed = true;
            }
        });
    });
    for (n, words) in ["On the other PC open Pulse, click its name at the top left and choose \"Add a PC\".", "Pick this PC there and type the code."].iter().enumerate() {
        numbered(ui, n + 1, words);
    }
    if !status.viewers.is_empty() {
        notice(ui, Icon::Eye, BLUE, &format!("At this moment {} looks at this PC.", status.viewers.join(" and ")));
    }
    let_in(ui, cx, view, set.share_port);
    ui.add_space(4.0);
    what_is_told(ui);
}

/// What goes over the line, and what never does.
fn what_is_told(ui: &mut Ui) {
    section_icon(ui, Icon::Eye, "WHAT THE OTHER PC SEES", None);
    let told = [
        (Icon::Check, GREEN, "Load, heat and memory of the processor and the graphics cards, the drives, and the traffic in numbers."),
        (Icon::Check, GREEN, "The busiest programs by name, a job on the graphics card, and what Pulse found."),
        (Icon::Block, RED, "No files, no windows, no websites, and nothing that is typed."),
        (Icon::Block, RED, "It can only look: nothing can be started, ended or changed from there."),
    ];
    for (icon, color, words) in told {
        let width = ui.available_width();
        let galley = ui.painter().layout(words.to_owned(), FontId::proportional(11.5), TEXT(), width - 26.0);
        let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y.max(17.0)), Sense::hover());
        icons::draw(ui.painter(), Rect::from_center_size(pos2(rect.left() + 8.5, rect.top() + 8.0), vec2(14.0, 14.0)), icon, color);
        ui.painter().galley(pos2(rect.left() + 25.0, rect.top()), galley, TEXT());
    }
}

/// Windows' firewall keeps everybody out until a rule lets the own network in.
fn let_in(ui: &mut Ui, cx: &TabCtx, view: &mut View, port: u16) {
    if !firewall::AVAILABLE {
        small(ui, &format!("If this PC has a firewall, let port {port} in (TCP and UDP)."));
        return;
    }
    let exe = std::env::current_exe().map(|exe| exe.display().to_string()).unwrap_or_default();
    let open = kept(ui, "port of my pcs", 4.0, || firewall::lets_in(&exe, port));
    if let Some(running) = view.firewall.running() {
        notice(ui, Icon::Shield, accent(), &running);
    } else if !open {
        notice(ui, Icon::Shield, AMBER, "Windows' firewall still keeps the other PCs out. One rule lets them in: only for Pulse, and only from your own network.");
        if action_button(ui, Some(Icon::Shield), "Let them in", accent(), true).on_hover_text("Windows asks you once for administrator rights.").clicked() {
            view.firewall.start(ui.ctx(), &["firewall", "open", &exe, &port.to_string()], "Waiting for Windows \u{2026}", "", |_| {});
        }
    }
    if let Some((false, why)) = view.firewall.said() {
        ui.label(RichText::new(why).size(10.5).color(RED));
    }
    let _ = cx;
}

fn add_one(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, others: &[Peer]) {
    for (n, words) in ["Start Pulse on the other PC, click its name at the top left and switch \"Show this PC to my other PCs\" on. On a Linux server without a screen, run: pulse-system-monitor\u{a0}--share", "Pick it here, or type its address, and type the code it shows."].iter().enumerate() {
        numbered(ui, n + 1, words);
    }
    let search = view.search.lock().map(|search| search.clone()).unwrap_or_default();
    section_icon(ui, Icon::Net, "FOUND IN YOUR NETWORK", None);
    let new: Vec<_> = search.found.iter().filter(|found| !others.iter().any(|peer| peer.address == found.address)).collect();
    if search.under_way {
        notice(ui, Icon::Search, accent(), "Asking who is there \u{2026}");
    } else if new.is_empty() {
        small(ui, "No other Pulse has answered. It has to be shown there first; some networks also keep such questions apart. Its address works all the same.");
    }
    for found in new {
        let picked = view.address == found.address;
        if choice_row(ui, Icon::Tv, &found.host, &found.address, if picked { GREEN } else { accent() }).clicked() {
            view.address.clone_from(&found.address);
        }
    }
    if !search.under_way && ghost_button(ui, Some(Icon::Refresh), "Look again", accent()).clicked() {
        peers::search(&view.search, &cx.snap.adapters, ui.ctx());
    }
    ui.add_space(4.0);
    section_icon(ui, Icon::Plus, "CONNECT", None);
    field_row(ui, "Address", |ui| ui.add(egui::TextEdit::singleline(&mut view.address).hint_text(hint("192.168.0.20")).desired_width(190.0)));
    field_row(ui, "Code", |ui| ui.add(egui::TextEdit::singleline(&mut view.code).hint_text(hint("xxxx-xxxx-xxxx")).font(egui::TextStyle::Monospace).desired_width(190.0)));
    let (address, code) = (peers::read_address(&view.address), secret::read_code(&view.code));
    if action_button(ui, Some(Icon::Plus), "Add it", accent(), address.is_some() && code.is_some()).clicked() {
        if let (Some(address), Some(code)) = (address, code) {
            let mut all = peers::read(&state.settings.peers);
            all.retain(|peer| peer.address != address);
            all.push(Peer { name: String::new(), address: address.clone(), key: secret::hex(&secret::key_of(&code)) });
            state.settings.peers = peers::write(&all);
            state.actions.settings_changed = true;
            (view.address, view.code, view.said) = (String::new(), String::new(), None);
            view.chosen = Chosen::Other(address);
        }
    } else if !view.code.trim().is_empty() && secret::read_code(&view.code).is_none() {
        small(ui, "The code has twelve letters and digits.");
    }
    if let Some((worked, words)) = &view.said {
        ui.label(RichText::new(words).size(10.5).color(if *worked { GREEN } else { RED }));
    }
    ui.add_space(6.0);
    what_is_told(ui);
}

/// Three more PCs for pictures.
#[cfg(feature = "samples")]
mod samples {
    use super::*;
    use crate::share::Trouble;
    use crate::vitals::samples;

    pub fn or(others: Vec<Peer>) -> Vec<Peer> {
        if std::env::var_os("PULSE_SAMPLE_PCS").is_none() {
            return others;
        }
        let peer = |name: &str, address: &str| Peer { name: name.to_owned(), address: address.to_owned(), key: secret::hex(&[1u8; 32]) };
        let all = vec![peer("", "192.168.1.31:47617"), peer("Living room", "192.168.1.40:47617"), peer("", "192.168.1.5:47617"), peer("Old laptop", "192.168.1.77:47617")];
        let Ok(mut hub) = peers::hub().lock() else { return all };
        if hub.is_empty() {
            let now = when::now();
            for (peer, vitals) in all.iter().zip([samples::trainer(), samples::living_room(), samples::server()]) {
                let seen = hub.entry(peer.address.clone()).or_default();
                for t in 0..180 {
                    let wave = |speed: f32, much: f32| ((t as f32 * speed).sin() + (t as f32 * speed * 2.7).sin() * 0.4) * much;
                    let mut past = Vitals::clone(&vitals);
                    past.cpu = vitals.cpu.map(|cpu| (cpu + wave(0.13, 6.0)).clamp(1.0, 100.0));
                    past.cards.iter_mut().for_each(|card| card.load = card.load.map(|load| (load + wave(0.21, 1.6)).clamp(0.0, 100.0)));
                    past.down = vitals.down * f64::from(1.0 + wave(0.09, 0.3));
                    seen.take(if t == 179 { Vitals::clone(&vitals) } else { past }, now);
                }
            }
            hub.entry(all[3].address.clone()).or_default().link = Link::Trouble(Trouble::NoAnswer);
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cards_fill_the_room_without_a_hole() {
        // two cards: beside each other, as tall as a card gets
        assert_eq!(grid_of(2, 922.0, 590.0), (2, vec2(456.0, CARD_TALL)));
        // four cards: two by two rather than three and one
        assert_eq!(grid_of(4, 922.0, 590.0), (2, vec2(456.0, 290.0)));
        assert_eq!(grid_of(6, 922.0, 590.0), (3, vec2(300.0, 290.0)));
        // more than the room holds: their smallest size, and the list scrolls
        assert_eq!(grid_of(9, 922.0, 400.0), (3, vec2(300.0, CARD_H)));
        assert_eq!(grid_of(6, 830.0, 0.0), (2, vec2(410.0, CARD_H)));
        assert_eq!(grid_of(3, 280.0, 0.0), (1, vec2(280.0, CARD_H)));
    }

    #[test]
    fn the_title_counts_the_others() {
        let peer = |n: u8| Peer { name: String::new(), address: format!("10.0.0.{n}:47617"), key: secret::hex(&[n; 32]) };
        assert_eq!(button_words("DESK", ""), "DESK  \u{b7}  my PCs");
        assert_eq!(button_words("DESK", &peers::write(&[peer(1)])), "DESK  \u{b7}  and 1 PC");
        assert_eq!(button_words("DESK", &peers::write(&[peer(1), peer(2)])), "DESK  \u{b7}  and 2 PCs");
        let mut seen = Seen::default();
        assert_eq!(name_of(&peer(1), &seen), "10.0.0.1:47617");
        seen.vitals = Some(std::sync::Arc::new(crate::vitals::samples::trainer()));
        assert_eq!(name_of(&peer(1), &seen), "TRAINER");
        assert_eq!(name_of(&Peer { name: "Big one".to_owned(), ..peer(1) }, &seen), "Big one");
    }
}
