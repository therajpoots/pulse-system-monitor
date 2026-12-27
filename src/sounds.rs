//! Sounds for the check of speakers and microphones: one side alone, both, a slide from the lowest to the
//! highest note, and what the microphone has heard. Made here and played by the system, one at a time.

use std::f32::consts::TAU;
use std::sync::Mutex;
use std::time::Instant;

const RATE: u32 = 44_100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Piece {
    Left,
    Right,
    Both,
    /// From 60 Hz to 14 kHz: what is loose begins to rattle somewhere on the way.
    Slide,
    /// What the microphone has recorded.
    Own,
}

/// The lowest and the highest note of the slide.
const LOW: f32 = 60.0;
const HIGH: f32 = 14_000.0;
const SLIDE_S: f32 = 9.0;

/// The note of the slide after so many seconds.
pub fn note_at(seconds: f32) -> f32 {
    LOW * (HIGH / LOW).powf((seconds / SLIDE_S).clamp(0.0, 1.0))
}

struct Playing {
    piece: Piece,
    since: Instant,
    seconds: f32,
    /// How loud it is, for each part of a second.
    loud: Vec<f32>,
    /// The file has to stay where it is as long as the system plays it.
    #[cfg_attr(not(windows), allow(dead_code))]
    file: Vec<u8>,
}

static NOW: Mutex<Option<Playing>> = Mutex::new(None);
/// The loudness is kept for steps of this many seconds.
const STEP_S: f32 = 0.05;

/// A melody of three notes, or the slide: left and right.
fn compose(piece: Piece) -> Vec<(f32, f32)> {
    if piece == Piece::Slide {
        let count = (SLIDE_S * RATE as f32) as usize;
        let mut phase = 0.0f32;
        return (0..count)
            .map(|n| {
                let t = n as f32 / RATE as f32;
                phase = (phase + TAU * note_at(t) / RATE as f32) % TAU;
                let edge = (t / 0.05).min((SLIDE_S - t) / 0.2).clamp(0.0, 1.0);
                // high notes sound louder than they are
                let calm = 1.0 - 0.45 * (t / SLIDE_S);
                let value = phase.sin() * edge * calm * 0.55;
                (value, value)
            })
            .collect();
    }
    const NOTES: [f32; 3] = [523.3, 659.3, 784.0];
    const NOTE_S: f32 = 0.42;
    const TAIL_S: f32 = 0.7;
    let seconds = NOTE_S * NOTES.len() as f32 + TAIL_S;
    let sides = match piece {
        Piece::Left => (1.0, 0.0),
        Piece::Right => (0.0, 1.0),
        _ => (1.0, 1.0),
    };
    (0..(seconds * RATE as f32) as usize)
        .map(|n| {
            let t = n as f32 / RATE as f32;
            let note = |(i, frequency): (usize, &f32)| {
                let since = t - i as f32 * NOTE_S;
                if since < 0.0 {
                    return 0.0;
                }
                let fade = (since / 0.006).min(1.0) * (-4.0 * since).exp();
                ((TAU * frequency * since).sin() + 0.3 * (TAU * frequency * 2.0 * since).sin()) * fade
            };
            let end = ((seconds - t) / 0.05).clamp(0.0, 1.0);
            let value = NOTES.iter().enumerate().map(note).sum::<f32>() * end * 0.5;
            (value * sides.0, value * sides.1)
        })
        .collect()
}

/// A WAV file in memory, 16 bit, two channels.
fn wav(samples: &[(f32, f32)], rate: u32) -> Vec<u8> {
    let data = samples.len() as u32 * 4;
    let mut file = Vec::with_capacity(44 + data as usize);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes());
    file.extend_from_slice(&rate.to_le_bytes());
    file.extend_from_slice(&(rate * 4).to_le_bytes());
    file.extend_from_slice(&4u16.to_le_bytes());
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data.to_le_bytes());
    for (left, right) in samples {
        for side in [left, right] {
            file.extend_from_slice(&((side.clamp(-1.0, 1.0) * 32_000.0) as i16).to_le_bytes());
        }
    }
    file
}

/// How loud a piece is in each step.
pub fn loudness(samples: impl Iterator<Item = f32>, rate: u32) -> Vec<f32> {
    let samples: Vec<f32> = samples.collect();
    let step = ((rate as f32 * STEP_S) as usize).max(1);
    samples.chunks(step).map(|part| part.iter().fold(0.0f32, |peak, value| peak.max(value.abs()))).collect()
}

/// Plays a piece; what played before ends.
pub fn play(piece: Piece) {
    let samples = compose(piece);
    begin(piece, &samples, RATE);
}

/// Plays what was recorded, as loud as it can be without distortion.
pub fn play_own(heard: &[i16], rate: u32) {
    let peak = heard.iter().map(|value| value.unsigned_abs()).max().unwrap_or(0).max(1) as f32;
    let gain = (0.9 * f32::from(i16::MAX) / peak).min(20.0) / f32::from(i16::MAX);
    let samples: Vec<(f32, f32)> = heard.iter().map(|value| f32::from(*value) * gain).map(|value| (value, value)).collect();
    begin(Piece::Own, &samples, rate);
}

fn begin(piece: Piece, samples: &[(f32, f32)], rate: u32) {
    stop();
    let loud = loudness(samples.iter().map(|(left, right)| left.abs().max(right.abs())), rate);
    let playing = Playing { piece, since: Instant::now(), seconds: samples.len() as f32 / rate as f32, loud, file: wav(samples, rate) };
    if let Ok(mut now) = NOW.lock() {
        let playing = now.insert(playing);
        start(&playing.file);
    }
}

#[cfg(windows)]
fn start(file: &[u8]) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // SAFETY: a complete file in memory that stays there until `stop`.
    unsafe { PlaySoundW(file.as_ptr().cast(), 0, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

/// The players of PipeWire, PulseAudio and ALSA want a file.
#[cfg(not(windows))]
fn start(file: &[u8]) {
    use crate::sources::linux::told;
    let path = std::env::temp_dir().join(format!("pulse-check-{}.wav", std::process::id()));
    if std::fs::write(&path, file).is_err() {
        return;
    }
    std::thread::spawn(move || {
        let name = path.display().to_string();
        let played = ["pw-play", "paplay"].iter().any(|player| told(player, &[&name]).is_some());
        if !played {
            let _ = told("aplay", &["-q", &name]);
        }
    });
}

pub fn stop() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Media::Audio::PlaySoundW;
        // SAFETY: no file means silence.
        unsafe { PlaySoundW(std::ptr::null(), 0, 0) };
    }
    if let Ok(mut now) = NOW.lock() {
        *now = None;
    }
}

/// What plays now, since how many seconds, and how loud it is at this moment (0 to 1).
pub fn playing() -> Option<(Piece, f32, f32)> {
    let mut now = NOW.lock().ok()?;
    let playing = now.as_ref()?;
    let since = playing.since.elapsed().as_secs_f32();
    if since > playing.seconds + 0.2 {
        *now = None;
        return None;
    }
    let loud = playing.loud.get((since / STEP_S) as usize).copied().unwrap_or(0.0);
    Some((playing.piece, since, loud.min(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_side_plays_alone() {
        let loudest = |piece: Piece| compose(piece).iter().fold((0.0f32, 0.0f32), |(left, right), (l, r)| (left.max(l.abs()), right.max(r.abs())));
        let (left, right) = loudest(Piece::Left);
        assert!(left > 0.4 && left <= 1.0 && right == 0.0);
        let (left, right) = loudest(Piece::Right);
        assert!(right > 0.4 && left == 0.0);
        let (left, right) = loudest(Piece::Both);
        assert!(left > 0.4 && left == right);
    }

    #[test]
    fn the_slide_goes_from_low_to_high() {
        assert_eq!((note_at(0.0).round(), note_at(SLIDE_S).round()), (LOW, HIGH));
        assert!(note_at(3.0) > 300.0 && note_at(3.0) < 500.0);
        let slide = compose(Piece::Slide);
        assert_eq!(slide.len(), (SLIDE_S * RATE as f32) as usize);
        assert!(slide.iter().all(|(left, right)| left == right && left.abs() < 0.6));
        // how often it crosses zero tells the note
        let crossings = |from: f32| {
            let start = (from * RATE as f32) as usize;
            slide[start..start + RATE as usize / 10].windows(2).filter(|pair| pair[0].0.signum() != pair[1].0.signum()).count() as f32 * 5.0
        };
        assert!((crossings(5.0) / note_at(5.05) - 1.0).abs() < 0.08, "{} {}", crossings(5.0), note_at(5.05));
    }

    #[test]
    fn files_are_whole() {
        let file = wav(&[(0.0, 0.5), (1.0, -1.0)], 16_000);
        assert_eq!((file.len(), &file[..4], u32::from_le_bytes(file[40..44].try_into().unwrap())), (52, &b"RIFF"[..], 8));
        assert_eq!(i16::from_le_bytes([file[50], file[51]]), -32_000);
        assert_eq!(loudness([0.1f32, -0.7, 0.2].into_iter(), 10), [0.1, 0.7, 0.2]);
    }
}
