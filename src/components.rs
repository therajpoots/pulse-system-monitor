//! 2D component cards: vector icons with the live stats embedded.

use egui::{emath::TSTransform, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Ui, Vec2};

use crate::brand;
use crate::tabs::{battery_flow, drive_art, gpu_load, gpu_temp, gpu_vram, mains, short_gpu_name, TabCtx};
use crate::theme::*;
use crate::tile_art::{self, Art, Picture, Words};
use crate::widgets::*;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

struct Card<'a> {
    title: String,
    value: String,
    lines: Vec<String>,
    color: Color32,
    frac: Option<f32>,
    icon: Box<dyn Fn(&egui::Painter, Rect, f64) + 'a>,
    /// Second value (network up) drawn under the first, each with a painted down / up arrow.
    pair: Option<(String, Color32)>,
    /// What comes up behind the words under the pointer. Its colour is that of the card.
    picture: Picture,
}

/// The drawings are laid out for a square of this size.
const DRAWING: f32 = 58.0;

/// A drawing at the size of its place: made in full size, then shrunk as a whole, so nothing
/// of it sticks out into the text beside it.
fn draw_shrunk(p: &egui::Painter, place: Rect, drawing: &dyn Fn(&egui::Painter, Rect, f64), t: f64) {
    let scale = place.width() / DRAWING;
    if scale >= 0.99 {
        drawing(p, place, t);
        return;
    }
    let corner = place.min.to_vec2();
    let shrink = TSTransform::from_translation(corner) * TSTransform::from_scaling(scale) * TSTransform::from_translation(-corner);
    let first = p.add(Shape::Noop);
    let clip = shrink.inverse().mul_rect(p.clip_rect());
    drawing(&p.with_clip_rect(clip), Rect::from_min_size(place.min, Vec2::splat(DRAWING)), t);
    p.ctx().graphics_mut(|layers| {
        let shapes = layers.entry(p.layer_id());
        let end = shapes.next_idx();
        shapes.transform_range(first, end, shrink);
    });
}

fn draw_card(ui: &Ui, rect: Rect, card: &Card) {
    let response = ui.interact(rect, ui.id().with(("component", &card.title)), Sense::hover());
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if !dark() {
        p.rect_filled(rect.translate(vec2(0.0, 2.0)), 9.0, palette().shadow);
    }
    p.rect_filled(rect, 9.0, CARD());
    let h = rect.height();
    // layout follows the height: icon shrinks, lines are dropped before they would collide with the bar
    let bar_h = if h >= 52.0 { 4.0 } else { 0.0 };
    let icon = (h - 14.0 - bar_h - 4.0).clamp(22.0, 58.0).min((h - 10.0).max(16.0));
    let icon_rect = Rect::from_min_size(pos2(rect.left() + 8.0, rect.top() + 6.0), vec2(icon, icon));
    let text_left = icon_rect.right() + 8.0;
    let picture = &card.picture;
    let ground = lerp_color(CARD().to_opaque(), picture.color, tile_art::TINT);
    p.rect_filled(rect, 9.0, picture.color.gamma_multiply(tile_art::TINT));
    let show = tile_art::follow(ui, response.id, response.contains_pointer(), picture);
    picture.draw(&p, rect, ground, Words::From(text_left - rect.left()), show);
    p.rect_stroke(rect, 9.0, stroke(1.0, lerp_color(CARD_BORDER(), picture.color, 0.35)), egui::StrokeKind::Inside);
    dot_grid(&p, rect);
    let t = ui.input(|i| i.time);
    // the large picture takes the place of the small one
    draw_shrunk(&tile_art::pale(&p, show), icon_rect, &card.icon, t);
    let clip = p.with_clip_rect(Rect::from_min_max(pos2(text_left, rect.top()), pos2(rect.right() - 4.0, rect.bottom() - bar_h - 4.0)).intersect(p.clip_rect()));
    let compact = h < 70.0;
    let value_size = if h < 44.0 { 13.5 } else if compact { 15.0 } else { 17.0 };
    let max_w = (rect.right() - 6.0 - text_left).max(20.0);
    let write = |at: Pos2, text: String, font: FontId, color: Color32| tile_art::words(&clip, at, Align2::LEFT_CENTER, text, font, color, ground, show);
    let title_ink = tile_art::title_ink(picture.color, show);
    let (title, title_font) = fit_text(&clip, &card.title, 9.5, 8.0, max_w, title_ink);
    // what has no room on the card, or not all of it
    let mut missing: Vec<&str> = Vec::new();
    if title != card.title {
        missing.push(&card.title);
    }
    write(pos2(text_left, rect.top() + 10.0), title, title_font, title_ink);
    let value_y = if h < 44.0 { (h * 0.5 + 6.0).min(h - 9.0) } else if compact { 26.0 } else { 29.0 };
    let mut first_line = rect.top() + if compact { 42.0 } else { 47.0 };
    match &card.pair {
        Some((up, up_color)) if h >= 44.0 => {
            // two values with painted arrows: down (card colour) over up
            let arrow = |center: Pos2, up: bool, color: Color32| {
                let (w, hh) = (3.5, 3.5);
                let pts = if up {
                    vec![pos2(center.x, center.y - hh), pos2(center.x + w, center.y + hh), pos2(center.x - w, center.y + hh)]
                } else {
                    vec![pos2(center.x - w, center.y - hh), pos2(center.x + w, center.y - hh), pos2(center.x, center.y + hh)]
                };
                clip.add(Shape::convex_polygon(pts, color, egui::Stroke::NONE));
            };
            let size2 = if compact { 12.0 } else { 14.5 };
            let y1 = rect.top() + if compact { 21.5 } else { 26.0 };
            let y2 = y1 + size2 + if compact { 0.5 } else { 2.0 };
            arrow(pos2(text_left + 4.0, y1), false, card.color);
            let (v1, f1) = fit_text(&clip, &card.value, size2, 10.0, max_w - 12.0, TEXT());
            if v1 != card.value {
                missing.push(&card.value);
            }
            write(pos2(text_left + 11.0, y1), v1, f1, TEXT());
            arrow(pos2(text_left + 4.0, y2), true, *up_color);
            let (v2, f2) = fit_text(&clip, up, size2, 10.0, max_w - 12.0, TEXT());
            if v2 != *up {
                missing.push(up);
            }
            write(pos2(text_left + 11.0, y2), v2, f2, TEXT());
            first_line = y2 + size2 * 0.5 + 9.0;
        }
        _ => {
            let (value, value_font) = fit_text(&clip, &card.value, value_size, 11.0, max_w, TEXT());
            if value != card.value {
                missing.push(&card.value);
            }
            write(pos2(text_left, rect.top() + value_y), value, value_font, TEXT());
        }
    }
    let room = (((rect.bottom() - bar_h - 6.0) - first_line + 6.0) / 12.0).floor().clamp(0.0, 5.0) as usize;
    let mut y = first_line;
    let lines = spread(&clip, &card.lines, room, max_w);
    let joined = |lines: &[String]| lines.iter().filter(|line| !line.is_empty()).cloned().collect::<Vec<_>>().join("·").replace(' ', "");
    let mut told = joined(&lines) == joined(&card.lines);
    for line in lines {
        let ink = lerp_color(MUTED(), TEXT(), 0.85 * show.shown);
        let (shown, font) = fit_text(&clip, &line, 9.5, 8.0, max_w, ink);
        told &= shown == line;
        write(pos2(text_left, y), shown, font, ink);
        y += 12.0;
    }
    if let (Some(f), true) = (card.frac, bar_h > 0.0) {
        let bar = Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - bar_h - 5.0), pos2(rect.right() - 8.0, rect.bottom() - 5.0));
        p.rect_filled(bar, 2.0, TRACK());
        p.rect_filled(Rect::from_min_size(bar.min, vec2((bar.width() * f.clamp(0.0, 1.0)).max(2.0), bar.height())), 2.0, card.color);
    }
    if !told {
        missing.extend(card.lines.iter().map(String::as_str));
    }
    if !missing.is_empty() {
        // a second copy of the same words would only be in the way of the picture
        response.on_hover_text(missing.join("\n"));
    }
}

/// The lines of a card. Where there is room for more of them, what does not fit into one goes on in
/// the next.
fn spread(painter: &egui::Painter, lines: &[String], room: usize, max_w: f32) -> Vec<String> {
    let fits = |text: &str| painter.layout_no_wrap(text.to_owned(), FontId::proportional(9.5), MUTED()).size().x <= max_w;
    let mut shown: Vec<String> = lines.iter().filter(|line| !line.is_empty()).cloned().collect();
    let mut at = 0;
    while at < shown.len() && shown.len() < room {
        let parts: Vec<&str> = shown[at].split(" · ").map(str::trim).collect();
        if parts.len() > 1 && !fits(&shown[at]) {
            let count = (1..parts.len()).rev().find(|count| fits(&parts[..*count].join(" · "))).unwrap_or(1);
            let (line, rest) = (parts[..count].join(" · "), parts[count..].join(" · "));
            shown[at] = line;
            shown.insert(at + 1, rest);
        }
        at += 1;
    }
    shown.truncate(room);
    shown
}

/// From 75 °C on a chip gets red. Below it has its own colour: red is also the colour of AMD.
fn heat(celsius: f32) -> f32 {
    ((celsius - 75.0) / 20.0).clamp(0.0, 1.0)
}

fn fan(p: &egui::Painter, center: Pos2, r: f32, angle: f32, color: Color32) {
    p.circle_stroke(center, r, stroke(1.2, color.gamma_multiply(0.7)));
    p.circle_filled(center, r * 0.22, color.gamma_multiply(0.8));
    for i in 0..3 {
        let a = angle + i as f32 * std::f32::consts::TAU / 3.0;
        let tip = center + vec2(a.cos(), a.sin()) * (r * 0.9);
        let side = center + vec2((a + 0.5).cos(), (a + 0.5).sin()) * (r * 0.55);
        p.add(Shape::convex_polygon(vec![center, side, tip], color.gamma_multiply(0.55), egui::Stroke::NONE));
    }
}

fn gpu_icon(color: Color32, load: f32, temp: f32, vram: f32, fan_pct: Option<f32>) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, t| {
        let board = Rect::from_min_max(pos2(r.left() + 2.0, r.top() + 14.0), pos2(r.right() - 2.0, r.bottom() - 12.0));
        let body = lerp_color(lerp_color(TRACK(), color, load * 0.5), RED, heat(temp) * 0.4);
        p.rect_filled(board, 4.0, body);
        p.rect_stroke(board, 4.0, stroke(1.0, lerp_color(BORDER(), color, load)), egui::StrokeKind::Inside);
        // bracket + connector
        p.rect_filled(Rect::from_min_max(pos2(r.left() + 2.0, r.top() + 8.0), pos2(r.left() + 8.0, r.bottom() - 12.0)), 1.0, MUTED().gamma_multiply(0.6));
        p.rect_filled(Rect::from_min_max(pos2(r.left() + 16.0, r.bottom() - 11.0), pos2(r.right() - 10.0, r.bottom() - 8.0)), 1.0, AMBER.gamma_multiply(0.8));
        let spin = fan_pct.unwrap_or(load);
        let angle = if animations() { (t * (0.5 + 10.0 * spin as f64)) as f32 } else { 0.0 };
        let (fy, fr) = (board.center().y, board.height() * 0.36);
        fan(p, pos2(board.left() + board.width() * 0.34, fy), fr, angle, lerp_color(MUTED(), color, spin));
        fan(p, pos2(board.left() + board.width() * 0.72, fy), fr, angle + 1.1, lerp_color(MUTED(), color, spin));
        // VRAM chips along the top edge
        for i in 0..5 {
            let on = (vram * 5.0 - i as f32).clamp(0.0, 1.0);
            let x = board.left() + 10.0 + i as f32 * 8.5;
            p.rect_filled(Rect::from_min_size(pos2(x, board.top() + 2.0), vec2(6.0, 3.0)), 1.0, lerp_color(BORDER(), PURPLE, on));
        }
    }
}

fn cpu_icon(color: Color32, cores: Vec<f32>, util: f32, temp: f32) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, t| {
        let chip = r.shrink(10.0);
        p.rect_filled(chip, 4.0, lerp_color(TRACK(), RED, heat(temp) * 0.35));
        p.rect_stroke(chip, 4.0, stroke(1.0, lerp_color(BORDER(), color, util)), egui::StrokeKind::Inside);
        // pins
        for i in 0..6 {
            let k = chip.left() + 5.0 + i as f32 * (chip.width() - 10.0) / 5.0;
            p.line_segment([pos2(k, chip.top() - 6.0), pos2(k, chip.top())], stroke(1.5, MUTED().gamma_multiply(0.6)));
            p.line_segment([pos2(k, chip.bottom()), pos2(k, chip.bottom() + 6.0)], stroke(1.5, MUTED().gamma_multiply(0.6)));
            let ky = chip.top() + 5.0 + i as f32 * (chip.height() - 10.0) / 5.0;
            p.line_segment([pos2(chip.left() - 6.0, ky), pos2(chip.left(), ky)], stroke(1.5, MUTED().gamma_multiply(0.6)));
            p.line_segment([pos2(chip.right(), ky), pos2(chip.right() + 6.0, ky)], stroke(1.5, MUTED().gamma_multiply(0.6)));
        }
        // core grid
        let n = cores.len().max(1);
        let g = (n as f32).sqrt().ceil().max(1.0) as usize;
        let inner = chip.shrink(5.0);
        let cell = inner.width() / g as f32;
        for (i, c) in cores.iter().take(g * g).enumerate() {
            let (row, col) = (i / g, i % g);
            let k = (c / 100.0).clamp(0.0, 1.0);
            let pulse = if animations() && k > 0.6 { 0.85 + 0.15 * ((t * 5.0 + i as f64).sin() as f32) } else { 1.0 };
            let cr = Rect::from_min_size(pos2(inner.left() + col as f32 * cell + 1.0, inner.top() + row as f32 * cell + 1.0), vec2(cell - 2.0, cell - 2.0));
            p.rect_filled(cr, 1.5, lerp_color(BORDER(), color, k * pulse));
        }
        if cores.is_empty() {
            p.rect_filled(inner, 2.0, lerp_color(BORDER(), color, util));
        }
    }
}

fn ram_icon(used: f32, modules: usize) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, _t| {
        let n = modules.clamp(1, 4);
        let w = (r.width() - 6.0) / n as f32;
        for m in 0..n {
            let stick = Rect::from_min_max(pos2(r.left() + 3.0 + m as f32 * w + 2.0, r.top() + 6.0), pos2(r.left() + 3.0 + (m + 1) as f32 * w - 2.0, r.bottom() - 8.0));
            p.rect_filled(stick, 2.0, TRACK());
            p.rect_stroke(stick, 2.0, stroke(1.0, lerp_color(BORDER(), PURPLE, used)), egui::StrokeKind::Inside);
            p.rect_filled(Rect::from_min_max(pos2(stick.left() + 2.0, stick.bottom()), pos2(stick.right() - 2.0, stick.bottom() + 4.0)), 1.0, AMBER.gamma_multiply(0.8));
            let chips = 6;
            for c in 0..chips {
                let on = (used * chips as f32 - c as f32).clamp(0.0, 1.0);
                let y1 = stick.bottom() - 4.0 - c as f32 * ((stick.height() - 6.0) / chips as f32);
                p.rect_filled(Rect::from_min_max(pos2(stick.left() + 2.0, y1 - 4.0), pos2(stick.right() - 2.0, y1 - 1.0)), 1.0, lerp_color(BORDER(), PURPLE, on));
            }
        }
    }
}

fn ssd_icon(busy: f32, temp: f32, health: Option<f32>) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, t| {
        let stick = Rect::from_min_max(pos2(r.left() + 3.0, r.center().y - 9.0), pos2(r.right() - 3.0, r.center().y + 9.0));
        let heat = ((temp - 40.0) / 40.0).clamp(0.0, 1.0);
        p.rect_filled(stick, 3.0, lerp_color(TRACK(), RED, heat * 0.3));
        p.rect_stroke(stick, 3.0, stroke(1.0, lerp_color(BORDER(), AMBER, busy)), egui::StrokeKind::Inside);
        p.rect_filled(Rect::from_min_max(pos2(stick.left(), stick.top() + 4.0), pos2(stick.left() + 3.0, stick.bottom() - 4.0)), 1.0, AMBER.gamma_multiply(0.8));
        p.rect_filled(Rect::from_min_size(pos2(stick.left() + 8.0, stick.top() + 4.0), vec2(10.0, 10.0)), 1.5, BORDER());
        for i in 0..3 {
            p.rect_filled(Rect::from_min_size(pos2(stick.left() + 22.0 + i as f32 * 9.0, stick.top() + 4.0), vec2(7.0, 10.0)), 1.5, BORDER());
        }
        let blink = if busy > 0.05 && animations() { ((t * (4.0 + 10.0 * busy as f64)).sin() > 0.0) as u8 as f32 } else { busy };
        p.circle_filled(pos2(stick.right() - 6.0, stick.center().y), 2.0, lerp_color(BORDER(), AMBER, blink));
        if let Some(h) = health {
            let bar = Rect::from_min_max(pos2(r.left() + 6.0, r.bottom() - 6.0), pos2(r.right() - 6.0, r.bottom() - 3.0));
            p.rect_filled(bar, 1.5, TRACK());
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * h, bar.height())), 1.5, if h < 0.3 { RED } else { TEAL });
        }
    }
}

fn battery_icon(pct: f32, charging: bool, discharging: bool) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, t| {
        let body = Rect::from_min_max(pos2(r.left() + 4.0, r.center().y - 12.0), pos2(r.right() - 9.0, r.center().y + 12.0));
        p.rect_filled(body, 4.0, TRACK());
        p.rect_stroke(body, 4.0, stroke(1.5, BORDER()), egui::StrokeKind::Inside);
        p.rect_filled(Rect::from_min_max(pos2(body.right() + 1.0, body.center().y - 5.0), pos2(body.right() + 5.0, body.center().y + 5.0)), 1.5, BORDER());
        let color = if charging { GREEN } else if pct < 0.2 { RED } else if pct < 0.4 { AMBER } else { accent() };
        let inner = body.shrink(3.0);
        let fill = Rect::from_min_size(inner.min, vec2((inner.width() * pct).max(2.0), inner.height()));
        p.rect_filled(fill, 2.0, color.gamma_multiply(0.85));
        if animations() && (charging || discharging) {
            let phase = ((t * 0.7) % 1.0) as f32;
            let x = if charging { fill.left() + fill.width() * phase } else { fill.right() - fill.width() * phase };
            let band = Rect::from_center_size(pos2(x, fill.center().y), vec2(6.0, fill.height()));
            p.rect_filled(band.intersect(fill), 1.0, Color32::WHITE.gamma_multiply(0.35));
        }
        if charging {
            let c = body.center();
            let bolt = vec![c + vec2(2.0, -9.0), c + vec2(-4.0, 1.0), c + vec2(0.0, 1.0), c + vec2(-2.0, 9.0), c + vec2(4.0, -1.0), c + vec2(0.0, -1.0)];
            p.add(Shape::convex_polygon(bolt[..3].to_vec(), Color32::WHITE, egui::Stroke::NONE));
            p.add(Shape::convex_polygon(bolt[3..].to_vec(), Color32::WHITE, egui::Stroke::NONE));
        }
    }
}

/// Router with Wi-Fi arcs; the down / up dots travel along the cable while traffic flows.
fn net_icon(rx_bps: f64, tx_bps: f64) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, t| {
        let body = Rect::from_min_max(pos2(r.left() + 4.0, r.center().y + 2.0), pos2(r.right() - 4.0, r.center().y + 14.0));
        p.rect_filled(body, 3.0, TRACK());
        p.rect_stroke(body, 3.0, stroke(1.0, BORDER()), egui::StrokeKind::Inside);
        for i in 0..3 {
            let on = (rx_bps > 100.0 && i == 0) || (tx_bps > 100.0 && i == 1) || i == 2;
            p.circle_filled(pos2(body.left() + 6.0 + i as f32 * 7.0, body.center().y), 1.8, if on { GREEN } else { BORDER() });
        }
        // antenna + arcs
        let a = pos2(body.right() - 8.0, body.top());
        p.line_segment([a, a + vec2(0.0, -8.0)], stroke(1.5, MUTED()));
        let c = pos2(r.center().x - 4.0, body.top() - 4.0);
        for (k, radius) in [6.0f32, 11.0, 16.0].iter().enumerate() {
            let alpha = if rx_bps + tx_bps > 100.0 { 0.9 - 0.2 * k as f32 } else { 0.35 };
            let pts: Vec<Pos2> = (0..=12).map(|i| {
                let ang = -2.35 + i as f32 / 12.0 * 1.55;
                c + vec2(ang.cos(), ang.sin()) * *radius
            }).collect();
            p.add(Shape::line(pts, stroke(1.4, GREEN.gamma_multiply(alpha))));
        }
        // activity: down and up markers moving on the cable at the bottom
        let y = body.bottom() + 4.0;
        p.line_segment([pos2(r.left() + 6.0, y), pos2(r.right() - 6.0, y)], stroke(1.5, BORDER()));
        if animations() {
            if rx_bps > 100.0 {
                let phase = ((t * (0.6 + (rx_bps / 1e6).min(2.0))) % 1.0) as f32;
                p.circle_filled(pos2(r.right() - 6.0 - (r.width() - 12.0) * phase, y), 2.0, GREEN);
            }
            if tx_bps > 100.0 {
                let phase = ((t * (0.6 + (tx_bps / 1e6).min(2.0))) % 1.0) as f32;
                p.circle_filled(pos2(r.left() + 6.0 + (r.width() - 12.0) * phase, y), 2.0, BLUE);
            }
        }
    }
}

/// A screen with a task list; the rows move with the CPU load.
fn system_icon(load: f32) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, t| {
        let screen = Rect::from_min_max(pos2(r.left() + 4.0, r.top() + 6.0), pos2(r.right() - 4.0, r.bottom() - 12.0));
        p.rect_filled(screen, 3.0, TRACK());
        p.rect_stroke(screen, 3.0, stroke(1.0, BORDER()), egui::StrokeKind::Inside);
        p.rect_filled(Rect::from_min_max(pos2(r.center().x - 8.0, screen.bottom() + 3.0), pos2(r.center().x + 8.0, screen.bottom() + 5.0)), 1.0, BORDER());
        p.line_segment([pos2(r.center().x, screen.bottom()), pos2(r.center().x, screen.bottom() + 3.0)], stroke(2.0, BORDER()));
        let rows = 4usize;
        let row_h = (screen.height() - 8.0) / rows as f32;
        for i in 0..rows {
            let y = screen.top() + 4.0 + i as f32 * row_h + row_h * 0.5;
            let phase = if animations() { ((t * 0.8 + i as f64 * 0.37) % 1.0) as f32 } else { 0.5 };
            let w = (screen.width() - 12.0) * (0.35 + 0.65 * ((phase * std::f32::consts::TAU).sin() * 0.5 + 0.5) * load.max(0.15));
            p.rect_filled(Rect::from_min_size(pos2(screen.left() + 6.0, y - 1.5), vec2(w.max(6.0), 3.0)), 1.5, TEAL.gamma_multiply(0.5 + 0.5 * load));
        }
    }
}

fn power_icon(on_ac: bool, draw_w: f32) -> impl Fn(&egui::Painter, Rect, f64) {
    move |p, r, t| {
        let brick = Rect::from_min_max(pos2(r.left() + 10.0, r.center().y - 11.0), pos2(r.right() - 6.0, r.center().y + 11.0));
        p.rect_filled(brick, 4.0, TRACK());
        p.rect_stroke(brick, 4.0, stroke(1.0, BORDER()), egui::StrokeKind::Inside);
        // prongs
        p.rect_filled(Rect::from_min_max(pos2(r.left() + 2.0, brick.center().y - 7.0), pos2(r.left() + 10.0, brick.center().y - 4.0)), 1.0, MUTED());
        p.rect_filled(Rect::from_min_max(pos2(r.left() + 2.0, brick.center().y + 4.0), pos2(r.left() + 10.0, brick.center().y + 7.0)), 1.0, MUTED());
        // cable with travelling pulse when on AC
        let y = brick.center().y;
        p.line_segment([pos2(brick.right(), y), pos2(r.right(), y)], stroke(2.0, MUTED().gamma_multiply(0.7)));
        let k = (draw_w / 60.0).clamp(0.2, 1.0);
        let pulse = if animations() { 0.75 + 0.25 * ((t * 3.0).sin() as f32) } else { 1.0 };
        let led = if on_ac { GREEN } else { AMBER };
        p.circle_filled(pos2(brick.right() - 8.0, brick.top() + 6.0), 2.5, lerp_color(BORDER(), led, k * pulse));
        if on_ac && animations() {
            let phase = ((t * 0.9) % 1.0) as f32;
            let x = r.right() - (r.right() - brick.right()) * phase;
            p.circle_filled(pos2(x, y), 2.0, GREEN);
        }
    }
}

/// "up 3d 20h": the two largest parts are enough.
fn up_for(seconds: f64) -> String {
    let minutes = (seconds / 60.0) as u64;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, m) => format!("up {m}m"),
        (0, h, m) => format!("up {h}h {m}m"),
        (d, h, _) => format!("up {d}d {h}h"),
    }
}

/// Row of component cards (wraps with the width).
pub fn component_cards(ui: &mut Ui, cx: &TabCtx, height: f32) {
    let snap = cx.snap;
    let n = snap.gpus.len().min(2) + 6 + snap.power.battery_present as usize;
    // shrink to keep all cards on one row where possible (text fits itself to the card)
    let w = ((ui.available_width() - 8.0 * (n as f32 - 1.0)) / n as f32 - 1.0).clamp(150.0, 240.0);
    let mut cards: Vec<Card> = Vec::new();
    for (index, gpu) in snap.gpus.iter().enumerate().take(2) {
        let color = brand::card(index);
        let load = gpu_load(gpu).unwrap_or(0.0);
        let temp = gpu_temp(gpu);
        let (used, total) = gpu_vram(gpu);
        let vram = match (used, total) {
            (Some(u), t) if t > 0 => u as f32 / t as f32,
            _ => 0.0,
        };
        let nv = gpu.nvml.as_ref();
        let mut lines = vec![match (used, total) {
            (Some(u), t) if t > 0 => format!("{:.1}/{:.1}G · {}", u as f64 / GIB, t as f64 / GIB, temp.map(|t| fmt_temp(t, 0)).unwrap_or_else(dash)),
            _ => temp.map(|t| fmt_temp(t, 0)).unwrap_or_else(dash),
        }];
        if gpu.asleep {
            lines.push("asleep, saves power".to_owned());
        } else if let Some(n) = nv {
            lines.push(format!("{} · {} · {}", n.power_w.map(|p| format!("{p:.0} W")).unwrap_or_else(dash), n.clk_graphics.map(|c| format!("{c} MHz")).unwrap_or_else(dash), n.pstate.clone().unwrap_or_default()));
        } else {
            lines.push(gpu.engines.first().map(|(e, v)| format!("{e} {v:.0}%")).unwrap_or_else(|| "idle".to_owned()));
        }
        cards.push(Card {
            title: short_gpu_name(&gpu.name).to_uppercase(),
            value: format!("{load:.0}%"),
            lines,
            color,
            frac: Some(load / 100.0),
            icon: Box::new(gpu_icon(color, load / 100.0, temp.unwrap_or(40.0), vram, nv.and_then(|n| n.fan).map(|f| f as f32 / 100.0))),
            pair: None,
            picture: Picture::new(Art::Card, color, load / 100.0),
        });
    }
    let cpu = &snap.cpu;
    cards.push(Card {
        title: "CPU".to_owned(),
        value: opt_pct(cpu.load),
        lines: vec![
            format!("{} · {}", cpu.freq_mhz.map(|f| format!("{:.2} GHz", f / 1000.0)).unwrap_or_else(dash), cpu.temp_c.map(|t| fmt_temp(t, 0)).unwrap_or_else(|| "no temp".to_owned())),
            format!("{} cores · kernel {}", cpu.cores.len(), opt_pct(cpu.privileged)),
        ],
        color: brand::processor(),
        frac: cpu.load.map(|u| u / 100.0),
        icon: Box::new(cpu_icon(brand::processor(), cpu.cores.clone(), cpu.load.unwrap_or(0.0) / 100.0, cpu.temp_c.unwrap_or(40.0))),
        pair: None,
        picture: Picture::new(Art::Processor, brand::processor(), cpu.load.unwrap_or(0.0) / 100.0),
    });
    let mem = &snap.mem;
    let used = if mem.total > 0 { mem.used as f32 / mem.total as f32 } else { 0.0 };
    cards.push(Card {
        title: "MEMORY".to_owned(),
        value: format!("{:.0}%", used * 100.0),
        lines: vec![
            format!("{:.1} / {:.1} GiB", mem.used as f64 / GIB, mem.total as f64 / GIB),
            match cx.info.smbios.memory.len() {
                0 => format!("commit {:.1}G", mem.commit_total as f64 / GIB),
                count => format!("commit {:.1}G · {count} modules", mem.commit_total as f64 / GIB),
            },
        ],
        color: PURPLE,
        frac: Some(used),
        icon: Box::new(ram_icon(used, cx.info.smbios.memory.len().max(1))),
        pair: None,
        picture: Picture::new(Art::Memory, PURPLE, used).at_pace(0.35 + 0.5 * used),
    });
    let disk = snap.disks.iter().find(|d| d.name != "_Total");
    let busy = disk.and_then(|d| d.busy_pct).unwrap_or(0.0).min(100.0);
    let health = disk.and_then(|d| d.health.as_ref());
    cards.push(Card {
        title: health.map(|h| if h.model.is_empty() { "STORAGE".to_owned() } else { h.model.split_whitespace().next().unwrap_or("STORAGE").to_uppercase() }).unwrap_or_else(|| "STORAGE".to_owned()),
        value: format!("{busy:.0}%"),
        lines: vec![
            format!("R {} W {}", disk.and_then(|d| d.read_bps).map(fmt_rate).unwrap_or_else(dash), disk.and_then(|d| d.write_bps).map(fmt_rate).unwrap_or_else(dash)),
            match health {
                Some(h) => format!("{} · {}", h.temperature_c.map(|t| fmt_temp(t, 0)).unwrap_or_else(dash), h.nvme.as_ref().map(|n| format!("health {}%", 100 - n.percentage_used.min(100))).unwrap_or_else(|| h.bus_type.clone())),
                None => "no SMART data".to_owned(),
            },
        ],
        color: AMBER,
        frac: Some(busy / 100.0),
        icon: Box::new(ssd_icon(busy / 100.0, health.and_then(|h| h.temperature_c).unwrap_or(35.0), health.and_then(|h| h.nvme.as_ref()).map(|n| (100 - n.percentage_used.min(100)) as f32 / 100.0))),
        pair: None,
        picture: Picture::new(drive_art(disk.into_iter(), cx.info), AMBER, busy / 100.0),
    });
    let pw = &snap.power;
    if pw.battery_present {
        let b = pw.battery.as_ref();
        let pct = pw.battery_pct.unwrap_or(0) as f32 / 100.0;
        let charging = b.map(|b| b.charging).unwrap_or(false);
        let discharging = b.map(|b| b.discharging).unwrap_or(false);
        cards.push(Card {
            title: "BATTERY".to_owned(),
            value: format!("{:.0}%", pct * 100.0),
            lines: vec![
                match (b.and_then(|b| b.rate_mw), snap.charge_limit()) {
                    (Some(r), _) if r > 0 => format!("charging +{:.1} W", r as f32 / 1000.0),
                    (Some(r), _) if r < 0 => format!("draw {:.1} W", -r as f32 / 1000.0),
                    (_, Some(limit)) if pw.ac_online == Some(true) => format!("held at {limit} %"),
                    (Some(_), _) => "idle".to_owned(),
                    _ => dash(),
                },
                [b.and_then(|b| b.voltage_mv).map(|v| format!("{:.2} V", v as f32 / 1000.0)), pw.battery_life_s.map(|s| format!("{} left", fmt_duration(s as f64)))]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · "),
            ],
            color: if charging { GREEN } else { accent() },
            frac: Some(pct),
            icon: Box::new(battery_icon(pct, charging, discharging)),
            pair: None,
            picture: Picture::of_battery(if charging { GREEN } else { accent() }, pct, battery_flow(pw)),
        });
    }
    // network: down / up over all interfaces, the busiest adapter and its link
    let rx: f64 = snap.nets.iter().filter_map(|n| n.rx_bps).sum();
    let tx: f64 = snap.nets.iter().filter_map(|n| n.tx_bps).sum();
    let active = snap.nets.iter().max_by(|a, b| {
        (a.rx_bps.unwrap_or(0.0) + a.tx_bps.unwrap_or(0.0)).partial_cmp(&(b.rx_bps.unwrap_or(0.0) + b.tx_bps.unwrap_or(0.0))).unwrap()
    });
    let link = active.and_then(|a| a.bandwidth_bps).filter(|l| *l > 0.0 && *l < 1e15);
    // "Ethernet" says as much as the name of the chip and fits
    let plain = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let active_name = active.map(|a| snap.adapters.iter().find(|known| plain(&known.description) == plain(&a.name)).map_or(&a.name, |known| &known.name));
    let ping = snap.net_quality.first().and_then(|q| q.last_ms);
    cards.push(Card {
        title: "NETWORK".to_owned(),
        value: fmt_net_rate(rx),
        lines: vec![
            match (ping, active_name) {
                (Some(p), Some(name)) => format!("ping {p:.0} ms · {name}"),
                (Some(p), None) => format!("ping {p:.0} ms"),
                (None, Some(name)) => name.clone(),
                _ => "no adapter".to_owned(),
            },
            active.map(|a| link_words(a.bandwidth_bps)).unwrap_or_default(),
        ],
        color: GREEN,
        frac: link.map(|l| ((rx + tx) / l) as f32),
        icon: Box::new(net_icon(rx, tx)),
        pair: Some((fmt_net_rate(tx), BLUE)),
        picture: Picture::of_traffic(CYAN, rx, tx),
    });
    let sys = &snap.system;
    cards.push(Card {
        title: "SYSTEM".to_owned(),
        value: sys.uptime_s.map(up_for).unwrap_or_else(|| cx.info.host.clone()),
        lines: vec![
            format!(
                "{} processes · {} threads",
                sys.processes.map(|v| format!("{v:.0}")).unwrap_or_else(dash),
                sys.threads.map(|v| format!("{v:.0}")).unwrap_or_else(dash)
            ),
            format!("{} · {} · {}", cx.info.os_name, cx.info.os_version, cx.info.host),
        ],
        color: TEAL,
        frac: sys.context_switches_ps.map(|v| (v / 100_000.0).min(1.0)),
        icon: Box::new(system_icon(cpu.load.unwrap_or(0.0) / 100.0)),
        pair: None,
        picture: Picture::new(Art::Tasks, TEAL, cpu.load.unwrap_or(0.0) / 100.0),
    });
    let draw = pw.battery.as_ref().and_then(|b| b.rate_mw).map(|r| r.unsigned_abs() as f32 / 1000.0).unwrap_or(0.0);
    cards.push(Card {
        title: "POWER".to_owned(),
        value: match pw.ac_online {
            Some(true) => "AC".to_owned(),
            Some(false) => "BATT".to_owned(),
            None => dash(),
        },
        lines: [
            together([if pw.overlay_mode.is_empty() { pw.plan_name.clone() } else { pw.overlay_mode.clone() }, pw.gpu_power_w.map_or(String::new(), |g| format!("GPU {g:.0} W"))]),
            pw.battery.as_ref().and_then(|b| b.rate_mw).map(|r| format!("battery {:+.1} W", r as f32 / 1000.0)).unwrap_or_else(|| "draw not metered".to_owned()),
        ]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect(),
        color: if pw.ac_online == Some(true) { GREEN } else { AMBER },
        frac: pw.gpu_power_w.map(|g| g / 100.0),
        icon: Box::new(power_icon(pw.ac_online == Some(true), draw)),
        pair: None,
        picture: mains(pw, if pw.ac_online == Some(true) { GREEN } else { AMBER }),
    });

    // a grid that uses the whole card: as many per row as fit at >= 150 pt, spread over the rows
    // so that every row is full, and in the fitted (full-screen) layout the rows share the
    // card's height
    const GAP: f32 = 8.0;
    let n = cards.len().max(1);
    let avail_w = ui.available_width();
    let per_row = ((avail_w + GAP) / (w + GAP)).floor().clamp(1.0, n as f32) as usize;
    let rows = n.div_ceil(per_row);
    let between = GAP * (rows as f32 - 1.0);
    let card_h = match room_left(ui) {
        Some(room) => {
            flow_flex(ui, ui.min_rect().height() + rows as f32 * height + between);
            ((room - between) / rows as f32).clamp(height.min(60.0), 150.0)
        }
        None => height,
    };
    let (place, _) = ui.allocate_exact_size(vec2(avail_w, card_h * rows as f32 + between), Sense::hover());
    let mut rest = cards.iter();
    for row in 0..rows {
        let count = n / rows + (row < n % rows) as usize;
        let card_w = (avail_w - GAP * (count as f32 - 1.0)) / count as f32;
        for (column, card) in rest.by_ref().take(count).enumerate() {
            let corner = place.min + vec2(column as f32 * (card_w + GAP), row as f32 * (card_h + GAP));
            draw_card(ui, Rect::from_min_size(corner, vec2(card_w, card_h)), card);
        }
    }
    crate::theme::anim_tick(ui.ctx());
}
