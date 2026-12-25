//! What each maker's firmware wants to hear to hold the battery below 100 %.
//!
//! The commands are those of the open drivers in Linux and of open tools for single makers. Every way
//! reads first and writes only what differs; an answer that is not understood ends it.

use windows_sys::core::GUID;

use super::{hp, Plan, Reach, Wish};
use crate::sources::firmware::{self, Driver, Methods, FROM_FIRMWARE, NOT_SUPPORTED, NOT_UNDERSTOOD};
use crate::sources::win;
use crate::snapshot::SmbiosInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    Hp,
    ThinkPad,
    IdeaPad,
    Asus,
    Acer,
    Msi,
    Huawei,
    Lg,
    Gigabyte,
    Framework,
    Dell,
}

impl Maker {
    #[cfg(test)]
    pub const ALL: [Maker; 11] = [
        Maker::Hp,
        Maker::ThinkPad,
        Maker::IdeaPad,
        Maker::Asus,
        Maker::Acer,
        Maker::Msi,
        Maker::Huawei,
        Maker::Lg,
        Maker::Gigabyte,
        Maker::Framework,
        Maker::Dell,
    ];

    /// The ways a laptop of this maker may have, by the name in its BIOS.
    pub fn candidates(name: &str) -> &'static [Maker] {
        let name = name.trim().to_ascii_lowercase();
        let starts = |words: &[&str]| words.iter().any(|word| name.starts_with(word));
        match () {
            _ if name == "hp" || starts(&["hp ", "hewlett"]) => &[Maker::Hp],
            _ if starts(&["lenovo"]) => &[Maker::ThinkPad, Maker::IdeaPad],
            _ if starts(&["asus"]) => &[Maker::Asus],
            _ if starts(&["acer"]) => &[Maker::Acer],
            _ if starts(&["micro-star", "msi"]) => &[Maker::Msi],
            _ if starts(&["huawei", "honor"]) => &[Maker::Huawei],
            _ if starts(&["lg electronics"]) => &[Maker::Lg],
            _ if starts(&["gigabyte", "aorus"]) => &[Maker::Gigabyte],
            _ if starts(&["framework"]) => &[Maker::Framework],
            _ if starts(&["dell", "alienware"]) => &[Maker::Dell],
            _ => &[],
        }
    }

    pub fn reach(self, product: &str) -> Reach {
        let free = |lowest: u8| Reach { lowest, highest: 95, only: &[], start: true, watched: false };
        let only = |levels: &'static [u8]| Reach { lowest: levels[0], highest: levels[levels.len() - 1], only: levels, start: false, watched: false };
        match self {
            Maker::Hp => Reach { watched: true, ..free(20) },
            Maker::ThinkPad => free(45),
            // below the level its own limiter holds, it would charge on
            Maker::IdeaPad => Reach { watched: true, ..free(60) },
            Maker::Acer => Reach { watched: true, ..free(80) },
            Maker::Asus if asus::two_levels(product) => only(&[60, 80]),
            Maker::Asus => Reach { start: false, ..free(40) },
            Maker::Msi => only(&[60, 80]),
            Maker::Huawei => free(40),
            Maker::Lg => only(&[80]),
            Maker::Gigabyte => Reach { start: false, ..free(60) },
            Maker::Framework => free(20),
            Maker::Dell => free(55),
        }
    }

    /// Asks the firmware whether it knows the limit. 5: only an administrator may ask; another code:
    /// it does not.
    pub fn check(self) -> Result<(), u32> {
        match self {
            Maker::Hp => hp::state().map(|_| ()),
            Maker::ThinkPad => thinkpad::levels(&Driver::open(thinkpad::DRIVER, false)?).map(|_| ()),
            Maker::IdeaPad => ideapad::state(&ideapad::driver()?).map(|_| ()),
            Maker::Asus => asus::state(&Driver::open(asus::DRIVER, true)?).map(|_| ()),
            Maker::Acer => acer::state(&mut Methods::open(&acer::METHODS)?).map(|_| ()),
            Maker::Msi => msi::level(&mut Methods::open(&msi::METHODS)?).map(|_| ()),
            Maker::Huawei => huawei::ask(&mut Methods::open(&huawei::METHODS)?, huawei::READ).map(|_| ()),
            Maker::Lg => lg::level(&mut Methods::open(&lg::METHODS)?).map(|_| ()),
            Maker::Gigabyte => gigabyte::state(&mut Methods::open(&gigabyte::READ)?).map(|_| ()),
            Maker::Framework => framework::levels(&Driver::open(framework::DRIVER, true)?).map(|_| ()),
            Maker::Dell => dell::Bios::open()?.state().map(|_| ()),
        }
    }

    /// Whether the firmware listens to a program with the rights this one has.
    pub fn opens(self) -> bool {
        match self {
            Maker::ThinkPad => Driver::open(thinkpad::DRIVER, true).is_ok(),
            // the check itself has opened everything
            _ => true,
        }
    }

    /// For a program that may not ask: whether this model is one that can do it.
    pub fn likely(self, bios: &SmbiosInfo) -> bool {
        match self {
            Maker::Hp => hp::likely(&bios.board_product),
            Maker::Dell => dell::known(),
            _ => true,
        }
    }

    pub fn apply(self, wish: Wish) -> Result<(), u32> {
        match self {
            Maker::Hp => hp::apply(wish),
            Maker::ThinkPad => thinkpad::apply(wish),
            Maker::IdeaPad => ideapad::apply(wish),
            Maker::Asus => asus::apply(wish),
            Maker::Acer => acer::apply(wish),
            Maker::Msi => msi::apply(wish),
            Maker::Huawei => huawei::apply(wish),
            Maker::Lg => lg::apply(wish),
            Maker::Gigabyte => gigabyte::apply(wish),
            Maker::Framework => framework::apply(wish),
            Maker::Dell => dell::apply(wish),
        }
    }

    /// What stays behind when Windows shuts down. HP's pause has no level of its own, so a laptop that
    /// is switched off would never charge; the others hold their level.
    pub fn at_the_end(self, plan: Plan) -> Wish {
        match self {
            Maker::Hp => Wish::Normal,
            _ => Wish::Hold { plan, rest: true },
        }
    }
}

/// Whether charging should be paused now.
pub(super) fn paused(wish: Wish) -> bool {
    matches!(wish, Wish::Hold { rest: true, .. })
}

/// The upper level, 100 without a limit.
fn upper(wish: Wish) -> u8 {
    match wish {
        Wish::Normal => 100,
        Wish::Hold { plan, .. } => plan.limit,
    }
}

fn word(bytes: &[u8], at: usize) -> Result<u32, u32> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or(NOT_UNDERSTOOD)
}

fn words(list: &[u32]) -> Vec<u8> {
    list.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Lenovo ThinkPad: two thresholds that the laptop holds by itself.
mod thinkpad {
    use super::*;

    pub const DRIVER: &str = r"\\.\IBMPmDrv";
    const MODE: u32 = 0x22_261C;
    const READ_START: u32 = 0x22_262C;
    const SET_START: u32 = 0x22_2630;
    const READ_STOP: u32 = 0x22_2634;
    const SET_STOP: u32 = 0x22_2638;
    /// The built-in battery.
    const BATTERY: u32 = 0x100;

    fn ask(driver: &Driver, code: u32, value: u32) -> Result<u32, u32> {
        let told = word(&driver.ask(code, &value.to_le_bytes(), 4)?, 0)?;
        if told >> 31 != 0 {
            return Err(NOT_SUPPORTED);
        }
        Ok(told)
    }

    fn level(driver: &Driver, code: u32) -> Result<u8, u32> {
        let told = ask(driver, code, BATTERY)?;
        if told & BATTERY == 0 {
            return Err(NOT_SUPPORTED);
        }
        Ok(told as u8)
    }

    /// Start and stop; both 0 without a limit.
    pub fn levels(driver: &Driver) -> Result<(u8, u8), u32> {
        Ok((level(driver, READ_START)?, level(driver, READ_STOP)?))
    }

    /// Start must stay below stop at every moment, so the order depends on the direction.
    pub fn steps(old: (u8, u8), new: (u8, u8)) -> [(u32, u32); 2] {
        let start = (SET_START, BATTERY | new.0 as u32);
        let stop = (SET_STOP, BATTERY | new.1 as u32);
        if new.1 <= old.0 {
            [start, stop]
        } else {
            [stop, start]
        }
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let driver = Driver::open(DRIVER, true)?;
        let old = levels(&driver)?;
        match wish {
            Wish::Hold { plan, .. } if old != (plan.resume, plan.limit) => {
                ask(&driver, MODE, BATTERY | 1)?;
                for (code, value) in steps(old, (plan.resume, plan.limit)) {
                    ask(&driver, code, value)?;
                }
            }
            Wish::Normal if old != (0, 0) => {
                ask(&driver, SET_STOP, BATTERY)?;
                ask(&driver, SET_START, BATTERY)?;
                ask(&driver, MODE, 0)?;
            }
            _ => {}
        }
        Ok(())
    }
}

/// Other Lenovo laptops: "conservation mode" stops charging at 60 or 80 %, whichever the model has.
mod ideapad {
    use super::*;

    const ASK: u32 = 0x8310_20F8;
    const STATE: u32 = 0xFF;
    const CONSERVE: u32 = 0x3;
    const CHARGE: u32 = 0x5;
    const NOT_RAPID: u32 = 0x8;

    pub fn driver() -> Result<Driver, u32> {
        Driver::open(r"\\.\EnergyDrv", true)
    }

    fn ask(driver: &Driver, value: u32) -> Result<u32, u32> {
        word(&driver.ask(ASK, &value.to_le_bytes(), 4)?, 0)
    }

    /// (conserving, charging rapidly), as bits of the answer.
    pub fn read(told: u32) -> Option<(bool, bool)> {
        let (charges, conserves, rapid) = (told & 1 << 9 != 0, told & 1 << 5 != 0, told & 1 << 2 != 0);
        (charges || conserves).then_some((conserves, charges && rapid))
    }

    pub fn state(driver: &Driver) -> Result<(bool, bool), u32> {
        read(ask(driver, STATE)?).ok_or(NOT_SUPPORTED)
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let driver = driver()?;
        let (conserves, rapid) = state(&driver)?;
        if paused(wish) == conserves {
            return Ok(());
        }
        if conserves {
            return ask(&driver, CHARGE).map(|_| ());
        }
        if rapid {
            ask(&driver, NOT_RAPID)?;
        }
        ask(&driver, CONSERVE).map(|_| ())
    }
}

/// ASUS: one level that the laptop holds by itself.
mod asus {
    use super::*;

    pub const DRIVER: &str = r"\\.\ATKACPI";
    const ASK: u32 = 0x22_240C;
    const READ: u32 = 0x5354_5344;
    const SET: u32 = 0x5356_4544;
    const LIMIT: u32 = 0x12_0057;
    const PRESENT: u32 = 0x1_0000;

    /// Models that know 60, 80 and 100 % only.
    pub fn two_levels(product: &str) -> bool {
        let has = |names: &[&str]| names.iter().any(|name| product.contains(name));
        has(&["GU405", "GU606", "H760", "GA403", "GU605", "GA605", "GA503R"]) || (has(&["TUF"]) && !has(&["FX507Z", "FA617", "FA607", "FX607"]))
    }

    pub fn question(method: u32, value: u32) -> Vec<u8> {
        words(&[method, 8, LIMIT, value])
    }

    fn ask(driver: &Driver, method: u32, value: u32) -> Result<u32, u32> {
        word(&driver.ask(ASK, &question(method, value), 16)?, 0)
    }

    pub fn state(driver: &Driver) -> Result<u32, u32> {
        let told = ask(driver, READ, 0)?;
        if told & PRESENT == 0 {
            return Err(NOT_SUPPORTED);
        }
        Ok(told & 0xFF)
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let driver = Driver::open(DRIVER, true)?;
        let limit = upper(wish) as u32;
        if state(&driver)? != limit && ask(&driver, SET, limit)? != 1 {
            return Err(NOT_UNDERSTOOD);
        }
        Ok(())
    }
}

/// Acer: "battery health mode" stops charging at 80 %.
mod acer {
    use super::*;

    pub const METHODS: GUID = GUID { data1: 0x7977_2EC5, data2: 0x04B1, data3: 0x4BFD, data4: [0x84, 0x3C, 0x61, 0xE7, 0xF7, 0x7B, 0x6C, 0xC9] };
    const READ: u32 = 20;
    const SET: u32 = 21;

    pub fn state(methods: &mut Methods) -> Result<bool, u32> {
        let told = methods.call(READ, &[1, 1, 0, 0], 8)?;
        match told.get(..4) {
            Some(bytes) if bytes[0] & 1 != 0 => Ok(bytes[3] > 0),
            Some(_) => Err(NOT_SUPPORTED),
            None => Err(NOT_UNDERSTOOD),
        }
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let mut methods = Methods::open(&METHODS)?;
        let pause = paused(wish);
        if state(&mut methods)? != pause {
            methods.call(SET, &[1, 1, pause as u8, 0, 0, 0, 0, 0], 4)?;
        }
        Ok(())
    }
}

/// MSI: a byte in the memory of the battery controller. Its address differs, so only a byte that
/// holds one of the three values MSI's own program writes is taken for it.
mod msi {
    use super::*;

    pub const METHODS: GUID = GUID { data1: 0xABBC_0F6E, data2: 0x8EA1, data3: 0x11D1, data4: [0x00, 0xA0, 0xC9, 0x06, 0x29, 0x10, 0x00, 0x00] };
    const VERSION: u32 = 0x1D;
    const CONTROLLER: u32 = 0x03;
    const READ: u32 = 0x1B;
    const WRITE: u32 = 0x1C;
    const ADDRESSES: [u8; 2] = [0xD7, 0xEF];

    pub fn is_level(byte: u8) -> bool {
        [60 | 0x80, 80 | 0x80, 100 | 0x80].contains(&byte)
    }

    fn ask(methods: &mut Methods, method: u32, data: &[u8]) -> Result<u8, u32> {
        let mut input = [0u8; 32];
        input[..data.len()].copy_from_slice(data);
        match methods.call(method, &input, 32)?.get(..2) {
            Some(told) if told[0] != 0 => Ok(told[1]),
            Some(_) => Err(NOT_SUPPORTED),
            None => Err(NOT_UNDERSTOOD),
        }
    }

    /// The address and what stands there.
    pub fn level(methods: &mut Methods) -> Result<(u8, u8), u32> {
        if ask(methods, VERSION, &[])? != 2 || ask(methods, CONTROLLER, &[])? & 0x80 == 0 {
            return Err(NOT_SUPPORTED);
        }
        let mut found = None;
        for address in ADDRESSES {
            let byte = ask(methods, READ, &[address])?;
            if is_level(byte) && found.replace((address, byte)).is_some() {
                return Err(NOT_SUPPORTED);
            }
        }
        found.ok_or(NOT_SUPPORTED)
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let mut methods = Methods::open(&METHODS)?;
        let wanted = upper(wish) | 0x80;
        let (address, byte) = level(&mut methods)?;
        if byte == wanted {
            return Ok(());
        }
        if !is_level(wanted) {
            return Err(NOT_SUPPORTED);
        }
        ask(&mut methods, WRITE, &[address, wanted])?;
        if ask(&mut methods, READ, &[address])? != wanted {
            return Err(NOT_UNDERSTOOD);
        }
        Ok(())
    }
}

/// Huawei and Honor: two thresholds that the laptop holds by itself.
mod huawei {
    use super::*;

    pub const METHODS: GUID = GUID { data1: 0xABBC_0F5B, data2: 0x8EA1, data3: 0x11D1, data4: [0xA0, 0x00, 0xC9, 0x06, 0x29, 0x10, 0x00, 0x00] };
    pub const READ: [u8; 8] = [0x03, 0x11, 0, 0, 0, 0, 0, 0];

    fn set(start: u8, stop: u8) -> [u8; 8] {
        [0x03, 0x10, start, stop, 0, 0, 0, 0]
    }

    /// The 256 bytes after the first four. Some models want to be asked twice.
    pub fn ask(methods: &mut Methods, question: [u8; 8]) -> Result<Vec<u8>, u32> {
        let mut told = Vec::new();
        for _ in 0..2 {
            told = methods.call(1, &question, 260)?;
            if told.get(4) == Some(&0) {
                break;
            }
        }
        match told.get(4) {
            Some(0) => Ok(told.split_off(4)),
            Some(_) => Err(NOT_SUPPORTED),
            None => Err(NOT_UNDERSTOOD),
        }
    }

    /// The last two bytes that say something: start and stop.
    pub fn levels(told: &[u8]) -> Option<(u8, u8)> {
        told.iter().rposition(|b| *b != 0).filter(|at| *at >= 2).map(|at| (told[at - 1], told[at]))
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let mut methods = Methods::open(&METHODS)?;
        let old = levels(&ask(&mut methods, READ)?);
        match wish {
            Wish::Hold { plan, .. } if old != Some((plan.resume, plan.limit)) => ask(&mut methods, set(plan.resume, plan.limit)).map(|_| ()),
            Wish::Normal if old.is_some_and(|(_, stop)| stop < 100) => {
                // some models switch the protection off without forgetting the levels
                ask(&mut methods, set(0, 0))?;
                std::thread::sleep(std::time::Duration::from_secs(1));
                ask(&mut methods, set(0, 100)).map(|_| ())
            }
            _ => Ok(()),
        }
    }
}

/// LG gram: stops at 80 %, or not at all.
mod lg {
    use super::*;

    pub const METHODS: GUID = GUID { data1: 0x2B4F_501A, data2: 0xBD3C, data3: 0x4394, data4: [0x8D, 0xCF, 0x00, 0xA7, 0xD2, 0xBC, 0x82, 0x10] };
    const LIMIT: u32 = 0x10C;
    const GET: u32 = 1;
    const SET: u32 = 2;

    pub fn question(what: u32, level: u32) -> Vec<u8> {
        words(&[LIMIT, what, 0, 0, level, 0, 0, 0])
    }

    pub fn level(methods: &mut Methods) -> Result<u8, u32> {
        match methods.call(1, &question(GET, 0), 32)?.get(0x10) {
            Some(level @ (80 | 100)) => Ok(*level),
            _ => Err(NOT_SUPPORTED),
        }
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let mut methods = Methods::open(&METHODS)?;
        let wanted = upper(wish);
        if level(&mut methods)? != wanted {
            methods.call(1, &question(SET, wanted as u32), 32)?;
        }
        Ok(())
    }
}

/// Gigabyte and AORUS: a mode "own level" and the level.
mod gigabyte {
    use super::*;

    pub const READ: GUID = GUID { data1: 0xABBC_0F6F, data2: 0x8EA1, data3: 0x11D1, data4: [0x00, 0xA0, 0xC9, 0x06, 0x29, 0x10, 0x00, 0x00] };
    const WRITE: GUID = GUID { data1: 0xABBC_0F75, ..READ };
    const MODE: u32 = 0x64;
    const LIMIT: u32 = 0x65;
    const OWN_LEVEL: u32 = 4;

    /// Mode and level.
    pub fn state(methods: &mut Methods) -> Result<(u32, u32), u32> {
        let mut ask = |method| word(&methods.call(method, &[0; 4], 4)?, 0);
        match (ask(MODE)?, ask(LIMIT)?) {
            (mode @ (0 | OWN_LEVEL), limit @ 60..=100) => Ok((mode, limit)),
            _ => Err(NOT_SUPPORTED),
        }
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let old = state(&mut Methods::open(&READ)?)?;
        let new = match wish {
            Wish::Normal => (0, old.1),
            Wish::Hold { plan, .. } => (OWN_LEVEL, plan.limit as u32),
        };
        let mut methods = Methods::open(&WRITE)?;
        if old.1 != new.1 {
            methods.call(LIMIT, &new.1.to_le_bytes(), 4)?;
        }
        if old.0 != new.0 {
            methods.call(MODE, &new.0.to_le_bytes(), 4)?;
        }
        Ok(())
    }
}

/// Framework: two levels in the open controller of the laptop.
mod framework {
    use super::*;

    pub const DRIVER: &str = r"\\.\GLOBALROOT\Device\CrosEC";
    const ASK: u32 = 0x80EC_E004;
    const LIMITS: u32 = 0x3E03;
    const HEAD: usize = 20;
    const ROOM: usize = 0xF8;
    const OFF: u8 = 1;
    const SET: u8 = 2;
    const GET: u8 = 8;

    pub fn question(mode: u8, upper: u8, lower: u8) -> Vec<u8> {
        let mut bytes = words(&[0, LIMITS, 3, ROOM as u32, 0xFF]);
        bytes.extend([mode, upper, lower]);
        bytes.resize(HEAD + ROOM, 0);
        bytes
    }

    fn ask(driver: &Driver, mode: u8, upper: u8, lower: u8) -> Result<Vec<u8>, u32> {
        let mut told = driver.ask(ASK, &question(mode, upper, lower), HEAD + ROOM)?;
        match word(&told, 16)? {
            0 => Ok(told.split_off(HEAD)),
            _ => Err(NOT_SUPPORTED),
        }
    }

    /// Lower and upper level.
    pub fn levels(driver: &Driver) -> Result<(u8, u8), u32> {
        match ask(driver, GET, 0, 0)?.get(..2) {
            Some(told) => Ok((told[1], told[0])),
            None => Err(NOT_UNDERSTOOD),
        }
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let driver = Driver::open(DRIVER, true)?;
        let old = levels(&driver)?;
        match wish {
            Wish::Hold { plan, .. } if old != (plan.resume, plan.limit) => ask(&driver, SET, plan.limit, plan.resume).map(|_| ()),
            Wish::Normal if (1..100).contains(&old.1) => ask(&driver, OFF, 0, 0).map(|_| ()),
            _ => Ok(()),
        }
    }
}

/// Dell: settings of the BIOS ("tokens"), among them a charging mode with two levels of one's own.
mod dell {
    use super::*;

    const METHODS: GUID = GUID { data1: 0xA805_93CE, data2: 0xA997, data3: 0x11DA, data4: [0xB0, 0x12, 0xB6, 0x22, 0xA1, 0xEF, 0x54, 0x92] };
    const DESCRIPTION: GUID = GUID { data1: 0x8D9D_DCBC, ..METHODS };
    const OWN_LEVELS: u16 = 0x343;
    const STANDARD: u16 = 0x346;
    const ADAPTIVE: u16 = 0x342;
    const START: u16 = 0x349;
    const STOP: u16 = 0x34A;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Token {
        id: u16,
        location: u16,
        value: u16,
    }

    /// The table of one structure in the BIOS data: eleven bytes, then six for each token.
    pub fn tokens(structure: &[u8]) -> Vec<Token> {
        let half = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let rows = structure.get(11..).unwrap_or_default().chunks_exact(6);
        rows.map(|b| Token { id: half(b, 0), location: half(b, 2), value: half(b, 4) }).take_while(|t| t.id != 0xFFFF).collect()
    }

    fn all_tokens() -> Vec<Token> {
        win::smbios_structures(0xDA).iter().flat_map(|data| tokens(data)).collect()
    }

    pub fn known() -> bool {
        let tokens = all_tokens();
        [OWN_LEVELS, START, STOP].iter().all(|id| tokens.iter().any(|t| t.id == *id))
    }

    /// Reads or writes a token.
    pub fn question(write: bool, location: u16, value: u16, size: usize) -> Vec<u8> {
        let mut bytes = words(&[write as u32, location as u32, value as u32, 0, 0, 0, 0, 0, 0]);
        bytes.resize(size, 0);
        bytes
    }

    pub struct Bios {
        methods: Methods,
        tokens: Vec<Token>,
        /// How long questions have to be.
        size: usize,
    }

    impl Bios {
        pub fn open() -> Result<Bios, u32> {
            if !known() {
                return Err(NOT_SUPPORTED);
            }
            let methods = Methods::open(&METHODS)?;
            let told = firmware::data_block(&DESCRIPTION)?;
            if told.get(..8) != Some(b"DELL WMI") {
                return Err(NOT_SUPPORTED);
            }
            match word(&told, 12)? as usize {
                length @ 44..=65_536 => Ok(Bios { methods, tokens: all_tokens(), size: length - 8 }),
                _ => Err(NOT_UNDERSTOOD),
            }
        }

        fn token(&self, id: u16) -> Result<Token, u32> {
            self.tokens.iter().copied().find(|t| t.id == id).ok_or(NOT_SUPPORTED)
        }

        fn ask(&mut self, write: bool, token: Token, value: u16) -> Result<u16, u32> {
            let told = self.methods.call(1, &question(write, token.location, value, self.size), self.size)?;
            match word(&told, 20)? as i32 {
                0 => word(&told, 24).map(|value| value as u16),
                -2 => Err(NOT_SUPPORTED),
                code => Err(FROM_FIRMWARE | (code as u32 & 0xFF)),
            }
        }

        fn read(&mut self, id: u16) -> Result<u16, u32> {
            let token = self.token(id)?;
            self.ask(false, token, 0)
        }

        fn write(&mut self, id: u16, value: Option<u16>) -> Result<(), u32> {
            let token = self.token(id)?;
            self.ask(true, token, value.unwrap_or(token.value)).map(|_| ())
        }

        /// Whether the own levels are in force, start and stop.
        pub fn state(&mut self) -> Result<(bool, u16, u16), u32> {
            let own = self.read(OWN_LEVELS)? == self.token(OWN_LEVELS)?.value;
            Ok((own, self.read(START)?, self.read(STOP)?))
        }
    }

    pub fn apply(wish: Wish) -> Result<(), u32> {
        let mut bios = Bios::open()?;
        let (own, start, stop) = bios.state()?;
        match wish {
            Wish::Hold { plan, .. } => {
                let (new_start, new_stop) = (plan.resume as u16, plan.limit as u16);
                // the BIOS wants five points between the two at every moment
                let start_first = new_stop < start + 5;
                let order = if start_first { [(START, new_start, start), (STOP, new_stop, stop)] } else { [(STOP, new_stop, stop), (START, new_start, start)] };
                for (id, new, old) in order {
                    if new != old {
                        bios.write(id, Some(new))?;
                    }
                }
                if !own {
                    bios.write(OWN_LEVELS, None)?;
                }
                Ok(())
            }
            Wish::Normal if own => {
                let usual = if bios.token(ADAPTIVE).is_ok() { ADAPTIVE } else { STANDARD };
                bios.write(usual, None)
            }
            Wish::Normal => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_are_known_by_their_name() {
        assert_eq!(Maker::candidates("HP"), [Maker::Hp]);
        assert_eq!(Maker::candidates("Hewlett-Packard"), [Maker::Hp]);
        assert_eq!(Maker::candidates("LENOVO"), [Maker::ThinkPad, Maker::IdeaPad]);
        assert_eq!(Maker::candidates("ASUSTeK COMPUTER INC."), [Maker::Asus]);
        assert_eq!(Maker::candidates("Micro-Star International Co., Ltd."), [Maker::Msi]);
        assert_eq!(Maker::candidates("Dell Inc."), [Maker::Dell]);
        assert!(Maker::candidates("Microsoft Corporation").is_empty());
        assert!(Maker::candidates("").is_empty());
    }

    #[test]
    fn thresholds_never_cross_on_their_way() {
        for old in [(0u8, 0u8), (45, 50), (75, 80), (90, 95), (40, 99)] {
            for new in [(40u8, 45u8), (45, 50), (60, 80), (90, 95)] {
                let mut now = old;
                for (code, value) in thinkpad::steps(old, new) {
                    let level = value as u8;
                    if code == 0x22_2630 {
                        now.0 = level;
                    } else {
                        now.1 = level;
                    }
                    assert!(now.1 == 0 || now.0 < now.1, "{old:?} to {new:?}: {now:?}");
                }
                assert_eq!(now, new);
            }
        }
    }

    #[test]
    fn questions_have_the_layout_of_the_drivers() {
        assert_eq!(asus::question(0x5356_4544, 80), [0x44, 0x45, 0x56, 0x53, 8, 0, 0, 0, 0x57, 0, 0x12, 0, 80, 0, 0, 0]);
        let lg = lg::question(2, 80);
        assert_eq!((lg.len(), lg[0], lg[1], lg[4], lg[16]), (32, 0x0C, 1, 2, 80));
        let framework = framework::question(2, 80, 75);
        assert_eq!((framework.len(), &framework[4..12], &framework[20..23]), (268, &[3, 0x3E, 0, 0, 3, 0, 0, 0][..], &[2, 80, 75][..]));
        let dell = dell::question(true, 0x1234, 55, 4088);
        assert_eq!((dell.len(), &dell[..12]), (4088, &[1, 0, 0, 0, 0x34, 0x12, 0, 0, 55, 0, 0, 0][..]));
    }

    #[test]
    fn answers_are_read_like_the_drivers_do() {
        // conserving; charging normally; charging rapidly; nonsense
        assert_eq!(ideapad::read(1 << 5), Some((true, false)));
        assert_eq!(ideapad::read(1 << 9), Some((false, false)));
        assert_eq!(ideapad::read(1 << 9 | 1 << 2), Some((false, true)));
        assert_eq!(ideapad::read(0), None);
        let mut huawei = vec![0u8; 256];
        assert_eq!(huawei::levels(&huawei), None);
        huawei[2] = 40;
        huawei[3] = 70;
        assert_eq!(huawei::levels(&huawei), Some((40, 70)));
        assert!(msi::is_level(0xBC) && msi::is_level(0xD0) && msi::is_level(0xE4) && !msi::is_level(0x80) && !msi::is_level(80));
        assert!(asus::two_levels("ROG Zephyrus G14 GA403UV_GA403UV") && asus::two_levels("ASUS TUF Gaming A15 FA507NV") && !asus::two_levels("ASUS TUF Gaming F15 FX507ZC"));
        assert!(!asus::two_levels("Zenbook UX3405MA"));
    }

    #[test]
    fn tokens_end_at_the_mark() {
        let mut table = vec![0xDA, 29, 0, 0, 0xB2, 0, 0x0D, 0, 0, 0, 0];
        for (id, location, value) in [(0x343u16, 0x43u16, 5u16), (0x349, 0x49, 0), (0xFFFF, 0, 0)] {
            for half in [id, location, value] {
                table.extend(half.to_le_bytes());
            }
        }
        let tokens = dell::tokens(&table);
        assert_eq!(tokens.len(), 2);
        assert!(dell::tokens(&table[..5]).is_empty());
    }

    /// What this laptop says about each way of its maker. Only reads.
    #[test]
    #[ignore]
    fn this_laptop() {
        println!("{}", super::super::examine());
    }
}
