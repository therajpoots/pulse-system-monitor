//! A game that is minimised hands over no frames, but it still runs and its last numbers are still
//! wanted. They are kept here from the moment it stops drawing until it draws again or ends.

use std::collections::HashMap;
use std::sync::Arc;

use crate::framestats::{Pace, Recent};
use crate::snapshot::FpsProcess;

/// So long without a frame, and a program that drew all the time is paused (seconds).
const PAUSE: f64 = 3.0;
/// A program that has drawn for so long in moments only is no longer one that draws all the time.
const CHANGED: f64 = 20.0;

/// What has to be asked for that.
pub struct World<'a> {
    pub watched: &'a dyn Fn(&str) -> bool,
    /// Whether this process still runs under this name.
    pub runs: &'a dyn Fn(u32, &str) -> bool,
    /// The frames of a process up to a moment (unix time).
    pub frames: &'a dyn Fn(u32, f64) -> Recent,
}

#[derive(Default)]
pub struct Holder {
    kept: HashMap<u32, Kept>,
    /// Since when the frames are measured without a break (unix time).
    since: Option<f64>,
}

struct Kept {
    /// The newest record from a time at which it drew.
    best: FpsProcess,
    /// Its last frames, once it has stopped.
    frames: Option<Arc<Recent>>,
    /// When its newest frame came, and for how long it has drawn less steadily since `best`.
    last: f64,
    lesser: f64,
}

impl Holder {
    /// Takes in a new reading and puts the kept records in the place of those of paused programs.
    pub fn settle(&mut self, running: bool, now: f64, list: &mut Vec<FpsProcess>, world: &World) {
        if !running {
            self.since = None;
            return;
        }
        let measured = now - *self.since.get_or_insert(now);
        self.kept.retain(|pid, kept| (world.runs)(*pid, &kept.best.name));
        for program in list.iter().filter(|p| !p.compositor && draws(p)) {
            match self.kept.get_mut(&program.pid) {
                Some(kept) => kept.renew(program),
                None => {
                    self.kept.insert(program.pid, Kept { best: program.clone(), frames: None, last: program.last, lesser: 0.0 });
                }
            }
        }
        for (pid, kept) in &mut self.kept {
            let at = list.iter().position(|p| p.pid == *pid);
            let watched = (world.watched)(&kept.best.name);
            if !kept.stopped(at.map(|at| &list[at]), watched, measured) {
                continue;
            }
            let last = kept.best.last;
            let frames = kept.frames.get_or_insert_with(|| Arc::new((world.frames)(*pid, last)));
            let held = FpsProcess { paused: Some(Arc::clone(frames)), thread_pct: None, ..kept.best.clone() };
            match at {
                Some(at) => list[at] = held,
                None => list.push(held),
            }
        }
    }
}

impl Kept {
    /// Takes over a newer record. After a short look at a paused game that is not yet drawing evenly
    /// again, the numbers from before say more, so they stay.
    fn renew(&mut self, program: &FpsProcess) {
        let as_good = program.minute.pace >= self.best.minute.pace;
        if !as_good {
            self.lesser += (program.last - self.last).clamp(0.0, PAUSE);
        }
        self.last = program.last;
        if as_good || self.lesser >= CHANGED {
            *self = Kept { best: program.clone(), frames: None, last: program.last, lesser: 0.0 };
        }
    }

    /// Whether what is kept of it says more than what it draws now.
    fn stopped(&self, live: Option<&FpsProcess>, watched: bool, measured: f64) -> bool {
        match (self.best.minute.pace, live) {
            (Pace::Steady, Some(live)) => live.rest as f64 > PAUSE || live.minute.pace == Pace::Idle,
            (Pace::Steady, None) => measured > PAUSE,
            // one that draws for moments rests between them; only a watched one stays
            (_, live) => live.is_none() && watched && measured > PAUSE,
        }
    }
}

/// Whether frames have come until just now, so that the record tells how it draws.
fn draws(program: &FpsProcess) -> bool {
    program.minute.pace != Pace::Idle && program.fps > 0.0 && program.rest <= (3.0 / program.fps).clamp(0.1, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framestats::Minute;

    /// A game that draws at `fps` and handed over its newest frame at `last`.
    fn record(pid: u32, fps: f32, pace: Pace, now: f64, last: f64) -> FpsProcess {
        let minute = Minute { pace, low_1pct_ms: Some(10.0), ..Default::default() };
        FpsProcess { pid, name: format!("game{pid}"), fps, minute: Arc::new(minute), last, rest: (now - last) as f32, ..Default::default() }
    }

    fn settle(holder: &mut Holder, now: f64, mut list: Vec<FpsProcess>, watched: bool, running: &[u32]) -> Vec<FpsProcess> {
        let world = World {
            watched: &|_| watched,
            runs: &|pid, _| running.contains(&pid),
            frames: &|_, until| Recent { until, frames: vec![(until, 7.0)] },
        };
        holder.settle(true, now, &mut list, &world);
        list
    }

    #[test]
    fn a_minimised_game_keeps_its_last_values_until_it_draws_again() {
        let mut holder = Holder::default();
        let live = settle(&mut holder, 100.0, vec![record(7, 143.0, Pace::Steady, 100.0, 100.0)], false, &[7]);
        assert!(live[0].paused.is_none());
        // two seconds of a loading screen are no pause
        let short = settle(&mut holder, 102.0, vec![record(7, 20.0, Pace::Steady, 102.0, 100.0)], false, &[7]);
        assert!(short[0].paused.is_none());
        let paused = settle(&mut holder, 104.0, vec![record(7, 0.0, Pace::Bursts, 104.0, 100.0)], false, &[7]);
        assert_eq!((paused.len(), paused[0].fps, paused[0].pace_now(), paused[0].weight()), (1, 143.0, Pace::Idle, 2));
        assert!(paused[0].low_1pct().is_some());
        assert_eq!(paused[0].paused.as_ref().unwrap().until, 100.0);
        // an hour later the capture knows nothing of it any more
        let later = settle(&mut holder, 3700.0, Vec::new(), false, &[7]);
        assert_eq!((later.len(), later[0].fps, later[0].last), (1, 143.0, 100.0));
        let back = settle(&mut holder, 3800.0, vec![record(7, 90.0, Pace::Steady, 3800.0, 3800.0)], false, &[7]);
        assert_eq!((back[0].fps, back[0].paused.is_none()), (90.0, true));
        // it ended
        assert!(settle(&mut holder, 3900.0, Vec::new(), false, &[]).is_empty());
        assert!(holder.kept.is_empty());
    }

    #[test]
    fn a_short_look_at_the_game_does_not_replace_what_was_measured_before() {
        let mut holder = Holder::default();
        settle(&mut holder, 100.0, vec![record(7, 143.0, Pace::Steady, 100.0, 100.0)], false, &[7]);
        for now in [200.0, 201.0, 202.0] {
            let look = settle(&mut holder, now, vec![record(7, 60.0, Pace::Bursts, now, now)], false, &[7]);
            assert!(look[0].paused.is_none() && look[0].fps == 60.0);
        }
        let away = settle(&mut holder, 210.0, vec![record(7, 0.0, Pace::Bursts, 210.0, 202.0)], false, &[7]);
        assert_eq!((away[0].fps, away[0].last), (143.0, 100.0));
        // after half a minute of moments it is a program of that kind
        for second in 0..30 {
            let now = 300.0 + second as f64;
            settle(&mut holder, now, vec![record(7, 30.0, Pace::Bursts, now, now)], false, &[7]);
        }
        let rest = settle(&mut holder, 340.0, vec![record(7, 0.0, Pace::Idle, 340.0, 329.0)], false, &[7]);
        assert!(rest[0].paused.is_none());
    }

    #[test]
    fn a_program_that_draws_for_moments_stays_only_when_it_is_watched() {
        for watched in [false, true] {
            let mut holder = Holder::default();
            settle(&mut holder, 100.0, vec![record(7, 30.0, Pace::Bursts, 100.0, 100.0)], watched, &[7]);
            let resting = settle(&mut holder, 120.0, vec![record(7, 0.0, Pace::Idle, 120.0, 100.0)], watched, &[7]);
            assert!(resting[0].paused.is_none());
            assert_eq!(settle(&mut holder, 200.0, Vec::new(), watched, &[7]).len(), watched as usize);
        }
    }

    #[test]
    fn a_new_measurement_first_listens() {
        let mut holder = Holder::default();
        settle(&mut holder, 100.0, vec![record(7, 143.0, Pace::Steady, 100.0, 100.0)], false, &[7]);
        let world = World { watched: &|_| false, runs: &|_, _| true, frames: &|_, _| Recent::default() };
        let mut list = Vec::new();
        holder.settle(false, 150.0, &mut list, &world);
        holder.settle(true, 200.0, &mut list, &world);
        assert!(list.is_empty());
        holder.settle(true, 204.0, &mut list, &world);
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn the_desktop_is_never_kept() {
        let mut holder = Holder::default();
        let desktop = FpsProcess { compositor: true, ..record(4, 60.0, Pace::Steady, 100.0, 100.0) };
        settle(&mut holder, 100.0, vec![desktop], true, &[4]);
        assert!(settle(&mut holder, 200.0, Vec::new(), true, &[4]).is_empty());
    }
}
