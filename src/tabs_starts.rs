//! The page "Starts" of the Reliability tab: how long Windows took to start each time, and which
//! programs held it up.

use std::path::Path;

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense, Ui};

use crate::chart::{self, Readout};
use crate::finder;
use crate::icons::{self, Icon};
use crate::program_panel::menu_row;
use crate::shell::notice;
use crate::sources::helper::Job;
use crate::sources::win;
use crate::starts::{self, Part, Report, Start, Usual};
use crate::table::{numbers, words, Clicks, Column, Table, NOTHING};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::theme::*;
use crate::when;
use crate::widgets::*;
use crate::zoom;

/// So many starts stand side by side.
const SHOWN: usize = 24;

#[derive(Default)]
pub struct View {
    hub: starts::Hub,
    /// The start that is looked at, by its time.
    chosen: Option<f64>,
    /// The question to Windows that needs an administrator.
    job: Job,
}

fn color_of(part: Part) -> Color32 {
    match part {
        Part::Windows => BLUE,
        Part::Waiting => MUTED(),
        Part::SigningIn => TEAL,
        Part::Programs => ORANGE,
    }
}

fn name_of(part: Part) -> &'static str {
    match part {
        Part::Windows => "Windows loads",
        Part::Waiting => "waits for you",
        Part::SigningIn => "signs you in",
        Part::Programs => "starts your programs",
    }
}

/// "48 s", "1 min 12 s"
fn long(seconds: f32) -> String {
    match seconds {
        s if s < 9.95 => format!("{s:.1} s"),
        s if s < 99.5 => format!("{s:.0} s"),
        s => format!("{} min {:02} s", s.round() as u32 / 60, s.round() as u32 % 60),
    }
}

impl View {
    fn report(&self) -> Option<std::sync::Arc<Report>> {
        self.hub.lock().ok()?.report.clone()
    }

    pub fn reading(&self) -> bool {
        self.hub.lock().is_ok_and(|state| state.reading)
    }

    /// Called while the page is open.
    pub fn follow(&self, ctx: &egui::Context) {
        starts::keep_fresh(&self.hub, ctx);
    }

    /// The numbers for the head of the page: value, caption, colour, explanation.
    pub fn tiles(&self) -> Vec<(String, &'static str, Color32, String)> {
        let Some(report) = self.report() else { return Vec::new() };
        let last = report.starts.iter().find(|start| start.desktop.is_some());
        let usual = report.usual();
        let slowest = report.programs.first().filter(|program| program.average >= 1.0);
        let color = |seconds: f32| if seconds > 90.0 { RED } else if seconds > 45.0 { AMBER } else { GREEN };
        vec![
            (last.map_or_else(dash, |start| long(start.seconds())), "last start", last.map_or(DIM(), |start| color(start.seconds())), "From the first sign of life of Windows until your programs were started, without the time it waited for your password.".to_owned()),
            (usual.map_or_else(dash, long), "usual start", usual.map_or(DIM(), color), "The middle one of the last ten starts.".to_owned()),
            (
                slowest.map_or_else(dash, |program| long(program.average)),
                "slowest program",
                if slowest.is_some() { ORANGE } else { DIM() },
                slowest.map_or(String::new(), |program| format!("{} held up the last starts by that much on average.", program.name)),
            ),
            (report.firmware_s.map_or_else(dash, long), "firmware", PURPLE, "What the PC did before Windows came into play, at the last start: checking the hardware and looking for the drive. Some settings of the BIOS shorten it, such as \"fast boot\".".to_owned()),
        ]
    }

    pub fn sentence(&self, now: f64, utc_offset: i64) -> String {
        let Some(report) = self.report() else { return "Pulse reads the times of the last starts from what Windows wrote down.".to_owned() };
        if let Some(error) = report.error.as_ref().filter(|_| report.starts.is_empty()) {
            return format!("Windows' event log could not be read: {error}");
        }
        let Some(last) = report.starts.iter().find(|start| start.desktop.is_some()) else {
            return "Windows has written down no start in the last 60 days.".to_owned();
        };
        let mut text = format!("The last start, {}, took {}.", when::friendly(last.begun, now, utc_offset), long(last.seconds()));
        if let Some(program) = last.slowest() {
            text += &format!(" {} held it up for {}.", program.name, long(program.held));
        }
        text += if last.fast { " It was a fast start: Windows had saved its core at the last shutdown." } else { "" };
        text
    }
}

pub fn page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    let columns = tabs::columns(cx, ui.available_width()).min(2);
    let fit = cx.fit.then(|| ui.available_height());
    let report = view.report();
    let mut flow = Flow::with_fit(ui, columns, fit, 37);
    let Some(report) = report.filter(|report| !report.starts.is_empty()) else {
        flow.card(|ui| {
            section_icon(ui, Icon::Power, "HOW LONG IT TOOK", None);
            if view.reading() {
                notice(ui, Icon::Clock, accent(), "Reading what Windows wrote down about the last starts …");
            } else {
                notice(ui, Icon::Info, BLUE, "Windows has written down no start in the last 60 days. After the next one its times stand here.");
            }
        });
        return;
    };
    let chosen = view.chosen.and_then(|begun| report.starts.iter().find(|start| start.begun == begun)).or_else(|| report.starts.iter().find(|start| start.desktop.is_some())).unwrap_or(&report.starts[0]);
    flow.card_pinned(false, |ui| {
        section_icon(ui, Icon::Power, "HOW LONG IT TOOK", Some("one bar per start, a click opens it"));
        if let Some(begun) = bars(ui, cx, &report, chosen) {
            view.chosen = Some(begun);
        }
    });
    flow.card_pinned(false, |ui| {
        section_icon(ui, Icon::Gauge, "PROGRAMS THAT HOLD IT UP", Some("average of the last ten starts"));
        programs(ui, state, &report.programs);
    });
    flow.card_pinned(true, |ui| {
        let title = format!("{}, {}", when::friendly(chosen.begun, cx.snap.t_unix, cx.utc_offset), if chosen.fast { "fast start" } else { "full start" });
        section_icon(ui, Icon::Clock, "ONE START", Some(&title));
        one_start(ui, state, &report, chosen);
    });
    flow.card_pinned(true, |ui| {
        section_icon(ui, Icon::Search, "WHAT WINDOWS FOUND SLOW", None);
        slow_parts(ui, cx, &report, view);
    });
}

// ---- the bars -----------------------------------------------------------------------------

fn bars(ui: &mut Ui, cx: &TabCtx, report: &Report, chosen: &Start) -> Option<f64> {
    const LEGEND: f32 = 18.0;
    const FOOT: f32 = 30.0;
    let starts: Vec<&Start> = report.starts.iter().take(SHOWN).rev().collect();
    let height = fill_height(ui, 190.0, 460.0);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    let mut x = area.left() + 2.0;
    for part in [Part::Windows, Part::SigningIn, Part::Programs] {
        let galley = painter.layout_no_wrap(name_of(part).to_owned(), FontId::proportional(10.5), MUTED());
        painter.rect_filled(Rect::from_center_size(pos2(x + 4.0, area.top() + 7.0), vec2(8.0, 8.0)), 2.5, color_of(part));
        painter.galley(pos2(x + 13.0, area.top() + 7.0 - galley.size().y / 2.0), galley.clone(), MUTED());
        x += galley.size().x + 28.0;
    }
    let plot = Rect::from_min_max(pos2(area.left(), area.top() + LEGEND), area.max);
    painter.rect_filled(plot, 6.0, chart_bg());
    let inner = Rect::from_min_max(pos2(plot.left() + 40.0, plot.top() + 8.0), pos2(plot.right() - 8.0, plot.bottom() - FOOT));
    if inner.height() < 30.0 {
        return None;
    }
    let most = starts.iter().map(|start| start.seconds()).fold(10.0, f32::max);
    let step = chart::nice_step(f64::from(most), 4.0) as f32;
    let top = (most / step).ceil() * step;
    let mut level = 0.0;
    while level <= top + 0.1 {
        let y = inner.bottom() - inner.height() * level / top;
        painter.hline(inner.x_range(), y, stroke(1.0, grid_color()));
        painter.text(pos2(inner.left() - 6.0, y), Align2::RIGHT_CENTER, format!("{level:.0} s"), FontId::proportional(9.5), DIM());
        level += step;
    }
    let slot = (inner.width() / starts.len() as f32).min(64.0);
    let width = (slot * 0.62).clamp(4.0, 34.0);
    let first = inner.right() - slot * starts.len() as f32;
    let pointed = zoom::pointer(ui).filter(|at| plot.contains(*at) && ui.clip_rect().contains(*at) && at.x >= first).map(|at| (((at.x - first) / slot) as usize).min(starts.len() - 1));
    let response = ui.interact(plot, ui.id().with("starts_bars"), Sense::click());
    let every = (38.0 / slot).ceil().max(1.0) as usize;
    let painter = ui.painter();
    for (n, start) in starts.iter().enumerate() {
        let middle = first + (n as f32 + 0.5) * slot;
        let open = start.begun == chosen.begun;
        if open || pointed == Some(n) {
            painter.rect_filled(Rect::from_x_y_ranges(middle - slot / 2.0..=middle + slot / 2.0, plot.top()..=plot.bottom()), 5.0, if open { accent().gamma_multiply(0.16) } else { faint(8) });
        }
        let grown = tabs::anim(ui, Id::new(("start_bar", start.begun.to_bits())), start.seconds() / top);
        let scale = inner.height() * grown / start.seconds().max(0.1);
        let mut from = inner.bottom();
        for (part, begun, ended) in start.parts().into_iter().filter(|(part, ..)| *part != Part::Waiting) {
            let to = from - (ended - begun) as f32 * scale;
            painter.rect_filled(Rect::from_min_max(pos2(middle - width / 2.0, to), pos2(middle + width / 2.0, from - 0.6)), 2.0, color_of(part));
            from = to;
        }
        if start.fast {
            icons::draw(painter, Rect::from_center_size(pos2(middle, inner.bottom() + 7.0), vec2(9.0, 9.0)), Icon::Bolt, AMBER);
        }
        // counted from the newest, so that this one always has its date
        if (starts.len() - 1 - n) % every == 0 {
            painter.text(pos2(middle, plot.bottom() - 9.0), Align2::CENTER_CENTER, when::day(start.begun, cx.utc_offset), FontId::proportional(9.5), if open { TEXT() } else { DIM() });
        }
    }
    if let Some(usual) = report.usual().filter(|usual| *usual < top) {
        let y = inner.bottom() - inner.height() * usual / top;
        painter.extend(egui::Shape::dashed_line(&[pos2(inner.left(), y), pos2(inner.right(), y)], stroke(1.0, MUTED()), 5.0, 4.0));
        let label = painter.layout_no_wrap(format!("usual {}", long(usual)), FontId::proportional(9.5), MUTED());
        painter.galley(pos2(inner.left() + 3.0, y - label.size().y - 1.0), label, MUTED());
    }
    let start = starts[pointed?];
    let mut rows = vec![Readout::plain(format!("{}  {}", when::friendly(start.begun, cx.snap.t_unix, cx.utc_offset), long(start.seconds())), TEXT())];
    for (part, begun, ended) in start.parts() {
        rows.push(Readout { text: format!("{}  {}", name_of(part), long((ended - begun) as f32)), color: MUTED(), dot: Some(color_of(part)) });
    }
    if let Some(program) = start.slowest() {
        rows.push(Readout::plain(format!("slowest: {}  {}", program.name, long(program.held)), MUTED()));
    }
    if start.fast {
        rows.push(Readout { text: "fast start from the saved core".to_owned(), color: MUTED(), dot: Some(AMBER) });
    }
    chart::readout(ui, ui.id().with("starts_tip"), plot, first + (pointed? as f32 + 1.0) * slot, &rows);
    zoom::single_click(&response.on_hover_cursor(egui::CursorIcon::PointingHand)).then_some(start.begun)
}

// ---- the programs -------------------------------------------------------------------------

fn programs(ui: &mut Ui, state: &mut TabState, list: &[Usual]) {
    if list.is_empty() {
        notice(ui, Icon::Check, GREEN, "Windows started no program for you at the last starts.");
        return;
    }
    let most = list[0].average.max(0.1);
    // a short list needs its lines and no more; the room goes to the bars above it
    const SHORT: usize = 7;
    let natural = Table::natural(list.len(), SHORT, false);
    let height = if list.len() <= SHORT { natural } else { zoom::list_height(ui, natural, Table::natural(list.len(), 14, false)) };
    finder::over(ui, "start_programs", "Search a program", list.len(), height, |ui, find, height| {
        let mut list: Vec<&Usual> = list.iter().collect();
        if find.sift(ui, &mut list, |find, program| find.finds_program(&program.name, &program.path, &[&program.publisher])) {
            program_lines(ui, state, &list, most, find.jump(), height);
        }
    });
}

fn program_lines(ui: &mut Ui, state: &mut TabState, list: &[&Usual], most: f32, jump: Option<usize>, height: f32) {
    const COLUMNS: [Column; 6] = [
        words("Program", 0.0, 0, "Windows starts them one after the other, and each has to be loaded before the next one"),
        words("Holds it up", 90.0, 2, "Compared with the slowest one"),
        numbers("Average", 66.0, 0, "So long Windows waited for it"),
        numbers("Longest", 66.0, 3, "At one of the last ten starts"),
        numbers("Processor", 72.0, 4, "Processor time in the first three minutes, measured by Pulse when it starts with Windows"),
        numbers("Read", 72.0, 5, "Read from the drive in the first three minutes, measured by Pulse when it starts with Windows"),
    ];
    let mut table = Table::new("start_programs", &COLUMNS, height);
    table.clicks = Clicks::Choose;
    table.jump = jump;
    let answer = table.show(ui, list.len(), &mut |i, pen| {
        let program = list[i];
        pen.about(&program.name, false);
        pen.tip(|| format!("{}\nseen at {} of the last ten starts", program.command, program.times));
        let color = if program.average >= 5.0 { RED } else if program.average >= 2.0 { AMBER } else { MUTED() };
        pen.file(&program.path, &program.name, &program.publisher);
        pen.bar(f64::from(program.average / most), color);
        pen.colored_number(&long(program.average), if program.average >= 2.0 { color } else { TEXT() });
        pen.number(&long(program.most));
        pen.number(&program.cpu_s.map_or(NOTHING.to_owned(), |seconds| format!("{seconds:.1} s")));
        pen.number(&program.read.filter(|read| *read > 0).map_or(NOTHING.to_owned(), fmt_bytes));
    });
    let mut open = answer.clicked.is_some();
    for (i, response) in &answer.rows {
        let program = list[*i];
        response.context_menu(|ui| {
            ui.set_min_width(230.0);
            if menu_row(ui, Icon::Power, accent(), true, "Switch it off at the start") {
                open = true;
                ui.close_menu();
            }
            if !program.path.is_empty() && menu_row(ui, Icon::Folder, AMBER, true, "Show its file") {
                win::show_in_folder(Path::new(&program.path));
                ui.close_menu();
            }
            if menu_row(ui, Icon::Search, accent(), true, "Search the web") {
                win::search_web(&format!("{} slow startup", program.name));
                ui.close_menu();
            }
        });
    }
    if open {
        state.actions.open_tab = Some(Tab::Control);
    }
}

// ---- one start ----------------------------------------------------------------------------

fn one_start(ui: &mut Ui, state: &mut TabState, report: &Report, start: &Start) {
    let parts = start.parts();
    let whole = (start.end() - start.begun).max(1.0);
    let mut rows: Vec<(&str, f64, f64, Color32)> = parts.iter().filter(|(part, ..)| *part != Part::Programs).map(|(part, from, to)| (name_of(*part), *from, *to, color_of(*part))).collect();
    rows.extend(start.programs.iter().map(|program| (program.name.as_str(), program.from, program.from + f64::from(program.held), ORANGE)));
    let advice = match start.slowest() {
        Some(program) if program.held >= 2.0 => format!(
            "{} held this start up for {}. When you do not need it at once, switch it off under Control; it still starts when you open it.",
            program.name,
            long(program.held)
        ),
        _ if start.seconds_of(Part::Windows) > 40.0 => "Most of the time went into loading Windows itself: drivers and services. Updates of drivers and firmware help, and a drive that is not full.".to_owned(),
        _ if start.programs.is_empty() => "Windows started no program for you.".to_owned(),
        _ => "No single program stands out.".to_owned(),
    };
    const AXIS: f32 = 17.0;
    // the bars leave room for the sentence and the button under them
    let below = ui.painter().layout(advice.clone(), FontId::proportional(11.0), MUTED(), ui.available_width()).size().y + 28.0 + 2.0 * ui.spacing().item_spacing.y;
    let least = rows.len() as f32 * 19.0 + AXIS;
    let height = (fill_height(ui, least.max(120.0) + below, rows.len() as f32 * 50.0 + AXIS + below) - below).max(least);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(area, 6.0, chart_bg());
    let names_w = (area.width() * 0.26).clamp(96.0, 150.0);
    let plot = Rect::from_min_max(pos2(area.left() + names_w, area.top() + 3.0), pos2(area.right() - 52.0, area.bottom() - AXIS));
    let x_of = |t: f64| plot.left() + ((t - start.begun) / whole) as f32 * plot.width();
    let step = chart::nice_step(whole, f64::from(plot.width() / 70.0).max(2.0));
    let mut second = 0.0;
    while second <= whole {
        let x = x_of(start.begun + second);
        painter.vline(x, plot.y_range(), stroke(1.0, grid_color()));
        painter.text(pos2(x, area.bottom() - 8.0), Align2::CENTER_CENTER, format!("{second:.0} s"), FontId::proportional(9.5), DIM());
        second += step;
    }
    let row = plot.height() / rows.len().max(1) as f32;
    for (n, (name, from, to, color)) in rows.iter().enumerate() {
        let y = plot.top() + (n as f32 + 0.5) * row;
        let waits = *name == name_of(Part::Waiting);
        let ink = if waits { DIM() } else { TEXT() };
        let (words, font) = fit_text(painter, name, 11.0, 9.5, names_w - 16.0, ink);
        painter.text(pos2(area.left() + 8.0, y), Align2::LEFT_CENTER, words, font, ink);
        let thick = (row * 0.56).clamp(6.0, 14.0);
        let bar = Rect::from_min_max(pos2(x_of(*from), y - thick / 2.0), pos2(x_of(*to).max(x_of(*from) + 2.0), y + thick / 2.0));
        painter.rect_filled(bar, 2.5, if waits { color.gamma_multiply(0.35) } else { *color });
        painter.text(pos2(bar.right() + 5.0, y), Align2::LEFT_CENTER, long((to - from) as f32), FontId::proportional(10.0), MUTED());
    }
    ui.add(egui::Label::new(RichText::new(advice).size(11.0).color(MUTED())).wrap());
    let _ = report;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if ghost_button(ui, Some(Icon::Power), "What starts with Windows", accent()).on_hover_text("The list with a switch for every program, on the page Control.").clicked() {
            state.actions.open_tab = Some(Tab::Control);
        }
    });
}

// ---- the longer look ----------------------------------------------------------------------

fn slow_parts(ui: &mut Ui, cx: &TabCtx, report: &Report, view: &mut View) {
    const COLUMNS: [Column; 4] = [
        words("What", 0.0, 0, "The name of the driver, service, device or program"),
        words("Kind", 78.0, 1, ""),
        numbers("Took", 66.0, 0, "How long it took at that start"),
        numbers("More than usual", 96.0, 0, "By how much it was slower than at other starts"),
    ];
    let found: Vec<&starts::Slow> = report.slow.iter().filter(|slow| slow.kind != "start").collect();
    if found.is_empty() {
        let text = if report.slow.is_empty() {
            "Windows measures starts itself and names drivers, services and devices that were slower than usual. It tells that only an administrator."
        } else {
            "Windows named no driver, service or device that was slower than usual."
        };
        ui.add(egui::Label::new(RichText::new(text).size(11.0).color(MUTED())).wrap());
    } else {
        let height = zoom::list_height(ui, Table::natural(found.len(), 4, false), Table::natural(found.len(), 10, false));
        let table = Table::new("slow_parts", &COLUMNS, height);
        table.show(ui, found.len(), &mut |i, pen| {
            let slow = found[i];
            pen.about((i, &slow.name), false);
            pen.tip(|| format!("{}\n{}\n{}", slow.name, slow.file, when::friendly(slow.t, cx.snap.t_unix, cx.utc_offset)));
            pen.name(&slow.name, &when::day(slow.t, cx.utc_offset));
            pen.text(&slow.kind);
            pen.number(&long(slow.ms as f32 / 1000.0));
            pen.colored_number(&format!("+{}", long(slow.more as f32 / 1000.0)), if slow.more >= 5_000 { AMBER } else { MUTED() });
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let text = if report.slow.is_empty() { "Ask Windows" } else { "Ask again" };
        if let Some(running) = view.job.running() {
            ui.label(RichText::new(running).size(11.0).color(MUTED()));
        } else if ghost_button(ui, Some(Icon::Shield), text, accent()).on_hover_text("Windows asks you once for administrator rights. Pulse only reads.").clicked() {
            let (hub, ctx) = (view.hub.clone(), ui.ctx().clone());
            view.job.start(ui.ctx(), &["starts"], "Waiting for Windows …", "", move |worked| {
                if worked {
                    starts::refresh(&hub, &ctx);
                }
            });
        }
        if let Some((false, why)) = view.job.said() {
            ui.label(RichText::new(why).size(10.5).color(RED));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_short() {
        assert_eq!([0.42, 9.94, 9.96, 48.4, 99.6, 132.0].map(long), ["0.4 s", "9.9 s", "10 s", "48 s", "1 min 40 s", "2 min 12 s"]);
    }
}
