//! Records from the microphone with the recorder of the sound system: PipeWire, PulseAudio or ALSA.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use super::{has, names};
use crate::hearing::{Heard, PIECE, RATE};

/// The recorders with what makes them write bare numbers to their output.
fn recorder() -> Option<Child> {
    let rate = RATE.to_string();
    let ways: [(&str, Vec<&str>); 3] = [
        ("parecord", vec!["--raw", "--format=s16le", "--channels=1", "--rate", &rate]),
        ("pw-record", vec!["--format=s16", "--channels=1", "--rate", &rate, "-"]),
        ("arecord", vec!["-q", "-t", "raw", "-f", "S16_LE", "-c", "1", "-r", &rate]),
    ];
    let (program, arguments) = ways.into_iter().find(|(program, _)| has(program))?;
    Command::new(program).args(arguments).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()
}

/// Cards with a microphone, as ALSA lists them.
pub fn microphones() -> Vec<String> {
    names("/dev/snd").into_iter().filter(|name| name.starts_with("pcmC") && name.ends_with('c')).collect()
}

/// Fills `heard` until it is long enough or `stop` is set.
pub fn record(seconds: f32, heard: &Mutex<Heard>, stop: &AtomicBool) -> Result<(), String> {
    let mut recorder = recorder().ok_or("Neither PulseAudio, PipeWire nor ALSA has a recorder here.")?;
    let Some(mut sound) = recorder.stdout.take() else { return Err("The recorder says nothing.".to_owned()) };
    let wanted = (seconds * RATE as f32) as usize;
    let mut piece = [0u8; PIECE * 2];
    let mut result = Ok(());
    while !stop.load(Ordering::Relaxed) && heard.lock().is_ok_and(|heard| heard.samples.len() < wanted) {
        if sound.read_exact(&mut piece).is_err() {
            result = Err("The microphone gives no sound at all.".to_owned());
            break;
        }
        if let Ok(mut heard) = heard.lock() {
            heard.samples.extend(piece.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])));
        }
    }
    let _ = recorder.kill();
    let _ = recorder.wait();
    result
}
