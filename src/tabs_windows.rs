//! Windows health tab: what is broken in Windows and in the programs on it, what it means, and what puts
//! it right, each with one click. What is found comes from `winhealth`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Ui};

use crate::alerts::Level;
use crate::chart::{self, Readout};
use crate::dashboard::panel;
use crate::engine;
use crate::icons::{self, Icon};
use crate::shell::notice;
use crate::sources::helper::Job;
use crate::sources::mend::{self, Outcome, Tool};
use crate::sources::win;
use crate::sources::wincheck::Dead;
use crate::tabs::{self, TabCtx, TabState};
use crate::tabs_alerts::level_color;
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::when;
use crate::widgets::*;
use crate::winhealth::{self, Area, Event, Finding, Kind, Report, Step, Way};
use crate::{tabs_leaks, zoom};

const BETWEEN: f32 = 10.0;
const ROW_H: f32 = 40.0;
const GAP: f32 = 4.0;
/// Rows of the list where the page scrolls, before "Show all".
const FIRST_ROWS: usize = 9;
/// How long the page says how the last change went.
const SAID_S: f64 = 40.0;

pub struct View {
    /// Only the findings of this area.
    area: Option<Area>,
    /// The open finding by its title: the list is made anew with every look.
    open: Option<String>,
    all_rows: bool,
    /// The checks that found nothing wrong are listed, too.
    good: bool,
    ticked: Vec<Tool>,
    /// A restore point is made before anything else.
    point: bool,
    job: Job,
    /// How the last change went, and when it was over.
    said: Option<(bool, String, f64)>,
    /// The copy of the entries that were taken out last.
    copy: Option<PathBuf>,
    /// Something of Windows was opened from here, and the user may have changed what was found.
    acted: bool,
    focused: bool,
    /// The report the user has had before him.
    seen: f64,
}

impl Default for View {
    fn default() -> Self {
        View {
            area: None,
            open: None,
            all_rows: false,
            good: false,
            ticked: vec![Tool::Files, Tool::Drive],
            point: true,
            job: Job::default(),
            said: None,
            copy: None,
            acted: false,
            focused: true,
            seen: 0.0,
        }
    }
}

impl View {
    fn follow(&mut self, ctx: &egui::Context, report: Option<&Report>, utc_offset: i64) {
        if self.job.running().is_none() {
            if let Some((worked, words)) = self.job.said() {
                self.job.forget();
                self.said = Some((worked, words, ctx.input(|i| i.time)));
            }
        }
        let Some(report) = report else { return };
        if self.seen != report.read_at {
            self.seen = report.read_at;
            if engine::get().is_some_and(|services| services.persist) {
                winhealth::seen(report);
            }
        }
        let focused = ctx.input(|i| i.focused);
        if focused && !std::mem::replace(&mut self.focused, focused) && std::mem::take(&mut self.acted) {
            winhealth::look(ctx, utc_offset, |_| {});
        }
        self.focused = focused;
        let shown = self.shown(report);
        if !shown.iter().any(|finding| self.open.as_ref() == Some(&finding.title)) {
            self.open = shown.first().map(|finding| finding.title.clone());
        }
    }

    fn shown<'a>(&self, report: &'a Report) -> Vec<&'a Finding> {
        let shows = |finding: &&Finding| match self.area {
            Some(area) => finding.area == area,
            None => self.good || finding.level != Level::Good,
        };
        report.findings.iter().filter(shows).collect()
    }

    fn act(&mut self, ctx: &egui::Context, step: &Step, utc_offset: i64) {
        self.said = None;
        match &step.way {
            Way::TakeOut(entries) => self.take_out(ctx, entries, utc_offset),
            Way::Fetch(package) => winhealth::fetch(ctx, &self.job, package, utc_offset),
            Way::Update(name) => winhealth::update(ctx, &self.job, name, utc_offset),
            Way::Mend(tool) => self.mend(ctx, vec![*tool], utc_offset),
            Way::Leaks => tabs_leaks::ask(ctx),
            _ if winhealth::dry_run() => {}
            Way::Open(place) => {
                win::shell_open(place);
                self.acted = true;
            }
            Way::Show(file) => win::show_in_folder(Path::new(file)),
            Way::Search(words) => win::search_web(words),
        }
    }

    fn take_out(&mut self, ctx: &egui::Context, entries: &[Dead], utc_offset: i64) {
        self.copy = None;
        match winhealth::take_out(ctx, &self.job, entries, utc_offset) {
            Ok(file) => self.copy = Some(file),
            Err(why) => self.said = Some((false, why, ctx.input(|i| i.time))),
        }
    }

    fn mend(&mut self, ctx: &egui::Context, mut tools: Vec<Tool>, utc_offset: i64) {
        let can = winhealth::report().is_some_and(|report| report.restore != Some(false));
        // the check of the drive changes nothing that a restore point could bring back
        if self.point && can && tools.iter().any(|tool| *tool != Tool::Drive) {
            tools.insert(0, Tool::Point);
        }
        winhealth::mending().forget();
        winhealth::mend(ctx, &tools, utc_offset);
    }
}

pub fn windows_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let before = state.settings.windows_on;
    let mut view = std::mem::take(&mut state.windows);
    winhealth::keep_fresh(ui.ctx(), cx.utc_offset);
    let report = winhealth::report();
    view.follow(ui.ctx(), report.as_deref(), cx.utc_offset);
    card(ui, |ui| hero(ui, cx, report.as_deref(), &mut view));
    ui.add_space(BETWEEN);
    match report.as_deref() {
        None => {
            card(ui, |ui| {
                ui.set_min_height(if cx.fit { ui.available_height() - 20.0 } else { 220.0 });
                nothing_to_show(ui, Icon::Shield, "Looking at Windows", "Its log, its lists of programs, the DLLs that the programs need, and its protection. This takes a few seconds.");
            });
        }
        Some(report) if cx.fit => in_view(ui, cx, state, report, &mut view),
        Some(report) => {
            let columns = tabs::columns(cx, ui.available_width()).min(2);
            let mut flow = Flow::with_fit(ui, columns, None, 43);
            flow.card_pinned(false, |ui| {
                section_icon(ui, Icon::List, FOUND, Some(&found_note(report)));
                list(ui, cx, report, &mut view, columns == 1);
            });
            if columns > 1 {
                flow.card_pinned(true, |ui| {
                    section_icon(ui, Icon::Info, MEANS, None);
                    details(ui, cx, report, &mut view);
                });
            }
            flow.card_pinned(true, |ui| {
                section_icon(ui, Icon::Gear, REPAIR, Some(REPAIR_NOTE));
                repair(ui, cx, state, report, &mut view);
            });
            flow.card_pinned(false, |ui| {
                section_icon(ui, Icon::Chart, MONTH, None);
                month(ui, cx, report, &mut view, 150.0);
            });
        }
    }
    state.windows = view;
    if state.settings.windows_on != before {
        state.actions.settings_changed = true;
    }
}

const FOUND: &str = "WHAT WAS FOUND";
const MEANS: &str = "WHAT IT MEANS AND WHAT HELPS";
const REPAIR: &str = "REPAIR";
const MONTH: &str = "THE LAST 30 DAYS";
const REPAIR_NOTE: &str = "with the tools of Windows";

fn found_note(report: &Report) -> String {
    format!("{} programs looked at", report.programs)
}

/// Everything at once, without scrolling the page.
fn in_view(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, report: &Report, view: &mut View) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let column = |from: f32, to: f32| {
        let left = area.left() + (area.width() * from).floor() + if from > 0.0 { BETWEEN / 2.0 } else { 0.0 };
        let right = area.left() + (area.width() * to).floor() - if to < 1.0 { BETWEEN / 2.0 } else { 0.0 };
        Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()))
    };
    let halves = |rect: Rect, share: f32| {
        let (top, below) = rect.split_top_bottom_at_fraction(share);
        (top.with_max_y(top.max.y - BETWEEN / 2.0), below.with_min_y(below.min.y + BETWEEN / 2.0))
    };
    let (found_at, (means_at, month_at), repair_at) = if area.width() >= 1100.0 {
        (column(0.0, 0.36), halves(column(0.36, 0.7), 0.62), column(0.7, 1.0))
    } else {
        // on a small screen the graph is where there is most room for it: below the list
        let (list, month) = halves(column(0.0, 0.46), 0.7);
        let (means, repair) = halves(column(0.46, 1.0), 0.5);
        (list, (means, month), repair)
    };
    panel(ui, found_at, FOUND, Some(&found_note(report)), |ui| list(ui, cx, report, view, false));
    panel(ui, month_at, MONTH, None, |ui| {
        let height = ui.available_height();
        month(ui, cx, report, view, height);
    });
    panel(ui, means_at, MEANS, None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "windows_details", height, |ui| details(ui, cx, report, view));
    });
    panel(ui, repair_at, REPAIR, Some(REPAIR_NOTE), |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "windows_repair", height, |ui| repair(ui, cx, state, report, view));
    });
}

// ---- the band at the top ------------------------------------------------------------------

/// How many findings of an area are more than good news.
fn open_ones(report: &Report, area: Option<Area>) -> usize {
    report.findings.iter().filter(|finding| finding.level != Level::Good && area.is_none_or(|area| area == finding.area)).count()
}

fn hero(ui: &mut Ui, cx: &TabCtx, report: Option<&Report>, view: &mut View) {
    let reading = winhealth::reading();
    let trouble = report.map_or(0, |report| report.trouble(None));
    let (color, verdict) = match report.map(|report| report.worst(None)) {
        None => (accent(), "looking"),
        Some(Level::Bad) => (RED, "needs a repair"),
        Some(Level::Warn) => (AMBER, "worth a look"),
        Some(_) => (GREEN, "healthy"),
    };
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let all = report.map_or(1, |report| report.findings.len().max(1));
            let share = tabs::anim(ui, egui::Id::new("windows_health"), if report.is_some() { 1.0 - trouble as f32 / all as f32 } else { 0.03 });
            let value = if report.is_some() { trouble.to_string() } else { "…".to_owned() };
            progress_ring(ui, 84.0, share.max(0.03), color, &value, if trouble > 0 || report.is_none() { "to look at" } else { "all fine" });
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 100.0;
            let wide = ui.available_width() > 880.0 && report.is_some();
            let text_w = if wide { ui.available_width() - 4.0 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Windows health").size(18.0).strong().color(TEXT()));
                        status_pill(ui, verdict, color, reading);
                    });
                    ui.add(egui::Label::new(RichText::new(sentence(report)).size(11.5).color(MUTED())).wrap());
                });
                if let Some(report) = report.filter(|_| wide) {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for area in Area::ALL {
                        let color = match report.worst(Some(area)) {
                            Level::Info => BLUE,
                            level => level_color(level),
                        };
                        number_tile(ui, TILE, &open_ones(report, Some(area)).to_string(), caption(area), color).on_hover_text(about(area));
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let Some(report) = report else { return };
                for area in std::iter::once(None).chain(Area::ALL.map(Some)) {
                    let name = format!("{} {}", area.map_or("All", Area::short), open_ones(report, area));
                    let response = pill_button(ui, area.map(icon_of), &name, view.area == area, accent());
                    let response = if let Some(area) = area { response.on_hover_text(about(area)) } else { response };
                    if response.clicked() {
                        view.area = area;
                        view.all_rows = false;
                        view.open = None;
                    }
                }
                let again = ghost_button(ui, Some(Icon::Refresh), if reading { "Looking …" } else { "Look again" }, accent());
                if again.on_hover_text(format!("Looked {}. Nothing is changed by looking.", when::ago(report.read_at, cx.snap.t_unix))).clicked() {
                    winhealth::look(ui.ctx(), cx.utc_offset, |_| {});
                }
            });
        });
    });
}

/// The words below a number.
fn caption(area: Area) -> &'static str {
    match area {
        Area::Programs => "program errors",
        Area::Libraries => "DLLs, system files",
        Area::Registry => "in the registry",
        Area::Safety => "about safety",
    }
}

fn icon_of(area: Area) -> Icon {
    match area {
        Area::Programs => Icon::Windows,
        Area::Libraries => Icon::Doc,
        Area::Registry => Icon::Database,
        Area::Safety => Icon::Shield,
    }
}

fn about(area: Area) -> &'static str {
    match area {
        Area::Programs => "Programs that crashed or stopped answering, services that do not start, and full memory, in the last 30 days.",
        Area::Libraries => "DLLs that programs need and do not find, the packages of Microsoft that bring them, and Windows' own files.",
        Area::Registry => "Entries that point to programs which are gone, and settings that keep you out of a part of Windows.",
        Area::Safety => "Virus scanner, firewall, updates, Secure Boot, encryption, the hosts file, and what starts uninvited.",
    }
}

fn sentence(report: Option<&Report>) -> String {
    let Some(report) = report else {
        return "Pulse goes through Windows' log, its lists of programs, the DLLs that the programs need, and its protection.".to_owned();
    };
    if let Some(error) = &report.error {
        return format!("Windows' event log could not be read, so the errors of programs are missing here: {error}");
    }
    match report.findings.iter().find(|finding| finding.is_trouble()) {
        Some(first) => format!("First of all: {}. {}", first.title, first.what),
        None => "No program crashed lately, every DLL was found, and the protection of Windows is on.".to_owned(),
    }
}

// ---- the list -----------------------------------------------------------------------------

/// `unfold`: in a narrow window the open finding explains itself right below its line.
fn list(ui: &mut Ui, cx: &TabCtx, report: &Report, view: &mut View, unfold: bool) {
    let shown = view.shown(report);
    let fine = if view.area.is_none() { report.findings.iter().filter(|finding| finding.level == Level::Good).count() } else { 0 };
    let total = shown.len() + usize::from(fine > 0);
    if total == 0 {
        nothing_to_show(ui, Icon::Check, "Nothing", "No check of this kind has found anything.");
        return;
    }
    let mut chosen = None;
    let mut fold = false;
    let open = view.open.clone();
    let good = view.good;
    let mut row = |ui: &mut Ui, at: usize| match shown.get(at) {
        Some(finding) => {
            let response = finding_row(ui, finding, open.as_ref() == Some(&finding.title), cx);
            zoom::pass(&response);
            if response.clicked() {
                chosen = Some(finding.title.clone());
            }
        }
        None => {
            let response = fine_row(ui, fine, good);
            zoom::pass(&response);
            fold |= response.clicked();
        }
    };
    ui.spacing_mut().item_spacing.y = GAP;
    if cx.fit || zoom::in_sheet() {
        let all = total as f32 * (ROW_H + GAP);
        let height = zoom::list_height(ui, all.min(170.0), all.max(170.0));
        zoom::rows(ui, ("windows_rows", view.area.map(Area::short)), ROW_H, total, height, 440.0, |ui, range| range.for_each(|at| row(ui, at)));
    } else {
        let most = if view.all_rows { usize::MAX } else { FIRST_ROWS };
        for at in 0..total.min(most) {
            row(ui, at);
            if unfold && shown.get(at).is_some_and(|finding| open.as_ref() == Some(&finding.title)) {
                ui.indent("open_finding", |ui| {
                    ui.add_space(4.0);
                    explanation(ui, cx, shown[at], view);
                    ui.add_space(8.0);
                });
            }
        }
        if total > FIRST_ROWS {
            let words = if view.all_rows { "Show fewer".to_owned() } else { format!("Show all {total}") };
            if ghost_button(ui, Some(Icon::List), &words, accent()).clicked() {
                view.all_rows = !view.all_rows;
            }
        }
    }
    if chosen.is_some() {
        view.open = chosen;
    }
    view.good ^= fold;
}

fn row_back(ui: &Ui, rect: Rect, response: &egui::Response, selected: bool, color: Color32) {
    let painter = ui.painter();
    let near = response.hovered() || response.has_focus();
    painter.rect_filled(rect, 7.0, if selected { accent().gamma_multiply(0.14) } else if near { HOVER() } else { faint(4) });
    if selected {
        painter.rect_stroke(rect, 7.0, stroke(1.0, accent().gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    painter.rect_filled(Rect::from_min_size(rect.min + vec2(5.0, 8.0), vec2(3.0, rect.height() - 16.0)), 1.5, color);
}

fn finding_row(ui: &mut Ui, finding: &Finding, selected: bool, cx: &TabCtx) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let color = level_color(finding.level);
    row_back(ui, rect, &response, selected, color);
    let painter = ui.painter();
    let (left, mut right) = (rect.left() + 16.0, rect.right() - 10.0);
    let (first, second) = (rect.top() + 13.0, rect.top() + 28.5);
    let full = right;
    if let Some(t) = finding.t {
        let when = painter.layout_no_wrap(when::ago(t, cx.snap.t_unix), FontId::proportional(10.0), DIM());
        right -= when.size().x;
        painter.galley(pos2(right, first - when.size().y / 2.0), when, DIM());
        right -= 10.0;
    }
    let (title, font) = fit_text(painter, &finding.title, 12.5, 10.5, (right - left).max(30.0), TEXT());
    painter.text(pos2(left, first), Align2::LEFT_CENTER, title, font, TEXT());
    let (words, font) = fit_text(painter, &format!("{}: {}", finding.area.label(), finding.what), 10.5, 9.5, full - left, MUTED());
    painter.text(pos2(left, second), Align2::LEFT_CENTER, words, font, MUTED());
    named(response, &finding.title).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The last line: how many checks found nothing. A click lists them.
fn fine_row(ui: &mut Ui, fine: usize, unfolded: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    row_back(ui, rect, &response, false, GREEN);
    let painter = ui.painter();
    icons::draw(painter, Rect::from_center_size(pos2(rect.left() + 23.0, rect.center().y), vec2(13.0, 13.0)), Icon::Check, GREEN);
    let words = match (fine, unfolded) {
        (1, false) => "1 check found nothing wrong".to_owned(),
        (n, false) => format!("{n} checks found nothing wrong"),
        (_, true) => "Show only what is worth a look".to_owned(),
    };
    painter.text(pos2(rect.left() + 38.0, rect.center().y), Align2::LEFT_CENTER, &words, FontId::proportional(12.0), TEXT());
    named(response, &words).on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ---- one finding --------------------------------------------------------------------------

fn details(ui: &mut Ui, cx: &TabCtx, report: &Report, view: &mut View) {
    ui.spacing_mut().item_spacing.y = 6.0;
    let Some(finding) = view.open.as_ref().and_then(|title| report.findings.iter().find(|finding| finding.title == *title)) else {
        said(ui, view);
        nothing_to_show(ui, Icon::Check, "Nothing to explain", "Everything Pulse looked at is in order.");
        return;
    };
    ui.add(egui::Label::new(RichText::new(&finding.title).size(15.0).strong().color(TEXT())).wrap());
    explanation(ui, cx, finding, view);
}

fn explanation(ui: &mut Ui, cx: &TabCtx, finding: &Finding, view: &mut View) {
    ui.spacing_mut().item_spacing.y = 6.0;
    let color = level_color(finding.level);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        status_pill(ui, finding.area.label(), color, false);
        if let Some(t) = finding.t {
            ui.label(RichText::new(when::friendly(t, cx.snap.t_unix, cx.utc_offset)).size(10.5).color(MUTED()));
        }
    });
    ui.add(egui::Label::new(RichText::new(&finding.what).size(11.5).color(TEXT())).wrap());
    if !finding.advice.is_empty() {
        notice(ui, Icon::Bolt, if finding.level == Level::Bad { RED } else { accent() }, &finding.advice);
    }
    for (name, value) in &finding.facts {
        fact(ui, name, value);
    }
    ui.add_space(2.0);
    let busy = view.job.running().or_else(|| winhealth::mending().running()).is_some();
    let mut pressed = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (at, step) in finding.steps.iter().enumerate() {
            let (icon, tip, changes) = look_of(&step.way);
            let response = if changes && (at == 0 || busy) { action_button(ui, Some(icon), &step.words, accent(), !busy) } else { ghost_button(ui, Some(icon), &step.words, accent()) };
            if response.on_hover_text(tip).clicked() && !(changes && busy) {
                pressed = Some(step.clone());
            }
        }
    });
    if let Some(step) = pressed {
        view.act(ui.ctx(), &step, cx.utc_offset);
    }
    said(ui, view);
}

/// A name and its value; a long one goes on in the next line instead of being cut.
fn fact(ui: &mut Ui, name: &str, value: &str) {
    const NAME: f32 = 84.0;
    let width = ui.available_width();
    let galley = ui.painter().layout(value.to_owned(), FontId::proportional(11.0), TEXT(), (width - NAME).max(60.0));
    let (rect, response) = ui.allocate_exact_size(vec2(width, galley.size().y.max(15.0)), Sense::click());
    ui.painter().text(rect.min, Align2::LEFT_TOP, name, FontId::proportional(10.5), DIM());
    ui.painter().galley(pos2(rect.left() + NAME, rect.top()), galley, TEXT());
    zoom::pass(&response);
    if response.on_hover_text("A click copies it").clicked() {
        ui.ctx().copy_text(value.to_owned());
    }
}

/// The sign of a button, what it does, and whether it changes something on this PC.
fn look_of(way: &Way) -> (Icon, String, bool) {
    match way {
        Way::Open(place) if place.starts_with("https:") => (Icon::Globe, place.clone(), false),
        Way::Open(place) if place.starts_with("windowsdefender:") => (Icon::Shield, "Opens Windows Security at the right place".to_owned(), false),
        Way::Open(_) => (Icon::Gear, "Opens the right place in Windows".to_owned(), false),
        Way::Show(file) => (Icon::Folder, file.clone(), false),
        Way::Fetch(package) => (Icon::Tray, format!("Microsoft's own package {package}, with the installer that Windows brings"), true),
        Way::Update(name) => (Icon::Refresh, format!("Asks Microsoft's list of programs for a newer version of {name} and installs it"), true),
        Way::TakeOut(_) => (Icon::Trash, "Only this entry. A copy is kept that brings it back.".to_owned(), true),
        Way::Mend(tool) => (Icon::Check, about_tool(*tool).to_owned(), true),
        Way::Search(words) => (Icon::Search, words.clone(), false),
        Way::Leaks => (Icon::Search, "Opens the leak finder of Pulse".to_owned(), false),
    }
}

/// How the last change goes, or went.
fn said(ui: &mut Ui, view: &mut View) {
    if let Some(what) = view.job.running() {
        ui.label(RichText::new(what).size(11.0).color(MUTED()));
        progress_bar(ui, "windows_change", 0.0, accent(), true);
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        return;
    }
    let now = ui.input(|i| i.time);
    let Some((worked, words, at)) = &view.said else { return };
    if now - at > SAID_S {
        view.said = None;
        return;
    }
    ui.ctx().request_repaint_after(Duration::from_secs_f64((SAID_S - (now - at)).max(0.1)));
    notice(ui, if *worked { Icon::Check } else { Icon::Warn }, if *worked { GREEN } else { RED }, words);
    let Some(copy) = view.copy.clone().filter(|_| *worked) else { return };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let real = !winhealth::dry_run();
        // a task is brought back by hand in the Task Scheduler
        if copy.extension().is_some_and(|kind| kind == "reg") && ghost_button(ui, Some(Icon::Back), "Put it back", accent()).on_hover_text("Windows asks, then the copy goes back into the registry").clicked() && real {
            win::shell_open(&copy.display().to_string());
            view.acted = true;
        }
        if ghost_button(ui, Some(Icon::Folder), "Show the copy", accent()).on_hover_text(copy.display().to_string()).clicked() && real {
            win::show_in_folder(&copy);
        }
    });
}

// ---- the month ----------------------------------------------------------------------------

fn color_of(kind: Kind) -> Color32 {
    match kind {
        Kind::Crash => RED,
        Kind::Hang => AMBER,
        Kind::Memory => PURPLE,
        Kind::Service => BLUE,
        Kind::Update => TEAL,
    }
}

/// One bar for every day, in the colours of what went wrong.
fn month(ui: &mut Ui, cx: &TabCtx, report: &Report, view: &mut View, height: f32) {
    const DAYS: usize = winhealth::DAYS as usize;
    const KEY_H: f32 = 18.0;
    const AXIS_H: f32 = 16.0;
    let today = when::day_number(cx.snap.t_unix, cx.utc_offset);
    let first = today - DAYS as i64 + 1;
    let mut days: Vec<Vec<&Event>> = vec![Vec::new(); DAYS];
    for event in &report.events {
        if let Some(day) = usize::try_from(when::day_number(event.t, cx.utc_offset) - first).ok().and_then(|at| days.get_mut(at)) {
            day.push(event);
        }
    }
    let kinds: Vec<Kind> = Kind::ALL.into_iter().filter(|kind| days.iter().flatten().any(|event| event.kind == *kind)).collect();
    if kinds.is_empty() {
        nothing_to_show(ui, Icon::Check, "A quiet month", "No program crashed, no service failed, and the memory was never full.");
        return;
    }
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), (height - 2.0).max(90.0)), Sense::click());
    zoom::pass(&response);
    let painter = ui.painter_at(area);
    // the key to the colours, as far as it fits
    let mut x = area.left();
    for kind in &kinds {
        let count = days.iter().flatten().filter(|event| event.kind == *kind).count();
        let galley = painter.layout_no_wrap(format!("{} {count}", kind.label()), FontId::proportional(10.0), MUTED());
        if x + galley.size().x + 12.0 > area.right() {
            break;
        }
        painter.circle_filled(pos2(x + 4.0, area.top() + KEY_H / 2.0 - 2.0), 3.0, color_of(*kind));
        let width = galley.size().x;
        painter.galley(pos2(x + 11.0, area.top() + KEY_H / 2.0 - 2.0 - galley.size().y / 2.0), galley, MUTED());
        x += width + 24.0;
    }
    let plot = Rect::from_min_max(area.min + vec2(0.0, KEY_H), area.max - vec2(0.0, AXIS_H));
    painter.rect_filled(plot, 6.0, chart_bg());
    let most = days.iter().map(Vec::len).max().unwrap_or(0).max(3) as f32;
    let step = plot.width() / DAYS as f32;
    let hovered = zoom::pointer(ui).filter(|at| plot.contains(*at)).map(|at| (((at.x - plot.left()) / step) as usize).min(DAYS - 1));
    for (n, events) in days.iter().enumerate() {
        let left = plot.left() + n as f32 * step;
        let column = Rect::from_min_max(pos2(left, plot.top()), pos2(left + step, plot.bottom()));
        if hovered == Some(n) {
            painter.rect_filled(column, 3.0, faint(10));
        }
        let mut bottom = plot.bottom() - 3.0;
        let unit = (plot.height() - 12.0) / most;
        for kind in &kinds {
            let count = events.iter().filter(|event| event.kind == *kind).count();
            if count > 0 {
                let top = bottom - unit * count as f32;
                painter.rect_filled(Rect::from_min_max(pos2(left + step * 0.16, top + 0.5), pos2(left + step * 0.84, bottom - 0.5)), 2.0, color_of(*kind));
                bottom = top;
            }
        }
        // a date below every fifth day, and always below today
        if (DAYS - 1 - n) % 5 == 0 {
            let t = cx.snap.t_unix - (DAYS - 1 - n) as f64 * 86_400.0;
            let words = if n == DAYS - 1 { "today".to_owned() } else { when::day(t, cx.utc_offset) };
            let galley = painter.layout_no_wrap(words, FontId::proportional(9.5), DIM());
            let at = (column.center().x - galley.size().x / 2.0).clamp(area.left(), area.right() - galley.size().x);
            painter.galley(pos2(at, plot.bottom() + 3.0), galley, DIM());
        }
    }
    let Some(day) = hovered else { return };
    let t = cx.snap.t_unix - (DAYS - 1 - day) as f64 * 86_400.0;
    let mut rows = vec![Readout::plain(format!("{} {}", when::weekday(t, cx.utc_offset), when::day(t, cx.utc_offset)), TEXT())];
    // the same thing several times is one line
    let mut sums: Vec<(&Event, usize)> = Vec::new();
    for event in &days[day] {
        match sums.iter_mut().find(|(one, _)| one.kind == event.kind && one.who == event.who) {
            Some((_, count)) => *count += 1,
            None => sums.push((event, 1)),
        }
    }
    sums.sort_by(|a, b| b.1.cmp(&a.1));
    const MOST: usize = 8;
    for (event, count) in sums.iter().take(MOST) {
        let who = if event.who.is_empty() { "Windows" } else { &event.who };
        let times = if *count > 1 { format!(", {count} times") } else { String::new() };
        let words = match event.kind {
            Kind::Memory => format!("The memory was full{times}"),
            Kind::Update => format!("{who} failed{times}"),
            kind => format!("{who}: {}{times}", kind.label()),
        };
        rows.push(Readout { text: words.chars().take(70).collect(), color: MUTED(), dot: Some(color_of(event.kind)) });
    }
    if sums.len() > MOST {
        rows.push(Readout::plain(format!("and {} more", sums.len() - MOST), DIM()));
    }
    if sums.is_empty() {
        rows.push(Readout::plain("Nothing went wrong".to_owned(), MUTED()));
    }
    chart::readout(ui, ui.id().with("windows_month"), plot, plot.left() + (day as f32 + 0.5) * step, &rows);
    // a click opens what happened most on that day
    let about = |event: &Event| {
        report.findings.iter().find(|finding| match event.kind {
            Kind::Memory => finding.title.starts_with("Windows ran out of memory"),
            Kind::Update => finding.title.starts_with("Parts of Windows"),
            _ => finding.area == Area::Programs && finding.title.contains(event.who.as_str()),
        })
    };
    let meant = sums.iter().find_map(|(event, _)| about(event));
    if let Some(finding) = meant {
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            view.area = None;
            view.open = Some(finding.title.clone());
        }
    }
}

// ---- the repairs --------------------------------------------------------------------------

fn name_of(tool: Tool) -> &'static str {
    match tool {
        Tool::Point => "Restore point",
        Tool::Files => "Windows' own files",
        Tool::Drive => "File system of the Windows drive",
        Tool::Updates => "Windows Update",
        Tool::Network => "Network settings",
    }
}

fn about_tool(tool: Tool) -> &'static str {
    match tool {
        Tool::Point => "Something to go back to when a change does no good.",
        Tool::Files => "Compares every file with a good copy and replaces the damaged ones. 5 to 20 minutes.",
        Tool::Drive => "Looks for errors in the lists of files and folders. A few minutes.",
        Tool::Updates => "Starts with an empty store, for updates that fail again and again. The list of past updates is emptied, too.",
        Tool::Network => "As after the installation of Windows, for a PC that does not get online. Fixed addresses are lost, and it needs a restart.",
    }
}

fn repair(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, report: &Report, view: &mut View) {
    ui.spacing_mut().item_spacing.y = 6.0;
    let running = winhealth::mending().running();
    // one that an earlier Pulse began goes on without it
    let progress = winhealth::progress();
    let busy = running.is_some() || progress.is_some();
    let runs = winhealth::runs();
    let mut row = |ui: &mut Ui, tool: Tool| {
        let last = runs.iter().rev().find(|run| run.tool == tool);
        let now = progress.as_ref().filter(|progress| progress.tool == tool).map(|progress| progress.share);
        let mut on = view.ticked.contains(&tool);
        if tool_row(ui, tool, &mut on, busy, now, last, cx.snap.t_unix) {
            view.ticked.retain(|one| *one != tool);
            if on {
                view.ticked.push(tool);
            }
        }
    };
    for tool in Tool::ALL.into_iter().filter(|tool| *tool != Tool::Point) {
        row(ui, tool);
    }
    if busy {
        let words = progress.as_ref().map_or_else(|| running.unwrap_or_default(), |progress| progress.words.clone());
        let share = progress.as_ref().and_then(|progress| progress.share);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&words).size(11.0).color(TEXT()));
            if let Some(share) = share {
                ui.label(RichText::new(format!("{:.0} %", share * 100.0)).size(11.0).monospace().color(accent()));
            }
        });
        progress_bar(ui, "windows_repair", share.unwrap_or(0.0), accent(), true);
        if progress.is_some() && ghost_button(ui, Some(Icon::Close), "Stop", accent()).on_hover_text("What is repaired so far stays repaired").clicked() {
            mend::stop();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    } else {
        let can = report.restore != Some(false);
        ui.add_enabled_ui(can, |ui| {
            let mut on = view.point && can;
            let about = if can { "Something to go back to. Windows makes one a day at most." } else { "Restore points are switched off in Windows. The way to switch them on is among what was found about safety." };
            if switch_row(ui, &mut on, "Make a restore point first", about) && can {
                view.point = on;
            }
        });
        let start = action_button(ui, Some(Icon::Check), "Check and repair", accent(), !view.ticked.is_empty());
        if start.on_hover_text("Windows asks once. You can go on working meanwhile, and stop at any time.").clicked() && !view.ticked.is_empty() {
            let tools = view.ticked.clone();
            view.mend(ui.ctx(), tools, cx.utc_offset);
        }
        if let Some((worked, words)) = winhealth::mending().said() {
            notice(ui, if worked { Icon::Check } else { Icon::Warn }, if worked { GREEN } else { AMBER }, &words);
        }
    }
    let dead = report.dead();
    if !dead.is_empty() && mend::can_take_out() {
        head(ui, "DEAD ENTRIES");
        let words = match dead.len() {
            1 => "One entry points to a program that is gone.".to_owned(),
            n => format!("{n} entries point to programs that are gone."),
        };
        small(ui, &format!("{words} A copy is kept, and a double click on it brings them back."));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if view.job.running().is_none() && sure_button(ui, Icon::Trash, &format!("Take out all {}", dead.len()), "Click again to take them out") {
                view.said = None;
                view.take_out(ui.ctx(), &dead, cx.utc_offset);
            }
            copies_button(ui);
        });
    }
    head(ui, "MORE TOOLS OF WINDOWS");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        const TOOLS: [(Icon, &str, &str, &str); 6] = [
            (Icon::Ram, "Memory test", "mdsched.exe", "Tests the memory modules at the next start. Worth it when many different programs crash."),
            (Icon::Back, "Restore points", "rstrui.exe", "Puts Windows back to an earlier day. Your files stay."),
            (Icon::Shield, "Windows Security", "windowsdefender:", "Virus scanner, firewall and the protection of the core"),
            (Icon::Windows, "Installed apps", "ms-settings:appsfeatures", "Repair or remove a program"),
            (Icon::Gear, "Services", "services.msc", "The programs that work in the background"),
            (Icon::List, "Event log", "eventvwr.msc", "Everything Windows has written down"),
        ];
        for (icon, name, place, tip) in TOOLS {
            if ghost_button(ui, Some(icon), name, accent()).on_hover_text(tip).clicked() && !winhealth::dry_run() {
                win::shell_open(place);
                view.acted = true;
            }
        }
        let tip = "Windows forgets the internet addresses it has looked up and asks for them anew. Helps when single pages do not open.";
        if ghost_button(ui, Some(Icon::Globe), "Forget addresses", accent()).on_hover_text(tip).clicked() && !winhealth::dry_run() {
            let words = mend::forget_names().map(|()| "Windows asks for every internet address anew.".to_owned());
            let time = ui.input(|i| i.time);
            view.copy = None;
            view.said = Some(match words {
                Ok(words) => (true, words, time),
                Err(why) => (false, why, time),
            });
        }
    });
    switch_row(ui, &mut state.settings.windows_on, "Look once a day", "And tell me when something serious is new.");
}

fn copies_button(ui: &mut Ui) {
    let folder = winhealth::copies();
    if folder.is_dir() && ghost_button(ui, Some(Icon::Folder), "Show the copies", accent()).on_hover_text(folder.display().to_string()).clicked() && !winhealth::dry_run() {
        win::shell_open(&folder.display().to_string());
    }
}

fn head(ui: &mut Ui, words: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(words).size(9.5).color(accent()));
}

/// One tool with a box to tick; `now` holds how far it is while it runs. True when it was ticked or unticked.
fn tool_row(ui: &mut Ui, tool: Tool, on: &mut bool, busy: bool, now: Option<Option<f32>>, last: Option<&winhealth::Run>, time: f64) -> bool {
    const BOX: f32 = 16.0;
    const PAD: egui::Vec2 = vec2(9.0, 7.0);
    let width = ui.available_width();
    let room = (width - PAD.x * 2.0 - BOX - 10.0).max(60.0);
    let painter = ui.painter().clone();
    let title = painter.layout(name_of(tool).to_owned(), FontId::proportional(12.5), TEXT(), room);
    let about = painter.layout(about_tool(tool).to_owned(), FontId::proportional(10.5), MUTED(), room);
    let (color, words) = match last {
        Some(run) => {
            let color = match run.outcome {
                Outcome::Clean | Outcome::Done => GREEN,
                Outcome::AfterRestart | Outcome::Off | Outcome::Stopped => BLUE,
                Outcome::Remains | Outcome::Failed => AMBER,
            };
            (color, format!("{}: {}", when::ago(run.t, time), winhealth::words(tool, run.outcome)))
        }
        None => (DIM(), String::new()),
    };
    let result = (!words.is_empty()).then(|| painter.layout(words, FontId::proportional(10.5), color, room));
    let result_h = result.as_ref().map_or(0.0, |galley| galley.size().y + 2.0);
    let height = title.size().y + 1.0 + about.size().y + result_h + PAD.y * 2.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), if busy { Sense::hover() } else { Sense::click() });
    let near = !busy && (response.hovered() || response.has_focus());
    painter.rect_filled(rect, 7.0, if near { HOVER() } else { faint(4) });
    if let Some(share) = now {
        // the row fills up while its tool runs
        let done = rect.with_max_x(rect.left() + rect.width() * share.unwrap_or(1.0).clamp(0.0, 1.0));
        painter.rect_filled(done, 7.0, accent().gamma_multiply(0.12));
        painter.rect_stroke(rect, 7.0, stroke(1.0, accent().gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    let tick = Rect::from_min_size(rect.min + vec2(PAD.x, PAD.y), vec2(BOX, BOX));
    let ink = if busy && now.is_none() { MUTED() } else { accent() };
    if *on {
        painter.rect_filled(tick, 4.0, ink);
        let mark = [vec2(-3.6, 0.2), vec2(-1.0, 2.9), vec2(3.8, -2.8)].map(|part| tick.center() + part);
        painter.add(egui::Shape::line(mark.to_vec(), stroke(1.8, Color32::BLACK)));
    } else {
        painter.rect_stroke(tick, 4.0, stroke(1.2, if near { accent() } else { MUTED() }), egui::StrokeKind::Inside);
    }
    let (left, mut top) = (tick.right() + 10.0, rect.top() + PAD.y);
    let title_h = title.size().y;
    painter.galley(pos2(left, top), title, TEXT());
    top += title_h + 1.0;
    let about_h = about.size().y;
    painter.galley(pos2(left, top), about, MUTED());
    top += about_h + 2.0;
    if let Some(galley) = result {
        painter.galley(pos2(left, top), galley, color);
    }
    zoom::pass(&response);
    let clicked = response.clicked();
    if clicked {
        *on = !*on;
    }
    let state = *on;
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, !busy, state, name_of(tool)));
    if !busy {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}
