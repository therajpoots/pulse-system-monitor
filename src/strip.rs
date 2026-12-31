//! The row of tabs. Every tab stays visible whatever the width: pills with icons while there is
//! room, tighter ones when it gets narrow, then words only, and as many even rows as it takes.

use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Rect, Sense, Ui, WidgetInfo, WidgetType};

use crate::icons::{self, Icon};
use crate::theme::*;

pub struct Item {
    pub icon: Icon,
    pub label: &'static str,
    pub hint: &'static str,
    pub selected: bool,
    /// Number on the pill (new alerts, new results) in its colour; 0 = none.
    pub count: usize,
    pub color: Color32,
    /// Something is going on there right now: a small light on the pill.
    pub live: bool,
    /// Starts a new group: a thin line in front of it.
    pub group: bool,
}

struct Look {
    font: f32,
    icon: f32,
    pad: f32,
    gap: f32,
    height: f32,
}

/// From roomy to tight.
const LOOKS: [Look; 9] = [
    Look { font: 11.5, icon: 14.0, pad: 9.0, gap: 4.0, height: 25.0 },
    Look { font: 11.0, icon: 12.5, pad: 6.5, gap: 3.0, height: 24.0 },
    Look { font: 10.5, icon: 12.0, pad: 5.0, gap: 3.0, height: 24.0 },
    Look { font: 10.5, icon: 11.5, pad: 4.0, gap: 2.5, height: 24.0 },
    Look { font: 10.0, icon: 11.0, pad: 3.5, gap: 2.0, height: 24.0 },
    Look { font: 11.0, icon: 0.0, pad: 7.0, gap: 3.0, height: 22.0 },
    Look { font: 11.0, icon: 0.0, pad: 5.8, gap: 2.5, height: 22.0 },
    Look { font: 10.5, icon: 0.0, pad: 5.2, gap: 2.5, height: 22.0 },
    Look { font: 10.0, icon: 0.0, pad: 4.5, gap: 2.0, height: 20.0 },
];
const DIVIDER: f32 = 9.0;
/// Between an icon and its word.
const ICON_GAP: f32 = 4.5;

fn widths(ui: &Ui, items: &[Item], look: &Look) -> Vec<f32> {
    let measure = |text: String, size: f32| ui.painter().layout_no_wrap(text, FontId::proportional(size), Color32::WHITE).size().x;
    items
        .iter()
        .map(|item| {
            let icon = if look.icon > 0.0 { look.icon + ICON_GAP } else { 0.0 };
            let count = if item.count > 0 { count_width(ui, item.count) + 5.0 } else { 0.0 };
            measure(item.label.to_owned(), look.font) + icon + count + look.pad * 2.0
        })
        .collect()
}

fn count_width(ui: &Ui, count: usize) -> f32 {
    ui.painter().layout_no_wrap(count.min(99).to_string(), FontId::proportional(9.0), Color32::WHITE).size().x.max(5.0) + 8.0
}

/// Cuts the items into rows of at most `room`; returns the length of each row.
fn wrap(widths: &[f32], groups: &[bool], gap: f32, room: f32) -> Vec<usize> {
    let mut rows = Vec::new();
    let mut count = 0;
    let mut used = 0.0;
    for (width, group) in widths.iter().zip(groups) {
        let before = if count == 0 { 0.0 } else { gap + if *group { DIVIDER } else { 0.0 } };
        if count > 0 && used + before + width > room {
            rows.push(count);
            count = 0;
            used = 0.0;
        }
        used += width + if count == 0 { 0.0 } else { before };
        count += 1;
    }
    rows.push(count);
    rows
}

/// The narrowest width with which the items still fit into `rows` rows: evenly filled rows.
fn even_rows(widths: &[f32], groups: &[bool], gap: f32, room: f32, rows: usize) -> Option<Vec<usize>> {
    if wrap(widths, groups, gap, room).len() > rows {
        return None;
    }
    let (mut low, mut high) = (0.0, room);
    for _ in 0..14 {
        let middle = (low + high) / 2.0;
        let widest = widths.iter().copied().fold(0.0, f32::max);
        if middle >= widest && wrap(widths, groups, gap, middle).len() <= rows {
            high = middle;
        } else {
            low = middle;
        }
    }
    Some(wrap(widths, groups, gap, high))
}

/// Draws the strip and returns the index of the tab that was clicked.
pub fn show(ui: &mut Ui, items: &[Item]) -> Option<usize> {
    let room = ui.available_width();
    let groups: Vec<bool> = items.iter().map(|i| i.group).collect();
    // words only as soon as one row with icons is not possible: a second row costs height. A little closer
    // together they also have room for a number, so that an alert does not move the whole page
    let plans: [(usize, usize); 13] = [(1, 0), (1, 1), (1, 2), (1, 3), (1, 4), (1, 5), (1, 6), (1, 7), (2, 1), (2, 2), (2, 5), (2, 8), (3, 8)];
    let mut chosen = None;
    for (rows, look) in plans {
        let sizes = widths(ui, items, &LOOKS[look]);
        if let Some(cut) = even_rows(&sizes, &groups, LOOKS[look].gap, room, rows) {
            chosen = Some((look, sizes, cut));
            break;
        }
    }
    let (look, sizes, cut) = chosen.unwrap_or_else(|| {
        let last = LOOKS.len() - 1;
        let sizes = widths(ui, items, &LOOKS[last]);
        let cut = wrap(&sizes, &groups, LOOKS[last].gap, room);
        (last, sizes, cut)
    });
    let look = &LOOKS[look];
    let mut clicked = None;
    let mut first = 0;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        for (row, count) in cut.iter().enumerate() {
            let range = first..first + count;
            first += count;
            let dividers = items[range.clone()].iter().skip(1).filter(|i| i.group).count() as f32;
            let used: f32 = sizes[range.clone()].iter().sum::<f32>() + look.gap * (*count as f32 - 1.0) + dividers * DIVIDER;
            // rows end at the same edge; a single row only closes a small gap
            let spare = (room - used).max(0.0) / *count as f32;
            let extra = if cut.len() > 1 { spare.min(if row + 1 == cut.len() { 22.0 } else { 40.0 }) } else if spare < 7.0 { spare } else { 0.0 };
            let (rect, _) = ui.allocate_exact_size(vec2(room, look.height), Sense::hover());
            let mut x = rect.left();
            for (place, index) in range.enumerate() {
                let item = &items[index];
                if place > 0 {
                    x += look.gap;
                    if item.group {
                        let line_x = x + (DIVIDER - look.gap) / 2.0;
                        ui.painter().line_segment([pos2(line_x, rect.top() + 5.0), pos2(line_x, rect.bottom() - 5.0)], stroke(1.0, CARD_BORDER()));
                        x += DIVIDER;
                    }
                }
                let at = Rect::from_min_size(pos2(x, rect.top()), vec2(sizes[index] + extra, look.height));
                x += at.width();
                if pill(ui, at, item, look) {
                    clicked = Some(index);
                }
            }
        }
    });
    clicked
}

fn pill(ui: &Ui, rect: Rect, item: &Item, look: &Look) -> bool {
    let response = ui.interact(rect, Id::new(("tab-pill", item.label)), Sense::click());
    let painter = ui.painter();
    let fill = if item.selected {
        accent()
    } else if response.hovered() || response.has_focus() {
        HOVER()
    } else {
        faint(4)
    };
    painter.rect_filled(rect, 7.0, fill);
    let ink = if item.selected { Color32::WHITE } else if response.hovered() { TEXT() } else { MUTED() };
    let galley = painter.layout_no_wrap(item.label.to_owned(), FontId::proportional(look.font), ink);
    let icon_w = if look.icon > 0.0 { look.icon + ICON_GAP } else { 0.0 };
    let count_w = if item.count > 0 { count_width(ui, item.count) + 5.0 } else { 0.0 };
    let mut x = rect.center().x - (galley.size().x + icon_w + count_w) / 2.0;
    if look.icon > 0.0 {
        let at = Rect::from_center_size(pos2(x + look.icon / 2.0, rect.center().y), vec2(look.icon, look.icon));
        icons::draw(painter, at, item.icon, if item.selected { Color32::WHITE } else { accent() });
        x += icon_w;
    }
    let text_w = galley.size().x;
    painter.galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, ink);
    if item.count > 0 {
        let badge = Rect::from_center_size(pos2(x + text_w + 5.0 + (count_w - 5.0) / 2.0, rect.center().y), vec2(count_w - 5.0, 13.0));
        painter.rect_filled(badge, 6.5, if item.selected { Color32::WHITE } else { item.color });
        painter.text(badge.center(), Align2::CENTER_CENTER, item.count.min(99).to_string(), FontId::proportional(9.0), Color32::BLACK);
    }
    if item.live {
        let at = pos2(rect.right() - 5.0, rect.top() + 5.0);
        painter.circle_filled(at, 3.5, if item.selected { accent() } else { BG() });
        painter.circle_filled(at, 2.3, if item.selected { Color32::WHITE } else { GREEN });
    }
    let selected = item.selected;
    let clicked = response.clicked();
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, item.label));
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(item.hint);
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_even_and_keep_the_order() {
        let widths = [50.0; 19];
        let groups = [false; 19];
        let cut = even_rows(&widths, &groups, 3.0, 680.0, 2).unwrap();
        assert_eq!(cut, vec![10, 9]);
        assert_eq!(even_rows(&widths, &groups, 3.0, 480.0, 2), None);
        assert_eq!(wrap(&[100.0, 100.0], &[false, true], 4.0, 210.0), vec![1, 1]);
        assert_eq!(wrap(&[100.0, 100.0], &[false, true], 4.0, 215.0), vec![2]);
    }
}
