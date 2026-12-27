//! The USB sockets, from the folders of the kernel: every connection of a hub has one that tells whether
//! somebody can reach it, which other one belongs to the same socket, and what is in it.

use std::path::Path;

use super::read as line;
use crate::sockets::{Device, Socket, Speed};

const USB: &str = "/sys/bus/usb/devices";

fn device(place: &Path) -> Device {
    let speed: f32 = line(place.join("speed")).and_then(|text| text.parse().ok()).unwrap_or(0.0);
    let name = [line(place.join("manufacturer")), line(place.join("product"))].into_iter().flatten().collect::<Vec<_>>().join(" ");
    Device {
        name: if name.trim().is_empty() { "a device".to_owned() } else { name },
        speed: match speed as u32 {
            10_000.. => Speed::Fast,
            5_000.. => Speed::Usb3,
            480.. => Speed::Usb2,
            _ => Speed::Slow,
        },
        ..Device::default()
    }
}

pub fn sockets() -> Vec<Socket> {
    let mut found: Vec<Socket> = Vec::new();
    let Ok(hubs) = std::fs::read_dir(USB) else { return found };
    for hub in hubs.flatten() {
        let Ok(ports) = std::fs::read_dir(hub.path()) else { continue };
        for port in ports.flatten().filter(|entry| entry.file_name().to_string_lossy().contains("-port")) {
            let place = port.path();
            if line(place.join("connect_type")).as_deref() != Some("hotplug") {
                continue;
            }
            let name = port.file_name().to_string_lossy().into_owned();
            let peer = std::fs::read_link(place.join("peer")).ok().and_then(|peer| peer.file_name().map(|name| name.to_string_lossy().into_owned()));
            let there = Some(place.join("device")).filter(|device| device.exists()).map(|place| device(&place));
            // the two sides of a socket point to each other; the one with the smaller name stands for both
            let key = peer.clone().filter(|peer| *peer < name).unwrap_or(name);
            match found.iter_mut().find(|socket| socket.key == key) {
                Some(socket) => {
                    if there.as_ref().is_some_and(|new| socket.device.as_ref().is_none_or(|old| new.speed > old.speed)) {
                        socket.device = there;
                    }
                }
                None => found.push(Socket { key, type_c: false, fast: peer.is_some(), device: there }),
            }
        }
    }
    found.sort_by(|a, b| a.key.cmp(&b.key));
    found
}

#[test]
fn the_sockets_of_this_pc() {
    println!("{:?}", sockets());
}
