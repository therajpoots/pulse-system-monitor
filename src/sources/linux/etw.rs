//! Linux keeps no list of the frames programs draw, so there is no frame rate here yet. The rights of
//! root are asked for by `helper`.

use std::sync::Arc;

use crate::framestats::{Minute, Recent};

/// Frames cannot be measured here.
pub const AVAILABLE: bool = false;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Dxgi,
    D3d9,
    Kernel,
}

#[derive(Clone, Debug)]
pub struct FpsSample {
    pub pid: u32,
    pub fps: f32,
    pub source: Source,
    pub minute: Arc<Minute>,
    pub last: f64,
    pub rest: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FpsStatus {
    Running,
    NeedsAdmin,
    Error(u32),
    Off,
}

pub fn recent_frames(_pid: u32, _seconds: f64, _until: Option<f64>) -> Recent {
    Recent::default()
}

/// Whether Pulse runs as root.
pub fn is_elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// A window as root is nothing a desktop likes; single changes ask for themselves.
pub fn relaunch_elevated(_args: &[String]) -> bool {
    false
}

pub fn stop_stale_session() {}

#[derive(Default)]
pub struct Frames;

impl Frames {
    pub fn tend(&mut self, _wanted: bool, _fresh: bool) {}

    pub fn running(&self) -> bool {
        false
    }

    pub fn status(&self) -> &FpsStatus {
        &FpsStatus::Off
    }

    pub fn heard(&self) -> bool {
        false
    }

    pub fn samples(&self, _own_pid: u32) -> Vec<FpsSample> {
        Vec::new()
    }
}

/// Nobody tells what a program sends to where.
#[derive(Default)]
pub struct Traffic;

impl Traffic {
    pub fn tend(&mut self, _wanted: bool) {}

    pub fn transfers(&self) -> bool {
        false
    }
}

pub fn examine(_seconds: u64) -> String {
    "frames: not measured on Linux\n".to_owned()
}
