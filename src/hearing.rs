//! A few seconds from the microphone, for the check of it. Nothing is written to the disk: what was heard stays
//! in the memory until the next recording or the end of the check.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const RATE: u32 = 16_000;
/// Each piece holds a twentieth of a second.
pub const PIECE: usize = RATE as usize / 20;

#[derive(Default)]
pub struct Heard {
    pub samples: Vec<i16>,
    pub done: bool,
    pub error: Option<String>,
}

impl Heard {
    /// The loudest part, 0 to 1.
    pub fn peak(&self) -> f32 {
        f32::from(self.samples.iter().map(|value| value.unsigned_abs()).max().unwrap_or(0).min(i16::MAX as u16) as i16) / f32::from(i16::MAX)
    }
}

/// A recording on its way or finished.
#[derive(Clone)]
pub struct Recording {
    pub heard: Arc<Mutex<Heard>>,
    stop: Arc<AtomicBool>,
}

impl Recording {
    pub fn start(seconds: f32) -> Recording {
        let recording = Recording { heard: Default::default(), stop: Default::default() };
        let (heard, stop) = (Arc::clone(&recording.heard), Arc::clone(&recording.stop));
        let work = move || {
            let error = crate::sources::hear::record(seconds, &heard, &stop).err();
            if let Ok(mut heard) = heard.lock() {
                heard.error = error;
                heard.done = true;
            }
        };
        let _ = std::thread::Builder::new().name("microphone check".to_owned()).spawn(work);
        recording
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_is_told() {
        let mut heard = Heard { samples: vec![0; 2000], ..Heard::default() };
        assert_eq!(heard.peak(), 0.0);
        heard.samples.extend((0..2000).map(|n| if n % 2 == 0 { 16_000 } else { -16_000 }));
        assert!((heard.peak() - 0.488).abs() < 0.01);
    }
}
