//! Draws with egui into a picture in memory, without a window: for what is saved or copied. The
//! processor fills the triangles the way the graphics card would.

use egui::epaint::{textures::TexturesDelta, ImageData, Primitive, Vertex};
use egui::{Color32, ColorImage, Context, Pos2, RawInput, Rect, TextureId, Vec2};
use std::collections::HashMap;

/// `add` draws on a page of `size` points, of which each becomes `scale` pixels. It is called several
/// times, until every letter has its place.
pub fn draw(size: Vec2, scale: f32, back: Color32, mut add: impl FnMut(&Context)) -> ColorImage {
    const PASSES: usize = 3;
    let ctx = Context::default();
    ctx.set_pixels_per_point(scale);
    let mut textures = Textures::default();
    let mut shapes = Vec::new();
    for _ in 0..PASSES {
        let page = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..RawInput::default() };
        let output = ctx.run(page, &mut add);
        textures.update(output.textures_delta);
        shapes = output.shapes;
    }
    let (width, height) = ((size.x * scale).round().max(1.0) as usize, (size.y * scale).round().max(1.0) as usize);
    let mut picture = ColorImage::new([width, height], back);
    for part in ctx.tessellate(shapes, scale) {
        let Primitive::Mesh(mesh) = part.primitive else { continue };
        let Some(texture) = textures.0.get(&mesh.texture_id) else { continue };
        let clip = part.clip_rect;
        let edge = |v: f32, most: usize| ((v * scale).round().max(0.0) as usize).min(most);
        let room = Room { left: edge(clip.min.x, width), top: edge(clip.min.y, height), right: edge(clip.max.x, width), bottom: edge(clip.max.y, height) };
        for corners in mesh.indices.chunks_exact(3) {
            triangle(&mut picture, &room, [0, 1, 2].map(|i| &mesh.vertices[corners[i] as usize]), texture, scale);
        }
    }
    picture
}

/// Writes a picture as a PNG file.
pub fn save(picture: &ColorImage, path: &std::path::Path) -> Result<(), String> {
    let bytes: Vec<u8> = picture.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
    image::save_buffer(path, &bytes, picture.size[0] as u32, picture.size[1] as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
}

#[derive(Default)]
struct Textures(HashMap<TextureId, ColorImage>);

impl Textures {
    fn update(&mut self, delta: TexturesDelta) {
        for (id, change) in delta.set {
            let new = match &change.image {
                ImageData::Color(picture) => (**picture).clone(),
                ImageData::Font(letters) => ColorImage { size: letters.size, pixels: letters.srgba_pixels(None).collect() },
            };
            match (change.pos, self.0.get_mut(&id)) {
                (Some([left, top]), Some(whole)) => {
                    let (wide, from) = (whole.size[0], new.size[0]);
                    for (y, row) in new.pixels.chunks_exact(from).enumerate() {
                        let at = (top + y) * wide + left;
                        whole.pixels[at..at + from].copy_from_slice(row);
                    }
                }
                _ => {
                    self.0.insert(id, new);
                }
            }
        }
    }
}

/// The part of the picture that may be drawn on, in pixels.
struct Room {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

/// Places are counted in this part of a pixel, so that two triangles with a common edge agree about
/// every point on it.
const FINE: i64 = 256;

fn triangle(picture: &mut ColorImage, room: &Room, mut corners: [&Vertex; 3], texture: &ColorImage, scale: f32) {
    let place = |vertex: &Vertex| [(vertex.pos.x * scale * FINE as f32).round() as i64, (vertex.pos.y * scale * FINE as f32).round() as i64];
    let mut p = corners.map(place);
    let side = |a: [i64; 2], b: [i64; 2], at: [i64; 2]| (b[0] - a[0]) * (at[1] - a[1]) - (b[1] - a[1]) * (at[0] - a[0]);
    let mut area = side(p[0], p[1], p[2]);
    if area == 0 {
        return;
    }
    if area < 0 {
        corners.swap(1, 2);
        p.swap(1, 2);
        area = -area;
    }
    // the pixels whose middle may lie inside
    let first = |v: i64, low: usize| ((v - FINE / 2).div_euclid(FINE).max(low as i64)) as usize;
    let last = |v: i64, high: usize| ((v - FINE / 2).div_euclid(FINE) + 2).clamp(0, high as i64) as usize;
    let (low_x, high_x) = (p[0][0].min(p[1][0]).min(p[2][0]), p[0][0].max(p[1][0]).max(p[2][0]));
    let (low_y, high_y) = (p[0][1].min(p[1][1]).min(p[2][1]), p[0][1].max(p[1][1]).max(p[2][1]));
    let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
    // a point on an edge belongs to the triangle on one side of it only
    let owned = edges.map(|(a, b)| if b[1] < a[1] || (b[1] == a[1] && b[0] > a[0]) { 0 } else { -1 });
    let steps = edges.map(|(a, b)| -(b[1] - a[1]) * FINE);
    let plain = corners.iter().all(|c| c.color == corners[0].color && c.uv == corners[0].uv);
    let flat = plain.then(|| mix(corners[0].color, sample(texture, corners[0].uv)));
    let wide = picture.size[0];
    for y in first(low_y, room.top)..last(high_y, room.bottom) {
        let left = first(low_x, room.left);
        let at = [left as i64 * FINE + FINE / 2, y as i64 * FINE + FINE / 2];
        let mut weights = edges.map(|(a, b)| side(a, b, at));
        for x in left..last(high_x, room.right) {
            if (0..3).all(|i| weights[i] + owned[i] >= 0) {
                let color = flat.unwrap_or_else(|| {
                    let part = weights.map(|w| w as f32 / area as f32);
                    let channel = |i: usize| (0..3).map(|c| corners[c].color.to_array()[i] as f32 * part[c]).sum::<f32>().round() as u8;
                    let uv = pos_of(&corners, &part);
                    mix(Color32::from_rgba_premultiplied(channel(0), channel(1), channel(2), channel(3)), sample(texture, uv))
                });
                let under = &mut picture.pixels[y * wide + x];
                *under = over(color, *under);
            }
            for i in 0..3 {
                weights[i] += steps[i];
            }
        }
    }
}

fn pos_of(corners: &[&Vertex; 3], part: &[f32; 3]) -> Pos2 {
    let sum = |value: fn(&Vertex) -> f32| (0..3).map(|c| value(corners[c]) * part[c]).sum();
    Pos2::new(sum(|c| c.uv.x), sum(|c| c.uv.y))
}

/// The colour of a texture between its points.
fn sample(texture: &ColorImage, uv: Pos2) -> Color32 {
    let [wide, high] = texture.size;
    let (x, y) = (uv.x * wide as f32 - 0.5, uv.y * high as f32 - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let (fx, fy) = (x - left, y - top);
    let point = |dx: f32, dy: f32| {
        let x = (left + dx).clamp(0.0, wide as f32 - 1.0) as usize;
        let y = (top + dy).clamp(0.0, high as f32 - 1.0) as usize;
        texture.pixels[y * wide + x].to_array()
    };
    if fx == 0.0 && fy == 0.0 {
        let [r, g, b, a] = point(0.0, 0.0);
        return Color32::from_rgba_premultiplied(r, g, b, a);
    }
    let corners = [(point(0.0, 0.0), (1.0 - fx) * (1.0 - fy)), (point(1.0, 0.0), fx * (1.0 - fy)), (point(0.0, 1.0), (1.0 - fx) * fy), (point(1.0, 1.0), fx * fy)];
    let channel = |i: usize| corners.iter().map(|(color, part)| color[i] as f32 * part).sum::<f32>().round() as u8;
    Color32::from_rgba_premultiplied(channel(0), channel(1), channel(2), channel(3))
}

fn mix(a: Color32, b: Color32) -> Color32 {
    let (a, b) = (a.to_array(), b.to_array());
    let channel = |i: usize| ((a[i] as u32 * b[i] as u32 + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(channel(0), channel(1), channel(2), channel(3))
}

fn over(color: Color32, under: Color32) -> Color32 {
    let clear = 255 - color.a() as u32;
    let (color, under) = (color.to_array(), under.to_array());
    let channel = |i: usize| (color[i] as u32 + (under[i] as u32 * clear + 127) / 255).min(255) as u8;
    Color32::from_rgba_premultiplied(channel(0), channel(1), channel(2), channel(3))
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
