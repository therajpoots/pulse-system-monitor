//! The leak finder, above whatever page is shown: what a driver or a program keeps open for ever, how
//! much memory is lost with it, who is behind it, and what helps.

use std::path::Path;

use egui::{pos2, vec2, Align, Color32, Id, Layout, Rect, RichText, Sense, Ui, UiBuilder};

use crate::chart::{self, ChartStyle};
use crate::history::{self, Point};
use crate::icons::{self, Icon};
use crate::leaks::{self, Leak, Report, Suspect};
use crate::program_panel::menu_row;
use crate::shell::{notice, Popup};
use crate::sources::win;
use crate::table::{numbers, words, Clicks, Column, Table};
use crate::tabs::{Tab, TabCtx, TabState};
use crate::theme::*;
use crate::when;
use crate::widgets::*;
use crate::zoom;

const GAP: f32 = 10.0;
const HOUR_S: f64 = 3600.0;

/// All handles of the PC over the last day.
#[derive(Default)]
struct Curve {
    read_at: f64,
    points: Vec<Point>,
    /// How many more there are than an hour ago.
    grown: Option<f32>,
}

#[derive(Default)]
pub struct View {
    popup: Popup,
    hub: leaks::Hub,
    curve: Curve,
}

/// Opens the leak finder from a page that only has the drawing surface.
pub fn ask(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(Id::new("open_leak_finder"), true));
}

pub fn show(ctx: &egui::Context, cx: &TabCtx, state: &mut TabState) {
    let asked = ctx.data_mut(|data| data.remove_temp::<bool>(Id::new("open_leak_finder"))).is_some();
    #[cfg(feature = "samples")]
    let asked = asked || state.leaks.curve.read_at == 0.0 && std::env::var("PULSE_SAMPLE_LEAK").is_ok_and(|how| how == "open");
    let mut view = std::mem::take(&mut state.leaks);
    if asked {
        view.popup.open(ctx);
        leaks::refresh(&view.hub, ctx);
    }
    if view.popup.is_open() {
        view.curve.follow(cx);
        let (report, reading) = view.hub.lock().map(|state| (state.report.clone(), state.reading)).unwrap_or_default();
        let View { popup, hub, curve } = &mut view;
        let mut leave = None;
        popup.show(ctx, "leak_finder", vec2(960.0, 660.0), false, |ui| {
            leave = page(ui, cx, report.as_deref(), reading, hub, curve);
        });
        if let Some(program) = leave {
            popup.close();
            state.processes.find(&program);
            state.actions.open_tab = Some(Tab::Processes);
        }
    }
    state.leaks = view;
}

impl Curve {
    fn follow(&mut self, cx: &TabCtx) {
        let now = cx.snap.t_unix;
        if (now - self.read_at).abs() < 10.0 {
            return;
        }
        self.read_at = now;
        #[cfg(feature = "samples")]
        if std::env::var_os("PULSE_SAMPLE_LEAK").is_some() {
            // a working day in which something never stops
            let climb = |hour: f32| 118_000.0 + 2_030_000.0 * ((hour - 9.0) / 14.6).clamp(0.0, 1.0).powf(1.3) + 900.0 * (hour * 9.0).sin();
            let point = |n: i32| Point { t: now - f64::from(n) * 300.0, min: climb(24.0 - n as f32 / 12.0), avg: climb(24.0 - n as f32 / 12.0), max: climb(24.0 - n as f32 / 12.0) };
            self.points = (0..=288).rev().map(point).collect();
            self.grown = growth(&self.points, now);
            return;
        }
        let Some(metric) = history::metric_index("sys.handles") else { return };
        if let Ok(shared) = cx.shared.lock() {
            let level = shared.history.level_for_range(24.0 * HOUR_S);
            self.points = shared.history.series(metric, level, now - 24.0 * HOUR_S, now);
        }
        self.grown = growth(&self.points, now);
    }
}

/// The difference to an hour ago, as far as that is known.
fn growth(points: &[Point], now: f64) -> Option<f32> {
    let known = |point: &&Point| point.avg.is_finite();
    let last = points.iter().rev().find(known)?;
    let before = points.iter().filter(known).min_by(|a, b| (a.t - (now - HOUR_S)).abs().total_cmp(&(b.t - (now - HOUR_S)).abs()))?;
    // half an hour is the least that says something
    (last.t - before.t >= 0.5 * HOUR_S).then(|| last.avg - before.avg)
}

/// "2.04 million", "812 thousand", "9,410"
fn many(count: u64) -> String {
    match count {
        n if n >= 1_000_000 => format!("{:.2} million", n as f64 / 1e6),
        n if n >= 100_000 => format!("{:.0} thousand", n as f64 / 1e3),
        n => group_thousands(n),
    }
}

/// What it keeps, for a sentence.
fn things(kind: &str) -> &str {
    match kind {
        "File" => "open files",
        "Key" => "open places of the registry",
        "Event" => "signals",
        "Thread" => "threads",
        "Process" => "ended programs",
        "Section" => "pieces of shared memory",
        "Token" => "user tokens",
        "Mutant" => "locks",
        "Semaphore" => "semaphores",
        other => other,
    }
}

/// Returns the program whose lines in Processes are wanted.
fn page(ui: &mut Ui, cx: &TabCtx, report: Option<&Report>, reading: bool, hub: &leaks::Hub, curve: &Curve) -> Option<String> {
    head(ui, report, reading, hub, curve);
    ui.add_space(6.0);
    let Some(report) = report else {
        notice(ui, Icon::Search, accent(), "Pulse counts what the core of Windows keeps open, and looks into the files of the drivers for the marks on the memory. This takes a second or two.");
        return None;
    };
    let area = ui.available_rect_before_wrap();
    let wide = area.width() >= 640.0;
    let (left, right) = if wide { area.split_left_right_at_fraction(0.5) } else { area.split_top_bottom_at_fraction(0.5) };
    let left = if wide { left.with_max_x(left.right() - GAP) } else { left.with_max_y(left.bottom() - GAP) };
    let mut leave = None;
    {
        let mut side = ui.new_child(UiBuilder::new().id_salt("leak_left").max_rect(left).layout(Layout::top_down(Align::Min)));
        side.set_clip_rect(ui.clip_rect().intersect(left));
        let height = left.height();
        zoom::scroll(&mut side, "leak_cause", height, |ui| leave = cause(ui, cx, report, curve));
    }
    let (kinds_at, tags_at) = right.split_top_bottom_at_fraction(0.42);
    let half = |rect: Rect, name: &str, ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
        let mut side = ui.new_child(UiBuilder::new().id_salt(name).max_rect(rect).layout(Layout::top_down(Align::Min)));
        side.set_clip_rect(ui.clip_rect().intersect(rect));
        add(&mut side);
    };
    half(kinds_at.with_max_y(kinds_at.bottom() - GAP), "leak_kinds", ui, &mut |ui| {
        section_icon(ui, Icon::List, "WHAT IS KEPT OPEN", Some(&format!("{} handles", many(report.handles))));
        kinds(ui, report);
    });
    half(tags_at, "leak_tags", ui, &mut |ui| {
        section_icon(ui, Icon::Ram, "MEMORY OF WINDOWS AND ITS DRIVERS", Some(&fmt_bytes(report.paged + report.fixed)));
        tags(ui, report);
    });
    ui.allocate_rect(area, Sense::hover());
    leave
}

fn head(ui: &mut Ui, report: Option<&Report>, reading: bool, hub: &leaks::Hub, curve: &Curve) {
    let leak = report.and_then(|report| report.leak.as_ref());
    let (color, verdict) = match (report, leak) {
        (None, _) => (accent(), "looking"),
        (_, Some(_)) => (RED, "something is never given back"),
        (Some(_), None) => (GREEN, "nothing runs away"),
    };
    ui.horizontal(|ui| {
        let (sign, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
        ui.painter().circle_filled(sign.center(), 27.0, color.gamma_multiply(0.14));
        ui.painter().circle_stroke(sign.center(), 27.0, stroke(2.0, color.gamma_multiply(0.6)));
        icons::draw(ui.painter(), sign.shrink(16.0), Icon::Search, color);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            const TILE: f32 = 104.0;
            let mut tiles: Vec<(String, &str, Color32, &str)> = Vec::new();
            if let Some(report) = report {
                tiles.push((many(report.handles), "handles", if leak.is_some() { RED } else { GREEN }, "Everything that programs and drivers keep open at this moment. A PC with many programs has 100 to 300 thousand."));
                tiles.push((leak.map_or_else(|| "0".to_owned(), |leak| fmt_bytes(leak.lost)), "lost with them", if leak.is_some() { ORANGE } else { GREEN }, "Memory of Windows itself that belongs to what is never given back."));
                let grown = curve.grown.map_or_else(dash, |grown| if grown.abs() < 1000.0 { "steady".to_owned() } else { format!("{}{}", if grown > 0.0 { "+" } else { "-" }, fmt_count(f64::from(grown.abs()))) });
                tiles.push((grown, "in the last hour", BLUE, "How many handles more there are than an hour ago. When it stands still, whatever sets it off is not running."));
            }
            let wide = ui.available_width() > 640.0 && !tiles.is_empty();
            let text_w = if wide { ui.available_width() - tiles.len() as f32 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Leak finder").size(18.0).strong().color(TEXT()));
                        status_pill(ui, verdict, color, reading);
                        if !reading && report.is_some() && word_button(ui, "look again", accent()).clicked() {
                            leaks::refresh(hub, ui.ctx());
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(sentence(report, leak)).size(11.5).color(MUTED())).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (value, caption, color, tip) in &tiles {
                        number_tile(ui, TILE, value, caption, *color).on_hover_text(*tip);
                    }
                }
            });
        });
    });
}

fn sentence(report: Option<&Report>, leak: Option<&Leak>) -> String {
    match (report, leak) {
        (None, _) => "Handles are what programs and drivers hold in their hands: files, signals, places in the registry.".to_owned(),
        (_, Some(leak)) => {
            let who = if leak.pid == 4 { "Windows itself, that is one of its drivers," } else { leak.name.as_str() };
            let mut text = format!("{who} keeps {} {} and does not give them back.", many(leak.count), things(&leak.kind));
            if leak.lost > 64 << 20 {
                text += &format!(" {} of memory are lost with them", fmt_bytes(leak.lost));
                text += &if leak.fixed > 64 << 20 { format!("; {} of that can never leave the memory.", fmt_bytes(leak.fixed)) } else { ".".to_owned() };
            }
            text
        }
        (Some(report), None) => {
            let most = report.holders.first().map_or(String::new(), |(_, name, held)| format!(" The most has {name} with {}.", group_thousands(u64::from(*held))));
            format!("No program and no driver keeps an unusual number of things open.{most}")
        }
    }
}

// ---- who is behind it ---------------------------------------------------------------------

fn cause(ui: &mut Ui, cx: &TabCtx, report: &Report, curve: &Curve) -> Option<String> {
    let mut leave = None;
    ui.spacing_mut().item_spacing.y = 7.0;
    match &report.leak {
        Some(leak) if leak.pid != 4 => {
            section_icon(ui, Icon::Target, "WHO IT IS", None);
            let text = format!(
                "The program {} opens {} and does not close them. Nobody but its maker can repair that. Ending it and starting it again gives everything back; look for a newer version of it.",
                leak.name,
                things(&leak.kind)
            );
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(TEXT())).wrap());
            if ghost_button(ui, Some(Icon::List), "Show it in Processes", accent()).clicked() {
                leave = Some(leak.name.clone());
            }
        }
        Some(leak) => {
            section_icon(ui, Icon::Target, "WHO IT IS", Some("by the marks on the memory"));
            match leak.suspects.split_first() {
                Some((first, others)) => {
                    suspect(ui, first, leak);
                    if !others.is_empty() {
                        let names: Vec<String> = others.iter().map(|other| format!("{} ({})", other.file, if other.company.is_empty() { "no maker given" } else { &other.company })).collect();
                        small(ui, &format!("Less likely, but its marks appear as often: {}", names.join(", ")));
                    }
                }
                None => {
                    let text = "No driver could be named: the lost memory carries only the marks of Windows' own core. Think of what was installed or updated last, above all virus scanners, cloud drives, backup programs and the protection of games.";
                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(TEXT())).wrap());
                    ui.add(egui::Label::new(RichText::new("A restart of the PC gives the memory back.").size(11.5).color(MUTED())).wrap());
                }
            }
        }
        None => {
            section_icon(ui, Icon::Check, "WHO HAS THE MOST", None);
            let most = report.holders.first().map_or(1, |(_, _, held)| *held).max(1);
            for (_, name, held) in report.holders.iter().take(8) {
                hbar(ui, name, &group_thousands(u64::from(*held)), Some(*held as f32 / most as f32), TEAL);
            }
        }
    }
    ui.add_space(4.0);
    section_icon(ui, Icon::Chart, "HANDLES IN THE LAST 24 HOURS", None);
    if curve.points.iter().filter(|point| point.avg.is_finite()).count() < 2 {
        small(ui, "Pulse has no readings yet.");
    } else {
        let style = ChartStyle { color: if report.leak.is_some() { RED } else { TEAL }, height: 96.0, decimals: 0, ..ChartStyle::default() };
        chart::time_chart(ui, Id::new("leak_curve"), &curve.points, 24.0 * HOUR_S, cx.snap.t_unix, cx.utc_offset, &style);
    }
    small(ui, &format!("Looked at {}.", when::time(report.at, cx.utc_offset)));
    leave
}

fn suspect(ui: &mut Ui, found: &Suspect, leak: &Leak) {
    egui::Frame::new().fill(faint(5)).corner_radius(9.0).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(&found.file).size(17.0).strong().color(TEXT()));
            let sure = if found.tags.len() >= 2 { ("very likely", RED) } else { ("likely", AMBER) };
            tag(ui, sure.0, sure.1);
        });
        let maker = [found.description.as_str(), found.company.as_str()].iter().filter(|words| !words.is_empty()).copied().collect::<Vec<_>>().join(", ");
        if !maker.is_empty() {
            small(ui, &maker);
        }
        let why = format!(
            "Its marks ({}) stand on the memory as often as there are {}: {}.",
            found.tags.join(", "),
            things(&leak.kind),
            fmt_bytes(found.bytes)
        );
        ui.add(egui::Label::new(RichText::new(why).size(11.0).color(MUTED())).wrap());
        match found.known {
            Some(known) => {
                ui.label(RichText::new(known.title).size(12.5).strong().color(AMBER));
                ui.add(egui::Label::new(RichText::new(known.text).size(11.5).color(TEXT())).wrap());
                ui.label(RichText::new("WHAT HELPS").size(9.5).color(accent()));
                for (n, help) in known.helps.iter().enumerate() {
                    step(ui, n + 1, help);
                }
            }
            None => {
                ui.label(RichText::new("WHAT HELPS").size(9.5).color(accent()));
                step(ui, 1, "A restart of the PC gives the memory back.");
                step(ui, 2, "Look for an update of the program or the device this driver belongs to, or remove it for a while and see whether the number still climbs.");
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if let Some((program, words)) = found.known.and_then(|known| known.open) {
                if action_button(ui, Some(Icon::Windows), words, accent(), true).on_hover_text("Opens the list of the features of Windows, with a tick for each.").clicked() {
                    win::shell_open(program);
                }
            }
            if let Some(known) = found.known {
                if ghost_button(ui, Some(Icon::Doc), "Read the report", accent()).on_hover_text(known.link).clicked() {
                    win::shell_open(known.link);
                }
            }
            if ghost_button(ui, Some(Icon::Search), "Search the web", accent()).clicked() {
                win::search_web(&format!("{} handle leak System process", found.file));
            }
            if !found.path.is_empty() && ghost_button(ui, Some(Icon::Folder), "Show its file", accent()).clicked() {
                win::show_in_folder(Path::new(&found.path));
            }
        });
    });
}

/// A numbered line that wraps beside its number.
pub(crate) fn step(ui: &mut Ui, number: usize, text: &str) {
    let width = ui.available_width();
    let galley = ui.painter().layout(text.to_owned(), egui::FontId::proportional(11.5), TEXT(), width - 26.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y.max(17.0)), Sense::hover());
    let middle = pos2(rect.left() + 8.5, rect.top() + 8.0);
    ui.painter().circle_filled(middle, 8.0, accent().gamma_multiply(0.22));
    ui.painter().text(middle, egui::Align2::CENTER_CENTER, number.to_string(), egui::FontId::proportional(10.0), accent());
    ui.painter().galley(pos2(rect.left() + 25.0, rect.top()), galley, TEXT());
}

// ---- the lists ----------------------------------------------------------------------------

/// The height of a table that ends with a whole line.
fn whole_lines(room: f32) -> f32 {
    let (none, one) = (Table::natural(0, 1, false), Table::natural(1, 1, false));
    let lines = ((room - none) / (one - none)).floor().max(1.0);
    none + lines * (one - none)
}

fn kinds(ui: &mut Ui, report: &Report) {
    const COLUMNS: [Column; 4] = [
        words("Kind", 0.0, 0, "The name in Windows"),
        words("Share", 74.0, 1, "Of all handles"),
        numbers("Things", 82.0, 2, "How many there are"),
        numbers("Handles", 82.0, 0, "How many hands hold them"),
    ];
    let height = whole_lines(ui.available_height());
    let all = report.handles.max(1) as f64;
    let leaking = report.leak.as_ref().map(|leak| leak.kind.as_str());
    Table::new("leak_kinds", &COLUMNS, height).show(ui, report.kinds.len(), &mut |i, pen| {
        let kind = &report.kinds[i];
        let bad = leaking == Some(kind.name.as_str());
        pen.about(&kind.name, bad);
        pen.tip(|| format!("{}\n{}", kind.name, leaks::words_for(&kind.name)));
        pen.name(&kind.name, leaks::words_for(&kind.name));
        pen.bar(kind.handles as f64 / all, if bad { RED } else { TEAL });
        pen.number(&group_thousands(kind.objects));
        pen.colored_number(&group_thousands(kind.handles), if bad { RED } else { TEXT() });
    });
}

fn tags(ui: &mut Ui, report: &Report) {
    const COLUMNS: [Column; 5] = [
        words("Mark", 48.0, 0, "Four letters that Windows and every driver write on the memory they take"),
        words("Whose", 0.0, 0, "What it is for, or the driver in whose file the mark was found"),
        words("Kept", 60.0, 2, "\"always\": it can never be moved to the drive"),
        numbers("Pieces", 78.0, 1, "How many there are"),
        numbers("Size", 74.0, 0, ""),
    ];
    let height = whole_lines(ui.available_height());
    let mut table = Table::new("leak_tags", &COLUMNS, height);
    table.clicks = Clicks::Choose;
    let answer = table.show(ui, report.rows.len(), &mut |i, pen| {
        let row = &report.rows[i];
        let whose = if row.words.is_empty() { row.drivers.join(", ") } else { row.words.to_owned() };
        pen.about(row.tag.name, row.belongs);
        pen.tip(|| if row.belongs { "Goes with what is never given back.".to_owned() } else { "Has nothing to do with it.".to_owned() });
        pen.name(&row.tag.text(), "");
        pen.text(if whose.is_empty() { "not known" } else { &whose });
        pen.text(if row.tag.fixed > row.tag.paged { "always" } else { "movable" });
        pen.number(&group_thousands(row.tag.blocks));
        pen.colored_number(&fmt_bytes(row.tag.bytes()), if row.belongs { ORANGE } else { TEXT() });
    });
    for (i, response) in &answer.rows {
        let row = &report.rows[*i];
        response.context_menu(|ui| {
            ui.set_min_width(210.0);
            if menu_row(ui, Icon::Search, accent(), true, "Search the web for this mark") {
                win::search_web(&format!("Windows pool tag {} {}", row.tag.text(), row.drivers.first().map_or("", String::as_str)));
                ui.close_menu();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_numbers_are_spoken() {
        assert_eq!([2_045_010, 812_400, 9_410].map(many), ["2.05 million", "812 thousand", "9,410"]);
    }

    #[test]
    fn growth_needs_a_while() {
        let point = |t: f64, avg: f32| Point { t, min: avg, avg, max: avg };
        let now = 10_000.0;
        assert_eq!(growth(&[point(now - 3600.0, 100.0), point(now - 1800.0, 120.0), point(now, 150.0)], now), Some(50.0));
        assert_eq!(growth(&[point(now - 600.0, 100.0), point(now, 150.0)], now), None);
        assert_eq!(growth(&[], now), None);
    }
}
