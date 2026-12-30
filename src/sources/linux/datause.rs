//! Linux keeps no record of the data that was used, so Pulse counts itself (`crate::datause`).

use crate::datause::{Amount, Network};

pub const KNOWS_THE_PAST: bool = false;
pub const DAYS_KEPT: i64 = 59;

pub struct Source {
    pub network: Network,
}

pub fn sources() -> Result<Vec<Source>, String> {
    Err("Linux keeps no record of it.".to_owned())
}

pub fn examine() -> String {
    String::new()
}

impl Source {
    pub fn hours(&self, _from: f64, _until: f64) -> Option<Vec<Amount>> {
        None
    }

    pub fn programs(&self, _from: f64, _until: f64) -> Option<Vec<(String, Amount)>> {
        None
    }
}
