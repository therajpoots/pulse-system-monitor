//! Data usage: how much this PC has loaded and sent, by the hour, the day and the month, in every network
//! and by every program, and what is left of a limit.

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::chart::{self, Readout};
use crate::dashboard::panel;
use crate::datause::{self, spoken, Amount, Kind, Plan};
use crate::dataview::{Row, Span, Sum, Unit, View};
use crate::finder::{self, Finder};
use crate::icons::{self, Icon};
use crate::limit_panel::Aim;
use crate::program_panel::{menu_line, menu_row};
use crate::savetable::Saver;
use crate::settings::UserSettings;
use crate::sources::{firewall, win};
use crate::table::{numbers, words, Clicks, Column, Sort, Table, NOTHING};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::theme::*;
use crate::tile_art::{Art, Picture};
use crate::when;
use crate::widgets::*;
use crate::zoom;

const BETWEEN: f32 = 10.0;
const DAY_S: f64 = 86_400.0;
const DOWN: Color32 = GREEN;
const UP: Color32 = BLUE;

pub struct Page {
    view: View,
    programs: Sort,
    networks: Sort,
    /// What the card with the limit needed last.
    limit_high: f32,
    saver: Saver,
}

impl Default for Page {
    fn default() -> Self {
        Page { view: View::default(), programs: Sort::by(4), networks: Sort::by(4), limit_high: 0.0, saver: Default::default() }
    }
}

impl Page {
    /// Shows this program alone, by its family, and all lines in the list, so that it stands there, too.
    pub fn choose(&mut self, ctx: &egui::Context, family: String) {
        finder::clear(ctx, PROGRAMS);
        self.view.chosen = Some(family);
    }
}

pub fn data_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.clone();
    if !state.settings.data_on {
        let words = "Pulse can show how much this PC has loaded and sent, by the hour, the network and the program. Everything stays on this PC.";
        state.settings.data_on = switched_off(ui, cx.fit, Icon::Data, "Data usage is switched off", words);
    } else {
        datause::watched();
        let mut page = std::mem::take(&mut state.data);
        let (seq, now) = (cx.snap.seq, cx.snap.t_unix);
        page.view.follow(ui.ctx(), &state.settings, seq, now, cx.utc_offset);
        let today = when::day_number(now, cx.utc_offset);
        if card(ui, |ui| hero(ui, cx, &mut page, today)) {
            state.privacy.trail_of(ui.ctx(), page.view.chosen.clone());
            state.actions.open_tab = Some(Tab::Privacy);
        }
        ui.add_space(BETWEEN - ui.spacing().item_spacing.y);
        if cx.fit {
            in_view(ui, cx, state, &mut page, today);
        } else {
            in_cards(ui, cx, state, &mut page, today);
        }
        state.data = page;
    }
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

/// Everything at once, without scrolling the page.
fn in_view(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, today: i64) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let third = ((area.width() - 2.0 * BETWEEN) / 3.0).floor();
    let (top, below) = area.split_top_bottom_at_y(area.top() + (area.height() * 0.47).clamp(170.0, 330.0).floor());
    let top = top.with_max_y(top.max.y - BETWEEN);
    let column = |row: Rect, n: f32| Rect::from_min_size(pos2(row.left() + n * (third + BETWEEN), row.top()), vec2(third, row.height()));
    let when = top.with_max_x(column(top, 1.0).right());
    let note = when_words(&page.view, today);
    panel(ui, when, "WHEN", Some(&note), |ui| {
        let height = ui.available_height();
        times(ui, &mut page.view, today, height);
    });
    let only = page.view.only.clone();
    panel(ui, column(top, 2.0).with_max_x(area.right()), "SO FAR", only.as_deref(), |ui| {
        let height = ui.available_height();
        so_far(ui, &mut page.view, height);
    });
    let note = count_words(&page.view, today);
    panel(ui, column(below, 0.0), third_title(&page.view), note.as_deref(), |ui| {
        let height = ui.available_height();
        by_program(ui, cx, state, page, today, height);
    });

    /// Title and edges of a card.
    const AROUND: f32 = 44.0;
    let lines = page.view.sums.networks.len().clamp(3, 5);
    let least = if page.view.hours.is_some() { 94.0 } else { f32::INFINITY };
    let (place, hours_at) = cut(column(below, 1.0), AROUND + Table::natural(lines, lines, false), least);
    panel(ui, place, "NETWORKS", Some(&span_words(&page.view, today)), |ui| {
        let height = ui.available_height();
        networks(ui, page, height);
    });
    if let Some(place) = hours_at {
        panel(ui, place, "BY HOUR OF THE DAY", Some("on average"), |ui| {
            let height = ui.available_height();
            by_hour(ui, &page.view, height);
        });
    }

    let last = column(below, 2.0).with_max_x(area.right());
    let least = if page.limit_high > 0.0 && page.view.sums.most.is_some() { AROUND + 38.0 } else { f32::INFINITY };
    let (place, glance_at) = cut(last, AROUND + page.limit_high, least);
    let note = plan_words(&page.view);
    panel(ui, place, "DATA LIMIT", note.as_deref(), |ui| {
        let height = ui.available_height();
        let high = zoom::scroll(ui, "data_limit", height, |ui| {
            data_limit(ui, &mut state.settings, &page.view, today, days_now(cx));
            ui.min_rect().height()
        });
        if !zoom::in_sheet() && (high - page.limit_high).abs() > 0.5 {
            page.limit_high = high;
            ui.ctx().request_repaint();
        }
    });
    if let Some(place) = glance_at {
        panel(ui, place, "AT A GLANCE", Some(&glance_words(&page.view, today)), |ui| glance(ui, &page.view, today));
    }
}

/// Cuts a column into a card as high as it has to be and one for the rest, if that is not too little.
fn cut(column: Rect, needs: f32, least: f32) -> (Rect, Option<Rect>) {
    if column.height() - needs - BETWEEN < least {
        return (column, None);
    }
    let edge = (column.top() + needs).round();
    (column.with_max_y(edge), Some(column.with_min_y(edge + BETWEEN)))
}

fn in_cards(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, today: i64) {
    card(ui, |ui| {
        section_icon(ui, Icon::Chart, "WHEN", Some(&when_words(&page.view, today)));
        times(ui, &mut page.view, today, 230.0);
    });
    ui.add_space(BETWEEN);
    let columns = tabs::columns(cx, ui.available_width()).min(2);
    let mut flow = Flow::with_fit(ui, columns, None, 41);
    flow.card(|ui| {
        section(ui, "SO FAR", page.view.only.as_deref());
        let height = Table::natural(page.view.sums.so_far.len(), 10, false);
        so_far(ui, &mut page.view, height);
    });
    flow.card(|ui| {
        section(ui, third_title(&page.view), count_words(&page.view, today).as_deref());
        let lines = if page.view.sums.silent { page.view.sums.bars.len() } else { page.view.programs.len() };
        by_program(ui, cx, state, page, today, Table::natural(lines.max(3), 14, false));
    });
    flow.card(|ui| {
        section(ui, "NETWORKS", Some(&span_words(&page.view, today)));
        let height = Table::natural(page.view.sums.networks.len().max(2), 12, false);
        networks(ui, page, height);
    });
    flow.card(|ui| {
        section(ui, "DATA LIMIT", plan_words(&page.view).as_deref());
        data_limit(ui, &mut state.settings, &page.view, today, days_now(cx));
    });
    if page.view.hours.is_some() {
        flow.card(|ui| {
            section(ui, "BY HOUR OF THE DAY", Some("on average"));
            by_hour(ui, &page.view, 110.0);
        });
    }
    if page.view.sums.most.is_some() {
        flow.card(|ui| {
            section(ui, "AT A GLANCE", Some(&glance_words(&page.view, today)));
            glance(ui, &page.view, today);
        });
    }
}

/// The local time in days since 1970.
fn days_now(cx: &TabCtx) -> f64 {
    (cx.snap.t_unix + cx.utc_offset as f64) / DAY_S
}

// ---- in words -------------------------------------------------------------------------------------

fn named_day(number: i64) -> String {
    when::day(number as f64 * DAY_S, 0)
}

fn with_weekday(number: i64) -> String {
    format!("{} {}", when::weekday(number as f64 * DAY_S, 0), named_day(number))
}

/// "today", "Tue 23 Dec", "19 Dec to 25 Dec", "Dec 2026" or "Jan 2026 to Dec 2026".
fn span_words(view: &View, today: i64) -> String {
    let (first, last) = view.range(today);
    let month = |number: i64| when::month(number as f64 * DAY_S, 0);
    match (view.span, today - last) {
        (Span::Day, 0) => "today".to_owned(),
        (Span::Day, 1) => "yesterday".to_owned(),
        (Span::Day, _) => with_weekday(last),
        (Span::Month, _) => month(first),
        (Span::Year, _) => format!("{} to {}", month(first), month(last)),
        _ => format!("{} to {}", named_day(first), named_day(last)),
    }
}

/// What stands in the bars. A program alone has no hours, so there it is the days around.
fn when_words(view: &View, today: i64) -> String {
    let axis = view.sums.axis;
    match view.alone() {
        Some(_) if view.span == Span::Day => format!("{} to {}, by the day", named_day(axis.first), named_day(axis.first + axis.count as i64 - 1)),
        _ => format!("{}, by the {}", span_words(view, today), if axis.unit == Unit::Hour { "hour" } else if axis.unit == Unit::Day { "day" } else { "month" }),
    }
}

fn third_title(view: &View) -> &'static str {
    if view.sums.silent { "ONE BY ONE" } else { "BY PROGRAM" }
}

fn count_words(view: &View, today: i64) -> Option<String> {
    if let Some((done, all)) = view.sums.reading.filter(|_| view.incomplete(today)) {
        return Some(format!("{done} of {all} days read"));
    }
    match (view.sums.silent, view.programs.len()) {
        (true, _) | (_, 0) => None,
        (_, 1) => Some("1 program".to_owned()),
        (_, n) => Some(format!("{n} programs")),
    }
}

fn plan_words(view: &View) -> Option<String> {
    let plan = view.sums.plan.as_ref()?;
    Some(if plan.next - plan.first == 1 { "today".to_owned() } else { format!("{} to {}", named_day(plan.first), named_day(plan.next - 1)) })
}

fn sentence(view: &View, today: i64) -> String {
    let sums = &view.sums;
    if sums.total.sum() == 0 {
        return match (view.busy || sums.reading.is_some(), view.back) {
            (true, _) => "Reading what was used here.".to_owned(),
            (_, 0) => "Nothing has passed yet.".to_owned(),
            _ => "Nothing was used here.".to_owned(),
        };
    }
    let mut out = String::new();
    let named = |sum: &Sum| if sum.note.is_empty() || !sum.id.contains(['\\', '/']) { sum.name.clone() } else { format!("{} in {}", sum.name, sum.note) };
    if view.incomplete(today) && !sums.silent {
        out = "Which programs it was is still being read.".to_owned();
    } else if let Some(most) = view.programs.first() {
        out = format!("Most of it by {} ({})", named(most), spoken(most.amount.sum()));
        if let Some(second) = view.programs.get(1) {
            out += &format!(", then {} ({})", named(second), spoken(second.amount.sum()));
        }
        out.push('.');
    } else if let Some((name, _, amount)) = sums.networks.first().filter(|_| sums.networks.len() > 1) {
        out = format!("Most of it over {name} ({}).", spoken(amount.sum()));
    }
    let Some(usual) = sums.usual.filter(|usual| *usual > 0) else { return out };
    let per_day = sums.total.sum() / sums.days.max(1) as u64;
    let running = view.span == Span::Day && view.back == 0;
    let (more, less) = (per_day.saturating_sub(usual), usual.saturating_sub(per_day));
    let compared = match view.span {
        Span::Day if view.range(today).1 < today - 30 => String::new(),
        Span::Day if more > usual / 10 => format!(" {} more than on a usual day.", spoken(more)),
        // a day that is still going on is no less than usual, only not over yet
        Span::Day if running => format!(" A usual day has {}.", spoken(usual)),
        Span::Day if less > usual / 10 => format!(" {} less than on a usual day.", spoken(less)),
        Span::Day => " As much as on a usual day.".to_owned(),
        _ => String::new(),
    };
    (out + &compared).trim().to_owned()
}

// ---- switched off -----------------------------------------------------------------------------------

/// What a page shows while it is switched off. True when somebody wants it on.
pub(crate) fn switched_off(ui: &mut Ui, fit: bool, icon: Icon, title: &str, words: &str) -> bool {
    let room = ui.available_width();
    let width = room.min(560.0);
    let mut wanted = false;
    if fit {
        ui.add_space((ui.available_height() * 0.5 - 130.0).max(10.0));
    }
    ui.horizontal(|ui| {
        ui.add_space((room - width) / 2.0);
        ui.vertical(|ui| {
            ui.set_width(width);
            card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.add_space(6.0);
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
                ui.painter().circle_filled(head.center(), 28.0, accent().gamma_multiply(0.18));
                icons::draw(ui.painter(), Rect::from_center_size(head.center(), vec2(28.0, 28.0)), icon, accent());
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(title).size(17.0).strong().color(TEXT()));
                    ui.add(egui::Label::new(RichText::new(words).size(12.0).color(MUTED())).wrap());
                    wanted = action_button(ui, Some(Icon::Play), "Switch it on", accent(), true).clicked();
                });
                ui.add_space(6.0);
            });
        });
    });
    wanted
}

// ---- the band at the top ------------------------------------------------------------------------------

/// True when somebody wants to know where the data went.
fn hero(ui: &mut Ui, cx: &TabCtx, page: &mut Page, today: i64) -> bool {
    let mut wanted = None;
    let mut turn = 0;
    let mut where_to = false;
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            ring(ui, &page.view);
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 108.0;
            let wide = ui.available_width() > 860.0;
            let tiles = tiles(&page.view);
            let text_w = if wide { ui.available_width() - tiles.len() as f32 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        let about = "Everything that goes through the network adapters of this PC. What passes inside your own network, such as copying to another PC, is in it, too. 1 GB is 1000 MB, as the providers count.";
                        ui.label(RichText::new("Data usage").size(18.0).strong().color(TEXT())).on_hover_text(about);
                        pills(ui, &page.view);
                    });
                    ui.add(egui::Label::new(RichText::new(sentence(&page.view, today)).size(11.5).color(MUTED())).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (value, caption, color, tip) in &tiles {
                        number_tile(ui, TILE, value, caption, *color).on_hover_text(tip);
                    }
                }
            });
            if !wide {
                let items: Vec<(String, &str, Color32, String)> = tiles;
                number_tiles(ui, 96.0, &items);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (span, name, hint) in Span::ALL {
                    if pill_button(ui, None, name, page.view.span == span, accent()).on_hover_text(hint).clicked() {
                        wanted = Some(span);
                    }
                }
                ui.add_space(8.0);
                let (first, _) = page.view.range(today);
                if first > page.view.sums.oldest.unwrap_or(today) && ghost_button(ui, None, "Earlier", accent()).clicked() {
                    turn = 1;
                }
                if page.view.back > 0 {
                    if ghost_button(ui, None, "Later", accent()).clicked() {
                        turn = -1;
                    }
                    if ghost_button(ui, None, "Now", accent()).clicked() {
                        turn = -page.view.back;
                    }
                }
                ui.add_space(8.0);
                if let Some(name) = page.view.only.clone() {
                    if ghost_button(ui, Some(Icon::Close), &format!("only {}", shortened(&name)), AMBER).on_hover_text("Shows all networks again").clicked() {
                        page.view.only = None;
                    }
                }
                if let Some(name) = page.view.alone().map(|sum| sum.name.clone()) {
                    if ghost_button(ui, Some(Icon::Close), &format!("{} alone", shortened(&name)), AMBER).on_hover_text("Shows all programs again").clicked() {
                        page.view.chosen = None;
                    }
                }
                let tip = "A line for every day, network and program of what is shown here, for Excel and others.";
                let something = page.view.sums.total.sum() > 0;
                page.saver.button(ui, "data-usage", tip, cx.utc_offset, something, || page.view.table(today));
                if cfg!(windows) && something {
                    let tip = "The computers every program has sent to, and whether anybody was at the PC then";
                    where_to = ghost_button(ui, Some(Icon::Eye), "Where did it go?", accent()).on_hover_text(tip).clicked();
                }
            });
        });
    });
    if let Some(span) = wanted.filter(|span| *span != page.view.span) {
        page.view.go(span, 0);
    }
    if turn != 0 {
        page.view.go(page.view.span, page.view.back + turn);
    }
    where_to
}

fn shortened(name: &str) -> String {
    const LONGEST: usize = 24;
    if name.chars().count() <= LONGEST { name.to_owned() } else { name.chars().take(LONGEST - 1).collect::<String>().trim_end().to_owned() + "…" }
}

/// What is left of the limit; without one, today beside a usual day.
fn ring(ui: &mut Ui, view: &View) {
    let sums = &view.sums;
    let (share, color, value, caption) = match &sums.plan {
        Some(plan) => (plan.share(), plan_color(plan), format!("{:.0} %", (plan.share() * 100.0).floor()), format!("of {}", spoken(plan.size))),
        None => (sums.usual.map_or(0.0, |usual| sums.today.sum() as f32 / usual.max(1) as f32), accent(), spoken(sums.today.sum()), "today".to_owned()),
    };
    let shown = tabs::anim(ui, Id::new("data_ring"), share.min(1.0));
    let response = ui.scope(|ui| progress_ring(ui, 84.0, shown.max(0.02), color, &value, &caption)).response;
    response.on_hover_text(match (&sums.plan, sums.usual) {
        (Some(plan), _) => format!("{} of {} are used", spoken(plan.used), spoken(plan.size)),
        (None, Some(usual)) => format!("Today {}. A usual day has {}, which fills the ring.", spoken(sums.today.sum()), spoken(usual)),
        (None, None) => "Everything of today".to_owned(),
    });
}

fn plan_color(plan: &Plan) -> Color32 {
    match plan.share() {
        share if share >= 1.0 => RED,
        share if share >= 0.8 => AMBER,
        _ => GREEN,
    }
}

fn pills(ui: &mut Ui, view: &View) {
    if let Some((done, all)) = view.sums.reading {
        status_pill(ui, &format!("reading the last weeks, {done} of {all} days"), BLUE, true).on_hover_text(here!("Windows has counted for two months already. Pulse reads that once and keeps it."));
        return;
    }
    if let Some(network) = view.sums.known.iter().find(|network| network.connected) {
        status_pill(ui, &format!("counts {}", network.name), GREEN, true);
        if network.limited {
            status_pill(ui, "metered", AMBER, false).on_hover_text(here!("In Windows this network is marked as one that costs or that ends somewhere."));
        }
    } else if view.sums.own {
        status_pill(ui, "counts by itself", GREEN, true).on_hover_text("This system keeps no record of the past, so Pulse counts from the day it was started first.");
    }
}

fn tiles(view: &View) -> Vec<(String, &'static str, Color32, String)> {
    let sums = &view.sums;
    let exactly = |bytes: u64| format!("{} bytes. In the units of Windows: {}.", group_thousands(bytes), fmt_bytes(bytes));
    let mut tiles = vec![
        (spoken(sums.total.down), "downloaded", DOWN, exactly(sums.total.down)),
        (spoken(sums.total.up), "uploaded", UP, exactly(sums.total.up)),
        (spoken(sums.total.sum()), "together", PURPLE, exactly(sums.total.sum())),
    ];
    if view.span == Span::Day {
        tiles.extend(sums.usual.map(|usual| (spoken(usual), "on a usual day", ORANGE, "Down and up together, from the last 30 days.".to_owned())));
    } else if sums.days > 0 {
        let days = if sums.days == 1 { "1 day".to_owned() } else { format!("{} days", sums.days) };
        tiles.push((spoken(sums.total.sum() / sums.days as u64), "a day on average", ORANGE, format!("Down and up together, over the {days} on which something passed.")));
    }
    tiles
}

// ---- the bars -------------------------------------------------------------------------------------------

/// How high the bars can be above and below the line in the middle, in whole steps, in bytes.
#[derive(Debug, PartialEq)]
struct Scale {
    step: f64,
    above: f64,
    below: f64,
}

impl Scale {
    /// `lines`: about how many of them there is room for.
    fn of(down: u64, up: u64, lines: f32) -> Scale {
        let least = (down + up).max(1) as f64 / lines.max(2.0) as f64;
        let ten = 10f64.powf(least.log10().floor());
        let step = [1.0, 2.0, 5.0].into_iter().map(|n| n * ten).find(|step| *step >= least * 0.999).unwrap_or(10.0 * ten).max(1000.0);
        let whole = |bytes: u64| (bytes as f64 / step).ceil().max(1.0) * step;
        Scale { step, above: whole(down), below: whole(up) }
    }

    fn whole(&self) -> f64 {
        self.above + self.below
    }
}

/// "500 MB", "1.5 GB": the words at the lines of a chart.
fn short(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut value, mut unit) = (bytes, 0);
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let text = format!("{value:.1}");
    format!("{} {}", text.strip_suffix(".0").unwrap_or(&text), UNITS[unit])
}

/// The bars, and in the large view of the card the numbers below them.
fn times(ui: &mut Ui, view: &mut View, today: i64, height: f32) {
    if !zoom::in_sheet() {
        bars(ui, view, today, height);
        return;
    }
    bars(ui, view, today, (height * 0.5).clamp(220.0, 340.0));
    ui.add_space(8.0);
    let left = ui.available_height();
    one_by_one(ui, view, today, left);
}

fn bars(ui: &mut Ui, view: &mut View, today: i64, height: f32) {
    const LEGEND: f32 = 18.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height.max(110.0)), Sense::hover());
    let plot = Rect::from_min_max(pos2(area.left(), area.top() + LEGEND), area.max);
    let axis = view.sums.axis;
    let alone = view.alone().filter(|sum| sum.bars.len() == axis.count);
    let part: Option<Vec<Amount>> = alone.map(|sum| sum.bars.clone());
    let name = alone.map(|sum| sum.name.clone());
    legend(ui, area, view, part.as_deref(), name.as_deref());

    let open = axis.unit != Unit::Hour;
    let sense = if open { Sense::click() } else { Sense::hover() };
    let response = ui.interact(plot, ui.id().with("data_bars"), sense);
    let painter = ui.painter();
    painter.rect_filled(plot, 6.0, chart_bg());
    let inner = Rect::from_min_max(pos2(plot.left() + 54.0, plot.top() + 9.0), pos2(plot.right() - 8.0, plot.bottom() - 18.0));
    if inner.height() < 40.0 || inner.width() < 80.0 {
        return;
    }
    let all = &view.sums.bars;
    let most = |of: fn(&Amount) -> u64| all.iter().map(of).max().unwrap_or(0);
    let (down, up) = (most(|a| a.down), most(|a| a.up));
    if down + up == 0 {
        let words = if view.busy || view.sums.reading.is_some() { "Reading" } else { "Nothing was used in this time" };
        painter.text(inner.center(), Align2::CENTER_CENTER, words, FontId::proportional(12.0), MUTED());
        return;
    }
    let scale = Scale::of(down, up, inner.height() / 30.0);
    let zero = inner.top() + inner.height() * (scale.above / scale.whole()) as f32;
    let at = |bytes: f64| inner.height() * (bytes / scale.whole()) as f32;
    for (side, end) in [(-1.0, scale.above), (1.0, scale.below)] {
        let mut level = if side < 0.0 { 0.0 } else { scale.step };
        while level <= end * 1.001 {
            let y = zero + side * at(level);
            painter.hline(inner.left()..=inner.right(), y, stroke(1.0, if level == 0.0 { MUTED().gamma_multiply(0.6) } else { grid_color() }));
            let words = if level == 0.0 { "0".to_owned() } else { short(level) };
            painter.text(pos2(inner.left() - 7.0, y), Align2::RIGHT_CENTER, words, FontId::proportional(9.5), DIM());
            level += scale.step;
        }
    }

    let slot = inner.width() / axis.count as f32;
    let width = (slot * 0.66).clamp(2.0, 44.0);
    let pointed = zoom::pointer(ui).filter(|p| plot.contains(*p)).map(|p| ((p.x - inner.left()) / slot).floor()).filter(|n| (0.0..axis.count as f32).contains(n)).map(|n| n as usize);
    let column = |n: usize| Rect::from_min_size(pos2(inner.left() + n as f32 * slot, inner.top()), vec2(slot, inner.height()));
    if view.span == Span::Day && open {
        // the day that the rest of the page is about
        if let Some(n) = axis.bar(view.range(today).1) {
            painter.rect_filled(column(n), 3.0, accent().gamma_multiply(0.12));
        }
    }
    if let Some(n) = pointed {
        painter.rect_filled(column(n), 3.0, faint(8));
    }
    let every = match axis.unit {
        Unit::Hour => if slot * 3.0 < 34.0 { 6 } else { 3 },
        _ => (46.0 / slot).ceil().max(1.0) as usize,
    };
    let others = Color32::from_gray(if dark() { 86 } else { 190 });
    for (n, whole) in all.iter().enumerate() {
        let middle = inner.left() + (n as f32 + 0.5) * slot;
        if n % every == 0 {
            // an hour begins at its left edge
            let x = if axis.unit == Unit::Hour { inner.left() + n as f32 * slot } else { middle };
            painter.text(pos2(x, inner.bottom() + 10.0), Align2::CENTER_CENTER, bar_label(view, n), FontId::proportional(9.5), DIM());
        }
        let one = part.as_ref().map(|part| part[n]);
        for (which, bytes, own, color) in [(0, whole.down, one.map(|a| a.down), DOWN), (1, whole.up, one.map(|a| a.up), UP)] {
            let grown = |key: u8, bytes: u64| tabs::anim(ui, Id::new(("data_bar", which, key, axis.unit as u8, axis.count, n)), (bytes as f64 / scale.whole()) as f32) * inner.height();
            let draw = |length: f32, color: Color32| {
                // a little of something is not nothing
                if length < 0.05 {
                    return;
                }
                let length = length.max(1.0);
                let (from, to, corners) = if which == 0 { (zero - length, zero, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }) } else { (zero + 1.0, zero + 1.0 + length, CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }) };
                painter.rect_filled(Rect::from_min_max(pos2(middle - width / 2.0, from), pos2(middle + width / 2.0, to)), corners, color);
            };
            match own {
                Some(own) => {
                    draw(grown(0, bytes), others);
                    draw(grown(1, own.min(bytes)), color);
                }
                None => draw(grown(0, bytes), color),
            }
        }
    }

    if let Some(n) = pointed {
        let whole = all[n];
        let mut rows = vec![Readout::plain(format!("{}   {}", bar_words(view, n), spoken(whole.sum())), TEXT())];
        rows.push(Readout { text: format!("down  {}", spoken(whole.down)), color: MUTED(), dot: Some(DOWN) });
        rows.push(Readout { text: format!("up  {}", spoken(whole.up)), color: MUTED(), dot: Some(UP) });
        if let (Some(part), Some(name)) = (&part, &name) {
            rows.push(Readout::plain(format!("{name}   {}", spoken(part[n].sum())), TEXT()));
            rows.push(Readout { text: format!("down  {}", spoken(part[n].down)), color: MUTED(), dot: Some(DOWN) });
            rows.push(Readout { text: format!("up  {}", spoken(part[n].up)), color: MUTED(), dot: Some(UP) });
        } else if open {
            let mut most: Vec<&Sum> = view.programs.iter().filter(|sum| sum.bars.len() == axis.count && sum.bars[n].sum() > 0).collect();
            most.sort_by_key(|sum| std::cmp::Reverse(sum.bars[n].sum()));
            rows.extend(most.iter().take(4).map(|sum| Readout { text: format!("{}  {}", sum.name, spoken(sum.bars[n].sum())), color: MUTED(), dot: Some(others) }));
        }
        if open && whole.sum() > 0 {
            rows.push(Readout::plain(if axis.unit == Unit::Month { "A click shows its days" } else { "A click shows its hours" }.to_owned(), DIM()));
        }
        chart::readout(ui, ui.id().with("data_bars_words"), plot, inner.left() + (n as f32 + 1.0) * slot, &rows);
    }
    if !open {
        return;
    }
    // the click counts when no second one has followed, and the pointer may be elsewhere by then
    let key = response.id.with("bar");
    if response.clicked() {
        ui.data_mut(|d| d.insert_temp(key, pointed));
    }
    let chosen = if zoom::single_click(&response) { ui.data(|d| d.get_temp::<Option<usize>>(key)).flatten() } else { None };
    let some_there = pointed.is_some_and(|n| all[n].sum() > 0);
    if some_there {
        response.on_hover_cursor(CursorIcon::PointingHand);
    }
    if let Some(n) = chosen.filter(|n| all.get(*n).is_some_and(|bar| bar.sum() > 0)) {
        let (first, _) = axis.days(n);
        let span = if axis.unit == Unit::Month { Span::Month } else { Span::Day };
        view.go(span, span.back_to(first, today));
    }
}

/// The colours, what they stand for, and how much it is.
fn legend(ui: &Ui, area: Rect, view: &View, part: Option<&[Amount]>, name: Option<&str>) {
    let painter = ui.painter();
    let sum = |bars: &[Amount]| bars.iter().copied().sum::<Amount>();
    let all = sum(&view.sums.bars);
    let mut entries = Vec::new();
    if let (Some(part), Some(name)) = (part, name) {
        let own = sum(part);
        entries.push((format!("{name}, down  {}", spoken(own.down)), DOWN));
        entries.push((format!("up  {}", spoken(own.up)), UP));
        entries.push((format!("everything  {}", spoken(all.sum())), Color32::from_gray(if dark() { 110 } else { 176 })));
    } else {
        entries.push((format!("down  {}", spoken(all.down)), DOWN));
        entries.push((format!("up  {}", spoken(all.up)), UP));
    }
    let mut x = area.left() + 2.0;
    for (words, color) in entries {
        let galley = painter.layout_no_wrap(words, FontId::proportional(10.5), MUTED());
        if x + galley.size().x + 16.0 > area.right() {
            break;
        }
        painter.rect_filled(Rect::from_center_size(pos2(x + 4.0, area.top() + 7.0), vec2(8.0, 8.0)), 2.5, color);
        let width = galley.size().x;
        painter.galley(pos2(x + 13.0, area.top() + 7.0 - galley.size().y / 2.0), galley, MUTED());
        x += width + 28.0;
    }
}

/// Below a bar.
fn bar_label(view: &View, n: usize) -> String {
    let axis = view.sums.axis;
    let day = axis.days(n).0;
    match axis.unit {
        Unit::Hour => format!("{n}:00"),
        Unit::Month => when::month(day as f64 * DAY_S, 0).split(' ').next().unwrap_or_default().to_owned(),
        Unit::Day if axis.count <= 7 => with_weekday(day),
        Unit::Day => named_day(day),
    }
}

/// Beside the pointer and in the list.
fn bar_words(view: &View, n: usize) -> String {
    let axis = view.sums.axis;
    let day = axis.days(n).0;
    match axis.unit {
        Unit::Hour => format!("{n}:00 to {}:00", n + 1),
        Unit::Month => when::month(day as f64 * DAY_S, 0),
        Unit::Day => with_weekday(day),
    }
}

/// The numbers of the bars, the latest first.
fn one_by_one(ui: &mut Ui, view: &View, today: i64, height: f32) {
    const COLUMNS: [Column; 4] = [words("When", 0.0, 0, ""), numbers("Down", 78.0, 0, ""), numbers("Up", 78.0, 0, ""), numbers("Together", 82.0, 1, "")];
    let sums = &view.sums;
    let lines: Vec<usize> = (0..sums.bars.len()).rev().filter(|n| sums.bars[*n].sum() > 0).collect();
    if lines.is_empty() {
        crate::tabs_processes::nothing_to_show(ui, Icon::Chart, "Nothing yet", "It is counted while Pulse runs.");
        return;
    }
    let mut table = Table::new("data_lines", &COLUMNS, height);
    table.least = 330.0;
    table.show(ui, lines.len(), &mut |i, pen| {
        let n = lines[i];
        let now = sums.axis.unit == Unit::Day && sums.axis.days(n).0 == today;
        pen.name(&bar_words(view, n), if now { "today" } else { "" });
        amounts(pen, sums.bars[n]);
    });
}

fn amounts(pen: &mut crate::table::Pen, amount: Amount) {
    let words = |bytes: u64| if bytes == 0 { NOTHING.to_owned() } else { spoken(bytes) };
    pen.number(&words(amount.down));
    pen.number(&words(amount.up));
    pen.colored_number(&words(amount.sum()), TEXT());
}

// ---- so far -------------------------------------------------------------------------------------------

fn so_far(ui: &mut Ui, view: &mut View, height: f32) {
    const COLUMNS: [Column; 4] = [
        words("When", 0.0, 0, ""),
        numbers("Down", 74.0, 0, "What was loaded"),
        numbers("Up", 74.0, 0, "What was sent"),
        numbers("Together", 78.0, 1, ""),
    ];
    let mut table = Table::new("data_so_far", &COLUMNS, height);
    table.clicks = Clicks::Choose;
    table.rest = 128.0;
    // all lines stand in the card without scrolling
    let lines = view.sums.so_far.len().max(1) as f32;
    table.row = ((height - 22.0) / lines).floor().clamp(18.0, 26.0);
    let shown = (view.span, view.back);
    let rows: &[Row] = &view.sums.so_far;
    let answer = table.show(ui, rows.len(), &mut |i, pen| {
        let row = &rows[i];
        pen.about(&row.words, row.leads == Some(shown));
        pen.tip(|| match row.leads {
            Some(_) => format!("{}: {} down, {} up. A click shows it.", row.words, spoken(row.amount.down), spoken(row.amount.up)),
            None => "By full hours".to_owned(),
        });
        pen.name(&row.words, "");
        amounts(pen, row.amount);
    });
    if let Some((span, back)) = answer.clicked.and_then(|i| rows[i].leads) {
        view.go(span, back);
    }
}

// ---- the programs ---------------------------------------------------------------------------------------

/// What somebody wants of a program in a list.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Wish {
    Limit,
    Block(bool),
    Folder,
    Ask,
    /// The other page that knows something about it: how much it was, or where it went.
    Elsewhere,
}

/// The menu of a program in a list. `elsewhere`: sign and words of the way to the other page.
pub(crate) fn program_menu(ui: &mut Ui, id: &str, rules: Option<&firewall::Rules>, elsewhere: Option<(Icon, &str)>) -> Option<Wish> {
    let mut wish = None;
    let mut line = |ui: &mut Ui, icon: Icon, color: Color32, words: &str, what: Wish| {
        if menu_row(ui, icon, color, true, words) {
            wish = Some(what);
            ui.close_menu();
        }
    };
    ui.set_min_width(236.0);
    let is_file = id.contains(['\\', '/']);
    if let Some((icon, words)) = elsewhere {
        line(ui, icon, accent(), words, Wish::Elsewhere);
        menu_line(ui);
    }
    if is_file {
        line(ui, Icon::Gauge, accent(), "Limit its speed…", Wish::Limit);
    }
    if is_file && firewall::AVAILABLE {
        match rules.and_then(|rules| rules.of(id)) {
            Some(rule) if rule.by_pulse => line(ui, Icon::Globe, GREEN, "Allow internet again", Wish::Block(false)),
            None if firewall::refused(id).is_none() => line(ui, Icon::Block, ORANGE, "Block internet", Wish::Block(true)),
            _ => {}
        }
    }
    if is_file {
        menu_line(ui);
        line(ui, Icon::Folder, MUTED(), "Show its file", Wish::Folder);
    }
    line(ui, Icon::Search, MUTED(), "What is this? (web search)", Wish::Ask);
    wish
}

/// Does what was chosen in the menu, except for the way to the other page.
pub(crate) fn fulfil(ctx: &egui::Context, cx: &TabCtx, state: &mut TabState, id: &str, name: &str, wish: Wish) {
    match wish {
        Wish::Limit => {
            let running = cx.snap.processes.iter().find(|p| win::process_image_name(p.pid).is_some_and(|path| path.eq_ignore_ascii_case(id)));
            state.limits.open(ctx, running.map_or(0, |p| p.pid), name, id, Aim::File);
        }
        Wish::Block(block) => state.blocker.set(ctx, id, block, cx.snap.t_unix),
        Wish::Folder => win::show_in_folder(std::path::Path::new(id)),
        Wish::Ask => {
            let file = id.rsplit(['\\', '/']).next().filter(|file| !file.is_empty()).unwrap_or(name);
            win::search_web(&crate::words::here(format!("what is {file} in Windows")));
        }
        Wish::Elsewhere => {}
    }
}

/// The list, and what was typed into its search field.
const PROGRAMS: &str = "data_programs";

fn by_program(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, today: i64, height: f32) {
    if page.view.sums.silent {
        one_by_one(ui, &page.view, today, height);
        return;
    }
    let now = cx.snap.t_unix;
    let top = ui.cursor().top();
    if state.blocker.speaks(now) {
        state.blocker.message(ui, now);
    }
    let height = height - (ui.cursor().top() - top);
    let view = &page.view;
    if view.programs.is_empty() {
        let (title, text) = if view.busy || view.sums.reading.is_some() { ("Reading", "The last weeks are read once.") } else { ("Nothing yet", here!("Windows adds the programs with a delay of about a minute.")) };
        crate::tabs_processes::nothing_to_show(ui, Icon::List, title, text);
        return;
    }
    let lines = view.programs.len();
    finder::over(ui, PROGRAMS, "Search a program", lines, height, |ui, find, height| program_lines(ui, cx, state, page, find, height));
}

fn program_lines(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, find: &Finder, height: f32) {
    const COLUMNS: [Column; 5] = [
        words("Program", 0.0, 0, "Click one to see it alone in the bars"),
        words("Share", 70.0, 1, "Compared with the busiest one"),
        numbers("Down", 74.0, 0, "What it loaded"),
        numbers("Up", 74.0, 0, "What it sent"),
        numbers("Together", 78.0, 0, ""),
    ];
    let now = cx.snap.t_unix;
    let view = &mut page.view;
    let sort = page.programs;
    let mut order: Vec<&Sum> = view.programs.iter().collect();
    match sort.column {
        0 => order.sort_by_key(|sum| sum.name.to_lowercase()),
        2 => order.sort_by_key(|sum| std::cmp::Reverse(sum.amount.down)),
        3 => order.sort_by_key(|sum| std::cmp::Reverse(sum.amount.up)),
        _ => {}
    }
    if sort.reversed {
        order.reverse();
    }
    if !find.sift(ui, &mut order, |find, sum| find.finds_program(&sum.name, &sum.id, &[&sum.note])) {
        return;
    }
    let most = view.programs[0].amount.sum().max(1) as f64;
    let mut table = Table::new(PROGRAMS, &COLUMNS, height);
    table.clicks = Clicks::Choose;
    table.sort = Some(sort);
    table.jump = find.jump();
    let chosen = view.chosen.clone();
    let answer = table.show(ui, order.len(), &mut |i, pen| {
        let sum = order[i];
        pen.about(&sum.family, chosen.as_ref() == Some(&sum.family));
        pen.tip(|| if sum.id.is_empty() { here!("Parts of Windows and what it could not assign to a program").to_owned() } else { sum.id.clone() });
        if sum.id.contains(['\\', '/']) {
            pen.file(&sum.id, &sum.name, &sum.note);
        } else {
            pen.signed(if sum.id.is_empty() { Icon::Gear } else { Icon::Grid }, MUTED(), &sum.name, &sum.note);
        }
        pen.bar(sum.amount.sum() as f64 / most, accent());
        amounts(pen, sum.amount);
    });
    let mut wish = None;
    let rules = answer.rows.iter().any(|(_, response)| response.context_menu_opened()).then(|| state.blocker.rules(ui.ctx(), now)).flatten();
    let elsewhere = cfg!(windows).then_some((Icon::Eye, "Where its data went"));
    for (i, response) in &answer.rows {
        let sum = order[*i];
        response.context_menu(|ui| {
            if let Some(what) = program_menu(ui, &sum.id, rules.as_deref(), elsewhere) {
                wish = Some((sum.id.clone(), sum.name.clone(), sum.family.clone(), what));
            }
        });
    }
    let clicked = answer.clicked.map(|i| order[i].family.clone());
    let entered = find.first().map(|i| order[i].family.clone());
    page.programs.click(answer.heading.filter(|heading| *heading != 1));
    if let Some(family) = clicked {
        view.chosen = if view.chosen.as_ref() == Some(&family) { None } else { Some(family) };
    } else if entered.is_some() {
        view.chosen = entered;
    }
    match wish {
        Some((_, _, family, Wish::Elsewhere)) => {
            state.privacy.trail_of(ui.ctx(), Some(family));
            state.actions.open_tab = Some(Tab::Privacy);
        }
        Some((id, name, _, what)) => fulfil(ui.ctx(), cx, state, &id, &name, what),
        None => {}
    }
}

// ---- the networks -----------------------------------------------------------------------------------------

fn icon_of(kind: Kind) -> Icon {
    match kind {
        Kind::Wifi => Icon::Wifi,
        Kind::Cable => Icon::Plug,
        Kind::Mobile => Icon::Phone,
    }
}

fn networks(ui: &mut Ui, page: &mut Page, height: f32) {
    const COLUMNS: [Column; 5] = [
        words("Network", 0.0, 0, "Click one to count only that"),
        words("Share", 60.0, 1, "Compared with the busiest one"),
        numbers("Down", 74.0, 0, ""),
        numbers("Up", 74.0, 0, ""),
        numbers("Together", 78.0, 0, ""),
    ];
    let view = &mut page.view;
    if view.sums.networks.is_empty() {
        crate::tabs_processes::nothing_to_show(ui, Icon::Wifi, "Nothing in this time", "Every network with traffic gets a line here.");
        return;
    }
    let sort = page.networks;
    let mut order: Vec<&(String, Kind, Amount)> = view.sums.networks.iter().collect();
    match sort.column {
        0 => order.sort_by_key(|(name, ..)| name.to_lowercase()),
        2 => order.sort_by_key(|(.., amount)| std::cmp::Reverse(amount.down)),
        3 => order.sort_by_key(|(.., amount)| std::cmp::Reverse(amount.up)),
        _ => {}
    }
    if sort.reversed {
        order.reverse();
    }
    let most = view.sums.networks[0].2.sum().max(1) as f64;
    let mut table = Table::new("data_networks", &COLUMNS, height);
    table.clicks = Clicks::Choose;
    table.sort = Some(sort);
    let only = view.only.clone();
    let answer = table.show(ui, order.len(), &mut |i, pen| {
        let (name, kind, amount) = order[i];
        let known = view.sums.known.iter().find(|network| network.name == *name);
        let here = known.is_some_and(|network| network.connected);
        let note = match (here, known.is_some_and(|network| network.limited)) {
            (true, true) => "now, metered",
            (true, false) => "now",
            (false, true) => "metered",
            _ => "",
        };
        pen.about(name, only.as_ref() == Some(name));
        pen.tip(|| format!("{}: {}", kind.words(), name));
        pen.signed(icon_of(*kind), if here { GREEN } else { MUTED() }, name, note);
        pen.bar(amount.sum() as f64 / most, CYAN);
        amounts(pen, *amount);
    });
    let clicked = answer.clicked.map(|i| order[i].0.clone());
    page.networks.click(answer.heading.filter(|heading| *heading != 1));
    if let Some(name) = clicked {
        view.only = if view.only.as_ref() == Some(&name) { None } else { Some(name) };
    }
}

// ---- habits ------------------------------------------------------------------------------------------------

/// Small bars without a scale: down above the line, up below it.
fn both_ways(painter: &egui::Painter, rect: Rect, bars: &[Amount], strong: Option<usize>) {
    let most = |of: fn(&Amount) -> u64| bars.iter().map(of).max().unwrap_or(0) as f32;
    let (down, up) = (most(|bar| bar.down), most(|bar| bar.up));
    if down + up <= 0.0 {
        return;
    }
    let zero = rect.top() + rect.height() * down / (down + up);
    let slot = rect.width() / bars.len() as f32;
    let width = (slot * 0.7).min(28.0);
    painter.hline(rect.left()..=rect.right(), zero, stroke(1.0, grid_color()));
    for (n, bar) in bars.iter().enumerate() {
        let middle = rect.left() + (n as f32 + 0.5) * slot;
        let long = |bytes: u64| rect.height() * bytes as f32 / (down + up);
        let light = if strong.is_none_or(|strong| strong == n) { 1.0 } else { 0.72 };
        for (from, to, color) in [(zero - long(bar.down), zero, DOWN), (zero, zero + long(bar.up), UP)] {
            painter.rect_filled(Rect::from_min_max(pos2(middle - width / 2.0, from), pos2(middle + width / 2.0, to)), 1.5, color.gamma_multiply(light));
        }
    }
}

/// When in the day the traffic is.
fn by_hour(ui: &mut Ui, view: &View, height: f32) {
    let Some(hours) = &view.hours else { return };
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height.max(46.0)), Sense::hover());
    let plot = area.with_max_y(area.bottom() - 15.0);
    let slot = plot.width() / hours.len() as f32;
    let pointed = zoom::pointer(ui).filter(|at| area.contains(*at)).map(|at| (((at.x - plot.left()) / slot) as usize).min(hours.len() - 1));
    let painter = ui.painter();
    if let Some(n) = pointed {
        painter.rect_filled(Rect::from_min_size(pos2(plot.left() + n as f32 * slot, plot.top()), vec2(slot, plot.height())), 3.0, faint(8));
    }
    both_ways(painter, plot, hours, None);
    let every = if slot * 3.0 < 34.0 { 6 } else { 3 };
    for n in (0..=hours.len()).step_by(every) {
        let align = if n == 0 { Align2::LEFT_CENTER } else if n == hours.len() { Align2::RIGHT_CENTER } else { Align2::CENTER_CENTER };
        painter.text(pos2(plot.left() + n as f32 * slot, area.bottom() - 6.0), align, format!("{n}:00"), FontId::proportional(9.5), DIM());
    }
    if let Some(n) = pointed {
        let rows = [
            Readout::plain(format!("{n}:00 to {}:00   {}", n + 1, spoken(hours[n].sum())), TEXT()),
            Readout { text: format!("down  {}", spoken(hours[n].down)), color: MUTED(), dot: Some(DOWN) },
            Readout { text: format!("up  {}", spoken(hours[n].up)), color: MUTED(), dot: Some(UP) },
            Readout::plain("on an average day".to_owned(), DIM()),
        ];
        chart::readout(ui, ui.id().with("data_hours_words"), area, plot.left() + (n as f32 + 1.0) * slot, &rows);
    }
}

fn glance_words(view: &View, today: i64) -> String {
    if view.span != Span::Day {
        return span_words(view, today);
    }
    let last = view.range(today).1;
    format!("{} to {}", named_day(last - 29), named_day(last))
}

/// The busiest and the quietest, and what it comes to.
fn glance(ui: &mut Ui, view: &View, today: i64) {
    const LINE: f32 = 15.0;
    let sums = &view.sums;
    let day = |(number, bytes): (i64, u64)| format!("{}, {}", if number == today { "today".to_owned() } else { with_weekday(number) }, spoken(bytes));
    let mut facts: Vec<(&'static str, String)> = Vec::new();
    facts.extend(sums.most.map(|most| ("Busiest day", day(most))));
    let hour = view.hours.as_ref().and_then(|hours| hours.iter().enumerate().max_by_key(|(_, hour)| hour.sum()));
    facts.extend(hour.filter(|(_, hour)| hour.sum() > 0).map(|(n, hour)| ("Busiest hour", format!("{n}:00 to {}:00, {} on average", n + 1, spoken(hour.sum())))));
    let per_day = if view.span == Span::Day { sums.usual } else { (sums.days > 1).then(|| sums.total.sum() / sums.days as u64) };
    facts.extend(per_day.map(|bytes| ("At this pace", format!("{} in 30 days", spoken(bytes * 30)))));
    if sums.total.sum() > 0 {
        facts.push(("Goes up", format!("{:.0} % of everything", 100.0 * sums.total.up as f64 / sums.total.sum() as f64)));
    }
    facts.extend(sums.least.filter(|least| Some(*least) != sums.most).map(|least| ("Quietest day", day(least))));
    facts.extend(sums.record.filter(|record| Some(*record) != sums.most).map(|record| ("The most ever", day(record))));
    let gap = ui.spacing().item_spacing.y;
    if let Some(room) = room_left(ui) {
        facts.truncate(((room + gap) / (LINE + gap)).floor().max(1.0) as usize);
    }
    fact_rows(ui, &facts, 1, 96.0);
}

// ---- the limit ---------------------------------------------------------------------------------------------

fn data_limit(ui: &mut Ui, set: &mut UserSettings, view: &View, today: i64, now: f64) {
    ui.spacing_mut().item_spacing.y = 6.0;
    let Some(plan) = &view.sums.plan else {
        let words = "For internet that is sold by the gigabyte: Pulse counts down, says when it will be used up, and tells you at 80 % and at 100 %.";
        ui.add(egui::Label::new(RichText::new(words).size(11.5).color(MUTED())).wrap());
        ui.label(RichText::new("How much do you have?").size(12.0).color(TEXT()));
        let sizes = [("5", "5 GB", ""), ("10", "10 GB", ""), ("30", "30 GB", ""), ("50", "50 GB", ""), ("100", "100 GB", ""), ("300", "300 GB", ""), ("1000", "1 TB", "")];
        if let Some(key) = choices(ui, "", &sizes, &[]) {
            set.data_plan_gb = key.parse().unwrap_or(100.0);
            if set.data_plan_from == 0 {
                set.data_plan_from = Span::Month.range(0, today).0;
            }
        }
        small(ui, "Any other amount, the period and the networks that count can be set after that.");
        return;
    };
    meter(ui, plan, now);
    let (text, color) = forecast(plan, now);
    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(color)).wrap());
    ui.add_space(2.0);

    field_row(ui, "My limit", |ui| {
        if ghost_button(ui, Some(Icon::Close), "No limit", MUTED()).clicked() {
            set.data_plan_gb = 0.0;
        } else {
            ui.add(egui::DragValue::new(&mut set.data_plan_gb).range(0.1..=100_000.0).speed(1.0).max_decimals(1).suffix(" GB")).on_hover_text("Drag it, or click and type");
        }
    });
    let every = [("month", "Month", "From a day of the calendar to the same day of the next month"), ("30days", "30 days", ""), ("week", "Week", ""), ("day", "Day", "")];
    if let Some(key) = choice_field(ui, "For a", "", &set.data_plan_every, &every) {
        set.data_plan_every = key.to_owned();
    }
    begins(ui, set, today);
    counted(ui, set, view);
    switch_row(ui, &mut set.data_plan_down, "Only what comes down counts", "Some providers do not count the upload");
}

/// How full it is, with a mark for the time that has passed.
fn meter(ui: &mut Ui, plan: &Plan, now: f64) {
    let color = plan_color(plan);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let painter = ui.painter();
    let line = rect.top() + 11.0;
    let used = painter.text(pos2(rect.left(), line), Align2::LEFT_CENTER, spoken(plan.used), FontId::proportional(17.0), TEXT());
    let left = if plan.used > plan.size { format!("{} over it", spoken(plan.used - plan.size)) } else { format!("{} left", spoken(plan.left())) };
    let end = painter.text(pos2(rect.right(), line), Align2::RIGHT_CENTER, left, FontId::proportional(13.0), color);
    let (of, font) = fit_text(painter, &format!("of {}", spoken(plan.size)), 11.5, 9.0, (end.left() - used.right() - 14.0).max(10.0), MUTED());
    painter.text(pos2(used.right() + 6.0, line + 2.0), Align2::LEFT_CENTER, of, font, MUTED());

    let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 17.0), pos2(rect.right(), rect.bottom() - 6.0));
    painter.rect_filled(bar, 5.5, TRACK());
    let full = tabs::anim(ui, Id::new("data_limit_bar"), plan.share().clamp(0.0, 1.0));
    if full > 0.0 {
        painter.rect_filled(bar.with_max_x(bar.left() + (bar.width() * full).max(8.0)), 5.5, color);
    }
    let gone = ((now - plan.first as f64) / (plan.next - plan.first).max(1) as f64).clamp(0.0, 1.0) as f32;
    let x = bar.left() + bar.width() * gone;
    painter.line_segment([pos2(x, bar.top() - 4.0), pos2(x, bar.bottom() + 4.0)], stroke(2.0, TEXT()));
    response.on_hover_text(format!("The line is now: {:.0} % of the time has passed, and {:.0} % of the data is used.", gone * 100.0, plan.share() * 100.0));
}

/// What comes of it when it goes on like this.
fn forecast(plan: &Plan, now: f64) -> (String, Color32) {
    let next = if plan.next as f64 - now < 1.0 { "midnight".to_owned() } else { named_day(plan.next) };
    let left_days = (plan.next as f64 - now).max(0.0);
    if plan.left() == 0 {
        return (format!("Used up. The next period begins {}.", if next == "midnight" { "at midnight".to_owned() } else { format!("on {next}") }), RED);
    }
    let gone = (now - plan.first as f64).max(0.01);
    let per_day = if left_days >= 1.5 { format!(" {} a day are left for the {:.0} days until then.", spoken((plan.left() as f64 / left_days) as u64), left_days.ceil()) } else { String::new() };
    match plan.ends(now) {
        Some(end) => {
            let early = plan.next as f64 - end;
            let when = if end - now < 1.0 { "within a day".to_owned() } else { format!("on {}", named_day(end.floor() as i64)) };
            let color = if early > 1.0 { ORANGE } else { AMBER };
            (format!("At this pace it is used up {when}, before the next period begins ({next}).{per_day}"), color)
        }
        None if plan.used == 0 => (format!("Nothing is used yet. It has to last until {next}."), MUTED()),
        None => {
            let all = plan.used as f64 / gone * (plan.next - plan.first) as f64;
            (format!("It lasts until {next}: at this pace about {} will be used.{per_day}", spoken(all.min(plan.size as f64) as u64)), MUTED())
        }
    }
}

/// The day on which a period begins.
fn begins(ui: &mut Ui, set: &mut UserSettings, today: i64) {
    let (first, _) = datause::period(&set.data_plan_every, set.data_plan_from, today);
    match set.data_plan_every.as_str() {
        "day" => {}
        "week" => {
            const DAYS: [(&str, &str, &str); 7] = [("0", "Mon", ""), ("1", "Tue", ""), ("2", "Wed", ""), ("3", "Thu", ""), ("4", "Fri", ""), ("5", "Sat", ""), ("6", "Sun", "")];
            let weekday = |number: i64| when::civil(number as f64 * DAY_S, 0).weekday as i64;
            if let Some(key) = choice_field(ui, "It begins on", "", &weekday(first).to_string(), &DAYS) {
                let wanted: i64 = key.parse().unwrap_or(0);
                set.data_plan_from = today - (weekday(today) - wanted).rem_euclid(7);
            }
        }
        "30days" => {
            let mut began = first;
            field_row(ui, "The present one began", |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if first < today && ghost_button(ui, None, "+", accent()).on_hover_text("A day later").clicked() {
                    began += 1;
                }
                ui.label(RichText::new(named_day(first)).size(12.0).color(TEXT()));
                if first > today - 29 && ghost_button(ui, None, "-", accent()).on_hover_text("A day earlier").clicked() {
                    began -= 1;
                }
            });
            if began != first {
                set.data_plan_from = began;
            }
        }
        _ => {
            let mut day = when::civil(set.data_plan_from as f64 * DAY_S, 0).day;
            field_row(ui, "It begins on day", |ui| {
                if ui.add(egui::DragValue::new(&mut day).range(1..=31).speed(0.08)).on_hover_text("Of every month; the day on which your package is renewed").changed() {
                    // January has them all
                    set.data_plan_from = when::day_number(when::unix(2026, 1, day.clamp(1, 31), 0.0, 0), 0);
                }
            });
        }
    }
}

/// Which networks the limit is for.
fn counted(ui: &mut Ui, set: &mut UserSettings, view: &View) {
    let known = &view.sums.ever;
    if known.len() < 2 {
        return;
    }
    let some = !set.data_plan_nets.is_empty();
    let which = [("all", "All networks", ""), ("some", "Only some", "For example the phone that shares its internet")];
    match choice_field(ui, "It counts in", "", if some { "some" } else { "all" }, &which) {
        Some("some") => {
            let now = view.sums.known.iter().find(|network| network.connected).map(|network| network.name.clone());
            set.data_plan_nets = vec![view.only.clone().or(now).unwrap_or_else(|| known[0].0.clone())];
        }
        Some(_) => set.data_plan_nets.clear(),
        None => {}
    }
    if !some {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for (name, kind) in known {
            let on = set.data_plan_nets.contains(name);
            if pill_button(ui, Some(icon_of(*kind)), &shortened(name), on, accent()).on_hover_text(name).clicked() {
                if on {
                    set.data_plan_nets.retain(|net| net != name);
                } else {
                    set.data_plan_nets.push(name.clone());
                }
            }
        }
    });
}

// ---- for other places ------------------------------------------------------------------------------------

/// The numbers for a tile: today, this month, and the last days one by one.
#[derive(Clone, Default)]
struct Short {
    today: Amount,
    month: Amount,
    days: Vec<Amount>,
    plan: Option<Plan>,
}

impl Short {
    fn of(cx: &TabCtx, days: i64) -> Short {
        let today = when::day_number(cx.snap.t_unix, cx.utc_offset);
        let state = datause::hub();
        let all = |first: i64, last: i64| state.between(first, last, &|_| true);
        Short {
            today: all(today, today),
            month: all(Span::Month.range(0, today).0, today),
            days: (today - days + 1..=today).map(|number| all(number, number)).collect(),
            plan: Plan::of(cx.settings, &state, today),
        }
    }

    /// "62 % of 100 GB" or "this month 62.4 GB".
    fn words(&self) -> String {
        match &self.plan {
            Some(plan) => format!("{:.0} % of {}", (plan.share() * 100.0).floor(), spoken(plan.size)),
            None => format!("this month {}", spoken(self.month.sum())),
        }
    }
}

/// The small tile, like that of the network but with what was used today. Its curve is the last month.
pub(crate) fn chip(cx: &TabCtx) -> tabs::Chip {
    let short = Short::of(cx, 30);
    // the curves of the small tiles have ninety points
    let curve = |of: fn(&Amount) -> u64| short.days.iter().flat_map(|day| [of(day) as f32; 3]).collect::<Vec<f32>>();
    tabs::Chip {
        key: "data".to_owned(),
        title: "DATA TODAY".to_owned(),
        value: spoken(short.today.down),
        line1: "The curve: the last 30 days".to_owned(),
        line2: short.words(),
        color: DOWN,
        spark: curve(|day| day.down),
        spark_max: f32::NAN,
        frac: None,
        pair: Some(tabs::ChipPair { value2: spoken(short.today.up), spark2: curve(|day| day.up), color2: UP }),
        picture: Some(Picture::new(Art::Data, TEAL, 0.0).at_pace(0.6)),
    }
}

/// The large tile of the widget and of the dashboard: today and this month, the limit, and the last days
/// as far as there is room.
pub(crate) fn tile(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    const LINE: f32 = 19.0;
    let short = Short::of(cx, 30);
    panel(ui, rect, "DATA USED", Some(&short.words()), |ui| {
        let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let painter = ui.painter();
        let mut y = area.top();
        let widest = if area.width() < 250.0 { 58.0 } else { 74.0 };
        for (name, amount) in [("Today", short.today), ("This month", short.month)] {
            if y + LINE > area.bottom() + 2.0 {
                break;
            }
            let middle = y + LINE / 2.0;
            let (name, font) = fit_text(painter, name, 11.0, 9.0, widest - 6.0, MUTED());
            painter.text(pos2(area.left(), middle), Align2::LEFT_CENTER, name, font, MUTED());
            let half = (area.width() - widest) / 2.0;
            for (n, (bytes, word, color)) in [(amount.down, "down", DOWN), (amount.up, "up", UP)].into_iter().enumerate() {
                let left = area.left() + widest + n as f32 * half;
                painter.circle_filled(pos2(left + 3.0, middle), 3.0, color);
                let (words, font) = fit_text(painter, &format!("{} {word}", spoken(bytes)), 12.5, 9.0, half - 14.0, TEXT());
                painter.text(pos2(left + 10.0, middle), Align2::LEFT_CENTER, words, font, TEXT());
            }
            y += LINE;
        }
        if let Some(plan) = short.plan.as_ref().filter(|_| y + 12.0 <= area.bottom()) {
            let bar = Rect::from_min_max(pos2(area.left(), y + 4.0), pos2(area.right(), y + 11.0));
            painter.rect_filled(bar, 3.5, TRACK());
            let full = tabs::anim(ui, Id::new("data_tile_bar"), plan.share().clamp(0.0, 1.0));
            painter.rect_filled(bar.with_max_x(bar.left() + (bar.width() * full).max(3.0)), 3.5, plan_color(plan));
            y += 15.0;
        }
        let rest = Rect::from_min_max(pos2(area.left(), y + 5.0), area.max);
        if rest.height() >= 26.0 {
            both_ways(painter, rest, &short.days, Some(short.days.len() - 1));
        }
    });
}

/// One line for other pages: today and this month. True when somebody wants to see more.
pub fn in_short(ui: &mut Ui, cx: &TabCtx, set: &UserSettings) -> bool {
    if !set.data_on {
        return false;
    }
    let today = when::day_number(cx.snap.t_unix, cx.utc_offset);
    let (day, month) = {
        let state = datause::hub();
        (state.between(today, today, &|_| true), state.between(Span::Month.range(0, today).0, today, &|_| true))
    };
    let words = format!("Today {} down, {} up, this month {}", spoken(day.down), spoken(day.up), spoken(month.sum()));
    word_button(ui, &words, accent()).on_hover_text("Shows the data by the hour, the network and the program").clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_has_round_steps() {
        const GB: f64 = 1e9;
        let scale = Scale::of(8_200_000_000, 900_000_000, 8.0);
        assert_eq!((scale.step, scale.above, scale.below), (2.0 * GB, 10.0 * GB, 2.0 * GB));
        // next to nothing still has a line
        let small = Scale::of(3, 0, 8.0);
        assert_eq!((small.step, small.above, small.below), (1000.0, 1000.0, 1000.0));
        for (down, up) in [(1u64, 1u64), (1_000_000, 5), (123_456_789, 987_654_321), (5_000_000_000_000, 1)] {
            let scale = Scale::of(down, up, 7.0);
            assert!(scale.above >= down as f64 && scale.below >= up as f64);
            assert!(scale.whole() / scale.step <= 10.0, "{scale:?}");
        }
        assert_eq!([0.0, 500e6, 1.5e9, 2e12].map(short), ["0 B", "500 MB", "1.5 GB", "2 TB"]);
    }

    #[test]
    fn a_forecast_in_words() {
        const GB: u64 = 1_000_000_000;
        let plan = |used: u64| Plan { size: 100 * GB, used: used * GB, first: 20_000, next: 20_030 };
        assert_eq!(forecast(&plan(120), 20_010.0).1, RED);
        // half of it in five days
        let (words, color) = forecast(&plan(50), 20_005.0);
        assert!(words.starts_with("At this pace it is used up on 14 Oct, before the next period begins (3 Nov). 2.00 GB a day"), "{words}");
        assert_eq!(color, ORANGE);
        let (words, _) = forecast(&plan(20), 20_015.0);
        assert!(words.starts_with("It lasts until 3 Nov: at this pace about 40.0 GB will be used. 5.33 GB a day are left for the 15 days"), "{words}");
        // the last day
        let (words, _) = forecast(&plan(99), 20_029.9);
        assert!(!words.contains("a day are left"), "{words}");
    }
}
