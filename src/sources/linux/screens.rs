//! The screens in use, with what each of them says about itself.

use super::{names, read};
use crate::edid::{Link, Panel};

const CARDS: &str = "/sys/class/drm";

pub fn panels() -> Vec<Panel> {
    names(CARDS).iter().filter_map(|name| panel(name)).collect()
}

/// "card0-eDP-1" is a plug of the first graphics card.
fn panel(name: &str) -> Option<Panel> {
    let (_, plug) = name.split_once('-')?;
    let place = format!("{CARDS}/{name}");
    if read(format!("{place}/status")).as_deref() != Some("connected") {
        return None;
    }
    Panel::parse(&std::fs::read(format!("{place}/edid")).ok()?, link(plug))
}

fn link(plug: &str) -> Link {
    match plug.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-') {
        "eDP" | "LVDS" | "DSI" => Link::Inside,
        "HDMI-A" | "HDMI-B" => Link::Hdmi,
        "DP" => Link::DisplayPort,
        "DVI-D" | "DVI-I" | "DVI-A" => Link::Dvi,
        "VGA" => Link::Vga,
        _ => Link::Other,
    }
}

#[test]
fn plugs_are_told_apart() {
    assert_eq!(["eDP-1", "HDMI-A-2", "DP-1", "DVI-D-1", "Virtual-1"].map(link), [Link::Inside, Link::Hdmi, Link::DisplayPort, Link::Dvi, Link::Other]);
    println!("{:?}", panels());
}
