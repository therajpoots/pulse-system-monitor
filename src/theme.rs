//! Palette (dark / light), accent, units and animation switches.
//! Neutral colours are functions so the theme can change at runtime.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use egui::{Color32, FontId, Stroke};

static ACCENT: AtomicU32 = AtomicU32::new(0x76B900);
static ANIMATIONS: AtomicBool = AtomicBool::new(true);
static FAHRENHEIT: AtomicBool = AtomicBool::new(false);
static BITS: AtomicBool = AtomicBool::new(true);
static DARK: AtomicBool = AtomicBool::new(true);
static TEXTURE: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub border: Color32,
    pub card: Color32,
    pub card_border: Color32,
    pub track: Color32,
    pub hover: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub dim: Color32,
    pub chart_bg: Color32,
    pub grid: Color32,
    pub shadow: Color32,
}

const DARK_PALETTE: Palette = Palette {
    bg: Color32::from_rgb(9, 11, 17),
    border: Color32::from_rgb(44, 51, 68),
    card: Color32::from_rgb(19, 23, 33),
    card_border: Color32::from_rgb(50, 58, 78),
    track: Color32::from_rgb(30, 35, 47),
    hover: Color32::from_rgb(44, 50, 66),
    text: Color32::from_rgb(234, 238, 246),
    muted: Color32::from_rgb(143, 152, 172),
    dim: Color32::from_rgb(112, 121, 141),
    chart_bg: Color32::from_rgb(13, 16, 23),
    grid: Color32::from_rgba_premultiplied(20, 23, 31, 0),
    shadow: Color32::from_rgba_premultiplied(0, 0, 0, 0),
};

const LIGHT_PALETTE: Palette = Palette {
    bg: Color32::from_rgb(244, 242, 251),
    border: Color32::from_rgb(222, 219, 238),
    card: Color32::from_rgb(255, 255, 255),
    card_border: Color32::from_rgb(234, 231, 245),
    track: Color32::from_rgb(236, 234, 246),
    hover: Color32::from_rgb(230, 227, 245),
    text: Color32::from_rgb(31, 35, 53),
    muted: Color32::from_rgb(107, 113, 135),
    dim: Color32::from_rgb(122, 128, 150),
    chart_bg: Color32::from_rgb(249, 248, 253),
    grid: Color32::from_rgba_premultiplied(2, 2, 4, 18),
    shadow: Color32::from_rgba_premultiplied(0, 0, 0, 18),
};

pub fn set_dark(dark: bool) {
    DARK.store(dark, Ordering::Relaxed);
}
pub fn dark() -> bool {
    LOOK.get().unwrap_or_else(|| DARK.load(Ordering::Relaxed))
}
pub fn set_texture(on: bool) {
    TEXTURE.store(on, Ordering::Relaxed);
}
pub fn texture() -> bool {
    TEXTURE.load(Ordering::Relaxed)
}
pub fn palette() -> Palette {
    if dark() {
        DARK_PALETTE
    } else {
        LIGHT_PALETTE
    }
}

/// Widget-window look: background override (packed RGB, 0xFFFFFFFF = none) and surface alpha (0..=255).
static SURFACE_BG: AtomicU32 = AtomicU32::new(0xFFFF_FFFF);
static SURFACE_ALPHA: AtomicU32 = AtomicU32::new(255);

/// Sets the widget window's background / opacity while its frame is painted; `None` = the theme colour.
/// With a colour of its own it is dark or light as that colour is, whatever the other windows are.
pub fn set_surface(bg: Option<[u8; 3]>, opacity: f32) {
    LOOK.set(bg.map(|[r, g, b]| !crate::ink::is_light(Color32::from_rgb(r, g, b))));
    SURFACE_BG.store(bg.map(|c| (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).unwrap_or(0xFFFF_FFFF), Ordering::Relaxed);
    SURFACE_ALPHA.store((opacity.clamp(0.0, 1.0) * 255.0) as u32, Ordering::Relaxed);
}

/// The window that is being drawn has a background colour of the user's own.
pub fn own_surface() -> bool {
    SURFACE_BG.load(Ordering::Relaxed) != 0xFFFF_FFFF
}

pub fn reset_surface() {
    LOOK.set(None);
    SURFACE_BG.store(0xFFFF_FFFF, Ordering::Relaxed);
    SURFACE_ALPHA.store(255, Ordering::Relaxed);
}

fn with_surface_alpha(c: Color32) -> Color32 {
    let a = SURFACE_ALPHA.load(Ordering::Relaxed);
    if a >= 255 {
        c
    } else {
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a as u8)
    }
}

#[allow(non_snake_case)]
pub fn BG() -> Color32 {
    let bg = SURFACE_BG.load(Ordering::Relaxed);
    if bg != 0xFFFF_FFFF {
        return with_surface_alpha(Color32::from_rgb((bg >> 16) as u8, (bg >> 8) as u8, bg as u8));
    }
    with_surface_alpha(palette().bg)
}
#[allow(non_snake_case)]
pub fn BORDER() -> Color32 {
    palette().border
}
#[allow(non_snake_case)]
pub fn CARD() -> Color32 {
    let bg = SURFACE_BG.load(Ordering::Relaxed);
    if bg != 0xFFFF_FFFF {
        // cards sit a little lighter / darker than a custom background
        let base = Color32::from_rgb((bg >> 16) as u8, (bg >> 8) as u8, bg as u8);
        let lift = |v: u8| if base.r() as u32 + base.g() as u32 + base.b() as u32 > 384 { v.saturating_sub(14) } else { v.saturating_add(12) };
        return with_surface_alpha(Color32::from_rgb(lift(base.r()), lift(base.g()), lift(base.b())));
    }
    with_surface_alpha(palette().card)
}
#[allow(non_snake_case)]
pub fn CARD_BORDER() -> Color32 {
    palette().card_border
}
#[allow(non_snake_case)]
pub fn TRACK() -> Color32 {
    palette().track
}
#[allow(non_snake_case)]
pub fn HOVER() -> Color32 {
    palette().hover
}
#[allow(non_snake_case)]
pub fn TEXT() -> Color32 {
    palette().text
}
#[allow(non_snake_case)]
pub fn MUTED() -> Color32 {
    palette().muted
}
#[allow(non_snake_case)]
pub fn DIM() -> Color32 {
    palette().dim
}
pub fn chart_bg() -> Color32 {
    palette().chart_bg
}
pub fn grid_color() -> Color32 {
    palette().grid
}
/// Raises (dark theme) or shades (light theme) whatever is below: 4 = a resting button or a
/// row, 14 = under the mouse, 40 and more = lines and handles.
pub fn faint(strength: u8) -> Color32 {
    let s = 10.0 + 1.6 * strength as f32;
    if dark() {
        // light added to the background, a little blue like the cards
        Color32::from_rgba_premultiplied((s * 0.88) as u8, (s * 0.97) as u8, (s * 1.2).min(255.0) as u8, 0)
    } else {
        let a = (s / 255.0).min(1.0);
        Color32::from_rgba_premultiplied((31.0 * a) as u8, (35.0 * a) as u8, (53.0 * a) as u8, s as u8)
    }
}

// semantic colours, the same in both themes; letters get a deeper shade on white (`ink`)
pub const NV_GREEN: Color32 = Color32::from_rgb(118, 185, 0);
pub const GREEN: Color32 = Color32::from_rgb(52, 178, 92);
pub const BLUE: Color32 = Color32::from_rgb(78, 146, 255);
pub const PURPLE: Color32 = Color32::from_rgb(152, 104, 255);
pub const AMBER: Color32 = Color32::from_rgb(222, 165, 40);
pub const ORANGE: Color32 = Color32::from_rgb(243, 120, 44);
pub const RED: Color32 = Color32::from_rgb(236, 72, 72);
pub const CYAN: Color32 = Color32::from_rgb(40, 191, 214);
pub const PINK: Color32 = Color32::from_rgb(255, 98, 164);
pub const TEAL: Color32 = Color32::from_rgb(40, 184, 150);

pub fn set_accent(rgb: [u8; 3]) {
    ACCENT.store((rgb[0] as u32) << 16 | (rgb[1] as u32) << 8 | rgb[2] as u32, Ordering::Relaxed);
}
/// User-selectable accent colour.
pub fn accent() -> Color32 {
    let v = ACCENT.load(Ordering::Relaxed);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
pub fn set_animations(on: bool) {
    ANIMATIONS.store(on, Ordering::Relaxed);
}
pub fn animations() -> bool {
    ANIMATIONS.load(Ordering::Relaxed) && !STILL.get()
}

thread_local! {
    /// The window that is being drawn is dark (or light), other than the theme.
    static LOOK: Cell<Option<bool>> = const { Cell::new(None) };
    /// The window that is being drawn has a pace of its own (the widget).
    static OWN_PACE: Cell<Option<u32>> = const { Cell::new(None) };
    /// The window that is being drawn stands still: a full-screen program needs the graphics card.
    static STILL: Cell<bool> = const { Cell::new(false) };
}
/// Pictures per second of the window that is drawn next, None = like all the others.
pub fn set_own_pace(fps: Option<u32>) {
    OWN_PACE.set(fps);
}
pub fn set_still(on: bool) {
    STILL.set(on);
}

/// No graphics card with OpenGL: the processor fills every pixel.
static BY_CPU: AtomicBool = AtomicBool::new(false);
pub fn set_drawn_by_cpu(on: bool) {
    BY_CPU.store(on, Ordering::Relaxed);
}
pub fn drawn_by_cpu() -> bool {
    BY_CPU.load(Ordering::Relaxed)
}

/// Frames per second of the continuous animations (0 = animations off).
static ANIM_FPS: AtomicU32 = AtomicU32::new(12);
pub fn set_anim_fps(fps: u32) {
    ANIM_FPS.store(fps, Ordering::Relaxed);
}
pub fn anim_fps() -> u32 {
    /// More would keep a processor busy that has to draw everything itself.
    const BY_CPU_MOST: u32 = 5;
    let wanted = if animations() { OWN_PACE.get().unwrap_or_else(|| ANIM_FPS.load(Ordering::Relaxed)) } else { 0 };
    if drawn_by_cpu() { wanted.min(BY_CPU_MOST) } else { wanted }
}
/// Milliseconds between animation frames right now: the configured rate while the
/// window has the focus, a third of it (at least 3 fps) while the user works elsewhere.
/// The widget is there to be seen next to other programs, so it always keeps its rate.
pub fn anim_period_ms(ctx: &egui::Context) -> Option<u64> {
    let fps = anim_fps();
    if fps == 0 {
        return None;
    }
    let focused = OWN_PACE.get().is_some() || ctx.input(|i| i.viewport().focused.unwrap_or(true));
    let fps = if focused { fps } else { (fps / 3).max(3) };
    Some((1000 / fps.clamp(1, 120)) as u64)
}
/// Asks for the next animation frame at the configured rate. Every continuous
/// animation goes through here, so one setting bounds the whole window's redraw rate.
pub fn anim_tick(ctx: &egui::Context) {
    if let Some(ms) = anim_period_ms(ctx) {
        repaint_in(ctx, std::time::Duration::from_millis(ms));
    }
}
/// The next picture after this time. egui itself takes the time one picture is expected to last
/// (a sixtieth of a second) off every wait, so 30 pictures per second would become 60.
pub fn repaint_in(ctx: &egui::Context, wait: std::time::Duration) {
    let taken_off = ctx.input(|i| i.predicted_dt).clamp(0.0, 0.1);
    ctx.request_repaint_after(wait + std::time::Duration::from_secs_f32(taken_off));
}
pub fn set_units(fahrenheit: bool, bits: bool) {
    FAHRENHEIT.store(fahrenheit, Ordering::Relaxed);
    BITS.store(bits, Ordering::Relaxed);
}
pub fn fahrenheit() -> bool {
    FAHRENHEIT.load(Ordering::Relaxed)
}
pub fn bits_per_second() -> bool {
    BITS.load(Ordering::Relaxed)
}
/// Formats a Celsius temperature in the user's unit.
pub fn fmt_temp(celsius: f32, decimals: usize) -> String {
    if fahrenheit() {
        format!("{:.*}°F", decimals, celsius * 9.0 / 5.0 + 32.0)
    } else {
        format!("{:.*}°C", decimals, celsius)
    }
}

pub fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

/// The value, not above `high` and not below `low`. `clamp` ends the program when the two have changed
/// places, as they do in a card that is narrower than what stands in it; here `low` wins.
pub fn between(value: f32, low: f32, high: f32) -> f32 {
    value.min(high).max(low)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()), mix(a.a(), b.a()))
}

/// green → amber → red for "more is worse" quantities (t in 0..1).
pub fn heat_color(t: f32) -> Color32 {
    if t < 0.6 {
        lerp_color(GREEN, AMBER, t / 0.6)
    } else {
        lerp_color(AMBER, RED, (t - 0.6) / 0.4)
    }
}

pub fn temp_color(celsius: f32, hot: f32) -> Color32 {
    heat_color((celsius - 40.0) / (hot - 40.0).max(1.0))
}

/// One dot in the middle of a small image; repeated it is the dotted background.
static DOT: Mutex<Option<(f32, egui::TextureHandle)>> = Mutex::new(None);

/// Dotted background (Phoenix-style), dark theme only. A repeated image: a card of any size
/// costs four corners instead of thousands of circles.
pub fn dot_grid_shape(painter: &egui::Painter, rect: egui::Rect) -> egui::Shape {
    if !texture() || !dark() || !rect.is_positive() {
        return egui::Shape::Noop;
    }
    let scale = painter.ctx().pixels_per_point();
    // whole pixels between two dots, so all of them look the same
    let side = (18.0 * scale).round().clamp(4.0, 200.0);
    let Ok(mut dot) = DOT.lock() else { return egui::Shape::Noop };
    if dot.as_ref().is_none_or(|(made_for, _)| *made_for != scale) {
        let radius = 0.8 * scale;
        let n = side as usize;
        let pixels = (0..n * n)
            .map(|i| {
                let from_middle = egui::vec2((i % n) as f32 + 0.5 - side / 2.0, (i / n) as f32 + 0.5 - side / 2.0).length();
                let cover = (radius + 0.5 - from_middle).clamp(0.0, 1.0);
                Color32::from_rgba_premultiplied((28.0 * cover) as u8, (32.0 * cover) as u8, (42.0 * cover) as u8, 0)
            })
            .collect();
        let options = egui::TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..egui::TextureOptions::LINEAR };
        *dot = Some((scale, painter.ctx().load_texture("dots", egui::ColorImage { size: [n, n], pixels }, options)));
    }
    let Some((_, image)) = dot.as_ref() else { return egui::Shape::Noop };
    let from = (rect.min.to_vec2() * scale).round() / scale;
    let area = egui::Rect::from_min_max(from.to_pos2(), rect.max);
    let mut mesh = egui::Mesh::with_texture(image.id());
    mesh.add_rect_with_uv(area, egui::Rect::from_min_size(egui::Pos2::ZERO, area.size() * scale / side), Color32::WHITE);
    egui::Shape::mesh(mesh)
}

pub fn dot_grid(painter: &egui::Painter, rect: egui::Rect) {
    let shape = dot_grid_shape(painter, rect);
    if !matches!(shape, egui::Shape::Noop) {
        painter.add(shape);
    }
}

/// The fonts of egui with a letter of our own in front: in theirs the G has no bar, so that GPU reads like
/// CPU in small letters. `assets/make_letters.py` draws it.
pub fn fonts() -> egui::FontDefinitions {
    const OURS: &str = "Pulse Letters";
    let mut fonts = egui::FontDefinitions::default();
    let letters = egui::FontData::from_static(include_bytes!("../assets/letters.ttf"));
    fonts.font_data.insert(OURS.to_owned(), std::sync::Arc::new(letters));
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, OURS.to_owned());
    fonts
}

pub fn apply(ctx: &egui::Context) {
    // egui keeps a style for each of the two and would change to its own one with the colours of the system
    ctx.set_theme(if dark() { egui::Theme::Dark } else { egui::Theme::Light });
    let p = palette();
    let mut style = (*ctx.style()).clone();
    style.visuals = if dark() { egui::Visuals::dark() } else { egui::Visuals::light() };
    style.visuals.override_text_color = Some(p.text);
    style.visuals.panel_fill = p.bg;
    style.visuals.window_fill = p.card;
    style.visuals.window_stroke = stroke(1.0, p.border);
    style.visuals.extreme_bg_color = if dark() { Color32::from_rgb(8, 10, 13) } else { Color32::from_rgb(240, 238, 248) };
    style.visuals.selection.bg_fill = accent().gamma_multiply(0.35);
    style.visuals.selection.stroke = stroke(1.0, accent());
    style.visuals.widgets.noninteractive.bg_fill = p.card;
    style.visuals.widgets.noninteractive.bg_stroke = stroke(1.0, p.card_border);
    style.visuals.widgets.inactive.weak_bg_fill = p.track;
    style.visuals.widgets.inactive.bg_fill = p.track;
    style.visuals.widgets.inactive.bg_stroke = stroke(1.0, p.card_border);
    style.visuals.widgets.hovered.weak_bg_fill = p.hover;
    style.visuals.widgets.hovered.bg_fill = p.hover;
    style.visuals.widgets.active.weak_bg_fill = p.hover;
    style.visuals.widgets.active.bg_fill = p.hover;
    for look in [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active, &mut style.visuals.widgets.open] {
        look.corner_radius = egui::CornerRadius::same(6);
    }
    style.visuals.faint_bg_color = faint(6);
    // words inside a line that can be clicked would take the click for themselves
    style.interaction.selectable_labels = false;
    style.spacing.item_spacing = egui::vec2(8.0, 5.0);
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating = true;
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(12.5));
    style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(10.5));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(12.0));
    style.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(11.5));
    style.text_styles.insert(egui::TextStyle::Heading, FontId::proportional(16.0));
    ctx.set_style(style);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The letter of our own has the measures of the one it replaces: no line gets higher, no word longer.
    #[test]
    fn our_letter_moves_nothing() {
        let measures = |definitions: egui::FontDefinitions| -> Vec<(f32, Vec<f32>)> {
            let fonts = egui::epaint::Fonts::new(1.25, 1024, definitions);
            fonts.begin_pass(1.25, 1024);
            let of = |size: f32| {
                let font = FontId::proportional(size);
                (fonts.row_height(&font), "GPU T1200, 2.9 GiB, CPU".chars().map(|letter| fonts.glyph_width(&font, letter)).collect())
            };
            [8.0, 9.5, 10.5, 11.5, 14.0, 18.0, 30.0].map(of).into()
        };
        assert_eq!(measures(fonts()), measures(egui::FontDefinitions::default()));
    }

    /// Where its bar is, the G has ink and the C has none.
    #[test]
    fn a_g_is_no_c() {
        let ink_of = |letter: &str| {
            let picture = crate::offscreen::draw(egui::vec2(60.0, 60.0), 1.0, Color32::BLACK, |ctx| {
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("letter")));
                painter.text(egui::pos2(10.0, 50.0), egui::Align2::LEFT_BOTTOM, letter, FontId::proportional(40.0), Color32::WHITE);
            });
            let size = picture.size[0];
            // the lowest row with ink is the foot of the letter; the bar lies a third of an em above it
            let foot = (0..size).rev().find(|y| (0..size).any(|x| picture.pixels[y * size + x].r() > 60)).unwrap();
            let bar = foot - 13;
            (bar - 2..=bar + 2).map(|y| picture.pixels[y * size + 10 + 16].r()).max().unwrap()
        };
        assert!(ink_of("G") > 150, "{}", ink_of("G"));
        assert!(ink_of("C") < 40, "{}", ink_of("C"));
    }

    #[test]
    fn the_colours_of_the_system_change_nothing() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let wanted = ctx.style();
        for system in [egui::Theme::Light, egui::Theme::Dark] {
            let input = egui::RawInput { system_theme: Some(system), ..Default::default() };
            let mut seen = None;
            let _ = ctx.run(input, |ctx| seen = Some(ctx.style()));
            assert!(seen.is_some_and(|seen| *seen == *wanted), "{system:?}");
        }
    }
}
