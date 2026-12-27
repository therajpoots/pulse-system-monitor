//! Films the window for the guide (feature `samples`): `PULSE_RECORD=<folder>;<from>;<to>;<pictures
//! per second>`, times in seconds after the start. Each picture is a file with width and height (two
//! u32) and then three bytes for each pixel.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use egui::{vec2, Color32, ColorImage, Context, Event, Id, LayerId, Order, Shape, Stroke, UserData, ViewportCommand};

pub struct Recorder {
    folder: PathBuf,
    begun: Instant,
    next: f64,
    until: f64,
    step: f64,
    taken: u32,
    /// When a button was pressed last, for the ring around the pointer.
    pressed: Option<f64>,
}

/// Tells the pictures of the film from the one of `--screenshot`.
struct Film;

impl Recorder {
    pub fn from_env() -> Option<Recorder> {
        let text = std::env::var("PULSE_RECORD").ok()?;
        let parts: Vec<&str> = text.split(';').collect();
        let [folder, from, to, rate] = parts[..] else { return None };
        std::fs::create_dir_all(folder).ok()?;
        Some(Recorder { folder: folder.into(), begun: Instant::now(), next: from.parse().ok()?, until: to.parse().ok()?, step: 1.0 / rate.parse::<f64>().ok()?, taken: 0, pressed: None })
    }

    pub fn work(&mut self, ctx: &Context) {
        for image in pictures(ctx) {
            self.taken += 1;
            let [width, height] = image.size;
            let mut bytes = Vec::with_capacity(8 + width * height * 3);
            bytes.extend((width as u32).to_le_bytes());
            bytes.extend((height as u32).to_le_bytes());
            for pixel in &image.pixels {
                bytes.extend([pixel.r(), pixel.g(), pixel.b()]);
            }
            let _ = std::fs::write(self.folder.join(format!("{:04}.rgb", self.taken)), bytes);
        }
        let now = self.begun.elapsed().as_secs_f64();
        self.pointer(ctx, now);
        if now > self.until {
            return;
        }
        if now >= self.next {
            self.next = (self.next + self.step).max(now);
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::new(Film)));
        }
        ctx.request_repaint_after(Duration::from_millis(5));
    }
}

impl Recorder {
    /// The mouse pointer is not part of the window, so it is painted.
    fn pointer(&mut self, ctx: &Context, now: f64) {
        let Some(at) = ctx.input(|i| i.pointer.latest_pos()) else { return };
        if ctx.input(|i| i.pointer.any_pressed()) {
            self.pressed = Some(now);
        }
        let painter = ctx.layer_painter(LayerId::new(Order::Debug, Id::new("film pointer")));
        if let Some(age) = self.pressed.map(|since| (now - since) as f32).filter(|age| *age < 0.45) {
            let strength = 1.0 - age / 0.45;
            painter.circle_stroke(at, 7.0 + 26.0 * age, Stroke::new(2.5_f32, Color32::WHITE.gamma_multiply(0.85 * strength)));
        }
        let corner = |x: f32, y: f32| at + vec2(x, y);
        // an arrow is not convex: its body and its tail are painted one after the other
        let outline = vec![at, corner(0.0, 16.0), corner(3.8, 12.6), corner(6.2, 18.0), corner(8.9, 16.8), corner(6.5, 11.6), corner(11.4, 11.2)];
        painter.add(Shape::closed_line(outline, Stroke::new(3.0_f32, Color32::BLACK)));
        painter.add(Shape::convex_polygon(vec![at, corner(0.0, 16.0), corner(11.4, 11.2)], Color32::WHITE, Stroke::NONE));
        painter.add(Shape::convex_polygon(vec![corner(3.4, 11.8), corner(6.2, 18.0), corner(8.9, 16.8), corner(6.2, 11.0)], Color32::WHITE, Stroke::NONE));
    }
}

/// One picture of the widget, for a look at it: `PULSE_WIDGET_PICTURE=<file>;<seconds after the start>`.
pub fn widget_picture(ctx: &Context) {
    static WANTED: OnceLock<Option<(PathBuf, f64, Instant)>> = OnceLock::new();
    static ASKED: AtomicBool = AtomicBool::new(false);
    let wanted = WANTED.get_or_init(|| {
        let text = std::env::var("PULSE_WIDGET_PICTURE").ok()?;
        let (file, after) = text.rsplit_once(';')?;
        Some((file.into(), after.parse().ok()?, Instant::now()))
    });
    let Some((file, after, since)) = wanted else { return };
    for picture in pictures(ctx) {
        let bytes: Vec<u8> = picture.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
        let _ = image::save_buffer(file, &bytes, picture.size[0] as u32, picture.size[1] as u32, image::ColorType::Rgba8);
    }
    if since.elapsed().as_secs_f64() > *after && !ASKED.swap(true, Ordering::Relaxed) {
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::new(Film)));
    }
}

fn pictures(ctx: &Context) -> Vec<Arc<ColorImage>> {
    ctx.input(|i| {
        let film = |data: &UserData| data.data.as_ref().is_some_and(|data| data.is::<Film>());
        i.events.iter().filter_map(|event| if let Event::Screenshot { image, user_data, .. } = event { film(user_data).then(|| Arc::clone(image)) } else { None }).collect()
    })
}
