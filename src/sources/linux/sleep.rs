//! Holding sleep off (`systemd-inhibit`), how long nobody has touched the PC, and putting it to sleep or
//! switching it off (`systemctl`).

use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{has, read, start, told};
use crate::awake::Caps;

/// The program that holds sleep off for as long as its input stays open: when Pulse ends, however that
/// happens, the hold ends too.
static HOLD: Mutex<Option<Child>> = Mutex::new(None);

pub fn hold(on: bool) {
    let Ok(mut held) = HOLD.lock() else { return };
    if on && held.is_none() {
        let started = Command::new("systemd-inhibit")
            .args(["--what=sleep:idle", "--who=Pulse", "--why=A long job is running", "--mode=block", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        *held = started.ok();
    } else if let (false, Some(mut child)) = (on, held.take()) {
        drop(child.stdin.take());
        let _ = child.wait();
    }
}

/// The number in an answer like "(uint64 1234,)".
fn number_in(answer: &str) -> Option<f64> {
    let digits: String = answer.chars().skip_while(|c| *c != ' ').filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Seconds since the last key press or mouse move, as the desktop counts them; an hour when it does not
/// tell. Asked anew after three seconds.
pub fn untouched_seconds() -> f64 {
    static SEEN: Mutex<Option<(Instant, f64)>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.lock() else { return 0.0 };
    if let Some((_, seconds)) = seen.filter(|(at, _)| at.elapsed() < Duration::from_secs(3)) {
        return seconds;
    }
    let seconds = ask_untouched().unwrap_or(3600.0);
    *seen = Some((Instant::now(), seconds));
    seconds
}

fn ask_untouched() -> Option<f64> {
    #[derive(Clone, Copy)]
    enum Way {
        Gnome,
        X11,
        Kde,
    }
    static WAY: OnceLock<Option<Way>> = OnceLock::new();
    let ask = |way: Way| -> Option<f64> {
        let bus = |name: &str, path: &str, method: &str| told("gdbus", &["call", "--session", "--timeout", "1", "--dest", name, "--object-path", path, "--method", method]).and_then(|a| number_in(&a));
        match way {
            Way::Gnome => bus("org.gnome.Mutter.IdleMonitor", "/org/gnome/Mutter/IdleMonitor/Core", "org.gnome.Mutter.IdleMonitor.GetIdletime").map(|ms| ms / 1000.0),
            Way::X11 => told("xprintidle", &[])?.trim().parse::<f64>().ok().map(|ms| ms / 1000.0),
            Way::Kde => bus("org.freedesktop.ScreenSaver", "/ScreenSaver", "org.freedesktop.ScreenSaver.GetSessionIdleTime").map(|ms| ms / 1000.0),
        }
    };
    let way = *WAY.get_or_init(|| [Way::Gnome, Way::X11, Way::Kde].into_iter().find(|way| ask(*way).is_some()));
    ask(way?)
}

/// Asked once: a PC does not learn to sleep while it runs.
pub fn capabilities() -> Caps {
    static CAPS: OnceLock<Caps> = OnceLock::new();
    *CAPS.get_or_init(|| {
        let states = read("/sys/power/state").unwrap_or_default();
        let can = |what: &str, state: &str| {
            let answer = told("busctl", &["call", "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", what]);
            answer.map_or_else(|| states.split(' ').any(|known| known == state), |answer| answer.contains("yes") || answer.contains("challenge"))
        };
        Caps { sleep: can("CanSuspend", "mem"), modern: false, hibernate: can("CanHibernate", "disk") }
    })
}

/// When the desktop puts the PC to sleep by itself: from the socket, on the battery. Only GNOME tells.
pub fn timeouts() -> (Option<u32>, Option<u32>) {
    static SEEN: Mutex<Option<(Instant, (Option<u32>, Option<u32>))>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.lock() else { return (None, None) };
    if let Some((_, known)) = seen.filter(|(at, _)| at.elapsed() < Duration::from_secs(600)) {
        return known;
    }
    let setting = |key: &str| told("gsettings", &["get", "org.gnome.settings-daemon.plugins.power", key]);
    let after = |source: &str| {
        let sleeps = setting(&format!("sleep-inactive-{source}-type"))?.contains("suspend");
        let seconds: u32 = setting(&format!("sleep-inactive-{source}-timeout"))?.rsplit(' ').next()?.parse().ok()?;
        Some(if sleeps { seconds } else { 0 })
    };
    let known = if has("gsettings") { (after("ac"), after("battery")) } else { (None, None) };
    *seen = Some((Instant::now(), known));
    known
}

/// Without force a program that holds the shutdown back is respected.
pub fn shut_down(restart: bool, force: bool) -> Result<(), String> {
    let what = if restart { "reboot" } else { "poweroff" };
    let arguments = [what, "-i"];
    let started = start("systemctl", &arguments[..if force { 2 } else { 1 }]);
    started.then_some(()).ok_or_else(|| "The program systemctl is not there.".to_owned())
}

pub fn suspend(hibernate: bool) {
    start("systemctl", &[if hibernate { "hibernate" } else { "suspend" }]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_the_bus_are_read() {
        assert_eq!(number_in("(uint64 12345,)"), Some(12_345.0));
        assert_eq!(number_in("(uint32 7,)"), Some(7.0));
        assert_eq!(number_in(""), None);
    }

    #[test]
    fn the_hold_can_be_switched() {
        hold(true);
        hold(true);
        hold(false);
        assert!(HOLD.lock().unwrap().is_none());
    }
}
