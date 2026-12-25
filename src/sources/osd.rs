//! The window of the gaming overlay. It lives on its own thread, so it keeps its pace whatever the
//! main window does, and it is an ordinary layered window: Windows lays the finished picture with
//! its see-through background over whatever is below. It never takes the focus from the game, and it
//! never touches the game itself.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::epaint::text::Fonts;
use egui::{pos2, vec2, ColorImage, FontDefinitions, Vec2, ViewportId};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW, MonitorFromWindow, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowRect, IsWindow, LoadCursorW, PeekMessageW, PostMessageW,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, UpdateLayeredWindow, GWL_EXSTYLE, IDC_SIZEALL, MA_NOACTIVATE, MSG, PM_REMOVE,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::{fullscreen, win};
use crate::alerts::Level;
use crate::overlay::{self, Look, Row};
use crate::settings::UserSettings;

const TITLE: &str = "Pulse overlay";
const CLASS: &str = "PulseOverlay";
/// New readings are there, or the overlay was switched off.
const WAKE: u32 = WM_APP + 1;
/// Between two readings the overlay looks this often whether a game has put itself above it.
const BEAT_MS: u32 = 250;
const STYLE: u32 = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
/// Side of the image the letters are kept in.
const LETTERS: usize = 1024;

/// Gives the rows to show and the settings they were made with.
/// There is an overlay here.
pub const AVAILABLE: bool = true;

pub type Feed = Box<dyn Fn() -> Option<(Vec<Row>, Arc<UserSettings>)> + Send>;

/// Whether there is to be an overlay, and whether its thread is there.
static WANTED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Pulse's main window: the overlay shows on its screen until a game fills another one.
static MAIN: AtomicIsize = AtomicIsize::new(0);
/// Where the user dragged the overlay to, for the main window to write down.
static DRAGGED: Mutex<Option<(f32, f32)>> = Mutex::new(None);

thread_local! {
    /// While the user drags it: where the pointer holds the window.
    static GRIP: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    /// Its corner when the user let go.
    static LANDED: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

/// Switches the overlay on or off; may be called with every picture of the main window.
pub fn set(on: bool, main_window: isize, feed: impl FnOnce() -> Feed) {
    MAIN.store(main_window, SeqCst);
    let before = WANTED.swap(on, SeqCst);
    if !on {
        if before {
            wake();
        }
        return;
    }
    if !RUNNING.swap(true, SeqCst) {
        let feed = feed();
        let life = move || {
            run(feed);
            RUNNING.store(false, SeqCst);
        };
        if std::thread::Builder::new().name("overlay".to_owned()).spawn(life).is_err() {
            RUNNING.store(false, SeqCst);
        }
    }
}

/// Tells the overlay that there are new readings.
pub fn wake() {
    let window = WINDOW.load(SeqCst);
    if window != 0 {
        unsafe {
            PostMessageW(window, WAKE, 0, 0);
        }
    }
}

/// Where the user has just dragged the overlay to, in points from the corner of its screen.
pub fn take_drag() -> Option<(f32, f32)> {
    DRAGGED.lock().ok()?.take()
}

/// Lives as long as the overlay is wanted.
fn run(feed: Feed) {
    let Some(hwnd) = create(TITLE) else {
        while WANTED.load(SeqCst) {
            std::thread::sleep(Duration::from_secs(1));
        }
        return;
    };
    WINDOW.store(hwnd, SeqCst);
    let mut window = Window { hwnd, feed, fonts: None, shown: None, through: None, held: None, game: 0, screen: Screen::default() };
    window.refresh();
    unsafe {
        SetTimer(hwnd, 1, BEAT_MS, None);
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, 0, 0, 0) > 0 {
            if message.message != WAKE && message.message != WM_TIMER {
                DispatchMessageW(&message);
                if let Some(corner) = LANDED.take() {
                    window.land(corner);
                }
            } else if WANTED.load(SeqCst) {
                window.refresh();
            } else {
                break;
            }
        }
        WINDOW.store(0, SeqCst);
        DestroyWindow(hwnd);
    }
}

fn create(title: &str) -> Option<isize> {
    let (class, title) = (win::wide(CLASS), win::wide(title));
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut kind: WNDCLASSEXW = std::mem::zeroed();
        kind.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        kind.lpfnWndProc = Some(window_proc);
        kind.hInstance = instance;
        kind.hCursor = LoadCursorW(0, IDC_SIZEALL);
        kind.lpszClassName = class.as_ptr();
        // the second time it is there already
        RegisterClassExW(&kind);
        let style = STYLE | WS_EX_TRANSPARENT;
        let window = CreateWindowExW(style, class.as_ptr(), title.as_ptr(), WS_POPUP, 0, 0, 1, 1, 0, 0, instance, std::ptr::null());
        (window != 0).then_some(window)
    }
}

/// The screen the overlay is on, in pixels.
#[derive(Clone, Copy, PartialEq)]
struct Screen {
    left: i32,
    top: i32,
    size: Vec2,
    /// Pixels per point.
    density: f32,
}

impl Default for Screen {
    fn default() -> Self {
        Screen { left: 0, top: 0, size: vec2(1920.0, 1080.0), density: 1.0 }
    }
}

impl Screen {
    fn of(window: isize, scale: f32) -> Option<Screen> {
        unsafe {
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let (mut across, mut down) = (96, 96);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut across, &mut down);
            let area = info.rcMonitor;
            Some(Screen {
                left: area.left,
                top: area.top,
                size: vec2((area.right - area.left) as f32, (area.bottom - area.top) as f32),
                density: (across.max(48) as f32 / 96.0 * scale).max(0.25),
            })
        }
    }
}

/// What stands on the screen now.
#[derive(PartialEq)]
struct Shown {
    rows: Vec<Row>,
    look: Look,
    density: f32,
    place: (i32, i32),
}

struct Window {
    hwnd: isize,
    feed: Feed,
    fonts: Option<Fonts>,
    shown: Option<Shown>,
    /// Whether clicks go through it to the game.
    through: Option<bool>,
    /// Where the user dragged it to, until the settings know that.
    held: Option<((f32, f32), Arc<UserSettings>)>,
    /// The window that filled a screen last.
    game: isize,
    screen: Screen,
}

impl Window {
    /// Shows the newest readings in the right place, and lifts the overlay above a game.
    fn refresh(&mut self) {
        if GRIP.get().is_some() {
            return;
        }
        let Some((rows, set)) = (self.feed)() else {
            return;
        };
        let (game, hid) = fullscreen::watch(self.hwnd);
        if let Some(game) = hid {
            let text = format!("{} runs in exclusive full screen and draws alone on the screen. What helps: Pulse, Settings, Overlay.", game.name);
            crate::tray::notify("The game hid the overlay", &text, Level::Info);
        }
        self.game = game.unwrap_or(self.game);
        // it stays on the game's screen as long as the game is there
        let beside = if unsafe { IsWindow(self.game) } != 0 { self.game } else { MAIN.load(SeqCst) };
        self.screen = Screen::of(beside, set.ui_scale).unwrap_or(self.screen);
        let screen = self.screen;

        if self.held.as_ref().is_some_and(|(_, seen)| !Arc::ptr_eq(seen, &set)) {
            self.held = None;
        }
        let corner = match &self.held {
            Some(((x, y), _)) => pos2(*x, *y),
            None => overlay::position(&set, screen.size / screen.density, overlay::size(rows.len(), set.overlay_scale)),
        };
        let place = (screen.left + (corner.x * screen.density).round() as i32, screen.top + (corner.y * screen.density).round() as i32);
        if self.through != Some(set.overlay_click_through) {
            let style = if set.overlay_click_through { STYLE | WS_EX_TRANSPARENT } else { STYLE };
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style as isize);
            }
            self.through = Some(set.overlay_click_through);
        }

        let next = Shown { rows, look: Look::of(&set), density: screen.density, place };
        let same_picture = |now: &Shown| now.rows == next.rows && now.look == next.look && now.density == next.density;
        match &self.shown {
            Some(now) if *now == next => return,
            Some(now) if same_picture(now) => unsafe {
                SetWindowPos(self.hwnd, 0, place.0, place.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            },
            _ => {
                let fonts = self.fonts.get_or_insert_with(|| Fonts::new(next.density, LETTERS, FontDefinitions::default()));
                // forgets the texts that were not used last time, and takes over a new density
                fonts.begin_pass(next.density, LETTERS);
                let picture = overlay::picture(fonts, &next.rows, next.look);
                if !unsafe { lay_out(self.hwnd, &picture, place, 255) } {
                    return;
                }
                if self.shown.is_none() {
                    unsafe {
                        ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    }
                    fullscreen::lift(self.hwnd);
                }
            }
        }
        self.shown = Some(next);
    }

    /// The user has let go of it.
    fn land(&mut self, corner: (i32, i32)) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if (corner.0 - shown.place.0).abs() <= 2 && (corner.1 - shown.place.1).abs() <= 2 {
            return;
        }
        shown.place = corner;
        let point = ((corner.0 - self.screen.left) as f32 / self.screen.density, (corner.1 - self.screen.top) as f32 / self.screen.density);
        self.held = (self.feed)().map(|(_, set)| (point, set));
        if let Ok(mut dragged) = DRAGGED.lock() {
            *dragged = Some(point);
        }
        if let Some(services) = crate::engine::get() {
            services.ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}

/// Gives the window its picture, size and place in one step, so nothing flickers. `strength` 0..255.
unsafe fn lay_out(window: isize, picture: &ColorImage, place: (i32, i32), strength: u8) -> bool {
    let [width, height] = picture.size.map(|side| side as i32);
    let mut form: BITMAPINFO = std::mem::zeroed();
    form.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    form.bmiHeader.biWidth = width;
    // negative: the top row comes first
    form.bmiHeader.biHeight = -height;
    form.bmiHeader.biPlanes = 1;
    form.bmiHeader.biBitCount = 32;
    form.bmiHeader.biCompression = BI_RGB;
    let canvas = CreateCompatibleDC(0);
    let mut bits = std::ptr::null_mut();
    let bitmap = CreateDIBSection(canvas, &form, DIB_RGB_COLORS, &mut bits, 0, 0);
    let mut done = false;
    if bitmap != 0 && !bits.is_null() {
        let pixels = std::slice::from_raw_parts_mut(bits as *mut [u8; 4], picture.pixels.len());
        for (pixel, color) in pixels.iter_mut().zip(&picture.pixels) {
            *pixel = [color.b(), color.g(), color.r(), color.a()];
        }
        let before = SelectObject(canvas, bitmap);
        let (at, size, start) = (POINT { x: place.0, y: place.1 }, SIZE { cx: width, cy: height }, POINT { x: 0, y: 0 });
        let blend = as_strong(strength);
        done = UpdateLayeredWindow(window, 0, &at, &size, canvas, &start, 0, &blend, ULW_ALPHA) != 0;
        SelectObject(canvas, before);
        DeleteObject(bitmap);
    }
    DeleteDC(canvas);
    done
}

fn as_strong(strength: u8) -> BLENDFUNCTION {
    BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: strength, AlphaFormat: AC_SRC_ALPHA as u8 }
}

// ---- a short message --------------------------------------------------------------------------

/// Counts the messages: a newer one takes the place of the last.
static MESSAGES: AtomicU32 = AtomicU32::new(0);

/// Shows a picture for a moment, low in the middle of the screen in use. `draw` is told how many pixels
/// a point has. It takes neither clicks nor the focus.
pub fn flash(draw: impl FnOnce(f32) -> ColorImage + Send + 'static) {
    let number = MESSAGES.fetch_add(1, SeqCst) + 1;
    let _ = std::thread::Builder::new().name("message".to_owned()).spawn(move || unsafe { show_message(number, draw) });
}

unsafe fn show_message(number: u32, draw: impl FnOnce(f32) -> ColorImage) {
    const COME: f32 = 0.12;
    const STAY: f32 = 2.6;
    const GO: f32 = 0.25;
    let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) == 0 {
        return;
    }
    let (mut across, mut down) = (96, 96);
    GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut across, &mut down);
    let density = across.max(48) as f32 / 96.0;
    let picture = draw(density);
    let Some(hwnd) = create("Pulse message") else { return };
    // without the taskbar
    let room = info.rcWork;
    let [width, height] = picture.size.map(|side| side as i32);
    let place = ((room.left + room.right - width) / 2, room.bottom - height - (56.0 * density) as i32);
    if lay_out(hwnd, &picture, place, 0) {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let begun = Instant::now();
        let mut message: MSG = std::mem::zeroed();
        loop {
            while PeekMessageW(&mut message, 0, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
            let age = begun.elapsed().as_secs_f32();
            let left = COME + STAY + GO - age;
            if left <= 0.0 || MESSAGES.load(SeqCst) != number {
                break;
            }
            let strength = (age / COME).min(left / GO).min(1.0);
            let none = std::ptr::null();
            UpdateLayeredWindow(hwnd, 0, none, none.cast(), 0, none, 0, &as_strong((strength * 255.0) as u8), ULW_ALPHA);
            std::thread::sleep(Duration::from_millis(if strength < 1.0 { 15 } else { 60 }));
        }
    }
    DestroyWindow(hwnd);
}

unsafe fn corner_of(window: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (GetWindowRect(window, &mut rect) != 0).then_some((rect.left, rect.top))
}

unsafe fn pointer() -> Option<(i32, i32)> {
    let mut at = POINT { x: 0, y: 0 };
    (GetCursorPos(&mut at) != 0).then_some((at.x, at.y))
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_LBUTTONDOWN => {
            if let (Some(at), Some(corner)) = (pointer(), corner_of(hwnd)) {
                GRIP.set(Some((at.0 - corner.0, at.1 - corner.1)));
                SetCapture(hwnd);
            }
        }
        WM_MOUSEMOVE => {
            if let (Some(grip), Some(at)) = (GRIP.get(), pointer()) {
                SetWindowPos(hwnd, 0, at.0 - grip.0, at.1 - grip.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
        }
        WM_CAPTURECHANGED => {
            if GRIP.take().is_some() {
                LANDED.set(corner_of(hwnd));
            }
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{BLUE, GREEN, PURPLE};
    use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

    /// Shows the overlay alone for `PULSE_OVERLAY_SECONDS`, for looking at it over a real program.
    #[test]
    #[ignore]
    fn shows_for_a_moment() {
        let read = |name: &str, usual: f32| std::env::var(name).ok().and_then(|text| text.parse().ok()).unwrap_or(usual);
        let set = Arc::new(UserSettings {
            overlay_anchor: read("PULSE_OVERLAY_ANCHOR", 8.0) as usize,
            overlay_opacity: read("PULSE_OVERLAY_OPACITY", 0.3),
            overlay_dx: 12.0,
            overlay_dy: 12.0,
            ..UserSettings::default()
        });
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let started = std::time::Instant::now();
        let feed = move || -> Feed {
            Box::new(move || {
                let beat = started.elapsed().as_secs();
                let rows = vec![
                    Row::new("FPS", format!("{}  {:.1}ms", 140 + beat % 5, 1000.0 / (140 + beat % 5) as f32), GREEN),
                    Row::new("CPU", format!("{}%", 30 + beat), BLUE),
                    Row::new("RAM", "17.4/32G".to_owned(), PURPLE),
                ];
                Some((rows, Arc::clone(&set)))
            })
        };
        let seconds = read("PULSE_OVERLAY_SECONDS", 3.0);
        set_and_wait(feed, seconds);
        assert!(!RUNNING.load(SeqCst));
    }

    fn set_and_wait(feed: impl FnOnce() -> Feed, seconds: f32) {
        set(true, 0, feed);
        std::thread::sleep(Duration::from_secs_f32(seconds));
        assert_ne!(WINDOW.load(SeqCst), 0);
        set(false, 0, || unreachable!());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(WINDOW.load(SeqCst), 0);
    }
}
