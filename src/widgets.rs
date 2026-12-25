//! Custom-painted widgets: ring gauges, sparklines, bars, tags, cards, tables.

use std::ops::Range;
use std::sync::Arc;

use egui::epaint::Mesh;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Ui, UiBuilder, WidgetInfo, WidgetType};

use crate::theme::*;
use crate::zoom;

// ---- formatting ------------------------------------------------------------

pub fn fmt_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} TiB", b / (1024.0 * 1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GiB", b / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.0} MiB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.0} KiB", b / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn fmt_gib(bytes: u64) -> String {
    format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

pub fn fmt_mib(bytes: u64) -> String {
    group_thousands(bytes / (1024 * 1024)) + " MiB"
}

pub fn fmt_rate(bytes_per_s: f64) -> String {
    // the sum of no adapters is -0.0
    let bytes_per_s = bytes_per_s + 0.0;
    if bytes_per_s >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB/s", bytes_per_s / (1024.0 * 1024.0 * 1024.0))
    } else if bytes_per_s >= 1024.0 * 1024.0 {
        format!("{:.1} MB/s", bytes_per_s / (1024.0 * 1024.0))
    } else if bytes_per_s >= 1024.0 {
        format!("{:.0} KB/s", bytes_per_s / 1024.0)
    } else {
        format!("{bytes_per_s:.0} B/s")
    }
}

/// Network rate in the user's unit (bits/s or bytes/s).
pub fn fmt_net_rate(bytes_per_s: f64) -> String {
    if bits_per_second() {
        fmt_bits_rate(bytes_per_s)
    } else {
        fmt_rate(bytes_per_s)
    }
}

/// The speed of a connection, "300 Mb/s" or "2.5 Gb/s": what it could do, so without empty decimals.
pub fn fmt_link(bytes_per_s: f64) -> String {
    let text = fmt_bits_rate(bytes_per_s);
    match text.split_once(' ') {
        Some((number, unit)) if number.contains('.') => format!("{} {unit}", number.trim_end_matches('0').trim_end_matches('.')),
        _ => text,
    }
}

/// "link 866 Mb/s", or only that it is up where the system does not tell the speed (Wi-Fi on Linux).
pub fn link_words(bandwidth_bps: Option<f64>) -> String {
    match bandwidth_bps {
        Some(speed) if speed > 0.0 => format!("link {}", fmt_link(speed)),
        Some(_) => "link down".to_owned(),
        None => "link up".to_owned(),
    }
}

pub fn fmt_bits_rate(bytes_per_s: f64) -> String {
    let bits = bytes_per_s * 8.0 + 0.0;
    if bits >= 1e9 {
        format!("{:.2} Gb/s", bits / 1e9)
    } else if bits >= 1e6 {
        format!("{:.1} Mb/s", bits / 1e6)
    } else if bits >= 1e3 {
        format!("{:.0} kb/s", bits / 1e3)
    } else {
        format!("{bits:.0} b/s")
    }
}

pub fn fmt_count(v: f64) -> String {
    if v >= 1e6 {
        format!("{:.2} M", v / 1e6)
    } else if v >= 1e4 {
        format!("{:.1} k", v / 1e3)
    } else if v >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (d, h, m) = (s / 86_400, (s / 3600) % 24, (s / 60) % 60);
    if d > 0 {
        format!("{d}d {h:02}h {m:02}m")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {:02}s", s % 60)
    } else {
        format!("{s}s")
    }
}

/// "0.4 Wh", "53 Wh", "1.24 kWh"
pub fn fmt_energy(wh: f64) -> String {
    match wh {
        w if w < 10.0 => format!("{w:.1} Wh"),
        w if w < 1000.0 => format!("{w:.0} Wh"),
        w => format!("{:.2} kWh", w / 1000.0),
    }
}

/// An amount with its currency: signs go in front ("$1.20"), names behind ("1.20 PKR").
pub fn fmt_money(amount: f64, currency: &str) -> String {
    let currency = currency.trim();
    let (less, number) = if amount > 0.0 && amount < 0.01 { ("< ", "0.01".to_owned()) } else { ("", format!("{amount:.2}")) };
    match currency.chars().count() {
        0 => format!("{less}{number}"),
        1 => format!("{less}{currency}{number}"),
        _ => format!("{less}{number} {currency}"),
    }
}

pub fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn opt_pct<T: Into<f64>>(v: Option<T>) -> String {
    v.map(|v| format!("{:.0}%", v.into())).unwrap_or_else(|| "—".to_owned())
}

pub fn opt_f(v: Option<f32>, decimals: usize, unit: &str) -> String {
    v.map(|v| format!("{v:.*}{unit}", decimals)).unwrap_or_else(|| "—".to_owned())
}

pub fn dash() -> String {
    "—".to_owned()
}

/// A value that costs something to find out: made once and kept for so many seconds.
pub fn kept<T: Clone + Send + Sync + 'static>(ui: &Ui, name: &str, seconds: f64, make: impl FnOnce() -> T) -> T {
    let id = egui::Id::new(("kept", name));
    let now = ui.input(|i| i.time);
    if let Some((at, value)) = ui.data(|d| d.get_temp::<(f64, T)>(id)) {
        if now - at < seconds {
            return value;
        }
    }
    let value = make();
    ui.data_mut(|d| d.insert_temp(id, (now, value.clone())));
    value
}

/// Names that are left out of something; a click on one takes it off the list. Tells whether that happened.
pub fn left_out(ui: &mut Ui, title: &str, names: &mut Vec<String>) -> bool {
    if names.is_empty() {
        return false;
    }
    ui.label(RichText::new(title).size(11.0).color(MUTED()));
    let mut back = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for (i, name) in names.iter().enumerate() {
            if ghost_button(ui, Some(crate::icons::Icon::Close), name, MUTED()).clicked() {
                back = Some(i);
            }
        }
    });
    if let Some(i) = back {
        names.remove(i);
    }
    back.is_some()
}

/// The value is made again at the next look.
pub fn forget_kept<T: Clone + Send + Sync + 'static>(ui: &Ui, name: &str) {
    ui.data_mut(|d| d.remove::<(f64, T)>(egui::Id::new(("kept", name))));
}

// ---- widgets ---------------------------------------------------------------

/// A 270° arc gauge with a big value in the middle and a label underneath.
pub fn ring_gauge(ui: &mut Ui, size: f32, frac: Option<f32>, color: Color32, value: &str, label: &str, sub: &str) {
    let cell = if ui.layout().is_horizontal() { size * 1.9 } else { ui.available_width().max(size) };
    let (rect, _) = ui.allocate_exact_size(vec2(size, size + 32.0), Sense::hover());
    let painter = ui.painter();
    let clip = ui.clip_rect();
    let to_edge = (rect.center().x - clip.left()).min(clip.right() - rect.center().x) - 1.0;
    let caption_room = cell.min(2.0 * to_edge).max(24.0);
    let stroke_w = size * 0.09;
    let center = pos2(rect.center().x, rect.top() + size / 2.0);
    let radius = size / 2.0 - stroke_w / 2.0 - 1.0;
    let start = 135f32.to_radians();
    let sweep = 270f32.to_radians();
    let arc = |from: f32, to: f32| -> Vec<Pos2> {
        let n = (((to - from).abs() / sweep) * 96.0).ceil().max(2.0) as usize;
        (0..=n)
            .map(|i| {
                let a = from + (to - from) * i as f32 / n as f32;
                center + radius * vec2(a.cos(), a.sin())
            })
            .collect()
    };
    let track = arc(start, start + sweep);
    painter.circle_filled(track[0], stroke_w / 2.0, TRACK());
    painter.circle_filled(*track.last().unwrap(), stroke_w / 2.0, TRACK());
    painter.add(Shape::line(track, stroke(stroke_w, TRACK())));
    if let Some(f) = frac {
        let f = f.clamp(0.0, 1.0);
        if f > 0.002 {
            let pts = arc(start, start + sweep * f);
            let first = pts[0];
            let last = *pts.last().unwrap();
            painter.circle_filled(last, stroke_w * 1.1, color.gamma_multiply(0.25));
            painter.add(Shape::line(pts, stroke(stroke_w, color)));
            painter.circle_filled(first, stroke_w / 2.0, color);
            painter.circle_filled(last, stroke_w / 2.0, color);
        }
    }
    // heartbeat pulse under load (optional animation)
    if let Some(f) = frac {
        if animations() && f >= 0.5 {
            let t = ui.input(|i| i.time);
            let period = 1.6 - 0.9 * f.clamp(0.0, 1.0) as f64;
            let phase = ((t % period) / period) as f32;
            let reach = (to_edge - radius - stroke_w / 2.0 - 3.0).clamp(0.0, 10.0);
            let r = radius + stroke_w / 2.0 + 2.0 + reach * phase;
            let alpha = ((1.0 - phase) * 0.45 * f) as f32;
            painter.circle_stroke(center, r, stroke(1.5, color.gamma_multiply(alpha)));
            crate::theme::anim_tick(ui.ctx());
        }
    }
    // the value shrinks to stay inside the ring ("14.91 GiB", "128.5 GiB", "1,024 MHz" …);
    // in a small ring the decimals go before anything is cut off
    let inner_w = size - 2.0 * stroke_w - 4.0;
    let mut candidates = vec![value.to_owned()];
    if let Some(dot) = value.find('.') {
        let rest = &value[dot + 1..];
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits >= 2 {
            candidates.push(format!("{}.{}{}", &value[..dot], &rest[..1], &rest[digits..]));
        }
        candidates.push(format!("{}{}", &value[..dot], &rest[digits..]));
    }
    let mut shown_font = None;
    for (i, candidate) in candidates.iter().enumerate() {
        let (shown, font) = fit_text(painter, candidate, size * 0.235, 7.5, inner_w, TEXT());
        if !shown.ends_with('…') || i + 1 == candidates.len() {
            shown_font = Some((shown, font));
            break;
        }
    }
    let (shown, font) = shown_font.unwrap_or_else(|| (value.to_owned(), FontId::proportional(9.0)));
    painter.text(center, Align2::CENTER_CENTER, shown, font, TEXT());
    let (label, font) = fit_text(painter, label, 10.5, 8.0, caption_room, MUTED());
    painter.text(pos2(center.x, rect.top() + size + 4.0), Align2::CENTER_TOP, label, font, MUTED());
    let (sub, font) = fit_text(painter, sub, 10.0, 7.5, caption_room, DIM());
    painter.text(pos2(center.x, rect.top() + size + 18.0), Align2::CENTER_TOP, sub, font, DIM());
}

/// Gradient-filled sparkline, newest value at the right edge. NaN = gap.
pub fn sparkline(ui: &mut Ui, values: &[f32], max: f32, color: Color32, size: egui::Vec2, capacity: usize) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    sparkline_in(ui.painter(), rect, values, max, color, capacity, true);
}

pub fn sparkline_in(painter: &egui::Painter, rect: Rect, values: &[f32], max: f32, color: Color32, capacity: usize, background: bool) {
    if background {
        painter.rect_filled(rect, 5.0, faint(5));
    }
    let inner = rect.shrink2(vec2(2.0, 3.0));
    if background {
        let y = inner.bottom() - inner.height() * 0.5;
        painter.line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], stroke(1.0, faint(10)));
    }
    let n = values.len();
    let max = if max.is_finite() && max > 0.0 { max } else { 1.0 };
    if n < 2 {
        return;
    }
    let denom = (capacity.max(2) - 1) as f32;
    let offset = capacity.saturating_sub(n) as f32;
    let x_of = |i: usize| inner.left() + (offset + i as f32) / denom * inner.width();
    let y_of = |v: f32| inner.bottom() - (v / max).clamp(0.0, 1.0) * inner.height();

    let top = color.gamma_multiply(0.38);
    let bottom = color.gamma_multiply(0.02);
    let mut segment: Vec<Pos2> = Vec::new();
    let mut last_point: Option<Pos2> = None;
    let flush = |segment: &mut Vec<Pos2>| {
        if segment.len() >= 2 {
            let mut mesh = Mesh::default();
            for (i, p) in segment.iter().enumerate() {
                mesh.colored_vertex(*p, top);
                mesh.colored_vertex(pos2(p.x, inner.bottom()), bottom);
                if i > 0 {
                    let b = (i * 2) as u32;
                    mesh.add_triangle(b - 2, b - 1, b);
                    mesh.add_triangle(b - 1, b + 1, b);
                }
            }
            painter.add(Shape::mesh(mesh));
            painter.add(Shape::line(std::mem::take(segment), stroke(1.5, color)));
        } else {
            segment.clear();
        }
    };
    for (i, v) in values.iter().enumerate() {
        if v.is_nan() {
            flush(&mut segment);
            continue;
        }
        let p = pos2(x_of(i), y_of(*v));
        segment.push(p);
        last_point = Some(p);
    }
    flush(&mut segment);
    if let Some(p) = last_point {
        painter.circle_filled(p, 2.4, color);
    }
}

/// Label + value on one line with a thin progress bar underneath.
pub fn hbar(ui: &mut Ui, label: &str, value: &str, frac: Option<f32>, color: Color32) {
    let height = 26.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.text(pos2(rect.left(), rect.top() + 6.0), Align2::LEFT_CENTER, label, FontId::proportional(11.5), MUTED());
    painter.text(pos2(rect.right(), rect.top() + 6.0), Align2::RIGHT_CENTER, value, FontId::monospace(11.5), TEXT());
    let bar = Rect::from_min_max(pos2(rect.left(), rect.top() + 17.0), pos2(rect.right(), rect.top() + 22.0));
    painter.rect_filled(bar, 3.0, TRACK());
    if let Some(f) = frac {
        let f = f.clamp(0.0, 1.0);
        if f > 0.0 {
            let w = (bar.width() * f).max(5.0);
            painter.rect_filled(Rect::from_min_size(bar.min, vec2(w, bar.height())), 3.0, color);
        }
    }
}

/// Thin inline bar (no labels).
pub fn mini_bar(ui: &mut Ui, frac: f32, color: Color32, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, TRACK());
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        painter.rect_filled(Rect::from_min_size(rect.min, vec2((rect.width() * f).max(2.0), rect.height())), 2.0, color);
    }
}

/// Vertical bar for per-core grids: value text above, bar below, its name under it if it has one.
pub fn vbar(ui: &mut Ui, frac: f32, color: Color32, label: &str, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    let name_h = if label.is_empty() { 0.0 } else { 11.0 };
    let bar = Rect::from_min_max(pos2(rect.left(), rect.top() + 12.0), pos2(rect.right(), rect.bottom() - name_h));
    painter.rect_filled(bar, 2.0, TRACK());
    let f = frac.clamp(0.0, 1.0);
    let h = (bar.height() * f).max(2.0);
    painter.rect_filled(Rect::from_min_max(pos2(bar.left(), bar.bottom() - h), bar.max), 2.0, color);
    painter.text(
        pos2(rect.center().x, rect.top() + 5.0),
        Align2::CENTER_CENTER,
        format!("{:.0}", f * 100.0),
        FontId::proportional(9.5),
        TEXT(),
    );
    painter.text(pos2(rect.center().x, rect.bottom() - 5.0), Align2::CENTER_CENTER, label, FontId::proportional(9.0), DIM());
}

/// Small rounded pill with tinted background.
pub fn tag(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(10.5), color);
    let pad = vec2(7.0, 3.0);
    let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0, Sense::hover());
    ui.painter().rect_filled(rect, 6.0, color.gamma_multiply(0.16));
    ui.painter().galley(rect.min + pad, galley, color);
}

/// Value over a small caption. Long values are truncated to the cell (full text on hover).
pub fn stat(ui: &mut Ui, label: &str, value: &str, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let max_w = ui.available_width();
        let fits = ui.painter().layout_no_wrap(value.to_owned(), FontId::proportional(13.5), color).size().x <= max_w;
        if fits || max_w < 30.0 {
            ui.add(egui::Label::new(RichText::new(value).size(13.5).color(color)).wrap_mode(egui::TextWrapMode::Extend));
        } else {
            ui.add(egui::Label::new(RichText::new(value).size(13.5).color(color)).truncate()).on_hover_text(value);
        }
        ui.add(egui::Label::new(RichText::new(label).size(10.0).color(MUTED())).truncate());
    });
}

/// The parts that say something, with a dot between them.
pub fn together<const N: usize>(parts: [String; N]) -> String {
    parts.into_iter().filter(|part| !part.trim().is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// Grid of stats, `columns` wide.
pub fn stat_grid(ui: &mut Ui, id: &str, columns: usize, items: &[(String, String)]) {
    // what a dash stands for on Windows comes with the next reading or with more rights; Linux
    // never tells it
    let known = |(_, value): &&(String, String)| cfg!(windows) || !value.chars().all(|c| matches!(c, '\u{2014}' | '/' | ' '));
    let items: Vec<&(String, String)> = items.iter().filter(known).collect();
    if items.is_empty() {
        return;
    }
    egui::Grid::new(id)
        .num_columns(columns)
        .spacing([14.0, 8.0])
        .min_col_width(ui.available_width() / columns as f32 - 14.0)
        .show(ui, |ui| {
            for (i, (label, value)) in items.iter().enumerate() {
                stat(ui, label, value, TEXT());
                if (i + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        });
}

/// Where the rows of a name/value list go: found once, used until a text or the width changes.
struct PairLayout {
    columns: Vec<PairColumn>,
    column_w: f32,
    height: f32,
}

struct PairColumn {
    first: usize,
    name_w: f32,
    /// Height of each row of this column.
    rows: Vec<f32>,
}

const PAIR_ROW: f32 = 19.0;
const PAIR_PAD: f32 = 6.0;
const PAIR_GAP: f32 = 18.0;
const PAIR_BETWEEN: f32 = 12.0;

impl PairLayout {
    /// `names` are the widths of the names, `values` tells how high a value is at a width.
    fn new(width: f32, count: usize, names: &[f32], values: &dyn Fn(usize, f32) -> f32) -> Self {
        let column_w = ((width - PAIR_GAP * (count as f32 - 1.0)) / count as f32).max(60.0);
        let name_width = |rows: Range<usize>| names[rows].iter().copied().fold(0.0f32, f32::max).min((column_w - 2.0 * PAIR_PAD) * 0.45);
        let row_height = |row: usize, name_w: f32| values(row, (column_w - 2.0 * PAIR_PAD - name_w - PAIR_BETWEEN).max(40.0));
        // the rows in their order, split so that the highest column is as low as possible
        let all = name_width(0..names.len());
        let heights: Vec<f32> = (0..names.len()).map(|row| row_height(row, all)).collect();
        let split = |limit: f32| {
            let mut starts = vec![0usize];
            let mut filled = 0.0;
            for (row, h) in heights.iter().enumerate() {
                if filled > 0.0 && filled + h > limit + 0.01 {
                    starts.push(row);
                    filled = 0.0;
                }
                filled += h;
            }
            starts
        };
        let (mut low, mut high) = (heights.iter().copied().fold(0.0f32, f32::max), heights.iter().sum::<f32>());
        for _ in 0..14 {
            let middle = (low + high) / 2.0;
            if split(middle).len() <= count {
                high = middle;
            } else {
                low = middle;
            }
        }
        let starts = split(high);
        let columns: Vec<PairColumn> = starts
            .iter()
            .enumerate()
            .map(|(i, first)| {
                let end = starts.get(i + 1).copied().unwrap_or(names.len());
                // a column of short names leaves more room for its values
                let name_w = name_width(*first..end);
                PairColumn {
                    first: *first,
                    name_w,
                    rows: (*first..end).map(|row| row_height(row, name_w)).collect(),
                }
            })
            .collect();
        let height = columns.iter().map(|c| c.rows.iter().sum::<f32>()).fold(0.0, f32::max);
        Self { columns, column_w, height }
    }

    fn wrapped(&self) -> usize {
        self.columns.iter().flat_map(|c| &c.rows).filter(|h| **h > PAIR_ROW + 1.0).count()
    }
}

/// Names and values in as many columns as make the list shorter. Long values wrap, names that are
/// too long are cut and shown on hover; every value can be selected and copied.
pub fn kv_list(ui: &mut Ui, id: &str, rows: &[(String, String)]) {
    const NARROWEST: f32 = 215.0;
    if rows.is_empty() {
        return;
    }
    let width = ui.available_width().max(60.0);
    let name_font = FontId::proportional(11.0);
    let value_font = FontId::monospace(11.5);
    let id = ui.make_persistent_id(("pairs", id));
    let same = egui::util::hash((rows, width.round() as i32, ui.ctx().pixels_per_point().to_bits()));
    let known: Option<(u64, Arc<PairLayout>)> = ui.data(|d| d.get_temp(id));
    let layout = match known {
        Some((of, layout)) if of == same => layout,
        known => {
            let painter = ui.painter();
            let names: Vec<f32> = rows.iter().map(|(name, _)| painter.layout_no_wrap(name.clone(), name_font.clone(), MUTED()).size().x.ceil()).collect();
            let natural: Vec<f32> = rows.iter().map(|(_, value)| painter.layout_no_wrap(value.clone(), value_font.clone(), TEXT()).size().x.ceil()).collect();
            let value_height = |row: usize, space: f32| {
                let value = &rows[row].1;
                if natural[row] <= space && !value.contains('\n') {
                    return PAIR_ROW;
                }
                (painter.layout(value.clone(), value_font.clone(), TEXT(), space).size().y + 5.0).max(PAIR_ROW)
            };
            let most = (((width + PAIR_GAP) / (NARROWEST + PAIR_GAP)) as usize).clamp(1, 4).min(rows.len());
            let mut best = PairLayout::new(width, 1, &names, &value_height);
            let one_column_wrapped = best.wrapped();
            let before = known.map(|(_, layout)| layout.columns.len());
            for count in 2..=most {
                let next = PairLayout::new(width, count, &names, &value_height);
                // another column must save space without breaking many more values into lines;
                // the number of columns in use is kept while it is nearly as good
                let saved = best.height - next.height;
                let needed = if before == Some(count) { -0.5 } else { 1.5 } * PAIR_ROW;
                if saved > needed && next.wrapped() <= one_column_wrapped + rows.len() / 3 {
                    best = next;
                }
            }
            let layout = Arc::new(best);
            ui.data_mut(|d| d.insert_temp(id, (same, Arc::clone(&layout))));
            layout
        }
    };

    let (area, _) = ui.allocate_exact_size(vec2(width, layout.height), Sense::hover());
    for (c, column) in layout.columns.iter().enumerate() {
        let left = area.left() + c as f32 * (layout.column_w + PAIR_GAP);
        let mut top = area.top();
        for (i, height) in column.rows.iter().enumerate() {
            let place = Rect::from_min_size(pos2(left, top), vec2(layout.column_w, *height));
            top += height;
            if !ui.is_rect_visible(place) {
                continue;
            }
            let row = column.first + i;
            let (name, value) = &rows[row];
            if i % 2 == 0 {
                ui.painter().rect_filled(place, 4.0, faint(5));
            }
            // the name sits on the first line of the value
            let first_line = place.top() + PAIR_ROW / 2.0;
            let (shown, font) = fit_text(ui.painter(), name, 11.0, 10.0, column.name_w + 0.5, MUTED());
            let name_at = ui.painter().text(pos2(place.left() + PAIR_PAD, first_line), Align2::LEFT_CENTER, &shown, font, MUTED());
            if shown != *name {
                ui.interact(name_at, id.with(("name", row)), Sense::hover()).on_hover_text(name);
            }
            let value_left = place.left() + PAIR_PAD + column.name_w + PAIR_BETWEEN;
            let galley = ui.painter().layout(value.clone(), value_font.clone(), TEXT(), (place.right() - PAIR_PAD - value_left).max(40.0));
            let line = galley.rows.first().map(|r| r.rect.height()).unwrap_or(PAIR_ROW);
            let at = pos2(value_left, first_line - line / 2.0);
            let response = ui.interact(Rect::from_min_size(at, galley.size()), id.with(row), Sense::CLICK | Sense::DRAG);
            response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("{name}: {value}")));
            egui::text_selection::LabelSelectionState::label_text_selection(ui, &response, at, galley, TEXT(), egui::Stroke::NONE);
        }
    }
}

/// Pills with a hover explanation each, laid out in rows that never run past the available width.
pub fn tag_row_tips(ui: &mut Ui, tags: &[(&str, Color32, &str)]) {
    let max_w = ui.available_width();
    let font = FontId::proportional(10.5);
    let pad = vec2(7.0, 3.0);
    let gap = 4.0;
    let mut row: Vec<(String, Color32, String)> = Vec::new();
    let mut row_w = 0.0f32;
    let flush = |ui: &mut Ui, row: &mut Vec<(String, Color32, String)>| {
        if row.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (text, color, tip) in row.iter() {
                let galley = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(10.5), *color);
                let (rect, resp) = ui.allocate_exact_size(galley.size() + pad * 2.0, Sense::hover());
                ui.painter().rect_filled(rect, 6.0, color.gamma_multiply(if resp.hovered() { 0.3 } else { 0.16 }));
                ui.painter().galley(rect.min + pad, galley, *color);
                if !tip.is_empty() {
                    resp.on_hover_text(tip);
                }
            }
        });
        row.clear();
    };
    for (text, color, tip) in tags {
        let w = ui.painter().layout_no_wrap(text.to_string(), font.clone(), *color).size().x + pad.x * 2.0;
        if !row.is_empty() && row_w + gap + w > max_w {
            flush(ui, &mut row);
            row_w = 0.0;
        }
        row_w += if row.is_empty() { w } else { gap + w };
        row.push((text.to_string(), *color, tip.to_string()));
    }
    flush(ui, &mut row);
}

/// Pills laid out in rows that never run past the available width.
pub fn tag_row(ui: &mut Ui, tags: &[(&str, Color32)]) {
    let max_w = ui.available_width();
    let font = FontId::proportional(10.5);
    let pad = vec2(7.0, 3.0);
    let gap = 4.0;
    let mut row: Vec<(String, Color32, f32)> = Vec::new();
    let mut row_w = 0.0f32;
    let flush = |ui: &mut Ui, row: &mut Vec<(String, Color32, f32)>| {
        if row.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (text, color, _) in row.iter() {
                tag(ui, text, *color);
            }
        });
        row.clear();
    };
    for (text, color) in tags {
        let w = ui.painter().layout_no_wrap(text.to_string(), font.clone(), *color).size().x + pad.x * 2.0;
        if !row.is_empty() && row_w + gap + w > max_w {
            flush(ui, &mut row);
            row_w = 0.0;
        }
        row_w += if row.is_empty() { w } else { gap + w };
        row.push((text.to_string(), *color, w));
    }
    flush(ui, &mut row);
}

/// Name and value in one or two columns, `name_w` points for the names; a value that is too long is
/// cut and shown on hover.
pub fn fact_rows(ui: &mut Ui, facts: &[(&'static str, String)], columns: usize, name_w: f32) {
    let gap = 14.0;
    let width = (ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32;
    let rows = facts.len().div_ceil(columns);
    for row in 0..rows {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 15.0), Sense::hover());
        for column in 0..columns {
            let Some((name, value)) = facts.get(row + column * rows) else { continue };
            let left = rect.left() + column as f32 * (width + gap);
            let painter = ui.painter();
            painter.text(pos2(left, rect.center().y), Align2::LEFT_CENTER, name, FontId::proportional(10.5), DIM());
            let (shown, font) = fit_text(painter, value, 11.0, 9.5, width - name_w, TEXT());
            let cell = painter.text(pos2(left + name_w, rect.center().y), Align2::LEFT_CENTER, &shown, font, TEXT());
            if shown != *value && ui.rect_contains_pointer(cell) {
                response.clone().on_hover_text(value);
            }
        }
    }
}

/// Uppercase section title with a vector icon (chosen from the title) and an
/// optional right-aligned note drawn as a bordered pill.
pub fn section(ui: &mut Ui, title: &str, right: Option<&str>) {
    section_icon(ui, crate::icons::for_title(title), title, right);
}

/// Section title with an explicit icon.
pub fn section_icon(ui: &mut Ui, icon: crate::icons::Icon, title: &str, right: Option<&str>) {
    section_with(ui, icon, title, None, right);
}

/// Section title with a `badge` (words, colour, glow) behind it, for which the note makes room.
pub fn section_with(ui: &mut Ui, icon: crate::icons::Icon, title: &str, sign: Option<(&str, Color32, f32)>, right: Option<&str>) {
    ui.horizontal(|ui| {
        let (icon_rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        ui.painter().rect_filled(icon_rect, 5.0, accent().gamma_multiply(0.16));
        crate::icons::draw(ui.painter(), icon_rect.shrink(3.5), icon, accent());
        ui.add_space(2.0);
        let mut words = ui.label(RichText::new(title).size(11.0).color(TEXT()).strong()).rect;
        if let Some((sign, color, glow)) = sign {
            let (place, _) = ui.allocate_exact_size(badge_size(ui.painter(), sign), Sense::hover());
            words = badge(ui.painter(), place.left_center(), sign, color, true, glow);
        }
        let mut free = Rect::from_min_max(pos2(words.right() + 10.0, icon_rect.top()), pos2(ui.max_rect().right(), icon_rect.bottom()));
        if let Some(right) = right {
            if !right.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    note_pill(ui, right);
                    free.max.x = ui.min_rect().left() - 8.0;
                });
            }
        }
        ui.data_mut(|d| d.insert_temp(egui::Id::new(TITLE_GAP), free));
    });
    ui.add_space(3.0);
}

const TITLE_GAP: &str = "gap in the title row";

/// The free part of the title row of the card that is being drawn.
pub fn title_gap(ui: &Ui) -> Option<Rect> {
    ui.data(|d| d.get_temp::<Rect>(egui::Id::new(TITLE_GAP)))
}

/// A small button in the title row of the card that is being drawn, right behind the title;
/// to be called first after `section`. Leaves its words out where the row is too full.
pub fn title_button(ui: &mut Ui, icon: crate::icons::Icon, text: &str, tip: &str) -> bool {
    let Some(free) = ui.data(|d| d.get_temp::<Rect>(egui::Id::new(TITLE_GAP))) else { return false };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(10.0), TEXT());
    let mut width = 18.0 + galley.size().x + 9.0;
    let words = width <= free.width();
    if !words {
        width = 22.0;
        if width > free.width() {
            return false;
        }
    }
    let rect = Rect::from_min_size(free.min, vec2(width, free.height()));
    let response = ui.interact(rect, ui.id().with(("title button", text)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = response.hovered();
    ui.painter().rect_filled(rect, 6.0, if hot { accent().gamma_multiply(0.28) } else { accent().gamma_multiply(0.14) });
    let place = Rect::from_center_size(pos2(rect.left() + 11.0, rect.center().y), vec2(10.0, 10.0));
    crate::icons::draw(ui.painter(), place, icon, accent());
    if words {
        ui.painter().galley(pos2(rect.left() + 18.0, rect.center().y - galley.size().y / 2.0), galley, TEXT());
    }
    named(response, text).on_hover_text(tip).clicked()
}

/// Width and height of a `badge` with these words.
pub fn badge_size(painter: &egui::Painter, words: &str) -> egui::Vec2 {
    vec2(painter.layout_no_wrap(words.to_owned(), FontId::proportional(8.5), TEXT()).size().x + 9.0, 13.0)
}

/// A small sign beside something: filled for what is new, only an outline for what is older.
/// `glow` (0..1) lights up the air around it.
pub fn badge(painter: &egui::Painter, left_center: egui::Pos2, words: &str, color: Color32, filled: bool, glow: f32) -> Rect {
    let size = badge_size(painter, words);
    let rect = Rect::from_min_size(pos2(left_center.x, left_center.y - size.y / 2.0), size);
    if glow > 0.0 {
        painter.rect_stroke(rect.expand(1.0 + 3.0 * glow), 9.0, stroke(2.0, color.gamma_multiply(0.45 * (1.0 - glow))), egui::StrokeKind::Outside);
    }
    if filled {
        painter.rect_filled(rect, 6.5, color);
        painter.text(rect.center(), Align2::CENTER_CENTER, words, FontId::proportional(8.5), Color32::BLACK);
    } else {
        painter.rect_stroke(rect, 6.5, stroke(1.0, color.gamma_multiply(0.45)), egui::StrokeKind::Inside);
        painter.text(rect.center(), Align2::CENTER_CENTER, words, FontId::proportional(8.5), color);
    }
    rect
}

/// Bordered pill with muted text (notes, sources, timestamps). Truncates to the available width.
pub fn note_pill(ui: &mut Ui, text: &str) {
    let max_w = (ui.available_width() - 4.0).max(30.0);
    let (shown, font) = fit_text(ui.painter(), text, 10.0, 9.0, max_w - 16.0, DIM());
    let galley = ui.painter().layout_no_wrap(shown, font, MUTED());
    let pad = vec2(8.0, 3.0);
    let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0, Sense::hover());
    ui.painter().rect_filled(rect, 7.0, faint(5));
    ui.painter().rect_stroke(rect, 7.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
    ui.painter().galley(rect.min + pad, galley, MUTED());
}

/// Pill-shaped tab / segment button with an optional icon; `selected` fills it with `color`.
pub fn pill_button(ui: &mut Ui, icon: Option<crate::icons::Icon>, text: &str, selected: bool, color: Color32) -> egui::Response {
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, if selected { Color32::WHITE } else { MUTED() });
    let icon_w = if icon.is_some() { 20.0 } else { 0.0 };
    let pad = vec2(10.0, 5.0);
    let size = vec2(galley.size().x + icon_w + pad.x * 2.0, galley.size().y + pad.y * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 8.0, color);
    } else if response.hovered() {
        painter.rect_filled(rect, 8.0, HOVER());
    } else {
        painter.rect_filled(rect, 8.0, faint(4));
    }
    let fg = if selected { Color32::WHITE } else { MUTED() };
    if let Some(icon) = icon {
        let ir = Rect::from_min_size(pos2(rect.left() + pad.x - 2.0, rect.center().y - 7.0), vec2(14.0, 14.0));
        crate::icons::draw(painter, ir, icon, if selected { Color32::WHITE } else { accent() });
    }
    painter.galley(pos2(rect.left() + pad.x + icon_w, rect.top() + pad.y), galley, fg);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, enabled, selected, text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Text shown in an empty field.
pub fn hint(text: &str) -> RichText {
    RichText::new(text).color(DIM())
}

/// Field that searches a list, with a magnifier and a cross to empty it.
pub fn search_field(ui: &mut Ui, text: &mut String, what: &str, width: f32) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(width.min(ui.available_width()), 24.0), Sense::hover());
    let back = ui.painter().add(Shape::Noop);
    let y = rect.center().y;
    crate::icons::draw(ui.painter(), Rect::from_center_size(pos2(rect.left() + 13.0, y), vec2(12.0, 12.0)), crate::icons::Icon::Search, DIM());
    let empty = text.is_empty();
    let inside = Rect::from_min_max(pos2(rect.left() + 25.0, rect.top()), pos2(rect.right() - if empty { 6.0 } else { 24.0 }, rect.bottom()));
    let field = egui::TextEdit::singleline(text)
        .frame(false)
        .margin(egui::Margin::ZERO)
        .vertical_align(Align::Center)
        .font(FontId::proportional(11.5))
        .hint_text(hint(what).size(11.5))
        .desired_width(inside.width())
        .min_size(inside.size());
    let mut response = ui.new_child(UiBuilder::new().max_rect(inside).layout(Layout::left_to_right(Align::Center))).add(field);
    let edge = match (response.has_focus(), response.hovered()) {
        (true, _) => accent(),
        (false, true) => MUTED(),
        _ => CARD_BORDER(),
    };
    ui.painter().set(back, egui::epaint::RectShape::new(rect, 7.0, chart_bg(), stroke(1.0, edge), egui::StrokeKind::Inside));
    if !empty {
        let at = Rect::from_center_size(pos2(rect.right() - 13.0, y), vec2(18.0, 18.0));
        let cross = named(ui.interact(at, response.id.with("empty"), Sense::click()), "Empty the search field");
        crate::icons::draw(ui.painter(), at.shrink(5.0), crate::icons::Icon::Close, if cross.hovered() { TEXT() } else { DIM() });
        if cross.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            text.clear();
            response.mark_changed();
        }
    }
    response
}

/// Gives a hand-painted button its name, so that screen readers and keyboard users find it.
pub fn named(response: egui::Response, name: &str) -> egui::Response {
    let enabled = response.enabled();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, name));
    response
}

/// Solid button for the main action of a card. `enabled = false` greys it out.
pub fn action_button(ui: &mut Ui, icon: Option<crate::icons::Icon>, text: &str, color: Color32, enabled: bool) -> egui::Response {
    paint_button(ui, icon, text, color, enabled, true)
}

/// Outlined button for everything that is not the main action.
pub fn ghost_button(ui: &mut Ui, icon: Option<crate::icons::Icon>, text: &str, color: Color32) -> egui::Response {
    paint_button(ui, icon, text, color, true, false)
}

fn paint_button(ui: &mut Ui, icon: Option<crate::icons::Icon>, text: &str, color: Color32, enabled: bool, solid: bool) -> egui::Response {
    let ink = if !enabled {
        DIM()
    } else if solid {
        Color32::BLACK
    } else {
        TEXT()
    };
    let icon_w = if icon.is_some() { 18.0 } else { 0.0 };
    let pad = vec2(11.0, 6.0);
    // in a wrapping row a button that does not fit moves to the next line instead of shrinking
    let row = if ui.layout().main_wrap() { ui.max_rect().width() } else { ui.available_width() };
    let room = (row - icon_w - pad.x * 2.0).max(24.0);
    let (shown, font) = fit_text(ui.painter(), text, 11.5, 9.5, room, ink);
    let galley = ui.painter().layout_no_wrap(shown, font, ink);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + icon_w + pad.x * 2.0, 26.0), sense);
    let near = enabled && (response.hovered() || response.has_focus());
    let painter = ui.painter();
    if solid && enabled {
        painter.rect_filled(rect, 8.0, if near { lerp_color(color, Color32::WHITE, 0.18) } else { color });
    } else {
        painter.rect_filled(rect, 8.0, if near { color.gamma_multiply(0.18) } else { faint(4) });
        painter.rect_stroke(rect, 8.0, stroke(1.0, if near { color } else { CARD_BORDER() }), egui::StrokeKind::Inside);
    }
    if let Some(icon) = icon {
        let at = Rect::from_center_size(pos2(rect.left() + pad.x + 6.0, rect.center().y), vec2(13.0, 13.0));
        crate::icons::draw(painter, at, icon, if solid || !enabled { ink } else { color });
    }
    painter.galley(pos2(rect.left() + pad.x + icon_w, rect.center().y - galley.size().y / 2.0), galley, ink);
    let response = named(response, text);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

pub const SWITCH: egui::Vec2 = vec2(32.0, 18.0);

/// The switch at a place that is taken already, such as the cell of a table.
pub fn switch_at(ui: &Ui, rect: Rect, key: impl std::hash::Hash, on: &mut bool, name: &str, enabled: bool) -> bool {
    let response = ui.interact(rect, ui.id().with(key), if enabled { Sense::click() } else { Sense::hover() });
    flip(ui, rect, response, on, name, enabled)
}

/// A value that opens its choices when it is clicked: the words stand on the right, before a small
/// arrow. The menu is as long as its lines, so nothing in it scrolls. Items are key, words and
/// hint; returns the key that was chosen.
pub fn drop_down(ui: &Ui, rect: Rect, name: &str, shown: &str, color: Color32, current: &str, items: &[(String, String, String)]) -> Option<String> {
    let id = ui.id().with(("drop_down", name));
    let list = id.with("list");
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = ui.memory(|m| m.is_popup_open(list));
    let painter = ui.painter();
    if open || response.hovered() || response.has_focus() {
        painter.rect_filled(rect, 5.0, HOVER());
    }
    let tip = pos2(rect.right() - 9.0, rect.center().y);
    let arrow = vec![tip + vec2(-3.5, -1.8), tip + vec2(3.5, -1.8), tip + vec2(0.0, 2.4)];
    painter.add(Shape::convex_polygon(arrow, MUTED(), egui::Stroke::NONE));
    let (text, font) = fit_text(painter, shown, 11.5, 9.0, rect.width() - 22.0, color);
    painter.text(pos2(rect.right() - 17.0, rect.center().y), Align2::RIGHT_CENTER, text, font, color);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, enabled, format!("{name}: {shown}")));
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(list));
    }

    const LINE: f32 = 25.0;
    let widest = items.iter().map(|(_, words, _)| painter.layout_no_wrap(words.clone(), FontId::proportional(11.5), TEXT()).size().x).fold(0.0, f32::max);
    let below = ui.ctx().screen_rect().bottom() - rect.bottom() > items.len() as f32 * LINE + 24.0;
    let side = if below { egui::AboveOrBelow::Below } else { egui::AboveOrBelow::Above };
    let mut chosen = None;
    egui::popup_above_or_below_widget(ui, list, &response, side, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
        ui.set_min_width(widest + 38.0);
        for (key, words, hint) in items {
            let (line, answer) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::click());
            let answer = if hint.is_empty() { answer } else { answer.on_hover_text(hint) };
            let selected = key == current;
            if answer.hovered() || answer.has_focus() {
                ui.painter().rect_filled(line, 5.0, HOVER());
            }
            if selected {
                let mark = Rect::from_center_size(pos2(line.left() + 13.0, line.center().y), vec2(11.0, 11.0));
                crate::icons::draw(ui.painter(), mark, crate::icons::Icon::Check, accent());
            }
            ui.painter().text(pos2(line.left() + 26.0, line.center().y), Align2::LEFT_CENTER, words, FontId::proportional(11.5), TEXT());
            answer.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, words));
            if answer.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                chosen = Some(key.clone());
            }
        }
    });
    chosen.filter(|key| key != current)
}

/// A setting that is on or off: name and explanation at the left, the switch at the right edge.
/// The whole row can be clicked; returns true when it was flipped.
pub fn switch_row(ui: &mut Ui, on: &mut bool, title: &str, text: &str) -> bool {
    switch_row_with(ui, on, title, text, "", 0.0, |_| {})
}

/// `switch_row` with a hover explanation and a control in the `space` points before the switch,
/// for the value that belongs to it; the control sleeps while the switch is off.
pub fn switch_row_with(ui: &mut Ui, on: &mut bool, title: &str, text: &str, hint: &str, space: f32, control: impl FnOnce(&mut Ui)) -> bool {
    let width = ui.available_width();
    let room = (width - SWITCH.x - 12.0 - space).max(40.0);
    let ink = if ui.is_enabled() { TEXT() } else { DIM() };
    let title_galley = ui.painter().layout(title.to_owned(), FontId::proportional(12.0), ink, room);
    let text_galley = (!text.is_empty()).then(|| ui.painter().layout(text.to_owned(), FontId::proportional(10.0), DIM(), room));
    let title_h = title_galley.size().y;
    let text_h = text_galley.as_ref().map(|g| g.size().y + 1.0).unwrap_or(0.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, (title_h + text_h).max(SWITCH.y) + 4.0), Sense::click());
    let response = if hint.is_empty() { response } else { response.on_hover_text(hint) };
    let top = rect.center().y - (title_h + text_h) / 2.0;
    ui.painter().galley(pos2(rect.left(), top), title_galley, ink);
    if let Some(galley) = text_galley {
        ui.painter().galley(pos2(rect.left(), top + title_h + 1.0), galley, DIM());
    }
    let knob = Rect::from_center_size(pos2(rect.right() - SWITCH.x / 2.0 - 1.0, rect.center().y), SWITCH);
    let flipped = flip(ui, knob, response, on, title, ui.is_enabled());
    if space > 0.0 {
        let area = Rect::from_min_max(pos2(knob.left() - 8.0 - space, rect.top()), pos2(knob.left() - 8.0, rect.bottom()));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::right_to_left(Align::Center)));
        if !*on {
            child.disable();
        }
        control(&mut child);
    }
    flipped
}

fn flip(ui: &Ui, rect: Rect, mut response: egui::Response, on: &mut bool, name: &str, enabled: bool) -> bool {
    let flipped = response.clicked();
    if flipped {
        *on = !*on;
        response.mark_changed();
    }
    let slide = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    let painter = ui.painter();
    let track = lerp_color(TRACK(), accent(), slide);
    painter.rect_filled(rect, 9.0, if enabled { track } else { track.gamma_multiply(0.5) });
    painter.rect_stroke(rect, 9.0, stroke(1.0, if response.has_focus() { TEXT() } else { CARD_BORDER() }), egui::StrokeKind::Inside);
    let knob = pos2(rect.left() + 9.0 + (rect.width() - 18.0) * slide, rect.center().y);
    painter.circle_filled(knob, 6.0, if response.hovered() { Color32::WHITE } else { lerp_color(MUTED(), Color32::WHITE, slide) });
    let state = *on;
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, state, name));
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    flipped
}

/// One of several answers as a row of pills that wraps. `items` are (key, label, hover text), the
/// keys in `off` cannot be chosen. Returns the key that was clicked.
pub fn choices<'a>(ui: &mut Ui, current: &str, items: &[(&'a str, &str, &str)], off: &[&str]) -> Option<&'a str> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for (key, label, hint) in items {
            // a pill never sticks out at the right: it begins the next row
            let width = ui.painter().layout_no_wrap((*label).to_owned(), FontId::proportional(11.5), TEXT()).size().x + 20.0;
            if ui.cursor().left() > ui.max_rect().left() + 1.0 && ui.cursor().left() + width > ui.max_rect().right() {
                ui.end_row();
            }
            let enabled = !off.contains(key);
            let response = ui.add_enabled_ui(enabled, |ui| pill_button(ui, None, label, enabled && *key == current, accent())).inner;
            let response = if hint.is_empty() { response } else { response.on_hover_text(*hint).on_disabled_hover_text(*hint) };
            if response.clicked() && *key != current {
                picked = Some(*key);
            }
        }
    });
    picked
}

/// Explanation under a setting.
pub fn small(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(10.0).color(DIM())).wrap());
}

/// A question with its answers as pills: beside the name where the width allows it, else under it.
/// Returns the key that was clicked.
pub fn choice_field<'a>(ui: &mut Ui, title: &str, text: &str, current: &str, items: &[(&'a str, &str, &str)]) -> Option<&'a str> {
    let width = ui.available_width();
    let measure = |text: &str, size: f32| ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(size), TEXT()).size().x;
    let pills: f32 = items.iter().map(|(_, label, _)| measure(label, 11.5) + 25.0).sum();
    let beside = measure(title, 12.0) + pills + 16.0 <= width;
    let mut picked = None;
    if beside {
        field_row(ui, title, |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for (key, label, hint) in items.iter().rev() {
                let response = pill_button(ui, None, label, *key == current, accent());
                let response = if hint.is_empty() { response } else { response.on_hover_text(*hint) };
                if response.clicked() && *key != current {
                    picked = Some(*key);
                }
            }
        });
    } else {
        ui.label(RichText::new(title).size(12.0).color(TEXT()));
        picked = choices(ui, current, items, &[]);
    }
    if !text.is_empty() {
        small(ui, text);
    }
    picked
}

/// A number with its slider; the slider moves under the name in a narrow card.
pub fn slider_row(ui: &mut Ui, title: &str, hint: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f32, suffix: &str) -> bool {
    let width = ui.available_width();
    let beside = width >= 340.0;
    let decimals = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 2 };
    let mut changed = false;
    let slider = |ui: &mut Ui, value: &mut f32, length: f32| {
        ui.spacing_mut().slider_width = length;
        ui.add(egui::Slider::new(value, range.clone()).step_by(step as f64).show_value(false)).changed()
    };
    let response = ui
        .scope(|ui| {
            field_row(ui, title, |ui| {
                let number = egui::DragValue::new(value).range(range.clone()).speed(step * 0.5).fixed_decimals(decimals).suffix(suffix);
                changed |= ui.add_sized(vec2(72.0, 20.0), number).changed();
                if beside {
                    changed |= slider(ui, value, (width * 0.36).clamp(110.0, 260.0));
                }
            });
            if !beside {
                changed |= slider(ui, value, width - 4.0);
            }
        })
        .response;
    if !hint.is_empty() {
        response.on_hover_text(hint);
    }
    changed
}

/// A button for something that cannot be undone: it asks for a second click within a few seconds.
pub fn sure_button(ui: &mut Ui, icon: crate::icons::Icon, text: &str, again: &str) -> bool {
    const PATIENCE: f64 = 4.0;
    let id = ui.id().with(("sure", text));
    let now = ui.input(|i| i.time);
    let armed = ui.data(|d| d.get_temp::<f64>(id)).is_some_and(|since| now - since < PATIENCE);
    if armed {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
    let response = ghost_button(ui, Some(icon), if armed { again } else { text }, if armed { crate::theme::RED } else { MUTED() });
    if !response.clicked() {
        return false;
    }
    ui.data_mut(|d| if armed { d.remove::<f64>(id) } else { d.insert_temp(id, now) });
    armed
}

/// A line with its name at the left and controls at the right edge.
pub fn field_row<R>(ui: &mut Ui, title: &str, controls: impl FnOnce(&mut Ui) -> R) -> R {
    // The height of a button from the start, so the name stands level with the controls.
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y.max(26.0));
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.label(RichText::new(title).size(12.0).color(TEXT()));
        ui.with_layout(Layout::right_to_left(Align::Center), controls).inner
    })
    .inner
}

/// Rounded label for a state; the dot breathes while `alive`.
pub fn status_pill(ui: &mut Ui, text: &str, color: Color32, alive: bool) -> egui::Response {
    const DOT: f32 = 14.0;
    let room = (ui.available_width() - DOT - 16.0).max(20.0);
    let (shown, font) = fit_text(ui.painter(), text, 11.0, 9.0, room, TEXT());
    let galley = ui.painter().layout_no_wrap(shown, font, TEXT());
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + DOT + 14.0, 20.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, color.gamma_multiply(0.16));
    painter.rect_stroke(rect, 10.0, stroke(1.0, color.gamma_multiply(0.5)), egui::StrokeKind::Inside);
    let dot = pos2(rect.left() + 11.0, rect.center().y);
    if alive && animations() {
        let breath = (ui.input(|i| i.time) * 2.6).sin() as f32 * 0.5 + 0.5;
        painter.circle_filled(dot, 3.5 + 2.5 * breath, color.gamma_multiply(0.35 * (1.0 - breath)));
        anim_tick(ui.ctx());
    }
    painter.circle_filled(dot, 3.0, color);
    painter.galley(pos2(rect.left() + DOT + 6.0, rect.center().y - galley.size().y / 2.0), galley, TEXT());
    response
}

/// One answer of a question: icon badge, title and what happens, the whole row clickable.
pub fn choice_row(ui: &mut Ui, icon: crate::icons::Icon, title: &str, text: &str, color: Color32) -> egui::Response {
    let pad = vec2(11.0, 9.0);
    let badge = 30.0;
    let width = ui.available_width();
    let text_w = (width - pad.x * 2.0 - badge - 11.0).max(40.0);
    let title_galley = ui.painter().layout(title.to_owned(), FontId::proportional(13.0), TEXT(), text_w);
    let text_galley = ui.painter().layout(text.to_owned(), FontId::proportional(10.5), MUTED(), text_w);
    let text_h = title_galley.size().y + 2.0 + text_galley.size().y;
    let (rect, response) = ui.allocate_exact_size(vec2(width, text_h.max(badge) + pad.y * 2.0), Sense::click());
    let near = ui.ctx().animate_bool_with_time(response.id, response.hovered() || response.has_focus(), 0.1);
    let painter = ui.painter();
    painter.rect_filled(rect, 9.0, faint(4));
    painter.rect_filled(rect, 9.0, color.gamma_multiply(0.14 * near));
    painter.rect_stroke(rect, 9.0, stroke(1.0, lerp_color(CARD_BORDER(), color, near)), egui::StrokeKind::Inside);
    let at = Rect::from_min_size(pos2(rect.left() + pad.x, rect.center().y - badge / 2.0), vec2(badge, badge));
    painter.rect_filled(at, 8.0, color.gamma_multiply(0.18));
    crate::icons::draw(painter, at.shrink(7.5), icon, color);
    let left = at.right() + 11.0;
    let top = rect.center().y - text_h / 2.0;
    let title_h = title_galley.size().y;
    painter.galley(pos2(left, top), title_galley, TEXT());
    painter.galley(pos2(left, top + title_h + 2.0), text_galley, MUTED());
    named(response, title).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Closed ring that fills clockwise from the top: a big value and one caption inside.
pub fn progress_ring(ui: &mut Ui, size: f32, frac: f32, color: Color32, value: &str, caption: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter();
    let line_w = size * 0.085;
    let center = rect.center();
    let radius = size / 2.0 - line_w / 2.0 - 1.0;
    painter.circle_stroke(center, radius, stroke(line_w, TRACK()));
    let frac = frac.clamp(0.0, 1.0);
    if frac > 0.002 {
        let steps = (frac * 72.0).ceil().max(2.0) as usize;
        let points: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let angle = std::f32::consts::TAU * (frac * i as f32 / steps as f32 - 0.25);
                center + radius * egui::Vec2::angled(angle)
            })
            .collect();
        for end in [points[0], points[steps]] {
            painter.circle_filled(end, line_w / 2.0, color);
        }
        painter.add(Shape::line(points, stroke(line_w, color)));
    }
    let room = size - line_w * 2.0 - 8.0;
    let (shown, font) = fit_text(painter, value, size * 0.25, 9.0, room, TEXT());
    let up = if caption.is_empty() { 0.0 } else { size * 0.05 };
    painter.text(center - vec2(0.0, up), Align2::CENTER_CENTER, shown, font, TEXT());
    if !caption.is_empty() {
        let (shown, font) = fit_text(painter, caption, (size * 0.095).max(9.0), 8.0, room * 0.82, MUTED());
        painter.text(center + vec2(0.0, size * 0.15), Align2::CENTER_CENTER, shown, font, MUTED());
    }
}

/// Progress band; while `active` a soft light runs along it.
pub fn progress_bar(ui: &mut Ui, salt: &str, fraction: f32, color: Color32, active: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, TRACK());
    let f = crate::tabs::anim(ui, egui::Id::new(("progress_bar", salt)), fraction.clamp(0.0, 1.0));
    let done = Rect::from_min_size(rect.min, vec2((rect.width() * f).max(if active { 6.0 } else { 0.0 }), rect.height()));
    painter.rect_filled(done, 4.0, color.gamma_multiply(0.7));
    if active && animations() {
        let phase = ((ui.input(|i| i.time) * 0.9) % 1.0) as f32;
        let x = rect.left() + rect.width() * phase;
        for i in 0..6 {
            let w = 30.0 - 4.0 * i as f32;
            let light = Rect::from_center_size(pos2(x - 9.0 * i as f32, rect.center().y), vec2(w.max(4.0), rect.height()));
            painter.rect_filled(light.intersect(rect), 4.0, Color32::WHITE.gamma_multiply(0.22 - 0.035 * i as f32));
        }
        anim_tick(ui.ctx());
    }
}

/// Big monospace number over a caption, on a tinted tile; returns the response for a hover text.
pub fn number_tile(ui: &mut Ui, width: f32, value: &str, caption: &str, color: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 48.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, color.gamma_multiply(0.08));
    painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 2.0, color);
    let (shown, font) = fit_mono(painter, value, 21.0, 11.0, rect.width() - 16.0, TEXT());
    painter.text(pos2(rect.left() + 10.0, rect.top() + 18.0), Align2::LEFT_CENTER, shown, font, TEXT());
    let (caption, caption_font) = fit_text(painter, caption, 9.5, 8.0, rect.width() - 16.0, MUTED());
    painter.text(pos2(rect.left() + 10.0, rect.top() + 36.0), Align2::LEFT_CENTER, caption, caption_font, MUTED());
    response
}

/// A row of `number_tile`s that share the width evenly and wrap into further rows when it is narrow.
/// Items are (value, caption, colour, hover explanation).
pub fn number_tiles(ui: &mut Ui, min_width: f32, items: &[(String, &str, Color32, String)]) {
    if items.is_empty() {
        return;
    }
    let gap = 8.0;
    let room = ui.available_width();
    let per_row = (((room + gap) / (min_width + gap)).floor() as usize).clamp(1, items.len());
    // the last row must not be left with a single lonely tile when it can be shared out evenly
    let rows = items.len().div_ceil(per_row);
    let per_row = items.len().div_ceil(rows);
    let width = ((room - gap * (per_row as f32 - 1.0)) / per_row as f32).floor();
    for row in items.chunks(per_row) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (value, caption, color, tip) in row {
                let response = number_tile(ui, width, value, caption, *color);
                if !tip.is_empty() {
                    response.on_hover_text(tip);
                }
            }
        });
    }
}

/// Rounded card container (soft shadow in the light theme, dotted texture in the dark one).
pub fn card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    // Manual frame: the card never grows wider than its column and clips
    // anything that would overflow into the neighbouring column.
    let margin = FLOW_MARGIN;
    let bg_idx = ui.painter().add(Shape::Noop);
    let outer_min = ui.cursor().min;
    let width = (ui.available_width() - 2.0 * margin.x).max(10.0);
    let inner_rect = Rect::from_min_max(outer_min + margin, pos2(outer_min.x + margin.x + width, outer_min.y + 1.0e6));
    let mut content = ui.new_child(UiBuilder::new().max_rect(inner_rect).layout(Layout::top_down(Align::Min)));
    content.set_min_width(width);
    content.set_clip_rect(ui.clip_rect().intersect(Rect::from_min_max(inner_rect.min, pos2(inner_rect.right(), f32::INFINITY))));
    let inner = add_contents(&mut content);
    let bottom = content.min_rect().bottom().max(inner_rect.top() + 10.0);
    let outer = Rect::from_min_max(outer_min, pos2(outer_min.x + width + 2.0 * margin.x, bottom + margin.y));
    ui.painter().set(bg_idx, card_background(ui.painter(), outer));
    ui.allocate_rect(outer, Sense::hover());
    inner
}

/// Fill, border, shadow (light theme) and dots (dark theme) of a card that covers exactly `outer`.
fn card_background(painter: &egui::Painter, outer: Rect) -> Shape {
    let p = palette();
    let frame = egui::Frame::new()
        .fill(p.card)
        .stroke(stroke(1.0, p.card_border))
        .corner_radius(10.0)
        .shadow(egui::epaint::Shadow {
            offset: [0, 2],
            blur: 10,
            spread: 0,
            color: p.shadow,
        });
    // `Frame::paint` wants the rectangle inside the border
    Shape::Vec(vec![frame.paint(outer.shrink(1.0)), dot_grid_shape(painter, outer)])
}

// ---- animated flow diagram (Phoenix-style energy / data flow) -------------

pub struct FlowNode {
    pub label: String,
    pub value: String,
    pub color: Color32,
}

pub struct FlowLink {
    pub from: usize,
    pub to: usize,
    pub label: String,
    /// 0..1 — drives glow intensity and particle speed; None = not measured (dim, no particles).
    pub intensity: Option<f32>,
    pub color: Color32,
}

/// The first of several wordings, the longest first, that fits without being cut.
pub fn best_wording<'a>(painter: &egui::Painter, ways: &'a [String], size: f32, max_w: f32) -> &'a str {
    let fits = |text: &&String| painter.layout_no_wrap((*text).clone(), FontId::proportional(size), TEXT()).size().x <= max_w;
    ways.iter().find(fits).or(ways.last()).map(String::as_str).unwrap_or("")
}

/// Shrinks the font (down to `min_size`) and then elides with "…" until `text`
/// fits in `max_w` points.
pub fn fit_text(painter: &egui::Painter, text: &str, size: f32, min_size: f32, max_w: f32, color: Color32) -> (String, FontId) {
    fit_text_in(painter, text, egui::FontFamily::Proportional, size, min_size, max_w, color)
}

/// `fit_text` for monospace numbers (the big readouts): measured with the font that is painted.
pub fn fit_mono(painter: &egui::Painter, text: &str, size: f32, min_size: f32, max_w: f32, color: Color32) -> (String, FontId) {
    fit_text_in(painter, text, egui::FontFamily::Monospace, size, min_size, max_w, color)
}

/// `fit_text` for the name of a computer: when it is too long its beginning goes, because the end
/// tells whose it is ("…delivery.mp.microsoft.com").
pub fn fit_host(painter: &egui::Painter, host: &str, size: f32, min_size: f32, max_w: f32, color: Color32) -> (String, FontId) {
    let (shown, font) = fit_text(painter, host, size, min_size, max_w, color);
    if shown == host || host.contains(':') {
        return (shown, font);
    }
    let mut rest = host;
    while let Some((_, after)) = rest.split_once('.').filter(|(_, after)| after.contains('.')) {
        rest = after;
        let cut = format!("…{rest}");
        if painter.layout_no_wrap(cut.clone(), font.clone(), color).size().x <= max_w {
            return (cut, font);
        }
    }
    (shown, font)
}

/// `fit_text` for the way to a folder or file: when it is too long its beginning goes, because
/// the end tells what it is ("…\Chrome\User Data").
pub fn fit_path(painter: &egui::Painter, path: &str, size: f32, min_size: f32, max_w: f32, color: Color32) -> (String, FontId) {
    let (shown, font) = fit_text(painter, path, size, min_size, max_w, color);
    if shown == path {
        return (shown, font);
    }
    let mut last = path;
    for (at, _) in path.char_indices().filter(|(at, c)| *at > 0 && matches!(c, '\\' | '/')) {
        last = &path[at..];
        let cut = format!("…{last}");
        if painter.layout_no_wrap(cut.clone(), font.clone(), color).size().x <= max_w {
            return (cut, font);
        }
    }
    fit_text(painter, &format!("…{last}"), size, min_size, max_w, color)
}

/// Shrinks the font from `size` down to `min_size` until `text` fits `max_w`, then truncates with an ellipsis.
pub fn fit_text_in(painter: &egui::Painter, text: &str, family: egui::FontFamily, size: f32, min_size: f32, max_w: f32, color: Color32) -> (String, FontId) {
    let width = |s: &str, font: &FontId| painter.layout_no_wrap(s.to_owned(), font.clone(), color).size().x;
    let mut font = FontId::new(size, family);
    let full = width(text, &font);
    if full <= max_w {
        return (text.to_owned(), font);
    }
    // the width follows the size almost in proportion: one good guess, then at most a step or two
    font.size = ((size * max_w / full * 2.0).floor() / 2.0).clamp(min_size.min(size), size);
    while font.size > min_size && width(text, &font) > max_w {
        font.size = (font.size - 0.5).max(min_size);
    }
    if width(text, &font) <= max_w {
        return (text.to_owned(), font);
    }
    // how many characters fit in front of the "…"
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let cut = |n: usize| text[..ends[n]].trim_end().to_owned() + "…";
    let (mut fits, mut too_many) = (0, ends.len());
    while too_many - fits > 1 {
        let middle = (fits + too_many) / 2;
        if width(&cut(middle), &font) <= max_w {
            fits = middle;
        } else {
            too_many = middle;
        }
    }
    (cut(fits), font)
}

fn cubic(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let x = u * u * u * p0.x + 3.0 * u * u * t * p1.x + 3.0 * u * t * t * p2.x + t * t * t * p3.x;
    let y = u * u * u * p0.y + 3.0 * u * u * t * p1.y + 3.0 * u * t * t * p2.y + t * t * t * p3.y;
    pos2(x, y)
}

/// Tree flow: source → hub on the top row, sinks spread along the bottom row.
/// Curves carry glowing particles whose speed follows the measured intensity;
/// values live inside the nodes so labels never overlap.
pub fn flow_diagram(ui: &mut Ui, rect: Rect, columns: &[Vec<FlowNode>], links: &[FlowLink]) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8.0, chart_bg());
    dot_grid(&painter, rect);
    let t = ui.input(|i| i.time);
    let source = columns.first().and_then(|c| c.first());
    let hub = columns.get(1).and_then(|c| c.first());
    let sinks: Vec<&FlowNode> = columns.get(2).map(|c| c.iter().collect()).unwrap_or_default();
    let (Some(source), Some(hub)) = (source, hub) else {
        return;
    };
    let node_h = if rect.height() < 120.0 { 28.0 } else { 34.0 };
    let top_w = 150.0_f32.min((rect.width() - 80.0) / 2.0).max(90.0);
    let n = sinks.len().max(1) as f32;
    let gap = 8.0;
    let sink_w = ((rect.width() - 20.0 - gap * (n - 1.0)) / n).clamp(70.0, 150.0);
    let sinks_total = sink_w * n + gap * (n - 1.0);
    let sinks_left = rect.left() + (rect.width() - sinks_total) / 2.0;
    let source_rect = Rect::from_min_size(pos2(rect.left() + 10.0, rect.top() + 10.0), vec2(top_w, node_h));
    let hub_rect = Rect::from_min_size(pos2(rect.left() + 10.0 + top_w + 70.0, rect.top() + 10.0), vec2(top_w, node_h));
    let sink_rects: Vec<Rect> = (0..sinks.len())
        .map(|i| Rect::from_min_size(pos2(sinks_left + i as f32 * (sink_w + gap), rect.bottom() - node_h - 10.0), vec2(sink_w, node_h)))
        .collect();
    // node index mapping: 0 = source, 1 = hub, 2.. = sinks
    let rect_of = |i: usize| -> Option<Rect> {
        match i {
            0 => Some(source_rect),
            1 => Some(hub_rect),
            k => sink_rects.get(k - 2).copied(),
        }
    };
    let mut animating = false;
    for link in links {
        let (Some(a), Some(b)) = (rect_of(link.from), rect_of(link.to)) else {
            continue;
        };
        let (p0, p1, p2, p3) = if link.from == 0 && link.to == 1 {
            let p0 = pos2(a.right(), a.center().y);
            let p3 = pos2(b.left(), b.center().y);
            (p0, pos2((p0.x + p3.x) / 2.0, p0.y), pos2((p0.x + p3.x) / 2.0, p3.y), p3)
        } else {
            let p0 = pos2(a.center().x, a.bottom());
            let p3 = pos2(b.center().x, b.top());
            let dy = (p3.y - p0.y) * 0.55;
            (p0, pos2(p0.x, p0.y + dy), pos2(p3.x, p3.y - dy), p3)
        };
        let pts: Vec<Pos2> = (0..=28).map(|i| cubic(p0, p1, p2, p3, i as f32 / 28.0)).collect();
        match link.intensity {
            Some(k) if k > 0.01 => {
                let k = k.clamp(0.0, 1.0);
                painter.add(Shape::line(pts.clone(), stroke(5.0, link.color.gamma_multiply(0.08 + 0.22 * k))));
                painter.add(Shape::line(pts.clone(), stroke(1.8, link.color.gamma_multiply(0.4 + 0.6 * k))));
                if animations() {
                    animating = true;
                    let particles = 2 + (k * 4.0) as usize;
                    let speed = 0.25 + k as f64 * 1.1;
                    for i in 0..particles {
                        let phase = ((t * speed + i as f64 / particles as f64) % 1.0) as f32;
                        let p = cubic(p0, p1, p2, p3, phase);
                        painter.circle_filled(p, 2.8, link.color.gamma_multiply(0.35));
                        painter.circle_filled(p, 1.5, Color32::WHITE.gamma_multiply(0.9));
                    }
                }
            }
            Some(_) => {
                painter.add(Shape::line(pts, stroke(1.8, link.color.gamma_multiply(0.22))));
            }
            None => {
                painter.add(Shape::line(pts, stroke(1.5, faint(40))));
            }
        }
        if link.from == 0 && link.to == 1 && !link.label.is_empty() {
            painter.text(pos2((p0.x + p3.x) / 2.0, p0.y - 8.0), Align2::CENTER_BOTTOM, &link.label, FontId::proportional(9.5), MUTED());
        }
    }
    let draw_node = |r: Rect, node: &FlowNode| {
        painter.rect_filled(r, 7.0, CARD());
        painter.rect_stroke(r, 7.0, stroke(1.0, node.color.gamma_multiply(0.6)), egui::StrokeKind::Inside);
        painter.rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 2.0, node.color);
        let clip = painter.with_clip_rect(r.intersect(painter.clip_rect()));
        let max_w = r.width() - 12.0;
        let (label, label_font) = fit_text(&clip, &node.label, 9.0, 8.0, max_w, MUTED());
        let (value, value_font) = fit_text(&clip, &node.value, 10.5, 8.5, max_w, TEXT());
        clip.text(pos2(r.left() + 8.0, r.top() + node_h * 0.3), Align2::LEFT_CENTER, label, label_font, MUTED());
        clip.text(pos2(r.left() + 8.0, r.top() + node_h * 0.7), Align2::LEFT_CENTER, value, value_font, TEXT());
    };
    draw_node(source_rect, source);
    draw_node(hub_rect, hub);
    for (r, node) in sink_rects.iter().zip(sinks.iter()) {
        draw_node(*r, node);
    }
    if animating {
        crate::theme::anim_tick(ui.ctx());
    }
}


/// Table header cell.
pub fn th(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(10.0).color(DIM()));
}

pub fn mono(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.5).monospace());
}

pub fn mono_colored(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).size(11.5).monospace().color(color));
}

// ---- responsive card flow --------------------------------------------------

/// Packs cards into `n` columns (shortest column first) so the same tab
/// re-arranges itself when the window is resized. Every card gets an explicit
/// rectangle: the frame is painted at exactly that rectangle and the content is
/// clipped to it, so cards can never overlap or run into a neighbouring column.
///
/// With `fit` (full-screen / maximised), the card heights measured in the
/// previous frame are scaled so every column fills the available height: the
/// page never scrolls, and a card whose content is taller than its slot scrolls
/// inside the card instead.
pub struct Flow<'a> {
    parent: &'a mut Ui,
    left: f32,
    top: f32,
    right: f32,
    col_w: f32,
    gap: f32,
    fit: Option<f32>,
    id: egui::Id,
    /// What the cards are known by: the same for every column count.
    cards: egui::Id,
    /// A double click opens a card as a sheet (not in the settings).
    zoomable: bool,
    prev: Vec<f32>,
    prev_flex: Vec<bool>,
    n_eff: usize,
    slots: Vec<(usize, Rect)>,
    /// Page-scroll fallback in the fitted layout: (offset, visible height).
    scroll: Option<(f32, f32)>,
    bottoms: Vec<f32>,
    measured: Vec<f32>,
    flex: Vec<bool>,
    pins: Vec<Pin>,
    cols: Vec<usize>,
    index: usize,
}

/// Number of card columns that fit in `width` points.
pub fn flow_columns(width: f32) -> usize {
    ((width + 8.0) / 460.0).floor().clamp(1.0, 4.0) as usize
}

/// Height for a chart that should use the rest of its card in the fitted
/// (full-screen) layout: `natural` elsewhere, at most `max`.
pub fn fill_height(ui: &Ui, natural: f32, max: f32) -> f32 {
    let avail = ui.available_height();
    if avail.is_finite() && avail < 1.0e5 {
        flow_flex(ui, ui.min_rect().height() + natural);
        avail.min(max).max(40.0)
    } else {
        natural
    }
}

const FLOW_MARGIN: egui::Vec2 = vec2(12.0, 8.0);

/// Called from inside a flow card whose content can use any height (history
/// fillers, long lists, charts): `min_height` is the content it needs at least.
/// In the fitted layout such a card takes the spare height of its column instead
/// of competing with the fixed cards next to it.
pub fn flow_flex(ui: &Ui, min_height: f32) {
    ui.ctx().data_mut(|d| {
        let id = egui::Id::new("flow_flex_hint");
        let current: f32 = d.get_temp(id).unwrap_or(0.0);
        d.insert_temp(id, current.max(min_height));
    });
}

/// Which column a card is pinned to: `Some(true)` = the rightmost, `Some(false)` = the leftmost.
type Pin = Option<bool>;

/// Height of the tallest column when the cards are packed shortest-column-first into `k` columns.
fn packed_height(heights: &[f32], k: usize, gap: f32) -> f32 {
    let mut totals = vec![0.0f32; k.max(1)];
    for h in heights {
        let c = (0..totals.len()).min_by(|a, b| totals[*a].partial_cmp(&totals[*b]).unwrap()).unwrap_or(0);
        if totals[c] > 0.0 {
            totals[c] += gap;
        }
        totals[c] += h;
    }
    totals.iter().cloned().fold(0.0, f32::max)
}

fn fit_slots(heights: &[f32], flex: &[bool], pins: &[Pin], sticky: Option<&[usize]>, n: usize, left: f32, top: f32, col_w: f32, gap: f32, avail: f32) -> Vec<(usize, Rect)> {
    let n = n.max(1);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut totals = vec![0.0f32; n];
    // the same cards keep their columns from frame to frame (only the heights are re-fitted),
    // so a card does not hop between columns when a neighbour's text re-wraps
    if let Some(cols) = sticky.filter(|c| c.len() == heights.len() && c.iter().all(|c| *c < n)) {
        for (i, h) in heights.iter().enumerate() {
            let c = cols[i];
            if !members[c].is_empty() {
                totals[c] += gap;
            }
            totals[c] += h;
            members[c].push(i);
        }
        return place(&members, heights, flex, n, left, top, col_w, gap, avail);
    }
    // pinned cards first: they own their column when it is flexible (a status panel kept to one side)
    let mut reserved = vec![false; n];
    for (i, h) in heights.iter().enumerate() {
        if let Some(right) = pins.get(i).copied().flatten() {
            let c = if right { n - 1 } else { 0 };
            if !members[c].is_empty() {
                totals[c] += gap;
            }
            totals[c] += h;
            members[c].push(i);
            if n > 1 && flex.get(i).copied().unwrap_or(false) {
                reserved[c] = true;
            }
        }
    }
    for (i, h) in heights.iter().enumerate() {
        if pins.get(i).copied().flatten().is_some() {
            continue;
        }
        let c = (0..n)
            .filter(|c| !reserved[*c] || reserved.iter().all(|r| *r))
            .min_by(|a, b| totals[*a].partial_cmp(&totals[*b]).unwrap())
            .unwrap_or(0);
        if !members[c].is_empty() {
            totals[c] += gap;
        }
        totals[c] += h;
        members[c].push(i);
    }
    place(&members, heights, flex, n, left, top, col_w, gap, avail)
}

fn place(members: &[Vec<usize>], heights: &[f32], flex: &[bool], n: usize, left: f32, top: f32, col_w: f32, gap: f32, avail: f32) -> Vec<(usize, Rect)> {
    let _ = n;
    let mut slots = vec![(0usize, Rect::NOTHING); heights.len()];
    for (c, cards) in members.iter().enumerate() {
        if cards.is_empty() {
            continue;
        }
        let k = cards.len();
        let space = avail - gap * (k as f32 - 1.0);
        let natural: f32 = cards.iter().map(|&i| heights[i]).sum();
        let mut sizes: Vec<f32> = cards.iter().map(|&i| heights[i]).collect();
        if natural > space + 0.5 {
            // shrink proportionally, but no card below its floor (it scrolls inside instead)
            let floor = |h: f32| h.min(96.0);
            let mut fixed = vec![false; k];
            loop {
                let fixed_sum: f32 = sizes.iter().zip(&fixed).filter(|(_, f)| **f).map(|(s, _)| *s).sum();
                let free_nat: f32 = cards.iter().zip(&fixed).filter(|(_, f)| !**f).map(|(&i, _)| heights[i]).sum();
                let s = ((space - fixed_sum) / free_nat.max(1.0)).max(0.0);
                let mut changed = false;
                for (j, &i) in cards.iter().enumerate() {
                    if fixed[j] {
                        continue;
                    }
                    let want = heights[i] * s;
                    if want < floor(heights[i]) {
                        sizes[j] = floor(heights[i]);
                        fixed[j] = true;
                        changed = true;
                    } else {
                        sizes[j] = want;
                    }
                }
                if !changed {
                    break;
                }
            }
        } else if natural < space - 0.5 && cards.iter().any(|&i| flex.get(i).copied().unwrap_or(false)) {
            // flexible cards (history fillers, lists, charts) take the spare height
            let extra = space - natural;
            let flex_count = cards.iter().filter(|&&i| flex.get(i).copied().unwrap_or(false)).count() as f32;
            for (j, &i) in cards.iter().enumerate() {
                if flex.get(i).copied().unwrap_or(false) {
                    sizes[j] = heights[i] + extra / flex_count;
                }
            }
        } else if natural < space - 0.5 {
            // stretch so the column is used to the bottom: the extra goes mostly to the
            // taller cards (weight h²) and no card grows past 2.4× its natural height
            let extra = space - natural;
            let weight_sum: f32 = cards.iter().map(|&i| heights[i] * heights[i]).sum::<f32>().max(1.0);
            let mut left = extra;
            for (j, &i) in cards.iter().enumerate() {
                let share = extra * heights[i] * heights[i] / weight_sum;
                let grown = (heights[i] + share).min(heights[i] * 2.4);
                left -= grown - heights[i];
                sizes[j] = grown;
            }
            // whatever the caps left over goes to the cards that still have room, by weight
            if left > 1.0 {
                let room: f32 = cards.iter().enumerate().map(|(j, &i)| (heights[i] * 2.4 - sizes[j]).max(0.0)).sum();
                if room > 0.0 {
                    for (j, &i) in cards.iter().enumerate() {
                        let r = (heights[i] * 2.4 - sizes[j]).max(0.0);
                        sizes[j] += left.min(room) * r / room;
                    }
                }
            }
        }
        let x = left + c as f32 * (col_w + gap);
        let mut y = top;
        for (j, &i) in cards.iter().enumerate() {
            let h = sizes[j].round();
            slots[i] = (c, Rect::from_min_size(pos2(x, y), vec2(col_w, h)));
            y += h + gap;
        }
    }
    slots
}

impl<'a> Flow<'a> {
    pub fn new(parent: &'a mut Ui, n: usize) -> Self {
        Self::with_fit(parent, n, None, 0)
    }

    /// `fit` = the height the cards must fill (full-screen tabs); `salt` keeps the
    /// measurements of several flows drawn in the same place apart.
    pub fn with_fit(parent: &'a mut Ui, n: usize, fit: Option<f32>, salt: usize) -> Self {
        let rect = parent.available_rect_before_wrap();
        let gap = 12.0;
        let cards = parent.id().with("flow_card").with(salt);
        let id = parent.id().with("flow_heights").with(salt).with(n);
        let (prev, prev_n, prev_flex, prev_pins): (Vec<f32>, usize, Vec<bool>, Vec<Pin>) = parent.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
        let prev_cols: Vec<usize> = parent.ctx().data(|d| d.get_temp(id.with("cols"))).unwrap_or_default();
        let n = n.max(1);
        // full screen: the fewest columns whose packing holds the cards at their natural
        // height (a few short cards get wide columns instead of a mostly empty screen; four
        // tall cards go two per column instead of one stretched card per column), with
        // hysteresis so the count is stable while text re-wraps
        let floor_id = id.with("floor");
        let n_eff = match fit {
            Some(avail) if !prev.is_empty() => {
                let max_n = n.min(prev.len()).max(1);
                let k = prev_n.clamp(1, max_n);
                // a count that overflowed is not tried again while the cards and the window are the same
                let shape = (prev.len(), (rect.width() / 40.0).round() as i32, (avail / 40.0).round() as i32);
                let (floor, floor_shape): (usize, (usize, i32, i32)) = parent.ctx().data(|d| d.get_temp(floor_id)).unwrap_or((1, shape));
                let mut floor = if floor_shape == shape { floor.clamp(1, max_n) } else { 1 };
                // a pinned card means "keep it on one side": never a single column then
                if prev_pins.iter().any(|p| p.is_some()) && max_n >= 2 {
                    floor = floor.max(2);
                }
                let col_width = |cols: usize| (rect.width() - gap * (cols as f32 - 1.0)) / cols as f32;
                // heights were measured at the current column width; text re-wraps when the
                // width changes, gauges and bars do not: scale by the square root in between
                let estimate = |cols: usize| {
                    let scale = (col_width(k) / col_width(cols)).sqrt().clamp(0.85, 1.45);
                    let scaled: Vec<f32> = prev.iter().map(|h| h * scale).collect();
                    packed_height(&scaled, cols, gap)
                };
                let tallest = |cols: usize| packed_height(&prev, cols, gap);
                // one wide column is the biggest visual change, so it needs a clear margin
                let ideal = (floor.max(1)..=max_n).find(|cols| estimate(*cols) <= avail * if *cols == 1 { 0.85 } else { 0.95 }).unwrap_or(max_n);
                if std::env::var_os("PULSE_FLOW_DEBUG").is_some() {
                    eprintln!("flow salt={salt} n={n} width={:.0} avail={avail:.0} heights={prev:?} flex={prev_flex:?} ideal={ideal} prev_n={k} floor={floor} tallest(k)={:.0}", rect.width(), tallest(k));
                }
                if tallest(k) > avail * 1.02 && k < max_n {
                    // overflow (a scrollbar would appear): one column more, and never fewer again
                    parent.ctx().data_mut(|d| d.insert_temp(floor_id, (k + 1, shape)));
                    ((k + 1)..=max_n).find(|cols| estimate(*cols) <= avail).unwrap_or(max_n).max(k + 1)
                } else if ideal < k {
                    ideal
                } else {
                    k
                }
            }
            _ => n,
        };
        let col_w = ((rect.width() - gap * (n_eff as f32 - 1.0)) / n_eff as f32).max(60.0).floor();
        let mut slots = match fit {
            Some(avail) if !prev.is_empty() => {
                // columns are kept from frame to frame unless a card is pinned (pins decide the columns then)
                let sticky = (n_eff == prev_n && prev_pins.iter().all(|p| p.is_none())).then_some(prev_cols.as_slice());
                fit_slots(&prev, &prev_flex, &prev_pins, sticky, n_eff, rect.left(), rect.top(), col_w, gap, avail)
            }
            _ => Vec::new(),
        };
        // more cards than the screen can hold even at their minimum height (the 24 h
        // history with every metric): this flow scrolls as a page instead
        let mut scroll = None;
        if let Some(avail) = fit {
            if slots.iter().any(|(_, r)| r.bottom() > rect.top() + avail + 1.0) {
                slots.clear();
                let scroll_id = id.with("scroll");
                let content_h: f32 = parent.ctx().data(|d| d.get_temp(scroll_id)).unwrap_or(0.0);
                let mut offset: f32 = parent.ctx().data(|d| d.get_temp(scroll_id.with("offset"))).unwrap_or(0.0);
                let area = Rect::from_min_size(rect.min, vec2(rect.width(), avail));
                if parent.rect_contains_pointer(area) {
                    let delta = parent.ctx().input(|i| i.smooth_scroll_delta.y);
                    if delta != 0.0 {
                        offset -= delta;
                    }
                }
                offset = offset.clamp(0.0, (content_h - avail).max(0.0));
                parent.ctx().data_mut(|d| d.insert_temp(scroll_id.with("offset"), offset));
                scroll = Some((offset, avail));
            }
        }
        let mut bottoms = vec![rect.top(); n_eff];
        for (c, r) in &slots {
            bottoms[*c] = bottoms[*c].max(r.bottom() + gap);
        }
        Self {
            parent,
            left: rect.left(),
            top: rect.top(),
            right: rect.right(),
            col_w,
            gap,
            fit,
            id,
            cards,
            zoomable: true,
            prev,
            prev_flex,
            n_eff,
            slots,
            scroll,
            bottoms,
            measured: Vec::new(),
            flex: Vec::new(),
            pins: Vec::new(),
            cols: Vec::new(),
            index: 0,
        }
    }

    /// The cards of this flow are not opened by a double click.
    pub fn plain(mut self) -> Self {
        self.zoomable = false;
        self
    }

    pub fn card<R>(&mut self, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
        zoom::by_reference(add_contents, |add| self.card_impl(None, None, add))
    }

    /// A card kept to one side of the flow: the rightmost column (`right`) or the leftmost.
    pub fn card_pinned<R>(&mut self, right: bool, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
        let pinned = self.pins.iter().filter(|p| p.is_some()).count();
        zoom::by_reference(add_contents, |add| self.card_impl(Some(right), Some(egui::Id::new(("pinned", pinned))), add))
    }

    fn card_impl(&mut self, pin: Pin, key: Option<egui::Id>, add_contents: &mut dyn FnMut(&mut Ui)) {
        let i = self.index;
        self.index += 1;
        self.pins.push(pin);
        let margin = FLOW_MARGIN;
        let (col, slot_top, slot_h) = match self.slots.get(i) {
            Some((c, r)) => (*c, r.top(), Some(r.height())),
            None => {
                let c = match pin {
                    Some(true) => self.bottoms.len() - 1,
                    Some(false) => 0,
                    None => (0..self.bottoms.len())
                        .min_by(|a, b| self.bottoms[*a].partial_cmp(&self.bottoms[*b]).unwrap())
                        .unwrap_or(0),
                };
                (c, self.bottoms[c], None)
            }
        };
        let x = self.left + col as f32 * (self.col_w + self.gap);
        let logical_top = slot_top;
        let slot_top = slot_top - self.scroll.map(|(o, _)| o).unwrap_or(0.0);
        let inner_bottom = match (slot_h, self.fit, self.scroll) {
            (Some(h), _, _) => slot_top + h - margin.y,
            (None, Some(avail), None) => (self.top + avail - margin.y).max(slot_top + margin.y + 40.0),
            _ => slot_top + 1.0e6,
        };
        let inner = Rect::from_min_max(pos2(x + margin.x, slot_top + margin.y), pos2(x + self.col_w - margin.x, inner_bottom));
        let card = self.cards.with(key.unwrap_or_else(|| egui::Id::new(i)));
        if self.zoomable && zoom::is_open(self.parent.ctx(), card) {
            // the content is in the sheet; its place in the page stays as it was
            let natural = self.prev.get(i).copied().unwrap_or(120.0);
            let height = slot_h.unwrap_or(natural);
            let outer = Rect::from_min_size(pos2(x, slot_top), vec2(self.col_w, height));
            let background = card_background(self.parent.painter(), outer);
            self.parent.painter().add(background);
            self.measured.push(natural);
            self.flex.push(self.prev_flex.get(i).copied().unwrap_or(false));
            self.cols.push(col);
            if slot_h.is_none() {
                self.bottoms[col] = logical_top + height + self.gap;
            }
            let ctx = self.parent.ctx().clone();
            zoom::show(&ctx, card, outer, add_contents);
            return;
        }
        let needs_scroll = matches!((slot_h, self.prev.get(i)), (Some(h), Some(nat)) if *nat > h + 1.0);
        let bg_idx = self.parent.painter().add(Shape::Noop);
        let mut child = self
            .parent
            .new_child(UiBuilder::new().id_salt(("flow_card", i)).max_rect(inner).layout(Layout::top_down(Align::Min)));
        let clip_bottom = match (slot_h, self.scroll) {
            (Some(_), _) => inner.bottom(),
            (None, Some((_, avail))) => self.top + avail,
            _ => f32::INFINITY,
        };
        child.set_clip_rect(self.parent.clip_rect().intersect(Rect::from_min_max(inner.min, pos2(inner.right(), clip_bottom))));
        child.set_min_width(inner.width());
        let returning = if self.zoomable { zoom::returning(self.parent.ctx(), card) } else { None };
        if let Some(opacity) = returning {
            child.set_opacity(opacity);
        }
        if self.zoomable {
            zoom::begin_card(self.parent);
        }
        self.parent.ctx().data_mut(|d| d.remove_temp::<f32>(egui::Id::new("flow_flex_hint")));
        let (content_h, cut) = if needs_scroll {
            child.spacing_mut().scroll = egui::style::ScrollStyle::floating();
            let width = inner.width();
            let out = egui::ScrollArea::vertical()
                .id_salt(("flow_scroll", self.id, i))
                .auto_shrink([false, false])
                .max_height(inner.height())
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(&mut child, |ui| {
                    ui.set_min_width(width);
                    add_contents(ui);
                });
            let below = out.content_size.y - out.state.offset.y - out.inner_rect.height();
            (out.content_size.y, below > 4.0)
        } else {
            add_contents(&mut child);
            let content_h = child.min_rect().bottom() - inner.top();
            (content_h, slot_h.is_some() && content_h > inner.height() + 4.0)
        };
        let hint: Option<f32> = self.parent.ctx().data_mut(|d| d.remove_temp(egui::Id::new("flow_flex_hint")));
        let natural = match hint {
            // flexible content: its minimum is what the layout plans with
            Some(min_h) if slot_h.is_some() => (min_h.max(12.0) + 2.0 * margin.y).round(),
            _ => (content_h.max(12.0) + 2.0 * margin.y).round(),
        };
        let height = slot_h.unwrap_or((content_h.max(12.0) + 2.0 * margin.y).round());
        self.flex.push(hint.is_some());
        let outer = Rect::from_min_size(pos2(x, slot_top), vec2(self.col_w, height));
        self.parent.painter().set(bg_idx, card_background(self.parent.painter(), outer));
        self.measured.push(natural);
        self.cols.push(col);
        if slot_h.is_none() {
            self.bottoms[col] = logical_top + height + self.gap;
        }
        if self.zoomable {
            let on_screen = match self.scroll {
                Some((_, avail)) => Rect::from_min_max(pos2(self.left, self.top), pos2(self.right, self.top + avail)),
                None => Rect::EVERYTHING,
            };
            zoom::offer(self.parent, card, outer, on_screen, egui::layers::ShapeIdx(bg_idx.0 + 1), cut && returning.is_none());
        }
    }
}

impl Drop for Flow<'_> {
    fn drop(&mut self) {
        let content_bottom = self.bottoms.iter().copied().fold(self.top, f32::max) - self.gap;
        let bottom = match (self.fit, self.scroll) {
            (Some(avail), _) if !self.slots.is_empty() => self.top + avail,
            (Some(avail), Some(_)) => self.top + avail,
            _ => content_bottom,
        };
        let bottom = bottom.max(self.top);
        if let Some((offset, avail)) = self.scroll {
            // page-scroll fallback: remember the content height and draw a thin scrollbar
            let content_h = (content_bottom - self.top).max(1.0);
            let scroll_id = self.id.with("scroll");
            self.parent.ctx().data_mut(|d| d.insert_temp(scroll_id, content_h));
            if content_h > avail {
                let track = Rect::from_min_max(pos2(self.right - 6.0, self.top + 2.0), pos2(self.right - 2.0, self.top + avail - 2.0));
                let handle_h = (track.height() * avail / content_h).max(24.0);
                let handle_y = track.top() + (track.height() - handle_h) * (offset / (content_h - avail).max(1.0));
                let painter = self.parent.painter();
                painter.rect_filled(track, 2.0, faint(6));
                painter.rect_filled(Rect::from_min_size(pos2(track.left(), handle_y), vec2(track.width(), handle_h)), 2.0, faint(40));
            }
        }
        self.parent
            .allocate_rect(Rect::from_min_max(pos2(self.left, self.top), pos2(self.right, bottom)), Sense::hover());
        // the stored column count must always be the one the cards were measured with
        let changed = self.measured.len() != self.prev.len()
            || self.measured.iter().zip(&self.prev).any(|(a, b)| (a - b).abs() > 1.0)
            || self.parent.ctx().data(|d| d.get_temp::<(Vec<f32>, usize, Vec<bool>, Vec<Pin>)>(self.id)).map(|(_, n, f, p)| n != self.n_eff || f != self.flex || p != self.pins).unwrap_or(true);
        if changed {
            let measured = std::mem::take(&mut self.measured);
            let flex = std::mem::take(&mut self.flex);
            let pins = std::mem::take(&mut self.pins);
            let (id, n_eff) = (self.id, self.n_eff);
            self.parent.ctx().data_mut(|d| d.insert_temp(id, (measured, n_eff, flex, pins)));
        }
        // the columns are remembered every frame (they only matter while the card count is the same)
        if !self.cols.is_empty() {
            let cols = std::mem::take(&mut self.cols);
            let id = self.id.with("cols");
            self.parent.ctx().data_mut(|d| d.insert_temp(id, cols));
            // another frame only while the measurements still move (first frames of a tab);
            // a settled layout must not keep the window redrawing
            if self.fit.is_some() && (changed || self.slots.is_empty()) {
                self.parent.ctx().request_repaint();
            }
        }
    }
}

/// EV-style battery: segmented fill, flowing energy animation while charging
/// (left→right) or discharging (right→left), rate and time labels. `limit`: where charging stops.
pub fn battery_bar(ui: &mut Ui, power: &crate::snapshot::PowerSample, limit: Option<u8>, size: egui::Vec2) {
    let battery = power.battery.as_ref();
    let percent = power.battery_pct.map(|p| p as f32);
    let rate_w = battery.and_then(|b| b.rate_mw).map(|r| r as f32 / 1000.0);
    let charging = battery.is_some_and(|b| b.charging);
    let on_ac = power.ac_online.unwrap_or(false);
    let time_left = power.battery_life_s.map(|s| format!("{} left", fmt_duration(s as f64)));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    let text_h = if rect.height() >= 40.0 { 13.0 } else { 0.0 };
    let body = Rect::from_min_max(pos2(rect.left() + 2.0, rect.top() + 3.0), pos2(rect.right() - 14.0, rect.bottom() - 3.0 - text_h));
    let nub = Rect::from_min_max(pos2(body.right() + 2.0, body.center().y - body.height() * 0.22), pos2(body.right() + 8.0, body.center().y + body.height() * 0.22));
    painter.rect_filled(body, 6.0, TRACK());
    painter.rect_stroke(body, 6.0, stroke(1.5, BORDER()), egui::StrokeKind::Inside);
    painter.rect_filled(nub, 2.0, BORDER());
    let pct = percent.unwrap_or(0.0).clamp(0.0, 100.0);
    let color = if charging {
        GREEN
    } else if pct < 20.0 {
        RED
    } else if pct < 40.0 {
        AMBER
    } else {
        accent()
    };
    let inner = body.shrink(3.0);
    let segments = 10usize;
    let gap = 3.0;
    let seg_w = (inner.width() - gap * (segments as f32 - 1.0)) / segments as f32;
    let filled = pct / 100.0 * segments as f32;
    let t = ui.input(|i| i.time);
    let rate = rate_w.unwrap_or(0.0);
    let flowing = animations() && rate.abs() > 0.3 && (charging || !on_ac);
    for i in 0..segments {
        let x0 = inner.left() + i as f32 * (seg_w + gap);
        let seg = Rect::from_min_size(pos2(x0, inner.top()), vec2(seg_w, inner.height()));
        let fill = (filled - i as f32).clamp(0.0, 1.0);
        if fill > 0.0 {
            let r = Rect::from_min_size(seg.min, vec2(seg.width() * fill, seg.height()));
            let mut c = color;
            if flowing {
                // a bright wave travelling along the bar; direction follows the current
                let speed = (0.4 + (rate.abs() / 60.0).min(1.5)) as f64;
                let dir = if charging { 1.0 } else { -1.0 };
                let wave = ((i as f64 / segments as f64 - dir * t * speed) * std::f64::consts::TAU).sin() as f32;
                c = lerp_color(color, Color32::WHITE, (wave * 0.5 + 0.5) * 0.35);
            }
            painter.rect_filled(r, 3.0, c);
        } else if flowing && charging && i == filled.floor() as usize {
            painter.rect_filled(seg, 3.0, color.gamma_multiply((((t * 3.0).sin() as f32) * 0.5 + 0.5) * 0.35));
        }
    }
    if flowing {
        crate::theme::anim_tick(ui.ctx());
    }
    if let Some(limit) = limit {
        // charging stops here: two marks at the edges, clear of the words in the middle
        let x = inner.left() + inner.width() * limit as f32 / 100.0;
        for (edge, inward) in [(body.top(), 5.0), (body.bottom(), -5.0)] {
            painter.add(Shape::convex_polygon(vec![pos2(x - 4.5, edge), pos2(x + 4.5, edge), pos2(x, edge + inward)], TEXT(), egui::Stroke::NONE));
        }
    }
    let label = match percent {
        Some(p) => format!("{p:.0}%"),
        None => "no battery".to_owned(),
    };
    // on a plate of its own: the end of the fill and the gaps between its parts would run through the digits
    let words = painter.layout_no_wrap(label, FontId::proportional(body.height() * 0.52), TEXT());
    let plate = Rect::from_center_size(body.center(), words.size() + vec2(16.0, 0.0));
    painter.rect_filled(plate, 5.0, BG().gamma_multiply(0.86));
    painter.galley(plate.center() - words.size() / 2.0, words, TEXT());
    let status = match rate_w {
        Some(r) if charging => format!("charging  +{:.1} W", r.abs()),
        Some(r) if r < -0.1 => format!("discharging  −{:.1} W", r.abs()),
        _ if on_ac && limit.is_some_and(|limit| pct + 6.0 > limit as f32) => format!("held at {} % · runs from the charger", limit.unwrap_or(100)),
        _ if on_ac => "on AC · battery idle".to_owned(),
        _ => "idle".to_owned(),
    };
    painter.text(pos2(rect.left() + 4.0, rect.bottom() - 1.0), Align2::LEFT_BOTTOM, status, FontId::proportional(10.0), MUTED());
    if let Some(t) = time_left {
        painter.text(pos2(rect.right() - 16.0, rect.bottom() - 1.0), Align2::RIGHT_BOTTOM, t, FontId::proportional(10.0), DIM());
    }
}
