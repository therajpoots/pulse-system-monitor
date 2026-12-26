//! The page that offers a new version, the pill in the title that opens it, and its card in the
//! settings.

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Ui};

use crate::icons::{self, Icon};
use crate::settings::UserSettings;
use crate::shell::{notice, Popup};
use crate::sources::{package, win};
use crate::theme::*;
use crate::update::{self, Line, Release, Stage};
use crate::widgets::*;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub struct Panel {
    popup: Popup,
    /// The version that was offered since the start: it comes up by itself only once.
    offered: Option<String>,
    /// The same for the notification while no window is open.
    announced: Option<String>,
}

/// A new version the user has not said no to.
pub fn wanted(set: &UserSettings) -> Option<Release> {
    update::newer().filter(|release| set.update_skip != release.version)
}

impl Panel {
    pub fn open(&mut self, ctx: &egui::Context) {
        self.popup.open(ctx);
    }

    /// Offers a new version once by itself. `unseen`: no window is open, so a notification has to do.
    /// Returns its words.
    pub fn offer(&mut self, ctx: &egui::Context, set: &UserSettings, unseen: bool) -> Option<(String, String)> {
        let version = wanted(set)?.version;
        let slot = if unseen { &mut self.announced } else { &mut self.offered };
        if slot.replace(version.clone()).as_ref() == Some(&version) {
            return None;
        }
        if unseen {
            let text = if update::by_itself() { "Click to see what is new. One more click installs it." } else { "Click to see what is new and where to get it." };
            return Some((format!("Pulse {version} is here"), text.to_owned()));
        }
        self.popup.open(ctx);
        None
    }

    pub fn show(&mut self, ctx: &egui::Context, set: &mut UserSettings) {
        if !self.popup.is_open() {
            return;
        }
        let Some(release) = update::newer() else {
            self.popup.close();
            return;
        };
        let stage = update::stage();
        let busy = matches!(stage, Stage::Loading(_) | Stage::InPlace);
        let mut over = false;
        self.popup.show(ctx, "new_version", vec2(540.0, 470.0), busy, |ui| over = page(ui, set, &release, &stage));
        if over {
            self.popup.close();
        }
    }
}

/// Returns true when it can be closed.
fn page(ui: &mut Ui, set: &mut UserSettings, release: &Release, stage: &Stage) -> bool {
    let mut over = false;
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.add_space(4.0);
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    let tile = Rect::from_min_size(head.min, vec2(50.0, 50.0));
    let painter = ui.painter();
    let breath = if animations() { (ui.input(|i| i.time) * 1.8).sin() as f32 * 0.5 + 0.5 } else { 0.5 };
    painter.rect_filled(tile.expand(2.0 + 2.0 * breath), 15.0, accent().gamma_multiply(0.10 + 0.08 * breath));
    painter.rect_filled(tile, 13.0, accent().gamma_multiply(0.22));
    icons::draw(painter, tile.shrink(11.0), Icon::Pulse, accent());
    anim_tick(ui.ctx());
    let left = tile.right() + 14.0;
    let (title, font) = fit_text(painter, &format!("Pulse {} is here", release.version), 19.0, 13.0, head.right() - left, TEXT());
    painter.text(pos2(left, head.top() + 15.0), Align2::LEFT_CENTER, title, font, TEXT());
    let mut facts = vec![format!("you have {VERSION}")];
    if release.size > 0 {
        facts.push(format!("{:.1} MB", release.size as f64 / 1e6));
    }
    if !release.day.is_empty() {
        facts.push(format!("released {}", release.day));
    }
    let (facts, font) = fit_text(painter, &facts.join("  ·  "), 11.0, 9.0, head.right() - left, MUTED());
    painter.text(pos2(left, head.top() + 37.0), Align2::LEFT_CENTER, facts, font, MUTED());

    ui.add_space(4.0);
    section_icon(ui, Icon::Doc, "WHAT IS NEW", None);
    // buttons and the lines around them
    let line = if update::by_itself() { None } else { update::package_line() };
    let foot_h = if matches!(stage, Stage::Failed(_)) { 74.0 } else { 58.0 } + if line.is_some() { 31.0 } else { 0.0 };
    let height = (ui.available_height() - foot_h - 6.0).max(60.0);
    egui::ScrollArea::vertical().id_salt("release_notes").auto_shrink([false, false]).max_height(height).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        let lines = update::lines(&release.notes);
        if lines.is_empty() {
            ui.label(RichText::new("The release has no notes.").size(11.5).color(DIM()));
        }
        for (rank, words) in lines {
            note(ui, rank, &words);
        }
    });

    let foot = Rect::from_min_max(pos2(ui.max_rect().left(), ui.max_rect().bottom() - foot_h), ui.max_rect().max);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(foot));
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 7.0;
    match stage {
        Stage::Loading(share) => {
            let loaded = release.size as f64 / 1e6 * *share as f64;
            ui.label(RichText::new(format!("Loading, {loaded:.1} of {:.1} MB", release.size as f64 / 1e6)).size(11.5).color(TEXT()));
            progress_bar(ui, "update", *share, accent(), true);
            small(ui, "Then the file is checked, and Pulse closes and opens again by itself.");
        }
        Stage::InPlace => {
            ui.label(RichText::new("The new version is in place. Pulse opens again\u{2026}").size(11.5).color(TEXT()));
            progress_bar(ui, "update", 1.0, accent(), true);
        }
        _ => {
            let failed = if let Stage::Failed(why) = stage { Some(why) } else { None };
            if let Some(why) = failed {
                let (text, font) = fit_text(ui.painter(), why, 11.0, 8.5, ui.available_width(), AMBER);
                ui.label(RichText::new(text).font(font).color(AMBER)).on_hover_text(why);
            }
            if let Some(line) = &line {
                let (place, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().rect_filled(place, 5.0, faint(6));
                let (shown, font) = fit_text_in(ui.painter(), line, egui::FontFamily::Monospace, 10.0, 8.5, place.width() - 16.0, TEXT());
                ui.painter().text(place.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, shown, font, TEXT());
                response.on_hover_text(line);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                if let Some(line) = &line {
                    if action_button(ui, Some(Icon::Doc), "Copy the command", accent(), true).clicked() {
                        ui.ctx().copy_text(line.clone());
                    }
                    if ghost_button(ui, Some(Icon::Globe), "On GitHub", accent()).on_hover_text(&release.page).clicked() {
                        win::shell_open(&release.page);
                    }
                } else if !update::by_itself() {
                    if action_button(ui, Some(Icon::Globe), "Get it from GitHub", accent(), true).clicked() {
                        win::shell_open(&release.page);
                        over = true;
                    }
                } else if action_button(ui, Some(Icon::Refresh), if failed.is_some() { "Try again" } else { "Update now" }, accent(), true).clicked() {
                    update::install(ui.ctx());
                }
                if ghost_button(ui, None, "Later", MUTED()).on_hover_text("Asks again at the next start; the pill in the title stays").clicked() {
                    over = true;
                }
                if ghost_button(ui, None, "Skip this version", MUTED()).clicked() {
                    set.update_skip = release.version.clone();
                    over = true;
                }
                if update::by_itself() && ghost_button(ui, Some(Icon::Globe), "On GitHub", accent()).on_hover_text(&release.page).clicked() {
                    win::shell_open(&release.page);
                }
            });
            if failed.is_none() {
                small(ui, if update::by_itself() {
                    "Your settings and your history stay as they are. The file comes from GitHub and is checked before it is used."
                } else if line.is_some() {
                    "Pulse was installed as a package of the system. This command in a terminal brings the new version; then start Pulse again."
                } else {
                    "Pulse may not change its own file here: it was installed as a package, or the folder is protected. Install the new version the same way."
                });
            }
        }
    }
    over
}

fn note(ui: &mut Ui, rank: Line, words: &str) {
    let (size, color, indent) = match rank {
        Line::Title => (12.5, TEXT(), 0.0),
        Line::Point => (11.5, TEXT(), 14.0),
        Line::Text => (11.5, MUTED(), 0.0),
    };
    let width = ui.available_width() - 10.0;
    let galley = ui.painter().layout(words.to_owned(), FontId::proportional(size), color, width - indent);
    let space = if rank == Line::Title { 5.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y + space), Sense::hover());
    if rank == Line::Point {
        ui.painter().circle_filled(pos2(rect.left() + 5.0, rect.top() + 7.5), 2.2, accent());
    }
    ui.painter().galley(pos2(rect.left() + indent, rect.top() + space), galley, color);
}

/// The pill in the title row; returns its width.
pub fn title_pill(ui: &Ui, at: egui::Pos2, release: &Release) -> (f32, bool) {
    let galley = ui.painter().layout_no_wrap(format!("Update to {}", release.version), FontId::proportional(10.0), Color32::BLACK);
    let rect = Rect::from_min_size(at, vec2(galley.size().x + 30.0, 18.0));
    let response = named(ui.interact(rect, ui.id().with("update pill"), Sense::click()), "Update");
    let color = if response.hovered() { lerp_color(accent(), Color32::WHITE, 0.2) } else { accent() };
    ui.painter().rect_filled(rect, 6.0, color);
    icons::draw(ui.painter(), Rect::from_min_size(pos2(rect.left() + 7.0, rect.center().y - 6.0), vec2(12.0, 12.0)), Icon::Refresh, Color32::BLACK);
    ui.painter().galley(pos2(rect.left() + 23.0, rect.center().y - galley.size().y / 2.0), galley, Color32::BLACK);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("See what is new and install it with one click");
    (rect.width(), response.clicked())
}

/// The card in the settings. Returns true when the page with the new version is wanted.
pub fn card(ui: &mut Ui, set: &mut UserSettings) -> bool {
    let mut open = false;
    let stage = update::stage();
    section_icon(ui, Icon::Refresh, "VERSION", Some(&format!("Pulse {VERSION}")));
    if package::from_store() {
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(26.0);
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            status_pill(ui, "From the Microsoft Store", GREEN, false);
            if ghost_button(ui, Some(Icon::Globe), "Open its page", accent()).clicked() {
                win::shell_open(&package::store_page());
            }
        });
        small(ui, "The Store brings new versions by itself.");
        return false;
    }
    let newer = update::newer();
    let (words, color, alive) = match (&stage, &newer) {
        (Stage::Looking, _) => ("Asking GitHub".to_owned(), BLUE, true),
        (Stage::Loading(share), _) => (format!("Loading, {:.0} %", share * 100.0), BLUE, true),
        (Stage::Failed(_), None) => ("No answer".to_owned(), AMBER, false),
        (_, Some(release)) => (format!("{} is here", release.version), GREEN, true),
        _ if update::has_looked() => ("This is the newest version".to_owned(), GREEN, false),
        _ => ("Not looked yet".to_owned(), MUTED(), false),
    };
    ui.horizontal_wrapped(|ui| {
        ui.set_row_height(26.0);
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        status_pill(ui, &words, color, alive);
        if newer.is_some() {
            if action_button(ui, Some(Icon::Refresh), "See what is new\u{2026}", accent(), true).clicked() {
                set.update_skip.clear();
                open = true;
            }
        } else if ghost_button(ui, Some(Icon::Refresh), "Look now", accent()).clicked() {
            update::look(ui.ctx(), true);
        }
    });
    if let (Stage::Failed(why), None) = (&stage, &newer) {
        notice(ui, Icon::Warn, AMBER, why);
    }
    switch_row(ui, &mut set.update_check, "Look for new versions", "Asks GitHub once a day for the newest release. Nothing about you or this PC is sent, and nothing is installed without your click.");
    open
}
