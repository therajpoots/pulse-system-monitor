//! A small second run of the program file. It holds what only an administrator may hold: the charge
//! limit of the battery, the speed of the fans and the clock of the graphics card. Windows asks the user
//! when it starts. It outlives
//! Pulse, so that the limit goes on while Pulse is closed; then the small battery next to the clock is
//! its icon, and the keys of the limit are heard here. It ends when Pulse is closed and nothing is left
//! to hold; until then it waits, so that switching the limit on again needs no second question.
//!
//! Its window is never shown. The title says how things stand, for every program to read; orders come
//! as one registered message. No order can do harm, whoever sends it: levels are fitted to the laptop,
//! a fan speed is only a least one, and "leave" puts everything back to normal.

use std::cell::{Cell, RefCell};
use std::ptr::null;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Power::RegisterPowerSettingNotification;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::charge::{self, Plan};
use super::{clocks, fans};
use super::firmware::{ACCESS_DENIED, NOT_SUPPORTED};
use super::win::wide;
use crate::charge_sign::Sign;
use crate::tray;

const CLASS: &str = "PulseKeeper";
/// Goes up when an order or the words of the title change their meaning.
const VERSION: u32 = 1;

const INVALID: u32 = 87;
const TIMED_OUT: u32 = 1460;

/// How things stand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub charge: Option<charge::State>,
    pub fans: Option<fans::State>,
    /// Turns per minute of the laptop's own fans, as asked for last.
    pub turns: Option<[u16; 2]>,
    /// The highest clock of the graphics card.
    pub clock: Option<clocks::State>,
    /// One of a version before 0.8, which does not know the order for the clock.
    pub old: bool,
}

impl State {
    fn title(&self) -> String {
        let mut title = format!("Pulse keeper {VERSION}{}", if self.old { "" } else { "|can clock" });
        if let Some(charge) = &self.charge {
            title += &format!("|charge {}", charge.text());
        }
        if let Some(fans) = &self.fans {
            title += &format!("|fans {}", fans.text());
        }
        if let Some([first, second]) = self.turns {
            title += &format!("|turns {first} {second}");
        }
        if let Some(clock) = &self.clock {
            title += &format!("|clock {}", clock.text());
        }
        title
    }

    fn parse(title: &str) -> Option<State> {
        let mut parts = title.split('|');
        if parts.next()? != format!("Pulse keeper {VERSION}") {
            return None;
        }
        let mut state = State { old: true, ..State::default() };
        for (name, text) in parts.filter_map(|part| part.split_once(' ')) {
            match name {
                "charge" => state.charge = charge::State::parse(text),
                "fans" => state.fans = fans::State::parse(text),
                "clock" => state.clock = clocks::State::parse(text),
                "can" => state.old = !text.split(' ').any(|word| word == "clock"),
                "turns" => state.turns = text.split_once(' ').and_then(|(first, second)| Some([first.parse().ok()?, second.parse().ok()?])),
                _ => {}
            }
        }
        Some(state)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    /// Puts everything back to normal and ends. Every version understands it.
    Leave,
    Limit(Plan),
    NoLimit,
    /// Charge to 100 % once.
    Full(bool),
    /// The least speed in percent; 0 = left to the firmware.
    Fans(u8),
    /// Pulse is there, or about to go; then the keeper hears the keys of the limit, if they are wanted.
    Pulse { there: bool, keys: bool },
    /// Read how fast the laptop's own fans turn.
    Turns,
    /// The highest clock of the graphics card in MHz; 0 = left to the driver.
    Clock(u16),
}

impl Order {
    fn number(self) -> usize {
        let (kind, first, second) = match self {
            Order::Leave => (1, 0, 0),
            Order::Limit(plan) => (2, plan.limit, plan.resume),
            Order::NoLimit => (3, 0, 0),
            Order::Full(on) => (4, on as u8, 0),
            Order::Fans(least) => (5, least, 0),
            Order::Pulse { there, keys } => (6, there as u8, !keys as u8),
            Order::Turns => (7, 0, 0),
            Order::Clock(mhz) => (8, mhz as u8, (mhz >> 8) as u8),
        };
        kind | (first as usize) << 8 | (second as usize) << 16
    }

    fn read(number: usize) -> Option<Order> {
        let byte = |at: u32| (number >> (at * 8)) as u8;
        match byte(0) {
            1 => Some(Order::Leave),
            2 => Some(Order::Limit(Plan { limit: byte(1), resume: byte(2) })),
            3 => Some(Order::NoLimit),
            4 => Some(Order::Full(byte(1) != 0)),
            5 => Some(Order::Fans(byte(1))),
            6 => Some(Order::Pulse { there: byte(1) != 0, keys: byte(2) == 0 }),
            7 => Some(Order::Turns),
            8 => Some(Order::Clock(u16::from_le_bytes([byte(1), byte(2)]))),
            _ => None,
        }
    }
}

fn order_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    tray::message_id(&ID, "Pulse.Keeper")
}

// ---- what Pulse uses ----------------------------------------------------------------------

fn window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(wide(CLASS).as_ptr(), null()) };
    (hwnd != 0).then_some(hwnd)
}

/// How things stand; None when no keeper of this version runs. Costs nothing: Windows hands out the
/// title without waking the other program.
pub fn state() -> Option<State> {
    let mut title = [0u16; 200];
    let length = unsafe { GetWindowTextW(window()?, title.as_mut_ptr(), title.len() as i32) };
    State::parse(&String::from_utf16_lossy(&title[..length as usize]))
}

/// False when no keeper runs.
pub fn send(order: Order) -> bool {
    window().is_some_and(|hwnd| unsafe { PostMessageW(hwnd, order_message(), order.number(), 0) != 0 })
}

/// Starts the keeper, or tells the running one what is wanted. It gets the rights of this program.
pub fn start(plan: Option<Plan>, least: u8, clock: u16) -> Result<(), u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let wait = |limit: Duration, over: &mut dyn FnMut() -> bool| {
        let begun = Instant::now();
        while !over() {
            if begun.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    };
    if state().is_some_and(|state| !state.old || clock == 0) {
        let limit = plan.map(|plan| send(Order::Limit(plan)));
        let fans = (least > 0).then(|| send(Order::Fans(least)));
        let clock = (clock > 0).then(|| send(Order::Clock(clock)));
        return if [limit, fans, clock].contains(&Some(false)) { Err(TIMED_OUT) } else { Ok(()) };
    }
    // one of another version makes room
    if send(Order::Leave) && !wait(Duration::from_secs(8), &mut || window().is_none()) {
        return Err(TIMED_OUT);
    }
    let (limit, resume) = plan.map_or((0, 0), |plan| (plan.limit, plan.resume));
    let exe = std::env::current_exe().map_err(|_| INVALID)?;
    let mut command = std::process::Command::new(exe);
    command.arg("--keeper").args([limit, resume, least].map(|number| number.to_string())).arg(clock.to_string()).creation_flags(CREATE_NO_WINDOW);
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if let Some(folder) = std::env::var_os("SystemRoot") {
        // it must not keep the folder of Pulse in use
        command.current_dir(folder);
    }
    let mut child = command.spawn().map_err(|e| e.raw_os_error().unwrap_or(INVALID as i32) as u32)?;
    let mut ended = None;
    let there = wait(Duration::from_secs(12), &mut || {
        ended = child.try_wait().ok().flatten();
        ended.is_some() || state().is_some()
    });
    match ended.and_then(|status| status.code()) {
        Some(0) => Ok(()),
        Some(code) => Err(code as u32),
        None if there => Ok(()),
        None => Err(TIMED_OUT),
    }
}

// ---- the keeper itself --------------------------------------------------------------------

/// `--keeper <limit> <resume> <least fan speed> <highest clock>`; 0 = not wanted. Returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let small = |arg: &String| arg.parse::<u8>().ok();
    let [limit, resume, least, clock] = args else { return INVALID as i32 };
    let (Some(limit), Some(resume), Some(least), Ok(clock)) = (small(limit), small(resume), small(least), clock.parse::<u16>()) else { return INVALID as i32 };
    if limit == 0 && least == 0 && clock == 0 {
        return INVALID as i32;
    }
    if window().is_some() {
        return 0;
    }
    let mut keeper = Keeper {
        charge: (limit > 0).then(|| charge::Watch::new(Plan { limit, resume })),
        fans: (least > 0).then(|| fans::Watch::new(least)),
        clock: (clock > 0).then(|| clocks::Watch::new(clock)),
        pulse: true,
        ..Keeper::default()
    };
    // what fails at once is told to the user instead of being kept; the firmware is busy now and then
    let mut error = keeper.first_look();
    for _ in 0..2 {
        if matches!(error, 0 | ACCESS_DENIED | NOT_SUPPORTED) {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
        error = keeper.first_look();
    }
    if error != 0 {
        keeper.leave();
        return error as i32;
    }
    KEEPER.with(|slot| *slot.borrow_mut() = keeper);
    let result = unsafe { live() };
    KEEPER.with(|slot| slot.borrow_mut().leave());
    result.map_or_else(|code| code as i32, |()| 0)
}

#[derive(Default)]
struct Keeper {
    charge: Option<charge::Watch>,
    fans: Option<fans::Watch>,
    clock: Option<clocks::Watch>,
    /// Pulse runs and shows everything itself.
    pulse: bool,
    alone_since: Option<Instant>,
    turns: Option<[u16; 2]>,
    /// Told to end.
    over: bool,
    /// The user does not want the keys.
    no_keys: bool,
}

impl Keeper {
    /// Pulse may be away for this long, for a restart, before the fans are left to the firmware.
    const ALONE: Duration = Duration::from_secs(30);

    fn idle(&self) -> bool {
        self.over || (self.charge.is_none() && self.fans.is_none() && self.clock.is_none() && !self.pulse)
    }

    /// The code of what does not work. The limit is worth keeping without the fans.
    fn first_look(&mut self) -> u32 {
        self.look(true);
        let state = self.state();
        state.charge.map(|charge| charge.error).or(state.fans.map(|fans| fans.error)).or(state.clock.map(|clock| clock.error)).unwrap_or(INVALID)
    }

    /// `anew`: after a sleep, when the firmware may have forgotten.
    fn look(&mut self, anew: bool) {
        if let Some(charge) = &mut self.charge {
            charge.look(anew);
        }
        if let Some(clock) = self.clock.as_mut().filter(|_| anew) {
            clock.look();
        }
        self.look_at_fans();
    }

    fn look_at_fans(&mut self) {
        if self.alone_since.is_some_and(|since| since.elapsed() > Self::ALONE) {
            self.no_fans();
            self.clock = None;
        }
        if let Some(fans) = &mut self.fans {
            fans.look();
        }
    }

    /// Dropped, they are left to the driver again.
    fn no_fans(&mut self) {
        self.fans = None;
    }

    fn no_limit(&mut self) {
        if let Some(mut charge) = self.charge.take() {
            let _ = charge.end();
        }
    }

    fn leave(&mut self) {
        self.no_fans();
        self.clock = None;
        self.no_limit();
        self.over = true;
    }

    /// A click on the icon or the keys: the limit, or 100 % this once.
    fn turn(&mut self) {
        let full = self.charge.as_ref().is_some_and(|charge| charge.state().full);
        self.obey(Order::Full(!full));
    }

    fn pulse_is(&mut self, there: bool) {
        self.pulse = there;
        self.alone_since = if there { None } else { self.alone_since.or(Some(Instant::now())) };
    }

    fn obey(&mut self, order: Order) {
        match order {
            Order::Leave => self.leave(),
            Order::Limit(plan) => {
                let charge = self.charge.get_or_insert_with(|| charge::Watch::new(plan));
                charge.set(plan);
                charge.look(false);
            }
            Order::NoLimit => self.no_limit(),
            Order::Full(on) => {
                if let Some(charge) = &mut self.charge {
                    charge.full(on);
                    charge.look(false);
                }
            }
            Order::Fans(0) => self.no_fans(),
            Order::Fans(least) => {
                self.fans.get_or_insert_with(|| fans::Watch::new(least)).set(least);
                self.look_at_fans();
            }
            Order::Pulse { there, keys } => {
                self.no_keys = !keys;
                self.pulse_is(there);
            }
            Order::Clock(0) => self.clock = None,
            Order::Clock(mhz) => match &mut self.clock {
                Some(clock) => clock.set(mhz),
                None => self.clock = Some(clocks::Watch::new(mhz)),
            },
            Order::Turns => self.turns = fans::Own::open().and_then(|mut own| own.speeds()).ok(),
        }
    }

    fn state(&self) -> State {
        State { charge: self.charge.as_ref().map(|charge| charge.state()), fans: self.fans.as_ref().map(|fans| fans.state()), turns: self.turns, clock: self.clock.as_ref().map(|clock| clock.state()), old: false }
    }
}

thread_local! {
    static KEEPER: RefCell<Keeper> = RefCell::default();
    /// What the timers are set to, in milliseconds.
    static RHYTHM: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
    /// The icon and what it was drawn from.
    static ICON: Cell<(isize, Option<Sign>)> = const { Cell::new((0, None)) };
    static KEYS: Cell<bool> = const { Cell::new(false) };
    static KEY_TRIES: Cell<u32> = const { Cell::new(0) };
}

const CHARGE_TIMER: usize = 1;
const FANS_TIMER: usize = 2;
const KEYS_TIMER: usize = 3;
const FANS_RHYTHM: u32 = 4_000;
const CALLBACK: u32 = WM_APP + 1;

/// Percent of the battery, a message at every change.
const BATTERY_LEVEL: GUID = GUID { data1: 0xA7AD_8041, data2: 0xB45A, data3: 0x4CAE, data4: [0x87, 0xA3, 0xEE, 0xCB, 0xB4, 0x68, 0xA9, 0xE1] };

unsafe fn live() -> Result<(), u32> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let class = wide(CLASS);
    let module = GetModuleHandleW(null());
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(window_proc);
    wc.hInstance = module;
    wc.lpszClassName = class.as_ptr();
    if RegisterClassExW(&wc) == 0 {
        return Err(GetLastError());
    }
    // a real top-level window: message-only windows are not told about the power supply
    let title = KEEPER.with(|keeper| keeper.borrow().state().title());
    let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), wide(&title).as_ptr(), WS_POPUP, 0, 0, 0, 0, 0, 0, module, null());
    if hwnd == 0 {
        return Err(GetLastError());
    }
    for id in [CALLBACK, order_message(), tray::taskbar_created()] {
        // Pulse and the taskbar have fewer rights than this program
        ChangeWindowMessageFilterEx(hwnd, id, MSGFLT_ALLOW, std::ptr::null_mut());
    }
    const TO_A_WINDOW: u32 = 0;
    RegisterPowerSettingNotification(hwnd, &BATTERY_LEVEL, TO_A_WINDOW);
    tray::dark_menus();
    settle(hwnd);
    super::win::trim_memory();
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Ok(())
}

/// Does something with the keeper and shows afterwards how things stand.
unsafe fn act(hwnd: HWND, what: impl FnOnce(&mut Keeper)) {
    // a menu or a message box may let messages in while something is still going on
    let free = KEEPER.with(|keeper| keeper.try_borrow_mut().map(|mut keeper| what(&mut keeper)).is_ok());
    if free {
        settle(hwnd);
    }
}

unsafe fn settle(hwnd: HWND) {
    let (state, idle, alone, keys, charge_rhythm) = KEEPER.with(|keeper| {
        let mut keeper = keeper.borrow_mut();
        // it may have ended without a word
        if keeper.pulse && FindWindowW(wide(tray::CLASS).as_ptr(), null()) == 0 {
            keeper.pulse_is(false);
        }
        (keeper.state(), keeper.idle(), !keeper.pulse, !keeper.no_keys, keeper.charge.as_ref().and_then(|charge| charge.rhythm()))
    });
    SetWindowTextW(hwnd, wide(&state.title()).as_ptr());
    if idle {
        show_icon(hwnd, None);
        DestroyWindow(hwnd);
        return;
    }
    // with nothing to hold it looks now and then whether Pulse is still there
    let waits = state.charge.is_none() && state.fans.is_none();
    // a clock must not stay when Pulse has gone without a word
    let calm = if state.clock.is_some() { 15_000 } else { 60_000 };
    let wanted = [if waits || state.clock.is_some() { calm } else { charge_rhythm.unwrap_or(0) }, if state.fans.is_some_and(|fans| fans.error != NOT_SUPPORTED) { FANS_RHYTHM } else { 0 }];
    let old = RHYTHM.replace(wanted);
    for (timer, (new, old)) in [CHARGE_TIMER, FANS_TIMER].into_iter().zip(wanted.into_iter().zip(old)) {
        match new {
            _ if new == old => {}
            0 => {
                KillTimer(hwnd, timer);
            }
            new => {
                SetTimer(hwnd, timer, new, None);
            }
        }
    }
    let charge = state.charge.filter(|_| alone);
    take_keys(hwnd, keys && charge.is_some());
    show_icon(hwnd, charge.as_ref());
}

/// What the charging does, as the small battery shows it.
fn sign(charge: &charge::State) -> Sign {
    use charge::Doing;
    match charge.doing {
        Doing::Charging => Sign::UpToLimit,
        Doing::Resting => Sign::Resting,
        Doing::OnBattery => Sign::Unplugged { limited: !charge.full, percent: charge.percent },
        Doing::Full => Sign::ToFull,
        Doing::Trouble => Sign::Asks,
    }
}

/// Ctrl+Win+B, while Pulse is not there to hear it.
unsafe fn take_keys(hwnd: HWND, wanted: bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_CONTROL, MOD_NOREPEAT, MOD_WIN};
    if !wanted {
        KEY_TRIES.set(0);
        if KEYS.replace(false) {
            UnregisterHotKey(hwnd, tray::BATTERY_KEYS);
        }
    } else if !KEYS.get() {
        let ours = RegisterHotKey(hwnd, tray::BATTERY_KEYS, MOD_CONTROL | MOD_WIN | MOD_NOREPEAT, b'B' as u32) != 0;
        KEYS.set(ours);
        // a Pulse on its way out has them for a moment longer
        if !ours && KEY_TRIES.replace(KEY_TRIES.get() + 1) < 8 {
            SetTimer(hwnd, KEYS_TIMER, 1000, None);
        }
    }
}

/// The small battery next to the clock while Pulse is closed; None takes it away.
unsafe fn show_icon(hwnd: HWND, charge: Option<&charge::State>) {
    use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4};
    let mut data = tray::blank(hwnd, tray::BATTERY_ID);
    let (old, drawn) = ICON.get();
    let there = old != 0;
    let Some(charge) = charge else {
        if there {
            Shell_NotifyIconW(NIM_DELETE, &data);
            DestroyIcon(ICON.replace((0, None)).0);
        }
        return;
    };
    let sign = sign(charge);
    if drawn != Some(sign) {
        ICON.set((tray::sign_icon(GetSystemMetrics(SM_CXSMICON).max(16), sign), Some(sign)));
    }
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = CALLBACK;
    data.hIcon = ICON.get().0;
    let click = if charge.full { format!("stop at {} %", charge.plan.limit) } else { "charge to 100 % once".to_owned() };
    let way = if KEYS.get() { "Click or Ctrl+Win+B" } else { "Click" };
    tray::put(&mut data.szTip, &format!("Pulse: {}\n{way}: {click}", charge::sentence(charge)));
    if !there || Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
        Shell_NotifyIconW(NIM_ADD, &data);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
    if there && drawn != Some(sign) {
        DestroyIcon(old);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wparam == FANS_TIMER => act(hwnd, Keeper::look_at_fans),
        WM_TIMER if wparam == KEYS_TIMER => {
            KillTimer(hwnd, KEYS_TIMER);
            act(hwnd, |_| {});
        }
        WM_TIMER => act(hwnd, |keeper| keeper.look(false)),
        WM_POWERBROADCAST => {
            match wparam as u32 {
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => act(hwnd, |keeper| keeper.look(true)),
                PBT_APMPOWERSTATUSCHANGE | PBT_POWERSETTINGCHANGE => act(hwnd, |keeper| keeper.look(false)),
                _ => {}
            }
            return 1;
        }
        WM_QUERYENDSESSION => return 1,
        WM_ENDSESSION => {
            // Windows ends this program right after the answer
            if wparam != 0 {
                KEEPER.with(|keeper| {
                    if let Ok(mut keeper) = keeper.try_borrow_mut() {
                        keeper.no_fans();
                        keeper.clock = None;
                        if let Some(charge) = &mut keeper.charge {
                            charge.at_shutdown();
                        }
                    }
                });
            }
        }
        WM_CLOSE => act(hwnd, Keeper::leave),
        WM_DESTROY => PostQuitMessage(0),
        CALLBACK => {
            match lparam as u32 & 0xffff {
                tray::NIN_SELECT | tray::NIN_KEYSELECT if tray::first_click() => act(hwnd, Keeper::turn),
                WM_CONTEXTMENU => open_menu(hwnd, wparam as u16 as i16 as i32, (wparam >> 16) as u16 as i16 as i32),
                _ => {}
            }
        }
        WM_HOTKEY => act(hwnd, Keeper::turn),
        m if m != 0 && m == order_message() => {
            if let Some(order) = Order::read(wparam) {
                act(hwnd, |keeper| keeper.obey(order));
            }
        }
        m if m != 0 && m == tray::taskbar_created() => {
            DestroyIcon(ICON.replace((0, None)).0);
            act(hwnd, |_| {});
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

unsafe fn open_menu(hwnd: HWND, x: i32, y: i32) {
    const FULL: usize = 1;
    const STOP: usize = 2;
    let Some(charge) = KEEPER.with(|keeper| keeper.try_borrow().ok().and_then(|keeper| keeper.state().charge)) else { return };
    let menu = CreatePopupMenu();
    tray::item(menu, MF_GRAYED, 0, &charge::sentence(&charge));
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    tray::item(menu, if charge.full { MF_CHECKED } else { 0 }, FULL, "Charge to 100 % once");
    tray::item(menu, 0, STOP, "Stop the limit until Pulse runs again");
    SetForegroundWindow(hwnd);
    let picked = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, x, y, hwnd, null()) as usize;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
    match picked {
        FULL => act(hwnd, |keeper| keeper.obey(Order::Full(!charge.full))),
        STOP => act(hwnd, Keeper::no_limit),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_and_titles_survive_the_way() {
        let orders = [
            Order::Leave,
            Order::Limit(Plan { limit: 95, resume: 15 }),
            Order::NoLimit,
            Order::Full(true),
            Order::Full(false),
            Order::Fans(100),
            Order::Fans(0),
            Order::Pulse { there: true, keys: true },
            Order::Pulse { there: false, keys: false },
            Order::Turns,
            Order::Clock(1965),
            Order::Clock(0),
        ];
        for order in orders {
            assert_eq!(Order::read(order.number()), Some(order));
        }
        assert_eq!(Order::read(0), None);
        assert_eq!(Order::read(77), None);

        let charge = charge::State { doing: charge::Doing::Resting, plan: Plan { limit: 50, resume: 45 }, percent: 52, full: false, error: 0 };
        let fans = fans::State { chosen: 60, level: 70, celsius: 81, error: 0 };
        let turns = Some([3100, 2980]);
        let clock = Some(clocks::State { chosen: 1200, error: 0 });
        let all = State { charge: Some(charge), fans: Some(fans), turns, clock, old: false };
        for state in [State::default(), State { charge: Some(charge), ..State::default() }, State { fans: Some(fans), ..State::default() }, State { clock, ..State::default() }, all] {
            let title = state.title();
            assert!(title.len() < 200, "{title}");
            assert_eq!(State::parse(&title), Some(state));
        }
        assert_eq!(State::parse("Pulse keeper 0|charge resting 50 45 52 0 0"), None);
        assert_eq!(State::parse("Something else"), None);
        // the keeper of an earlier version is one that does not know about the clock
        assert_eq!(State::parse("Pulse keeper 1|charge resting 50 45 52 0 0").map(|state| (state.old, state.charge)), Some((true, Some(charge::State { full: false, ..charge }))));
    }

    #[test]
    fn nonsense_does_not_start_it() {
        let run = |args: &[&str]| run(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert_eq!(run(&[]), INVALID as i32);
        assert_eq!(run(&["50", "45"]), INVALID as i32);
        assert_eq!(run(&["50", "45", "0"]), INVALID as i32);
        assert_eq!(run(&["fifty", "45", "0", "0"]), INVALID as i32);
        assert_eq!(run(&["50", "45", "300", "0"]), INVALID as i32);
        assert_eq!(run(&["50", "45", "0", "70000"]), INVALID as i32);
        assert_eq!(run(&["0", "0", "0", "0"]), INVALID as i32);
    }
}
