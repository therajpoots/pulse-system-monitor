//! Optimize tab: whose memory lies idle, one click that takes it back, and who steps back while the
//! processor is busy. The work itself is done in `optimize`.

use std::path::Path;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::brand;
use crate::dashboard::panel;
use crate::engine;
use crate::finder;
use crate::history;
use crate::icons::{self, Icon};
use crate::optimize::{self, Alone, Busy, Done, Pace, Picture, Rest};
use crate::plot::{Across, Line, Plot};
use crate::program_panel::{menu_line, menu_row};
use crate::settings::UserSettings;
use crate::shell::notice;
use crate::sources::win;
use crate::table::{numbers, words, Column, Table};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::tile_art::Art;
use crate::when;
use crate::widgets::*;
use crate::{tabs_leaks, zoom};

const BETWEEN: f32 = 10.0;
const DAY_S: f64 = 86_400.0;
/// How long the page says what came of a click.
const SAID_S: f64 = 300.0;
/// From here on the memory is tight.
const TIGHT: f32 = 0.88;
/// The graphs show the last ten minutes.
const SPAN_S: f64 = 600.0;

const MEMORY: &str = "WHERE THE MEMORY IS";
const RESTING: &str = "PROGRAMS AT REST";
const PROCESSOR: &str = "PACE OF THE PROCESSOR";
const BACKGROUND: &str = "AT WORK IN THE BACKGROUND";
const DONE: &str = "WHAT WAS DONE";

#[derive(Default)]
pub struct View {
    /// Load of the processor and memory in use, and the reading they were made for.
    load: Vec<(f64, f64)>,
    used: Vec<(f64, f64)>,
    load_of: u64,
    log: Vec<(f64, Done)>,
    log_at: f64,
}

/// What a menu asked for.
enum Wish {
    TakeBack(Rest),
    Leave(String, bool),
    Close(Rest),
    Show(String),
    Folder(String),
}

impl View {
    fn follow(&mut self, cx: &TabCtx) {
        if self.load_of != cx.snap.seq {
            self.load_of = cx.snap.seq;
            let now = cx.snap.t_unix;
            if let Ok(shared) = cx.shared.lock() {
                let level = shared.history.level_for_range(SPAN_S);
                let points = |key: &str| history::metric_index(key).map(|metric| crate::chart::averages(&shared.history.series(metric, level, now - SPAN_S, now))).unwrap_or_default();
                (self.load, self.used) = (points("cpu.util"), points("mem.pct"));
            }
            if let Some([load, used]) = optimize::made_up_curves(SPAN_S) {
                (self.load, self.used) = (load, used);
            }
        }
        let time = when::now();
        if (time - self.log_at).abs() > 0.5 {
            self.log_at = time;
            self.log = optimize::log();
        }
    }

    /// The last time that memory was taken back by hand, for the words below the button.
    fn just_done(&self, now: f64) -> Option<&Done> {
        self.log.last().filter(|(t, done)| now - t < SAID_S && matches!(done, Done::Memory { by_itself: false, .. })).map(|(_, done)| done)
    }
}

pub fn optimize_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.clone();
    let mut view = std::mem::take(&mut state.optimize);
    optimize::watch();
    view.follow(cx);
    let picture = optimize::picture();
    let mut wish = None;
    card(ui, |ui| hero(ui, cx, state, picture.as_deref(), &view));
    ui.add_space(BETWEEN);
    if cx.fit {
        in_view(ui, cx, state, picture.as_deref(), &view, &mut wish);
    } else {
        let columns = tabs::columns(cx, ui.available_width()).min(2);
        let mut flow = Flow::with_fit(ui, columns, None, 44);
        flow.card_pinned(false, |ui| {
            section_icon(ui, Icon::Ram, MEMORY, None);
            memory(ui, cx, state, picture.as_deref(), &view, 96.0);
        });
        flow.card_pinned(true, |ui| {
            section_icon(ui, Icon::Gauge, PROCESSOR, None);
            processor(ui, cx, state, &view, 96.0);
        });
        flow.card_pinned(false, |ui| {
            section_icon(ui, Icon::Moon, RESTING, None);
            let height = Table::natural(picture.as_ref().map_or(4, |picture| picture.resting.len()).max(4), 12, false);
            resting(ui, cx, state, picture.as_deref(), height, &mut wish);
        });
        flow.card_pinned(true, |ui| {
            section_icon(ui, Icon::List, BACKGROUND, None);
            let height = Table::natural(picture.as_ref().map_or(4, |picture| picture.background.len()).max(4), 9, false);
            background(ui, state, picture.as_deref(), height, &mut wish);
        });
        flow.card_pinned(true, |ui| {
            section_icon(ui, Icon::Clock, DONE, None);
            done(ui, cx, &view, 190.0);
        });
    }
    match wish {
        Some(Wish::TakeBack(rest)) => {
            if let Some(services) = engine::get() {
                optimize::take_back(services, &[rest], false);
            }
        }
        Some(Wish::Leave(name, on)) => crate::settings::toggle(&mut state.settings.optimize_never, &name.to_lowercase(), on),
        Some(Wish::Close(rest)) => {
            if std::env::var_os("PULSE_DRY_RUN").is_none() {
                win::ask_to_close(&rest.pids.iter().map(|(pid, _)| *pid).collect::<Vec<_>>());
            }
        }
        Some(Wish::Show(name)) => {
            state.processes.find(&name);
            state.actions.open_tab = Some(Tab::Processes);
        }
        Some(Wish::Folder(path)) => win::show_in_folder(Path::new(&path)),
        None => {}
    }
    state.optimize = view;
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

/// Everything at once, without scrolling the page.
fn in_view(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, picture: Option<&Picture>, view: &View, wish: &mut Option<Wish>) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let half = BETWEEN / 2.0;
    let column = |from: f32, to: f32| {
        let left = area.left() + (area.width() * from).floor() + if from > 0.0 { half } else { 0.0 };
        let right = area.left() + (area.width() * to).floor() - if to < 1.0 { half } else { 0.0 };
        Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()))
    };
    let halves = |rect: Rect, share: f32| {
        let (top, below) = rect.split_top_bottom_at_fraction(share);
        (top.with_max_y(top.max.y - half), below.with_min_y(below.min.y + half))
    };
    let (resting_at, done_at) = halves(column(0.34, 0.67), 0.62);
    let (processor_at, background_at) = halves(column(0.67, 1.0), 0.56);
    panel(ui, column(0.0, 0.34), MEMORY, None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "optimize_memory", height, |ui| {
            let graph = height - below_memory_graph(picture, &state.settings, view, ui.available_width());
            memory(ui, cx, state, picture, view, graph.clamp(84.0, 340.0));
        });
    });
    panel(ui, done_at, DONE, None, |ui| {
        let height = ui.available_height();
        done(ui, cx, view, height);
    });
    panel(ui, resting_at, RESTING, Some("idle for five minutes"), |ui| {
        let height = ui.available_height();
        resting(ui, cx, state, picture, height, wish);
    });
    panel(ui, processor_at, PROCESSOR, None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "optimize_pace", height, |ui| processor(ui, cx, state, view, (height - 142.0).clamp(84.0, 300.0)));
    });
    panel(ui, background_at, BACKGROUND, None, |ui| {
        let height = ui.available_height();
        background(ui, state, picture, height, wish);
    });
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

// ---- the band at the top ------------------------------------------------------------------

fn hero(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, picture: Option<&Picture>, view: &View) {
    let now = when::now();
    let used = picture.map_or(cx.snap.mem.load_pct / 100.0, |picture| 1.0 - picture.available as f32 / picture.total.max(1) as f32);
    let load = optimize::load(cx.snap);
    let aside = optimize::aside();
    let taking = optimize::taking();
    let idle = picture.map_or(0, |picture| picture.at_rest);
    let midnight = (when::day_number(now, cx.utc_offset) as f64) * DAY_S - cx.utc_offset as f64;
    let today = || view.log.iter().filter(|(t, _)| *t >= midnight);
    let came: u64 = today().map(|(_, done)| done.came()).sum();
    let (color, verdict) = if taking {
        (accent(), "taking memory back".to_owned())
    } else if used >= TIGHT {
        (AMBER, "memory is tight".to_owned())
    } else if !aside.is_empty() {
        (BLUE, "the background steps back".to_owned())
    } else {
        (GREEN, "enough room".to_owned())
    };
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let share = tabs::anim(ui, Id::new("optimize_memory"), used);
            progress_ring(ui, 84.0, share, if used >= TIGHT { AMBER } else { GREEN }, &format!("{:.0} %", used * 100.0), "of memory");
            let share = tabs::anim(ui, Id::new("optimize_load"), load / 100.0);
            progress_ring(ui, 84.0, share, if load >= state.settings.step_from { AMBER } else { brand::processor() }, &format!("{load:.0} %"), "of processor");
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 108.0;
            let wide = ui.available_width() > 860.0;
            let text_w = if wide { ui.available_width() - 4.0 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Optimize").size(18.0).strong().color(TEXT()));
                        status_pill(ui, &verdict, color, taking || !aside.is_empty());
                    });
                    ui.add(egui::Label::new(RichText::new(sentence(picture, &aside)).size(11.5).color(MUTED())).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let tiles = [
                        (fmt_bytes(idle), "can be taken back", if idle > 0 { AMBER } else { GREEN }, "What programs keep in the memory that were not in front for five minutes and have nothing to do."),
                        (fmt_bytes(came), "came free today", GREEN, "How much more memory was available after Pulse took it back, all times of today added up."),
                        (aside.len().to_string(), "have stepped back", if aside.is_empty() { MUTED() } else { BLUE }, "Programs in the background that let the one in front go first at this moment."),
                        (today().filter(|(_, done)| matches!(done, Done::Pace { .. })).count().to_string(), "busy times today", PURPLE, "How often the processor was so busy today that programs stepped back for ten seconds or longer."),
                    ];
                    for (value, caption, color, tip) in tiles {
                        number_tile(ui, TILE, &value, caption, color).on_hover_text(tip);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let words = if taking { "Taking it back …".to_owned() } else if idle > 0 { format!("Take {} back", fmt_bytes(idle)) } else { "Take memory back".to_owned() };
                if action_button(ui, Some(Icon::Ram), &words, accent(), idle > 0 && !taking).clicked() {
                    if let (Some(services), Some(picture)) = (engine::get(), picture) {
                        optimize::take_back(services, &picture.resting, false);
                    }
                }
                let set = &mut state.settings;
                if pill_button(ui, Some(Icon::Ram), "Memory by itself", set.room_auto, accent()).on_hover_text("Takes memory back whenever it gets tight").clicked() {
                    set.room_auto = !set.room_auto;
                }
                if pill_button(ui, Some(Icon::Gauge), "Background steps back", set.step_on, accent()).on_hover_text("While the processor is busy, the program in front goes first").clicked() {
                    set.step_on = !set.step_on;
                }
            });
        });
    });
}

fn sentence(picture: Option<&Picture>, aside: &[(String, f64)]) -> String {
    let memory = match picture {
        None => "Pulse looks who works and who rests.".to_owned(),
        Some(picture) if picture.resting.is_empty() => "Every program that holds much memory is in use.".to_owned(),
        Some(picture) => format!("{} hold {} and have not been used for five minutes or longer.", capital(&plural(picture.resting.len(), "program", "programs")), fmt_bytes(picture.at_rest)),
    };
    let mut names: Vec<&str> = aside.iter().map(|(name, _)| name.as_str()).collect();
    names.dedup();
    match names[..] {
        [] => memory,
        [one] => format!("{memory} {one} has stepped back while the processor is busy."),
        _ => format!("{memory} {} have stepped back while the processor is busy.", names.iter().take(3).copied().collect::<Vec<_>>().join(", ")),
    }
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default()
}

// ---- the memory ---------------------------------------------------------------------------

/// The core of Windows holds far more than usual: a driver that never gives anything back.
fn core_is_fat(picture: &Picture) -> bool {
    picture.core > 4 << 30 && picture.core as f64 > picture.total as f64 * 0.2
}

/// What stands in the card besides the graph, as high as it will be.
fn below_memory_graph(picture: Option<&Picture>, set: &UserSettings, view: &View, width: f32) -> f32 {
    let mut height = 176.0;
    if picture.is_some_and(core_is_fat) {
        height += if width > 420.0 { 92.0 } else { 106.0 };
    }
    if set.room_auto {
        height += 34.0;
    }
    if !set.optimize_never.is_empty() {
        height += 34.0;
    }
    if optimize::taking() {
        height += 15.0;
    } else if view.just_done(when::now()).is_some() {
        height += if width > 420.0 { 49.0 } else { 62.0 };
    }
    height
}

fn memory(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, picture: Option<&Picture>, view: &View, graph: f32) {
    ui.spacing_mut().item_spacing.y = 7.0;
    let Some(picture) = picture else {
        small(ui, "Pulse looks who works and who rests …");
        return;
    };
    let total = picture.total.max(1);
    let programs = picture.in_front + picture.in_use + picture.at_rest;
    let own = total.saturating_sub(picture.available).saturating_sub(programs);
    let cache = picture.available.saturating_sub(picture.empty);
    let front = if picture.front.is_empty() { "In front".to_owned() } else { format!("{}, in front", picture.front) };
    let parts: [(&str, u64, Color32, &str); 6] = [
        (&front, picture.in_front, accent(), "The program you are working with, together with everything it has started. Pulse never touches it."),
        ("Other programs in use", picture.in_use, BLUE, "Programs that have something to do, that you used in the last five minutes, or that Pulse leaves alone."),
        ("Programs at rest", picture.at_rest, AMBER, "Not in front for five minutes and nothing to do for one. This is what can be taken back."),
        ("Windows and drivers", own, PURPLE, "Windows itself, its drivers, and what several programs share."),
        ("Cache", cache, TEAL, "Files that Windows keeps ready because the room is there. It is handed out at once when a program needs it, so emptying it would only slow the PC down."),
        ("Empty", picture.empty, MUTED(), "Holds nothing at all."),
    ];
    bar_of_parts(ui, &parts, total);
    let columns = if ui.available_width() > 330.0 { 2 } else { 1 };
    legend(ui, &parts, columns);
    if optimize::taking() {
        progress_bar(ui, "optimize_taking", 0.0, accent(), true);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    } else if let Some(Done::Memory { before, after, programs, .. }) = view.just_done(when::now()) {
        let came = after.saturating_sub(*before);
        if came >= 50 << 20 {
            notice(ui, Icon::Check, GREEN, &format!("{} came free from {}. Before, {} were available, afterwards {}.", fmt_bytes(came), plural(*programs as usize, "program", "programs"), fmt_bytes(*before), fmt_bytes(*after)));
        } else {
            notice(ui, Icon::Info, BLUE, "Next to nothing came free: these programs gave back little that another one did not take at once.");
        }
    }
    if core_is_fat(picture) {
        notice(ui, Icon::Warn, AMBER, &format!("The core of Windows and the drivers hold {}. One to three GiB are usual, so one of them gives nothing back. Only a restart frees that.", fmt_bytes(picture.core)));
        if ghost_button(ui, Some(Icon::Search), "Find out who it is", accent()).on_hover_text("Opens the leak finder").clicked() {
            tabs_leaks::ask(ui.ctx());
        }
    }
    let now = cx.snap.t_unix;
    let set = &mut state.settings;
    let mut lines = vec![Line::new("Memory in use", PURPLE, view.used.clone(), "%").decimals(0).area()];
    if set.room_auto {
        lines.push(level("Tight from", set.room_from, now));
    }
    let came = |(t, done): &(f64, Done)| matches!(done, Done::Memory { .. }).then(|| (*t, GREEN, format!("{} came free", fmt_bytes(done.came()))));
    let marks = view.log.iter().filter(|(t, _)| now - t < SPAN_S).filter_map(came).collect();
    let plot = Plot { across: Across::Time { utc_offset: cx.utc_offset }, height: graph, range: Some((0.0, 100.0)), x_range: Some((now - SPAN_S, now)), marks, legend: false, ..Default::default() };
    plot.show(ui, Id::new("optimize_room"), &lines);
    // the other end of the memory, at which programs crash
    let mem = &cx.snap.mem;
    if mem.commit_limit > 0 {
        let share = mem.commit_total as f32 / mem.commit_limit as f32;
        let color = if share > 0.92 { RED } else if share > 0.8 { AMBER } else { TEAL };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        hbar(&mut child, "Promised to programs", &format!("{} of {}", fmt_bytes(mem.commit_total), fmt_bytes(mem.commit_limit)), Some(share), color);
        response.on_hover_text("What programs have asked for, used or not. Windows can promise as much as the memory and the page file hold together. At the end of this bar programs crash, and only closing programs or a larger page file helps.");
    }
    switch_row(ui, &mut set.room_auto, "By itself when it gets tight", "At most every ten minutes, and never the program in front.");
    if set.room_auto {
        slider_row(ui, "Tight from", "This much of the memory is in use", &mut set.room_from, 60.0..=95.0, 1.0, " %");
    }
    if !set.optimize_never.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            ui.label(RichText::new("Left alone:").size(10.5).color(MUTED()));
            let mut back = None;
            for name in &set.optimize_never {
                if ghost_button(ui, Some(Icon::Close), name, accent()).on_hover_text("A click lets Pulse touch it again").clicked() {
                    back = Some(name.clone());
                }
            }
            if let Some(name) = back {
                set.optimize_never.retain(|one| *one != name);
            }
        });
    }
}

type Part<'a> = (&'a str, u64, Color32, &'a str);

/// The parts of the memory beside each other; they glide when something changes.
fn bar_of_parts(ui: &mut Ui, parts: &[Part], total: u64) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 7.0, TRACK());
    let mut left = rect.left();
    let pointer = zoom::pointer(ui).filter(|at| rect.contains(*at));
    let mut told = None;
    for (n, (name, bytes, color, tip)) in parts.iter().enumerate() {
        let share = tabs::anim(ui, Id::new(("optimize_part", n)), *bytes as f32 / total as f32);
        let width = share * rect.width();
        let place = Rect::from_min_max(pos2(left, rect.top()), pos2((left + width).min(rect.right()), rect.bottom()));
        if width > 1.0 {
            // the empty part stays as empty as it is
            let last = n + 1 == parts.len();
            painter.rect_filled(place.shrink2(vec2(0.5, 0.0)), 3.0, if last { color.gamma_multiply(0.18) } else { color.gamma_multiply(0.85) });
            if width > 54.0 {
                let ink = if last { MUTED() } else { Color32::BLACK };
                let galley = painter.layout_no_wrap(fmt_bytes(*bytes), FontId::proportional(10.5), ink);
                if galley.size().x + 8.0 < width {
                    painter.galley(place.center() - galley.size() / 2.0, galley, ink);
                }
            }
        }
        if pointer.is_some_and(|at| place.contains(at)) {
            told = Some(format!("{name}: {}\n{tip}", fmt_bytes(*bytes)));
        }
        left += width;
    }
    if let Some(words) = told {
        response.on_hover_text_at_pointer(words);
    }
}

fn legend(ui: &mut Ui, parts: &[Part], columns: usize) {
    const ROW: f32 = 17.0;
    let rows = parts.len().div_ceil(columns);
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), rows as f32 * ROW), Sense::hover());
    let width = (area.width() - 14.0 * (columns as f32 - 1.0)) / columns as f32;
    let painter = ui.painter();
    let pointer = zoom::pointer(ui);
    let mut told = None;
    for (n, (name, bytes, color, tip)) in parts.iter().enumerate() {
        let corner = area.min + vec2((n / rows) as f32 * (width + 14.0), (n % rows) as f32 * ROW);
        let place = Rect::from_min_size(corner, vec2(width, ROW));
        let y = place.center().y;
        painter.circle_filled(pos2(place.left() + 4.0, y), 3.5, *color);
        let value = painter.layout_no_wrap(fmt_bytes(*bytes), FontId::monospace(10.5), TEXT());
        let room = width - 13.0 - value.size().x - 8.0;
        let (shown, font) = fit_text(painter, name, 11.0, 9.5, room, MUTED());
        painter.text(pos2(place.left() + 13.0, y), Align2::LEFT_CENTER, shown, font, MUTED());
        painter.galley(pos2(place.right() - value.size().x, y - value.size().y / 2.0), value, TEXT());
        if pointer.is_some_and(|at| place.contains(at)) {
            told = Some(*tip);
        }
    }
    if let Some(tip) = told {
        response.on_hover_text_at_pointer(tip);
    }
}

// ---- programs at rest ---------------------------------------------------------------------

fn resting(ui: &mut Ui, cx: &TabCtx, state: &TabState, picture: Option<&Picture>, height: f32, wish: &mut Option<Wish>) {
    const COLUMNS: [Column; 4] = [
        words("Program", 0.0, 0, "The right button of the mouse has more"),
        numbers("In memory", 78.0, 0, "What only this program keeps in the memory. This part can be taken back."),
        numbers("Promised", 72.0, 2, "What the program has asked for, used or not. Only closing it gives this back."),
        words("Last used", 96.0, 1, "When it was in front"),
    ];
    let Some(picture) = picture.filter(|picture| !picture.resting.is_empty()) else {
        nothing_to_show(ui, Icon::Moon, "Nobody rests", "Programs appear here when they were not in front for five minutes and have nothing to do.");
        return;
    };
    let largest = picture.resting.first().map_or(1, |rest| rest.memory).max(1) as f32;
    let now = when::now();
    finder::over(ui, "optimize_resting", "Search a program", picture.resting.len(), height, |ui, find, height| {
        let mut resting: Vec<&Rest> = picture.resting.iter().collect();
        if !find.sift(ui, &mut resting, |find, rest| find.finds_program(&rest.name, &rest.path, &[])) {
            return;
        }
        let table = Table { jump: find.jump(), ..Table::new("optimize_resting", &COLUMNS, height) };
        let answer = table.show(ui, resting.len(), &mut |i, pen| {
            let rest = resting[i];
            pen.about(&rest.name, false);
            pen.tip(|| format!("{}\n{}", rest.path, plural(rest.pids.len(), "process", "processes")));
            let count = if rest.pids.len() > 1 { format!("{}", rest.pids.len()) } else { String::new() };
            pen.file(&rest.path, &rest.name, &count);
            pen.part(Art::Memory, &fmt_bytes(rest.memory), rest.memory as f32 / largest * 100.0, 100.0, AMBER);
            pen.number(&fmt_bytes(rest.promised));
            pen.text(&rest.last.map_or_else(|| "not lately".to_owned(), |t| when::ago(t, now)));
        });
        for (i, response) in &answer.rows {
            let rest = resting[*i];
            response.context_menu(|ui| {
                ui.set_min_width(240.0);
                let mut choose = |ui: &mut Ui, icon: Icon, color: Color32, text: &str, chosen: Wish| {
                    if menu_row(ui, icon, color, true, text) {
                        *wish = Some(chosen);
                        ui.close_menu();
                    }
                };
                choose(ui, Icon::Ram, accent(), "Take only its memory back", Wish::TakeBack(rest.clone()));
                choose(ui, Icon::Close, RED, "Close it", Wish::Close(rest.clone()));
                choose(ui, Icon::Shield, BLUE, "Always leave it alone", Wish::Leave(rest.name.clone(), true));
                menu_line(ui);
                choose(ui, Icon::List, accent(), "Show it under Processes", Wish::Show(rest.name.clone()));
                choose(ui, Icon::Folder, AMBER, "Show its file", Wish::Folder(rest.path.clone()));
            });
        }
    });
    let _ = (cx, state);
}

/// The line from which something happens.
fn level(name: &str, percent: f32, now: f64) -> Line {
    Line::new(name, AMBER, vec![(now - SPAN_S, f64::from(percent)), (now, f64::from(percent))], "%").decimals(0)
}

// ---- the processor ------------------------------------------------------------------------

fn processor(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &View, height: f32) {
    ui.spacing_mut().item_spacing.y = 7.0;
    let set = &mut state.settings;
    let now = cx.snap.t_unix;
    let mut lines = vec![Line::new("Processor", brand::processor(), view.load.clone(), "%").decimals(0).area()];
    if set.step_on {
        lines.push(level("Busy from", set.step_from, now));
    }
    let marks = view.log.iter().filter(|(t, done)| now - t < SPAN_S && matches!(done, Done::Pace { .. })).map(|(t, _)| (*t, BLUE, "Everybody came forward again".to_owned())).collect();
    let plot = Plot { across: Across::Time { utc_offset: cx.utc_offset }, height, range: Some((0.0, 100.0)), x_range: Some((now - SPAN_S, now)), marks, legend: false, ..Default::default() };
    plot.show(ui, Id::new("optimize_pace"), &lines);
    switch_row(ui, &mut set.step_on, "The background steps back while it is busy", "Programs behind the one in front get what it leaves over. When it is calm they come forward again. Sound, games' guards and Windows are left alone.");
    ui.add_enabled_ui(set.step_on, |ui| {
        slider_row(ui, "Busy from", "Load of the whole processor", &mut set.step_from, 50.0..=95.0, 1.0, " %");
        switch_row(ui, &mut set.step_saving, "Also at low clocks", "Windows' efficiency mode: cooler and quieter, but their work takes longer.");
    });
}

fn background(ui: &mut Ui, state: &TabState, picture: Option<&Picture>, height: f32, wish: &mut Option<Wish>) {
    const COLUMNS: [Column; 3] = [
        words("Program", 0.0, 0, "Programs that work although they are not in front. The right button of the mouse has more."),
        numbers("Processor", 74.0, 0, "Share of the whole processor"),
        words("Pace", 104.0, 0, "Whether it has stepped back, or why Pulse leaves it alone"),
    ];
    let Some(picture) = picture.filter(|picture| !picture.background.is_empty()) else {
        nothing_to_show(ui, Icon::Check, "Quiet", "Nobody works in the background at this moment.");
        return;
    };
    // their number changes all the time, and the field shall not come and go
    finder::over(ui, "optimize_background", "Search a program", usize::MAX, height, |ui, find, height| {
        let mut at_work: Vec<&Busy> = picture.background.iter().collect();
        if !find.sift(ui, &mut at_work, |find, busy| find.finds_program(&busy.name, &busy.path, &[])) {
            return;
        }
        let table = Table { jump: find.jump(), ..Table::new("optimize_background", &COLUMNS, height) };
        let answer = table.show(ui, at_work.len(), &mut |i, pen| {
            let busy = at_work[i];
            pen.about(&busy.name, false);
            let (words, color, tip) = pace_words(busy.pace);
            pen.tip(|| format!("{}\n{tip}", if busy.path.is_empty() { &busy.name } else { &busy.path }));
            pen.file(&busy.path, &busy.name, "");
            pen.part(Art::Processor, &format!("{:.1} %", busy.cpu), busy.cpu, 100.0, brand::processor());
            if matches!(busy.pace, Pace::Normal | Pace::Alone(_)) { pen.colored(words, color) } else { pen.tag(words, color) }
        });
        for (i, response) in &answer.rows {
            let busy = at_work[*i];
            response.context_menu(|ui| {
                ui.set_min_width(240.0);
                let left = state.settings.optimize_never.iter().any(|name| name.eq_ignore_ascii_case(&busy.name));
                if menu_row(ui, Icon::Shield, BLUE, !matches!(busy.pace, Pace::Alone(_)), if left { "Do not leave it alone any more" } else { "Always leave it alone" }) {
                    *wish = Some(Wish::Leave(busy.name.clone(), !left));
                    ui.close_menu();
                }
                if menu_row(ui, Icon::List, accent(), true, "Show it under Processes") {
                    *wish = Some(Wish::Show(busy.name.clone()));
                    ui.close_menu();
                }
            });
        }
    });
}

fn pace_words(pace: Pace) -> (&'static str, Color32, &'static str) {
    match pace {
        Pace::Normal => ("normal", MUTED(), "It keeps its own priority."),
        Pace::Aside(_) => ("stepped back", BLUE, "It lets the program in front go first until the processor is calm again."),
        Pace::Sound => ("plays sound", GREEN, "Sound must not falter, so it keeps its priority."),
        Pace::Limited => ("your limit", ORANGE, "You have set a limit for it, and that one counts."),
        Pace::Left => ("left alone", PURPLE, "You do not want it touched."),
        Pace::Alone(Alone::Windows) => ("Windows", DIM(), "A part of Windows. Pulse leaves it alone."),
        Pace::Alone(Alone::Guard) => ("guards games", DIM(), "It takes every touch for cheating, so Pulse leaves it alone."),
        Pace::Alone(Alone::Locked) => ("not ours", DIM(), "It belongs to the system or runs as administrator."),
        Pace::Alone(Alone::Pulse) => ("Pulse", DIM(), "That is Pulse itself."),
    }
}

// ---- what was done ------------------------------------------------------------------------

fn done(ui: &mut Ui, cx: &TabCtx, view: &View, height: f32) {
    const ROW: f32 = 34.0;
    if view.log.is_empty() {
        nothing_to_show(ui, Icon::Clock, "Nothing yet", "Every time that memory comes back or programs step back is written down here.");
        return;
    }
    let now = when::now();
    ui.spacing_mut().item_spacing.y = 3.0;
    zoom::rows(ui, "optimize_done", ROW, view.log.len(), height, 380.0, |ui, range| {
        for (t, done) in view.log.iter().rev().take(range.end).skip(range.start) {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width() - 4.0, ROW), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 6.0, faint(4));
            let (icon, color, title, words) = match done {
                Done::Memory { taken, programs, by_itself, .. } => {
                    let how = if *by_itself { "by itself" } else { "by hand" };
                    (Icon::Ram, GREEN, format!("{} came free", fmt_bytes(done.came())), format!("{}, {how}, {} let go", plural(*programs as usize, "program", "programs"), fmt_bytes(*taken)))
                }
                Done::Pace { seconds, names } => (Icon::Gauge, BLUE, format!("Stepped back for {}", fmt_duration(*seconds)), names.join(", ")),
            };
            icons::draw(painter, Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), vec2(14.0, 14.0)), icon, color);
            let when = painter.layout_no_wrap(when::friendly(*t, now, cx.utc_offset), FontId::proportional(10.0), DIM());
            let room = rect.width() - 34.0 - when.size().x - 14.0;
            painter.galley(pos2(rect.right() - 8.0 - when.size().x, rect.top() + 11.0 - when.size().y / 2.0), when, DIM());
            let (title, font) = fit_text(painter, &title, 11.5, 10.0, room, TEXT());
            painter.text(pos2(rect.left() + 30.0, rect.top() + 11.0), Align2::LEFT_CENTER, title, font, TEXT());
            let (words, font) = fit_text(painter, &words, 10.0, 9.0, rect.width() - 40.0, MUTED());
            painter.text(pos2(rect.left() + 30.0, rect.top() + 24.0), Align2::LEFT_CENTER, words, font, MUTED());
            if matches!(done, Done::Memory { .. }) {
                response.on_hover_text("What the programs let go of partly stays in the memory until Windows needs the room. What came free is what was available in addition right afterwards.");
            }
        }
    });
}
