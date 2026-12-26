//! Time-series chart for the 24 h history: gradient area, min/max band,
//! grid with time labels, hover crosshair with value readout.

use egui::epaint::Mesh;
use egui::{pos2, vec2, Align2, Color32, FontId, Id, LayerId, Order, Pos2, Rect, Sense, Shape, Ui};

use crate::history::Point;
use crate::theme::*;

#[derive(Clone, Copy)]
pub struct ChartStyle<'a> {
    pub color: Color32,
    pub unit: &'static str,
    pub y_max: Option<f32>,
    pub height: f32,
    pub decimals: usize,
    /// Shade the space between the lowest and the highest value of every slot.
    pub band: bool,
    /// Time labels below the curve.
    pub axis: bool,
    /// Vertical lines, e.g. where something crashed.
    pub marks: &'a [(f64, Color32)],
    /// Shaded stretches, e.g. while the PC was off.
    pub shades: &'a [(f64, f64, Color32)],
    /// The same curve one period earlier, already moved into this one.
    pub before: &'a [Point],
    /// The chart is one of a stack: it marks this moment (NaN: none) and shows no box of its own.
    pub cross: Option<f64>,
}

impl Default for ChartStyle<'_> {
    fn default() -> Self {
        ChartStyle {
            color: accent(),
            unit: "",
            y_max: None,
            height: 120.0,
            decimals: 1,
            band: false,
            axis: true,
            marks: &[],
            shades: &[],
            before: &[],
            cross: None,
        }
    }
}

/// Left and right end of the curves inside a chart that covers `rect`.
pub fn curve_span(rect: Rect) -> (f32, f32) {
    (rect.left() + 6.0, rect.right() - 58.0)
}

/// What stands between a number and its unit: "87%", "31°C" and "350/s", but "12 MB/s".
pub fn space_before(unit: &str) -> &'static str {
    if unit.is_empty() || unit.starts_with(['%', '°', '/', ' ']) {
        ""
    } else {
        " "
    }
}

pub fn format_value(v: f32, unit: &str, decimals: usize) -> String {
    if v.is_nan() {
        return crate::widgets::dash();
    }
    // nobody wants to read "-0.00"
    let v = if v.abs() < 0.5 * 0.1f32.powi(decimals as i32) { 0.0 } else { v };
    if decimals == 0 && v >= 10_000.0 {
        return format!("{}{}{unit}", crate::widgets::group_thousands(v.round() as u64), space_before(unit));
    }
    format!("{v:.*}{}{unit}", decimals, space_before(unit))
}

/// Formats a unix timestamp as local HH:MM (or HH:MM:SS).
pub fn clock(t_unix: f64, utc_offset: i64, seconds: bool) -> String {
    let t = t_unix.round() as i64 + utc_offset;
    let day = t.rem_euclid(86_400);
    let (h, m, s) = (day / 3600, (day / 60) % 60, day % 60);
    if seconds {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{h:02}:{m:02}")
    }
}

/// 1, 2, 5 or 10 times a power of ten: a step that gives about `target_divisions` parts.
pub fn nice_step(range: f64, target_divisions: f64) -> f64 {
    let raw = range / target_divisions;
    let magnitude = 10f64.powf(raw.log10().floor());
    let normalized = raw / magnitude;
    let nice = if normalized < 1.5 {
        1.0
    } else if normalized < 3.5 {
        2.0
    } else if normalized < 7.5 {
        5.0
    } else {
        10.0
    };
    nice * magnitude
}

const DAY: f64 = 86_400.0;

/// Round step in seconds that cuts `range_secs` into at most `most` parts.
pub fn time_step(range_secs: f64, most: f64) -> f64 {
    const STEPS: [f64; 18] = [
        10.0,
        30.0,
        60.0,
        120.0,
        300.0,
        600.0,
        900.0,
        1800.0,
        3600.0,
        7200.0,
        10_800.0,
        14_400.0,
        21_600.0,
        43_200.0,
        DAY,
        2.0 * DAY,
        7.0 * DAY,
        14.0 * DAY,
    ];
    STEPS.into_iter().find(|step| range_secs / step <= most).unwrap_or(30.0 * DAY)
}

/// Grid times between two times with their labels: the clock (with seconds where the grid is finer
/// than a minute), and the date where a day begins once the range is longer than one.
pub fn time_ticks(t0: f64, t1: f64, utc_offset: i64, width: f32) -> Vec<(f64, String)> {
    let range = t1 - t0;
    if !(range > 0.0) {
        return Vec::new();
    }
    let most = (width as f64 / 64.0).floor().clamp(2.0, 9.0);
    let step = time_step(range, most);
    let offset = utc_offset as f64;
    let mut t = ((t0 + offset) / step).ceil() * step - offset;
    let mut ticks = Vec::new();
    while t <= t1 {
        let midnight = (t + offset).rem_euclid(DAY) < 1.0;
        let label = if range > 1.1 * DAY && midnight { crate::when::day(t, utc_offset) } else { clock(t, utc_offset, step < 60.0) };
        ticks.push((t, label));
        t += step;
    }
    ticks
}

/// Soft fill between a curve and the bottom of its chart.
pub fn paint_area(painter: &egui::Painter, points: &[Pos2], floor: f32, color: Color32) {
    let (top, bottom) = (color.gamma_multiply(0.35), color.gamma_multiply(0.02));
    let mut mesh = Mesh::default();
    for (i, p) in points.iter().enumerate() {
        mesh.colored_vertex(*p, top);
        mesh.colored_vertex(pos2(p.x, floor), bottom);
        if i > 0 {
            let b = (i * 2) as u32;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// One line of the box next to the pointer.
pub struct Readout {
    pub text: String,
    pub color: Color32,
    pub dot: Option<Color32>,
}

impl Readout {
    pub fn plain(text: String, color: Color32) -> Self {
        Self { text, color, dot: None }
    }
}

/// Box with the values under the pointer, beside `x` and inside the window.
pub fn readout(ui: &Ui, id: Id, chart: Rect, x: f32, rows: &[Readout]) {
    let painter = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, id.with("tip")));
    let indent = if rows.iter().any(|r| r.dot.is_some()) { 11.0 } else { 0.0 };
    let galleys: Vec<_> = rows.iter().map(|r| painter.layout_no_wrap(r.text.clone(), FontId::proportional(11.0), r.color)).collect();
    let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + indent + 16.0;
    let height = galleys.iter().map(|g| g.size().y + 2.0).sum::<f32>() + 10.0;
    let screen = ui.ctx().screen_rect().shrink(4.0);
    let left = if x + 12.0 + width > chart.right() { x - 12.0 - width } else { x + 12.0 };
    let left = left.clamp(screen.left(), (screen.right() - width).max(screen.left()));
    let top = (chart.top() + 12.0).clamp(screen.top(), (screen.bottom() - height).max(screen.top()));
    let tip = Rect::from_min_size(pos2(left, top), vec2(width, height));
    painter.rect_filled(tip, 6.0, HOVER());
    painter.rect_stroke(tip, 6.0, stroke(1.0, BORDER()), egui::StrokeKind::Inside);
    let mut y = tip.top() + 5.0;
    for (row, galley) in rows.iter().zip(galleys) {
        let h = galley.size().y;
        if let Some(dot) = row.dot {
            painter.circle_filled(pos2(tip.left() + 11.0, y + h / 2.0), 3.0, dot);
        }
        painter.galley(pos2(tip.left() + 8.0 + indent, y), galley, row.color);
        y += h + 2.0;
    }
}

/// The middle distance between two points of a series, times 2.5: a longer one is a gap.
fn gap_limit(points: &[Point]) -> f64 {
    let mut steps: Vec<f64> = points.windows(2).map(|w| w[1].t - w[0].t).filter(|d| *d > 0.0).collect();
    steps.sort_by(f64::total_cmp);
    steps.get(steps.len() / 2).map_or(f64::MAX, |middle| middle * 2.5)
}

/// The averages of a series for a `Plot`, open where nothing was measured.
pub fn averages(points: &[Point]) -> Vec<(f64, f64)> {
    let limit = gap_limit(points);
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(points.len() + 8);
    for p in points {
        if let Some(last) = out.last().filter(|last| p.t - last.0 > limit) {
            out.push(((last.0 + p.t) / 2.0, f64::NAN));
        }
        out.push((p.t, p.avg as f64));
    }
    out
}

/// Runs of points without a gap between them.
fn runs(points: &[Point], limit: f64) -> impl Iterator<Item = &[Point]> {
    points.chunk_by(move |a, b| !a.avg.is_nan() && !b.avg.is_nan() && b.t - a.t <= limit).filter(|run| !run[0].avg.is_nan())
}

/// The point nearest to a moment, unless that lies in a gap.
pub fn point_at(points: &[Point], t: f64) -> Option<Point> {
    let after = points.partition_point(|p| p.t < t);
    let near = points[after.saturating_sub(1)..(after + 1).min(points.len())].iter().filter(|p| !p.avg.is_nan());
    let nearest = near.min_by(|a, b| (a.t - t).abs().total_cmp(&(b.t - t).abs()))?;
    ((nearest.t - t).abs() <= gap_limit(points)).then_some(*nearest)
}

/// Draws the chart; `range_secs` is the time window ending at `now`. Returns the time under the
/// pointer.
pub fn time_chart(
    ui: &mut Ui,
    id: Id,
    points: &[Point],
    range_secs: f64,
    now: f64,
    utc_offset: i64,
    style: &ChartStyle,
) -> Option<f64> {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, style.height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, chart_bg());

    let (left, right) = curve_span(rect);
    let plot = Rect::from_min_max(pos2(left, rect.top() + 8.0), pos2(right, rect.bottom() - if style.axis { 18.0 } else { 7.0 }));
    let t0 = now - range_secs;
    let t1 = now;

    // y range
    let highest = points.iter().map(|p| if style.band { p.max } else { p.avg });
    let data_max = highest.chain(style.before.iter().map(|p| p.avg)).filter(|v| v.is_finite()).fold(0.0f32, f32::max);
    let y_max = match style.y_max {
        Some(m) => m,
        None => {
            let m = data_max * 1.15;
            if m <= 0.0 {
                1.0
            } else {
                let divisions = if style.height < 80.0 { 2.0 } else { 4.0 };
                let step = nice_step(m as f64, divisions) as f32;
                step * (m / step).ceil()
            }
        }
    }
    .max(1e-6);

    let x_of = |t: f64| plot.left() + ((t - t0) / (t1 - t0)) as f32 * plot.width();
    let y_of = |v: f32| plot.bottom() - (v / y_max).clamp(0.0, 1.0) * plot.height();

    for (from, to, shade) in style.shades.iter().filter(|(from, to, _)| *to > t0 && *from < t1) {
        let (a, b) = (x_of(from.max(t0)), x_of(to.min(t1)));
        painter.rect_filled(Rect::from_x_y_ranges(a..=b.max(a + 1.0), plot.y_range()), 0.0, *shade);
    }

    // horizontal grid + labels (fewer lines on short charts)
    let divisions = if plot.height() < 50.0 { 2.0 } else if plot.height() < 110.0 { 3.0 } else { 4.0 };
    let step = nice_step(y_max as f64, divisions) as f32;
    let decimals = if step >= 1.0 { 0 } else { (-step.log10()).ceil().clamp(1.0, 4.0) as usize };
    let mut v = 0.0f32;
    while v <= y_max + step * 0.01 {
        let y = y_of(v);
        painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], stroke(1.0, grid_color()));
        painter.text(
            pos2(plot.right() + 6.0, y),
            Align2::LEFT_CENTER,
            format_value(v, style.unit, decimals),
            FontId::proportional(9.5),
            DIM(),
        );
        v += step;
        if step <= 0.0 {
            break;
        }
    }
    // vertical grid + time labels
    for (t, label) in time_ticks(t0, t1, utc_offset, plot.width()) {
        let x = x_of(t);
        painter.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], stroke(1.0, grid_color()));
        if style.axis {
            painter.text(pos2(x, plot.bottom() + 4.0), Align2::CENTER_TOP, label, FontId::proportional(9.5), DIM());
        }
    }

    let limit = gap_limit(points);
    let color = style.color;
    for run in runs(style.before, gap_limit(style.before)) {
        let line: Vec<Pos2> = run.iter().map(|p| pos2(x_of(p.t), y_of(p.avg))).collect();
        painter.add(Shape::line(line, stroke(1.0, MUTED().gamma_multiply(0.7))));
    }
    if style.band {
        let shade = color.gamma_multiply(0.18);
        for run in runs(points, limit).filter(|run| run.len() >= 2) {
            let mut mesh = Mesh::default();
            for (i, p) in run.iter().enumerate() {
                mesh.colored_vertex(pos2(x_of(p.t), y_of(p.max)), shade);
                mesh.colored_vertex(pos2(x_of(p.t), y_of(p.min)), shade);
                if i > 0 {
                    let b = (i * 2) as u32;
                    mesh.add_triangle(b - 2, b - 1, b);
                    mesh.add_triangle(b - 1, b + 1, b);
                }
            }
            painter.add(Shape::mesh(mesh));
        }
    }
    let mut last = None;
    for run in runs(points, limit) {
        let line: Vec<Pos2> = run.iter().map(|p| pos2(x_of(p.t), y_of(p.avg))).collect();
        last = line.last().copied();
        if line.len() == 1 {
            painter.circle_filled(line[0], 1.5, color);
        } else {
            paint_area(&painter, &line, plot.bottom(), color);
            painter.add(Shape::line(line, stroke(1.6, color)));
        }
    }
    if let Some(p) = last {
        painter.circle_filled(p, 2.5, color);
    }
    for (t, ink) in style.marks.iter().filter(|(t, _)| (t0..=t1).contains(t)) {
        painter.vline(x_of(*t), plot.y_range(), stroke(1.0, *ink));
    }

    // the moment under the pointer
    let pointed = response.hover_pos().filter(|p| plot.contains(*p)).map(|p| t0 + ((p.x - plot.left()) / plot.width()) as f64 * (t1 - t0));
    let shown = if style.cross.is_some() { style.cross.filter(|t| (t0..=t1).contains(t)) } else { pointed };
    if let Some(t) = shown {
        let nearest = point_at(points, t);
        let x = x_of(nearest.map_or(t, |p| p.t));
        if nearest.is_some() || style.cross.is_some() {
            painter.vline(x, plot.y_range(), stroke(1.0, MUTED()));
        }
        if let Some(p) = nearest {
            painter.circle_filled(pos2(x, y_of(p.avg)), 3.5, color);
            painter.circle_stroke(pos2(x, y_of(p.avg)), 5.5, stroke(1.0, TEXT()));
        }
        if let Some(p) = nearest.filter(|_| style.cross.is_none()) {
            let when = if range_secs > 1.1 * DAY { crate::when::date_time(p.t, utc_offset) } else { clock(p.t, utc_offset, true) };
            let mut rows = vec![Readout::plain(when, MUTED()), Readout::plain(format_value(p.avg, style.unit, style.decimals), color)];
            if style.band && (p.max - p.min).abs() > 1e-6 {
                let low = format_value(p.min, style.unit, style.decimals);
                let high = format_value(p.max, style.unit, style.decimals);
                rows.push(Readout::plain(format!("min {low}  max {high}"), MUTED()));
            }
            readout(ui, id, rect, x, &rows);
        }
    }
    pointed
}
