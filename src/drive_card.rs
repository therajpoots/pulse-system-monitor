//! One drive in full: a drawing of its kind, what it is, how healthy it is, and every fact about it.

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense, Ui};

use crate::check_art;
use crate::drives::{About, Kind};
use crate::tabs;
use crate::tabs_alerts::level_color;
use crate::theme::*;
use crate::widgets::*;

/// The colour of a kind: SSDs with their own memory stand out from those without.
pub fn color_of(about: &About) -> Color32 {
    match about.kind {
        Kind::Nvme => AMBER,
        Kind::SataSsd => TEAL,
        Kind::HardDisk(_) => BLUE,
        Kind::Usb | Kind::Card => PURPLE,
        Kind::Virtual | Kind::Unknown => MUTED(),
    }
}

/// `large`: the height there is for a single drive, whose drawing then gets all the room.
pub fn about(ui: &mut Ui, about: &About, size: Option<u64>, busy: f32, t: f64, large: Option<f32>) {
    let color = color_of(about);
    let width = ui.available_width();
    // name, signs, health and facts need so much below the drawing
    const BELOW: f32 = 232.0;
    if let Some(height) = large.filter(|height| height - BELOW >= 110.0 && width >= 420.0) {
        let (place, _) = ui.allocate_exact_size(vec2(width, (height - BELOW).min(300.0)), Sense::hover());
        check_art::drive(ui.painter(), place, t, color, about.kind, about.cache, busy);
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 5.0;
        head(ui, about, size, 18.0);
        let signs = about.signs();
        let signs: Vec<(&str, Color32)> = signs.iter().map(|sign| (sign.as_str(), color)).collect();
        tag_row(ui, &signs);
        health(ui, about);
        ui.add_space(4.0);
        facts(ui, about, &["Kind"]);
        return;
    }
    let large = large.is_some();
    let picture = if large { vec2((width * 0.42).clamp(170.0, 330.0), 132.0) } else { vec2((width * 0.34).clamp(130.0, 230.0), 96.0) };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let (place, _) = ui.allocate_exact_size(picture, Sense::hover());
        check_art::drive(ui.painter(), place, t, color, about.kind, about.cache, busy);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            head(ui, about, size, if large { 17.0 } else { 14.5 });
            let signs = about.signs();
            let signs: Vec<(&str, Color32)> = signs.iter().map(|sign| (sign.as_str(), color)).collect();
            tag_row(ui, &signs);
            health(ui, about);
        });
    });
    ui.add_space(6.0);
    facts(ui, about, &["Kind"]);
}

/// Everything known about the drive but what `without` names.
pub fn facts(ui: &mut Ui, about: &About, without: &[&str]) {
    let facts: Vec<(String, String)> = about.facts().into_iter().filter(|(name, _)| !without.contains(name)).map(|(name, value)| (name.to_owned(), shown(name, value))).collect();
    kv_list(ui, &format!("drive {}", about.serial), &facts);
}

/// The drawing, the name and the signs in one strip, for the head of a card with graphs of the drive below.
pub fn strip(ui: &mut Ui, about: &About, size: Option<u64>, busy: f32) {
    let t = if animations() { ui.input(|i| i.time) } else { 2.0 };
    let color = color_of(about);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (place, _) = ui.allocate_exact_size(vec2((ui.available_width() * 0.3).clamp(110.0, 190.0), 66.0), Sense::hover());
        check_art::drive(ui.painter(), place, t, color, about.kind, about.cache, busy);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            head(ui, about, size, 14.5);
            let signs = about.signs();
            let signs: Vec<(&str, Color32)> = signs.iter().map(|sign| (sign.as_str(), color)).collect();
            tag_row(ui, &signs);
            health(ui, about);
        });
    });
    anim_tick(ui.ctx());
}

fn head(ui: &mut Ui, about: &About, size: Option<u64>, large: f32) {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(width, large + 5.0), Sense::hover());
    let painter = ui.painter();
    let size = size.map(|size| size_words(size)).unwrap_or_default();
    let taken = if size.is_empty() { 0.0 } else { painter.text(row.right_center(), Align2::RIGHT_CENTER, &size, FontId::proportional(large - 2.0), MUTED()).width() + 10.0 };
    let (name, font) = fit_text(painter, &about.name, large, large - 4.0, width - taken, TEXT());
    painter.text(row.left_center(), Align2::LEFT_CENTER, name, font, TEXT());
}

/// Drives are sold by thousands, not by 1,024.
pub fn size_words(bytes: u64) -> String {
    let gigabytes = bytes as f64 / 1e9;
    if gigabytes >= 995.0 { format!("{:.1} TB", gigabytes / 1000.0).replace(".0 TB", " TB") } else { format!("{gigabytes:.0} GB") }
}

/// The verdict, with a bar where the drive tells how much of its life is left.
fn health(ui: &mut Ui, about: &About) {
    let color = level_color(about.verdict.level);
    let words = capital(&about.verdict.words);
    match about.verdict.left {
        Some(left) => {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            let share = tabs::anim(ui, Id::new("life of a drive").with(&about.serial), f32::from(left) / 100.0);
            ui.painter().rect_filled(rect, 4.0, TRACK());
            ui.painter().rect_filled(Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * share.max(0.02), rect.bottom())), 4.0, color);
            ui.add(egui::Label::new(RichText::new(words).size(11.0).color(color)).wrap());
        }
        None => {
            ui.add(egui::Label::new(RichText::new(words).size(11.0).color(color)).wrap());
        }
    }
}

fn capital(words: &str) -> String {
    crate::bench_stage::capital(words)
}

/// The number of a drive belongs to one person's PC, so pictures for others show a made-up one.
fn shown(name: &str, value: String) -> String {
    #[cfg(feature = "samples")]
    if name == "Serial number" && crate::sources::demo::on() {
        return "S4DYNX0R123456".to_owned();
    }
    let _ = name;
    value
}

#[test]
fn sizes_are_those_on_the_box() {
    assert_eq!([512_110_190_592, 1_000_204_886_016, 2_000_398_934_016, 1_920_383_410_176, 256_060_514_304].map(size_words), ["512 GB", "1 TB", "2 TB", "1.9 TB", "256 GB"]);
}
