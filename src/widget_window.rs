//! The widget: a separate always-available window (its own viewport) showing
//! the user's own tile layout. Switched on / off from the main window's title
//! bar; edited in place with its pencil button; keeps running while the main
//! window is minimised.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, CursorIcon, FontId, Id, Layout, PointerButton, Pos2, Rect, ResizeDirection, Sense, Ui, UiBuilder, Vec2, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, WindowLevel};

use crate::board::{self, BoardKind};
use crate::diagnostics::Finding;
use crate::sampler::Shared;
use crate::settings::UserSettings;
use crate::sources;
use crate::tabs::{TabCtx, TabState};
use crate::theme::{self, *};
use crate::widgets::fit_text;

pub const TITLE: &str = "Pulse widget";
const STRIP_H: f32 = 24.0;

pub fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("pulse-widget")
}

/// Everything the widget window needs, shared with the main window.
pub struct WidgetShared {
    pub settings: UserSettings,
    pub state: TabState,
    pub findings: Vec<Finding>,
    pub utc_offset: i64,
    pub interval_ms: u64,
    pub elevated: bool,
    pub args: Vec<String>,
    pub monitor: Vec2,
    pub want_fps: Arc<AtomicBool>,
    /// Requested position (saved from the last run); None = top-right of the monitor.
    pub pos: Option<Pos2>,
    /// Written by the window: its current geometry and requests for the main window.
    pub outer_pos: Option<Pos2>,
    pub inner_size: Option<Vec2>,
    pub layout_dirty: bool,
    pub close_requested: bool,
    /// Set by the window's pin button; the main window persists it.
    pub on_top_changed: Option<bool>,
    hwnd: Option<isize>,
    last_size: Option<Vec2>,
    size_settled_since: Option<Instant>,
    last_frame: Instant,
    tempo: Tempo,
}

impl WidgetShared {
    pub fn new(settings: UserSettings, want_fps: Arc<AtomicBool>, args: Vec<String>, elevated: bool) -> Self {
        let mut state = TabState::default();
        state.settings = settings.clone();
        Self {
            settings,
            state,
            findings: Vec::new(),
            utc_offset: 0,
            interval_ms: 1000,
            elevated,
            args,
            monitor: vec2(1920.0, 1080.0),
            want_fps,
            pos: None,
            outer_pos: None,
            inner_size: None,
            layout_dirty: false,
            close_requested: false,
            on_top_changed: None,
            hwnd: None,
            last_size: None,
            size_settled_since: None,
            last_frame: Instant::now(),
            tempo: Tempo::default(),
        }
    }

    pub fn forget_window(&mut self) {
        self.hwnd = None;
        self.state.board_edit = false;
        self.state.board_drag = None;
    }
}

/// GPU_WIDGET_TIMING=1: how many pictures the window really shows, and the longest wait between two.
#[derive(Default)]
struct Tempo {
    pictures: u32,
    seconds: f32,
    longest: f32,
}

impl Tempo {
    fn note(&mut self, since: Duration) {
        self.pictures += 1;
        self.seconds += since.as_secs_f32();
        self.longest = self.longest.max(since.as_secs_f32());
        if self.seconds >= 5.0 {
            let line = format!(
                "widget {} pictures in {:.1} s = {:.1} per second, longest wait {:.0} ms\n",
                self.pictures,
                self.seconds,
                self.pictures as f32 / self.seconds,
                self.longest * 1000.0
            );
            let log = std::env::temp_dir().join("gpu-widget-timing.log");
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(log).and_then(|mut file| std::io::Write::write_all(&mut file, line.as_bytes()));
            *self = Self::default();
        }
    }
}

/// Registers / updates the widget viewport; call every frame while it is switched on.
pub fn show(ctx: &egui::Context, shared: &Arc<Mutex<Shared>>, ws: &Arc<Mutex<WidgetShared>>) {
    let (size, pos, on_top) = {
        let w = ws.lock().unwrap();
        let size = vec2(w.settings.board_w.max(240.0), w.settings.board_h.max(120.0));
        let pos = w
            .pos
            .map(|p| pos2(p.x.clamp(0.0, (w.monitor.x - 120.0).max(0.0)), p.y.clamp(0.0, (w.monitor.y - 120.0).max(0.0))))
            .unwrap_or_else(|| pos2((w.monitor.x - size.x - 16.0).max(0.0), 16.0));
        (size, pos, w.settings.widget_on_top)
    };
    let builder = ViewportBuilder::default()
        .with_title(TITLE)
        // it comes up next to the program the user works or plays in, not in place of it
        .with_active(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(true)
        .with_min_inner_size([240.0, 120.0])
        .with_inner_size(size)
        .with_position(pos)
        .with_window_level(if on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
    let shared = Arc::clone(shared);
    let ws = Arc::clone(ws);
    ctx.show_viewport_deferred(viewport_id(), builder, move |ctx, class| paint(ctx, class, &shared, &ws));
}

/// Shortest time between two pictures. The mouse asks for one with each of its movements, up to a
/// thousand times a second.
const FRAME: Duration = Duration::from_millis(14);

/// Whether a game or a film fills the screen the widget is on.
fn covered(widget: Option<isize>) -> bool {
    let Some(((other, pid), widget)) = sources::win::full_screen_window().zip(widget) else {
        return false;
    };
    pid != std::process::id() && sources::win::window_monitor_rect(other) == sources::win::window_monitor_rect(widget)
}

fn paint(ctx: &egui::Context, class: ViewportClass, shared: &Arc<Mutex<Shared>>, ws: &Arc<Mutex<WidgetShared>>) {
    let since = ws.lock().unwrap().last_frame.elapsed();
    if since < FRAME {
        std::thread::sleep(FRAME - since);
    }
    let (snap, info) = {
        let s = shared.lock().unwrap();
        (Arc::clone(&s.latest), Arc::clone(&s.info))
    };
    let mut guard = ws.lock().unwrap();
    if std::env::var_os("GPU_WIDGET_TIMING").is_some() {
        let since = guard.last_frame.elapsed();
        guard.tempo.note(since);
    }
    guard.last_frame = Instant::now();
    if class != ViewportClass::Embedded {
        if guard.hwnd.is_none() {
            if let Some(h) = sources::win::find_window(TITLE) {
                sources::win::style_window(h, (BORDER().r(), BORDER().g(), BORDER().b()));
                guard.hwnd = Some(h);
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            guard.close_requested = true;
        }
        guard.outer_pos = ctx.input(|i| i.viewport().outer_rect).map(|r| r.min);
        guard.inner_size = ctx.input(|i| i.viewport().inner_rect).map(|r| r.size());
    }
    let interval = guard.interval_ms;
    let still = covered(guard.hwnd);
    // settle detection for the fit-to-layout step (the user may be dragging an edge)
    let now = Instant::now();
    let current_size = guard.inner_size;
    if current_size != guard.last_size {
        guard.last_size = current_size;
        guard.size_settled_since = Some(now);
    }
    let settled = guard.size_settled_since.map(|t| now.duration_since(t) > Duration::from_millis(500)).unwrap_or(false);
    let WidgetShared { settings, state, findings, utc_offset, elevated, args, monitor, want_fps, close_requested, on_top_changed, .. } = &mut *guard;
    let mut extent = board::Extent::default();
    let mut on_top = settings.widget_on_top;
    let cx = TabCtx {
        snap: &snap,
        info: &info,
        shared,
        utc_offset: *utc_offset,
        interval_ms: interval,
        want_fps: &**want_fps,
        elevated: *elevated,
        args: args.as_slice(),
        settings: &*settings,
        monitor: *monitor,
        fit: false,
    };
    // the widget's own look: background colour and opacity from Settings › Widget
    theme::set_surface(if settings.widget_bg_custom { Some(settings.widget_bg) } else { None }, settings.widget_opacity);
    // and its own pace; under a full-screen game it only takes over the new readings
    theme::set_own_pace(Some(settings.widget_fps));
    theme::set_still(still);
    let frame = egui::Frame::new().fill(BG()).inner_margin(egui::Margin::symmetric(8, 6));
    let content = |ui: &mut Ui| {
        // slim strip: drag handle, title, edit / close
        let (strip, resp) = ui.allocate_exact_size(vec2(ui.available_width(), STRIP_H), Sense::click_and_drag());
        if resp.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let painter = ui.painter();
        painter.circle_filled(pos2(strip.left() + 7.0, strip.center().y), 4.0, accent());
        painter.text(pos2(strip.left() + 18.0, strip.center().y), Align2::LEFT_CENTER, "PULSE · WIDGET", FontId::proportional(10.5), MUTED());
        // the hint only uses the room left of the three buttons (truncated, never under them)
        let hint = if state.board_edit { "drag tiles · drag corners · x removes · Done when finished" } else { "drag here to move · pencil = arrange your own layout" };
        let hint_w = strip.right() - 80.0 - (strip.left() + 110.0);
        if hint_w > 40.0 {
            let (shown, font) = fit_text(painter, hint, 9.5, 8.5, hint_w, DIM());
            painter.text(pos2(strip.left() + 110.0, strip.center().y), Align2::LEFT_CENTER, shown, font, DIM());
        }
        let button = |ui: &Ui, center: Pos2, id: &str| -> (Rect, egui::Response) {
            let r = Rect::from_center_size(center, vec2(22.0, 20.0));
            let resp = ui.interact(r, Id::new(id), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 5.0, HOVER());
            }
            (r, resp)
        };
        let y = strip.center().y;
        let (close_rect, close) = button(ui, pos2(strip.right() - 11.0, y), "widget_close");
        let (edit_rect, edit) = button(ui, pos2(strip.right() - 37.0, y), "widget_edit");
        let (pin_rect, pin) = button(ui, pos2(strip.right() - 63.0, y), "widget_pin");
        let painter = ui.painter();
        let p = pin_rect.center();
        if on_top {
            painter.circle_filled(p, 4.0, accent());
            painter.circle_stroke(p, 6.0, stroke(1.0, accent().gamma_multiply(0.5)));
        } else {
            painter.circle_stroke(p, 4.0, stroke(1.5, MUTED()));
        }
        if pin.clicked() {
            on_top = !on_top;
            *on_top_changed = Some(on_top);
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }));
        }
        pin.on_hover_text(if on_top { "Always on top: on" } else { "Always on top: off" });
        let c = close_rect.center();
        let cs = stroke(1.5, if close.hovered() { RED } else { MUTED() });
        painter.line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], cs);
        painter.line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], cs);
        let e = edit_rect.center();
        let es = stroke(2.0, if state.board_edit { accent() } else { MUTED() });
        painter.line_segment([e + vec2(-4.0, 4.0), e + vec2(3.0, -3.0)], es);
        painter.circle_filled(e + vec2(4.5, -4.5), 1.6, es.color);
        if close.clicked() {
            *close_requested = true;
        }
        if edit.clicked() {
            state.board_edit = !state.board_edit;
            state.board_drag = None;
        }
        close.on_hover_text("Hide the widget (the main window's widget button shows it again)");
        edit.on_hover_text(if state.board_edit { "Finish editing" } else { "Arrange your own layout: add, remove, drag and resize tiles" });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.board_edit = false;
            state.board_drag = None;
        }

        let body = Rect::from_min_size(pos2(strip.left(), strip.bottom() + 4.0), vec2(strip.width(), (ui.available_height() - 4.0).max(40.0)));
        let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(egui::Align::Min)));
        extent = board::show(&mut body_ui, body, BoardKind::Widget, &cx, state, findings);
        ui.allocate_rect(body, Sense::hover());

        // resize grip
        let grip = Rect::from_min_size(pos2(body.right() - 14.0, body.bottom() - 14.0), vec2(14.0, 14.0));
        let grip_resp = ui.interact(grip, Id::new("widget_grip"), Sense::drag());
        if grip_resp.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(ResizeDirection::SouthEast));
        }
        grip_resp.on_hover_cursor(CursorIcon::ResizeNwSe);
        let painter = ui.painter();
        for i in 0..3 {
            let off = 4.0 * i as f32;
            painter.line_segment([pos2(grip.right() - off, grip.bottom() - 11.0 + off), pos2(grip.right() - 11.0 + off, grip.bottom() - off)], stroke(1.0, DIM()));
        }
    };
    if class == ViewportClass::Embedded {
        egui::Window::new(TITLE).default_size([980.0, 800.0]).show(ctx, content);
    } else {
        egui::CentralPanel::default().frame(frame).show(ctx, content);
    }
    theme::reset_surface();
    theme::set_own_pace(None);
    theme::set_still(false);
    guard.settings.widget_on_top = on_top;
    if guard.state.actions.settings_changed {
        guard.layout_dirty = true;
        guard.state.actions.settings_changed = false;
    }
    if let Some(size) = guard.state.actions.resize_window.take() {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        guard.size_settled_since = None;
    }
    guard.state.actions = Default::default();
    // fit the window to its tiles (no blank space) once the user has stopped
    // resizing and is not editing; the width the user chose decides how tiles wrap
    if settled && !guard.state.board_edit && class != ViewportClass::Embedded {
        if let Some(size) = guard.inner_size {
            let monitor = guard.monitor;
            let wanted = vec2(
                (extent.width + 16.0).clamp(240.0, (monitor.x - 16.0).max(240.0)),
                (extent.height + STRIP_H + 4.0 + 12.0).clamp(120.0, (monitor.y - 60.0).max(120.0)),
            );
            if (wanted - size).abs().max_elem() > 2.0 {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(wanted));
                guard.size_settled_since = None;
            }
        }
    }
    theme::repaint_in(ctx, Duration::from_millis(interval.max(250)));
}
