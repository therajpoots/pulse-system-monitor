//! The gaming overlay: its rows, its size and place on the screen, and its picture. The picture is
//! drawn here pixel by pixel, so the window over the game (`sources::osd`) and the preview in the
//! settings show exactly the same: a see-through box with text that stays solid and has a dark rim,
//! readable over bright and dark scenes alike.

use egui::epaint::text::Fonts;
use egui::{
    pos2, vec2, Color32, ColorImage, FontId, Id, Mesh, Pos2, Rect, RichText, Sense, Shape, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::chart;
use crate::icons::Icon;
use crate::settings::{self, UserSettings};
use crate::snapshot::{FpsProcess, Snapshot};
use crate::sources::fullscreen;
use crate::theme::*;
use crate::widgets::*;
use crate::{tabs, tabs_fps};

const WIDTH: f32 = 250.0;
const ROW_H: f32 = 22.0;
/// Room above the first and below the last row, together.
const MARGIN: f32 = 14.0;
/// Room left and right of the text.
const SIDE: f32 = 10.0;
/// Space kept clear above the Windows taskbar for the bottom anchors (points).
const TASKBAR: f32 = 40.0;
/// The box lies over games, not over Pulse, so it looks the same in the light and the dark theme.
const GROUND: Color32 = Color32::from_rgb(10, 12, 16);
const LABEL: Color32 = Color32::from_rgb(176, 184, 196);
const FAINT: Color32 = Color32::from_rgb(140, 148, 160);
const PLAIN: Color32 = Color32::from_rgb(236, 239, 245);

/// One line of the overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub color: Color32,
}

impl Row {
    pub fn new(label: &str, value: String, color: Color32) -> Row {
        Row { label: label.to_owned(), value, color }
    }
}

/// How the box looks, apart from what it says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub scale: f32,
    /// Of the background; the text is always solid.
    pub opacity: f32,
    pub accent: Color32,
}

impl Look {
    pub fn of(set: &UserSettings) -> Look {
        Look { scale: set.overlay_scale, opacity: set.overlay_opacity, accent: accent() }
    }
}

// ---- what it says ---------------------------------------------------------------------------

/// The lines with frame rates: one for each watched program that has frames, else one for the main one.
fn frame_rates(snap: &Snapshot, set: &UserSettings) -> Vec<Row> {
    let line = |label: &str, program: &FpsProcess, color: Color32| {
        let rate = tabs_fps::rate(program.fps);
        match program.frame_ms() {
            _ if program.paused.is_some() => Row::new(label, format!("{rate}  paused"), FAINT),
            Some(ms) => Row::new(label, format!("{rate}  {ms:.1}ms"), color),
            None => Row::new(label, rate, color),
        }
    };
    if !snap.fps.running {
        let why = if snap.fps.needs_admin { "needs administrator" } else { "off" };
        return vec![Row::new("FPS", why.to_owned(), FAINT)];
    }
    let watched = tabs_fps::watched_now(snap, set);
    if set.overlay_all_fps && watched.len() > 1 {
        return watched.into_iter().map(|(slot, program)| line(tabs_fps::plain_name(&program.name), program, tabs_fps::COLORS[slot])).collect();
    }
    match tabs_fps::target(snap, set) {
        Some(program) => vec![line("FPS", program, GREEN)],
        None => vec![Row::new("FPS", crate::widgets::dash(), FAINT)],
    }
}

/// Everything the user chose, from the newest readings.
pub fn rows(snap: &Snapshot, set: &UserSettings, utc_offset: i64) -> Vec<Row> {
    let gib = |bytes: u64| bytes as f64 / 1_073_741_824.0;
    let joined = |parts: [Option<String>; 3]| parts.into_iter().flatten().collect::<Vec<_>>().join("  ");
    let gpu = snap.gpus.first();
    let mut rows = Vec::new();
    if set.overlay_on("fps") {
        rows.extend(frame_rates(snap, set));
    }
    if set.overlay_on("lows") {
        let program = tabs_fps::target(snap, set);
        let words = |fps: Option<f32>| fps.map_or_else(|| crate::widgets::dash(), tabs_fps::rate);
        let (one, tenth) = (program.and_then(FpsProcess::low_1pct), program.and_then(FpsProcess::low_01pct));
        let color = if program.is_some_and(|p| p.paused.is_none()) { GREEN } else { FAINT };
        rows.push(Row::new("LOWS", format!("{}  {}", words(one), words(tenth)), color));
    }
    if set.overlay_on("gpu") {
        let watts = gpu.and_then(|gpu| gpu.nvml.as_ref()).and_then(|card| card.power_w);
        let temp = gpu.and_then(tabs::gpu_temp);
        let parts = [Some(opt_pct(gpu.and_then(tabs::gpu_load))), temp.map(|t| fmt_temp(t, 0)), watts.map(|w| format!("{w:.0}W"))];
        rows.push(Row::new("GPU", joined(parts), accent()));
    }
    if let (true, Some(gpu)) = (set.overlay_on("vram"), gpu) {
        let (used, total) = tabs::gpu_vram(gpu);
        rows.push(Row::new("VRAM", format!("{:.1}/{:.1}G", gib(used.unwrap_or(0)), gib(total)), BLUE));
    }
    if set.overlay_on("cpu") {
        let clock = snap.cpu.freq_mhz.map(|mhz| format!("{:.1}GHz", mhz / 1000.0));
        let parts = [Some(opt_pct(snap.cpu.load)), clock, snap.cpu.temp_c.map(|t| fmt_temp(t, 0))];
        rows.push(Row::new("CPU", joined(parts), BLUE));
    }
    if set.overlay_on("ram") {
        rows.push(Row::new("RAM", format!("{:.1}/{:.0}G", gib(snap.mem.used), gib(snap.mem.total)), PURPLE));
    }
    if set.overlay_on("net") {
        let down: f64 = snap.nets.iter().filter_map(|net| net.rx_bps).sum();
        let up: f64 = snap.nets.iter().filter_map(|net| net.tx_bps).sum();
        rows.push(Row::new("NET", format!("{} / {}", fmt_net_rate(down), fmt_net_rate(up)), GREEN));
    }
    if set.overlay_on("ping") {
        rows.push(match snap.net_quality.first() {
            Some(link) => {
                let color = match link.last_ms {
                    Some(ms) if ms < 40.0 => GREEN,
                    Some(ms) if ms < 100.0 => AMBER,
                    _ => RED,
                };
                let answer = link.last_ms.map_or_else(|| "lost".to_owned(), |ms| format!("{ms:.0}ms"));
                Row::new("PING", format!("{answer}  {}%", link.loss_pct.round()), color)
            }
            None => Row::new("PING", crate::widgets::dash(), FAINT),
        });
    }
    if set.overlay_on("clock") {
        rows.push(Row::new("TIME", chart::clock(snap.t_unix, utc_offset, true), PLAIN));
    }
    if rows.is_empty() {
        rows.push(Row::new("PULSE", "nothing chosen".to_owned(), FAINT));
    }
    rows
}

/// Size in points for this many rows.
pub fn size(rows: usize, scale: f32) -> Vec2 {
    vec2(WIDTH, MARGIN + rows.max(1) as f32 * ROW_H) * scale
}

/// Place on the screen (points) for the anchor and its distance, or where the user dragged it to.
pub fn position(set: &UserSettings, screen: Vec2, size: Vec2) -> Pos2 {
    if let Some((x, y)) = set.overlay_custom {
        return pos2(x.clamp(0.0, (screen.x - size.x).max(0.0)), y.clamp(0.0, (screen.y - size.y).max(0.0)));
    }
    let x = match set.overlay_anchor % 3 {
        0 => set.overlay_dx,
        1 => (screen.x - size.x) / 2.0,
        _ => screen.x - size.x - set.overlay_dx,
    };
    let y = match set.overlay_anchor / 3 {
        0 => set.overlay_dy,
        1 => (screen.y - size.y) / 2.0,
        _ => screen.y - size.y - set.overlay_dy - TASKBAR,
    };
    pos2(x.max(0.0), y.max(0.0))
}

// ---- how it looks ---------------------------------------------------------------------------

/// Colour already multiplied with its cover, each part 0..1.
type Pixel = [f32; 4];

/// Lays a colour over a pixel.
fn over(pixel: &mut Pixel, color: Color32, cover: f32) {
    let [red, green, blue, _] = color.to_array().map(|part| part as f32 / 255.0);
    for (below, part) in pixel.iter_mut().zip([red, green, blue, 1.0]) {
        *below = part * cover + *below * (1.0 - cover);
    }
}

/// Text cut to `room` points, with "…" when something is missing.
fn cut(fonts: &Fonts, words: &str, font: &FontId, room: f32) -> String {
    let wide = |words: &str| fonts.layout_no_wrap(words.to_owned(), font.clone(), PLAIN).size().x;
    if wide(words) <= room {
        return words.to_owned();
    }
    let mut kept: Vec<char> = words.chars().collect();
    while kept.pop().is_some() {
        let shorter = format!("{}\u{2026}", kept.iter().collect::<String>().trim_end());
        if wide(&shorter) <= room {
            return shorter;
        }
    }
    String::new()
}

/// One pixel of a letter: where, how much of it is covered, and the colour.
struct Mark {
    x: i32,
    y: i32,
    cover: f32,
    color: Color32,
}

/// The pixels of a line of text whose galley starts at `place` (points).
fn letters(fonts: &Fonts, words: &str, font: &FontId, color: Color32, place: impl Fn(Vec2) -> Pos2, marks: &mut Vec<Mark>) -> f32 {
    let density = fonts.pixels_per_point();
    let galley = fonts.layout_no_wrap(words.to_owned(), font.clone(), color);
    let start = place(galley.size());
    let atlas = fonts.texture_atlas();
    let atlas = atlas.lock();
    let sheet = atlas.image();
    for glyph in galley.rows.iter().flat_map(|row| &row.glyphs) {
        let cut_out = glyph.uv_rect;
        if cut_out.is_nothing() {
            continue;
        }
        let corner = ((start + glyph.pos.to_vec2() + cut_out.offset).to_vec2() * density).round();
        for y in cut_out.min[1]..cut_out.max[1] {
            for x in cut_out.min[0]..cut_out.max[0] {
                let cover = sheet.pixels[y as usize * sheet.size[0] + x as usize];
                if cover > 0.0 {
                    // thin strokes come out a little too weak without this
                    let mark = Mark { x: corner.x as i32 + (x - cut_out.min[0]) as i32, y: corner.y as i32 + (y - cut_out.min[1]) as i32, cover: cover.powf(0.65), color };
                    marks.push(mark);
                }
            }
        }
    }
    start.x
}

/// The finished overlay, one pixel per pixel of a screen with the density of `fonts`.
pub fn picture(fonts: &Fonts, rows: &[Row], look: Look) -> ColorImage {
    let density = fonts.pixels_per_point();
    let (scale, dot) = (look.scale, look.scale * density);
    let extent = (size(rows.len(), scale) * density).round().max(vec2(1.0, 1.0));
    let (width, height) = (extent.x as usize, extent.y as usize);
    let mut pixels: Vec<Pixel> = vec![[0.0; 4]; width * height];

    // the box with round corners and a thin edge
    let (half, radius, line) = (extent / 2.0, 8.0 * dot, dot.max(1.0));
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let from_middle = (vec2((i % width) as f32 + 0.5, (i / width) as f32 + 0.5) - half).abs();
        let past = from_middle - half + Vec2::splat(radius);
        let away = past.max(Vec2::ZERO).length() + past.max_elem().min(0.0) - radius;
        let inside = (0.5 - away).clamp(0.0, 1.0);
        let edge = inside * (away + line + 0.5).clamp(0.0, 1.0);
        over(pixel, GROUND, inside * look.opacity);
        over(pixel, look.accent, edge * 0.6);
    }

    let mut marks = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let middle = (MARGIN / 2.0 + (i as f32 + 0.5) * ROW_H) * scale;
        let right = (WIDTH - SIDE) * scale;
        let mut value_font = FontId::monospace(17.0 * scale);
        let wide = fonts.layout_no_wrap(row.value.clone(), value_font.clone(), PLAIN).size().x;
        let room = (WIDTH - 2.0 * SIDE - 34.0) * scale;
        if wide > room {
            value_font.size = (value_font.size * room / wide).max(11.0 * scale);
        }
        let left = letters(fonts, &row.value, &value_font, row.color, |size| pos2(right - size.x, middle - size.y / 2.0), &mut marks);
        let label_font = FontId::monospace(11.0 * scale);
        let label = cut(fonts, &row.label, &label_font, left - (SIDE + 6.0) * scale);
        letters(fonts, &label, &label_font, LABEL, |size| pos2(SIDE * scale, middle - size.y / 2.0), &mut marks);
    }

    // a dark rim keeps the letters readable where the background is almost clear
    let reach = 1.6 * dot;
    let steps = reach.ceil() as i32;
    let at = |x: i32, y: i32| (x >= 0 && y >= 0 && x < width as i32 && y < height as i32).then(|| y as usize * width + x as usize);
    let mut rim = vec![0.0_f32; pixels.len()];
    for mark in &marks {
        for down in -steps..=steps {
            for along in -steps..=steps {
                let near = (reach + 0.5 - vec2(along as f32, down as f32).length()).clamp(0.0, 1.0);
                if let (true, Some(i)) = (near > 0.0, at(mark.x + along, mark.y + down)) {
                    rim[i] = rim[i].max(mark.cover * near);
                }
            }
        }
    }
    for (pixel, rim) in pixels.iter_mut().zip(&rim) {
        if *rim > 0.0 {
            over(pixel, Color32::BLACK, rim * 0.8);
        }
    }
    for mark in &marks {
        if let Some(i) = at(mark.x, mark.y) {
            over(&mut pixels[i], mark.color, mark.cover);
        }
    }

    let byte = |part: f32| (part * 255.0).round().clamp(0.0, 255.0) as u8;
    let finished = pixels.iter().map(|[red, green, blue, cover]| Color32::from_rgba_premultiplied(byte(*red), byte(*green), byte(*blue), byte(*cover)));
    ColorImage { size: [width, height], pixels: finished.collect() }
}

/// The picture as a texture, made anew only when something in it changed.
fn texture(ui: &Ui, rows: &[Row], look: Look) -> TextureHandle {
    #[derive(Clone)]
    struct Kept {
        rows: Vec<Row>,
        look: Look,
        density: f32,
        texture: TextureHandle,
    }
    let id = Id::new("overlay_picture");
    let density = ui.ctx().pixels_per_point();
    if let Some(kept) = ui.data(|data| data.get_temp::<Kept>(id)) {
        if kept.rows == rows && kept.look == look && kept.density == density {
            return kept.texture;
        }
    }
    let image = ui.fonts(|fonts| picture(fonts, rows, look));
    let texture = ui.ctx().load_texture("overlay", image, TextureOptions::LINEAR);
    ui.data_mut(|data| data.insert_temp(id, Kept { rows: rows.to_vec(), look, density, texture: texture.clone() }));
    texture
}

// ---- settings: position picker + preview ----------------------------------------------------

/// A bright scene, the hardest background for an overlay.
fn scene(painter: &egui::Painter, rect: Rect) {
    let horizon = rect.top() + rect.height() * 0.62;
    let bands = [
        (rect.top(), Color32::from_rgb(98, 152, 214)),
        (horizon, Color32::from_rgb(236, 214, 178)),
        (horizon, Color32::from_rgb(150, 132, 92)),
        (rect.bottom(), Color32::from_rgb(74, 82, 60)),
    ];
    let mut mesh = Mesh::default();
    for (y, color) in bands {
        mesh.colored_vertex(pos2(rect.left(), y), color);
        mesh.colored_vertex(pos2(rect.right(), y), color);
    }
    for first in [0, 4] {
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 2, first + 1, first + 3);
    }
    painter.add(Shape::mesh(mesh));
}

fn image(painter: &egui::Painter, texture: &TextureHandle, rect: Rect) {
    painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
}

/// Miniature of the monitor with nine clickable anchor zones and the overlay
/// drawn where it will appear. Returns true when a setting changed.
pub fn anchor_picker(ui: &mut Ui, set: &mut UserSettings, monitor: Vec2, snap: &Snapshot, utc_offset: i64) -> bool {
    let mut changed = false;
    let width = ui.available_width().clamp(200.0, 420.0);
    let aspect = if monitor.x > 0.0 && monitor.y > 0.0 { monitor.y / monitor.x } else { 9.0 / 16.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, width * aspect), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, if dark() { Color32::from_rgb(18, 22, 30) } else { Color32::from_rgb(222, 224, 236) });
    painter.rect_stroke(rect, 6.0, stroke(1.5, BORDER()), egui::StrokeKind::Inside);
    // taskbar
    let k = rect.width() / monitor.x.max(1.0);
    let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - TASKBAR * k), rect.max);
    painter.rect_filled(bar, 0.0, faint(40));
    // anchor zones
    for i in 0..9 {
        let zone = Rect::from_min_size(
            pos2(rect.left() + (i % 3) as f32 * rect.width() / 3.0, rect.top() + (i / 3) as f32 * rect.height() / 3.0),
            rect.size() / 3.0,
        );
        let resp = ui.interact(zone.shrink(2.0), Id::new("overlay_anchor").with(i), Sense::click());
        let selected = set.overlay_anchor == i && set.overlay_custom.is_none();
        if resp.hovered() {
            painter.rect_filled(zone.shrink(2.0), 4.0, HOVER());
        }
        painter.rect_stroke(zone.shrink(2.0), 4.0, stroke(1.0, if selected { accent() } else { faint(50) }), egui::StrokeKind::Inside);
        if selected {
            painter.rect_filled(zone.shrink(2.0), 4.0, accent().gamma_multiply(0.12));
        }
        if resp.clicked() {
            set.overlay_anchor = i;
            set.overlay_custom = None;
            changed = true;
        }
        resp.on_hover_text(settings::ANCHORS[i]);
    }
    // the overlay where it will be
    let rows = rows(snap, set, utc_offset);
    let size = size(rows.len(), set.overlay_scale);
    let mini = Rect::from_min_size(rect.min + position(set, monitor, size).to_vec2() * k, size * k);
    painter.rect_filled(mini, 2.0, GROUND.gamma_multiply(0.6));
    image(&painter, &texture(ui, &rows, Look::of(set)), mini);
    painter.rect_stroke(mini.expand(1.0), 2.0, stroke(1.0, accent()), egui::StrokeKind::Outside);
    changed
}

/// Whether the overlay can be seen over the last full-screen game, and what helps if it cannot.
pub fn over_games(ui: &mut Ui, set: &mut UserSettings) {
    let game = fullscreen::last();
    let failed = Id::new("fullscreen_untick_failed");
    match &game {
        Some(game) if game.exclusive => {
            let text = format!("{} runs in exclusive full screen: it alone draws on the screen, and Windows shows nothing of any other program.", game.name);
            crate::shell::notice(ui, Icon::Warn, AMBER, &text);
            paragraph(ui, "In the game", "Video settings, display mode: choose \"Windowed Fullscreen\" or \"Borderless\". It looks the same and the overlay shows at once.");
            if !game.ticked.is_empty() {
                paragraph(
                    ui,
                    "Or in Windows",
                    "It can show the overlay over full-screen games too, but \"Disable fullscreen optimizations\" is ticked for this game or its launcher. Untick it here, then close both and start the game again.",
                );
                if action_button(ui, Some(Icon::Check), "Untick it for this game", accent(), true).on_hover_text(game.ticked.join("\n")).clicked() {
                    let result = fullscreen::untick(&game.ticked);
                    ui.data_mut(|data| data.insert_temp(failed, result.as_ref().err().cloned().unwrap_or_default()));
                    match result {
                        Ok(before) if set.fullscreen_undo.is_empty() => set.fullscreen_undo = before,
                        Ok(before) => set.fullscreen_undo = format!("{}|{before}", set.fullscreen_undo),
                        Err(_) => {}
                    }
                }
                let why: String = ui.data(|data| data.get_temp(failed)).unwrap_or_default();
                if !why.is_empty() {
                    crate::shell::notice(ui, Icon::Warn, RED, &why);
                }
            }
        }
        Some(game) if set.overlay_visible => {
            status_pill(ui, &format!("Shown over {}", game.name), GREEN, false);
        }
        _ => {}
    }
    if !set.fullscreen_undo.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Full-screen optimizations were allowed again.").size(11.0).color(MUTED()));
            if ghost_button(ui, Some(Icon::Refresh), "Put it back", MUTED()).clicked() && fullscreen::put_back(&set.fullscreen_undo).is_ok() {
                set.fullscreen_undo.clear();
            }
        });
    }
    if !game.is_some_and(|game| game.exclusive) {
        small(ui, "Whenever a game puts itself above the overlay, Pulse lifts the overlay again. Only a game in exclusive full screen hides it, as it hides every window.");
    }
    small(ui, "Pulse never draws inside the game as RivaTuner does: anti-cheat programs can take that for cheating.");
}

fn paragraph(ui: &mut Ui, title: &str, text: &str) {
    ui.label(RichText::new(title).size(11.5).strong().color(TEXT()));
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(MUTED())).wrap());
}

/// The overlay as it will look, over a bright scene.
pub fn preview(ui: &mut Ui, set: &UserSettings, snap: &Snapshot, utc_offset: i64) {
    let rows = rows(snap, set, utc_offset);
    let size = size(rows.len(), set.overlay_scale);
    let width = ui.available_width();
    let scale = ((width - 24.0) / size.x).min(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, size.y * scale + 24.0), Sense::hover());
    let painter = ui.painter_at(rect);
    scene(&painter, rect);
    // on whole pixels, or the letters turn soft
    let density = ui.ctx().pixels_per_point();
    let corner = ((rect.min + vec2(12.0, 12.0)).to_vec2() * density).round() / density;
    image(&painter, &texture(ui, &rows, Look::of(set)), Rect::from_min_size(corner.to_pos2(), size * scale));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fonts(density: f32) -> Fonts {
        let fonts = Fonts::new(density, 1024, egui::FontDefinitions::default());
        fonts.begin_pass(density, 1024);
        fonts
    }

    fn sample() -> Vec<Row> {
        vec![
            Row::new("FPS", "143  7.0ms".to_owned(), GREEN),
            Row::new("GPU", "97%  71\u{b0}C  34W".to_owned(), Color32::from_rgb(47, 165, 129)),
            Row::new("VRAM", "3.2/4.0G".to_owned(), BLUE),
            Row::new("CPU", "38%  4.2GHz  78\u{b0}C".to_owned(), BLUE),
            Row::new("RAM", "17.4/32G".to_owned(), PURPLE),
        ]
    }

    const LOOK: Look = Look { scale: 1.0, opacity: 0.3, accent: TEAL };

    #[test]
    fn only_the_background_is_see_through() {
        let image = picture(&fonts(1.25), &sample(), LOOK);
        assert_eq!(image.size, [313, 155]);
        let at = |x: usize, y: usize| image.pixels[y * image.size[0] + x];
        for (x, y) in [(0, 0), (312, 0), (0, 154), (312, 154)] {
            assert_eq!(at(x, y).a(), 0, "corner {x},{y}");
        }
        // between two rows there is only the background
        assert!((at(8, 77).a() as f32 / 255.0 - 0.3).abs() < 0.02);
        let solid = image.pixels.iter().filter(|pixel| pixel.a() > 250).count();
        assert!(solid > 600, "{solid} solid pixels");
        // premultiplied colours never exceed their cover
        assert!(image.pixels.iter().all(|pixel| pixel.r() <= pixel.a() && pixel.g() <= pixel.a() && pixel.b() <= pixel.a()));
    }

    #[test]
    fn long_words_are_cut_and_never_touch_the_value() {
        let fonts = fonts(1.0);
        let font = FontId::monospace(11.0);
        let short = cut(&fonts, "Counter-Strike 2 Limited Test", &font, 60.0);
        assert!(short.ends_with('\u{2026}') && short.starts_with("Co"), "{short}");
        assert_eq!(cut(&fonts, "FPS", &font, 60.0), "FPS");
        assert_eq!(cut(&fonts, "FPS", &font, 2.0), "");
        let rows = [Row::new("NET", "123.4 MiB/s / 123.4 MiB/s and more than fits".to_owned(), GREEN)];
        picture(&fonts, &rows, LOOK);
    }

    #[test]
    fn it_stays_on_the_screen() {
        let mut set = UserSettings::default();
        let (screen, size) = (vec2(1536.0, 864.0), size(5, 1.0));
        for anchor in 0..9 {
            set.overlay_anchor = anchor;
            let rect = Rect::from_min_size(position(&set, screen, size), size);
            assert!(Rect::from_min_size(Pos2::ZERO, screen).contains_rect(rect), "{anchor}: {rect:?}");
        }
        set.overlay_custom = Some((5000.0, -40.0));
        assert_eq!(position(&set, screen, size), pos2(1536.0 - size.x, 0.0));
    }

    /// `PULSE_PICTURE=<file.png>`: the overlay over a white and a black half, to look at.
    #[test]
    #[ignore]
    fn paints_a_sample() {
        let Some(path) = std::env::var_os("PULSE_PICTURE") else { return };
        let mut out = image::RgbImage::new(700, 700);
        let mut top = 10;
        for (density, scale, opacity) in [(1.0, 1.0, 0.85), (1.25, 0.9, 0.3), (1.25, 1.4, 0.3)] {
            let image = picture(&fonts(density), &sample(), Look { scale, opacity, accent: TEAL });
            for (i, pixel) in image.pixels.iter().enumerate() {
                let (x, y) = (10 + i % image.size[0], top + i / image.size[0]);
                let below = if x < 170 { 245.0 } else { 20.0 };
                let mix = |part: u8| (part as f32 + below * (1.0 - pixel.a() as f32 / 255.0)).min(255.0) as u8;
                if x < 700 && y < 700 {
                    out.put_pixel(x as u32, y as u32, image::Rgb([mix(pixel.r()), mix(pixel.g()), mix(pixel.b())]));
                }
            }
            top += image.size[1] + 10;
        }
        out.save(path).unwrap();
    }
}
