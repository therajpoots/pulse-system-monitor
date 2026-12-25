//! Fans: the speed of the ones NVIDIA cards have, which the driver lets an administrator choose, and
//! the turns of the two in an HP laptop, which can only be read. The keeper (`sources::keeper`) has
//! the rights for both.
//!
//! A chosen speed is the least one: when it gets hot the fans turn faster, whatever was chosen. With
//! nothing chosen, or nobody there to look after them, they are left to the driver as ever.

use std::ffi::c_void;

use super::firmware::{ACCESS_DENIED, NOT_SUPPORTED, NOT_UNDERSTOOD};
use super::hpbios::{self, Bios};
use super::win::wide;
use crate::snapshot::SmbiosInfo;

/// The speeds to choose from, in percent of the fastest.
pub const CHOICES: [u8; 7] = [40, 50, 60, 70, 80, 90, 100];

/// Whether the BIOS of this PC knows the speed of its fans.
pub fn readable(bios: &SmbiosInfo) -> bool {
    hpbios::is_hp(bios) && hpbios::has(&[b"GTMS"])
}

/// How the fans are doing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    /// The least speed, in percent.
    pub chosen: u8,
    /// The speed now, higher when it is hot; 0 = left to the firmware.
    pub level: u8,
    /// The warmest card; 0 = no reading.
    pub celsius: u8,
    /// Windows' code or one of the firmware; 0 = all is well.
    pub error: u32,
}

impl State {
    pub fn text(&self) -> String {
        format!("{} {} {} {}", self.chosen, self.level, self.celsius, self.error)
    }

    pub fn parse(text: &str) -> Option<State> {
        let numbers: Vec<u32> = text.split(' ').map(|word| word.parse().ok()).collect::<Option<_>>()?;
        let [chosen, level, celsius, error] = numbers[..] else { return None };
        let small = |number: u32| u8::try_from(number).ok();
        Some(State { chosen: small(chosen)?, level: small(level)?, celsius: small(celsius)?, error })
    }
}

/// The least speed at a temperature, in percent: any below 60 °C, all there is from 90 °C on.
fn needed(celsius: f32) -> f32 {
    const CURVE: [(f32, f32); 4] = [(60.0, 40.0), (70.0, 50.0), (80.0, 70.0), (90.0, 100.0)];
    match CURVE.iter().position(|(warm, _)| celsius < *warm) {
        Some(0) => 0.0,
        Some(at) => {
            let ((from, low), (to, high)) = (CURVE[at - 1], CURVE[at]);
            low + (high - low) * (celsius - from) / (to - from)
        }
        None => 100.0,
    }
}

/// Goes from one speed to the next without howling.
#[derive(Default)]
struct Pace {
    /// The temperature without its short peaks.
    warm: Option<f32>,
    level: u8,
}

impl Pace {
    const STEP: u8 = 5;

    /// The speed for the next seconds: up at once, down step by step.
    fn next(&mut self, chosen: u8, celsius: u8) -> u8 {
        let now = celsius as f32;
        let warm = match self.warm {
            Some(before) if now < 95.0 => before + (now - before) * 0.5,
            _ => now,
        };
        self.warm = Some(warm);
        let step = Self::STEP as f32;
        let wanted = ((needed(warm) / step).ceil() * step) as u8;
        self.level = wanted.max(chosen).max(self.level.saturating_sub(Self::STEP)).min(100);
        self.level
    }
}

/// The controller of HP's laptops counts how long a fan takes for one turn, in parts of a minute.
const TICKS: f32 = 245_760.0;

/// Turns per minute; a fan that stands still has no time for a turn.
fn turns(ticks: u8) -> u16 {
    match ticks {
        0 | 0xFF => 0,
        ticks => (TICKS / ticks as f32).round() as u16,
    }
}

/// The two fans of an HP laptop, which only an administrator may ask for. They can be read but not
/// told anything: on a ZBook Power G8 the BIOS takes an order for a speed, says "done", and the
/// controller goes on as before.
pub struct Own(Bios);

impl Own {
    pub fn open() -> Result<Own, u32> {
        let mut own = Own(Bios::open()?);
        own.speeds()?;
        Ok(own)
    }

    /// Turns per minute, 0 for a fan that stands still or is not there.
    pub fn speeds(&mut self) -> Result<[u16; 2], u32> {
        const THERMAL: u32 = 0x28;
        const SPEEDS: u8 = 7;
        let told = self.0.read(THERMAL, &[SPEEDS, 0, 0, 0], 128)?;
        told.get(..5).map(|bytes| [turns(bytes[2]), turns(bytes[4])]).ok_or(NOT_UNDERSTOOD)
    }
}

type Device = *mut c_void;

/// The few functions of NVIDIA's library that are about fans.
struct Library {
    module: isize,
    set: unsafe extern "C" fn(Device, u32, u32) -> i32,
    set_usual: unsafe extern "C" fn(Device, u32) -> i32,
    temperature: unsafe extern "C" fn(Device, i32, *mut u32) -> i32,
    close: unsafe extern "C" fn() -> i32,
}

/// NVIDIA cards with fans of their own.
struct Cards {
    library: Library,
    cards: Vec<Card>,
}

struct Card {
    device: Device,
    fans: u32,
    pace: Pace,
}

/// NVIDIA's codes in Windows' words.
fn told(code: i32) -> Result<(), u32> {
    match code {
        0 => Ok(()),
        4 => Err(ACCESS_DENIED),
        _ => Err(NOT_SUPPORTED),
    }
}

impl Cards {
    fn open() -> Option<Cards> {
        use windows_sys::Win32::Foundation::FreeLibrary;
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
        unsafe {
            let module = LoadLibraryExW(wide("nvml.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module == 0 {
                return None;
            }
            macro_rules! function {
                ($name:literal) => {
                    GetProcAddress(module, concat!($name, "\0").as_ptr()).map(|f| std::mem::transmute(f))
                };
            }
            let begin: Option<unsafe extern "C" fn() -> i32> = function!("nvmlInit_v2");
            let count: Option<unsafe extern "C" fn(*mut u32) -> i32> = function!("nvmlDeviceGetCount_v2");
            let by_index: Option<unsafe extern "C" fn(u32, *mut Device) -> i32> = function!("nvmlDeviceGetHandleByIndex_v2");
            let fans_of: Option<unsafe extern "C" fn(Device, *mut u32) -> i32> = function!("nvmlDeviceGetNumFans");
            let library = (|| {
                Some(Library {
                    module,
                    set: function!("nvmlDeviceSetFanSpeed_v2")?,
                    set_usual: function!("nvmlDeviceSetDefaultFanSpeed_v2")?,
                    temperature: function!("nvmlDeviceGetTemperature")?,
                    close: function!("nvmlShutdown")?,
                })
            })();
            let (Some(begin), Some(count), Some(by_index), Some(fans_of), Some(library)) = (begin, count, by_index, fans_of, library) else {
                FreeLibrary(module);
                return None;
            };
            if begin() != 0 {
                FreeLibrary(module);
                return None;
            }
            let mut all = 0;
            count(&mut all);
            let mut cards = Vec::new();
            for index in 0..all {
                let (mut device, mut fans) = (std::ptr::null_mut(), 0);
                if by_index(index, &mut device) == 0 && fans_of(device, &mut fans) == 0 && fans > 0 {
                    cards.push(Card { device, fans, pace: Pace::default() });
                }
            }
            // without fans it is closed again, so that a laptop's card may sleep
            let found = Cards { library, cards };
            (!found.cards.is_empty()).then_some(found)
        }
    }

    fn look(&mut self, state: &mut State) -> Result<(), u32> {
        let mut result = Ok(());
        for card in &mut self.cards {
            const CHIP: i32 = 0;
            let mut celsius = 0;
            let read = told(unsafe { (self.library.temperature)(card.device, CHIP, &mut celsius) });
            let set = read.and_then(|()| {
                let celsius = celsius.min(125) as u8;
                let level = card.pace.next(state.chosen, celsius);
                state.celsius = state.celsius.max(celsius);
                state.level = state.level.max(level);
                (0..card.fans).try_for_each(|fan| told(unsafe { (self.library.set)(card.device, fan, level as u32) }))
            });
            if set.is_err() {
                self.library.leave(card);
                result = set;
            }
        }
        result
    }
}

impl Library {
    fn leave(&self, card: &Card) {
        for fan in 0..card.fans {
            unsafe {
                (self.set_usual)(card.device, fan);
            }
        }
    }
}

impl Drop for Cards {
    fn drop(&mut self) {
        for card in &self.cards {
            self.library.leave(card);
        }
        unsafe {
            (self.library.close)();
            windows_sys::Win32::Foundation::FreeLibrary(self.library.module);
        }
    }
}

/// Looks after the fans while a speed is chosen; without it they are left to the driver.
pub struct Watch {
    cards: Option<Cards>,
    state: State,
}

impl Watch {
    pub fn new(chosen: u8) -> Watch {
        let mut watch = Watch { cards: Cards::open(), state: State::default() };
        watch.set(chosen);
        watch
    }

    pub fn set(&mut self, chosen: u8) {
        self.state.chosen = chosen.clamp(CHOICES[0], 100);
        // a lower speed chosen by hand comes at once
        if let Some(cards) = &mut self.cards {
            cards.cards.iter_mut().for_each(|card| card.pace.level = 0);
        }
    }

    pub fn look(&mut self) {
        let mut state = State { chosen: self.state.chosen, ..State::default() };
        let result = self.cards.as_mut().map_or(Err(NOT_SUPPORTED), |cards| cards.look(&mut state));
        state.error = result.err().unwrap_or(0);
        self.state = state;
    }

    pub fn state(&self) -> State {
        self.state
    }
}

/// `--probe`: what the BIOS answers about the fans. Only reads.
pub fn examine() -> String {
    let begun = std::time::Instant::now();
    let told = Own::open().and_then(|mut own| own.speeds());
    format!("fans: {told:?} in {:.1} ms\n", begun.elapsed().as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_counts_more_than_the_choice() {
        assert_eq!((needed(30.0), needed(60.0), needed(75.0), needed(90.0), needed(120.0)), (0.0, 40.0, 60.0, 100.0, 100.0));
        let mut pace = Pace::default();
        assert_eq!(pace.next(50, 45), 50);
        // one hot reading is a peak, several of them are heat
        let up: Vec<u8> = (0..4).map(|_| pace.next(50, 88)).collect();
        assert_eq!(up, [50, 65, 80, 90]);
        // too hot: everything at once
        assert_eq!(pace.next(50, 97), 100);
        // and slowly back
        let back: Vec<u8> = (0..14).map(|_| pace.next(50, 45)).collect();
        assert!(back.windows(2).all(|two| two[0] >= two[1] && two[0] - two[1] <= 5), "{back:?}");
        assert_eq!(back.last(), Some(&50));
    }

    #[test]
    fn ticks_become_turns() {
        assert_eq!((turns(0), turns(0xFF), turns(80)), (0, 0, 3072));
    }

    #[test]
    fn the_state_travels_as_words() {
        let state = State { chosen: 60, level: 100, celsius: 97, error: 0x8006 };
        assert_eq!(State::parse(&state.text()), Some(state));
        assert_eq!(State::parse("60 100 97"), None);
        assert_eq!(State::parse("60 300 97 0"), None);
    }
}
