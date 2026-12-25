//! Keeps Windows awake while a training runs and, when the user asked for it, puts the PC to
//! sleep, hibernates it or shuts it down once the work is done.
//!
//! The sleep hold is the documented `SetThreadExecutionState` request: nothing in the power
//! plan is changed, and it ends by itself when Pulse closes.

use std::sync::{Arc, Mutex};

use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::training::{self, Record};

/// Length of the last-chance countdown.
pub const COUNTDOWN_S: f64 = 120.0;
/// Break after somebody touched the PC during the countdown.
pub const POSTPONE_S: f64 = 120.0;
/// A script that did nothing for this long is only a window left open.
const SCRIPT_QUIET_S: f64 = 120.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Phase {
    /// Nothing planned.
    #[default]
    Off,
    /// Planned; no training has been seen yet.
    Armed,
    /// A training (or the script that starts several) is at work.
    Running,
    /// All done; waits this long in case the next one starts.
    Waiting { until: f64 },
    /// The window with "Cancel" is up.
    Countdown { until: f64 },
    /// Somebody touched the PC during the countdown: asks again from here on.
    Postponed { until: f64 },
    /// The PC is going down now.
    Acting,
}

/// What this PC can do.
#[derive(Clone, Copy, Debug, Default)]
pub struct Caps {
    pub sleep: bool,
    /// Sleep is "Modern Standby" (screen off, low-power idle) instead of S3.
    pub modern: bool,
    pub hibernate: bool,
}

#[derive(Default)]
pub struct State {
    /// Why sleep is held off right now; empty = Windows decides.
    pub holding: String,
    pub phase: Phase,
    /// The run whose end started the wait.
    pub ended: Option<Record>,
    /// Script that is still at work although no training runs.
    pub waiting_for: String,
    pub caps: Caps,
    /// Windows' own "sleep after" on mains and on battery in seconds (0 = never).
    pub sleep_after: (Option<u32>, Option<u32>),
    last: Vec<Record>,
    /// When the script behind the finished runs was last seen working.
    script_seen: f64,
    checked: f64,
    held: bool,
    /// What to do and when: kept here because the setting itself is switched off first.
    action: String,
    act_at: f64,
}

impl State {
    /// The action was chosen and runs in a moment.
    pub fn going_down(&self) -> bool {
        self.phase == Phase::Acting && self.act_at > 0.0
    }

    fn begin(&mut self, action: &str, every: bool, now: f64) {
        self.phase = Phase::Acting;
        self.action = action.to_owned();
        self.checked = now;
        self.act_at = now + 3.0;
        if !every {
            if let Some(services) = crate::engine::get() {
                services.send(crate::engine::UiCmd::Disarm);
            }
        }
    }
}

pub type Hub = Arc<Mutex<State>>;

pub fn new_hub() -> Hub {
    Hub::default()
}

struct Input<'a> {
    now: f64,
    action: &'a str,
    wait_s: f64,
    running: bool,
    script_alive: bool,
    /// Seconds since the last key press or mouse move.
    untouched_s: f64,
}

/// Moves the plan one step on; true = do it now.
fn advance(phase: &mut Phase, input: &Input) -> bool {
    if input.action == "none" {
        *phase = Phase::Off;
        return false;
    }
    let busy = input.running || input.script_alive;
    match *phase {
        Phase::Off | Phase::Armed => *phase = if input.running { Phase::Running } else { Phase::Armed },
        Phase::Running if !busy => *phase = Phase::Waiting { until: input.now + input.wait_s },
        Phase::Running => {}
        Phase::Waiting { until } | Phase::Postponed { until } => {
            if busy {
                *phase = Phase::Running;
            } else if input.now >= until && input.untouched_s >= 60.0 {
                *phase = Phase::Countdown { until: input.now + COUNTDOWN_S };
            }
        }
        Phase::Countdown { until } => {
            if busy {
                *phase = Phase::Running;
            } else if input.untouched_s < 2.0 {
                *phase = Phase::Postponed { until: input.now + POSTPONE_S };
            } else if input.now >= until {
                *phase = Phase::Acting;
                return true;
            }
        }
        Phase::Acting => {}
    }
    false
}

/// Runs on the sampler thread, which stays alive as long as Pulse: the hold belongs to the thread.
pub fn tick(hub: &Hub, runs: &training::Hub, ended: &[Record], snap: &Snapshot, set: &UserSettings, persist: bool) {
    let now = snap.t_unix;
    let (running, title) = match runs.lock() {
        Ok(st) => (st.active.iter().any(|r| !r.idle()), st.main_run().map(|r| r.record.title.clone()).unwrap_or_default()),
        Err(_) => return,
    };
    let Ok(mut st) = hub.lock() else { return };
    let st = &mut *st;
    if now - st.checked > 60.0 {
        st.checked = now;
        st.caps = capabilities();
        st.sleep_after = sleep_timeouts();
        st.last.retain(training::root_alive);
    }
    if !ended.is_empty() {
        st.last.extend(ended.iter().cloned());
        st.ended = ended.last().cloned();
        st.script_seen = now;
    }
    if st.last.iter().any(|r| training::script_at_work(r, snap)) {
        st.script_seen = now;
    }
    let script = if now - st.script_seen < SCRIPT_QUIET_S {
        st.last.iter().find(|r| training::root_alive(r)).map(|r| r.launcher.clone())
    } else {
        None
    };
    st.waiting_for = if running { String::new() } else { script.clone().unwrap_or_default() };

    if st.phase == Phase::Acting {
        // by now the window thread has switched a one-time plan off and saved that: go
        if now >= st.act_at && st.act_at > 0.0 {
            st.act_at = 0.0;
            hold(false);
            st.held = false;
            act(&st.action, st.caps, persist);
        }
        // awake again (or the user stopped the shutdown)
        if st.act_at == 0.0 && now - st.checked > 30.0 {
            st.phase = Phase::Off;
        }
        return;
    }
    let input = Input {
        now,
        action: &set.after_finish,
        wait_s: set.after_finish_wait as f64 * 60.0,
        running,
        script_alive: script.is_some(),
        untouched_s: untouched_seconds(),
    };
    if advance(&mut st.phase, &input) {
        st.begin(&set.after_finish, set.after_finish_every, now);
    }

    let planned = matches!(st.phase, Phase::Running | Phase::Waiting { .. } | Phase::Countdown { .. } | Phase::Postponed { .. });
    let reason = match set.keep_awake.as_str() {
        "always" => "switched on for good".to_owned(),
        "training" if running => title,
        "training" if script.is_some() => format!("{} is still at work", st.waiting_for),
        "training" if planned => "until the planned action".to_owned(),
        _ => String::new(),
    };
    let want = !reason.is_empty();
    if want != st.held && persist {
        hold(want);
    }
    st.held = want;
    st.holding = reason;
}

/// "Cancel" in the countdown window or the training tab.
pub fn cancel(hub: &Hub, every: bool) {
    if let Ok(mut st) = hub.lock() {
        st.phase = if every { Phase::Armed } else { Phase::Off };
        st.act_at = 0.0;
        st.last.clear();
    }
}

/// "Do it now" in the countdown window.
pub fn act_now(hub: &Hub, set: &UserSettings, now: f64) {
    if let Ok(mut st) = hub.lock() {
        st.begin(&set.after_finish, set.after_finish_every, now);
    }
}

pub fn action_name(action: &str) -> &'static str {
    match action {
        "sleep" => "Sleep",
        "hibernate" => "Hibernate",
        "shutdown" => "Shut down",
        _ => "Nothing",
    }
}

fn hold(on: bool) {
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
    unsafe {
        SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
    }
}

pub fn untouched_seconds() -> f64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if GetLastInputInfo(&mut info) == 0 {
            return 0.0;
        }
        GetTickCount().wrapping_sub(info.dwTime) as f64 / 1000.0
    }
}

fn capabilities() -> Caps {
    use windows_sys::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};
    unsafe {
        let mut caps: SYSTEM_POWER_CAPABILITIES = std::mem::zeroed();
        if GetPwrCapabilities(&mut caps) == 0 {
            return Caps::default();
        }
        let modern = caps.AoAc != 0;
        Caps {
            sleep: modern || caps.SystemS3 != 0 || caps.SystemS1 != 0,
            modern: modern && caps.SystemS3 == 0,
            hibernate: caps.SystemS4 != 0 && caps.HiberFilePresent != 0,
        }
    }
}

/// "Put the computer to sleep after" of the active plan: mains, battery.
fn sleep_timeouts() -> (Option<u32>, Option<u32>) {
    crate::sources::powermode::value_of("238c9fa8-0aad-41ed-83f4-97be242c8f20", "29f6c1db-86da-48c5-9fdb-f2b67b1f44da").unwrap_or_default()
}

/// Carries the action out on its own thread (sleeping blocks the caller until the PC wakes up).
fn act(action: &str, caps: Caps, persist: bool) {
    let action = action.to_owned();
    let dry = !persist || std::env::var_os("PULSE_DRY_RUN").is_some();
    let _ = std::thread::Builder::new().name("after-finish".to_owned()).spawn(move || {
        if dry {
            let path = crate::settings::data_dir().join("dry-run.txt");
            let _ = std::fs::write(path, format!("would now: {action}\n"));
            return;
        }
        match action.as_str() {
            "shutdown" => shut_down(),
            "hibernate" if caps.hibernate => suspend(true),
            "sleep" if caps.modern => crate::tray::screen_off(),
            "sleep" => suspend(false),
            _ => {}
        }
    });
}

/// `/t 0` without `/f`: a program with unsaved work can still stop it. Any delay in the
/// command itself would force programs to close.
fn shut_down() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let _ = std::process::Command::new(format!(r"{root}\System32\shutdown.exe")).args(["/s", "/t", "0"]).creation_flags(CREATE_NO_WINDOW).status();
}

fn suspend(hibernate: bool) {
    use windows_sys::Win32::System::Power::SetSuspendState;
    crate::sources::win::switch_on(crate::sources::win::Right::ShutDown);
    unsafe {
        SetSuspendState(hibernate as u8, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(now: f64, running: bool, untouched_s: f64) -> Input<'static> {
        Input { now, action: "sleep", wait_s: 300.0, running, script_alive: false, untouched_s }
    }

    #[test]
    fn acts_once_after_the_wait_and_the_countdown() {
        let mut phase = Phase::Off;
        // chosen while nothing runs: waits for a training, never acts on its own
        for t in 0..1000 {
            assert!(!advance(&mut phase, &input(t as f64, false, 5000.0)));
        }
        assert_eq!(phase, Phase::Armed);
        advance(&mut phase, &input(1000.0, true, 0.0));
        assert_eq!(phase, Phase::Running);
        advance(&mut phase, &input(2000.0, false, 900.0));
        assert_eq!(phase, Phase::Waiting { until: 2300.0 });
        advance(&mut phase, &input(2299.0, false, 1200.0));
        assert_eq!(phase, Phase::Waiting { until: 2300.0 });
        advance(&mut phase, &input(2301.0, false, 1200.0));
        assert_eq!(phase, Phase::Countdown { until: 2421.0 });
        assert!(!advance(&mut phase, &input(2420.0, false, 1300.0)));
        assert!(advance(&mut phase, &input(2421.0, false, 1300.0)));
        assert_eq!(phase, Phase::Acting);
        assert!(!advance(&mut phase, &input(2422.0, false, 1300.0)));
    }

    #[test]
    fn the_next_training_and_a_person_stop_it() {
        let mut phase = Phase::Countdown { until: 100.0 };
        advance(&mut phase, &input(50.0, true, 600.0));
        assert_eq!(phase, Phase::Running);
        let mut phase = Phase::Countdown { until: 100.0 };
        advance(&mut phase, &input(50.0, false, 0.5));
        assert_eq!(phase, Phase::Postponed { until: 170.0 });
        // still typing when the wait is over
        advance(&mut phase, &input(180.0, false, 10.0));
        assert_eq!(phase, Phase::Postponed { until: 170.0 });
        // gone again
        advance(&mut phase, &input(300.0, false, 90.0));
        assert_eq!(phase, Phase::Countdown { until: 420.0 });
        // the script that starts the next training is alive
        let mut phase = Phase::Running;
        let mut i = input(10.0, false, 600.0);
        i.script_alive = true;
        advance(&mut phase, &i);
        assert_eq!(phase, Phase::Running);
        // switched off
        i.action = "none";
        advance(&mut phase, &i);
        assert_eq!(phase, Phase::Off);
    }

    #[test]
    fn reads_this_pc() {
        let (ac, dc) = sleep_timeouts();
        println!("{:?} sleep after {ac:?} / {dc:?}, untouched {:.0} s", capabilities(), untouched_seconds());
        assert!(ac.is_some());
    }
}
