//! The sums of the core look different here, and handles do not run away in the same manner.

use crate::leaks::{Driver, Kind, Tag};

pub const AVAILABLE: bool = false;

pub fn kinds() -> Vec<Kind> {
    Vec::new()
}

pub fn tags() -> Vec<Tag> {
    Vec::new()
}

pub fn drivers() -> Vec<Driver> {
    Vec::new()
}
