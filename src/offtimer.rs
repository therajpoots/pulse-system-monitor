//! Shutting down, restarting or putting the PC to sleep by plan: in a while, at an hour of the day, or
//! when something is over. A minute before, a window with "Cancel" comes up. A plan lives as long as
//! Pulse runs; what was missed while the PC slept or Pulse was closed is never made up for.

use std::sync::{Arc, Mutex};

use crate::engine::{Services, UiCmd};
use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::sources::{front, sleep};
use crate::{alerts, awake, when};

/// What can be done, with its name on a button and in "It will … at 23:30".
pub const ACTIONS: [(&str, &str); 4] = [("shutdown", "Shut down"), ("restart", "Restart"), ("sleep", "Sleep"), ("hibernate", "Hibernate")];

/// Length of the last-chance countdown.
pub const WARNING_S: f64 = 60.0;
/// "10 minutes later".
pub const LATER_S: f64 = 600.0;
/// A program that starts itself again is not over.
const OVER_S: f64 = 20.0;
/// No reading for this long: the PC slept.
const SLEPT_S: f64 = 60.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Off,
    /// Planned.
    Waiting,
    /// The window with "Cancel" is up.
    Countdown { until: f64 },
    /// Put off by the user.
    Later { until: f64 },
    /// The PC is going down now.
    Acting { at: f64, sent: bool },
}

/// What the plan waits for.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Story {
    #[default]
    Nothing,
    /// The clock.
    Time(f64),
    /// The program runs, or has not been seen yet.
    Program { name: String, running: bool },
    /// KB/s at the moment; whether it was ever above the limit; seconds it has been below.
    Download { rate: f64, begun: bool, quiet_s: f64 },
    /// Seconds nobody has touched the PC, and why that does not count now.
    Idle { untouched_s: f64, held: &'static str },
}

#[derive(Default)]
pub struct State {
    pub phase: Phase,
    pub story: Story,
    /// Times up to this one no longer count: the start of Pulse, waking up, the last time it happened.
    from: f64,
    last: f64,
    /// The plan that was seen last, to notice a new one, and the last one that was missed.
    planned: f64,
    missed: f64,
    /// The program ran, or the download went on, since the plan was made.
    begun: bool,
    over_since: Option<f64>,
    /// Chosen in the countdown while the setting itself is switched off already.
    action: (String, bool),
}

pub type Hub = Arc<Mutex<State>>;

pub fn new_hub() -> Hub {
    Hub::default()
}

/// Everything of this moment that a plan may ask about.
struct Now<'a> {
    t: f64,
    utc_offset: i64,
    runs: &'a dyn Fn(&str) -> bool,
    /// The busier direction of the network in KB/s.
    rate: f64,
    untouched_s: f64,
    /// Why an idle PC is not idle: a film, a GPU job.
    held: &'static str,
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// The countdown has begun.
    Warn,
    Act,
    /// The time went by while the PC slept or Pulse was closed.
    Missed(f64),
}

/// Whether a plan goes on after it has happened.
pub fn repeats(set: &UserSettings) -> bool {
    match set.off_when.as_str() {
        "in" => false,
        "at" => set.off_days != 0,
        _ => set.off_every,
    }
}

/// The time of a plan that goes by the clock, the first one after `after`.
pub fn due(set: &UserSettings, after: f64, utc_offset: i64) -> Option<f64> {
    match set.off_when.as_str() {
        "in" => Some(set.off_from + set.off_minutes as f64 * 60.0),
        "at" => {
            let once = set.off_days == 0;
            let after = if once { set.off_from } else { after.max(set.off_from) };
            let today = when::day_number(after, utc_offset);
            (0..=7).map(|day| ((today + day) * 86_400 - utc_offset) as f64 + set.off_at as f64 * 60.0).find(|t| {
                // Monday is the lowest bit
                *t > after && (once || set.off_days & (1 << when::civil(*t, utc_offset).weekday) != 0)
            })
        }
        _ => None,
    }
}

impl State {
    /// What is being done, also when the plan itself is switched off already.
    pub fn chosen<'a>(&'a self, set: &'a UserSettings) -> &'a str {
        if matches!(self.phase, Phase::Acting { .. }) { &self.action.0 } else { &set.off_action }
    }

    fn new_plan(&mut self, set: &UserSettings) {
        self.planned = set.off_from;
        self.begun = false;
        self.over_since = None;
        self.phase = Phase::Waiting;
    }

    /// Something ends, and stays ended for `calm` seconds.
    fn over(&mut self, busy: bool, calm: f64, now: f64) -> bool {
        self.begun |= busy;
        if busy || !self.begun {
            self.over_since = None;
            return false;
        }
        now - *self.over_since.get_or_insert(now) >= calm
    }

    /// Moves the plan one step on.
    fn advance(&mut self, set: &UserSettings, now: &Now) -> Step {
        if self.last == 0.0 || now.t - self.last > SLEPT_S {
            self.from = now.t;
            self.over_since = None;
        }
        self.last = now.t;
        if let Phase::Acting { .. } = self.phase {
            return Step::Nothing;
        }
        if !set.off_on {
            (self.phase, self.story) = (Phase::Off, Story::Nothing);
            return Step::Nothing;
        }
        if self.phase == Phase::Off || self.planned != set.off_from {
            self.new_plan(set);
        }
        let mut time = None;
        let ready = match set.off_when.as_str() {
            "in" | "at" => {
                let Some(due) = due(set, self.from, now.utc_offset) else { return Step::Nothing };
                if due < self.from && !matches!(self.phase, Phase::Later { .. } | Phase::Countdown { .. }) {
                    // told once, until the window has switched the plan off
                    let told = std::mem::replace(&mut self.missed, set.off_from) == set.off_from;
                    return if told { Step::Nothing } else { Step::Missed(due) };
                }
                time = Some(due);
                self.story = Story::Time(due);
                now.t >= due - WARNING_S
            }
            "program" => {
                let running = (now.runs)(&set.off_program);
                self.story = Story::Program { name: set.off_program.clone(), running };
                self.over(running, OVER_S, now.t)
            }
            "download" => {
                let busy = now.rate >= set.off_speed as f64;
                let over = self.over(busy, set.off_quiet as f64 * 60.0, now.t);
                self.story = Story::Download { rate: now.rate, begun: self.begun, quiet_s: self.over_since.map_or(0.0, |since| now.t - since) };
                over
            }
            _ => {
                // the time asleep does not count, nor the time before Pulse was there
                let untouched_s = now.untouched_s.min(now.t - self.from);
                self.story = Story::Idle { untouched_s, held: now.held };
                now.held.is_empty() && untouched_s >= set.off_idle as f64 * 60.0
            }
        };
        match self.phase {
            Phase::Waiting if ready => {
                self.phase = Phase::Countdown { until: time.map_or(now.t + WARNING_S, |due| due.max(now.t + WARNING_S / 3.0)) };
                Step::Warn
            }
            // started again, went on, or somebody is back
            Phase::Countdown { .. } if !ready && time.is_none() => {
                self.phase = Phase::Waiting;
                Step::Nothing
            }
            Phase::Countdown { until } if now.t >= until => {
                self.act(set, now.t);
                Step::Act
            }
            Phase::Later { until } if now.t >= until - WARNING_S => {
                self.phase = Phase::Countdown { until: until.max(now.t + WARNING_S / 3.0) };
                Step::Warn
            }
            _ => Step::Nothing,
        }
    }

    fn act(&mut self, set: &UserSettings, now: f64) {
        self.action = (set.off_action.clone(), set.off_force);
        // the window switches a plan for one time off and saves that first
        self.phase = Phase::Acting { at: now + 3.0, sent: false };
        // the time of today is used up
        self.from = now + 1.0;
        self.begun = false;
        self.over_since = None;
    }
}

/// Once per reading, on the thread that reads.
pub fn tick(services: &'static Services, snap: &Snapshot, set: &UserSettings) {
    let asked = |what: &str| set.off_on && set.off_when == what;
    let gpu_job = || services.training.lock().is_ok_and(|training| training.active.iter().any(|run| !run.idle()));
    let held = match () {
        _ if !asked("idle") => "",
        _ if front::screen_is_held() => "a film or a call is on",
        _ if gpu_job() => "a GPU job is running",
        _ => "",
    };
    let runs = |name: &str| snap.processes.iter().any(|p| p.name.eq_ignore_ascii_case(name));
    let total = |rate: fn(&crate::snapshot::NetSample) -> Option<f64>| snap.nets.iter().filter_map(rate).sum::<f64>();
    let now = Now {
        t: snap.t_unix,
        utc_offset: services.utc_offset,
        runs: &runs,
        rate: total(|n| n.rx_bps).max(total(|n| n.tx_bps)) / 1000.0,
        untouched_s: if asked("idle") { sleep::untouched_seconds() } else { 0.0 },
        held,
    };
    let Ok(mut st) = services.off.lock() else { return };
    let tell = |title: String, text: String| {
        let entry = alerts::Entry { t: now.t, rule: "plan".to_owned(), level: alerts::Level::Warn, title, text, told: true };
        alerts::push(&services.alerts, set, services.persist, entry);
    };
    match st.advance(set, &now) {
        Step::Nothing => {}
        Step::Warn => tell(format!("{} in one minute", going(&set.off_action)), "It was planned in Pulse. The window in the middle of the screen can stop it.".to_owned()),
        Step::Act => {
            if !repeats(set) {
                services.send(UiCmd::PlanOver);
            }
        }
        Step::Missed(due) => {
            services.send(UiCmd::PlanOver);
            let time = when::friendly(due, now.t, now.utc_offset);
            tell(format!("{} was left out", name(&set.off_action)), format!("It was planned for {time}, when the PC slept or Pulse was not running."));
        }
    }
    if let Phase::Acting { at, sent } = st.phase {
        if !sent && now.t >= at {
            st.phase = Phase::Acting { at, sent: true };
            let caps = services.awake.lock().map(|awake| awake.caps).unwrap_or_default();
            awake::act(&st.action.0, st.action.1, caps, services.persist);
        } else if sent && now.t - at > 45.0 {
            // awake again, or a program with unsaved work stood in the way
            st.phase = Phase::Off;
        }
    }
    let shown = matches!(st.phase, Phase::Countdown { .. } | Phase::Acting { .. });
    drop(st);
    if shown {
        // the window has to come up even when nothing of Pulse is on the screen
        services.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Switches the plan on, as the settings are now.
pub fn make(set: &mut UserSettings) {
    set.off_on = true;
    set.off_from = when::now();
}

/// Stops what is about to happen. A plan that repeats goes on with the next time.
pub fn cancel(services: &Services, set: &UserSettings) {
    if let Ok(mut st) = services.off.lock() {
        let now = when::now();
        let next = due(set, st.from, services.utc_offset).unwrap_or(now);
        st.from = now.max(next) + 1.0;
        st.over_since = None;
        st.begun = false;
        st.phase = if repeats(set) { Phase::Waiting } else { Phase::Off };
    }
    if !repeats(set) {
        services.send(UiCmd::PlanOver);
    }
}

/// Puts it off by some seconds, from now or from the time it was planned for.
pub fn later(services: &Services, set: &UserSettings, seconds: f64) {
    if let Ok(mut st) = services.off.lock() {
        let now = when::now();
        let planned = match st.phase {
            Phase::Later { until } | Phase::Countdown { until } => until,
            _ => due(set, st.from, services.utc_offset).unwrap_or(now),
        };
        st.phase = Phase::Later { until: planned.max(now) + seconds };
    }
}

pub fn at_once(services: &Services, set: &UserSettings) {
    if let Ok(mut st) = services.off.lock() {
        st.act(set, when::now());
    }
    if !repeats(set) {
        services.send(UiCmd::PlanOver);
    }
}

// ---- words ----------------------------------------------------------------------------------

pub fn name(action: &str) -> &'static str {
    ACTIONS.iter().find(|(key, _)| *key == action).map_or("Shut down", |(_, name)| name)
}

/// "Shutting down", for a title.
fn going(action: &str) -> &'static str {
    match action {
        "restart" => "Restarting",
        "sleep" => "Going to sleep",
        "hibernate" => "Hibernating",
        _ => "Shutting down",
    }
}

/// When it happens next, for a plan with a time.
pub fn next(st: &State, set: &UserSettings, utc_offset: i64) -> Option<f64> {
    match st.phase {
        Phase::Later { until } | Phase::Countdown { until } => Some(until),
        _ => due(set, st.from, utc_offset),
    }
}

/// "weekdays", "every day", "Mon, Wed, Fri"
pub fn days_in_words(days: u8) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    match days & 0x7F {
        0 => String::new(),
        0x7F => "every day".to_owned(),
        0x1F => "Monday to Friday".to_owned(),
        0x60 => "on weekends".to_owned(),
        days => NAMES.iter().enumerate().filter(|(i, _)| days & (1 << i) != 0).map(|(_, name)| *name).collect::<Vec<_>>().join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: i64 = 5 * 3600;

    /// A time in December 2026; the 23rd is a Wednesday.
    fn at(day: u32, hour: f64) -> f64 {
        when::unix(2026, 12, day, hour * 3600.0, HERE)
    }

    fn plan(kind: &str, from: f64) -> UserSettings {
        UserSettings { off_on: true, off_when: kind.to_owned(), off_from: from, off_minutes: 30, off_at: 23 * 60 + 30, off_days: 0, off_program: "render.exe".to_owned(), off_speed: 100, off_quiet: 5, off_idle: 60, ..UserSettings::default() }
    }

    fn moment(t: f64, running: bool, rate: f64, untouched_s: f64) -> Now<'static> {
        const YES: fn(&str) -> bool = |_| true;
        const NO: fn(&str) -> bool = |_| false;
        Now { t, utc_offset: HERE, runs: if running { &YES } else { &NO }, rate, untouched_s, held: "" }
    }

    /// Goes through the time in steps and says when something else than nothing happened.
    fn run(st: &mut State, set: &UserSettings, from: f64, seconds: u32, step: u32, now: impl Fn(f64) -> Now<'static>) -> Vec<(f64, Step)> {
        (0..=seconds / step).map(|i| from + (i * step) as f64).filter_map(|t| Some((t - from, st.advance(set, &now(t)))).filter(|(_, what)| *what != Step::Nothing)).collect()
    }

    #[test]
    fn in_half_an_hour() {
        let set = plan("in", at(23, 20.0));
        let mut st = State::default();
        let happened = run(&mut st, &set, at(23, 20.0), 1900, 2, |t| moment(t, false, 0.0, 0.0));
        assert_eq!(happened, [(1740.0, Step::Warn), (1800.0, Step::Act)]);
        assert!(matches!(st.phase, Phase::Acting { .. }));
    }

    #[test]
    fn at_an_hour_once_and_on_chosen_days() {
        let mut set = plan("at", at(23, 20.0));
        assert_eq!(due(&set, 0.0, HERE), Some(at(23, 23.5)));
        set.off_from = at(23, 23.75);
        assert_eq!(due(&set, 0.0, HERE), Some(at(24, 23.5)));
        // Friday and Monday
        set.off_days = 0b1_0001;
        assert_eq!(due(&set, at(23, 23.75), HERE), Some(at(25, 23.5)));
        assert_eq!(due(&set, at(25, 23.6), HERE), Some(at(28, 23.5)));
        assert_eq!((days_in_words(0b1_0001), days_in_words(0x1F)), ("Mon, Fri".to_owned(), "Monday to Friday".to_owned()));
        assert!(repeats(&set));
    }

    #[test]
    fn never_twice_and_never_late() {
        // every night a restart at 3: Pulse is back a minute later and must not go down again
        let mut set = plan("at", at(20, 12.0));
        (set.off_at, set.off_days, set.off_action) = (180, 0x7F, "restart".to_owned());
        let mut st = State::default();
        let night = run(&mut st, &set, at(23, 2.9), 720, 5, |t| moment(t, false, 0.0, 0.0));
        assert_eq!(night.iter().map(|(_, step)| step).collect::<Vec<_>>(), [&Step::Warn, &Step::Act]);
        let mut again = State::default();
        assert!(run(&mut again, &set, at(23, 3.0) + 70.0, 7200, 5, |t| moment(t, false, 0.0, 0.0)).is_empty());
        // planned for once, and the laptop slept over it
        let once = plan("at", at(23, 20.0));
        let mut st = State::default();
        assert_eq!(st.advance(&once, &moment(at(23, 20.1), false, 0.0, 0.0)), Step::Nothing);
        assert_eq!(st.advance(&once, &moment(at(24, 8.0), false, 0.0, 0.0)), Step::Missed(at(23, 23.5)));
        // the same every night: it just waits for the next one
        let every = UserSettings { off_days: 0x7F, ..once };
        let mut st = State::default();
        st.advance(&every, &moment(at(23, 20.1), false, 0.0, 0.0));
        assert_eq!(st.advance(&every, &moment(at(24, 8.0), false, 0.0, 0.0)), Step::Nothing);
        assert_eq!(st.story, Story::Time(at(24, 23.5)));
    }

    #[test]
    fn when_a_program_has_ended() {
        let set = plan("program", 1000.0);
        let mut st = State::default();
        // it has to be seen first
        assert!(run(&mut st, &set, 1000.0, 600, 2, |t| moment(t, false, 0.0, 0.0)).is_empty());
        assert!(run(&mut st, &set, 1700.0, 600, 2, |t| moment(t, true, 0.0, 0.0)).is_empty());
        // gone for a moment, back again, then gone for good
        assert!(run(&mut st, &set, 2302.0, 10, 2, |t| moment(t, false, 0.0, 0.0)).is_empty());
        assert!(run(&mut st, &set, 2314.0, 10, 2, |t| moment(t, true, 0.0, 0.0)).is_empty());
        assert_eq!(run(&mut st, &set, 2326.0, 90, 2, |t| moment(t, false, 0.0, 0.0)), [(20.0, Step::Warn), (80.0, Step::Act)]);
    }

    #[test]
    fn when_the_download_is_through() {
        let set = plan("download", 1000.0);
        let mut st = State::default();
        assert!(run(&mut st, &set, 1000.0, 900, 5, |t| moment(t, false, 3.0, 0.0)).is_empty(), "nothing was downloaded yet");
        assert!(run(&mut st, &set, 1905.0, 900, 5, |t| moment(t, false, 8000.0, 0.0)).is_empty());
        let end = run(&mut st, &set, 2810.0, 400, 5, |t| moment(t, false, 3.0, 0.0));
        assert_eq!(end, [(300.0, Step::Warn), (360.0, Step::Act)]);
        // it goes on during the countdown: stays on
        let mut st = State { phase: Phase::Countdown { until: 50_060.0 }, begun: true, planned: 1000.0, from: 1.0, last: 50_000.0, ..State::default() };
        assert_eq!(st.advance(&set, &moment(50_002.0, false, 900.0, 0.0)), Step::Nothing);
        assert_eq!(st.phase, Phase::Waiting);
    }

    #[test]
    fn when_nobody_is_there() {
        let set = plan("idle", 1000.0);
        let mut st = State::default();
        // Pulse has just started: the hours before do not count
        assert_eq!(st.advance(&set, &moment(1000.0, false, 0.0, 9000.0)), Step::Nothing);
        let gone = run(&mut st, &set, 1010.0, 3700, 10, |t| moment(t, false, 0.0, 9000.0 + t));
        assert_eq!(gone, [(3590.0, Step::Warn), (3650.0, Step::Act)]);
        // somebody comes back during the countdown
        let mut st = State { phase: Phase::Countdown { until: 50_060.0 }, planned: 1000.0, from: 1.0, last: 50_000.0, ..State::default() };
        assert_eq!(st.advance(&set, &moment(50_002.0, false, 0.0, 1.0)), Step::Nothing);
        assert_eq!(st.phase, Phase::Waiting);
        // a film holds it off
        let mut st = State::default();
        let film = run(&mut st, &set, 1000.0, 9000, 10, |t| Now { held: "a film or a call is on", ..moment(t, false, 0.0, 9000.0 + t) });
        assert!(film.is_empty());
    }

    #[test]
    fn put_off_and_switched_off() {
        let set = plan("in", 1000.0);
        let mut st = State::default();
        run(&mut st, &set, 1000.0, 1750, 5, |t| moment(t, false, 0.0, 0.0));
        assert!(matches!(st.phase, Phase::Countdown { .. }));
        st.phase = Phase::Later { until: 2800.0 + 600.0 };
        let later = run(&mut st, &set, 2755.0, 700, 5, |t| moment(t, false, 0.0, 0.0));
        assert_eq!(later, [(585.0, Step::Warn), (645.0, Step::Act)]);
        let off = UserSettings { off_on: false, ..set };
        let mut st = State { phase: Phase::Waiting, last: 5000.0, ..State::default() };
        assert_eq!((st.advance(&off, &moment(5001.0, false, 0.0, 0.0)), st.phase), (Step::Nothing, Phase::Off));
    }
}
