//! What comes up behind the words of a tile while the pointer is on it: the part the tile is about, such as the
//! processor with the tracks of its board or a graphics card with its fans, in the colour of their maker. The
//! busier they are, the faster it all moves. The words stay in front: the picture fades towards them, and they
//! get a dark edge. The other parts are drawn in `part_art`.

use std::f32::consts::TAU;
use std::ops::RangeInclusive;
use std::time::Duration;

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Mesh, Painter, Pos2, Rect, Shape, Ui, Vec2};

use crate::part_art as parts;
use crate::theme::*;

/// The colour of the maker on the card, and in the words of the title.
pub const TINT: f32 = 0.08;
/// Seconds until the picture is there.
const RISING_S: f32 = 0.22;
/// Roundness of a tile.
const CORNER: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Art {
    Processor,
    Card,
    Memory,
    Ssd,
    HardDisk,
    Internet,
    Battery,
    /// The current from the wall.
    Mains,
    Screen,
    /// What was loaded and sent.
    Data,
    /// What runs.
    Tasks,
}

/// Where the words of a tile stand. The picture keeps to the other side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Words {
    Left,
    /// From the left over nearly the whole width.
    Over,
    /// From this far behind the left edge on.
    From(f32),
}

/// A tile with the colour of its maker and of its paper, and how busy the part is, 0 to 1.
#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub rect: Rect,
    pub color: Color32,
    pub ground: Color32,
    pub load: f32,
    /// See `Picture`.
    pub second: f32,
    pub words: Words,
}

/// What a tile shows under the pointer, in which colour, and how it moves.
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub art: Art,
    pub color: Color32,
    /// How busy or how full the part is, 0 to 1.
    load: f32,
    /// What is sent beside what is loaded, 0 to 1. Of a battery: above 0 while it is charged, below while it is used.
    second: f32,
    pace: f32,
}

/// How much a speed is for a picture: a thousand bytes a second are hardly anything, a hundred million are all.
pub fn of_speed(bytes_ps: f64) -> f32 {
    ((1.0 + bytes_ps.max(0.0) / 1000.0).log10() / 5.0).min(1.0) as f32
}

impl Picture {
    /// Of a part that moves the faster the busier it is.
    pub fn new(art: Art, color: Color32, load: f32) -> Picture {
        let load = if load.is_finite() { load.clamp(0.0, 1.0) } else { 0.0 };
        Picture { art, color, load, second: 0.0, pace: 0.25 + load }
    }

    /// What is loaded and sent now, in bytes per second.
    pub fn of_traffic(color: Color32, down: f64, up: f64) -> Picture {
        let (load, second) = (of_speed(down), of_speed(up));
        Picture { art: Art::Internet, color, load, second, pace: 0.25 + load.max(second) }
    }

    /// `flow`: the watts that run into it, or out of it when they are below 0. A battery that rests hardly moves.
    pub fn of_battery(color: Color32, level: f32, flow: f32) -> Picture {
        let second = if flow.abs() < 0.05 { 0.0 } else { flow.signum() * (flow.abs() / 60.0).clamp(0.1, 1.0) };
        Picture { second, pace: if second == 0.0 { 0.12 } else { 0.45 + 0.6 * second.abs() }, ..Picture::new(Art::Battery, color, level) }
    }

    /// How full something is says nothing about how much happens in it.
    pub fn at_pace(self, pace: f32) -> Picture {
        Picture { pace, ..self }
    }

    pub fn draw(&self, painter: &Painter, rect: Rect, ground: Color32, words: Words, show: Show) {
        self.art.draw(painter, &Tile { rect, color: self.color, ground, load: self.load, second: self.second, words }, show);
    }
}

/// How much of the picture is to be seen, 0 to 1, and how far its parts have moved.
#[derive(Clone, Copy, Debug, Default)]
pub struct Show {
    pub shown: f32,
    turn: f32,
}

/// For a tile that stands for a whole part of the PC.
pub fn follow(ui: &Ui, id: Id, pointed: bool, picture: &Picture) -> Show {
    follow_at(ui, id, pointed, picture.pace)
}

/// For a line about one program, which mostly takes little. What it does not use stands still.
pub fn follow_line(ui: &Ui, id: Id, pointed: bool, load: f32) -> Show {
    follow_at(ui, id, pointed, if load < 0.0005 { 0.0 } else { 0.2 + load.min(1.0).sqrt() })
}

/// Follows the pointer. New pictures are asked for only while there is something that moves.
fn follow_at(ui: &Ui, id: Id, pointed: bool, pace: f32) -> Show {
    /// Time between two pictures, and where the processor has to fill every pixel itself.
    const PACE_MS: [u64; 2] = [41, 200];
    /// A pointer that lies still for so long is only parked there: the picture stands still and costs nothing.
    const PARKED_S: f32 = 8.0;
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
    if pace <= 0.0 || ctx.input(|i| i.pointer.time_since_last_movement()) > PARKED_S {
        ctx.data_mut(|d| d.insert_temp(key, (now, turned)));
        return Show { shown, turn: turned };
    }
    let turn = turned + (now - before).clamp(0.0, 0.25) as f32 * pace;
    ctx.data_mut(|d| d.insert_temp(key, (now, turn)));
    repaint_in(ctx, Duration::from_millis(PACE_MS[usize::from(drawn_by_cpu())]));
    Show { shown, turn }
}

impl Art {
    pub fn draw(self, painter: &Painter, tile: &Tile, show: Show) {
        if show.shown <= 0.0 {
            return;
        }
        let mut p = painter.with_clip_rect(tile.rect.shrink(1.0).intersect(painter.clip_rect()));
        p.multiply_opacity(show.shown);
        match self {
            Art::Processor => processor(&p, tile, show.turn),
            Art::Card => card(&p, tile, show.turn),
            Art::Memory => parts::memory(&p, tile, show.turn),
            Art::Ssd => parts::ssd(&p, tile, show.turn),
            Art::HardDisk => parts::hard_disk(&p, tile, show.turn),
            Art::Internet => parts::internet(&p, tile, show.turn),
            Art::Battery => parts::battery(&p, tile, show.turn),
            Art::Mains => parts::mains(&p, tile, show.turn),
            Art::Screen => parts::screen(&p, tile, show.turn),
            Art::Data => parts::data(&p, tile, show.turn),
            Art::Tasks => parts::tasks(&p, tile, show.turn),
        }
        fade(&p, tile);
    }

    /// In the cell of a table: the part stands on the left, the number on the right and over what leads there.
    pub fn draw_small(self, painter: &Painter, tile: &Tile, show: Show) {
        if show.shown <= 0.0 {
            return;
        }
        let mut p = painter.with_clip_rect(tile.rect.intersect(painter.clip_rect()));
        p.multiply_opacity(show.shown);
        match self {
            Art::Processor => small_processor(&p, tile, show.turn),
            Art::Card => small_card(&p, tile, show.turn),
            Art::Memory => parts::small_memory(&p, tile, show.turn),
            Art::Ssd | Art::HardDisk => parts::small_drive(&p, tile, show.turn),
            Art::Internet => parts::small_internet(&p, tile, show.turn),
            // these never stand in a table
            Art::Battery | Art::Mains | Art::Screen | Art::Data | Art::Tasks => {}
        }
    }
}

/// No small picture is higher than this.
pub const SMALL: f32 = 26.0;

/// A chip, and tracks that run on along the number.
fn small_processor(p: &Painter, tile: &Tile, turn: f32) {
    const CELLS: i32 = 3;
    let Tile { rect, color, ground, load, .. } = *tile;
    let high = rect.height().min(SMALL);
    let side = high * 0.70;
    let middle = pos2(rect.left() + 5.0 + side / 2.0, rect.center().y);
    for (n, off) in [-0.27_f32, 0.0, 0.27].into_iter().enumerate() {
        let leg = off * side;
        for way in [vec2(0.0, -1.0), vec2(0.0, 1.0), vec2(-1.0, 0.0)] {
            let at = middle + way * side * 0.5 + way.rot90().abs() * leg;
            p.line_segment([at, at + way * side * 0.16], stroke(1.0, color.gamma_multiply(0.75)));
        }
        let first = middle + vec2(side * 0.5, leg);
        let bend = first.x + 4.0;
        // the outer two run on above and below the number, with a light on each; no light passes behind it
        if n == 1 {
            p.line_segment([first, pos2(bend, first.y)], stroke(1.0, color.gamma_multiply(0.75)));
            continue;
        }
        let far = middle.y + off * high * 1.35;
        let track = [first, pos2(bend, first.y), pos2(bend + (far - first.y).abs(), far), pos2(rect.right() - 1.0, far)];
        p.add(Shape::line(track.to_vec(), stroke(1.0, color.gamma_multiply(0.42))));
        let head = (turn * 0.8 + n as f32 * 0.31) % 1.3;
        if load > 0.0 && head <= 1.0 {
            p.circle_filled(along(&track, head), 1.3, bright(color));
        }
    }
    let body = Rect::from_center_size(middle, Vec2::splat(side));
    p.rect_filled(body, 2.0, ground);
    p.rect_filled(body, 2.0, color.gamma_multiply(0.22));
    p.rect_stroke(body, 2.0, stroke(1.1, color.gamma_multiply(0.95)), egui::StrokeKind::Inside);
    let room = body.shrink(side * 0.20);
    let cell = room.width() / CELLS as f32;
    for (row, column) in (0..CELLS * CELLS).map(|n| (n / CELLS, n % CELLS)) {
        let busy = 0.5 + 0.5 * (turn * 5.0 + row as f32 * 2.1 + column as f32 * 3.7).sin();
        let place = Rect::from_min_size(room.min + vec2(column as f32, row as f32) * cell, Vec2::splat(cell)).shrink(0.35);
        p.rect_filled(place, 0.0, color.gamma_multiply(0.25 + 0.70 * busy * (0.25 + 0.75 * load.clamp(0.0, 1.0).sqrt())));
    }
}

/// The cell is the card: the first fan stands free, the others turn behind the number.
fn small_card(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { rect, color, .. } = *tile;
    let high = rect.height().min(SMALL);
    let board = Rect::from_center_size(rect.center(), vec2(rect.width() - 1.0, high - 1.0));
    p.rect_stroke(board, 3.0, stroke(1.0, color.gamma_multiply(0.55)), egui::StrokeKind::Inside);
    let radius = high * 0.40;
    let step = 2.0 * radius + 2.0;
    for n in 0..((rect.width() - 3.0) / step) as i32 {
        let middle = pos2(rect.left() + 3.0 + radius + step * n as f32, rect.center().y);
        fan(p, middle, radius, turn, n, 5, color.gamma_multiply(if n == 0 { 1.0 } else { 0.42 }));
    }
}

/// The fan with the number `n`: neighbours turn against each other, as in many cards.
fn fan(p: &Painter, middle: Pos2, radius: f32, turn: f32, n: i32, blades: i32, color: Color32) {
    const PARTS: i32 = 5;
    let way = if n % 2 == 0 { 1.0 } else { -1.0 };
    p.circle_stroke(middle, radius, stroke(1.1, color.gamma_multiply(0.65)));
    for blade in 0..blades {
        let from = turn * 8.0 * way + n as f32 + blade as f32 * TAU / blades as f32;
        let bow = (0..=PARTS).map(|part| part as f32 / PARTS as f32).map(|share| middle + radius * (0.36 + 0.50 * share) * Vec2::angled(from + 0.62 * share * way));
        p.add(Shape::line(bow.collect(), stroke(radius * 0.27, color.gamma_multiply(if blades > 5 { 0.40 } else { 0.55 }))));
    }
    p.circle_filled(middle, radius * 0.24, color.gamma_multiply(0.75));
}

/// The point of a line with corners after this share of its length.
pub fn along(path: &[Pos2], share: f32) -> Pos2 {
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

pub fn bright(color: Color32) -> Color32 {
    if dark() { lerp_color(color, Color32::WHITE, 0.35) } else { lerp_color(color, Color32::BLACK, 0.10) }
}

fn processor(p: &Painter, tile: &Tile, turn: f32) {
    const PINS: i32 = 5;
    const CELLS: i32 = 4;
    let Tile { rect, color, ground, load, words, .. } = *tile;
    let load = load.clamp(0.0, 1.0);
    let (w, h) = (rect.width(), rect.height());
    let (side, x) = match words {
        Words::From(x) => ((h * 0.74).min((x - 20.0).max(8.0)), x * 0.5),
        Words::Left | Words::Over => {
            let side = (h * 0.74).min(w * 0.52);
            // beside the words where the tile is narrow, a little right of the middle where it is wide
            (side, if w < 220.0 { (w - side * 0.5 - 10.0).max(w * 0.60) } else { w * 0.60 })
        }
    };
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

fn card(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { rect, color, words, .. } = *tile;
    let (w, h) = (rect.width(), rect.height());
    let (left, high, step, fans) = match words {
        // the first fan stands in front of the words, the others behind them
        Words::From(x) => {
            let step = (x - 10.0).max(10.0);
            (rect.left() + 12.0, (h * 0.74).min(step * 1.12), step, ((w - 20.0) / step).floor().clamp(2.0, 4.0))
        }
        Words::Left | Words::Over => {
            let high = (h * 0.74).min(w * 0.50);
            let wide = (w * 0.84).min(high * 3.1);
            let fans = (wide / high / 1.02).round().clamp(1.0, 3.0);
            (rect.left() + if w < 220.0 { w - wide - 7.0 } else { w * 0.60 - wide / 2.0 }, high, wide / fans, fans)
        }
    };
    let wide = step * fans;
    let board = Rect::from_min_size(pos2(left, rect.center().y - high / 2.0 - 1.0), vec2(wide, high));
    // the metal that holds it, and the contacts, away from the words
    p.rect_filled(Rect::from_min_max(pos2(left - 5.0, board.top() - 3.0), pos2(left - 2.6, board.bottom() + 5.0)), 0.8, color.gamma_multiply(0.6));
    let words_behind = matches!(words, Words::From(_));
    contacts(p, board, color, if words_behind { 0.06..=0.40 } else { 0.56..=0.94 }, None);
    p.rect_filled(board, 5.0, color.gamma_multiply(0.12));
    p.rect_stroke(board, 5.0, stroke(1.2, color.gamma_multiply(0.75)), egui::StrokeKind::Inside);

    let radius = (high * 0.41).min(step * 0.44);
    for n in 0..fans as i32 {
        fan(p, pos2(left + step * (n as f32 + 0.5), board.center().y), radius, turn, n, 7, color);
        if n > 0 {
            let x = left + step * n as f32;
            p.line_segment([pos2(x + 2.0, board.top() + 2.0), pos2(x - 2.0, board.bottom() - 2.0)], stroke(0.9, color.gamma_multiply(0.4)));
        }
    }
    edge_light(p, board, color, turn, if words_behind { 0.0..=0.34 } else { 0.50..=1.0 });
}

/// The contacts along the lower edge of a board, between these two shares of its width, with a gap at this one.
pub fn contacts(p: &Painter, board: Rect, color: Color32, between: RangeInclusive<f32>, gap: Option<f32>) {
    let at = |share: f32| board.left() + board.width() * share;
    let mut x = at(*between.start());
    while x < at(*between.end()) {
        if gap.is_none_or(|gap| (x + 1.1 - at(gap)).abs() > 3.0) {
            p.rect_filled(Rect::from_min_size(pos2(x, board.bottom()), vec2(2.2, 3.6)), 0.4, color.gamma_multiply(0.55));
        }
        x += 3.4;
    }
}

/// A light that runs along the upper edge of the board, between these two shares of its width: where the
/// title stands there is none.
pub fn edge_light(p: &Painter, board: Rect, color: Color32, turn: f32, between: RangeInclusive<f32>) {
    const PIECES: i32 = 8;
    let head = (turn * 0.9) % 1.5;
    for piece in 0..PIECES {
        let share = head - piece as f32 * 0.05;
        if (0.0..=1.0).contains(&share) {
            let at = between.start() + (between.end() - between.start()) * share;
            let x = board.left() + 5.0 + (board.width() - 10.0) * at;
            p.line_segment([pos2(x - 2.0, board.top() + 0.6), pos2(x + 2.0, board.top() + 0.6)], stroke(1.8, bright(color).gamma_multiply(0.9 - 0.1 * piece as f32)));
        }
    }
}

/// The paper comes back where the words stand.
fn fade(p: &Painter, tile: &Tile) {
    const STEPS: u32 = 24;
    const MOST: f32 = 0.86;
    let (rect, wide) = (tile.rect, tile.rect.width());
    // where the paper is whole, and where nothing of it is left
    let (whole, gone) = match tile.words {
        Words::Left => (0.0, (wide * 0.78).min(130.0)),
        Words::Over => (0.0, wide * 1.2),
        Words::From(x) => (x + 26.0, x - 26.0),
    };
    let (from, to) = if gone > whole { (0.5, gone.min(wide - 0.5)) } else { (gone.max(0.5), wide - 0.5) };
    let mut mesh = Mesh::default();
    for step in 0..=STEPS {
        let x = from + (to - from) * step as f32 / STEPS as f32;
        let share = ((x - gone) / (whole - gone)).clamp(0.0, 1.0);
        let strength = (share * share * (3.0 - 2.0 * share) * 1.6).min(1.0) * MOST;
        // the corners of the tile stay round
        let edge = CORNER - x.min(wide - x).clamp(0.0, CORNER);
        let inset = CORNER - (CORNER * CORNER - edge * edge).sqrt() + 1.0;
        let ink = tile.ground.gamma_multiply(strength);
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

/// For what makes room while the picture is there.
pub fn pale(painter: &Painter, show: Show) -> Painter {
    let mut pale = painter.clone();
    pale.multiply_opacity(1.0 - show.shown);
    pale
}

/// The title of a tile with a picture has the colour of its maker.
pub fn title_ink(color: Color32, show: Show) -> Color32 {
    if dark() { lerp_color(color, Color32::WHITE, 0.30 + 0.25 * show.shown) } else { color }
}

/// Words on a tile. Over a picture they get an edge in the colour of the paper, so that they stand out.
#[allow(clippy::too_many_arguments)]
pub fn words(painter: &Painter, at: Pos2, align: Align2, text: String, font: FontId, color: Color32, ground: Color32, show: Show) -> Rect {
    const AROUND: [Vec2; 8] = [vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0), vec2(0.8, 0.8), vec2(-0.8, 0.8), vec2(0.8, -0.8), vec2(-0.8, -0.8)];
    let galley = painter.layout_no_wrap(text, font, color);
    let rect = align.anchor_size(at, galley.size());
    // on a paper of the user's own every letter is made readable, also those of the edge
    if show.shown > 0.0 && !own_surface() {
        for off in AROUND {
            painter.galley_with_override_text_color(rect.min + off, galley.clone(), ground.gamma_multiply(0.9 * show.shown));
        }
    }
    painter.galley(rect.min, galley, color);
    rect
}

/// All pictures beside each other at the sizes they have on the pages, for a look at them: `PULSE_SAMPLE_ART`.
#[cfg(feature = "samples")]
pub mod gallery {
    use super::*;
    use egui::{Area, Order};

    pub fn show(ctx: &egui::Context) {
        if std::env::var_os("PULSE_SAMPLE_ART").is_none() {
            return;
        }
        let all = [
            (Art::Processor, BLUE, 0.6, 0.0, "CPU"),
            (Art::Card, NV_GREEN, 0.9, 0.0, "GPU T1200"),
            (Art::Memory, PURPLE, 0.62, 0.0, "MEMORY"),
            (Art::Ssd, AMBER, 0.7, 0.0, "DISK"),
            (Art::HardDisk, AMBER, 0.7, 0.0, "HARD DISK"),
            (Art::Internet, CYAN, 0.8, 0.5, "NETWORK"),
            (Art::Battery, GREEN, 0.7, 0.5, "BATTERY"),
            (Art::Battery, ORANGE, 0.35, -0.5, "POWER"),
            (Art::Mains, GREEN, 0.6, 0.0, "POWER"),
            (Art::Screen, GREEN, 0.9, 0.0, "FPS"),
            (Art::Data, TEAL, 0.0, 0.0, "DATA TODAY"),
            (Art::Tasks, TEAL, 0.5, 0.0, "SYSTEM"),
        ];
        Area::new(Id::new("art gallery")).order(Order::Foreground).fixed_pos(pos2(0.0, 0.0)).show(ctx, |ui| {
            let painter = ui.painter();
            painter.rect_filled(ctx.screen_rect(), 0.0, BG());
            let show = Show { shown: 1.0, turn: ctx.input(|i| i.time) as f32 * 0.9 };
            let places = [(vec2(158.0, 66.0), Words::Left), (vec2(98.0, 52.0), Words::Left), (vec2(190.0, 104.0), Words::From(74.0)), (vec2(172.0, 48.0), Words::Over)];
            for (n, (art, color, load, second, title)) in all.into_iter().enumerate() {
                let (mut x, y) = (10.0 + (n % 2) as f32 * 750.0, 10.0 + (n / 2) as f32 * 112.0);
                let ground = lerp_color(CARD().to_opaque(), color, TINT);
                for (size, place) in places {
                    let rect = Rect::from_min_size(pos2(x, y), size);
                    painter.rect_filled(rect, CORNER, ground);
                    art.draw(painter, &Tile { rect, color, ground, load, second, words: place }, show);
                    let left = rect.left() + match place {
                        Words::From(from) => from,
                        Words::Left => 9.0,
                        Words::Over => 42.0,
                    };
                    let write = |down: f32, text: &str, size: f32, ink: Color32| words(painter, pos2(left, rect.top() + down), Align2::LEFT_CENTER, text.to_owned(), FontId::proportional(size), ink, ground, show);
                    write(10.0, title, 9.5, title_ink(color, show));
                    write(28.0, "64%", 18.0, TEXT());
                    if size.y > 60.0 {
                        write(46.0, "20.1 / 31.7 GiB", 9.5, TEXT());
                    }
                    x += size.x + 10.0;
                }
                let cell = Rect::from_min_size(pos2(x, y), vec2(70.0, 20.0));
                painter.rect_filled(cell, 4.0, ground);
                art.draw_small(painter, &Tile { rect: cell, color, ground, load: load * 0.3, second, words: Words::Left }, show);
                words(painter, cell.right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER, "412 MiB".to_owned(), FontId::monospace(11.0), TEXT(), ground, show);
            }
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Art; 11] =
        [Art::Processor, Art::Card, Art::Memory, Art::Ssd, Art::HardDisk, Art::Internet, Art::Battery, Art::Mains, Art::Screen, Art::Data, Art::Tasks];

    #[test]
    fn a_picture_moves_as_fast_as_its_part() {
        let pace = |load: f32| Picture::new(Art::Ssd, AMBER, load).pace;
        assert!(pace(0.0) > 0.0 && pace(1.0) > pace(0.2) && pace(7.0) == pace(1.0) && pace(f32::NAN) == pace(0.0));
        assert_eq!([0.0, -5.0, 1e9].map(of_speed), [0.0, 0.0, 1.0]);
        assert!(of_speed(1e3) < 0.1 && (0.5..0.7).contains(&of_speed(1e6)));
        let battery = |flow: f32| Picture::of_battery(GREEN, 0.5, flow);
        assert!(battery(30.0).second > 0.0 && battery(-30.0).second < 0.0 && battery(0.01).second == 0.0);
        assert!(battery(0.0).pace < battery(-5.0).pace && battery(-5.0).pace < battery(-60.0).pace);
    }

    #[test]
    fn a_light_runs_from_end_to_end() {
        let track = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 30.0)];
        assert_eq!([0.0, 0.25, 0.5, 1.0].map(|share| along(&track, share)), [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0), pos2(10.0, 30.0)]);
    }

    /// How many parts were drawn, and which of them are to be seen outside of the tile.
    fn painted(size: Vec2, draw: impl Fn(&Painter, Rect)) -> (usize, Vec<Rect>) {
        let (mut parts, mut outside) = (0, Vec::new());
        let _ = egui::Context::default().run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let tile = Rect::from_min_size(ui.cursor().min, size);
                let first = ui.painter().add(Shape::Noop);
                draw(ui.painter(), tile);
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
        (parts, outside)
    }

    const SHOWN: Show = Show { shown: 1.0, turn: 3.3 };

    #[test]
    fn a_picture_stays_on_its_tile() {
        let sizes = [vec2(30.0, 16.0), vec2(92.0, 52.0), vec2(164.0, 66.0), vec2(300.0, 66.0), vec2(150.0, 150.0), vec2(520.0, 90.0)];
        let ways = [Words::Left, Words::Over, Words::From(30.0), Words::From(74.0)];
        for (art, words) in ways.iter().flat_map(|words| ALL.map(|art| (art, *words))) {
            for size in sizes {
                for second in [0.4, 0.0, -0.4] {
                    let (parts, outside) = painted(size, |painter, rect| art.draw(painter, &Tile { rect, color: BLUE, ground: CARD(), load: 0.7, second, words }, SHOWN));
                    assert!(parts > 8 && outside.is_empty(), "{art:?} {words:?} at {size:?}: {parts} parts, outside {outside:?}");
                }
            }
        }
    }

    #[test]
    fn a_small_picture_stays_in_its_cell() {
        for art in [Art::Processor, Art::Card, Art::Memory, Art::Ssd, Art::Internet] {
            for size in [vec2(47.0, 18.0), vec2(65.0, 20.0), vec2(64.0, 30.0)] {
                let (parts, outside) = painted(size, |painter, rect| art.draw_small(painter, &Tile { rect, color: RED, ground: CARD(), load: 0.1, second: 0.0, words: Words::Left }, SHOWN));
                assert!(parts > 8 && outside.is_empty(), "{art:?} at {size:?}: {parts} parts, outside {outside:?}");
            }
        }
    }
}
