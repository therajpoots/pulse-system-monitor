//! Editable tile board. The board window and the full-screen dashboard are
//! both a grid of tiles the user can add, remove, drag and resize in edit
//! mode: tiles snap to cells, overlapping tiles are pushed down and the
//! layout floats up again (auto-arrange), so it re-flows when the window is
//! reshaped into a bar, a square, a portrait or a landscape.

use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Layout, Order, Pos2, Rect, RichText, Sense, Ui, UiBuilder, Vec2};

use crate::dashboard::{self, panel};
use crate::diagnostics::Finding;
use crate::tabs::{self, TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;

pub const GAP: f32 = 10.0;
const TOOLBAR_H: f32 = 30.0;
const MAX_ROWS: usize = 40;
/// How narrow and how wide the cells may get, as a part of the chosen size, to fill the window.
const NARROWEST: f32 = 0.74;
const LOWEST: f32 = 0.8;
const WIDEST: f32 = 1.45;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoardKind {
    Widget,
    Dashboard,
    /// The bar: chips by default, compact chrome, any shape.
    Bar,
}

impl BoardKind {
    pub fn layout_text(self, st: &crate::settings::UserSettings) -> String {
        match self {
            BoardKind::Widget => st.board_widget.clone(),
            BoardKind::Dashboard => st.board_dash.clone(),
            BoardKind::Bar => st.board_bar.clone(),
        }
    }
    pub fn store(self, st: &mut crate::settings::UserSettings, text: String) {
        match self {
            BoardKind::Widget => st.board_widget = text,
            BoardKind::Dashboard => st.board_dash = text,
            BoardKind::Bar => st.board_bar = text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub kind: String,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// A tile being dragged: which board, which index and where it was grabbed.
#[derive(Clone, Copy, Debug)]
pub struct BoardDrag {
    pub kind: BoardKind,
    pub index: usize,
    pub grab: Vec2,
}

/// key · label · default size on the board window (80 pt cells) · default size on the dashboard (12 × 12 grid)
pub const KINDS: &[(&str, &str, (usize, usize), (usize, usize))] = &[
    ("chip/cpu", "Chip · CPU", (2, 1), (1, 1)),
    ("chip/memory", "Chip · Memory", (2, 1), (1, 1)),
    ("chip/gpu0", "Chip · GPU 1", (2, 1), (1, 1)),
    ("chip/gpu1", "Chip · GPU 2", (2, 1), (1, 1)),
    ("chip/fps", "Chip · FPS", (2, 1), (1, 1)),
    ("chip/power", "Chip · Power", (2, 1), (1, 1)),
    ("chip/disk", "Chip · Disk", (2, 1), (1, 1)),
    ("chip/network", "Chip · Network", (2, 1), (1, 1)),
    ("gpu", "GPU panel (rings · clocks · throttle)", (6, 4), (4, 4)),
    ("gpu2", "Second GPU (compact)", (6, 2), (4, 2)),
    ("cpu", "CPU panel (rings · cores · stats)", (6, 4), (4, 4)),
    ("cores", "CPU cores", (4, 2), (4, 1)),
    ("memory", "Memory panel", (6, 3), (4, 3)),
    ("storage", "Storage · network", (6, 3), (4, 3)),
    ("network", "Network: speed · ping · jitter · loss · top apps", (6, 3), (4, 3)),
    ("world", "World map of the internet traffic", (6, 4), (4, 3)),
    ("drives", "Drive health", (4, 2), (4, 2)),
    ("fps", "FPS panel", (4, 3), (4, 2)),
    ("heavy", "Heavy loads (CPU / GPU / RAM)", (4, 4), (4, 4)),
    ("diag", "Diagnosis", (4, 3), (4, 2)),
    ("history", "History charts", (6, 3), (4, 3)),
    ("thermal", "Thermal · power", (4, 3), (4, 2)),
    ("flow", "Energy · activity flow", (6, 3), (4, 3)),
    ("components", "Component cards (animated)", (12, 2), (12, 1)),
    ("battery", "Battery (EV bar)", (4, 1), (4, 1)),
    ("clock", "Clock · date", (2, 1), (2, 1)),
    ("system", "System · uptime", (4, 1), (2, 1)),
];

pub fn label(kind: &str) -> &'static str {
    KINDS.iter().find(|k| k.0 == kind).map(|k| k.1).unwrap_or("Unknown tile")
}

pub fn default_size(kind: &str, board: BoardKind) -> (usize, usize) {
    KINDS
        .iter()
        .find(|k| k.0 == kind)
        .map(|k| match board {
            BoardKind::Widget | BoardKind::Bar => k.2,
            BoardKind::Dashboard => k.3,
        })
        .unwrap_or((2, 1))
}

// ---- persistence ------------------------------------------------------------

pub fn parse(text: &str) -> Vec<Tile> {
    text.split(',')
        .filter_map(|item| {
            let mut parts = item.trim().split(':');
            let kind = parts.next()?.trim();
            if kind.is_empty() {
                return None;
            }
            let mut num = || parts.next().and_then(|v| v.trim().parse::<usize>().ok());
            let x = num()?;
            let y = num()?;
            let w = num()?.max(1);
            let h = num()?.max(1);
            Some(Tile { kind: kind.to_owned(), x, y, w, h })
        })
        .collect()
}

pub fn serialize(tiles: &[Tile]) -> String {
    tiles.iter().map(|t| format!("{}:{}:{}:{}:{}", t.kind, t.x, t.y, t.w, t.h)).collect::<Vec<_>>().join(",")
}

const BAR_CHIPS: [&str; 8] = ["chip/cpu", "chip/memory", "chip/gpu0", "chip/gpu1", "chip/fps", "chip/power", "chip/disk", "chip/network"];

fn tile(kind: &str, x: usize, y: usize, w: usize, h: usize) -> Tile {
    Tile { kind: kind.to_owned(), x, y, w, h }
}

/// Overview chips for this machine: the second-GPU chip only exists when there are
/// two adapters (iGPU + dGPU laptops, multi-GPU workstations).
fn chips_for(gpus: usize) -> Vec<&'static str> {
    BAR_CHIPS.iter().copied().filter(|k| crate::settings::measured(k) && (*k != "chip/gpu1" || gpus >= 2)).collect()
}

/// The dashboard of a screen that is lower than this has fewer and higher rows.
const LOW_SCREEN: f32 = 660.0;

/// The name of the layout somebody has who never made one, in a place of this height.
fn standard(kind: BoardKind, height: f32) -> &'static str {
    if kind == BoardKind::Dashboard && height < LOW_SCREEN { "low" } else { "full" }
}

/// Built-in layouts. `preset`: "full" (default), "compact" (portrait), "bar" (one row of chips),
/// "low" (the dashboard of a small screen).
/// `gpus` is the number of adapters found; layouts never reserve room for GPUs that do not exist.
pub fn default_layout(board: BoardKind, preset: &str, gpus: usize) -> Vec<Tile> {
    let chips = chips_for(gpus);
    // widget rows are 12 cells wide: six 2-cell chips; a single-GPU machine gets the network chip instead of GPU 2
    let widget_chips: [&str; 6] = if gpus >= 2 {
        ["chip/cpu", "chip/memory", "chip/gpu0", "chip/gpu1", "chip/power", "chip/disk"]
    } else {
        ["chip/cpu", "chip/memory", "chip/gpu0", "chip/network", "chip/power", "chip/disk"]
    };
    match (board, preset) {
        (BoardKind::Dashboard, _) => {
            // one-cell chips, then the clock and the system card share the rest of the 12-cell row
            let mut tiles: Vec<Tile> = chips.iter().enumerate().map(|(i, c)| tile(c, i, 0, 1, 1)).collect();
            let n = chips.len();
            tiles.push(tile("clock", n, 0, 2, 1));
            tiles.push(tile("system", n + 2, 0, 12usize.saturating_sub(n + 2).max(2), 1));
            let measured = if crate::settings::measured("fps") { "fps" } else { "drives" };
            if preset == "low" {
                tiles.extend([
                    tile("gpu", 0, 1, 4, 4),
                    tile(measured, 0, 5, 4, 2),
                    tile("heavy", 0, 7, 4, 3),
                    tile("cpu", 4, 1, 4, 3),
                    tile("memory", 4, 4, 4, 2),
                    tile("storage", 4, 6, 4, 2),
                    tile("network", 4, 8, 4, 2),
                    tile("flow", 8, 1, 4, 3),
                    tile("diag", 8, 4, 4, 2),
                    tile("history", 8, 6, 4, 4),
                ]);
                return tiles;
            }
            tiles.extend([
                tile("components", 0, 1, 12, 1),
                tile("gpu", 0, 2, 4, 4),
                tile(measured, 0, 6, 4, 2),
                tile("heavy", 0, 8, 4, 4),
                tile("cpu", 4, 2, 4, 3),
                tile("memory", 4, 5, 4, 2),
                tile("storage", 4, 7, 4, 2),
                tile("network", 4, 9, 4, 3),
                tile("flow", 8, 2, 4, 3),
                tile("diag", 8, 5, 4, 2),
                tile("history", 8, 7, 4, 3),
                tile("thermal", 8, 10, 4, 2),
            ]);
            tiles
        }
        (BoardKind::Bar, "two") => chips.iter().enumerate().map(|(i, c)| tile(c, (i % 4) * 2, i / 4, 2, 1)).collect(),
        (BoardKind::Bar, "column") => chips.iter().enumerate().map(|(i, c)| tile(c, 0, i, 2, 1)).collect(),
        (BoardKind::Bar, "square") => chips.iter().enumerate().map(|(i, c)| tile(c, (i % 2) * 2, i / 2, 2, 1)).collect(),
        (BoardKind::Bar, _) => chips.iter().enumerate().map(|(i, c)| tile(c, i * 2, 0, 2, 1)).collect(),
        (BoardKind::Widget, "bar") => widget_chips.iter().enumerate().map(|(i, c)| tile(c, i * 2, 0, 2, 1)).collect(),
        (BoardKind::Widget, "compact") => vec![
            tile("chip/cpu", 0, 0, 2, 1),
            tile("chip/memory", 2, 0, 2, 1),
            tile("chip/gpu0", 4, 0, 2, 1),
            tile("gpu", 0, 1, 6, 4),
            tile("cpu", 0, 5, 6, 4),
            tile("memory", 0, 9, 6, 3),
            tile("diag", 0, 12, 6, 3),
            tile("battery", 0, 15, 6, 1),
        ],
        (BoardKind::Widget, _) => {
            let mut tiles: Vec<Tile> = widget_chips.iter().enumerate().map(|(i, c)| tile(c, i * 2, 0, 2, 1)).collect();
            tiles.extend([
                tile("gpu", 0, 1, 6, 4),
                tile("cpu", 6, 1, 6, 4),
                tile("memory", 0, 5, 6, 3),
                tile("network", 6, 5, 6, 3),
                tile("battery", 0, 8, 4, 1),
                tile("clock", 4, 8, 2, 1),
                tile("diag", 6, 8, 6, 2),
            ]);
            tiles
        }
    }
}

/// Window size that fits a built-in layout: its tile extent in cells plus the window chrome.
pub fn preset_window_size(board: BoardKind, preset: &str, cell: f32, gpus: usize) -> Vec2 {
    let tiles = default_layout(board, preset, gpus);
    let cols = tiles.iter().map(|t| t.x + t.w).max().unwrap_or(1) as f32;
    let rows = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(1) as f32;
    let chrome = match board {
        BoardKind::Bar => vec2(20.0, 20.0 + 16.0),
        _ => vec2(20.0, 40.0 + 22.0 + 16.0),
    };
    vec2(cols * cell - GAP, rows * cell - GAP) + chrome
}

// ---- arrangement ------------------------------------------------------------

fn overlaps(a: &Tile, b: &Tile) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// Display arrangement for `cols` columns: tiles that do not fit the width wrap
/// into the first free slot (like text), overlapping tiles are pushed down in
/// reading order and everything floats up as far as it goes. `pinned` keeps
/// that tile exactly where it is — the one being dragged — so the others flow
/// around it. The saved layout itself is never changed by this.
pub fn arrange(tiles: &mut [Tile], cols: usize, pinned: Option<usize>) {
    let cols = cols.max(1);
    let mut overflow: Vec<usize> = Vec::new();
    for (i, t) in tiles.iter_mut().enumerate() {
        t.w = t.w.clamp(1, cols);
        t.h = t.h.clamp(1, MAX_ROWS);
        t.y = t.y.min(MAX_ROWS * 4);
        if t.x + t.w > cols {
            if Some(i) == pinned {
                t.x = cols - t.w;
            } else {
                overflow.push(i);
            }
        }
    }
    let mut order: Vec<usize> = (0..tiles.len()).filter(|i| !overflow.contains(i)).collect();
    order.sort_by_key(|&i| if Some(i) == pinned { (0, 0, 0) } else { (1, tiles[i].y, tiles[i].x) });
    let mut placed: Vec<usize> = Vec::with_capacity(tiles.len());
    for &i in &order {
        if Some(i) != pinned {
            while placed.iter().any(|&j| overlaps(&tiles[i], &tiles[j])) {
                tiles[i].y += 1;
            }
        }
        placed.push(i);
    }
    // wrapped tiles: first free slot in reading order
    overflow.sort_by_key(|&i| (tiles[i].y, tiles[i].x));
    for i in overflow {
        'scan: for y in 0..MAX_ROWS * 4 {
            for x in 0..=cols - tiles[i].w {
                tiles[i].x = x;
                tiles[i].y = y;
                if !placed.iter().any(|&j| overlaps(&tiles[i], &tiles[j])) {
                    break 'scan;
                }
            }
        }
        placed.push(i);
    }
    let mut order: Vec<usize> = (0..tiles.len()).collect();
    order.sort_by_key(|&i| (tiles[i].y, tiles[i].x));
    for &i in &order {
        if Some(i) == pinned {
            continue;
        }
        while tiles[i].y > 0 {
            tiles[i].y -= 1;
            if (0..tiles.len()).any(|j| j != i && overlaps(&tiles[i], &tiles[j])) {
                tiles[i].y += 1;
                break;
            }
        }
    }
    // no empty band on the left: the layout starts at the first column
    if pinned.is_none() {
        if let Some(min_x) = tiles.iter().map(|t| t.x).min() {
            if min_x > 0 {
                for t in tiles.iter_mut() {
                    t.x -= min_x;
                }
            }
        }
    }
}

/// Columns of a board of this width, for a layout made for `designed` of them. Its tiles keep their
/// places while cells a little narrower do; only then they wrap. Somebody who arranges the tiles
/// also sees the columns that are still free.
fn columns(width: f32, cell: f32, designed: usize, editing: bool) -> usize {
    let room = width + GAP;
    let natural = (room / cell).floor().max(1.0) as usize;
    if natural >= designed {
        return if editing { natural } else { designed };
    }
    if room / designed as f32 >= cell * NARROWEST {
        designed
    } else {
        natural
    }
}

/// Fills what stays empty between the tiles: they get wider first, then taller.
fn grow(tiles: &mut [Tile]) {
    let cols = tiles.iter().map(|t| t.x + t.w).max().unwrap_or(0);
    let rows = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(0);
    let mut order: Vec<usize> = (0..tiles.len()).collect();
    order.sort_by_key(|&i| (tiles[i].y, tiles[i].x));
    let mut stretch = |by: fn(&mut Tile)| {
        for &i in &order {
            loop {
                let mut larger = tiles[i].clone();
                by(&mut larger);
                let inside = larger != tiles[i] && larger.x + larger.w <= cols && larger.y + larger.h <= rows;
                if !inside || tiles.iter().enumerate().any(|(j, other)| j != i && overlaps(&larger, other)) {
                    break;
                }
                tiles[i] = larger;
            }
        }
    };
    stretch(|t| t.w += 1);
    stretch(|t| {
        if t.x > 0 {
            t.x -= 1;
            t.w += 1;
        }
    });
    stretch(|t| t.h += 1);
}

/// How many columns the tiles take.
fn width_of(tiles: &[Tile]) -> usize {
    tiles.iter().map(|t| t.x + t.w).max().unwrap_or(1).max(1)
}

/// Arranges the tiles so that they fill a place of this size: the columns, and the width and height of a
/// cell with the gap behind it.
fn fill(tiles: &mut [Tile], place: Vec2, cell: f32) -> (usize, Vec2) {
    let designed = width_of(tiles);
    arrange(tiles, columns(place.x, cell, designed, false), None);
    grow(tiles);
    let cols = width_of(tiles);
    let rows = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(1).max(1);
    let room = place + vec2(GAP, GAP);
    let high = room.y / rows as f32;
    // a board that is far too tall scrolls
    (cols, vec2((room.x / cols as f32).min(cell * WIDEST), if high < cell * LOWEST { cell } else { high.min(cell * WIDEST) }))
}

#[derive(Clone, Copy)]
struct Grid {
    cols: usize,
    cell: Vec2,
    origin: Pos2,
}

impl Grid {
    fn pitch(&self) -> Vec2 {
        self.cell + vec2(GAP, GAP)
    }
    fn rect(&self, t: &Tile) -> Rect {
        let p = self.pitch();
        Rect::from_min_size(
            self.origin + vec2(t.x as f32 * p.x, t.y as f32 * p.y),
            vec2(t.w as f32 * p.x - GAP, t.h as f32 * p.y - GAP),
        )
    }
    /// Cell under a point (top-left corner of a dragged tile).
    fn cell_at(&self, pos: Pos2) -> (usize, usize) {
        let p = self.pitch();
        let x = ((pos.x - self.origin.x + p.x * 0.5) / p.x).floor().max(0.0) as usize;
        let y = ((pos.y - self.origin.y + p.y * 0.5) / p.y).floor().max(0.0) as usize;
        (x.min(self.cols - 1), y.min(MAX_ROWS * 4))
    }
}

// ---- the board ------------------------------------------------------------

/// Size of the area the arranged tiles occupy, in points (without the toolbar).
#[derive(Clone, Copy, Debug, Default)]
pub struct Extent {
    pub width: f32,
    pub height: f32,
}

impl Extent {
    /// The size of the window that shows all of it. What stands around the tiles is measured, not
    /// guessed: a few points too little, and the window would get smaller and smaller.
    pub fn window(&self, window: Vec2, board: Vec2) -> Vec2 {
        window - board + vec2(self.width, self.height)
    }
}

/// Resizes a window to its tiles: once it has been left alone for half a second, and never back to a
/// size it has just come from.
#[derive(Default)]
pub struct Fit {
    size: Vec2,
    since: Option<Instant>,
    asked: Option<Vec2>,
    came_from: Vec<Vec2>,
}

impl Fit {
    const PATIENCE: Duration = Duration::from_millis(500);
    /// The window comes in whole pixels.
    const NEAR: f32 = 2.0;

    /// The tiles were changed, or somebody is about to.
    pub fn forget(&mut self) {
        *self = Fit::default();
    }

    /// Returns the size the window should get now.
    pub fn next(&mut self, size: Vec2, wanted: Vec2, now: Instant) -> Option<Vec2> {
        let near = |a: Vec2, b: Vec2| (a - b).abs().max_elem() <= Self::NEAR;
        if self.since.is_none() || self.size != size {
            if !self.asked.is_some_and(|asked| near(asked, size)) {
                // somebody has pulled at an edge
                self.came_from.clear();
            }
            (self.size, self.since, self.asked) = (size, Some(now), None);
            return None;
        }
        let rested = self.since.is_some_and(|since| now.duration_since(since) > Self::PATIENCE);
        let pointless = near(size, wanted) || self.asked.iter().chain(&self.came_from).any(|before| near(*before, wanted));
        if !rested || pointless {
            return None;
        }
        self.came_from.push(size);
        self.asked = Some(wanted);
        Some(wanted)
    }
}

/// Draws the board for `kind` inside `rect` and handles edit-mode interaction.
/// Returns the extent of the arranged tiles.
pub fn show(ui: &mut Ui, rect: Rect, kind: BoardKind, cx: &TabCtx, state: &mut TabState, findings: &[Finding]) -> Extent {
    let editing = state.board_edit;
    let mut body = rect;
    let gpus = cx.snap.gpus.len();
    let standard = standard(kind, rect.height());
    if editing {
        let bar = Rect::from_min_size(rect.min, vec2(rect.width(), TOOLBAR_H));
        toolbar(ui, bar, kind, state, gpus, standard);
        body.min.y += TOOLBAR_H + GAP;
    }
    let text = kind.layout_text(&state.settings);
    // the saved layout is the source of truth; what is drawn is arranged for this width
    let own = !text.trim().is_empty();
    let mut tiles = if own { parse(&text) } else { default_layout(kind, standard, gpus) };
    let mut edited = false;

    let pointer_down = ui.input(|i| i.pointer.any_down());
    if let Some(d) = state.board_drag {
        if d.kind != kind || d.index >= tiles.len() || !pointer_down || !editing {
            state.board_drag = None;
            // the drag ended: persist the layout it produced
            state.actions.settings_changed = true;
        }
    }
    let pinned = state.board_drag.map(|d| d.index);
    let grid = match kind {
        BoardKind::Widget | BoardKind::Bar => {
            let cell = state.settings.board_cell.max(40.0);
            let (cols, pitch) = if editing {
                let cols = columns(body.width(), cell, width_of(&tiles), true);
                arrange(&mut tiles, cols, pinned);
                // heights that do not depend on the rows: they would change under the hand that drags
                let wide = (body.width() + GAP) / cols as f32;
                (cols, vec2(wide, wide.clamp(cell * LOWEST, cell * 1.2)))
            } else {
                fill(&mut tiles, body.size(), cell)
            };
            Grid { cols, cell: pitch - vec2(GAP, GAP), origin: body.min }
        }
        BoardKind::Dashboard => {
            // fixed 12-row grid; more rows shrink the cells instead of scrolling the screen
            let cols = if body.width() >= 1250.0 { 12 } else { 8 };
            arrange(&mut tiles, cols, pinned);
            let least = if own || standard != "low" { 12 } else { 10 };
            let rows = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(least).max(least) as f32;
            Grid {
                cols,
                cell: vec2((body.width() - GAP * (cols as f32 - 1.0)) / cols as f32, ((body.height() - GAP * (rows - 1.0)) / rows).max(24.0)),
                origin: body.min,
            }
        }
    };

    let rows_used = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(1).max(1);
    let cols_used = tiles.iter().map(|t| t.x + t.w).max().unwrap_or(1).max(1);
    let content_h = rows_used as f32 * grid.pitch().y - GAP;
    let extent = Extent { width: cols_used as f32 * grid.pitch().x - GAP, height: content_h };
    let chips = tabs::build_chips(cx);
    let mut remove: Option<usize> = None;
    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(egui::Align::Min)));
    body_ui.set_clip_rect(ui.clip_rect().intersect(body));
    let mut draw_all = |ui: &mut Ui, area: Rect| {
        let grid = Grid { origin: area.min, ..grid };
        let clip = ui.clip_rect();
        for (i, t) in tiles.iter().enumerate() {
            let r = grid.rect(t);
            if !clip.intersects(r) {
                continue;
            }
            ui.push_id(("tile", i), |ui| draw_tile(ui, r, &t.kind, cx, state, findings, &chips));
        }
        if editing {
            edited = edit_layer(ui, &grid, kind, &mut tiles, state, &mut remove);
        } else if tiles.is_empty() {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, "empty board — press the edit-layout button (pencil) to add tiles", FontId::proportional(13.0), MUTED());
        }
    };
    // the dashboard never scrolls as a whole (its rows shrink to fit); the other
    // boards only get a scroll container when the layout is taller than the window
    let scrolls = kind != BoardKind::Dashboard && content_h > body.height() + 0.5;
    if scrolls {
        egui::ScrollArea::vertical()
            .id_salt(("board", kind as u8))
            .auto_shrink([false, false])
            .max_height(body.height())
            .min_scrolled_height(0.0)
            .show(&mut body_ui, |ui| {
                let (area, _) = ui.allocate_exact_size(vec2(body.width(), content_h), Sense::hover());
                draw_all(ui, area);
            });
    } else {
        draw_all(&mut body_ui, body);
    }
    if let Some(i) = remove {
        if i < tiles.len() {
            tiles.remove(i);
            state.board_drag = None;
            edited = true;
        }
    }
    if edited {
        // geometry changed by the user: the arranged positions become the layout
        kind.store(&mut state.settings, serialize(&tiles));
        if state.board_drag.is_none() {
            state.actions.settings_changed = true;
        }
    }
    if state.board_drag.is_some() {
        ui.ctx().request_repaint();
    }
    extent
}

fn toolbar(ui: &mut Ui, bar: Rect, kind: BoardKind, state: &mut TabState, gpus: usize, standard: &str) {
    let mut tb = ui.new_child(UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(egui::Align::Center)));
    tb.painter().rect_filled(bar, 8.0, accent().gamma_multiply(0.10));
    tb.painter().rect_stroke(bar, 8.0, stroke(1.0, accent().gamma_multiply(0.5)), egui::StrokeKind::Inside);
    tb.add_space(8.0);
    tb.label(RichText::new("EDIT LAYOUT").size(10.5).strong().color(accent()));
    tb.add_space(6.0);
    if tb.button(RichText::new("Done").size(11.0).strong()).clicked() {
        state.board_edit = false;
        state.board_drag = None;
    }
    tb.add_space(6.0);
    // the list of tile kinds scrolls inside the menu, so it works in a short widget window too
    let menu_h = (ui.ctx().screen_rect().height() - bar.bottom() - 24.0).clamp(120.0, 420.0);
    tb.menu_button(RichText::new("+ add tile").size(11.0), |ui| {
        ui.set_min_width(260.0);
        egui::ScrollArea::vertical().id_salt("add_tile_menu").max_height(menu_h).auto_shrink([false, true]).show(ui, |ui| {
            ui.set_min_width(240.0);
            for (key, name, _, _) in KINDS.iter().filter(|(key, ..)| crate::settings::measured(key)) {
                if ui.button(*name).clicked() {
                    let (w, h) = default_size(key, kind);
                    let text = kind.layout_text(&state.settings);
                    let mut tiles = if text.trim().is_empty() { default_layout(kind, standard, gpus) } else { parse(&text) };
                    let y = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(0);
                    tiles.push(tile(key, 0, y, w, h));
                    kind.store(&mut state.settings, serialize(&tiles));
                    state.actions.settings_changed = true;
                    ui.close_menu();
                }
            }
        });
    });
    tb.add_space(6.0);
    let presets: &[(&str, &str, &str)] = match kind {
        BoardKind::Widget => &[
            ("full", "landscape", "12 × 9 cells: chips, GPU + CPU, memory, thermal, diagnosis"),
            ("compact", "portrait", "6 cells wide, stacked"),
            ("bar", "bar", "one row of chips"),
        ],
        BoardKind::Bar => &[
            ("row", "row", "all chips in one row"),
            ("two", "two rows", "4 chips per row"),
            ("square", "square", "2 chips per row"),
            ("column", "column", "one chip per row, vertical"),
        ],
        BoardKind::Dashboard => &[],
    };
    if !presets.is_empty() {
        tb.label(RichText::new("shape").size(10.5).color(MUTED()));
        for (preset, name, tip) in presets {
            if tb.button(RichText::new(*name).size(11.0)).on_hover_text(*tip).clicked() {
                kind.store(&mut state.settings, serialize(&default_layout(kind, preset, gpus)));
                state.actions.resize_window = Some(preset_window_size(kind, preset, state.settings.board_cell, gpus));
                state.actions.settings_changed = true;
            }
        }
        tb.add_space(6.0);
    }
    if kind == BoardKind::Bar {
        if tb.button(RichText::new("make it a widget").size(11.0)).on_hover_text("open the full widget (chips + tabs)").clicked() {
            state.actions.go_mode = Some("full");
        }
        if tb.button(RichText::new("make it a board").size(11.0)).on_hover_text("open the free-form board window").clicked() {
            state.actions.go_mode = Some("board");
        }
        tb.add_space(6.0);
    }
    if kind != BoardKind::Dashboard {
        tb.label(RichText::new("cell").size(10.5).color(MUTED()));
        let mut cell = state.settings.board_cell;
        if tb.add(egui::Slider::new(&mut cell, 56.0..=140.0).show_value(false)).changed() {
            state.settings.board_cell = cell.round();
            state.actions.settings_changed = true;
        }
        tb.add_space(6.0);
    }
    if tb.button(RichText::new("reset layout").size(11.0)).clicked() {
        // a dashboard without a layout of its own follows the height of the screen
        let made = if kind == BoardKind::Dashboard { String::new() } else { serialize(&default_layout(kind, standard, gpus)) };
        kind.store(&mut state.settings, made);
        state.actions.settings_changed = true;
    }
    tb.add_space(6.0);
    tb.label(RichText::new("drag = move · corner = resize · x = remove · Esc = done").size(10.0).color(DIM()));
}

/// Edit-mode overlay: outlines, labels, remove buttons, resize grips and the drag
/// ghost. Returns true when the user moved or resized a tile this frame.
fn edit_layer(ui: &mut Ui, grid: &Grid, kind: BoardKind, tiles: &mut [Tile], state: &mut TabState, remove: &mut Option<usize>) -> bool {
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let dragging = state.board_drag.map(|d| d.index);
    let mut edited = false;
    for i in 0..tiles.len() {
        let r = grid.rect(&tiles[i]);
        let id = Id::new("board_tile").with(kind as u8).with(i);
        let resp = ui.interact(r, id, Sense::click_and_drag());
        let painter = ui.painter();
        let active = dragging == Some(i);
        let outline = if active { accent() } else if resp.hovered() { accent().gamma_multiply(0.7) } else { faint(70) };
        painter.rect_stroke(r, 10.0, stroke(if active { 2.0 } else { 1.5 }, outline), egui::StrokeKind::Inside);
        if active {
            painter.rect_filled(r, 10.0, accent().gamma_multiply(0.10));
        }
        // label badge
        let text = format!("{}  {}×{}", label(&tiles[i].kind), tiles[i].w, tiles[i].h);
        let galley = painter.layout_no_wrap(text, FontId::proportional(10.0), TEXT());
        let badge = Rect::from_min_size(r.min + vec2(6.0, 6.0), galley.size() + vec2(10.0, 4.0));
        painter.rect_filled(badge, 4.0, if dark() { Color32::from_rgb(28, 32, 42) } else { Color32::WHITE });
        painter.rect_stroke(badge, 4.0, stroke(1.0, faint(60)), egui::StrokeKind::Inside);
        painter.galley(badge.min + vec2(5.0, 2.0), galley, TEXT());
        // remove
        let x_rect = Rect::from_center_size(pos2(r.right() - 14.0, r.top() + 14.0), vec2(20.0, 20.0));
        let x_resp = ui.interact(x_rect, id.with("remove"), Sense::click());
        let painter = ui.painter();
        painter.rect_filled(x_rect, 5.0, if x_resp.hovered() { RED } else { if dark() { Color32::from_rgb(40, 44, 54) } else { Color32::WHITE } });
        let c = x_rect.center();
        let xs = stroke(1.5, if x_resp.hovered() { Color32::WHITE } else { MUTED() });
        painter.line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], xs);
        painter.line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], xs);
        if x_resp.clicked() {
            *remove = Some(i);
        }
        x_resp.clone().on_hover_text("remove tile");
        // resize grip
        let grip = Rect::from_min_max(pos2(r.right() - 20.0, r.bottom() - 20.0), r.max);
        let g_resp = ui.interact(grip, id.with("grip"), Sense::drag());
        let painter = ui.painter();
        let gc = if g_resp.hovered() || g_resp.dragged() { accent() } else { MUTED() };
        for k in 0..3 {
            let off = 5.0 * k as f32;
            painter.line_segment([pos2(grip.right() - 3.0 - off, grip.bottom() - 3.0), pos2(grip.right() - 3.0, grip.bottom() - 3.0 - off)], stroke(1.5, gc));
        }
        g_resp.clone().on_hover_cursor(egui::CursorIcon::ResizeNwSe);
        if g_resp.dragged() {
            if let Some(p) = pointer {
                let pitch = grid.pitch();
                let w = ((p.x - r.left() + GAP * 0.5) / pitch.x).round().max(1.0) as usize;
                let h = ((p.y - r.top() + GAP * 0.5) / pitch.y).round().max(1.0) as usize;
                let (nw, nh) = (w.min(grid.cols - tiles[i].x), h.min(MAX_ROWS));
                if (nw, nh) != (tiles[i].w, tiles[i].h) {
                    tiles[i].w = nw;
                    tiles[i].h = nh;
                    edited = true;
                }
            }
        }
        // move
        if resp.drag_started() {
            if let Some(p) = pointer {
                state.board_drag = Some(BoardDrag { kind, index: i, grab: p - r.min });
            }
        }
        if resp.hovered() && !g_resp.hovered() && !x_resp.hovered() {
            resp.clone().on_hover_cursor(egui::CursorIcon::Grab);
        }
    }
    if let (Some(d), Some(p)) = (state.board_drag, pointer) {
        if d.index < tiles.len() {
            let ghost_min = p - d.grab;
            let (cx_, cy_) = grid.cell_at(ghost_min);
            let t = &mut tiles[d.index];
            t.x = cx_.min(grid.cols.saturating_sub(t.w));
            t.y = cy_;
            edited = true;
            let size = grid.rect(t).size();
            let ghost = Rect::from_min_size(ghost_min, size);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("board_ghost")));
            painter.rect_filled(ghost, 10.0, accent().gamma_multiply(0.25));
            painter.rect_stroke(ghost, 10.0, stroke(2.0, accent()), egui::StrokeKind::Inside);
            painter.text(ghost.center(), Align2::CENTER_CENTER, label(&t.kind), FontId::proportional(12.0), TEXT());
        }
    }
    edited
}

// ---- tiles ------------------------------------------------------------------

fn draw_tile(ui: &mut Ui, rect: Rect, kind: &str, cx: &TabCtx, state: &mut TabState, findings: &[Finding], chips: &[tabs::Chip]) {
    let snap = cx.snap;
    // double-click on the network panel or chip opens the network details (registered
    // first, so the controls drawn inside the tile keep priority for their own clicks)
    if matches!(kind, "network" | "chip/network") && !state.board_edit {
        let background = ui.interact(rect, Id::new("tile_dblclick").with(kind), Sense::click());
        if background.double_clicked() {
            tabs::state_open_network(ui);
        }
        background.on_hover_text("double-click: network details");
    }
    if let Some(key) = kind.strip_prefix("chip/") {
        match chips.iter().position(|c| c.key == key) {
            Some(i) => tabs::draw_chip_in(ui, rect, &chips[i], i),
            None => {
                let title = match key {
                    "gpu0" => "GPU 1",
                    "gpu1" => "GPU 2",
                    _ => key,
                };
                panel(ui, rect, &title.to_uppercase(), None, |ui| {
                    ui.label(RichText::new("not present").size(10.5).color(DIM()));
                });
            }
        }
        return;
    }
    match kind {
        "gpu" => match snap.gpus.first() {
            Some(gpu) => dashboard::gpu_panel(ui, rect, gpu, 0, cx),
            None => panel(ui, rect, "GPU", None, |ui| {
                ui.label(RichText::new("no GPU adapter reported").color(MUTED()));
            }),
        },
        "gpu2" => match snap.gpus.get(1) {
            Some(gpu) => dashboard::gpu_compact_panel(ui, rect, gpu, 1),
            None => panel(ui, rect, "SECOND GPU", None, |ui| {
                ui.label(RichText::new("only one adapter in this system").size(10.5).color(DIM()));
            }),
        },
        "cpu" => dashboard::cpu_panel(ui, rect, cx),
        "memory" => dashboard::memory_panel(ui, rect, snap, cx),
        "storage" => dashboard::io_panel(ui, rect, snap),
        "network" => dashboard::network_panel(ui, rect, cx),
        "world" => crate::worldmap::tile(ui, rect, cx, state),
        "fps" => dashboard::fps_panel(ui, rect, cx, state),
        "heavy" => dashboard::heavy_loads_panel(ui, rect, snap, cx.settings.top_n.max(1)),
        "diag" => dashboard::diagnostics_panel(ui, rect, findings),
        "history" => dashboard::history_panel(ui, rect, cx, state),
        "thermal" => dashboard::thermal_power_panel(ui, rect, cx),
        "flow" => panel(ui, rect, "ENERGY · ACTIVITY FLOW", None, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui.available_height()), Sense::hover());
            tabs::system_flow(ui, r, snap);
        }),
        "components" => {
            let mut strip = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(egui::Align::Min)));
            strip.set_clip_rect(ui.clip_rect().intersect(rect));
            // the cards are exactly as tall as the tile row, so they end where the tile ends
            crate::components::component_cards(&mut strip, cx, rect.height().clamp(34.0, 120.0));
        }
        "battery" => battery_tile(ui, rect, cx),
        "clock" => clock_tile(ui, rect, cx),
        "system" => system_tile(ui, rect, cx),
        "cores" => cores_tile(ui, rect, cx),
        "drives" => drives_tile(ui, rect, cx),
        _ => panel(ui, rect, "UNKNOWN TILE", Some(kind), |ui| {
            ui.label(RichText::new("this tile kind is not in this version").size(10.5).color(DIM()));
        }),
    }
}

fn battery_tile(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    let pw = &cx.snap.power;
    let bs = &cx.info.battery;
    let health = match (bs.full_charged_mwh, bs.designed_mwh) {
        (Some(f), Some(d)) if d > 0 => format!("health {:.0}%", f as f32 / d as f32 * 100.0),
        _ => String::new(),
    };
    let note = together([
        match pw.ac_online {
            Some(true) => "AC".to_owned(),
            Some(false) => "on battery".to_owned(),
            None => String::new(),
        },
        health,
        bs.cycle_count.map(|c| format!("{c} cycles")).unwrap_or_default(),
    ]);
    panel(ui, rect, "BATTERY", Some(&note), |ui| {
        if !pw.battery_present {
            ui.label(RichText::new("no battery in this system").size(10.5).color(DIM()));
            return;
        }
        battery_bar(ui, pw, cx.snap.charge_limit(), vec2(ui.available_width(), ui.available_height().clamp(30.0, 64.0)));
    });
}

/// Civil date from a unix timestamp (Howard Hinnant's algorithm).
fn civil_date(t: i64) -> (i64, u32, u32, u32) {
    let days = t.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = if m <= 2 { y + 1 } else { y };
    let weekday = ((days + 4).rem_euclid(7)) as u32; // 0 = Sunday
    (y, m, d, weekday)
}

fn clock_tile(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let local = cx.snap.t_unix as i64 + cx.utc_offset;
    let (y, m, d, wd) = civil_date(local);
    let now = crate::chart::clock(cx.snap.t_unix, cx.utc_offset, true);
    // too low for a line below the title: the time stands beside it
    if rect.height() < 50.0 {
        panel(ui, rect, "CLOCK", Some(&now), |_| {});
        crate::theme::repaint_in(ui.ctx(), std::time::Duration::from_millis(500));
        return;
    }
    panel(ui, rect, "CLOCK", None, |ui| {
        let r = ui.available_rect_before_wrap();
        let painter = ui.painter();
        // the time takes the whole height of a one-row tile; the date only when there is room for it
        let with_date = r.height() >= 44.0;
        let big = if with_date { (r.height() * 0.55).clamp(16.0, 40.0) } else { (r.height() * 0.9).clamp(9.0, 40.0) };
        let (time, time_font) = fit_mono(painter, &now, big, 9.0, r.width(), TEXT());
        painter.text(pos2(r.left(), r.top() + big * 0.55), Align2::LEFT_CENTER, time, FontId::monospace(time_font.size), TEXT());
        if with_date {
            let (date, date_font) = fit_text(painter, &format!("{}, {} {} {}", DAYS[wd as usize], d, MONTHS[(m as usize).clamp(1, 12) - 1], y), 10.5, 8.5, r.width(), MUTED());
            painter.text(pos2(r.left() + 1.0, r.top() + big * 1.15 + 4.0), Align2::LEFT_CENTER, date, date_font, MUTED());
        }
        crate::theme::repaint_in(ui.ctx(), std::time::Duration::from_millis(500));
    });
}

fn system_tile(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    let info = cx.info;
    let sys = &cx.snap.system;
    let counts = format!(
        "{} processes  ·  {} threads  ·  {} handles",
        sys.processes.map(|v| format!("{v:.0}")).unwrap_or_else(dash),
        sys.threads.map(|v| format!("{v:.0}")).unwrap_or_else(dash),
        sys.handles.map(|v| group_thousands(v as u64)).unwrap_or_else(dash)
    );
    panel(ui, rect, "THIS PC", Some(&format!("up {}", sys.uptime_s.map(fmt_duration).unwrap_or_default())), |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        // only as many lines as the tile can show; a one-row tile gets one dense line,
        // and a tile too short even for that shows nothing rather than a cut line
        let fit = ((ui.available_height() + 1.0) / 13.0).floor() as usize;
        let lines: Vec<(String, Color32)> = match fit {
            0 => Vec::new(),
            1 => {
                let who = format!("{}  ·  {} {}", info.host, info.os_name, info.os_version);
                let processes = sys.processes.map(|v| format!("{v:.0} processes")).unwrap_or_default();
                let ways = [format!("{who}  ·  {counts}"), format!("{who}  ·  {processes}"), who, info.host.clone()];
                vec![(best_wording(ui.painter(), &ways, 10.5, ui.available_width()).to_owned(), MUTED())]
            }
            2 => vec![
                (format!("{}  ·  {} {}  ·  {}", info.host, info.os_name, info.os_version, info.cpu_name), MUTED()),
                (counts, DIM()),
            ],
            _ => vec![
                (format!("{}  ·  {} {}", info.host, info.os_name, info.os_version), TEXT()),
                (format!("{}  ·  {} logical cores", info.cpu_name, info.logical_cpus), MUTED()),
                (counts, DIM()),
            ],
        };
        for (text, color) in lines {
            ui.add(egui::Label::new(RichText::new(text).size(10.5).color(color)).truncate());
        }
    });
}

fn cores_tile(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    let cpu = &cx.snap.cpu;
    panel(
        ui,
        rect,
        "CPU CORES",
        Some(&format!(
            "{} logical · {} · {}",
            cpu.cores.len(),
            cpu.freq_mhz.map(|f| format!("{:.2} GHz", f / 1000.0)).unwrap_or_else(dash),
            opt_pct(cpu.load)
        )),
        |ui| {
            if cpu.cores.is_empty() {
                ui.label(RichText::new("no per-core counters yet").size(10.5).color(DIM()));
                return;
            }
            tabs::core_grid(ui, &cpu.cores, 12.0, 120.0);
        },
    );
}

fn drives_tile(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    let disks: Vec<&crate::snapshot::DiskSample> = cx.snap.disks.iter().filter(|d| d.name != "_Total" && d.health.is_some()).collect();
    panel(ui, rect, "DRIVE HEALTH", Some(&format!("{} drives with SMART", disks.len())), |ui| {
        if disks.is_empty() {
            ui.label(RichText::new("no drive reported health data yet (read every 30 s)").size(10.5).color(DIM()));
            return;
        }
        let height = ui.available_height();
        crate::zoom::scroll(ui, "drives", height, |ui| {
            for d in disks {
                tabs::drive_health_row(ui, d);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_cells(tiles: &[Tile]) -> usize {
        let cols = tiles.iter().map(|t| t.x + t.w).max().unwrap_or(0);
        let rows = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(0);
        cols * rows - tiles.iter().map(|t| t.w * t.h).sum::<usize>()
    }

    #[test]
    fn a_layout_keeps_its_columns_in_a_slightly_smaller_window() {
        // the usual widget: twelve columns of 80 points in a window that is two points short of them
        assert_eq!(columns(950.0, 80.0, 12, false), 12);
        assert_eq!(columns(720.0, 80.0, 12, false), 12);
        assert_eq!(columns(620.0, 80.0, 12, false), 7);
        // a wide window stretches it; only somebody who arranges tiles sees the free columns
        assert_eq!(columns(1300.0, 80.0, 12, false), 12);
        assert_eq!(columns(1300.0, 80.0, 12, true), 16);
        assert_eq!(columns(30.0, 80.0, 12, false), 1);
    }

    #[test]
    fn nothing_stays_empty_between_the_tiles() {
        for cols in [12, 11, 9, 8, 7, 6, 4, 2, 1] {
            let mut tiles = default_layout(BoardKind::Widget, "full", 2);
            arrange(&mut tiles, cols, None);
            grow(&mut tiles);
            assert_eq!(empty_cells(&tiles), 0, "{cols} columns: {}", serialize(&tiles));
            for (i, a) in tiles.iter().enumerate() {
                assert!(a.x + a.w <= cols && !tiles[i + 1..].iter().any(|b| overlaps(a, b)), "{cols} columns: {}", a.kind);
            }
        }
    }

    #[test]
    fn the_dashboard_fills_its_rows_on_every_screen() {
        for (height, rows) in [(610.0, 10), (750.0, 12)] {
            for gpus in [0, 1, 2, 4] {
                let tiles = default_layout(BoardKind::Dashboard, standard(BoardKind::Dashboard, height), gpus);
                assert_eq!(tiles.iter().map(|t| t.y + t.h).max(), Some(rows));
                assert!(tiles.iter().all(|t| t.x + t.w <= 12 && t.w > 0), "{gpus} graphics cards: {}", serialize(&tiles));
                for (i, a) in tiles.iter().enumerate() {
                    assert!(!tiles[i + 1..].iter().any(|b| overlaps(a, b)), "{gpus} graphics cards: {} is covered", a.kind);
                }
                assert_eq!(empty_cells(&tiles), 0, "{gpus} graphics cards");
            }
        }
        assert_eq!(standard(BoardKind::Widget, 300.0), "full");
    }

    /// The window of the widget as it was reported: it crept together and jumped apart, for ever.
    #[test]
    fn the_window_comes_to_rest() {
        let layout = "chip/cpu:0:1:2:1,chip/memory:0:0:2:1,chip/gpu1:2:0:2:1,chip/power:2:2:2:1,chip/network:0:2:2:1,chip/gpu0:2:1:2:1,battery:0:3:4:1";
        let layouts = [layout.to_owned(), serialize(&default_layout(BoardKind::Widget, "full", 2)), serialize(&default_layout(BoardKind::Widget, "compact", 1)), "clock:0:0:2:1".to_owned()];
        let (around, begun) = (vec2(16.0, 45.0), Instant::now());
        for text in &layouts {
            for (width, height, cell) in [(342.0, 306.0, 76.0), (342.0, 120.0, 76.0), (240.0, 900.0, 76.0), (1_500.0, 300.0, 76.0), (700.0, 520.0, 120.0), (612.0, 180.0, 56.0)] {
                for scale in [1.0, 1.25, 1.5] {
                    let (mut window, mut fit) = (vec2(width, height), Fit::default());
                    let mut sizes = vec![window];
                    for step in 0..400 {
                        let mut tiles = parse(text);
                        let (cols, pitch) = fill(&mut tiles, window - around, cell);
                        let rows = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(1);
                        let extent = Extent { width: cols as f32 * pitch.x - GAP, height: rows as f32 * pitch.y - GAP };
                        let wanted = extent.window(window, window - around).max(vec2(240.0, 120.0));
                        if let Some(size) = fit.next(window, wanted, begun + Duration::from_millis(step * 100)) {
                            window = (size * scale).round() / scale;
                            sizes.push(window);
                        }
                    }
                    assert!(sizes.len() <= 3, "{text} in {width} x {height}: {sizes:?}");
                }
            }
        }
    }

    #[test]
    fn a_window_is_not_sent_back_and_forth() {
        let (small, large, begun) = (vec2(300.0, 200.0), vec2(300.0, 300.0), Instant::now());
        let at = |ms: u64| begun + Duration::from_millis(ms);
        let mut fit = Fit::default();
        assert_eq!((fit.next(small, large, at(0)), fit.next(small, large, at(300))), (None, None));
        assert_eq!(fit.next(small, large, at(600)), Some(large));
        // it takes a moment to follow
        assert_eq!(fit.next(small, large, at(616)), None);
        assert_eq!((fit.next(large, small, at(700)), fit.next(large, small, at(9_000))), (None, None));
        // somebody pulls at an edge: from now on it may
        let pulled = vec2(300.0, 260.0);
        assert_eq!((fit.next(pulled, small, at(9_100)), fit.next(pulled, small, at(9_700))), (None, Some(small)));
    }

    #[test]
    fn a_full_layout_stays_as_it_was_made() {
        let mut tiles = parse("cpu:0:0:6:4,gpu:6:0:6:4,history:0:4:12:3");
        let made = tiles.clone();
        arrange(&mut tiles, 12, None);
        grow(&mut tiles);
        assert_eq!(tiles, made);
    }
}
