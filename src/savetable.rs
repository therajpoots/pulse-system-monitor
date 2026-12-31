//! The button that writes what a page shows as a table, for Excel and others: on a thread of its own, and
//! the folder opens when it is done.

use std::sync::{Arc, Mutex};

use egui::Ui;

use crate::icons::Icon;
use crate::sources::win;
use crate::theme::*;
use crate::widgets::*;

/// The table that is being written, or why it could not be.
#[derive(Default, Clone, PartialEq)]
enum Saving {
    #[default]
    Nothing,
    Busy,
    Failed(String),
}

#[derive(Default, Clone)]
pub struct Saver(Arc<Mutex<Saving>>);

impl Saver {
    /// `possible`: there is something to write. `table` hands over what makes the words, which can take a while.
    pub fn button<W: FnOnce() -> String + Send + 'static>(&self, ui: &mut Ui, name: &'static str, tip: &str, offset: i64, possible: bool, table: impl FnOnce() -> W) {
        let saving = self.0.lock().map(|saving| saving.clone()).unwrap_or_default();
        if saving == Saving::Busy {
            status_pill(ui, "writing the table", BLUE, true);
            return;
        }
        if possible && ghost_button(ui, Some(Icon::Tray), "Save as a table", accent()).on_hover_text(tip).clicked() {
            let (words, slot, ctx) = (table(), Arc::clone(&self.0), ui.ctx().clone());
            self.put(Saving::Busy);
            let write = move || {
                let result = crate::report::save_table(name, &words(), offset);
                if let Ok(path) = &result {
                    win::show_in_folder(path);
                }
                Saver(slot).put(result.err().map_or(Saving::Nothing, |why| Saving::Failed(why.to_string())));
                ctx.request_repaint();
            };
            if let Err(why) = std::thread::Builder::new().name("table".to_owned()).spawn(write) {
                self.put(Saving::Failed(why.to_string()));
            }
        }
        if let Saving::Failed(why) = saving {
            status_pill(ui, &format!("The table could not be written: {why}"), RED, false);
        }
    }

    fn put(&self, new: Saving) {
        if let Ok(mut saving) = self.0.lock() {
            *saving = new;
        }
    }
}
