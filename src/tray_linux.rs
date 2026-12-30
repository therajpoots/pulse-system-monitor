//! What the icon next to the clock does on Windows, as far as Linux has a common way for it: messages go
//! to the desktop, a second start of Pulse wakes the first one through a socket, and the end of the
//! session saves everything first. An icon there is none: every desktop has another way for that.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;

use crate::alerts::Level;
use crate::engine::{self, UiCmd};
use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::sources::linux::{has, start as begin, told};
use crate::training::Run;

/// Whether Pulse can live next to the clock without a window.
pub const AVAILABLE: bool = false;

/// What the icon would show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look;

pub fn look(_snap: &Snapshot, _set: &UserSettings, _run: Option<&Run>) -> Look {
    Look
}

pub fn set(_look: Look) {}

/// What a second icon would show: what the charging does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub sign: Option<crate::charge_sign::Sign>,
    pub tip: String,
    pub keys: bool,
}

pub fn set_battery(_battery: Battery) {}

pub fn keys_taken() -> bool {
    false
}

/// The question for the password comes to the front by itself.
pub fn come_to_front() -> Option<(isize, isize)> {
    None
}

pub fn give_back(_window: isize) {}

pub fn screen_off() {}

/// Where a second start knocks.
fn door() -> PathBuf {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(std::env::temp_dir);
    folder.join(format!("pulse-{}.sock", unsafe { libc::getuid() }))
}

/// Listens for a second start, and for the end of the session.
pub fn start(_hotkey: Arc<AtomicBool>) {
    // one that was left behind; only one Pulse runs at a time
    let _ = std::fs::remove_file(door());
    if let Ok(listener) = UnixListener::bind(door()) {
        let _ = std::thread::Builder::new().name("second start".to_owned()).stack_size(128 << 10).spawn(move || {
            for knock in listener.incoming().flatten() {
                let mut word = String::new();
                let _ = knock.take(16).read_to_string(&mut word);
                let command = match word.trim() {
                    "show" => UiCmd::Show,
                    "quit" => UiCmd::Quit,
                    _ => continue,
                };
                if let Some(services) = engine::get() {
                    services.send(command);
                }
            }
        });
    }
    hear_the_end();
}

/// The pipe through which a signal wakes its thread: a handler may do next to nothing itself.
static BELL: AtomicI32 = AtomicI32::new(-1);

extern "C" fn ring(_signal: i32) {
    let bell = BELL.load(Ordering::Relaxed);
    if bell >= 0 {
        unsafe { libc::write(bell, [1u8].as_ptr().cast(), 1) };
    }
}

/// The desktop ends programs with SIGTERM when the user logs out, a terminal with SIGINT or SIGHUP.
fn hear_the_end() {
    let mut ends = [0i32; 2];
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return;
    }
    BELL.store(ends[1], Ordering::Relaxed);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe { libc::signal(signal, ring as extern "C" fn(i32) as libc::sighandler_t) };
    }
    let _ = std::thread::Builder::new().name("end of the session".to_owned()).stack_size(256 << 10).spawn(move || {
        let mut one = [0u8; 1];
        while unsafe { libc::read(ends[0], one.as_mut_ptr().cast(), 1) } < 1 {}
        if let Some(services) = engine::get() {
            services.save_all();
        }
        crate::limits::finish();
        crate::batteryrest::finish();
        crate::sources::command::wake(true);
        crate::profiles::put_back(&engine::settings(), false);
        remove();
        std::process::exit(0);
    });
}

/// Pulse is closing.
pub fn remove() {
    let _ = std::fs::remove_file(door());
}

/// Called by a second start: wakes the running Pulse, wherever it hides.
pub fn raise_running() -> bool {
    UnixStream::connect(door()).and_then(|mut door| door.write_all(b"show")).is_ok()
}

/// `--quit`: asks the running Pulse to save and quit. False when it is still there after ten seconds.
pub fn quit_running() -> bool {
    let knock = |word: &[u8]| UnixStream::connect(door()).and_then(|mut door| door.write_all(word)).is_ok();
    if !knock(b"quit") {
        return true;
    }
    (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        !door().exists()
    })
}

/// Nobody runs a desktop program as root next to one without those rights.
pub fn ask_to_hand_over() -> Option<u32> {
    None
}

/// Shows a message of the desktop. False when there is no way.
pub fn notify(title: &str, text: &str, level: Level) -> bool {
    let urgency = match level {
        Level::Bad => "critical",
        Level::Warn => "normal",
        Level::Good | Level::Info => "low",
    };
    if has("notify-send") {
        return begin("notify-send", &["--app-name=Pulse", "--icon=utilities-system-monitor", &format!("--urgency={urgency}"), "--", title, text]);
    }
    let quoted = |words: &str| format!("\"{}\"", words.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"));
    let words = ["call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications", "--method", "org.freedesktop.Notifications.Notify"];
    let (title, text) = (quoted(title), quoted(text));
    let message = ["\"Pulse\"", "0", "\"utilities-system-monitor\"", &title, &text, "[]", "{}", "-1"];
    told("gdbus", &[&words[..], &message[..]].concat()).is_some()
}
