//! What comes up behind the words of a tile while the pointer is on it: the processor with the tracks of its
//! board, or a graphics card with its fans, in the colour of their maker. The busier they are, the faster it
//! all moves. The words stay in front: the picture fades towards them, and they get a dark edge.

use std::f32::consts::TAU;
use std::time::Duration;

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Mesh, Painter, Pos2, Rect, Shape, Ui, Vec2};

use crate::theme::*;

/// The colour of the maker on the card, and in the words of the title.
pub const TINT: f32 = 0.08;
/// Seconds until the picture is there.
const RISING_S: f32 = 0.22;
/// Roundness of a tile.
const CORNER: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Art {
    Processor,
    Card,
}

/// How much of the picture is to be seen, 0 to 1, and how far its parts have moved.
#[derive(Clone, Copy, Debug, Default)]
pub struct Show {
    pub shown: f32,
    turn: f32,
}

impl Show {
    /// For a place where words stand over the whole picture.
    pub fn fainter(self, share: f32) -> Show {
        Show { shown: self.shown * share, ..self }
    }
}

/// Follows the pointer. New pictures are asked for only while there is something to see.
pub fn follow(ui: &Ui, id: Id, pointed: bool, load: f32) -> Show {
    /// Time between two pictures, and where the processor has to fill every pixel itself.
    const PACE_MS: [u64; 2] = [33, 200];
    let ctx = ui.ctx();
    if !animations() {
        return Show { shown: f32::from(u8::from(pointed)), turn: 0.6 };
    }
    let shown = ctx.animate_bool_with_time(id.with("rising"), pointed, RISING_S);
    if shown <= 0.0 {
        return Show::default();
    }
    // the way is added up: a load that changes must not make the fans jump
    let (now, key) = (ctx.input(|i| i.time), id.with("turn"));
    let (before, turned) = ctx.data(|d| d.get_temp::<(f64, f32)>(key)).unwrap_or((now, 0.0));
    let turn = turned + (now - before).clamp(0.0, 0.25) as f32 * (0.25 + load.clamp(0.0, 1.0));
    ctx.data_mut(|d| d.insert_temp(key, (now, turn)));
    repaint_in(ctx, Duration::from_millis(PACE_MS[usize::from(drawn_by_cpu())]));
    Show { shown, turn }
}

impl Art {
    /// The picture that belongs to a tile, by the key of the tile.
    pub fn of(key: &str) -> Option<Art> {
        match key {
            "cpu" => Some(Art::Processor),
            _ if key.starts_with("gpu") => Some(Art::Card),
            _ => None,
        }
    }

    /// Draws it on a tile whose paper has the colour `ground`.
    pub fn draw(self, painter: &Painter, rect: Rect, color: Color32, ground: Color32, load: f32, show: Show) {
        if show.shown <= 0.0 {
            return;
        }
        let mut p = painter.with_clip_rect(rect.shrink(1.0).intersect(painter.clip_rect()));
        p.multiply_opacity(show.shown);
        let load = load.clamp(0.0, 1.0);
        match self {
            Art::Processor => processor(&p, rect, color, ground, load, show.turn),
            Art::Card => card(&p, rect, color, show.turn),
        }
        fade(&p, rect, ground, (rect.width() * 0.78).min(130.0));
    }
}

/// The point of a line with corners after this share of its length.
fn along(path: &[Pos2], share: f32) -> Pos2 {
    let mut left = share * path.windows(2).map(|ends| ends[0].distance(ends[1])).sum::<f32>();
    for ends in path.windows(2) {
        let length = ends[0].distance(ends[1]);
        if left <= length {
            return ends[0] + (ends[1] - ends[0]) * (left / length.max(0.001));
        }
        left -= length;
    }
    path[path.len() - 1]
}

fn bright(color: Color32) -> Color32 {
    lerp_color(color, if dark() { Color32::WHITE } else { Color32::BLACK }, 0.35)
}

fn processor(p: &Painter, rect: Rect, color: Color32, ground: Color32, load: f32, turn: f32) {
    const PINS: i32 = 5;
    const CELLS: i32 = 4;
    let (w, h) = (rect.width(), rect.height());
    let side = (h * 0.74).min(w * 0.52);
    // beside the words where the tile is narrow, a little right of the middle where it is wide
    let x = if w < 220.0 { (w - side * 0.5 - (w * 0.10).max(10.0)).max(w * 0.60) } else { w * 0.60 };
    let body = Rect::from_center_size(pos2(rect.left() + x, rect.center().y), Vec2::splat(side));

    let mut tracks: Vec<Vec<Pos2>> = Vec::new();
    for pin in 0..PINS {
        let off = (pin as f32 - 2.0) / 4.0;
        let (near, far) = (body.center().y + off * side * 0.72, body.center().y + off * h * 0.86);
        for (way, edge, border) in [(-1.0, body.left(), rect.left() + 1.5), (1.0, body.right(), rect.right() - 1.5)] {
            let first = pos2(edge + way * (5.0 + 4.0 * (2 - (pin - 2).abs()) as f32), near);
            let second = pos2(first.x + way * (far - near).abs(), far);
            let mut track = vec![pos2(border, far), second, first, pos2(edge, near)];
            if way > 0.0 {
                track.reverse();
            }
            tracks.push(track);
        }
        let x = body.center().x + off * side * 0.72;
        tracks.push(vec![pos2(x, rect.top() + 1.0), pos2(x, body.top())]);
        tracks.push(vec![pos2(x, body.bottom()), pos2(x, rect.bottom() - 1.0)]);
    }
    for track in &tracks {
        p.add(Shape::line(track.clone(), stroke(1.0, color.gamma_multiply(0.38))));
    }
    // lights that run along them, each with a tail
    for (n, track) in tracks.iter().enumerate() {
        let head = (turn * 0.9 + n as f32 * 0.37) % 1.4;
        for step in 0..5 {
            let share = head - step as f32 * 0.03;
            if head <= 1.0 && share > 0.0 {
                p.circle_filled(along(track, share), 1.6 - 0.2 * step as f32, bright(color).gamma_multiply(0.95 - 0.18 * step as f32));
            }
        }
    }

    let round = side * 0.10;
    p.rect_filled(body, round, ground.gamma_multiply(0.9));
    p.rect_filled(body, round, color.gamma_multiply(0.16));
    p.rect_stroke(body, round, stroke(1.2, color.gamma_multiply(0.8)), egui::StrokeKind::Inside);
    let inner = body.shrink(side * 0.17);
    p.rect_stroke(inner, side * 0.06, stroke(1.0, color.gamma_multiply(0.38)), egui::StrokeKind::Inside);
    let room = inner.shrink(2.0);
    let cell = room.width() / CELLS as f32;
    for row in 0..CELLS {
        for column in 0..CELLS {
            let busy = 0.5 + 0.5 * (turn * 5.0 + row as f32 * 2.1 + column as f32 * 3.7).sin();
            let place = Rect::from_min_size(room.min + vec2(column as f32, row as f32) * cell, Vec2::splat(cell)).shrink(0.7);
            p.rect_filled(place, 1.0, color.gamma_multiply(0.14 + 0.72 * busy * (0.25 + 0.75 * load)));
        }
    }
}

fn card(p: &Painter, rect: Rect, color: Color32, turn: f32) {
    const BLADES: i32 = 7;
    const PARTS: i32 = 4;
    let (w, h) = (rect.width(), rect.height());
    let high = (h * 0.74).min(w * 0.50);
    let wide = (w * 0.84).min(high * 3.1);
    let left = rect.left() + if w < 220.0 { w - wide - 7.0 } else { w * 0.60 - wide / 2.0 };
    let board = Rect::from_min_size(pos2(left, rect.center().y - high / 2.0 - 1.0), vec2(wide, high));
    // the metal that holds it, and the contacts
    p.rect_filled(Rect::from_min_max(pos2(left - 5.0, board.top() - 3.0), pos2(left - 2.6, board.bottom() + 5.0)), 0.8, color.gamma_multiply(0.6));
    let mut contact = left + wide * 0.16;
    while contact < left + wide * 0.62 {
        p.rect_filled(Rect::from_min_size(pos2(contact, board.bottom()), vec2(2.2, 3.6)), 0.4, color.gamma_multiply(0.55));
        contact += 3.4;
    }
    p.rect_filled(board, 5.0, color.gamma_multiply(0.12));
    p.rect_stroke(board, 5.0, stroke(1.2, color.gamma_multiply(0.75)), egui::StrokeKind::Inside);

    let fans = (wide / high / 1.02).round().clamp(1.0, 3.0) as i32;
    let step = wide / fans as f32;
    let radius = (high * 0.41).min(step * 0.44);
    for fan in 0..fans {
        let middle = pos2(left + step * (fan as f32 + 0.5), board.center().y);
        // neighbours turn against each other, as in many cards
        let angle = turn * 8.0 * if fan % 2 == 0 { 1.0 } else { -1.0 } + fan as f32;
        p.circle_stroke(middle, radius, stroke(1.1, color.gamma_multiply(0.65)));
        for blade in 0..BLADES {
            let from = angle + blade as f32 * TAU / BLADES as f32;
            let mut mesh = Mesh::default();
            let ink = color.gamma_multiply(0.36);
            for part in 0..=PARTS {
                let share = part as f32 / PARTS as f32;
                let (out, turned) = (radius * (0.26 + 0.66 * share), from + 0.55 * share);
                mesh.colored_vertex(middle + out * Vec2::angled(turned), ink);
                mesh.colored_vertex(middle + out * Vec2::angled(turned + 0.34 + 0.20 * share), ink);
                if part > 0 {
                    let at = part as u32 * 2;
                    mesh.add_triangle(at - 2, at - 1, at);
                    mesh.add_triangle(at - 1, at + 1, at);
                }
            }
            p.add(Shape::mesh(mesh));
        }
        p.circle_filled(middle, radius * 0.24, color.gamma_multiply(0.75));
        if fan > 0 {
            let x = left + step * fan as f32;
            p.line_segment([pos2(x + 2.0, board.top() + 2.0), pos2(x - 2.0, board.bottom() - 2.0)], stroke(0.9, color.gamma_multiply(0.4)));
        }
    }
    // a light that runs along the upper edge
    let head = (turn * 0.5) % 1.3;
    for part in 0..8 {
        let share = head - part as f32 * 0.03;
        if (0.0..=1.0).contains(&share) {
            let x = left + 4.0 + (wide - 8.0) * share;
            p.line_segment([pos2(x - 3.0, board.top() + 0.6), pos2(x + 3.0, board.top() + 0.6)], stroke(1.8, bright(color).gamma_multiply(0.9 - 0.1 * part as f32)));
        }
    }
}

/// The paper comes back towards the left edge, where the words stand, up to the point `until`.
fn fade(p: &Painter, rect: Rect, ground: Color32, until: f32) {
    const STEPS: u32 = 24;
    const MOST: f32 = 0.86;
    let mut mesh = Mesh::default();
    for step in 0..=STEPS {
        let x = (until * step as f32 / STEPS as f32).max(0.5);
        let left = 1.0 - step as f32 / STEPS as f32;
        let strength = (left * left * (3.0 - 2.0 * left) * 1.6).min(1.0) * MOST;
        // the corners of the tile stay round
        let inset = if x < CORNER { CORNER - (CORNER * CORNER - (CORNER - x) * (CORNER - x)).sqrt() } else { 0.0 } + 1.0;
        let ink = ground.gamma_multiply(strength);
        mesh.colored_vertex(pos2(rect.left() + x, rect.top() + inset), ink);
        mesh.colored_vertex(pos2(rect.left() + x, rect.bottom() - inset), ink);
        if step > 0 {
            let at = step * 2;
            mesh.add_triangle(at - 2, at - 1, at);
            mesh.add_triangle(at - 1, at + 1, at);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// The title of a tile with a picture has the colour of its maker.
pub fn title_ink(color: Color32, show: Show) -> Color32 {
    if dark() { lerp_color(color, Color32::WHITE, 0.30 + 0.25 * show.shown) } else { color }
}

/// Words on a tile. Over a picture they get an edge in the colour of the paper, so that they stand out.
#[allow(clippy::too_many_arguments)]
pub fn words(painter: &Painter, at: Pos2, text: String, font: FontId, color: Color32, ground: Color32, show: Show) -> Rect {
    const AROUND: [Vec2; 8] = [vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0), vec2(0.8, 0.8), vec2(-0.8, 0.8), vec2(0.8, -0.8), vec2(-0.8, -0.8)];
    let galley = painter.layout_no_wrap(text, font, color);
    let rect = Align2::LEFT_CENTER.anchor_size(at, galley.size());
    // on a paper of the user's own every letter is made readable, also those of the edge
    if show.shown > 0.0 && !own_surface() {
        for off in AROUND {
            painter.galley_with_override_text_color(rect.min + off, galley.clone(), ground.gamma_multiply(0.9 * show.shown));
        }
    }
    painter.galley(rect.min, galley, color);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_right_tiles_have_a_picture() {
        let arts = ["cpu", "gpu0", "gpu2", "memory", "network"].map(Art::of);
        assert_eq!(arts, [Some(Art::Processor), Some(Art::Card), Some(Art::Card), None, None]);
    }

    #[test]
    fn a_light_runs_from_end_to_end() {
        let track = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 30.0)];
        assert_eq!([0.0, 0.25, 0.5, 1.0].map(|share| along(&track, share)), [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0), pos2(10.0, 30.0)]);
    }

    /// At every size a picture is drawn, and nothing of it is painted outside of the tile.
    #[test]
    fn a_picture_stays_on_its_tile() {
        for art in [Art::Processor, Art::Card] {
            for size in [vec2(30.0, 16.0), vec2(92.0, 52.0), vec2(164.0, 66.0), vec2(300.0, 66.0), vec2(150.0, 150.0), vec2(520.0, 90.0)] {
                let (mut parts, mut outside) = (0, Vec::new());
                let _ = egui::Context::default().run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let tile = Rect::from_min_size(ui.cursor().min, size);
                        let first = ui.painter().add(Shape::Noop);
                        art.draw(ui.painter(), tile, BLUE, CARD(), 0.7, Show { shown: 1.0, turn: 3.3 });
                        let mut index = 0;
                        (parts, outside) = (0, Vec::new());
                        ui.painter().for_each_shape(|clipped| {
                            if index > first.0 {
                                parts += 1;
                                let seen = clipped.shape.visual_bounding_rect().intersect(clipped.clip_rect);
                                if !seen.is_finite() || seen.is_positive() && !tile.contains_rect(seen) {
                                    outside.push(seen);
                                }
                            }
                            index += 1;
                        });
                    });
                });
                assert!(parts > 12 && outside.is_empty(), "{art:?} at {size:?}: {parts} parts, outside {outside:?}");
            }
        }
    }
}
