//! The disk map, second page of the Clean tab: where the room of a drive went. Every folder is a
//! tile as large as what lies in it; beside it the biggest files, the kinds of files, what came in
//! the last days and when the drive is full. `diskmap.rs` reads the drive, `treemap.rs` makes the
//! picture; nothing runs before the page is opened.

use std::cmp::Reverse;
use std::hash::Hash;
use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::text::LayoutJob;
use egui::{pos2, vec2, Align2, Color32, Context, CursorIcon, FontId, Galley, Id, Modifiers, PointerButton, Rect, RichText, Sense, Shape, Ui};

use crate::dashboard::panel;
use crate::diskmap::{self, BigFile, Map, Sum, Tree, What, DAYS, NONE};
use crate::icons::{self, Icon};
use crate::program_panel::{menu_line, menu_row};
use crate::shell::{notice, popup_frame};
use crate::sources::win;
use crate::table::{numbers, words, Clicks, Column, Sort, Table};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_clean::{band, free_color, Band};
use crate::tabs_processes::{free_keys, nothing_to_show};
use crate::tabs_reliability::space_rows;
use crate::theme::*;
use crate::treemap::{self, Flight, Key, Of, Picture, Tile};
use crate::widgets::*;
use crate::{cleaner, health, when, zoom};

const BETWEEN: f32 = 10.0;
/// So long after somebody last looked at the page the map gives its memory back.
const REST_S: f64 = 300.0;
/// How long the page says how the last move went.
const SAID_S: f64 = 10.0;
/// Lines of the list of files in a page that scrolls.
const LINES: usize = 14;

// ---- what the page remembers ----------------------------------------------------------------

/// What a right click was on.
#[derive(Clone)]
enum Subject {
    Folder(u32),
    File(BigFile),
}

/// What has to wait until the map is no longer locked.
enum Wish {
    Read(String),
    Stop,
    Elevate,
}

/// A file on its way to the Recycle Bin: the reading it is from, and whether it arrived.
type Moved = Arc<Mutex<Option<(f64, BigFile, bool)>>>;

/// The biggest files of a choice, ready to be shown.
#[derive(Default)]
struct List {
    made_for: Option<(u64, u32, Option<What>, Option<(i64, i64)>, Sort)>,
    files: Vec<BigFile>,
}

#[derive(Default)]
pub struct View {
    /// The map is shown and not the page that cleans.
    pub open: bool,
    hub: diskmap::Hub,
    /// The drive that is wanted: "C:\".
    root: String,
    /// The reading that the numbers of the folders below belong to.
    began: f64,
    /// The folder shown in the map, and its path while a new reading has not come across it.
    folder: u32,
    way: Option<String>,
    /// What the list is about: a folder, a kind of files, days counted back from today.
    scope: u32,
    kind: Option<What>,
    came: Option<(i64, i64)>,
    chosen: Option<(u32, Box<str>)>,
    /// Bring the chosen file into view.
    jump: bool,
    /// State of the map that is drawn, and since when.
    shown: (u64, f64),
    picture: Option<Picture>,
    flight: Option<Flight>,
    list: List,
    sort: Sort,
    /// The folder that most of the new files went to, for one state of the map.
    fresh_in: (u64, u32),
    subject: Option<Subject>,
    /// The file somebody wants to get rid of.
    ask: Option<BigFile>,
    moved: Moved,
    moving: bool,
    said: Option<(bool, String, f64)>,
    seen_at: Option<f64>,
}

impl View {
    /// `--section map` opens the map.
    pub fn show(&mut self, section: &str) {
        self.open |= section == "map";
    }

    /// Called now and then, also while Pulse is hidden: a map nobody looks at is given back.
    pub fn rest(&mut self, now: f64) {
        if !self.seen_at.is_some_and(|t| now - t > REST_S) {
            return;
        }
        self.seen_at = None;
        self.remember_way();
        diskmap::forget(&self.hub);
        (self.picture, self.flight, self.list) = (None, None, List::default());
    }

    /// Keeps the path of the open folder for the next reading.
    fn remember_way(&mut self) {
        if let Ok(map) = self.hub.lock() {
            if self.folder != 0 && !map.tree.is_empty() {
                self.way = Some(map.tree.path(self.folder));
            }
        }
    }

    /// Goes along with what happened to the map since the last frame.
    fn follow(&mut self, map: &mut Map, time: f64, utc_offset: i64) {
        let anew = map.began != self.began;
        if anew {
            self.began = map.began;
            (self.folder, self.scope, self.chosen) = (0, 0, None);
            (self.picture, self.flight) = (None, None);
        }
        let moved = self.moved.lock().ok().and_then(|mut slot| slot.take());
        if let Some((began, file, done)) = moved {
            self.moving = false;
            if done && began == map.began && !map.tree.is_empty() {
                map.tree.take(file.folder, &file.name, diskmap::today(map.began, utc_offset), utc_offset);
                map.version += 1;
            }
            let text = if done {
                crate::words::here(format!("{} is in the Recycle Bin. The room comes back when the bin is emptied.", file.name))
            } else {
                crate::words::here(format!("{} could not be moved: a program has it open, or Windows does not allow it.", file.name))
            };
            self.said = Some((done, text, time));
        }
        // while the drive is read, a new state every now and then is enough
        let held = if map.seconds < 2.0 { 0.5 } else { 1.5 };
        if anew || map.version != self.shown.0 && (!map.running || time - self.shown.1 >= held) {
            self.shown = (map.version, time);
            if let Some(way) = self.way.take() {
                match map.tree.find(&way) {
                    Some(id) => (self.folder, self.scope) = (id, id),
                    None if map.running => self.way = Some(way),
                    None => {}
                }
            }
        }
    }

    /// Opens a folder in the map; the list follows.
    fn go(&mut self, id: u32) {
        (self.folder, self.scope, self.way) = (id, id, None);
    }

    fn choose(&mut self, file: &BigFile) {
        self.chosen = Some((file.folder, file.name.clone()));
    }

    fn is_chosen(&self, file: &BigFile) -> bool {
        self.chosen.as_ref().is_some_and(|(folder, name)| *folder == file.folder && *name == file.name)
    }

    /// Turns the map to where this file has a tile of its own, and marks it.
    fn show_file(&mut self, tree: &Tree, file: &BigFile) {
        let mut at = file.folder;
        for _ in 0..3 {
            let folder = tree.get(at);
            if folder.parent == NONE || folder.bytes > file.bytes.saturating_mul(3) {
                break;
            }
            at = folder.parent;
        }
        (self.folder, self.way) = (at, None);
        self.choose(file);
    }

    fn make_list(&mut self, seen: &Seen) {
        let made_for = (seen.version, self.scope, self.kind, self.came, self.sort);
        if self.list.made_for != Some(made_for) {
            let files = biggest(seen, self.scope, self.kind, self.came, self.sort);
            self.list = List { made_for: Some(made_for), files };
        }
    }

    /// Moves a file to the Recycle Bin; a large one takes a moment.
    fn remove(&mut self, ctx: &Context, file: BigFile, path: String) {
        let (slot, ctx, began) = (Arc::clone(&self.moved), ctx.clone(), self.began);
        let started = std::thread::Builder::new().name("pulse-recycle".to_owned()).spawn(move || {
            let done = cleaner::recycle(Path::new(&path));
            if let Ok(mut slot) = slot.lock() {
                *slot = Some((began, file, done));
            }
            ctx.request_repaint();
        });
        self.moving = started.is_ok();
    }
}

/// What all cards of the page go by.
struct Seen<'a> {
    map: &'a Map,
    tree: &'a Tree,
    version: u64,
    /// "C:"
    drive: String,
    /// Room that is taken on the drive but was not found: folders Pulse may not read.
    hidden: u64,
    /// The day of the reading, and the one of now.
    day: i64,
    today: i64,
    utc_offset: i64,
    elevated: bool,
}

impl Seen<'_> {
    /// "12.3 GiB · 8 % of what is on C:"
    fn size(&self, bytes: u64) -> String {
        let part = bytes as f64 * 100.0 / self.map.used.max(1) as f64;
        match part {
            p if p >= 9.95 => format!("{} · {p:.0} % of what is on {}", fmt_bytes(bytes), self.drive),
            p if p >= 0.1 => format!("{} · {p:.1} % of what is on {}", fmt_bytes(bytes), self.drive),
            _ => fmt_bytes(bytes),
        }
    }

    /// "today", "yesterday", "23 Dec" or "23 Dec 2024"
    fn date(&self, t: i64) -> String {
        let t = t as f64;
        match self.today - when::day_number(t, self.utc_offset) {
            0 => "today".to_owned(),
            1 => "yesterday".to_owned(),
            days if days.abs() < 300 => when::day(t, self.utc_offset),
            _ => format!("{} {}", when::day(t, self.utc_offset), when::civil(t, self.utc_offset).year),
        }
    }

    /// The date of a day so long before the reading.
    fn day_before(&self, age: i64) -> f64 {
        self.map.began - age as f64 * 86_400.0
    }
}

/// The biggest files in a folder, of a kind and from some days, in the order of a column.
fn biggest(seen: &Seen, scope: u32, kind: Option<What>, came: Option<(i64, i64)>, sort: Sort) -> Vec<BigFile> {
    let tree = seen.tree;
    let fits = |file: &&BigFile| {
        let age = seen.day - when::day_number(file.created as f64, seen.utc_offset);
        kind.is_none_or(|kind| kind == file.what) && came.is_none_or(|(from, to)| (from..=to).contains(&age)) && (scope == 0 || tree.lies_in(file.folder, scope))
    };
    let mut files: Vec<BigFile> = tree.big.iter().filter(fits).cloned().collect();
    match sort.column {
        1 => files.sort_by_cached_key(|f| f.name.to_lowercase()),
        2 => files.sort_by_cached_key(|f| (tree.path(f.folder).to_lowercase(), Reverse(f.bytes))),
        3 => files.sort_by_key(|f| Reverse(f.changed)),
        _ => files.sort_by_key(|f| Reverse(f.bytes)),
    }
    if sort.reversed {
        files.reverse();
    }
    files
}

// ---- the page -------------------------------------------------------------------------------

pub fn map_page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let mut view = std::mem::take(&mut state.disk);
    if view.root.is_empty() {
        view.root = system_drive();
    }
    let mut wish = None;
    let hub = Arc::clone(&view.hub);
    if let Ok(mut map) = hub.lock() {
        view.follow(&mut map, ui.input(|i| i.time), cx.utc_offset);
        wish = page(ui, cx, &mut view, &map, state.relaunch_failed);
        if wish.is_none() && map.root != view.root {
            wish = Some(Wish::Read(view.root.clone()));
        }
    }
    view.seen_at = Some(when::now());
    let mut elevate = false;
    match wish {
        Some(Wish::Read(root)) => {
            if root == view.root {
                view.remember_way();
            } else {
                (view.way, view.kind, view.came) = (None, None, None);
            }
            view.root = root;
            diskmap::start(&view.hub, ui.ctx(), &view.root, when::now(), cx.utc_offset);
            ui.ctx().request_repaint();
        }
        Some(Wish::Stop) => diskmap::stop(&view.hub),
        Some(Wish::Elevate) => elevate = true,
        None => {}
    }
    state.disk = view;
    if elevate {
        tabs::relaunch(ui.ctx(), state, cx.args, Tab::Clean, &["--section", "map"]);
    }
}

fn system_drive() -> String {
    if cfg!(windows) {
        std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned()) + "\\"
    } else {
        "/".to_owned()
    }
}

/// The drives of this PC: "C:\", on Linux the folders they are mounted at.
fn drives(cx: &TabCtx) -> Vec<String> {
    let path = |name: &str| match name {
        letter if letter.len() == 2 && letter.ends_with(':') => Some(format!("{letter}\\")),
        folder if folder.starts_with('/') => Some(folder.to_owned()),
        _ => None,
    };
    cx.snap.volumes.iter().filter_map(|v| path(&v.name)).collect()
}

/// "C:" for "C:\"
fn short(root: &str) -> &str {
    match root.trim_end_matches(['\\', '/']) {
        "" => "/",
        name => name,
    }
}

fn page(ui: &mut Ui, cx: &TabCtx, view: &mut View, map: &Map, failed: bool) -> Option<Wish> {
    let tree = &map.tree;
    let found = if tree.is_empty() { 0 } else { tree.get(0).bytes };
    let seen = Seen {
        map,
        tree,
        version: view.shown.0,
        drive: short(&view.root).to_owned(),
        hidden: if map.running || map.stopped { 0 } else { map.used.saturating_sub(found) },
        day: diskmap::today(map.began, cx.utc_offset),
        today: diskmap::today(when::now(), cx.utc_offset),
        utc_offset: cx.utc_offset,
        elevated: cx.elevated,
    };
    let wish = head(ui, cx, view, &seen, found, failed);
    if tree.is_empty() {
        return wish;
    }
    view.make_list(&seen);
    ui.add_space(BETWEEN);
    if cx.fit {
        in_view(ui, cx, view, &seen);
    } else {
        in_a_column(ui, cx, view, &seen);
    }
    if view.ask.is_none() && view.folder != 0 && free_keys(ui) {
        let up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, egui::Key::Backspace) || i.pointer.button_pressed(PointerButton::Extra1));
        if up {
            view.go(tree.get(view.folder).parent);
        }
    }
    question(ui.ctx(), view, &seen);
    wish
}

/// Drive, state and what can be done, in the strip at the top.
fn head(ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen, found: u64, failed: bool) -> Option<Wish> {
    let (map, tree) = (seen.map, seen.tree);
    let root = view.root.clone();
    let room = kept(ui, &format!("disk_room {root}"), 2.0, || win::drive_room(&root));
    let (free, size) = room.unwrap_or((0, 0));
    let free_share = (size > 0).then(|| free as f32 / size as f32);
    let read = (found as f64 / map.used.max(1) as f64).min(1.0) as f32;
    let empty = tree.is_empty();
    let top = (!empty).then(|| *tree.get(0));

    let pill = if empty || map.running {
        (format!("reading {} · {:.0} %", seen.drive, read * 100.0), accent(), true)
    } else if map.stopped {
        ("stopped early".to_owned(), AMBER, false)
    } else {
        (format!("read {}", when::ago(map.began, when::now())), GREEN, false)
    };
    let counted = |value: String| if empty { dash() } else { value };
    let hidden = if map.running || map.stopped || empty { dash() } else { fmt_bytes(seen.hidden) };
    let unread = tree.shut;
    let strip = Band {
        title: "Disk map",
        pill,
        sentence: sentence(view, seen),
        tiles: vec![
            (fmt_bytes(free), "free", free_color(free_share), format!("{} of {} are used", fmt_bytes(size.saturating_sub(free)), fmt_bytes(size))),
            (counted(group_thousands(top.map_or(0, |f| f.files as u64))), "files", BLUE, format!("In {} folders. A file with several names counts once.", group_thousands(top.map_or(0, |f| f.folders as u64)))),
            (counted(fmt_bytes(top.map_or(0, |f| f.fresh))), "new in 30 days", TEAL, "Files that came to this drive in the last 30 days.".to_owned()),
            (hidden, "not readable", if unread > 0 { AMBER } else { GREEN }, crate::words::here(format!("Room that is taken but that Pulse may not look at: {} folders, restore points and what Windows keeps for itself.", group_thousands(unread as u64)))),
        ],
    };
    let mut wish = None;
    view.open = band(
        ui,
        true,
        &strip,
        &mut |ui, size| {
            if empty || map.running {
                progress_ring(ui, size, read, accent(), &format!("{:.0} %", read * 100.0), "read");
            } else {
                let used = 1.0 - free_share.unwrap_or(1.0);
                let color = if used >= 0.95 { RED } else if used >= 0.9 { AMBER } else { BLUE };
                progress_ring(ui, size, used, color, &format!("{:.0} %", used * 100.0), "used");
            }
        },
        &mut |ui| {
            let drives = drives(cx);
            for drive in drives.iter().filter(|_| drives.len() > 1) {
                let here = *drive == root;
                if pill_button(ui, Some(Icon::Disk), short(drive), here, BLUE).clicked() && !here {
                    wish = Some(Wish::Read(drive.clone()));
                }
            }
            if map.running {
                if action_button(ui, Some(Icon::Close), "Stop", RED, true).clicked() {
                    wish = Some(Wish::Stop);
                }
                return;
            }
            if ghost_button(ui, Some(Icon::Refresh), "Read again", accent()).on_hover_text("Only looks at names, sizes and dates").clicked() {
                wish = Some(Wish::Read(root.clone()));
            }
            if unread > 0 && !seen.elevated {
                let button = ghost_button(ui, Some(Icon::Shield), here!("Restart as administrator"), AMBER);
                if button.on_hover_text(crate::words::here(format!("{} folders belong to Windows or to other users and stay closed without administrator rights", group_thousands(unread as u64)))).clicked() {
                    wish = Some(Wish::Elevate);
                }
                if failed {
                    small(ui, here!("The Windows question was answered with No."));
                }
            }
        },
        &mut |_| {},
    );
    wish
}

fn sentence(view: &mut View, seen: &Seen) -> String {
    let tree = seen.tree;
    if tree.is_empty() || seen.map.running {
        return format!("Pulse goes through the names and sizes of everything on {}. No file is opened, and nothing is written down.", seen.drive);
    }
    if seen.map.stopped {
        return "Stopped early, so all numbers are too small. Read the drive again for the whole picture.".to_owned();
    }
    let most = What::ALL.into_iter().max_by_key(|w| tree.kinds[*w as usize].0).unwrap_or(What::Other);
    let mut text = format!("{} take the most room: {}.", most.label(), fmt_bytes(tree.kinds[most as usize].0));
    let fresh = tree.get(0).fresh;
    if fresh > 0 {
        text += &format!(" {} came in the last 30 days", fmt_bytes(fresh));
        let place = fresh_in(view, seen);
        text += &if place == 0 { ".".to_owned() } else { format!(", most of it in {}.", tree.path(place)) };
    }
    text
}

/// The folder that holds at least half of what is new.
fn fresh_in(view: &mut View, seen: &Seen) -> u32 {
    if view.fresh_in.0 != seen.version {
        view.fresh_in = (seen.version, seen.tree.follow(0, 0.5, |f| f.fresh));
    }
    view.fresh_in.1.min(seen.tree.len() as u32 - 1)
}

// ---- where the cards stand ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Card {
    Map,
    Days,
    Files,
    Kinds,
    Full,
}

impl Card {
    fn title(self, seen: &Seen) -> String {
        match self {
            Card::Map => format!("WHAT IS ON {}", seen.drive),
            Card::Days => "NEW IN THE LAST 30 DAYS".to_owned(),
            Card::Files => "BIGGEST FILES".to_owned(),
            Card::Kinds => "BY KIND".to_owned(),
            Card::Full => "WHEN IS IT FULL".to_owned(),
        }
    }

    fn note(self, view: &View, seen: &Seen) -> Option<String> {
        match self {
            Card::Map => None,
            Card::Days => {
                let (bytes, files) = seen.tree.days.iter().fold((0, 0), |sum: Sum, day| (sum.0 + day.0, sum.1 + day.1));
                Some(format!("{} in {} files", fmt_bytes(bytes), group_thousands(files as u64)))
            }
            Card::Files => {
                let least = view.list.files.iter().map(|f| f.bytes).min()?;
                Some(format!("{} files from {}", group_thousands(view.list.files.len() as u64), fmt_bytes(least)))
            }
            Card::Kinds => Some("click for one of them".to_owned()),
            Card::Full => Some("at the pace of the last weeks".to_owned()),
        }
    }

    fn draw(self, ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen) {
        match self {
            Card::Map => map_card(ui, cx, view, seen),
            Card::Days => days_card(ui, cx, view, seen),
            Card::Files => files_card(ui, cx, view, seen),
            Card::Kinds => kinds_card(ui, cx, view, seen),
            Card::Full => {
                let space = kept(ui, "disk_space", 60.0, || Arc::new(health::space(cx.snap, cx.info, cx.utc_offset)));
                let height = height(ui, cx, 40.0 * space.volumes.len() as f32 + 30.0);
                let all = zoom::in_sheet();
                zoom::scroll(ui, "disk_full", height, |ui| space_rows(ui, &space.volumes, space.notes, cx.utc_offset, all));
            }
        }
    }
}

/// Everything at once, for the full screen.
fn in_view(ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let days_h = if area.height() < 480.0 { 88.0 } else { 112.0 };
    let mut cards = Vec::new();
    let half = BETWEEN / 2.0;
    let beside = |rect: Rect, share: f32| {
        let (left, right) = rect.split_left_right_at_fraction(share);
        (left.with_max_x(left.right() - half), right.with_min_x(right.left() + half))
    };
    let below = |rect: Rect, y: f32| {
        let (top, bottom) = rect.split_top_bottom_at_y(y);
        (top.with_max_y(top.bottom() - half), bottom.with_min_y(bottom.top() + half))
    };
    if area.width() >= 820.0 {
        let (left, right) = beside(area, 0.6);
        let (map, days) = below(left, left.bottom() - days_h - half);
        let (files, rest) = below(right, right.top() + right.height() * 0.54);
        let (kinds, full) = beside(rest, 0.55);
        cards.extend([(Card::Map, map), (Card::Days, days), (Card::Files, files), (Card::Kinds, kinds), (Card::Full, full)]);
    } else {
        let (map, rest) = below(area, area.top() + area.height() * 0.46);
        let (files, rest) = below(rest, rest.top() + rest.height() * 0.42);
        let (days, rest) = below(rest, rest.top() + days_h.min(rest.height() * 0.4));
        let (kinds, full) = beside(rest, 0.55);
        cards.extend([(Card::Map, map), (Card::Files, files), (Card::Days, days), (Card::Kinds, kinds), (Card::Full, full)]);
    }
    for (card, rect) in cards {
        let (title, note) = (card.title(seen), card.note(view, seen));
        panel(ui, rect, &title, note.as_deref(), |ui| card.draw(ui, cx, view, seen));
    }
}

/// Cards below each other, for windows that scroll.
fn in_a_column(ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen) {
    let mut draw = |flow: &mut Flow, card: Card| {
        let (title, note) = (card.title(seen), card.note(view, seen));
        flow.card(|ui| {
            section(ui, &title, note.as_deref());
            card.draw(ui, cx, view, seen);
        });
    };
    let width = ui.available_width();
    draw(&mut Flow::with_fit(ui, 1, None, 39), Card::Map);
    ui.add_space(BETWEEN);
    let mut flow = Flow::with_fit(ui, tabs::columns(cx, width).min(2), None, 38);
    for card in [Card::Files, Card::Kinds, Card::Days, Card::Full] {
        draw(&mut flow, card);
    }
}

/// Whether a card has a fixed height to fill.
fn fills(cx: &TabCtx) -> bool {
    cx.fit || zoom::in_sheet()
}

/// Height of a list or a picture: what is left of the card, or its own in a page that scrolls.
fn height(ui: &Ui, cx: &TabCtx, natural: f32) -> f32 {
    if fills(cx) { zoom::list_height(ui, natural, f32::INFINITY) } else { natural }
}

// ---- the map --------------------------------------------------------------------------------

fn map_card(ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen) {
    let tree = seen.tree;
    let mut go = way_row(ui, view.folder, tree);
    let width = ui.available_width();
    let words_h = if width < 760.0 { 48.0 } else { 34.0 };
    let gap = ui.spacing().item_spacing.y;
    let picture_h = (height(ui, cx, (width * 0.55).clamp(240.0, 420.0) + words_h) - words_h - gap).max(60.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, picture_h).floor(), Sense::click());
    let painter = ui.painter_at(rect);
    let time = ui.input(|i| i.time);

    let key = Key {
        version: seen.version,
        folder: view.folder,
        only: view.kind,
        hidden: if view.folder == 0 { seen.hidden } else { 0 },
        size: rect.size(),
        pixels_per_point: ui.ctx().pixels_per_point(),
        dark: dark(),
    };
    let picture = match view.picture.take() {
        Some(mut ready) if ready.serves(&painter, &key) => {
            ready.move_to(rect.min);
            ready
        }
        before => {
            let made = Picture::new(&painter, tree, key, rect);
            // from one folder to the next the picture flies
            if let Some(before) = before.filter(|b| animations() && b.key.folder != key.folder && b.key.size == key.size) {
                view.flight = before.into_folder(key.folder, time).or_else(|| made.out_of(&before, time));
            }
            made
        }
    };
    if picture.draw(&painter, view.flight.as_ref(), time) {
        ui.ctx().request_repaint();
    } else {
        view.flight = None;
    }
    if picture.tiles.is_empty() {
        let text = if seen.map.running { "Reading …" } else { "Nothing in here" };
        painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), MUTED());
    }

    let file_of = |tile: &Tile| match tile.of {
        Of::File(at) => tree.big.get(at as usize).filter(|f| f.bytes == tile.bytes),
        _ => None,
    };
    let still = view.flight.is_none();
    if let Some(tile) = picture.tiles.iter().filter(|_| still && view.chosen.is_some()).find(|t| file_of(t).is_some_and(|f| view.is_chosen(f))) {
        treemap::frame(&painter, tile, true);
    }
    let under = zoom::pointer(ui).filter(|_| still && response.hovered()).and_then(|at| picture.at(at)).copied();
    if let Some(tile) = &under {
        treemap::frame(&painter, tile, false);
        if !matches!(tile.of, Of::Hidden) {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        // the second click of a double click would land in the folder that has just opened
        if response.clicked() && !response.double_clicked() {
            match (tile.of, file_of(tile)) {
                (Of::Folder(id) | Of::Files(id, _) | Of::More(id, _), _) => go = Some(id),
                (_, Some(file)) => {
                    view.choose(file);
                    view.jump = true;
                }
                _ => {}
            }
        }
        if response.secondary_clicked() {
            view.subject = match (tile.of, file_of(tile)) {
                (Of::Folder(id) | Of::Files(id, _) | Of::More(id, _), _) => Some(Subject::Folder(id)),
                (_, file) => file.cloned().map(Subject::File),
            };
        }
    }
    response.context_menu(|ui| go = menu(ui, view, seen).or(go));
    about_tile(ui, vec2(width, words_h), view.folder, under.as_ref(), under.as_ref().and_then(file_of), seen);
    view.picture = Some(picture);
    if let Some(id) = go.filter(|id| *id != view.folder) {
        view.go(id);
        ui.ctx().request_repaint();
    }
}

/// Name, size and use of what the pointer is on, else of the open folder.
fn about_tile(ui: &mut Ui, size: egui::Vec2, open: u32, tile: Option<&Tile>, file: Option<&BigFile>, seen: &Seen) {
    let tree = seen.tree;
    let folder_facts = |id: u32| {
        let folder = tree.get(id);
        let mut facts = vec![seen.size(folder.bytes), format!("{} files", group_thousands(folder.files as u64))];
        facts.extend(folder.mostly().map(|what| format!("mostly {}", what.label().to_lowercase().replace("ai ", "AI "))));
        if folder.fresh > 0 {
            facts.push(format!("{} new in 30 days", fmt_bytes(folder.fresh)));
        }
        facts.join(" · ")
    };
    let use_of = |path: String| diskmap::about(&path).map_or(path, str::to_owned);
    let (name, facts, text) = match (tile, file) {
        (None, _) => (tree.name(open).to_owned(), folder_facts(open), "Click a folder to open it, right click for more.".to_owned()),
        (Some(_), Some(file)) => {
            let facts = format!("{} · {} · changed {}", seen.size(file.bytes), file.what.label(), seen.date(file.changed));
            (file.name.to_string(), facts, use_of(tree.file_path(file)))
        }
        (Some(tile), None) => {
            let name = treemap::name_of(tree, tile.of);
            match tile.of {
                Of::Folder(id) => (name, folder_facts(id), use_of(tree.path(id))),
                Of::Files(id, _) => (name, seen.size(tile.bytes), format!("Directly in {}, each too small to be listed.", tree.path(id))),
                Of::More(id, _) => (name, seen.size(tile.bytes), format!("In {}: too small for tiles of their own. Open the folder to see them.", tree.path(id))),
                _ => {
                    let how = if seen.elevated { "" } else { here!(" Restart Pulse as administrator to see most of it.") };
                    (name, seen.size(tile.bytes), crate::words::here(format!("Folders of other users, restore points and what Windows keeps for itself.{how}")))
                }
            }
        }
    };
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let color = match (tile, file) {
        (_, Some(file)) => treemap::color_of(file.what),
        (Some(tile), _) => tile.what.map_or(MUTED(), treemap::color_of),
        _ => accent(),
    };
    let middle = rect.top() + 8.0;
    painter.circle_filled(pos2(rect.left() + 5.0, middle), 4.0, color);
    let left = rect.left() + 15.0;
    let (name, font) = fit_text(&painter, &name, 12.0, 10.0, rect.width() * 0.45, TEXT());
    let end = painter.text(pos2(left, middle), Align2::LEFT_CENTER, name, font, TEXT()).right() + 9.0;
    let (facts, font) = fit_text(&painter, &facts, 11.0, 9.5, rect.right() - end, MUTED());
    painter.text(pos2(end, middle), Align2::LEFT_CENTER, facts, font, MUTED());
    let rows = ((size.y - 18.0) / 14.0).floor().max(1.0) as usize;
    let mut job = LayoutJob::simple(text, FontId::proportional(10.5), MUTED(), rect.width() - 15.0);
    job.wrap.max_rows = rows;
    let galley = ui.fonts(|f| f.layout_job(job));
    painter.galley(pos2(left, rect.top() + 18.0), galley, MUTED());
}

/// Up, the way to the open folder, and its size. Returns the folder somebody wants to see.
fn way_row(ui: &mut Ui, folder: u32, tree: &Tree) -> Option<u32> {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let painter = ui.painter();
    let (up, mut rest) = bar.split_left_right_at_x(bar.left() + 26.0);
    let mut go = None;
    let inside = folder != 0;
    let response = ui.interact(up, ui.id().with("disk_up"), if inside { Sense::click() } else { Sense::hover() });
    let near = inside && response.hovered();
    painter.rect_filled(up, 7.0, if near { HOVER() } else { faint(5) });
    let ink = match (inside, near) {
        (false, _) => DIM().gamma_multiply(0.5),
        (true, false) => TEXT(),
        (true, true) => accent(),
    };
    let (tip, foot) = (up.center() - vec2(0.0, 5.0), up.center() + vec2(0.0, 5.0));
    painter.line_segment([tip, foot], stroke(1.6, ink));
    painter.add(Shape::line(vec![tip + vec2(-4.0, 4.0), tip, tip + vec2(4.0, 4.0)], stroke(1.6, ink)));
    if inside && named(response, "One folder up").on_hover_text("One folder up (Backspace)").on_hover_cursor(CursorIcon::PointingHand).clicked() {
        go = Some(tree.get(folder).parent);
    }
    rest.min.x += 6.0;
    let open = Rect::from_min_max(pos2(rest.right() - 24.0, rest.top()), rest.max);
    if sign(ui, open, "disk_open", Icon::Folder, here!("Show in Explorer")) {
        win::shell_open(&tree.path(folder));
    }
    rest.max.x -= 30.0;
    if bar.width() > 420.0 {
        let shown = tree.get(folder);
        let text = format!("{} · {} files", fmt_bytes(shown.bytes), group_thousands(shown.files as u64));
        rest.max.x = painter.text(rest.right_center(), Align2::RIGHT_CENTER, text, FontId::proportional(11.0), MUTED()).left() - 12.0;
    }
    crumbs(ui, rest, folder, tree).or(go)
}

/// The names from the drive to the open folder; the ones in the middle leave when there is no room.
fn crumbs(ui: &Ui, rect: Rect, folder: u32, tree: &Tree) -> Option<u32> {
    const PAD: f32 = 6.0;
    const SIGN: f32 = 12.0;
    let painter = ui.painter();
    let lay = |text: &str, font: FontId| painter.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    let usual = FontId::proportional(12.5);
    let wide = |galley: &Arc<Galley>| galley.size().x + 2.0 * PAD;
    let way = tree.way(folder);
    let names: Vec<Arc<Galley>> = way.iter().map(|id| lay(tree.name(*id), usual.clone())).collect();
    let widths: Vec<f32> = names.iter().map(wide).collect();
    let dots = lay("…", usual);
    let first = first_shown(&widths, SIGN, wide(&dots), rect.width());
    let mut parts = vec![(way[0], names[0].clone())];
    if first > 1 {
        parts.push((way[first - 1], dots));
    }
    parts.extend(way.iter().copied().zip(names).skip(first));

    let mut go = None;
    let mut x = rect.left();
    for (n, (id, mut galley)) in parts.into_iter().enumerate() {
        if n > 0 {
            let at = pos2(x + SIGN / 2.0, rect.center().y);
            painter.add(Shape::line(vec![at + vec2(-2.0, -3.5), at + vec2(1.5, 0.0), at + vec2(-2.0, 3.5)], stroke(1.2, DIM())));
            x += SIGN;
        }
        let last = id == folder;
        let room = rect.right() - x;
        if last && wide(&galley) > room {
            let (text, font) = fit_text(painter, tree.name(id), 12.5, 10.0, (room - 2.0 * PAD).max(20.0), TEXT());
            galley = lay(&text, font);
        }
        let place = Rect::from_min_size(pos2(x, rect.top()), vec2(wide(&galley), rect.height()));
        x = place.right();
        let mut ink = TEXT();
        if !last {
            let response = ui.interact(place, ui.id().with(("disk_way", n)), Sense::click());
            if response.hovered() {
                painter.rect_filled(place.shrink2(vec2(0.0, 2.0)), 6.0, HOVER());
            } else {
                ink = MUTED();
            }
            let response = named(response, tree.name(id)).on_hover_cursor(CursorIcon::PointingHand);
            if response.on_hover_text(tree.path(id)).clicked() {
                go = Some(id);
            }
        }
        painter.galley(pos2(place.left() + PAD, place.center().y - galley.size().y / 2.0), galley, ink);
    }
    go
}

/// Which part of a way follows the drive: as many of the last ones as there is room for.
fn first_shown(widths: &[f32], sign: f32, dots: f32, room: f32) -> usize {
    let last = widths.len().saturating_sub(1).max(1);
    let fits = |first: usize| {
        let skipped = if first > 1 { sign + dots } else { 0.0 };
        widths[0] + skipped + widths[first..].iter().map(|w| sign + w).sum::<f32>() <= room
    };
    (1..last).find(|first| fits(*first)).unwrap_or(last)
}

/// A picture to click.
fn sign(ui: &Ui, place: Rect, key: impl Hash, icon: Icon, tip: &str) -> bool {
    let place = Rect::from_center_size(place.center(), vec2(20.0, 20.0));
    let response = ui.interact(place, ui.id().with(key), Sense::click());
    let near = response.hovered();
    if near {
        ui.painter().rect_filled(place, 5.0, HOVER());
    }
    icons::draw(ui.painter(), place.shrink(4.0), icon, if near { accent() } else { DIM() });
    named(response, tip).on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// What can be done with the thing under a right click; returns a folder to open.
fn menu(ui: &mut Ui, view: &mut View, seen: &Seen) -> Option<u32> {
    let tree = seen.tree;
    let subject = view.subject.clone()?;
    let (path, folder) = match &subject {
        Subject::Folder(id) => (tree.path(*id), *id),
        Subject::File(file) => (tree.file_path(file), file.folder),
    };
    ui.set_width(196.0);
    ui.spacing_mut().item_spacing.y = 1.0;
    let mut go = None;
    let mut done = false;
    if menu_row(ui, Icon::Grid, accent(), folder != view.folder, if matches!(subject, Subject::Folder(_)) { "Open here" } else { "Open its folder here" }) {
        (go, done) = (Some(folder), true);
    }
    if menu_row(ui, Icon::Folder, accent(), true, here!("Show in Explorer")) {
        match &subject {
            Subject::Folder(_) => win::shell_open(&path),
            Subject::File(_) => win::show_in_folder(Path::new(&path)),
        }
        done = true;
    }
    if menu_row(ui, Icon::Doc, accent(), true, "Copy the path") {
        ui.ctx().copy_text(path.clone());
        done = true;
    }
    if let Subject::File(file) = subject {
        menu_line(ui);
        if menu_row(ui, Icon::Trash, RED, diskmap::may_move(&path) && !view.moving, here!("Move to the Recycle Bin…")) {
            view.ask = Some(file);
            done = true;
        }
    }
    if done {
        ui.close_menu();
    }
    go
}

// ---- the biggest files ----------------------------------------------------------------------

const COLUMNS: [Column; 5] = [
    numbers("Size", 74.0, 0, "Room the file takes on the drive"),
    words("File", 0.0, 0, ""),
    words("Folder", 190.0, 3, ""),
    numbers("Changed", 84.0, 2, "When something was last written into it"),
    words("", 46.0, 1, ""),
];

fn files_card(ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen) {
    let tree = seen.tree;
    let time = ui.input(|i| i.time);
    chips(ui, view, seen);
    if let Some((done, text, _)) = view.said.as_ref().filter(|(.., at)| time - at < SAID_S) {
        let (icon, color) = if *done { (Icon::Check, GREEN) } else { (Icon::Warn, AMBER) };
        notice(ui, icon, color, text);
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    if view.list.files.is_empty() {
        let height = height(ui, cx, 150.0);
        let (text, icon) = if seen.map.running { ("Reading the drive", Icon::Clock) } else { ("No big file here", Icon::Doc) };
        ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
            nothing_to_show(ui, icon, text, &format!("None of the {} biggest files of the drive is in this choice.", group_thousands(tree.big.len() as u64)));
        });
        return;
    }
    let files = &view.list.files;
    let all = fills(cx);
    let total = if all { files.len() } else { files.len().min(LINES) };
    let height = height(ui, cx, Table::natural(total, LINES, false));
    let most = files.iter().map(|f| f.bytes).max().unwrap_or(1).max(1) as f32;
    let jump = files.iter().position(|f| view.is_chosen(f)).filter(|at| view.jump && *at < total);
    let mut opened = None;
    let mut wanted = None;
    let table = Table { clicks: Clicks::Choose, sort: Some(view.sort), rest: 130.0, least: 480.0, jump, ..Table::new("disk_files", &COLUMNS, height) };
    let answer = table.show(ui, total, &mut |line, pen| {
        let file = &files[line];
        pen.about((file.folder, &file.name), view.is_chosen(file));
        pen.tip(|| {
            let path = tree.file_path(file);
            let more = diskmap::about(&path).map(|text| format!("\n{text}")).unwrap_or_default();
            format!("{path}\n{} · came {} · changed {}{more}", file.what.label(), seen.date(file.created), seen.date(file.changed))
        });
        pen.share(&fmt_bytes(file.bytes), file.bytes as f32 / most, treemap::color_of(file.what));
        pen.name(&file.name, "");
        if let Some(cell) = pen.cell() {
            let painter = pen.ui.painter();
            let (text, font) = fit_path(painter, &tree.path(file.folder), 11.0, 9.5, cell.width() - 14.0, MUTED());
            painter.text(cell.left_center() + vec2(7.0, 0.0), Align2::LEFT_CENTER, text, font, MUTED());
        }
        pen.text(&seen.date(file.changed));
        if let Some(cell) = pen.cell() {
            let (left, right) = cell.split_left_right_at_fraction(0.5);
            if sign(pen.ui, left, ("disk_show", file.folder, &file.name), Icon::Folder, here!("Show in Explorer")) {
                opened = Some(line);
            }
            let path = tree.file_path(file);
            if !diskmap::may_move(&path) {
                icons::draw(pen.ui.painter(), Rect::from_center_size(right.center(), vec2(12.0, 12.0)), Icon::Shield, DIM().gamma_multiply(0.5));
            } else if sign(pen.ui, right, ("disk_drop", file.folder, &file.name), Icon::Trash, here!("Move to the Recycle Bin …")) {
                wanted = Some(line);
            }
        }
    });
    view.jump = false;
    if let Some(line) = opened {
        win::show_in_folder(Path::new(&tree.file_path(&files[line])));
    }
    let wanted = wanted.filter(|_| !view.moving).map(|line| files[line].clone());
    let clicked = answer.clicked.map(|line| files[line].clone());
    let subject = answer.rows.iter().find(|(_, r)| r.secondary_clicked()).map(|(line, _)| Subject::File(files[*line].clone()));
    let hidden_lines = files.len() - total;
    if let Some(file) = &clicked {
        view.show_file(tree, file);
    }
    view.ask = wanted.or(view.ask.take());
    view.subject = subject.or(view.subject.take());
    view.sort.click(answer.heading.filter(|column| *column < 4));
    let mut go = None;
    for (_, response) in &answer.rows {
        response.context_menu(|ui| go = menu(ui, view, seen).or(go));
    }
    if let Some(id) = go {
        view.go(id);
    }
    if hidden_lines > 0 {
        small(ui, &format!("{} more: double click the card to see all of them.", group_thousands(hidden_lines as u64)));
    }
}

/// What the list is limited to; a click takes a limit away.
fn chips(ui: &mut Ui, view: &mut View, seen: &Seen) {
    let days = view.came.map(|(from, to)| match (from, to) {
        (0, 0) => "new today".to_owned(),
        (from, to) if from == to => format!("came on {}", when::day(seen.day_before(from), seen.utc_offset)),
        _ => "new in 30 days".to_owned(),
    });
    let place = (view.scope != 0).then(|| format!("in {}", seen.tree.name(view.scope)));
    if days.is_none() && place.is_none() && view.kind.is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        let mut chip = |text: String| pill_button(ui, Some(Icon::Close), &text, false, accent()).on_hover_text("Take this limit away").clicked();
        if place.is_some_and(&mut chip) {
            view.scope = 0;
        }
        if view.kind.is_some_and(|kind| chip(kind.label().to_owned())) {
            view.kind = None;
        }
        if days.is_some_and(&mut chip) {
            view.came = None;
        }
    });
}

/// Asks before a file goes to the Recycle Bin.
fn question(ctx: &Context, view: &mut View, seen: &Seen) {
    let Some(file) = view.ask.clone() else { return };
    let path = seen.tree.file_path(&file);
    let mut answer = None;
    let modal = egui::Modal::new(Id::new("disk_ask")).frame(popup_frame()).show(ctx, |ui| {
        ui.set_width((ctx.screen_rect().width() - 80.0).clamp(240.0, 420.0));
        ui.label(RichText::new(format!("Get rid of {}?", file.name)).size(15.0).strong().color(TEXT()));
        small(ui, &format!("{} in {}", fmt_bytes(file.bytes), seen.tree.path(file.folder)));
        if let Some(text) = diskmap::about(&path) {
            small(ui, text);
        }
        ui.add_space(6.0);
        let text = "The room comes back when the bin is emptied. Until then it can be put back.";
        if choice_row(ui, Icon::Trash, here!("Move to the Recycle Bin"), text, AMBER).clicked() {
            answer = Some(true);
        }
        if choice_row(ui, Icon::Check, "Leave it where it is", "Nothing changes.", accent()).clicked() {
            answer = Some(false);
        }
    });
    if answer == Some(true) {
        view.remove(ctx, file, path);
    }
    if answer.is_some() || modal.should_close() {
        view.ask = None;
    }
}

// ---- kinds and days -------------------------------------------------------------------------

fn kinds_card(ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen) {
    let mut kinds: Vec<(What, Sum)> = What::ALL.into_iter().map(|what| (what, seen.tree.kinds[what as usize])).filter(|(_, sum)| sum.0 > 0).collect();
    kinds.sort_by_key(|(_, sum)| Reverse(sum.0));
    let most = kinds.first().map_or(1, |(_, sum)| sum.0) as f32;
    let explained = zoom::in_sheet() && ui.available_width() > 520.0;
    let all = height(ui, cx, kinds.len() as f32 * 22.0);
    let line_h = (all / kinds.len().max(1) as f32).floor().clamp(17.0, if explained { 44.0 } else { 26.0 });
    zoom::scroll(ui, "disk_kinds", all, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (what, (bytes, files)) in &kinds {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), line_h), Sense::click());
            let painter = ui.painter();
            let (chosen, other) = (view.kind == Some(*what), view.kind.is_some_and(|kind| kind != *what));
            let color = treemap::color_of(*what);
            if chosen || response.hovered() {
                painter.rect_filled(rect.shrink2(vec2(0.0, 0.5)), 6.0, if chosen { color.gamma_multiply(0.18) } else { HOVER() });
            }
            let ink = if other { DIM() } else { TEXT() };
            let color = if other { color.gamma_multiply(0.35) } else { color };
            let y = if explained && line_h > 34.0 { rect.top() + 14.0 } else { rect.center().y };
            painter.circle_filled(pos2(rect.left() + 9.0, y), 4.0, color);
            let size = painter.text(pos2(rect.right() - 6.0, y), Align2::RIGHT_CENTER, fmt_bytes(*bytes), FontId::monospace(11.0), ink).left().min(rect.right() - 68.0);
            let (from, to) = (rect.left() + 19.0, size - 8.0);
            let bar_w = ((to - from) * 0.34).clamp(0.0, 260.0);
            let (name, font) = fit_text(painter, what.label(), 11.5, 9.5, to - from - bar_w - 8.0, ink);
            painter.text(pos2(from, y), Align2::LEFT_CENTER, name, font, ink);
            let track = Rect::from_center_size(pos2(to - bar_w / 2.0, y), vec2(bar_w, 6.0));
            painter.rect_filled(track, 3.0, TRACK());
            painter.rect_filled(track.with_max_x(track.left() + (bar_w * *bytes as f32 / most).max(2.0)), 3.0, color);
            if y < rect.center().y {
                let (text, font) = fit_text(painter, what.hint(), 10.5, 9.5, to - from, MUTED());
                painter.text(pos2(from, y + 16.0), Align2::LEFT_CENTER, text, font, MUTED());
            }
            zoom::pass(&response);
            let tip = format!("{}\n{} files. Click to see only these.", what.hint(), group_thousands(*files as u64));
            if named(response, what.label()).on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                view.kind = if chosen { None } else { Some(*what) };
            }
        }
    });
}

/// What came on each of the last days, the oldest on the left.
fn days_card(ui: &mut Ui, cx: &TabCtx, view: &mut View, seen: &Seen) {
    let height = height(ui, cx, 96.0).max(40.0);
    let buttons = if ui.available_width() > 600.0 { 196.0 } else { 0.0 };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let width = ui.available_width() - if buttons > 0.0 { buttons + 14.0 } else { 0.0 };
        bars(ui, vec2(width, height), view, seen);
        if buttons == 0.0 {
            return;
        }
        ui.allocate_ui_with_layout(vec2(buttons, height), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_space(((height - 60.0) / 2.0).max(0.0));
            let place = fresh_in(view, seen);
            if place != 0 {
                let (name, _) = fit_text(ui.painter(), seen.tree.name(place), 11.5, 11.5, buttons - 90.0, TEXT());
                let button = ghost_button(ui, Some(Icon::Folder), &format!("Most in {name}"), TEAL);
                let bytes = seen.tree.get(place).fresh;
                if button.on_hover_text(format!("{} of it came to {}", fmt_bytes(bytes), seen.tree.path(place))).clicked() {
                    view.go(place);
                }
            }
            let listed = view.came == Some((0, DAYS as i64 - 1));
            if ghost_button(ui, Some(Icon::List), if listed { "List all big files" } else { "List the big ones" }, accent()).clicked() {
                view.came = (!listed).then_some((0, DAYS as i64 - 1));
            }
        });
    });
}

fn bars(ui: &mut Ui, size: egui::Vec2, view: &mut View, seen: &Seen) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    let days = &seen.tree.days;
    let most = days.iter().map(|day| day.0).max().unwrap_or(0).max(1);
    let plot = Rect::from_min_max(rect.min + vec2(0.0, 13.0), rect.max - vec2(0.0, 14.0));
    let step = plot.width() / DAYS as f32;
    let left_of = |age: usize| plot.right() - (age + 1) as f32 * step;
    let under = zoom::pointer(ui).filter(|_| response.hovered()).map(|at| (((plot.right() - at.x) / step).max(0.0) as usize).min(DAYS - 1));
    painter.hline(plot.x_range(), plot.bottom() + 0.5, stroke(1.0, CARD_BORDER()));
    for (age, (bytes, _)) in days.iter().enumerate() {
        let column = Rect::from_min_max(pos2(left_of(age), plot.top()), pos2(left_of(age) + step, plot.bottom()));
        let bar = Rect::from_center_size(column.center(), vec2((step - 3.0).clamp(2.0, 26.0), column.height()));
        let filled = if *bytes == 0 { 0.0 } else { (plot.height() * (*bytes as f64 / most as f64) as f32).max(2.0) };
        let listed = view.came.is_none_or(|(from, to)| (from..=to).contains(&(age as i64)));
        let color = if age == 0 { accent() } else { TEAL };
        if under == Some(age) {
            painter.rect_filled(column.expand2(vec2(0.0, 1.0)), 4.0, HOVER());
        }
        painter.rect_filled(bar.with_min_y(plot.bottom() - filled), 2.0, if listed { color } else { color.gamma_multiply(0.3) });
        if age % 7 == 0 {
            let text = if age == 0 { "today".to_owned() } else { when::day(seen.day_before(age as i64), seen.utc_offset) };
            let (at, align) = if age == 0 { (rect.right_bottom(), Align2::RIGHT_BOTTOM) } else { (pos2(column.center().x, rect.bottom()), Align2::CENTER_BOTTOM) };
            painter.text(at, align, text, FontId::proportional(9.5), DIM());
        }
        if *bytes == most {
            let text = fmt_bytes(*bytes);
            let half = 30.0f32.min(plot.width() / 2.0);
            let x = column.center().x.clamp(plot.left() + half, plot.right() - half);
            painter.text(pos2(x, plot.bottom() - filled - 1.0), Align2::CENTER_BOTTOM, text, FontId::proportional(9.5), MUTED());
        }
    }
    zoom::pass(&response);
    if let Some(age) = under {
        let (bytes, files) = days[age];
        let day = seen.day_before(age as i64);
        let text = format!("{} {}\n{} in {} files\nClick to list the big ones.", when::weekday(day, seen.utc_offset), when::day(day, seen.utc_offset), fmt_bytes(bytes), group_thousands(files as u64));
        let clicked = response.on_hover_text_at_pointer(text).on_hover_cursor(CursorIcon::PointingHand).clicked();
        if clicked {
            let only = Some((age as i64, age as i64));
            view.came = if view.came == only { None } else { only };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_of_a_way_leaves_first() {
        let widths = [20.0, 50.0, 50.0, 50.0];
        assert_eq!(first_shown(&widths, 10.0, 15.0, 400.0), 1);
        // drive, dots and the last two take 165 points
        assert_eq!(first_shown(&widths, 10.0, 15.0, 170.0), 2);
        assert_eq!(first_shown(&widths, 10.0, 15.0, 120.0), 3);
        assert_eq!(first_shown(&widths, 10.0, 15.0, 10.0), 3);
        assert_eq!(first_shown(&[20.0], 10.0, 15.0, 5.0), 1);
        assert_eq!(first_shown(&[20.0, 500.0], 10.0, 15.0, 100.0), 1);
    }

    fn seen(map: &Map) -> Seen<'_> {
        Seen { map, tree: &map.tree, version: 1, drive: "C:".to_owned(), hidden: 0, day: 100, today: 101, utc_offset: 0, elevated: false }
    }

    #[test]
    fn the_list_follows_the_choice() {
        let map = diskmap::tests::small_map();
        let seen = seen(&map);
        let all = biggest(&seen, 0, None, None, Sort::by(0));
        assert_eq!(all.len(), map.tree.big.len());
        assert!(all.windows(2).all(|pair| pair[0].bytes >= pair[1].bytes));
        let first = &all[0];
        let same_kind = biggest(&seen, 0, Some(first.what), None, Sort::by(0));
        assert!(!same_kind.is_empty() && same_kind.iter().all(|f| f.what == first.what));
        let inside = biggest(&seen, first.folder, None, None, Sort::by(0));
        assert!(!inside.is_empty() && inside.iter().all(|f| map.tree.lies_in(f.folder, first.folder)));
        let backwards = biggest(&seen, 0, None, None, Sort { column: 0, reversed: true });
        assert_eq!(backwards.last().map(|f| f.bytes), Some(first.bytes));
    }

    #[test]
    fn dates_in_few_words() {
        let map = diskmap::tests::small_map();
        let seen = seen(&map);
        assert_eq!(seen.date(101 * 86_400 + 60), "today");
        assert_eq!(seen.date(100 * 86_400 + 60), "yesterday");
        assert_eq!(seen.date(95 * 86_400), "6 Apr");
    }
}
