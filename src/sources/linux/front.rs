//! The program in front. Under X11 every program may ask; Wayland keeps it to itself, except for some
//! desktops that have a command for it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{has, told};
use crate::json::Json;

/// No browser on Linux shows its address bar to other programs.
pub const CAN_SEE_SITES: bool = false;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub program: String,
    pub path: String,
    pub site: String,
    /// Seconds since somebody touched the mouse or the keyboard.
    pub untouched: f32,
    pub held: bool,
}

#[derive(Default)]
pub struct Eyes;

impl Eyes {
    pub fn look(&mut self, _with_sites: bool) -> Option<Seen> {
        let (pid, name) = active()?;
        let path = super::win::process_image_name(pid).unwrap_or_default();
        Some(Seen { program: name, path, untouched: super::sleep::untouched_seconds() as f32, ..Seen::default() })
    }
}

/// What a program is called: here its file already says it.
pub fn title(stem: &str, _path: &str) -> String {
    stem.to_owned()
}

/// Whether some program asks to keep the screen on (a film, a call), as far as it tells systemd. Asked
/// anew after ten seconds.
pub fn screen_is_held() -> bool {
    static SEEN: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.lock() else { return false };
    if let Some((_, held)) = seen.filter(|(at, _)| at.elapsed() < Duration::from_secs(10)) {
        return held;
    }
    let list = told("systemd-inhibit", &["--list", "--no-legend", "--no-pager"]).unwrap_or_default();
    let held = list.lines().any(|line| !line.starts_with("Pulse") && line.contains("idle") && line.trim_end().ends_with("block"));
    *seen = Some((Instant::now(), held));
    held
}

/// Whether this desktop tells which program is in front.
pub fn possible() -> bool {
    way().is_some()
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    X11,
    Hyprland,
    Sway,
}

fn way() -> Option<Way> {
    static WAY: std::sync::OnceLock<Option<Way>> = std::sync::OnceLock::new();
    *WAY.get_or_init(|| match () {
        _ if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() && has("hyprctl") => Some(Way::Hyprland),
        _ if std::env::var_os("SWAYSOCK").is_some() && has("swaymsg") => Some(Way::Sway),
        _ if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_some() && has("xprop") => Some(Way::X11),
        _ => None,
    })
}

fn focused(tree: &Json) -> Option<u32> {
    if tree.get("focused").is_some_and(|f| f.truth() == Some(true)) {
        if let Some(pid) = tree.get("pid").and_then(Json::number) {
            return Some(pid as u32);
        }
    }
    ["nodes", "floating_nodes"].iter().filter_map(|key| tree.get(key)).flat_map(|nodes| nodes.list()).find_map(focused)
}

fn ask() -> Option<u32> {
    match way()? {
        Way::X11 => {
            let root = told("xprop", &["-root", "_NET_ACTIVE_WINDOW"])?;
            let window = root.rsplit(' ').next().filter(|id| id.starts_with("0x") && *id != "0x0")?.to_owned();
            told("xprop", &["-id", &window, "_NET_WM_PID"])?.rsplit("= ").next()?.trim().parse().ok()
        }
        Way::Hyprland => Json::parse(&told("hyprctl", &["activewindow", "-j"])?)?.get("pid").and_then(Json::number).map(|pid| pid as u32),
        Way::Sway => focused(&Json::parse(&told("swaymsg", &["-t", "get_tree"])?)?),
    }
}

/// The program in front with its name, asked at most every two seconds.
pub fn active() -> Option<(u32, String)> {
    static SEEN: Mutex<Option<(Instant, Option<(u32, String)>)>> = Mutex::new(None);
    way()?;
    let mut seen = SEEN.lock().ok()?;
    if let Some((at, answer)) = seen.as_ref() {
        if at.elapsed() < Duration::from_secs(2) {
            return answer.clone();
        }
    }
    let answer = ask().and_then(|pid| Some((pid, super::win::stat_of(pid)?.0)));
    *seen = Some((Instant::now(), answer.clone()));
    answer
}
