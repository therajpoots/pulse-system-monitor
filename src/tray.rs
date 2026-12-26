//! The icon next to the clock: a small tile with one live number, a menu with the common
//! switches, and Windows notifications. On laptops with a charge limit a small battery beside it
//! says what the charging does, and a click switches the limit. The hidden window also catches the
//! hotkeys, a second start of Pulse and the end of the Windows session.
//!
//! The thread sleeps in `GetMessage` and is only woken when the number on the tile changed.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, SIZE, WPARAM};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_NOSOUND, NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::alerts::Level;
use crate::charge_sign::Sign;
use crate::engine::{self, UiCmd};
use crate::hold::Turn;
use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::sources::reg::{Key, Value, USER};
use crate::sources::win::wide;
use crate::tabs::{gpu_load, gpu_temp, gpu_vram};
use crate::theme::fmt_temp;
use crate::training::Run;
use crate::widgets::{fmt_duration, fmt_gib};

/// Whether Pulse can live next to the clock without a window.
pub const AVAILABLE: bool = true;

pub(crate) const CLASS: &str = "PulseTrayWindow";
const ICON_ID: u32 = 1;
/// The small battery, here and in the keeper: Windows remembers the place of an icon by the program
/// file and this number, so it stays where the user put it when Pulse closes and the keeper goes on.
pub(crate) const BATTERY_ID: u32 = 2;

const CALLBACK: u32 = WM_APP + 1;
const REFRESH: u32 = WM_APP + 2;
const BALLOON: u32 = WM_APP + 3;
const SCREEN_OFF: u32 = WM_APP + 4;
const BATTERY: u32 = WM_APP + 5;

// timers
const BALLOON_OVER: usize = 1;
const PLACE: usize = 2;
const KEYS: usize = 3;

// hotkeys
const OVERLAY_KEYS: i32 = 1;
pub(crate) const BATTERY_KEYS: i32 = 2;

// shell notifications windows-sys does not list
pub(crate) const NIN_SELECT: u32 = WM_USER;
pub(crate) const NIN_KEYSELECT: u32 = WM_USER + 1;
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

type Rgb = (u8, u8, u8);

const GREEN: Rgb = (56, 132, 32);
const BLUE: Rgb = (30, 108, 208);
const PURPLE: Rgb = (128, 78, 208);
const TEAL: Rgb = (0, 126, 126);
const AMBER: Rgb = (190, 108, 0);
const RED: Rgb = (204, 46, 46);
const GREY: Rgb = (86, 94, 108);

/// What the icon shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub on: bool,
    /// Up to three characters; empty = the Pulse line.
    pub text: String,
    pub color: Rgb,
    pub tip: String,
}

/// The second icon: what the charging does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    /// None = no icon.
    pub sign: Option<Sign>,
    pub tip: String,
    /// Ctrl+Win+B switches the limit.
    pub keys: bool,
}

struct Balloon {
    title: String,
    text: String,
    level: Level,
}

struct Shared {
    hwnd: AtomicIsize,
    look: Mutex<(Look, Option<Instant>)>,
    battery: Mutex<Battery>,
    balloons: Mutex<VecDeque<Balloon>>,
    hotkey: Arc<AtomicBool>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

/// Starts the tray window. `hotkey` is set when Ctrl+Shift+O is pressed anywhere.
pub fn start(hotkey: Arc<AtomicBool>) {
    let shared = Shared { hwnd: AtomicIsize::new(0), look: Mutex::default(), battery: Mutex::default(), balloons: Mutex::default(), hotkey };
    if SHARED.set(shared).is_ok() {
        let _ = std::thread::Builder::new().name("tray".to_owned()).stack_size(256 << 10).spawn(|| unsafe { run() });
    }
}

fn post(message: u32) {
    if let Some(shared) = SHARED.get() {
        let hwnd = shared.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd, message, 0, 0);
            }
        }
    }
}

/// Redraws the icon when the number changed, at most every two seconds.
pub fn set(look: Look) {
    let Some(shared) = SHARED.get() else { return };
    let Ok(mut current) = shared.look.lock() else { return };
    let (old, at) = &*current;
    let rest = at.map(|t| t.elapsed()).unwrap_or(Duration::MAX);
    let changed = old.on != look.on
        || (look.on && (old.text != look.text || old.color != look.color) && rest >= Duration::from_secs(2))
        || (look.on && old.tip != look.tip && rest >= Duration::from_secs(6));
    if changed {
        *current = (look, Some(Instant::now()));
        drop(current);
        post(REFRESH);
    }
}

/// The small battery, and whether its keys work.
pub fn set_battery(battery: Battery) {
    let Some(shared) = SHARED.get() else { return };
    let changed = shared.battery.lock().is_ok_and(|mut now| {
        let changed = *now != battery;
        *now = battery;
        changed
    });
    if changed {
        post(BATTERY);
    }
}

/// Another program has taken Ctrl+Win+B.
pub fn keys_taken() -> bool {
    KEYS_TAKEN.load(Ordering::Relaxed)
}

static KEYS_TAKEN: AtomicBool = AtomicBool::new(false);

/// Shows a Windows notification. False when the tray window is not there.
pub fn notify(title: &str, text: &str, level: Level) -> bool {
    let Some(shared) = SHARED.get() else { return false };
    if shared.hwnd.load(Ordering::Acquire) == 0 {
        return false;
    }
    if let Ok(mut queue) = shared.balloons.lock() {
        queue.push_back(Balloon { title: title.to_owned(), text: text.to_owned(), level });
    }
    post(BALLOON);
    true
}

/// Switches the screens off; a Modern Standby PC then goes to sleep.
pub fn screen_off() {
    post(SCREEN_OFF);
}

/// Takes the icon away (Pulse is closing).
pub fn remove() {
    if let Some(shared) = SHARED.get() {
        let hwnd = shared.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &blank(hwnd, ICON_ID));
                Shell_NotifyIconW(NIM_DELETE, &blank(hwnd, BATTERY_ID));
            }
        }
    }
}

// ---- what the icon says ---------------------------------------------------------------

/// Tile and tooltip for the current readings.
pub fn look(snap: &Snapshot, set: &UserSettings, run: Option<&Run>) -> Look {
    if !set.tray_icon {
        return Look::default();
    }
    let gpu = snap.gpus.first();
    let load = gpu.and_then(gpu_load);
    let temp = gpu.and_then(gpu_temp);
    let vram = gpu.map(gpu_vram).and_then(|(used, total)| used.filter(|_| total > 0).map(|used| (used, total)));
    let vram_pct = vram.map(|(used, total)| used as f32 / total as f32 * 100.0);
    let cpu = snap.cpu.load;

    let number = |value: Option<f32>, color: Rgb| match value {
        Some(v) => (format!("{:.0}", v.clamp(0.0, 100.0)), if v < 1.0 { GREY } else { color }),
        None => (String::new(), GREY),
    };
    let (text, color) = match set.tray_value.as_str() {
        "cpu" => number(cpu, BLUE),
        "ram" => number(Some(snap.mem.load_pct), PURPLE),
        "vram" => number(vram_pct, TEAL),
        "temp" => match temp {
            Some(c) => (fmt_temp(c, 0).chars().take_while(|c| c.is_ascii_digit()).collect(), heat(c)),
            None => (String::new(), GREY),
        },
        "logo" => (String::new(), GREEN),
        // a PC without a readable GPU still gets a number
        _ => match load {
            Some(load) => number(Some(load), GREEN),
            None => number(cpu, BLUE),
        },
    };

    let mut tip = String::from("Pulse");
    let gpu_line: Vec<String> = [load.map(|l| format!("{l:.0} %")), temp.map(|c| fmt_temp(c, 0)), vram.map(|(used, total)| format!("{} of {}", fmt_gib(used), fmt_gib(total)))]
        .into_iter()
        .flatten()
        .collect();
    if !gpu_line.is_empty() {
        tip += &format!("\nGPU {}", gpu_line.join(" · "));
    }
    let cpu_part = cpu.map(|c| format!("CPU {c:.0} % · ")).unwrap_or_default();
    tip += &format!("\n{cpu_part}RAM {:.0} %", snap.mem.load_pct);
    if let Some(run) = run {
        tip += &format!("\n{}", training_line(run, snap.t_unix));
    }
    Look { on: true, text, color, tip }
}

/// "night_run, 2h 05m, about 40m left"
fn training_line(run: &Run, now: f64) -> String {
    let mut line = format!("{}, {}", run.record.title, fmt_duration(run.record.seconds(now)));
    if let Some((left, _)) = run.time_left(now) {
        line += &format!(", about {} left", fmt_duration(left));
    }
    line
}

fn heat(celsius: f32) -> Rgb {
    match celsius {
        c if c >= 85.0 => RED,
        c if c >= 72.0 => AMBER,
        c if c >= 45.0 => TEAL,
        _ => BLUE,
    }
}

// ---- the hidden window ----------------------------------------------------------------

#[derive(Default)]
struct Own {
    icon: Cell<isize>,
    /// What the present icon was drawn from.
    drawn: Cell<Option<(u64, Rgb)>>,
    added: Cell<bool>,
    /// The icon is only there to carry a notification.
    temporary: Cell<bool>,
    /// The small battery: its picture, what it was drawn from and whether it is there.
    battery_icon: Cell<isize>,
    battery_drawn: Cell<Option<Sign>>,
    battery_added: Cell<bool>,
    /// How often its entry was looked for, whether its keys are ours, and how often they were not.
    place_tries: Cell<u32>,
    keys: Cell<bool>,
    key_tries: Cell<u32>,
    /// The last click on it, for a double click.
    clicked: Cell<Option<Instant>>,
}

thread_local! {
    static OWN: Own = Own::default();
}

pub(crate) fn message_id(cell: &'static OnceLock<u32>, name: &str) -> u32 {
    *cell.get_or_init(|| unsafe { RegisterWindowMessageW(wide(name).as_ptr()) })
}

/// Explorer tells every window when it built a new taskbar.
pub(crate) fn taskbar_created() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    message_id(&ID, "TaskbarCreated")
}

/// A second start of Pulse asks the first one to come to the front.
fn raise_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    message_id(&ID, "Pulse.Raise")
}

/// "Run as administrator" while a normal Pulse is running: that one saves and quits.
fn hand_over_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    message_id(&ID, "Pulse.HandOver")
}

/// The tray window of the running Pulse and its process.
fn running() -> Option<(HWND, u32)> {
    unsafe {
        let hwnd = FindWindowW(wide(CLASS).as_ptr(), null());
        let mut pid = 0;
        (hwnd != 0 && GetWindowThreadProcessId(hwnd, &mut pid) != 0).then_some((hwnd, pid))
    }
}

/// Called by a second start: wakes the running Pulse, wherever it hides.
pub fn raise_running() -> bool {
    let Some((hwnd, pid)) = running() else { return false };
    unsafe {
        // only the program the user just started may hand the foreground on
        AllowSetForegroundWindow(pid);
        PostMessageW(hwnd, raise_message(), 0, 0) != 0
    }
}

/// Called by the installer (`--quit`): asks the running Pulse to save and quit. False when it is still
/// there after ten seconds.
pub fn quit_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    let Some((hwnd, pid)) = running() else { return true };
    // its file is free only when the process has ended, a moment after its window
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    unsafe { PostMessageW(hwnd, hand_over_message(), 0, 0) };
    if process != 0 {
        let ended = unsafe { WaitForSingleObject(process, 10_000) } == WAIT_OBJECT_0;
        unsafe { CloseHandle(process) };
        return ended;
    }
    (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        running().is_none()
    })
}

/// Called by a second start with administrator rights: asks a Pulse without them to quit.
pub fn ask_to_hand_over() -> Option<u32> {
    let (hwnd, pid) = running()?;
    if crate::sources::win::is_elevated_process(pid) != Some(false) {
        return None;
    }
    unsafe { (PostMessageW(hwnd, hand_over_message(), 0, 0) != 0).then_some(pid) }
}

unsafe fn run() {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT};
    let Some(shared) = SHARED.get() else { return };
    let class = wide(CLASS);
    let module = GetModuleHandleW(null());
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(window_proc);
    wc.hInstance = module;
    wc.lpszClassName = class.as_ptr();
    if RegisterClassExW(&wc) == 0 {
        return;
    }
    // a real (never shown) top-level window: message-only windows get no broadcasts
    let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), wide("Pulse tray").as_ptr(), WS_POPUP, 0, 0, 0, 0, 0, 0, module, null());
    if hwnd == 0 {
        return;
    }
    shared.hwnd.store(hwnd, Ordering::Release);
    // let these through when Pulse runs as administrator and the sender does not
    for id in [CALLBACK, raise_message(), hand_over_message(), taskbar_created()] {
        ChangeWindowMessageFilterEx(hwnd, id, MSGFLT_ALLOW, std::ptr::null_mut());
    }
    dark_menus();
    RegisterHotKey(hwnd, OVERLAY_KEYS, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, b'O' as u32);
    refresh(hwnd);
    refresh_battery(hwnd);
    show_balloons(hwnd);
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let send = |command: UiCmd| {
        if let Some(services) = engine::get() {
            services.send(command);
        }
    };
    match msg {
        CALLBACK if (lparam as u32) >> 16 == BATTERY_ID => {
            match lparam as u32 & 0xffff {
                NIN_SELECT | NIN_KEYSELECT if first_click() => send(UiCmd::Charge(Turn::Other)),
                WM_CONTEXTMENU => open_battery_menu(hwnd, wparam as u16 as i16 as i32, (wparam >> 16) as u16 as i16 as i32),
                _ => {}
            }
            0
        }
        CALLBACK => {
            match lparam as u32 & 0xffff {
                NIN_SELECT | NIN_KEYSELECT => send(UiCmd::Show),
                NIN_BALLOONUSERCLICK => send(UiCmd::OpenTab("alerts")),
                WM_CONTEXTMENU => open_menu(hwnd, wparam as u16 as i16 as i32, (wparam >> 16) as u16 as i16 as i32),
                _ => {}
            }
            0
        }
        REFRESH => {
            refresh(hwnd);
            0
        }
        BALLOON => {
            show_balloons(hwnd);
            0
        }
        SCREEN_OFF => {
            DefWindowProcW(hwnd, WM_SYSCOMMAND, SC_MONITORPOWER as usize, 2);
            0
        }
        BATTERY => {
            refresh_battery(hwnd);
            0
        }
        WM_TIMER => {
            KillTimer(hwnd, wparam);
            match wparam {
                PLACE => keep_in_sight(hwnd),
                KEYS => take_keys(hwnd),
                _ => {
                    OWN.with(|own| own.temporary.set(false));
                    refresh(hwnd);
                }
            }
            0
        }
        WM_HOTKEY if wparam as i32 == BATTERY_KEYS => {
            send(UiCmd::Charge(Turn::Other));
            0
        }
        WM_HOTKEY => {
            if let Some(shared) = SHARED.get() {
                shared.hotkey.store(true, Ordering::Relaxed);
            }
            if let Some(services) = engine::get() {
                services.ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            0
        }
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            // Windows ends the process right after this returns
            if wparam != 0 {
                if let Some(services) = engine::get() {
                    services.save_all();
                }
                crate::limits::finish();
                crate::profiles::put_back(&engine::settings(), false);
            }
            0
        }
        m if m != 0 && m == taskbar_created() => {
            OWN.with(|own| {
                own.added.set(false);
                own.battery_added.set(false);
            });
            refresh(hwnd);
            refresh_battery(hwnd);
            0
        }
        m if m != 0 && m == raise_message() => {
            send(UiCmd::Show);
            0
        }
        m if m != 0 && m == hand_over_message() => {
            send(UiCmd::Quit);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub(crate) fn blank(hwnd: HWND, id: u32) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = id;
    data
}

/// Copies as much as fits, whole characters only, and ends with a zero.
pub(crate) fn put(field: &mut [u16], text: &str) {
    let mut at = 0;
    let mut pair = [0u16; 2];
    for c in text.chars() {
        let units = c.encode_utf16(&mut pair);
        if at + units.len() >= field.len() {
            break;
        }
        field[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    field[at] = 0;
}

fn text_key(text: &str) -> u64 {
    text.bytes().fold(1u64, |key, b| key.wrapping_mul(257).wrapping_add(b as u64))
}

unsafe fn refresh(hwnd: HWND) {
    let Some(look) = SHARED.get().and_then(|s| s.look.lock().ok().map(|l| l.0.clone())) else { return };
    OWN.with(|own| {
        if !look.on && !own.temporary.get() {
            if own.added.replace(false) {
                Shell_NotifyIconW(NIM_DELETE, &blank(hwnd, ICON_ID));
            }
            return;
        }
        let want = Some((text_key(&look.text), look.color));
        let mut old = 0;
        if own.drawn.get() != want || own.icon.get() == 0 {
            let color = if look.on { look.color } else { GREEN };
            let art = if look.text.is_empty() { Art::Lines(LOGO, 0.095) } else { Art::Text(&look.text) };
            old = own.icon.replace(tile_icon(GetSystemMetrics(SM_CXSMICON).max(16), color, &art));
            own.drawn.set(want);
        }
        let mut data = blank(hwnd, ICON_ID);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = own.icon.get();
        put(&mut data.szTip, if look.tip.is_empty() { "Pulse" } else { &look.tip });
        if !own.added.get() || Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
            // also fails while Explorer is still starting: TaskbarCreated brings us back here
            let added = Shell_NotifyIconW(NIM_ADD, &data) != 0;
            own.added.set(added);
            if added {
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
        }
        if old != 0 {
            DestroyIcon(old);
        }
    });
}

/// False for the second click of a double click, which would switch it back.
pub(crate) fn first_click() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    let pause = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
    OWN.with(|own| own.clicked.replace(Some(Instant::now())).is_none_or(|last| last.elapsed() > pause))
}

unsafe fn refresh_battery(hwnd: HWND) {
    let Some(battery) = SHARED.get().and_then(|s| s.battery.lock().ok().map(|battery| battery.clone())) else { return };
    take_keys(hwnd);
    OWN.with(|own| {
        let mut data = blank(hwnd, BATTERY_ID);
        let Some(sign) = battery.sign else {
            if own.battery_added.replace(false) {
                Shell_NotifyIconW(NIM_DELETE, &data);
            }
            return;
        };
        let mut old = 0;
        if own.battery_drawn.get() != Some(sign) || own.battery_icon.get() == 0 {
            old = own.battery_icon.replace(sign_icon(GetSystemMetrics(SM_CXSMICON).max(16), sign));
            own.battery_drawn.set(Some(sign));
        }
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = own.battery_icon.get();
        put(&mut data.szTip, &battery.tip);
        if !own.battery_added.get() || Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
            let added = Shell_NotifyIconW(NIM_ADD, &data) != 0;
            own.battery_added.set(added);
            if added {
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
                own.place_tries.set(0);
                SetTimer(hwnd, PLACE, 1000, None);
            }
        }
        if old != 0 {
            DestroyIcon(old);
        }
    });
}

/// Ctrl+Win+B while the limit can be switched here. The keeper may hold the keys for a moment after the
/// start of Pulse, so it is tried again a few times.
unsafe fn take_keys(hwnd: HWND) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_CONTROL, MOD_NOREPEAT, MOD_WIN};
    const TRIES: u32 = 8;
    let wanted = SHARED.get().is_some_and(|s| s.battery.lock().is_ok_and(|battery| battery.keys));
    OWN.with(|own| {
        if !wanted {
            if own.keys.replace(false) {
                UnregisterHotKey(hwnd, BATTERY_KEYS);
            }
            own.key_tries.set(0);
            KEYS_TAKEN.store(false, Ordering::Relaxed);
        } else if !own.keys.get() {
            let ours = RegisterHotKey(hwnd, BATTERY_KEYS, MOD_CONTROL | MOD_WIN | MOD_NOREPEAT, b'B' as u32) != 0;
            own.keys.set(ours);
            let tries = own.key_tries.get() + 1;
            own.key_tries.set(tries);
            KEYS_TAKEN.store(!ours && tries >= TRIES, Ordering::Relaxed);
            if !ours && tries < TRIES {
                SetTimer(hwnd, KEYS, 1500, None);
            }
        }
    });
}

/// Windows puts new icons behind the small arrow. This one is there to be seen, so Pulse asks once for a
/// place on the taskbar, the way the switch in the settings of Windows does; whoever hides it again
/// there is not asked twice.
unsafe fn keep_in_sight(hwnd: HWND) {
    let (Some(services), Ok(exe)) = (engine::get(), std::env::current_exe()) else { return };
    let exe = exe.display().to_string();
    if engine::settings().charge_icon_placed.eq_ignore_ascii_case(&exe) || !OWN.with(|own| own.battery_added.get()) {
        return;
    }
    match entry_of(&exe) {
        Some(path) => {
            if promote(&path) {
                services.send(UiCmd::BatteryIconPlaced(exe));
            }
        }
        // Explorer writes the entry down a moment after the icon came
        None => OWN.with(|own| {
            own.place_tries.set(own.place_tries.get() + 1);
            if own.place_tries.get() < 6 {
                SetTimer(hwnd, PLACE, 1500, None);
            }
        }),
    }
}

/// Where Windows keeps what it knows about the small battery of this program file.
fn entry_of(exe: &str) -> Option<String> {
    const ICONS: &str = r"Control Panel\NotifyIconSettings";
    let ours = |path: &String| Key::read(USER, path).is_some_and(|icon| icon.number("UID") == Some(BATTERY_ID) && icon.text("ExecutablePath").is_some_and(|file| same_file(&file, exe)));
    Key::read(USER, ICONS)?.subkeys().into_iter().map(|name| format!(r"{ICONS}\{name}")).find(ours)
}

fn promote(entry: &str) -> bool {
    Key::write(USER, entry).and_then(|icon| icon.set("IsPromoted", &Value::Number(1))).is_ok()
}

/// Explorer writes some folders as an identifier: `{6D80...}\Pulse\Pulse.exe`.
fn same_file(entry: &str, exe: &str) -> bool {
    let rest = entry.strip_prefix('{').and_then(|entry| entry.split_once('}')).map(|(_, rest)| rest.to_lowercase());
    match rest {
        Some(rest) => rest.len() > 1 && exe.to_lowercase().ends_with(&rest),
        None => entry.eq_ignore_ascii_case(exe),
    }
}

/// Gives the hidden window the focus before Windows asks something, so that the question comes to the
/// front although no window of Pulse is in use. Returns it and the window that had the focus. Windows
/// allows it right after a click on the icon or the keys, otherwise nothing happens.
pub fn come_to_front() -> Option<(HWND, HWND)> {
    let hwnd = SHARED.get()?.hwnd.load(Ordering::Acquire);
    unsafe {
        let before = GetForegroundWindow();
        (hwnd != 0 && SetForegroundWindow(hwnd) != 0).then_some((hwnd, before))
    }
}

pub fn give_back(window: HWND) {
    unsafe { SetForegroundWindow(window) };
}

unsafe fn show_balloons(hwnd: HWND) {
    let Some(shared) = SHARED.get() else { return };
    loop {
        let Some(balloon) = shared.balloons.lock().ok().and_then(|mut q| q.pop_front()) else { return };
        let shown = shared.look.lock().map(|l| l.0.on).unwrap_or(false);
        if !shown {
            OWN.with(|own| own.temporary.set(true));
            refresh(hwnd);
            SetTimer(hwnd, BALLOON_OVER, 20_000, None);
        }
        let (color, lines) = match balloon.level {
            Level::Good => (GREEN, CHECK),
            Level::Info => (BLUE, LETTER_I),
            Level::Warn => (AMBER, EXCLAMATION),
            Level::Bad => (RED, EXCLAMATION),
        };
        let icon = tile_icon(GetSystemMetrics(SM_CXICON).max(32), color, &Art::Lines(lines, 0.11));
        let mut data = blank(hwnd, ICON_ID);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
        data.hBalloonIcon = icon;
        put(&mut data.szInfoTitle, &balloon.title);
        // an empty text would take the notification away instead of showing it
        put(&mut data.szInfo, if balloon.text.is_empty() { " " } else { &balloon.text });
        Shell_NotifyIconW(NIM_MODIFY, &data);
        DestroyIcon(icon);
    }
}

// ---- the menu -------------------------------------------------------------------------

const OPEN: usize = 1;
const QUIT: usize = 2;
const WIDGET: usize = 3;
const OVERLAY: usize = 4;
const ALERTS: usize = 5;
const UPDATE: usize = 6;
const KEEP: usize = 10;
const AFTER: usize = 20;
const PROFILE: usize = 30;
const PLAN: usize = 40;

const KEEP_CHOICES: [(&str, &str); 3] = [("off", "Off"), ("training", "While a GPU job runs"), ("always", "Always")];
const AFTER_CHOICES: [(&str, &str); 4] = [("none", "Do nothing"), ("sleep", "Sleep"), ("hibernate", "Hibernate"), ("shutdown", "Shut down")];
/// Minutes from now.
const PLAN_CHOICES: [(u32, &str); 5] = [(15, "in 15 minutes"), (30, "in 30 minutes"), (60, "in 1 hour"), (120, "in 2 hours"), (240, "in 4 hours")];
const PROFILE_CHOICES: [(&str, &str); 4] = [("", "None"), ("training", "Heavy load"), ("gaming", "Gaming"), ("quiet", "Quiet")];

pub(crate) unsafe fn item(menu: HMENU, flags: u32, id: usize, text: &str) {
    AppendMenuW(menu, MF_STRING | flags, id, wide(&text.replace('&', "&&")).as_ptr());
}

unsafe fn choices(menu: HMENU, title: &str, first: usize, list: &[(&str, &str)], current: &str) {
    let sub = CreatePopupMenu();
    for (i, (key, name)) in list.iter().enumerate() {
        item(sub, if *key == current { MF_CHECKED } else { 0 }, first + i, name);
    }
    item(menu, MF_POPUP, sub as usize, title);
}

unsafe fn open_menu(hwnd: HWND, x: i32, y: i32) {
    let Some(services) = engine::get() else { return };
    let set = engine::settings();
    let menu = CreatePopupMenu();
    item(menu, 0, OPEN, "Open Pulse");
    SetMenuDefaultItem(menu, OPEN as u32, 0);
    let now = crate::when::now();
    if let Some(line) = services.training.lock().ok().and_then(|t| t.main_run().map(|r| training_line(r, now))) {
        item(menu, MF_GRAYED, 0, &line);
    }
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    choices(menu, "Keep the PC awake", KEEP, &KEEP_CHOICES, &set.keep_awake);
    choices(menu, "When the GPU job is over", AFTER, &AFTER_CHOICES, &set.after_finish);
    match crate::off_card::short(services, &set, services.utc_offset) {
        Some([planned, _]) => item(menu, 0, PLAN + 9, &format!("Cancel: {planned}")),
        None => {
            let sub = CreatePopupMenu();
            for (i, (_, name)) in PLAN_CHOICES.iter().enumerate() {
                item(sub, 0, PLAN + i, name);
            }
            item(menu, MF_POPUP, sub as usize, "Shut the PC down");
        }
    }
    choices(menu, "Profile", PROFILE, &PROFILE_CHOICES, crate::profiles::in_force(&set));
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    let widget = services.widget_shown.load(Ordering::Relaxed);
    item(menu, if widget { MF_CHECKED } else { 0 }, WIDGET, "Widget");
    item(menu, if set.overlay_visible { MF_CHECKED } else { 0 }, OVERLAY, "Overlay\tCtrl+Shift+O");
    let unseen = services.alerts.lock().map(|a| a.unseen).unwrap_or(0);
    item(menu, 0, ALERTS, &if unseen > 0 { format!("Alerts ({unseen} new)") } else { "Alerts".to_owned() });
    if let Some(release) = crate::update_panel::wanted(&set) {
        item(menu, 0, UPDATE, &format!("Update to {}\u{2026}", release.version));
    }
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    item(menu, 0, QUIT, "Quit Pulse");

    // without the foreground the menu would stay open when the user clicks elsewhere
    SetForegroundWindow(hwnd);
    let picked = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, x, y, hwnd, null()) as usize;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);

    let choice = |first: usize, list: &'static [(&'static str, &'static str)]| picked.checked_sub(first).and_then(|i| list.get(i)).map(|c| c.0);
    let command = match picked {
        OPEN => Some(UiCmd::Show),
        QUIT => Some(UiCmd::Quit),
        WIDGET => Some(UiCmd::ToggleWidget),
        OVERLAY => Some(UiCmd::ToggleOverlay),
        ALERTS => Some(UiCmd::OpenTab("alerts")),
        UPDATE => Some(UiCmd::OpenUpdate),
        KEEP..=12 => choice(KEEP, &KEEP_CHOICES).map(UiCmd::KeepAwake),
        AFTER..=23 => choice(AFTER, &AFTER_CHOICES).map(UiCmd::AfterFinish),
        PROFILE..=33 => choice(PROFILE, &PROFILE_CHOICES).map(|p| UiCmd::Profile(p.to_owned())),
        PLAN..=44 => Some(UiCmd::PlanIn(PLAN_CHOICES[picked - PLAN].0)),
        49 => Some(UiCmd::PlanOver),
        _ => None,
    };
    if let Some(command) = command {
        services.send(command);
    }
}

const LIMITED: usize = 60;
const FREE: usize = 61;
const ONCE: usize = 62;
const PAGE: usize = 63;
const HIDE: usize = 64;
/// And the level.
const LEVEL: usize = 100;

unsafe fn open_battery_menu(hwnd: HWND, x: i32, y: i32) {
    let Some(services) = engine::get() else { return };
    let Some(info) = services.info() else { return };
    let set = engine::settings();
    let Some(offer) = crate::hold::charge_offer(&set, &info) else { return };
    let state = crate::sources::keeper::state();
    let now = crate::sources::win::power_status().unwrap_or_default();
    let once = state.as_ref().and_then(|state| state.charge).is_some_and(|charge| charge.full);
    let limit = offer.reach.fit(crate::hold::chosen(&set)).limit;
    let menu = CreatePopupMenu();
    if let Some(glance) = crate::hold::glance(&set, &info, &now, state.as_ref()) {
        item(menu, MF_GRAYED, 0, &glance.title);
        item(menu, MF_GRAYED, 0, &glance.words);
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    }
    let keys = if set.charge_keys && !keys_taken() { "\tCtrl+Win+B" } else { "" };
    let mark = |on: bool| if on { MF_CHECKED } else { 0 };
    let limited = set.charge_on && !once;
    item(menu, mark(limited), LIMITED, &format!("Stop at {limit} %{}", if limited { "" } else { keys }));
    item(menu, mark(!set.charge_on), FREE, &format!("Charge to 100 %{}", if limited { keys } else { "" }));
    if set.charge_on && state.is_some() {
        item(menu, mark(once), ONCE, "Charge to 100 % once");
    }
    let levels: Vec<u8> = match offer.reach.only {
        [] => (4..=9).map(|ten| ten * 10).filter(|level| (offer.reach.lowest..=offer.reach.highest).contains(level)).collect(),
        only => only.to_vec(),
    };
    let sub = CreatePopupMenu();
    for level in &levels {
        item(sub, mark(*level == limit), LEVEL + *level as usize, &format!("{level} %"));
    }
    item(menu, MF_POPUP, sub as usize, "The limit");
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    item(menu, 0, PAGE, "Open the power page");
    item(menu, 0, HIDE, "Hide this icon");

    SetForegroundWindow(hwnd);
    let picked = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, x, y, hwnd, null()) as usize;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
    let command = match picked {
        LIMITED => UiCmd::Charge(Turn::Limit(true)),
        FREE => UiCmd::Charge(Turn::Limit(false)),
        ONCE => UiCmd::Charge(Turn::Full(!once)),
        PAGE => UiCmd::OpenTab("power"),
        HIDE => UiCmd::BatteryIcon(false),
        level @ LEVEL.. => UiCmd::Charge(Turn::At((level - LEVEL).min(100) as u8)),
        _ => return,
    };
    services.send(command);
}

/// Classic menus follow the dark mode of Windows only after these two exports of uxtheme were
/// called; they have no name, but are the same in every version since 1903.
pub(crate) unsafe fn dark_menus() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    let build = crate::sources::win::registry_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber").and_then(|b| b.trim().parse::<u32>().ok()).unwrap_or(0);
    if build < 18_362 {
        return;
    }
    let theme = LoadLibraryExW(wide("uxtheme.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if theme == 0 {
        return;
    }
    if let (Some(allow), Some(flush)) = (GetProcAddress(theme, 135 as *const u8), GetProcAddress(theme, 136 as *const u8)) {
        let allow: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(allow);
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        allow(1);
        flush();
    }
}

// ---- drawing the tile -----------------------------------------------------------------

type Lines = &'static [&'static [(f32, f32)]];

/// The Pulse line; coordinates are shares of the tile.
const LOGO: Lines = &[&[(0.13, 0.52), (0.31, 0.52), (0.42, 0.24), (0.57, 0.78), (0.67, 0.42), (0.73, 0.52), (0.87, 0.52)]];
const CHECK: Lines = &[&[(0.27, 0.52), (0.44, 0.69), (0.74, 0.33)]];
const EXCLAMATION: Lines = &[&[(0.5, 0.25), (0.5, 0.55)], &[(0.5, 0.74), (0.5, 0.74)]];
const LETTER_I: Lines = &[&[(0.5, 0.27), (0.5, 0.27)], &[(0.5, 0.46), (0.5, 0.75)]];
enum Art<'a> {
    Text(&'a str),
    /// Lines and their width as a share of the tile.
    Lines(Lines, f32),
}

/// How far a point is from a line segment.
fn distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
    ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dy).powi(2)).sqrt()
}

/// How much of each pixel the lines cover, 0..1.
fn line_coverage(size: usize, lines: Lines, width: f32) -> Vec<f32> {
    let s = size as f32;
    (0..size * size)
        .map(|i| {
            let p = ((i % size) as f32 + 0.5, (i / size) as f32 + 0.5);
            let near = lines.iter().flat_map(|l| l.windows(2)).map(|w| distance(p, (w[0].0 * s, w[0].1 * s), (w[1].0 * s, w[1].1 * s))).fold(f32::MAX, f32::min);
            (width * s / 2.0 + 0.5 - near).clamp(0.0, 1.0)
        })
        .collect()
}

/// Pixels (0xAARRGGBB, straight alpha) of a rounded tile with white art on it.
fn tile_pixels(size: usize, color: Rgb, art: &[f32]) -> Vec<u32> {
    let half = size as f32 / 2.0;
    let radius = size as f32 * 0.24;
    (0..size * size)
        .map(|i| {
            let x = ((i % size) as f32 + 0.5 - half).abs() - (half - radius);
            let y = ((i / size) as f32 + 0.5 - half).abs() - (half - radius);
            let edge = (x.max(0.0).powi(2) + y.max(0.0).powi(2)).sqrt() + x.max(y).min(0.0) - radius;
            let alpha = (0.5 - edge).clamp(0.0, 1.0);
            let white = art.get(i).copied().unwrap_or(0.0);
            let mix = |c: u8| (c as f32 + (255.0 - c as f32) * white).round() as u32;
            ((alpha * 255.0).round() as u32) << 24 | mix(color.0) << 16 | mix(color.1) << 8 | mix(color.2)
        })
        .collect()
}

/// Draws digits with GDI and returns how much of each pixel they cover, centred by their ink.
unsafe fn text_coverage(size: usize, text: &str) -> Vec<f32> {
    use windows_sys::Win32::Graphics::Gdi::*;
    let mut out = vec![0.0; size * size];
    let dc = CreateCompatibleDC(0);
    let (bitmap, bits) = pixel_bitmap(dc, size);
    if bitmap == 0 {
        DeleteDC(dc);
        return out;
    }
    let letters: Vec<u16> = text.encode_utf16().collect();
    let face = wide("Segoe UI");
    let height = -(size as f32 * if letters.len() > 2 { 0.80 } else { 0.94 }).round() as i32;
    let font = |width: i32| {
        CreateFontW(height, width, 0, 0, FW_BOLD as i32, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32, 0, face.as_ptr())
    };
    let old_bitmap = SelectObject(dc, bitmap);
    let mut current = font(0);
    let old_font = SelectObject(dc, current);
    let mut extent: SIZE = std::mem::zeroed();
    GetTextExtentPoint32W(dc, letters.as_ptr(), letters.len() as i32, &mut extent);
    let room = size as f32 * 0.94;
    if extent.cx as f32 > room {
        // too wide: the same height with narrower letters
        let mut metrics: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(dc, &mut metrics);
        let narrow = font(((metrics.tmAveCharWidth as f32 * room / extent.cx as f32).floor() as i32).max(1));
        SelectObject(dc, narrow);
        DeleteObject(current);
        current = narrow;
        GetTextExtentPoint32W(dc, letters.as_ptr(), letters.len() as i32, &mut extent);
    }
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, 0x00ff_ffff);
    TextOutW(dc, (size as i32 - extent.cx) / 2, (size as i32 - extent.cy) / 2, letters.as_ptr(), letters.len() as i32);
    GdiFlush();
    let drawn: Vec<f32> = std::slice::from_raw_parts(bits, size * size).iter().map(|p| (p >> 8 & 0xff) as f32 / 255.0).collect();
    SelectObject(dc, old_font);
    SelectObject(dc, old_bitmap);
    DeleteObject(current);
    DeleteObject(bitmap);
    DeleteDC(dc);

    let ink = |i: usize| drawn[i] > 0.25;
    let rows: Vec<usize> = (0..size).filter(|y| (0..size).any(|x| ink(y * size + x))).collect();
    let columns: Vec<usize> = (0..size).filter(|x| (0..size).any(|y| ink(y * size + x))).collect();
    let shift = |used: &[usize]| match (used.first(), used.last()) {
        (Some(first), Some(last)) => (size as i32 - 1 - (first + last) as i32).div_euclid(2),
        _ => 0,
    };
    let (dx, dy) = (shift(&columns), shift(&rows));
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let (from_x, from_y) = (x - dx, y - dy);
            if (0..size as i32).contains(&from_x) && (0..size as i32).contains(&from_y) {
                out[(y * size as i32 + x) as usize] = drawn[(from_y * size as i32 + from_x) as usize];
            }
        }
    }
    out
}

/// A 32-bit bitmap, first row on top, and its pixels.
unsafe fn pixel_bitmap(dc: windows_sys::Win32::Graphics::Gdi::HDC, size: usize) -> (isize, *mut u32) {
    use windows_sys::Win32::Graphics::Gdi::{CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};
    let mut info: BITMAPINFO = std::mem::zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = size as i32;
    info.bmiHeader.biHeight = -(size as i32);
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = std::ptr::null_mut();
    let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, 0, 0);
    if bits.is_null() {
        return (0, std::ptr::null_mut());
    }
    (bitmap, bits.cast())
}

/// The small battery, also for the keeper of the charge limit while Pulse is closed.
pub(crate) unsafe fn sign_icon(size: i32, sign: Sign) -> HICON {
    let pixels: Vec<u32> = sign.pixels(size as usize).into_iter().map(|[r, g, b, a]| u32::from_be_bytes([a, r, g, b])).collect();
    icon_of(size as usize, &pixels)
}

unsafe fn tile_icon(size: i32, color: Rgb, art: &Art) -> HICON {
    let size = size as usize;
    let coverage = match art {
        Art::Text(text) => text_coverage(size, text),
        Art::Lines(lines, width) => line_coverage(size, lines, *width),
    };
    icon_of(size, &tile_pixels(size, color, &coverage))
}

unsafe fn icon_of(size: usize, pixels: &[u32]) -> HICON {
    use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    let (picture, bits) = pixel_bitmap(0, size);
    if picture == 0 {
        return 0;
    }
    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, pixels.len());
    let empty = vec![0u8; size.div_ceil(16) * 2 * size];
    let mask = CreateBitmap(size as i32, size as i32, 1, 1, empty.as_ptr().cast());
    let icon = CreateIconIndirect(&ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: picture });
    DeleteObject(mask);
    DeleteObject(picture);
    icon
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_of_explorer_are_recognised() {
        let exe = r"C:\Program Files\Pulse\Pulse.exe";
        assert!(same_file(r"c:\program files\pulse\pulse.exe", exe));
        assert!(same_file(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Pulse\Pulse.exe", exe));
        assert!(!same_file(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Other\Pulse.exe", exe));
        assert!(!same_file(r"D:\Pulse\Pulse.exe", exe));
    }

    /// Shows only the small battery on the taskbar for `PULSE_TRAY_SECONDS`, in all its signs.
    #[test]
    #[ignore]
    fn shows_the_battery_for_a_moment() {
        let seconds: u64 = std::env::var("PULSE_TRAY_SECONDS").ok().and_then(|text| text.parse().ok()).unwrap_or(8);
        start(Arc::new(AtomicBool::new(false)));
        std::thread::sleep(Duration::from_millis(500));
        let signs = [Sign::Resting, Sign::UpToLimit, Sign::ToFull, Sign::Unplugged { limited: true, percent: 62 }, Sign::Asks];
        let show = |sign: Sign| set_battery(Battery { sign: Some(sign), tip: "Pulse battery test".to_owned(), keys: false });
        show(signs[0]);
        let exe = std::env::current_exe().unwrap().display().to_string();
        let entry = (0..20).find_map(|_| {
            std::thread::sleep(Duration::from_millis(300));
            entry_of(&exe)
        });
        println!("entry {entry:?}, promoted {}", entry.as_deref().is_some_and(promote));
        for sign in signs {
            show(sign);
            println!("{sign:?}");
            std::thread::sleep(Duration::from_millis(seconds * 1000 / signs.len() as u64));
        }
        remove();
    }

    #[test]
    fn a_tile_has_round_corners_and_readable_digits() {
        let digits = unsafe { text_coverage(20, "100") };
        let pixels = tile_pixels(20, GREEN, &digits);
        assert_eq!(pixels[0] >> 24, 0);
        assert_eq!(pixels[10 * 20] >> 24, 255);
        let white = pixels.iter().filter(|p| **p == 0xffff_ffff).count();
        assert!((20..200).contains(&white), "{white} white pixels");
        // centred: about as much room above as below and left as right
        let ink: Vec<(usize, usize)> = (0..400).filter(|i| digits[*i] > 0.25).map(|i| (i % 20, i / 20)).collect();
        let room = |values: Vec<usize>| (*values.iter().min().unwrap() as i32, 19 - *values.iter().max().unwrap() as i32);
        let (left, right) = room(ink.iter().map(|p| p.0).collect());
        let (top, bottom) = room(ink.iter().map(|p| p.1).collect());
        assert!((left - right).abs() <= 1 && (top - bottom).abs() <= 1, "{left} {right} {top} {bottom}");
    }

    /// `cargo test draws_a_sheet -- --ignored` writes the tiles to a picture to look at.
    #[test]
    #[ignore]
    fn draws_a_sheet() {
        let arts = [
            (GREEN, Art::Text("98")),
            (GREEN, Art::Text("100")),
            (GREY, Art::Text("0")),
            (BLUE, Art::Text("37")),
            (PURPLE, Art::Text("61")),
            (TEAL, Art::Text("78")),
            (AMBER, Art::Text("74")),
            (RED, Art::Text("88")),
            (GREEN, Art::Lines(LOGO, 0.095)),
            (GREEN, Art::Lines(CHECK, 0.11)),
            (BLUE, Art::Lines(LETTER_I, 0.11)),
            (RED, Art::Lines(EXCLAMATION, 0.11)),
        ];
        let sizes = [16usize, 20, 24, 32];
        let cell = 36;
        let mut sheet = image::RgbaImage::from_pixel((cell * arts.len()) as u32, (cell * sizes.len()) as u32, image::Rgba([32, 32, 36, 255]));
        for (row, size) in sizes.iter().enumerate() {
            for (column, (color, art)) in arts.iter().enumerate() {
                let coverage = match art {
                    Art::Text(text) => unsafe { text_coverage(*size, text) },
                    Art::Lines(lines, width) => line_coverage(*size, lines, *width),
                };
                for (i, p) in tile_pixels(*size, *color, &coverage).into_iter().enumerate() {
                    let alpha = (p >> 24) as f32 / 255.0;
                    let at = sheet.get_pixel_mut((column * cell + 2 + i % size) as u32, (row * cell + 2 + i / size) as u32);
                    for (channel, shift) in [(0, 16), (1, 8), (2, 0)] {
                        at.0[channel] = (at.0[channel] as f32 * (1.0 - alpha) + (p >> shift & 0xff) as f32 * alpha) as u8;
                    }
                }
            }
        }
        sheet.save("shots/tray-tiles.png").unwrap();
    }

    #[test]
    fn the_number_follows_the_setting() {
        let mut snap = Snapshot::default();
        snap.cpu.load = Some(37.4);
        snap.mem.load_pct = 0.0;
        let mut set = UserSettings { tray_icon: true, ..Default::default() };
        set.tray_value = "cpu".to_owned();
        let cpu = look(&snap, &set, None);
        assert_eq!((cpu.text.as_str(), cpu.color), ("37", BLUE));
        assert!(cpu.tip.contains("CPU 37 %"));
        // no GPU that can be read: the processor instead of an empty tile
        set.tray_value = "gpu".to_owned();
        assert_eq!(look(&snap, &set, None).text, "37");
        set.tray_value = "ram".to_owned();
        assert_eq!(look(&snap, &set, None).color, GREY);
        set.tray_icon = false;
        assert!(!look(&snap, &set, None).on);
    }

    #[test]
    fn long_texts_are_cut_between_characters() {
        let mut field = [0xffffu16; 6];
        put(&mut field, "ab\u{1F600}\u{1F600}\u{1F600}");
        assert_eq!(&field[..5], &[97, 98, 0xD83D, 0xDE00, 0]);
    }
}
