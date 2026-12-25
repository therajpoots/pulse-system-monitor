//! A day of made-up readings for the pictures of the history page (feature `samples`,
//! `PULSE_SAMPLE_HISTORY`): two long GPU jobs, an hour and a half of a game, a film and office work.

use crate::history::{metric_index, metrics, History};

const DAY: f64 = 86_400.0;
/// The last twenty minutes are kept second by second.
const FINE: f64 = 1200.0;

/// Chance between 0 and 1 that goes over smoothly from one value to the next.
fn drift(t: f64, period: f64, seed: u64) -> f32 {
    let dice = |n: i64| {
        let mut x = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed.wrapping_mul(0xD1B5_4A32_D192_ED03);
        x = (x ^ (x >> 31)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        ((x ^ (x >> 29)) >> 40) as f32 / (1u64 << 24) as f32
    };
    let place = t / period;
    let part = (place - place.floor()) as f32;
    let soft = part * part * (3.0 - 2.0 * part);
    let n = place.floor() as i64;
    dice(n) * (1.0 - soft) + dice(n + 1) * soft
}

struct Moment {
    gpu: f32,
    vram: f32,
    cpu: f32,
    memory: f32,
    down: f32,
    up: f32,
    decode: f32,
    fps: Option<f32>,
}

/// What the PC does `ago` hours before now.
fn moment(t: f64, ago: f64) -> Moment {
    let busy = drift(t, 420.0, 1);
    let quick = drift(t, 25.0, 2);
    // a job looks at its results every 22 minutes: the card rests for a moment
    let job = |vram: f32| {
        let resting = (t / 60.0) % 22.0 < 1.4;
        Moment { gpu: if resting { 38.0 } else { 95.0 + 4.0 * quick }, vram, cpu: 24.0 + 9.0 * busy, memory: 58.0 + 5.0 * busy, down: 0.3, up: 0.2, decode: 0.0, fps: None }
    };
    match ago {
        h if h > 16.6 => job(3.42),
        h if h > 14.8 => Moment { gpu: 2.0 * quick, vram: 0.4, cpu: 3.0 + 3.0 * quick, memory: 34.0, down: 0.1, up: 0.05, decode: 0.0, fps: None },
        h if h > 11.6 => Moment { gpu: 6.0 + 12.0 * quick, vram: 0.9, cpu: 8.0 + 38.0 * busy * quick, memory: 46.0 + 14.0 * busy, down: 1.0 + 60.0 * (busy - 0.55).max(0.0), up: 0.6, decode: 0.0, fps: None },
        h if h > 9.9 => Moment { gpu: 86.0 + 12.0 * quick, vram: 3.1, cpu: 42.0 + 16.0 * quick, memory: 67.0 + 3.0 * busy, down: 1.4, up: 0.7, decode: 0.0, fps: Some(104.0 + 36.0 * busy) },
        h if h > 8.0 => Moment { gpu: 12.0 + 4.0 * quick, vram: 0.8, cpu: 7.0 + 5.0 * quick, memory: 49.0, down: 9.0 + 16.0 * (quick - 0.5).max(0.0), up: 0.3, decode: 21.0 + 6.0 * quick, fps: None },
        h if h > 1.3 => job(3.71),
        _ => Moment { gpu: 4.0 + 10.0 * quick, vram: 0.8, cpu: 9.0 + 24.0 * busy * quick, memory: 52.0 + 6.0 * busy, down: 2.0 + 40.0 * (busy - 0.6).max(0.0), up: 0.5, decode: 0.0, fps: None },
    }
}

/// The day up to `now`; None without the variable.
pub fn day(now: f64) -> Option<History> {
    std::env::var_os("PULSE_SAMPLE_HISTORY")?;
    let keys = [
        "gpu0.load", "gpu0.vram", "gpu0.temp", "gpu0.power", "gpu0.clock", "gpu0.memctrl", "gpu0.compute", "gpu0.decode", "cpu.util", "cpu.freq", "cpu.temp", "cpu.kernel", "mem.pct", "mem.used",
        "net.rx", "net.tx", "disk.busy", "disk.read", "disk.write", "power.gpu", "power.battery", "fps.top", "fps.low", "fps.frametime",
    ]
    .map(|key| metric_index(key).unwrap_or(0));
    let mut history = History::new();
    let (mut card, mut processor) = (52.0f32, 55.0f32);
    let mut t = now - DAY;
    while t < now {
        let step = if now - t > FINE { 10.0 } else { 1.0 };
        let m = moment(t, (now - t) / 3600.0);
        // heat follows the load slowly
        let follow = 1.0 - (-step as f32 / 95.0).exp();
        card += (43.0 + 0.39 * m.gpu + 2.0 * drift(t, 900.0, 5) - card) * follow;
        processor += (46.0 + 0.62 * m.cpu + 0.1 * m.gpu - processor) * follow;
        let watts = 3.5 + 0.318 * m.gpu;
        let disk = drift(t, 40.0, 7) * drift(t, 600.0, 8);
        let given = [
            m.gpu,
            m.vram,
            card,
            watts,
            if m.gpu > 30.0 { 1_440.0 + 190.0 * drift(t, 80.0, 9) } else { 300.0 },
            m.gpu * 0.71,
            if m.gpu > 90.0 && m.fps.is_none() { m.gpu } else { 0.0 },
            m.decode,
            m.cpu,
            2_500.0 + 22.0 * m.cpu + 300.0 * drift(t, 30.0, 10),
            processor,
            m.cpu * 0.22,
            m.memory,
            m.memory * 0.317,
            m.down,
            m.up,
            100.0 * disk * disk,
            420.0 * disk * disk,
            180.0 * disk * disk * drift(t, 90.0, 11),
            watts,
            100.0,
            m.fps.unwrap_or(f32::NAN),
            m.fps.map_or(f32::NAN, |fps| fps * (0.66 + 0.1 * drift(t, 60.0, 12))),
            m.fps.map_or(f32::NAN, |fps| 1000.0 / fps),
        ];
        let mut values = vec![f32::NAN; metrics().len()];
        for (index, value) in keys.iter().zip(given) {
            values[*index] = value;
        }
        history.push(t, &values);
        t += step;
    }
    Some(history)
}
