//! Line plot with several curves over one axis: load and temperature of a run, its loss,
//! two runs on top of each other, daily trends.

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Ui};

use crate::chart::{self, nice_step, time_step, Readout};
use crate::theme::*;

/// What the horizontal axis counts.
#[derive(Clone, Copy, PartialEq)]
pub enum Across {
    /// Unix seconds, shown as the local clock or the date.
    Time { utc_offset: i64 },
    /// Seconds since the start.
    Elapsed,
    /// A plain number with its name ("step").
    Count(&'static str),
}

pub struct Line {
    pub name: String,
    pub color: Color32,
    /// (position, value) in order of position; a value that is not a number leaves a gap.
    pub points: Vec<(f64, f64)>,
    pub unit: &'static str,
    /// Digits after the point; `None` takes as many as the number needs.
    pub decimals: Option<usize>,
    /// Draws the line against this value of its own instead of the shared axis.
    pub own_top: Option<f64>,
    pub area: bool,
    /// Every point is marked: they stand for themselves, the line only leads from one to the next.
    pub dots: bool,
}

impl Line {
    pub fn new(name: impl Into<String>, color: Color32, points: Vec<(f64, f64)>, unit: &'static str) -> Self {
        Self { name: name.into(), color, points, unit, decimals: None, own_top: None, area: false, dots: false }
    }
    pub fn decimals(mut self, digits: usize) -> Self {
        self.decimals = Some(digits);
        self
    }
    pub fn own_top(mut self, top: f64) -> Self {
        self.own_top = Some(top.max(1e-9));
        self
    }
    pub fn area(mut self) -> Self {
        self.area = true;
        self
    }
    pub fn dots(mut self) -> Self {
        self.dots = true;
        self
    }
    fn text(&self, value: f64) -> String {
        with_unit(&match self.decimals {
            Some(digits) => format!("{value:.digits$}"),
            None => short(value),
        }, self.unit)
    }
    fn last(&self) -> Option<f64> {
        self.points.iter().rev().map(|p| p.1).find(|v| v.is_finite())
    }
    /// The point nearest to a position, unless the line has none within `reach`.
    fn near(&self, x: f64, reach: f64) -> Option<(f64, f64)> {
        let after = self.points.partition_point(|p| p.0 < x);
        let from = after.saturating_sub(2);
        let to = (after + 2).min(self.points.len());
        self.points[from..to]
            .iter()
            .filter(|p| p.1.is_finite() && (p.0 - x).abs() <= reach)
            .min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
            .copied()
    }
}

fn with_unit(number: &str, unit: &str) -> String {
    if unit.is_empty() || unit == "%" || unit == "°C" || unit == "°F" {
        format!("{number}{unit}")
    } else {
        format!("{number} {unit}")
    }
}

/// A number of any size in a few characters: 0.0123, 1.235, 812, 12.3k, 4.1e-6.
pub fn short(v: f64) -> String {
    if !v.is_finite() {
        return if v.is_nan() { "NaN".to_owned() } else { "infinite".to_owned() };
    }
    let trim = |text: String| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    let size = v.abs();
    if size == 0.0 {
        "0".to_owned()
    } else if !(1e-4..1e12).contains(&size) {
        format!("{v:.2e}")
    } else if size >= 1e9 {
        trim(format!("{:.2}", v / 1e9)) + "G"
    } else if size >= 1e6 {
        trim(format!("{:.2}", v / 1e6)) + "M"
    } else if size >= 1e4 {
        trim(format!("{:.1}", v / 1e3)) + "k"
    } else {
        // four significant digits
        let digits = (3 - size.log10().floor() as i32).clamp(0, 7) as usize;
        trim(format!("{v:.digits$}"))
    }
}

/// "45s", "5m", "2h 30m", "3d 4h": a tick on an axis that counts from the start.
fn elapsed(t: f64) -> String {
    let s = t.round().max(0.0) as u64;
    let two = |a: u64, a_name: &str, b: u64, b_name: &str| if b == 0 { format!("{a}{a_name}") } else { format!("{a}{a_name} {b}{b_name}") };
    match s {
        0 => "0".to_owned(),
        1..=59 => format!("{s}s"),
        60..=3599 => two(s / 60, "m", s % 60, "s"),
        3600..=86_399 => two(s / 3600, "h", s % 3600 / 60, "m"),
        _ => two(s / 86_400, "d", s % 86_400 / 3600, "h"),
    }
}

pub struct Plot {
    pub across: Across,
    /// With the legend, which may take several rows in a narrow card.
    pub height: f32,
    /// Fixed value range; otherwise it follows the lines.
    pub range: Option<(f64, f64)>,
    pub x_range: Option<(f64, f64)>,
    /// Logarithmic value axis; only used while every value is positive.
    pub log: bool,
    /// Vertical lines with a text that shows while the pointer is near.
    pub marks: Vec<(f64, Color32, String)>,
    pub legend: bool,
}

impl Default for Plot {
    fn default() -> Self {
        Self { across: Across::Elapsed, height: 140.0, range: None, x_range: None, log: false, marks: Vec::new(), legend: true }
    }
}

/// The shared value axis.
struct Scale {
    lo: f64,
    hi: f64,
    log: bool,
}

impl Scale {
    fn of(plot: &Plot, lines: &[Line]) -> Scale {
        let values = || lines.iter().filter(|l| l.own_top.is_none()).flat_map(|l| l.points.iter().map(|p| p.1)).filter(|v| v.is_finite());
        let (min, max) = values().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
        if let Some((lo, hi)) = plot.range {
            return Scale { lo, hi: hi.max(lo + 1e-9), log: false };
        }
        if min > max {
            return Scale { lo: 0.0, hi: 1.0, log: false };
        }
        if plot.log && min > 0.0 {
            let (lo, hi) = (min.log10(), max.log10());
            let pad = ((hi - lo) * 0.05).max(0.02);
            return Scale { lo: lo - pad, hi: hi + pad, log: true };
        }
        let pad = if max > min { (max - min) * 0.07 } else { (max.abs() * 0.1).max(0.5) };
        // a curve that reaches down near zero is shown from zero
        let lo = if min >= 0.0 && min < 0.4 * max { 0.0 } else { min - pad };
        Scale { lo: if min >= 0.0 { lo.max(0.0) } else { lo }, hi: max + pad, log: false }
    }

    /// Place on the axis, 0 = bottom, 1 = top.
    fn at(&self, value: f64) -> f32 {
        let v = if self.log { value.max(1e-300).log10() } else { value };
        (((v - self.lo) / (self.hi - self.lo)) as f32).clamp(0.0, 1.0)
    }

    fn ticks(&self, divisions: f64) -> Vec<(f64, String)> {
        if !self.log {
            let step = nice_step(self.hi - self.lo, divisions);
            let digits = (-step.log10().floor()).max(0.0) as usize;
            let first = (self.lo / step - 1e-6).ceil() as i64;
            return (first..)
                .map(|i| i as f64 * step)
                .take_while(|v| *v <= self.hi + step * 1e-6)
                .take(20)
                .map(|v| (v, if v.abs() >= 1e4 || digits > 5 { short(v) } else { format!("{v:.digits$}") }))
                .collect();
        }
        let decades = self.hi - self.lo;
        let factors: &[f64] = if decades < 1.2 { &[1.0, 2.0, 3.0, 5.0, 7.0] } else if decades < 2.5 { &[1.0, 3.0] } else { &[1.0] };
        let skip = (decades / divisions / 1.5).ceil().max(1.0) as i64;
        (self.lo.floor() as i64..=self.hi.ceil() as i64)
            .filter(|decade| factors.len() > 1 || decade.rem_euclid(skip) == 0)
            .flat_map(|decade| factors.iter().map(move |f| f * 10f64.powi(decade as i32)))
            .filter(|v| (self.lo..=self.hi).contains(&v.log10()))
            .map(|v| (v, short(v)))
            .collect()
    }
}

impl Plot {
    fn x_ticks(&self, x0: f64, x1: f64, width: f32) -> Vec<(f64, String)> {
        let most = (width as f64 / 64.0).floor().clamp(2.0, 9.0);
        let every = |step: f64, label: &dyn Fn(f64) -> String| -> Vec<(f64, String)> {
            let first = (x0 / step - 1e-6).ceil() as i64;
            (first..).map(|i| i as f64 * step).take_while(|x| *x <= x1 + step * 1e-6).take(20).map(|x| (x, label(x))).collect()
        };
        match self.across {
            Across::Time { utc_offset } => chart::time_ticks(x0, x1, utc_offset, width),
            Across::Elapsed => every(time_step(x1 - x0, most), &elapsed),
            Across::Count(_) => every(nice_step(x1 - x0, most * 0.8).max(1.0), &short),
        }
    }

    fn x_text(&self, x: f64, range: f64) -> String {
        match self.across {
            Across::Time { utc_offset } if range > 1.1 * 86_400.0 => crate::when::date_time(x, utc_offset),
            Across::Time { utc_offset } => chart::clock(x, utc_offset, true),
            Across::Elapsed => format!("after {}", crate::widgets::fmt_duration(x)),
            Across::Count(name) => format!("{name} {}", if x.fract() == 0.0 { crate::widgets::group_thousands(x.max(0.0) as u64) } else { short(x) }),
        }
    }

    /// Dot, name and newest value of every line; wraps, never cuts.
    fn draw_legend(&self, ui: &mut Ui, lines: &[Line]) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, 3.0);
            for line in lines {
                let name = ui.painter().layout_no_wrap(line.name.clone(), FontId::proportional(10.5), MUTED());
                let value = line.last().map(|v| ui.painter().layout_no_wrap(line.text(v), FontId::monospace(10.5), TEXT()));
                let value_w = value.as_ref().map(|g| g.size().x + 5.0).unwrap_or(0.0);
                let (rect, _) = ui.allocate_exact_size(vec2(12.0 + name.size().x + value_w, 15.0), Sense::hover());
                let painter = ui.painter();
                painter.circle_filled(pos2(rect.left() + 4.0, rect.center().y), 3.5, line.color);
                let name_at = pos2(rect.left() + 12.0, rect.center().y - name.size().y / 2.0);
                let name_w = name.size().x;
                painter.galley(name_at, name, MUTED());
                if let Some(value) = value {
                    let at = pos2(name_at.x + name_w + 5.0, rect.center().y - value.size().y / 2.0);
                    painter.galley(at, value, TEXT());
                }
            }
        });
        ui.add_space(2.0);
    }

    /// Draws it; returns the place of the axes, for what lines up with them.
    pub fn show(&self, ui: &mut Ui, id: Id, lines: &[Line]) -> Rect {
        let top = ui.cursor().top();
        if self.legend {
            self.draw_legend(ui, lines);
        }
        let height = (self.height - (ui.cursor().top() - top)).max(40.0);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, chart_bg());

        let positions = || lines.iter().flat_map(|l| [l.points.first(), l.points.last()]).flatten().map(|p| p.0);
        let (x0, x1) = self.x_range.unwrap_or_else(|| positions().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x))));
        if !(x1 > x0) {
            painter.text(rect.center(), Align2::CENTER_CENTER, "collecting points …", FontId::proportional(10.5), DIM());
            return rect;
        }
        let scale = Scale::of(self, lines);
        let shared = lines.iter().find(|l| l.own_top.is_none());
        let short_plot = rect.height() < 90.0;
        let ticks = if shared.is_some() { scale.ticks(if short_plot { 2.0 } else { 4.0 }) } else { Vec::new() };
        let unit = shared.map(|l| l.unit).unwrap_or("");
        let font = FontId::proportional(9.5);
        let labels: Vec<_> = ticks.iter().map(|(v, text)| (*v, painter.layout_no_wrap(with_unit(text, unit), font.clone(), DIM()))).collect();
        // the labels get the room they need, whatever the numbers look like
        let label_w = labels.iter().map(|(_, g)| g.size().x).fold(0.0, f32::max);
        let right = if labels.is_empty() { 10.0 } else { label_w + 12.0 };
        let area = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 8.0), pos2(rect.right() - right, rect.bottom() - 18.0));
        let x_of = |x: f64| area.left() + ((x - x0) / (x1 - x0)) as f32 * area.width();
        let y_of = |line: &Line, v: f64| {
            let up = match line.own_top {
                Some(top) => ((v / top) as f32).clamp(0.0, 1.0),
                None => scale.at(v),
            };
            area.bottom() - up * area.height()
        };

        // from the top down; in a low picture a label that would stand on another one is left out
        let mut free = f32::NEG_INFINITY;
        for (v, galley) in labels.into_iter().rev() {
            let y = area.bottom() - scale.at(v) * area.height();
            painter.line_segment([pos2(area.left(), y), pos2(area.right(), y)], stroke(1.0, grid_color()));
            let half = galley.size().y / 2.0;
            if y - half >= free - 1.0 {
                free = y + half;
                painter.galley(pos2(area.right() + 6.0, y - half), galley, DIM());
            }
        }
        for (x, text) in self.x_ticks(x0, x1, area.width()) {
            let at = x_of(x);
            painter.line_segment([pos2(at, area.top()), pos2(at, area.bottom())], stroke(1.0, grid_color()));
            let galley = painter.layout_no_wrap(text, font.clone(), DIM());
            let half = galley.size().x / 2.0;
            let left = at.clamp(rect.left() + half + 3.0, (rect.right() - half - 3.0).max(rect.left() + half + 3.0)) - half;
            painter.galley(pos2(left, area.bottom() + 4.0), galley, DIM());
        }
        for (x, color, _) in self.marks.iter().filter(|m| m.0 >= x0 && m.0 <= x1) {
            painter.line_segment([pos2(x_of(*x), area.top()), pos2(x_of(*x), area.bottom())], stroke(1.2, color.gamma_multiply(0.8)));
        }

        for line in lines {
            let mut segment: Vec<Pos2> = Vec::new();
            let flush = |segment: &mut Vec<Pos2>| {
                if segment.len() >= 2 {
                    let points = thin(std::mem::take(segment));
                    if line.area {
                        chart::paint_area(&painter, &points, area.bottom(), line.color);
                    }
                    painter.add(Shape::line(points, stroke(1.6, line.color)));
                } else if let Some(only) = segment.pop() {
                    painter.circle_filled(only, 1.8, line.color);
                }
            };
            for (x, v) in line.points.iter().filter(|p| p.0 >= x0 && p.0 <= x1) {
                if v.is_finite() {
                    segment.push(pos2(x_of(*x), y_of(line, *v)));
                } else {
                    flush(&mut segment);
                }
            }
            flush(&mut segment);
            for (x, v) in line.points.iter().filter(|p| line.dots && p.1.is_finite() && p.0 >= x0 && p.0 <= x1) {
                painter.circle_filled(pos2(x_of(*x), y_of(line, *v)), 2.6, line.color);
            }
            if let Some((x, v)) = line.points.iter().rev().find(|p| p.1.is_finite() && p.0 <= x1 && p.0 >= x0) {
                painter.circle_filled(pos2(x_of(*x), y_of(line, *v)), 2.3, line.color);
            }
        }

        // values under the pointer
        let Some(pointer) = response.hover_pos().filter(|p| area.expand(4.0).contains(*p)) else { return area };
        let range = x1 - x0;
        let wanted = x0 + ((pointer.x - area.left()) / area.width()).clamp(0.0, 1.0) as f64 * range;
        let nearest = lines
            .iter()
            .filter_map(|l| l.near(wanted, range * 0.25))
            .min_by(|a, b| (a.0 - wanted).abs().total_cmp(&(b.0 - wanted).abs()));
        let Some((x, _)) = nearest else { return area };
        let at = x_of(x);
        painter.line_segment([pos2(at, area.top()), pos2(at, area.bottom())], stroke(1.0, MUTED()));
        let mut rows = vec![Readout::plain(self.x_text(x, range), MUTED())];
        for line in lines {
            if let Some((px, v)) = line.near(x, range * 0.03) {
                let dot = pos2(x_of(px), y_of(line, v));
                painter.circle_filled(dot, 3.2, line.color);
                painter.circle_stroke(dot, 4.8, stroke(1.0, TEXT()));
                rows.push(Readout { text: format!("{}  {}", line.name, line.text(v)), color: TEXT(), dot: Some(line.color) });
            }
        }
        for (mark, color, text) in &self.marks {
            if (x_of(*mark) - pointer.x).abs() < 7.0 {
                rows.push(Readout { text: text.clone(), color: *color, dot: None });
            }
        }
        chart::readout(ui, id, rect, at, &rows);
        area
    }
}

/// Keeps the first, lowest, highest and last point of every pixel column, so that a long run
/// draws fast and its peaks stay visible.
fn thin(points: Vec<Pos2>) -> Vec<Pos2> {
    let width = points.last().map(|p| p.x).unwrap_or(0.0) - points.first().map(|p| p.x).unwrap_or(0.0);
    if points.len() < 400 || (points.len() as f32) < width * 2.0 {
        return points;
    }
    let mut out: Vec<Pos2> = Vec::with_capacity(width as usize * 4 + 4);
    let mut start = 0;
    while start < points.len() {
        let column = points[start].x.floor();
        let end = start + points[start..].iter().take_while(|p| p.x.floor() == column).count();
        let bucket = &points[start..end.max(start + 1)];
        let extreme = |pick: fn(&f32, &f32) -> std::cmp::Ordering| (0..bucket.len()).min_by(|a, b| pick(&bucket[*a].y, &bucket[*b].y)).unwrap_or(0);
        let mut keep = [0, extreme(f32::total_cmp), extreme(|a, b| b.total_cmp(a)), bucket.len() - 1];
        keep.sort_unstable();
        for (i, k) in keep.iter().enumerate() {
            if i == 0 || keep[i - 1] != *k {
                out.push(bucket[*k]);
            }
        }
        start += bucket.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stay_short() {
        let cases = [
            (0.0, "0"),
            (0.012345, "0.01235"),
            (1.23456, "1.235"),
            (812.0, "812"),
            (1234.4, "1234"),
            (12_345.0, "12.3k"),
            (2_500_000.0, "2.5M"),
            (0.0000412, "4.12e-5"),
            (f64::NAN, "NaN"),
        ];
        for (value, text) in cases {
            assert_eq!(short(value), text, "{value}");
        }
        assert_eq!(elapsed(0.0), "0");
        assert_eq!(elapsed(5400.0), "1h 30m");
        assert_eq!(elapsed(300.0), "5m");
        assert_eq!(elapsed(180_000.0), "2d 2h");
    }

    #[test]
    fn thinning_keeps_the_peaks() {
        let mut points: Vec<Pos2> = (0..10_000).map(|i| pos2(i as f32 * 0.02, 50.0)).collect();
        points[4321].y = 3.0;
        points[7777].y = 97.0;
        let thinned = thin(points.clone());
        assert!(thinned.len() < 1000, "{}", thinned.len());
        assert!(thinned.contains(&points[4321]) && thinned.contains(&points[7777]));
        assert_eq!((thinned[0], *thinned.last().unwrap()), (points[0], points[9999]));
        assert!(thinned.windows(2).all(|w| w[0].x <= w[1].x));
    }

    #[test]
    fn the_axis_covers_the_values() {
        let line = |values: &[f64]| Line::new("loss", Color32::WHITE, values.iter().enumerate().map(|(i, v)| (i as f64, *v)).collect(), "");
        let plot = Plot::default();
        let scale = Scale::of(&plot, &[line(&[2.0, 1.0, 0.1])]);
        assert!(scale.lo == 0.0 && scale.hi > 2.0);
        let scale = Scale::of(&plot, &[line(&[0.95, 0.96, 0.99])]);
        assert!(scale.lo > 0.9 && scale.ticks(4.0).len() >= 2);
        let log = Plot { log: true, ..Default::default() };
        let scale = Scale::of(&log, &[line(&[100.0, 1.0, 0.01])]);
        let ticks: Vec<String> = scale.ticks(4.0).into_iter().map(|t| t.1).collect();
        assert!(scale.log && ticks.contains(&"0.01".to_owned()) && ticks.contains(&"100".to_owned()), "{ticks:?}");
        // one value only, or none
        assert!(Scale::of(&plot, &[line(&[5.0])]).ticks(4.0).len() >= 2);
        assert_eq!(Scale::of(&plot, &[line(&[f64::NAN])]).at(0.5), 0.5);
    }
}
