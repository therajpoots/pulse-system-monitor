//! The charge limit and the fan speed: what the settings ask for, and how it gets to the keeper
//! (`sources::keeper`), which alone may speak to the firmware.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::charge_sign::Sign;
use crate::profiles;
use crate::settings::UserSettings;
use crate::snapshot::{Snapshot, StaticInfo};
use crate::sources::charge::{self, Doing, Plan};
use crate::sources::firmware::NOT_SUPPORTED;
use crate::sources::helper::Job;
use crate::sources::keeper::{self, Order, State};
use crate::sources::win::{self, PowerStatus};
use crate::tray;

/// What should be held.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wish {
    pub plan: Option<Plan>,
    /// The least fan speed in percent; 0 = left to the firmware.
    pub least: u8,
    /// The highest clock of the graphics card in MHz; 0 = left to the driver.
    pub clock: u16,
}

/// What this laptop offers; nothing when its firmware has refused before.
pub fn charge_offer<'a>(set: &UserSettings, info: &'a StaticInfo) -> Option<&'a charge::Offer> {
    info.charge.as_ref().filter(|offer| set.charge_refused != offer.model)
}

/// What a refusal is remembered for: Pulse travels on USB sticks. Boards of home-built PCs may have no
/// name.
fn this_pc(info: &StaticInfo) -> String {
    Some(charge::model(&info.smbios)).filter(|model| !model.is_empty()).unwrap_or_else(|| "a PC without a name".to_owned())
}

/// A graphics card whose fans can be told how fast to turn.
pub fn has_fans(set: &UserSettings, info: &StaticInfo) -> bool {
    info.card_fans && (set.fans_refused.is_empty() || set.fans_refused != this_pc(info))
}

/// A graphics card whose clock can be held down.
pub fn has_clock(set: &UserSettings, info: &StaticInfo) -> bool {
    KEEPER && !info.card_clocks.is_empty() && (set.clocks_refused.is_empty() || set.clocks_refused != this_pc(info))
}

/// The levels as the user set them.
pub fn chosen(set: &UserSettings) -> Plan {
    Plan { limit: set.charge_limit, resume: set.charge_resume }
}

pub fn wish(set: &UserSettings, info: &StaticInfo) -> Wish {
    Wish {
        plan: charge_offer(set, info).filter(|_| set.charge_on).map(|offer| offer.reach.fit(chosen(set))),
        least: if has_fans(set, info) { profiles::least_fan_speed(set) } else { 0 },
        clock: if has_clock(set, info) { profiles::card_clock(set) } else { 0 },
    }
}

/// Pulse is being removed: the battery charges as always and the fans are free again.
pub fn leave() {
    if KEEPER && keeper::send(Order::Leave) {
        for _ in 0..80 {
            std::thread::sleep(Duration::from_millis(100));
            if keeper::state().is_none() {
                break;
            }
        }
    }
}

/// The start of the keeper, while Windows asks and afterwards.
pub fn job() -> &'static Job {
    static JOB: OnceLock<Job> = OnceLock::new();
    JOB.get_or_init(Job::default)
}

/// A program of its own keeps the level and the fans, and hears of every change. On Linux the firmware
/// holds the level by itself, and every change goes through the helper.
pub const KEEPER: bool = cfg!(windows);

/// Starts the keeper when something should be held; Windows asks the user first. One that runs
/// already hears of the wish without a question.
pub fn ask(ctx: &egui::Context, set: &UserSettings, info: &StaticInfo) {
    ask_then(ctx, set, info, |_| {});
}

/// `then` hears whether it worked, on another thread; nothing when there is nothing to ask for.
fn ask_then(ctx: &egui::Context, set: &UserSettings, info: &StaticInfo, then: impl FnOnce(bool) + Send + 'static) {
    ask_for(ctx, wish(set, info), then);
}

/// The keeper has to be there for the measurement of the clocks; `then` hears whether it is.
pub fn ask_for_clock(ctx: &egui::Context, set: &UserSettings, info: &StaticInfo, clock: u16, then: impl FnOnce(bool) + Send + 'static) {
    ask_for(ctx, Wish { clock, ..wish(set, info) }, then);
}

fn ask_for(ctx: &egui::Context, wish: Wish, then: impl FnOnce(bool) + Send + 'static) {
    let held = keeper::state();
    if !KEEPER {
        let held = held.and_then(|state| state.charge).map(|charge| charge.plan);
        if wish.plan.is_none() && held.is_some() {
            job().start(ctx, &["charge", "release"], "charge the battery to 100 % again", "", then);
            return;
        }
        if wish.plan.is_none() || wish.plan == held {
            return;
        }
    } else if wish == Wish::default() || held.is_some_and(|state| !state.old || wish.clock == 0) {
        return;
    }
    let (limit, resume) = wish.plan.map_or((0, 0), |plan| (plan.limit, plan.resume));
    let numbers = [u16::from(limit), u16::from(resume), u16::from(wish.least), wish.clock].map(|number| number.to_string());
    let parts = [(wish.plan.is_some(), "hold the battery at the chosen level"), (wish.least > 0, "control the fans of the graphics card"), (wish.clock > 0, "hold down the clock of the graphics card")];
    let what: Vec<&str> = parts.iter().filter(|(wanted, _)| *wanted).map(|(_, words)| *words).collect();
    job().start(ctx, &["keeper", &numbers[0], &numbers[1], &numbers[2], &numbers[3]], &what.join(" and "), "", then);
}

/// What the small battery, its menu or the keys ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    /// The limit or 100 %, whichever it is not now.
    Other,
    Limit(bool),
    /// The limit, at this level.
    At(u8),
    /// A full charge this once, or back to the limit.
    Full(bool),
}

/// Does it at once. `then` gets the settings and how things stand afterwards; when Windows has to ask
/// first, that is on another thread and after the answer.
pub fn switch(ctx: &egui::Context, set: &mut UserSettings, info: &StaticInfo, turn: Turn, then: impl FnOnce(&UserSettings, Option<State>) + Send + 'static) {
    let Some(offer) = charge_offer(set, info) else { return };
    let state = keeper::state();
    let full = state.as_ref().and_then(|state| state.charge).is_some_and(|charge| charge.full);
    let waits = set.charge_on && state.is_none() && offer.reach.watched;
    let on = match turn {
        Turn::Other => !set.charge_on || full || waits,
        Turn::Limit(on) => on,
        Turn::At(level) => {
            let gap = set.charge_limit.saturating_sub(set.charge_resume);
            (set.charge_limit, set.charge_resume) = (level, level.saturating_sub(gap));
            true
        }
        Turn::Full(_) => true,
    };
    set.charge_on = on;
    job().forget();
    let full = turn == Turn::Full(true);
    let plan = offer.reach.fit(chosen(set));
    // the keeper needs a moment; until then this is how it will be
    let soon = |state: State| State { charge: on.then(|| foreseen(plan, full, win::power_status().unwrap_or_default())), ..state };
    match (on, state.filter(|_| KEEPER)) {
        (true, Some(state)) => {
            keeper::send(Order::Limit(plan));
            keeper::send(Order::Full(full));
            then(set, Some(soon(state)));
        }
        (false, Some(state)) => {
            keeper::send(Order::NoLimit);
            then(set, Some(soon(state)));
        }
        // nobody stops the charging
        (false, None) if KEEPER && offer.reach.watched => then(set, None),
        (false, None) if KEEPER => {
            let set = set.clone();
            job().start(ctx, &["charge", "release"], "charge the battery to 100 % again", "", move |_| then(&set, keeper::state()));
        }
        _ => {
            let set_now = set.clone();
            ask_then(ctx, set, info, move |_| then(&set_now, keeper::state()));
        }
    }
}

/// How the limit will do, before the keeper has said so.
fn foreseen(plan: Plan, full: bool, now: PowerStatus) -> charge::State {
    let percent = now.percent.unwrap_or(0);
    let doing = match () {
        _ if now.ac_online == Some(false) => Doing::OnBattery,
        _ if full => Doing::Full,
        _ if percent >= plan.limit => Doing::Resting,
        _ => Doing::Charging,
    };
    charge::State { doing, plan, percent, full, error: 0 }
}

/// What the charging does, as a sign and in words.
#[derive(Clone, Debug, PartialEq)]
pub struct Glance {
    pub sign: Sign,
    pub title: String,
    pub words: String,
}

/// None on a PC that has no charge limit.
pub fn glance(set: &UserSettings, info: &StaticInfo, now: &PowerStatus, state: Option<&State>) -> Option<Glance> {
    let offer = charge_offer(set, info)?;
    let limit = offer.reach.fit(chosen(set)).limit;
    let percent = now.percent.unwrap_or(0);
    let unplugged = now.ac_online == Some(false);
    let held = state.and_then(|state| state.charge);
    let once = set.charge_on && held.is_some_and(|held| held.full);
    let say = |sign: Sign, title: String, words: String| Some(Glance { sign, title, words });

    if unplugged {
        let limited = set.charge_on && !once;
        let next = match limited {
            true if percent >= limit => format!("On the charger it stays as it is: the limit is {limit} %"),
            true => format!("The charger will fill it up to {limit} %"),
            false => "The charger will fill it up to 100 %".to_owned(),
        };
        return say(Sign::Unplugged { limited, percent }, format!("On the battery, {percent} %"), next);
    }
    if !set.charge_on || once {
        let title = if percent >= 100 { "The battery is full".to_owned() } else { "Charging to 100 %".to_owned() };
        let rest = if once { format!("only this once, then up to {limit} % again") } else { format!("the limit of {limit} % is switched off") };
        return say(Sign::ToFull, title, format!("{percent} % now; {rest}"));
    }
    match held {
        Some(held) if held.error == charge::HOLDS_HIGHER => {
            return say(Sign::Asks, format!("The laptop charges above {limit} %"), "It may hold a level of its own, often 60 or 80 %".to_owned());
        }
        Some(held) if held.error != 0 => return say(Sign::Asks, "The charge limit does not work now".to_owned(), "The firmware does not answer; Pulse tries again".to_owned()),
        None if offer.reach.watched && state.is_none() => {
            let title = if job().running().is_some() { "Say yes to Windows' question" } else { "The charge limit waits for your yes" };
            return say(Sign::Asks, title.to_owned(), "Windows asks once after each start of the PC".to_owned());
        }
        _ => {}
    }
    if held.map_or(percent >= limit, |held| held.doing == Doing::Resting) {
        say(Sign::Resting, "Charging is off".to_owned(), format!("{percent} %, limit {limit} %; the laptop runs from the charger"))
    } else {
        say(Sign::UpToLimit, format!("Charging up to {limit} %"), format!("{percent} % now, then it runs from the charger"))
    }
}

/// The icon of its own next to the clock. It comes when the limit is used for the first time, the keys
/// work from the beginning.
pub fn icon(set: &UserSettings, info: &StaticInfo, state: Option<&State>) -> tray::Battery {
    let now = win::power_status().unwrap_or_default();
    let Some(glance) = glance(set, info, &now, state) else { return tray::Battery::default() };
    let used = set.charge_on || !set.charge_known.is_empty();
    let click = if set.charge_keys { "Click or Ctrl+Win+B" } else { "Click" };
    let does = match glance.sign {
        Sign::Asks => "ask again".to_owned(),
        Sign::Resting | Sign::UpToLimit | Sign::Unplugged { limited: true, .. } => "charge to 100 %".to_owned(),
        Sign::ToFull | Sign::Unplugged { limited: false, .. } => format!("stop at {} %", set.charge_limit),
    };
    tray::Battery {
        sign: (used && set.charge_icon).then_some(glance.sign),
        tip: format!("{}\n{}\n{click}: {does}", glance.title, glance.words),
        keys: set.charge_keys,
    }
}

/// Shows on the screen and next to the clock how the charging stands now.
pub fn tell(set: &UserSettings, info: &StaticInfo, state: Option<&State>) {
    tray::set_battery(icon(set, info, state));
    if let Some(glance) = glance(set, info, &win::power_status().unwrap_or_default(), state) {
        crate::flash::show(glance);
    }
}

/// Something should be held and nobody does it.
pub fn missing(set: &UserSettings, info: &StaticInfo, state: Option<&State>) -> bool {
    let wish = wish(set, info);
    let nobody = match state {
        None => wish != Wish::default(),
        Some(state) => state.old && wish.clock > 0,
    };
    nobody && job().running().is_none()
}

/// Whether to ask for it by itself after a start of the PC. A laptop that holds its level alone
/// does not forget it.
pub fn worth_a_question(set: &UserSettings, info: &StaticInfo) -> bool {
    wish(set, info).least > 0 || wish(set, info).clock > 0 || info.charge.as_ref().is_some_and(|offer| offer.reach.watched || offer.open)
}

/// Remembers what was found out about this laptop. Returns words for the user when something
/// turned out to be impossible.
pub fn learn(set: &mut UserSettings, info: &StaticInfo, state: Option<&State>) -> Option<&'static str> {
    let wish = wish(set, info);
    let failed = job().failed() == Some(NOT_SUPPORTED) && state.is_none();
    let charge = state.and_then(|state| state.charge);
    if let Some(offer) = &info.charge {
        if charge.is_some_and(|charge| charge.error == 0) && set.charge_known != offer.model {
            set.charge_known = offer.model.clone();
        }
        if wish.plan.is_some() && (failed || charge.is_some_and(|charge| charge.error == NOT_SUPPORTED)) {
            set.charge_refused = offer.model.clone();
            set.charge_on = false;
            job().forget();
            return Some("This laptop does not let programs stop the charging, so the charge limit is gone from Pulse.");
        }
    }
    if wish.least > 0 && (failed || state.and_then(|state| state.fans).is_some_and(|fans| fans.error == NOT_SUPPORTED)) {
        set.fans_refused = this_pc(info);
        job().forget();
        return Some("The driver of this graphics card does not let programs control its fans, so the fan speed is gone from the profiles.");
    }
    if state.and_then(|state| state.clock).is_some_and(|clock| clock.error == NOT_SUPPORTED) || (failed && wish.clock > 0 && wish.least == 0) {
        set.clocks_refused = this_pc(info);
        job().forget();
        return Some("The driver of this graphics card does not let programs hold down its clock, so the clock is gone from the profiles.");
    }
    None
}

/// The orders that turn what is held into what is wanted.
fn orders(wish: Wish, state: &State) -> Vec<Order> {
    let mut orders = Vec::new();
    match (wish.plan, state.charge.map(|charge| charge.plan)) {
        (Some(plan), held) if held != Some(plan) => orders.push(Order::Limit(plan)),
        (None, Some(_)) => orders.push(Order::NoLimit),
        _ => {}
    }
    if state.fans.map_or(0, |fans| fans.chosen) != wish.least {
        orders.push(Order::Fans(wish.least));
    }
    // while the best clock is looked for, that has the say
    if !state.old && !crate::tune::running() && state.clock.map_or(0, |clock| clock.chosen) != wish.clock {
        orders.push(Order::Clock(wish.clock));
    }
    orders
}

/// Keeps the keeper in step with the settings, on the thread of the sampler.
#[derive(Default)]
pub struct Follower {
    greeted: bool,
    told: Vec<(Order, Instant)>,
    /// Readings in a row at which the card ran faster than it should, and when it was told again.
    too_fast: u32,
    told_again: Option<Instant>,
}

impl Follower {
    pub fn tick(&mut self, set: &UserSettings, info: &StaticInfo, snap: &Snapshot) {
        /// An order that did not help is repeated only now and then.
        const AGAIN: Duration = Duration::from_secs(10);
        if !KEEPER {
            return;
        }
        let Some(state) = &snap.keeper else {
            self.greeted = false;
            return;
        };
        if !self.greeted {
            self.greeted = keeper::send(Order::Pulse { there: true, keys: set.charge_keys });
        }
        self.told.retain(|(_, at)| at.elapsed() < AGAIN);
        for order in orders(wish(set, info), state) {
            if !self.told.iter().any(|(told, _)| *told == order) {
                keeper::send(order);
                self.told.push((order, Instant::now()));
            }
        }
        // a card that was switched off in between has forgotten its clock
        if let Some(clock) = state.clock.filter(|clock| clock.error == 0 && clock.chosen > 0 && !crate::tune::running()) {
            const MORE_MHZ: u32 = 45;
            let now = snap.gpus.iter().find_map(|gpu| gpu.nvml.as_ref()?.clk_graphics).unwrap_or(0);
            self.too_fast = if now > u32::from(clock.chosen) + MORE_MHZ { self.too_fast + 1 } else { 0 };
            if self.too_fast >= 3 && self.told_again.is_none_or(|at| at.elapsed() > Duration::from_secs(30)) {
                self.told_again = Some(Instant::now());
                keeper::send(Order::Clock(clock.chosen));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::charge::{Doing, Maker, Offer, Reach};
    #[cfg(windows)]
    use crate::sources::clocks;
    use crate::sources::fans;

    fn laptop() -> StaticInfo {
        let reach = Reach { lowest: 40, highest: 95, only: &[], start: true, watched: true };
        StaticInfo {
            charge: Some(Offer { maker: Maker::ALL[0], reach, model: "HP Test".to_owned(), open: false }),
            card_fans: true,
            ..StaticInfo::default()
        }
    }

    fn held(limit: u8, resume: u8, error: u32) -> State {
        let charge = charge::State { doing: Doing::Resting, plan: Plan { limit, resume }, percent: 50, full: false, error };
        State { charge: Some(charge), ..State::default() }
    }

    #[test]
    fn the_keeper_hears_only_what_differs() {
        let info = laptop();
        let mut set = UserSettings { charge_on: true, ..UserSettings::default() };
        assert_eq!(wish(&set, &info), Wish { plan: Some(Plan { limit: 50, resume: 45 }), least: 0, clock: 0 });
        assert!(orders(wish(&set, &info), &held(50, 45, 0)).is_empty());
        set.charge_limit = 80;
        set.charge_resume = 75;
        assert_eq!(orders(wish(&set, &info), &held(50, 45, 0)), [Order::Limit(Plan { limit: 80, resume: 75 })]);
        set.charge_on = false;
        assert_eq!(orders(wish(&set, &info), &held(50, 45, 0)), [Order::NoLimit]);
        // a laptop without the ability never gets a wish
        set.charge_on = true;
        assert_eq!(wish(&set, &StaticInfo::default()), Wish::default());
        assert!(!missing(&set, &StaticInfo::default(), None) && missing(&set, &info, None));
    }

    #[test]
    fn a_profile_brings_its_fan_speed() {
        let info = laptop();
        let mut set = UserSettings { profile_quiet: "fan=60".to_owned(), ..UserSettings::default() };
        assert_eq!(wish(&set, &info).least, 0, "only while the profile is in force");
        set.profile_restore = "on=quiet;pc=HERE;".to_owned();
        assert_eq!(wish(&set, &info).least, 60);
        assert_eq!(orders(wish(&set, &info), &State::default()), [Order::Fans(60)]);
        let fans = fans::State { chosen: 60, level: 70, ..fans::State::default() };
        assert!(orders(wish(&set, &info), &State { fans: Some(fans), ..State::default() }).is_empty());
        set.profile_restore.clear();
        assert_eq!(orders(wish(&set, &info), &State { fans: Some(fans), ..State::default() }), [Order::Fans(0)]);
    }

    // nobody holds the clock on other systems
    #[cfg(windows)]
    #[test]
    fn a_profile_brings_the_clock_of_the_card() {
        let info = StaticInfo { card_clocks: vec![2100, 1200, 300], ..laptop() };
        let mut set = UserSettings { profile_training: "clock=1200".to_owned(), ..UserSettings::default() };
        assert_eq!(wish(&set, &info).clock, 0, "only while the profile is in force");
        set.profile_restore = "on=training;pc=HERE;".to_owned();
        assert_eq!(wish(&set, &info), Wish { clock: 1200, ..Wish::default() });
        assert_eq!(orders(wish(&set, &info), &State::default()), [Order::Clock(1200)]);
        let held = State { clock: Some(clocks::State { chosen: 1200, error: 0 }), ..State::default() };
        assert!(orders(wish(&set, &info), &held).is_empty());
        assert_eq!(orders(Wish::default(), &held), [Order::Clock(0)]);
        // a keeper of an earlier version does not know the order: the question comes once more
        let old = State { old: true, ..State::default() };
        assert!(orders(wish(&set, &info), &old).is_empty());
        assert!(missing(&set, &info, Some(&old)) && missing(&set, &info, None) && !missing(&set, &info, Some(&State::default())));
        // a card without clocks to choose from has no such wish
        assert_eq!(wish(&set, &laptop()), Wish::default());
        // what the driver refused is not offered again
        let refused = State { clock: Some(clocks::State { chosen: 1200, error: NOT_SUPPORTED }), ..State::default() };
        assert!(learn(&mut set, &info, Some(&refused)).is_some_and(|words| words.contains("clock")));
        assert_eq!((has_clock(&set, &info), wish(&set, &info).clock), (false, 0));
    }

    #[test]
    fn the_small_battery_says_what_happens() {
        let info = laptop();
        let on = UserSettings { charge_on: true, ..UserSettings::default() };
        let off = UserSettings::default();
        let at = |mains: bool, percent: u8| PowerStatus { ac_online: Some(mains), battery_present: true, percent: Some(percent), ..PowerStatus::default() };
        let told = |set: &UserSettings, now: PowerStatus, state: Option<State>| glance(set, &info, &now, state.as_ref()).map(|glance| (glance.sign, glance.title));
        let doing = |doing: Doing, full: bool, error: u32| {
            let mut state = held(50, 45, error);
            state.charge = state.charge.map(|charge| charge::State { doing, full, ..charge });
            Some(state)
        };
        let is = |sign: Sign, title: &str| Some((sign, title.to_owned()));
        assert_eq!(told(&on, at(true, 62), doing(Doing::Resting, false, 0)), is(Sign::Resting, "Charging is off"));
        assert_eq!(told(&on, at(true, 41), doing(Doing::Charging, false, 0)), is(Sign::UpToLimit, "Charging up to 50 %"));
        assert_eq!(told(&on, at(true, 62), doing(Doing::Full, true, 0)), is(Sign::ToFull, "Charging to 100 %"));
        assert_eq!(told(&off, at(true, 62), None), is(Sign::ToFull, "Charging to 100 %"));
        assert_eq!(told(&off, at(true, 100), None), is(Sign::ToFull, "The battery is full"));
        assert_eq!(told(&on, at(false, 62), doing(Doing::OnBattery, false, 0)), is(Sign::Unplugged { limited: true, percent: 62 }, "On the battery, 62 %"));
        assert_eq!(told(&off, at(false, 62), None), is(Sign::Unplugged { limited: false, percent: 62 }, "On the battery, 62 %"));
        assert_eq!(told(&on, at(true, 70), doing(Doing::Trouble, false, charge::HOLDS_HIGHER)), is(Sign::Asks, "The laptop charges above 50 %"));
        // nobody holds the limit yet; one that has just been told is given a moment
        assert_eq!(told(&on, at(true, 62), None).map(|told| told.0), Some(Sign::Asks));
        assert_eq!(told(&on, at(true, 62), Some(State::default())).map(|told| told.0), Some(Sign::Resting));
        // no charge limit, no battery icon
        assert_eq!(glance(&on, &StaticInfo::default(), &at(true, 62), None), None);
    }

    #[test]
    fn a_switch_is_shown_before_it_is_done() {
        let plan = Plan { limit: 50, resume: 45 };
        let at = |mains: bool, percent: u8| PowerStatus { ac_online: Some(mains), percent: Some(percent), ..PowerStatus::default() };
        let doing = |full: bool, now: PowerStatus| foreseen(plan, full, now).doing;
        assert_eq!([doing(false, at(true, 62)), doing(false, at(true, 41)), doing(true, at(true, 62)), doing(false, at(false, 62))], [Doing::Resting, Doing::Charging, Doing::Full, Doing::OnBattery]);
    }

    #[test]
    fn a_refusal_is_remembered() {
        let info = laptop();
        let mut set = UserSettings { charge_on: true, ..UserSettings::default() };
        assert_eq!(learn(&mut set, &info, Some(&held(50, 45, 0))), None);
        assert_eq!(set.charge_known, "HP Test");
        assert!(learn(&mut set, &info, Some(&held(50, 45, NOT_SUPPORTED))).is_some());
        assert!(!set.charge_on && charge_offer(&set, &info).is_none() && wish(&set, &info) == Wish::default());
        assert_eq!(learn(&mut set, &info, None), None);
    }
}
