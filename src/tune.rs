//! Looks for the clock at which the graphics card gets the most out of its power. The same work, matrix
//! products as in the training of an AI, runs with one highest clock after the other, and Pulse reads
//! speed, power and heat. It takes a minute and only runs when somebody asks for it. The keeper
//! (`sources::keeper`) sets the clocks; it lets the card go when Pulse is gone, whatever happened.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::{Device, Nvml};

use crate::benchmarks::gpu::Load;
use crate::hold;
use crate::settings::UserSettings;
use crate::snapshot::StaticInfo;
use crate::sources::firmware::{self, NOT_SUPPORTED};
use crate::sources::keeper::{self, Order};
use crate::sources::win;
use crate::when;

/// The highest clocks that are tried, as shares of the one the card reaches by itself under this work.
const SHARES: [f32; 8] = [0.93, 0.86, 0.79, 0.72, 0.65, 0.58, 0.51, 0.44];
/// A cold card is faster than one that has worked for a while.
const WARM_UP_S: f64 = 6.0;
/// After every change, before anything is measured.
const SETTLE_S: f64 = 1.2;
const MEASURE_S: f64 = 4.0;
const ALL_S: f64 = WARM_UP_S + MEASURE_S + SHARES.len() as f64 * (SETTLE_S + MEASURE_S + 0.3);
/// "Nearly full speed" is at least this much of it.
const NEARLY: f32 = 0.92;
/// "Cool" needs at most this much of the power.
const COOL: f32 = 0.8;
/// A card that is busier than this with something else would give wrong numbers.
const BUSY_PCT: u32 = 20;

const REFUSED: &str = "The driver of this graphics card does not let programs hold down its clock.";
const SILENT: &str = "The driver of the graphics card does not answer.";

/// What the card did with one highest clock.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Step {
    /// In MHz; 0 = none was set.
    pub most: u16,
    /// What the card really ran at.
    pub clock: f32,
    /// 10¹² calculations per second.
    pub speed: f32,
    pub watts: f32,
    pub celsius: f32,
}

impl Step {
    pub fn per_watt(&self) -> f32 {
        if self.watts > 0.0 { self.speed / self.watts } else { 0.0 }
    }

    fn line(&self) -> String {
        format!("{} {:.1} {:.4} {:.2} {:.1}\n", self.most, self.clock, self.speed, self.watts, self.celsius)
    }

    fn parse(line: &str) -> Option<Step> {
        let mut numbers = line.split(' ').map(|word| word.parse::<f32>().ok().filter(|number| number.is_finite()));
        let mut next = || numbers.next().flatten();
        Some(Step { most: next()? as u16, clock: next()?, speed: next()?, watts: next()?, celsius: next()? })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub at: f64,
    pub card: String,
    /// The first one without a limit, then slower and slower.
    pub steps: Vec<Step>,
}

impl Outcome {
    /// How the card does when nobody holds it down.
    pub fn free(&self) -> Option<&Step> {
        self.steps.first()
    }

    /// The most work for the power.
    pub fn best(&self) -> Option<&Step> {
        self.steps.iter().max_by(|a, b| a.per_watt().total_cmp(&b.per_watt()))
    }

    /// The least power that still gives nearly the full speed.
    pub fn nearly(&self) -> Option<&Step> {
        let full = self.free()?.speed;
        self.steps.iter().filter(|step| step.speed >= NEARLY * full).min_by(|a, b| a.watts.total_cmp(&b.watts))
    }

    /// Much less power and heat: the highest clock that gets by with it.
    fn cool(&self) -> Option<&Step> {
        let free = self.free()?.watts;
        self.steps.iter().filter(|step| step.most > 0 && step.watts <= COOL * free).max_by_key(|step| step.most)
    }

    /// The clocks worth holding, the lowest first. Where the one with the most work per watt is also the
    /// nearly full one, or no limit at all, a clearly cooler one stands beside it.
    pub fn offers(&self) -> Vec<(Advice, &Step)> {
        let (Some(best), Some(nearly)) = (self.best(), self.nearly()) else { return Vec::new() };
        let mut offers = vec![(Advice::NearlyFull, nearly)];
        if best.most != 0 && best.most != nearly.most {
            offers.push((Advice::MostWork, best));
        } else if let Some(cool) = self.cool().filter(|cool| cool.most != nearly.most) {
            offers.push((Advice::Cool, cool));
        }
        offers.sort_by_key(|(_, step)| if step.most == 0 { u16::MAX } else { step.most });
        offers
    }

    /// What came out, in a sentence.
    pub fn sentence(&self) -> Option<String> {
        let (free, best) = (self.free()?, self.best()?);
        let gain = best.per_watt() / free.per_watt().max(1e-9) - 1.0;
        Some(match best.most {
            0 => "it is at its best when nobody holds it down. A lower clock only makes it cooler.".to_owned(),
            _ if gain < 0.05 => "it already works close to its best. A lower clock keeps it cooler, but a job needs nearly the same energy.".to_owned(),
            most => format!("at {most} MHz every watt does {:.0} % more work than without a limit.", gain * 100.0),
        })
    }

    /// By how many minutes a job of an hour gets longer with this clock.
    pub fn longer(&self, step: &Step) -> f32 {
        self.free().map_or(0.0, |free| 60.0 * (free.speed / step.speed.max(1e-9) - 1.0)).max(0.0)
    }

    fn text(&self) -> String {
        let steps: String = self.steps.iter().map(Step::line).collect();
        format!("{:.0} {}\n{steps}", self.at, self.card.replace(['\n', '\r'], " "))
    }

    fn parse(text: &str) -> Option<Outcome> {
        let (first, rest) = text.split_once('\n')?;
        let (at, card) = first.split_once(' ')?;
        let steps: Vec<Step> = rest.lines().filter_map(Step::parse).collect();
        (steps.len() >= 2).then(|| Some(Outcome { at: at.parse().ok()?, card: card.to_owned(), steps }))?
    }
}

/// How it stands at this moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    pub clock: f32,
    pub watts: f32,
    pub celsius: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: Vec<Step>,
    /// The highest clock that is tried now; 0 = none.
    pub most: u16,
    pub fraction: f32,
    pub now: Reading,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub outcome: Option<Arc<Outcome>>,
    /// While it runs.
    pub run: Option<Progress>,
    /// Why the last run gave nothing.
    pub problem: Option<String>,
}

fn hub() -> &'static Mutex<State> {
    static HUB: OnceLock<Mutex<State>> = OnceLock::new();
    HUB.get_or_init(|| {
        #[cfg(feature = "samples")]
        if let Some(wanted) = std::env::var_os("PULSE_SAMPLE_TUNE") {
            return Mutex::new(samples::state(&wanted.to_string_lossy()));
        }
        let outcome = std::fs::read_to_string(file()).ok().and_then(|text| Outcome::parse(&text)).map(Arc::new);
        Mutex::new(State { outcome, ..State::default() })
    })
}

fn file() -> PathBuf {
    crate::settings::data_dir().join("clock-test.txt")
}

fn change(what: impl FnOnce(&mut State)) {
    if let Ok(mut state) = hub().lock() {
        what(&mut state);
    }
}

pub fn state() -> State {
    hub().lock().map(|state| state.clone()).unwrap_or_default()
}

/// What the last test says for a clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Advice {
    MostWork,
    NearlyFull,
    Cool,
}

/// A few clocks to choose from, the highest first: spread over what the card can do, and the ones the
/// last test speaks for.
pub fn choices(clocks: &[u32]) -> Vec<(u16, Option<Advice>)> {
    let outcome = hub().lock().ok().and_then(|state| state.outcome.clone());
    chosen_from(clocks, outcome.as_deref())
}

fn chosen_from(clocks: &[u32], outcome: Option<&Outcome>) -> Vec<(u16, Option<Advice>)> {
    const OF_THE_TOP: [f32; 6] = [0.86, 0.72, 0.6, 0.5, 0.42, 0.34];
    let advised = outcome.map_or(Vec::new(), Outcome::offers);
    let mut out: Vec<(u16, Option<Advice>)> = advised.into_iter().filter(|(_, step)| step.most > 0).map(|(advice, step)| (step.most, Some(advice))).collect();
    let top = clocks.iter().copied().max().unwrap_or(0) as f32;
    for share in OF_THE_TOP {
        let Some(clock) = clocks.iter().copied().min_by_key(|clock| (*clock as f32 - share * top).abs() as u32) else { continue };
        // two that are nearly the same are no choice
        if out.iter().all(|(other, _)| (f32::from(*other) - clock as f32).abs() > 0.05 * top) {
            out.push((clock as u16, None));
        }
    }
    out.sort_by_key(|(clock, _)| std::cmp::Reverse(*clock));
    out.dedup_by_key(|(clock, _)| *clock);
    out
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

pub fn stop() {
    if let Some(flag) = STOP.lock().ok().and_then(|flag| flag.clone()) {
        flag.store(true, Ordering::Relaxed);
    }
}

/// Starts it; Windows asks the user first when nobody may set the clock yet.
pub fn start(ctx: &egui::Context, set: &UserSettings, info: &StaticInfo) {
    if win::power_status().and_then(|now| now.ac_online) == Some(false) {
        change(|state| state.problem = Some("On the battery every graphics card is held back. Connect the charger first.".to_owned()));
        return;
    }
    let Some(top) = info.card_clocks.iter().max().map(|top| *top as u16) else { return };
    if RUNNING.swap(true, Ordering::Relaxed) {
        return;
    }
    change(|state| {
        state.problem = None;
        state.run = Some(Progress::default());
    });
    let clocks: Vec<u16> = info.card_clocks.iter().map(|clock| *clock as u16).collect();
    let (window, shared) = (ctx.clone(), ctx.clone());
    let begin = move |there: bool| {
        let begun = there && std::thread::Builder::new().name("best clock".to_owned()).spawn(move || go(&shared, &clocks)).is_ok();
        if !begun {
            RUNNING.store(false, Ordering::Relaxed);
            // why Windows did not allow it stands where the question was asked
            change(|state| state.run = None);
            window.request_repaint();
        }
    };
    if keeper::state().is_some_and(|state| !state.old) {
        begin(true);
    } else if hold::job().running().is_some() {
        begin(false);
    } else {
        // the highest clock there is holds nothing down
        hold::ask_for_clock(ctx, set, info, top, begin);
    }
}

/// Lets the card go, however the test ends.
struct Free;

impl Drop for Free {
    fn drop(&mut self) {
        keeper::send(Order::Clock(0));
        RUNNING.store(false, Ordering::Relaxed);
    }
}

fn go(ctx: &egui::Context, clocks: &[u16]) {
    let stopped = Arc::new(AtomicBool::new(false));
    if let Ok(mut flag) = STOP.lock() {
        *flag = Some(Arc::clone(&stopped));
    }
    let result = {
        let _free = Free;
        measure(ctx, clocks, &stopped)
    };
    change(|state| {
        state.run = None;
        match result {
            Ok(outcome) => {
                let _ = std::fs::create_dir_all(crate::settings::data_dir());
                let _ = std::fs::write(file(), outcome.text());
                state.outcome = Some(Arc::new(outcome));
            }
            Err(why) => state.problem = Some(why).filter(|why| !why.is_empty()),
        }
    });
    ctx.request_repaint();
}

/// The clocks to try: the shares of the one it reaches by itself, on the steps the card has.
fn ladder(clocks: &[u16], free: f32) -> Vec<u16> {
    let mut out: Vec<u16> = SHARES.iter().filter_map(|share| clocks.iter().copied().min_by_key(|clock| (f32::from(*clock) - share * free).abs() as u32)).collect();
    out.dedup();
    out.retain(|clock| f32::from(*clock) < free);
    out
}

/// Tells the keeper, and waits until it has done it.
fn hold_down(most: u16) -> Result<(), String> {
    keeper::send(Order::Clock(most));
    let begun = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let clock = keeper::state().ok_or("The helper that sets the clock is gone.")?.clock.unwrap_or_default();
        if clock.chosen == most {
            return match clock.error {
                0 => Ok(()),
                NOT_SUPPORTED => Err(REFUSED.to_owned()),
                code => Err(firmware::error_text(code)),
            };
        }
        if begun.elapsed() > Duration::from_secs(8) {
            return Err("The clock could not be set.".to_owned());
        }
    }
}

fn read(card: &Device) -> Option<Reading> {
    Some(Reading {
        clock: card.clock_info(Clock::Graphics).ok()? as f32,
        watts: card.power_usage().ok()? as f32 / 1000.0,
        celsius: card.temperature(TemperatureSensor::Gpu).map_or(0.0, |celsius| celsius as f32),
    })
}

fn measure(ctx: &egui::Context, clocks: &[u16], stopped: &Arc<AtomicBool>) -> Result<Outcome, String> {
    let nvml = Nvml::init().map_err(|_| SILENT)?;
    let card = nvml.device_by_index(0).map_err(|_| SILENT)?;
    let name = card.name().map_err(|_| SILENT)?;
    // its counter looks back a moment, so it is asked for a second
    let busy = (0..5).filter_map(|_| {
        std::thread::sleep(Duration::from_millis(200));
        card.utilization_rates().ok().map(|load| load.gpu)
    });
    let busy = busy.sum::<u32>() / 5;
    if busy > BUSY_PCT {
        return Err(format!("Something else keeps the card {busy} % busy, so the numbers would be wrong. Try again when that is over."));
    }
    if read(&card).is_none() {
        return Err("The driver does not tell how much power this card takes, so nothing can be compared.".to_owned());
    }
    hold_down(0)?;
    let load = Load::new(&name, Arc::clone(stopped))?;

    let (over, readings) = (AtomicBool::new(false), Mutex::new(Vec::new()));
    let begun = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                if let Some(reading) = read(&card) {
                    if let Ok(mut readings) = readings.lock() {
                        readings.push(reading);
                    }
                    change(|state| {
                        if let Some(run) = &mut state.run {
                            run.now = reading;
                            run.fraction = (begun.elapsed().as_secs_f64() / ALL_S).min(0.99) as f32;
                        }
                    });
                    ctx.request_repaint();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let steps = climb_down(&load, clocks, &readings, stopped);
        over.store(true, Ordering::Relaxed);
        steps
    })
    .map(|steps| Outcome { at: when::now(), card: name, steps })
}

/// Without a limit first, then one highest clock after the other.
fn climb_down(load: &Load, clocks: &[u16], readings: &Mutex<Vec<Reading>>, stopped: &AtomicBool) -> Result<Vec<Step>, String> {
    let work = |seconds: f64| {
        let speed = load.run(seconds)?;
        if stopped.load(Ordering::Relaxed) { Err(String::new()) } else { Ok(speed) }
    };
    let one = |most: u16, settle: f64| {
        change(|state| {
            if let Some(run) = &mut state.run {
                run.most = most;
            }
        });
        work(settle)?;
        readings.lock().map_err(|_| "")?.clear();
        let speed = work(MEASURE_S)?;
        let step = summed_up(most, speed as f32, &readings.lock().map_err(|_| "")?).ok_or(SILENT)?;
        change(|state| {
            if let Some(run) = &mut state.run {
                run.done.push(step);
            }
        });
        Ok::<Step, String>(step)
    };
    let free = one(0, WARM_UP_S)?;
    let mut steps = vec![free];
    let mut ignored = 0;
    for most in ladder(clocks, free.clock) {
        hold_down(most)?;
        let step = one(most, SETTLE_S)?;
        if step.clock > f32::from(most) + 60.0 {
            ignored += 1;
        }
        steps.push(step);
        if ignored == 2 {
            return Err("The driver takes the clock but the card does not keep to it.".to_owned());
        }
    }
    if steps.len() < 3 {
        return Err("The card offers no clocks to choose from.".to_owned());
    }
    Ok(steps)
}

fn summed_up(most: u16, speed: f32, readings: &[Reading]) -> Option<Step> {
    let many = readings.len() as f32;
    let mean = |of: fn(&Reading) -> f32| readings.iter().map(of).sum::<f32>() / many;
    (readings.len() >= 5 && speed > 0.0).then(|| Step { most, speed, clock: mean(|r| r.clock), watts: mean(|r| r.watts), celsius: mean(|r| r.celsius) })
}

/// A test as this kind of card gives it, for pictures.
#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::*;

    pub fn outcome() -> Outcome {
        let step = |most: u16, clock: f32, speed: f32, watts: f32, celsius: f32| Step { most, clock, speed, watts, celsius };
        Outcome {
            at: when::now() - 5_400.0,
            card: "NVIDIA T1200 Laptop GPU".to_owned(),
            // measured on one, December 2026
            steps: vec![
                step(0, 1_416.5, 1.0367, 34.78, 58.6),
                step(1_320, 1_320.0, 0.9749, 32.17, 59.5),
                step(1_215, 1_215.0, 0.8981, 29.93, 60.0),
                step(1_125, 1_125.0, 0.8324, 28.13, 60.0),
                step(1_020, 1_020.0, 0.7531, 26.17, 60.0),
                step(915, 915.0, 0.6723, 24.61, 59.9),
                step(825, 825.0, 0.6063, 23.80, 59.0),
                step(720, 720.0, 0.5292, 22.83, 58.5),
                step(630, 630.0, 0.4631, 21.98, 58.0),
            ],
        }
    }

    #[cfg(feature = "samples")]
    pub fn state(wanted: &str) -> State {
        let outcome = outcome();
        match wanted {
            "new" => State::default(),
            "run" => {
                let done = outcome.steps[..5].to_vec();
                State { run: Some(Progress { done, most: 915, fraction: 0.58, now: Reading { clock: 915.0, watts: 16.6, celsius: 66.0 } }), ..State::default() }
            }
            _ => State { outcome: Some(Arc::new(outcome)), ..State::default() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clocks_to_try_are_steps_of_the_card() {
        // as a T1200 has them: from 2100 down to 300 in steps of 15
        let clocks: Vec<u16> = (20..=140).rev().map(|step| step * 15).collect();
        let tried = ladder(&clocks, 1_410.0);
        assert_eq!(tried.len(), 8);
        assert!(tried.windows(2).all(|pair| pair[0] > pair[1]) && tried.iter().all(|clock| clocks.contains(clock)), "{tried:?}");
        assert!(tried[0] >= 1_290 && tried[7] <= 630, "{tried:?}");
        // a card with few steps is not tried twice at the same one
        assert_eq!(ladder(&[1_000, 500], 1_000.0), [500]);
        assert!(ladder(&[], 1_000.0).is_empty());
    }

    /// A card that gains much from a lower clock.
    fn thirsty() -> Outcome {
        let step = |most: u16, speed: f32, watts: f32| Step { most, clock: f32::from(most), speed, watts, celsius: 70.0 };
        let steps = vec![step(0, 1.782, 34.8), step(1_320, 1.664, 30.1), step(1_215, 1.531, 25.4), step(1_020, 1.286, 18.8), step(915, 1.153, 16.4), step(720, 0.907, 13.7)];
        Outcome { at: 0.0, card: "x".to_owned(), steps }
    }

    fn offered(outcome: &Outcome) -> Vec<(Advice, u16)> {
        outcome.offers().into_iter().map(|(advice, step)| (advice, step.most)).collect()
    }

    #[test]
    fn the_clocks_worth_holding() {
        let outcome = thirsty();
        assert_eq!(offered(&outcome), [(Advice::MostWork, 915), (Advice::NearlyFull, 1_320)]);
        assert!(outcome.sentence().unwrap().starts_with("at 915 MHz every watt does 37 % more"), "{:?}", outcome.sentence());
        assert!((outcome.longer(outcome.best().unwrap()) - 32.7).abs() < 0.1);
        // as a T1200 has it: the best one is nearly the full speed, so a cooler one stands beside it
        let real = samples::outcome();
        assert_eq!(offered(&real), [(Advice::Cool, 1_020), (Advice::NearlyFull, 1_320)]);
        assert!(real.sentence().unwrap().starts_with("it already works close to its best"));
        // a card that is at its best without a limit
        let step = |most: u16, speed: f32, watts: f32| Step { most, speed, watts, ..Step::default() };
        let flat = Outcome { steps: vec![step(0, 2.0, 20.0), step(900, 1.0, 15.0)], ..Outcome::default() };
        assert_eq!(offered(&flat), [(Advice::Cool, 900), (Advice::NearlyFull, 0)]);
        assert!(flat.sentence().unwrap().starts_with("it is at its best when nobody"));
        assert!(Outcome::default().offers().is_empty() && Outcome::default().sentence().is_none());
    }

    #[test]
    fn the_menu_offers_a_few_clocks() {
        let clocks: Vec<u32> = (20..=140).map(|step| step * 15).collect();
        let plain = chosen_from(&clocks, None);
        assert_eq!(plain.iter().map(|(clock, _)| *clock).collect::<Vec<_>>(), [1_800, 1_515, 1_260, 1_050, 885, 720]);
        let advised = chosen_from(&clocks, Some(&thirsty()));
        assert!(advised.contains(&(915, Some(Advice::MostWork))) && advised.contains(&(1_320, Some(Advice::NearlyFull))), "{advised:?}");
        assert!(advised.windows(2).all(|pair| pair[0].0 > pair[1].0) && !advised.iter().any(|(clock, _)| *clock == 885), "{advised:?}");
        assert!(chosen_from(&[], None).is_empty());
    }

    #[test]
    fn the_file_comes_back_as_it_was() {
        let outcome = Outcome { at: 1_766_700_000.0, ..samples::outcome() };
        assert_eq!(Outcome::parse(&outcome.text()), Some(outcome));
        for broken in ["", "x", "17 card\n", "17 card\n1 2 3\n4 5\n", "17 card\n0 1 1 1 1\n"] {
            assert_eq!(Outcome::parse(broken), None, "{broken:?}");
        }
        assert_eq!(Step::parse("900 NaN 1 1 1"), None);
    }

    #[test]
    fn a_step_needs_enough_readings() {
        let reading = Reading { clock: 900.0, watts: 10.0, celsius: 60.0 };
        assert_eq!(summed_up(900, 1.0, &[reading; 4]), None);
        let step = summed_up(900, 1.0, &[reading; 40]).unwrap();
        assert!((step.per_watt() - 0.1).abs() < 1e-3 && (step.clock - 900.0).abs() < 0.1);
        assert_eq!(summed_up(900, 0.0, &[reading; 40]), None);
    }
}
