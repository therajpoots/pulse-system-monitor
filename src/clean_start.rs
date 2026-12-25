//! The Clean tab before and during a scan: what Pulse looks for, one tile per kind. While it looks,
//! the tiles light up one after the other with what was found.

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Ui};

use crate::cleaner::{self, Category, Kind, Risk};
use crate::icons::{self, Icon};
use crate::tabs::{flow_salted, TabCtx, TabState};
use crate::tabs_clean::{by_itself, drives, kind_color, risk_tag, tools};
use crate::theme::*;
use crate::widgets::*;

/// What a tile shows: the hub of the cleaner as it was at the beginning of the frame.
pub struct Now<'a> {
    pub hub: &'a cleaner::Hub,
    pub found: &'a std::collections::HashMap<Kind, Category>,
    pub ticked: &'a std::collections::HashMap<Kind, bool>,
    /// The kind that is being counted, by its name; None = nothing is going on.
    pub looking: Option<&'a str>,
}

/// The page: the tiles, the drives, cleaning on a schedule and the tools of the system.
pub fn page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, now: &Now) {
    const GAP: f32 = 12.0;
    let room = ui.available_rect_before_wrap();
    if cx.fit && cx.settings.overview_columns == 0 && room.width() >= 1250.0 {
        let side = ((room.width() - 2.0 * GAP) / 3.0).floor();
        flow_in(ui, "kinds", room.with_max_x(room.right() - side - GAP), 1, |flow| flow.card(|ui| kinds(ui, now)));
        flow_in(ui, "beside", room.with_min_x(room.right() - side), 1, |flow| {
            flow.card(|ui| drives(ui, cx));
            flow.card(|ui| by_itself(ui, cx, state));
            flow.card(tools);
        });
        ui.allocate_rect(room, Sense::hover());
        return;
    }
    let mut flow = flow_salted(ui, cx, 8);
    flow.card(|ui| kinds(ui, now));
    flow.card(|ui| drives(ui, cx));
    flow.card(|ui| by_itself(ui, cx, state));
    flow.card(tools);
}

fn icon_of(kind: Kind) -> Icon {
    match kind {
        Kind::Temp => Icon::Clock,
        Kind::Browser => Icon::Globe,
        Kind::Apps => Icon::Grid,
        Kind::Shader => Icon::Chip,
        Kind::Dumps => Icon::Warn,
        Kind::Windows => Icon::Windows,
        Kind::RecycleBin => Icon::Trash,
        Kind::Installers => Icon::Tray,
        Kind::Duplicates => Icon::Doc,
    }
}

fn kinds(ui: &mut Ui, now: &Now) {
    const GAP: f32 = 9.0;
    let note = if now.looking.is_some() { "only counting, nothing is removed" } else { "only what you tick can go" };
    section_icon(ui, Icon::Clean, "WHAT PULSE LOOKS FOR", Some(note));
    let width = ui.available_width();
    let columns = match width {
        w if w >= 840.0 => 3,
        w if w >= 430.0 => 2,
        _ => 1,
    };
    let rows = Kind::ALL.len().div_ceil(columns);
    let between = GAP * (rows as f32 - 1.0);
    // high enough for the longest text, and for the numbers that come below it
    let text_w = (width - GAP * (columns as f32 - 1.0)) / columns as f32 - 24.0;
    let text_h = |kind: Kind| ui.painter().layout(kind.describe().to_owned(), FontId::proportional(10.5), MUTED(), text_w).size().y;
    let least = Kind::ALL.into_iter().map(text_h).fold(0.0, f32::max) + 84.0;
    let natural = rows as f32 * least + between;
    let high = ((fill_height(ui, natural, natural * 2.0) - between) / rows as f32).max(least).floor();
    let (area, _) = ui.allocate_exact_size(vec2(width, high * rows as f32 + between), Sense::hover());
    let mut rest = Kind::ALL.into_iter();
    for row in 0..rows {
        // a last row that is not full spreads over the width
        let count = Kind::ALL.len() / rows + (row < Kind::ALL.len() % rows) as usize;
        let wide = (width - GAP * (count as f32 - 1.0)) / count as f32;
        for (column, kind) in rest.by_ref().take(count).enumerate() {
            let corner = area.min + vec2(column as f32 * (wide + GAP), row as f32 * (high + GAP));
            // a tile with room to spare has larger letters
            tile(ui, Rect::from_min_size(corner, vec2(wide, high)), kind, now, wide >= 250.0 && high >= least + 36.0);
        }
    }
}

fn tile(ui: &mut Ui, rect: Rect, kind: Kind, now: &Now, roomy: bool) {
    let color = kind_color(kind);
    let chosen_by_file = kind.risk() == Risk::Review;
    let ticked = !chosen_by_file && now.ticked.get(&kind).copied().unwrap_or(false);
    let free = now.looking.is_none() && !chosen_by_file;
    let response = ui.interact(rect, ui.id().with(("kind", kind.key())), if free { Sense::click() } else { Sense::hover() });
    let response = named(response, kind.label());
    let found = now.found.get(&kind);
    let looking = found.is_none() && now.looking.is_some_and(|phase| phase.contains(kind.label()));
    let lit = ui.ctx().animate_bool_with_time(response.id.with("lit"), found.is_some(), 0.45);
    let near = ui.ctx().animate_bool_with_time(response.id.with("near"), free && response.hovered(), 0.1);

    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 10.0, faint(4));
    painter.rect_filled(rect, 10.0, color.gamma_multiply(0.09 * lit + 0.07 * near));
    let edge = lerp_color(CARD_BORDER(), color, (0.75 * lit).max(near));
    painter.rect_stroke(rect, 10.0, stroke(1.0, edge), egui::StrokeKind::Inside);
    if looking {
        // a light that runs along the lower edge while this kind is counted
        let time = ui.input(|i| i.time) as f32;
        let at = rect.left() + rect.width() * (time * 0.55).fract();
        for part in 0..10 {
            let x = at - part as f32 * 7.0;
            let glow = Rect::from_center_size(pos2(x, rect.bottom() - 2.0), vec2(8.0, 3.0));
            painter.rect_filled(glow.intersect(rect.shrink2(vec2(8.0, 0.0))), 1.5, color.gamma_multiply(1.0 - part as f32 / 10.0));
        }
        anim_tick(ui.ctx());
    }

    let (badge, title_size, text_size) = if roomy { (38.0, 14.5, 11.5) } else { (30.0, 13.0, 10.5) };
    let badge = Rect::from_min_size(rect.min + vec2(11.0, 11.0), vec2(badge, badge));
    painter.rect_filled(badge, 8.0, color.gamma_multiply(0.17));
    icons::draw(&painter, badge.shrink(badge.width() * 0.25), icon_of(kind), color);
    let left = badge.right() + 10.0;
    let right = rect.right() - if chosen_by_file { 12.0 } else { 36.0 };
    let (title, font) = fit_text(&painter, kind.label(), title_size, 10.5, right - left, TEXT());
    painter.text(pos2(left, badge.center().y - 7.0), Align2::LEFT_CENTER, title, font, TEXT());
    let (risk, risk_color) = risk_tag(kind.risk());
    painter.text(pos2(left, badge.center().y + 9.0), Align2::LEFT_CENTER, risk, FontId::proportional(text_size - 0.5), risk_color);
    if !chosen_by_file {
        check_box(&painter, Rect::from_center_size(pos2(rect.right() - 20.0, badge.center().y - 6.0), vec2(16.0, 16.0)), ticked, free);
    }

    // what it is, and at the bottom what was found
    const FOOT: f32 = 27.0;
    let top = badge.bottom() + 8.0;
    let small = FontId::proportional(text_size);
    let lines = ((rect.bottom() - 6.0 - FOOT - top) / ui.fonts(|f| f.row_height(&small))).floor();
    if lines >= 1.0 {
        let mut job = egui::text::LayoutJob::simple(kind.describe().to_owned(), small, MUTED(), rect.width() - 24.0);
        job.wrap.max_rows = lines as usize;
        painter.galley(pos2(rect.left() + 12.0, top), painter.layout_job(job), MUTED());
    }
    let floor = pos2(rect.left() + 12.0, rect.bottom() - 17.0);
    if let Some(found) = found {
        let ink = TEXT().gamma_multiply(lit);
        painter.text(floor, Align2::LEFT_CENTER, fmt_bytes(found.bytes), FontId::monospace(16.0), ink);
        let what = if kind == Kind::RecycleBin { "items" } else { "files" };
        let count = format!("{} {what}", group_thousands(found.files as u64));
        painter.text(pos2(rect.right() - 12.0, floor.y), Align2::RIGHT_CENTER, count, FontId::proportional(10.5), MUTED().gamma_multiply(lit));
    } else {
        let (words, ink) = if looking { ("counting…", color) } else { ("not counted yet", DIM()) };
        painter.text(floor, Align2::LEFT_CENTER, words, FontId::proportional(text_size), ink);
    }

    if free {
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if ticked { "Goes when you clean. Click to keep it." } else { "Stays. Click to let it go when you clean." });
        if response.clicked() {
            if let Ok(mut hub) = now.hub.lock() {
                hub.on.insert(kind, !ticked);
            }
        }
    } else if chosen_by_file {
        response.on_hover_text("After the scan you see every file and tick the ones that may go.");
    }
}

fn check_box(painter: &egui::Painter, place: Rect, on: bool, free: bool) {
    let color = if free { accent() } else { accent().gamma_multiply(0.55) };
    if on {
        painter.rect_filled(place, 4.0, color);
        let at = |x: f32, y: f32| place.min + vec2(x, y) * place.width();
        painter.add(egui::Shape::line(vec![at(0.25, 0.52), at(0.43, 0.7), at(0.76, 0.32)], stroke(1.9, Color32::BLACK)));
    } else {
        painter.rect_stroke(place, 4.0, stroke(1.3, DIM()), egui::StrokeKind::Inside);
    }
}
