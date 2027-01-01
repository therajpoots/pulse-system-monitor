//! Looks for flaws in the page that is being photographed, only in test builds: cards whose content
//! is cut or that stand half empty, shortened words, words outside of their place, words on top of
//! each other and words hidden behind a box. `PULSE_LAYOUT_LOG` names the file for the list.

#[cfg(feature = "samples")]
mod on {
    use std::sync::{Mutex, OnceLock};

    use egui::{epaint::ClippedShape, Rect, Shape};

    static NOTES: Mutex<(String, Vec<String>)> = Mutex::new((String::new(), Vec::new()));

    fn wanted() -> Option<&'static std::path::Path> {
        static PATH: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
        PATH.get_or_init(|| std::env::var_os("PULSE_LAYOUT_LOG").map(Into::into)).as_deref()
    }

    /// The title of the card that is being drawn.
    pub fn title(words: &str) {
        if wanted().is_some() {
            NOTES.lock().unwrap().0 = words.to_owned();
        }
    }

    /// A card with this much content in a place of this height.
    pub fn card(content: f32, place: f32) {
        if wanted().is_none() {
            return;
        }
        let mut notes = NOTES.lock().unwrap();
        let name = std::mem::take(&mut notes.0);
        if content > place + 2.0 {
            notes.1.push(format!("CARD CUT by {:.0}: {name} (has {place:.0}, needs {content:.0})", content - place));
        } else if place > content + 50.0 {
            notes.1.push(format!("CARD EMPTY by {:.0}: {name} (has {place:.0}, needs {content:.0})", place - content));
        }
    }

    /// Columns of the cards of every page: how often they have changed, and when last.
    type Changes = Vec<(egui::Id, Vec<Vec<usize>>, usize, f64)>;
    static CHANGES: Mutex<Changes> = Mutex::new(Vec::new());

    /// The columns of a page in this frame.
    pub fn columns(page: egui::Id, columns: &[Vec<usize>], now: f64) {
        if wanted().is_none() {
            return;
        }
        let mut changes = CHANGES.lock().unwrap();
        match changes.iter_mut().find(|known| known.0 == page) {
            Some(known) if known.1 != columns => (known.1, known.2, known.3) = (columns.to_vec(), known.2 + 1, now),
            Some(_) => {}
            None => changes.push((page, columns.to_vec(), 0, now)),
        }
    }

    /// A title for which there is only the dot.
    pub fn no_icon(title: &str) {
        if wanted().is_some() {
            NOTES.lock().unwrap().1.push(format!("NO ICON: {title}"));
        }
    }

    pub fn shortened(full: &str, shown: &str) {
        if wanted().is_some() {
            let mut notes = NOTES.lock().unwrap();
            let name = notes.0.clone();
            notes.1.push(format!("SHORT: {shown}  <  {full}   [{name}]"));
        }
    }

    struct Word {
        place: Rect,
        clip: Rect,
        text: String,
        number: usize,
    }

    fn collect(shape: &Shape, clip: Rect, number: usize, words: &mut Vec<Word>, boxes: &mut Vec<(usize, Rect)>, notes: &mut Vec<String>) {
        match shape {
            Shape::Vec(parts) => {
                for part in parts {
                    collect(part, clip, number, words, boxes, notes);
                }
            }
            Shape::Rect(shape) if shape.fill.a() > 250 && shape.rect.width() > 6.0 && shape.rect.height() > 6.0 => {
                boxes.push((number, shape.rect.intersect(clip)));
            }
            Shape::Text(shape) if shape.angle == 0.0 && shape.opacity_factor > 0.05 => {
                if shape.galley.elided && shape.galley.rect.translate(shape.pos.to_vec2()).intersects(clip) {
                    notes.push(format!("SHORT LABEL: {}", shape.galley.job.text));
                }
                for (line, row) in shape.galley.rows.iter().enumerate() {
                    let place = row.visuals.mesh_bounds.translate(shape.pos.to_vec2());
                    let text: String = row.glyphs.iter().map(|glyph| glyph.chr).collect();
                    if line > 0 && text.trim_start().starts_with('·') && place.intersects(clip) {
                        notes.push(format!("DOT FIRST: {}", shape.galley.job.text));
                    }
                    if place.is_finite() && !text.trim().is_empty() && place.intersects(clip) {
                        words.push(Word { place, clip, text, number });
                    }
                }
            }
            _ => {}
        }
    }

    fn at(place: Rect) -> String {
        format!("({:.0}, {:.0})", place.center().x, place.center().y)
    }

    fn look<'a>(shapes: impl Iterator<Item = &'a ClippedShape>, layer: &str, notes: &mut Vec<String>) {
        let (mut words, mut boxes) = (Vec::new(), Vec::new());
        for (number, clipped) in shapes.enumerate() {
            collect(&clipped.shape, clipped.clip_rect, number, &mut words, &mut boxes, notes);
        }
        for word in &words {
            let (place, clip) = (word.place, word.clip);
            let over = [clip.left() - place.left(), place.right() - clip.right(), clip.top() - place.top(), place.bottom() - clip.bottom()];
            for (over, side) in over.iter().zip(["left", "right", "top", "bottom"]) {
                if *over > 1.5 {
                    notes.push(format!("CUT {side} by {over:.0}: {} {} {layer}", word.text, at(place)));
                }
            }
        }
        for (i, one) in words.iter().enumerate() {
            let seen = one.place.intersect(one.clip);
            for other in &words[i + 1..] {
                let both = seen.intersect(other.place).intersect(other.clip);
                // the same words a hair's breadth away are the edge around them
                let edge = one.text == other.text && one.place.min.distance(other.place.min) < 2.5;
                if both.width() > 2.5 && both.height() > 3.0 && !edge {
                    notes.push(format!("ON TOP: {} | {} {} {layer}", one.text, other.text, at(both)));
                }
            }
            for (number, place) in boxes.iter().filter(|(number, _)| *number > one.number) {
                let both = seen.intersect(*place);
                if both.width() > 2.0 && both.height() > 2.0 {
                    notes.push(format!("HIDDEN by box {number}: {} {} {layer}", one.text, at(both)));
                }
            }
        }
    }

    /// The end of a frame: writes the list of the photographed one, forgets that of any other.
    pub fn end_frame(ctx: &egui::Context, photographed: bool) {
        let Some(path) = wanted() else { return };
        let mut notes = std::mem::take(&mut NOTES.lock().unwrap().1);
        if !photographed {
            return;
        }
        let mut layers: Vec<egui::LayerId> = ctx.memory(|memory| memory.layer_ids().collect());
        if !layers.contains(&egui::LayerId::background()) {
            layers.push(egui::LayerId::background());
        }
        ctx.graphics(|graphics| {
            for layer in layers {
                if let Some(list) = graphics.get(layer) {
                    let name = if layer.order == egui::Order::Background { String::new() } else { layer.short_debug_format() };
                    look(list.all_entries(), &name, &mut notes);
                }
            }
        });
        for (_, columns, count, at) in CHANGES.lock().unwrap().iter().filter(|known| known.2 > 0) {
            notes.push(format!("MOVED {count} times, last at {at:.1} s: {columns:?}"));
        }
        let mut seen = std::collections::HashSet::new();
        notes.retain(|note| seen.insert(note.clone()));
        if let Err(problem) = std::fs::write(path, notes.join("\n")) {
            eprintln!("could not write the layout list: {problem}");
        }
    }
}

#[cfg(feature = "samples")]
pub use on::*;

#[cfg(not(feature = "samples"))]
mod off {
    #[inline(always)]
    pub fn title(_words: &str) {}
    #[inline(always)]
    pub fn card(_content: f32, _place: f32) {}
    #[inline(always)]
    pub fn columns(_page: egui::Id, _columns: &[Vec<usize>], _now: f64) {}
    #[inline(always)]
    pub fn no_icon(_title: &str) {}
    #[inline(always)]
    pub fn shortened(_full: &str, _shown: &str) {}
    #[inline(always)]
    pub fn end_frame(_ctx: &egui::Context, _photographed: bool) {}
}

#[cfg(not(feature = "samples"))]
pub use off::*;
