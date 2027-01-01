//! The table behind most lists of Pulse: a heading that sorts, lines drawn only as far as they are
//! visible, and columns that leave when there is little room. In a card it scrolls; in the sheet of
//! a card (`zoom`) its lines lie side by side in as many columns as fit.

use std::borrow::Cow;
use std::hash::Hash;
use std::ops::Range;

use egui::{pos2, vec2, Align2, Color32, CursorIcon, Id, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};

use crate::appicon;
use crate::icons::{self, Icon};
use crate::theme::*;
use crate::tile_art::{self, Art, Tile, Words};
use crate::widgets::{fit_host, fit_mono, fit_text, named};
use crate::zoom;

/// Free space for the scroll bar on the right.
const BAR: f32 = 10.0;
/// Free space inside a cell, left and right.
const PAD: f32 = 7.0;
/// A cell without a value.
pub const NOTHING: &str = "·";

pub struct Column {
    pub title: &'static str,
    /// Points; 0 for the one column that takes what the others leave.
    pub width: f32,
    /// How early it leaves a narrow table: the highest goes first, 0 stays.
    pub leaves: u8,
    /// Numbers stand on the right of their column, words on the left.
    pub right: bool,
    pub tip: &'static str,
}

pub const fn words(title: &'static str, width: f32, leaves: u8, tip: &'static str) -> Column {
    Column { title, width, leaves, right: false, tip }
}

pub const fn numbers(title: &'static str, width: f32, leaves: u8, tip: &'static str) -> Column {
    Column { title, width, leaves, right: true, tip }
}

/// The column that gives the order: numbers begin with the largest, words with A.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Sort {
    pub column: usize,
    pub reversed: bool,
}

impl Sort {
    pub const fn by(column: usize) -> Self {
        Self { column, reversed: false }
    }

    /// A click on a heading; on the same one again it turns the order around.
    pub fn click(&mut self, heading: Option<usize>) -> bool {
        match heading {
            None => return false,
            Some(column) if column == self.column => self.reversed = !self.reversed,
            Some(column) => *self = Self::by(column),
        }
        true
    }
}

/// What a click on a line does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Clicks {
    /// Lines are only read; a double click opens the card they are in.
    Nothing,
    /// A click chooses the line, a double click still opens the card.
    Choose,
    /// A double click belongs to the line, too.
    Open,
}

pub struct Table<'a> {
    pub salt: &'a str,
    pub columns: &'a [Column],
    pub clicks: Clicks,
    pub sort: Option<Sort>,
    /// One text per column above its title; empty for titles only.
    pub sums: &'a [String],
    /// Height of a line, and of the whole table (heading included).
    pub row: f32,
    pub height: f32,
    /// Least width of the column that takes the rest, and of one column of lines in a sheet.
    pub rest: f32,
    pub least: f32,
    /// Line to bring into view.
    pub jump: Option<usize>,
}

impl<'a> Table<'a> {
    pub fn new(salt: &'a str, columns: &'a [Column], height: f32) -> Self {
        Self {
            salt,
            columns,
            clicks: Clicks::Nothing,
            sort: None,
            sums: &[],
            row: 22.0,
            height,
            rest: 120.0,
            least: 420.0,
            jump: None,
        }
    }
}

/// What happened in a table.
#[derive(Default)]
pub struct Answer {
    pub clicked: Option<usize>,
    /// Double-clicked, with `Clicks::Open`.
    pub opened: Option<usize>,
    /// The heading that was clicked.
    pub heading: Option<usize>,
    /// The lines on the screen, for menus.
    pub rows: Vec<(usize, Response)>,
}

/// Where a column stands, from the left edge of the line.
type Place = Option<(f32, f32)>;

/// Places of the columns in a line of `width`; the ones that do not fit are left out.
fn places(columns: &[Column], width: f32, rest: f32) -> Vec<Place> {
    let mut shown = vec![true; columns.len()];
    let sum = |shown: &[bool]| columns.iter().zip(shown).filter(|(_, s)| **s).map(|(c, _)| c.width).sum::<f32>();
    let rest = if columns.iter().any(|c| c.width == 0.0) { rest } else { 0.0 };
    while sum(&shown) + rest > width {
        let next = (0..columns.len()).filter(|i| shown[*i] && columns[*i].leaves > 0).max_by_key(|i| columns[*i].leaves);
        let Some(next) = next else { break };
        shown[next] = false;
    }
    // half of the room to spare goes to the columns with a fixed width, up to a third of them
    let fixed = sum(&shown);
    let stretch = 1.0 + ((width - fixed - rest) * 0.5 / fixed.max(1.0)).clamp(0.0, 0.34);
    let wide = |c: &Column| (c.width * stretch).floor();
    let taken: f32 = columns.iter().zip(&shown).filter(|(_, s)| **s).map(|(c, _)| wide(c)).sum();
    let mut left = 0.0;
    columns
        .iter()
        .zip(&shown)
        .map(|(column, shown)| {
            if !shown {
                return None;
            }
            let own = if column.width == 0.0 { (width - taken).max(20.0) } else { wide(column) };
            left += own;
            Some((left - own, left))
        })
        .collect()
}

enum Picture {
    Process(Rect, u32, String),
    File(Rect, String, String),
}

/// Draws one line, cell by cell from the left. Every method is one column; those that had no room
/// are passed over.
pub struct Pen<'a> {
    pub ui: &'a Ui,
    line: Rect,
    columns: &'a [Column],
    places: &'a [Place],
    at: usize,
    /// The pointer is on this line.
    pub near: bool,
    key: Id,
    name: String,
    chosen: bool,
    quiet: bool,
    tip: Option<String>,
    pictures: &'a mut Vec<Picture>,
    salt: &'a str,
    clicks: Clicks,
    answer: Option<Response>,
}

impl Pen<'_> {
    /// What the line is about: the same for the same thing, wherever it stands.
    pub fn about(&mut self, key: impl Hash, chosen: bool) {
        self.key = Id::new(key);
        self.chosen = chosen;
        if self.clicks != Clicks::Nothing {
            // made before the cells, so that buttons inside of the line lie above it
            self.answer = Some(self.ui.interact(self.line, self.id(), Sense::click()));
        }
    }

    fn id(&self) -> Id {
        Id::new(("table", self.salt, self.key))
    }

    /// Grey letters: it is at rest.
    pub fn quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    /// Text for the pointer, made only when it is there.
    pub fn tip(&mut self, text: impl FnOnce() -> String) {
        if self.near {
            self.tip = Some(text());
        }
    }

    /// The next cell, for drawings of your own; `None` when its column had no room.
    pub fn cell(&mut self) -> Option<Rect> {
        self.next().map(|(rect, _)| rect)
    }

    fn next(&mut self) -> Option<(Rect, bool)> {
        let at = self.at;
        self.at += 1;
        let (from, to) = (*self.places.get(at)?)?;
        let rect = Rect::from_min_max(pos2(self.line.left() + from, self.line.top()), pos2(self.line.left() + to, self.line.bottom()));
        Some((rect, self.columns[at].right))
    }

    pub fn skip(&mut self) {
        self.at += 1;
    }

    /// Whether the column `ahead` places after the next one has room in this table.
    pub fn shows(&self, ahead: usize) -> bool {
        self.places.get(self.at + ahead).is_some_and(Option::is_some)
    }

    fn ink(&self) -> Color32 {
        if self.quiet { MUTED() } else { TEXT() }
    }

    /// Icon and name of a running program, and what else there is to say in small letters.
    pub fn process(&mut self, pid: u32, name: &str, note: &str) {
        self.pictured(name, note, |place| Picture::Process(place, pid, name.to_owned()));
    }

    /// Icon and name of a file or of the program in it.
    pub fn file(&mut self, path: &str, name: &str, note: &str) {
        self.pictured(name, note, |place| Picture::File(place, path.to_owned(), name.to_owned()));
    }

    fn pictured(&mut self, name: &str, note: &str, picture: impl FnOnce(Rect) -> Picture) {
        let ink = self.ink();
        let Some((cell, _)) = self.next() else { return };
        self.pictures.push(picture(Rect::from_center_size(pos2(cell.left() + PAD + 7.0, cell.center().y), vec2(15.0, 15.0))));
        self.named(cell.with_min_x(cell.left() + 21.0), name, note, ink);
    }

    /// A sign that is drawn, and a name.
    pub fn signed(&mut self, icon: Icon, color: Color32, name: &str, note: &str) {
        let ink = self.ink();
        let Some((cell, _)) = self.next() else { return };
        icons::draw(self.ui.painter(), Rect::from_center_size(pos2(cell.left() + PAD + 7.0, cell.center().y), vec2(14.0, 14.0)), icon, color);
        self.named(cell.with_min_x(cell.left() + 21.0), name, note, ink);
    }

    /// A name without a picture, and a note behind it.
    pub fn name(&mut self, name: &str, note: &str) {
        let ink = self.ink();
        if let Some((cell, _)) = self.next() {
            self.named(cell, name, note, ink);
        }
    }

    /// A name with a note below it, for tables with high lines.
    pub fn stacked(&mut self, name: &str, note: &str) {
        let ink = self.ink();
        let Some((cell, _)) = self.next() else { return };
        if self.name.is_empty() {
            self.name = name.to_owned();
        }
        let painter = self.ui.painter();
        let (left, room) = (cell.left() + PAD, cell.width() - 2.0 * PAD);
        let apart = if note.is_empty() { 0.0 } else { 7.0 };
        let line = |text: &str, y: f32, size: f32, ink: Color32| {
            let (text, font) = fit_text(painter, text, size, size - 1.5, room, ink);
            painter.text(pos2(left, cell.center().y + y), Align2::LEFT_CENTER, text, font, ink);
        };
        line(name, -apart, 11.5, ink);
        if !note.is_empty() {
            line(note, apart, 10.0, DIM());
        }
    }

    fn named(&mut self, cell: Rect, name: &str, note: &str, ink: Color32) {
        if self.name.is_empty() {
            self.name = name.to_owned();
        }
        let painter = self.ui.painter();
        let (left, right) = (cell.left() + PAD, cell.right() - PAD);
        let (name, font) = fit_text(painter, name, 11.5, 10.0, right - left, ink);
        let end = painter.text(pos2(left, cell.center().y), Align2::LEFT_CENTER, name, font, ink).right() + 7.0;
        if !note.is_empty() && right - end > 40.0 {
            let (note, font) = fit_text(painter, note, 10.0, 9.5, right - end, DIM());
            painter.text(pos2(end, cell.center().y), Align2::LEFT_CENTER, note, font, DIM());
        }
    }

    pub fn text(&mut self, text: &str) {
        self.colored(text, MUTED());
    }

    pub fn colored(&mut self, text: &str, color: Color32) {
        let Some((cell, right)) = self.next() else { return };
        let painter = self.ui.painter();
        let color = if text == NOTHING { DIM() } else { color };
        let (text, font) = fit_text(painter, text, 11.0, 9.5, cell.width() - 2.0 * PAD, color);
        let (at, align) = stand(cell, right);
        painter.text(at, align, text, font, color);
    }

    /// The name of a computer; a long one keeps its end.
    pub fn host(&mut self, name: &str, color: Color32) {
        let Some((cell, right)) = self.next() else { return };
        let painter = self.ui.painter();
        let (name, font) = fit_host(painter, name, 11.0, 9.5, cell.width() - 2.0 * PAD, color);
        let (at, align) = stand(cell, right);
        painter.text(at, align, name, font, color);
    }

    /// Digits that stand below each other.
    pub fn number(&mut self, text: &str) {
        self.digits(text, MUTED(), None);
    }

    /// The number the table is about.
    pub fn colored_number(&mut self, text: &str, color: Color32) {
        self.digits(text, color, None);
    }

    /// A number whose cell takes the more colour the larger its `share` (0 to 1) is.
    pub fn share(&mut self, text: &str, share: f32, color: Color32) {
        let ink = if self.quiet || share <= 0.0 { MUTED() } else { TEXT() };
        self.digits(text, ink, (share > 0.0).then(|| color.gamma_multiply(tint(share))));
    }

    /// A `share` for what a program takes of the processor or of a graphics card, in percent; `full` of it
    /// gives the whole colour. While the pointer is on the line, the part itself comes up behind the number.
    pub fn part(&mut self, art: Art, text: &str, percent: f32, full: f32, color: Color32) {
        let (share, load) = (percent / full, percent / 100.0);
        let show = tile_art::follow_line(self.ui, self.id().with(art), self.near, load);
        let ink = if text == NOTHING { DIM() } else if self.quiet || share <= 0.0 { MUTED() } else { TEXT() };
        let Some((cell, right)) = self.next() else { return };
        let painter = self.ui.painter();
        let (inner, tinted) = (cell.shrink2(vec2(1.5, 2.0)), tint(share));
        if share > 0.0 {
            painter.rect_filled(inner, 4.0, color.gamma_multiply(tinted));
        }
        let ground = lerp_color(CARD().to_opaque(), color, tinted);
        art.draw_small(painter, &Tile { rect: inner, color, ground, load, words: Words::Left }, show);
        let (text, font) = fit_mono(painter, text, 11.0, 8.5, cell.width() - PAD - 4.0, ink);
        let (at, align) = stand(cell, right);
        tile_art::words(painter, at, align, text, font, ink, ground, show);
    }

    fn digits(&mut self, text: &str, ink: Color32, back: Option<Color32>) {
        let Some((cell, right)) = self.next() else { return };
        let painter = self.ui.painter();
        if let Some(back) = back {
            painter.rect_filled(cell.shrink2(vec2(1.5, 2.0)), 4.0, back);
        }
        let ink = if text == NOTHING { DIM() } else { ink };
        let (text, font) = fit_mono(painter, text, 11.0, 8.5, cell.width() - PAD - 4.0, ink);
        let (at, align) = stand(cell, right);
        painter.text(at, align, text, font, ink);
    }

    /// A bar over the whole cell, `share` (0 to 1) of it filled.
    pub fn bar(&mut self, share: f64, color: Color32) {
        let Some((cell, _)) = self.next() else { return };
        let track = Rect::from_center_size(cell.center(), vec2(cell.width() - PAD, 6.0));
        let filled = (track.width() * share.clamp(0.0, 1.0) as f32).max(2.0);
        self.ui.painter().rect_filled(track, 3.0, TRACK());
        self.ui.painter().rect_filled(track.with_max_x(track.left() + filled), 3.0, color);
    }

    /// A word in a small coloured pill.
    pub fn tag(&mut self, text: &str, color: Color32) {
        let Some((cell, right)) = self.next() else { return };
        if text.is_empty() {
            return;
        }
        let painter = self.ui.painter();
        let (text, font) = fit_text(painter, text, 10.0, 8.5, cell.width() - 2.0 * PAD - 10.0, color);
        let galley = painter.layout_no_wrap(text, font, color);
        let size = vec2(galley.size().x + 12.0, 15.0);
        let left = if right { cell.right() - PAD - size.x } else { cell.left() + PAD - 2.0 };
        let pill = Rect::from_min_size(pos2(left, cell.center().y - size.y / 2.0), size);
        painter.rect_filled(pill, size.y / 2.0, color.gamma_multiply(if dark() { 0.16 } else { 0.13 }));
        painter.galley(pos2(pill.left() + 6.0, pill.center().y - galley.size().y / 2.0), galley, color);
    }
}

/// How much colour a cell gets for a share of 0 to 1. The root lets small values show without all big
/// ones looking the same.
pub fn tint(share: f32) -> f32 {
    share.clamp(0.0, 1.0).sqrt() * if dark() { 0.42 } else { 0.38 }
}

fn stand(cell: Rect, right: bool) -> (Pos2, Align2) {
    if right {
        (pos2(cell.right() - PAD, cell.center().y), Align2::RIGHT_CENTER)
    } else {
        (pos2(cell.left() + PAD, cell.center().y), Align2::LEFT_CENTER)
    }
}

impl Table<'_> {
    fn head(&self) -> f32 {
        if self.sums.is_empty() { 22.0 } else { 36.0 }
    }

    /// Height of the table with all of its lines, for cards that are as high as their content.
    pub fn natural(lines: usize, most: usize, sums: bool) -> f32 {
        lines.min(most) as f32 * 22.0 + if sums { 36.0 } else { 22.0 } + 2.0
    }

    /// Draws `total` lines; `line` draws the one with the given number.
    pub fn show(&self, ui: &mut Ui, total: usize, line: &mut dyn FnMut(usize, &mut Pen)) -> Answer {
        ui.scope(|ui| self.show_in(ui, total, line)).inner
    }

    fn show_in(&self, ui: &mut Ui, total: usize, line: &mut dyn FnMut(usize, &mut Pen)) -> Answer {
        let mut answer = Answer::default();
        let head = self.head();
        ui.spacing_mut().item_spacing.y = 0.0;
        let spread = zoom::in_sheet().then(|| zoom::spread(ui, self.salt, self.row, total, self.least, head, self.height));
        let scrolls = total as f32 * self.row > self.height - head + 1.0;
        let width = match &spread {
            Some(spread) => spread.width,
            None => ui.available_width() - if scrolls { BAR } else { 0.0 },
        };
        let places = places(self.columns, width, self.rest);
        let pointer = zoom::pointer(ui);
        let mut rows = Vec::new();
        let (mut clicked, mut opened) = (None, None);
        let mut draw = |ui: &mut Ui, range: Range<usize>| {
            let mut pictures = Vec::new();
            let origin = ui.cursor().min;
            for (n, i) in range.enumerate() {
                let place = Rect::from_min_size(pos2(origin.x, origin.y + n as f32 * self.row), vec2(width, self.row));
                ui.allocate_rect(place, Sense::hover());
                let back = ui.painter().add(Shape::Noop);
                let near = pointer.is_some_and(|at| place.contains(at) && ui.clip_rect().contains(at));
                let mut pen = Pen {
                    ui: &*ui,
                    line: place,
                    columns: self.columns,
                    places: &places,
                    at: 0,
                    near,
                    key: Id::new(i),
                    name: String::new(),
                    chosen: false,
                    quiet: false,
                    tip: None,
                    pictures: &mut pictures,
                    salt: self.salt,
                    clicks: self.clicks,
                    answer: None,
                };
                line(i, &mut pen);
                let id = pen.id();
                let (name, chosen, tip, made) = (pen.name, pen.chosen, pen.tip, pen.answer);
                let sense = if self.clicks == Clicks::Nothing { Sense::hover() } else { Sense::click() };
                let mut response = made.unwrap_or_else(|| ui.interact(place, id, sense));
                let color = if chosen {
                    accent().gamma_multiply(0.16)
                } else if near && self.clicks != Clicks::Nothing {
                    HOVER()
                } else if i % 2 == 1 {
                    faint(3)
                } else {
                    Color32::TRANSPARENT
                };
                if color != Color32::TRANSPARENT {
                    ui.painter().set(back, egui::epaint::RectShape::filled(place.shrink2(vec2(0.0, 0.5)), 6.0, color));
                }
                if let Some(tip) = tip {
                    response = response.on_hover_text(tip);
                }
                if self.clicks == Clicks::Nothing {
                    continue;
                }
                if response.clicked() {
                    clicked = Some(i);
                }
                if self.clicks == Clicks::Open {
                    if response.double_clicked() {
                        opened = Some(i);
                    }
                } else {
                    zoom::pass(&response);
                }
                rows.push((i, named(response, &name)));
            }
            // one texture for all of them, painted in one go
            for picture in &pictures {
                match picture {
                    Picture::Process(place, pid, name) => appicon::draw_process(ui, *place, *pid, name, Color32::WHITE),
                    Picture::File(place, path, name) => appicon::draw_file(ui, *place, path, name),
                }
            }
        };
        match spread {
            Some(mut spread) => {
                if let Some(at) = self.jump {
                    spread.turn_to(at);
                }
                let mut heading = None;
                spread.show(ui, &mut |ui| heading = self.heading(ui, &places, width).or(heading), &mut draw);
                answer.heading = heading;
            }
            None => {
                answer.heading = self.heading(ui, &places, width);
                let height = (self.height - head).max(self.row);
                let mut scroll = egui::ScrollArea::vertical().id_salt(self.salt).auto_shrink([false, true]).max_height(height).min_scrolled_height(0.0);
                if let Some(at) = self.jump {
                    scroll = scroll.vertical_scroll_offset(((at as f32 + 0.5) * self.row - height / 2.0).max(0.0));
                }
                let out = scroll.show_rows(ui, self.row, total, &mut draw);
                zoom::more_below(ui, &out);
            }
        }
        answer.clicked = clicked;
        answer.opened = opened;
        answer.rows = rows;
        answer
    }

    /// Titles (and sums above them); returns the column that was clicked.
    fn heading(&self, ui: &mut Ui, places: &[Place], width: f32) -> Option<usize> {
        let mut clicked = None;
        let (rect, _) = ui.allocate_exact_size(vec2(width, self.head()), Sense::hover());
        let title_y = rect.bottom() - 10.5;
        for (i, column) in self.columns.iter().enumerate() {
            let Some((from, to)) = places[i] else { continue };
            let cell = Rect::from_min_max(pos2(rect.left() + from, rect.top()), pos2(rect.left() + to, rect.bottom() - 1.0));
            let sense = if self.sort.is_some() { Sense::click() } else { Sense::hover() };
            let id = ui.id().with(("table_head", self.salt, i));
            let mut response = ui.interact(cell, id, sense);
            let sorted = self.sort.filter(|s| s.column == i);
            let painter = ui.painter();
            if response.hovered() && self.sort.is_some() {
                painter.rect_filled(cell.shrink2(vec2(1.0, 1.5)), 5.0, HOVER());
            }
            let color = if sorted.is_some() { accent() } else { MUTED() };
            let first = i == 0 && !column.right;
            let (at, align) = stand(cell, column.right);
            if let Some(sum) = self.sums.get(i).filter(|s| !s.is_empty()) {
                let ink = if first { MUTED() } else { TEXT() };
                let (sum, font) = fit_mono(painter, sum, 11.5, 8.5, cell.width() - PAD - 4.0, ink);
                painter.text(pos2(at.x, rect.top() + 10.0), align, sum, font, ink);
            }
            let room = cell.width() - PAD - 2.0 - if sorted.is_some() { 12.0 } else { 0.0 };
            let (title, font) = fit_text(painter, column.title, 10.0, 8.5, room, color);
            let word = painter.text(pos2(at.x, title_y), align, title, font, color);
            if let Some(sort) = sorted {
                let c = pos2(if column.right { word.left() - 7.0 } else { word.right() + 7.0 }, word.center().y);
                // numbers begin with the largest: down; words with A: up
                let up = if sort.reversed != column.right { -1.0 } else { 1.0 };
                let points = vec![c + vec2(-3.2, 1.8 * up), c + vec2(3.2, 1.8 * up), c + vec2(0.0, -2.4 * up)];
                painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
            if self.sort.is_some() {
                response = named(response, column.title).on_hover_cursor(CursorIcon::PointingHand);
            }
            if !column.tip.is_empty() {
                response = response.on_hover_text(crate::words::shown(column.tip));
            }
            if response.clicked() {
                clicked = Some(i);
            }
        }
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, stroke(1.0, CARD_BORDER()));
        clicked
    }
}

/// `NOTHING` for zero, so that a column of small numbers is easy to read.
pub fn unless_zero(value: f64, text: impl FnOnce() -> String) -> Cow<'static, str> {
    if value <= 0.0 { Cow::Borrowed(NOTHING) } else { Cow::Owned(text()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLUMNS: [Column; 4] = [words("Name", 0.0, 0, ""), numbers("ID", 50.0, 2, ""), words("Engine", 90.0, 3, ""), numbers("Load", 60.0, 0, "")];

    #[test]
    fn columns_leave_in_their_order() {
        let shown = |width: f32| places(&COLUMNS, width, 120.0).iter().map(|p| p.is_some()).collect::<Vec<_>>();
        assert_eq!(shown(400.0), [true, true, true, true]);
        assert_eq!(shown(300.0), [true, true, false, true]);
        assert_eq!(shown(200.0), [true, false, false, true]);
        // the ones that always stay are never left out, however narrow it gets
        assert_eq!(shown(60.0), [true, false, false, true]);
    }

    #[test]
    fn columns_fill_the_line_without_gaps() {
        for width in [330.0, 480.0, 700.0, 1400.0] {
            let places: Vec<(f32, f32)> = places(&COLUMNS, width, 120.0).into_iter().flatten().collect();
            assert_eq!(places[0].0, 0.0);
            assert!(places.windows(2).all(|p| p[0].1 == p[1].0), "{places:?}");
            assert!((places.last().unwrap().1 - width).abs() < 0.01, "{places:?} in {width}");
            assert!(places[0].1 >= 120.0);
        }
    }

    #[test]
    fn a_second_click_turns_the_order_around() {
        let mut sort = Sort::by(3);
        assert!(!sort.click(None));
        assert!(sort.click(Some(3)));
        assert_eq!(sort, Sort { column: 3, reversed: true });
        assert!(sort.click(Some(1)));
        assert_eq!(sort, Sort::by(1));
    }
}
