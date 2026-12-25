//! Short notification sounds, computed instead of shipped as files, played by the system.

use std::f32::consts::TAU;

use crate::alerts::Level;

const RATE: u32 = 44_100;

/// (frequency ratio, loudness, how fast it dies away)
type Partials = &'static [(f32, f32, f32)];

const SOFT: Partials = &[(1.0, 1.0, 5.0), (2.0, 0.3, 8.0), (3.0, 0.1, 12.0)];
const BELL: Partials = &[(1.0, 1.0, 2.4), (2.0, 0.55, 3.2), (2.76, 0.4, 5.0), (5.4, 0.2, 8.0)];
const BEEP: Partials = &[(1.0, 1.0, 0.0), (3.0, 0.22, 0.0)];

/// One tone mixed into `out`; the ramps at both ends avoid clicks.
fn tone(out: &mut Vec<f32>, at_s: f32, frequency: f32, length_s: f32, partials: Partials) {
    let start = (at_s * RATE as f32) as usize;
    let count = (length_s * RATE as f32) as usize;
    if out.len() < start + count {
        out.resize(start + count, 0.0);
    }
    for i in 0..count {
        let t = i as f32 / RATE as f32;
        let edge = (t / 0.005).min((length_s - t) / 0.03).clamp(0.0, 1.0);
        let value: f32 = partials.iter().map(|(ratio, gain, decay)| (TAU * frequency * ratio * t).sin() * gain * (-decay * t).exp()).sum();
        out[start + i] += value * edge;
    }
}

fn compose(kind: &str, level: Level) -> Vec<f32> {
    let mut out = Vec::new();
    match kind {
        "bell" => {
            let (frequency, strikes) = match level {
                Level::Good => (880.0, 1),
                Level::Info => (660.0, 1),
                Level::Warn => (587.3, 2),
                Level::Bad => (523.3, 3),
            };
            for i in 0..strikes {
                tone(&mut out, i as f32 * 0.42, frequency, 1.5, BELL);
            }
        }
        "alarm" => {
            let rounds = match level {
                Level::Good | Level::Info => 1,
                Level::Warn => 2,
                Level::Bad => 4,
            };
            let pair = if level == Level::Good { [740.0, 988.0] } else { [988.0, 740.0] };
            for round in 0..rounds {
                for (i, frequency) in pair.into_iter().enumerate() {
                    tone(&mut out, (round * 2 + i) as f32 * 0.19, frequency, 0.16, BEEP);
                }
            }
        }
        _ => {
            // rising when it is good news, falling when it is not
            let notes: &[f32] = match level {
                Level::Good => &[523.3, 659.3, 784.0, 1046.5],
                Level::Info => &[659.3, 880.0],
                Level::Warn => &[880.0, 659.3],
                Level::Bad => &[784.0, 622.3, 523.3],
            };
            let repeats = if level == Level::Bad { 2 } else { 1 };
            for round in 0..repeats {
                for (i, note) in notes.iter().enumerate() {
                    tone(&mut out, round as f32 * 0.75 + i as f32 * 0.13, *note, 0.9, SOFT);
                }
            }
        }
    }
    out
}

/// A complete 16-bit mono WAV file in memory.
pub fn wav(kind: &str, level: Level, volume: f32) -> Vec<u8> {
    let samples = compose(kind, level);
    let peak = samples.iter().fold(0.001f32, |m, s| m.max(s.abs()));
    let gain = volume.clamp(0.0, 1.0) * 0.9 / peak * i16::MAX as f32;
    let data = samples.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + data as usize);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes()); // PCM
    file.extend_from_slice(&1u16.to_le_bytes()); // one channel
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * 2).to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes());
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        file.extend_from_slice(&((s * gain) as i16).to_le_bytes());
    }
    file
}

/// Plays it and returns when it is over (a second or two): not for the window thread. The players of
/// PipeWire, PulseAudio and ALSA want a file.
#[cfg(not(windows))]
pub fn play(kind: &str, level: Level, volume: f32) -> bool {
    use crate::sources::linux::told;
    let path = std::env::temp_dir().join(format!("pulse-sound-{}.wav", std::process::id()));
    if std::fs::write(&path, wav(kind, level, volume)).is_err() {
        return false;
    }
    let file = path.display().to_string();
    let played = ["pw-play", "paplay"].iter().any(|player| told(player, &[&file]).is_some()) || told("aplay", &["-q", &file]).is_some();
    let _ = std::fs::remove_file(&path);
    played
}

/// Plays it and returns when it is over (a second or two): not for the window thread.
#[cfg(windows)]
pub fn play(kind: &str, level: Level, volume: f32) -> bool {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
    let file = wav(kind, level, volume);
    unsafe { PlaySoundW(file.as_ptr().cast(), 0, SND_MEMORY | SND_SYNC | SND_NODEFAULT) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_a_clean_wav_file() {
        for kind in ["chime", "bell", "alarm"] {
            for level in [Level::Good, Level::Info, Level::Warn, Level::Bad] {
                let file = wav(kind, level, 1.0);
                let data = u32::from_le_bytes(file[40..44].try_into().unwrap()) as usize;
                assert_eq!(file.len(), 44 + data);
                let samples: Vec<i16> = file[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
                let seconds = samples.len() as f32 / RATE as f32;
                assert!((0.3..3.0).contains(&seconds), "{kind} {level:?}: {seconds} s");
                // loud enough, never clipped, starts and ends in silence
                let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
                assert!((28_000..=29_600).contains(&peak), "{kind} {level:?}: peak {peak}");
                assert!(samples[0].unsigned_abs() < 200 && samples[samples.len() - 1].unsigned_abs() < 400, "{kind} {level:?}: click");
            }
        }
        assert!(wav("chime", Level::Good, 0.0)[44..].iter().all(|b| *b == 0));
    }
}
