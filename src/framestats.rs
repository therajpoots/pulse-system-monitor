//! What the moments say at which a program handed over its frames: how many per second, how evenly,
//! and whether it draws all the time as a game does or only when something on it changes.

/// The latest frames of one program.
#[derive(Clone, Debug, Default)]
pub struct Recent {
    /// Up to here every frame is known (unix time).
    pub until: f64,
    /// When each ended (unix time) and how long it took (ms), oldest first.
    pub frames: Vec<(f64, f32)>,
}

/// Units of a stamp per second.
pub const PER_S: i64 = 10_000_000;
/// How far back the record of a program reaches.
pub const SECONDS: usize = 60;
const PER_MS: f64 = PER_S as f64 / 1000.0;
/// A longer gap is a pause of the program, not a slow frame.
const PAUSE_MS: f32 = 2000.0;
/// A frame that took this many times the usual time, and at least this long, is a stutter.
pub const STUTTER: f32 = 2.5;
pub const STUTTER_MS: f32 = 8.0;
/// Columns of the picture of how even the frames are, up to three times the usual time.
const BINS: usize = 36;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pace {
    /// Nothing, or a frame now and then.
    #[default]
    Idle,
    /// Draws for moments: while something in it is scrolled, played or typed.
    Bursts,
    /// Frame after frame without a break, as a game does.
    Steady,
}

#[derive(Clone, Copy, Debug)]
pub struct Second {
    /// 0 when nothing was drawn, NaN when nothing is known of that second.
    pub fps: f32,
    pub stutters: u16,
}

/// The record of a program over the last minute.
#[derive(Clone, Debug, Default)]
pub struct Minute {
    /// End of the newest second in it (unix time).
    pub until: f64,
    pub pace: Pace,
    /// Oldest first.
    pub seconds: Vec<Second>,
    pub frames: usize,
    pub mean_ms: f32,
    pub median_ms: f32,
    /// Only one frame in a hundred (in a thousand) took longer; None with too few frames.
    pub low_1pct_ms: Option<f32>,
    pub low_01pct_ms: Option<f32>,
    pub worst_ms: f32,
    pub stutters: u32,
    /// Share of the frames that took about as long as the usual one.
    pub even: f32,
    /// Share of the frames by their time: column `n` stands for `n * spread_step` ms, the last one
    /// for everything longer.
    pub spread: Vec<f32>,
    pub spread_step: f32,
}

impl Minute {
    /// `stamps` in order of time; the newest second ends at `end`, which is `until` in unix time.
    pub fn of(stamps: &[i64], end: i64, until: f64) -> Self {
        let edge = |back: usize| stamps.partition_point(|stamp| *stamp <= end - back as i64 * PER_S);
        // the time the frame took that ended with this stamp
        let took = |i: usize| ((stamps[i] - stamps[i - 1]) as f64 / PER_MS) as f32;
        let mut seconds = Vec::with_capacity(SECONDS);
        let (mut before, mut from) = (edge(SECONDS + 1), edge(SECONDS));
        for back in (0..SECONDS).rev() {
            let to = edge(back);
            let close = end - back as i64 * PER_S;
            let own = || (from.max(1)..to).map(took).filter(|ms| *ms < PAUSE_MS);
            seconds.push(Second {
                fps: in_second(stamps, from, to, close),
                stutters: match median((before.max(1)..to).map(took).filter(|ms| *ms < PAUSE_MS).collect(), 10) {
                    Some(usual) => own().filter(|ms| *ms > STUTTER * usual && *ms > STUTTER_MS).count() as u16,
                    None => 0,
                },
            });
            (before, from) = (from, to);
        }

        let mut times: Vec<f32> = (edge(SECONDS).max(1)..edge(0)).map(took).filter(|ms| *ms < PAUSE_MS).collect();
        let mut minute = Self { until, pace: pace(stamps, end), stutters: seconds.iter().map(|s| s.stutters as u32).sum(), seconds, ..Self::default() };
        if times.is_empty() {
            return minute;
        }
        let count = times.len();
        minute.frames = count;
        minute.mean_ms = times.iter().sum::<f32>() / count as f32;
        minute.worst_ms = times.iter().copied().fold(0.0, f32::max);
        // the time that only this share of the frames exceeds
        let mut exceeded_by = |share: f32| *times.select_nth_unstable_by(count - ((count as f32 * share).ceil() as usize).clamp(1, count), f32::total_cmp).1;
        minute.low_1pct_ms = (count >= 100).then(|| exceeded_by(0.01));
        minute.low_01pct_ms = (count >= 1000).then(|| exceeded_by(0.001));
        minute.median_ms = exceeded_by(0.5);

        let usual = minute.median_ms.max(0.01);
        let near = (0.15 * usual).max(1.0);
        minute.even = times.iter().filter(|ms| (**ms - usual).abs() <= near).count() as f32 / count as f32;
        minute.spread_step = usual * 3.0 / BINS as f32;
        minute.spread = vec![0.0; BINS + 1];
        for ms in &times {
            minute.spread[((ms / minute.spread_step).round() as usize).min(BINS)] += 1.0 / count as f32;
        }
        minute
    }
}

fn median(mut times: Vec<f32>, least: usize) -> Option<f32> {
    let middle = times.len() / 2;
    (times.len() >= least.max(1)).then(|| *times.select_nth_unstable_by(middle, f32::total_cmp).1)
}

/// Frames per second of the second that ends at `close` and holds `stamps[from..to]`.
fn in_second(stamps: &[i64], from: usize, to: usize, close: i64) -> f32 {
    const REST: i64 = PER_S / 10;
    let per_second = |frames: usize, first: i64, last: i64| (frames as f64 * PER_S as f64 / (last - first).max(1) as f64) as f32;
    if from == 0 {
        // the program came up in this second
        return match (stamps.first(), to.checked_sub(1)) {
            (Some(first), Some(last)) if stamps[last] - first >= REST => per_second(last, *first, stamps[last]),
            _ => f32::NAN,
        };
    }
    if to == from {
        return 0.0;
    }
    let (before, last) = (stamps[from - 1], stamps[to - 1]);
    let next = stamps.get(to).copied().unwrap_or(close);
    if stamps[from] - before < REST && next - last < REST {
        per_second(to - from, before, last)
    } else {
        (to - from) as f32
    }
}

/// How it drew in the ten seconds before `end`.
fn pace(stamps: &[i64], end: i64) -> Pace {
    const FLUENT: i64 = PER_S / 5;
    let Some(first) = stamps.first() else {
        return Pace::Idle;
    };
    let window = (end - first).clamp(2 * PER_S, 10 * PER_S);
    let from = end - window;
    let edge = |at: i64| stamps.partition_point(|stamp| *stamp <= at);
    let drawn: i64 = (edge(from).max(1)..edge(end)).filter(|i| stamps[*i] - stamps[*i - 1] < FLUENT).map(|i| stamps[i] - stamps[i - 1].max(from)).sum();
    match drawn as f64 / window as f64 {
        share if share >= 0.8 => Pace::Steady,
        share if share >= 0.05 => Pace::Bursts,
        _ => Pace::Idle,
    }
}

/// Frames per second in the stretch between two moments, from its stamps in order of time. Measured
/// from frame to frame where they follow each other, counted where the program rested.
pub fn rate(stamps: &[i64], from: i64, to: i64) -> f32 {
    let (Some(first), Some(last)) = (stamps.first(), stamps.last()) else {
        return 0.0;
    };
    let gaps = stamps.len() as i64 - 1;
    if gaps >= 2 {
        let rest = (PER_S / 10).max(3 * (last - first) / gaps);
        if first - from <= rest && to - last <= rest {
            return (gaps as f64 * PER_S as f64 / (last - first).max(1) as f64) as f32;
        }
    }
    (stamps.len() as f64 * PER_S as f64 / (to - from).max(1) as f64) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = PER_S / 1000;

    /// Frames of these lengths, one after the other.
    fn frames(first: i64, lengths: impl IntoIterator<Item = i64>) -> Vec<i64> {
        let mut at = first;
        let mut stamps = vec![at];
        for length in lengths {
            at += length;
            stamps.push(at);
        }
        stamps
    }

    #[test]
    fn a_game_with_even_frames() {
        let stamps = frames(0, std::iter::repeat_n(10 * MS, 6300));
        let minute = Minute::of(&stamps, 63 * PER_S, 1000.0);
        assert_eq!((minute.pace, minute.seconds.len(), minute.stutters), (Pace::Steady, SECONDS, 0));
        assert!(minute.seconds.iter().all(|s| (s.fps - 100.0).abs() < 0.1));
        assert_eq!(minute.frames, 6000);
        assert!((minute.median_ms - 10.0).abs() < 0.01 && minute.even > 0.999);
        assert!((minute.low_1pct_ms.unwrap() - 10.0).abs() < 0.01 && (minute.low_01pct_ms.unwrap() - 10.0).abs() < 0.01);
        assert!((minute.spread[BINS / 3] - 1.0).abs() < 1e-3, "{:?}", minute.spread);
    }

    #[test]
    fn slow_frames_are_found_in_their_second() {
        // every hundredth frame takes 15 ms, one takes 60 ms
        let lengths = (0..7000i64).map(|i| if i == 5000 { 60 * MS } else if i % 100 == 0 { 15 * MS } else { 10 * MS });
        let stamps = frames(0, lengths);
        let end = 65 * PER_S;
        let minute = Minute::of(&stamps, end, 0.0);
        assert_eq!(minute.stutters, 1);
        let at = stamps[5001];
        let second = SECONDS - 1 - ((end - at) / PER_S) as usize;
        assert_eq!(minute.seconds[second].stutters, 1);
        assert!((minute.worst_ms - 60.0).abs() < 0.01);
        assert!((minute.low_1pct_ms.unwrap() - 15.0).abs() < 0.01 || (minute.low_1pct_ms.unwrap() - 10.0).abs() < 0.01);
        assert!((minute.low_01pct_ms.unwrap() - 15.0).abs() < 0.01);
    }

    #[test]
    fn a_program_that_draws_now_and_then_is_no_game() {
        let stamps = frames(0, std::iter::repeat_n(1000 * MS, 70));
        let minute = Minute::of(&stamps, 70 * PER_S, 0.0);
        assert_eq!((minute.pace, minute.stutters, minute.low_1pct_ms), (Pace::Idle, 0, None));
        assert!(minute.seconds.iter().all(|s| s.fps == 1.0));
        assert_eq!(Minute::of(&[], 70 * PER_S, 0.0).pace, Pace::Idle);
        assert_eq!(Minute::of(&[5], 70 * PER_S, 0.0).seconds[59].fps, 0.0);
    }

    #[test]
    fn moments_of_drawing_are_bursts() {
        // one second at 50 fps, then four seconds of rest
        let lengths = (0..14).flat_map(|_| std::iter::repeat_n(20 * MS, 50).chain([4000 * MS]));
        let minute = Minute::of(&frames(0, lengths), 70 * PER_S, 0.0);
        assert_eq!(minute.pace, Pace::Bursts);
        assert!((minute.median_ms - 20.0).abs() < 0.01);
        assert!(minute.seconds.iter().any(|s| s.fps == 0.0) && minute.seconds.iter().any(|s| s.fps >= 49.0));
    }

    #[test]
    fn what_was_before_the_first_frame_is_unknown() {
        let end = 100 * PER_S;
        let stamps = frames(end - 5 * PER_S - PER_S / 2, std::iter::repeat_n(10 * MS, 550));
        let minute = Minute::of(&stamps, end, 0.0);
        assert!(minute.seconds[..54].iter().all(|s| s.fps.is_nan()));
        assert!(minute.seconds[54..].iter().all(|s| (s.fps - 100.0).abs() < 0.5), "{:?}", &minute.seconds[53..]);
        assert_eq!(minute.pace, Pace::Steady);
    }

    #[test]
    fn a_program_that_stopped_shows_zero() {
        let minute = Minute::of(&frames(0, std::iter::repeat_n(10 * MS, 3000)), 60 * PER_S, 0.0);
        assert!((minute.seconds[28].fps - 100.0).abs() < 0.5);
        assert!(minute.seconds[31..].iter().all(|s| s.fps == 0.0));
        assert_eq!(minute.pace, Pace::Idle);
    }

    #[test]
    fn the_rate_is_exact_when_fluent_and_a_count_otherwise() {
        let fluent = frames(3 * MS, std::iter::repeat_n(PER_S / 60, 119));
        assert!((rate(&fluent, 0, 2 * PER_S) - 60.0).abs() < 0.05);
        // two frames close together are no 60 fps
        assert_eq!(rate(&[PER_S, PER_S + 16 * MS], 0, 2 * PER_S), 1.0);
        // half of the stretch without a frame
        assert_eq!(rate(&frames(0, std::iter::repeat_n(10 * MS, 99)), 0, 2 * PER_S), 50.0);
        assert_eq!(rate(&[], 0, 2 * PER_S), 0.0);
        assert!((rate(&frames(100 * MS, std::iter::repeat_n(500 * MS, 3)), 0, 2 * PER_S) - 2.0).abs() < 0.01);
    }
}
