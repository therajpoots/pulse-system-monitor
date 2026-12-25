//! HP: the firmware can be told to pause charging. The laptop then runs from the charger and the
//! light next to the plug turns white. Any level is possible, since Pulse watches it.

use std::sync::atomic::{AtomicU8, Ordering};

use super::Wish;
use crate::sources::firmware::NOT_UNDERSTOOD;
use crate::sources::hpbios::{self, Bios};

const CHARGE_MODE: u32 = 0x2B;
/// What the firmware is told: the mode sits in the second byte.
const NORMAL: u8 = 0;
const PAUSED: u8 = 5;

/// Boards of which it is known, by the number HP gives them.
const KNOWN: [&str; 3] = ["8C17", "8C15", "8E3B"];

/// The state byte of the firmware: 0 and 1 charge as usual, 2 runs from the battery, 3 to 6 paused.
fn read(bios: &mut Bios) -> Result<u8, u32> {
    // newer boards want no room for data in the question, older ones do
    let told = bios.read(CHARGE_MODE, &[], 4).or_else(|_| bios.read(CHARGE_MODE, &[0; 4], 4))?;
    told.first().copied().ok_or(NOT_UNDERSTOOD)
}

pub fn state() -> Result<u8, u32> {
    read(&mut Bios::open()?)
}

/// For a program that may not ask the BIOS: its ACPI code tells whether it can pause charging.
pub fn likely(board: &str) -> bool {
    KNOWN.contains(&board.trim()) || hpbios::has(&[b"WSBC"])
}

/// Whether the firmware already does what is wanted. `last`: what this program told it before.
fn right(state: u8, last: Option<u8>, rest: bool) -> bool {
    match state {
        3..=6 => rest,
        0 | 1 => !rest,
        // on the battery the firmware does not say what it will do on the charger
        _ => last == Some(if rest { PAUSED } else { NORMAL }),
    }
}

pub fn apply(wish: Wish) -> Result<(), u32> {
    const NEVER: u8 = 0xFF;
    static LAST: AtomicU8 = AtomicU8::new(NEVER);
    let rest = super::makers::paused(wish);
    let mut bios = Bios::open()?;
    let last = Some(LAST.load(Ordering::Relaxed)).filter(|mode| *mode != NEVER);
    if right(read(&mut bios)?, last, rest) {
        return Ok(());
    }
    let mode = if rest { PAUSED } else { NORMAL };
    bios.write(CHARGE_MODE, &[0, mode, 0, 0])?;
    LAST.store(mode, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bios_is_told_only_what_it_does_not_do_yet() {
        // charging as usual, or paused already
        assert!(right(0, None, false) && right(1, Some(PAUSED), false) && right(5, None, true) && right(4, Some(NORMAL), true));
        // paused by somebody else, or charging against the wish
        assert!(!right(4, None, false) && !right(0, Some(PAUSED), true));
        // on the battery only the last order counts
        assert!(!right(2, None, false) && !right(2, Some(NORMAL), true) && right(2, Some(PAUSED), true) && right(2, Some(NORMAL), false));
    }
}
