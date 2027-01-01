//! Background services shared by the sampler thread and every window: the current settings,
//! the training tracker, the alerts, the sleep guard and a queue of commands for the window
//! thread. Nothing here polls: everything runs once per sample, on the readings that were
//! taken for the screen anyway.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};

use crate::settings::UserSettings;
use crate::snapshot::{Snapshot, StaticInfo};
use crate::training::{self, Event};
#[cfg(windows)]
use crate::trail;
use crate::{alerts, autoclean, awake, batteryrest, datause, fpsruns, health, hold, neighbours, offtimer, privacy, profiles, reliability, screentime, share, starts, tray, trust};

/// Things only the window thread can do, asked for by the tray icon or a service.
#[derive(Clone, Debug, PartialEq)]
pub enum UiCmd {
    /// Bring the main window to the front.
    Show,
    OpenTab(&'static str),
    ToggleWidget,
    ToggleOverlay,
    /// The page that offers a new version.
    OpenUpdate,
    Profile(String),
    /// The profile that goes with what runs now, or none.
    AutoProfile(Option<&'static str>),
    KeepAwake(&'static str),
    /// GPU jobs stand still on battery from this charge down.
    RestBelow(u32),
    AfterFinish(&'static str),
    /// The one-time "sleep when done" was used: switch the setting off again.
    Disarm,
    /// Shut down in so many minutes.
    PlanIn(u32),
    /// The planned shutdown happens now, was stopped or was missed: switch the plan off.
    PlanOver,
    /// The charge limit: from the small battery, its menu or the keys.
    Charge(hold::Turn),
    /// Show the small battery next to the clock or not.
    BatteryIcon(bool),
    /// Windows keeps the small battery of this program file in sight from now on.
    BatteryIconPlaced(String),
    Quit,
}

type SaveMore = Box<dyn Fn() + Send + Sync>;

pub struct Services {
    pub ctx: egui::Context,
    /// False in screenshot runs: nothing is written to disk and nobody is notified.
    pub persist: bool,
    pub utc_offset: i64,
    pub training: training::Hub,
    pub alerts: alerts::Hub,
    /// The sessions of the games.
    pub fps: fpsruns::Hub,
    pub awake: awake::Hub,
    /// The planned shutdown.
    pub off: offtimer::Hub,
    /// A widget is on screen (its own window, or the main window as one).
    pub widget_shown: AtomicBool,
    settings: Mutex<Arc<UserSettings>>,
    info: Mutex<Option<Arc<StaticInfo>>>,
    commands: Mutex<Vec<UiCmd>>,
    save_more: OnceLock<SaveMore>,
}

static SERVICES: OnceLock<Services> = OnceLock::new();

pub fn start(ctx: &egui::Context, settings: &UserSettings, persist: bool) -> &'static Services {
    SERVICES.get_or_init(|| Services {
        ctx: ctx.clone(),
        persist,
        utc_offset: crate::sources::win::local_utc_offset_seconds(),
        training: training::new_hub(),
        alerts: alerts::new_hub(),
        fps: fpsruns::new_hub(),
        awake: awake::new_hub(),
        off: offtimer::new_hub(),
        widget_shown: AtomicBool::new(false),
        settings: Mutex::new(Arc::new(settings.clone())),
        info: Mutex::new(None),
        commands: Mutex::new(Vec::new()),
        save_more: OnceLock::new(),
    })
}

pub fn get() -> Option<&'static Services> {
    SERVICES.get()
}

/// The settings in use; the defaults while the services are not running (tests).
pub fn settings() -> Arc<UserSettings> {
    static DEFAULTS: OnceLock<Arc<UserSettings>> = OnceLock::new();
    match SERVICES.get().and_then(|s| s.settings.lock().ok().map(|g| Arc::clone(&g))) {
        Some(settings) => settings,
        None => Arc::clone(DEFAULTS.get_or_init(Default::default)),
    }
}

impl Services {
    /// Called every frame with the settings of the window; copies them only when they changed.
    pub fn update_settings(&self, settings: &UserSettings) {
        if let Ok(mut current) = self.settings.lock() {
            if **current != *settings {
                *current = Arc::new(settings.clone());
            }
        }
    }

    /// What is known about this PC; None until the first reading.
    pub fn info(&self) -> Option<Arc<StaticInfo>> {
        self.info.lock().ok()?.clone()
    }

    pub fn send(&self, command: UiCmd) {
        if let Ok(mut queue) = self.commands.lock() {
            if !queue.contains(&command) {
                queue.push(command);
            }
        }
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    pub fn take_commands(&self) -> Vec<UiCmd> {
        self.commands.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
    }

    /// Registers what else has to reach the disk before Windows ends the process.
    pub fn also_save(&self, save: impl Fn() + Send + Sync + 'static) {
        let _ = self.save_more.set(Box::new(save));
    }

    /// Writes everything that is only in memory (Pulse or Windows is closing).
    pub fn save_all(&self) {
        if self.persist {
            training::save_now(&self.training);
            fpsruns::save_now(&self.fps);
            if settings().screen_on {
                screentime::save_now();
            }
            if settings().data_on {
                datause::save_now();
            }
            #[cfg(windows)]
            trail::save_now();
            if let Some(save) = self.save_more.get() {
                save();
            }
        }
    }
}

/// Work done on the sampler thread after each sample.
#[derive(Default)]
pub struct Worker {
    health: health::Keeper,
    profiles: profiles::Watcher,
    hold: hold::Follower,
    rest: batteryrest::Keeper,
    data: datause::Keeper,
    screen: screentime::Keeper,
    clean: autoclean::Keeper,
    devices: neighbours::Watcher,
    starts: starts::Keeper,
    share: share::Keeper,
    #[cfg(windows)]
    trail: trail::Keeper,
    #[cfg(windows)]
    windows: crate::winhealth::Keeper,
    #[cfg(windows)]
    optimize: crate::optimize::Keeper,
    /// The slow ones among them are asked every half a minute.
    slowly: f64,
    /// First sample seen, and whether Windows' log is being watched.
    begun: f64,
    watching: bool,
}

/// The watcher of the event log starts when the window is up and the PC is calm again.
const WATCH_AFTER_S: f64 = 20.0;

impl Worker {
    pub fn tick(&mut self, snap: &Snapshot, info: &Arc<StaticInfo>) {
        let Some(services) = get() else { return };
        if let Ok(mut known) = services.info.lock() {
            if !known.as_ref().is_some_and(|known| Arc::ptr_eq(known, info)) {
                *known = Some(Arc::clone(info));
            }
        }
        let set = settings();
        let events = training::tick(&services.training, snap, &set, services.persist);
        if services.persist {
            self.rest.tick(services, snap, &set);
        }
        let ended: Vec<training::Record> = events.iter().filter_map(|e| if let Event::Ended(r) = e { Some(r.clone()) } else { None }).collect();
        awake::tick(&services.awake, &services.training, &ended, snap, &set, services.persist);
        if services.awake.lock().map(|a| matches!(a.phase, awake::Phase::Countdown { .. })).unwrap_or(false) {
            // the window with "Cancel" has to come up even when nothing of Pulse is on screen
            services.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        offtimer::tick(services, snap, &set);
        alerts::tick(&services.alerts, snap, &set, &events, services.persist);
        for session in fpsruns::tick(&services.fps, snap, &set, services.persist) {
            alerts::session_over(&services.alerts, &set, services.persist, &session);
        }
        crate::sources::command::wake(false);
        #[cfg(windows)]
        self.optimize.tick(services, snap, &set);
        if services.persist || datause::for_a_picture() {
            self.data.tick(services, snap, &set);
        }
        #[cfg(windows)]
        if services.persist || datause::for_a_real_picture() {
            self.trail.tick(services, snap, &set);
        }
        if services.persist || share::for_a_picture() {
            self.share.tick(services, snap, info, &set);
        }
        if services.persist {
            self.health.tick(snap, info, services, &set);
            self.profiles.tick(services, snap, &set);
            self.hold.tick(&set, info, snap);
            self.screen.tick(snap.t_unix, &set, services.utc_offset);
            let gpu_job = services.training.lock().is_ok_and(|training| training.active.iter().any(|run| !run.idle()));
            self.clean.tick(services, &set, gpu_job);
            self.devices.tick(services, snap);
            if (snap.t_unix - self.slowly).abs() >= 30.0 {
                self.slowly = snap.t_unix;
                self.starts.tick(snap.t_unix);
                #[cfg(windows)]
                self.windows.tick(services, set.windows_on, snap.t_unix);
            }
            if self.begun == 0.0 {
                self.begun = snap.t_unix;
                privacy::start_watching(services);
            }
            if !self.watching && snap.t_unix - self.begun > WATCH_AFTER_S {
                self.watching = true;
                reliability::start_watching(services);
                trust::start_watching(services);
            }
            let look = match services.training.lock() {
                Ok(training) => tray::look(snap, &set, training.main_run()),
                Err(_) => return,
            };
            tray::set(look);
            tray::set_battery(hold::icon(&set, info, snap.keeper.as_ref()));
        }
    }
}
