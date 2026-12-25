//! A short message low on the screen, the way Windows shows the loudness: what the charging does after a
//! click on the small battery or its keys.

use egui::{pos2, vec2, Color32, ColorImage, FontId, Id, LayerId, Order, Pos2, Rect, StrokeKind, TextureOptions, Vec2};

use crate::hold::Glance;
use crate::offscreen;
use crate::sources::osd;
use crate::theme::*;

/// Shows it for a moment; a newer message takes its place.
pub fn show(glance: Glance) {
    if osd::AVAILABLE {
        osd::flash(move |density| picture(&glance, density));
    } else {
        crate::tray::notify(&glance.title, &glance.words, crate::alerts::Level::Info);
    }
}

/// As wide as its words, with `density` pixels for a point.
fn picture(glance: &Glance, density: f32) -> ColorImage {
    /// The widest it gets.
    const PAGE: Vec2 = vec2(520.0, 82.0);
    const SIGN: f32 = 46.0;
    const EDGE: f32 = 20.0;
    let mut wide = PAGE.x;
    let mut sign = None;
    let page = offscreen::draw(PAGE, density, Color32::TRANSPARENT, |ctx| {
        let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::new("message")));
        let title = painter.layout_no_wrap(glance.title.clone(), FontId::proportional(17.0), TEXT());
        let words = painter.layout_no_wrap(glance.words.clone(), FontId::proportional(12.5), MUTED());
        let text = EDGE + SIGN + 16.0;
        wide = (text + title.size().x.max(words.size().x) + EDGE + 4.0).min(PAGE.x);
        let tile = Rect::from_min_size(Pos2::ZERO, vec2(wide, PAGE.y)).shrink(1.0);
        painter.rect_filled(tile, 14.0, CARD());
        painter.rect_stroke(tile, 14.0, stroke(1.2, BORDER()), StrokeKind::Inside);
        let size = (SIGN * density).round() as usize;
        let sign = sign.get_or_insert_with(|| ctx.load_texture("sign", glance.sign.picture(size), TextureOptions::LINEAR));
        let place = Rect::from_min_size(pos2(EDGE, (PAGE.y - SIGN) / 2.0), Vec2::splat(size as f32 / density));
        painter.image(sign.id(), place, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        let gap = 4.0;
        let top = (PAGE.y - title.size().y - gap - words.size().y) / 2.0;
        painter.galley(pos2(text, top), title.clone(), TEXT());
        painter.galley(pos2(text, top + title.size().y + gap), words, MUTED());
    });
    page.region(&Rect::from_min_size(Pos2::ZERO, vec2(wide.ceil(), PAGE.y)), Some(density))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::charge_sign::Sign;

    #[test]
    fn it_is_as_wide_as_its_words() {
        let glance = |words: &str| Glance { sign: Sign::Resting, title: "Charging is off".to_owned(), words: words.to_owned() };
        let short = picture(&glance("62 %"), 1.25);
        let long = picture(&glance("62 %, limit 50 %; the laptop runs from the charger"), 1.25);
        assert!(short.size[0] + 100 < long.size[0] && long.size[0] <= 650, "{:?} {:?}", short.size, long.size);
        assert_eq!((short.size[1], long.size[1]), (102, 102));
        // see-through corners, a solid middle, and the sign in its colour
        assert_eq!((long.pixels[0].a(), long.pixels[50 * long.size[0] + 12].a()), (0, 255));
        let [r, g, b] = Sign::Resting.color();
        assert!(long.pixels.contains(&Color32::from_rgb(r, g, b)));
        if let Some(folder) = std::env::var_os("PULSE_MESSAGES") {
            let folder = std::path::Path::new(&folder);
            for (name, sign, title, words) in [
                ("resting", Sign::Resting, "Charging is off", "62 %, limit 50 %; the laptop runs from the charger"),
                ("limit", Sign::UpToLimit, "Charging up to 50 %", "41 % now, then it runs from the charger"),
                ("full", Sign::ToFull, "Charging to 100 %", "62 % now; the limit of 50 % is switched off"),
                ("away", Sign::Unplugged { limited: true, percent: 62 }, "On the battery, 62 %", "On the charger it stays as it is: the limit is 50 %"),
                ("asks", Sign::Asks, "The charge limit waits for your yes", "Windows asks once after each start of the PC"),
            ] {
                let glance = Glance { sign, title: title.to_owned(), words: words.to_owned() };
                offscreen::save(&picture(&glance, 1.25), &folder.join(format!("message-{name}.png"))).unwrap();
            }
        }
    }
}
