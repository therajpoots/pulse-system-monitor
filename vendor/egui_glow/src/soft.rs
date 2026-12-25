//! Draws on the processor: fills the triangles of egui the way a graphics card would.
//!
//! [`Canvas`] is a picture in memory with its textures. [`Painter`] shows it in a window whose OpenGL
//! knows no shaders, such as Microsoft's version 1.1 on a Windows without a graphics driver, in a
//! virtual machine or in some Remote Desktop sessions.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::epaint::{ImageData, ImageDelta, Primitive, Vertex};
use egui::{ClippedPrimitive, Color32, ColorImage, TextureFilter, TextureId, TextureOptions, TextureWrapMode};

use crate::card::PainterError;

struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
    options: TextureOptions,
}

/// A picture in memory that egui draws on.
#[derive(Default)]
pub struct Canvas {
    picture: ColorImage,
    textures: HashMap<TextureId, Texture>,
}

impl Canvas {
    /// An empty page.
    pub fn clear(&mut self, size: [usize; 2], back: Color32) {
        self.picture.size = size;
        self.picture.pixels.clear();
        self.picture.pixels.resize(size[0] * size[1], back);
    }

    pub fn picture(&self) -> &ColorImage {
        &self.picture
    }

    pub fn into_picture(self) -> ColorImage {
        self.picture
    }

    pub fn set_texture(&mut self, id: TextureId, change: &ImageDelta) {
        let (size, pixels): ([usize; 2], Vec<Color32>) = match &change.image {
            ImageData::Color(picture) => (picture.size, picture.pixels.clone()),
            ImageData::Font(letters) => (letters.size, letters.srgba_pixels(None).collect()),
        };
        let Some([left, top]) = change.pos else {
            self.textures.insert(id, Texture { size, pixels, options: change.options });
            return;
        };
        let Some(whole) = self.textures.get_mut(&id) else { return };
        whole.options = change.options;
        let [wide, high] = whole.size;
        if size[0] == 0 || left + size[0] > wide || top + size[1] > high {
            return;
        }
        for (y, row) in pixels.chunks_exact(size[0]).enumerate() {
            let at = (top + y) * wide + left;
            whole.pixels[at..at + size[0]].copy_from_slice(row);
        }
    }

    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.remove(&id);
    }

    pub fn paint(&mut self, parts: &[ClippedPrimitive], pixels_per_point: f32) {
        /// Pictures of this size are worth more than one thread.
        const LARGE: usize = 300_000;
        let [wide, high] = self.picture.size;
        if wide * high == 0 {
            return;
        }
        let threads = if wide * high < LARGE { 1 } else { std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2).min(4)) };
        let rows = high.div_ceil(threads);
        let textures = &self.textures;
        let bands = self.picture.pixels.chunks_mut(rows * wide).enumerate().map(|(i, pixels)| Band { pixels, wide, top: i * rows });
        if threads == 1 {
            bands.for_each(|mut band| band.paint(parts, textures, pixels_per_point));
            return;
        }
        std::thread::scope(|scope| {
            for mut band in bands {
                scope.spawn(move || band.paint(parts, textures, pixels_per_point));
            }
        });
    }
}

/// Some rows of the picture.
struct Band<'a> {
    pixels: &'a mut [Color32],
    wide: usize,
    /// The first row.
    top: usize,
}

/// The part of the picture that may be drawn on, in pixels.
struct Room {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

/// Places are counted in 256ths of a pixel, so that two triangles with a common edge agree about
/// every point on it.
const FINE_BITS: u32 = 8;
const FINE: i64 = 1 << FINE_BITS;
/// Nothing is farther away than this, in the same measure; it keeps the products in range.
const FAR: f32 = (1i64 << 28) as f32;

type Place = [i64; 2];

/// Twice the area of a triangle; negative when it runs the other way round.
#[inline]
fn side(a: Place, b: Place, at: Place) -> i64 {
    (b[0] - a[0]) * (at[1] - a[1]) - (b[1] - a[1]) * (at[0] - a[0])
}

/// The pixels whose middle lies between two places.
#[inline]
fn middles(low: i64, high: i64) -> (i64, i64) {
    ((low + FINE / 2 - 1) >> FINE_BITS, ((high - FINE / 2) >> FINE_BITS) + 1)
}

impl Band<'_> {
    fn paint(&mut self, parts: &[ClippedPrimitive], textures: &HashMap<TextureId, Texture>, scale: f32) {
        let (top, bottom) = (self.top as i64, (self.top + self.pixels.len() / self.wide) as i64);
        let mut places: Vec<Place> = Vec::new();
        for part in parts {
            let Primitive::Mesh(mesh) = &part.primitive else { continue };
            let Some(texture) = textures.get(&mesh.texture_id).filter(|texture| !texture.pixels.is_empty()) else { continue };
            let edge = |at: f32, low: i64, high: i64| ((at * scale).round() as i64).clamp(low, high);
            let (clip, wide) = (part.clip_rect, self.wide as i64);
            let room = Room { left: edge(clip.min.x, 0, wide), top: edge(clip.min.y, top, bottom), right: edge(clip.max.x, 0, wide), bottom: edge(clip.max.y, top, bottom) };
            if room.left >= room.right || room.top >= room.bottom {
                continue;
            }
            let fine = scale * FINE as f32;
            places.clear();
            places.extend(mesh.vertices.iter().map(|vertex| [vertex.pos.x, vertex.pos.y].map(|at| (at * fine).round().clamp(-FAR, FAR) as i64)));
            for corners in mesh.indices.chunks_exact(3) {
                let corners = [corners[0] as usize, corners[1] as usize, corners[2] as usize];
                self.triangle(&room, corners.map(|i| places[i]), corners.map(|i| &mesh.vertices[i]), texture);
            }
        }
    }

    fn triangle(&mut self, room: &Room, mut p: [Place; 3], mut corners: [&Vertex; 3], texture: &Texture) {
        let between = |axis: usize| middles(p[0][axis].min(p[1][axis]).min(p[2][axis]), p[0][axis].max(p[1][axis]).max(p[2][axis]));
        let ((left, right), (first, last)) = (between(0), between(1));
        let (left, right) = (left.max(room.left), right.min(room.right));
        let (first, last) = (first.max(room.top), last.min(room.bottom));
        // most triangles are thin edges or lie elsewhere
        if left >= right || first >= last {
            return;
        }
        let mut area = side(p[0], p[1], p[2]);
        if area == 0 {
            return;
        }
        if area < 0 {
            corners.swap(1, 2);
            p.swap(1, 2);
            area = -area;
        }
        let ink = Ink::of(&corners, texture);
        if matches!(ink, Ink::Flat(color) if color == Color32::TRANSPARENT) {
            return;
        }
        let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
        // a point on an edge belongs to the triangle on one side of it only
        let owned = edges.map(|(a, b)| if b[1] < a[1] || (b[1] == a[1] && b[0] > a[0]) { 0 } else { -1 });
        // what a pixel to the right and a row further down change
        let across = edges.map(|(a, b)| (a[1] - b[1]) * FINE);
        let down = edges.map(|(a, b)| (b[0] - a[0]) * FINE);
        let mut weights = edges.map(|(a, b)| side(a, b, [FINE / 2, first * FINE + FINE / 2]));
        let slope = if let Ink::Mixed(values) = &ink {
            let share = 1.0 / area as f64;
            let sum = |weights: [i64; 3]| -> [f64; 6] {
                let parts = weights.map(|weight| weight as f64 * share);
                std::array::from_fn(|channel| (0..3).map(|i| values[i][channel] as f64 * parts[i]).sum())
            };
            [sum(weights), sum(across), sum(down)]
        } else {
            [[0.0; 6]; 3]
        };
        let to_right: [f32; 6] = slope[1].map(|value| value as f32);
        for y in first..last {
            // from where to where all three edges have the pixel on their inner side
            let (mut from, mut to) = (left, right);
            for i in 0..3 {
                let weight = weights[i] + owned[i];
                match across[i] {
                    0 if weight < 0 => to = from,
                    0 => {}
                    step if step > 0 => from = from.max(-weight.div_euclid(step)),
                    step => to = to.min(weight.div_euclid(-step) + 1),
                }
                weights[i] += down[i];
            }
            if from >= to {
                continue;
            }
            let row = (y as usize - self.top) * self.wide;
            let under = &mut self.pixels[row + from as usize..row + to as usize];
            match &ink {
                Ink::Flat(color) => fill(under, *color),
                Ink::Mixed(_) => {
                    let (x, y) = (from as f64, (y - first) as f64);
                    let begin: [f32; 6] = std::array::from_fn(|channel| (slope[0][channel] + slope[1][channel] * x + slope[2][channel] * y) as f32);
                    blend(under, begin, to_right, texture);
                }
            }
        }
    }
}

enum Ink {
    /// The same colour everywhere.
    Flat(Color32),
    /// Red, green, blue, alpha and the place in the texture, in its points, for each corner.
    Mixed([[f32; 6]; 3]),
}

impl Ink {
    fn of(corners: &[&Vertex; 3], texture: &Texture) -> Self {
        let [wide, high] = texture.size.map(|side| side as f32);
        let place = |corner: &Vertex| (corner.uv.x * wide - 0.5, corner.uv.y * high - 0.5);
        if corners.iter().all(|corner| corner.color == corners[0].color && corner.uv == corners[0].uv) {
            let (x, y) = place(corners[0]);
            return Self::Flat(mix(corners[0].color, texture.at(x, y)));
        }
        Self::Mixed(corners.map(|corner| {
            let [r, g, b, a] = corner.color.to_array().map(f32::from);
            let (x, y) = place(corner);
            [r, g, b, a, x, y]
        }))
    }
}

fn fill(row: &mut [Color32], color: Color32) {
    if color.a() == 255 {
        row.fill(color);
    } else if color != Color32::TRANSPARENT {
        for under in row {
            *under = over(color, *under);
        }
    }
}

/// A row in which colour, texture or both change from pixel to pixel.
fn blend(row: &mut [Color32], begin: [f32; 6], to_right: [f32; 6], texture: &Texture) {
    /// Changes too small to be seen at the end of the row.
    const STILL: f32 = 1.0 / 512.0;
    let length = row.len() as f32;
    let still = |channel: usize| (to_right[channel] * length).abs() < STILL;
    let color_at = |at: usize| {
        let [r, g, b, a] = std::array::from_fn(|channel| (begin[channel] + to_right[channel] * at as f32 + 0.5) as u8);
        Color32::from_rgba_premultiplied(r, g, b, a)
    };
    let one_color = (0..4).all(still);
    if still(4) && still(5) {
        // a gradient
        let point = texture.at(begin[4], begin[5]);
        let inked = |color: Color32| if point == Color32::WHITE { color } else { mix(color, point) };
        if one_color {
            fill(row, inked(color_at(0)));
        } else {
            for (at, under) in row.iter_mut().enumerate() {
                *under = over(inked(color_at(at)), *under);
            }
        }
        return;
    }
    let plain = one_color.then(|| color_at(0));
    let put = |at: usize, under: &mut Color32, point: Color32| {
        if point != Color32::TRANSPARENT {
            *under = over(mix(plain.unwrap_or_else(|| color_at(at)), point), *under);
        }
    };
    let near = |value: f32| (value - value.round()).abs() < STILL;
    let one_to_one = ((to_right[4] - 1.0) * length).abs() < STILL && still(5) && near(begin[4]) && near(begin[5]);
    if one_to_one && texture.options.wrap_mode != TextureWrapMode::MirroredRepeat {
        // letters and patterns: every pixel meets one point of the texture
        let wrap = texture.options.wrap_mode;
        let wide = texture.size[0];
        let line = into(begin[5].round() as i64, texture.size[1], wrap) * wide;
        let line = &texture.pixels[line..line + wide];
        let first = begin[4].round() as i64;
        if wrap == TextureWrapMode::Repeat {
            if line.iter().any(|point| *point != Color32::TRANSPARENT) {
                let mut at = 0;
                while at < row.len() {
                    let points = &line[into(first + at as i64, wide, wrap)..];
                    for (under, point) in row[at..].iter_mut().zip(points) {
                        put(at, under, *point);
                        at += 1;
                    }
                }
            }
            return;
        }
        if first >= 0 && first as usize + row.len() <= wide {
            for (at, (under, point)) in row.iter_mut().zip(&line[first as usize..]).enumerate() {
                put(at, under, *point);
            }
            return;
        }
    }
    for (at, under) in row.iter_mut().enumerate() {
        put(at, under, texture.at(begin[4] + to_right[4] * at as f32, begin[5] + to_right[5] * at as f32));
    }
}

impl Texture {
    /// The colour at a place, counted in points from the middle of the first one.
    fn at(&self, x: f32, y: f32) -> Color32 {
        let wrap = self.options.wrap_mode;
        let point = |x: i64, y: i64| self.pixels[into(y, self.size[1], wrap) * self.size[0] + into(x, self.size[0], wrap)];
        if self.options.magnification == TextureFilter::Nearest {
            return point(x.round() as i64, y.round() as i64);
        }
        // in 256ths of a point
        let (x, y) = ((x * 256.0).round() as i64, (y * 256.0).round() as i64);
        let (left, top, right_part, low_part) = (x >> 8, y >> 8, (x & 255) as u32, (y & 255) as u32);
        if right_part == 0 && low_part == 0 {
            return point(left, top);
        }
        let corners = [
            (point(left, top), (256 - right_part) * (256 - low_part)),
            (point(left + 1, top), right_part * (256 - low_part)),
            (point(left, top + 1), (256 - right_part) * low_part),
            (point(left + 1, top + 1), right_part * low_part),
        ];
        let [r, g, b, a] = std::array::from_fn(|channel| {
            let sum: u32 = corners.iter().map(|(color, share)| color.to_array()[channel] as u32 * share).sum();
            ((sum + (1 << 15)) >> 16) as u8
        });
        Color32::from_rgba_premultiplied(r, g, b, a)
    }
}

/// Which point of `count` is meant by a place outside of them.
fn into(at: i64, count: usize, wrap: TextureWrapMode) -> usize {
    let count = count as i64;
    let inside = match wrap {
        TextureWrapMode::ClampToEdge => at.clamp(0, count - 1),
        TextureWrapMode::Repeat => at.rem_euclid(count),
        TextureWrapMode::MirroredRepeat => {
            let at = at.rem_euclid(2 * count);
            at.min(2 * count - 1 - at)
        }
    };
    inside as usize
}

/// Divides by 255, rounded.
#[inline]
fn part(value: u32) -> u32 {
    let value = value + 128;
    (value + (value >> 8)) >> 8
}

#[inline]
fn mix(a: Color32, b: Color32) -> Color32 {
    let (a, b) = (a.to_array(), b.to_array());
    let [r, g, b, a] = std::array::from_fn(|channel| part(a[channel] as u32 * b[channel] as u32) as u8);
    Color32::from_rgba_premultiplied(r, g, b, a)
}

/// Colours are premultiplied; one without alpha only adds light.
#[inline]
fn over(color: Color32, under: Color32) -> Color32 {
    let clear = 255 - color.a() as u32;
    let (color, under) = (color.to_array(), under.to_array());
    let [r, g, b, a] = std::array::from_fn(|channel| (color[channel] as u32 + part(under[channel] as u32 * clear)).min(255) as u8);
    Color32::from_rgba_premultiplied(r, g, b, a)
}

/// The colour of the last call of `clear`, which knows no painter.
static BACK: AtomicU32 = AtomicU32::new(0xff00_0000);

pub(crate) fn remember_back(color: [f32; 4]) {
    BACK.store(u32::from_le_bytes(color.map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8)), Ordering::Relaxed);
}

fn back() -> Color32 {
    let [r, g, b, a] = BACK.load(Ordering::Relaxed).to_le_bytes();
    Color32::from_rgba_premultiplied(r, g, b, a)
}

type RasterPos = unsafe extern "system" fn(f32, f32);
type DrawPixels = unsafe extern "system" fn(i32, i32, u32, u32, *const std::ffi::c_void);
type CurrentWindow = unsafe extern "system" fn() -> isize;

/// What a window shows.
struct Shown {
    size: [usize; 2],
    pixels: Vec<Color32>,
    /// When it was last drawn as a whole, and at all.
    whole: Instant,
    last: Instant,
}

/// Shows a [`Canvas`] in windows whose OpenGL has no shaders.
pub struct Painter {
    gl: Arc<glow::Context>,
    pub canvas: Canvas,
    shown: HashMap<isize, Shown>,
    raster_pos: RasterPos,
    draw_pixels: DrawPixels,
    current_window: CurrentWindow,
}

impl Painter {
    pub(crate) const MAX_TEXTURE_SIDE: usize = 4096;

    pub(crate) fn new(gl: Arc<glow::Context>) -> Result<Self, PainterError> {
        let (Some(raster_pos), Some(draw_pixels), Some(current_window)) = (old_function(c"glRasterPos2f"), old_function(c"glDrawPixels"), old_function(c"wglGetCurrentDC")) else {
            return Err(PainterError::from("version 2 or newer is needed".to_owned()));
        };
        log::debug!("no shaders: the processor draws");
        // SAFETY: these are the types of the three functions since OpenGL 1.0
        let (raster_pos, draw_pixels, current_window) = unsafe {
            (
                std::mem::transmute::<*const std::ffi::c_void, RasterPos>(raster_pos),
                std::mem::transmute::<*const std::ffi::c_void, DrawPixels>(draw_pixels),
                std::mem::transmute::<*const std::ffi::c_void, CurrentWindow>(current_window),
            )
        };
        Ok(Self { gl, canvas: Canvas::default(), shown: HashMap::new(), raster_pos, draw_pixels, current_window })
    }

    pub fn gl(&self) -> &Arc<glow::Context> {
        &self.gl
    }

    pub(crate) fn paint(&mut self, size: [u32; 2], pixels_per_point: f32, parts: &[ClippedPrimitive]) {
        self.canvas.clear(size.map(|side| side as usize), back());
        self.canvas.paint(parts, pixels_per_point);
        self.show();
    }

    /// Gives the picture to the window. OpenGL 1.1 takes ten times as long for that as for keeping what is
    /// there, so only the parts that changed are sent; now and then everything, should it have lost some.
    fn show(&mut self) {
        use glow::HasContext as _;
        const ALL: Duration = Duration::from_secs(5);
        /// A window that has not been drawn for so long may be another one by now.
        const GONE: Duration = Duration::from_millis(1500);
        const ROWS: usize = 24;
        let size @ [wide, high] = self.canvas.picture.size;
        if wide == 0 || high == 0 {
            return;
        }
        // SAFETY: it only asks
        let window = unsafe { (self.current_window)() };
        self.shown.retain(|_, shown| shown.last.elapsed() < ALL);
        let whole = self.shown.get(&window).is_none_or(|shown| shown.size != size || shown.last.elapsed() > GONE || shown.whole.elapsed() > ALL);
        // SAFETY: the context of the window is current
        unsafe {
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.disable(glow::BLEND);
            self.gl.viewport(0, 0, wide as i32, high as i32);
        }
        let new = &self.canvas.picture.pixels;
        let old = self.shown.get(&window).map(|shown| &shown.pixels);
        let mut turned: Vec<u32> = Vec::new();
        for top in (0..high).step_by(ROWS) {
            let bottom = (top + ROWS).min(high);
            let changed = match old {
                Some(old) if !whole => (top..bottom).map(|y| difference(&new[y * wide..(y + 1) * wide], &old[y * wide..(y + 1) * wide])).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))),
                _ => Some((0, wide)),
            };
            let Some((left, right)) = changed.filter(|(left, right)| left < right) else { continue };
            // the last row first, and blue before green and red, as Windows keeps it
            turned.clear();
            for y in (top..bottom).rev() {
                turned.extend(new[y * wide + left..y * wide + right].iter().map(|pixel| {
                    let [r, g, b, a] = pixel.to_array();
                    u32::from_le_bytes([b, g, r, a])
                }));
            }
            let place = |at: usize, side: usize| at as f32 / side as f32 * 2.0 - 1.0;
            // SAFETY: as above, and the pixels are as many as it is told
            unsafe {
                (self.raster_pos)(place(left, wide), place(high - bottom, high));
                (self.draw_pixels)((right - left) as i32, (bottom - top) as i32, glow::BGRA, glow::UNSIGNED_BYTE, turned.as_ptr().cast());
            }
        }
        let now = Instant::now();
        let shown = self.shown.entry(window).or_insert_with(|| Shown { size, pixels: Vec::new(), whole: now, last: now });
        shown.size = size;
        shown.pixels.clone_from(new);
        shown.last = now;
        if whole {
            shown.whole = now;
        }
    }
}

/// From where to where two rows differ.
fn difference(new: &[Color32], old: &[Color32]) -> (usize, usize) {
    if bytemuck::cast_slice::<Color32, u8>(new) == bytemuck::cast_slice::<Color32, u8>(old) {
        return (usize::MAX, 0);
    }
    let left = new.iter().zip(old).position(|(a, b)| a != b).unwrap_or(0);
    let right = new.iter().zip(old).rposition(|(a, b)| a != b).map_or(0, |at| at + 1);
    (left, right)
}

/// A function of OpenGL 1, which glow does not list.
#[cfg(windows)]
fn old_function(name: &std::ffi::CStr) -> Option<*const std::ffi::c_void> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(name: *const std::ffi::c_char) -> *const std::ffi::c_void;
        fn GetProcAddress(module: *const std::ffi::c_void, name: *const std::ffi::c_char) -> *const std::ffi::c_void;
    }
    // SAFETY: both strings end with a zero, and the library stays loaded while a context is there
    let function = unsafe {
        let library = GetModuleHandleA(c"opengl32.dll".as_ptr());
        if library.is_null() {
            return None;
        }
        GetProcAddress(library, name.as_ptr())
    };
    (!function.is_null()).then_some(function)
}

#[cfg(not(windows))]
fn old_function(_name: &std::ffi::CStr) -> Option<*const std::ffi::c_void> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Mesh, Rect};

    const WHITE_UV: egui::Pos2 = egui::epaint::WHITE_UV;

    fn canvas() -> Canvas {
        let mut canvas = Canvas::default();
        let mut points = ColorImage::new([4, 4], Color32::WHITE);
        points[(2, 1)] = Color32::from_rgb(200, 0, 0);
        points[(3, 1)] = Color32::TRANSPARENT;
        canvas.set_texture(TextureId::default(), &ImageDelta::full(points, TextureOptions::LINEAR));
        canvas.clear([40, 30], Color32::BLACK);
        canvas
    }

    fn draw(canvas: &mut Canvas, mesh: Mesh) {
        let clip_rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(38.0, 30.0));
        canvas.paint(&[ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh) }], 1.0);
    }

    fn corner(x: f32, y: f32, color: Color32) -> Vertex {
        Vertex { pos: pos2(x, y), uv: WHITE_UV, color }
    }

    #[test]
    fn neighbours_share_no_pixel() {
        // a fan of triangles around one point covers a square once, whatever the angles
        let half = Color32::from_rgba_premultiplied(100, 100, 100, 100);
        let mut canvas = canvas();
        let mut mesh = Mesh::default();
        mesh.vertices.push(corner(17.3, 14.6, half));
        let rim = [(5.0, 5.0), (11.4, 5.0), (25.0, 5.0), (25.0, 13.7), (25.0, 25.0), (8.2, 25.0), (5.0, 25.0), (5.0, 9.9)];
        mesh.vertices.extend(rim.iter().map(|(x, y)| corner(*x, *y, half)));
        for i in 0..rim.len() as u32 {
            mesh.indices.extend([0, 1 + i, 1 + (i + 1) % rim.len() as u32]);
        }
        draw(&mut canvas, mesh);
        let picture = canvas.picture();
        for y in 0..30 {
            for x in 0..40 {
                let inside = (5..25).contains(&x) && (5..25).contains(&y);
                assert_eq!(picture[(x, y)].r(), if inside { 100 } else { 0 }, "{x} {y}");
            }
        }
    }

    #[test]
    fn colours_change_evenly_and_stay_in_their_room() {
        let mut canvas = canvas();
        let mut mesh = Mesh::default();
        let (dark, light) = (Color32::BLACK, Color32::WHITE);
        mesh.vertices.extend([corner(0.0, 0.0, dark), corner(40.0, 0.0, light), corner(40.0, 30.0, light), corner(0.0, 30.0, dark)]);
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        draw(&mut canvas, mesh);
        let picture = canvas.picture();
        let row: Vec<u8> = (0..38).map(|x| picture[(x, 17)].r()).collect();
        assert!(row.windows(2).all(|pair| (4..=8).contains(&(pair[1] as i32 - pair[0] as i32))), "{row:?}");
        assert!((0..38).all(|x| picture[(x, 3)] == picture[(x, 26)]));
        // clipped at 38
        assert_eq!(picture[(38, 17)], Color32::BLACK);
    }

    #[test]
    fn a_texture_lands_point_on_pixel() {
        let mut canvas = canvas();
        let mut mesh = Mesh::default();
        let ink = Color32::from_rgb(255, 128, 255);
        mesh.add_rect_with_uv(Rect::from_min_max(pos2(10.0, 8.0), pos2(14.0, 12.0)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), ink);
        draw(&mut canvas, mesh.clone());
        let picture = canvas.picture();
        assert_eq!((picture[(10, 8)], picture[(13, 11)]), (ink, ink));
        assert_eq!(picture[(12, 9)], Color32::from_rgb(200, 0, 0));
        assert_eq!(picture[(13, 9)], Color32::BLACK, "nothing is drawn there");
        // half a pixel to the side two points share each pixel
        canvas.clear([40, 30], Color32::BLACK);
        mesh.translate(egui::vec2(0.5, 0.0));
        draw(&mut canvas, mesh);
        assert_eq!(canvas.picture()[(12, 9)].r(), 228);
    }

    #[test]
    fn places_outside_a_texture() {
        let at = |wrap| [-3, -1, 0, 3, 4, 9].map(|at| into(at, 4, wrap));
        assert_eq!(at(TextureWrapMode::ClampToEdge), [0, 0, 0, 3, 3, 3]);
        assert_eq!(at(TextureWrapMode::Repeat), [1, 3, 0, 3, 0, 1]);
        assert_eq!(at(TextureWrapMode::MirroredRepeat), [2, 0, 0, 3, 3, 1]);
    }

    #[test]
    fn threads_leave_no_seam() {
        // the same picture filled by one thread and by several
        let mut canvas = canvas();
        let size = [900, 700];
        let mut mesh = Mesh::default();
        for i in 0..90u32 {
            let turn = i as f32 * 0.7;
            let point = |angle: f32, far: f32| corner(450.0 + far * angle.cos() * 1.2, 350.0 + far * angle.sin(), Color32::from_rgba_premultiplied((i * 2) as u8, 60, 90, 120));
            mesh.vertices.extend([point(turn, 340.0), point(turn + 2.0, 300.0 - i as f32), point(turn + 4.1, 120.0)]);
            mesh.indices.extend([3 * i, 3 * i + 1, 3 * i + 2]);
        }
        mesh.vertices[4].color = Color32::WHITE;
        let clip_rect = Rect::from_min_max(pos2(3.0, 2.0), pos2(880.0, 690.0));
        let parts = [ClippedPrimitive { clip_rect, primitive: Primitive::Mesh(mesh) }];
        canvas.clear(size, Color32::BLACK);
        canvas.paint(&parts, 1.0);
        let mut alone = vec![Color32::BLACK; size[0] * size[1]];
        Band { pixels: &mut alone, wide: size[0], top: 0 }.paint(&parts, &canvas.textures, 1.0);
        assert!(alone.iter().filter(|pixel| **pixel != Color32::BLACK).count() > 100_000);
        // the slopes of colours are counted from another row, which may round differently
        let near = |a: Color32, b: Color32| a.to_array().iter().zip(b.to_array()).all(|(a, b)| a.abs_diff(b) <= 1);
        assert!(alone.iter().zip(&canvas.picture().pixels).all(|(a, b)| near(*a, *b)));
    }

    #[test]
    fn huge_and_empty_shapes_do_no_harm() {
        let mut canvas = canvas();
        let mut mesh = Mesh::default();
        mesh.vertices.extend([
            corner(-1.0e30, -1.0e30, Color32::WHITE),
            corner(1.0e30, -1.0e30, Color32::WHITE),
            corner(0.0, f32::INFINITY, Color32::WHITE),
            corner(3.0, 3.0, Color32::RED),
            corner(f32::NAN, 3.0, Color32::RED),
        ]);
        mesh.indices.extend([0, 1, 2, 3, 3, 3, 3, 4, 0]);
        draw(&mut canvas, mesh);
        assert_eq!(canvas.picture()[(20, 15)], Color32::WHITE);
        canvas.clear([0, 0], Color32::BLACK);
        draw(&mut canvas, Mesh::default());
    }
}
