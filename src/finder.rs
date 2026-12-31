//! The search in a list: a small field in the title row of its card. What fits stays in the list, in
//! the order it had. The card keeps its height meanwhile, so that nothing below it jumps.

use egui::{pos2, vec2, FontId, Id, Key, Rect, Ui};

use crate::icons::Icon;
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::trust::{self, Seal};
use crate::widgets::*;
use crate::zoom;

/// Size of the letters in the title row.
const SMALL: f32 = 10.5;

#[derive(Clone, Default)]
pub struct Finder {
    text: String,
    /// The words of it in small letters.
    words: Vec<String>,
    /// The text has changed in this frame.
    changed: bool,
    /// Enter was pressed in the field in this frame.
    entered: bool,
    /// Where the text is written, and how much of that it needs.
    inside: Option<Rect>,
    taken: f32,
    /// How high the list is without a search, in its card and in the sheet of the card.
    high: [f32; 2],
}

/// Draws the field and below it the `list`, which gets the height that is left of `height`. To be called
/// first after `section`. `salt` tells one list from the others: what was typed stays with it, also while
/// another page is open. `what` stands in the empty field, and `lines` is how many lines there are without a
/// search: a few are seen at a glance and need none.
pub fn over<R>(ui: &mut Ui, salt: &str, what: &str, lines: usize, height: f32, list: impl FnOnce(&mut Ui, &Finder, f32) -> R) -> R {
    const FEW: usize = 3;
    let id = key(salt);
    let mut find: Finder = ui.data_mut(|d| d.remove_temp(id)).unwrap_or_default();
    let top = ui.cursor().top();
    if lines > FEW || find.is_on() {
        find.field(ui, id, what);
    } else {
        find = Finder { high: find.high, ..Finder::default() };
    }
    let left = height - (ui.cursor().top() - top);
    let result = list(ui, &find, left);
    find.keep(ui, top);
    ui.data_mut(|d| d.insert_temp(id, find));
    result
}

/// All lines again, for somebody who comes from another page to see one of them.
pub fn clear(ctx: &egui::Context, salt: &str) {
    ctx.data_mut(|d| d.remove_temp::<Finder>(key(salt)));
}

fn key(salt: &str) -> Id {
    Id::new(("search in a list", salt))
}

impl Finder {
    /// Right behind the title, or in a line of its own where the title row is too full.
    fn field(&mut self, ui: &mut Ui, id: Id, what: &str) {
        const LEAST: f32 = 84.0;
        const MOST: f32 = 190.0;
        let words = |ui: &Ui, text: &str| ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(SMALL), DIM()).size().x;
        let mut size = SMALL;
        let response = match title_gap(ui).filter(|gap| gap.width() >= LEAST) {
            Some(gap) => {
                let place = Rect::from_min_size(gap.min, vec2(gap.width().min(MOST), gap.height()));
                let what = if words(ui, what) + 30.0 <= place.width() { what } else { "Search" };
                search_at(ui, place, Some(id), &mut self.text, what, size)
            }
            None => {
                size = 11.5;
                let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), egui::Sense::hover());
                search_at(ui, place, Some(id), &mut self.text, what, size)
            }
        };
        self.changed = response.changed();
        if self.changed {
            self.words = self.text.split_whitespace().map(str::to_lowercase).collect();
        }
        self.entered = self.is_on() && response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        self.inside = Some(response.rect);
        self.taken = words(ui, &self.text) * size / SMALL;
        // not while somebody types: it would cover the first lines
        if !response.has_focus() {
            response.on_hover_text("Ctrl + F leads here, Esc brings all lines back.");
        }
    }

    /// Something is searched for.
    pub fn is_on(&self) -> bool {
        !self.words.is_empty()
    }

    /// Whether every word that was typed is in one of the texts, no matter how large the letters are.
    pub fn finds(&self, texts: &[&str]) -> bool {
        let texts: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
        self.words.iter().all(|word| texts.iter().any(|text| text.contains(word.as_str())))
    }

    /// The same for a program: by its name, that of its file, who has signed it, and `more`. The folders count
    /// only when a part of a path was typed: "pro" does not mean everything in Program Files.
    pub fn finds_program(&self, name: &str, file: &str, more: &[&str]) -> bool {
        if self.text.contains(['\\', '/']) {
            return file.to_lowercase().contains(self.text.trim().trim_matches('"').to_lowercase().as_str());
        }
        let signer = match trust::seal_of(file) {
            Some(Seal::Good(signer)) => signer,
            _ => String::new(),
        };
        let mut texts = vec![name, file.rsplit(['\\', '/']).next().unwrap_or_default(), signer.as_str()];
        texts.extend(more);
        self.finds(&texts)
    }

    /// Takes out of the list what does not fit and writes into the field how much is left. False when that is
    /// nothing; then it says so where the list would be.
    pub fn sift<T>(&self, ui: &mut Ui, list: &mut Vec<T>, fits: impl Fn(&Finder, &T) -> bool) -> bool {
        if !self.is_on() {
            return true;
        }
        let all = list.len();
        list.retain(|line| fits(self, line));
        self.tell(ui, list.len(), all);
        if list.is_empty() {
            let words = format!("Nothing here fits \"{}\". Empty the field to see all {all} again.", self.text.trim());
            let high = self.high[usize::from(zoom::in_sheet())];
            // a card of a few lines has no room for the sign
            if ui.available_height() < 130.0 || (high > 0.0 && high < 130.0) {
                ui.add_space(4.0);
                ui.add(egui::Label::new(egui::RichText::new(words).size(11.0).color(MUTED())).wrap());
            } else {
                nothing_to_show(ui, Icon::Search, "Nothing found", &words);
            }
        }
        !list.is_empty()
    }

    /// "3 of 100" at the end of the field, where the text leaves room for it.
    fn tell(&self, ui: &Ui, left: usize, all: usize) {
        let Some(inside) = self.inside else { return };
        let words = ui.painter().layout_no_wrap(format!("{left} of {all}"), FontId::proportional(9.5), DIM());
        let at = pos2(inside.right() - words.size().x, inside.center().y - words.size().y / 2.0);
        if inside.left() + self.taken + 10.0 <= at.x {
            ui.painter().galley(at, words, DIM());
        }
    }

    /// For `Table::jump`: with every letter the list begins at its top again.
    pub fn jump(&self) -> Option<usize> {
        self.changed.then_some(0)
    }

    /// The line that Enter has chosen, which is the first one.
    pub fn first(&self) -> Option<usize> {
        self.entered.then_some(0)
    }

    /// With fewer lines the card stays as high as it was.
    fn keep(&mut self, ui: &mut Ui, top: f32) {
        let high = &mut self.high[usize::from(zoom::in_sheet())];
        let now = ui.min_rect().bottom() - top;
        if self.words.is_empty() {
            *high = now;
            return;
        }
        // the space begins below the gap that follows the last line
        let less = (*high - now - ui.spacing().item_spacing.y).min(ui.available_height());
        if less > 0.0 {
            ui.add_space(less);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Finder {
        Finder { text: text.to_owned(), words: text.split_whitespace().map(str::to_lowercase).collect(), ..Finder::default() }
    }

    #[test]
    fn every_word_has_to_be_somewhere() {
        let chrome = ["Google Chrome", "chrome.exe", "Google LLC"];
        assert!(typed("chr").finds(&chrome));
        assert!(typed("LLC chrome").finds(&chrome));
        assert!(!typed("chrome mozilla").finds(&chrome));
        assert!(typed("").finds(&chrome));
        assert!(typed("  ").finds(&chrome));
        assert!(typed("ÖFFNER").finds(&["Dosenöffner"]));
    }

    const NAMES: [&str; 5] = ["steam", "obs-studio", "chrome", "python", "discord"];

    /// One frame of a card with a list: the names that are left, what Enter has chosen, and the height of the card.
    fn frame(ctx: &egui::Context, events: Vec<egui::Event>) -> (Vec<&'static str>, Option<usize>, f32) {
        let mut seen = (Vec::new(), None, 0.0);
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let _ = ctx.run(egui::RawInput { events, screen_rect: Some(screen), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let card = ui.vertical(|ui| {
                    section(ui, "PROGRAMS", None);
                    over(ui, "test", "Search a program", NAMES.len(), 300.0, |ui, find, _| {
                        let mut names = NAMES.to_vec();
                        if find.sift(ui, &mut names, |find, name| find.finds(&[name])) {
                            names.iter().for_each(|name| drop(ui.label(*name)));
                        }
                        (seen.0, seen.1) = (names, find.first());
                    });
                });
                seen.2 = card.response.rect.height();
            });
        });
        seen
    }

    fn press(key: Key, command: bool) -> Vec<egui::Event> {
        let modifiers = egui::Modifiers { ctrl: command, command, ..Default::default() };
        vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
    }

    #[test]
    fn the_keys_search_choose_and_give_everything_back() {
        let ctx = egui::Context::default();
        let typed = |words: &str| vec![egui::Event::Text(words.to_owned())];
        let (names, _, high) = frame(&ctx, Vec::new());
        assert_eq!(names, NAMES);
        // without the field nobody hears what is typed
        assert_eq!(frame(&ctx, typed("st")).0, NAMES);
        frame(&ctx, press(Key::F, true));
        let (names, first, now) = frame(&ctx, typed("st"));
        assert_eq!((names, first), (vec!["steam", "obs-studio"], None));
        assert!((now - high).abs() < 0.5, "{now} instead of {high}");
        assert_eq!(frame(&ctx, press(Key::Enter, false)).1, Some(0));
        assert_eq!(frame(&ctx, Vec::new()), (vec!["steam", "obs-studio"], None, now));

        frame(&ctx, press(Key::F, true));
        let (names, _, now) = frame(&ctx, typed("zz"));
        assert!(names.is_empty());
        assert!((now - high).abs() < 0.5, "{now} instead of {high}");
        assert_eq!(frame(&ctx, press(Key::Escape, false)).0, NAMES);
        clear(&ctx, "test");
    }

    #[test]
    fn folders_count_only_when_a_path_is_typed() {
        let file = r"C:\Program Files\Epic Games\Launcher\Portal.exe";
        assert!(typed("portal").finds_program("Epic", file, &[]));
        assert!(!typed("program").finds_program("Epic", file, &[]));
        assert!(!typed("c:").finds_program("Epic", file, &[]));
        assert!(typed(r"epic games\launcher").finds_program("Epic", file, &[]));
        assert!(typed(r#""C:\Program Files\Epic""#).finds_program("Epic", file, &[]));
        assert!(!typed(r"steam\").finds_program("Epic", file, &[]));
        assert!(typed("epic signed").finds_program("Epic", file, &["not signed"]));
    }
}
