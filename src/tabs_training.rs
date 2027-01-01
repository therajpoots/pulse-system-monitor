//! Load monitoring tab: the job on the GPU right now, what happens when it ends, and every run
//! before it with details and a comparison.

use std::path::Path;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::awake::{self, Phase};
use crate::batteryrest;
use crate::brand;
use crate::engine::{self, Services, UiCmd};
use crate::icons::{self, Icon};
use crate::plot::{short, Across, Line, Plot};
use crate::settings::UserSettings;
use crate::shell::clock_left;
use crate::snapshot::{GpuSample, Snapshot};
use crate::sources::win;
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::theme::*;
use crate::trainlog::Progress;
use crate::training::{self, Outcome, Record};
use crate::when;
use crate::widgets::*;
use crate::zoom;

const ROW_H: f32 = 44.0;
/// Rows of the run list where the page scrolls, before "Show all".
const FIRST_ROWS: usize = 8;

/// What is open in the tab.
#[derive(Default)]
pub struct View {
    /// The running job that is shown when there are several.
    live: Option<u64>,
    /// Past runs instead of the running job; `None` = whichever there is.
    past: Option<bool>,
    /// The run whose details are open, and the second one of a comparison.
    open: Option<u64>,
    against: Option<u64>,
    /// The next click in the list chooses the second run.
    picking: bool,
    note: (u64, String),
    delete: Option<u64>,
    all_rows: bool,
    follow_list: bool,
    message: String,
}

/// The running job, copied so that the tracker is not held up while the tab is drawn.
struct Live {
    record: Record,
    progress: Progress,
    source: String,
    chosen_log: bool,
    idle: bool,
    idle_s: f64,
    left: Option<(f64, bool)>,
    manual: bool,
    /// Stands still since then, because the PC runs on battery.
    resting: Option<f64>,
}

/// The past runs in short, and the ones that are open.
#[derive(Default)]
struct Past {
    count: usize,
    hours: f64,
    energy: f64,
    newest: Option<Record>,
    open: Option<Record>,
    against: Option<Record>,
}

/// Changes to the tracker, made after its lock is free again.
enum Act {
    Follow(u32),
    Note(u64, String),
    Delete(u64),
}

pub fn training_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let Some(services) = engine::get() else { return };
    let before = state.settings.clone();
    let mut view = std::mem::take(&mut state.training);
    let mut acts = Vec::new();
    let now = cx.snap.t_unix;

    let mut live = None;
    let mut running: Vec<(u64, String, bool)> = Vec::new();
    let mut past = Past::default();
    if let Ok(st) = services.training.lock() {
        let chosen = view.live.and_then(|id| st.active.iter().find(|r| r.record.id == id));
        live = chosen.or_else(|| st.main_run()).map(|run| Live {
            record: run.record.clone(),
            progress: run.progress.clone(),
            source: run.progress_source.clone(),
            chosen_log: run.chosen_log.is_some(),
            idle: run.idle(),
            idle_s: run.idle_s,
            left: run.time_left(now),
            manual: run.manual,
            resting: run.resting,
        });
        running = st.active.iter().map(|r| (r.record.id, r.record.title.clone(), r.idle() || r.resting.is_some())).collect();
        past = Past::of(&st.past, &mut view);
    }
    let show_past = view.past.unwrap_or(live.is_none() && past.count > 0);

    card(ui, |ui| match &live {
        Some(live) => live_hero(ui, cx, live, &running, &past, show_past, &mut view),
        None => idle_hero(ui, cx, &past, show_past, &mut view, state, &mut acts),
    });
    ui.add_space(10.0);
    let columns = tabs::columns(cx, ui.available_width());
    let fit = cx.fit.then(|| ui.available_height());
    if show_past {
        let mut flow = Flow::with_fit(ui, columns.min(2), fit, 32);
        flow.card(|ui| run_list(ui, cx, services, &past, &mut view));
        match (&past.open, &past.against) {
            (Some(a), Some(b)) => flow.card(|ui| comparison(ui, cx, a, b, &mut view)),
            (Some(run), None) => flow.card(|ui| details(ui, cx, run, past.count, &mut view, &mut acts)),
            _ => {}
        }
    } else {
        let mut flow = Flow::with_fit(ui, columns.min(3), fit, 31);
        match &live {
            Some(live) => {
                flow.card(|ui| load_card(ui, cx, &live.record));
                flow.card(|ui| progress_card(ui, services, live));
            }
            None => flow.card(how_it_works),
        }
        finish_card(&mut flow, cx, state);
        tracker_card(&mut flow, state);
    }

    for act in acts {
        match act {
            Act::Follow(pid) => {
                training::follow(&services.training, pid, cx.snap);
                view.past = None;
                view.follow_list = false;
            }
            Act::Note(id, text) => training::set_note(&services.training, id, &text),
            Act::Delete(id) => training::delete(&services.training, id),
        }
        ui.ctx().request_repaint();
    }
    state.training = view;
    if state.settings != before {
        state.actions.settings_changed = true;
    }
}

impl Past {
    fn of(runs: &[Record], view: &mut View) -> Past {
        let find = |id: Option<u64>| id.and_then(|id| runs.iter().find(|r| r.id == id));
        let open = find(view.open).or(runs.first());
        let against = find(view.against).filter(|b| open.map(|a| a.id) != Some(b.id));
        Past {
            count: runs.len(),
            hours: runs.iter().map(|r| r.seconds(r.ended)).sum::<f64>() / 3600.0,
            energy: runs.iter().map(|r| r.energy_wh).sum(),
            newest: runs.first().cloned(),
            open: open.cloned(),
            against: against.cloned(),
        }
    }
}

// ---- the band at the top ----------------------------------------------------------------

pub(crate) fn outcome_color(outcome: Outcome) -> Color32 {
    match outcome {
        Outcome::Running => accent(),
        Outcome::Finished => GREEN,
        Outcome::Failed => RED,
        Outcome::Stopped => AMBER,
        Outcome::WentIdle => BLUE,
        Outcome::Unseen => MUTED(),
        Outcome::Ended => TEAL,
    }
}

/// The samples of the GPUs a run works on.
fn gpus_of<'a>(snap: &'a Snapshot, r: &Record) -> Vec<&'a GpuSample> {
    snap.gpus.iter().filter(|g| r.gpu.split(" + ").any(|name| name == tabs::short_gpu_name(&g.name))).collect()
}

/// Title at the left with its state, "Now" and "Past runs" at the right.
fn title_row(ui: &mut Ui, title: &str, pill: Option<(&str, Color32, bool)>, runs: usize, past: bool, view: &mut View) {
    let names = ("Now".to_owned(), if runs > 0 { format!("Past runs ({runs})") } else { "Past runs".to_owned() });
    let switch = |ui: &mut Ui, view: &mut View, reversed: bool| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let mut pills = [(false, &names.0, Icon::Pulse), (true, &names.1, Icon::Clock)];
        if reversed {
            pills.reverse();
        }
        for (which, name, icon) in pills {
            if pill_button(ui, Some(icon), name, past == which, accent()).clicked() {
                view.past = Some(which);
            }
        }
    };
    let wide = ui.available_width() > 480.0;
    if !wide {
        ui.horizontal(|ui| switch(ui, view, false));
    }
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if wide {
                switch(ui, view, true);
                ui.add_space(8.0);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let pill_w = pill.map(|(text, ..)| ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(11.0), TEXT()).size().x + 40.0).unwrap_or(0.0);
                let (shown, font) = fit_text(ui.painter(), title, 18.0, 13.0, (ui.available_width() - pill_w).max(60.0), TEXT());
                let label = ui.label(RichText::new(&shown).font(font).strong().color(TEXT()));
                if shown != title {
                    label.on_hover_text(title);
                }
                if let Some((text, color, alive)) = pill {
                    status_pill(ui, text, color, alive);
                }
            });
        });
    });
}

fn ring(ui: &mut Ui, key: &str, size: f32, share: f32, color: Color32, value: &str, caption: &str) {
    let share = tabs::anim(ui, Id::new(("training_ring", key)), share.clamp(0.0, 1.0));
    progress_ring(ui, size, share, color, value, caption);
}

fn live_hero(ui: &mut Ui, cx: &TabCtx, live: &Live, running: &[(u64, String, bool)], past: &Past, show_past: bool, view: &mut View) {
    let r = &live.record;
    let gpus = gpus_of(cx.snap, r);
    let loads: Vec<f32> = gpus.iter().filter_map(|g| tabs::gpu_load(g)).collect();
    let load = (!loads.is_empty()).then(|| loads.iter().sum::<f32>() / loads.len() as f32);
    let (used, total) = gpus.iter().map(|g| tabs::gpu_vram(g)).fold((0u64, 0u64), |sum, (used, total)| (sum.0 + used.unwrap_or(0), sum.1 + total));
    let done = live.progress.fraction();
    let width = ui.available_width();
    let size = if show_past { 66.0 } else { 118.0 };
    ui.horizontal(|ui| {
        if width > 420.0 {
            match done {
                Some(done) => ring(ui, "done", size, done as f32, accent(), &format!("{:.0} %", done * 100.0), "of the run"),
                None => ring(ui, "load", size, load.unwrap_or(0.0) / 100.0, brand::card(0), &opt_pct(load), "GPU load"),
            }
            ui.add_space(4.0);
        }
        if width > 640.0 && total > 0 && !show_past {
            let share = used as f32 / total as f32;
            ring(ui, "vram", size, share, PURPLE, &format!("{:.0} %", share * 100.0), "GPU memory");
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            let idle = format!("GPU idle for {}", fmt_duration(live.idle_s));
            let pill = if live.resting.is_some() {
                ("paused, on battery", AMBER, false)
            } else if live.progress.loss_broken {
                ("loss is not a number", RED, true)
            } else if live.idle {
                (idle.as_str(), AMBER, false)
            } else if live.progress.validating() {
                ("validating", BLUE, true)
            } else {
                ("running", NV_GREEN, true)
            };
            title_row(ui, &r.title, Some(pill), past.count, show_past, view);
            ui.add(egui::Label::new(RichText::new(facts(cx, live)).size(11.0).color(MUTED())).wrap()).on_hover_text(&r.command);
            let words = progress_words(cx, live);
            if let Some(done) = done {
                progress_bar(ui, "training", done as f32, accent(), !live.idle && live.resting.is_none());
            }
            // what there is to say about the charger stands in the line of the progress: one of its own would
            // move the whole page
            let unplugged = cx.snap.power.battery_present && cx.snap.power.ac_online == Some(false);
            let offer = live.resting.is_none() && unplugged && cx.settings.rest_below == 0 && !live.idle;
            let charger = match live.resting {
                Some(since) => format!("Paused since {}, goes on when the power is back", when::friendly(since, cx.snap.t_unix, cx.utc_offset).trim_start_matches("today ")),
                None if offer => "The charger is off".to_owned(),
                None => String::new(),
            };
            let words = together([words, charger]);
            if !words.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(RichText::new(words).size(12.0).color(TEXT()));
                    if live.resting.is_some() {
                        go_on_link(ui, &r.title);
                    }
                    let tip = "It keeps its memory and goes on where it stopped when the power is back. Pulse then does the same every time the charger is off, until you change it under \"GPU jobs on battery\".";
                    if offer && text_link(ui, "Pause it until the power is back", 12.0, ORANGE).on_hover_text(tip).clicked() {
                        if let Some(services) = engine::get() {
                            services.send(UiCmd::RestBelow(batteryrest::AT_ONCE));
                        }
                    }
                });
            }
            if !show_past {
                ui.add_space(1.0);
                number_tiles(ui, 104.0, &tiles(r, cx.settings, cx.snap.t_unix));
            }
        });
    });
    if running.len() > 1 {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} jobs are running:", running.len())).size(11.0).color(MUTED()));
            for (id, title, idle) in running {
                let name: String = title.chars().take(32).collect();
                let icon = if *idle { Icon::Pause } else { Icon::Brain };
                if pill_button(ui, Some(icon), &name, *id == r.id, accent()).clicked() {
                    view.live = Some(*id);
                }
            }
        });
    }
}

/// "python on T1200 · started 10:44 by night_run.py · measured since 11:02"
fn facts(cx: &TabCtx, live: &Live) -> String {
    let r = &live.record;
    let now = cx.snap.t_unix;
    let mut parts = vec![if r.gpu.is_empty() { file_name(&r.program) } else { format!("{} on {}", file_name(&r.program), r.gpu) }];
    let by = if r.launcher.is_empty() || r.launcher == r.title { String::new() } else { format!(" by {}", r.launcher) };
    parts.push(format!("started {}{by}", when::friendly(r.started, now, cx.utc_offset)));
    if r.watched_from - r.started > 90.0 {
        parts.push(format!("measured since {}", when::friendly(r.watched_from, now, cx.utc_offset)));
    }
    if live.manual {
        parts.push("followed by hand".to_owned());
    }
    parts.join("  ·  ")
}

/// "epoch 3 of 10 · step 120 of 400 · 5.4 it/s · 1h 20m left, done about 15:40"
fn progress_words(cx: &TabCtx, live: &Live) -> String {
    let p = &live.progress;
    let mut parts = Vec::new();
    let mut count = |name: &str, value: Option<f64>, total: Option<f64>| match (value, total) {
        (Some(v), Some(n)) => parts.push(format!("{name} {} of {}", short(v), short(n))),
        (Some(v), None) => parts.push(format!("{name} {}", short(v))),
        _ => {}
    };
    count("epoch", p.epoch, p.epochs);
    count("step", p.step, p.steps);
    if !p.rate.is_empty() {
        parts.push(p.rate.clone());
    }
    match live.left {
        Some((left, true)) => {
            let end = when::friendly(cx.snap.t_unix + left, cx.snap.t_unix, cx.utc_offset);
            parts.push(format!("{} left, done about {}", fmt_duration(left), end.trim_start_matches("today ")));
        }
        Some((left, false)) => parts.push(format!("{} left in this {}", fmt_duration(left), if p.epoch.is_some() { "epoch" } else { "part" })),
        None => {}
    }
    parts.join("  ·  ")
}

/// The figures of a run: (value, name, colour, explanation).
fn tiles(r: &Record, set: &UserSettings, now: f64) -> Vec<(String, &'static str, Color32, String)> {
    let mut out: Vec<(String, &str, Color32, String)> = Vec::new();
    out.push((fmt_duration(r.seconds(now)), "running time", BLUE, "From the start of the program to its end.".to_owned()));
    if let Some(load) = r.load.get() {
        out.push((format!("{load:.0} %"), "average GPU load", brand::card(0), "Average over the time Pulse measured this job.".to_owned()));
    }
    if r.peak_vram > 0 {
        let of = r.vram_pct().map(|pct| format!(" That is {pct:.0} % of {}.", fmt_bytes(r.vram_total))).unwrap_or_default();
        out.push((fmt_bytes(r.peak_vram), "peak GPU memory", PURPLE, format!("The most GPU memory in use while the job ran, everything else on the card included.{of}")));
    }
    if r.energy_wh > 0.0 {
        let how = if r.energy_counter { "Read from the energy counter in the GPU." } else { "Power reading multiplied by time." };
        out.push((fmt_energy(r.energy_wh), "GPU energy", AMBER, format!("{how} Only the GPU: the rest of the PC comes on top.")));
        // a finished run keeps the price it was made with
        let (price, currency) = if r.ended > 0.0 { (r.price, r.currency.as_str()) } else { (set.energy_price, set.currency.as_str()) };
        if price > 0.0 {
            let cost = r.energy_wh / 1000.0 * price as f64;
            out.push((fmt_money(cost, currency), "GPU electricity", TEAL, format!("At {} per kWh. You can change the price in the tracker card.", fmt_money(price as f64, currency))));
        }
    }
    if r.max_temp > 0.0 {
        let average = r.temp.get().map(|t| format!(" The average was {}.", fmt_temp(t, 0))).unwrap_or_default();
        out.push((fmt_temp(r.max_temp, 0), "hottest", temp_color(r.max_temp, 87.0), format!("Highest GPU temperature during the job.{average}")));
    }
    if let Some(waiting) = r.waiting_pct() {
        out.push((
            format!("{waiting:.0} %"),
            "GPU waiting",
            if waiting > 25.0 { ORANGE } else { CYAN },
            "Share of the time the GPU was less than half busy while the job ran. A high value means it waits for data, the processor or the disk: a faster data loader helps more than a faster GPU.".to_owned(),
        ));
    }
    if r.peak_ram > 0 {
        out.push((fmt_bytes(r.peak_ram), "peak memory", PINK, "Most system memory the job used, with its worker processes.".to_owned()));
    }
    out
}

/// Nothing runs: what Pulse waits for, and the last run in one line.
fn idle_hero(ui: &mut Ui, cx: &TabCtx, past: &Past, show_past: bool, view: &mut View, state: &mut TabState, acts: &mut Vec<Act>) {
    let on = state.settings.train_track;
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            watching(ui, 84.0, on);
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            let pill = if on { ("watching", NV_GREEN, true) } else { ("recording is off", AMBER, false) };
            title_row(ui, "No GPU job is running", Some(pill), past.count, show_past, view);
            let text = if on {
                "Start a training, a render or any other GPU program as usual. Pulse notices it by itself after 45 seconds of GPU work and records it until it ends."
            } else {
                "Pulse does not record GPU jobs by itself at the moment. Switch it on, or follow a single program."
            };
            ui.add(egui::Label::new(RichText::new(text).size(11.5).color(MUTED())).wrap());
            if let Some(last) = &past.newest {
                let line = format!("Last: {} {} {}. {}", last.title, last.outcome.label(), when::friendly(last.ended, cx.snap.t_unix, cx.utc_offset), short_facts(last));
                ui.add(egui::Label::new(RichText::new(line).size(11.5).color(TEXT())).wrap());
            }
            ui.horizontal_wrapped(|ui| {
                if !on && action_button(ui, Some(Icon::Brain), "Record GPU jobs", accent(), true).clicked() {
                    state.settings.train_track = true;
                }
                let name = if view.follow_list { "Close the list" } else { "Follow a program…" };
                if ghost_button(ui, Some(Icon::Search), name, accent()).on_hover_text("Records one program from now until it ends, whether it uses the GPU or not").clicked() {
                    view.follow_list = !view.follow_list;
                }
            });
        });
    });
    if view.follow_list {
        ui.add_space(4.0);
        follow_list(ui, cx.snap, acts);
    }
}

/// The programs that are worth following: those at work on a GPU, then interpreters and tools
/// that usually do long jobs.
fn follow_list(ui: &mut Ui, snap: &Snapshot, acts: &mut Vec<Act>) {
    const TOOLS: &[&str] = &["python", "julia", "matlab", "blender", "ffmpeg", "handbrake", "resolve", "rscript", "cargo", "cl", "ninja", "msbuild", "unrealeditor", "unity"];
    const WINDOWS: &[&str] = &["dwm", "system", "csrss", "explorer", "pulse", "idle", "registry", "memory compression"];
    let mut found: Vec<_> = snap
        .processes
        .iter()
        .filter(|p| !WINDOWS.contains(&p.name.to_ascii_lowercase().as_str()))
        .filter(|p| p.gpu_pct >= 1.0 || TOOLS.iter().any(|t| p.name.to_ascii_lowercase().starts_with(t)))
        .collect();
    found.sort_by(|a, b| b.gpu_pct.total_cmp(&a.gpu_pct).then(b.cpu_pct.total_cmp(&a.cpu_pct)));
    if found.is_empty() {
        ui.label(RichText::new("No program uses the GPU right now, and none of the usual long-running tools is open.").size(11.0).color(MUTED()));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for p in found.iter().take(8) {
            let busy = if p.gpu_pct >= 1.0 { format!("GPU {:.0} %", p.gpu_pct) } else { format!("CPU {:.0} %", p.cpu_pct) };
            if ghost_button(ui, Some(Icon::Play), &format!("{} · PID {} · {busy}", p.name, p.pid), NV_GREEN).clicked() {
                acts.push(Act::Follow(p.pid));
            }
        }
    });
}

/// A ring with a light running round it: Pulse is on the lookout.
fn watching(ui: &mut Ui, size: f32, on: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let radius = size / 2.0 - 4.0;
    painter.circle_stroke(center, radius, stroke(5.0, TRACK()));
    let color = if on { NV_GREEN } else { DIM() };
    if on && animations() {
        let turn = (ui.input(|i| i.time) * 0.28).fract() as f32 * std::f32::consts::TAU;
        for i in 0..14 {
            let at = center + radius * egui::Vec2::angled(turn - 0.075 * i as f32);
            painter.circle_filled(at, 2.5, color.gamma_multiply(1.0 - i as f32 / 14.0));
        }
        anim_tick(ui.ctx());
    }
    icons::draw(painter, Rect::from_center_size(center, vec2(size * 0.36, size * 0.36)), Icon::Brain, color);
}

fn how_it_works(ui: &mut Ui) {
    section(ui, "WHAT YOU GET", None);
    let points = [
        (Icon::Clock, "Every run by itself", "Length, average load, peak memory, heat, energy and cost of each job, kept for comparison."),
        (Icon::Doc, "Progress and loss", "Epoch, step, loss and time left, read from the terminal window of the job or from a log file in its folder."),
        (Icon::Bell, "A message when it ends", "As a notification, a sound or on the phone, also when it crashes or hangs."),
        (Icon::Moon, "The PC stays awake", here!("Windows does not go to sleep during a GPU job, and can sleep or shut down when all is done.")),
    ];
    for (icon, title, text) in points {
        ui.horizontal(|ui| {
            let (at, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
            ui.painter().rect_filled(at, 8.0, accent().gamma_multiply(0.16));
            icons::draw(ui.painter(), at.shrink(7.5), icon, accent());
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(title).size(12.0).color(TEXT()));
                ui.add(egui::Label::new(RichText::new(text).size(10.5).color(MUTED())).wrap());
            });
        });
        ui.add_space(3.0);
    }
}

// ---- the running job --------------------------------------------------------------------

/// Load, memory, heat and power of a run over the time it was measured.
fn load_plot(ui: &mut Ui, id: Id, r: &Record, height: f32) {
    let step = r.curve_step as f64;
    // the axis starts with the job itself unless Pulse was closed in between
    let end = r.watched_from + r.watched_s;
    let first = if r.ended == 0.0 || (end - r.ended).abs() < 120.0 { (r.watched_from - r.started).max(0.0) } else { 0.0 };
    let line = |index: usize, convert: &dyn Fn(f32) -> f32| -> Vec<(f64, f64)> { r.curve.iter().enumerate().map(|(i, p)| (first + (i as f64 + 0.5) * step, convert(p[index]) as f64)).collect() };
    let mut lines = vec![Line::new("load", brand::card(0), line(0, &|v| v), "%").decimals(0).area(), Line::new("GPU memory", PURPLE, line(1, &|v| v), "%").decimals(0)];
    if r.temp.get().is_some() {
        let hot = fahrenheit();
        let convert = move |c: f32| if hot { c * 1.8 + 32.0 } else { c };
        lines.push(Line::new("temperature", ORANGE, line(2, &convert), if hot { "°F" } else { "°C" }).decimals(0).own_top(convert(100.0) as f64));
    }
    if r.power.get().is_some() {
        lines.push(Line::new("power", AMBER, line(3, &|v| v), "W").decimals(0).own_top((r.max_power as f64 * 1.15).max(1.0)));
    }
    Plot { height, range: Some((0.0, 100.0)), ..Plot::default() }.show(ui, id, &lines);
}

/// Loss over the steps; a wide span gets a logarithmic axis.
fn loss_plot(ui: &mut Ui, id: Id, runs: &[(&str, Color32, &[(f32, f32)])], height: f32) {
    let points = |curve: &[(f32, f32)]| -> Vec<(f64, f64)> { curve.iter().map(|(x, y)| (*x as f64, *y as f64)).collect() };
    let values = || runs.iter().flat_map(|r| r.2.iter().map(|p| p.1)).filter(|v| v.is_finite());
    let (low, high) = values().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let mut marks = Vec::new();
    if let [(_, _, curve)] = runs {
        if let Some((x, y)) = curve.iter().filter(|p| p.1.is_finite()).min_by(|a, b| a.1.total_cmp(&b.1)) {
            marks.push((*x as f64, GREEN, format!("lowest: {}", short(*y as f64))));
        }
    }
    let lines: Vec<Line> = runs.iter().map(|(name, color, curve)| Line::new(*name, *color, points(curve), "")).collect();
    Plot { across: Across::Count("step"), height, log: low > 0.0 && high > 100.0 * low, marks, ..Plot::default() }.show(ui, id, &lines);
}

fn load_card(ui: &mut Ui, cx: &TabCtx, r: &Record) {
    let since = format!("measured since {}", when::friendly(r.watched_from, cx.snap.t_unix, cx.utc_offset).trim_start_matches("today "));
    section(ui, "GPU DURING THIS RUN", Some(&since));
    let height = fill_height(ui, 210.0, 2000.0).max(100.0);
    load_plot(ui, Id::new("training_load"), r, height);
}

/// "terminal window", or the name of the log file.
fn source_name(source: &str) -> String {
    match source {
        "" => "nothing found yet".to_owned(),
        s if s.contains(['\\', '/']) => format!("from {}", file_name(s)),
        s => format!("from the {s}"),
    }
}

fn progress_card(ui: &mut Ui, services: &'static Services, live: &Live) {
    let (r, p) = (&live.record, &live.progress);
    section(ui, "LOSS AND PROGRESS", Some(&source_name(&live.source)));
    let buttons = |ui: &mut Ui| {
        ui.horizontal_wrapped(|ui| {
            if ghost_button(ui, Some(Icon::Doc), "Choose the log file…", accent()).on_hover_text("Reads epoch, step, loss and time left from this file while the job writes it").clicked() {
                choose_log(ui, services, r);
            }
            if live.chosen_log && ghost_button(ui, Some(Icon::Refresh), "Find it by itself", accent()).clicked() {
                training::choose_log(&services.training, r.id, None);
            }
            if live.source.contains(['\\', '/']) && ghost_button(ui, Some(Icon::Folder), "Open it", accent()).clicked() {
                win::shell_open(&live.source);
            }
        });
    };
    if !p.found() {
        let text = "Pulse looks for epochs, steps and loss in the terminal window of the job and in log files in its folder (.log, .txt, .out, .csv, .jsonl). It found nothing so far. That is normal when another script collects the output, or when the job prints nothing.";
        ui.add(egui::Label::new(RichText::new(text).size(11.0).color(MUTED())).wrap());
        ui.add_space(2.0);
        ui.label(RichText::new("To see it here, let the job also write to a file:").size(11.0).color(TEXT()));
        ui.add(egui::Label::new(RichText::new("python train.py 2>&1 | Tee-Object train.log").size(11.0).monospace().color(accent())).wrap());
        ui.add_space(4.0);
        buttons(ui);
        return;
    }
    let mut items: Vec<(String, &str, Color32, String)> = Vec::new();
    if let Some(loss) = p.loss {
        items.push((short(loss), "loss", if p.loss_broken { RED } else { BLUE }, "The newest training loss in the log.".to_owned()));
    }
    if let Some(best) = p.best_loss {
        items.push((short(best), "lowest loss", GREEN, "The lowest training loss so far.".to_owned()));
    }
    for (name, value) in p.metrics.iter().take(6) {
        items.push((short(*value), name.as_str(), CYAN, format!("Newest value of \"{name}\" in the log.")));
    }
    number_tiles(ui, 96.0, &items);
    let curve = if p.curve.is_empty() { &r.losses } else { &p.curve };
    if curve.len() >= 2 {
        // under the graph: the newest line and the buttons
        let height = (fill_height(ui, 226.0, 2000.0) - 56.0).max(90.0);
        loss_plot(ui, Id::new("training_loss"), &[("loss", BLUE, curve.as_slice())], height);
    }
    if !p.line.is_empty() {
        let (shown, font) = fit_mono(ui.painter(), p.line.trim(), 10.0, 9.0, ui.available_width(), DIM());
        ui.label(RichText::new(shown).font(font).color(DIM())).on_hover_text(format!("The line these numbers come from:\n{}", p.line.trim()));
    }
    buttons(ui);
}

/// Windows' file dialog on a thread of its own; the window goes on updating meanwhile.
fn choose_log(ui: &Ui, services: &'static Services, r: &Record) {
    let owner = win::active_window();
    let (id, folder, ctx) = (r.id, r.folder.clone(), ui.ctx().clone());
    let _ = std::thread::Builder::new().name("file-dialog".to_owned()).spawn(move || {
        let filters = [("Log files", "*.log;*.txt;*.out;*.err;*.csv;*.jsonl;*.json"), ("All files", "*.*")];
        if let Some(path) = win::pick_file(owner, "Log file of this job", &folder, &filters) {
            training::choose_log(&services.training, id, Some(path));
            ctx.request_repaint();
        }
    });
}

// ---- settings: also shown in the settings window ---------------------------------------------

/// Keep awake, and what the PC does when the work is done.
pub fn finish_card(flow: &mut Flow, cx: &TabCtx, state: &mut TabState) {
    flow.card(|ui| {
        section(ui, "WHEN IT FINISHES", None);
        finish(ui, cx, state);
    });
}

/// The content of that card, for the Control tab as well.
pub fn finish(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let Some(services) = engine::get() else { return };
    let now = cx.snap.t_unix;
    let (phase, holding, waiting_for, caps, sleep_after) = match services.awake.lock() {
        Ok(st) => (st.phase, st.holding.clone(), st.waiting_for.clone(), st.caps, st.sleep_after),
        Err(_) => return,
    };
    let TabState { settings: st, actions, .. } = state;
    ui.label(RichText::new("Keep the PC awake").size(12.0).color(TEXT()));
    let awake = [
        ("off", "Never", here!("Windows sleeps when its own power settings say so")),
        ("training", "During a GPU job", "No sleep while a GPU job runs; the screen may still turn off"),
        ("always", "Always", "No sleep as long as Pulse runs"),
    ];
    if let Some(key) = choices(ui, &st.keep_awake, &awake, &[]) {
        st.keep_awake = key.to_owned();
    }
    let on_mains = cx.snap.power.ac_online.unwrap_or(true);
    let after = if on_mains { sleep_after.0 } else { sleep_after.1 };
    let (text, color) = match (holding.is_empty(), after) {
        (false, _) => (format!("Sleep is held off: {holding}"), NV_GREEN),
        (true, Some(0)) => (here!("Windows is set to never sleep by itself.").to_owned(), DIM()),
        (true, Some(s)) => (crate::words::here(format!("Windows sleeps after {} without input.", fmt_duration(s as f64))), DIM()),
        (true, None) => (here!("Windows decides when to sleep.").to_owned(), DIM()),
    };
    ui.add(egui::Label::new(RichText::new(text).size(10.5).color(color)).wrap());
    ui.add_space(5.0);

    if cx.snap.power.battery_present {
        on_battery(ui, cx, st);
        ui.add_space(5.0);
    }

    ui.label(RichText::new("When the last GPU job is over").size(12.0).color(TEXT()));
    let sleep = if caps.modern {
        here!("Turns the screen off; Windows then goes into its low-power standby by itself. Hibernate is the sure choice on this PC.")
    } else {
        "Everything stays in memory and is back in seconds"
    };
    let actions_list = [
        ("none", "Do nothing", ""),
        ("sleep", "Sleep", sleep),
        ("hibernate", "Hibernate", if caps.hibernate { "Saves everything to the disk and switches off completely" } else { if cfg!(windows) { "Hibernation is switched off in Windows (powercfg /hibernate on)" } else { "This PC cannot hibernate: that needs enough swap" } }),
        ("shutdown", "Shut down", "A program with unsaved work can still stop it."),
    ];
    let mut off = Vec::new();
    if !caps.sleep {
        off.push("sleep");
    }
    if !caps.hibernate {
        off.push("hibernate");
    }
    if let Some(key) = choices(ui, &st.after_finish, &actions_list, &off) {
        st.after_finish = key.to_owned();
    }
    if st.after_finish != "none" {
        let name = awake::action_name(&st.after_finish);
        field_row(ui, "Wait first, in case the next one starts", |ui| {
            ui.add(egui::DragValue::new(&mut st.after_finish_wait).range(1..=120).suffix(" min"));
        });
        switch_row(ui, &mut st.after_finish_every, "Every time", "Off: once only, then back to \"Do nothing\"");
        ui.add_space(3.0);
        let (text, color, busy) = plan(phase, name, st.after_finish_wait, &waiting_for, now);
        crate::shell::notice(ui, Icon::Power, color, &text);
        if busy && ghost_button(ui, Some(Icon::Close), "Cancel, stay on", RED).clicked() {
            awake::cancel(&services.awake, st.after_finish_every);
            if !st.after_finish_every {
                st.after_finish = "none".to_owned();
            }
        }
    }
    ui.add_space(4.0);
    if ghost_button(ui, Some(Icon::Phone), "Message on the phone when it ends…", accent()).on_hover_text("Set up in the Alerts tab: ntfy, Telegram or Discord").clicked() {
        actions.open_tab = Some(Tab::Alerts);
    }
}

/// What the jobs do when the charger comes off.
fn on_battery(ui: &mut Ui, cx: &TabCtx, st: &mut UserSettings) {
    ui.label(RichText::new("GPU jobs on battery").size(12.0).color(TEXT()));
    let from = [
        ("0", "Go on", "They run until the battery is empty"),
        ("100", "Pause", "As soon as the charger is off for a few seconds"),
        ("50", "Below 50 %", "They run on battery first, and pause when it is half empty"),
        ("20", "Below 20 %", "They run on battery first, and pause before it is empty"),
    ];
    if let Some(key) = choices(ui, &st.rest_below.to_string(), &from, &[]) {
        st.rest_below = key.parse().unwrap_or(0);
    }
    let resting = batteryrest::resting();
    let (text, color) = match (st.rest_below, resting.first()) {
        (0, _) => ("A job empties the battery within an hour or two, and is lost with it.".to_owned(), DIM()),
        (_, Some(first)) => {
            let names: Vec<&str> = resting.iter().map(|rest| rest.title.as_str()).collect();
            (format!("Paused for {}: {}.", fmt_duration(cx.snap.t_unix - first.since), names.join(", ")), AMBER)
        }
        _ => ("A paused job keeps its memory and goes on where it stopped when the power is back. The program you are working in is left alone.".to_owned(), DIM()),
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(RichText::new(text).size(10.5).color(color));
        if let [only] = &resting[..] {
            go_on_link(ui, &only.title);
        }
    });
    left_out(ui, "These programs pause, too; a click takes one off the list", &mut st.rest_programs);
}

fn go_on_link(ui: &mut Ui, title: &str) {
    if text_link(ui, "Go on now", 11.5, GREEN).on_hover_text("Without the charger; it is not paused again until the power was back").clicked() {
        if let Some(services) = engine::get() {
            batteryrest::go_on(services, title);
        }
    }
}

/// Where the plan stands: text, colour, and whether it is already counting down.
fn plan(phase: Phase, name: &str, wait: u32, waiting_for: &str, now: f64) -> (String, Color32, bool) {
    let minutes = if wait == 1 { "1 minute".to_owned() } else { format!("{wait} minutes") };
    match phase {
        Phase::Off | Phase::Armed => (format!("{name} is planned. It needs a GPU job first: nothing happens before one has run."), BLUE, false),
        Phase::Running if !waiting_for.is_empty() => (format!("{waiting_for} is still at work. {name} {minutes} after it is done."), NV_GREEN, false),
        Phase::Running => (format!("{name} {minutes} after the last GPU job ends."), NV_GREEN, false),
        Phase::Waiting { until } => (format!("All done. {name} in {} unless a new job starts.", clock_left((until - now).max(0.0))), AMBER, true),
        Phase::Countdown { until } => (format!("{name} in {}. Moving the mouse pauses it.", clock_left((until - now).max(0.0))), RED, true),
        Phase::Postponed { until } => (format!("Paused because you are here. Asks again in {}.", clock_left((until - now).max(0.0))), AMBER, true),
        Phase::Acting => ("Going down now.".to_owned(), RED, true),
    }
}

/// What is recorded, and what a kWh costs.
pub fn tracker_card(flow: &mut Flow, state: &mut TabState) {
    let st = &mut state.settings;
    flow.card(|ui| {
        section(ui, "TRACKER", None);
        switch_row(ui, &mut st.train_track, "Record GPU jobs by themselves", "Anything that computes on the GPU for 45 seconds or longer. Games and video players do not count.");
        switch_row(ui, &mut st.train_log_auto, "Look for the log file", "Reads progress from the terminal window or a log file in the folder of the job");
        ui.add_enabled_ui(st.train_track, |ui| {
            field_row(ui, "Counts as a job from", |ui| {
                ui.add(egui::DragValue::new(&mut st.train_min_load).range(5.0..=95.0).speed(0.5).fixed_decimals(0).suffix(" % GPU load"));
            });
        });
        field_row(ui, "Electricity price per kWh", |ui| {
            ui.add(egui::TextEdit::singleline(&mut st.currency).desired_width(38.0).char_limit(5)).on_hover_text("Currency");
            ui.add(egui::DragValue::new(&mut st.energy_price).range(0.0..=1000.0).speed(0.01).max_decimals(3)).on_hover_text("0 = no costs are shown");
        });
        if st.energy_price <= 0.0 {
            ui.label(RichText::new("With a price, every run also shows what the GPU cost.").size(10.0).color(DIM()));
        }
    });
}

// ---- past runs --------------------------------------------------------------------------

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned())
}

/// "2h 05m · 98 % · 3.1 GiB · 53 Wh"
fn short_facts(r: &Record) -> String {
    let mut parts = vec![fmt_duration(r.seconds(r.ended))];
    parts.extend(r.load.get().map(|l| format!("{l:.0} % load")));
    if r.peak_vram > 0 {
        parts.push(fmt_bytes(r.peak_vram));
    }
    if r.energy_wh >= 0.05 {
        parts.push(fmt_energy(r.energy_wh));
    }
    parts.extend(r.cost().map(|c| fmt_money(c, &r.currency)));
    parts.extend(r.best_loss.map(|l| format!("loss {}", short(l))));
    parts.join(" · ")
}

fn run_list(ui: &mut Ui, cx: &TabCtx, services: &'static Services, past: &Past, view: &mut View) {
    let totals = format!("{} runs · {} h · {}", past.count, short((past.hours * 10.0).round() / 10.0), fmt_energy(past.energy));
    section(ui, "PAST RUNS", if past.count > 0 { Some(&totals) } else { None });
    if past.count == 0 {
        let text = "Nothing recorded yet. The first GPU job that ends while Pulse runs appears here, with its length, load, memory, energy and how it ended.";
        ui.add(egui::Label::new(RichText::new(text).size(11.5).color(MUTED())).wrap());
        return;
    }
    let mut export = false;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            export = ghost_button(ui, Some(Icon::Doc), "Save as a table", accent()).on_hover_text("All runs as a CSV file for Excel, in the reports folder").clicked();
            let (text, color) = if view.picking {
                ("Click the run to compare with", ORANGE)
            } else if !view.message.is_empty() {
                (view.message.as_str(), GREEN)
            } else {
                ("Click a run for its details", DIM())
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(text).size(11.0).color(color)).truncate());
            });
        });
    });
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    let open = past.open.as_ref().map(|r| r.id);
    let against = past.against.as_ref().map(|r| r.id);
    let mut clicked = None;
    let mut saved = None;
    // the lock is only held for the rows on screen
    if let Ok(st) = services.training.lock() {
        if export {
            saved = Some(training::csv(&st.past, offset));
        }
        let mut row = |ui: &mut Ui, r: &Record| {
            let mark = match (Some(r.id) == open, Some(r.id) == against) {
                (true, _) => Some((if against.is_some() { "A" } else { "" }, accent())),
                (_, true) => Some(("B", ORANGE)),
                _ => None,
            };
            let response = run_row(ui, r, mark, now, offset);
            zoom::pass(&response);
            if response.clicked() {
                clicked = Some(r.id);
            }
        };
        ui.spacing_mut().item_spacing.y = 4.0;
        if cx.fit || zoom::in_sheet() {
            let height = zoom::list_height(ui, 260.0, 4000.0);
            zoom::rows(ui, "training_runs", ROW_H, st.past.len(), height, 440.0, |ui, range| {
                for r in &st.past[range.start.min(st.past.len())..range.end.min(st.past.len())] {
                    row(ui, r);
                }
            });
        } else {
            let shown = if view.all_rows { st.past.len() } else { FIRST_ROWS };
            for r in st.past.iter().take(shown) {
                row(ui, r);
            }
            if st.past.len() > FIRST_ROWS {
                let text = if view.all_rows { "Show fewer".to_owned() } else { format!("Show all {}", st.past.len()) };
                if ghost_button(ui, Some(Icon::List), &text, accent()).clicked() {
                    view.all_rows = !view.all_rows;
                }
            }
        }
    }
    if let Some(id) = clicked {
        view.message.clear();
        view.delete = None;
        if view.picking {
            view.open = open;
            view.against = Some(id);
            view.picking = false;
        } else {
            view.open = Some(id);
            view.against = None;
        }
    }
    if let Some(text) = saved {
        let path = crate::report::reports_dir().join(format!("gpu-jobs-{}.csv", when::stamp(now, offset)));
        view.message = match std::fs::write(&path, text) {
            Ok(()) => {
                win::shell_open(&crate::report::reports_dir().to_string_lossy());
                format!("Saved as {}", file_name(&path.to_string_lossy()))
            }
            Err(e) => format!("Could not save: {e}"),
        };
    }
}

/// Two lines about one run with its GPU load as a small graph; the letter marks a comparison.
fn run_row(ui: &mut Ui, r: &Record, mark: Option<(&str, Color32)>, now: f64, utc_offset: i64) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let painter = ui.painter();
    let color = outcome_color(r.outcome);
    let near = response.hovered() || response.has_focus();
    painter.rect_filled(rect, 7.0, match mark {
        Some((_, c)) => c.gamma_multiply(0.15),
        None if near => HOVER(),
        None => faint(4),
    });
    if let Some((_, c)) = mark {
        painter.rect_stroke(rect, 7.0, stroke(1.0, c.gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    painter.rect_filled(Rect::from_min_size(rect.min + vec2(4.0, 8.0), vec2(3.0, rect.height() - 16.0)), 1.5, color);
    let mut right = rect.right() - 10.0;
    if let Some((letter, c)) = mark.filter(|m| !m.0.is_empty()) {
        let at = pos2(right - 9.0, rect.center().y);
        painter.circle_filled(at, 9.0, c);
        painter.text(at, Align2::CENTER_CENTER, letter, FontId::proportional(11.0), Color32::WHITE);
        right -= 26.0;
    }
    if rect.width() > 380.0 && r.curve.len() > 2 {
        let graph = Rect::from_min_max(pos2(right - 92.0, rect.top() + 9.0), pos2(right, rect.bottom() - 9.0));
        let load: Vec<f32> = r.curve.iter().map(|p| p[0]).collect();
        sparkline_in(painter, graph, &load, 100.0, brand::card(0), load.len(), false);
        right -= 104.0;
    }
    let left = rect.left() + 15.0;
    let (first, second) = (rect.top() + 14.0, rect.top() + 31.0);
    let when = painter.layout_no_wrap(when::friendly(r.ended, now, utc_offset), FontId::proportional(10.0), DIM());
    let when_w = when.size().x;
    painter.galley(pos2(right - when_w, first - when.size().y / 2.0), when, DIM());
    let (title, font) = fit_text(painter, &r.title, 12.5, 10.5, (right - when_w - 10.0 - left).max(30.0), TEXT());
    painter.text(pos2(left, first), Align2::LEFT_CENTER, title, font, TEXT());
    let state = painter.text(pos2(left, second), Align2::LEFT_CENTER, r.outcome.label(), FontId::proportional(10.5), color);
    let (facts, font) = fit_text(painter, &short_facts(r), 10.5, 9.5, (right - state.right() - 8.0).max(20.0), MUTED());
    painter.text(pos2(state.right() + 8.0, second), Align2::LEFT_CENTER, facts, font, MUTED());
    let name = format!("{} {}", r.title, r.outcome.label());
    named(response, &name).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn details(ui: &mut Ui, cx: &TabCtx, r: &Record, runs: usize, view: &mut View, acts: &mut Vec<Act>) {
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    let from = when::friendly(r.started, now, offset);
    let to = when::friendly(r.ended, now, offset);
    let same_day = from.split_once(' ').map(|p| p.0) == to.split_once(' ').map(|p| p.0);
    let span = format!("{from} to {}", if same_day { to.split_once(' ').map(|p| p.1).unwrap_or(&to) } else { &to });
    section(ui, "RUN DETAILS", Some(&span));
    ui.horizontal(|ui| {
        let pill_w = 96.0;
        let (shown, font) = fit_text(ui.painter(), &r.title, 16.0, 12.0, (ui.available_width() - pill_w).max(60.0), TEXT());
        ui.label(RichText::new(shown).font(font).strong().color(TEXT())).on_hover_text(&r.title);
        status_pill(ui, r.outcome.label(), outcome_color(r.outcome), false);
    });
    let why = match r.exit_code {
        Some(code) if code != 0 => format!("{} ({})", r.outcome.explain(), training::explain_exit(code)),
        _ => r.outcome.explain().to_owned(),
    };
    ui.add(egui::Label::new(RichText::new(why).size(11.0).color(MUTED())).wrap());
    number_tiles(ui, 104.0, &tiles(r, cx.settings, now));

    let has_loss = r.losses.len() >= 2;
    let room = ui.available_width();
    // under the graphs: the list, the note and the buttons
    let facts = run_facts(r);
    let wide = room > 560.0;
    let rows = if wide { facts.len().div_ceil(2) } else { facts.len() };
    let below = rows as f32 * 18.0 + 84.0;
    let height = (fill_height(ui, 168.0 + below, 2000.0) - below).clamp(110.0, 440.0);
    if has_loss && wide {
        let half = (room - 12.0) / 2.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for loss in [false, true] {
                ui.vertical(|ui| {
                    ui.set_width(half);
                    if loss {
                        loss_plot(ui, Id::new(("past_loss", r.id)), &[("loss", BLUE, r.losses.as_slice())], height);
                    } else {
                        load_plot(ui, Id::new(("past_load", r.id)), r, height);
                    }
                });
            }
        });
    } else {
        load_plot(ui, Id::new(("past_load", r.id)), r, height);
        if has_loss {
            loss_plot(ui, Id::new(("past_loss", r.id)), &[("loss", BLUE, r.losses.as_slice())], height);
        }
    }
    ui.add_space(2.0);
    fact_rows(ui, &facts, if wide { 2 } else { 1 }, 74.0);
    ui.add_space(2.0);

    if view.note.0 != r.id {
        view.note = (r.id, r.note.clone());
    }
    let hint = RichText::new("Note, for example what you changed for this run").size(11.0).color(DIM());
    let edit = ui.add(egui::TextEdit::singleline(&mut view.note.1).hint_text(hint).char_limit(300).desired_width(f32::INFINITY));
    if edit.lost_focus() && view.note.1 != r.note {
        acts.push(Act::Note(r.id, view.note.1.clone()));
    }
    ui.horizontal_wrapped(|ui| {
        if runs > 1 {
            let text = if view.picking { "Cancel the comparison" } else { "Compare with another run" };
            if ghost_button(ui, Some(Icon::Gauge), text, ORANGE).clicked() {
                view.picking = !view.picking;
                view.open = Some(r.id);
            }
        }
        if !r.folder.is_empty() && ghost_button(ui, Some(Icon::Folder), "Open its folder", accent()).on_hover_text(&r.folder).clicked() {
            win::shell_open(&r.folder);
        }
        if !r.command.is_empty() && ghost_button(ui, Some(Icon::Doc), "Copy the command", accent()).on_hover_text(&r.command).clicked() {
            ui.ctx().copy_text(r.command.clone());
        }
        let sure = view.delete == Some(r.id);
        if ghost_button(ui, Some(Icon::Trash), if sure { "Really delete it?" } else { "Delete" }, RED).clicked() {
            if sure {
                acts.push(Act::Delete(r.id));
                view.open = None;
                view.delete = None;
            } else {
                view.delete = Some(r.id);
            }
        }
    });
}

/// What is known about a run beyond its tiles.
fn run_facts(r: &Record) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut add = |name: &'static str, value: String| {
        if !value.trim().is_empty() {
            out.push((name, value));
        }
    };
    add("GPU", r.gpu.clone());
    add("Program", file_name(&r.program));
    add("Script", file_name(&r.script));
    add("Started by", r.launcher.clone());
    add("Folder", r.folder.clone());
    if r.rested_s >= 1.0 {
        add("On battery", format!("paused for {}", fmt_duration(r.rested_s)));
    }
    if let Some(power) = r.power.get() {
        add("GPU power", format!("{power:.0} W average, {:.0} W peak", r.max_power));
    }
    if let Some(cpu) = r.cpu.get() {
        add("Processor", format!("{cpu:.0} % average"));
    }
    if let Some(epoch) = r.epoch {
        add("Epochs", match r.epochs {
            Some(n) => format!("{} of {}", short(epoch), short(n)),
            None => short(epoch),
        });
    }
    if let Some(step) = r.step {
        add("Last step", short(step));
    }
    add("Speed", r.rate.clone());
    if let Some(loss) = r.loss {
        let best = r.best_loss.map(|b| format!(", lowest {}", short(b))).unwrap_or_default();
        add("Last loss", format!("{}{best}", short(loss)));
    }
    let metrics: Vec<String> = r.metrics.iter().take(6).map(|(name, value)| format!("{name} {}", short(*value))).collect();
    add("Results", metrics.join(", "));
    out
}

/// Two runs side by side.
fn comparison(ui: &mut Ui, cx: &TabCtx, a: &Record, b: &Record, view: &mut View) {
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    section(ui, "TWO RUNS COMPARED", Some("change from A to B"));
    for (letter, r, color) in [("A", a, accent()), ("B", b, ORANGE)] {
        ui.horizontal(|ui| {
            let (at, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().circle_filled(at.center(), 9.0, color);
            ui.painter().text(at.center(), Align2::CENTER_CENTER, letter, FontId::proportional(11.0), Color32::WHITE);
            let date = format!("{}, {}", when::friendly(r.ended, now, offset), r.outcome.label());
            let date_w = ui.painter().layout_no_wrap(date.clone(), FontId::proportional(10.5), DIM()).size().x;
            let (shown, font) = fit_text(ui.painter(), &r.title, 13.0, 11.0, (ui.available_width() - date_w - 16.0).max(60.0), TEXT());
            ui.label(RichText::new(shown).font(font).color(TEXT())).on_hover_text(&r.title);
            ui.label(RichText::new(date).size(10.5).color(DIM()));
        });
        if !r.note.is_empty() {
            ui.add(egui::Label::new(RichText::new(format!("      {}", r.note)).size(10.5).italics().color(MUTED())).truncate()).on_hover_text(&r.note);
        }
    }
    ui.add_space(2.0);

    let num = |v: Option<f32>| v.map(|v| v as f64);
    let positive = |v: f64| (v > 0.0).then_some(v);
    let rows: [Row; 11] = [
        ("Running time", Some(a.seconds(a.ended)), Some(b.seconds(b.ended)), |v| fmt_duration(v), Some(true)),
        ("Average GPU load", num(a.load.get()), num(b.load.get()), |v| format!("{v:.0} %"), Some(false)),
        ("GPU waiting", num(a.waiting_pct()), num(b.waiting_pct()), |v| format!("{v:.0} %"), Some(true)),
        ("Peak GPU memory", positive(a.peak_vram as f64), positive(b.peak_vram as f64), |v| fmt_bytes(v as u64), None),
        ("Peak memory", positive(a.peak_ram as f64), positive(b.peak_ram as f64), |v| fmt_bytes(v as u64), None),
        ("Average GPU power", num(a.power.get()), num(b.power.get()), |v| format!("{v:.0} W"), None),
        ("GPU energy", positive(a.energy_wh), positive(b.energy_wh), fmt_energy, Some(true)),
        ("Hottest", positive(a.max_temp as f64), positive(b.max_temp as f64), |v| fmt_temp(v as f32, 0), Some(true)),
        ("Average processor", num(a.cpu.get()), num(b.cpu.get()), |v| format!("{v:.0} %"), None),
        ("Lowest loss", a.best_loss, b.best_loss, short, Some(true)),
        ("Last loss", a.loss, b.loss, short, Some(true)),
    ];
    compare_rows(ui, &rows);
    ui.add_space(4.0);
    let height = (fill_height(ui, 200.0, 2000.0) - 40.0).clamp(100.0, 480.0);
    if a.losses.len() >= 2 && b.losses.len() >= 2 {
        loss_plot(ui, Id::new("compare_loss"), &[("loss of A", accent(), a.losses.as_slice()), ("loss of B", ORANGE, b.losses.as_slice())], height);
    } else {
        let points = |r: &Record| -> Vec<(f64, f64)> { r.curve.iter().enumerate().map(|(i, p)| ((i as f64 + 0.5) * r.curve_step as f64, p[0] as f64)).collect() };
        let lines = [Line::new("GPU load of A", accent(), points(a), "%").decimals(0), Line::new("GPU load of B", ORANGE, points(b), "%").decimals(0)];
        Plot { height, range: Some((0.0, 100.0)), ..Plot::default() }.show(ui, Id::new("compare_load"), &lines);
    }
    if ghost_button(ui, Some(Icon::Close), "Back to one run", accent()).clicked() {
        view.against = None;
    }
}

/// A line of a comparison: name, A, B, how to write it, and whether less is better (None = neither).
pub(crate) type Row = (&'static str, Option<f64>, Option<f64>, fn(f64) -> String, Option<bool>);

/// Two things side by side, with the change from the first to the second.
pub(crate) fn compare_rows(ui: &mut Ui, rows: &[Row]) {
    let width = ui.available_width();
    let at = [0.0, 0.40, 0.62, 0.84].map(|share| share * width);
    let mut line = 0;
    for &(name, va, vb, write, less) in rows {
        if va.is_none() && vb.is_none() {
            continue;
        }
        let (rect, _) = ui.allocate_exact_size(vec2(width, 17.0), Sense::hover());
        let painter = ui.painter();
        if line % 2 == 0 {
            painter.rect_filled(rect, 4.0, faint(4));
        }
        line += 1;
        let text = |v: Option<f64>| v.map(write).unwrap_or_else(dash);
        let y = rect.center().y;
        painter.text(pos2(rect.left() + 6.0, y), Align2::LEFT_CENTER, name, FontId::proportional(11.0), MUTED());
        painter.text(pos2(rect.left() + at[1], y), Align2::LEFT_CENTER, text(va), FontId::monospace(11.0), TEXT());
        painter.text(pos2(rect.left() + at[2], y), Align2::LEFT_CENTER, text(vb), FontId::monospace(11.0), TEXT());
        // percent of a temperature say nothing
        let degrees = write(0.0).contains('\u{b0}');
        let warmer = |a: f64, b: f64| format!("{:+.0}\u{b0}", (b - a) * if fahrenheit() { 1.8 } else { 1.0 });
        let changed = change(va, vb, less).map(|(text, color)| match (va, vb) {
            (Some(a), Some(b)) if degrees && text != "same" => (warmer(a, b), color),
            _ => (text, color),
        });
        if let Some((change, color)) = changed {
            painter.text(pos2(rect.left() + at[3], y), Align2::LEFT_CENTER, change, FontId::monospace(11.0), color);
        }
    }
}

/// "+12 %" and its colour; `less` = whether a smaller value is the better one.
fn change(a: Option<f64>, b: Option<f64>, less: Option<bool>) -> Option<(String, Color32)> {
    let (a, b) = (a.filter(|v| v.is_finite() && *v != 0.0)?, b.filter(|v| v.is_finite())?);
    let pct = (b - a) / a.abs() * 100.0;
    if pct.abs() < 0.5 {
        return Some(("same".to_owned(), DIM()));
    }
    let color = match less {
        Some(less) => {
            if (pct < 0.0) == less {
                GREEN
            } else {
                RED
            }
        }
        None => MUTED(),
    };
    let text = if pct > 999.0 { format!("{:.0}x", b / a) } else { format!("{pct:+.0} %") };
    Some((text, color))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_says_whether_it_is_better() {
        assert_eq!(change(Some(100.0), Some(80.0), Some(true)), Some(("-20 %".to_owned(), GREEN)));
        assert_eq!(change(Some(100.0), Some(80.0), Some(false)), Some(("-20 %".to_owned(), RED)));
        assert_eq!(change(Some(100.0), Some(100.2), Some(true)).unwrap().0, "same");
        assert_eq!(change(Some(1.0), Some(20.0), None).unwrap().0, "20x");
        assert_eq!(change(None, Some(20.0), None), None);
        assert_eq!(change(Some(0.0), Some(20.0), None), None);
    }
}
