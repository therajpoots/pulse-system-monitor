//! Privacy tab: which program used the camera, the microphone and the location, when and for how
//! long, and which of the running programs deserve a second look. On Windows two more pages tell
//! where the data of this PC went and which ways lead into it (`tabs_trail`).

use std::path::Path;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense as Touch, Ui};

use crate::alerts::Level;
use crate::chart::{self, Readout};
use crate::dashboard::panel;
use crate::finder::{self, Finder};
use crate::icons::{self, Icon};
use crate::privacy::{self, Sense, Use};
use crate::program_panel::{menu_line, menu_row};
use crate::settings::UserSettings;
use crate::sources::{sensors, signature, win};
use crate::table::{numbers, words, Clicks, Column, Table};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_alerts::level_color;
use crate::tabs_processes::nothing_to_show;
use crate::tabs_screen::spoken;
use crate::theme::*;
use crate::trust::{self, Look, Seal};
use crate::when;
use crate::widgets::*;
use crate::{appicon, zoom};

const BETWEEN: f32 = 10.0;
const DAY_S: f64 = 86_400.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Span {
    Day,
    Week,
    Month,
    Year,
}

impl Span {
    const ALL: [(Span, &'static str); 4] = [(Span::Day, "24 hours"), (Span::Week, "7 days"), (Span::Month, "30 days"), (Span::Year, "a year")];

    fn seconds(self) -> f64 {
        match self {
            Span::Day => DAY_S,
            Span::Week => 7.0 * DAY_S,
            Span::Month => 30.0 * DAY_S,
            Span::Year => 365.0 * DAY_S,
        }
    }

    /// A week, or longer when nothing has happened for that long.
    fn with_something(uses: &[Use], now: f64) -> Span {
        let newest = uses.iter().map(|used| used.until.unwrap_or(now)).fold(0.0, f64::max);
        [Span::Week, Span::Month, Span::Year].into_iter().find(|span| now - newest < span.seconds()).unwrap_or(Span::Week)
    }
}

/// The pages of the tab. Linux has only the first one.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sheet {
    Senses,
    #[default]
    Trail,
    Ways,
}

/// The buttons that turn the pages, in front of the others of a page.
#[cfg(windows)]
pub(crate) fn sheets(ui: &mut Ui, sheet: &mut Sheet) {
    let open = crate::waysin::hub().report.as_ref().map_or(0, |report| report.open().count());
    let ways = if open > 0 { format!("Ways into this PC, {open} open") } else { "Ways into this PC".to_owned() };
    let all = [(Sheet::Trail, Icon::Data, "Where your data goes"), (Sheet::Senses, Icon::Camera, "Camera and microphone"), (Sheet::Ways, Icon::Key, ways.as_str())];
    for (page, icon, name) in all {
        if pill_button(ui, Some(icon), name, *sheet == page, accent()).clicked() {
            *sheet = page;
        }
    }
}

pub struct View {
    #[cfg(windows)]
    sheet: Sheet,
    #[cfg(windows)]
    trail: crate::tabs_trail::Page,
    span: Span,
    /// Only what was used, or only one program.
    sense: Option<Sense>,
    chosen: Option<String>,
    /// The program worth a look that is unfolded.
    open: Option<String>,
    /// Copies of what is known, renewed when something has changed.
    uses: Vec<Use>,
    uses_of: Option<u64>,
    looks: Vec<Look>,
    looks_of: Option<u64>,
    /// Running program files, the ones with a valid signature, and the ones still to be read.
    counts: (usize, usize, usize),
    woken: bool,
}

impl Default for View {
    fn default() -> Self {
        View {
            #[cfg(windows)]
            sheet: Sheet::default(),
            #[cfg(windows)]
            trail: Default::default(),
            span: Span::Week,
            sense: None,
            chosen: None,
            open: None,
            uses: Vec::new(),
            uses_of: None,
            looks: Vec::new(),
            looks_of: None,
            counts: (0, 0, 0),
            woken: false,
        }
    }
}

impl View {
    /// Opens the page of this name ("trail", "ways" or "senses").
    pub fn show(&mut self, _page: &str) {
        #[cfg(windows)]
        {
            self.sheet = match _page {
                "ways" => Sheet::Ways,
                "senses" => Sheet::Senses,
                _ => Sheet::Trail,
            };
        }
    }

    /// Called now and then, also while Pulse is hidden.
    pub fn rest(&mut self, _now: f64) {
        #[cfg(windows)]
        self.trail.rest(_now);
    }

    /// Opens the page with the places, for one program if there is one; it stands in the list then, too.
    pub fn trail_of(&mut self, _ctx: &egui::Context, _family: Option<String>) {
        self.show("trail");
        #[cfg(windows)]
        if _family.is_some() {
            finder::clear(_ctx, crate::tabs_trail::PROGRAMS);
            self.trail.view.chosen = _family;
        }
    }

    fn follow(&mut self) {
        if let Ok(state) = privacy::hub().lock() {
            if self.uses_of != Some(state.version) {
                self.uses_of = Some(state.version);
                self.uses.clone_from(&state.book.uses);
            }
        }
        if let Ok(state) = trust::hub().lock() {
            if self.looks_of != Some(state.version) {
                self.looks_of = Some(state.version);
                self.looks.clone_from(&state.looks);
                self.counts = (state.running, state.signed, state.waiting);
            }
        }
        if self.chosen.as_ref().is_some_and(|program| !self.uses.iter().any(|used| used.program == *program)) {
            self.chosen = None;
        }
        if !self.woken {
            self.woken = true;
            self.span = Span::with_something(&self.uses, when::now());
            trust::wake();
        }
    }

    fn shows(&self, used: &Use) -> bool {
        self.sense.is_none_or(|sense| sense == used.sense)
    }

    /// The same for the list, which follows the chosen program.
    fn lists(&self, used: &Use) -> bool {
        self.shows(used) && self.chosen.as_ref().is_none_or(|program| *program == used.program)
    }

    fn unknown<'a>(&'a self, set: &'a UserSettings) -> impl Iterator<Item = &'a Look> {
        self.looks.iter().filter(|look| !privacy::is_known(set, &look.path))
    }
}

fn color_of(sense: Sense) -> Color32 {
    match sense {
        Sense::Camera => PINK,
        Sense::Microphone => ORANGE,
        Sense::Place => BLUE,
    }
}

/// "camera, microphone and location", or what of it can be watched here.
fn watched() -> &'static str {
    if sensors::listed() { "camera, microphone and location" } else { "camera and microphone" }
}

fn is_file(program: &str) -> bool {
    program.contains(['\\', '/'])
}

pub fn privacy_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.clone();
    let mut view = std::mem::take(&mut state.privacy);
    #[cfg(windows)]
    {
        // how many ways are open stands on every page
        let every = if view.sheet == Sheet::Ways { 60.0 } else { 900.0 };
        crate::waysin::keep_fresh(ui.ctx(), cx.snap, cx.utc_offset, every);
        let mut sheet = view.sheet;
        match sheet {
            Sheet::Senses => {}
            Sheet::Trail => crate::tabs_trail::trail_page(ui, cx, state, &mut view.trail, &mut sheet),
            Sheet::Ways => crate::tabs_trail::ways_page(ui, cx, state, &mut sheet),
        }
        if view.sheet != Sheet::Senses {
            view.sheet = sheet;
            // a menu of the page may have asked for another one
            state.privacy = view;
            state.actions.settings_changed |= state.settings != before;
            return;
        }
    }
    view.follow();
    card(ui, |ui| hero(ui, cx, &state.settings, &mut view));
    ui.add_space(BETWEEN);
    if cx.fit {
        in_view(ui, cx, state, &mut view);
    } else {
        card(ui, |ui| {
            section_icon(ui, Icon::Clock, "WHO AND WHEN", Some(watched()));
            lanes(ui, cx, &mut view, 210.0);
        });
        ui.add_space(BETWEEN);
        let columns = tabs::columns(cx, ui.available_width()).min(3);
        let mut flow = Flow::with_fit(ui, columns, None, 41);
        flow.card(|ui| {
            section_icon(ui, Icon::List, "LAST USES", None);
            let height = Table::natural(view.uses.iter().filter(|used| view.shows(used)).count().max(4), 12, false);
            last_uses(ui, cx, &mut state.settings, &mut view, height);
        });
        if signature::AVAILABLE {
            flow.card(|ui| {
                section_icon(ui, Icon::Shield, "PROGRAMS WORTH A LOOK", None);
                looks(ui, cx, state, &mut view, 420.0);
            });
        }
        flow.card(|ui| {
            section_icon(ui, Icon::Sliders, "WATCHING", None);
            ui.spacing_mut().item_spacing.y = 6.0;
            watching(ui, &mut state.settings, &view);
        });
    }
    state.privacy = view;
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

/// Everything at once, without scrolling the page.
fn in_view(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Touch::hover());
    let (top, below) = area.split_top_bottom_at_y(area.top() + (area.height() * 0.40).clamp(150.0, 330.0));
    let top = top.with_max_y(top.max.y - BETWEEN);
    panel(ui, top, "WHO AND WHEN", Some(watched()), |ui| {
        let height = ui.available_height();
        lanes(ui, cx, view, height);
    });
    let shares: &[f32] = if signature::AVAILABLE { &[0.34, 0.37, 0.29] } else { &[0.6, 0.4] };
    let room = below.width() - BETWEEN * (shares.len() as f32 - 1.0);
    let mut left = below.left();
    let mut place = |share: f32| {
        let rect = Rect::from_min_size(pos2(left, below.top()), vec2((room * share).floor(), below.height()));
        left = rect.right() + BETWEEN;
        rect
    };
    panel(ui, place(shares[0]), "LAST USES", None, |ui| {
        let height = ui.available_height();
        last_uses(ui, cx, &mut state.settings, view, height);
    });
    if signature::AVAILABLE {
        panel(ui, place(shares[1]), "PROGRAMS WORTH A LOOK", None, |ui| {
            let height = ui.available_height();
            looks(ui, cx, state, view, height);
        });
    }
    panel(ui, place(shares[shares.len() - 1]), "WATCHING", None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "privacy_watching", height, |ui| spread_rows(ui, "privacy_watching", height - 8.0, 6.0, 20.0, |ui| watching(ui, &mut state.settings, view)));
    });
}

// ---- the band at the top ------------------------------------------------------------------

/// "the camera and the microphone"
fn things(senses: &[Sense]) -> String {
    let names: Vec<String> = senses.iter().map(|sense| format!("the {}", sense.name().to_lowercase())).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

/// The programs that use something at this moment, each with what it uses and since when.
fn using(uses: &[Use]) -> Vec<(&str, Vec<Sense>, f64)> {
    let mut now: Vec<(&str, Vec<Sense>, f64)> = Vec::new();
    for used in uses.iter().filter(|used| used.until.is_none()) {
        match now.iter_mut().find(|(name, ..)| *name == used.name) {
            Some((_, senses, since)) => {
                if !senses.contains(&used.sense) {
                    senses.push(used.sense);
                }
                *since = since.min(used.since);
            }
            None => now.push((&used.name, vec![used.sense], used.since)),
        }
    }
    now.iter_mut().for_each(|(_, senses, _)| senses.sort());
    now
}

fn sentence(cx: &TabCtx, set: &UserSettings, uses: &[Use]) -> String {
    let now = cx.snap.t_unix;
    let mut words = String::new();
    for (name, senses, since) in using(uses) {
        words += &format!("{name} uses {} since {}. ", things(&senses), when::time(since, cx.utc_offset));
    }
    if words.is_empty() {
        words = match uses.iter().filter(|used| used.sense != Sense::Place).max_by(|a, b| a.since.total_cmp(&b.since)) {
            Some(last) => {
                let long = last.seconds(now) as f32;
                let long = if long >= 1.0 { format!(", for {}", spoken(long)) } else { String::new() };
                format!("Nobody watches or listens right now. The last one Pulse knows of was {}, which used {} {}{long}. ", last.name, things(&[last.sense]), when::friendly(last.since, now, cx.utc_offset))
            }
            None if set.privacy_on => "Nobody watches or listens right now. From now on every use is written down here. ".to_owned(),
            None => String::new(),
        };
    }
    if !set.privacy_on {
        words += "Pulse does not write anything down: it is switched off under \"Watching\".";
    }
    words
}

fn hero(ui: &mut Ui, cx: &TabCtx, set: &UserSettings, view: &mut View) {
    let now = cx.snap.t_unix;
    let midnight = (when::day_number(now, cx.utc_offset) as f64) * DAY_S - cx.utc_offset as f64;
    let busy: Vec<Sense> = Sense::ALL.into_iter().filter(|sense| *sense != Sense::Place && view.uses.iter().any(|used| used.sense == *sense && used.until.is_none())).collect();
    let color = busy.first().map_or(GREEN, |sense| color_of(*sense));
    let seconds = |sense: Sense| view.uses.iter().filter(|used| used.sense == sense).map(|used| (used.until.unwrap_or(now) - used.since.max(midnight)).max(0.0)).sum::<f64>() as f32;
    let mut programs: Vec<&str> = view.uses.iter().filter(|used| used.until.is_none_or(|until| now - until < 7.0 * DAY_S)).map(|used| used.program.as_str()).collect();
    programs.sort_unstable();
    programs.dedup();
    let worst = view.unknown(set).map(|look| look.weight).max().unwrap_or(0);
    let count = view.unknown(set).count();
    let mut tiles: Vec<(String, &str, Color32, &str)> = vec![
        (spoken(seconds(Sense::Camera)), "camera today", color_of(Sense::Camera), "How long programs used the camera since midnight."),
        (spoken(seconds(Sense::Microphone)), "microphone today", color_of(Sense::Microphone), "How long programs used the microphone since midnight, all of them added up."),
        (programs.len().to_string(), "programs in 7 days", PURPLE, "Programs that used one of them in the last seven days."),
    ];
    if signature::AVAILABLE {
        let color = if worst >= 6 { RED } else if worst >= 4 { AMBER } else { GREEN };
        tiles.push((count.to_string(), "worth a look", color, "Programs without a valid signature that run, or ran in the last seven days, and that you have not marked as known."));
    }
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            eye(ui, 84.0, color, &busy);
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 110.0;
            let wide = ui.available_width() > 900.0;
            let text_w = if wide { ui.available_width() - tiles.len() as f32 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Privacy").size(18.0).strong().color(TEXT()));
                        match busy[..] {
                            [] => status_pill(ui, "nobody is watching", GREEN, false),
                            [one] => status_pill(ui, &format!("{} on", one.name().to_lowercase()), color, true),
                            _ => status_pill(ui, "camera and microphone on", color, true),
                        };
                    });
                    ui.add(egui::Label::new(RichText::new(sentence(cx, set, &view.uses)).size(11.5).color(MUTED())).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (value, caption, color, tip) in &tiles {
                        number_tile(ui, TILE, value, caption, *color).on_hover_text(*tip);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                #[cfg(windows)]
                {
                    sheets(ui, &mut view.sheet);
                    ui.add_space(8.0);
                }
                for (span, name) in Span::ALL {
                    if pill_button(ui, None, name, view.span == span, accent()).clicked() {
                        view.span = span;
                    }
                }
                ui.add_space(8.0);
                for sense in privacy::senses().iter().copied() {
                    let tip = format!("Shows only the uses of {}. A second click shows all again.", things(&[sense]));
                    if chip(ui, sense, view.sense == Some(sense)).on_hover_text(tip).clicked() {
                        view.sense = if view.sense == Some(sense) { None } else { Some(sense) };
                    }
                }
                if let Some(program) = &view.chosen {
                    let name = view.uses.iter().find(|used| used.program == *program).map_or("", |used| used.name.as_str());
                    if ghost_button(ui, Some(Icon::Close), &format!("only {name}"), accent()).clicked() {
                        view.chosen = None;
                    }
                }
            });
        });
    });
}

/// The sign of the page; it is awake while something is in use.
fn eye(ui: &mut Ui, size: f32, color: Color32, busy: &[Sense]) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Touch::hover());
    let painter = ui.painter();
    let (center, radius) = (rect.center(), size / 2.0 - 4.0);
    painter.circle_filled(center, radius, color.gamma_multiply(0.12));
    painter.circle_stroke(center, radius, stroke(3.0, color.gamma_multiply(0.55)));
    if !busy.is_empty() && animations() {
        let wave = (ui.input(|i| i.time) as f32 * 0.6).fract();
        painter.circle_stroke(center, radius * (0.55 + 0.42 * wave), stroke(1.5, color.gamma_multiply(0.5 * (1.0 - wave))));
        anim_tick(ui.ctx());
    }
    let sign = |middle: egui::Pos2, side: f32, icon: Icon, color: Color32| icons::draw(painter, Rect::from_center_size(middle, vec2(side, side)), icon, color);
    match busy[..] {
        [] => sign(center, size * 0.42, Icon::Eye, color),
        [one] => sign(center, size * 0.38, one.icon(), color),
        [first, second, ..] => {
            sign(center - vec2(size * 0.17, 0.0), size * 0.28, first.icon(), color_of(first));
            sign(center + vec2(size * 0.17, 0.0), size * 0.28, second.icon(), color_of(second));
        }
    }
}

/// A button in the colour of what it stands for: the key to the colours, and a filter.
fn chip(ui: &mut Ui, sense: Sense, selected: bool) -> egui::Response {
    let color = color_of(sense);
    let ink = if selected { Color32::BLACK } else { TEXT() };
    let galley = ui.painter().layout_no_wrap(sense.name().to_owned(), FontId::proportional(11.5), ink);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 37.0, 24.0), Touch::click());
    let back = match (selected, response.hovered()) {
        (true, _) => color,
        (false, true) => color.gamma_multiply(0.26),
        _ => color.gamma_multiply(0.13),
    };
    ui.painter().rect_filled(rect, 8.0, back);
    icons::draw(ui.painter(), Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(14.0, 14.0)), sense.icon(), if selected { ink } else { color });
    ui.painter().galley(pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    named(response, sense.name()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ---- the time line ------------------------------------------------------------------------

/// One program and its uses within the span.
struct Lane<'a> {
    program: &'a str,
    name: &'a str,
    uses: Vec<&'a Use>,
    seconds: f64,
}

fn lanes_of<'a>(view: &'a View, from: f64, now: f64) -> Vec<Lane<'a>> {
    let mut lanes: Vec<Lane> = Vec::new();
    for used in view.uses.iter().filter(|used| view.shows(used) && used.until.unwrap_or(now) >= from) {
        let seconds = used.until.unwrap_or(now) - used.since.max(from);
        match lanes.iter_mut().find(|lane| lane.program == used.program) {
            Some(lane) => {
                lane.uses.push(used);
                lane.seconds += seconds;
                lane.name = &used.name;
            }
            None => lanes.push(Lane { program: &used.program, name: &used.name, uses: vec![used], seconds }),
        }
    }
    let busy = |lane: &Lane| lane.uses.iter().any(|used| used.until.is_none());
    lanes.sort_by(|a, b| busy(b).cmp(&busy(a)).then(b.seconds.total_cmp(&a.seconds)).then_with(|| a.name.cmp(b.name)));
    lanes
}

fn lanes(ui: &mut Ui, cx: &TabCtx, view: &mut View, height: f32) {
    const AXIS: f32 = 18.0;
    let now = cx.snap.t_unix;
    let from = now - view.span.seconds();
    let lanes = lanes_of(view, from, now);
    if lanes.is_empty() {
        let all = things(privacy::senses()).replace(" and ", " or ");
        let (title, text) = match (view.uses.is_empty(), view.sense) {
            (true, _) => ("Nothing yet", format!("As soon as a program uses {all}, it appears here with the time.")),
            (false, Some(sense)) => (if sense == Sense::Place { "Nobody asked for the location" } else { "Not used" }, "Not in this time. Choose a longer one, or another kind.".to_owned()),
            _ => ("Not used", format!("Pulse saw no program use {all} in this time.")),
        };
        nothing_to_show(ui, Icon::Eye, title, &text);
        return;
    }
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height.max(80.0)), Touch::hover());
    let names_w = (area.width() * 0.16).clamp(104.0, 190.0);
    let plot = Rect::from_min_max(pos2(area.left() + names_w, area.top()), pos2(area.right() - 10.0, area.bottom() - AXIS));
    let x_of = |t: f64| plot.left() + ((t - from) / (now - from)) as f32 * plot.width();
    let painter = ui.painter();
    painter.rect_filled(area.with_max_y(plot.bottom()), 6.0, chart_bg());
    for (t, label) in chart::time_ticks(from, now, cx.utc_offset, plot.width()) {
        let x = x_of(t);
        painter.vline(x, plot.y_range(), stroke(1.0, grid_color()));
        let galley = painter.layout_no_wrap(label, FontId::proportional(9.5), DIM());
        let left = (x - galley.size().x / 2.0).min(area.right() - galley.size().x);
        painter.galley(pos2(left, area.bottom() - 14.0), galley, DIM());
    }
    let row = (plot.height() / lanes.len() as f32).clamp(24.0, 40.0);
    let mut clicked = None;
    let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(area.with_max_y(plot.bottom())).layout(Layout::top_down(Align::Min)));
    let mut told: Option<(&Use, f32)> = None;
    zoom::scroll(&mut inside, "privacy_lanes", plot.height(), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (n, lane) in lanes.iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(area.width() - 10.0, row), Touch::click());
            let chosen = view.chosen.as_deref() == Some(lane.program);
            let painter = ui.painter();
            if chosen {
                painter.rect_filled(rect.shrink2(vec2(2.0, 1.0)), 6.0, accent().gamma_multiply(0.16));
            } else if response.hovered() {
                painter.rect_filled(rect.shrink2(vec2(2.0, 1.0)), 6.0, faint(9));
            } else if n % 2 == 1 {
                painter.rect_filled(rect.shrink2(vec2(2.0, 1.0)), 6.0, faint(3));
            }
            let faded = view.chosen.is_some() && !chosen;
            let ink = if faded { DIM() } else { TEXT() };
            appicon::draw_file(ui, Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), vec2(16.0, 16.0)), lane.program, lane.name);
            let (name, font) = fit_text(painter, lane.name, 11.5, 9.5, names_w - 36.0, ink);
            painter.text(pos2(rect.left() + 28.0, rect.center().y), Align2::LEFT_CENTER, name, font, ink);
            // what a program used at the same time stands in lines below each other
            let kinds: Vec<Sense> = Sense::ALL.into_iter().filter(|sense| lane.uses.iter().any(|used| used.sense == *sense)).collect();
            let room = (row - 8.0).min(24.0);
            let part = room / kinds.len() as f32;
            for used in &lane.uses {
                let line = kinds.iter().position(|sense| *sense == used.sense).unwrap_or(0) as f32;
                let top = rect.center().y - room / 2.0 + line * part;
                let (left, right) = (x_of(used.since.max(from)), x_of(used.until.unwrap_or(now)));
                let bar = Rect::from_min_max(pos2(left, top + 0.75), pos2(right.max(left + 3.0), top + part - 0.75));
                let color = color_of(used.sense);
                painter.rect_filled(bar, 2.5_f32.min(bar.width() / 2.0), if faded { color.gamma_multiply(0.35) } else { color });
                if used.until.is_none() && !faded {
                    let glow = if animations() { (ui.input(|i| i.time) * 2.4).sin() as f32 * 0.5 + 0.5 } else { 0.5 };
                    painter.circle_filled(pos2(bar.right(), bar.center().y), 3.0 + 1.5 * glow, color.gamma_multiply(0.9));
                    anim_tick(ui.ctx());
                }
                if let Some(at) = zoom::pointer(ui).filter(|at| bar.expand2(vec2(3.0, 1.5)).contains(*at) && ui.clip_rect().contains(*at)) {
                    told = Some((used, at.x));
                }
            }
            if zoom::single_click(&named(response, lane.name)) {
                clicked = Some(lane.program.to_owned());
            }
        }
    });
    if let Some((used, x)) = told {
        let rows = [
            Readout::plain(used.name.clone(), TEXT()),
            Readout { text: used.sense.name().to_owned(), color: MUTED(), dot: Some(color_of(used.sense)) },
            Readout::plain(time_words(used, now, cx.utc_offset), MUTED()),
        ];
        chart::readout(ui, ui.id().with("privacy_use"), area, x, &rows);
    }
    if let Some(program) = clicked {
        view.chosen = if view.chosen.as_ref() == Some(&program) { None } else { Some(program) };
    }
}

/// "today 14:05 to 15:12, 1 h 7 min"
fn time_words(used: &Use, now: f64, utc_offset: i64) -> String {
    let begun = when::friendly(used.since, now, utc_offset);
    match used.until {
        None => format!("{begun} until now, {}", spoken(used.seconds(now) as f32)),
        Some(until) if until - used.since < 1.0 => begun,
        Some(until) if until - used.since < 60.0 => format!("{begun}, {}", spoken(used.seconds(now) as f32)),
        Some(until) => format!("{begun} to {}, {}", when::time(until, utc_offset), spoken(used.seconds(now) as f32)),
    }
}

// ---- the list of uses ---------------------------------------------------------------------

fn last_uses(ui: &mut Ui, cx: &TabCtx, set: &mut UserSettings, view: &mut View, height: f32) {
    let lines = view.uses.iter().filter(|used| view.lists(used)).count();
    if lines == 0 {
        nothing_to_show(ui, Icon::List, "No use yet", "Every use is listed here with its time.");
        return;
    }
    finder::over(ui, "privacy_uses", "Search a program", lines, height, |ui, find, height| use_lines(ui, cx, set, view, find, height));
}

fn use_lines(ui: &mut Ui, cx: &TabCtx, set: &mut UserSettings, view: &mut View, find: &Finder, height: f32) {
    const COLUMNS: [Column; 4] = [
        words("Program", 0.0, 0, "Click one to see it alone in the time line. The right button of the mouse has more."),
        words("Used", 88.0, 0, "What it used"),
        words("When", 104.0, 1, "When it began"),
        numbers("How long", 74.0, 0, "Nothing here means less than a second"),
    ];
    let now = cx.snap.t_unix;
    let mut uses: Vec<&Use> = view.uses.iter().rev().filter(|used| view.lists(used)).collect();
    if !find.sift(ui, &mut uses, |find, used| find.finds_program(&used.name, &used.program, &[])) {
        return;
    }
    let mut table = Table::new("privacy_uses", &COLUMNS, height);
    table.clicks = Clicks::Choose;
    table.jump = find.jump();
    let answer = table.show(ui, uses.len(), &mut |i, pen| {
        let used = uses[i];
        pen.about((used.sense, used.since.to_bits(), &used.program), view.chosen.as_deref() == Some(used.program.as_str()));
        pen.tip(|| format!("{}\n{}: {}", used.program, used.sense.name(), time_words(used, now, cx.utc_offset)));
        pen.file(&used.program, &used.name, if privacy::is_known(set, &used.program) { "known" } else { "" });
        pen.tag(used.sense.name(), color_of(used.sense));
        pen.text(&when::friendly(used.since, now, cx.utc_offset));
        match used.until {
            None => pen.tag("now", GREEN),
            Some(until) if until - used.since < 1.0 => pen.number(crate::table::NOTHING),
            Some(_) => pen.number(&spoken(used.seconds(now) as f32)),
        }
    });
    let mut known = None;
    for (i, response) in &answer.rows {
        let used = uses[*i];
        response.context_menu(|ui| {
            ui.set_min_width(250.0);
            let is_known = privacy::is_known(set, &used.program);
            let words = if is_known { "Tell me again when it begins" } else { "I know it: no more messages" };
            if menu_row(ui, if is_known { Icon::Bell } else { Icon::Check }, accent(), true, words) {
                known = Some((used.program.clone(), !is_known));
                ui.close_menu();
            }
            if is_file(&used.program) && menu_row(ui, Icon::Folder, AMBER, true, "Show its file") {
                win::show_in_folder(Path::new(&used.program));
                ui.close_menu();
            }
            let page = sensors::settings_page(used.sense);
            if !page.is_empty() {
                menu_line(ui);
                if menu_row(ui, used.sense.icon(), color_of(used.sense), true, &format!("Who may use {}", things(&[used.sense]))) {
                    win::shell_open(page);
                    ui.close_menu();
                }
            }
        });
    }
    let clicked = answer.clicked.map(|i| uses[i].program.clone());
    let entered = find.first().map(|i| uses[i].program.clone());
    if let Some(program) = clicked {
        view.chosen = if view.chosen.as_ref() == Some(&program) { None } else { Some(program) };
    } else if entered.is_some() {
        view.chosen = entered;
    }
    if let Some((program, on)) = known {
        privacy::know(set, &program, on);
    }
}

// ---- programs worth a look ----------------------------------------------------------------

fn looks(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, height: f32) {
    let (running, signed, waiting) = view.counts;
    let lines = view.unknown(&state.settings).count();
    if lines == 0 {
        let (title, text) = match (state.settings.signatures_on, running) {
            (false, _) => ("Not looked at", "Switch \"Check the signatures of programs\" on under \"Watching\".".to_owned()),
            (true, 0) => ("Reading", "Pulse reads the signature of every running program, one after the other.".to_owned()),
            (true, _) if waiting > 0 => ("Reading", format!("{waiting} files are still to be read.")),
            (true, _) => ("Nothing to look at", format!("{signed} of {running} running programs carry a valid signature, and the others you know.")),
        };
        nothing_to_show(ui, Icon::Shield, title, &text);
        return;
    }
    finder::over(ui, "privacy_looks", "Search a program", lines, height, |ui, find, height| look_lines(ui, cx, state, view, find, height));
}

fn look_lines(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, find: &Finder, height: f32) {
    let waiting = view.counts.2;
    let mut list: Vec<Look> = view.unknown(&state.settings).cloned().collect();
    let words = |look: &Look| look.reasons.iter().map(|reason| reason.word()).collect::<Vec<_>>().join(" ");
    if !find.sift(ui, &mut list, |find, look| find.finds_program(&look.name, &look.path, &[&words(look)])) {
        return;
    }
    let mut know = None;
    let mut show_process = None;
    let now = cx.snap.t_unix;
    let mut open = view.open.clone();
    if let Some(at) = find.first() {
        open = Some(list[at].path.clone());
    }
    zoom::scroll(ui, "privacy_looks", height, |ui| {
        if find.jump().is_some() {
            ui.scroll_to_cursor(Some(Align::Min));
        }
        ui.spacing_mut().item_spacing.y = 4.0;
        for look in &list {
            let unfolded = open.as_ref() == Some(&look.path);
            let response = look_row(ui, look, unfolded, now);
            if zoom::single_click(&response) {
                open = if unfolded { None } else { Some(look.path.clone()) };
            }
            if unfolded {
                match look_details(ui, look) {
                    Some(Wish::Know) => know = Some(look.path.clone()),
                    Some(Wish::Process) => show_process = Some(look.path.clone()),
                    None => {}
                }
            }
        }
        if waiting > 0 {
            small(ui, &format!("{waiting} files are still to be read."));
        }
        small(ui, "None of this proves anything bad. It is a list of places to look at first, and no substitute for a virus scanner.");
    });
    view.open = open;
    if let Some(path) = know {
        privacy::know(&mut state.settings, &path, true);
    }
    if let Some(path) = show_process {
        let file = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        state.processes.find(file.strip_suffix(".exe").unwrap_or(file));
        state.actions.open_tab = Some(Tab::Processes);
    }
}

fn look_color(look: &Look) -> Color32 {
    match look.level() {
        Level::Info => MUTED(),
        level => level_color(level),
    }
}

fn look_row(ui: &mut Ui, look: &Look, unfolded: bool, now: f64) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Touch::click());
    let painter = ui.painter();
    let color = look_color(look);
    painter.rect_filled(rect, 8.0, if response.hovered() { HOVER() } else { faint(4) });
    painter.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 6.0), vec2(3.0, rect.height() - 12.0)), 1.5, color);
    appicon::draw_file(ui, Rect::from_center_size(pos2(rect.left() + 23.0, rect.center().y), vec2(22.0, 22.0)), &look.path, &look.name);
    let state = if look.pids.is_empty() { when::ago(look.seen, now) } else { "running".to_owned() };
    let state = painter.layout_no_wrap(state, FontId::proportional(10.0), if look.pids.is_empty() { DIM() } else { GREEN });
    let edge = rect.right() - 24.0 - state.size().x;
    painter.galley(pos2(edge, rect.top() + 13.0 - state.size().y / 2.0), state, DIM());
    // a small arrow that points down while the row is open
    let tip = pos2(rect.right() - 12.0, rect.center().y);
    let arrow = if unfolded { [vec2(-4.0, -2.0), vec2(0.0, 2.5), vec2(4.0, -2.0)] } else { [vec2(-2.0, -4.0), vec2(2.5, 0.0), vec2(-2.0, 4.0)] };
    painter.add(egui::Shape::line(arrow.iter().map(|part| tip + *part).collect(), stroke(1.5, MUTED())));
    let left = rect.left() + 42.0;
    let (name, font) = fit_text(painter, &look.name, 12.0, 10.0, edge - left - 8.0, TEXT());
    painter.text(pos2(left, rect.top() + 13.0), Align2::LEFT_CENTER, name, font, TEXT());
    let why: Vec<String> = look.reasons.iter().map(|reason| reason.word()).collect();
    let (why, font) = fit_text(painter, &why.join(", "), 10.5, 9.5, rect.right() - 24.0 - left, color);
    painter.text(pos2(left, rect.top() + 29.0), Align2::LEFT_CENTER, why, font, color);
    named(response, &look.name).on_hover_cursor(egui::CursorIcon::PointingHand)
}

enum Wish {
    Know,
    Process,
}

fn look_details(ui: &mut Ui, look: &Look) -> Option<Wish> {
    let mut wish = None;
    egui::Frame::new().inner_margin(egui::Margin { left: 42, right: 8, top: 2, bottom: 8 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        for reason in &look.reasons {
            ui.add(egui::Label::new(RichText::new(crate::words::shown(reason.text())).size(11.0).color(TEXT())).wrap());
        }
        if let Seal::Broken(_, signer) = &look.seal {
            if !signer.is_empty() {
                small(ui, &format!("Signed as: {signer}"));
            }
        }
        ui.add(egui::Label::new(RichText::new(&look.path).size(10.5).color(MUTED())).wrap());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if ghost_button(ui, Some(Icon::Folder), "Show the file", accent()).clicked() {
                win::show_in_folder(Path::new(&look.path));
            }
            let tip = "Opens virustotal.com in your browser with the fingerprint (SHA-256) of the file. The file itself is not sent. An answer \"not found\" means that nobody has sent this file there yet.";
            if ghost_button(ui, Some(Icon::Shield), "Ask VirusTotal", accent()).on_hover_text(tip).clicked() {
                trust::ask_the_world(&look.path);
            }
            if ghost_button(ui, Some(Icon::Search), "Search the web", accent()).clicked() {
                let file = look.path.rsplit(['\\', '/']).next().unwrap_or(&look.name);
                win::search_web(&format!("what is {file}"));
            }
            if !look.pids.is_empty() && ghost_button(ui, Some(Icon::List), "In Processes", accent()).on_hover_text("What it uses, and how to end it, limit it or keep it off the internet.").clicked() {
                wish = Some(Wish::Process);
            }
            if action_button(ui, Some(Icon::Check), "I know it", GREEN, true).on_hover_text("It leaves this list, and Pulse sends no messages about it any more.").clicked() {
                wish = Some(Wish::Know);
            }
        });
    });
    wish
}

// ---- what is watched ----------------------------------------------------------------------

/// Tells how many rows it has below the first one.
fn watching(ui: &mut Ui, set: &mut UserSettings, view: &View) -> usize {
    let mut rows = 3;
    let title = if sensors::listed() { "Camera, microphone, location" } else { "Camera and microphone" };
    let text = "Every use is written down on this PC, nothing is sent anywhere. What camera and microphone pick up is never touched.";
    switch_row(ui, &mut set.privacy_on, title, text);
    if !sensors::listed() && set.privacy_on {
        rows += 1;
        small(ui, if cfg!(windows) {
            "This version of Windows keeps its own list to itself. Pulse sees every use that lasts longer than two or three seconds, while it runs."
        } else {
            "Linux keeps no list of this. Pulse sees every use that lasts longer than four seconds, while it runs."
        });
    }
    for (key, title) in [("camera", "Message when the camera starts"), ("microphone", "Message when the microphone starts")] {
        let mut on = set.alert_rules.iter().any(|rule| rule == key);
        if switch_row(ui, &mut on, title, "") {
            crate::settings::toggle(&mut set.alert_rules, key, on);
        }
    }
    if signature::AVAILABLE {
        let (running, signed, _) = view.counts;
        let text = if set.signatures_on && running > 0 { format!("{signed} of {running} running programs carry a valid signature.") } else { "Who made a program, and whether its file was changed since.".to_owned() };
        switch_row(ui, &mut set.signatures_on, "Check the signatures of programs", &text);
        let mut on = set.alert_rules.iter().any(|rule| rule == "suspect");
        if switch_row(ui, &mut on, "Message about programs worth a look", "Once for each, when an unsigned one keeps sending data or a file was changed") {
            crate::settings::toggle(&mut set.alert_rules, "suspect", on);
        }
        rows += 2;
    }
    if !set.known_programs.is_empty() {
        rows += 2;
        known_programs(ui, set);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for sense in privacy::senses().iter().copied() {
            let page = sensors::settings_page(sense);
            if page.is_empty() {
                continue;
            }
            let tip = format!("Opens the page of Windows' settings that says which programs may use {}.", things(&[sense]));
            if ghost_button(ui, Some(sense.icon()), &format!("Who may: {}", sense.name().to_lowercase()), color_of(sense)).on_hover_text(tip).clicked() {
                win::shell_open(page);
            }
        }
        if !view.uses.is_empty() && sure_button(ui, Icon::Trash, "Forget all uses", "Really forget all uses?") {
            privacy::forget_all();
        }
    });
    rows
}

/// The programs the user knows, by the names of their files; a click takes one off the list.
fn known_programs(ui: &mut Ui, set: &mut UserSettings) {
    ui.label(RichText::new("Programs you know; a click makes Pulse tell you about them again").size(11.0).color(MUTED()));
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for (i, path) in set.known_programs.iter().enumerate() {
            let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
            if ghost_button(ui, Some(Icon::Close), name, MUTED()).on_hover_text(path).clicked() {
                out = Some(i);
            }
        }
    });
    if let Some(i) = out {
        set.known_programs.remove(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(sense: Sense, name: &str, since: f64, until: Option<f64>) -> Use {
        Use { sense, program: format!(r"C:\{name}.exe"), name: name.to_owned(), since, until }
    }

    #[test]
    fn who_uses_what_in_words() {
        let uses = [
            used(Sense::Microphone, "Zoom", 100.0, None),
            used(Sense::Camera, "Zoom", 120.0, None),
            used(Sense::Camera, "Edge", 10.0, Some(20.0)),
            used(Sense::Microphone, "Discord", 90.0, None),
        ];
        let now = using(&uses);
        assert_eq!(now, [("Zoom", vec![Sense::Camera, Sense::Microphone], 100.0), ("Discord", vec![Sense::Microphone], 90.0)]);
        assert_eq!(things(&now[0].1), "the camera and the microphone");
        assert_eq!(things(&Sense::ALL), "the camera, the microphone and the location");
        assert_eq!(things(&[Sense::Place]), "the location");
    }

    #[test]
    fn times_in_words() {
        let now = 1_798_014_222.0 + 3.0 * 3600.0;
        let begun = now - 7200.0;
        assert_eq!(time_words(&used(Sense::Camera, "a", begun, None), now, 0), "today 09:23 until now, 2 h");
        assert_eq!(time_words(&used(Sense::Camera, "a", begun, Some(begun + 0.2)), now, 0), "today 09:23");
        assert_eq!(time_words(&used(Sense::Camera, "a", begun, Some(begun + 30.0)), now, 0), "today 09:23, 30 s");
        assert_eq!(time_words(&used(Sense::Camera, "a", begun, Some(begun + 4020.0)), now, 0), "today 09:23 to 10:30, 1 h 7 min");
    }

    #[test]
    fn the_time_line_begins_where_something_happened() {
        let now = 1000.0 * DAY_S;
        let ago = |days: f64| [used(Sense::Camera, "a", now - days * DAY_S, Some(now - days * DAY_S + 60.0))];
        assert!(Span::with_something(&ago(2.0), now) == Span::Week);
        assert!(Span::with_something(&ago(20.0), now) == Span::Month);
        assert!(Span::with_something(&ago(94.0), now) == Span::Year);
        assert!(Span::with_something(&[], now) == Span::Week);
    }

    #[test]
    fn lanes_are_in_order() {
        let uses = vec![
            used(Sense::Camera, "old", 10.0, Some(20.0)),
            used(Sense::Camera, "long", 1000.0, Some(1900.0)),
            used(Sense::Microphone, "short", 1000.0, Some(1010.0)),
            used(Sense::Microphone, "now", 1990.0, None),
        ];
        let mut view = View { uses, ..View::default() };
        let names = |view: &View| lanes_of(view, 500.0, 2000.0).iter().map(|lane| lane.name.to_owned()).collect::<Vec<_>>();
        assert_eq!(names(&view), ["now", "long", "short"]);
        view.sense = Some(Sense::Microphone);
        assert_eq!(names(&view), ["now", "short"]);
    }
}
