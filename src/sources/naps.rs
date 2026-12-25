//! A pause that ends by itself, and ending a program to start it once more: the same on every system.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::command::Start;
use super::{proc, win};

struct Nap {
    pid: u32,
    started: f64,
    until: Instant,
}

static NAPS: Mutex<Vec<Nap>> = Mutex::new(Vec::new());

/// The process is paused; it goes on by itself after this time, or when Pulse ends.
pub fn nap(pid: u32, started: f64, seconds: u64) {
    if let Ok(mut naps) = NAPS.lock() {
        naps.retain(|nap| nap.pid != pid);
        naps.push(Nap { pid, started, until: Instant::now() + Duration::from_secs(seconds) });
    }
}

/// Somebody else decides about this process now.
pub fn forget_nap(pid: u32) {
    if let Ok(mut naps) = NAPS.lock() {
        naps.retain(|nap| nap.pid != pid);
    }
}

/// Lets those go on whose time is over; all of them when Pulse ends.
pub fn wake(all: bool) {
    let now = Instant::now();
    let due: Vec<Nap> = match NAPS.lock() {
        Ok(mut naps) => {
            let (due, rest) = std::mem::take(&mut *naps).into_iter().partition(|nap| all || nap.until <= now);
            *naps = rest;
            due
        }
        Err(_) => return,
    };
    for nap in due {
        if proc::still_runs(nap.pid, nap.started) {
            let _ = proc::resume(nap.pid);
        }
    }
}

/// Ends the given processes and starts the programs again they were started as. One with a window is
/// asked to close and may take its time; when it stays open nothing happens to it.
pub fn restart(members: &[(u32, f64, String)], roots: &[u32], raise: Option<isize>) -> Result<(), String> {
    let mut starts = Vec::new();
    for (pid, _, name) in members.iter().filter(|(pid, ..)| roots.contains(pid)) {
        starts.push(Start::of(*pid, name)?);
    }
    if starts.is_empty() {
        return Err("It has already ended.".to_owned());
    }
    let pids: Vec<u32> = members.iter().map(|(pid, ..)| *pid).collect();
    let running = || members.iter().any(|(pid, started, _)| proc::still_runs(*pid, *started));
    let wait = |seconds: u64| {
        let since = Instant::now();
        while running() && since.elapsed() < Duration::from_secs(seconds) {
            std::thread::sleep(Duration::from_millis(100));
        }
        !running()
    };
    if win::ask_to_close(&pids) > 0 {
        if !wait(20) {
            return Err("It is still open. Look whether it asks you something, for example to save; nothing was ended.".to_owned());
        }
    } else {
        for (pid, started, name) in members {
            if proc::still_runs(*pid, *started) {
                proc::end(*pid, name)?;
            }
        }
        if !wait(5) {
            return Err("It did not end within 5 seconds.".to_owned());
        }
    }
    for start in &starts {
        match raise {
            Some(owner) => {
                if let Err(why) = start.go_as_administrator(owner) {
                    // without the rights is better than not at all
                    start.go()?;
                    return Err(format!("{why} It runs again as before."));
                }
            }
            None => start.go()?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn naps_are_forgotten() {
        nap(4_000_001, 0.0, 3600);
        assert!(NAPS.lock().unwrap().iter().any(|n| n.pid == 4_000_001));
        forget_nap(4_000_001);
        assert!(!NAPS.lock().unwrap().iter().any(|n| n.pid == 4_000_001));
    }
}
