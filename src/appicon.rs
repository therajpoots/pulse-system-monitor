//! Pictures of programs for lists (processes, traffic, startup, blocked programs). Each picture
//! comes from the program file itself, is read once on a short-lived worker thread and then
//! lives in one shared texture. Nothing here runs before a list with pictures is on screen.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use egui::{pos2, vec2, Align2, Color32, ColorImage, Context, FontId, Rect, TextureHandle, TextureOptions, Ui};

use crate::icons::{self, Icon};
use crate::sources::win;
use crate::theme::*;

/// Side of a picture as Windows hands it out, before it is made small.
const RAW: usize = 48;
/// The shared texture holds `SIDE` x `SIDE` pictures of `CELL` pixels.
const CELL: usize = 32;
const SIDE: usize = 16;
/// Ended processes are forgotten when this many have been seen.
const MOST_PROCESSES: usize = 2000;

#[derive(Clone, PartialEq)]
enum Path {
    Asked,
    Unknown,
    At(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Picture {
    Asked,
    None,
    /// Place in the shared texture.
    Cell(usize),
}

enum Job {
    Process(u32),
    File(String),
    Large(String),
}

#[derive(Default)]
struct Store {
    /// Program file by process id; the name tells a reused id apart.
    paths: HashMap<u32, (String, Path)>,
    pictures: HashMap<String, Picture>,
    /// Pixels a small picture has per side on this screen.
    side: usize,
    sheet: Option<TextureHandle>,
    used: usize,
    /// The one large picture of the detail panel.
    large: Option<(String, Option<TextureHandle>)>,
    queue: VecDeque<Job>,
    working: bool,
}

fn store() -> &'static Mutex<Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn key(path: &str) -> String {
    path.to_lowercase()
}

/// Program file of a process, once it is known. Windows hides it for a few of its own.
pub fn path_of(ctx: &Context, pid: u32, name: &str) -> Option<String> {
    let mut store = store().lock().ok()?;
    match store.path(pid, name) {
        Path::At(path) => Some(path),
        Path::Asked => {
            store.start(ctx);
            None
        }
        Path::Unknown => None,
    }
}

/// The program files behind these processes, each once.
pub fn files_of<'a>(ctx: &Context, processes: impl Iterator<Item = (u32, &'a str)>) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for path in processes.filter_map(|(pid, name)| path_of(ctx, pid, name)) {
        if !files.iter().any(|known| known.eq_ignore_ascii_case(&path)) {
            files.push(path);
        }
    }
    files
}

/// The picture of the program behind a process. `ink` is `Color32::WHITE`, or see-through for
/// something that is paused or gone.
pub fn draw_process(ui: &Ui, rect: Rect, pid: u32, name: &str, ink: Color32) {
    let Ok(mut store) = store().lock() else { return };
    let path = store.path(pid, name);
    let cell = match &path {
        Path::At(path) => store.cell(path),
        _ => None,
    };
    let sheet = store.sheet.as_ref().map(|s| s.id());
    let side = store.side(ui.ctx());
    store.start(ui.ctx());
    drop(store);
    let windows = matches!(&path, Path::At(p) if in_windows(p)) || path == Path::Unknown;
    draw(ui, rect, cell.zip(sheet), side, name, windows, ink);
}

/// The picture of a program file.
pub fn draw_file(ui: &Ui, rect: Rect, path: &str, name: &str) {
    let Ok(mut store) = store().lock() else { return };
    let cell = store.cell(path);
    let sheet = store.sheet.as_ref().map(|s| s.id());
    let side = store.side(ui.ctx());
    store.start(ui.ctx());
    drop(store);
    draw(ui, rect, cell.zip(sheet), side, name, in_windows(path), Color32::WHITE);
}

/// The picture of a program file in full size, for the head of a detail panel.
pub fn draw_large(ui: &Ui, rect: Rect, path: &str, name: &str, ink: Color32) {
    let mut picture = None;
    if !path.is_empty() {
        if let Ok(mut store) = store().lock() {
            let wanted = key(path);
            match &store.large {
                Some((of, texture)) if *of == wanted => picture = texture.as_ref().map(|t| t.id()),
                _ => {
                    store.large = Some((wanted, None));
                    store.queue.push_back(Job::Large(path.to_owned()));
                    store.start(ui.ctx());
                }
            }
        }
    }
    match picture {
        Some(id) => {
            ui.painter().image(id, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), ink);
        }
        None => letter(ui, rect, name, path.is_empty() || in_windows(path), ink),
    }
}

fn in_windows(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.get(1..).is_some_and(|p| p.starts_with(":\\windows\\"))
}

fn draw(ui: &Ui, rect: Rect, picture: Option<(usize, egui::TextureId)>, side: usize, name: &str, windows: bool, ink: Color32) {
    match picture {
        Some((cell, sheet)) => {
            let whole = (SIDE * CELL) as f32;
            let at = vec2((cell % SIDE * CELL) as f32, (cell / SIDE * CELL) as f32);
            let uv = Rect::from_min_size((at / whole).to_pos2(), vec2(side as f32, side as f32) / whole);
            ui.painter().image(sheet, rect, uv, ink);
        }
        None => letter(ui, rect, name, windows, ink),
    }
}

/// Stands in for a program without a picture: the Windows sign for parts of Windows, else the
/// first letter of its name.
fn letter(ui: &Ui, rect: Rect, name: &str, windows: bool, ink: Color32) {
    let fade = ink.a() as f32 / 255.0;
    let painter = ui.painter();
    if windows {
        icons::draw(painter, rect.shrink(rect.width() * 0.12), Icon::Windows, DIM().gamma_multiply(fade));
        return;
    }
    // the same program always gets the same colour
    let sum = name.bytes().fold(7u32, |sum, b| sum.wrapping_mul(31).wrapping_add(b.to_ascii_lowercase() as u32));
    let color = [BLUE, PURPLE, TEAL, AMBER, PINK, CYAN][sum as usize % 6];
    painter.rect_filled(rect, rect.width() * 0.24, color.gamma_multiply(0.22 * fade));
    if let Some(first) = name.chars().find(|c| c.is_alphanumeric()) {
        let size = (rect.height() * 0.64).round();
        painter.text(rect.center(), Align2::CENTER_CENTER, first.to_uppercase().to_string(), FontId::proportional(size), color.gamma_multiply(fade));
    }
}

impl Store {
    fn side(&mut self, ctx: &Context) -> usize {
        if self.side == 0 {
            // lists show the pictures 16 points large
            self.side = ((16.0 * ctx.pixels_per_point()).round() as usize).clamp(16, CELL);
        }
        self.side
    }

    fn path(&mut self, pid: u32, name: &str) -> Path {
        if let Some((known, path)) = self.paths.get(&pid) {
            if known == name {
                return path.clone();
            }
        }
        if self.paths.len() >= MOST_PROCESSES {
            self.paths.clear();
        }
        self.paths.insert(pid, (name.to_owned(), Path::Asked));
        self.queue.push_back(Job::Process(pid));
        Path::Asked
    }

    fn cell(&mut self, path: &str) -> Option<usize> {
        if path.is_empty() {
            return None;
        }
        let key = key(path);
        match self.pictures.get(&key) {
            Some(Picture::Cell(cell)) => Some(*cell),
            Some(_) => None,
            None => {
                self.pictures.insert(key, Picture::Asked);
                self.queue.push_back(Job::File(path.to_owned()));
                None
            }
        }
    }

    /// Starts the worker when there is something to read and none is running.
    fn start(&mut self, ctx: &Context) {
        if self.queue.is_empty() || self.working {
            return;
        }
        self.side(ctx);
        let ctx = ctx.clone();
        self.working = std::thread::Builder::new().name("program pictures".to_owned()).spawn(move || work(ctx)).is_ok();
    }
}

fn work(ctx: Context) {
    let mut since = 0;
    loop {
        let (job, side) = {
            let Ok(mut store) = store().lock() else { return };
            match store.queue.pop_front() {
                Some(job) => (job, store.side),
                None => {
                    store.working = false;
                    break;
                }
            }
        };
        match job {
            Job::Process(pid) => {
                let path = win::process_image_name(pid).map(Path::At).unwrap_or(Path::Unknown);
                if let Ok(mut store) = store().lock() {
                    if let Some(entry) = store.paths.get_mut(&pid) {
                        entry.1 = path;
                    }
                }
            }
            Job::File(path) => {
                let small = extract(&path).map(|raw| shrink(&raw, RAW, side));
                if let Ok(mut store) = store().lock() {
                    let picture = small.and_then(|pixels| store.put(&ctx, pixels, side)).map(Picture::Cell).unwrap_or(Picture::None);
                    store.pictures.insert(key(&path), picture);
                }
            }
            Job::Large(path) => {
                let texture = extract(&path).map(|pixels| ctx.load_texture("program", ColorImage { size: [RAW, RAW], pixels }, TextureOptions::LINEAR));
                if let Ok(mut store) = store().lock() {
                    let wanted = key(&path);
                    if let Some((_, slot)) = store.large.as_mut().filter(|(of, _)| *of == wanted) {
                        *slot = texture;
                    }
                }
            }
        }
        since += 1;
        if since % 24 == 0 {
            ctx.request_repaint();
        }
    }
    ctx.request_repaint();
}

impl Store {
    fn put(&mut self, ctx: &Context, pixels: Vec<Color32>, side: usize) -> Option<usize> {
        if self.used >= SIDE * SIDE {
            return None;
        }
        let sheet = self.sheet.get_or_insert_with(|| ctx.load_texture("programs", ColorImage::new([SIDE * CELL, SIDE * CELL], Color32::TRANSPARENT), TextureOptions::LINEAR));
        let cell = self.used;
        self.used += 1;
        sheet.set_partial([cell % SIDE * CELL, cell / SIDE * CELL], ColorImage { size: [side, side], pixels }, TextureOptions::LINEAR);
        Some(cell)
    }
}

/// Averages `from` x `from` pixels down to `to` x `to`, each weighted by the area it covers.
fn shrink(pixels: &[Color32], from: usize, to: usize) -> Vec<Color32> {
    let ratio = from as f32 / to as f32;
    let share = |i: usize, at: usize| -> f32 {
        let (left, right) = (at as f32 * ratio, (at + 1) as f32 * ratio);
        (right.min((i + 1) as f32) - left.max(i as f32)).max(0.0)
    };
    let span = |at: usize| (at as f32 * ratio) as usize..(((at + 1) as f32 * ratio).ceil() as usize).min(from);
    let mut out = Vec::with_capacity(to * to);
    for y in 0..to {
        for x in 0..to {
            let mut sum = [0.0f32; 4];
            for sy in span(y) {
                for sx in span(x) {
                    let weight = share(sy, y) * share(sx, x);
                    for (total, part) in sum.iter_mut().zip(pixels[sy * from + sx].to_array()) {
                        *total += part as f32 * weight;
                    }
                }
            }
            let byte = |v: f32| (v / (ratio * ratio)).round().clamp(0.0, 255.0) as u8;
            out.push(Color32::from_rgba_premultiplied(byte(sum[0]), byte(sum[1]), byte(sum[2]), byte(sum[3])));
        }
    }
    out
}

/// The first icon of a program file as `RAW` x `RAW` pixels.
fn extract(path: &str) -> Option<Vec<Color32>> {
    use windows_sys::Win32::Graphics::Gdi::DeleteObject;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PrivateExtractIconsW, ICONINFO};

    let file = win::wide(path);
    let (mut icon, mut id) = (0isize, 0u32);
    let found = unsafe { PrivateExtractIconsW(file.as_ptr(), 0, RAW as i32, RAW as i32, &mut icon, &mut id, 1, 0) };
    if found == 0 || found == u32::MAX || icon == 0 {
        return None;
    }
    let mut info: ICONINFO = unsafe { std::mem::zeroed() };
    let known = unsafe { GetIconInfo(icon, &mut info) } != 0;
    let color = if known && info.hbmColor != 0 { bitmap(info.hbmColor) } else { None };
    let mask = if known && info.hbmMask != 0 && color.is_some() { bitmap(info.hbmMask) } else { None };
    unsafe {
        if info.hbmColor != 0 {
            DeleteObject(info.hbmColor);
        }
        if info.hbmMask != 0 {
            DeleteObject(info.hbmMask);
        }
        DestroyIcon(icon);
    }
    let color = color?;
    // old icons carry no transparency of their own but a mask: white is see-through
    let own = color.chunks_exact(4).any(|p| p[3] != 0);
    let pixels: Vec<Color32> = color
        .chunks_exact(4)
        .enumerate()
        .map(|(i, p)| {
            let alpha = if own {
                p[3]
            } else if mask.as_ref().is_some_and(|m| m[i * 4] > 127) {
                0
            } else {
                255
            };
            Color32::from_rgba_unmultiplied(p[2], p[1], p[0], alpha)
        })
        .collect();
    pixels.iter().any(|p| p.a() > 0).then_some(pixels)
}

/// Pixels of a bitmap as blue, green, red, alpha from the top row down.
fn bitmap(handle: isize) -> Option<Vec<u8>> {
    use windows_sys::Win32::Graphics::Gdi::{GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};

    let mut header: BITMAPINFO = unsafe { std::mem::zeroed() };
    header.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    header.bmiHeader.biWidth = RAW as i32;
    header.bmiHeader.biHeight = -(RAW as i32);
    header.bmiHeader.biPlanes = 1;
    header.bmiHeader.biBitCount = 32;
    let mut pixels = vec![0u8; RAW * RAW * 4];
    let lines = unsafe {
        let screen = GetDC(0);
        let lines = GetDIBits(screen, handle, 0, RAW as u32, pixels.as_mut_ptr() as *mut std::ffi::c_void, &mut header, DIB_RGB_COLORS);
        ReleaseDC(0, screen);
        lines
    };
    (lines == RAW as i32).then_some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinking_keeps_colour_and_transparency() {
        let mut pixels = vec![Color32::TRANSPARENT; RAW * RAW];
        for y in 0..RAW {
            for x in 0..RAW / 2 {
                pixels[y * RAW + x] = Color32::from_rgb(200, 100, 50);
            }
        }
        for side in [16, 20, 24, 32] {
            let small = shrink(&pixels, RAW, side);
            assert_eq!(small.len(), side * side);
            assert_eq!(small[0], Color32::from_rgb(200, 100, 50), "{side}");
            assert_eq!(small[side - 1], Color32::TRANSPARENT, "{side}");
        }
    }

    #[test]
    fn reads_the_picture_of_explorer() {
        let folder = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
        let pixels = extract(&format!("{folder}\\explorer.exe")).expect("picture");
        assert_eq!(pixels.len(), RAW * RAW);
        let solid = pixels.iter().filter(|p| p.a() > 200).count();
        assert!(solid > RAW * RAW / 5, "{solid} solid pixels");
        assert!(extract("C:\\does not exist.exe").is_none());
    }

    #[test]
    fn parts_of_windows_are_recognised() {
        assert!(in_windows("C:\\Windows\\System32\\svchost.exe"));
        assert!(!in_windows("C:\\Program Files\\Windows\\a.exe"));
        assert!(!in_windows(""));
    }
}
