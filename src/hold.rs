//! The charge limit and the fan speed: what the settings ask for, and how it gets to the keeper
//! (`sources::keeper`), which alone may speak to the firmware.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::profiles;
use crate::settings::UserSettings;
use crate::snapshot::StaticInfo;
use crate::sources::charge::{self, Plan};
use crate::sources::firmware::NOT_SUPPORTED;
use crate::sources::helper::Job;
use crate::sources::keeper::{self, Order, State};

/// What should be held.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wish {
    pub plan: Option<Plan>,
    /// The least fan speed in percent; 0 = left to the firmware.
    pub least: u8,
}

/// What this laptop offers; nothing when its firmware has refused before.
pub fn charge_offer<'a>(set: &UserSettings, info: &'a StaticInfo) -> Option<&'a charge::Offer> {
    info.charge.as_ref().filter(|offer| set.charge_refused != offer.model)
}

/// A graphics card whose fans can be told how fast to turn.
pub fn has_fans(set: &UserSettings, info: &StaticInfo) -> bool {
    info.card_fans && (set.fans_refused.is_empty() || set.fans_refused != charge::model(&info.smbios))
}

pub fn wish(set: &UserSettings, info: &StaticInfo) -> Wish {
    let levels = Plan { limit: set.charge_limit, resume: set.charge_resume };
    Wish {
        plan: charge_offer(set, info).filter(|_| set.charge_on).map(|offer| offer.reach.fit(levels)),
        least: if has_fans(set, info) { profiles::least_fan_speed(set) } else { 0 },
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
    let wish = wish(set, info);
    let held = keeper::state();
    if !KEEPER {
        let held = held.and_then(|state| state.charge).map(|charge| charge.plan);
        if wish.plan.is_none() && held.is_some() {
            job().start(ctx, &["charge", "release"], "charge the battery to 100 % again", "", |_| {});
        }
        if wish.plan.is_none() || wish.plan == held {
            return;
        }
    } else if wish == Wish::default() || held.is_some() {
        return;
    }
    let (limit, resume) = wish.plan.map_or((0, 0), |plan| (plan.limit, plan.resume));
    let numbers = [limit, resume, wish.least].map(|number| number.to_string());
    let what = match (wish.plan, wish.least) {
        (Some(_), 0) => "hold the battery at the chosen level",
        (None, _) => "control the fans of the graphics card",
        _ => "hold the battery at the chosen level and control the fans of the graphics card",
    };
    job().start(ctx, &["keeper", &numbers[0], &numbers[1], &numbers[2]], what, "", |_| {});
}

/// Something should be held and nobody does it.
pub fn missing(set: &UserSettings, info: &StaticInfo, state: Option<&State>) -> bool {
    state.is_none() && job().running().is_none() && wish(set, info) != Wish::default()
}

/// Whether to ask for it by itself after a start of the PC. A laptop that holds its level alone
/// does not forget it.
pub fn worth_a_question(set: &UserSettings, info: &StaticInfo) -> bool {
    wish(set, info).least > 0 || info.charge.as_ref().is_some_and(|offer| offer.reach.watched || offer.open)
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
        set.fans_refused = charge::model(&info.smbios);
        job().forget();
        return Some("The driver of this graphics card does not let programs control its fans, so the fan speed is gone from the profiles.");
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
    orders
}

/// Keeps the keeper in step with the settings, on the thread of the sampler.
#[derive(Default)]
pub struct Follower {
    greeted: bool,
    told: Vec<(Order, Instant)>,
}

impl Follower {
    pub fn tick(&mut self, set: &UserSettings, info: &StaticInfo, state: Option<&State>) {
        /// An order that did not help is repeated only now and then.
        const AGAIN: Duration = Duration::from_secs(10);
        if !KEEPER {
            return;
        }
        let Some(state) = state else {
            self.greeted = false;
            return;
        };
        if !self.greeted {
            self.greeted = keeper::send(Order::Pulse(true));
        }
        self.told.retain(|(_, at)| at.elapsed() < AGAIN);
        for order in orders(wish(set, info), state) {
            if !self.told.iter().any(|(told, _)| *told == order) {
                keeper::send(order);
                self.told.push((order, Instant::now()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::charge::{Doing, Maker, Offer, Reach};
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
        assert_eq!(wish(&set, &info), Wish { plan: Some(Plan { limit: 50, resume: 45 }), least: 0 });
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
