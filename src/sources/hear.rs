//! Records a few seconds from the microphone, for the check of it. Nothing is written to the disk: what was
//! heard stays in the memory until the next recording or the end of the check.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows_sys::Win32::Media::Audio::{
    waveInAddBuffer, waveInClose, waveInGetDevCapsW, waveInGetErrorTextW, waveInGetNumDevs, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader, CALLBACK_NULL, HWAVEIN, WAVEFORMATEX, WAVEHDR,
    WAVEINCAPSW, WAVE_FORMAT_PCM, WAVE_MAPPER, WHDR_DONE,
};

use crate::hearing::{Heard, PIECE, RATE};

const PIECES: usize = 8;

/// The microphones of this PC, by name.
pub fn microphones() -> Vec<String> {
    // SAFETY: room for one description.
    (0..unsafe { waveInGetNumDevs() })
        .filter_map(|n| unsafe {
            let mut told: WAVEINCAPSW = std::mem::zeroed();
            (waveInGetDevCapsW(n as usize, &mut told, std::mem::size_of::<WAVEINCAPSW>() as u32) == 0).then(|| {
                let name = told.szPname;
                let length = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
                String::from_utf16_lossy(&name[..length])
            })
        })
        .collect()
}

fn check(code: u32) -> Result<(), String> {
    if code == 0 {
        return Ok(());
    }
    let mut words = [0u16; 256];
    // SAFETY: the room is as large as stated.
    unsafe { waveInGetErrorTextW(code, words.as_mut_ptr(), words.len() as u32) };
    let length = words.iter().position(|unit| *unit == 0).unwrap_or(0);
    Err(if length == 0 { format!("Windows did not open the microphone ({code}).") } else { String::from_utf16_lossy(&words[..length]) })
}

/// Fills `heard` until it is long enough or `stop` is set.
pub fn record(seconds: f32, heard: &Mutex<Heard>, stop: &AtomicBool) -> Result<(), String> {
    let format = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 1, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
    let wanted = (seconds * RATE as f32) as usize;
    let mut device: HWAVEIN = 0;
    // SAFETY: the pieces and their descriptions stay where they are until the device is closed.
    unsafe {
        check(waveInOpen(&mut device, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL))?;
        let size = std::mem::size_of::<WAVEHDR>() as u32;
        let mut pieces = vec![[0i16; PIECE]; PIECES];
        let mut heads: Vec<WAVEHDR> = pieces
            .iter_mut()
            .map(|piece| {
                let mut head: WAVEHDR = std::mem::zeroed();
                head.lpData = piece.as_mut_ptr().cast();
                head.dwBufferLength = (PIECE * 2) as u32;
                head
            })
            .collect();
        let mut result = Ok(());
        for head in &mut heads {
            result = result.and(check(waveInPrepareHeader(device, head, size))).and_then(|()| check(waveInAddBuffer(device, head, size)));
        }
        result = result.and_then(|()| check(waveInStart(device)));
        let mut next = 0;
        let mut waited = 0;
        while result.is_ok() && !stop.load(Ordering::Relaxed) && heard.lock().is_ok_and(|heard| heard.samples.len() < wanted) {
            // written by the system from outside
            let flags = std::ptr::read_volatile(std::ptr::addr_of!(heads[next].dwFlags));
            if flags & WHDR_DONE == 0 {
                waited += 1;
                // a device that gives nothing for two seconds never will
                if waited > 200 {
                    result = Err("The microphone gives no sound at all.".to_owned());
                }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            waited = 0;
            let count = (heads[next].dwBytesRecorded as usize / 2).min(PIECE);
            if let Ok(mut heard) = heard.lock() {
                heard.samples.extend_from_slice(&pieces[next][..count]);
            }
            result = check(waveInAddBuffer(device, &mut heads[next], size));
            next = (next + 1) % PIECES;
        }
        waveInReset(device);
        for head in &mut heads {
            waveInUnprepareHeader(device, head, size);
        }
        waveInClose(device);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only names; no microphone is opened.
    #[test]
    fn microphones_have_names() {
        let names = microphones();
        println!("{} microphones", names.len());
        assert!(names.iter().all(|name| !name.is_empty()));
    }
}
