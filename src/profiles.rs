//! Profiles: Heavy load, Gaming and Quiet, each with its own power mode, overlay, pace of the
//! readings, display rate and wake lock. What was set before is written down while a profile is
//! in force and comes back when it ends, also after a crash.

use std::sync::Mutex;

use crate::engine::{self, Services, UiCmd};
use crate::settings::UserSettings;
use crate::snapshot::Snapshot;
use crate::sources::{display, powermode, win};

pub const TRAINING: &str = "training";
pub const GAMING: &str = "gaming";
pub const QUIET: &str = "quiet";
/// Leaves an item the way it is.
pub const KEEP: &str = "keep";

pub fn title(key: &str) -> &'static str {
    match key {
        TRAINING => "Heavy load",
        GAMING => "Gaming",
        QUIET => "Quiet",
        _ => "None",
    }
}

fn standard(key: &str) -> &'static str {
    match key {
        TRAINING => "power=best;refresh=2000;awake=training",
        GAMING => "power=best;overlay=on;refresh=500;hz=max",
        QUIET => "power=saver;overlay=off;refresh=3000;hz=60",
        _ => "",
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item {
    /// Windows' power mode.
    Power,
    /// The highest speed of the processor, in percent; 99 = without its boost.
    Speed,
    Overlay,
    /// How often Pulse reads.
    Refresh,
    /// Refresh rate of the displays.
    Rate,
    Awake,
    /// The least speed of the fans, and the highest clock of the graphics card. Not carried out here:
    /// the keeper looks what the profile in force wants (`hold`).
    Fan,
    Clock,
}

impl Item {
    pub const ALL: [Item; 8] = [Item::Power, Item::Speed, Item::Overlay, Item::Refresh, Item::Rate, Item::Awake, Item::Fan, Item::Clock];

    fn key(self) -> &'static str {
        match self {
            Item::Power => "power",
            Item::Speed => "cpu",
            Item::Overlay => "overlay",
            Item::Refresh => "refresh",
            Item::Rate => "hz",
            Item::Awake => "awake",
            Item::Fan => "fan",
            Item::Clock => "clock",
        }
    }
}

/// A value for some of the items.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Values([String; 8]);

impl Values {
    pub fn get(&self, item: Item) -> Option<&str> {
        Some(self.0[item as usize].as_str()).filter(|v| !v.is_empty() && *v != KEEP)
    }

    fn put(&mut self, item: Item, value: &str) {
        self.0[item as usize] = value.to_owned();
    }

    fn parse(text: &str) -> Values {
        let mut values = Values::default();
        for (key, value) in text.split(';').filter_map(|part| part.split_once('=')) {
            if let Some(item) = Item::ALL.into_iter().find(|i| i.key() == key) {
                values.put(item, value);
            }
        }
        values
    }

    fn text(&self) -> String {
        Item::ALL.iter().filter_map(|i| self.get(*i).map(|v| format!("{}={v}", i.key()))).collect::<Vec<_>>().join(";")
    }
}

/// The profile in force and what was set before it; only the items it changes are written down.
#[derive(Default)]
struct Record {
    on: String,
    /// The computer this was written on: Pulse travels on USB sticks.
    pc: String,
    before: Values,
}

impl Record {
    fn parse(text: &str) -> Record {
        let word = |key: &str| text.split(';').filter_map(|part| part.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.to_owned()).unwrap_or_default();
        Record { on: word("on"), pc: word("pc"), before: Values::parse(text) }
    }

    fn text(&self) -> String {
        format!("on={};pc={};{}", self.on, self.pc, self.before.text())
    }
}

fn own_text<'a>(set: &'a UserSettings, key: &str) -> &'a str {
    match key {
        TRAINING => &set.profile_training,
        GAMING => &set.profile_gaming,
        QUIET => &set.profile_quiet,
        _ => "",
    }
}

/// What a profile sets.
pub fn definition(set: &UserSettings, key: &str) -> Values {
    let own = own_text(set, key);
    Values::parse(if own.is_empty() { standard(key) } else { own })
}

/// The profile in force now, by hand or by itself; empty when there is none.
pub fn in_force(set: &UserSettings) -> &str {
    set.profile_restore.strip_prefix("on=").and_then(|rest| rest.split(';').next()).unwrap_or("")
}

/// "99" for mains and battery, or "100/80" as it was read.
fn speeds(value: &str) -> Option<(u32, u32)> {
    let (mains, battery) = value.split_once('/').unwrap_or((value, value));
    Some((mains.parse().ok()?, battery.parse().ok()?))
}

/// The least fan speed the profile in force wants, in percent; 0 = none.
pub fn least_fan_speed(set: &UserSettings) -> u8 {
    definition(set, in_force(set)).get(Item::Fan).and_then(|value| value.parse().ok()).filter(|speed| crate::sources::fans::CHOICES.contains(speed)).unwrap_or(0)
}

/// The highest clock of the graphics card the profile in force wants, in MHz; 0 = none.
pub fn card_clock(set: &UserSettings) -> u16 {
    definition(set, in_force(set)).get(Item::Clock).and_then(|value| value.parse().ok()).unwrap_or(0)
}

/// What Windows has set, or is about to have.
#[derive(Default)]
struct Pc {
    name: String,
    power: Option<powermode::Choice>,
    speed: Option<(u32, u32)>,
    displays: Vec<display::Display>,
    underway: Vec<Order>,
}

type Order = (Item, String);

impl Pc {
    fn read() -> Pc {
        Pc {
            name: win::host_name().replace([';', '='], ""),
            power: powermode::chosen(),
            speed: powermode::speed_limit(),
            displays: display::displays(),
            underway: WORK.lock().map(|w| w.doing.iter().chain(&w.waiting).cloned().collect()).unwrap_or_default(),
        }
    }

    fn now(&self, item: Item, set: &UserSettings) -> Option<String> {
        if let Some((_, value)) = self.underway.iter().rev().find(|(i, _)| *i == item) {
            return Some(value.clone());
        }
        match item {
            Item::Power => self.power.as_ref().map(|c| c.text()),
            Item::Speed => self.speed.map(|(mains, battery)| format!("{mains}/{battery}")),
            Item::Overlay => Some(if set.overlay_visible { "on" } else { "off" }.to_owned()),
            Item::Refresh => Some(set.interval_ms.to_string()),
            Item::Rate => (!self.displays.is_empty()).then(|| display::text(&self.displays)),
            Item::Awake => Some(set.keep_awake.clone()),
            Item::Fan | Item::Clock => None,
        }
    }

    fn fits(&self, item: Item, value: &str) -> bool {
        match item {
            Item::Power => self.power.as_ref().is_some_and(|c| c.fits(value)),
            Item::Speed => self.speed.is_some() && self.speed == speeds(value),
            Item::Rate => display::fits(value, &self.displays),
            _ => false,
        }
    }
}

/// Puts the profile `key` in force ("" = none) and answers with what Windows has to change.
fn force(set: &mut UserSettings, key: &str, pc: &Pc) -> Vec<Order> {
    let old = Record::parse(&set.profile_restore);
    let wanted = definition(set, key);
    let mut before = Values::default();
    let mut orders = Vec::new();
    for item in Item::ALL {
        let value = match (wanted.get(item), old.before.get(item)) {
            (Some(value), known) => {
                // what cannot be read could not be put back either
                let Some(base) = known.map(str::to_owned).or_else(|| pc.now(item, set)) else { continue };
                before.put(item, &base);
                value.to_owned()
            }
            (None, Some(base)) => base.to_owned(),
            (None, None) => continue,
        };
        match item {
            Item::Overlay => set.overlay_visible = value == "on",
            Item::Refresh => set.interval_ms = value.parse().unwrap_or(set.interval_ms),
            Item::Awake => set.keep_awake = value,
            Item::Power | Item::Speed | Item::Rate => orders.push((item, value)),
            Item::Fan | Item::Clock => {}
        }
    }
    set.profile_restore = if key.is_empty() { String::new() } else { Record { on: key.to_owned(), pc: pc.name.clone(), before }.text() };
    orders
}

/// Before the profile comes back at a start: what counts as "before" now. Pulse gave Windows its
/// own settings back when it closed, and somebody may have changed them since; after a crash the
/// values of the profile are still set.
fn refresh_record(set: &mut UserSettings, pc: &Pc) {
    let mut record = Record::parse(&set.profile_restore);
    let ours = definition(set, &record.on);
    for item in [Item::Power, Item::Speed, Item::Rate] {
        let still_set = record.pc == pc.name && ours.get(item).is_some_and(|value| pc.fits(item, value));
        if record.before.get(item).is_some() && !still_set {
            let now = pc.now(item, set).unwrap_or_default();
            record.before.put(item, &now);
        }
    }
    record.pc = pc.name.clone();
    set.profile_restore = record.text();
}

// ---- what the windows and the tray icon use ----------------------------------------------

/// At the start: the profile chosen by hand is in force again, one that came by itself is not.
pub fn begin(set: &mut UserSettings) {
    if in_force(set).is_empty() && set.profile.is_empty() {
        return;
    }
    let pc = Pc::read();
    if !in_force(set).is_empty() {
        refresh_record(set, &pc);
    }
    let key = set.profile.clone();
    carry_out(force(set, &key, &pc));
}

/// Puts a profile in force, or none with an empty key.
pub fn switch(set: &mut UserSettings, key: &str) {
    if in_force(set) != key {
        carry_out(force(set, key, &Pc::read()));
    }
}

/// The choice by hand, which also stays after a restart.
pub fn choose(set: &mut UserSettings, key: &str) {
    set.profile = key.to_owned();
    switch(set, key);
}

/// Changes what a profile does; one that is in force follows at once.
pub fn change(set: &mut UserSettings, key: &str, item: Item, value: &str) {
    let mut values = definition(set, key);
    values.put(item, value);
    // "nothing at all" must not read as "never changed"
    let text = Some(values.text()).filter(|t| !t.is_empty()).unwrap_or_else(|| format!("power={KEEP}"));
    let text = if text == standard(key) { String::new() } else { text };
    match key {
        TRAINING => set.profile_training = text,
        GAMING => set.profile_gaming = text,
        QUIET => set.profile_quiet = text,
        _ => return,
    }
    if in_force(set) == key {
        carry_out(force(set, key, &Pc::read()));
    }
}

/// The user switches the overlay on although the profile in force keeps it off: from now on this
/// profile leaves the overlay alone, or it would be gone again with the next start.
pub fn overlay_by_hand(set: &mut UserSettings) {
    let key = in_force(set).to_owned();
    if definition(set, &key).get(Item::Overlay) == Some("off") {
        change(set, &key, Item::Overlay, KEEP);
    }
}

/// Whether a profile was changed by the user.
pub fn is_own(set: &UserSettings, key: &str) -> bool {
    !own_text(set, key).is_empty()
}

/// Back to what the profile does out of the box.
pub fn to_standard(set: &mut UserSettings, key: &str) {
    match key {
        TRAINING => set.profile_training.clear(),
        GAMING => set.profile_gaming.clear(),
        QUIET => set.profile_quiet.clear(),
        _ => return,
    }
    if in_force(set) == key {
        carry_out(force(set, key, &Pc::read()));
    }
}

/// Gives Windows its own settings back when Pulse ends. `all` is false while Windows signs out:
/// there the display goes back by itself.
pub fn put_back(set: &UserSettings, all: bool) {
    let before = Record::parse(&set.profile_restore).before;
    if in_force(set).is_empty() || !engine::get().is_some_and(|s| s.persist) {
        return;
    }
    // an order that is still on its way would come after this one
    for _ in 0..60 {
        match WORK.lock() {
            Ok(mut work) => {
                work.waiting.clear();
                if !work.running {
                    break;
                }
            }
            Err(_) => return,
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for item in [Item::Power, Item::Speed, Item::Rate] {
        if let Some(value) = before.get(item).filter(|_| all || item != Item::Rate) {
            let _ = tell_windows(item, value);
        }
    }
}

// ---- telling Windows ---------------------------------------------------------------------

/// Changes to Windows run on a thread of their own: a display needs a second or two.
#[derive(Default)]
struct Work {
    waiting: Vec<Order>,
    doing: Option<Order>,
    running: bool,
    refused: Option<(Item, String)>,
}

static WORK: Mutex<Work> = Mutex::new(Work { waiting: Vec::new(), doing: None, running: false, refused: None });

/// Why Windows did not take the last change.
pub fn refused() -> Option<(Item, String)> {
    WORK.lock().ok().and_then(|w| w.refused.clone())
}

fn carry_out(orders: Vec<Order>) {
    let Some(services) = engine::get().filter(|s| s.persist && !orders.is_empty()) else { return };
    let Ok(mut work) = WORK.lock() else { return };
    for order in orders {
        work.waiting.retain(|o| o.0 != order.0);
        work.waiting.push(order);
    }
    work.refused = None;
    if work.running {
        return;
    }
    work.running = std::thread::Builder::new()
        .name("profile".to_owned())
        .spawn(move || {
            while let Some((item, value)) = next_order() {
                if let (Err(why), Ok(mut work)) = (tell_windows(item, &value), WORK.lock()) {
                    work.refused = Some((item, why));
                }
                services.ctx.request_repaint();
            }
        })
        .is_ok();
}

fn next_order() -> Option<Order> {
    let mut work = WORK.lock().ok()?;
    work.doing = (!work.waiting.is_empty()).then(|| work.waiting.remove(0));
    work.running = work.doing.is_some();
    work.doing.clone()
}

fn tell_windows(item: Item, value: &str) -> Result<(), String> {
    if std::env::var_os("PULSE_DRY_RUN").is_some() {
        use std::io::Write;
        let path = crate::settings::data_dir().join("dry-run.txt");
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "would now set {} to {value}", item.key());
        }
        return Ok(());
    }
    match item {
        Item::Power => powermode::choose(value),
        Item::Speed => speeds(value).map_or(Ok(()), |(mains, battery)| powermode::set_speed_limit(mains, battery)),
        Item::Rate => display::set(value),
        _ => Ok(()),
    }
}

// ---- switching by itself -----------------------------------------------------------------

/// A game counts after this long in front, and is over this long after it left.
const GAME_SEEN_S: f64 = 5.0;
const GAME_GONE_S: f64 = 10.0;
/// Share of the graphics card's 3D engine from which a full-screen program counts as a game.
const GAME_LOAD: f32 = 15.0;

/// Programs that fill the screen and use the graphics card without being a game.
const NO_GAMES: [&str; 26] = [
    "pulse", "explorer", "dwm", "chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "vlc", "mpv", "mpc-hc64", "mpc-be64", "potplayermini64", "wmplayer", "video.ui",
    "microsoft.media.player", "netflix", "powerpnt", "obs64", "code", "windowsterminal", "lockapp", "photos", "mstsc",
];

/// Notices a training or a game and asks for the profile that goes with it.
#[derive(Default)]
pub struct Watcher {
    looked: f64,
    seen_since: Option<f64>,
    last_seen: f64,
    gaming: bool,
    asked: Option<&'static str>,
}

impl Watcher {
    pub fn tick(&mut self, services: &Services, snap: &Snapshot, set: &UserSettings) {
        let now = snap.t_unix;
        let wanted = if !set.profile_auto {
            *self = Watcher { asked: self.asked, ..Watcher::default() };
            None
        } else if now - self.looked < 2.0 {
            return;
        } else {
            self.looked = now;
            let training = services.training.lock().is_ok_and(|t| t.main_run().is_some());
            self.decide(now, game_in_front(snap), training)
        };
        if wanted != self.asked {
            self.asked = wanted;
            services.send(UiCmd::AutoProfile(wanted));
        }
    }

    /// Short looks at something else do not end a game, and a splash screen does not start one.
    fn decide(&mut self, now: f64, game: bool, training: bool) -> Option<&'static str> {
        if game {
            let since = *self.seen_since.get_or_insert(now);
            self.last_seen = now;
            self.gaming |= now - since >= GAME_SEEN_S;
        } else {
            self.seen_since = None;
            self.gaming &= now - self.last_seen < GAME_GONE_S;
        }
        if self.gaming {
            Some(GAMING)
        } else {
            training.then_some(TRAINING)
        }
    }
}

fn game_in_front(snap: &Snapshot) -> bool {
    let Some(pid) = win::full_screen_program() else { return false };
    snap.processes.iter().find(|p| p.pid == pid).is_some_and(|p| {
        let name = p.name.to_ascii_lowercase();
        p.gpu_pct >= GAME_LOAD && !NO_GAMES.contains(&name.as_str())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Power modes as the system names them.
    #[cfg(windows)]
    const USUAL: &str = "381b4222-f694-41f0-9685-ff5bb260df2e/00000000-0000-0000-0000-000000000000/961cc777-2547-4f9d-8174-7d86181b8a7a";
    #[cfg(windows)]
    const FAST: &str = "381b4222-f694-41f0-9685-ff5bb260df2e/ded574b5-45a0-4f42-8737-46345c09c238/ded574b5-45a0-4f42-8737-46345c09c238";
    #[cfg(windows)]
    const SPARING: &str = "381b4222-f694-41f0-9685-ff5bb260df2e/961cc777-2547-4f9d-8174-7d86181b8a7a/961cc777-2547-4f9d-8174-7d86181b8a7a";
    #[cfg(not(windows))]
    const USUAL: &str = "balanced";
    #[cfg(not(windows))]
    const FAST: &str = "performance";
    #[cfg(not(windows))]
    const SPARING: &str = "power-saver";

    fn pc() -> Pc {
        Pc {
            name: "HERE".to_owned(),
            power: powermode::Choice::parse(USUAL),
            speed: Some((100, 90)),
            displays: vec![display::Display { device: r"\\.\DISPLAY1".to_owned(), hz: 60, rates: vec![60, 144] }],
            underway: Vec::new(),
        }
    }

    fn power_of(pc: &Pc) -> String {
        pc.power.as_ref().unwrap().text()
    }

    fn order(orders: &[Order], item: Item) -> Option<&str> {
        orders.iter().find(|o| o.0 == item).map(|o| o.1.as_str())
    }

    #[test]
    fn everything_comes_back_after_a_profile() {
        let mut set = UserSettings { interval_ms: 250, keep_awake: "off".to_owned(), ..Default::default() };
        let (first, pc) = (set.clone(), pc());

        let orders = force(&mut set, GAMING, &pc);
        assert_eq!(in_force(&set), GAMING);
        assert!(set.overlay_visible && set.interval_ms == 500);
        assert_eq!((order(&orders, Item::Power), order(&orders, Item::Rate)), (Some("best"), Some("max")));

        // from one to the next: training leaves overlay and display alone, so they go back
        let orders = force(&mut set, TRAINING, &pc);
        assert!(!set.overlay_visible && set.interval_ms == 2000 && set.keep_awake == "training");
        assert_eq!((order(&orders, Item::Power), order(&orders, Item::Rate)), (Some("best"), Some(r"\\.\DISPLAY1:60")));

        let orders = force(&mut set, "", &pc);
        assert_eq!(order(&orders, Item::Power), Some(power_of(&pc).as_str()));
        assert_eq!(order(&orders, Item::Rate), None, "training never touched the display");
        assert_eq!(set, first);
    }

    #[test]
    fn the_speed_of_the_processor_comes_back_for_both_sources() {
        let mut set = UserSettings { profile_quiet: "cpu=99".to_owned(), ..Default::default() };
        let pc = pc();
        assert_eq!(order(&force(&mut set, QUIET, &pc), Item::Speed), Some("99"));
        assert_eq!(order(&force(&mut set, "", &pc), Item::Speed), Some("100/90"));
        assert_eq!((speeds("99"), speeds("100/90"), speeds("fast")), (Some((99, 99)), Some((100, 90)), None));
        assert!(pc.fits(Item::Speed, "100/90") && !pc.fits(Item::Speed, "100"));
    }

    #[test]
    fn what_was_before_is_read_again_at_the_start() {
        let mut set = UserSettings::default();
        let mut pc = pc();
        force(&mut set, GAMING, &pc);
        let kept = set.profile_restore.clone();

        // a crash: the values of the profile are still set and must not become "before"
        pc.power = powermode::Choice::parse(FAST);
        pc.displays[0].hz = 144;
        refresh_record(&mut set, &pc);
        assert_eq!(set.profile_restore, kept);

        // closed properly, and somebody chose another mode since
        pc.power = powermode::Choice::parse(SPARING);
        refresh_record(&mut set, &pc);
        assert_eq!(Record::parse(&set.profile_restore).before.get(Item::Power), Some(power_of(&pc).as_str()));

        // the stick is in another computer now
        pc.name = "ELSEWHERE".to_owned();
        refresh_record(&mut set, &pc);
        let record = Record::parse(&set.profile_restore);
        assert_eq!((record.pc.as_str(), record.before.get(Item::Rate)), ("ELSEWHERE", Some(r"\\.\DISPLAY1:144")));
    }

    #[test]
    fn a_change_on_its_way_counts_as_done() {
        let mut set = UserSettings::default();
        let mut pc = pc();
        pc.displays[0].hz = 144;
        pc.underway = vec![(Item::Rate, r"\\.\DISPLAY1:60".to_owned())];
        force(&mut set, GAMING, &pc);
        assert_eq!(Record::parse(&set.profile_restore).before.get(Item::Rate), Some(r"\\.\DISPLAY1:60"));
    }

    #[test]
    fn own_values_survive_the_settings_file() {
        let mut set = UserSettings::default();
        change(&mut set, QUIET, Item::Power, KEEP);
        change(&mut set, QUIET, Item::Refresh, "5000");
        assert_eq!(set.profile_quiet, "overlay=off;refresh=5000;hz=60");
        assert!(is_own(&set, QUIET) && !is_own(&set, GAMING));
        for item in Item::ALL {
            change(&mut set, QUIET, item, KEEP);
        }
        assert!(is_own(&set, QUIET), "a profile that does nothing is not the standard one");
        assert_eq!(definition(&set, QUIET).text(), "");
        to_standard(&mut set, QUIET);
        assert_eq!(definition(&set, QUIET).get(Item::Power), Some("saver"));
        // going back by hand is the standard again
        change(&mut set, GAMING, Item::Rate, "60");
        change(&mut set, GAMING, Item::Rate, "max");
        assert!(!is_own(&set, GAMING));
    }

    #[test]
    fn the_overlay_by_hand_wins_over_a_profile() {
        let mut set = UserSettings { overlay_visible: true, ..Default::default() };
        force(&mut set, QUIET, &pc());
        assert!(!set.overlay_visible);
        overlay_by_hand(&mut set);
        set.overlay_visible = true;
        assert_eq!(definition(&set, QUIET).get(Item::Overlay), None);
        assert_eq!(definition(&set, QUIET).get(Item::Refresh), Some("3000"));
        // the next start
        force(&mut set, QUIET, &pc());
        assert!(set.overlay_visible);

        // no profile in force, or one that shows the overlay anyway: nothing to change
        let mut set = UserSettings::default();
        overlay_by_hand(&mut set);
        force(&mut set, GAMING, &pc());
        overlay_by_hand(&mut set);
        assert!([TRAINING, GAMING, QUIET].iter().all(|key| !is_own(&set, key)));
    }

    #[test]
    fn games_need_a_moment() {
        let mut watcher = Watcher::default();
        assert_eq!(watcher.decide(100.0, true, true), Some(TRAINING));
        assert_eq!(watcher.decide(104.0, true, true), Some(TRAINING));
        assert_eq!(watcher.decide(106.0, true, true), Some(GAMING));
        assert_eq!(watcher.decide(110.0, false, false), Some(GAMING), "a short look at something else");
        assert_eq!(watcher.decide(112.0, true, false), Some(GAMING));
        assert_eq!(watcher.decide(123.0, false, false), None);
        assert_eq!(watcher.decide(125.0, false, true), Some(TRAINING));
    }
}
