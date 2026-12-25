//! Made-up frames for looking at the FPS page without administrator rights and without a game. Only
//! part of test builds (`--features samples`), never of the program people get.

use super::{etw, win};

/// One second on the clock of the frames.
const S: f64 = 10_000_000.0;
const PAST_S: f64 = 70.0;

struct Part {
    pid: u32,
    fps: f64,
    pace: String,
    next: i64,
    /// The last moment it draws at, for a program that gets minimised.
    stop: i64,
    dice: u64,
}

impl Part {
    fn play(&mut self, until: i64) {
        let until = until.min(self.stop);
        while self.next < until {
            etw::pretend(self.pid, self.next);
            self.next += self.wait() as i64;
        }
    }

    /// Time to the next frame.
    fn wait(&mut self) -> f64 {
        self.dice = self.dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let chance = (self.dice >> 33) as f64 / (1u64 << 31) as f64;
        let usual = S / self.fps;
        let seconds = self.next as f64 / S;
        match self.pace.as_str() {
            "idle" => usual * (0.5 + chance),
            "bursts" if seconds as i64 % 7 == 3 => 4.0 * S,
            "even" => usual * (0.985 + 0.03 * chance),
            "rough" if chance > 0.985 => usual * 4.5,
            "rough" => usual * (0.75 + 0.5 * chance),
            _ if chance > 0.9992 => usual * 4.0,
            _ => usual * (1.0 + 0.14 * (seconds / 5.0).sin()) * (0.94 + 0.12 * chance),
        }
    }
}

/// Starts the play when `PULSE_SAMPLE_FPS` names programs: "name:fps:even|game|rough|bursts|idle|stops;…"
/// ("stops" draws like a game for twelve seconds and is minimised then).
pub fn start() -> bool {
    let Ok(wanted) = std::env::var("PULSE_SAMPLE_FPS") else {
        return false;
    };
    let rows = win::process_table(&mut Vec::new());
    let now = etw::clock();
    let mut parts: Vec<Part> = Vec::new();
    for (at, text) in wanted.split(';').enumerate() {
        let words: Vec<&str> = text.split(':').map(str::trim).collect();
        let [name, fps, pace] = words[..] else {
            continue;
        };
        let pid = rows.iter().find(|row| row.name.eq_ignore_ascii_case(name)).map_or(990_101 + at as u32, |row| row.pid);
        let fps = fps.parse().unwrap_or(60.0f64).max(0.05);
        let stop = if pace == "stops" { now + (12.0 * S) as i64 } else { i64::MAX };
        parts.push(Part { pid, fps, pace: pace.to_owned(), next: now - (PAST_S * S) as i64, stop, dice: 7 + at as u64 * 1_000_003 });
    }
    for part in &mut parts {
        part.play(now);
    }
    std::thread::Builder::new()
        .name("sample-frames".into())
        .spawn(move || loop {
            for part in &mut parts {
                part.play(etw::clock());
            }
            std::thread::sleep(std::time::Duration::from_millis(80));
        })
        .is_ok()
}
