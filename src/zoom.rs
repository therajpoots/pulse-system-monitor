//! Double-click on a card: it grows out of its place into a large sheet in which everything it has
//! to say is visible at once, the way a window opens on a Mac. Esc, the red dot or a click beside
//! the sheet sends it back.
//!
//! The card's own drawing code runs inside the sheet, so it stays live and is never drawn twice.
//! While no sheet is open this module does nothing but one comparison per card.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::time::Duration;

use egui::emath::TSTransform;
use egui::epaint::ClippedShape;
use egui::layers::ShapeIdx;
use egui::{pos2, vec2, Align, Align2, Color32, Context, FontId, Id, Key, LayerId, Layout, Order, PointerButton, Pos2, Rect, Response, Sense, Shape, Ui, UiBuilder, Vec2, ViewportId};

use crate::icons::{self, Icon};
use crate::theme::*;
use crate::widgets::{fill_height, named, pill_button};

/// Seconds a sheet takes to open and to go back into its card.
const OPENING_S: f64 = 0.42;
const CLOSING_S: f64 = 0.26;
/// How long the content of an open sheet stays smaller before the sheet follows.
const SHRINK_AFTER_S: f64 = 1.5;
/// Smaller windows (the widget, the bar) have no room for a sheet.
const LEAST_WINDOW: Vec2 = vec2(560.0, 360.0);
/// Free space around the sheet, the bar with the red dot and the padding of the content.
const AROUND: f32 = 16.0;
const BAR: f32 = 30.0;
const PAD: Vec2 = vec2(18.0, 14.0);
/// Widest content: longer lines are hard to follow.
const WIDEST: f32 = 1440.0;
/// In a small window a full card is shown smaller, down to this scale, before it has to scroll.
const LEAST_SCALE: f32 = 0.7;

/// What was on the screen at one moment, to be moved and faded without drawing it again.
struct Photo {
    shapes: Vec<ClippedShape>,
    rect: Rect,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// The content is laid out unseen to find the size of the sheet; the card still looks as before.
    Measuring,
    Opening { since: f64 },
    Open,
}

/// Search for the smallest width at which the content needs no scrolling.
struct Fit {
    /// Content width in use, and the height the content had there.
    width: f32,
    height: f32,
    /// Size on the screen for each point of the content: 1, or less in a window that is too small.
    scale: f32,
    settled: bool,
    /// Nothing was high enough: the content scrolls after all.
    scrolls: bool,
    /// Widths at which it was too high, with those heights.
    tried: Vec<(f32, f32)>,
    /// Size of the place this was made for.
    place: Vec2,
    /// Since when the content has needed less than the sheet gives it.
    less_since: Option<f64>,
}

/// What the content turned out to need while it was laid out.
#[derive(Clone, Copy)]
struct Need {
    width: f32,
    height: f32,
    /// It has charts or lists that take any height.
    flexible: bool,
    /// A list had to go on further pages: a wider sheet shows more of it.
    crowded: bool,
}

impl Fit {
    fn new(card: Rect, place: Vec2) -> Self {
        Self {
            width: (card.width() * 1.5).clamp(600.0, 980.0).min(content_room(place, 1.0).x),
            height: 0.0,
            scale: 1.0,
            settled: false,
            scrolls: false,
            tried: Vec::new(),
            place,
            less_since: None,
        }
    }

    /// Largest content at the scale in use.
    fn room(&self) -> Vec2 {
        content_room(self.place, self.scale)
    }

    /// Takes what the content needed at `width` and decides what comes next.
    fn learn(&mut self, now: f64, need: Need, card: Rect) {
        if self.scrolls {
            return;
        }
        let height = need.height;
        let room = self.room();
        if self.settled && height <= room.y + 1.0 {
            // it grows at once; it shrinks only when the content stays small for a while, so a
            // list that changes with every reading does not move the sheet all the time
            if height > self.height {
                self.height = height;
            }
            if height >= self.height - 24.0 {
                self.less_since = None;
            } else if now - *self.less_since.get_or_insert(now) > SHRINK_AFTER_S {
                self.height = height;
                self.less_since = None;
            }
            return;
        }
        self.settled = false;
        // charts and lists that take any height get a wide sheet
        let fills = height > room.y - 2.0 && height <= room.y + 1.0;
        let wide = if need.crowded { room.x } else { (card.width() * 1.8).clamp(900.0, 1240.0).min(room.x) };
        if (need.flexible || need.crowded || fills) && self.width < wide - 1.0 {
            self.width = wide;
            return;
        }
        if height <= room.y + 1.0 {
            self.height = height;
            self.settled = true;
            return;
        }
        if self.scale == 1.0 {
            self.tried.push((self.width, height));
        }
        if self.width < room.x - 1.0 {
            self.width = (self.width * 1.28).min(room.x);
            return;
        }
        // even the full width is not enough: everything a little smaller
        if self.scale > LEAST_SCALE {
            let guess = if self.scale == 1.0 { (room.y / height).sqrt() } else { self.scale };
            self.scale = (guess * 0.97).max(LEAST_SCALE);
            self.width = self.room().x;
            return;
        }
        // still not enough: the narrowest of the nearly best widths, scrolling
        self.scale = 1.0;
        let room = self.room();
        let least = self.tried.iter().map(|(_, h)| *h).fold(f32::INFINITY, f32::min);
        self.width = self.tried.iter().filter(|(_, h)| *h <= least * 1.04).map(|(w, _)| *w).fold(room.x, f32::min);
        self.height = room.y;
        self.scrolls = true;
        self.settled = true;
    }
}

struct Open {
    card: Id,
    /// Where the card is in the window, and the pass in which it was drawn last.
    home: Rect,
    seen: u64,
    phase: Phase,
    photo: Photo,
    fit: Fit,
    /// Asked to go back (Esc, red dot, click beside the sheet).
    leave: bool,
}

struct Leaving {
    card: Id,
    photo: Photo,
    /// Where the sheet was on the screen (it may still have been on its way), and where it goes.
    from: Rect,
    home: Rect,
    since: f64,
}

/// What one window shows.
#[derive(Default)]
struct Stage {
    /// This window calls `finish`, so sheets work in it.
    served: bool,
    /// Above this line (the title bar) the window stays usable while a sheet is open.
    free_above: f32,
    open: Option<Open>,
    leaving: Option<Leaving>,
    /// Pass in which Esc closed a sheet: the key is used up for the rest of it.
    escaped_in: Option<u64>,
    /// A text field had the keys at the end of the last frame: Esc only leaves the field.
    typing: bool,
    /// A page above the page (`Above`), whose cards can be opened too.
    above: Option<LayerId>,
}

thread_local! {
    static STAGES: RefCell<HashMap<ViewportId, Stage>> = RefCell::new(HashMap::new());
    static IN_SHEET: Cell<bool> = const { Cell::new(false) };
    /// The card that is being drawn can be opened: its lists may show their sign.
    static OFFERED: Cell<bool> = const { Cell::new(false) };
    /// The sign of a list in this card was clicked.
    static ASKED: Cell<bool> = const { Cell::new(false) };
    /// A row that is a button itself was double-clicked and leaves that to its card.
    static PASSED_ON: Cell<bool> = const { Cell::new(false) };
    /// A list in the sheet did not fit on one page.
    static CROWDED: Cell<bool> = const { Cell::new(false) };
}

/// Hands `add` on as a plain reference. What is behind `run` then exists once in the program, and so
/// does the drawing code of every card, although a card can be drawn in two places.
pub fn by_reference<R>(add: impl FnOnce(&mut Ui) -> R, run: impl FnOnce(&mut dyn FnMut(&mut Ui))) -> R {
    let mut add = Some(add);
    let mut result = None;
    run(&mut |ui| {
        if let Some(add) = add.take() {
            result = Some(add(ui));
        }
    });
    result.expect("content is always drawn")
}

/// Is the code that runs now drawing the content of a sheet?
pub fn in_sheet() -> bool {
    IN_SHEET.get()
}

/// Where the mouse is, in the coordinates of this `ui`; `None` when something else lies above it.
/// (egui gives the place on the screen, which is another one inside a sheet that is shown smaller.)
pub fn pointer(ui: &Ui) -> Option<Pos2> {
    let at = ui.input(|i| i.pointer.hover_pos())?;
    let layer = ui.layer_id();
    if ui.ctx().layer_id_at(at) != Some(layer) {
        return None;
    }
    Some(ui.ctx().layer_transform_from_global(layer).map_or(at, |into| into * at))
}

/// For rows that react to a click: a double click on them opens the card they are in.
pub fn pass(row: &Response) {
    if row.double_clicked() {
        PASSED_ON.set(true);
    }
}

/// Called before a card's content is drawn; `offer` ends it.
pub fn begin_card(ui: &Ui) {
    let ctx = ui.ctx();
    let size = ctx.screen_rect().size();
    let layer = ui.layer_id();
    let possible = !in_sheet()
        && size.x >= LEAST_WINDOW.x
        && size.y >= LEAST_WINDOW.y
        && STAGES.with_borrow(|stages| stages.get(&ctx.viewport_id()).is_some_and(|s| s.served && (layer.order == Order::Background || s.above == Some(layer))));
    OFFERED.set(possible);
    ASKED.set(false);
    PASSED_ON.set(false);
}

/// Is this card's content in the sheet now?
pub fn is_open(ctx: &Context, card: Id) -> bool {
    STAGES.with_borrow(|stages| stages.get(&ctx.viewport_id()).and_then(|s| s.open.as_ref()).is_some_and(|o| o.card == card))
}

/// While a sheet flies back into this card: how visible the card's own content is.
pub fn returning(ctx: &Context, card: Id) -> Option<f32> {
    STAGES.with_borrow(|stages| {
        let leaving = stages.get(&ctx.viewport_id())?.leaving.as_ref()?;
        let done = ((ctx.input(|i| i.time) - leaving.since) / CLOSING_S) as f32;
        (leaving.card == card).then(|| smooth((done - 0.6) / 0.4))
    })
}

/// The part of the window above `y` stays free: its buttons work while a sheet is open.
pub fn keep_free(ctx: &Context, y: f32) {
    STAGES.with_borrow_mut(|stages| stages.entry(ctx.viewport_id()).or_default().free_above = y);
}

/// Called after a card was drawn into `rect`, of which the part inside `visible` is on the screen.
/// `first` is the first shape of its content, `cut` tells that the content goes on below the edge.
pub fn offer(ui: &Ui, card: Id, rect: Rect, visible: Rect, first: ShapeIdx, cut: bool) {
    let visible = rect.intersect(visible).intersect(ui.clip_rect());
    if cut && visible.bottom() > rect.bottom() - 2.0 {
        cut_here(ui, card, rect.shrink(1.0), 9);
    }
    if !OFFERED.replace(false) {
        return;
    }
    let ctx = ui.ctx();
    let by_sign = ASKED.replace(false);
    let by_mouse = ctx.input(|i| i.pointer.button_double_clicked(PointerButton::Primary))
        && ui.rect_contains_pointer(visible)
        && (PASSED_ON.get() || ctx.viewport(|v| v.hits.click.as_ref().is_none_or(|w| !w.sense.is_focusable())));
    if !by_sign && !by_mouse && !debug_turn(ctx) {
        return;
    }
    if STAGES.with_borrow(|stages| stages.get(&ctx.viewport_id()).is_some_and(|s| s.open.is_none())) {
        open(ui, card, rect, first);
    }
}

fn open(ui: &Ui, card: Id, rect: Rect, first: ShapeIdx) {
    let ctx = ui.ctx();
    let photo = Photo {
        shapes: photograph(ctx, ui.layer_id(), first.0),
        rect,
    };
    STAGES.with_borrow_mut(|stages| {
        let stage = stages.entry(ctx.viewport_id()).or_default();
        let place = sheet_room(ctx, stage.free_above).size();
        stage.leaving = None;
        stage.open = Some(Open {
            card,
            home: rect,
            seen: ctx.cumulative_pass_nr(),
            phase: Phase::Measuring,
            photo,
            fit: Fit::new(rect, place),
            leave: false,
        });
    });
    ctx.request_repaint();
}

/// The shapes of a layer from the given one on.
fn photograph(ctx: &Context, layer: LayerId, first: usize) -> Vec<ClippedShape> {
    let mut shapes = Vec::new();
    let mut index = 0;
    ctx.layer_painter(layer).for_each_shape(|clipped| {
        if index >= first && !matches!(clipped.shape, Shape::Noop) && clipped.clip_rect.is_positive() {
            shapes.push(clipped.clone());
        }
        index += 1;
    });
    shapes
}

/// Where a sheet may be.
fn sheet_room(ctx: &Context, free_above: f32) -> Rect {
    let screen = ctx.screen_rect();
    Rect::from_min_max(pos2(screen.left() + AROUND, screen.top().max(free_above) + AROUND * 0.5), screen.max - Vec2::splat(AROUND))
}

/// Largest content of a sheet in a place of that size, when it is shown at `scale`.
fn content_room(place: Vec2, scale: f32) -> Vec2 {
    let place = place / scale;
    vec2((place.x - 2.0 * PAD.x).min(WIDEST / scale), place.y - BAR - PAD.y).max(vec2(200.0, 100.0))
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A spring that goes one percent too far before it rests: 0 at the start, 1 at the end.
pub(crate) fn spring(t: f64) -> f32 {
    let (fall, swing) = (14.7, 10.27);
    (1.0 - (-fall * t).exp() * ((swing * t).cos() + fall / swing * (swing * t).sin())) as f32
}

fn between(from: Rect, to: Rect, t: f32) -> Rect {
    Rect::from_min_max(from.min + (to.min - from.min) * t, from.max + (to.max - from.max) * t)
}

/// Background of a sheet that covers `rect`; `scale` is how much smaller it is shown.
fn paper(rect: Rect, scale: f32) -> Shape {
    let p = palette();
    let edge = 1.0 / scale.max(0.05);
    egui::Frame::new()
        .fill(p.card)
        .stroke(stroke(edge, p.card_border))
        .corner_radius((12.0 * edge).min(120.0))
        .shadow(egui::epaint::Shadow {
            offset: [0, 10],
            blur: 40,
            spread: 2,
            color: Color32::from_black_alpha(if dark() { 130 } else { 60 }),
        })
        .paint(rect.shrink(edge))
}

fn shade(progress: f32) -> Color32 {
    let full = if dark() { 150.0 } else { 80.0 };
    Color32::from_black_alpha((full * progress.clamp(0.0, 1.0)) as u8)
}

impl Photo {
    /// Draws the picture with its width scaled to that of `to`, cut at the edges of `to`.
    fn show(&self, painter: &egui::Painter, to: Rect, opacity: f32) {
        if opacity <= 0.0 {
            return;
        }
        let scaling = to.width() / self.rect.width().max(1.0);
        let moved = TSTransform::new(to.min.to_vec2() - self.rect.min.to_vec2() * scaling, scaling);
        let mut painter = painter.clone();
        painter.set_opacity(opacity);
        for clipped in &self.shapes {
            let mut shape = clipped.shape.clone();
            shape.transform(moved);
            painter.with_clip_rect((moved * clipped.clip_rect).intersect(to)).add(shape);
        }
    }
}

/// Runs the content of the open card in its sheet. `home` is the card's place in the window.
pub fn show(ctx: &Context, card: Id, home: Rect, add: &mut dyn FnMut(&mut Ui)) {
    let viewport = ctx.viewport_id();
    // the state is taken out while the content runs, so that nothing is borrowed meanwhile
    let (taken, free_above) = STAGES.with_borrow_mut(|stages| {
        let stage = stages.entry(viewport).or_default();
        (stage.open.take(), stage.free_above)
    });
    let now = ctx.input(|i| i.time);
    let place = sheet_room(ctx, free_above);
    let mut open = taken.unwrap_or_else(|| Open {
        card,
        home,
        seen: 0,
        phase: Phase::Open,
        photo: Photo { shapes: Vec::new(), rect: home },
        fit: Fit::new(home, place.size()),
        leave: false,
    });
    open.home = home;
    open.seen = ctx.cumulative_pass_nr();
    if (open.fit.place - place.size()).length() > 0.5 {
        // the window changed its size: look for the best width again, in full view
        let height = open.fit.height;
        open.fit = Fit::new(home, place.size());
        open.fit.height = height.min(open.fit.room().y);
    }
    let room = open.fit.room();

    let soft = if open.phase == Phase::Open && animations() { 0.16 } else { 0.0 };
    let followed = ctx.animate_value_with_time(Id::new("zoom_height").with(viewport), open.fit.height, soft);
    let height = if soft > 0.0 { followed } else { open.fit.height };
    let size = vec2(open.fit.width + 2.0 * PAD.x, BAR + height.max(24.0) + PAD.y);
    // where the sheet stands in the window, and the space in which its layer is laid out
    let on_screen = size * open.fit.scale;
    let middle = place.center();
    let stands = Rect::from_min_size(pos2((middle.x - on_screen.x / 2.0).round(), (middle.y - on_screen.y / 2.0).round().max(place.top())), on_screen);
    let sheet = Rect::from_min_size(stands.min, size);
    let progress = match open.phase {
        Phase::Measuring => 0.0,
        Phase::Opening { since } => spring(now - since),
        Phase::Open => 1.0,
    };

    // everything behind the sheet: darker, and a click there closes it
    let behind = Rect::from_min_max(pos2(ctx.screen_rect().left(), free_above.max(ctx.screen_rect().top())), ctx.screen_rect().max);
    let shade_id = Id::new("zoom_shade").with(viewport);
    let beside = egui::Area::new(shade_id)
        .order(Order::Middle)
        .fixed_pos(behind.min)
        .constrain(false)
        .fade_in(false)
        .sense(Sense::click_and_drag())
        .show(ctx, |ui| {
            ui.set_min_size(behind.size());
            ui.painter().rect_filled(behind, 0.0, shade(progress));
        })
        .response;
    ctx.memory_mut(|m| m.set_modal_layer(LayerId::new(Order::Middle, shade_id)));
    if beside.clicked() && open.phase != Phase::Measuring {
        open.leave = true;
    }

    // the sheet is always laid out at its final size; the movement only transforms its layer
    let sheet_id = Id::new("zoom_sheet").with(viewport);
    let layer = LayerId::new(Order::Foreground, sheet_id);
    let now_at = if open.phase == Phase::Open { stands } else { between(home, stands, progress) };
    let scale = if open.phase == Phase::Open { open.fit.scale } else { now_at.width() / sheet.width() };
    let transform = if open.phase == Phase::Measuring || scale == 1.0 {
        TSTransform::IDENTITY
    } else {
        TSTransform::new(now_at.min.to_vec2() - sheet.min.to_vec2() * scale, scale)
    };
    ctx.set_transform_layer(layer, transform);
    let shown = match open.phase {
        Phase::Opening { .. } => Rect::from_min_size(sheet.min, vec2(sheet.width(), now_at.height() / scale)),
        _ => sheet,
    };
    let scrolls = open.fit.scrolls;
    let mut closed_by_dot = false;
    let mut first_shape = 0;
    let mut measured = None;
    egui::Area::new(sheet_id).order(Order::Foreground).fixed_pos(sheet.min).constrain(false).fade_in(false).show(ctx, |ui| {
        if open.phase == Phase::Measuring {
            ui.set_opacity(0.0);
        }
        // a sheet that is shown smaller is laid out larger than the window
        ui.set_clip_rect(sheet.expand(80.0));
        ui.painter().add(paper(shown, scale));
        first_shape = ui.painter().add(dot_grid_shape(ui.painter(), shown)).0 + 1;
        // like the card's own content before the movement began
        ui.multiply_opacity(smooth((progress - 0.04) / 0.5));
        closed_by_dot = title_bar(ui, sheet);
        let inner = Rect::from_min_size(sheet.min + vec2(PAD.x, BAR), vec2(open.fit.width, room.y));
        let mut content = ui.new_child(UiBuilder::new().id_salt(card).max_rect(inner).layout(Layout::top_down(Align::Min)));
        content.set_clip_rect(Rect::from_min_max(inner.min - vec2(4.0, 0.0), pos2(inner.right() + 4.0, shown.bottom() - 4.0)));
        content.set_min_width(inner.width());
        content.spacing_mut().item_spacing.y = 4.0;
        ctx.data_mut(|d| d.remove_temp::<f32>(Id::new("flow_flex_hint")));
        CROWDED.set(false);
        let before = IN_SHEET.replace(true);
        if scrolls {
            content.spacing_mut().scroll = egui::style::ScrollStyle::floating();
            egui::ScrollArea::vertical().id_salt("zoom_scroll").auto_shrink([false, false]).max_height(room.y).show(&mut content, |ui| {
                ui.set_min_width(inner.width());
                add(ui);
            });
        } else {
            add(&mut content);
        }
        IN_SHEET.set(before);
        let flexible = ctx.data_mut(|d| d.remove_temp::<f32>(Id::new("flow_flex_hint"))).is_some();
        // the very first pass of a new area only finds out sizes: what it says is not reliable
        if !ui.is_sizing_pass() {
            let size = content.min_rect().size();
            measured = Some(Need { width: size.x, height: size.y, flexible, crowded: CROWDED.get() });
        }
        ui.allocate_rect(sheet, Sense::hover());
    });
    if closed_by_dot || (open.phase == Phase::Open && debug_card() == Some(ALL_CARDS)) {
        open.leave = true;
    }
    if let Some(need) = measured {
        let before = (open.fit.width, open.fit.height, open.fit.settled);
        open.fit.learn(now, need, home);
        if (open.fit.width, open.fit.height, open.fit.settled) != before {
            ctx.request_repaint();
        }
        if open.fit.settled && open.phase == Phase::Measuring {
            if animations() {
                open.phase = Phase::Opening { since: now };
            } else {
                open.phase = Phase::Open;
                open.photo.shapes = Vec::new();
            }
            debug_said(&open.fit, home, need);
        }
    }

    // the card as it was, on top of the sheet that grows out of it
    let picture = LayerId::new(Order::Tooltip, Id::new("zoom_photo").with(viewport));
    match open.phase {
        Phase::Open => {}
        _ => {
            let faded = if progress > 0.0 { 1.0 - smooth(progress / 0.5) } else { 1.0 };
            open.photo.show(&ctx.layer_painter(picture), now_at, faded);
            if let Phase::Opening { since } = open.phase {
                if now - since >= OPENING_S {
                    open.phase = Phase::Open;
                    open.photo.shapes = Vec::new();
                }
            }
            ctx.request_repaint();
        }
    }

    STAGES.with_borrow_mut(|stages| {
        let stage = stages.entry(viewport).or_default();
        if !open.leave {
            stage.open = Some(open);
            return;
        }
        ctx.set_transform_layer(layer, TSTransform::IDENTITY);
        if animations() && open.phase != Phase::Measuring {
            stage.leaving = Some(Leaving {
                card,
                photo: Photo {
                    shapes: photograph(ctx, layer, first_shape),
                    rect: sheet,
                },
                from: now_at,
                home,
                since: now,
            });
        }
        ctx.request_repaint();
    });
}

/// The bar on top of a sheet: the red dot of a Mac window and how else to close it.
fn title_bar(ui: &mut Ui, sheet: Rect) -> bool {
    let middle = pos2(sheet.left() + PAD.x + 5.0, sheet.top() + BAR / 2.0);
    ui.painter().text(pos2(sheet.right() - PAD.x, middle.y), Align2::RIGHT_CENTER, "Esc closes", FontId::proportional(10.0), DIM());
    close_dot(ui, middle, ui.id().with("close"))
}

/// The red dot that closes a sheet; true when it was clicked.
pub(crate) fn close_dot(ui: &Ui, middle: Pos2, id: Id) -> bool {
    let dot = named(ui.interact(Rect::from_center_size(middle, Vec2::splat(22.0)), id, Sense::click()), "Close");
    let painter = ui.painter();
    painter.circle_filled(middle, 6.0, Color32::from_rgb(255, 95, 87));
    painter.circle_stroke(middle, 6.0, stroke(0.8, Color32::from_rgb(214, 72, 64)));
    if dot.hovered() {
        let ink = stroke(1.3, Color32::from_rgb(110, 20, 14));
        painter.line_segment([middle - Vec2::splat(2.3), middle + Vec2::splat(2.3)], ink);
        painter.line_segment([middle + vec2(-2.3, 2.3), middle + vec2(2.3, -2.3)], ink);
    }
    dot.clicked()
}

/// The lower edge of a card or list with more content than it can show: the last lines fade out
/// behind a small sign that opens the card.
fn cut_here(ui: &Ui, id: Id, area: Rect, corner: u8) {
    if !OFFERED.get() || area.height() < 48.0 || area.width() < 60.0 {
        return;
    }
    let painter = ui.painter();
    let fill = palette().card;
    let clear = fill.gamma_multiply(0.0);
    let (top, solid_from) = (area.bottom() - 28.0, area.bottom() - 9.0);
    let mut fade = egui::Mesh::default();
    for (y, color) in [(top, clear), (solid_from, fill)] {
        fade.colored_vertex(pos2(area.left(), y), color);
        fade.colored_vertex(pos2(area.right(), y), color);
    }
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(2, 1, 3);
    painter.add(fade);
    let corners = egui::CornerRadius { nw: 0, ne: 0, sw: corner, se: corner };
    painter.rect_filled(Rect::from_min_max(pos2(area.left(), solid_from), area.max), corners, fill);

    let sign = Rect::from_center_size(pos2(area.center().x, area.bottom() - 9.0), vec2(36.0, 14.0));
    let response = named(ui.interact(sign.expand(3.0), id.with("show_everything"), Sense::click()), "Show everything");
    let near = response.hovered();
    painter.rect_filled(sign, 7.0, if near { accent().gamma_multiply(0.35) } else { faint(16) });
    icons::draw(painter, Rect::from_center_size(sign.center(), Vec2::splat(9.0)), Icon::Expand, if near { TEXT() } else { MUTED() });
    if response.clicked() {
        ASKED.set(true);
    }
    response.on_hover_text("There is more here. Click, or double-click the card, to see everything at once.");
}

/// A whole page above the one that is shown, such as the network details. The red dot, Esc and a click
/// beside it close it; its cards open like the ones of the page below.
#[derive(Default)]
pub struct Above {
    since: Option<f64>,
}

impl Above {
    const RISING_S: f64 = 0.18;
    /// The second click of a double click lands beside what the first one opened.
    const SETTLE_S: f64 = 0.45;
    const MOST: Vec2 = vec2(1480.0, 1040.0);

    pub fn open(&mut self, ctx: &Context) {
        if self.since.is_none() {
            self.since = Some(ctx.input(|i| i.time));
        }
        // a card that lies open would cover it
        let viewport = ctx.viewport_id();
        STAGES.with_borrow_mut(|stages| {
            let stage = stages.entry(viewport).or_default();
            if stage.open.take().is_some() {
                ctx.set_transform_layer(LayerId::new(Order::Foreground, Id::new("zoom_sheet").with(viewport)), TSTransform::IDENTITY);
            }
        });
        ctx.request_repaint();
    }

    pub fn close(&mut self) {
        self.since = None;
    }

    /// Draws it while it is open, over everything below the title bar.
    pub fn show(&mut self, ctx: &Context, name: &str, add: impl FnOnce(&mut Ui)) {
        let Some(since) = self.since else { return };
        let (viewport, now) = (ctx.viewport_id(), ctx.input(|i| i.time));
        let layer = LayerId::new(Order::Middle, Id::new(name).with(viewport));
        let (free_above, typing) = STAGES.with_borrow_mut(|stages| {
            let stage = stages.entry(viewport).or_default();
            stage.above = Some(layer);
            (stage.free_above, stage.typing)
        });
        ctx.memory_mut(|m| m.set_modal_layer(layer));

        let rising = if animations() { smooth(((now - since) / Self::RISING_S) as f32) } else { 1.0 };
        if rising < 1.0 {
            ctx.request_repaint();
        }
        let screen = ctx.screen_rect();
        let behind = Rect::from_min_max(pos2(screen.left(), screen.top().max(free_above)), screen.max);
        // a small window has no room to spare around it
        let around = if behind.width() < 760.0 || behind.height() < 520.0 { 6.0 } else { AROUND };
        let room = behind.shrink(around);
        let size = room.size().min(Self::MOST).round();
        let sheet = Rect::from_min_size((room.center() - size / 2.0).round() + vec2(0.0, (14.0 * (1.0 - rising)).round()), size);
        let inner = Rect::from_min_max(sheet.min + vec2(14.0, BAR), sheet.max - vec2(14.0, 12.0));
        let area = egui::Area::new(layer.id).order(Order::Middle).fixed_pos(behind.min).constrain(false).fade_in(false).sense(Sense::click()).show(ctx, |ui| {
            ui.painter().rect_filled(behind, 0.0, shade(rising));
            ui.multiply_opacity(rising);
            let shadow = egui::epaint::Shadow { offset: [0, 10], blur: 40, spread: 2, color: Color32::from_black_alpha(if dark() { 130 } else { 60 }) };
            ui.painter().add(egui::Frame::new().fill(BG()).stroke(stroke(1.0, CARD_BORDER())).corner_radius(12.0).shadow(shadow).paint(sheet));
            // clicks between its parts belong to it; only one beside it closes it
            ui.interact(sheet, layer.id.with("paper"), Sense::click_and_drag());
            let closed = title_bar(ui, sheet);
            let mut content = ui.new_child(UiBuilder::new().id_salt("content").max_rect(inner).layout(Layout::top_down(Align::Min)));
            content.set_clip_rect(Rect::from_min_max(inner.min - vec2(6.0, 2.0), inner.max + vec2(6.0, 4.0)).intersect(ui.clip_rect()));
            add(&mut content);
            ui.allocate_rect(behind, Sense::hover());
            closed
        });
        // a question, a menu or an open card above it gets the key first
        let alone = ctx.memory(|m| !m.any_popup_open() && m.top_modal_layer() == Some(layer)) && !ctx.is_context_menu_open() && !typing;
        let escaped = alone && ctx.input(|i| i.key_pressed(Key::Escape));
        let beside = area.response.clicked() && now - since > Self::SETTLE_S;
        if area.inner || escaped || beside {
            self.close();
            ctx.request_repaint();
        }
    }
}

/// Esc: closes the open sheet. True when the key is used up, also by a text field, a menu or a
/// question on the screen.
pub fn escape(ctx: &Context) -> bool {
    if !ctx.input(|i| i.key_pressed(Key::Escape)) {
        return false;
    }
    let viewport = ctx.viewport_id();
    let shade_layer = LayerId::new(Order::Middle, Id::new("zoom_shade").with(viewport));
    let other = ctx.memory(|m| m.any_popup_open() || m.top_modal_layer().is_some_and(|l| l != shade_layer)) || ctx.is_context_menu_open();
    let pass = ctx.cumulative_pass_nr();
    STAGES.with_borrow_mut(|stages| {
        let Some(stage) = stages.get_mut(&viewport) else { return other };
        if other || stage.typing {
            return true;
        }
        if let Some(open) = stage.open.as_mut() {
            open.leave = true;
            stage.escaped_in = Some(pass);
            return true;
        }
        stage.leaving.is_some() || stage.escaped_in == Some(pass)
    })
}

/// Once per frame, after everything else in the window was drawn.
pub fn finish(ctx: &Context) {
    let viewport = ctx.viewport_id();
    let now = ctx.input(|i| i.time);
    STAGES.with_borrow_mut(|stages| {
        let stage = stages.entry(viewport).or_default();
        stage.served = true;
        stage.typing = ctx.memory(|m| m.focused().is_some());
        if stage.open.as_ref().is_some_and(|o| o.seen != ctx.cumulative_pass_nr()) {
            // its card is gone (another tab, another layout)
            stage.open = None;
            ctx.set_transform_layer(LayerId::new(Order::Foreground, Id::new("zoom_sheet").with(viewport)), TSTransform::IDENTITY);
            ctx.request_repaint();
        }
        let Some(leaving) = &stage.leaving else { return };
        let done = ((now - leaving.since) / CLOSING_S) as f32;
        if done >= 1.0 {
            stage.leaving = None;
            ctx.request_repaint();
            return;
        }
        // slow at both ends, fast in between
        let t = smooth(done);
        let at = between(leaving.from, leaving.home, t);
        let screen = ctx.screen_rect();
        let behind = Rect::from_min_max(pos2(screen.left(), stage.free_above.max(screen.top())), screen.max);
        ctx.layer_painter(LayerId::new(Order::Middle, Id::new("zoom_leaving").with(viewport))).rect_filled(behind, 0.0, shade(1.0 - t));
        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("zoom_leaving").with(viewport)));
        let faded = 1.0 - smooth((done - 0.55) / 0.45);
        let mut frame = painter.clone();
        frame.set_opacity(faded);
        frame.add(paper(at, 1.0));
        leaving.photo.show(&painter, at, faded);
        ctx.request_repaint();
    });
}

// ---- lists ------------------------------------------------------------------

/// A list that scrolls inside its card and lies open in the sheet.
pub fn scroll<R>(ui: &mut Ui, salt: impl Hash, height: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    by_reference(add, |add| scroll_or_scope(ui, Id::new(salt), height, add))
}

fn scroll_or_scope(ui: &mut Ui, salt: Id, height: f32, add: &mut dyn FnMut(&mut Ui)) {
    if in_sheet() {
        ui.scope(add);
        return;
    }
    let out = egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).max_height(height).min_scrolled_height(0.0).show(ui, add);
    more_below(ui, &out);
}

/// Height for a list that takes what its card has left; `natural` where the card has no fixed one.
pub fn list_height(ui: &Ui, natural: f32, most: f32) -> f32 {
    if in_sheet() {
        ui.available_height()
    } else {
        fill_height(ui, natural, most)
    }
}

/// For rows whose click leads to another place: true for a click that is not the first half of a
/// double click. The double click opens the card.
pub fn single_click(row: &Response) -> bool {
    if !OFFERED.get() {
        return row.clicked();
    }
    pass(row);
    let ctx = &row.ctx;
    let key = Id::new("zoom_single_click").with(ctx.viewport_id());
    let now = ctx.input(|i| i.time);
    let wait = ctx.options(|o| o.input_options.max_double_click_delay) + 0.02;
    if row.double_clicked() {
        ctx.data_mut(|d| d.remove::<(Id, f64)>(key));
        return false;
    }
    if row.clicked_by(PointerButton::Primary) {
        ctx.data_mut(|d| d.insert_temp(key, (row.id, now)));
        ctx.request_repaint_after(Duration::from_secs_f64(wait));
        return false;
    }
    let since = ctx.data(|d| d.get_temp::<(Id, f64)>(key)).filter(|(id, _)| *id == row.id).map(|(_, since)| since);
    match since {
        Some(since) if now - since >= wait => {
            ctx.data_mut(|d| d.remove::<(Id, f64)>(key));
            // a row that was gone in the meantime must not act long after its click
            now - since < wait + 1.0
        }
        Some(since) => {
            ctx.request_repaint_after(Duration::from_secs_f64(wait - (now - since)));
            false
        }
        // Enter or the space bar
        None => row.clicked(),
    }
}

/// Shows the sign when a list goes on below its lower edge.
pub fn more_below<R>(ui: &Ui, out: &egui::scroll_area::ScrollAreaOutput<R>) {
    let hidden = out.content_size.y - out.state.offset.y - out.inner_rect.height();
    if hidden > 4.0 {
        cut_here(ui, out.id, out.inner_rect, 0);
    }
}

/// Equal rows, drawn only as far as they are visible. In a card they scroll; in the sheet they lie
/// in columns of at least `column` points, and what does not fit is on further pages.
pub fn rows(ui: &mut Ui, salt: impl Hash, row: f32, total: usize, height: f32, column: f32, mut add: impl FnMut(&mut Ui, Range<usize>)) {
    rows_or_columns(ui, Id::new(salt), row, total, height, column, &mut add);
}

fn rows_or_columns(ui: &mut Ui, salt: Id, row: f32, total: usize, height: f32, column: f32, add: &mut dyn FnMut(&mut Ui, Range<usize>)) {
    if in_sheet() {
        spread(ui, salt, row, total, column, 0.0, height).show(ui, &mut |_| {}, add);
        return;
    }
    let list = egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).max_height(height).min_scrolled_height(0.0);
    let out = list.show_rows(ui, row, total, |ui, range| add(ui, range));
    more_below(ui, &out);
}

/// Between the columns of a list, and the line of buttons below one with several pages.
const BETWEEN: f32 = 16.0;
const PAGES: f32 = 32.0;

/// How a long list lies in the sheet.
pub struct Spread {
    columns: usize,
    /// Width of one column.
    pub width: f32,
    row: f32,
    head: f32,
    total: usize,
    per_column: usize,
    page: usize,
    pages: usize,
    page_id: Id,
}

/// Lays `total` rows into columns of at least `column` points, each below a heading of the height
/// `head`, all of it no higher than `height`.
pub fn spread(ui: &Ui, salt: impl Hash, row: f32, total: usize, column: f32, head: f32, height: f32) -> Spread {
    let gap = ui.spacing().item_spacing.y;
    let width = ui.available_width();
    let space = height.min(ui.available_height()).min(2000.0) - head;
    let most = (((width + BETWEEN) / (column + BETWEEN)).floor() as usize).max(1);
    let fits = |space: f32| (((space + gap) / (row + gap)).floor() as usize).max(1);
    let mut per_column = fits(space);
    let columns = total.div_ceil(per_column).clamp(1, most);
    if total > columns * per_column {
        per_column = fits(space - PAGES - gap);
        CROWDED.set(true);
    } else if columns > 1 {
        // a short list fills its columns evenly
        per_column = total.div_ceil(columns);
    }
    let pages = total.div_ceil(columns * per_column).max(1);
    let page_id = ui.id().with(egui::Id::new(salt)).with("page");
    let page = ui.data(|d| d.get_temp(page_id)).unwrap_or(0usize).min(pages - 1);
    Spread {
        columns,
        width: ((width - BETWEEN * (columns as f32 - 1.0)) / columns as f32).floor(),
        row,
        head,
        total,
        per_column,
        page,
        pages,
        page_id,
    }
}

impl Spread {
    /// Turns to the page with this row.
    pub fn turn_to(&mut self, row: usize) {
        self.page = (row / (self.columns * self.per_column)).min(self.pages - 1);
    }

    /// Draws the page that is open: `head` above and `add` in every column. Returns its place.
    pub fn show(mut self, ui: &mut Ui, head: &mut dyn FnMut(&mut Ui), add: &mut dyn FnMut(&mut Ui, Range<usize>)) -> Rect {
        let gap = ui.spacing().item_spacing.y;
        let on_page = self.columns * self.per_column;
        let first = self.page * on_page;
        let left = self.total.saturating_sub(first);
        // all pages are as high as the full ones, so their buttons stay where they are
        let lines = if self.pages > 1 { self.per_column } else { self.per_column.min(left) };
        let height = self.head + (lines as f32 * (self.row + gap) - gap).max(0.0);
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        for c in 0..self.columns {
            let from = first + c * self.per_column;
            if from >= self.total {
                break;
            }
            let place = Rect::from_min_size(area.min + vec2(c as f32 * (self.width + BETWEEN), 0.0), vec2(self.width, area.height()));
            let mut child = ui.new_child(UiBuilder::new().id_salt((self.page_id, c)).max_rect(place).layout(Layout::top_down(Align::Min)));
            child.set_min_width(self.width);
            if self.head > 0.0 {
                head(&mut child);
                child.advance_cursor_after_rect(Rect::from_min_size(place.min, vec2(self.width, self.head - gap)));
            }
            add(&mut child, from..(from + self.per_column).min(self.total));
        }
        if self.pages > 1 {
            self.buttons(ui, area, first, on_page);
        }
        ui.data_mut(|d| d.insert_temp(self.page_id, self.page));
        area
    }

    /// The line that turns the pages; the wheel over the list does it, too.
    fn buttons(&mut self, ui: &mut Ui, area: Rect, first: usize, on_page: usize) {
        let wheel = |event: &egui::Event| match event {
            egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => -delta.y.signum() as i32,
            _ => 0,
        };
        let turned: i32 = if ui.rect_contains_pointer(area) { ui.input(|i| i.events.iter().map(wheel).sum()) } else { 0 };
        self.page = (self.page as i32 + turned.signum()).clamp(0, self.pages as i32 - 1) as usize;
        ui.horizontal(|ui| {
            ui.set_height(PAGES - 2.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            // with many pages: the first, the last and those around the open one
            let near = |page: usize| self.pages <= 12 || page == 0 || page + 1 == self.pages || page.abs_diff(self.page) <= if self.page < 5 || self.page + 5 >= self.pages { 5 } else { 3 };
            let shown: Vec<usize> = (0..self.pages).filter(|page| near(*page)).collect();
            let mut before = None;
            for page in shown {
                if before.is_some_and(|b| b + 1 < page) {
                    ui.label(egui::RichText::new("…").size(11.0).color(DIM()));
                }
                before = Some(page);
                if pill_button(ui, None, &(page + 1).to_string(), page == self.page, accent()).clicked() {
                    self.page = page;
                }
            }
            let last = (first + on_page).min(self.total);
            ui.label(egui::RichText::new(format!("{} to {last} of {}", first + 1, self.total)).size(10.5).color(MUTED()));
        });
    }
}

// ---- for tests --------------------------------------------------------------

thread_local! {
    /// Pass, cards counted in it, and whether the wanted one was opened.
    static DEBUG_TURN: Cell<(u64, usize, bool)> = const { Cell::new((0, 0, false)) };
}

/// `PULSE_ZOOM_CARD=n` opens the n-th card of the window (from 0) by itself, for pictures;
/// `PULSE_ZOOM_CARD=all` opens and closes one after the other and says how each fitted.
fn debug_card() -> Option<usize> {
    static WANTED: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *WANTED.get_or_init(|| {
        let wanted = std::env::var("PULSE_ZOOM_CARD").ok()?;
        if wanted == "all" { Some(ALL_CARDS) } else { wanted.parse().ok() }
    })
}

const ALL_CARDS: usize = usize::MAX;

thread_local! {
    /// The next card when all of them are opened in turn.
    static DEBUG_NEXT: Cell<usize> = const { Cell::new(0) };
}

/// Asked for every card of a pass in turn: true once, for the wanted one, when the page has settled.
fn debug_turn(ctx: &Context) -> bool {
    let Some(wanted) = debug_card() else { return false };
    let (pass, mut card, done) = DEBUG_TURN.get();
    let now = ctx.cumulative_pass_nr();
    if pass != now {
        card = 0;
    }
    if wanted == ALL_CARDS {
        let free = STAGES.with_borrow(|stages| stages.get(&ctx.viewport_id()).is_some_and(|s| s.open.is_none() && s.leaving.is_none()));
        let hit = free && card == DEBUG_NEXT.get() && ctx.input(|i| i.time) > 2.5;
        DEBUG_TURN.set((now, card + 1, false));
        if hit {
            DEBUG_NEXT.set(card + 1);
        }
        return hit;
    }
    let hit = !done && card == wanted && ctx.input(|i| i.time) > 2.5;
    DEBUG_TURN.set((now, card + 1, done || hit));
    hit
}

fn debug_said(fit: &Fit, card: Rect, need: Need) {
    if debug_card().is_none() && std::env::var_os("PULSE_FLOW_DEBUG").is_none() {
        return;
    }
    eprintln!(
        "zoom card {} at {:.0},{:.0} {:.0} x {:.0} -> {:.0} x {:.0} in {:.0} x {:.0}{}{}{}{}{} tried={:?}",
        if debug_card() == Some(ALL_CARDS) { DEBUG_NEXT.get() as i64 - 1 } else { debug_card().map(|n| n as i64).unwrap_or(-1) },
        card.left(),
        card.top(),
        card.width(),
        card.height(),
        fit.width,
        fit.height,
        fit.room().x,
        fit.room().y,
        if fit.scale < 1.0 { format!(" scale {:.2}", fit.scale) } else { String::new() },
        if need.flexible { " flexible" } else { "" },
        if need.crowded { " crowded" } else { "" },
        if need.width > fit.width + 1.5 { " WIDER" } else { "" },
        if fit.scrolls { " SCROLLS" } else { "" },
        fit.tried
    );
}
