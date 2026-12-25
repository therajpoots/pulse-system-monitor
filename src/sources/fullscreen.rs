//! The overlay and the program that fills the screen. Each time a game comes to the front it puts
//! its window above all others, so the overlay is lifted again. In exclusive full screen the game
//! alone owns the picture and Windows draws nothing of another program; only the game's own video
//! settings or Windows' full-screen optimizations change that, so Pulse finds out and says so.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindow, SetWindowPos, GW_HWNDPREV, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE,
};

use super::reg::{self, Key, Value};
use super::win;

/// Where Windows keeps the ticks of the "Compatibility" page of a program.
const LAYERS: &str = r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers";
/// The tick "Disable fullscreen optimizations".
const WORD: &str = "DISABLEDXMAXIMIZEDWINDOWEDMODE";

/// They cover the screen for a moment to cut out a picture or to ask something, and the overlay must
/// not get in their way.
const LEFT_ALONE: [&str; 21] = [
    "snippingtool",
    "screenclippinghost",
    "screensketch",
    "sharex",
    "greenshot",
    "lightshot",
    "flameshot",
    "snipaste",
    "picpick",
    "snagit32",
    "snagiteditor",
    "snagitcapture",
    "lockapp",
    "logonui",
    "consent",
    "explorer",
    "searchhost",
    "searchapp",
    "startmenuexperiencehost",
    "shellexperiencehost",
    "shellhost",
];

/// The program that filled the screen last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Game {
    pub pid: u32,
    pub path: String,
    pub name: String,
    /// It alone owned the picture, so the overlay could not be seen.
    pub exclusive: bool,
    /// Programs of this user for which "Disable fullscreen optimizations" is ticked and that this
    /// game takes it from: itself, or the launcher that started it.
    pub ticked: Vec<String>,
}

#[derive(Default)]
struct Watch {
    game: Option<Game>,
    in_front: bool,
    left_alone: bool,
    looked: Option<Instant>,
    told: Vec<String>,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { game: None, in_front: false, left_alone: false, looked: None, told: Vec::new() });

/// The program that fills the screen, or filled it last.
pub fn last() -> Option<Game> {
    WATCH.lock().ok()?.game.clone()
}

/// Several times a second while the overlay is on: lifts it above the game in front, if that has
/// landed above it. Answers with the window that fills the screen, and with a game that has just been
/// left and had hidden the overlay, once per game.
pub fn watch(overlay: isize) -> (Option<isize>, Option<Game>) {
    let Ok(mut watch) = WATCH.lock() else {
        return (None, None);
    };
    let Some((window, pid)) = win::full_screen_window().filter(|(_, pid)| *pid != std::process::id()) else {
        if !std::mem::take(&mut watch.in_front) {
            return (None, None);
        }
        let hid = watch.game.clone().filter(|game| game.exclusive && !watch.told.contains(&game.path));
        if let Some(game) = &hid {
            watch.told.push(game.path.clone());
        }
        return (None, hid);
    };
    if !watch.in_front || watch.game.as_ref().map(|game| game.pid) != Some(pid) {
        let path = win::process_image_name(pid).unwrap_or_default();
        let name = crate::limits::stem(&path).to_owned();
        watch.left_alone = LEFT_ALONE.contains(&name.to_lowercase().as_str());
        if watch.left_alone {
            watch.in_front = false;
            return (None, None);
        }
        watch.in_front = true;
        watch.looked = None;
        watch.game = Some(Game { pid, path, name, ..Game::default() });
    }
    if is_above(window, overlay) {
        lift(overlay);
    }
    // a game takes a moment to get hold of the screen, and may change its mode while it runs
    if watch.looked.map_or(true, |at| at.elapsed() >= Duration::from_secs(3)) {
        watch.looked = Some(Instant::now());
        if let Some(game) = &mut watch.game {
            let exclusive = match owner_type(window, pid) {
                Some(kind) if kind != UNOWNED => kind == EXCLUSIVE || kind == EXCLUSIVE_GDI,
                _ => game_owns_the_screen() && owned_by_one(window),
            };
            if exclusive && !game.exclusive {
                game.ticked = ticked_for(game.pid, &game.path);
            }
            game.exclusive = exclusive;
        }
    }
    (Some(window), None)
}

/// Whether `window` lies above `other`.
fn is_above(window: isize, other: isize) -> bool {
    let mut next = other;
    for _ in 0..1000 {
        next = unsafe { GetWindow(next, GW_HWNDPREV) };
        if next == 0 || next == window {
            break;
        }
    }
    next == window
}

/// To the top of the windows that are always on top. Neither the focus nor the place changes.
pub fn lift(window: isize) {
    unsafe {
        SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING);
    }
}

/// Windows says that a Direct3D program has asked for the whole screen.
fn game_owns_the_screen() -> bool {
    let mut state = 0;
    unsafe { SHQueryUserNotificationState(&mut state) == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN }
}

/// How a program holds the output of a screen. Windows gives most games that ask for the whole screen
/// only an imitation of it ("emulated"), and shows other windows above them as always.
const UNOWNED: i32 = 0;
const EXCLUSIVE: i32 = 2;
const EXCLUSIVE_GDI: i32 = 3;

#[repr(C)]
struct Ownership {
    process: isize,
    window: isize,
    source: u32,
    adapter: [u32; 2],
    owner: i32,
}

/// Asks the graphics kernel how this program holds the screen its window is on. The handle it needs
/// only allows to ask for a program's name and times, nothing of the game itself can be seen with it.
fn owner_type(window: isize, pid: u32) -> Option<i32> {
    type Query = unsafe extern "system" fn(*mut Ownership) -> i32;
    static QUERY: OnceLock<Option<Query>> = OnceLock::new();
    // older versions of Windows do not have it
    let query = (*QUERY.get_or_init(|| unsafe {
        let library = LoadLibraryW(win::wide("gdi32.dll").as_ptr());
        let found = GetProcAddress(library, b"D3DKMTQueryVidPnExclusiveOwnership\0".as_ptr());
        found.map(|address| std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(address))
    }))?;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process == 0 {
            return None;
        }
        let mut question = Ownership { process, window, source: 0, adapter: [0; 2], owner: UNOWNED };
        let status = query(&mut question);
        CloseHandle(process);
        (status == 0).then_some(question.owner)
    }
}

#[repr(C)]
struct OpenByName {
    device: [u16; 32],
    adapter: u32,
    luid: [u32; 2],
    source: u32,
}

#[repr(C)]
struct Output {
    adapter: u32,
    source: u32,
}

#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTOpenAdapterFromGdiDisplayName(request: *mut OpenByName) -> i32;
    fn D3DKMTCheckVidPnExclusiveOwnership(output: *const Output) -> i32;
    fn D3DKMTCloseAdapter(adapter: *const u32) -> i32;
}

/// Asks the graphics kernel whether one program holds the output of this window's screen for itself.
fn owned_by_one(window: isize) -> bool {
    unsafe {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) == 0 {
            return false;
        }
        let mut request = OpenByName { device: info.szDevice, adapter: 0, luid: [0; 2], source: 0 };
        if D3DKMTOpenAdapterFromGdiDisplayName(&mut request) != 0 {
            return false;
        }
        let answer = D3DKMTCheckVidPnExclusiveOwnership(&Output { adapter: request.adapter, source: request.source });
        D3DKMTCloseAdapter(&request.adapter);
        answer != 0
    }
}

// ---- Windows' full-screen optimizations -----------------------------------------------------

/// Whether the tick of the program file `entry` counts for the game: its own file, or a starter in a
/// folder above it ("live\GAME.exe" for "live\Binaries\Win64\GAME-Shipping.exe").
fn counts_for(entry: &str, game: &str) -> bool {
    let (entry, game) = (entry.to_lowercase(), game.to_lowercase());
    let folder = &entry[..entry.rfind('\\').map_or(0, |at| at + 1)];
    entry == game || (folder.matches('\\').count() >= 2 && game.starts_with(folder))
}

fn has_word(entry: &Value) -> bool {
    entry.text().is_some_and(|text| text.split_whitespace().any(|word| word.eq_ignore_ascii_case(WORD)))
}

/// Entries with the tick that the game takes it from. A program hands its ticks on to those it starts.
fn ticked_for(pid: u32, path: &str) -> Vec<String> {
    let Some(key) = Key::read(reg::USER, LAYERS) else {
        return Vec::new();
    };
    let entries: Vec<String> = key.values().into_iter().filter(|(_, value)| has_word(value)).map(|(name, _)| name).collect();
    if entries.is_empty() {
        return entries;
    }
    let table = win::process_table(&mut Vec::new());
    let mut family = vec![path.to_owned()];
    let mut child = table.iter().find(|row| row.pid == pid);
    while let Some(row) = child.filter(|_| family.len() < 12) {
        // the number of a program that has ended may belong to a younger one by now
        child = table.iter().find(|parent| parent.pid == row.parent_pid && parent.pid != row.pid && parent.created_unix <= row.created_unix);
        family.extend(child.and_then(|parent| win::process_image_name(parent.pid)));
    }
    entries.into_iter().filter(|entry| counts_for(entry, path) || family.iter().any(|member| member.eq_ignore_ascii_case(entry))).collect()
}

/// The entry without the word, nothing when no other tick is left.
fn without_word(entry: &str) -> Option<String> {
    let words: Vec<&str> = entry.split_whitespace().filter(|word| !word.eq_ignore_ascii_case(WORD)).collect();
    words.iter().any(|word| *word != "~").then(|| words.join(" "))
}

/// Unticks "Disable fullscreen optimizations" for these programs of the user. Answers with what stood
/// there, in one line for `put_back`.
pub fn untick(programs: &[String]) -> Result<String, String> {
    let key = Key::write(reg::USER, LAYERS)?;
    let mut before = Vec::new();
    for program in programs {
        let Some(old) = key.text(program) else {
            continue;
        };
        match without_word(&old) {
            Some(rest) => key.set(program, &Value::Text(rest))?,
            None => key.remove(program)?,
        }
        before.push(program.clone());
        before.push(old);
    }
    if let Ok(mut watch) = WATCH.lock() {
        if let Some(game) = &mut watch.game {
            game.ticked.clear();
        }
    }
    Ok(before.join("|"))
}

/// Gives the programs back the ticks they had; a "|" is in no path and in no tick.
pub fn put_back(before: &str) -> Result<(), String> {
    let key = Key::write(reg::USER, LAYERS)?;
    let parts: Vec<&str> = before.split('|').collect();
    for pair in parts.chunks_exact(2) {
        key.set(pair[0], &Value::Text(pair[1].to_owned()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_counts_for_the_game_and_what_the_starter_starts() {
        let game = r"D:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe";
        assert!(counts_for(r"D:\Riot Games\VALORANT\live\VALORANT.exe", game));
        assert!(counts_for(&game.to_uppercase(), game));
        assert!(!counts_for(r"D:\Riot Games\Riot Client\RiotClientServices.exe", game));
        assert!(!counts_for(r"D:\setup.exe", game));
        assert!(!counts_for("setup.exe", game));
    }

    #[test]
    fn only_the_one_tick_is_taken_away() {
        let rest = without_word("~ TRANSFORMLEGACYCOLORMANAGED DISABLEDXMAXIMIZEDWINDOWEDMODE RUNASADMIN");
        assert_eq!(rest.as_deref(), Some("~ TRANSFORMLEGACYCOLORMANAGED RUNASADMIN"));
        assert_eq!(without_word("~ DISABLEDXMAXIMIZEDWINDOWEDMODE"), None);
        assert!(has_word(&Value::Text("~ DisableDXMaximizedWindowedMode".to_owned())));
        assert!(!has_word(&Value::Text("~ RUNASADMIN".to_owned())));
    }
}
