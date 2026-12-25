//! The picture of a drive: every folder and every big file is a tile as large as the room it
//! takes, folders inside folders. It is worked out once for each reading and size of the page;
//! after that the same finished shapes are only shown again.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use egui::emath::GuiRounding;
use egui::epaint::{Mesh, Tessellator, TextShape, Vertex};
use egui::{pos2, vec2, Color32, FontId, Galley, Painter, Pos2, Rect, Shape, StrokeKind, Vec2};

use crate::diskmap::{Tree, What};
use crate::theme::*;
use crate::widgets::*;

/// Folders inside folders in one picture.
const LEVELS: u8 = 4;
/// What would be smaller than this (in square points) is drawn together as one tile.
const LEAST: f32 = 90.0;
/// The line with the name above what is in a folder.
const HEAD: f32 = 17.0;
/// A folder shows what is in it from this size on.
const OPENS_FROM: Vec2 = vec2(84.0, 52.0);
/// Smaller tiles have square corners; nobody sees the difference.
const ROUND_FROM: f32 = 420.0;
/// Flying into a folder or back out of it takes so many seconds.
const FLIGHT_S: f64 = 0.26;

pub fn color_of(what: What) -> Color32 {
    match what {
        What::Models => NV_GREEN,
        What::Media => PINK,
        What::Pictures => ORANGE,
        What::Archives => AMBER,
        What::Images => CYAN,
        What::Programs => BLUE,
        What::Documents => TEAL,
        What::Data => PURPLE,
        What::Memory => RED,
        What::Other => MUTED(),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Of {
    Folder(u32),
    /// Its place among the biggest files of the tree.
    File(u32),
    /// The small files directly in a folder, and how many.
    Files(u32, u32),
    /// So many things in a folder that are too small for a tile of their own.
    More(u32, u32),
    /// What nobody could read.
    Hidden,
}

#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub rect: Rect,
    pub of: Of,
    pub bytes: u64,
    /// What most of it is.
    pub what: Option<What>,
    /// What is in it follows as tiles of their own.
    pub open: bool,
    depth: u8,
}

// ---- where everything goes ------------------------------------------------------------------

/// Divides an area among weights, the biggest first, into tiles as square as possible
/// (Bruls, Huizing and van Wijk: Squarified treemaps).
fn squares(weights: &[f64], area: Rect) -> Vec<Rect> {
    let total: f64 = weights.iter().sum();
    let mut tiles = Vec::with_capacity(weights.len());
    let mut rest = area;
    let mut left = total;
    while tiles.len() < weights.len() {
        let from = tiles.len();
        let (width, height) = (rest.width().max(0.0) as f64, rest.height().max(0.0) as f64);
        let side = width.min(height);
        if left <= 0.0 || side <= 0.0 {
            tiles.resize(weights.len(), Rect::from_min_size(rest.min, Vec2::ZERO));
            break;
        }
        // points of the area for one unit of weight
        let scale = width * height / left;
        // a row along the short side takes tiles as long as they get squarer
        let (mut to, mut sum, mut worst) = (from, 0.0, f64::INFINITY);
        while to < weights.len() {
            let with = sum + weights[to] * scale;
            let thick = with / side;
            let (big, small) = (weights[from] * scale, weights[to] * scale);
            let ratio = (big / (thick * thick)).max(thick * thick / small.max(1e-9));
            if ratio > worst {
                break;
            }
            (worst, sum, to) = (ratio, with, to + 1);
        }
        let last = to == weights.len();
        let thick = sum / side;
        let upright = width >= height;
        let mut along = 0.0;
        for weight in &weights[from..to] {
            let length = weight * scale / thick;
            let (a, b) = (along as f32, (along + length) as f32);
            tiles.push(if upright {
                Rect::from_min_max(pos2(rest.left(), rest.top() + a), pos2(rest.left() + thick as f32, rest.top() + b))
            } else {
                Rect::from_min_max(pos2(rest.left() + a, rest.top()), pos2(rest.left() + b, rest.top() + thick as f32))
            });
            along += length;
        }
        // rounding errors must not leave a gap at the edges
        let (end, far) = if upright { (rest.bottom(), rest.right()) } else { (rest.right(), rest.bottom()) };
        for (n, tile) in tiles[from..].iter_mut().enumerate() {
            let (max_along, max_across) = if upright { (&mut tile.max.y, &mut tile.max.x) } else { (&mut tile.max.x, &mut tile.max.y) };
            if n + 1 == to - from {
                *max_along = end;
            }
            if last {
                *max_across = far;
            }
        }
        if upright {
            rest.min.x += thick as f32;
        } else {
            rest.min.y += thick as f32;
        }
        left -= weights[from..to].iter().sum::<f64>();
    }
    tiles
}

struct Part {
    of: Of,
    bytes: u64,
    what: Option<What>,
}

struct Laying<'a> {
    tree: &'a Tree,
    /// Folders and the big files directly in them.
    files: HashMap<u32, Vec<u32>>,
    pixels_per_point: f32,
    tiles: Vec<Tile>,
}

impl Laying<'_> {
    /// What is directly in a folder, the biggest first; what gets less than `LEAST` in an area of
    /// this size becomes one part.
    fn parts(&self, folder: u32, area: f32, hidden: u64) -> Vec<Part> {
        let tree = self.tree;
        let own = tree.get(folder);
        let mut parts: Vec<Part> = Vec::new();
        for child in tree.children(folder) {
            let f = tree.get(child);
            if f.bytes == 0 {
                break;
            }
            parts.push(Part { of: Of::Folder(child), bytes: f.bytes, what: f.mostly() });
        }
        let (mut small, mut count) = (own.own, own.own_files);
        for at in self.files.get(&folder).into_iter().flatten() {
            let file = &tree.big[*at as usize];
            small = small.saturating_sub(file.bytes);
            count = count.saturating_sub(1);
            parts.push(Part { of: Of::File(*at), bytes: file.bytes, what: Some(file.what) });
        }
        if small > 0 {
            parts.push(Part { of: Of::Files(folder, count), bytes: small, what: own.mostly() });
        }
        if hidden > 0 {
            parts.push(Part { of: Of::Hidden, bytes: hidden, what: None });
        }
        parts.sort_by_key(|p| Reverse(p.bytes));
        let all: u64 = parts.iter().map(|p| p.bytes).sum();
        let least = all as f64 * LEAST as f64 / area.max(1.0) as f64;
        let shown = parts.iter().take_while(|p| p.bytes as f64 >= least).count();
        if parts.len() - shown > 1 {
            let rest = parts.drain(shown..).map(|p| p.bytes).collect::<Vec<_>>();
            parts.push(Part { of: Of::More(folder, rest.len() as u32), bytes: rest.iter().sum(), what: None });
            parts.sort_by_key(|p| Reverse(p.bytes));
        }
        parts
    }

    fn fill(&mut self, parts: Vec<Part>, area: Rect, depth: u8) {
        let weights: Vec<f64> = parts.iter().map(|p| p.bytes as f64).collect();
        for (part, place) in parts.into_iter().zip(squares(&weights, area)) {
            // a line of the ground between two tiles
            let rect = Rect::from_min_max(place.min, place.max - Vec2::splat(1.0)).round_to_pixels(self.pixels_per_point);
            if rect.width() < 1.0 || rect.height() < 1.0 {
                continue;
            }
            let at = self.tiles.len();
            self.tiles.push(Tile { rect, of: part.of, bytes: part.bytes, what: part.what, open: false, depth });
            let Of::Folder(id) = part.of else { continue };
            if depth >= LEVELS || rect.width() < OPENS_FROM.x || rect.height() < OPENS_FROM.y {
                continue;
            }
            let inner = Rect::from_min_max(rect.min + vec2(3.0, HEAD), rect.max - vec2(2.0, 2.0));
            let inside = self.parts(id, inner.area(), 0);
            if inside.iter().any(|p| matches!(p.of, Of::Folder(_) | Of::File(_))) {
                self.tiles[at].open = true;
                self.fill(inside, inner, depth + 1);
            }
        }
    }
}

/// The tiles of a folder in an area; every tile stands before the ones that lie on it.
/// `hidden` is what else is on the drive.
fn tiles(tree: &Tree, folder: u32, hidden: u64, area: Rect, pixels_per_point: f32) -> Vec<Tile> {
    let mut files: HashMap<u32, Vec<u32>> = HashMap::new();
    for (at, file) in tree.big.iter().enumerate() {
        files.entry(file.folder).or_default().push(at as u32);
    }
    let mut laying = Laying { tree, files, pixels_per_point, tiles: Vec::new() };
    let parts = laying.parts(folder, area.area(), hidden);
    laying.fill(parts, area, 0);
    laying.tiles
}

// ---- the finished picture -------------------------------------------------------------------

/// What a picture was made for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Key {
    pub version: u64,
    pub folder: u32,
    /// Only this kind keeps its colour.
    pub only: Option<What>,
    pub hidden: u64,
    pub size: Vec2,
    pub pixels_per_point: f32,
    pub dark: bool,
}

pub struct Picture {
    pub key: Key,
    area: Rect,
    pub tiles: Vec<Tile>,
    mesh: Arc<Mesh>,
    words: Vec<Shape>,
    /// Letters in the store of egui: another one means that the store was made anew, and the
    /// letters in `words` have to be, too.
    letters: Arc<Galley>,
}

/// Flying into a folder: the picture left behind, and where the smaller of both lies in the
/// larger one.
pub struct Flight {
    left: Arc<Mesh>,
    spot: Rect,
    inward: bool,
    began: f64,
}

fn letters(painter: &Painter) -> Arc<Galley> {
    painter.layout_no_wrap("disk map".to_owned(), FontId::proportional(9.0), Color32::WHITE)
}

impl Picture {
    pub fn new(painter: &Painter, tree: &Tree, key: Key, area: Rect) -> Self {
        let area = Rect::from_min_size(area.min.round_to_pixels(key.pixels_per_point), key.size);
        let tiles = tiles(tree, key.folder, key.hidden, area, key.pixels_per_point);
        let mesh = Arc::new(mesh(painter, &tiles, key.only));
        let words = tiles.iter().flat_map(|t| words(painter, tree, t, key.only)).collect();
        Self { key, area, tiles, mesh, words, letters: letters(painter) }
    }

    /// Whether it can be shown again.
    pub fn serves(&self, painter: &Painter, key: &Key) -> bool {
        self.key == *key && Arc::ptr_eq(&self.letters, &letters(painter))
    }

    /// The page was scrolled or moved.
    pub fn move_to(&mut self, to: Pos2) {
        let by = to.round_to_pixels(self.key.pixels_per_point) - self.area.min;
        if by == Vec2::ZERO {
            return;
        }
        self.area = self.area.translate(by);
        self.tiles.iter_mut().for_each(|t| t.rect = t.rect.translate(by));
        self.words.iter_mut().for_each(|w| w.translate(by));
        Arc::make_mut(&mut self.mesh).translate(by);
    }

    /// The tile under the pointer, the uppermost one.
    pub fn at(&self, point: Pos2) -> Option<&Tile> {
        self.tiles.iter().rev().find(|t| t.rect.contains(point))
    }

    pub fn spot_of(&self, folder: u32) -> Option<Rect> {
        self.tiles.iter().find(|t| t.of == Of::Folder(folder)).map(|t| t.rect)
    }

    /// Leaves for a folder shown in this picture.
    pub fn into_folder(&self, folder: u32, time: f64) -> Option<Flight> {
        let spot = self.spot_of(folder)?;
        Some(Flight { left: Arc::clone(&self.mesh), spot, inward: true, began: time })
    }

    /// Comes out of the folder that the picture `left` showed; this one shows it as a tile.
    pub fn out_of(&self, left: &Picture, time: f64) -> Option<Flight> {
        let spot = self.spot_of(left.key.folder)?;
        Some(Flight { left: Arc::clone(&left.mesh), spot, inward: false, began: time })
    }

    /// Shows it; false when the flight is over.
    pub fn draw(&self, painter: &Painter, flight: Option<&Flight>, time: f64) -> bool {
        let painter = painter.with_clip_rect(self.area.intersect(painter.clip_rect()));
        let part = flight.map_or(1.0, |f| ((time - f.began) / FLIGHT_S).clamp(0.0, 1.0));
        let Some(flight) = flight.filter(|_| part < 1.0) else {
            painter.add(Shape::Mesh(Arc::clone(&self.mesh)));
            painter.extend(self.words.iter().cloned());
            return false;
        };
        let eased = 1.0 - (1.0 - part as f32).powi(3);
        let inner = |t: f32| Rect::from_min_max(flight.spot.min.lerp(self.area.min, t), flight.spot.max.lerp(self.area.max, t));
        if flight.inward {
            let frame = inner(eased);
            painter.add(moved(&flight.left, flight.spot, frame, 1.0));
            painter.add(moved(&self.mesh, self.area, frame, eased));
        } else {
            let frame = inner(1.0 - eased);
            painter.add(moved(&self.mesh, flight.spot, frame, 1.0));
            painter.add(moved(&flight.left, self.area, frame, 1.0 - eased));
        }
        let mut late = painter.clone();
        late.multiply_opacity(((eased - 0.7) / 0.3).clamp(0.0, 1.0));
        late.extend(self.words.iter().cloned());
        true
    }
}

/// A mesh whose rectangle `from` is stretched to `to`.
fn moved(mesh: &Mesh, from: Rect, to: Rect, opacity: f32) -> Shape {
    let scale = to.size() / from.size().max(Vec2::splat(1.0));
    let place = |p: Pos2| to.min + (p - from.min) * scale;
    let vertices = mesh.vertices.iter().map(|v| Vertex { pos: place(v.pos), uv: v.uv, color: v.color.gamma_multiply(opacity) }).collect();
    Shape::Mesh(Arc::new(Mesh { indices: mesh.indices.clone(), vertices, texture_id: mesh.texture_id }))
}

/// Is this tile one of those that keep their colour?
fn stays(tile: &Tile, only: Option<What>) -> bool {
    only.is_none() || tile.what == only
}

fn fill_of(tile: &Tile, only: Option<What>) -> Color32 {
    let color = tile.what.map_or(MUTED(), color_of);
    let share = match (tile.open, dark()) {
        (true, _) => 0.13 + 0.03 * tile.depth as f32,
        (false, true) => 0.44,
        (false, false) => 0.36,
    };
    let share = match tile.of {
        Of::Hidden | Of::More(..) | Of::Files(..) => share * 0.6,
        _ => share,
    };
    lerp_color(CARD(), color, if stays(tile, only) { share } else { share * 0.22 })
}

fn mesh(painter: &Painter, tiles: &[Tile], only: Option<What>) -> Mesh {
    let ctx = painter.ctx();
    let font_image = ctx.fonts(|f| f.font_image_size());
    let mut pen = Tessellator::new(ctx.pixels_per_point(), ctx.tessellation_options(|o| *o), font_image, Vec::new());
    let mut mesh = Mesh::default();
    for tile in tiles {
        let from = mesh.vertices.len();
        let fill = fill_of(tile, only);
        if tile.rect.area() < ROUND_FROM {
            mesh.add_colored_rect(tile.rect, fill);
        } else {
            pen.tessellate_shape(Shape::rect_filled(tile.rect, 3.0, fill), &mut mesh);
        }
        // a little light from above
        for v in &mut mesh.vertices[from..] {
            let down = ((v.pos.y - tile.rect.top()) / tile.rect.height()).clamp(0.0, 1.0);
            let light = 1.12 - 0.24 * down;
            let [r, g, b, a] = v.color.to_array();
            let lit = |c: u8| ((c as f32 * light).round() as u8).min(a);
            v.color = Color32::from_rgba_premultiplied(lit(r), lit(g), lit(b), a);
        }
    }
    mesh
}

/// Name of a tile.
pub fn name_of(tree: &Tree, of: Of) -> String {
    match of {
        Of::Folder(id) => tree.name(id).to_owned(),
        Of::File(at) => tree.big.get(at as usize).map(|f| f.name.to_string()).unwrap_or_default(),
        Of::Files(_, 1) => "1 small file".to_owned(),
        Of::Files(_, count) => format!("{} small files", group_thousands(count as u64)),
        Of::More(_, count) => format!("{} more", group_thousands(count as u64)),
        Of::Hidden => "not readable".to_owned(),
    }
}

/// Name and size on a tile, as far as there is room.
fn words(painter: &Painter, tree: &Tree, tile: &Tile, only: Option<What>) -> Vec<Shape> {
    let rect = tile.rect;
    let room = rect.width() - 9.0;
    if room < 20.0 || rect.height() < 13.0 {
        return Vec::new();
    }
    let ink = if stays(tile, only) { TEXT() } else { DIM() };
    let soft = lerp_color(ink, CARD(), 0.28);
    let mut shapes = Vec::new();
    let mut write = |text: String, font: FontId, ink: Color32, at: Pos2, right: bool| {
        let galley = painter.layout_no_wrap(text, font, ink);
        let size = galley.size();
        let at = pos2(if right { at.x - size.x } else { at.x }, at.y - size.y / 2.0).round_to_pixels(painter.ctx().pixels_per_point());
        shapes.push(Shape::Text(TextShape::new(at, galley, ink)));
        size.x
    };
    let name = name_of(tree, tile.of);
    let left = rect.left() + 5.0;
    if tile.open {
        let (shown, font) = fit_text(painter, &name, 10.5, 9.0, room, ink);
        let middle = rect.top() + HEAD / 2.0 + 0.5;
        let taken = write(shown, font, ink, pos2(left, middle), false);
        if room - taken > 64.0 {
            write(fmt_bytes(tile.bytes), FontId::proportional(9.5), soft, pos2(rect.right() - 5.0, middle), true);
        }
        return shapes;
    }
    let size = match (rect.width(), rect.height()) {
        (w, h) if w > 190.0 && h > 96.0 => 14.0,
        (w, h) if w > 96.0 && h > 46.0 => 12.0,
        _ => 10.0,
    };
    let line = size * 1.32;
    let two = rect.height() > line * 2.0 + 5.0;
    let top = rect.top() + if two { 4.0 + line / 2.0 } else { rect.height().min(line + 8.0) / 2.0 };
    let (shown, font) = fit_text(painter, &name, size, 9.0, room, ink);
    write(shown, font, ink, pos2(left, top), false);
    if two {
        let (shown, font) = fit_text(painter, &fmt_bytes(tile.bytes), size * 0.88, 8.5, room, soft);
        write(shown, font, soft, pos2(left, top + line * 0.98), false);
    }
    shapes
}

/// A frame around a tile: the pointer is on it, or somebody chose it.
pub fn frame(painter: &Painter, tile: &Tile, chosen: bool) {
    let light = if dark() { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(10) };
    painter.rect_filled(tile.rect, 3.0, light);
    let ink = if chosen { accent() } else { lerp_color(CARD(), TEXT(), 0.85) };
    painter.rect_stroke(tile.rect, 3.0, stroke(if chosen { 2.0 } else { 1.4 }, ink), StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diskmap::tests::small_drive;

    fn area() -> Rect {
        Rect::from_min_size(pos2(10.0, 20.0), vec2(600.0, 400.0))
    }

    #[test]
    fn tiles_fill_the_area_by_weight() {
        let weights = [600.0, 300.0, 200.0, 100.0, 60.0, 40.0, 20.0, 3.0, 1.0];
        let total: f64 = weights.iter().sum();
        let tiles = squares(&weights, area());
        assert_eq!(tiles.len(), weights.len());
        for (weight, tile) in weights.iter().zip(&tiles) {
            let wanted = area().area() as f64 * weight / total;
            assert!((tile.area() as f64 - wanted).abs() < 2.0, "{weight}: {} instead of {wanted}", tile.area());
            assert!(area().expand(0.01).contains_rect(*tile));
        }
        for (n, a) in tiles.iter().enumerate() {
            for b in &tiles[n + 1..] {
                let both = a.intersect(*b);
                assert!(both.width() < 0.01 || both.height() < 0.01, "{a:?} lies on {b:?}");
            }
        }
        // the big ones are nearly square
        assert!(tiles[..4].iter().all(|t| (t.width() / t.height()).max(t.height() / t.width()) < 3.0));
    }

    #[test]
    fn odd_weights() {
        assert!(squares(&[], area()).is_empty());
        assert_eq!(squares(&[5.0], area()), [area()]);
        assert_eq!(squares(&[0.0, 0.0], area()).len(), 2);
        let flat = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 0.0));
        assert_eq!(squares(&[3.0, 2.0], flat).len(), 2);
        let many = vec![1.0; 5000];
        assert_eq!(squares(&many, area()).len(), 5000);
    }

    #[test]
    fn folders_lie_in_folders() {
        let tree = small_drive();
        let tiles = tiles(&tree, 0, 50 << 20, area(), 1.0);
        let of = |of: Of| tiles.iter().find(|t| t.of == of).unwrap_or_else(|| panic!("{of:?} is missing"));
        let (users, windows, me) = (of(Of::Folder(1)), of(Of::Folder(2)), of(Of::Folder(3)));
        assert!(users.open && me.open);
        assert!(users.rect.contains_rect(me.rect) && !windows.rect.intersects(me.rect));
        assert!(users.rect.area() > windows.rect.area());
        assert_eq!(of(Of::Hidden).bytes, 50 << 20);
        let film = tree.big.iter().position(|f| &*f.name == "film.mp4").unwrap() as u32;
        assert!(me.rect.contains_rect(of(Of::File(film)).rect));
        // the one with the pointer on it is the uppermost
        let first = |rect: Rect| tiles.iter().rev().find(|t| t.rect.contains(rect.center())).unwrap().of;
        assert_eq!(first(of(Of::File(film)).rect), Of::File(film));
    }

    #[test]
    fn small_things_go_together() {
        let tree = small_drive();
        // so small that only the biggest file is worth a tile
        let tiny = Rect::from_min_size(Pos2::ZERO, vec2(16.0, 16.0));
        let tiles = tiles(&tree, 0, 0, tiny, 1.0);
        assert!(tiles.iter().any(|t| matches!(t.of, Of::More(0, 2))), "{tiles:?}");
    }
}
