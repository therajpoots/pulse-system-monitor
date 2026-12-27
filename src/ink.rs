//! Letters that can be read, in every theme.
//!
//! The colours of Pulse are made to glow. As a bar or a curve they are fine on white, too; as small letters
//! they are not: amber on white has a contrast of 2.2, and small text needs 4.5 (WCAG 2). So right before a
//! picture is painted, the letters, and only they, take a deeper shade of the same colour. It happens here
//! and not where the words are written, because only here it is known what lies below them.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use egui::ecolor::{gamma_u8_from_linear_f32, linear_f32_from_gamma_u8};
use egui::epaint::{Mesh, TextShape};
use egui::layers::{PaintList, ShapeIdx};
use egui::{vec2, Color32, Context, LayerId, Pos2, Rect, Shape, TextureId, Vec2};

use crate::theme::*;

/// Contrast between letters and paper: of small ones, and of those from `LARGE` points on.
const SMALL_LEAST: f32 = 4.6;
const LARGE_LEAST: f32 = 3.2;
const LARGE: f32 = 17.0;
/// Light of the cards in the two themes.
const CARDS: [f32; 2] = [0.009, 1.0];
/// Text fits on nothing smaller than this.
const SMALLEST_SURFACE: Vec2 = vec2(14.0, 10.0);

thread_local! {
    /// What the words of this window stand on, if it is not a card of the theme.
    static PAPER: Cell<Option<Color32>> = const { Cell::new(None) };
    /// Layers that are no areas of egui, which it does not list.
    static MORE: RefCell<Vec<LayerId>> = const { RefCell::new(Vec::new()) };
}

/// The window that is being drawn right now has a paper of the user's own colour: its grey and white
/// letters have to follow it, too.
pub fn paper(own: Color32) {
    PAPER.set(Some(own));
}

/// A layer that is painted on directly has words, too.
pub fn also(layer: LayerId) {
    MORE.with_borrow_mut(|more| more.push(layer));
}

/// Once, when the program starts.
pub fn install(ctx: &Context) {
    ctx.on_end_pass("ink", Arc::new(settle));
}

fn settle(ctx: &Context) {
    let own = PAPER.take();
    let more = MORE.take();
    let mut judge = match own {
        Some(own) => Judge::new(own.to_opaque(), true),
        // every colour of Pulse is bright enough on the dark cards, only an accent of the user's own may not be
        None if dark() && light_of(accent()) >= goal(light_of(palette().card), SMALL_LEAST) => return,
        None => Judge::new(palette().card, false),
    };
    let areas: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
    ctx.graphics_mut(|layers| {
        for layer in areas.into_iter().chain(more).chain([LayerId::background()]) {
            if let Some(shapes) = layers.get_mut(layer) {
                judge.layer(shapes);
            }
        }
    });
}

/// How well two colours stand apart, from 1 (the same light) to 21 (black and white).
fn contrast_of(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// How much light a colour gives, from 0 (black) to 1 (white).
fn light_of(color: Color32) -> f32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    light_of_linear([r, g, b].map(linear_f32_from_gamma_u8))
}

fn light_of_linear([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The light that letters need for this contrast: at most that much on a light paper, at least on a dark one.
fn goal(paper: f32, contrast: f32) -> f32 {
    if takes_black(paper) {
        ((paper + 0.05) / contrast - 0.05).max(0.0)
    } else {
        (contrast * (paper + 0.05) - 0.05).min(1.0)
    }
}

/// On a paper with this light black letters are better than white ones.
fn takes_black(paper: f32) -> bool {
    paper > 0.18
}

/// Whether a background asks for the light look.
pub fn is_light(background: Color32) -> bool {
    takes_black(light_of(background))
}

/// The nearest shade of a colour that can be read on a paper with this light.
fn readable(color: Color32, paper: f32, contrast: f32) -> Color32 {
    let [r, g, b, alpha] = color.to_srgba_unmultiplied();
    let linear = [r, g, b].map(linear_f32_from_gamma_u8);
    let (light, goal) = (light_of_linear(linear), goal(paper, contrast));
    let shade = if takes_black(paper) {
        if light <= goal {
            return color;
        }
        linear.map(|v| v * goal / light)
    } else {
        if light >= goal {
            return color;
        }
        linear.map(|v| v + (1.0 - v) * (goal - light) / (1.0 - light))
    };
    let [r, g, b] = shade.map(gamma_u8_from_linear_f32);
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// White, grey or black: made for its paper by the theme.
fn is_neutral(color: Color32) -> bool {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    r.max(g).max(b) - r.min(g).min(b) < 40
}

/// A part of the picture that is not like the paper, or is like it again.
struct Patch {
    rect: Rect,
    /// None: a photograph or a map, which has many colours.
    color: Option<Color32>,
    other: bool,
}

struct Judge {
    paper: Color32,
    light: f32,
    /// The paper is not the one of the theme.
    own: bool,
    patches: Vec<Patch>,
}

impl Judge {
    fn new(paper: Color32, own: bool) -> Judge {
        Judge { paper, light: light_of(paper), own, patches: Vec::new() }
    }

    fn layer(&mut self, shapes: &mut PaintList) {
        self.patches.clear();
        for index in 0..shapes.next_idx().0 {
            shapes.mutate_shape(ShapeIdx(index), |clipped| self.shape(&mut clipped.shape, clipped.clip_rect));
        }
    }

    /// In the order in which they are painted: a text only knows what lies below it.
    fn shape(&mut self, shape: &mut Shape, clip: Rect) {
        match shape {
            Shape::Text(text) => self.text(text),
            Shape::Vec(shapes) => shapes.iter_mut().for_each(|shape| self.shape(shape, clip)),
            Shape::Rect(rect) if rect.brush.is_some() => self.photograph(rect.rect.intersect(clip)),
            Shape::Rect(rect) => self.surface(rect.rect.intersect(clip), rect.fill),
            Shape::Circle(circle) => self.surface(Rect::from_center_size(circle.center, Vec2::splat(circle.radius * 1.6)).intersect(clip), circle.fill),
            Shape::Path(path) if path.closed && path.fill != Color32::TRANSPARENT => self.surface(path.visual_bounding_rect().intersect(clip), path.fill),
            Shape::Mesh(mesh) if is_photograph(mesh) => self.photograph(mesh.calc_bounds().intersect(clip)),
            _ => {}
        }
    }

    fn top(&self, at: Pos2) -> Option<&Patch> {
        self.patches.iter().rev().find(|patch| patch.rect.contains(at))
    }

    fn photograph(&mut self, rect: Rect) {
        if rect.width() >= SMALLEST_SURFACE.x && rect.height() >= SMALLEST_SURFACE.y {
            self.patches.push(Patch { rect, color: None, other: true });
        }
    }

    fn surface(&mut self, rect: Rect, fill: Color32) {
        if fill.a() == 0 || fill == Color32::PLACEHOLDER || rect.width() < SMALLEST_SURFACE.x || rect.height() < SMALLEST_SURFACE.y {
            return;
        }
        let below = self.top(rect.center());
        let color = match below.map_or(Some(self.paper), |patch| patch.color) {
            Some(below) => below.blend(fill),
            // a plate on a photograph
            None if fill.a() >= 200 => fill.to_opaque(),
            None => return,
        };
        let light = light_of(color);
        // a tint is still paper, the colour of a button is not
        let other = if takes_black(self.light) { light < 0.5 } else { light > 0.25 };
        if other != below.is_some_and(|patch| patch.other) {
            self.patches.push(Patch { rect, color: Some(color), other });
        }
    }

    fn text(&self, text: &mut TextShape) {
        if self.top(text.visual_bounding_rect().center()).is_some_and(|patch| patch.other) {
            return;
        }
        let Some(size) = text.galley.job.sections.first().map(|section| section.format.font_id.size) else { return };
        let least = if size >= LARGE { LARGE_LEAST } else { SMALL_LEAST };
        let better = |color: Color32| match (color.a(), is_neutral(color)) {
            (0, _) => color,
            (_, true) if !self.own => color,
            // titles stay stronger than the small words below them, as on the cards they were made for
            (_, true) => readable(color, self.light, CARDS.iter().map(|card| contrast_of(light_of(color), *card)).fold(1.0, f32::max)),
            _ => readable(color, self.light, least),
        };
        if let Some(color) = text.override_text_color {
            text.override_text_color = Some(better(color));
            return;
        }
        text.fallback_color = better(text.fallback_color);
        // letters that were given a colour have it in their corners, already faded where the page is
        let mut colors = text.galley.rows.iter().flat_map(|row| row.visuals.mesh.vertices[row.visuals.glyph_vertex_range.clone()].iter().map(|corner| corner.color));
        let Some(first) = colors.next() else { return };
        let mut known = (Color32::PLACEHOLDER, Color32::PLACEHOLDER);
        let mut better = |color: Color32| {
            if color != known.0 {
                known = (color, better(color));
            }
            known.1
        };
        if text.galley.job.sections.len() == 1 {
            let new = better(first);
            if new != first {
                text.override_text_color = Some(new);
            }
        } else if better(first) != first || colors.any(|color| better(color) != color) {
            for row in &mut Arc::make_mut(&mut text.galley).rows {
                let letters = row.visuals.glyph_vertex_range.clone();
                for corner in &mut row.visuals.mesh.vertices[letters] {
                    corner.color = better(corner.color);
                }
            }
        }
    }
}

/// A picture, and not the dots of the cards: those are one small picture again and again.
fn is_photograph(mesh: &Mesh) -> bool {
    mesh.texture_id != TextureId::default() && mesh.vertices.iter().all(|corner| corner.uv.x <= 1.0 && corner.uv.y <= 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::text::{LayoutJob, TextFormat};
    use egui::{pos2, Align2, FontId, Painter};

    const WHITE: Color32 = Color32::WHITE;
    const CARD: Color32 = Color32::from_rgb(19, 23, 33);
    const VIVID: [Color32; 10] = [NV_GREEN, GREEN, BLUE, PURPLE, AMBER, ORANGE, RED, CYAN, PINK, TEAL];

    fn contrast(a: Color32, b: Color32) -> f32 {
        contrast_of(light_of(a), light_of(b))
    }

    /// The colours of all words of a picture, after they were judged.
    fn inks(paper: Color32, own: bool, add: impl Fn(&Painter)) -> Vec<Color32> {
        let mut inks = Vec::new();
        let _ = Context::default().run(Default::default(), |ctx| {
            add(&ctx.layer_painter(LayerId::background()));
            ctx.graphics_mut(|layers| {
                let shapes = layers.entry(LayerId::background());
                Judge::new(paper, own).layer(shapes);
                inks.clear();
                for clipped in shapes.all_entries() {
                    let Shape::Text(text) = &clipped.shape else { continue };
                    for section in 0..text.galley.job.sections.len() {
                        // one word for each of its colours
                        let row = &text.galley.rows[0];
                        let letter = row.glyphs.iter().position(|glyph| glyph.section_index as usize == section).unwrap();
                        let corner = row.visuals.mesh.vertices[row.visuals.glyph_vertex_range.start + letter * 4].color;
                        inks.push(text.override_text_color.unwrap_or(if corner == Color32::PLACEHOLDER { text.fallback_color } else { corner }));
                    }
                }
            });
        });
        inks
    }

    fn word(painter: &Painter, at: Pos2, size: f32, color: Color32) {
        painter.text(at, Align2::CENTER_CENTER, "word", FontId::proportional(size), color);
    }

    #[test]
    fn every_colour_can_be_read_and_stays_itself() {
        for color in VIVID {
            for (paper, least) in [(WHITE, 4.5), (CARD, 4.5)] {
                let ink = readable(color, light_of(paper), SMALL_LEAST);
                assert!(contrast(ink, paper) >= least, "{color:?} becomes {ink:?} on {paper:?}: {}", contrast(ink, paper));
                let order = |c: Color32| {
                    let mut channels = [(c.r(), 0), (c.g(), 1), (c.b(), 2)];
                    channels.sort();
                    channels.map(|(_, name)| name)
                };
                assert_eq!(order(ink), order(color), "{color:?} becomes {ink:?}");
            }
            // on the dark cards they glow as they are
            assert_eq!(readable(color, light_of(CARD), SMALL_LEAST), color);
            // and large ones keep more of their light on white
            let (small, large) = (readable(color, 1.0, SMALL_LEAST), readable(color, 1.0, LARGE_LEAST));
            assert!(light_of(large) > light_of(small) && contrast(large, WHITE) >= 3.1, "{color:?}");
        }
        assert_eq!(readable(Color32::from_rgb(20, 60, 20), 1.0, SMALL_LEAST), Color32::from_rgb(20, 60, 20), "dark enough already");
        assert!(contrast(readable(Color32::from_rgb(0, 0, 120), light_of(CARD), SMALL_LEAST), CARD) >= 4.5, "a dark blue of the user's own");
        let faded = readable(AMBER.gamma_multiply(0.5), 1.0, SMALL_LEAST);
        assert_eq!(faded.a(), AMBER.gamma_multiply(0.5).a(), "what fades in goes on fading in");
    }

    #[test]
    fn grey_words_of_the_theme_can_be_read_in_both() {
        for (card, small) in [(WHITE, Color32::from_rgb(122, 128, 150)), (CARD, Color32::from_rgb(112, 121, 141))] {
            assert!(contrast(small, card) >= 3.8, "{}", contrast(small, card));
        }
    }

    #[test]
    fn only_words_on_paper_change() {
        let button = Rect::from_center_size(pos2(100.0, 100.0), vec2(80.0, 24.0));
        let plate = Rect::from_center_size(pos2(300.0, 100.0), vec2(80.0, 24.0));
        let night = Rect::from_center_size(pos2(300.0, 200.0), vec2(300.0, 260.0));
        let found = inks(WHITE, false, |painter| {
            word(painter, pos2(100.0, 20.0), 11.0, AMBER);
            word(painter, pos2(100.0, 40.0), 11.0, Color32::from_rgb(31, 35, 53));
            // a tint of itself below it
            painter.rect_filled(Rect::from_center_size(pos2(100.0, 60.0), vec2(80.0, 16.0)), 4.0, AMBER.gamma_multiply(0.16));
            word(painter, pos2(100.0, 60.0), 11.0, AMBER);
            painter.rect_filled(button, 4.0, GREEN);
            word(painter, button.center(), 11.0, WHITE);
            word(painter, button.center(), 11.0, AMBER);
            // the preview of a game, and a white plate in it
            painter.rect_filled(night, 4.0, CARD);
            word(painter, night.center(), 11.0, AMBER);
            painter.rect_filled(plate, 4.0, WHITE);
            word(painter, plate.center(), 11.0, AMBER);
        });
        let deep = readable(AMBER, 1.0, SMALL_LEAST);
        assert_eq!(found, [deep, Color32::from_rgb(31, 35, 53), deep, WHITE, AMBER, AMBER, deep]);
    }

    #[test]
    fn words_on_a_photograph_are_left_alone_and_those_on_its_plates_are_not() {
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let found = inks(WHITE, false, |painter| {
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            painter.image(TextureId::User(7), place, uv, WHITE);
            word(painter, pos2(60.0, 50.0), 11.0, AMBER);
            painter.rect_filled(Rect::from_center_size(pos2(200.0, 100.0), vec2(80.0, 30.0)), 4.0, WHITE.gamma_multiply(0.9));
            word(painter, pos2(200.0, 100.0), 11.0, AMBER);
            // the dots of the cards: a small picture again and again
            painter.image(TextureId::User(8), place.translate(vec2(0.0, 300.0)), Rect::from_min_max(Pos2::ZERO, pos2(22.0, 16.0)), WHITE);
            word(painter, pos2(60.0, 500.0), 11.0, AMBER);
        });
        let deep = readable(AMBER, 1.0, SMALL_LEAST);
        assert_eq!(found, [AMBER, deep, deep]);
    }

    #[test]
    fn a_line_of_two_colours_keeps_both() {
        let found = inks(WHITE, false, |painter| {
            let mut job = LayoutJob::default();
            for (text, color) in [("12", CYAN), (" of 20", Color32::from_rgb(107, 113, 135))] {
                job.append(text, 0.0, TextFormat { font_id: FontId::proportional(12.0), color, ..Default::default() });
            }
            painter.galley(pos2(20.0, 20.0), painter.layout_job(job), WHITE);
        });
        assert_eq!(found, [readable(CYAN, 1.0, SMALL_LEAST), Color32::from_rgb(107, 113, 135)]);
    }

    #[test]
    fn on_a_paper_of_the_users_own_the_grey_ones_follow() {
        let words = [Color32::from_rgb(234, 238, 246), Color32::from_rgb(143, 152, 172), AMBER];
        for own in [WHITE, Color32::from_rgb(250, 240, 200), Color32::from_rgb(20, 40, 90)] {
            let found = inks(own, true, |painter| words.iter().enumerate().for_each(|(i, color)| word(painter, pos2(50.0, 20.0 + 20.0 * i as f32), 11.0, *color)));
            for ink in &found {
                assert!(contrast(*ink, own) >= 4.4, "{ink:?} on {own:?}: {}", contrast(*ink, own));
            }
            assert!(contrast(found[0], own) > contrast(found[1], own), "a title is stronger than a note, on {own:?}");
        }
    }
}
