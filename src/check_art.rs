//! The moving drawings of the check: one for every step, and one for every kind of drive. They follow what is
//! really going on: the speaker that plays, the socket that answers, what the battery still holds.

use std::f32::consts::{PI, TAU};

use egui::emath::Rot2;
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, StrokeKind, Vec2};

use crate::drives::{Cache, Kind};
use crate::sockets::{Seen, Speed};
use crate::theme::*;

/// A place to draw on, in units that fit whatever room there is.
struct Board<'a> {
    painter: &'a Painter,
    middle: Pos2,
    unit: f32,
}

impl<'a> Board<'a> {
    /// `size`: how large the drawing is in its own units.
    fn new(painter: &'a Painter, rect: Rect, size: Vec2) -> Board<'a> {
        Board { painter, middle: rect.center(), unit: (rect.width() / size.x).min(rect.height() / size.y) }
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.middle + vec2(x, y) * self.unit
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.at(x, y), vec2(w, h) * self.unit)
    }

    fn round(&self, corner: f32) -> CornerRadius {
        CornerRadius::same((corner * self.unit).clamp(0.0, 60.0) as u8)
    }

    fn fill(&self, rect: Rect, corner: f32, color: Color32) {
        self.painter.rect_filled(rect, self.round(corner), color);
    }

    fn frame(&self, rect: Rect, corner: f32, width: f32, color: Color32) {
        self.painter.rect_stroke(rect, self.round(corner), stroke(width, color), StrokeKind::Inside);
    }

    /// A body with its edge: the look of everything here.
    fn body(&self, rect: Rect, corner: f32, color: Color32) {
        self.fill(rect, corner, over(CARD(), color, 0.12));
        self.frame(rect, corner, 1.4, color.gamma_multiply(0.75));
    }

    fn line(&self, a: Pos2, b: Pos2, width: f32, color: Color32) {
        self.painter.line_segment([a, b], stroke(width, color));
    }

    fn arc(&self, middle: Pos2, radius: f32, from: f32, to: f32, width: f32, color: Color32) {
        let points: Vec<Pos2> = (0..=24).map(|n| middle + radius * self.unit * Vec2::angled(from + (to - from) * n as f32 / 24.0)).collect();
        self.painter.add(Shape::line(points, stroke(width, color)));
    }

    fn words(&self, at: Pos2, anchor: Align2, words: &str, size: f32, color: Color32) {
        self.painter.text(at, anchor, words, FontId::proportional(size), color);
    }
}

/// `color` laid over `below`.
fn over(below: Color32, color: Color32, share: f32) -> Color32 {
    lerp_color(below, color, share)
}

/// Goes from 0 to 1 and back, calmly, once in so many seconds.
fn swing(t: f64, seconds: f64) -> f32 {
    (0.5 - 0.5 * (t / seconds * f64::from(TAU)).cos()) as f32
}

/// From 0 to 1 and then from 0 again.
fn run(t: f64, seconds: f64) -> f32 {
    (t / seconds).rem_euclid(1.0) as f32
}

/// The background of every drawing.
pub fn ground(painter: &Painter, rect: Rect, color: Color32) {
    painter.rect_filled(rect, 12.0, over(CARD(), color, if dark() { 0.05 } else { 0.06 }));
    let painter = painter.with_clip_rect(rect);
    dot_grid(&painter, rect);
    painter.rect_stroke(rect, 12.0, stroke(1.0, color.gamma_multiply(0.28)), StrokeKind::Inside);
}

/// A laptop from the front: the screen, and the base below it.
fn laptop(b: &Board, color: Color32) -> Rect {
    let lid = b.rect(-78.0, -62.0, 156.0, 98.0);
    b.body(lid, 7.0, color);
    let screen = Rect::from_min_max(lid.min + vec2(6.0, 6.0) * b.unit, lid.max - vec2(6.0, 6.0) * b.unit);
    let base = b.rect(-96.0, 39.0, 192.0, 10.0);
    b.body(base, 5.0, color);
    b.fill(b.rect(-18.0, 39.0, 36.0, 3.5), 2.0, color.gamma_multiply(0.45));
    screen
}

// ---- before anything else ---------------------------------------------------------------------------------

/// The inside of a laptop from above; a lens goes from part to part.
pub fn parts(painter: &Painter, rect: Rect, t: f64, color: Color32) {
    let b = Board::new(painter, rect, vec2(260.0, 170.0));
    let base = b.rect(-104.0, -66.0, 208.0, 132.0);
    b.body(base, 9.0, color);
    let places = [(-58.0, -30.0, "processor"), (14.0, -30.0, "graphics"), (70.0, -34.0, "memory"), (66.0, 24.0, "drive"), (-22.0, 40.0, "battery")];
    let (step, share) = ((t / 2.4) as usize % places.len(), run(t, 2.4));
    let near = |n: usize| if n == step { 1.0 } else { 0.0f32 };
    let ink = |n: usize| over(color.gamma_multiply(0.55), TEXT(), near(n) * 0.8);
    for (n, x) in [(0, -58.0), (1, 14.0)] {
        let size = if n == 0 { 34.0 } else { 30.0 };
        b.line(b.at(-22.0, -30.0), b.at(x, -30.0), 3.0, color.gamma_multiply(0.35));
        let chip = b.rect(x - size / 2.0, -30.0 - size / 2.0, size, size);
        b.fill(chip, 3.0, over(CARD(), color, 0.18 + 0.4 * near(n)));
        b.frame(chip, 3.0, 1.5, ink(n));
        b.frame(chip.shrink(6.0 * b.unit), 2.0, 1.0, ink(n));
    }
    // the fan between them
    let hub = b.at(-22.0, -30.0);
    b.painter.circle_stroke(hub, 15.0 * b.unit, stroke(1.2, color.gamma_multiply(0.5)));
    for blade in 0..7 {
        let angle = t as f32 * 2.2 + blade as f32 * TAU / 7.0;
        b.line(hub + 4.0 * b.unit * Vec2::angled(angle), hub + 13.0 * b.unit * Vec2::angled(angle + 0.5), 1.4, color.gamma_multiply(0.6));
    }
    for row in 0..2 {
        let stick = b.rect(50.0, -52.0 + row as f32 * 20.0, 42.0, 15.0);
        b.fill(stick, 2.0, over(CARD(), color, 0.14 + 0.4 * near(2)));
        b.frame(stick, 2.0, 1.2, ink(2));
        for chip in 0..4 {
            b.fill(b.rect(53.0 + chip as f32 * 9.6, -49.0 + row as f32 * 20.0, 7.0, 9.0), 1.0, ink(2).gamma_multiply(0.6));
        }
    }
    let drive = b.rect(44.0, 15.0, 48.0, 18.0);
    b.fill(drive, 2.0, over(CARD(), color, 0.14 + 0.4 * near(3)));
    b.frame(drive, 2.0, 1.2, ink(3));
    for chip in 0..3 {
        b.fill(b.rect(49.0 + chip as f32 * 14.0, 19.0, 11.0, 10.0), 1.0, ink(3).gamma_multiply(0.6));
    }
    let battery = b.rect(-94.0, 22.0, 128.0, 36.0);
    b.fill(battery, 4.0, over(CARD(), color, 0.12 + 0.3 * near(4)));
    b.frame(battery, 4.0, 1.2, ink(4));
    for cell in 1..3 {
        let x = -94.0 + cell as f32 * 128.0 / 3.0;
        b.line(b.at(x, 25.0), b.at(x, 55.0), 1.0, ink(4).gamma_multiply(0.5));
    }
    // the lens glides in the last third of its rest
    let glide = smooth(((share - 0.72) / 0.28).clamp(0.0, 1.0));
    let (from, to) = (places[step], places[(step + 1) % places.len()]);
    let lens = b.at(from.0 + (to.0 - from.0) * glide, from.1 + (to.1 - from.1) * glide);
    let radius = 25.0 * b.unit;
    b.painter.circle_filled(lens, radius, TEXT().gamma_multiply(0.06));
    b.painter.circle_stroke(lens, radius, stroke(2.6, TEXT().gamma_multiply(0.85)));
    b.line(lens + radius * Vec2::angled(0.8), lens + (radius + 17.0 * b.unit) * Vec2::angled(0.8), 4.5, TEXT().gamma_multiply(0.85));
    let shown = (1.0 - (share - 0.6).max(0.0) * 8.0).clamp(0.0, 1.0);
    let below = lens.y + radius + 11.0;
    b.words(pos2(lens.x, below), Align2::CENTER_CENTER, from.2, (11.0 * b.unit).clamp(10.0, 15.0), TEXT().gamma_multiply(shown));
}

fn smooth(share: f32) -> f32 {
    share * share * (3.0 - 2.0 * share)
}

/// A company, the PC, and the line between them. `tied`: None while Pulse is still looking.
pub fn owner(painter: &Painter, rect: Rect, t: f64, color: Color32, tied: Option<bool>) {
    let b = Board::new(painter, rect, vec2(270.0, 150.0));
    let ink = match tied {
        Some(true) => RED,
        Some(false) => GREEN,
        None => color,
    };
    let house = b.rect(-112.0, -44.0, 52.0, 88.0);
    b.body(house, 3.0, MUTED());
    for row in 0..5 {
        for column in 0..3 {
            let lit = (row * 3 + column + (t * 0.7) as usize) % 4 != 0;
            b.fill(b.rect(-104.0 + column as f32 * 14.0, -36.0 + row as f32 * 14.0, 8.0, 8.0), 1.0, MUTED().gamma_multiply(if lit { 0.7 } else { 0.25 }));
        }
    }
    b.fill(b.rect(-91.0, 32.0, 10.0, 12.0), 1.0, MUTED().gamma_multiply(0.8));
    let lid = b.rect(42.0, -34.0, 74.0, 50.0);
    b.body(lid, 4.0, color);
    b.body(b.rect(33.0, 18.0, 92.0, 7.0), 3.0, color);
    let user = b.at(79.0, -13.0);
    b.painter.circle_filled(user, 6.5 * b.unit, color.gamma_multiply(0.9));
    b.arc(user + vec2(0.0, 19.0) * b.unit, 11.0, PI, TAU, 3.0, color.gamma_multiply(0.9));
    // the line, with something running along it as long as it holds
    let (from, to) = (b.at(-58.0, 0.0), b.at(40.0, 0.0));
    let free = tied == Some(false);
    let gap = if free { 0.24 } else { 0.0 };
    for n in 0..20 {
        let share = (n as f32 + 0.25) / 20.0;
        if (share - 0.5).abs() < gap {
            continue;
        }
        let a = from + (to - from) * share;
        b.line(a, a + (to - from) * 0.024, 2.0, ink.gamma_multiply(0.7));
    }
    if !free {
        for n in 0..3 {
            let share = (run(t, 2.6) + n as f32 / 3.0) % 1.0;
            b.painter.circle_filled(from + (to - from) * share, 3.2 * b.unit, ink);
        }
    }
    // the lock in the middle, open when nobody holds the PC
    let middle = b.at(-9.0, 4.0);
    let body = Rect::from_center_size(middle + vec2(0.0, 6.0) * b.unit, vec2(28.0, 22.0) * b.unit);
    let lift = if free { 6.0 + 1.5 * swing(t, 2.0) } else { 0.0 };
    let bow = middle + vec2(0.0, -5.0 - lift) * b.unit;
    b.arc(bow, 8.5, PI, TAU, 3.2, ink);
    b.line(bow + vec2(-8.5, 0.0) * b.unit, bow + vec2(-8.5, 5.0 + lift * 0.9) * b.unit, 3.2, ink);
    if !free {
        b.line(bow + vec2(8.5, 0.0) * b.unit, bow + vec2(8.5, 5.0) * b.unit, 3.2, ink);
    }
    b.fill(body, 4.0, over(CARD(), ink, 0.35));
    b.frame(body, 4.0, 1.6, ink);
    b.painter.circle_filled(body.center() - vec2(0.0, 2.0) * b.unit, 2.8 * b.unit, ink);
    b.line(body.center(), body.center() + vec2(0.0, 5.0) * b.unit, 2.0, ink);
}

/// A laptop from the side: the lid goes up and down, and the places to look at light up in turn.
pub fn case(painter: &Painter, rect: Rect, t: f64, color: Color32) {
    let b = Board::new(painter, rect, vec2(280.0, 190.0));
    let hinge = b.at(-54.0, 42.0);
    let open = 0.10 + 1.75 * smooth(swing(t, 6.0));
    let lid = 112.0 * b.unit * Vec2::angled(-open);
    let thick = 7.0 * b.unit;
    let across = vec2(lid.y, -lid.x).normalized() * thick;
    let shape = vec![hinge, hinge + lid, hinge + lid + across, hinge + across];
    b.painter.add(Shape::convex_polygon(shape, over(CARD(), color, 0.22), stroke(1.4, color.gamma_multiply(0.85))));
    // the light of the screen falls on the keys
    let glow = (open / 1.85).clamp(0.0, 1.0);
    b.painter.add(Shape::convex_polygon(vec![hinge + lid * 0.9, hinge + lid * 0.1, b.at(-44.0, 44.0), b.at(52.0, 44.0)], color.gamma_multiply(0.05 * glow), stroke(0.0, Color32::TRANSPARENT)));
    let base = b.rect(-58.0, 44.0, 124.0, 13.0);
    b.body(base, 4.0, color);
    for (n, x) in [-38.0, -24.0, 14.0].into_iter().enumerate() {
        b.fill(b.rect(x, 48.0, if n == 2 { 16.0 } else { 9.0 }, 4.5), 1.5, color.gamma_multiply(0.55));
    }
    for x in [-50.0, 46.0] {
        b.fill(b.rect(x, 57.0, 12.0, 3.5), 1.5, MUTED());
    }
    let looks: [(Pos2, &str, Vec2); 5] = [
        (hinge, "hinge", vec2(-20.0, -16.0)),
        (hinge + lid + across * 0.5, "corners", vec2(34.0, 2.0)),
        (b.at(-24.0, 50.0), "sockets", vec2(-8.0, 26.0)),
        (b.at(52.0, 58.5), "feet", vec2(24.0, 12.0)),
        (b.at(24.0, 43.0), "stains", vec2(26.0, -18.0)),
    ];
    let which = (t / 1.8) as usize % looks.len();
    let (place, name, aside) = looks[which];
    let beat = run(t, 1.8);
    let fade = (1.0 - (beat - 0.75).max(0.0) * 4.0).clamp(0.0, 1.0) * (beat * 6.0).min(1.0);
    b.painter.circle_stroke(place, (8.0 + 4.0 * beat) * b.unit, stroke(2.0, AMBER.gamma_multiply(fade)));
    b.words(place + aside * b.unit, Align2::CENTER_CENTER, name, (11.0 * b.unit).clamp(10.0, 14.0), TEXT().gamma_multiply(fade));
}

// ---- picture and sound ------------------------------------------------------------------------------------

/// The colours come one after the other, and on each a different fault shows.
pub fn screen(painter: &Painter, rect: Rect, t: f64, color: Color32) {
    let b = Board::new(painter, rect, vec2(230.0, 140.0));
    let glass = laptop(&b, color);
    const COLORS: [(Color32, Color32, &str); 5] = [
        (Color32::WHITE, Color32::from_rgb(40, 40, 46), "a dark dot on white"),
        (Color32::from_rgb(225, 30, 30), Color32::BLACK, "a dead dot on red"),
        (Color32::from_rgb(20, 170, 60), Color32::BLACK, "a dead dot on green"),
        (Color32::from_rgb(30, 70, 230), Color32::from_rgb(255, 235, 120), "a stuck dot on blue"),
        (Color32::from_rgb(5, 5, 7), Color32::from_rgb(230, 230, 255), "light at the edge on black"),
    ];
    const EACH_S: f64 = 1.9;
    let which = (t / EACH_S) as usize % COLORS.len();
    let share = run(t, EACH_S);
    let (back, dot, words) = COLORS[which];
    let before = COLORS[(which + COLORS.len() - 1) % COLORS.len()].0;
    b.fill(glass, 3.0, before);
    // the new colour comes in from the left
    let edge = glass.left() + glass.width() * smooth((share / 0.22).clamp(0.0, 1.0));
    b.fill(Rect::from_min_max(glass.min, pos2(edge, glass.bottom())), 3.0, back);
    if share > 0.22 {
        let seen = ((share - 0.22) * 5.0).clamp(0.0, 1.0);
        if which == 4 {
            // a cloud in the corner
            for ring in 0..7 {
                let radius = (26.0 - ring as f32 * 3.4) * b.unit;
                let at = pos2(glass.right() - 2.0, glass.bottom() - 2.0);
                b.painter.with_clip_rect(glass).circle_filled(at, radius, Color32::from_rgb(180, 190, 220).gamma_multiply(0.055 * seen));
            }
        } else {
            let place = b.at([-34.0, 26.0, 44.0, -12.0][which], [-20.0, 4.0, -32.0, -2.0][which]);
            b.painter.circle_filled(place, 1.9 * b.unit, dot.gamma_multiply(seen));
            b.painter.circle_stroke(place, (6.0 + 5.0 * swing(t, 0.95)) * b.unit, stroke(1.8, dot.gamma_multiply(0.8 * seen)));
        }
        let ink = if which == 0 { Color32::from_gray(70) } else { Color32::from_white_alpha(215) };
        b.words(pos2(glass.center().x, glass.bottom() - 9.0 * b.unit), Align2::CENTER_CENTER, words, (9.5 * b.unit).clamp(9.0, 14.0), ink.gamma_multiply(seen));
    }
}

/// How loud each side is now, and the note of the slide.
#[derive(Clone, Copy, Default)]
pub struct Sound {
    pub left: f32,
    pub right: f32,
    pub note: Option<f32>,
}

pub fn speakers(painter: &Painter, rect: Rect, t: f64, color: Color32, sound: Option<Sound>) {
    let b = Board::new(painter, rect, vec2(330.0, 150.0));
    let glass = laptop(&b, color);
    b.fill(glass, 3.0, over(CARD(), color, 0.05));
    // without a sound the two sides take turns, quietly
    let idle = run(t, 4.0);
    let sides = sound.map_or([if idle < 0.4 { 0.22 } else { 0.0 }, if (0.5..0.9).contains(&idle) { 0.22 } else { 0.0 }], |sound| [sound.left, sound.right]);
    for (side, loud) in [(-1.0f32, sides[0]), (1.0, sides[1])] {
        let grill = b.at(side * 82.0, 44.0);
        for n in 0..5 {
            b.painter.circle_filled(grill + vec2((n as f32 - 2.0) * 3.4, 0.0) * b.unit, 1.1 * b.unit, over(MUTED(), color, loud.min(1.0)));
        }
        let from = b.at(side * 98.0, 38.0);
        for ring in 0..4 {
            let share = (run(t, 0.9) + ring as f32 / 4.0) % 1.0;
            let radius = 8.0 + 46.0 * share;
            let strength = (loud * 1.6).min(1.0) * (1.0 - share);
            if strength < 0.02 {
                continue;
            }
            let aim = if side > 0.0 { -0.42 } else { PI + 0.42 };
            b.arc(from, radius, aim - 0.62, aim + 0.62, 2.6, color.gamma_multiply(strength));
        }
        let name = if side < 0.0 { "left" } else { "right" };
        b.words(b.at(side * 128.0, 60.0), Align2::CENTER_CENTER, name, (11.0 * b.unit).clamp(10.0, 14.0), over(MUTED(), TEXT(), loud.min(1.0)));
    }
    let middle = glass.center();
    match sound.and_then(|sound| sound.note) {
        Some(note) => {
            // where the slide is between the lowest and the highest note
            let (low, high) = (60.0f32.ln(), 14_000.0f32.ln());
            let share = ((note.ln() - low) / (high - low)).clamp(0.0, 1.0);
            let wide = glass.width() * 0.8;
            let line = middle.y + 12.0 * b.unit;
            b.line(pos2(middle.x - wide / 2.0, line), pos2(middle.x + wide / 2.0, line), 2.0, TRACK());
            b.line(pos2(middle.x - wide / 2.0, line), pos2(middle.x - wide / 2.0 + wide * share, line), 3.0, color);
            b.painter.circle_filled(pos2(middle.x - wide / 2.0 + wide * share, line), 5.0 * b.unit, color);
            b.words(middle - vec2(0.0, 12.0 * b.unit), Align2::CENTER_CENTER, &format!("{note:.0} Hz"), (17.0 * b.unit).clamp(13.0, 26.0), TEXT());
        }
        None => {
            let loud = sides[0].max(sides[1]);
            let points: Vec<Pos2> = (0..=60)
                .map(|n| {
                    let x = n as f32 / 60.0;
                    let window = (x * PI).sin();
                    let height = window * loud.max(0.06) * 26.0 * ((x * 26.0 - t as f32 * 9.0).sin() * 0.7 + (x * 11.0 + t as f32 * 5.0).sin() * 0.3);
                    pos2(glass.left() + glass.width() * (0.08 + 0.84 * x), middle.y + height * b.unit)
                })
                .collect();
            b.painter.add(Shape::line(points, stroke(2.2, color)));
        }
    }
}

/// `levels`: how loud it was in each moment of the recording so far; `now`: which of them is heard or
/// recorded at this moment.
pub fn microphone(painter: &Painter, rect: Rect, t: f64, color: Color32, levels: &[f32], now: Option<f32>) {
    let b = Board::new(painter, rect, vec2(330.0, 140.0));
    let head = b.rect(-128.0, -46.0, 32.0, 54.0);
    let live = now.is_some();
    let ink = if live { color } else { color.gamma_multiply(0.7) };
    if live {
        for ring in 0..3 {
            let share = (run(t, 1.4) + ring as f32 / 3.0) % 1.0;
            b.painter.circle_stroke(head.center(), (24.0 + 26.0 * share) * b.unit, stroke(2.0, color.gamma_multiply(0.45 * (1.0 - share))));
        }
    }
    b.fill(head, 16.0, over(CARD(), ink, 0.3));
    b.frame(head, 16.0, 2.0, ink);
    for n in 0..4 {
        let y = -32.0 + n as f32 * 9.0;
        b.line(b.at(-120.0, y), b.at(-104.0, y), 1.6, ink.gamma_multiply(0.7));
    }
    b.arc(b.at(-112.0, -8.0), 24.0, 0.15, PI - 0.15, 2.6, ink);
    b.line(b.at(-112.0, 16.0), b.at(-112.0, 32.0), 2.6, ink);
    b.line(b.at(-126.0, 33.0), b.at(-98.0, 33.0), 3.0, ink);
    const BARS: usize = 44;
    let place = Rect::from_min_max(b.at(-78.0, -44.0), b.at(150.0, 44.0));
    b.line(pos2(place.left(), place.center().y), pos2(place.right(), place.center().y), 1.0, TRACK());
    let each = place.width() / BARS as f32;
    for n in 0..BARS {
        let level = if levels.is_empty() {
            // breathing, so that the place of the sound is seen before there is any
            0.05 + 0.05 * ((n as f32 * 0.5 - t as f32 * 2.0).sin() * 0.5 + 0.5)
        } else {
            let part = levels.len() as f32 / BARS as f32;
            let (from, to) = ((n as f32 * part) as usize, (((n + 1) as f32 * part) as usize).max((n as f32 * part) as usize + 1));
            levels.get(from..to.min(levels.len())).map_or(0.0, |some| some.iter().copied().fold(0.0, f32::max))
        };
        let height = (level.clamp(0.0, 1.0) * place.height()).max(2.0);
        let x = place.left() + (n as f32 + 0.5) * each;
        let passed = now.is_some_and(|now| (n as f32 + 0.5) / BARS as f32 <= now);
        let ink = if levels.is_empty() { MUTED().gamma_multiply(0.6) } else if passed || now.is_none() { color } else { color.gamma_multiply(0.35) };
        b.fill(Rect::from_center_size(pos2(x, place.center().y), vec2(each * 0.6, height)), 2.0, ink);
    }
}

pub fn camera(painter: &Painter, rect: Rect, t: f64, color: Color32) {
    let b = Board::new(painter, rect, vec2(230.0, 140.0));
    let glass = laptop(&b, color);
    b.fill(glass, 3.0, over(CARD(), color, 0.05));
    let lens = b.at(0.0, -56.0);
    // the light beside it goes on and off
    let on = run(t, 3.0) > 0.25;
    b.painter.circle_filled(lens, 2.6 * b.unit, TEXT().gamma_multiply(0.8));
    b.painter.circle_filled(lens + vec2(8.0, 0.0) * b.unit, 1.6 * b.unit, if on { GREEN } else { TRACK() });
    let frame = Rect::from_center_size(glass.center() + vec2(0.0, 2.0) * b.unit, vec2(66.0, 58.0) * b.unit);
    if on {
        b.painter.add(Shape::convex_polygon(vec![lens, frame.right_top(), frame.left_top()], color.gamma_multiply(0.07), stroke(0.0, Color32::TRANSPARENT)));
        let face = frame.center() - vec2(0.0, 5.0) * b.unit;
        b.painter.circle_filled(face, 13.0 * b.unit, color.gamma_multiply(0.45));
        b.arc(face + vec2(0.0, 33.0) * b.unit, 18.0, PI + 0.25, TAU - 0.25, 4.0, color.gamma_multiply(0.45));
        for eye in [-4.5, 4.5] {
            let blink = if run(t, 2.7) > 0.95 { 0.4 } else { 1.9 };
            b.fill(Rect::from_center_size(face + vec2(eye, -2.0) * b.unit, vec2(2.6, blink * 2.0) * b.unit), 1.0, CARD());
        }
        b.arc(face + vec2(0.0, 2.0) * b.unit, 5.5, 0.4, PI - 0.4, 1.8, CARD());
    }
    // the corners that look for the face
    let around = frame.expand((3.0 * swing(t, 2.0)) * b.unit);
    let arm = 9.0 * b.unit;
    let ink = if on { GREEN } else { MUTED() };
    for (corner, dx, dy) in [(around.left_top(), 1.0, 1.0), (around.right_top(), -1.0, 1.0), (around.left_bottom(), 1.0, -1.0), (around.right_bottom(), -1.0, -1.0)] {
        b.line(corner, corner + vec2(arm * dx, 0.0), 2.2, ink);
        b.line(corner, corner + vec2(0.0, arm * dy), 2.2, ink);
    }
}

// ---- under the hands --------------------------------------------------------------------------------------

/// `felt`: how often the sensor has noticed a finger; `waiting`: it is asked at the moment.
pub fn finger(painter: &Painter, rect: Rect, t: f64, color: Color32, felt: usize, waiting: bool) {
    let b = Board::new(painter, rect, vec2(260.0, 150.0));
    let ink = if felt >= 3 { GREEN } else { color };
    let middle = b.at(0.0, 8.0);
    let line = -52.0 + 104.0 * swing(t, 2.6);
    for ring in 0..6 {
        let radius = 8.0 + ring as f32 * 8.0;
        // open below, each a little different, as on a finger
        let (from, to) = (PI * (0.86 + 0.05 * (ring % 3) as f32), PI * (2.14 - 0.06 * (ring % 2) as f32));
        for n in 0..26 {
            let (a, c) = (from + (to - from) * n as f32 / 26.0, from + (to - from) * (n as f32 + 0.8) / 26.0);
            let point = Vec2::angled(a) * radius * vec2(0.82, 1.1);
            let near = if waiting { (1.0 - (point.y - line).abs() / 13.0).clamp(0.0, 1.0) } else { 0.0 };
            let strength = 0.45 + 0.55 * near.max(if felt >= 3 { 1.0 } else { 0.0 });
            let place = |angle: f32| middle + Vec2::angled(angle) * radius * vec2(0.82, 1.1) * b.unit;
            b.line(place(a), place(c), 2.4, ink.gamma_multiply(strength));
        }
    }
    if waiting {
        b.line(b.at(-52.0, line + 8.0), b.at(52.0, line + 8.0), 2.0, ink.gamma_multiply(0.9));
    }
    for n in 0..3 {
        let place = b.at(82.0, -26.0 + n as f32 * 27.0);
        let done = n < felt;
        b.painter.circle_filled(place, 9.0 * b.unit, if done { GREEN.gamma_multiply(0.25) } else { faint(12) });
        b.painter.circle_stroke(place, 9.0 * b.unit, stroke(1.6, if done { GREEN } else { MUTED().gamma_multiply(0.6) }));
        if done {
            tick(&b, place, GREEN);
        } else {
            b.words(place, Align2::CENTER_CENTER, &(n + 1).to_string(), (10.0 * b.unit).clamp(9.0, 13.0), MUTED());
        }
    }
}

fn tick(b: &Board, at: Pos2, color: Color32) {
    b.line(at + vec2(-4.0, 0.3) * b.unit, at + vec2(-1.2, 3.4) * b.unit, 2.0, color);
    b.line(at + vec2(-1.2, 3.4) * b.unit, at + vec2(4.4, -3.2) * b.unit, 2.0, color);
}

// ---- sockets and radio ------------------------------------------------------------------------------------

/// Other things that were plugged in: the name, and whether it was noticed.
pub type Others<'a> = [(&'a str, bool)];

/// The sockets of this PC as they really are. Green: something in it has answered.
pub fn sockets(painter: &Painter, rect: Rect, t: f64, color: Color32, seen: &Seen, others: &Others) {
    let count = seen.now.len().max(1);
    let wide = (count as f32 * 62.0).max(others.len() as f32 * 74.0) + 30.0;
    let b = Board::new(painter, rect, vec2(wide.max(280.0), 168.0));
    let side = b.rect(-(count as f32 * 62.0 + 16.0) / 2.0, -44.0, count as f32 * 62.0 + 16.0, 46.0);
    b.body(side, 9.0, color);
    let next = seen.now.iter().position(|socket| !seen.works(&socket.key));
    for (n, socket) in seen.now.iter().enumerate() {
        let x = (n as f32 + 0.5 - count as f32 / 2.0) * 62.0;
        let works = seen.works(&socket.key);
        let trouble = seen.device(&socket.key).is_some_and(|device| device.trouble);
        let ink = if trouble { RED } else if works { GREEN } else { MUTED() };
        let hole = if socket.type_c { b.rect(x - 13.0, -26.0, 26.0, 10.0) } else { b.rect(x - 16.0, -28.0, 32.0, 14.0) };
        let corner = if socket.type_c { 5.0 } else { 1.5 };
        b.fill(hole, corner, if works { over(CARD(), GREEN, 0.35) } else { over(CARD(), Color32::BLACK, 0.35) });
        b.frame(hole, corner, 1.8, ink);
        let tongue = if socket.type_c { hole.shrink2(vec2(7.0, 4.0) * b.unit) } else { Rect::from_min_size(hole.min + vec2(3.5, 3.0) * b.unit, vec2(25.0, 3.6) * b.unit) };
        b.fill(tongue, 1.0, if socket.fast && !socket.type_c { over(BLUE, ink, 0.3) } else { ink.gamma_multiply(0.7) });
        let name = crate::check_steps::socket_name(seen, &socket.key, socket.type_c);
        b.words(b.at(x, -8.0), Align2::CENTER_CENTER, &name, (8.5 * b.unit).clamp(9.0, 12.0), MUTED());
        let words = match seen.device(&socket.key) {
            Some(device) if device.trouble => "error",
            Some(device) => match device.speed {
                Speed::Slow => "works",
                Speed::Usb2 => "USB 2",
                Speed::Usb3 => "USB 3",
                Speed::Fast => "10 Gbit/s",
            },
            None => "",
        };
        b.words(b.at(x, -54.0), Align2::CENTER_CENTER, words, (9.5 * b.unit).clamp(9.5, 13.0), ink);
        if next == Some(n) {
            // a plug on its way into the next one
            let away = 26.0 - 22.0 * smooth(swing(t, 2.2));
            let plug = if socket.type_c { vec2(20.0, 11.0) } else { vec2(26.0, 14.0) };
            let top = 4.0 + away;
            let metal = b.rect(x - plug.x / 2.0, top, plug.x, plug.y);
            b.fill(metal, 1.5, over(CARD(), TEXT(), 0.55));
            b.body(b.rect(x - plug.x / 2.0 - 4.0, top + plug.y, plug.x + 8.0, 17.0), 3.0, color);
            b.line(b.at(x, top + plug.y + 17.0), b.at(x, top + plug.y + 30.0), 4.0, color.gamma_multiply(0.7));
        }
    }
    let each = 74.0;
    for (n, (name, noticed)) in others.iter().enumerate() {
        let x = (n as f32 + 0.5 - others.len() as f32 / 2.0) * each;
        let ink = if *noticed { GREEN } else { MUTED().gamma_multiply(0.8) };
        let sign = b.at(x, -72.0);
        let words = b.painter.layout_no_wrap((*name).to_owned(), FontId::proportional((9.5 * b.unit).clamp(9.5, 13.0)), ink);
        let half = words.size().x / 2.0;
        b.painter.circle_filled(sign - vec2(half + 7.0, 0.0), 3.0, ink);
        b.painter.galley(sign - vec2(half, words.size().y / 2.0), words, ink);
    }
}

pub fn radio(painter: &Painter, rect: Rect, t: f64, color: Color32, signal: Option<u32>, bluetooth: Option<bool>) {
    let b = Board::new(painter, rect, vec2(320.0, 140.0));
    // the router, with waves as strong as the signal
    let share = signal.map_or(0.25, |signal| signal as f32 / 100.0);
    let router = b.rect(-122.0, 26.0, 70.0, 20.0);
    b.body(router, 5.0, color);
    for n in 0..3 {
        b.painter.circle_filled(b.at(-108.0 + n as f32 * 9.0, 36.0), 2.0 * b.unit, if (t * 3.0) as usize % 4 != n { GREEN } else { TRACK() });
    }
    b.line(b.at(-64.0, 26.0), b.at(-64.0, 0.0), 2.4, color);
    b.line(b.at(-110.0, 26.0), b.at(-110.0, 0.0), 2.4, color);
    for ring in 0..4 {
        let lit = share > ring as f32 * 0.24;
        let beat = ((t * 1.6 - f64::from(ring) * 0.35).sin() * 0.5 + 0.5) as f32;
        let ink = if lit { color.gamma_multiply(0.45 + 0.55 * beat) } else { TRACK() };
        b.arc(b.at(-87.0, 0.0), 14.0 + ring as f32 * 13.0, -PI * 0.75, -PI * 0.25, 3.0, ink);
    }
    let words = signal.map_or("not connected".to_owned(), |signal| format!("{signal} %"));
    b.words(b.at(-87.0, 58.0), Align2::CENTER_CENTER, &words, (12.0 * b.unit).clamp(10.0, 16.0), if signal.is_some() { TEXT() } else { MUTED() });
    // Bluetooth: its sign on a phone, with dots on their way when it is on
    let on = bluetooth == Some(true);
    let ink = if on { BLUE } else { MUTED() };
    let phone = b.rect(64.0, -36.0, 48.0, 82.0);
    b.body(phone, 7.0, ink);
    let m = b.at(88.0, 2.0);
    let p = |x: f32, y: f32| m + vec2(x, y) * b.unit;
    for (from, to) in [(p(0.0, -17.0), p(0.0, 17.0)), (p(0.0, -17.0), p(9.0, -8.5)), (p(9.0, -8.5), p(-9.0, 8.5)), (p(0.0, 17.0), p(9.0, 8.5)), (p(9.0, 8.5), p(-9.0, -8.5))] {
        b.line(from, to, 2.4, ink);
    }
    if on {
        for n in 0..4 {
            let share = (run(t, 1.8) + n as f32 / 4.0) % 1.0;
            b.painter.circle_filled(b.at(-34.0 + 88.0 * share, 6.0), 2.4 * b.unit, BLUE.gamma_multiply((1.0 - share) * 2.0));
        }
    }
    let words = match bluetooth {
        Some(true) => "Bluetooth is on",
        Some(false) => "Bluetooth is off",
        None => "no Bluetooth",
    };
    b.words(b.at(88.0, 58.0), Align2::CENTER_CENTER, words, (11.0 * b.unit).clamp(10.0, 14.0), if on { TEXT() } else { MUTED() });
}

// ---- health inside ----------------------------------------------------------------------------------------

/// `share`: how much of its first capacity is left, `level`: how full it is now, both 0 to 1.
pub fn battery(painter: &Painter, rect: Rect, t: f64, color: Color32, share: Option<f32>, level: Option<f32>, charging: bool) {
    let b = Board::new(painter, rect, vec2(290.0, 130.0));
    let body = b.rect(-112.0, -34.0, 208.0, 68.0);
    b.body(body, 11.0, color);
    b.fill(b.rect(96.0, -13.0, 9.0, 26.0), 3.0, color.gamma_multiply(0.75));
    let inner = body.shrink(6.0 * b.unit);
    let left = share.unwrap_or(1.0).clamp(0.0, 1.0);
    let ink = if left < 0.5 { RED } else if left < 0.8 { AMBER } else { GREEN };
    // what is lost for ever
    let edge = inner.left() + inner.width() * left;
    if left < 0.995 {
        let lost = Rect::from_min_max(pos2(edge, inner.top()), inner.max);
        b.fill(lost, 4.0, TRACK().gamma_multiply(0.7));
        let clipped = b.painter.with_clip_rect(lost.intersect(b.painter.clip_rect()));
        let gap = 9.0 * b.unit;
        let lines = ((lost.width() + lost.height()) / gap) as usize + 1;
        for n in 0..lines {
            let x = lost.left() + n as f32 * gap;
            clipped.line_segment([pos2(x, lost.top()), pos2(x - lost.height(), lost.bottom())], stroke(1.0, MUTED().gamma_multiply(0.4)));
        }
    }
    // what is in it now, with waves on its edge
    let full = level.unwrap_or(1.0).clamp(0.02, 1.0);
    let top = inner.left() + inner.width() * left * full;
    let mut water = egui::Mesh::default();
    const SLICES: u32 = 16;
    for n in 0..=SLICES {
        let y = inner.top() + inner.height() * n as f32 / SLICES as f32;
        let wave = 2.6 * b.unit * (n as f32 * 0.55 + t as f32 * if charging { 5.0 } else { 2.2 }).sin();
        water.colored_vertex(pos2(inner.left(), y), ink.gamma_multiply(0.40));
        water.colored_vertex(pos2((top + wave).clamp(inner.left(), edge), y), ink.gamma_multiply(0.70));
        if n > 0 {
            water.add_triangle(2 * n - 2, 2 * n - 1, 2 * n);
            water.add_triangle(2 * n - 1, 2 * n, 2 * n + 1);
        }
    }
    b.painter.add(water);
    if charging {
        for n in 0..3 {
            let share = (run(t, 1.5) + n as f32 / 3.0) % 1.0;
            let x = inner.left() + (top - inner.left()) * share;
            b.line(pos2(x, inner.top() + 8.0), pos2(x + 9.0 * b.unit, inner.center().y), 2.4, Color32::from_white_alpha((110.0 * (1.0 - share)) as u8));
            b.line(pos2(x + 9.0 * b.unit, inner.center().y), pos2(x, inner.bottom() - 8.0), 2.4, Color32::from_white_alpha((110.0 * (1.0 - share)) as u8));
        }
    }
    let words = share.map_or("does not tell what it holds".to_owned(), |share| format!("{:.0} %", share * 100.0));
    b.words(body.center(), Align2::CENTER_CENTER, &words, if share.is_some() { (25.0 * b.unit).clamp(16.0, 40.0) } else { 13.0 }, TEXT());
    b.words(b.at(-8.0, 49.0), Align2::CENTER_CENTER, "of what it held when it was new", (10.5 * b.unit).clamp(10.0, 14.0), MUTED());
}

/// A drive as it looks from above. `busy`: how much it works, 0 to 1.
pub fn drive(painter: &Painter, rect: Rect, t: f64, color: Color32, kind: Kind, cache: Option<Cache>, busy: f32) {
    match kind {
        Kind::HardDisk(_) => hard_disk(painter, rect, t, color, busy),
        Kind::Nvme => stick(painter, rect, t, color, cache, busy),
        Kind::Usb | Kind::Card => small_drive(painter, rect, t, color, busy),
        _ => flat_ssd(painter, rect, t, color, cache, busy),
    }
}

fn blinking(t: f64, n: usize, busy: f32) -> f32 {
    let beat = ((t * (3.0 + 2.0 * (n % 3) as f64) + n as f64 * 1.7).sin() * 0.5 + 0.5) as f32;
    (0.12 + busy.clamp(0.0, 1.0)).min(1.0) * beat
}

/// An M.2 stick: contacts, controller, its own memory if it has one, and the chips that keep the data.
fn stick(painter: &Painter, rect: Rect, t: f64, color: Color32, cache: Option<Cache>, busy: f32) {
    let b = Board::new(painter, rect, vec2(250.0, 76.0));
    let board = b.rect(-104.0, -26.0, 216.0, 52.0);
    b.fill(board, 3.0, over(CARD(), color, 0.16));
    b.frame(board, 3.0, 1.4, color.gamma_multiply(0.75));
    let gold = Color32::from_rgb(214, 172, 74);
    for n in 0..17 {
        // the notch
        if n == 12 {
            continue;
        }
        b.fill(b.rect(-116.0, -24.0 + n as f32 * 2.85, 13.0, 1.9), 0.0, gold);
    }
    b.painter.circle_filled(b.at(112.0, 0.0), 6.0 * b.unit, CARD());
    let own = matches!(cache, Some(Cache::Own | Cache::LikelyOwn));
    let chip = |x: f32, w: f32, h: f32, ink: Color32, light: f32| {
        let place = b.rect(x, -h / 2.0, w, h);
        b.fill(place, 2.0, over(over(CARD(), Color32::BLACK, if dark() { 0.45 } else { 0.12 }), ink, 0.10 + 0.45 * light));
        b.frame(place, 2.0, 1.2, ink.gamma_multiply(0.85));
        place
    };
    let brain = chip(-90.0, 32.0, 32.0, color, blinking(t, 0, busy));
    b.frame(brain.shrink(6.0 * b.unit), 1.0, 1.0, color.gamma_multiply(0.6));
    let mut x = -50.0;
    if own {
        let place = chip(x, 18.0, 26.0, PURPLE, blinking(t, 1, busy));
        // small letters would be wider than the chip
        if b.unit >= 1.05 {
            b.words(place.center(), Align2::CENTER_CENTER, "DRAM", (5.6 * b.unit).clamp(6.0, 11.0), over(MUTED(), PURPLE, 0.5));
        }
        x += 26.0;
    }
    let chips = if own { 2 } else { 3 };
    let wide = (98.0 - x - 6.0 * (chips - 1) as f32) / chips as f32;
    for n in 0..chips {
        let place = chip(x + n as f32 * (wide + 6.0), wide, 40.0, color, blinking(t, n + 2, busy));
        for row in 0..3 {
            let y = place.top() + place.height() * (0.28 + 0.22 * row as f32);
            b.line(pos2(place.left() + 5.0 * b.unit, y), pos2(place.right() - 5.0 * b.unit, y), 1.0, color.gamma_multiply(0.35));
        }
    }
    if busy > 0.02 {
        // what comes in and goes out at the contacts
        for n in 0..3 {
            let share = (run(t, 1.1) + n as f32 / 3.0) % 1.0;
            b.painter.circle_filled(b.at(-103.0 + 14.0 * share, -10.0 + n as f32 * 10.0), 1.8 * b.unit, color.gamma_multiply(1.0 - share));
        }
    }
}

/// Discs that turn, and the arm that looks for a place on them.
fn hard_disk(painter: &Painter, rect: Rect, t: f64, color: Color32, busy: f32) {
    let b = Board::new(painter, rect, vec2(190.0, 128.0));
    let body = b.rect(-82.0, -56.0, 164.0, 112.0);
    b.body(body, 8.0, color);
    for corner in [(-74.0, -48.0), (74.0, -48.0), (-74.0, 48.0), (74.0, 48.0)] {
        b.painter.circle_stroke(b.at(corner.0, corner.1), 2.6 * b.unit, stroke(1.2, color.gamma_multiply(0.6)));
    }
    let hub = b.at(-20.0, 0.0);
    b.painter.circle_filled(hub, 47.0 * b.unit, over(CARD(), TEXT(), 0.16));
    b.painter.circle_stroke(hub, 47.0 * b.unit, stroke(1.4, color.gamma_multiply(0.8)));
    for ring in [38.0, 29.0, 20.0] {
        b.painter.circle_stroke(hub, ring * b.unit, stroke(0.8, TEXT().gamma_multiply(0.14)));
    }
    // light on the disc shows that it turns
    let turn = t as f32 * 5.0;
    for side in [0.0, PI] {
        let mut shape = vec![hub];
        shape.extend((0..=8).map(|n| hub + 46.0 * b.unit * Vec2::angled(turn + side + n as f32 * 0.055)));
        b.painter.add(Shape::convex_polygon(shape, TEXT().gamma_multiply(0.10), stroke(0.0, Color32::TRANSPARENT)));
    }
    b.painter.circle_filled(hub, 9.0 * b.unit, over(CARD(), color, 0.5));
    b.painter.circle_stroke(hub, 9.0 * b.unit, stroke(1.2, color));
    let pivot = b.at(56.0, 34.0);
    let seek = (0.5 + 0.5 * (t * (0.7 + 2.6 * f64::from(busy))).sin() as f32) * (0.3 + 0.7 * busy.clamp(0.0, 1.0));
    let aim = PI + 0.36 + 0.42 * seek;
    let head = pivot + 72.0 * b.unit * Vec2::angled(aim);
    let side = Rot2::from_angle(aim) * vec2(0.0, 1.0);
    b.painter.add(Shape::convex_polygon(vec![pivot + side * 8.0 * b.unit, pivot - side * 8.0 * b.unit, head - side * 1.6 * b.unit, head + side * 1.6 * b.unit], over(CARD(), TEXT(), 0.5), stroke(1.2, TEXT().gamma_multiply(0.7))));
    b.painter.circle_filled(head, 3.4 * b.unit, color);
    b.painter.circle_filled(pivot, 9.0 * b.unit, over(CARD(), color, 0.4));
    b.painter.circle_stroke(pivot, 9.0 * b.unit, stroke(1.4, color));
}

/// An SSD in the flat case of 2.5 inches.
fn flat_ssd(painter: &Painter, rect: Rect, t: f64, color: Color32, cache: Option<Cache>, busy: f32) {
    let b = Board::new(painter, rect, vec2(190.0, 124.0));
    let body = b.rect(-80.0, -52.0, 160.0, 104.0);
    b.body(body, 7.0, color);
    let label = b.rect(-66.0, -38.0, 108.0, 76.0);
    b.fill(label, 4.0, over(CARD(), color, 0.22));
    b.words(b.at(-56.0, -24.0), Align2::LEFT_CENTER, "SSD", (17.0 * b.unit).clamp(11.0, 26.0), over(TEXT(), color, 0.35));
    let own = matches!(cache, Some(Cache::Own | Cache::LikelyOwn));
    for n in 0..6 {
        let light = blinking(t, n, busy);
        let ink = if n == 5 && own { PURPLE } else { color };
        let place = b.rect(-56.0 + (n % 3) as f32 * 32.0, -8.0 + (n / 3) as f32 * 20.0, 26.0, 14.0);
        b.fill(place, 2.0, over(CARD(), ink, 0.18 + 0.5 * light));
        b.frame(place, 2.0, 1.0, ink.gamma_multiply(0.7));
    }
    let gold = Color32::from_rgb(214, 172, 74);
    for n in 0..13 {
        b.fill(b.rect(70.0, -34.0 + n as f32 * 5.0, 8.0, 2.8), 0.0, if n == 4 { Color32::TRANSPARENT } else { gold });
    }
}

fn small_drive(painter: &Painter, rect: Rect, t: f64, color: Color32, busy: f32) {
    let b = Board::new(painter, rect, vec2(200.0, 80.0));
    b.body(b.rect(-62.0, -20.0, 104.0, 40.0), 8.0, color);
    let plug = b.rect(42.0, -13.0, 34.0, 26.0);
    b.fill(plug, 2.0, over(CARD(), TEXT(), 0.45));
    for y in [-7.0, 3.0] {
        b.fill(b.rect(54.0, y, 7.0, 5.0), 1.0, CARD());
    }
    b.painter.circle_filled(b.at(-48.0, 0.0), 4.0 * b.unit, color.gamma_multiply(0.3 + 0.7 * blinking(t, 0, busy)));
}

/// A module whose places are filled and read. `done` 0 to 1, None when nothing runs.
pub fn memory(painter: &Painter, rect: Rect, t: f64, color: Color32, done: Option<f32>, wrong: bool) {
    let b = Board::new(painter, rect, vec2(290.0, 130.0));
    let ink = if wrong { RED } else { color };
    let body = b.rect(-128.0, -40.0, 256.0, 74.0);
    b.body(body, 4.0, ink);
    let gold = Color32::from_rgb(214, 172, 74);
    for n in 0..46 {
        if n == 24 {
            continue;
        }
        b.fill(b.rect(-124.0 + n as f32 * 5.4, 26.0, 3.4, 9.0), 0.0, gold);
    }
    const CHIPS: usize = 8;
    const ROWS: usize = 6;
    const COLUMNS: usize = 5;
    let all = (CHIPS * ROWS * COLUMNS) as f32;
    let front = done.map(|done| done * all);
    for chip in 0..CHIPS {
        let x = -120.0 + chip as f32 * 30.3;
        let place = b.rect(x, -33.0, 27.0, 50.0);
        b.fill(place, 2.0, over(CARD(), Color32::BLACK, if dark() { 0.45 } else { 0.10 }));
        b.frame(place, 2.0, 1.0, ink.gamma_multiply(0.6));
        for cell in 0..ROWS * COLUMNS {
            let number = (chip * ROWS * COLUMNS + cell) as f32;
            let light = match front {
                // behind the front all is known to be good, just behind it the bits still flicker
                Some(front) if number < front => {
                    let near = (1.0 - (front - number) / 26.0).clamp(0.0, 1.0);
                    0.45 + 0.55 * near * (((t * 17.0 + f64::from(number) * 2.3).sin() * 0.5 + 0.5) as f32)
                }
                Some(_) => 0.08,
                None => 0.10 + 0.22 * (((t * 1.6 - f64::from(number) * 0.055).sin() * 0.5 + 0.5) as f32),
            };
            let (row, column) = (cell / COLUMNS, cell % COLUMNS);
            let place = b.rect(x + 3.0 + column as f32 * 4.4, -29.0 + row as f32 * 7.4, 3.2, 5.2);
            b.fill(place, 0.5, ink.gamma_multiply(light));
        }
    }
}

/// Processor and graphics card in the colour of their heat, and the fan between them.
pub fn load(painter: &Painter, rect: Rect, t: f64, color: Color32, cpu: Option<f32>, gpu: Option<f32>, runs: bool) {
    let b = Board::new(painter, rect, vec2(320.0, 140.0));
    let hub = b.at(0.0, -4.0);
    let speed = if runs { 13.0 } else { 1.6 };
    b.painter.circle_filled(hub, 43.0 * b.unit, over(CARD(), color, 0.10));
    b.painter.circle_stroke(hub, 43.0 * b.unit, stroke(1.8, color.gamma_multiply(0.8)));
    for blade in 0..9 {
        let angle = t as f32 * speed + blade as f32 * TAU / 9.0;
        let points = [(11.0, 0.0), (26.0, 0.16), (39.0, 0.52), (39.0, 0.80), (24.0, 0.56), (11.0, 0.38)];
        let at = |(radius, more): (f32, f32)| hub + radius * b.unit * Vec2::angled(angle + more);
        let ink = color.gamma_multiply(if runs { 0.42 } else { 0.30 });
        // bent like a sickle, so it is put together from two pieces that are not
        let mut blade = egui::Mesh::default();
        points.iter().for_each(|point| blade.colored_vertex(at(*point), ink));
        for corners in [[0, 1, 5], [1, 4, 5], [1, 2, 4], [2, 3, 4]] {
            blade.add_triangle(corners[0], corners[1], corners[2]);
        }
        b.painter.add(blade);
    }
    b.painter.circle_filled(hub, 10.0 * b.unit, over(CARD(), color, 0.5));
    for (x, name, celsius) in [(-112.0, "CPU", cpu), (112.0, "GPU", gpu)] {
        let ink = celsius.map_or(MUTED(), |celsius| temp_color(celsius, 95.0));
        let chip = Rect::from_center_size(b.at(x, -4.0), vec2(58.0, 58.0) * b.unit);
        if runs {
            // warm air on its way to the fan
            let to = if x < 0.0 { 1.0 } else { -1.0 };
            for n in 0..3 {
                let share = (run(t, 1.6) + n as f32 / 3.0) % 1.0;
                let from = b.at(x + to * (34.0 + 26.0 * share), -20.0 + n as f32 * 16.0);
                let points: Vec<Pos2> = (0..8).map(|k| from + vec2(k as f32 * 1.6 * to, 2.6 * (k as f32 * 0.9 + t as f32 * 6.0).sin()) * b.unit).collect();
                b.painter.add(Shape::line(points, stroke(2.0, ink.gamma_multiply(0.9 * (1.0 - share)))));
            }
        }
        for n in 0..5 {
            let y = -26.0 + n as f32 * 11.0;
            for side in [-1.0, 1.0] {
                b.line(b.at(x + side * 29.0, y), b.at(x + side * 34.0, y), 2.0, ink.gamma_multiply(0.7));
            }
        }
        b.fill(chip, 5.0, over(CARD(), ink, 0.30));
        b.frame(chip, 5.0, 2.0, ink);
        b.words(chip.center() - vec2(0.0, 9.0) * b.unit, Align2::CENTER_CENTER, name, (11.0 * b.unit).clamp(10.0, 15.0), MUTED());
        let words = celsius.map_or("-".to_owned(), |celsius| fmt_temp(celsius, 0));
        b.words(chip.center() + vec2(0.0, 9.0) * b.unit, Align2::CENTER_CENTER, &words, (15.0 * b.unit).clamp(12.0, 22.0), TEXT());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sockets::{Device, Socket};

    /// All drawings on one sheet, to look at: PULSE_SHEET names the file.
    #[test]
    fn a_sheet_of_all_drawings() {
        let Some(file) = std::env::var_os("PULSE_SHEET") else { return };
        let light = std::env::var_os("PULSE_SHEET_LIGHT").is_some();
        crate::theme::set_dark(!light);
        let t = std::env::var("PULSE_SHEET_T").ok().and_then(|t| t.parse().ok()).unwrap_or(3.3f64);
        let socket = |key: &str, type_c: bool, speed: Option<Speed>| Socket { key: key.into(), type_c, fast: true, device: speed.map(|speed| Device { name: "Stick".into(), speed, ..Device::default() }) };
        let mut seen = Seen::default();
        seen.follow(vec![socket("1", false, Some(Speed::Usb3)), socket("2", false, None), socket("3", false, Some(Speed::Slow)), socket("4", true, None)]);
        let levels: Vec<f32> = (0..80).map(|n| (0.2 + 0.7 * ((n as f32) * 0.31).sin().abs()) * (n as f32 / 80.0 * PI).sin()).collect();
        type Art<'a> = (&'a str, Box<dyn Fn(&Painter, Rect) + 'a>);
        let arts: Vec<Art> = vec![
            ("parts", Box::new(|p, r| parts(p, r, t, BLUE))),
            ("owner, looking", Box::new(|p, r| owner(p, r, t, BLUE, None))),
            ("owner, free", Box::new(|p, r| owner(p, r, t, BLUE, Some(false)))),
            ("owner, tied", Box::new(|p, r| owner(p, r, t, BLUE, Some(true)))),
            ("case", Box::new(|p, r| case(p, r, t, TEAL))),
            ("screen", Box::new(|p, r| screen(p, r, t, PINK))),
            ("speakers", Box::new(|p, r| speakers(p, r, t, PINK, Some(Sound { left: 0.9, right: 0.0, note: None })))),
            ("slide", Box::new(|p, r| speakers(p, r, t, PINK, Some(Sound { left: 0.6, right: 0.6, note: Some(880.0) })))),
            ("microphone", Box::new(|p, r| microphone(p, r, t, PINK, &levels, Some(0.6)))),
            ("microphone, idle", Box::new(|p, r| microphone(p, r, t, PINK, &[], None))),
            ("camera", Box::new(|p, r| camera(p, r, t, PINK))),
            ("finger", Box::new(|p, r| finger(p, r, t, CYAN, 2, true))),
            ("sockets", Box::new(|p, r| sockets(p, r, t, CYAN, &seen, &[("charger", true), ("second screen", false), ("network cable", false)]))),
            ("radio", Box::new(|p, r| radio(p, r, t, CYAN, Some(72), Some(true)))),
            ("battery", Box::new(|p, r| battery(p, r, t, GREEN, Some(0.74), Some(0.62), true))),
            ("stick", Box::new(|p, r| drive(p, r, t, AMBER, Kind::Nvme, Some(Cache::Own), 0.6))),
            ("stick without", Box::new(|p, r| drive(p, r, t, AMBER, Kind::Nvme, Some(Cache::Less(64)), 0.1))),
            ("hard disk", Box::new(|p, r| drive(p, r, t, AMBER, Kind::HardDisk(Some(5400)), None, 0.6))),
            ("flat", Box::new(|p, r| drive(p, r, t, AMBER, Kind::SataSsd, Some(Cache::Own), 0.5))),
            ("usb", Box::new(|p, r| drive(p, r, t, AMBER, Kind::Usb, None, 0.5))),
            ("memory", Box::new(|p, r| memory(p, r, t, PURPLE, Some(0.55), false))),
            ("memory, idle", Box::new(|p, r| memory(p, r, t, PURPLE, None, false))),
            ("load", Box::new(|p, r| load(p, r, t, ORANGE, Some(91.0), Some(68.0), true))),
        ];
        let cell = vec2(420.0, 236.0);
        let columns = 4;
        let size = vec2(cell.x * columns as f32, cell.y * arts.len().div_ceil(columns) as f32);
        let picture = crate::offscreen::draw(size, 1.0, BG(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            for (n, (name, art)) in arts.iter().enumerate() {
                let at = Rect::from_min_size(pos2((n % columns) as f32 * cell.x, (n / columns) as f32 * cell.y), cell).shrink(6.0);
                ground(&painter, at, MUTED());
                art(&painter, at.shrink(10.0));
                painter.text(at.min + vec2(8.0, 4.0), Align2::LEFT_TOP, name, FontId::proportional(9.0), DIM());
            }
        });
        let data: Vec<u8> = picture.pixels.iter().flat_map(|p| p.to_array()).collect();
        image::save_buffer(file, &data, picture.size[0] as u32, picture.size[1] as u32, image::ColorType::Rgba8).unwrap();
    }
}
