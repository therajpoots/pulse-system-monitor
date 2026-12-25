//! All results of the benchmarks as one picture, to keep or to share: the PC, the scenes and every number.
//! The name of the PC and of its user, addresses and file names stay out of it.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use egui::{pos2, vec2, Align2, Color32, ColorImage, FontId, Id, LayerId, Order, Painter, Rect, RichText, TextureHandle, Ui, Vec2};

use crate::benchmarks::marks::Marks;
use crate::benchmarks::{scene_title, Kind, Results, Test};
use crate::icons::{self, Icon};
use crate::snapshot::StaticInfo;
use crate::tabs::{TabCtx, TabState};
use crate::tabs_bench::section_color;
use crate::theme::*;
use crate::widgets::*;
use crate::{offscreen, zoom};

const ADDRESS: &str = "github.com/therajpoots/pulse-system-monitor";

// the picture looks the same in both themes
const BACK: Color32 = Color32::from_rgb(10, 12, 18);
const PANEL: Color32 = Color32::from_rgb(19, 23, 32);
const LINE: Color32 = Color32::from_rgb(38, 45, 60);
const BRIGHT: Color32 = Color32::from_rgb(234, 238, 246);
const SOFT: Color32 = Color32::from_rgb(154, 164, 184);
const FAINT: Color32 = Color32::from_rgb(104, 114, 134);

const WIDTH: f32 = 1080.0;
const EDGE: f32 = 30.0;
const GAP: f32 = 14.0;
const COLUMNS: usize = 3;
const ROW: f32 = 21.0;
const HEAD: f32 = 52.0;

/// What is written on the picture.
#[derive(Clone, Default)]
pub struct Facts {
    machine: String,
    system: String,
    date: String,
    scenes: Vec<Scene>,
    parts: Vec<Part>,
}

#[derive(Clone)]
struct Scene {
    path: String,
    title: String,
    words: String,
}

/// One part of the PC with its results.
#[derive(Clone)]
struct Part {
    kind: Kind,
    title: &'static str,
    name: String,
    rows: Vec<(String, String)>,
}

impl Part {
    fn height(&self) -> f32 {
        HEAD + ROW * self.rows.len() as f32 + 10.0
    }
}

pub fn facts(info: &StaticInfo, results: &Results, marks: &Marks, utc_offset: i64) -> Facts {
    let rows = |tests: &[Test], on: &str| -> Vec<(String, String)> {
        let found = |test: &Test| results.words(*test).into_iter().find(|(device, _)| device == on).map(|(_, words)| (capital(test.label()), words));
        tests.iter().filter_map(found).collect()
    };
    let mut parts = Vec::new();
    let mut add = |kind: Kind, title: &'static str, name: String, rows: Vec<(String, String)>| {
        if !rows.is_empty() {
            parts.push(Part { kind, title, name, rows });
        }
    };
    let threads = if info.logical_cpus > 0 { format!(", {} threads", info.logical_cpus) } else { String::new() };
    add(Kind::Cpu, "PROCESSOR", format!("{}{threads}", info.cpu_name.split(" @ ").next().unwrap_or_default().trim()), rows(&Kind::Cpu.tests(), ""));
    for card in &results.gpu {
        add(Kind::Gpu, "GRAPHICS CARD", card.name.clone(), rows(&Kind::Gpu.tests(), &card.name));
    }
    add(Kind::Ram, "MEMORY", memory(info), rows(&Kind::Ram.tests(), ""));
    let mut volumes: Vec<_> = results.storage.iter().collect();
    volumes.sort_by(|a, b| a.volume.cmp(&b.volume));
    for volume in volumes {
        add(Kind::Storage, "DRIVE", format!("Volume {}", volume.volume), rows(&Kind::Storage.tests(), &volume.volume));
    }
    add(Kind::Web, "INTERNET", "against speed.cloudflare.com".to_owned(), rows(&Kind::Web.tests(), ""));
    add(Kind::Lan, "LOCAL NETWORK", "to the router and in the PC itself".to_owned(), rows(&Kind::Lan.tests(), ""));

    let drawn_by_cpu = results.cpu.iter().flat_map(|r| r.previews.iter().map(|p| (p, "")));
    let drawn_by_gpu = results.gpu.iter().take(1).flat_map(|r| r.previews.iter().map(|p| (p, r.name.as_str())));
    let scenes = drawn_by_gpu.chain(drawn_by_cpu).filter_map(|((file, path), on)| {
        let words = Test::of_scene(file).and_then(|test| results.words(test).into_iter().find(|(device, _)| device == on)).map(|(_, words)| words);
        Path::new(path).is_file().then(|| Scene { path: path.clone(), title: scene_title(file).to_owned(), words: words.unwrap_or_default() })
    });
    let newest = Test::ALL.iter().flat_map(|test| marks.devices(*test).into_iter().filter_map(|on| marks.last_two(*test, on)).map(|(mark, _)| mark.when).collect::<Vec<_>>());
    let newest = newest.fold(0.0, f64::max);
    Facts {
        machine: info.smbios.machine(),
        system: format!("{} {}", info.os_name, info.os_version).trim().to_owned(),
        date: if newest > 0.0 { crate::when::date(newest, utc_offset) } else { String::new() },
        scenes: scenes.take(4).collect(),
        parts,
    }
}

/// "32 GB DDR4-3200, 2 modules"
fn memory(info: &StaticInfo) -> String {
    let modules: Vec<_> = info.smbios.memory.iter().filter(|m| m.size_bytes > 0).collect();
    let bytes: u64 = modules.iter().map(|m| m.size_bytes).sum();
    let Some(first) = modules.first() else { return String::new() };
    let speed = if first.configured_mts > 0 { format!("-{}", first.configured_mts) } else { String::new() };
    let kind = if first.type_name.is_empty() || first.type_name == "Unknown" { String::new() } else { format!(" {}{speed}", first.type_name) };
    format!("{:.0} GB{kind}, {} module{}", bytes as f64 / (1u64 << 30) as f64, modules.len(), if modules.len() == 1 { "" } else { "s" })
}

fn capital(words: &str) -> String {
    crate::bench_stage::capital(words)
}

/// The parts of the PC from the left to the right, each into the shortest column.
fn columns(parts: &[Part]) -> Vec<Vec<&Part>> {
    let count = COLUMNS.min(parts.len()).max(1);
    let mut columns: Vec<Vec<&Part>> = vec![Vec::new(); count];
    let height = |column: &Vec<&Part>| column.iter().map(|part| part.height() + GAP).sum::<f32>();
    // the first ones keep their order; of the others the large ones choose first
    let (first, others) = parts.split_at(count.min(parts.len()));
    let mut others: Vec<&Part> = others.iter().collect();
    others.sort_by(|a, b| b.height().total_cmp(&a.height()));
    for part in first.iter().chain(others) {
        let shortest = (0..count).min_by(|a, b| height(&columns[*a]).total_cmp(&height(&columns[*b]))).unwrap_or(0);
        columns[shortest].push(part);
    }
    columns
}

/// Draws the picture; `scale` pixels for each point.
pub fn draw(facts: &Facts, scale: f32) -> ColorImage {
    let columns = columns(&facts.parts);
    let table = columns.iter().map(|column| column.iter().map(|part| part.height() + GAP).sum::<f32>()).fold(0.0, f32::max);
    let scene_w = (WIDTH - 2.0 * EDGE - 3.0 * GAP) / 4.0;
    let scenes = if facts.scenes.is_empty() { 0.0 } else { scene_w * 9.0 / 16.0 + GAP + 4.0 };
    let top = 92.0;
    let size = vec2(WIDTH, top + scenes + table + 40.0);
    let mut pictures: Option<Vec<Option<TextureHandle>>> = None;
    offscreen::draw(size, scale, BACK, |ctx| {
        let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::new("card")));
        let pictures = pictures.get_or_insert_with(|| facts.scenes.iter().map(|scene| load(ctx, &scene.path)).collect());
        head(&painter, facts, size);
        for (i, (scene, texture)) in facts.scenes.iter().zip(pictures.iter()).enumerate() {
            let at = Rect::from_min_size(pos2(EDGE + i as f32 * (scene_w + GAP), top), vec2(scene_w, scene_w * 9.0 / 16.0));
            picture(&painter, at, scene, texture.as_ref());
        }
        let width = (WIDTH - 2.0 * EDGE - GAP * (columns.len() as f32 - 1.0)) / columns.len() as f32;
        for (i, column) in columns.iter().enumerate() {
            let mut y = top + scenes;
            for part in column {
                let rect = Rect::from_min_size(pos2(EDGE + i as f32 * (width + GAP), y), vec2(width, part.height()));
                part_card(&painter, rect, part);
                y += part.height() + GAP;
            }
        }
        painter.text(pos2(EDGE, size.y - 22.0), Align2::LEFT_CENTER, format!("Measured with Pulse {}", env!("CARGO_PKG_VERSION")), FontId::proportional(11.5), FAINT);
        painter.text(pos2(size.x - EDGE, size.y - 22.0), Align2::RIGHT_CENTER, ADDRESS, FontId::proportional(11.5), FAINT);
    })
}

fn load(ctx: &egui::Context, path: &str) -> Option<TextureHandle> {
    let picture = image::open(path).ok()?.to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    let picture = ColorImage::from_rgba_unmultiplied(size, picture.as_raw());
    Some(ctx.load_texture(path.to_owned(), picture, egui::TextureOptions::LINEAR))
}

fn head(painter: &Painter, facts: &Facts, size: Vec2) {
    let mark = Rect::from_min_size(pos2(EDGE, 26.0), vec2(44.0, 44.0));
    painter.rect_filled(mark, 11.0, accent().gamma_multiply(0.18));
    painter.rect_stroke(mark, 11.0, stroke(1.2, accent().gamma_multiply(0.7)), egui::StrokeKind::Inside);
    icons::draw(painter, mark.shrink(10.0), Icon::Pulse, accent());
    painter.text(pos2(mark.right() + 16.0, 37.0), Align2::LEFT_CENTER, "Benchmark results", FontId::proportional(23.0), BRIGHT);
    let line = [facts.machine.as_str(), facts.system.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("   ·   ");
    let (line, font) = fit_text(painter, &line, 13.0, 10.0, size.x - 2.0 * EDGE - 200.0, SOFT);
    painter.text(pos2(mark.right() + 16.0, 61.0), Align2::LEFT_CENTER, line, font, SOFT);
    painter.text(pos2(size.x - EDGE, 37.0), Align2::RIGHT_CENTER, "PULSE", FontId::proportional(15.0), accent());
    painter.text(pos2(size.x - EDGE, 61.0), Align2::RIGHT_CENTER, &facts.date, FontId::proportional(12.0), FAINT);
}

fn picture(painter: &Painter, at: Rect, scene: &Scene, texture: Option<&TextureHandle>) {
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    match texture {
        Some(texture) => painter.add(egui::epaint::RectShape::filled(at, 9.0, Color32::WHITE).with_texture(texture.id(), whole)),
        None => painter.rect_filled(at, 9.0, PANEL),
    };
    // dark towards the lower edge, for the words
    let mut shade = egui::Mesh::default();
    let solid = at.bottom() - 9.0;
    for (y, color) in [(at.bottom() - 52.0, Color32::TRANSPARENT), (solid, Color32::from_black_alpha(190))] {
        shade.colored_vertex(pos2(at.left(), y), color);
        shade.colored_vertex(pos2(at.right(), y), color);
    }
    shade.add_triangle(0, 1, 2);
    shade.add_triangle(2, 1, 3);
    painter.add(shade);
    painter.rect_filled(Rect::from_min_max(pos2(at.left(), solid), at.max), egui::CornerRadius { nw: 0, ne: 0, sw: 9, se: 9 }, Color32::from_black_alpha(190));
    painter.text(pos2(at.left() + 11.0, at.bottom() - 28.0), Align2::LEFT_CENTER, &scene.title, FontId::proportional(11.5), Color32::from_white_alpha(215));
    painter.text(pos2(at.left() + 11.0, at.bottom() - 13.0), Align2::LEFT_CENTER, &scene.words, FontId::proportional(13.5), Color32::WHITE);
}

fn part_card(painter: &Painter, rect: Rect, part: &Part) {
    let color = section_color(part.kind);
    painter.rect_filled(rect, 10.0, PANEL);
    painter.rect_stroke(rect, 10.0, stroke(1.0, LINE), egui::StrokeKind::Inside);
    painter.rect_filled(Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(3.5, 26.0)), 2.0, color);
    painter.text(rect.min + vec2(26.0, 19.0), Align2::LEFT_CENTER, part.title, FontId::proportional(10.5), color);
    let (name, font) = fit_text(painter, &part.name, 12.5, 9.5, rect.width() - 42.0, BRIGHT);
    painter.text(rect.min + vec2(26.0, 35.0), Align2::LEFT_CENTER, name, font, BRIGHT);
    for (i, (label, words)) in part.rows.iter().enumerate() {
        let y = rect.top() + HEAD + ROW * (i as f32 + 0.5);
        if i > 0 {
            painter.line_segment([pos2(rect.left() + 14.0, y - ROW / 2.0), pos2(rect.right() - 14.0, y - ROW / 2.0)], stroke(0.7, LINE));
        }
        painter.text(pos2(rect.left() + 14.0, y), Align2::LEFT_CENTER, label, FontId::proportional(12.0), SOFT);
        painter.text(pos2(rect.right() - 14.0, y), Align2::RIGHT_CENTER, words, FontId::monospace(12.5), BRIGHT);
    }
}

// ---- the window that shows it ---------------------------------------------------------------------

#[derive(Default)]
pub struct View {
    open_since: Option<f64>,
    /// Being drawn on a thread of its own.
    coming: Option<mpsc::Receiver<ColorImage>>,
    picture: Option<(ColorImage, TextureHandle)>,
    /// Where it was saved, or why not; or that it was copied.
    said: Option<Result<Said, String>>,
}

enum Said {
    Saved(PathBuf),
    Copied,
}

impl View {
    pub fn open(&mut self, ui: &Ui, facts: Facts) {
        let (send, receive) = mpsc::channel();
        let ctx = ui.ctx().clone();
        let work = move || {
            let _ = send.send(draw(&facts, 2.0));
            ctx.request_repaint();
        };
        let _ = std::thread::Builder::new().name("draw the results".to_owned()).spawn(work);
        *self = View { open_since: Some(ui.input(|i| i.time)), coming: Some(receive), ..View::default() };
    }
}

/// Once per frame of the page with the benchmarks.
pub fn show(ctx: &egui::Context, cx: &TabCtx, state: &mut TabState) {
    let mut view = std::mem::take(&mut state.bench_card);
    let Some(since) = view.open_since else { return };
    if let Some(picture) = view.coming.as_ref().and_then(|coming| coming.try_recv().ok()) {
        let texture = ctx.load_texture("picture of the results", picture.clone(), egui::TextureOptions::LINEAR);
        view.picture = Some((picture, texture));
        view.coming = None;
    }
    let now = ctx.input(|i| i.time);
    let screen = ctx.screen_rect();
    let mut close = false;
    let modal = egui::Modal::new(Id::new("bench_card")).backdrop_color(Color32::from_black_alpha(if dark() { 170 } else { 110 })).frame(crate::shell::popup_frame()).show(ctx, |ui| {
        let room = (screen.size() - vec2(76.0, 72.0)).max(vec2(260.0, 220.0));
        close = view.content(ui, cx, room);
    });
    if close || (now - since > 0.4 && modal.should_close()) {
        // the picture takes some megabytes
        view = View::default();
    }
    state.bench_card = view;
}

impl View {
    /// True when it is to be closed.
    fn content(&mut self, ui: &mut Ui, cx: &TabCtx, room: Vec2) -> bool {
        let shape = self.picture.as_ref().map_or(vec2(1080.0, 760.0), |(picture, _)| vec2(picture.size[0] as f32, picture.size[1] as f32));
        let factor = ((room.x / shape.x).min((room.y - 78.0) / shape.y)).min(1080.0 / shape.x);
        let size = shape * factor;
        let (top, _) = ui.allocate_exact_size(vec2(size.x.max(260.0), 24.0), egui::Sense::hover());
        let close = zoom::close_dot(ui, pos2(top.left() + 7.0, top.center().y), ui.id().with("close"));
        ui.painter().text(pos2(top.left() + 26.0, top.center().y), Align2::LEFT_CENTER, "Results as a picture", FontId::proportional(13.0), TEXT());
        ui.painter().text(pos2(top.right(), top.center().y), Align2::RIGHT_CENTER, "Esc closes", FontId::proportional(10.0), DIM());
        ui.add_space(4.0);
        match &self.picture {
            Some((_, texture)) => {
                ui.add(egui::Image::new((texture.id(), size)).corner_radius(8.0));
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter().rect_filled(rect, 8.0, BACK);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Drawing", FontId::proportional(14.0), SOFT);
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let ready = self.picture.is_some();
            let save = action_button(ui, Some(Icon::Folder), "Save it", accent(), ready).on_hover_text("As a PNG file in your folder for pictures");
            let copy = action_button(ui, Some(Icon::Doc), "Copy it", BLUE, ready).on_hover_text("To paste it into a message or a document");
            if let Some((picture, _)) = &self.picture {
                if save.clicked() {
                    self.said = Some(keep(picture, cx.utc_offset).map(Said::Saved));
                }
                if copy.clicked() {
                    ui.ctx().copy_image(picture.clone());
                    self.said = Some(Ok(Said::Copied));
                }
            }
            match &self.said {
                Some(Ok(Said::Saved(path))) => {
                    if ghost_button(ui, Some(Icon::Search), here!("Show in Explorer"), accent()).clicked() {
                        crate::sources::win::show_in_folder(path);
                    }
                    let words = path.display().to_string();
                    let (shown, font) = fit_path(ui.painter(), &words, 11.0, 9.0, ui.available_width() - 8.0, MUTED());
                    ui.label(RichText::new(shown).font(font).color(MUTED())).on_hover_text(words);
                }
                Some(Ok(Said::Copied)) => {
                    ui.label(RichText::new("Copied.").size(11.0).color(GREEN));
                }
                Some(Err(why)) => {
                    ui.label(RichText::new(format!("It could not be saved: {why}")).size(11.0).color(RED));
                }
                None => {
                    ui.label(RichText::new("The name of this PC, your name and addresses are not on it.").size(10.5).color(DIM()));
                }
            }
        });
        close
    }
}

/// Writes the picture into the folder for pictures.
fn keep(picture: &ColorImage, utc_offset: i64) -> Result<PathBuf, String> {
    let real = crate::engine::get().is_some_and(|services| services.persist);
    let folder = if real { crate::sources::win::pictures_folder() } else { crate::settings::data_dir() };
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let time = crate::when::date_time(crate::when::now(), utc_offset).replace(':', "-");
    let path = folder.join(format!("Pulse benchmark {time}.png"));
    offscreen::save(picture, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Facts {
        let row = |label: &str, words: &str| (label.to_owned(), words.to_owned());
        let part = |kind, title, name: &str, rows: Vec<(String, String)>| Part { kind, title, name: name.to_owned(), rows };
        let folder = std::env::var("PULSE_CARD_SCENES").unwrap_or_default();
        let scene = |file: &str, title: &str, words: &str| Scene { path: format!("{folder}/{file}"), title: title.to_owned(), words: words.to_owned() };
        let cpu = vec![row("Ray tracing", "28 M rays/s"), row("3D scene", "2.4 M tri/s"), row("π digits", "11,686 digits"), row("FMA peak", "827 GFLOPS"), row("AI kernels", "74 GFLOPS"), row("Prime sieve", "266 M/s"), row("Parallel sort", "91 M keys/s"), row("Video encode", "100 fps"), row("Audio encode", "2383 × realtime")];
        let gpu = vec![row("3D game", "284 fps"), row("Ray tracing", "78 M paths/s"), row("Landscape", "79 fps"), row("Fill rate", "31.8 Gpix/s"), row("N-body", "1676 GFLOPS"), row("FP32 peak", "3.63 TFLOPS"), row("AI matrix multiply", "0.95 TFLOPS"), row("Convolution", "203 GFLOPS"), row("VRAM copy", "141 GB/s"), row("FP64 maths", "98 GFLOPS"), row("Reduction", "155 GB/s"), row("Video DCT", "797 fps")];
        Facts {
            machine: "HP ZBook Power 15.6 inch G8 Mobile Workstation PC".to_owned(),
            system: "Windows 11 Pro".to_owned(),
            date: "2026-12-25".to_owned(),
            scenes: vec![
                scene("NVIDIA_T1200_Laptop_GPU-game.png", "City at dusk", "284 fps"),
                scene("NVIDIA_T1200_Laptop_GPU-rays.png", "Studio", "78 M paths/s"),
                scene("NVIDIA_T1200_Laptop_GPU-render.png", "Mountain lake", "79 fps"),
                scene("NVIDIA_T1200_Laptop_GPU-galaxy.png", "Two galaxies", "1676 GFLOPS"),
            ],
            parts: vec![
                part(Kind::Cpu, "PROCESSOR", "11th Gen Intel(R) Core(TM) i7-11850H, 16 threads", cpu),
                part(Kind::Gpu, "GRAPHICS CARD", "NVIDIA T1200 Laptop GPU", gpu.clone()),
                part(Kind::Gpu, "GRAPHICS CARD", "Intel(R) UHD Graphics", gpu),
                part(Kind::Ram, "MEMORY", "32 GB DDR4-3200, 2 modules", vec![row("Bandwidth", "38 GB/s"), row("Latency", "112 ns")]),
                part(Kind::Storage, "DRIVE", "Volume C:", vec![row("Sequential", "3120 MB/s"), row("Random 4 KiB", "14,210 IOPS")]),
                part(Kind::Web, "INTERNET", "against speed.cloudflare.com", vec![row("DNS lookups", "12.1 ms"), row("Ping 1.1.1.1", "31.0 ms"), row("Download", "84 Mbit/s"), row("Upload", "22 Mbit/s")]),
            ],
        }
    }

    #[test]
    fn parts_share_the_columns_evenly() {
        let facts = sample();
        let columns = columns(&facts.parts);
        assert_eq!(columns.iter().map(Vec::len).sum::<usize>(), facts.parts.len());
        let heights: Vec<f32> = columns.iter().map(|column| column.iter().map(|part| part.height()).sum()).collect();
        let (low, high) = heights.iter().fold((f32::MAX, 0.0f32), |(low, high), h| (low.min(*h), high.max(*h)));
        assert!(high - low < 160.0, "{heights:?}");
    }

    /// `PULSE_CARD=card.png PULSE_CARD_SCENES=folder cargo test --release live_card -- --ignored`
    #[test]
    #[ignore]
    fn live_card() {
        let started = std::time::Instant::now();
        let picture = draw(&sample(), 2.0);
        println!("{:?} in {:.2} s", picture.size, started.elapsed().as_secs_f64());
        offscreen::save(&picture, Path::new(&std::env::var("PULSE_CARD").unwrap())).unwrap();
    }
}
