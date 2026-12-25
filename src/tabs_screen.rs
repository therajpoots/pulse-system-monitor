//! Screen time tab: how long every program and every website was in front, by the hours of a day or
//! by the days of a week or a month.

use std::collections::HashMap;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::chart::{self, Readout};
use crate::dashboard::panel;
use crate::icons::{self, Icon};
use crate::program_panel::menu_row;
use crate::screentime::{self, Day, Kind, Now, Use};
use crate::settings::UserSettings;
use crate::table::{numbers, words, Clicks, Column, Table};
use crate::tabs::{self, TabCtx, TabState};
use crate::theme::*;
use crate::when;
use crate::widgets::*;
use crate::zoom;

const BETWEEN: f32 = 10.0;
/// The programs with a colour of their own; the others share one.
const TOP: usize = 5;
const COLORS: [Color32; TOP] = [NV_GREEN, BLUE, PURPLE, AMBER, PINK];
/// Days before this one that say what is usual.
const USUAL_DAYS: i64 = 7;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Span {
    Day,
    Week,
    Month,
}

impl Span {
    const ALL: [(Span, &'static str); 3] = [(Span::Day, "Day"), (Span::Week, "7 days"), (Span::Month, "30 days")];

    fn days(self) -> i64 {
        match self {
            Span::Day => 1,
            Span::Week => 7,
            Span::Month => 30,
        }
    }
}

/// One program or website over the whole span.
#[derive(Clone, Debug)]
struct Sum {
    kind: Kind,
    name: String,
    from: String,
    seconds: f32,
    times: u32,
    /// Seconds for each bar.
    bars: Vec<f32>,
}

/// Everything about the chosen span.
#[derive(Clone, Debug, Default)]
struct Picture {
    /// The most used first.
    programs: Vec<Sum>,
    sites: Vec<Sum>,
    bars: Vec<f32>,
    total: f32,
    /// Days on which the PC was used.
    days: usize,
    longest: f32,
    first: Option<f32>,
    last: f32,
    switches: u32,
}

impl Picture {
    /// `first`: the day of the first bar. A single day has a bar for every hour.
    fn of<'a>(days: impl Iterator<Item = &'a Day>, first: i64, span: Span) -> Picture {
        let count = if span == Span::Day { 24 } else { span.days() as usize };
        let mut all: HashMap<(Kind, &str), Sum> = HashMap::new();
        let mut picture = Picture { bars: vec![0.0; count], ..Picture::default() };
        for day in days.filter(|day| !day.uses.is_empty()) {
            picture.days += 1;
            picture.longest = picture.longest.max(day.longest);
            picture.first = day.first;
            picture.last = day.last;
            for ((kind, key), used) in &day.uses {
                let sum = all.entry((*kind, key.as_str())).or_insert_with(|| Sum {
                    kind: *kind,
                    name: used.name.clone(),
                    from: used.from.clone(),
                    seconds: 0.0,
                    times: 0,
                    bars: vec![0.0; count],
                });
                add(sum, used, if span == Span::Day { None } else { Some((day.number - first) as usize) });
            }
        }
        let mut all: Vec<Sum> = all.into_values().collect();
        all.sort_by(|a, b| b.seconds.total_cmp(&a.seconds).then_with(|| a.name.cmp(&b.name)));
        for sum in &all {
            if sum.kind == Kind::Program {
                picture.total += sum.seconds;
                picture.switches += sum.times;
                picture.bars.iter_mut().zip(&sum.bars).for_each(|(all, part)| *all += part);
            }
        }
        (picture.programs, picture.sites) = all.into_iter().partition(|sum| sum.kind == Kind::Program);
        picture
    }

    fn list(&self, kind: Kind) -> &[Sum] {
        match kind {
            Kind::Program => &self.programs,
            Kind::Site => &self.sites,
        }
    }
}

fn add(sum: &mut Sum, used: &Use, day: Option<usize>) {
    sum.seconds += used.seconds();
    sum.times += used.times;
    match day {
        Some(day) => {
            if let Some(bar) = sum.bars.get_mut(day) {
                *bar += used.seconds();
            }
        }
        None => sum.bars.iter_mut().zip(used.hours).for_each(|(bar, part)| *bar += part),
    }
}

pub struct View {
    span: Span,
    /// How many spans back.
    back: i64,
    /// The program or website that is looked at alone.
    chosen: Option<(Kind, String)>,
    /// First and last day that were read, and whether the last one is counted at this moment.
    read: Option<(i64, i64, bool)>,
    past: Vec<Day>,
    /// Seconds of a usual day before the span.
    usual: Option<f32>,
    /// The oldest day there is.
    oldest: Option<i64>,
    made_for: (u64, i64, i64),
    picture: Picture,
}

impl Default for View {
    fn default() -> Self {
        View { span: Span::Day, back: 0, chosen: None, read: None, past: Vec::new(), usual: None, oldest: None, made_for: (u64::MAX, 0, 0), picture: Picture::default() }
    }
}

impl View {
    fn range(&self, today: i64) -> (i64, i64) {
        let last = today - self.back * self.span.days();
        (last - self.span.days() + 1, last)
    }

    fn read_again(&mut self) {
        self.read = None;
        self.made_for.0 = u64::MAX;
    }

    fn follow(&mut self, now: &Now, seq: u64, today: i64) {
        let (first, last) = self.range(today);
        // while nothing is counted today stands in a file like every other day
        let live = now.today.number == today && last == today;
        if self.read != Some((first, last, live)) {
            self.read = Some((first, last, live));
            self.past = (first..=last).filter(|day| !(live && *day == today)).filter_map(screentime::read_day).collect();
            let before: Vec<f32> = (first - USUAL_DAYS..first).filter(|day| *day != today).filter_map(screentime::read_day).map(|day| day.seconds()).filter(|s| *s > 600.0).collect();
            self.usual = (before.len() >= 2).then(|| before.iter().sum::<f32>() / before.len() as f32);
            self.oldest = screentime::days_kept().first().copied();
            self.made_for.0 = u64::MAX;
        }
        if self.made_for != (seq, first, last) {
            self.made_for = (seq, first, last);
            self.picture = Picture::of(self.past.iter().chain(live.then_some(&now.today)), first, self.span);
            let still_there = self.chosen.as_ref().is_some_and(|(kind, name)| self.picture.list(*kind).iter().any(|sum| sum.name == *name));
            if !still_there {
                self.chosen = None;
            }
        }
    }
}

/// "4 h 12 min"
fn spoken(seconds: f32) -> String {
    let minutes = (seconds / 60.0).round() as u32;
    match (minutes / 60, minutes % 60) {
        _ if seconds < 1.0 => "0 min".to_owned(),
        _ if seconds < 59.5 => format!("{seconds:.0} s"),
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// "14:05" from the seconds of a day.
fn clock(second: f32) -> String {
    format!("{:02}:{:02}", (second / 3600.0) as u32 % 24, (second / 60.0) as u32 % 60)
}

// ---- the page -----------------------------------------------------------------------------

pub fn screen_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.clone();
    let mut view = std::mem::take(&mut state.screen);
    let now = screentime::hub().lock().map(|now| now.clone()).unwrap_or_default();
    let today = when::day_number(cx.snap.t_unix, cx.utc_offset);
    view.follow(&now, cx.snap.seq, today);

    if !state.settings.screen_on && view.oldest.is_none() && now.today.uses.is_empty() {
        first_time(ui, cx, &mut state.settings);
    } else {
        card(ui, |ui| hero(ui, cx, &mut state.settings, &mut view, &now, today));
        ui.add_space(BETWEEN);
        if cx.fit {
            in_view(ui, cx, &mut state.settings, &mut view, today);
        } else {
            let note = span_words(&view, today);
            card(ui, |ui| {
                section_icon(ui, Icon::Chart, "WHEN", Some(&note));
                bars(ui, &view, today, 210.0);
            });
            ui.add_space(BETWEEN);
            let columns = tabs::columns(cx, ui.available_width()).min(2);
            let mut flow = Flow::with_fit(ui, columns, None, 40);
            for kind in [Kind::Program, Kind::Site] {
                flow.card(|ui| {
                    section_icon(ui, icon_of(kind), title_of(kind), Some(&count_words(&view.picture, kind)));
                    let height = Table::natural(view.picture.list(kind).len().max(3), 14, false);
                    list(ui, &mut state.settings, &mut view, kind, height);
                });
            }
            flow.card(|ui| {
                section_icon(ui, Icon::Sliders, "COUNTING", None);
                counting(ui, &mut state.settings, &mut view);
            });
        }
    }
    state.screen = view;
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

/// Everything at once, without scrolling the page.
fn in_view(ui: &mut Ui, cx: &TabCtx, set: &mut UserSettings, view: &mut View, today: i64) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let _ = cx;
    let (top, below) = area.split_top_bottom_at_y(area.top() + (area.height() * 0.40).clamp(150.0, 330.0));
    let top = top.with_max_y(top.max.y - BETWEEN);
    let note = span_words(view, today);
    panel(ui, top, "WHEN", Some(&note), |ui| {
        let height = ui.available_height();
        bars(ui, view, today, height);
    });
    let third = (below.width() - 2.0 * BETWEEN) / 3.0;
    let place = |n: f32| Rect::from_min_size(pos2(below.left() + n * (third + BETWEEN), below.top()), vec2(third, below.height()));
    for (n, kind) in [Kind::Program, Kind::Site].into_iter().enumerate() {
        let note = count_words(&view.picture, kind);
        panel(ui, place(n as f32), title_of(kind), Some(&note), |ui| {
            let height = ui.available_height();
            list(ui, set, view, kind, height);
        });
    }
    panel(ui, place(2.0), "COUNTING", None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "screen_counting", height, |ui| counting(ui, set, view));
    });
}

fn title_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Program => "PROGRAMS USED",
        Kind::Site => "WEBSITES",
    }
}

fn icon_of(kind: Kind) -> Icon {
    match kind {
        Kind::Program => Icon::Windows,
        Kind::Site => Icon::Globe,
    }
}

fn count_words(picture: &Picture, kind: Kind) -> String {
    match picture.list(kind).len() {
        0 => "none".to_owned(),
        n => format!("{n}, {}", spoken(picture.list(kind).iter().map(|sum| sum.seconds).sum())),
    }
}

/// "today", "Thu 24 Dec" or "19 Dec to 25 Dec".
fn span_words(view: &View, today: i64) -> String {
    let (first, last) = view.range(today);
    let named = |day: i64| when::day(day as f64 * 86_400.0, 0);
    match (view.span, today - last) {
        (Span::Day, 0) => "today".to_owned(),
        (Span::Day, 1) => "yesterday".to_owned(),
        (Span::Day, _) => format!("{} {}", when::weekday(last as f64 * 86_400.0, 0), named(last)),
        _ => format!("{} to {}", named(first), named(last)),
    }
}

// ---- before it counts ---------------------------------------------------------------------

/// Nothing is counted before somebody has read this and said yes.
fn first_time(ui: &mut Ui, cx: &TabCtx, set: &mut UserSettings) {
    let room = ui.available_width();
    let width = room.min(620.0);
    if cx.fit {
        ui.add_space((ui.available_height() * 0.5 - 200.0).max(10.0));
    }
    ui.horizontal(|ui| {
        ui.add_space((room - width) / 2.0);
        ui.vertical(|ui| {
            ui.set_width(width);
            card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.add_space(6.0);
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 74.0), Sense::hover());
                let middle = head.center();
                let breath = if animations() { (ui.input(|i| i.time) * 1.8).sin() as f32 * 0.5 + 0.5 } else { 0.5 };
                ui.painter().circle_filled(middle, 32.0 + 3.0 * breath, accent().gamma_multiply(0.10 + 0.06 * breath));
                ui.painter().circle_filled(middle, 29.0, accent().gamma_multiply(0.20));
                icons::draw(ui.painter(), Rect::from_center_size(middle, vec2(30.0, 30.0)), Icon::Clock, accent());
                anim_tick(ui.ctx());
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Where does the time go?").size(18.0).strong().color(TEXT()));
                    let words = "Pulse can count how long every program and every website is in front of you, and show it by hours, days and weeks.";
                    ui.add(egui::Label::new(RichText::new(words).size(12.0).color(MUTED())).wrap());
                });
                ui.add_space(4.0);
                for (icon, words) in [
                    (Icon::Shield, "Everything stays on this PC, in small text files next to the settings. Nothing is sent anywhere."),
                    (Icon::Globe, "Of a website only the name is kept, for example youtube.com, never the page. Private windows are left out."),
                    (Icon::Pause, "It rests while nobody touches the PC, unless a film, a call or a game keeps the screen on."),
                    (Icon::Trash, "You can leave out single programs and websites, and delete everything with one button."),
                ] {
                    let width = ui.available_width();
                    let galley = ui.painter().layout(words.to_owned(), FontId::proportional(11.5), TEXT(), width - 34.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y.max(18.0)), Sense::hover());
                    icons::draw(ui.painter(), Rect::from_center_size(pos2(rect.left() + 13.0, rect.top() + 9.0), vec2(14.0, 14.0)), icon, accent());
                    ui.painter().galley(pos2(rect.left() + 32.0, rect.top() + 1.0), galley, TEXT());
                }
                ui.add_space(4.0);
                if screentime::can_see_sites() {
                    switch_row(ui, &mut set.screen_sites, "Websites, too", "Read from the address bar of Edge, Chrome, Firefox, Brave, Opera, Vivaldi and others");
                }
                ui.vertical_centered(|ui| {
                    if action_button(ui, Some(Icon::Play), "Start counting", accent(), true).clicked() {
                        set.screen_on = true;
                    }
                });
                ui.add_space(4.0);
            });
        });
    });
}

// ---- the band at the top ------------------------------------------------------------------

fn hero(ui: &mut Ui, cx: &TabCtx, set: &mut UserSettings, view: &mut View, now: &Now, today: i64) {
    let picture = &view.picture;
    let per_day = picture.total / picture.days.max(1) as f32;
    let goal = if set.screen_goal_min > 0 { set.screen_goal_min as f32 * 60.0 } else { 8.0 * 3600.0 };
    let share = per_day / goal;
    let color = match share {
        _ if set.screen_goal_min == 0 => accent(),
        share if share >= 1.0 => RED,
        share if share >= 0.8 => AMBER,
        _ => GREEN,
    };
    let mut turn = 0;
    let mut wanted = None;
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let minutes = (per_day / 60.0).round() as u32;
            let caption = if view.span == Span::Day { "hours" } else { "a day" };
            let shown = tabs::anim(ui, Id::new("screen_ring"), share.min(1.0));
            progress_ring(ui, 84.0, shown.max(0.02), color, &format!("{}:{:02}", minutes / 60, minutes % 60), caption);
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 104.0;
            let wide = ui.available_width() > 900.0;
            let tiles = tiles(picture, view.span);
            let text_w = if wide { ui.available_width() - tiles.len() as f32 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Screen time").size(18.0).strong().color(TEXT()));
                        match (set.screen_on, now.counting) {
                            (false, _) => status_pill(ui, "off", MUTED(), false),
                            (true, false) => status_pill(ui, "rests while nobody is here", MUTED(), false),
                            (true, true) if now.site.is_empty() => status_pill(ui, &format!("counts {}", now.program), GREEN, true),
                            (true, true) => status_pill(ui, &format!("counts {}", now.site), GREEN, true),
                        };
                    });
                    ui.add(egui::Label::new(RichText::new(sentence(view, today)).size(11.5).color(MUTED())).wrap());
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
                for (span, name) in Span::ALL {
                    if pill_button(ui, None, name, view.span == span, accent()).clicked() {
                        wanted = Some(span);
                    }
                }
                ui.add_space(8.0);
                if ghost_button(ui, None, "Earlier", accent()).clicked() {
                    turn = 1;
                }
                if view.back > 0 {
                    if ghost_button(ui, None, "Later", accent()).clicked() {
                        turn = -1;
                    }
                    if ghost_button(ui, None, "Today", accent()).clicked() {
                        turn = -view.back;
                    }
                }
                if !set.screen_on && action_button(ui, Some(Icon::Play), "Count again", accent(), true).clicked() {
                    set.screen_on = true;
                }
            });
        });
    });
    let _ = cx;
    if let Some(span) = wanted.filter(|span| *span != view.span) {
        view.span = span;
        view.back = 0;
    }
    let oldest = view.oldest.unwrap_or(today);
    let back = (view.back + turn).max(0);
    // not further back than there is something to see
    if turn != 0 && (turn < 0 || today - back * view.span.days() >= oldest) {
        view.back = back;
    }
}

type Tile = (String, &'static str, Color32, &'static str);

fn tiles(picture: &Picture, span: Span) -> Vec<Tile> {
    let mut tiles = vec![(spoken(picture.longest), "longest stretch", ORANGE, "The longest time without a break of five minutes.")];
    if span == Span::Day {
        let from = picture.first.map(clock).unwrap_or_else(dash);
        let to = if picture.first.is_some() { clock(picture.last) } else { dash() };
        tiles.push((from, "first use", BLUE, "When somebody used the PC for the first time that day."));
        tiles.push((to, "last use", BLUE, "The last time somebody used it."));
    } else {
        tiles.push((spoken(picture.total), "together", BLUE, "All days of this span."));
        tiles.push((picture.days.to_string(), "days used", BLUE, "Days with at least a little screen time."));
    }
    tiles.push((group_thousands(picture.switches as u64), "times switched", PURPLE, "How often another program came to the front. Many small switches cost attention."));
    tiles
}

fn sentence(view: &View, today: i64) -> String {
    let picture = &view.picture;
    let Some(most) = picture.programs.first() else {
        return if view.back == 0 { "Nothing yet. It counts while a program is in front of you.".to_owned() } else { "Nothing was counted here.".to_owned() };
    };
    let mut words = format!("Most of it in {} ({})", most.name, spoken(most.seconds));
    if let Some(second) = picture.programs.get(1) {
        words += &format!(", then {} ({})", second.name, spoken(second.seconds));
    }
    words.push('.');
    if let Some(site) = picture.sites.first() {
        words += &format!(" Longest on {} ({}).", site.name, spoken(site.seconds));
    }
    let per_day = picture.total / picture.days.max(1) as f32;
    // a day that is still going on is no less than usual, only not over yet
    let running = view.range(today).1 == today && view.span == Span::Day;
    if let Some(usual) = view.usual {
        let more = per_day - usual;
        if more.abs() < 600.0 {
            words += " As much as on a usual day.";
        } else if more > 0.0 {
            words += &format!(" {} more than on a usual day.", spoken(more));
        } else if !running {
            words += &format!(" {} less than on a usual day.", spoken(-more));
        } else {
            words += &format!(" A usual day has {}.", spoken(usual));
        }
    }
    words
}

// ---- the bars -----------------------------------------------------------------------------

/// A colour for each of the most used programs, or for the chosen one alone.
fn colored<'a>(view: &'a View) -> Vec<(&'a Sum, Color32)> {
    let picture = &view.picture;
    match &view.chosen {
        Some((kind, name)) => picture.list(*kind).iter().filter(|sum| sum.name == *name).map(|sum| (sum, if *kind == Kind::Site { CYAN } else { accent() })).collect(),
        None => picture.programs.iter().take(TOP).zip(COLORS).collect(),
    }
}

fn bars(ui: &mut Ui, view: &View, today: i64, height: f32) {
    const LEGEND: f32 = 18.0;
    let picture = &view.picture;
    let parts = colored(view);
    let (first, _) = view.range(today);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height.max(90.0)), Sense::hover());
    let painter = ui.painter();

    // the colours and what they stand for
    let mut x = area.left() + 2.0;
    let others = Color32::from_gray(if dark() { 92 } else { 176 });
    let rest: f32 = picture.total - parts.iter().filter(|(sum, _)| sum.kind == Kind::Program).map(|(sum, _)| sum.seconds).sum::<f32>();
    let site = view.chosen.as_ref().is_some_and(|(kind, _)| *kind == Kind::Site);
    let rest = if site { picture.total - parts.iter().map(|(sum, _)| sum.seconds).sum::<f32>() } else { rest };
    let entries = parts.iter().map(|(sum, color)| (sum.name.as_str(), sum.seconds, *color)).chain((rest >= 30.0).then_some(("everything else", rest, others)));
    for (name, seconds, color) in entries {
        let galley = painter.layout_no_wrap(format!("{name}  {}", spoken(seconds)), FontId::proportional(10.5), MUTED());
        if x + galley.size().x + 16.0 > area.right() {
            break;
        }
        painter.rect_filled(Rect::from_center_size(pos2(x + 4.0, area.top() + 7.0), vec2(8.0, 8.0)), 2.5, color);
        painter.galley(pos2(x + 13.0, area.top() + 7.0 - galley.size().y / 2.0), galley.clone(), MUTED());
        x += galley.size().x + 28.0;
    }

    let plot = Rect::from_min_max(pos2(area.left(), area.top() + LEGEND), area.max);
    painter.rect_filled(plot, 6.0, chart_bg());
    let inner = Rect::from_min_max(pos2(plot.left() + 44.0, plot.top() + 8.0), pos2(plot.right() - 8.0, plot.bottom() - 17.0));
    if inner.height() < 20.0 || inner.width() < 60.0 {
        return;
    }
    // an hour has sixty minutes; days are as long as the longest one
    let hourly = view.span == Span::Day;
    let highest = picture.bars.iter().copied().fold(0.0, f32::max);
    let (top, step) = if hourly { (3600.0, if inner.height() < 70.0 { 1800.0 } else { 900.0 }) } else { day_scale(highest) };
    let mut level = 0.0;
    while level <= top + 1.0 {
        let y = inner.bottom() - inner.height() * level / top;
        painter.hline(inner.left()..=inner.right(), y, stroke(1.0, grid_color()));
        let label = if hourly { format!("{:.0} min", level / 60.0) } else { format!("{:.0} h", level / 3600.0) };
        painter.text(pos2(inner.left() - 7.0, y), Align2::RIGHT_CENTER, label, FontId::proportional(9.5), DIM());
        level += step;
    }

    let slot = inner.width() / picture.bars.len() as f32;
    let width = (slot * 0.68).clamp(2.0, 46.0);
    let pointed = zoom::pointer(ui).filter(|at| plot.contains(*at)).map(|at| ((at.x - inner.left()) / slot).floor()).filter(|n| (0.0..picture.bars.len() as f32).contains(n)).map(|n| n as usize);
    if let Some(n) = pointed {
        painter.rect_filled(Rect::from_min_size(pos2(inner.left() + n as f32 * slot, inner.top()), vec2(slot, inner.height())), 3.0, faint(8));
    }
    let every = if hourly { if slot * 3.0 < 34.0 { 6 } else { 3 } } else { (44.0 / slot).ceil().max(1.0) as usize };
    for (n, total) in picture.bars.iter().enumerate() {
        let middle = inner.left() + (n as f32 + 0.5) * slot;
        if n % every == 0 {
            let day = (first + n as i64) as f64 * 86_400.0;
            let label = match view.span {
                Span::Day => format!("{n}:00"),
                Span::Week => format!("{} {}", when::weekday(day, 0), when::day(day, 0)),
                Span::Month => when::day(day, 0),
            };
            // an hour begins at its left edge
            let at = if hourly { inner.left() + n as f32 * slot } else { middle };
            painter.text(pos2(at, inner.bottom() + 9.0), Align2::CENTER_CENTER, label, FontId::proportional(9.5), DIM());
        }
        if *total <= 0.0 {
            continue;
        }
        let grown = tabs::anim(ui, Id::new(("screen_bar", view.span.days(), n)), total / top);
        let scale = inner.height() * grown / total;
        let whole = Rect::from_min_max(pos2(middle - width / 2.0, inner.bottom() - total * scale), pos2(middle + width / 2.0, inner.bottom()));
        // what is left over lies on top and shows the full length
        painter.rect_filled(whole, 3.0, if view.chosen.is_some() { TRACK() } else { others });
        let mut from = inner.bottom();
        for (sum, color) in &parts {
            let part = sum.bars[n].min(*total) * scale;
            if part < 0.6 {
                continue;
            }
            let full = (whole.top() - (from - part)).abs() < 1.0;
            let corners = egui::CornerRadius { nw: if full { 3 } else { 0 }, ne: if full { 3 } else { 0 }, sw: 0, se: 0 };
            painter.rect_filled(Rect::from_min_max(pos2(whole.left(), from - part), pos2(whole.right(), from)), corners, *color);
            from -= part;
        }
    }
    if let Some(n) = pointed {
        let day = (first + n as i64) as f64 * 86_400.0;
        let head = if hourly { format!("{n}:00 to {}:00", n + 1) } else { format!("{} {}", when::weekday(day, 0), when::day(day, 0)) };
        let mut rows = vec![Readout::plain(format!("{head}   {}", spoken(picture.bars[n])), TEXT())];
        let mut most: Vec<&Sum> = picture.programs.iter().filter(|sum| sum.bars[n] >= 30.0).collect();
        most.sort_by(|a, b| b.bars[n].total_cmp(&a.bars[n]));
        for sum in most.iter().take(6) {
            let color = parts.iter().find(|(part, _)| part.kind == Kind::Program && part.name == sum.name).map_or(others, |(_, color)| *color);
            rows.push(Readout { text: format!("{}  {}", sum.name, spoken(sum.bars[n])), color: MUTED(), dot: Some(color) });
        }
        if let Some(site) = picture.sites.iter().filter(|sum| sum.bars[n] >= 30.0).max_by(|a, b| a.bars[n].total_cmp(&b.bars[n])) {
            rows.push(Readout { text: format!("{}  {}", site.name, spoken(site.bars[n])), color: MUTED(), dot: Some(CYAN) });
        }
        chart::readout(ui, ui.id().with("screen_bars"), plot, inner.left() + (n as f32 + 1.0) * slot, &rows);
    }
}

/// Top and distance of the lines for days: whole hours.
fn day_scale(highest: f32) -> (f32, f32) {
    let step = match highest / 3600.0 {
        hours if hours <= 4.0 => 1.0,
        hours if hours <= 8.0 => 2.0,
        hours if hours <= 16.0 => 4.0,
        _ => 6.0,
    } * 3600.0;
    ((highest / step).ceil().max(1.0) * step, step)
}

// ---- the lists ----------------------------------------------------------------------------

fn list(ui: &mut Ui, set: &mut UserSettings, view: &mut View, kind: Kind, height: f32) {
    const PROGRAMS: [Column; 4] = [
        words("Program", 0.0, 0, "Click one to see it alone in the bars"),
        words("Share", 86.0, 1, "Compared with the one on top"),
        numbers("Time", 84.0, 0, "How long it was in front"),
        numbers("Opened", 58.0, 2, "How often it came to the front"),
    ];
    const SITES: [Column; 4] = [
        words("Website", 0.0, 0, "Click one to see it alone in the bars"),
        words("Share", 86.0, 1, "Compared with the one on top"),
        numbers("Time", 84.0, 0, "How long it was in front"),
        numbers("Visits", 58.0, 2, "How often it came to the front"),
    ];
    let sums = view.picture.list(kind);
    if sums.is_empty() {
        let (title, text) = match (kind, set.screen_sites) {
            (Kind::Site, false) => ("Websites are not counted", "Switch them on under \"Counting\"."),
            (Kind::Site, true) => ("No website yet", "They appear while a browser is in front."),
            _ => ("Nothing yet", "Programs appear as soon as they were in front."),
        };
        crate::tabs_processes::nothing_to_show(ui, icon_of(kind), title, text);
        return;
    }
    let most = sums[0].seconds.max(1.0);
    let marked = colored(view);
    let color_of = |sum: &Sum| marked.iter().find(|(part, _)| part.kind == sum.kind && part.name == sum.name).map_or(if kind == Kind::Site { CYAN.gamma_multiply(0.75) } else { MUTED() }, |(_, color)| *color);
    let salt = if kind == Kind::Site { "screen_sites" } else { "screen_programs" };
    let mut table = Table::new(salt, if kind == Kind::Site { &SITES } else { &PROGRAMS }, height);
    table.clicks = Clicks::Choose;
    let chosen = view.chosen.clone();
    let answer = table.show(ui, sums.len(), &mut |i, pen| {
        let sum = &sums[i];
        pen.about((kind, &sum.name), chosen.as_ref().is_some_and(|(k, name)| *k == kind && *name == sum.name));
        pen.tip(|| if kind == Kind::Site { format!("{} in {}", sum.name, sum.from) } else { sum.from.clone() });
        match kind {
            Kind::Program => pen.file(&sum.from, &sum.name, ""),
            Kind::Site => pen.name(&sum.name, &sum.from),
        }
        pen.bar((sum.seconds / most) as f64, color_of(sum));
        pen.colored_number(&spoken(sum.seconds), TEXT());
        pen.number(&sum.times.to_string());
    });
    let mut out: Option<(String, bool)> = None;
    for (i, response) in &answer.rows {
        let name = sums[*i].name.clone();
        response.context_menu(|ui| {
            ui.set_min_width(230.0);
            if menu_row(ui, Icon::Block, AMBER, true, "Do not count it any more") {
                out = Some((name.clone(), true));
                ui.close_menu();
            }
            if menu_row(ui, Icon::Trash, RED, true, "Delete its times") {
                out = Some((name.clone(), false));
                ui.close_menu();
            }
        });
    }
    if let Some(sum) = answer.clicked.map(|i| &sums[i]) {
        let this = (kind, sum.name.clone());
        view.chosen = if view.chosen.as_ref() == Some(&this) { None } else { Some(this) };
    }
    if let Some((name, for_good)) = out {
        if for_good && !set.screen_not.iter().any(|not| not.eq_ignore_ascii_case(&name)) {
            set.screen_not.push(name.clone());
        }
        screentime::forget(kind, &name);
        view.read_again();
    }
}

// ---- what is counted ----------------------------------------------------------------------

fn counting(ui: &mut Ui, set: &mut UserSettings, view: &mut View) {
    ui.spacing_mut().item_spacing.y = 6.0;
    switch_row(ui, &mut set.screen_on, "Count my screen time", here!("Only while Pulse runs, also next to the clock. Everything stays on this PC."));
    if screentime::can_see_sites() {
        switch_row(ui, &mut set.screen_sites, "Websites, too", "Only their names, read from the address bar. Private windows are left out.");
    }
    let goals = [("0", "Off", ""), ("120", "2 h", ""), ("240", "4 h", ""), ("360", "6 h", ""), ("480", "8 h", ""), ("600", "10 h", "")];
    if let Some(key) = choice_field(ui, "Tell me after", "Once a day, when so much time has come together.", &set.screen_goal_min.to_string(), &goals) {
        set.screen_goal_min = key.parse().unwrap_or(0);
    }
    let breaks = [("0", "Off", ""), ("30", "30 min", ""), ("45", "45 min", ""), ("60", "1 h", ""), ("90", "90 min", "")];
    if let Some(key) = choice_field(ui, "Remind me of a break", "After so much time without a pause of five minutes.", &set.screen_break_min.to_string(), &breaks) {
        set.screen_break_min = key.parse().unwrap_or(0);
    }
    let idle = [("1", "1 min", ""), ("3", "3 min", ""), ("5", "5 min", ""), ("10", "10 min", "")];
    if let Some(key) = choice_field(ui, "Nobody is here after", "Without a touch of mouse or keyboard. Films, calls and games count on.", &set.screen_idle_min.to_string(), &idle) {
        set.screen_idle_min = key.parse().unwrap_or(3);
    }
    if !set.screen_not.is_empty() {
        ui.label(RichText::new("Not counted; a click counts it again").size(11.0).color(MUTED()));
        let mut back = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            for (i, name) in set.screen_not.iter().enumerate() {
                if ghost_button(ui, Some(Icon::Close), name, MUTED()).clicked() {
                    back = Some(i);
                }
            }
        });
        if let Some(i) = back {
            set.screen_not.remove(i);
        }
    }
    ui.add_space(2.0);
    if sure_button(ui, Icon::Trash, "Delete everything counted", "Really delete all days?") {
        screentime::delete_all();
        view.read_again();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(number: i64, uses: &[(Kind, &str, usize, f32)]) -> Day {
        let mut day = Day { number, first: Some(100.0), last: 200.0, longest: 50.0, ..Day::default() };
        for (kind, name, hour, seconds) in uses {
            let used = day.uses.entry((*kind, name.to_lowercase())).or_insert_with(|| Use { name: (*name).to_owned(), ..Use::default() });
            used.hours[*hour] += seconds;
            used.times += 1;
        }
        day
    }

    #[test]
    fn days_add_up() {
        let days = [
            day(100, &[(Kind::Program, "Code", 9, 600.0), (Kind::Program, "Edge", 10, 1200.0), (Kind::Site, "github.com", 10, 900.0)]),
            day(102, &[(Kind::Program, "Code", 9, 1800.0)]),
        ];
        let week = Picture::of(days.iter(), 98, Span::Week);
        assert_eq!((week.total, week.days, week.bars.len()), (3600.0, 2, 7));
        assert_eq!((week.bars[2], week.bars[4]), (1800.0, 1800.0));
        assert_eq!((week.programs[0].name.as_str(), week.programs[0].seconds, week.programs[0].bars[4]), ("Code", 2400.0, 1800.0));
        assert_eq!((week.sites.len(), week.sites[0].bars[2]), (1, 900.0));

        let one = Picture::of(days[..1].iter(), 100, Span::Day);
        assert_eq!((one.bars.len(), one.bars[9], one.bars[10], one.switches), (24, 600.0, 1200.0, 2));
        assert_eq!(Picture::of([].iter(), 0, Span::Month).total, 0.0);
    }

    #[test]
    fn times_are_spoken() {
        let words = [0.0, 45.0, 60.0, 720.0, 3600.0, 15_120.0].map(spoken);
        assert_eq!(words, ["0 min", "45 s", "1 min", "12 min", "1 h", "4 h 12 min"]);
        assert_eq!(clock(50_700.0), "14:05");
    }

    #[test]
    fn the_scale_ends_above_the_longest_day() {
        assert_eq!(day_scale(0.0), (3600.0, 3600.0));
        assert_eq!(day_scale(5.0 * 3600.0), (6.0 * 3600.0, 2.0 * 3600.0));
        assert_eq!(day_scale(16.0 * 3600.0), (16.0 * 3600.0, 4.0 * 3600.0));
    }
}
