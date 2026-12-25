//! Whether a graphics card sleeps: a question would wake it up, so it is left alone then.

use super::{dxgi, read};

pub struct Cards;

impl Default for Cards {
    fn default() -> Self {
        Cards
    }
}

impl Cards {
    pub fn list() -> Cards {
        Cards
    }

    pub fn asleep(&self, vendor: u32, device: u32) -> bool {
        let card = dxgi::cards().iter().find(|card| card.vendor == vendor && card.device == device);
        card.is_some_and(|card| read(format!("{}/power/runtime_status", card.folder)).as_deref() == Some("suspended"))
    }
}
