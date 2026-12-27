//! Colours and patterns over the whole screen, to find what a normal picture hides. A click marks a spot; the
//! marks stay for the report.

use egui::{pos2, vec2, Align2, Color32, Context, FontId, Id, Key, LayerId, Order, Painter, Pos2, Rect, Shape, ViewportBuilder, ViewportClass, ViewportId};

use crate::sources::win;
use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Plain(Color32),
    /// From black to white, from left to right.
    Run,
    /// Every second dot black, every second white.
    Net,
    /// Squares that are hardly brighter than black, and hardly darker than white.
    Steps,
    Moving,
}

const PAGES: [(Page, &str, &str); 11] = [
    (Page::Plain(Color32::WHITE), "White", "Dark dots, yellow corners, patches from pressure."),
    (Page::Plain(Color32::BLACK), "Black", "Bright dots, and light that comes through at the edges. Best in a dark room."),
    (Page::Plain(Color32::from_rgb(255, 0, 0)), "Red", "Dots of another colour are dead or stuck."),
    (Page::Plain(Color32::from_rgb(0, 255, 0)), "Green", "Dots of another colour are dead or stuck."),
    (Page::Plain(Color32::from_rgb(0, 0, 255)), "Blue", "Dots of another colour are dead or stuck."),
    (Page::Plain(Color32::from_rgb(128, 128, 128)), "Grey", "Stripes, clouds, and an old picture that shines through."),
    (Page::Plain(Color32::from_rgb(26, 26, 26)), "Dark grey", "Stripes from top to bottom. Phones and laptops with OLED often show them here."),
    (Page::Run, "From black to white", "It has to run evenly, without steps and without coloured stripes."),
    (Page::Steps, "Hardly to be seen", "Every square should be told from the one beside it, above as well as below."),
    (Page::Net, "Finest pattern", "An even grey. Waves or flicker mean a bad cable, or that Windows does not use all dots of the screen."),
    (Page::Moving, "Moving bars", "A long shadow behind the bars means a slow screen."),
];

/// How many colours and patterns there are.
pub const COUNT: usize = PAGES.len();

/// A spot, as parts of the width and the height of the screen, and the page it was seen on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Mark {
    pub page: usize,
    pub at: [f32; 2],
}

#[derive(Default)]
pub struct View {
    open: Option<Open>,
    pub marks: Vec<Mark>,
    /// The pages that were looked at.
    pub seen: [bool; COUNT],
}

struct Open {
    page: usize,
    /// Every window has a clock of its own, so both times are those of its first picture.
    since: Option<f64>,
    /// The words at the lower edge fade when the pointer rests.
    moved: Option<f64>,
    /// They stay, for a picture of them.
    #[cfg(feature = "samples")]
    stays: bool,
    /// The screen it opens on: left, top, right, bottom in dots, and dots for each point.
    place: Option<([f32; 4], f32)>,
}

const TITLE: &str = "Pulse screen check";
/// The click that opened it is not a mark.
const SETTLE_S: f64 = 0.45;
const WORDS_S: f64 = 4.5;

impl View {
    pub fn open(&mut self, ctx: &Context) {
        let place = win::window_monitor_rect(win::active_window()).map(|(left, top, right, bottom)| ([left as f32, top as f32, right as f32, bottom as f32], ctx.pixels_per_point()));
        self.open = Some(Open {
            page: 0,
            since: None,
            moved: None,
            #[cfg(feature = "samples")]
            stays: false,
            place,
        });
        ctx.request_repaint();
    }

    pub fn close(&mut self) {
        self.open = None;
    }

    /// For pictures: one page inside the window.
    #[cfg(feature = "samples")]
    pub fn open_at(&mut self, page: usize) {
        self.open = Some(Open { page: page.min(COUNT - 1), since: None, moved: None, stays: true, place: None });
    }

    pub fn show(&mut self, ctx: &Context) {
        let Some(open) = &self.open else { return };
        let mut builder = ViewportBuilder::default().with_title(TITLE).with_decorations(false).with_always_on_top().with_active(true).with_taskbar(false);
        builder = match (open.place, cfg!(windows)) {
            // one point higher than the screen: a window of exactly its size gets the screen for itself, and
            // the picture goes black for a moment
            (Some(([left, top, right, bottom], scale)), true) => builder.with_position([left / scale, top / scale]).with_inner_size([(right - left) / scale, (bottom - top) / scale + 1.0]).with_resizable(false),
            _ => builder.with_fullscreen(true),
        };
        ctx.show_viewport_immediate(ViewportId::from_hash_of(TITLE), builder, |ctx, class| {
            let embedded = class == ViewportClass::Embedded;
            if self.draw(ctx, embedded) || ctx.input(|i| i.viewport().close_requested()) {
                self.open = None;
            }
        });
    }

    /// True when it is over.
    fn draw(&mut self, ctx: &Context, embedded: bool) -> bool {
        let Some(open) = &mut self.open else { return true };
        let screen = ctx.screen_rect();
        let layer = LayerId::new(if embedded { Order::Foreground } else { Order::Background }, Id::new(TITLE));
        let painter = ctx.layer_painter(layer);
        let now = ctx.input(|i| i.time);
        self.seen[open.page] = true;
        page(&painter, screen, PAGES[open.page].0, now, ctx.pixels_per_point());

        if open.since.is_none() {
            log::debug!("screen check: {screen:?}, {} dots for each point", ctx.pixels_per_point());
        }
        let settled = now - *open.since.get_or_insert(now) > SETTLE_S;
        let (turn, over, marked, undo, moves) = ctx.input(|i| {
            // on a slow PC several presses can fall into one picture
            let times = |keys: &[Key]| keys.iter().map(|key| i.num_presses(*key)).sum::<usize>() as isize;
            let wheel = i.raw_scroll_delta.y;
            let next = times(&[Key::ArrowRight, Key::ArrowDown, Key::Space, Key::Enter, Key::PageDown]) + isize::from(wheel < -5.0);
            let back = times(&[Key::ArrowLeft, Key::ArrowUp, Key::PageUp]) + isize::from(wheel > 5.0);
            (
                next - back,
                i.key_pressed(Key::Escape),
                i.pointer.primary_clicked().then(|| i.pointer.interact_pos()).flatten(),
                i.pointer.secondary_clicked().then(|| i.pointer.interact_pos()).flatten(),
                i.pointer.is_moving(),
            )
        });
        if moves || open.moved.is_none() {
            open.moved = Some(now);
        }
        if over && !embedded {
            return true;
        }
        let share = |at: Pos2| [((at.x - screen.left()) / screen.width()).clamp(0.0, 1.0), ((at.y - screen.top()) / screen.height()).clamp(0.0, 1.0)];
        #[cfg(feature = "samples")]
        if open.stays {
            open.moved = Some(now);
        }
        let shown = (1.0 - (now - open.moved.unwrap_or(now) - WORDS_S).max(0.0) * 2.0).clamp(0.0, 1.0) as f32;
        let bar = self.words(ctx, layer, screen, shown);
        let Some(open) = &mut self.open else { return true };
        let near = |mark: &Mark, at: [f32; 2]| (mark.at[0] - at[0]).abs() * screen.width() < 14.0 && (mark.at[1] - at[1]).abs() * screen.height() < 14.0;
        if let Some(at) = marked.filter(|at| settled && !(shown > 0.3 && bar.contains(*at))) {
            let at = share(at);
            // a second click on a mark takes it away
            if self.marks.iter().any(|mark| near(mark, at)) {
                self.marks.retain(|mark| !near(mark, at));
            } else {
                self.marks.push(Mark { page: open.page, at });
            }
        }
        if let Some(at) = undo {
            let at = share(at);
            self.marks.retain(|mark| !near(mark, at));
        }
        let dark_page = !matches!(PAGES[open.page].0, Page::Plain(color) if color.r() as u32 + color.g() as u32 + color.b() as u32 > 330);
        for mark in &self.marks {
            let at = pos2(screen.left() + mark.at[0] * screen.width(), screen.top() + mark.at[1] * screen.height());
            let ink = if dark_page { Color32::from_white_alpha(170) } else { Color32::from_black_alpha(170) };
            painter.circle_stroke(at, 13.0, stroke(1.6, ink));
        }
        if turn != 0 && settled {
            open.moved = Some(now);
            match open.page.checked_add_signed(turn) {
                Some(page) if page < COUNT => {
                    (open.page.min(page)..=open.page.max(page)).for_each(|passed| self.seen[passed] = true);
                    open.page = page;
                }
                // one step beyond the last picture ends it
                Some(_) if open.page == COUNT - 1 => return !embedded,
                Some(_) => open.page = COUNT - 1,
                None => {}
            }
        }
        if matches!(PAGES[open.page].0, Page::Moving) || (0.0..1.0).contains(&shown) && shown > 0.0 {
            ctx.request_repaint();
        } else if shown >= 1.0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        // the pointer itself would hide a dot
        if shown <= 0.0 {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        } else {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        false
    }

    /// The page, what to look for, and how to go on.
    fn words(&self, ctx: &Context, layer: LayerId, screen: Rect, shown: f32) -> Rect {
        let Some(open) = &self.open else { return Rect::NOTHING };
        let (_, name, look) = PAGES[open.page];
        let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, layer.id.with("words")));
        let white = |strength: f32| Color32::WHITE.gamma_multiply(strength * shown);
        let title = painter.layout_no_wrap(name.to_owned(), FontId::proportional(17.0), white(1.0));
        let text = painter.layout(look.to_owned(), FontId::proportional(13.0), white(0.85), (screen.width() - 90.0).clamp(200.0, 620.0));
        let marks = if self.marks.is_empty() { "a click marks a spot".to_owned() } else { format!("{} marked", self.marks.len()) };
        let how = format!("{marks}     arrow keys or wheel: next     Esc: done");
        let how = painter.layout_no_wrap(how, FontId::proportional(11.5), white(0.6));
        let width = title.size().x.max(text.size().x).max(how.size().x) + 44.0;
        let height = title.size().y + text.size().y + how.size().y + 54.0;
        let rect = Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 34.0 - height / 2.0), vec2(width, height));
        if shown <= 0.0 {
            return rect;
        }
        painter.rect_filled(rect, 14.0, Color32::from_black_alpha((205.0 * shown) as u8));
        painter.rect_stroke(rect, 14.0, stroke(1.0, white(0.22)), egui::StrokeKind::Inside);
        let mut y = rect.top() + 14.0;
        for words in [title, text] {
            let size = words.size();
            painter.galley(pos2(rect.center().x - size.x / 2.0, y), words, white(1.0));
            y += size.y + 6.0;
        }
        for n in 0..COUNT {
            let at = pos2(rect.center().x + (n as f32 - (COUNT - 1) as f32 / 2.0) * 13.0, y + 6.0);
            painter.circle_filled(at, if n == open.page { 4.0 } else { 2.6 }, if n == open.page { accent().gamma_multiply(shown) } else { white(if self.seen[n] { 0.7 } else { 0.3 }) });
        }
        painter.text(pos2(rect.center().x, rect.bottom() - 9.0), Align2::CENTER_BOTTOM, how.text(), FontId::proportional(11.5), white(0.6));
        rect
    }
}

fn page(painter: &Painter, screen: Rect, page: Page, now: f64, scale: f32) {
    let whole = screen.expand(2.0);
    match page {
        Page::Plain(color) => {
            painter.rect_filled(whole, 0.0, color);
        }
        Page::Run => {
            let mut mesh = egui::Mesh::default();
            // two points for each of the 256 levels would be smooth by themselves; the card mixes the rest
            for n in 0..=16u32 {
                let x = screen.left() + screen.width() * n as f32 / 16.0;
                let level = (n * 255 / 16) as u8;
                mesh.colored_vertex(pos2(x, whole.top()), Color32::from_gray(level));
                mesh.colored_vertex(pos2(x, whole.bottom()), Color32::from_gray(level));
                if n > 0 {
                    mesh.add_triangle(2 * n - 2, 2 * n - 1, 2 * n);
                    mesh.add_triangle(2 * n - 1, 2 * n, 2 * n + 1);
                }
            }
            painter.rect_filled(whole, 0.0, Color32::BLACK);
            painter.add(mesh);
        }
        Page::Steps => {
            painter.rect_filled(whole, 0.0, Color32::BLACK);
            painter.rect_filled(Rect::from_min_max(pos2(whole.left(), screen.center().y), whole.max), 0.0, Color32::WHITE);
            const SQUARES: usize = 12;
            let side = (screen.width() / (SQUARES as f32 * 1.25)).min(screen.height() * 0.22);
            for n in 0..SQUARES {
                let x = screen.center().x + (n as f32 - (SQUARES - 1) as f32 / 2.0) * side * 1.15;
                let level = ((n + 1) * 2) as u8;
                painter.rect_filled(Rect::from_center_size(pos2(x, screen.top() + screen.height() * 0.25), vec2(side, side)), 0.0, Color32::from_gray(level));
                painter.rect_filled(Rect::from_center_size(pos2(x, screen.top() + screen.height() * 0.62), vec2(side, side)), 0.0, Color32::from_gray(255 - level));
            }
        }
        Page::Net => {
            // a texture that repeats every two dots
            let ctx = painter.ctx();
            let id = Id::new("finest pattern");
            let texture = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
                let (black, white) = (Color32::BLACK, Color32::WHITE);
                let picture = egui::ColorImage { size: [2, 2], pixels: vec![black, white, white, black] };
                let options = egui::TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..egui::TextureOptions::NEAREST };
                let texture = ctx.load_texture("finest pattern", picture, options);
                ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
                texture
            });
            let dots = screen.size() * scale / 2.0;
            painter.add(Shape::image(texture.id(), screen, Rect::from_min_size(Pos2::ZERO, dots), Color32::WHITE));
        }
        Page::Moving => {
            painter.rect_filled(whole, 0.0, Color32::from_gray(150));
            for (row, (speed, ink)) in [(480.0, Color32::BLACK), (960.0, Color32::WHITE), (720.0, Color32::from_rgb(20, 60, 200))].into_iter().enumerate() {
                let y = screen.top() + screen.height() * (0.14 + 0.21 * row as f32);
                let tall = screen.height() * 0.15;
                let gap = 260.0;
                let count = (screen.width() / gap) as usize + 2;
                for n in 0..count {
                    let x = screen.left() + ((now * speed) as f32 + n as f32 * gap).rem_euclid(count as f32 * gap) - gap;
                    painter.rect_filled(Rect::from_min_size(pos2(x, y), vec2(46.0, tall)), 0.0, ink);
                }
            }
        }
    }
}
