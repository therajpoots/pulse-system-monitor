//! The programs that need the most, on a small card: by processor, graphics card and memory. The three lists
//! stand side by side; where their names would get no room, they stand below each other.

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Ui, Vec2};

use crate::brand;
use crate::snapshot::{ProcSample, Snapshot};
use crate::theme::*;
use crate::widgets::*;

/// The least width for three lists side by side.
const SIDE_BY_SIDE: f32 = 390.0;
/// The least width of a list with bars of their own. In a narrower one they lie below the words.
const OWN_BARS: f32 = 190.0;
const BAR: Vec2 = vec2(26.0, 6.0);
const HEAD: f32 = 12.0;
const LINE: f32 = 17.0;
/// Between two lines, of lists side by side and below each other.
const GAPS: [f32; 2] = [5.0, 2.0];

pub fn side_by_side(width: f32) -> bool {
    width >= SIDE_BY_SIDE
}

/// How high the lists are with this many lines each.
pub fn height(width: f32, lines: usize) -> f32 {
    let one = |gap: f32| HEAD + lines as f32 * (gap + LINE);
    if side_by_side(width) { one(GAPS[0]) } else { 3.0 * one(GAPS[1]) + 2.0 * GAPS[1] }
}

/// The most lines a place of this size has room for.
pub fn lines(width: f32, room: f32) -> usize {
    (2..).take_while(|lines| height(width, *lines) <= room).last().unwrap_or(1)
}

struct Heavy {
    /// Of all there is, 0 to 1.
    share: f32,
    value: String,
    name: String,
}

struct List {
    head: &'static str,
    color: Color32,
    heavy: Vec<Heavy>,
}

fn lists(snap: &Snapshot, most: usize) -> [List; 3] {
    fn top<'a>(programs: impl Iterator<Item = &'a ProcSample>, most: usize, needs: impl Fn(&ProcSample) -> (f64, u64), told: impl Fn(&ProcSample) -> Heavy) -> Vec<Heavy> {
        let mut all: Vec<&ProcSample> = programs.collect();
        all.sort_by(|a, b| {
            let (a, b) = (needs(a), needs(b));
            b.0.total_cmp(&a.0).then(b.1.cmp(&a.1))
        });
        all.into_iter().take(most).map(told).collect()
    }
    let vram = |p: &ProcSample| p.gpu_dedicated + p.gpu_shared;
    let total = snap.mem.total.max(1) as f32;
    let programs = || snap.processes.iter();
    [
        List {
            head: "CPU",
            color: brand::processor(),
            heavy: top(programs(), most, |p| (p.cpu_pct as f64, 0), |p| Heavy { share: p.cpu_pct / 100.0, value: format!("{:.1}%", p.cpu_pct), name: p.name.clone() }),
        },
        List {
            head: "GPU",
            color: brand::card(0),
            heavy: top(
                programs().filter(|p| p.gpu_pct > 0.0 || p.gpu_dedicated > 0),
                most,
                |p| (p.gpu_pct as f64, p.gpu_dedicated),
                |p| Heavy { share: p.gpu_pct / 100.0, value: format!("{:.0}%", p.gpu_pct), name: format!("{} · {}", p.name, fmt_mib(vram(p))) },
            ),
        },
        List {
            head: "RAM",
            color: PURPLE,
            heavy: top(programs(), most, |p| (p.ws_private as f64, 0), |p| Heavy { share: p.ws_private as f32 / total, value: fmt_mib(p.ws_private), name: p.name.clone() }),
        },
    ]
}

/// The three lists with up to this many lines each.
pub fn show(ui: &mut Ui, snap: &Snapshot, lines: usize) {
    let lists = lists(snap, lines);
    if side_by_side(ui.available_width()) {
        ui.columns(3, |columns| columns.iter_mut().zip(&lists).for_each(|(ui, list)| draw(ui, list, GAPS[0])));
    } else {
        ui.scope(|ui| lists.iter().for_each(|list| draw(ui, list, GAPS[1])));
    }
}

fn draw(ui: &mut Ui, list: &List, gap: f32) {
    let width = ui.available_width();
    ui.spacing_mut().item_spacing.y = gap;
    let (head, _) = ui.allocate_exact_size(vec2(width, HEAD), Sense::hover());
    ui.painter().text(head.left_center(), Align2::LEFT_CENTER, list.head, FontId::proportional(10.0), list.color);
    if list.heavy.is_empty() {
        ui.label(RichText::new("no activity").size(10.5).color(DIM()));
        return;
    }
    let values: Vec<_> = list.heavy.iter().map(|heavy| ui.painter().layout_no_wrap(heavy.value.clone(), FontId::monospace(10.5), list.color)).collect();
    let widest = values.iter().map(|value| value.size().x).fold(0.0, f32::max);
    let own_bars = width >= OWN_BARS;
    for (heavy, value) in list.heavy.iter().zip(values) {
        let (rect, response) = ui.allocate_exact_size(vec2(width, LINE), Sense::hover());
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let painter = ui.painter();
        let share = heavy.share.clamp(0.0, 1.0);
        let left = if own_bars {
            let place = Rect::from_min_size(pos2(rect.left(), rect.center().y - BAR.y / 2.0), BAR);
            painter.rect_filled(place, 2.0, TRACK());
            if share > 0.0 {
                painter.rect_filled(Rect::from_min_size(place.min, vec2((BAR.x * share).max(2.0), BAR.y)), 2.0, list.color);
            }
            place.right() + 8.0
        } else {
            painter.rect_filled(rect, 4.0, faint(3));
            painter.rect_filled(Rect::from_min_size(rect.min, vec2((rect.width() * share).max(3.0), rect.height())), 4.0, list.color.gamma_multiply(0.22));
            rect.left() + 5.0
        };
        // one below the other, whatever the numbers are
        painter.galley(pos2(left + widest - value.size().x, rect.center().y - value.size().y / 2.0), value, list.color);
        let from = left + widest + 8.0;
        let (name, font) = fit_text(painter, &heavy.name, 11.0, 10.0, rect.right() - from - 3.0, TEXT());
        let cut = name != heavy.name;
        painter.text(pos2(from, rect.center().y), Align2::LEFT_CENTER, name, font, TEXT());
        if cut {
            response.on_hover_text(&heavy.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Shape, UiBuilder};

    fn busy() -> Snapshot {
        let names = ["Memory Compression", "explorer", "python", "MsMpEng", "Photo Editor Professional", "dwm", "steamwebhelper", "svchost", "System", "Discord"];
        let processes = names.iter().enumerate().map(|(i, name)| ProcSample {
            name: (*name).to_owned(),
            pid: i as u32,
            cpu_pct: 100.0 / (i + 1) as f32,
            gpu_pct: 98.0 / (i + 1) as f32,
            gpu_dedicated: 12_345 << 20,
            ws_private: (12_345 << 20) / (i as u64 + 1),
            ..Default::default()
        });
        let mut snap = Snapshot { processes: processes.collect(), ..Default::default() };
        snap.mem.total = 32 << 30;
        snap
    }

    /// The words in a place of this width, each with where it stands, and how high it all became.
    fn words(width: f32, lines: usize) -> (Vec<(String, Rect)>, f32) {
        let (snap, mut found, mut high) = (busy(), Vec::new(), 0.0);
        let _ = egui::Context::default().run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let from = ui.cursor().min;
                let mut place = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(from, vec2(width, 900.0))));
                show(&mut place, &snap, lines);
                high = place.min_rect().height();
                found.clear();
                ui.painter().for_each_shape(|clipped| {
                    if let Shape::Text(text) = &clipped.shape {
                        found.push((text.galley.text().to_owned(), text.visual_bounding_rect().translate(-from.to_vec2())));
                    }
                });
            });
        });
        (found, high)
    }

    #[test]
    fn names_have_room_at_every_width() {
        for width in [150.0, 220.0, 276.0, 330.0, 389.0, 390.0, 470.0, 620.0, 900.0] {
            let (words, high) = words(width, 5);
            assert_eq!(words.len(), 3 * (1 + 2 * 5), "{width}");
            for (i, (text, rect)) in words.iter().enumerate() {
                assert!(rect.left() >= -0.5 && rect.right() <= width + 0.5, "{text} leaves a place of {width}: {rect:?}");
                assert!(!words[i + 1..].iter().any(|(_, other)| other.intersects(*rect)), "{text} is covered at {width}");
            }
            assert!((high - height(width, 5)).abs() < 1.0, "{width}: {high} instead of {}", height(width, 5));
            // the size the widget gives it, and that of a third of a screen
            if width >= 220.0 {
                assert_eq!(words.iter().filter(|(text, _)| text.starts_with("explorer")).count(), 3, "{width}: {words:?}");
            }
        }
    }

    #[test]
    fn as_many_lines_as_there_is_room_for() {
        for width in [276.0, 470.0] {
            for room in [40.0, 100.0, 160.0, 270.0, 500.0] {
                let count = lines(width, room);
                assert!(count == 1 || height(width, count) <= room, "{width} x {room}");
                assert!(height(width, count + 1) > room, "{width} x {room}: one more would fit");
            }
        }
        assert!(lines(276.0, 270.0) >= 4, "the tile of the widget");
    }
}
