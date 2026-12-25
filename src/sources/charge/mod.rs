//! Stops charging at a chosen level: the laptop then runs from the charger and spares the battery.
//!
//! Every maker has its own way to say so (`makers`). A laptop without a known way gets no offer,
//! and Pulse then shows nothing about it. While the limit is on the keeper (`sources::keeper`)
//! watches over it, because most firmware listens to administrators only.

#[cfg(windows)]
mod hp;
#[cfg(not(windows))]
mod kernel;
#[cfg(windows)]
mod makers;

use std::time::{Duration, Instant};

use super::firmware::{ACCESS_DENIED, NOT_SUPPORTED};
use super::win::{self, PowerStatus};
use crate::snapshot::SmbiosInfo;
#[cfg(not(windows))]
pub use kernel::Maker;
#[cfg(windows)]
pub use makers::Maker;

/// The laptop charges on above the chosen level.
pub const HOLDS_HIGHER: u32 = 0x7FFF;

/// What the firmware should do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    /// Charge as usual, up to 100 %.
    Normal,
    /// Hold between two levels. `rest` pauses charging now, for laptops that know only "on" and "off".
    Hold { plan: Plan, rest: bool },
}

/// The chosen levels: charge up to `limit`, then not again until below `resume`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub limit: u8,
    pub resume: u8,
}

/// Which levels a laptop accepts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    pub lowest: u8,
    pub highest: u8,
    /// Only these levels, when there are any.
    pub only: &'static [u8],
    /// The level below which it charges again can be chosen too.
    pub start: bool,
    /// The laptop knows only "on" and "off"; the level is watched by Pulse.
    pub watched: bool,
}

impl Reach {
    /// The least distance between the two levels.
    pub const GAP: u8 = 5;

    /// The nearest plan this laptop accepts.
    pub fn fit(&self, plan: Plan) -> Plan {
        let limit = match self.only.iter().min_by_key(|level| level.abs_diff(plan.limit)) {
            Some(level) => *level,
            None => plan.limit.clamp(self.lowest, self.highest),
        };
        let resume = if self.start { plan.resume.clamp(self.first_start().min(limit - Self::GAP), limit - Self::GAP) } else { limit - Self::GAP };
        Plan { limit, resume }
    }

    /// The lowest level at which charging may begin again.
    pub fn first_start(&self) -> u8 {
        self.lowest.saturating_sub(Self::GAP).max(15)
    }
}

/// What this laptop offers.
#[derive(Clone, Debug)]
pub struct Offer {
    pub maker: Maker,
    pub reach: Reach,
    /// Maker and product, to remember what was found out about it.
    pub model: String,
    /// The firmware listens to every program, so Windows needs no question.
    pub open: bool,
}

pub fn model(bios: &SmbiosInfo) -> String {
    format!("{} {}", bios.sys_manufacturer.trim(), bios.sys_product.trim()).replace(['\n', '\r'], " ").trim().to_owned()
}

/// `known`: the model on which the limit has worked before; `refused`: the one that said no.
pub fn offer(bios: &SmbiosInfo, known: &str, refused: &str) -> Option<Offer> {
    let model = model(bios);
    if model == refused || !win::power_status().is_some_and(|p| p.battery_present) {
        return None;
    }
    let there = |maker: &Maker| match maker.check() {
        Ok(()) => true,
        // only an administrator may ask whether the firmware really can do it
        Err(ACCESS_DENIED) => model == known || maker.likely(bios),
        Err(_) => false,
    };
    let maker = Maker::candidates(&bios.sys_manufacturer).iter().copied().find(there)?;
    Some(Offer { maker, reach: maker.reach(&bios.sys_product), model, open: maker.check().is_ok() && maker.opens() })
}

/// The way of this laptop, asked for real.
fn way() -> Result<(Maker, Reach), u32> {
    let bios = win::smbios_info();
    let mut why = NOT_SUPPORTED;
    for maker in Maker::candidates(&bios.sys_manufacturer) {
        match maker.check() {
            Ok(()) => return Ok((*maker, maker.reach(&bios.sys_product))),
            Err(code) => why = code,
        }
    }
    Err(why)
}

/// Whether this program may talk to the firmware without asking the user.
pub fn open_to_us() -> bool {
    way().is_ok_and(|(maker, _)| maker.opens())
}

/// Charges as usual again, for a pause that was left behind.
pub fn release() -> Result<(), u32> {
    way()?.0.apply(Wish::Normal)
}

/// Whether charging rests now. It goes on again some points lower, so that it does not switch on and
/// off around one level. On the battery nothing rests: the next plug-in decides anew.
fn rests(plan: Plan, mains: bool, percent: Option<u8>, resting: bool) -> bool {
    match percent {
        Some(percent) if mains => percent >= plan.limit || (resting && percent >= plan.resume.max(15)),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doing {
    Charging,
    Resting,
    OnBattery,
    /// Charges to 100 % this one time.
    Full,
    Trouble,
}

/// How the limit is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub doing: Doing,
    pub plan: Plan,
    pub percent: u8,
    /// A full charge is chosen, for now or for the next time on the charger.
    pub full: bool,
    /// Windows' code, one of the firmware or `HOLDS_HIGHER`; 0 = all is well.
    pub error: u32,
}

impl State {
    const WORDS: [(Doing, &'static str); 5] =
        [(Doing::Charging, "charging"), (Doing::Resting, "resting"), (Doing::OnBattery, "battery"), (Doing::Full, "full"), (Doing::Trouble, "trouble")];

    pub fn text(&self) -> String {
        let doing = Self::WORDS.iter().find(|(doing, _)| *doing == self.doing).map_or("", |(_, word)| word);
        format!("{doing} {} {} {} {} {}", self.plan.limit, self.plan.resume, self.percent, self.full as u8, self.error)
    }

    pub fn parse(text: &str) -> Option<State> {
        let words: Vec<&str> = text.split(' ').collect();
        let [doing, limit, resume, percent, full, error] = words[..] else { return None };
        Some(State {
            doing: Self::WORDS.iter().find(|(_, word)| *word == doing)?.0,
            plan: Plan { limit: limit.parse().ok()?, resume: resume.parse().ok()? },
            percent: percent.parse().ok()?,
            full: full == "1",
            error: error.parse().ok()?,
        })
    }
}

/// What the limit does now, in words.
pub fn sentence(state: &State) -> String {
    let (percent, limit) = (state.percent, state.plan.limit);
    match state.doing {
        Doing::Charging => format!("charging up to {limit} %"),
        Doing::Resting => format!("charging is paused at {percent} %, the laptop runs from the charger"),
        Doing::OnBattery if state.full => format!("on the battery, {percent} %; next time it charges to 100 %"),
        Doing::OnBattery => format!("on the battery, {percent} %; the charger fills it up to {limit} %"),
        Doing::Full => format!("charging to 100 % this once, {percent} % now"),
        Doing::Trouble if state.error == HOLDS_HIGHER => format!("the laptop charges on above {limit} %"),
        Doing::Trouble => "the firmware does not answer, trying again".to_owned(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Full {
    No,
    /// Chosen on the battery: for the next time on the charger.
    Waiting,
    Going,
}

/// Holds the limit: one look now and then and at every change of the power supply.
pub struct Watch {
    /// None until the firmware has answered.
    way: Option<(Maker, Reach)>,
    plan: Plan,
    resting: bool,
    full: Full,
    seen: PowerStatus,
    /// What the firmware was told last, and when.
    told: Option<(Wish, Instant)>,
    /// Since when it charges on above the limit.
    above: Option<Instant>,
    error: u32,
}

impl Watch {
    pub fn new(plan: Plan) -> Watch {
        Watch { way: None, plan, resting: false, full: Full::No, seen: PowerStatus::default(), told: None, above: None, error: 0 }
    }

    pub fn set(&mut self, plan: Plan) {
        self.plan = self.way.map_or(plan, |(_, reach)| reach.fit(plan));
        self.above = None;
    }

    /// The laptop knows only "on" and "off".
    fn watched(&self) -> bool {
        self.way.is_some_and(|(_, reach)| reach.watched)
    }

    /// Charges to 100 % once: now, or the next time on the charger.
    pub fn full(&mut self, on: bool) {
        self.full = if on { Full::Waiting } else { Full::No };
    }

    /// Looks at the battery and tells the firmware what to do. `anew`: it may have forgotten what it
    /// was told, after a sleep.
    pub fn look(&mut self, anew: bool) {
        /// How long a laptop may take to stop charging.
        const PATIENCE: Duration = Duration::from_secs(90);
        if anew {
            self.told = None;
        }
        if self.way.is_none() {
            match way() {
                Ok(way) => self.way = Some(way),
                Err(code) => {
                    self.error = code;
                    return;
                }
            }
            self.set(self.plan);
        }
        let Some(now) = win::power_status() else { return };
        let wish = self.decide(now);
        self.error = match self.tell(wish) {
            Err(code) => code,
            Ok(()) if self.above.is_some_and(|since| since.elapsed() > PATIENCE) => HOLDS_HIGHER,
            Ok(()) => 0,
        };
    }

    /// What the firmware should do now.
    fn decide(&mut self, now: PowerStatus) -> Wish {
        let mains = now.ac_online != Some(false);
        self.seen = now;
        self.full = match self.full {
            Full::Waiting if mains => Full::Going,
            // unplugged: the full charge was for this one time
            Full::Going if !mains => Full::No,
            other => other,
        };
        let full = self.full == Full::Going;
        self.resting = !full && rests(self.plan, mains, now.percent, self.resting);
        let above = self.resting && now.charging && now.percent.is_some_and(|percent| percent >= self.plan.limit + 3);
        self.above = if above { self.above.or(Some(Instant::now())) } else { None };
        if full {
            Wish::Normal
        } else {
            Wish::Hold { plan: self.plan, rest: self.resting }
        }
    }

    fn tell(&mut self, wish: Wish) -> Result<(), u32> {
        /// A level the laptop holds by itself is looked after only now and then.
        const AGAIN: Duration = Duration::from_secs(600);
        if !self.watched() && self.told.is_some_and(|(last, at)| last == wish && at.elapsed() < AGAIN) {
            return Ok(());
        }
        self.apply(wish)?;
        self.told = Some((wish, Instant::now()));
        Ok(())
    }

    fn apply(&self, wish: Wish) -> Result<(), u32> {
        self.way.map_or(Ok(()), |(maker, _)| maker.apply(wish))
    }

    /// Charges as usual again.
    pub fn end(&mut self) -> Result<(), u32> {
        let mut result = self.apply(Wish::Normal);
        for _ in 0..2 {
            if result.is_err() {
                std::thread::sleep(Duration::from_millis(500));
                result = self.apply(Wish::Normal);
            }
        }
        result
    }

    /// Windows shuts down.
    pub fn at_shutdown(&mut self) {
        if let Some((maker, _)) = self.way {
            let _ = maker.apply(maker.at_the_end(self.plan));
        }
    }

    /// When to look again without being told, in milliseconds.
    pub fn rhythm(&self) -> Option<u32> {
        match () {
            // asking again will not change its mind
            _ if self.error == NOT_SUPPORTED => None,
            _ if self.error != 0 && self.error != HOLDS_HIGHER => Some(10_000),
            _ if self.seen.ac_online != Some(false) => Some(60_000),
            // Windows tells when the charger is back
            _ => None,
        }
    }

    pub fn state(&self) -> State {
        let percent = self.seen.percent.unwrap_or(0);
        let held = self.resting || (!self.watched() && !self.seen.charging && percent >= self.plan.resume);
        let doing = match () {
            _ if self.error != 0 => Doing::Trouble,
            _ if self.seen.ac_online == Some(false) => Doing::OnBattery,
            _ if self.full == Full::Going => Doing::Full,
            _ if held => Doing::Resting,
            _ => Doing::Charging,
        };
        State { doing, plan: self.plan, percent, full: self.full != Full::No, error: self.error }
    }
}

/// `--probe`: what this laptop answers, for finding a fault. Only reads.
pub fn examine() -> String {
    let bios = win::smbios_info();
    let mut out = format!("laptop: {}, board {}\n", model(&bios), bios.board_product);
    for maker in Maker::candidates(&bios.sys_manufacturer) {
        out += &format!("{maker:?}: {:?}, likely {}\n", maker.check(), maker.likely(&bios));
    }
    out + &format!("keeper: {:?}\n", super::keeper::state())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: Reach = Reach { lowest: 20, highest: 95, only: &[], start: true, watched: true };

    #[test]
    fn charging_rests_between_the_two_levels() {
        let plan = Plan { limit: 50, resume: 45 };
        let mut resting = false;
        let mut seen = Vec::new();
        for percent in [48, 49, 50, 51, 50, 46, 45, 44, 45, 49, 50] {
            resting = rests(plan, true, Some(percent), resting);
            seen.push(resting);
        }
        assert_eq!(seen, [false, false, true, true, true, true, true, false, false, false, true]);
        // plugged in above the limit: rests at once; on the battery nothing rests
        assert!(rests(plan, true, Some(83), false));
        assert!(!rests(plan, false, Some(83), true));
        assert!(!rests(plan, true, None, true));
    }

    #[test]
    fn plans_are_fitted_to_the_laptop() {
        assert_eq!(FREE.fit(Plan { limit: 50, resume: 45 }), Plan { limit: 50, resume: 45 });
        assert_eq!(FREE.fit(Plan { limit: 100, resume: 99 }), Plan { limit: 95, resume: 90 });
        assert_eq!(FREE.fit(Plan { limit: 5, resume: 0 }), Plan { limit: 20, resume: 15 });
        let two = Reach { lowest: 60, highest: 80, only: &[60, 80], start: false, watched: false };
        assert_eq!(two.fit(Plan { limit: 50, resume: 20 }), Plan { limit: 60, resume: 55 });
        assert_eq!(two.fit(Plan { limit: 75, resume: 20 }), Plan { limit: 80, resume: 75 });
        for maker in Maker::ALL {
            let reach = maker.reach("");
            for limit in 0..=100 {
                for resume in 0..=100 {
                    let plan = reach.fit(Plan { limit, resume });
                    assert!(plan.limit >= reach.lowest && plan.limit <= reach.highest && plan.limit - plan.resume >= Reach::GAP, "{maker:?} {plan:?}");
                    assert_eq!(reach.fit(plan), plan);
                }
            }
        }
    }

    fn at(mains: bool, percent: u8, charging: bool) -> PowerStatus {
        PowerStatus { ac_online: Some(mains), battery_present: true, charging, percent: Some(percent), ..Default::default() }
    }

    fn watch(maker: Maker, reach: Reach, plan: Plan) -> Watch {
        Watch { way: Some((maker, reach)), ..Watch::new(plan) }
    }

    #[test]
    fn a_full_charge_counts_once() {
        let plan = Plan { limit: 50, resume: 45 };
        let hold = |rest| Wish::Hold { plan, rest };
        let mut watch = watch(Maker::ALL[0], FREE, plan);
        assert_eq!(watch.decide(at(true, 47, true)), hold(false));
        assert_eq!(watch.decide(at(true, 50, true)), hold(true));
        assert_eq!(watch.state().doing, Doing::Resting);
        // chosen on the charger: at once, and until it is unplugged
        watch.full(true);
        assert_eq!(watch.decide(at(true, 50, false)), Wish::Normal);
        assert_eq!(watch.decide(at(true, 100, false)), Wish::Normal);
        assert_eq!((watch.state().doing, watch.state().full), (Doing::Full, true));
        assert_eq!(watch.decide(at(false, 99, false)), hold(false));
        assert_eq!(watch.decide(at(true, 97, false)), hold(true));
        // chosen on the battery: for the next time on the charger
        watch.decide(at(false, 60, false));
        watch.full(true);
        assert_eq!(watch.decide(at(false, 59, false)), hold(false));
        assert_eq!((watch.state().doing, watch.state().full), (Doing::OnBattery, true));
        assert_eq!(watch.decide(at(true, 59, false)), Wish::Normal);
        watch.full(false);
        assert_eq!(watch.decide(at(true, 61, true)), hold(true));
    }

    #[test]
    fn a_laptop_that_charges_on_is_noticed() {
        let mut watch = watch(Maker::ALL[0], FREE, Plan { limit: 50, resume: 45 });
        // a little above the limit is normal
        watch.decide(at(true, 52, true));
        assert!(watch.above.is_none());
        watch.decide(at(true, 54, true));
        let since = watch.above;
        assert!(since.is_some());
        watch.decide(at(true, 55, true));
        assert_eq!(watch.above, since);
        watch.decide(at(true, 55, false));
        assert!(watch.above.is_none());
    }

    #[test]
    fn a_level_the_laptop_holds_itself_counts_as_resting() {
        let reach = Reach { watched: false, ..FREE };
        let mut watch = watch(Maker::ALL[0], reach, Plan { limit: 80, resume: 75 });
        // it stopped at its own reading of 80 %, which Windows shows as 79
        watch.decide(at(true, 79, false));
        assert_eq!(watch.state().doing, Doing::Resting);
        watch.decide(at(true, 79, true));
        assert_eq!(watch.state().doing, Doing::Charging);
        watch.error = 5;
        assert_eq!((watch.state().doing, watch.rhythm()), (Doing::Trouble, Some(10_000)));
    }

    #[test]
    fn the_state_travels_as_words() {
        for (doing, _) in State::WORDS {
            let state = State { doing, plan: Plan { limit: 95, resume: 90 }, percent: 100, full: true, error: 0x8034 };
            assert_eq!(State::parse(&state.text()), Some(state));
        }
        assert_eq!(State::parse(""), None);
        assert_eq!(State::parse("resting 50 45"), None);
        assert_eq!(State::parse("asleep 50 45 50 0 0"), None);
    }
}
