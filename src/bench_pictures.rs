//! Moving pictures for the benchmarks that draw nothing themselves: what the processor, the
//! graphics card, the memory, the drive or the network is doing at the moment, as a drawing.

use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Stroke, StrokeKind};

use std::f32::consts::TAU;

use crate::benchmarks::{Live, Test};

const NIGHT: Color32 = Color32::from_rgb(9, 11, 18);

/// A number from 0 to 1 that always belongs to the same thing.
fn chance(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    (x & 0xFFFF) as f32 / 65535.0
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    crate::theme::lerp_color(a, b, t.clamp(0.0, 1.0))
}

pub fn draw(painter: &Painter, rect: Rect, test: Test, t: f64, live: &Live, color: Color32) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.rect_filled(rect, 10.0, NIGHT);
    let p = &painter;
    let s = t as f32;
    match test {
        Test::CpuPi => digits(p, rect, s, &live.text, color),
        Test::CpuFma => cores(p, rect, s, std::thread::available_parallelism().map_or(8, |n| n.get()), color),
        Test::GpuPeak | Test::GpuFp64 => cores(p, rect, s, 640, color),
        Test::CpuAi | Test::GpuAi => matrices(p, rect, s, color),
        Test::GpuConv => filter(p, rect, s, color),
        Test::CpuPrimes => primes(p, rect, s, color),
        Test::CpuSort => sorting(p, rect, s, color),
        Test::CpuVideo | Test::GpuDct => blocks(p, rect, s, color),
        Test::CpuAudio => spectrum(p, rect, s, color),
        Test::GpuReduce => tree(p, rect, s, color),
        Test::RamBandwidth | Test::GpuVram => stream(p, rect, s, color),
        Test::RamLatency => hops(p, rect, s, color),
        Test::StorageSeq | Test::StorageRandom => sectors(p, rect, s, test == Test::StorageRandom, color),
        _ => network(p, rect, s, color),
    }
}

/// The digits as they come, newest at the end.
fn digits(p: &Painter, rect: Rect, t: f32, text: &str, color: Color32) {
    p.text(rect.center(), Align2::CENTER_CENTER, "π", FontId::proportional(rect.height() * 0.8), color.gamma_multiply(0.07 + 0.02 * (t * 1.3).sin()));
    let font = FontId::monospace(20.0);
    let w = p.layout_no_wrap("0".repeat(20), font.clone(), color).size().x / 20.0;
    let h = 23.0;
    let (columns, rows) = (((rect.width() - 48.0) / w) as usize, ((rect.height() * 0.74) / h) as usize);
    if columns == 0 || rows == 0 {
        return;
    }
    let all: Vec<char> = std::iter::once('3').chain(std::iter::once('.')).chain(text.chars()).collect();
    let lines: Vec<String> = all.chunks(columns).map(|line| line.iter().collect()).collect();
    let first = lines.len().saturating_sub(rows);
    let shown = &lines[first..];
    for (i, line) in shown.iter().enumerate() {
        let newest = i + 1 == shown.len();
        let age = (shown.len() - 1 - i) as f32 / rows as f32;
        let ink = if newest { mix(color, Color32::WHITE, 0.55) } else { mix(color, NIGHT, 0.25 + 0.6 * age) };
        p.text(pos2(rect.left() + 24.0, rect.top() + 30.0 + i as f32 * h), Align2::LEFT_CENTER, line, font.clone(), ink);
    }
}

/// Everything that computes, each at work.
fn cores(p: &Painter, rect: Rect, t: f32, count: usize, color: Color32) {
    let area = Rect::from_min_max(rect.min + vec2(28.0, 28.0), pos2(rect.right() - 28.0, rect.bottom() - 110.0));
    let columns = ((count as f32 * area.width() / area.height().max(1.0)).sqrt().round() as usize).max(1);
    let rows = count.div_ceil(columns);
    let step = vec2(area.width() / columns as f32, area.height() / rows as f32);
    for i in 0..count {
        let (x, y) = (i % columns, i / columns);
        let phase = chance(i as u32) * TAU;
        let wave = 0.5 + 0.5 * (t * 5.0 - (x as f32 * 0.35 + y as f32 * 0.5)).sin();
        let hot = 0.25 + 0.45 * wave + 0.30 * (t * 9.0 + phase).sin().max(0.0);
        let cell = Rect::from_min_size(area.min + vec2(x as f32 * step.x, y as f32 * step.y), step).shrink((step.x.min(step.y) * 0.09).max(0.7));
        p.rect_filled(cell, (step.y * 0.14).min(8.0), mix(NIGHT, color, hot));
        if count <= 128 {
            p.rect_stroke(cell, (step.y * 0.14).min(8.0), Stroke::new(1.0_f32, color.gamma_multiply(0.7)), StrokeKind::Inside);
            p.text(cell.center(), Align2::CENTER_CENTER, i.to_string(), FontId::monospace((step.y * 0.26).clamp(9.0, 26.0)), Color32::from_white_alpha(170));
        }
    }
}

/// Row times column gives one number of the result.
fn matrices(p: &Painter, rect: Rect, t: f32, color: Color32) {
    const N: usize = 14;
    let side = (rect.width() / 3.9).min(rect.height() * 0.62);
    let y = rect.top() + (rect.height() - 90.0 - side) / 2.0 + 8.0;
    let gap = (rect.width() - side * 3.0) / 4.0;
    let now = ((t * 90.0) as usize) % (N * N);
    let (row, column) = (now / N, now % N);
    let cell = side / N as f32;
    for which in 0..3 {
        let left = rect.left() + gap + which as f32 * (side + gap);
        for i in 0..N * N {
            let (r, c) = (i / N, i % N);
            let base = chance((i + which * 977) as u32);
            let ink = match which {
                0 if r == row => mix(color, Color32::WHITE, 0.25 + 0.5 * base),
                1 if c == column => mix(color, Color32::WHITE, 0.25 + 0.5 * base),
                2 if i < now => mix(NIGHT, color, 0.35 + 0.6 * base),
                2 if i == now => Color32::WHITE,
                2 => mix(NIGHT, Color32::WHITE, 0.05),
                _ => mix(NIGHT, color, 0.10 + 0.24 * base),
            };
            p.rect_filled(Rect::from_min_size(pos2(left + c as f32 * cell, y + r as f32 * cell), vec2(cell, cell)).shrink(1.0), 2.0, ink);
        }
        if which < 2 {
            let sign = ["×", "="][which];
            p.text(pos2(left + side + gap / 2.0, y + side / 2.0), Align2::CENTER_CENTER, sign, FontId::proportional(34.0), Color32::from_white_alpha(170));
        }
    }
}

/// A small window that glides over a picture and leaves its answer beside it.
fn filter(p: &Painter, rect: Rect, t: f32, color: Color32) {
    const N: usize = 20;
    let side = (rect.width() / 2.6).min(rect.height() * 0.70);
    let y = rect.top() + (rect.height() - 90.0 - side) / 2.0 + 8.0;
    let gap = (rect.width() - side * 2.0) / 3.0;
    let cell = side / N as f32;
    let picture = |x: usize, y: usize| {
        let (dx, dy) = (x as f32 - 9.5, y as f32 - 9.5);
        let ring = ((dx * dx + dy * dy).sqrt() - 6.0).abs();
        (1.0 - ring * 0.45).max(0.0) + if dx.abs() < 1.6 && dy < 3.0 { 0.6 } else { 0.0 }
    };
    let now = ((t * 130.0) as usize) % ((N - 2) * (N - 2));
    let (nx, ny) = (now % (N - 2) + 1, now / (N - 2) + 1);
    let (left, right) = (rect.left() + gap, rect.left() + gap * 2.0 + side);
    for i in 0..N * N {
        let (x, y_) = (i % N, i / N);
        let at = |from: f32| Rect::from_min_size(pos2(from + x as f32 * cell, y + y_ as f32 * cell), vec2(cell, cell)).shrink(0.8);
        p.rect_filled(at(left), 2.0, mix(NIGHT, Color32::from_rgb(150, 160, 190), 0.10 + 0.7 * picture(x, y_).min(1.0)));
        if x > 0 && y_ > 0 && x < N - 1 && y_ < N - 1 {
            let edge = (picture(x + 1, y_) - picture(x - 1, y_)).abs() + (picture(x, y_ + 1) - picture(x, y_ - 1)).abs();
            let ready = (y_ - 1) * (N - 2) + x - 1 <= now;
            p.rect_filled(at(right), 2.0, if ready { mix(NIGHT, color, 0.12 + edge) } else { mix(NIGHT, Color32::WHITE, 0.04) });
        }
    }
    let window = Rect::from_min_size(pos2(left + (nx as f32 - 1.0) * cell, y + (ny as f32 - 1.0) * cell), vec2(cell, cell) * 3.0);
    let point = Rect::from_min_size(pos2(right + nx as f32 * cell, y + ny as f32 * cell), vec2(cell, cell));
    p.rect_stroke(window, 3.0, Stroke::new(2.0_f32, Color32::WHITE), StrokeKind::Outside);
    p.line_segment([window.right_center(), point.left_center()], Stroke::new(1.2_f32, color.gamma_multiply(0.8)));
    p.rect_filled(point, 2.0, Color32::WHITE);
}

/// The numbers in a spiral, the primes lit: they fall into lines that nobody has explained yet.
fn primes(p: &Painter, rect: Rect, t: f32, color: Color32) {
    let cell = (rect.height() / 33.0).max(9.0);
    let middle = pos2(rect.center().x, rect.center().y - 24.0);
    let most = 1800usize;
    let now = (((t * 420.0) as usize) % (most + 500)).min(most);
    let (mut x, mut y, mut dx, mut dy) = (0i32, 0i32, 1i32, 0i32);
    let (mut run, mut left, mut turns) = (1, 1, 0);
    for n in 1..=now {
        let prime = n > 1 && (2..).take_while(|d| d * d <= n).all(|d| n % d != 0);
        let at = middle + vec2(x as f32 * cell, y as f32 * cell);
        if prime {
            let fresh = 1.0 - ((now - n) as f32 / 160.0).min(1.0);
            p.rect_filled(Rect::from_center_size(at, vec2(cell, cell) * 0.72), 2.0, mix(mix(NIGHT, color, 0.85), Color32::WHITE, fresh));
        } else {
            p.circle_filled(at, cell * 0.09, Color32::from_white_alpha(26));
        }
        x += dx;
        y += dy;
        left -= 1;
        if left == 0 {
            (dx, dy) = (dy, -dx);
            turns += 1;
            if turns % 2 == 0 {
                run += 1;
            }
            left = run;
        }
    }
}

/// Small sorted pieces become larger ones until everything is in order.
fn sorting(p: &Painter, rect: Rect, t: f32, color: Color32) {
    const N: usize = 128;
    const LEVELS: usize = 7;
    let progress = (t * 0.32).fract() * (LEVELS as f32 + 1.4);
    let level = (progress as usize).min(LEVELS);
    let part = if level < LEVELS { progress.fract() } else { 0.0 };
    let start: Vec<f32> = (0..N).map(|i| chance(i as u32 + 7)).collect();
    let sorted = |size: usize| -> Vec<f32> {
        let mut v = start.clone();
        v.chunks_mut(size).for_each(|c| c.sort_by(f32::total_cmp));
        v
    };
    let (from, to) = (sorted(1 << level), sorted(1 << (level + 1).min(LEVELS)));
    let area = Rect::from_min_max(rect.min + vec2(30.0, 26.0), pos2(rect.right() - 30.0, rect.bottom() - 104.0));
    let w = area.width() / N as f32;
    let size = 1usize << (level + 1).min(LEVELS);
    for i in 0..N {
        // within each piece the merge runs from left to right
        let place = (i % size) as f32 / size as f32;
        let done = part > place;
        let value = if done { to[i] } else { from[i] };
        let head = level < LEVELS && (part - place).abs() < 0.02 + 1.0 / size as f32;
        let bar = Rect::from_min_max(pos2(area.left() + i as f32 * w, area.bottom() - (0.04 + 0.96 * value) * area.height()), pos2(area.left() + (i + 1) as f32 * w - 1.2, area.bottom()));
        p.rect_filled(bar, 2.0, if head { Color32::WHITE } else { mix(mix(NIGHT, color, 0.45), color, value) });
    }
}

/// A film, block by block: the pieces behind the head are already packed.
fn blocks(p: &Painter, rect: Rect, t: f32, color: Color32) {
    const W: usize = 48;
    let cell = rect.width() / W as f32;
    let rows = (rect.height() / cell).ceil() as usize;
    let head = ((t * 620.0) as usize) % (W * rows + 200);
    for i in 0..W * rows {
        let (x, y) = (i % W, i / W);
        let (u, v) = (x as f32 / W as f32, y as f32 / rows as f32);
        let wave = (u * 6.0 + t * 0.6).sin() + (v * 5.0 - t * 0.4).sin() + ((u + v) * 7.0 + t * 0.5).sin();
        let light = 0.5 + wave / 6.0;
        let packed = i < head;
        let level = if packed { (light * 7.0).round() / 7.0 } else { light };
        let ink = mix(mix(Color32::from_rgb(20, 24, 60), color, level), Color32::from_rgb(255, 214, 140), (level - 0.55).max(0.0) * 1.6);
        let at = Rect::from_min_size(rect.min + vec2(x as f32, y as f32) * cell, vec2(cell, cell));
        p.rect_filled(if packed { at.shrink(0.8) } else { at.expand(0.3) }, if packed { 2.0 } else { 0.0 }, if packed { ink } else { ink.gamma_multiply(0.55) });
        if i / 3 == head / 3 {
            p.rect_stroke(at, 2.0, Stroke::new(2.0_f32, Color32::WHITE), StrokeKind::Inside);
        }
    }
}

/// How loud every pitch is.
fn spectrum(p: &Painter, rect: Rect, t: f32, color: Color32) {
    const N: usize = 72;
    let area = Rect::from_min_max(rect.min + vec2(30.0, 20.0), pos2(rect.right() - 30.0, rect.bottom() - 100.0));
    let middle = area.top() + area.height() * 0.68;
    let w = area.width() / N as f32;
    for i in 0..N {
        let f = i as f32 / N as f32;
        let beat = (-((t * 2.0).fract()) * 5.0).exp();
        let bass = beat * (-(f * 9.0).powi(2)).exp();
        let voice = 0.5 * (-((f - 0.32 - 0.08 * (t * 0.9).sin()) * 8.0).powi(2)).exp() * (0.6 + 0.4 * (t * 7.0).sin());
        let air = 0.22 * (0.5 + 0.5 * (t * (3.0 + 6.0 * chance(i as u32)) + chance(i as u32 + 99) * TAU).sin()) * (1.0 - f * 0.4);
        let h = (0.03 + bass + voice + air).min(1.0) * area.height() * 0.66;
        let x = area.left() + i as f32 * w;
        let ink = mix(color, Color32::from_rgb(90, 200, 255), f);
        p.rect_filled(Rect::from_min_max(pos2(x + 1.0, middle - h), pos2(x + w - 1.0, middle)), 2.0, ink);
        p.rect_filled(Rect::from_min_max(pos2(x + 1.0, middle + 3.0), pos2(x + w - 1.0, middle + 3.0 + h * 0.42)), 2.0, ink.gamma_multiply(0.20));
    }
}

/// Many numbers become one, two at a time.
fn tree(p: &Painter, rect: Rect, t: f32, color: Color32) {
    const LEVELS: usize = 7;
    let area = Rect::from_min_max(rect.min + vec2(34.0, 26.0), pos2(rect.right() - 34.0, rect.bottom() - 108.0));
    let place = |level: usize, i: usize| {
        let count = 1usize << (LEVELS - 1 - level);
        pos2(area.left() + (i as f32 + 0.5) / count as f32 * area.width(), area.top() + level as f32 / (LEVELS - 1) as f32 * area.height())
    };
    let front = (t * 0.55).fract() * (LEVELS as f32 + 0.8);
    for level in 0..LEVELS {
        for i in 0..1usize << (LEVELS - 1 - level) {
            let at = place(level, i);
            let lit = (1.0 - (front - level as f32).abs()).clamp(0.0, 1.0);
            if level + 1 < LEVELS {
                let to = place(level + 1, i / 2);
                p.line_segment([at, to], Stroke::new(1.0_f32, mix(Color32::from_white_alpha(24), color, lit * 0.7)));
                let way = front - level as f32;
                if (0.0..1.0).contains(&way) {
                    p.circle_filled(at + (to - at) * way, 2.6, Color32::WHITE);
                }
            }
            p.circle_filled(at, 2.5 + level as f32 * 1.6, mix(mix(NIGHT, color, 0.6), Color32::WHITE, lit * 0.6));
        }
    }
}

/// Blocks that travel from one chip to the other.
fn stream(p: &Painter, rect: Rect, t: f32, color: Color32) {
    let h = rect.height() - 110.0;
    let chip = vec2(rect.width() * 0.13, h * 0.78);
    let y = rect.top() + 20.0 + h / 2.0;
    let (left, right) = (Rect::from_center_size(pos2(rect.left() + chip.x, y), chip), Rect::from_center_size(pos2(rect.right() - chip.x, y), chip));
    const LANES: usize = 18;
    for lane in 0..LANES {
        let ly = left.top() + (lane as f32 + 0.5) / LANES as f32 * chip.y;
        p.hline(left.right()..=right.left(), ly, Stroke::new(1.0_f32, Color32::from_white_alpha(14)));
        for k in 0..5 {
            let way = (t * (0.7 + 0.5 * chance(lane as u32)) + k as f32 / 5.0 + chance(lane as u32 + 40)).fract();
            let x = left.right() + (right.left() - left.right()) * way;
            let size = vec2(26.0 + 20.0 * chance((lane * 7 + k) as u32), (chip.y / LANES as f32 * 0.52).min(12.0));
            let block = Rect::from_center_size(pos2(x, ly), size).intersect(Rect::from_x_y_ranges(left.right()..=right.left(), rect.y_range()));
            if block.is_positive() {
                p.rect_filled(block, 3.0, mix(color, Color32::WHITE, 0.45 * chance((lane * 13 + k) as u32)));
            }
        }
    }
    for chip in [left, right] {
        p.rect_filled(chip, 8.0, mix(NIGHT, color, 0.18));
        p.rect_stroke(chip, 8.0, Stroke::new(1.5_f32, color), StrokeKind::Inside);
        for i in 0..8 {
            let row = Rect::from_min_size(pos2(chip.left() + 10.0, chip.top() + 12.0 + i as f32 * (chip.height() - 24.0) / 8.0), vec2(chip.width() - 20.0, (chip.height() - 24.0) / 8.0 - 5.0));
            p.rect_filled(row, 3.0, mix(NIGHT, color, 0.25 + 0.35 * (t * 4.0 + i as f32).sin().max(0.0)));
        }
    }
}

/// Every step leads to a place that nobody could foresee.
fn hops(p: &Painter, rect: Rect, t: f32, color: Color32) {
    const W: usize = 40;
    let area = Rect::from_min_max(rect.min + vec2(26.0, 24.0), pos2(rect.right() - 26.0, rect.bottom() - 104.0));
    let cell = area.width() / W as f32;
    let rows = ((area.height() / cell) as usize).max(1);
    let place = |n: usize| {
        let i = (chance(n as u32 * 31 + 5) * (W * rows) as f32) as usize % (W * rows);
        area.min + vec2((i % W) as f32 + 0.5, (i / W) as f32 + 0.5) * cell
    };
    for i in 0..W * rows {
        let at = area.min + vec2((i % W) as f32 + 0.5, (i / W) as f32 + 0.5) * cell;
        p.rect_filled(Rect::from_center_size(at, vec2(cell, cell) * 0.8), 2.0, mix(NIGHT, Color32::WHITE, 0.05));
    }
    let now = t * 9.0;
    let last = now as usize;
    for back in (0..14usize).rev() {
        if last < back {
            continue;
        }
        let (from, to) = (place(last - back), place(last - back + 1));
        let way = if back == 0 { now.fract() } else { 1.0 };
        let fade = 1.0 - back as f32 / 14.0;
        p.line_segment([from, from + (to - from) * way], Stroke::new(1.0 + 1.5 * fade, color.gamma_multiply(fade * 0.9)));
        p.rect_filled(Rect::from_center_size(from, vec2(cell, cell) * 0.8), 2.0, mix(NIGHT, color, 0.3 + 0.7 * fade));
    }
}

/// The surface of the drive: written in one go, or here and there.
fn sectors(p: &Painter, rect: Rect, t: f32, random: bool, color: Color32) {
    const W: usize = 48;
    let area = Rect::from_min_max(rect.min + vec2(26.0, 24.0), pos2(rect.right() - 26.0, rect.bottom() - 104.0));
    let cell = area.width() / W as f32;
    let rows = ((area.height() / cell) as usize).max(1);
    let count = W * rows;
    let head = ((t * 260.0) as usize) % (count + 80);
    for i in 0..count {
        let lit = if random {
            // each place flashes at moments of its own
            let turn = t * 1.6 + chance(i as u32) * 23.0;
            (1.0 - turn.fract() * 5.0).max(0.0) * f32::from(chance((turn as u32).wrapping_mul(977) ^ i as u32) > 0.72)
        } else if i <= head {
            0.34 + 0.66 * (1.0 - ((head - i) as f32 / 60.0).min(1.0))
        } else {
            0.0
        };
        let at = area.min + vec2((i % W) as f32 + 0.5, (i / W) as f32 + 0.5) * cell;
        let ink = if lit > 0.0 { mix(mix(NIGHT, color, 0.3), color, lit) } else { mix(NIGHT, Color32::WHITE, 0.06) };
        p.rect_filled(Rect::from_center_size(at, vec2(cell, cell) * 0.82), 2.0, ink);
    }
}

/// Packets between this PC and the rest of the world.
fn network(p: &Painter, rect: Rect, t: f32, color: Color32) {
    let middle = pos2(rect.center().x, rect.center().y - 28.0);
    let reach = vec2(rect.width() * 0.40, rect.height() * 0.33);
    for i in 0..14 {
        let a = i as f32 / 14.0 * TAU + 0.2 + (t * 0.05);
        let far = 0.72 + 0.28 * chance(i as u32);
        let at = middle + vec2(a.cos() * reach.x, a.sin() * reach.y) * far;
        let bend: Pos2 = middle + (at - middle) * 0.5 + vec2(-(at - middle).y, (at - middle).x) * 0.16;
        let point = |k: f32| {
            let (u, v) = (1.0 - k, k);
            pos2(u * u * middle.x + 2.0 * u * v * bend.x + v * v * at.x, u * u * middle.y + 2.0 * u * v * bend.y + v * v * at.y)
        };
        let line: Vec<Pos2> = (0..=16).map(|k| point(k as f32 / 16.0)).collect();
        p.add(egui::Shape::line(line, Stroke::new(1.2_f32, color.gamma_multiply(0.28))));
        for k in 0..3 {
            let way = (t * (0.35 + 0.3 * chance(i as u32 + 60)) + k as f32 / 3.0 + chance(i as u32 + 9)).fract();
            let way = if i % 2 == 0 { way } else { 1.0 - way };
            p.circle_filled(point(way), 3.0, mix(color, Color32::WHITE, 0.5));
        }
        p.circle_filled(at, 7.0, mix(NIGHT, color, 0.55));
        p.circle_stroke(at, 7.0, Stroke::new(1.2_f32, color));
    }
    let pulse = 0.5 + 0.5 * (t * 3.0).sin();
    p.circle_filled(middle, 34.0 + 6.0 * pulse, color.gamma_multiply(0.10));
    let screen = Rect::from_center_size(middle, vec2(44.0, 28.0));
    p.rect_filled(screen, CornerRadius::same(4), mix(NIGHT, color, 0.45));
    p.rect_stroke(screen, 4.0, Stroke::new(1.6_f32, color), StrokeKind::Inside);
    p.hline(middle.x - 28.0..=middle.x + 28.0, screen.bottom() + 5.0, Stroke::new(3.0_f32, color));
}
