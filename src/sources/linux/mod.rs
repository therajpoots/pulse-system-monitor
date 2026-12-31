//! The parts that speak to the system, for Linux. Every module has the name and the functions of the
//! one for Windows next to it, so that nothing else has to know which system it runs on. What Linux
//! does not offer to a program without special rights answers "not here", and its page or button is
//! left out.

pub mod bound;
pub mod cardpower;
pub mod command;
pub mod datause;
pub mod devices;
pub mod dxgi;
pub mod etw;
pub mod front;
pub mod hear;
pub mod http;
pub mod icmp;
pub mod junk;
pub mod keeper;
pub mod kernel;
pub mod lan;
pub mod limit;
pub mod net;
pub mod pdh;
pub mod picture;
pub mod plugs;
pub mod powermode;
pub mod proc;
pub mod rawfile;
pub mod screens;
pub mod sensors;
pub mod signature;
pub mod sleep;
pub mod startup;
pub mod stream;
pub mod whose;
pub mod win;

use std::path::Path;

/// A small file of the kernel, without the line end.
pub fn read(path: impl AsRef<Path>) -> Option<String> {
    let text = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&text);
    let text = text.trim_end_matches(['\n', '\0', ' ']).to_owned();
    (!text.is_empty()).then_some(text)
}

/// The number in such a file.
pub fn number(path: impl AsRef<Path>) -> Option<f64> {
    read(path)?.split_whitespace().next()?.parse().ok()
}

/// Names of what lies in a folder, sorted.
pub fn names(folder: impl AsRef<Path>) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    names.sort();
    names
}

/// What a program says on its standard output, when it is there and all goes well.
pub fn told(program: &str, arguments: &[&str]) -> Option<String> {
    let done = std::process::Command::new(program).args(arguments).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    done.status.success().then(|| String::from_utf8_lossy(&done.stdout).trim().to_owned())
}

/// Whether a program of this name can be started.
pub fn has(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|folder| folder.join(program).is_file()))
}

/// Starts a program and leaves it alone.
pub fn start(program: &str, arguments: &[&str]) -> bool {
    let started = std::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match started {
        Ok(mut child) => {
            // somebody has to hear that it ended, or it stays in the table of processes
            let _ = std::thread::Builder::new().name("wait for a program".to_owned()).spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}

/// The clock of an NVIDIA card could only be held with the rights of root, asked for at every change.
pub mod clocks {
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct State {
        pub chosen: u16,
        pub error: u32,
    }
}

/// The desktops have their own ways with fingerprints, and none of them is open to every program.
pub mod finger {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum Touch {
        #[default]
        Waiting,
        #[allow(dead_code)]
        Felt,
        Failed(u32),
    }

    pub struct Waiting;

    impl Waiting {
        pub fn start() -> Waiting {
            Waiting
        }

        pub fn touch(&self) -> Touch {
            Touch::Failed(super::firmware::NOT_SUPPORTED)
        }
    }

    pub fn finger_sensors() -> Vec<String> {
        Vec::new()
    }

    pub fn face_sensors() -> Vec<String> {
        Vec::new()
    }
}

/// The window library tells of the keys here; it does not know every one of them.
pub mod keys {
    use crate::keyboard::Event;

    pub const EXACT: bool = false;

    pub fn listen(_ctx: &egui::Context, _keys: bool, _buttons: bool) {}

    pub fn take() -> Vec<Event> {
        Vec::new()
    }

    pub fn letter(place: u16) -> Option<char> {
        crate::keyboard::plain(place)
    }

    pub fn european() -> bool {
        false
    }
}

/// The text of a terminal belongs to the terminal here.
pub mod console {
    pub fn screen_text(_pid: u32, _lines: i16) -> Option<String> {
        None
    }
}

/// The rate of the display stays as the desktop has set it.
pub mod display {
    pub const MAX: &str = "max";

    #[derive(Clone, Debug, PartialEq)]
    pub struct Display {
        pub device: String,
        pub hz: u32,
        pub rates: Vec<u32>,
    }

    pub fn displays() -> Vec<Display> {
        Vec::new()
    }

    pub fn text(displays: &[Display]) -> String {
        displays.iter().map(|d| format!("{}:{}", d.device, d.hz)).collect::<Vec<_>>().join(",")
    }

    pub fn fits(_wanted: &str, _displays: &[Display]) -> bool {
        true
    }

    pub fn set(_wanted: &str) -> Result<(), String> {
        Err("Pulse does not change the rate of the display on Linux.".to_owned())
    }
}

/// Messages of the kernel and of programs live in the journal; the page about them is not here yet.
pub mod eventlog {
    pub const AVAILABLE: bool = false;

    pub struct Want {
        pub source: &'static str,
        pub ids: &'static [u32],
        pub also: &'static str,
    }

    #[derive(Clone, Debug, Default)]
    pub struct Raw {
        pub t: f64,
        pub source: String,
        pub id: u32,
        pub record: u64,
        pub level: u8,
        pub data: Vec<(String, String)>,
        pub binary: Vec<u8>,
    }

    impl Raw {
        pub fn get(&self, name: &str) -> &str {
            self.data.iter().find(|(key, _)| key == name).map_or("", |(_, value)| value)
        }

        pub fn at(&self, i: usize) -> &str {
            self.data.get(i).map_or("", |(_, value)| value)
        }

        pub fn number(&self, name: &str) -> u64 {
            number(self.get(name))
        }
    }

    pub fn number(text: &str) -> u64 {
        match text.trim().strip_prefix("0x") {
            Some(digits) => u64::from_str_radix(digits, 16).unwrap_or(0),
            None => text.trim().parse().unwrap_or(0),
        }
    }

    pub fn read(_log: &str, _wants: &[Want], _seconds: f64, _most: usize) -> Result<Vec<Raw>, String> {
        Ok(Vec::new())
    }

    pub fn oldest(_log: &str) -> Option<f64> {
        None
    }

    pub fn words(_log: &str, _record: u64) -> Option<String> {
        None
    }

    pub fn watch(_log: &str, _wants: &[Want], _tell: impl Fn(Raw) + Send + Sync + 'static) -> bool {
        false
    }

    /// The value of `name="value"`.
    pub fn attribute<'a>(attributes: &'a str, name: &str) -> &'a str {
        let mark = format!("{name}=\"");
        attributes.split_once(&mark).and_then(|(_, rest)| rest.split_once('"')).map_or("", |(value, _)| value)
    }
}

/// The fans of a laptop are read from the sensors of the kernel; nobody but root sets them.
pub mod fans {
    use crate::snapshot::SmbiosInfo;

    pub const CHOICES: [u8; 7] = [40, 50, 60, 70, 80, 90, 100];

    fn turns() -> Vec<u16> {
        let mut turns = Vec::new();
        for sensor in super::names("/sys/class/hwmon") {
            let folder = format!("/sys/class/hwmon/{sensor}");
            for n in 1..=4 {
                if let Some(speed) = super::number(format!("{folder}/fan{n}_input")) {
                    turns.push(speed.clamp(0.0, 65_535.0) as u16);
                }
            }
        }
        turns
    }

    pub fn readable(_bios: &SmbiosInfo) -> bool {
        !turns().is_empty()
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct State {
        pub chosen: u8,
        pub level: u8,
        pub celsius: u8,
        pub error: u32,
    }

    pub struct Own;

    impl Own {
        pub fn open() -> Result<Own, u32> {
            Ok(Own)
        }

        pub fn speeds(&mut self) -> Result<[u16; 2], u32> {
            let turns = turns();
            let first = *turns.first().ok_or(super::firmware::NOT_SUPPORTED)?;
            Ok([first, turns.get(1).copied().unwrap_or(first)])
        }
    }

    pub fn examine() -> String {
        format!("fans: {:?}\n", turns())
    }
}

/// Blocking a program needs root here.
pub mod firewall {
    pub const AVAILABLE: bool = false;

    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct Blocked {
        pub path: String,
        pub by_pulse: bool,
        pub outgoing: bool,
        pub incoming: bool,
    }

    #[derive(Clone, Debug, Default)]
    pub struct Rules {
        pub blocked: Vec<Blocked>,
        pub off: bool,
    }

    impl Rules {
        pub fn of(&self, path: &str) -> Option<&Blocked> {
            self.blocked.iter().find(|rule| rule.path == path)
        }
    }

    pub fn read() -> Rules {
        Rules::default()
    }

    pub fn file_name(path: &str) -> &str {
        path.rsplit('/').next().unwrap_or(path)
    }

    pub fn refused(_path: &str) -> Option<&'static str> {
        Some("Blocking a program needs the rights of root on Linux.")
    }

    pub fn shared_by(_path: &str) -> Option<&'static str> {
        None
    }

    /// Which firewall there is, if any, is up to the distribution.
    pub fn lets_in(_path: &str, _port: u16) -> bool {
        true
    }

    pub fn open(_path: &str, _port: u16) -> Result<(), u32> {
        Err(super::firmware::NOT_SUPPORTED)
    }

    pub fn block(_path: &str) -> Result<(), u32> {
        Err(super::firmware::NOT_SUPPORTED)
    }

    pub fn allow(_path: &str) -> Result<(), u32> {
        Err(super::firmware::NOT_SUPPORTED)
    }
}

/// The numbers the rest of Pulse uses for "no" of a firmware.
pub mod firmware {
    pub const ACCESS_DENIED: u32 = 5;
    pub const NOT_SUPPORTED: u32 = 50;

    pub fn error_text(code: u32) -> String {
        match code {
            NOT_SUPPORTED => "This PC does not let programs do that.".to_owned(),
            ACCESS_DENIED => "Only root may do that, and nobody confirmed it.".to_owned(),
            code => super::win::error_text(code),
        }
    }
}

/// Nothing hides an overlay here, because there is none yet.
pub mod fullscreen {
    #[derive(Clone, Debug, Default)]
    pub struct Game {
        pub pid: u32,
        pub path: String,
        pub name: String,
        pub exclusive: bool,
        pub ticked: Vec<String>,
    }

    pub fn last() -> Option<Game> {
        None
    }

    pub fn untick(_programs: &[String]) -> Result<String, String> {
        Err("Only on Windows.".to_owned())
    }

    pub fn put_back(_before: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The overlay over games is not here yet.
pub mod osd {
    use std::sync::Arc;

    use crate::overlay::Row;
    use crate::settings::UserSettings;

    pub const AVAILABLE: bool = false;

    pub type Feed = Box<dyn Fn() -> Option<(Vec<Row>, Arc<UserSettings>)> + Send>;

    pub fn set(_on: bool, _main_window: isize, _feed: impl FnOnce() -> Feed) {}

    pub fn wake() {}

    pub fn take_drag() -> Option<(f32, f32)> {
        None
    }

    pub fn flash(_draw: impl FnOnce(f32) -> egui::ColorImage + Send + 'static) {}
}

/// Packages of a store that works by its own rules are only there on Windows.
pub mod package {
    pub fn packaged() -> bool {
        false
    }

    pub fn from_store() -> bool {
        false
    }

    pub fn store_page() -> String {
        String::new()
    }

    pub fn examine() -> String {
        String::new()
    }
}
