//! The charge limit on Linux: the drivers of the laptop makers offer it as two small files at the
//! battery, the same for all of them. The firmware then holds the level by itself.

use super::{Plan, Reach, Wish};
use crate::snapshot::SmbiosInfo;
use crate::sources::firmware::NOT_SUPPORTED;
use crate::sources::keeper;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    Kernel,
}

impl Maker {
    pub const ALL: [Maker; 1] = [Maker::Kernel];

    pub fn candidates(_name: &str) -> &'static [Maker] {
        &Self::ALL
    }

    pub fn reach(self, _product: &str) -> Reach {
        Reach { lowest: 40, highest: 95, only: &[], start: keeper::offered() == Some(true), watched: false }
    }

    /// Whether this laptop has the files.
    pub fn check(self) -> Result<(), u32> {
        keeper::offered().map(|_| ()).ok_or(NOT_SUPPORTED)
    }

    /// The files are open to every program, so nobody has to be asked.
    pub fn opens(self) -> bool {
        keeper::open_to_us()
    }

    pub fn likely(self, _bios: &SmbiosInfo) -> bool {
        false
    }

    pub fn apply(self, wish: Wish) -> Result<(), u32> {
        match wish {
            Wish::Normal => keeper::release(),
            Wish::Hold { plan, .. } => keeper::start(Some(plan), 0, 0),
        }
    }

    /// The level stays in the firmware while the laptop is off.
    pub fn at_the_end(self, plan: Plan) -> Wish {
        Wish::Hold { plan, rest: false }
    }
}
