//! The pictures of the parts beside processor and graphics card: memory, drives, the way to the internet, the
//! battery, the current from the wall, the screen, the data of the day, and what runs. `tile_art` says when they
//! are to be seen and how fast they move.

use std::f32::consts::{PI, TAU};

use egui::{pos2, vec2, Mesh, Painter, Pos2, Rect, Shape, StrokeKind, Vec2};

use crate::theme::*;
use crate::tile_art::{along, bright, contacts, edge_light, Tile, Words, SMALL};

/// Where a part stands that is `form` times as wide as it is high: on the right of the words, or in front of them.
fn stage(tile: &Tile, form: f32) -> Rect {
    let (w, h) = (tile.rect.width(), tile.rect.height());
    let (wide, x) = match tile.words {
        Words::From(x) => ((h * 0.72 * form).min((x - 14.0).max(8.0)), x * 0.5),
        Words::Left | Words::Over => {
            let wide = (h * 0.74 * form).min(w * 0.60);
            (wide, if w < 220.0 { (w - wide * 0.5 - 9.0).max(w * 0.56) } else { w * 0.62 })
        }
    };
    Rect::from_center_size(pos2(tile.rect.left() + x, tile.rect.center().y), vec2(wide, wide / form))
}

/// The same for a long part such as a module of memory. Where the words stand on the right of it, it goes on
/// behind them.
fn long_stage(tile: &Tile, form: f32) -> Rect {
    let Words::From(x) = tile.words else { return stage(tile, form) };
    let high = (tile.rect.height() * 0.56).min(x * 0.62);
    Rect::from_min_size(pos2(tile.rect.left() + 9.0, tile.rect.center().y - high / 2.0 - 1.0), vec2((tile.rect.width() - 18.0).max(high), high))
}

/// The body of a part; what lies behind it does not shine through.
fn case(p: &Painter, rect: Rect, round: f32, tile: &Tile) {
    p.rect_filled(rect, round, tile.ground.gamma_multiply(0.9));
    p.rect_filled(rect, round, tile.color.gamma_multiply(0.14));
    p.rect_stroke(rect, round, stroke(1.2, tile.color.gamma_multiply(0.8)), StrokeKind::Inside);
}

/// A chip on a board with so many small fields in it, which light up as the part works.
fn chip(p: &Painter, place: Rect, [columns, rows]: [i32; 2], tile: &Tile, turn: f32) {
    p.rect_filled(place, 1.5, tile.ground.gamma_multiply(0.9));
    p.rect_filled(place, 1.5, tile.color.gamma_multiply(0.20));
    p.rect_stroke(place, 1.5, stroke(1.0, tile.color.gamma_multiply(0.65)), StrokeKind::Inside);
    let room = place.shrink(place.height() * 0.14);
    let field = vec2(room.width() / columns as f32, room.height() / rows as f32);
    for n in 0..columns * rows {
        let busy = 0.5 + 0.5 * (turn * 6.0 + n as f32 * 2.3 + place.left() * 0.7).sin();
        let at = room.min + vec2((n % columns) as f32 * field.x, (n / columns) as f32 * field.y);
        p.rect_filled(Rect::from_min_size(at, field).shrink(0.6), 0.5, tile.color.gamma_multiply(0.14 + 0.70 * busy * tile.load.clamp(0.0, 1.0).sqrt()));
    }
}

/// A module of memory: as much of its chips is lit as is full, and what is read and written runs between them
/// and the contacts.
pub fn memory(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { color, load, words, .. } = *tile;
    let board = long_stage(tile, 3.0);
    let (wide, high) = (board.width(), board.height());
    contacts(p, board, color, 0.03..=0.97, Some(0.56));
    case(p, board, 2.5, tile);
    let count = ((wide - 8.0) / (high * 0.46 + 2.0)).floor().clamp(3.0, 14.0);
    let step = (wide - 8.0) / count;
    for n in 0..count as i32 {
        let place = Rect::from_min_size(pos2(board.left() + 5.0 + step * n as f32, board.top() + high * 0.20), vec2((step - 2.0).max(1.0), high * 0.48));
        let full = (load.clamp(0.0, 1.0) * count - n as f32).clamp(0.0, 1.0);
        let busy = 0.72 + 0.28 * (turn * 5.0 + n as f32 * 1.9).sin();
        p.rect_filled(place, 1.2, color.gamma_multiply(0.14 + 0.66 * full * busy));
        p.rect_stroke(place, 1.2, stroke(0.9, color.gamma_multiply(0.5)), StrokeKind::Inside);
        // one chip is written, the next one is read
        let way = (turn * 1.3 + n as f32 * 0.43) % 1.5;
        if full > 0.0 && way <= 1.0 {
            let from = board.bottom() + 2.0;
            let share = if n % 2 == 0 { way } else { 1.0 - way };
            p.circle_filled(pos2(place.center().x, from + (place.bottom() - from) * share), 1.3, bright(color));
        }
    }
    edge_light(p, board, color, turn, if matches!(words, Words::From(_)) { 0.0..=0.34 } else { 0.50..=1.0 });
}

/// A drive without moving parts: what is read runs to the plug on the upper lane, what is written away from it
/// on the lower one.
pub fn ssd(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { color, load, .. } = *tile;
    let board = long_stage(tile, 3.0);
    let high = board.height();
    let middle = board.center().y;
    case(p, board, 2.0, tile);
    for n in [0, 1, 2, 4] {
        let y = board.top() + high * (0.20 + 0.15 * n as f32);
        p.line_segment([pos2(board.left() + 1.0, y), pos2(board.left() + 5.0, y)], stroke(1.4, color.gamma_multiply(0.75)));
    }
    // the hole for the screw
    p.circle_stroke(pos2(board.right() - high * 0.13, middle), high * 0.09, stroke(1.0, color.gamma_multiply(0.6)));
    for (n, way) in [-1.0, 1.0].into_iter().enumerate() {
        let y = middle + way * high * 0.40;
        let lane = [pos2(board.left() + 5.0, y), pos2(board.right() - 3.0, y)];
        p.line_segment(lane, stroke(0.9, color.gamma_multiply(0.35)));
        for packet in 0..4 {
            let head = (turn * 0.9 + n as f32 * 0.17 + packet as f32 * 0.27) % 1.08;
            if load > packet as f32 * 0.25 && head <= 1.0 {
                let at = along(&lane, if n == 0 { 1.0 - head } else { head });
                p.rect_filled(Rect::from_center_size(at, vec2(5.0, 1.8)), 0.9, bright(color));
            }
        }
    }
    let side = high * 0.48;
    let first = board.left() + 8.0;
    chip(p, Rect::from_min_size(pos2(first, middle - side / 2.0), Vec2::splat(side)), [2, 2], tile, turn);
    let wide = high * 0.74;
    let mut left = first + side + high * 0.14;
    while left + wide < board.right() - high * 0.24 {
        chip(p, Rect::from_min_size(pos2(left, middle - high * 0.29), vec2(wide, high * 0.58)), [4, 2], tile, turn);
        left += wide + high * 0.12;
    }
}

/// A hard disk: its platter turns, and the arm looks for the data.
pub fn hard_disk(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { color, load, .. } = *tile;
    let body = stage(tile, 1.0);
    let side = body.width();
    case(p, body, side * 0.08, tile);
    for corner in [body.left_top(), body.right_top(), body.right_bottom(), body.left_bottom()] {
        p.circle_filled(corner + (body.center() - corner) * 0.15, side * 0.025, color.gamma_multiply(0.7));
    }
    let middle = body.center() - Vec2::splat(side * 0.03);
    let radius = side * 0.40;
    p.circle_filled(middle, radius, color.gamma_multiply(0.16));
    p.circle_stroke(middle, radius, stroke(1.1, color.gamma_multiply(0.75)));
    for ring in [0.80, 0.60, 0.42] {
        p.circle_stroke(middle, radius * ring, stroke(0.8, color.gamma_multiply(0.28)));
    }
    // two lights on the platter show that it turns
    for (half, ring) in [0.0, PI].into_iter().flat_map(|half| [0.90, 0.70, 0.50].map(|ring| (half, ring))) {
        let from = turn * 7.0 + half;
        let bow = (0..=5).map(|part| middle + radius * ring * Vec2::angled(from + part as f32 * 0.13));
        p.add(Shape::line(bow.collect(), stroke(radius * 0.15, color.gamma_multiply(0.42))));
    }
    p.circle_filled(middle, radius * 0.20, color.gamma_multiply(0.85));
    let pivot = body.right_bottom() - Vec2::splat(side * 0.15);
    let swing = 0.22 * (turn * 3.1).sin() * (turn * 1.3).cos() * (0.25 + 0.75 * load);
    let tip = pivot + side * 0.44 * Vec2::angled((middle - pivot).angle() + 0.30 + swing);
    p.line_segment([pivot, tip], stroke((side * 0.05).max(1.4), bright(color)));
    p.circle_filled(pivot, side * 0.065, bright(color));
    p.circle_filled(tip, side * 0.035, bright(color));
}

/// A line that leaves `from` flat and comes to `to` in a bow.
fn bow(from: Pos2, knee: Pos2, to: Pos2) -> Vec<Pos2> {
    (0..=9).map(|part| part as f32 / 9.0).map(|share| from.lerp(knee, share).lerp(knee.lerp(to, share), share)).collect()
}

/// The world turns, and data runs to it and from it: what is loaded in green, what is sent in blue.
pub fn internet(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { rect, color, load, second, .. } = *tile;
    let place = stage(tile, 1.0);
    let (middle, radius) = (place.center(), place.width() / 2.0);
    let edge = |x: f32, y: f32| rect.min + rect.size() * vec2(x, y);
    let on = |degrees: f32| middle + (radius + 1.0) * Vec2::angled(degrees.to_radians());
    let ways = [(edge(1.0, 0.15), on(-40.0), true), (edge(0.0, 0.86), on(140.0), true), (on(40.0), edge(1.0, 0.85), false), (on(220.0), edge(0.0, 0.14), false)];
    for (n, (from, to, comes)) in ways.into_iter().enumerate() {
        let (share, ink) = if comes { (load, GREEN) } else { (second, BLUE) };
        let way = if comes { bow(from, pos2(to.x, from.y), to) } else { bow(from, pos2(from.x, to.y), to) };
        p.add(Shape::line(way.clone(), stroke(1.0, lerp_color(color, ink, 0.6).gamma_multiply(0.42))));
        for packet in 0..3 {
            let head = (turn * 1.1 + n as f32 * 0.29 + packet as f32 * 0.36) % 1.08;
            if share > packet as f32 * 0.33 && head <= 1.0 {
                p.circle_filled(along(&way, head), 1.7, bright(ink));
            }
        }
    }
    p.circle_filled(middle, radius, tile.ground.gamma_multiply(0.9));
    p.circle_filled(middle, radius, color.gamma_multiply(0.15));
    p.circle_stroke(middle, radius, stroke(1.2, color.gamma_multiply(0.85)));
    for high in [-0.52_f32, 0.0, 0.52] {
        let half = vec2(radius * (1.0 - high * high).sqrt(), 0.0);
        let at = middle + vec2(0.0, high * radius);
        p.line_segment([at - half, at + half], stroke(0.9, color.gamma_multiply(0.38)));
    }
    // how far it has turned, in radians
    let turned = turn * 0.7;
    for n in 0..4 {
        let long = (turned + n as f32 * PI / 4.0) % PI - PI / 2.0;
        let line = (0..=10).map(|part| (part as f32 / 10.0 - 0.5) * PI).map(|lat| middle + radius * vec2(long.sin() * lat.cos(), lat.sin()));
        p.add(Shape::line(line.collect(), stroke(1.0, color.gamma_multiply(0.18 + 0.50 * long.cos()))));
    }
    for (n, lat) in [-0.45_f32, 0.22, 0.62, -0.12, 0.44, -0.72].into_iter().enumerate() {
        let long = turned + n as f32 * 1.37;
        if long.cos() > 0.0 {
            p.circle_filled(middle + radius * vec2(long.sin() * lat.cos(), lat.sin()), (radius * 0.07).clamp(1.1, 2.2), bright(color).gamma_multiply(0.35 + 0.65 * long.cos()));
        }
    }
}

/// A battery as full as it is. While it is charged, energy runs in along its line; while it is used, it runs out.
pub fn battery(p: &Painter, tile: &Tile, turn: f32) {
    const PARTS: u32 = 16;
    let Tile { rect, color, load, second, ground, .. } = *tile;
    let body = stage(tile, 1.75);
    let high = body.height();
    let middle = body.center();
    let cap = Rect::from_min_size(pos2(body.right(), middle.y - high * 0.19), vec2(high * 0.10, high * 0.38));
    let line = [pos2(rect.right() - 1.0, middle.y), pos2(cap.right(), middle.y)];
    p.line_segment(line, stroke(1.2, color.gamma_multiply(0.45)));
    p.rect_filled(cap, 1.0, color.gamma_multiply(0.8));
    case(p, body, high * 0.14, tile);

    // what is in it moves a little, like water
    let inner = body.shrink(high * 0.11);
    let (level, ink) = (inner.left() + inner.width() * load.clamp(0.04, 1.0), color.gamma_multiply(0.62));
    let mut full = Mesh::default();
    let mut surface = Vec::new();
    for part in 0..=PARTS {
        let share = part as f32 / PARTS as f32;
        let y = inner.top() + inner.height() * share;
        let x = (level + high * 0.035 * (turn * 5.0 + share * TAU).sin()).clamp(inner.left() + 0.5, inner.right());
        surface.push(pos2(x, y));
        full.colored_vertex(pos2(inner.left(), y), ink);
        full.colored_vertex(pos2(x, y), ink);
        if part > 0 {
            let at = part * 2;
            full.add_triangle(at - 2, at - 1, at);
            full.add_triangle(at - 1, at + 1, at);
        }
    }
    p.add(Shape::mesh(full));
    p.add(Shape::line(surface, stroke(1.6, bright(color).gamma_multiply(0.8))));
    for quarter in 1..4 {
        let x = inner.left() + inner.width() * quarter as f32 / 4.0;
        p.line_segment([pos2(x, inner.top()), pos2(x, inner.bottom())], stroke(1.2, ground.gamma_multiply(0.75)));
    }
    if second != 0.0 {
        let way = [line[0], pos2(inner.left() + 2.0, middle.y)];
        for spark in 0..5 {
            let head = (turn * 0.9 + spark as f32 * 0.2) % 1.0;
            let at = along(&way, if second > 0.0 { head } else { 1.0 - head });
            p.circle_filled(at, (high * 0.055).clamp(1.2, 2.2), bright(color).gamma_multiply((PI * head).sin().max(0.15)));
        }
    }
    if second > 0.0 {
        let bolt = [(0.06, -0.30), (-0.13, 0.05), (0.00, 0.05), (-0.06, 0.30), (0.13, -0.05), (0.00, -0.05)].map(|(x, y)| middle + vec2(x, y) * high);
        for half in bolt.chunks(3) {
            p.add(Shape::convex_polygon(half.to_vec(), bright(color), egui::Stroke::NONE));
        }
    }
}

/// A socket, and the current that swings fifty times a second, slowed down. Without current the line is flat.
pub fn mains(p: &Painter, tile: &Tile, turn: f32) {
    const PARTS: usize = 48;
    let Tile { rect, color, load, .. } = *tile;
    let body = stage(tile, 1.0);
    let (middle, radius) = (body.center(), body.width() / 2.0);
    let swing = rect.height() * if load > 0.0 { 0.27 } else { 0.0 };
    for (shift, strength) in [(0.0, 0.70), (TAU / 3.0, 0.32), (TAU * 2.0 / 3.0, 0.20)] {
        let wave: Vec<Pos2> = (0..=PARTS)
            .map(|part| rect.width() * part as f32 / PARTS as f32)
            .map(|x| pos2(rect.left() + x, middle.y + swing * (x / rect.height() * 3.4 - turn * 5.0 + shift).sin()))
            .collect();
        if shift == 0.0 {
            let head = (turn * 0.8) % 1.2;
            for step in 0..5 {
                let share = head - step as f32 * 0.02;
                if load > 0.0 && (0.0..=1.0).contains(&share) {
                    p.circle_filled(along(&wave, share), 2.0 - 0.3 * step as f32, bright(color).gamma_multiply(0.9 - 0.17 * step as f32));
                }
            }
        }
        p.add(Shape::line(wave, stroke(1.3, color.gamma_multiply(strength))));
    }
    p.circle_filled(middle, radius, tile.ground.gamma_multiply(0.9));
    p.circle_filled(middle, radius, color.gamma_multiply(0.15));
    p.circle_stroke(middle, radius, stroke(1.2, color.gamma_multiply(0.85)));
    p.circle_stroke(middle, radius * 0.76, stroke(0.9, color.gamma_multiply(0.4)));
    for side in [-1.0, 1.0] {
        p.circle_filled(middle + vec2(side * radius * 0.34, 0.0), radius * 0.13, bright(color));
        p.rect_filled(Rect::from_center_size(middle + vec2(0.0, side * radius * 0.76), vec2(radius * 0.26, radius * 0.16)), 0.8, color.gamma_multiply(0.75));
    }
}

/// A screen, and a flight through what is drawn on it.
pub fn screen(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { color, .. } = *tile;
    let place = stage(tile, 1.45);
    let glass = place.with_max_y(place.bottom() - place.height() * 0.15);
    let foot = place.width() * 0.17;
    p.line_segment([glass.center_bottom(), place.center_bottom()], stroke(2.0, color.gamma_multiply(0.7)));
    p.line_segment([place.center_bottom() - vec2(foot, 0.0), place.center_bottom() + vec2(foot, 0.0)], stroke(1.8, color.gamma_multiply(0.7)));
    case(p, glass, 3.0, tile);
    let p = &p.with_clip_rect(glass.shrink(1.5).intersect(p.clip_rect()));
    let middle = glass.center();
    for n in 0..5 {
        let near = ((turn * 0.45 + n as f32 / 5.0) % 1.0).powf(1.8) * 1.15;
        p.rect_stroke(Rect::from_center_size(middle, glass.size() * near), 1.0, stroke(0.6 + near, color.gamma_multiply(0.12 + 0.62 * near.min(1.0))), StrokeKind::Middle);
    }
    for n in 0..9 {
        let near = ((turn * 0.6 + n as f32 * 0.37) % 1.0).powi(2);
        let toward = Vec2::angled(n as f32 * 2.4) * glass.size() * 0.62;
        p.circle_filled(middle + toward * near, 0.5 + 1.2 * near, bright(color).gamma_multiply(0.25 + 0.75 * near));
    }
    let arm = glass.height() * 0.07;
    p.line_segment([middle - vec2(arm, 0.0), middle + vec2(arm, 0.0)], stroke(1.0, bright(color)));
    p.line_segment([middle - vec2(0.0, arm), middle + vec2(0.0, arm)], stroke(1.0, bright(color)));
}

/// What was loaded falls into the tray, what was sent leaves it.
pub fn data(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { color, .. } = *tile;
    let place = stage(tile, 1.30);
    let (wide, high) = (place.width(), place.height());
    let at = |x: f32, y: f32| place.min + vec2(wide * x, high * y);
    let tray = [at(0.02, 0.62), at(0.02, 0.96), at(0.98, 0.96), at(0.98, 0.62)];
    p.rect_filled(Rect::from_min_max(at(0.05, 0.80), at(0.95, 0.93)), 1.5, color.gamma_multiply(0.30 + 0.14 * (turn * 4.0).sin()));
    p.add(Shape::line(tray.to_vec(), stroke(1.8, color.gamma_multiply(0.8))));
    for (x, ink, falls) in [(0.30, GREEN, true), (0.70, BLUE, false)] {
        p.line_segment([at(x, 0.04), at(x, 0.74)], stroke(0.9, ink.gamma_multiply(0.22)));
        for n in 0..4 {
            let share = (turn * 0.6 + n as f32 / 4.0) % 1.0;
            let (y, point) = if falls { (0.02 + 0.72 * share, 1.0) } else { (0.76 - 0.72 * share, -1.0) };
            let tip = at(x, y);
            let wing = vec2(wide * 0.10, -point * high * 0.10);
            let arrow = vec![tip + vec2(-wing.x, wing.y), tip, tip + wing];
            p.add(Shape::line(arrow, stroke(2.0, bright(ink).gamma_multiply((PI * share).sin().max(0.0) * 0.9))));
        }
    }
}

/// The list of what runs, which never stands still.
pub fn tasks(p: &Painter, tile: &Tile, turn: f32) {
    const LINES: i32 = 6;
    let Tile { color, load, .. } = *tile;
    let window = stage(tile, 1.25);
    let high = window.height();
    case(p, window, 3.0, tile);
    let bar = window.top() + high * 0.17;
    p.line_segment([pos2(window.left() + 1.0, bar), pos2(window.right() - 1.0, bar)], stroke(1.0, color.gamma_multiply(0.5)));
    for n in 0..3 {
        p.circle_filled(pos2(window.left() + high * (0.11 + 0.11 * n as f32), window.top() + high * 0.09), high * 0.032, color.gamma_multiply(0.8));
    }
    let inside = window.with_min_y(bar).shrink2(vec2(high * 0.09, 1.5));
    let p = &p.with_clip_rect(inside.intersect(p.clip_rect()));
    let step = inside.height() / (LINES - 1) as f32;
    for n in 0..LINES {
        let y = inside.top() + ((n as f32 - turn * 0.7).rem_euclid(LINES as f32) - 0.5) * step;
        let breath = 0.5 + 0.5 * (turn * 4.0 + n as f32 * 1.7).sin();
        let long = 0.30 + 0.40 * (n as f32 * 2.7).sin().abs() + 0.25 * breath * load.clamp(0.0, 1.0);
        p.circle_filled(pos2(inside.left() + 2.0, y), (step * 0.17).min(2.0), bright(color));
        let line = Rect::from_min_size(pos2(inside.left() + 6.5, y - step * 0.14), vec2((inside.width() - 7.0) * long, step * 0.28));
        p.rect_filled(line, 1.0, color.gamma_multiply(0.35 + 0.45 * breath));
    }
}

// ---- in the cell of a table --------------------------------------------------------------------

/// A module over the whole cell: its first chips stand free, the others behind the number.
pub fn small_memory(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { rect, color, load, .. } = *tile;
    let high = rect.height().min(SMALL);
    let board = Rect::from_center_size(rect.center() - vec2(0.0, 1.5), vec2(rect.width() - 1.0, high - 4.0));
    p.rect_stroke(board, 2.0, stroke(1.0, color.gamma_multiply(0.55)), StrokeKind::Inside);
    let mut x = board.left() + 3.0;
    while x < board.right() - 3.0 {
        p.rect_filled(Rect::from_min_size(pos2(x, board.bottom()), vec2(1.8, 2.4)), 0.0, color.gamma_multiply(0.5));
        x += 3.4;
    }
    let step = board.height() * 0.62;
    let count = ((board.width() - 4.0) / step).floor().max(1.0);
    for n in 0..count as i32 {
        let place = Rect::from_min_size(pos2(board.left() + 3.0 + step * n as f32, board.top() + board.height() * 0.20), vec2(step - 1.6, board.height() * 0.60));
        // most programs take little of it: a little is to be seen, too
        let full = (load.clamp(0.0, 1.0).sqrt() * count - n as f32).clamp(0.0, 1.0);
        let busy = 0.65 + 0.35 * (turn * 5.0 + n as f32 * 1.9).sin();
        let free = if n < 2 { 1.0 } else { 0.42 };
        p.rect_filled(place, 0.8, color.gamma_multiply((0.18 + 0.62 * full * busy) * free));
        p.rect_stroke(place, 0.8, stroke(0.8, color.gamma_multiply(0.6 * free)), StrokeKind::Inside);
    }
}

/// Two lines that run on above and below the number: what comes in on the upper one, what goes out on the lower
/// one. No light passes behind the number.
fn small_lanes(p: &Painter, tile: &Tile, from: f32, high: f32, turn: f32) {
    let y = tile.rect.center().y;
    for (n, way) in [-1.0, 1.0].into_iter().enumerate() {
        let (near, far) = (y + way * high * 0.13, y + way * high * 0.37);
        let track = [pos2(from, near), pos2(from + 3.0, near), pos2(from + 3.0 + high * 0.24, far), pos2(tile.rect.right() - 1.0, far)];
        p.add(Shape::line(track.to_vec(), stroke(1.0, tile.color.gamma_multiply(0.42))));
        for light in 0..2 {
            let head = (turn * 0.8 + n as f32 * 0.31 + light as f32 * 0.62) % 1.24;
            if tile.load > 0.0 && head <= 1.0 {
                p.circle_filled(along(&track, if n == 0 { 1.0 - head } else { head }), 1.3, bright(tile.color));
            }
        }
    }
}

pub fn small_drive(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { rect, color, .. } = *tile;
    let high = rect.height().min(SMALL);
    let y = rect.center().y;
    for n in -1..=1 {
        let at = y + n as f32 * high * 0.19;
        p.line_segment([pos2(rect.left() + 1.0, at), pos2(rect.left() + 4.5, at)], stroke(1.2, color.gamma_multiply(0.75)));
    }
    let side = high * 0.56;
    let body = Rect::from_center_size(pos2(rect.left() + 5.5 + side / 2.0, y), Vec2::splat(side));
    small_lanes(p, tile, body.right(), high, turn);
    chip(p, body, [2, 2], tile, turn);
}

pub fn small_internet(p: &Painter, tile: &Tile, turn: f32) {
    let Tile { rect, color, ground, .. } = *tile;
    let high = rect.height().min(SMALL);
    let radius = high * 0.36;
    let middle = pos2(rect.left() + 3.0 + radius, rect.center().y);
    small_lanes(p, tile, middle.x + radius, high, turn);
    p.circle_filled(middle, radius, ground);
    p.circle_filled(middle, radius, color.gamma_multiply(0.20));
    p.circle_stroke(middle, radius, stroke(1.1, color.gamma_multiply(0.95)));
    p.line_segment([middle - vec2(radius, 0.0), middle + vec2(radius, 0.0)], stroke(0.8, color.gamma_multiply(0.5)));
    for n in 0..3 {
        let long = (turn * 1.1 + n as f32 * PI / 3.0) % PI - PI / 2.0;
        let line = (0..=6).map(|part| (part as f32 / 6.0 - 0.5) * PI).map(|lat| middle + radius * vec2(long.sin() * lat.cos(), lat.sin()));
        p.add(Shape::line(line.collect(), stroke(0.9, color.gamma_multiply(0.25 + 0.55 * long.cos()))));
    }
}
