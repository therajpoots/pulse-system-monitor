//! Programs on Linux carry no signature of their own: the package manager checks whole packages.

use crate::trust::Seal;

pub const AVAILABLE: bool = false;

pub fn check(_path: &str) -> Seal {
    Seal::Unread
}
