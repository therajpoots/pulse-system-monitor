//! The USB sockets of a PC: how many there are to reach, and what is plugged into each.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug, Default)]
pub enum Speed {
    /// Keyboards and mice: 1.5 or 12 Mbit/s.
    #[default]
    Slow,
    /// 480 Mbit/s.
    Usb2,
    /// 5 Gbit/s.
    Usb3,
    /// 10 Gbit/s and more.
    Fast,
}

impl Speed {
    pub fn label(self) -> &'static str {
        match self {
            Speed::Slow => "USB, 12 Mbit/s",
            Speed::Usb2 => "USB 2, 480 Mbit/s",
            Speed::Usb3 => "USB 3, 5 Gbit/s",
            Speed::Fast => "USB 3.2, 10 Gbit/s",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Device {
    pub name: String,
    pub speed: Speed,
    /// It could talk faster than it does here.
    pub held_back: bool,
    /// Windows could not start it.
    pub trouble: bool,
}

/// A place where something can be plugged in from outside.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Socket {
    /// Stays the same as long as the PC runs.
    pub key: String,
    pub type_c: bool,
    /// It can do more than USB 2.
    pub fast: bool,
    pub device: Option<Device>,
}

/// What the check of the sockets has seen: each socket keeps what was in it.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub now: Vec<Socket>,
    /// The key of a socket, what was in it, and whether that came during the check.
    pub tried: Vec<(String, Device)>,
}

impl Seen {
    /// Takes in how it is now. True when something new was plugged in.
    pub fn follow(&mut self, now: Vec<Socket>) -> bool {
        let first = self.now.is_empty();
        let mut came = false;
        for socket in &now {
            let Some(device) = &socket.device else { continue };
            let there_before = self.now.iter().any(|old| old.key == socket.key && old.device.is_some());
            match self.tried.iter_mut().find(|(key, _)| *key == socket.key) {
                Some((_, old)) if device.speed > old.speed || old.trouble != device.trouble => *old = device.clone(),
                Some(_) => {}
                None => self.tried.push((socket.key.clone(), device.clone())),
            }
            came |= !first && !there_before;
        }
        self.now = now;
        came
    }

    pub fn device(&self, key: &str) -> Option<&Device> {
        self.tried.iter().find(|(tried, _)| tried == key).map(|(_, device)| device)
    }

    pub fn works(&self, key: &str) -> bool {
        self.device(key).is_some_and(|device| !device.trouble)
    }

    pub fn working(&self) -> usize {
        self.now.iter().filter(|socket| self.works(&socket.key)).count()
    }
}

/// Looks every second for something new, until it is dropped.
pub struct Watch {
    seen: Arc<Mutex<Seen>>,
    stop: Arc<AtomicBool>,
}

impl Watch {
    pub fn start(ctx: &egui::Context) -> Watch {
        let watch = Watch { seen: Default::default(), stop: Default::default() };
        let (seen, stop, ctx) = (Arc::clone(&watch.seen), Arc::clone(&watch.stop), ctx.clone());
        let work = move || {
            while !stop.load(Ordering::Relaxed) {
                let now = crate::sources::plugs::sockets();
                let changed = seen.lock().is_ok_and(|mut seen| {
                    let different = seen.now != now;
                    seen.follow(now) || different
                });
                if changed {
                    ctx.request_repaint();
                }
                std::thread::sleep(Duration::from_millis(900));
            }
        };
        let _ = std::thread::Builder::new().name("sockets".to_owned()).spawn(work);
        watch
    }

    pub fn seen(&self) -> Seen {
        self.seen.lock().map(|seen| seen.clone()).unwrap_or_default()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_remembers_what_was_in_it() {
        let socket = |key: &str, device: Option<Speed>| Socket { key: key.to_owned(), device: device.map(|speed| Device { name: "Stick".into(), speed, ..Device::default() }), ..Socket::default() };
        let mut seen = Seen::default();
        assert!(!seen.follow(vec![socket("1", Some(Speed::Slow)), socket("2", None)]), "what was there from the start is not new");
        assert_eq!(seen.working(), 1);
        assert!(seen.follow(vec![socket("1", None), socket("2", Some(Speed::Usb2))]));
        assert!(!seen.follow(vec![socket("1", None), socket("2", Some(Speed::Usb2))]));
        assert_eq!(seen.working(), 2, "a socket that is empty again has still worked");
        assert!(!seen.follow(vec![socket("1", None), socket("2", Some(Speed::Usb3))]));
        assert_eq!(seen.device("2").unwrap().speed, Speed::Usb3);
    }
}
