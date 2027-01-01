//! Draws with egui into a picture in memory, without a window: for what is saved or copied. The
//! processor fills the triangles the way the graphics card would.

use eframe::egui_glow::soft::Canvas;
use egui::{Color32, ColorImage, Context, Pos2, RawInput, Rect, Vec2};

/// `add` draws on a page of `size` points, of which each becomes `scale` pixels. It is called several
/// times, until every letter has its place.
pub fn draw(size: Vec2, scale: f32, back: Color32, mut add: impl FnMut(&Context)) -> ColorImage {
    const PASSES: usize = 3;
    let ctx = Context::default();
    ctx.set_fonts(crate::theme::fonts());
    ctx.set_pixels_per_point(scale);
    let mut canvas = Canvas::default();
    let mut shapes = Vec::new();
    for _ in 0..PASSES {
        let page = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..RawInput::default() };
        let output = ctx.run(page, &mut add);
        for (id, change) in &output.textures_delta.set {
            canvas.set_texture(*id, change);
        }
        shapes = output.shapes;
    }
    canvas.clear([size.x, size.y].map(|side| (side * scale).round().max(1.0) as usize), back);
    canvas.paint(&ctx.tessellate(shapes, scale), scale);
    canvas.into_picture()
}

/// Writes a picture as a PNG file.
pub fn save(picture: &ColorImage, path: &std::path::Path) -> Result<(), String> {
    let bytes: Vec<u8> = picture.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
    image::save_buffer(path, &bytes, picture.size[0] as u32, picture.size[1] as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Align2, FontId, Id, LayerId, Order};

    fn page(scale: f32, add: impl Fn(&egui::Painter)) -> ColorImage {
        draw(vec2(100.0, 40.0), scale, Color32::BLACK, |ctx| add(&ctx.layer_painter(LayerId::new(Order::Middle, Id::new("page")))))
    }

    #[test]
    fn a_square_covers_its_pixels_once() {
        let half = Color32::from_white_alpha(128);
        let picture = page(2.0, |painter| {
            painter.rect_filled(Rect::from_min_max(pos2(10.0, 10.0), pos2(30.0, 30.0)), 0.0, half);
        });
        assert_eq!(picture.size, [200, 80]);
        let at = |x: usize, y: usize| picture.pixels[y * 200 + x];
        // along the diagonal, where the two triangles of the square meet, nothing is drawn twice
        let inner: Vec<Color32> = (24..56).map(|i| at(i, i)).collect();
        assert!(inner.iter().all(|pixel| *pixel == inner[0] && pixel.r() == half.r()), "{inner:?}");
        assert_eq!((at(5, 5), at(150, 40)), (Color32::BLACK, Color32::BLACK));
    }

    #[test]
    fn letters_appear() {
        let picture = page(2.0, |painter| {
            painter.text(pos2(50.0, 20.0), Align2::CENTER_CENTER, "Pulse", FontId::proportional(20.0), Color32::WHITE);
        });
        let bright = picture.pixels.iter().filter(|pixel| pixel.r() > 200).count();
        assert!((200..3000).contains(&bright), "{bright}");
    }
}
