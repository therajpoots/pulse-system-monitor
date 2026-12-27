//! Windows health: what is broken in Windows and in the programs on it, in plain words, and what puts it
//! right. It comes from Windows' own log, from its lists of programs and from a look at the libraries that
//! the programs need. It is read when the page is opened and once a day, on a thread of its own, and
//! nothing is changed without a click.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::alerts::{self, Entry, Level};
use crate::reliability::exception;
use crate::sources::eventlog::{self, Raw, Want};
use crate::diagnostics;
use crate::engine::{self, Services};
use crate::sources::helper::Job;
use crate::sources::mend::{self, Outcome, Progress, Tool};
use crate::sources::proc::file_version_text;
use crate::sources::wincheck::{self, Dead, Finder, List, Safety};
use crate::sources::win;
use crate::when;

const DAY_S: f64 = 86_400.0;
/// So far back Windows' log is read.
pub const DAYS: f64 = 30.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Area {
    Programs,
    Libraries,
    Registry,
    Safety,
}

impl Area {
    pub const ALL: [Area; 4] = [Area::Programs, Area::Libraries, Area::Registry, Area::Safety];

    pub fn label(self) -> &'static str {
        match self {
            Area::Programs => "Program errors",
            Area::Libraries => "DLLs and system files",
            Area::Registry => "Registry",
            Area::Safety => "Safety",
        }
    }

    /// In a word or two, for a button.
    pub fn short(self) -> &'static str {
        match self {
            Area::Programs => "Programs",
            Area::Libraries => "DLLs",
            Area::Registry => "Registry",
            Area::Safety => "Safety",
        }
    }
}

/// What a button does.
#[derive(Clone, Debug, PartialEq)]
pub enum Way {
    /// A page of Windows' settings, one of its programs, or a page of the web.
    Open(String),
    /// A file in its folder.
    Show(String),
    /// A package of Microsoft.
    Fetch(&'static str),
    /// A newer version of an installed program, by its name in "Installed apps".
    Update(String),
    /// Dead entries leave the registry, a copy stays.
    TakeOut(Vec<Dead>),
    /// One of the repairs.
    Mend(Tool),
    /// A search in the web.
    Search(String),
    /// The page of Pulse that finds what keeps the memory.
    Leaks,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub words: String,
    pub way: Way,
}

fn step(words: &str, way: Way) -> Step {
    Step { words: words.to_owned(), way }
}

fn open(words: &str, place: &str) -> Step {
    step(words, Way::Open(place.to_owned()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub area: Area,
    pub level: Level,
    pub title: String,
    /// What it means.
    pub what: String,
    /// What helps.
    pub advice: String,
    pub facts: Vec<(&'static str, String)>,
    pub steps: Vec<Step>,
    /// When it happened last.
    pub t: Option<f64>,
}

impl Finding {
    fn new(area: Area, level: Level, title: impl Into<String>, what: impl Into<String>, advice: impl Into<String>) -> Finding {
        Finding { area, level, title: title.into(), what: what.into(), advice: advice.into(), facts: Vec::new(), steps: Vec::new(), t: None }
    }

    fn fact(mut self, name: &'static str, value: impl Into<String>) -> Finding {
        let value = value.into();
        if !value.is_empty() {
            self.facts.push((name, value));
        }
        self
    }

    fn with(mut self, steps: impl IntoIterator<Item = Step>) -> Finding {
        self.steps.extend(steps);
        self
    }

    /// Something to look at, not only good news or a remark.
    pub fn is_trouble(&self) -> bool {
        matches!(self.level, Level::Warn | Level::Bad)
    }
}

fn weight(level: Level) -> u8 {
    match level {
        Level::Bad => 3,
        Level::Warn => 2,
        Level::Info => 1,
        Level::Good => 0,
    }
}

/// What Windows wrote down on a day, for the graph.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Crash,
    Hang,
    Memory,
    Service,
    Update,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Crash, Kind::Hang, Kind::Memory, Kind::Service, Kind::Update];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Crash => "crashed",
            Kind::Hang => "stopped answering",
            Kind::Memory => "memory full",
            Kind::Service => "service failed",
            Kind::Update => "update failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub t: f64,
    pub kind: Kind,
    /// The program, the service or the update.
    pub who: String,
}

/// Everything the graph shows, the newest first.
fn events(application: &[Raw], system: &[Raw]) -> Vec<Event> {
    let read = |raw: &Raw| {
        let (kind, who) = match (raw.source.as_str(), raw.id) {
            ("Application Error", 1000) => (Kind::Crash, without_exe(value(raw, "AppName", 0))),
            ("Application Hang", 1002) => (Kind::Hang, without_exe(value(raw, "AppName", 0))),
            // 7009 only says once more that 7000 took too long
            ("Service Control Manager", 7000 | 7023 | 7024 | 7031 | 7034) => (Kind::Service, value(raw, "param1", 0)),
            (_, 2004) => (Kind::Memory, ""),
            (source, 20) if source.ends_with("WindowsUpdateClient") && of_windows(raw) => (Kind::Update, raw.get("updateTitle")),
            _ => return None,
        };
        Some(Event { t: raw.t, kind, who: who.to_owned() })
    };
    let mut all: Vec<Event> = application.iter().chain(system).filter_map(read).collect();
    all.sort_by(|a, b| b.t.total_cmp(&a.t));
    all
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub read_at: f64,
    /// The worst first.
    pub findings: Vec<Finding>,
    /// What went wrong in the last 30 days, the newest first.
    pub events: Vec<Event>,
    /// Programs whose libraries were looked for.
    pub programs: usize,
    /// Why the log could not be read.
    pub error: Option<String>,
    /// Whether Windows makes restore points.
    pub restore: Option<bool>,
}

impl Report {
    pub fn trouble(&self, area: Option<Area>) -> usize {
        self.findings.iter().filter(|finding| finding.is_trouble() && area.is_none_or(|area| area == finding.area)).count()
    }

    pub fn worst(&self, area: Option<Area>) -> Level {
        self.findings.iter().filter(|finding| area.is_none_or(|area| area == finding.area)).map(|finding| finding.level).max_by_key(|level| weight(*level)).unwrap_or(Level::Good)
    }

    /// The entries of programs of which nothing is left, to take them out together.
    pub fn dead(&self) -> Vec<Dead> {
        let entries = |step: &Step| if let Way::TakeOut(entries) = &step.way { entries.clone() } else { Vec::new() };
        self.findings.iter().flat_map(|finding| &finding.steps).flat_map(entries).filter(|entry| entry.certain).collect()
    }
}

#[derive(Default)]
pub struct State {
    pub report: Option<Arc<Report>>,
    pub reading: bool,
}

pub fn hub() -> &'static Mutex<State> {
    static HUB: OnceLock<Mutex<State>> = OnceLock::new();
    HUB.get_or_init(Default::default)
}

pub fn report() -> Option<Arc<Report>> {
    hub().lock().ok()?.report.clone()
}

pub fn reading() -> bool {
    hub().lock().is_ok_and(|state| state.reading)
}

/// Looks at everything anew, beside the window. `after` is called with what was found.
pub fn look(ctx: &egui::Context, utc_offset: i64, after: impl FnOnce(&Report) + Send + 'static) {
    {
        let Ok(mut state) = hub().lock() else { return };
        if std::mem::replace(&mut state.reading, true) {
            return;
        }
    }
    let ctx = ctx.clone();
    let work = move || {
        let found = Arc::new(check(when::now(), utc_offset));
        after(&found);
        if let Ok(mut state) = hub().lock() {
            state.report = Some(found);
            state.reading = false;
        }
        ctx.request_repaint();
    };
    if std::thread::Builder::new().name("Windows health".to_owned()).spawn(work).is_err() {
        if let Ok(mut state) = hub().lock() {
            state.reading = false;
        }
    }
}

/// Called while the page is open: reads for the first time, and again when the last look is old.
pub fn keep_fresh(ctx: &egui::Context, utc_offset: i64) {
    const OLD_S: f64 = 1800.0;
    let due = hub().lock().is_ok_and(|state| !state.reading && state.report.as_ref().is_none_or(|report| when::now() - report.read_at > OLD_S));
    if due {
        look(ctx, utc_offset, |_| {});
    }
}

// ---- the look ------------------------------------------------------------------------------

const fn want(source: &'static str, ids: &'static [u32]) -> Want {
    Want { source, ids, also: "" }
}

fn check(now: f64, utc_offset: i64) -> Report {
    #[cfg(feature = "samples")]
    if samples::active() {
        return samples::report(now);
    }
    const MOST: usize = 3000;
    let of_programs = [want("Application Error", &[1000]), want("Application Hang", &[1002]), want(".NET Runtime", &[1026]), want("SideBySide", &[33, 35, 59, 63]), want("Microsoft-Windows-User Profiles Service", &[1508, 1511, 1515])];
    let of_windows = [
        want("Application Popup", &[26]),
        want("Service Control Manager", &[7000, 7009, 7023, 7024, 7031, 7034]),
        want("Microsoft-Windows-Resource-Exhaustion-Detector", &[2004]),
        want("Microsoft-Windows-Kernel-General", &[5]),
        want("Microsoft-Windows-WindowsUpdateClient", &[19, 20]),
    ];
    let application = eventlog::read("Application", &of_programs, DAYS * DAY_S, MOST);
    let system = eventlog::read("System", &of_windows, DAYS * DAY_S, MOST);
    let error = application.as_ref().err().or(system.as_ref().err()).cloned();
    let (application, system) = (application.unwrap_or_default(), system.unwrap_or_default());

    let mut findings = program_errors(&application, &system, &wincheck::installed(), now);
    findings.extend(services(&system, now));
    let mut finder = Finder::new();
    let programs = wincheck::programs();
    let mut missing = said_missing(&application, &system);
    for (program, more) in &programs {
        for library in finder.missing(program, more.as_deref()) {
            let name = program.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
            missing.push(Missing { program: name, path: program.display().to_string(), library, t: None });
        }
    }
    findings.extend(libraries(missing, &mut finder));
    let failing = failing(&system);
    findings.extend(system_files(&failing, now, utc_offset));
    findings.extend(registry(wincheck::dead_entries(), &application, &system));
    let safe = wincheck::safety();
    findings.extend(safety(&safe, &failing, now, utc_offset));
    in_order(&mut findings);
    Report { read_at: now, findings, events: events(&application, &system), programs: programs.len(), error, restore: safe.restore }
}

/// The worst first, and of the same kind the newest.
fn in_order(findings: &mut [Finding]) {
    findings.sort_by(|a, b| weight(b.level).cmp(&weight(a.level)).then(b.t.unwrap_or(0.0).total_cmp(&a.t.unwrap_or(0.0))));
}

// ---- programs ------------------------------------------------------------------------------

/// One crash of a program as Windows wrote it down.
struct Crash {
    t: f64,
    /// The file of the program: two programs may have the same name.
    path: String,
    module: String,
    module_path: String,
    code: u64,
}

struct Sick {
    file: String,
    crashes: Vec<Crash>,
    hangs: Vec<f64>,
    /// What .NET said about the error.
    words: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Cause {
    Memory,
    MissingLibrary,
    WrongKind,
    OtherVersion,
    LibraryGaveUp,
    Unreadable,
    Graphics(String),
    /// Something another program puts into it: the module and who it belongs to.
    Guest(String, &'static str),
    DotNet,
    /// One of its own files, or its own code.
    Itself(u64),
    /// A library of Windows that everybody uses.
    Windows(String, u64),
    Other(String, u64),
}

/// Libraries that other programs put into games and windows.
const GUESTS: [(&str, &str); 14] = [
    ("discordhook", "the overlay of Discord"),
    ("gameoverlayrenderer", "the overlay of Steam"),
    ("rtsshooks", "RivaTuner"),
    ("nahimic", "the sound program Nahimic"),
    ("a-volute", "the sound program Nahimic"),
    ("igo", "the overlay of the EA app"),
    ("eosovh", "the overlay of Epic Games"),
    ("owclient", "Overwolf"),
    ("owutils", "Overwolf"),
    ("graphics-hook", "OBS Studio"),
    ("nvspcap", "the overlay of NVIDIA"),
    ("bdcam", "Bandicam"),
    ("fraps", "Fraps"),
    ("mactype", "MacType"),
];

const GRAPHICS: [&str; 22] = [
    "nvoglv", "nvwgf2", "nvd3d", "nvcuda", "nvrtx", "nvapi", "atidxx", "amdxx", "atig", "amdvlk", "amdxc", "igd10", "igd11", "igd12", "igxel", "igvk", "d3d9.", "d3d11", "d3d12", "dxgi.", "opengl32", "vulkan-1",
];

fn cause(crash: &Crash, app: &str, memory: &[f64]) -> Cause {
    let module = crash.module.to_ascii_lowercase();
    let folder = crash.path.rsplit_once('\\').map_or("", |(folder, _)| folder);
    match crash.code {
        0xC000_0135 => return Cause::MissingLibrary,
        0xC000_007B => return Cause::WrongKind,
        0xC000_0139 => return Cause::OtherVersion,
        0xC000_0142 => return Cause::LibraryGaveUp,
        0xC000_0006 | 0xC000_0221 => return Cause::Unreadable,
        0xC000_0017 => return Cause::Memory,
        _ => {}
    }
    // most programs do not say that they got no memory, they just fall over
    if memory.iter().any(|t| (crash.t - t).abs() < 900.0) {
        return Cause::Memory;
    }
    if let Some((_, who)) = GUESTS.iter().find(|(start, _)| module.starts_with(start)) {
        return Cause::Guest(crash.module.clone(), who);
    }
    if GRAPHICS.iter().any(|start| module.starts_with(start)) {
        return Cause::Graphics(crash.module.clone());
    }
    if crash.code == 0xE043_4352 {
        return Cause::DotNet;
    }
    let place = crash.module_path.to_ascii_lowercase();
    if module.is_empty() || module == app.to_ascii_lowercase() || (!folder.is_empty() && place.starts_with(&folder.to_ascii_lowercase())) {
        return Cause::Itself(crash.code);
    }
    if place.starts_with(&wincheck::windows_folder().to_ascii_lowercase()) || place.is_empty() {
        return Cause::Windows(crash.module.clone(), crash.code);
    }
    Cause::Other(crash.module.clone(), crash.code)
}

fn value<'a>(raw: &'a Raw, name: &str, place: usize) -> &'a str {
    // older versions of Windows give the values without names, in the same order
    if raw.get(name).is_empty() { raw.at(place) } else { raw.get(name) }
}

fn memory_times(system: &[Raw]) -> Vec<f64> {
    system.iter().filter(|raw| raw.id == 2004).map(|raw| raw.t).collect()
}

fn sick(application: &[Raw]) -> Vec<Sick> {
    let mut all: Vec<Sick> = Vec::new();
    fn of<'a>(all: &'a mut Vec<Sick>, file: &str) -> &'a mut Sick {
        let at = all.iter().position(|sick| sick.file.eq_ignore_ascii_case(file)).unwrap_or_else(|| {
            all.push(Sick { file: file.to_owned(), crashes: Vec::new(), hangs: Vec::new(), words: String::new() });
            all.len() - 1
        });
        &mut all[at]
    }
    for raw in application {
        match (raw.source.as_str(), raw.id) {
            ("Application Error", 1000) => {
                let code = u64::from_str_radix(value(raw, "ExceptionCode", 6).trim_start_matches("0x"), 16).unwrap_or(0);
                let text = |name: &str, place: usize| value(raw, name, place).to_owned();
                let crash = Crash { t: raw.t, path: text("AppPath", 10), module: text("ModuleName", 3), module_path: text("ModulePath", 11), code };
                of(&mut all, value(raw, "AppName", 0)).crashes.push(crash);
            }
            ("Application Hang", 1002) => {
                let name = value(raw, "AppName", 0).to_owned();
                of(&mut all, &name).hangs.push(raw.t);
            }
            (".NET Runtime", 1026) => {
                let text = raw.at(0);
                let after = |mark: &str| text.split(mark).nth(1).and_then(|rest| rest.lines().next()).map(str::trim).unwrap_or_default().to_owned();
                let (app, error) = (after("Application:"), after("Exception Info:"));
                if !app.is_empty() && !error.is_empty() {
                    of(&mut all, &app).words = error;
                }
            }
            _ => {}
        }
    }
    all.retain(|sick| !sick.file.is_empty() && !(sick.crashes.is_empty() && sick.hangs.is_empty()));
    all
}

fn without_exe(name: &str) -> &str {
    name.get(..name.len().saturating_sub(4)).filter(|_| name.to_ascii_lowercase().ends_with(".exe")).unwrap_or(name)
}

fn times(n: usize) -> String {
    match n {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        n => format!("{n} times"),
    }
}

const REPAIR_APPS: &str = "ms-settings:appsfeatures";
const PAGE_FILE: &str = "SystemPropertiesPerformance.exe";

fn program_errors(application: &[Raw], system: &[Raw], installed: &[(String, String)], now: f64) -> Vec<Finding> {
    let memory = memory_times(system);
    let mut found: Vec<Finding> = sick(application).iter().map(|sick| one_program(sick, &memory, installed, now)).collect();
    if let Some(last) = memory.iter().copied().reduce(f64::max) {
        let often = memory.len();
        let mut finding = Finding::new(
            Area::Programs,
            if often > 2 || now - last < 3.0 * DAY_S { Level::Warn } else { Level::Info },
            format!("Windows ran out of memory {}", times(often)),
            "Everything Windows can hand out, the memory and the page file together, was taken. Programs crash at such a moment although nothing is wrong with them.",
            "Close large programs you do not need, and give Windows room for a larger page file. If the memory fills up again and again, the leak finder shows what keeps it.",
        )
        .with([step("Find what keeps it", Way::Leaks), open("Page file", PAGE_FILE)]);
        finding.t = Some(last);
        found.push(finding);
    }
    found
}

fn one_program(sick: &Sick, memory: &[f64], installed: &[(String, String)], now: f64) -> Finding {
    let name = without_exe(&sick.file);
    let last = sick.crashes.iter().map(|crash| crash.t).chain(sick.hangs.iter().copied()).fold(0.0, f64::max);
    let title = match (sick.crashes.len(), sick.hangs.len()) {
        (0, hangs) => format!("{name} stopped answering {}", times(hangs)),
        (crashes, 0) => format!("{name} crashed {}", times(crashes)),
        (crashes, hangs) => format!("{name} crashed {} and stopped answering {}", times(crashes), times(hangs)),
    };
    // the newest first, so that of two causes that come equally often the newer one is told
    let mut crashes: Vec<(&Crash, Cause)> = sick.crashes.iter().map(|crash| (crash, cause(crash, &sick.file, memory))).collect();
    crashes.sort_by(|a, b| b.0.t.total_cmp(&a.0.t));
    let mut most: Option<(&Crash, &Cause, usize)> = None;
    for (crash, cause) in &crashes {
        let count = crashes.iter().filter(|(_, other)| other == cause).count();
        if most.is_none_or(|(.., best)| count > best) {
            most = Some((crash, cause, count));
        }
    }
    let of_code = |code: u64| match exception(code) {
        "" => String::new(),
        words => format!(": {words}"),
    };
    let mut steps = Vec::new();
    let path = most.map_or("", |(crash, ..)| crash.path.as_str());
    if let Some(app) = wincheck::owner(installed, path).filter(|app| crate::sources::mend::can_update(app)) {
        steps.push(step("Look for an update", Way::Update(app.to_owned())));
    }
    let (what, advice) = match most.map(|(_, cause, _)| cause) {
        None => ("Its window did not react any more and was closed.".to_owned(), "Now and then is normal. Often: update it, and see whether the drive or the memory is at its limit when it happens.".to_owned()),
        Some(Cause::Memory) => {
            steps.extend([step("Find what keeps the memory", Way::Leaks), open("Page file", PAGE_FILE)]);
            ("Windows had no memory left to give at that moment, and the program could not go on. The program is not to blame.".to_owned(), "Close large programs before heavy work, or allow Windows a larger page file.".to_owned())
        }
        Some(Cause::MissingLibrary) => ("A DLL it needs is not on this PC.".to_owned(), "Which one stands under \"DLLs and system files\". If not, install the program again: it should bring everything it needs.".to_owned()),
        Some(Cause::WrongKind) => {
            steps.push(step("Get Visual C++ (64 bit)", Way::Fetch("Microsoft.VCRedist.2015+.x64")));
            steps.push(step("Get Visual C++ (32 bit)", Way::Fetch("Microsoft.VCRedist.2015+.x86")));
            ("A DLL of the wrong kind lay in its way: 32 bit instead of 64 bit or the other way round, or a damaged one.".to_owned(), "Install both Visual C++ packages of Microsoft anew, then the program.".to_owned())
        }
        Some(Cause::OtherVersion) => ("A DLL it found is older or newer than the one it was made for.".to_owned(), "Install the program again, and Windows' updates if some are waiting.".to_owned()),
        Some(Cause::LibraryGaveUp) => ("A DLL it needs gave up while it was loaded. Overlays and virus scanners often have a hand in it.".to_owned(), "Switch overlays off for a try, then install the program again.".to_owned()),
        Some(Cause::Unreadable) => {
            steps.push(step("Check the file system", Way::Mend(Tool::Drive)));
            ("Its file could not be read from the drive any more.".to_owned(), "Look at the health of the drive on the Storage page and check the file system. Then install the program again.".to_owned())
        }
        Some(Cause::Graphics(module)) => (format!("It crashed inside the graphics driver ({module})."), "Install a fresh driver from the maker of the card and undo overclocks. If only this program is affected, another driver version often helps.".to_owned()),
        Some(Cause::Guest(module, who)) => (format!("It crashed inside {module}, which belongs to {who} and not to the program."), format!("Switch {who} off for this program, or update it.")),
        Some(Cause::DotNet) => (if sick.words.is_empty() { "An error inside the program that nobody caught.".to_owned() } else { format!("An error inside the program that nobody caught: {}.", sick.words.trim_end_matches('.')) }, "Update the program. If it goes on, send its maker the words above.".to_owned()),
        Some(Cause::Itself(code)) => (format!("The error is in the program itself{}.", of_code(*code)), "Update it. If it goes on, repair or reinstall it.".to_owned()),
        Some(Cause::Windows(module, code)) => (format!("It crashed inside {module}, a library of Windows that every program uses{}. The cause is mostly in the program or in one of its add-ons.", of_code(*code)), "Update the program and switch its add-ons off for a try. If many different programs crash like this, check Windows' own files and test the memory.".to_owned()),
        Some(Cause::Other(module, code)) => (format!("It crashed inside {module}{}.", of_code(*code)), "Find out what this file belongs to and update that. Then reinstall the program if it goes on.".to_owned()),
    };
    if Path::new(path).is_file() {
        steps.push(step("Show its file", Way::Show(path.to_owned())));
    }
    steps.push(open("Repair or remove it", REPAIR_APPS));
    // the crash that is explained, not one of the others
    let told = most.map(|(crash, ..)| crash);
    if let Some(crash) = told {
        let module = if crash.module.eq_ignore_ascii_case(&sick.file) { "" } else { &crash.module };
        steps.push(step("Search the web", Way::Search([&sick.file, module, &format!("0x{:08x}", crash.code)].iter().filter(|word| !word.is_empty()).map(|word| word.to_string()).collect::<Vec<_>>().join(" "))));
    }
    let count = sick.crashes.len() + sick.hangs.len();
    let level = if (count >= 3 && now - last < 14.0 * DAY_S) || (!sick.crashes.is_empty() && now - last < 2.0 * DAY_S) { Level::Warn } else { Level::Info };
    let mut finding = Finding::new(Area::Programs, level, title, what, advice).with(steps).fact("Program", path);
    if let Some(crash) = told {
        finding = finding.fact("Error", format!("0x{:08X}", crash.code)).fact("Happened in", if crash.module_path.is_empty() { crash.module.clone() } else { crash.module_path.clone() });
    }
    finding.t = Some(last);
    finding
}

/// Background services that do not start or end by themselves.
fn services(system: &[Raw], now: f64) -> Vec<Finding> {
    struct Service {
        name: String,
        starts: usize,
        ends: usize,
        code: u32,
        last: f64,
    }
    let mut all: Vec<Service> = Vec::new();
    for raw in system.iter().filter(|raw| raw.source == "Service Control Manager") {
        // the message about the time that ran out names the time first
        let name = if raw.id == 7009 { value(raw, "param2", 1) } else { value(raw, "param1", 0) };
        if name.is_empty() {
            continue;
        }
        let at = all.iter().position(|service| service.name == name).unwrap_or_else(|| {
            all.push(Service { name: name.to_owned(), starts: 0, ends: 0, code: 0, last: 0.0 });
            all.len() - 1
        });
        let service = &mut all[at];
        if matches!(raw.id, 7000 | 7009) {
            service.starts += 1;
        } else {
            service.ends += 1;
        }
        let code = if matches!(raw.id, 7000 | 7023 | 7024) { value(raw, "param2", 1).trim_start_matches('%').parse().unwrap_or(0) } else { 0 };
        if service.code == 0 {
            service.code = code;
        }
        service.last = service.last.max(raw.t);
    }
    let finding = |service: &Service| {
        let count = service.starts + service.ends;
        // once, some time ago: nobody has to know
        if count < 2 && now - service.last > 3.0 * DAY_S {
            return None;
        }
        let title = if service.starts >= service.ends { format!("Service does not start: {}", service.name) } else { format!("Service ended by itself: {}", service.name) };
        let why = if service.code > 0 { format!(" Windows says: {}", win::error_text(service.code)) } else { String::new() };
        let mut finding = Finding::new(
            Area::Programs,
            if count >= 10 { Level::Warn } else { Level::Info },
            title,
            format!("Windows wrote this down {} in the last 30 days. A service is a program that works in the background.{why}", times(count)),
            "If everything works, leave it. If something is missing, install the program it belongs to again, or look at the service in Windows' list.",
        )
        .with([open("Services of Windows", "services.msc"), step("Search the web", Way::Search(format!("Windows service {} {}", service.name, if service.code > 0 { format!("error {}", service.code) } else { "terminated unexpectedly".to_owned() })))]);
        finding.t = Some(service.last);
        Some(finding)
    };
    all.iter().filter_map(finding).collect()
}

// ---- libraries -----------------------------------------------------------------------------

/// A library that a program did not find.
#[derive(Clone, Debug, PartialEq)]
struct Missing {
    program: String,
    path: String,
    library: String,
    /// When Windows said so; None when Pulse found it by looking.
    t: Option<f64>,
}

/// The first name of a library in a sentence of Windows, whatever its language.
fn library_in(text: &str) -> Option<String> {
    let word = text.split(|c: char| c.is_whitespace() || "\"'\u{201c}\u{201d}\u{201e}\u{ab}\u{bb}(),;:".contains(c)).map(|word| word.trim_end_matches('.')).find(|word| word.len() > 4 && word.to_ascii_lowercase().ends_with(".dll"))?;
    Some(word.rsplit(['\\', '/']).next().unwrap_or(word).to_owned())
}

/// What Windows has said about missing libraries, in its windows and in its log.
fn said_missing(application: &[Raw], system: &[Raw]) -> Vec<Missing> {
    let mut found = Vec::new();
    for raw in system.iter().filter(|raw| raw.source == "Application Popup") {
        let (caption, text) = (raw.at(0), raw.at(1));
        let Some(program) = caption.split(" - ").next().filter(|program| program.to_ascii_lowercase().ends_with(".exe")) else { continue };
        if let Some(library) = library_in(text) {
            found.push(Missing { program: without_exe(program).to_owned(), path: String::new(), library, t: Some(raw.t) });
        }
    }
    for raw in application.iter().filter(|raw| raw.source == "SideBySide") {
        // "Microsoft.VC90.CRT,processorArchitecture=..." and the way of the program, in changing order
        let parts: Vec<&str> = raw.data.iter().map(|(_, text)| text.as_str()).collect();
        let package = parts.iter().find_map(|part| part.split_once("Microsoft.VC").map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect::<String>())).filter(|digits| !digits.is_empty());
        let program = parts.iter().find(|part| part.contains('\\'));
        if let (Some(package), Some(program)) = (package, program) {
            let file = program.rsplit('\\').next().unwrap_or(program);
            found.push(Missing { program: without_exe(file.trim_end_matches(".manifest")).to_owned(), path: program.to_string(), library: format!("msvcr{package}.dll"), t: Some(raw.t) });
        }
    }
    for raw in application.iter().filter(|raw| raw.source == ".NET Runtime" && raw.at(0).contains("DllNotFoundException")) {
        let text = raw.at(0);
        let program = text.split("Application:").nth(1).and_then(|rest| rest.lines().next()).map(str::trim).unwrap_or_default();
        if let Some(library) = text.split("DllNotFoundException").nth(1).and_then(library_in) {
            found.push(Missing { program: without_exe(program).to_owned(), path: String::new(), library, t: Some(raw.t) });
        }
    }
    found
}

/// A package of Microsoft that brings libraries for other programs.
struct Package {
    name: &'static str,
    /// Its libraries begin with these.
    starts: &'static [&'static str],
    /// The one that shows whether it is there.
    sign: &'static str,
    fetch: Option<[&'static str; 2]>,
    page: &'static str,
}

pub const VC_PAGE: &str = "https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist";
const PACKAGES: [Package; 7] = [
    Package {
        name: "Visual C++ 2015 to 2022",
        starts: &["vcruntime140", "msvcp140", "concrt140", "vccorlib140", "mfc140", "vcomp140", "vcamp140", "ucrtbase"],
        sign: "vcruntime140.dll",
        fetch: Some(["Microsoft.VCRedist.2015+.x64", "Microsoft.VCRedist.2015+.x86"]),
        page: VC_PAGE,
    },
    Package { name: "Visual C++ 2013", starts: &["msvcr120", "msvcp120", "mfc120", "vcomp120", "vccorlib120"], sign: "msvcr120.dll", fetch: Some(["Microsoft.VCRedist.2013.x64", "Microsoft.VCRedist.2013.x86"]), page: VC_PAGE },
    Package { name: "Visual C++ 2012", starts: &["msvcr110", "msvcp110", "mfc110", "vcomp110", "vccorlib110"], sign: "msvcr110.dll", fetch: Some(["Microsoft.VCRedist.2012.x64", "Microsoft.VCRedist.2012.x86"]), page: VC_PAGE },
    Package { name: "Visual C++ 2010", starts: &["msvcr100", "msvcp100", "mfc100", "vcomp100", "atl100"], sign: "msvcr100.dll", fetch: Some(["Microsoft.VCRedist.2010.x64", "Microsoft.VCRedist.2010.x86"]), page: VC_PAGE },
    Package { name: "Visual C++ 2008", starts: &["msvcr90", "msvcp90", "mfc90", "atl90", "vcomp90"], sign: "", fetch: Some(["Microsoft.VCRedist.2008.x64", "Microsoft.VCRedist.2008.x86"]), page: VC_PAGE },
    Package { name: "Visual C++ 2005", starts: &["msvcr80", "msvcp80", "mfc80", "atl80"], sign: "", fetch: Some(["Microsoft.VCRedist.2005.x64", "Microsoft.VCRedist.2005.x86"]), page: VC_PAGE },
    Package {
        name: "DirectX of June 2010",
        starts: &["d3dx9_", "d3dx10_", "d3dx11_", "d3dcompiler_3", "d3dcompiler_40", "d3dcompiler_41", "d3dcompiler_42", "d3dcompiler_43", "xinput1_1", "xinput1_2", "xinput1_3", "xaudio2_0", "xaudio2_1", "xaudio2_2", "xaudio2_3", "xaudio2_4", "xaudio2_5", "xaudio2_6", "xaudio2_7", "x3daudio1_", "xactengine", "xapofx1_"],
        sign: "d3dx9_43.dll",
        fetch: None,
        page: "https://www.microsoft.com/download/details.aspx?id=35",
    },
];

/// Who brings a library: the sentence and the buttons.
fn who_brings(library: &str) -> (String, Vec<Step>) {
    let lower = library.to_ascii_lowercase();
    if let Some(package) = PACKAGES.iter().find(|package| package.starts.iter().any(|start| lower.starts_with(start))) {
        let mut steps = Vec::new();
        if let Some([wide, narrow]) = package.fetch {
            steps.push(step("Install it (64 bit)", Way::Fetch(wide)));
            steps.push(step("Install it (32 bit)", Way::Fetch(narrow)));
        }
        steps.push(open("Microsoft's page", package.page));
        let both = if package.fetch.is_some() { " Install both, for 64 and 32 bit: older programs need the second one." } else { "" };
        return (format!("The package \"{}\" of Microsoft brings it.{both}", package.name), steps);
    }
    let starts = |list: &[&str]| list.iter().any(|start| lower.starts_with(start));
    if starts(&["nvcuda", "nvml", "nvapi", "vulkan-1", "opencl", "nvoptix", "amdhip", "amdxc", "ze_loader"]) {
        return ("It comes with the driver of the graphics card. Install a fresh one from the maker of the card.".to_owned(), Vec::new());
    }
    if starts(&["mfplat", "mfreadwrite", "mf.", "wmvcore", "mfcore"]) {
        return ("It belongs to the media parts of Windows, which editions with an N in their name come without. The \"Media Feature Pack\" under the optional features brings it.".to_owned(), vec![open("Optional features", "ms-settings:optionalfeatures")]);
    }
    if starts(&["openal32"]) {
        return ("It belongs to OpenAL, a sound library that many older games use.".to_owned(), vec![open("Page of OpenAL", "https://www.openal.org/downloads/")]);
    }
    if starts(&["steam_api", "eossdk", "galaxy"]) {
        return ("It belongs to the game itself. A virus scanner may have taken it away. Let the shop check the files of the game: in Steam under Properties, Installed files.".to_owned(), Vec::new());
    }
    if starts(&["python3", "python2"]) {
        return ("It comes with Python. The version this program was made for is not installed, or its folder is not in the search path.".to_owned(), Vec::new());
    }
    ("It belongs to the program itself. Install the program again; never take single DLLs from pages that offer them.".to_owned(), vec![open("Repair or remove programs", REPAIR_APPS)])
}

fn libraries(mut missing: Vec<Missing>, finder: &mut Finder) -> Vec<Finding> {
    // the same one said several times is one finding, and one that has come since is none
    missing.sort_by(|a, b| b.t.unwrap_or(0.0).total_cmp(&a.t.unwrap_or(0.0)));
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut found = Vec::new();
    for one in missing {
        let key = (one.program.to_lowercase(), one.library.to_lowercase());
        let in_store = ["80", "90"].iter().any(|year| key.1.contains(year));
        if seen.contains(&key) || (one.t.is_some() && !in_store && finder.in_windows(&one.library, true)) {
            continue;
        }
        seen.push(key);
        let (who, mut steps) = who_brings(&one.library);
        if Path::new(&one.path).is_file() {
            steps.push(step("Show the program", Way::Show(one.path.clone())));
        }
        steps.push(step("Search the web", Way::Search(format!("{} {} missing", one.program, one.library))));
        let what = if one.t.is_some() { "Windows could not start it because this file is not there." } else { "It names this file as one it cannot do without, and Pulse finds it neither beside the program nor in Windows. It will most likely not start." };
        let mut finding = Finding::new(Area::Libraries, if one.t.is_some() { Level::Bad } else { Level::Warn }, format!("{} needs {}", one.program, one.library), what, who).with(steps).fact("Program", one.path.clone()).fact("Missing", one.library.clone());
        finding.t = one.t;
        found.push(finding);
    }
    for package in PACKAGES.iter().filter(|package| !package.sign.is_empty()) {
        let there = [finder.in_windows(package.sign, true), finder.in_windows(package.sign, false)];
        let version = file_version_text(&format!(r"{}\System32\{}", wincheck::windows_folder(), package.sign), "ProductVersion").unwrap_or_default();
        let (level, title, what) = match there {
            [true, true] => (Level::Good, format!("{} is there", package.name), "Programs that need it find it, those of 64 bit and those of 32 bit."),
            [true, false] => (Level::Info, format!("{} is there for 64 bit only", package.name), "Older programs of 32 bit that need it will say that a DLL is missing."),
            [false, true] => (Level::Info, format!("{} is there for 32 bit only", package.name), "Programs of 64 bit that need it will say that a DLL is missing."),
            [false, false] => (Level::Info, format!("{} is not installed", package.name), "That is no fault. You only need it when a program or a game says that one of its DLLs is missing."),
        };
        let mut steps = Vec::new();
        if let Some([wide, narrow]) = package.fetch {
            steps.extend((!there[0]).then(|| step("Install it (64 bit)", Way::Fetch(wide))));
            steps.extend((!there[1]).then(|| step("Install it (32 bit)", Way::Fetch(narrow))));
        }
        steps.push(open("Microsoft's page", package.page));
        found.push(Finding::new(Area::Libraries, level, title, what, "").with(steps).fact("Version", version).fact("Shown by", package.sign));
    }
    found
}

// ---- Windows' own files --------------------------------------------------------------------

/// One run of a repair, as it is remembered.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub t: f64,
    pub tool: Tool,
    pub outcome: Outcome,
}

fn runs_file() -> PathBuf {
    crate::settings::data_dir().join("repairs.txt")
}

/// The runs so far, the newest last.
pub fn runs() -> Vec<Run> {
    #[cfg(feature = "samples")]
    if samples::active() {
        return samples::runs(when::now());
    }
    read_runs(&std::fs::read_to_string(runs_file()).unwrap_or_default())
}

fn read_runs(text: &str) -> Vec<Run> {
    let read = |line: &str| {
        let mut parts = line.split('\t');
        Some(Run { t: parts.next()?.parse().ok()?, tool: Tool::from_key(parts.next()?)?, outcome: Outcome::from_number(parts.next()?.trim().parse().ok()?)? })
    };
    text.lines().filter_map(read).collect()
}

/// Writes down how the repairs went.
pub fn remember(results: &[(Tool, Outcome)], now: f64) {
    const MOST: usize = 200;
    let mut all = read_runs(&std::fs::read_to_string(runs_file()).unwrap_or_default());
    all.extend(results.iter().map(|(tool, outcome)| Run { t: now, tool: *tool, outcome: *outcome }));
    let from = all.len().saturating_sub(MOST);
    let text: String = all[from..].iter().map(|run| format!("{:.0}\t{}\t{}\n", run.t, run.tool.key(), run.outcome.number())).collect();
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    let _ = std::fs::write(runs_file(), text);
}

fn last_run(tool: Tool) -> Option<Run> {
    runs().into_iter().rev().find(|run| run.tool == tool && !matches!(run.outcome, Outcome::Stopped | Outcome::Failed))
}

/// What came out of a repair.
pub fn words(tool: Tool, outcome: Outcome) -> &'static str {
    match (tool, outcome) {
        (_, Outcome::Stopped) => "stopped",
        (Tool::Point, Outcome::Off) => "restore points are switched off in Windows",
        (Tool::Point, Outcome::Failed) => "no restore point was made",
        (Tool::Point, _) => "a restore point was made",
        (_, Outcome::Failed) => "the tool of Windows did not work",
        (_, Outcome::Off) => "switched off in Windows",
        (Tool::Files, Outcome::Clean) => "nothing was wrong",
        (Tool::Files, Outcome::Done) => "damaged files were repaired",
        (Tool::Files, Outcome::AfterRestart) => "repaired after a restart",
        (Tool::Files, Outcome::Remains) => "some files could not be repaired",
        (Tool::Drive, Outcome::Clean) => "nothing was wrong",
        (Tool::Drive, Outcome::Done) => "errors were found and repaired",
        (Tool::Drive, Outcome::AfterRestart) => "Windows checks it once more at the next start",
        (Tool::Drive, Outcome::Remains) => "errors are left",
        (Tool::Updates, Outcome::Remains) => "a part of the store is in use, try again after a restart",
        (Tool::Updates, _) => "it begins with an empty store",
        (Tool::Network, _) => "as new after a restart",
    }
}

/// The name of a tool in a sentence.
fn called(tool: Tool) -> &'static str {
    match tool {
        Tool::Point => "Restore point",
        Tool::Files => "Windows' files",
        Tool::Drive => "File system",
        Tool::Updates => "Windows Update",
        Tool::Network => "Network",
    }
}

fn say(results: &[(Tool, Outcome)]) -> Result<String, String> {
    let all: Vec<String> = results.iter().map(|(tool, outcome)| format!("{}: {}.", called(*tool), words(*tool, *outcome))).collect();
    let bad = results.iter().any(|(tool, outcome)| *tool != Tool::Point && matches!(outcome, Outcome::Failed | Outcome::Remains | Outcome::Stopped));
    if bad { Err(all.join(" ")) } else { Ok(all.join(" ")) }
}

/// The repairs on their way, whichever page is open.
pub fn mending() -> &'static Job {
    static JOB: OnceLock<Job> = OnceLock::new();
    JOB.get_or_init(Job::default)
}

/// How far the repair is that runs now.
pub fn progress() -> Option<Progress> {
    #[cfg(feature = "samples")]
    if samples::active() {
        return samples::progress();
    }
    mend::progress()
}

/// Nothing is changed for real: a run for a picture or a test.
pub fn dry_run() -> bool {
    std::env::var_os("PULSE_DRY_RUN").is_some()
}

/// Runs the tools one after the other. Windows asks first.
pub fn mend(ctx: &egui::Context, tools: &[Tool], utc_offset: i64) {
    const BUSY: u32 = 170;
    const FIRST: &str = "Windows asks you first, then it begins";
    let again = ctx.clone();
    #[cfg(feature = "samples")]
    if samples::active() {
        let tools = tools.to_vec();
        return mending().run(ctx, FIRST, move || {
            let results = samples::mend(&again, &tools);
            look(&again, utc_offset, |_| {});
            say(&results)
        });
    }
    if dry_run() {
        return mending().run(ctx, FIRST, || Err("Nothing was repaired: this is a dry run.".to_owned()));
    }
    let list = tools.iter().map(|tool| tool.key()).collect::<Vec<_>>().join(",");
    mending().start_long(ctx, &["mend", &list], FIRST, move |ended| {
        let results = match ended? {
            BUSY => return Err("Another repair is still running.".to_owned()),
            code => mend::unpack(code).ok_or_else(|| win::error_text(code))?,
        };
        remember(&results, when::now());
        look(&again, utc_offset, |_| {});
        say(&results)
    });
}

/// Installs a package of Microsoft and looks again.
pub fn fetch(ctx: &egui::Context, job: &Job, package: &'static str, utc_offset: i64) {
    with_packages(ctx, job, "Fetching it from Microsoft. Windows asks before it changes anything", utc_offset, move || mend::fetch(package));
}

/// Looks for a newer version of a program and installs it.
pub fn update(ctx: &egui::Context, job: &Job, name: &str, utc_offset: i64) {
    let name = name.to_owned();
    with_packages(ctx, job, &format!("Looks for a newer version of {name}"), utc_offset, move || mend::update(&name));
}

fn with_packages(ctx: &egui::Context, job: &Job, what: &str, utc_offset: i64, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
    let again = ctx.clone();
    job.run(ctx, what, move || {
        if dry_run() {
            std::thread::sleep(std::time::Duration::from_millis(2500));
            return Ok("Installed.".to_owned());
        }
        let result = work();
        look(&again, utc_offset, |_| {});
        result
    });
}

/// Where the copies of the entries lie that were taken out.
pub fn copies() -> PathBuf {
    crate::settings::data_dir().join("registry copies")
}

/// Takes dead entries out of their lists. A copy of them is written first; returns its file.
pub fn take_out(ctx: &egui::Context, job: &Job, entries: &[Dead], utc_offset: i64) -> Result<PathBuf, String> {
    let done = match entries {
        [one] => format!("{} was taken out.", one.name),
        many => format!("{} entries were taken out.", many.len()),
    };
    let again = ctx.clone();
    #[cfg(feature = "samples")]
    if samples::active() {
        samples::take_out(entries);
        job.run(ctx, "Taking it out", move || {
            look(&again, utc_offset, |_| {});
            Ok(done)
        });
        return Ok(copies().join("20261225-140512.reg"));
    }
    if dry_run() {
        return Err("Nothing was changed: this is a dry run.".to_owned());
    }
    let file = mend::copy(entries, &copies(), &when::stamp(when::now(), utc_offset))?;
    let (for_all, own): (Vec<&Dead>, Vec<&Dead>) = entries.iter().partition(|entry| entry.list.needs_admin());
    let own: Vec<(List, String)> = own.into_iter().map(|entry| (entry.list, entry.key.clone())).collect();
    let result = mend::take_out(&own);
    if for_all.is_empty() {
        job.run(ctx, "Taking it out", move || {
            look(&again, utc_offset, |_| {});
            result.map(|()| done).map_err(win::error_text)
        });
    } else {
        let args: Vec<&str> = std::iter::once("take-out").chain(for_all.iter().flat_map(|entry| [entry.list.key(), entry.key.as_str()])).collect();
        job.start(ctx, &args, "It is set for all users, so Windows asks you first", &done, move |_| look(&again, utc_offset, |_| {}));
    }
    Ok(file)
}

// ---- once a day ---------------------------------------------------------------------------

/// Looks some minutes after the start and then once a day, and tells when something serious is new.
#[derive(Default)]
pub struct Keeper {
    begun: f64,
    looked: f64,
}

impl Keeper {
    pub fn tick(&mut self, services: &'static Services, on: bool, now: f64) {
        /// The first minutes belong to the programs that start with Windows.
        const CALM_S: f64 = 600.0;
        if self.begun == 0.0 {
            self.begun = now;
        }
        if on && now - self.begun >= CALM_S && now - self.looked >= DAY_S {
            self.looked = now;
            look(&services.ctx, services.utc_offset, |report| tell(services, report));
        }
    }
}

/// The serious ones the user knows already, one title in each line.
fn known_file() -> PathBuf {
    crate::settings::data_dir().join("windows known.txt")
}

fn serious(report: &Report) -> impl Iterator<Item = &Finding> {
    report.findings.iter().filter(|finding| finding.level == Level::Bad)
}

/// The user has the page before him: nothing on it is news any more.
pub fn seen(report: &Report) {
    let text: String = serious(report).map(|finding| format!("{}\n", finding.title)).collect();
    if std::fs::read_to_string(known_file()).unwrap_or_default() != text {
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        let _ = std::fs::write(known_file(), text);
    }
}

fn tell(services: &Services, report: &Report) {
    let known = std::fs::read_to_string(known_file()).unwrap_or_default();
    let news: Vec<&Finding> = serious(report).filter(|finding| !known.lines().any(|title| title == finding.title)).collect();
    if let Some(first) = news.first() {
        let more = if news.len() > 1 { format!(" There is more on the page \"Windows health\": {} in all.", news.len()) } else { String::new() };
        let entry = Entry { t: report.read_at, rule: "windows".to_owned(), level: Level::Warn, title: first.title.clone(), text: format!("{} {}{more}", first.what, first.advice), told: true };
        alerts::push(&services.alerts, &engine::settings(), services.persist, entry);
    }
    seen(report);
}

/// The worst for the page with the diagnosis, from the last look.
pub fn for_diagnosis() -> Option<diagnostics::Finding> {
    let report = report()?;
    let first = serious(&report).next()?;
    let more = match serious(&report).count() {
        1 => String::new(),
        n => format!(" And {} more.", n - 1),
    };
    Some(diagnostics::Finding { severity: diagnostics::Severity::Warn, area: "System", title: "Windows needs a repair".to_owned(), detail: format!("{}: {}{more}", first.title, first.what), over_s: 0.0, more: diagnostics::More::Windows })
}

// ---- Windows' own files, as they are now ---------------------------------------------------

/// An update that did not go in, and has not since.
#[derive(Clone, Debug, PartialEq)]
struct Failing {
    title: String,
    code: u64,
    times: usize,
    first: f64,
    last: f64,
}

/// An app of the Store waits until it is closed, and the next list of pests replaces the one before:
/// that is no trouble.
fn of_windows(raw: &Raw) -> bool {
    let title = raw.get("updateTitle");
    let from_store = title.split_once('-').is_some_and(|(id, _)| id.len() == 12 && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
    !from_store && !title.contains("KB2267602")
}

/// Every update of Windows that failed and is still missing, the newest first.
fn failing(system: &[Raw]) -> Vec<Failing> {
    let updates = || system.iter().filter(|raw| raw.source.ends_with("WindowsUpdateClient") && of_windows(raw));
    let mut all: Vec<Failing> = Vec::new();
    for raw in updates().filter(|raw| raw.id == 20) {
        let title = raw.get("updateTitle");
        if updates().any(|other| other.id == 19 && other.t > raw.t && other.get("updateTitle") == title) {
            continue;
        }
        match all.iter_mut().find(|one| one.title == title) {
            Some(one) => {
                one.times += 1;
                one.first = one.first.min(raw.t);
                if raw.t > one.last {
                    (one.last, one.code) = (raw.t, raw.number("errorCode"));
                }
            }
            None => all.push(Failing { title: title.to_owned(), code: raw.number("errorCode"), times: 1, first: raw.t, last: raw.t }),
        }
    }
    all.sort_by(|a, b| b.last.total_cmp(&a.last));
    all
}

/// Codes with which an update says that the store of Windows' parts has a gap.
const STORE_CODES: [u64; 6] = [0x800F_0831, 0x8007_3712, 0x800F_081F, 0x800F_0922, 0x8007_3701, 0x8007_0002];

fn has_gap(one: &Failing) -> bool {
    STORE_CODES.contains(&one.code)
}

fn system_files(failing: &[Failing], now: f64, utc_offset: i64) -> Vec<Finding> {
    let last = last_run(Tool::Files);
    // what failed before the repair may work now
    let gaps: Vec<&Failing> = failing.iter().filter(|one| has_gap(one) && last.as_ref().is_none_or(|run| run.t < one.last)).collect();
    let mend = step("Check and repair them", Way::Mend(Tool::Files));
    let mut finding = if let Some(newest) = gaps.first() {
        let which = if gaps.len() > 1 { format!("{} updates of Windows", gaps.len()) } else { "An update of Windows".to_owned() };
        let mut finding = Finding::new(
            Area::Libraries,
            Level::Bad,
            "Parts of Windows are damaged or missing",
            format!("{which} could not be installed because the store in which Windows keeps copies of its own files has a gap."),
            "The repair compares this store with Microsoft, fills the gap and then checks every file of Windows. After that look for updates again.",
        )
        .fact("Update", newest.title.clone())
        .fact("Error", format!("0x{:08X}", newest.code))
        .fact("Tried", format!("{} since {}", times(gaps.iter().map(|one| one.times).sum()), when::day(gaps.iter().map(|one| one.first).fold(now, f64::min), utc_offset)));
        finding.t = Some(newest.last);
        finding
    } else {
        match last.as_ref().map(|run| run.outcome) {
            Some(Outcome::Remains) => Finding::new(
                Area::Libraries,
                Level::Bad,
                "Windows could not repair all of its files",
                "The last check found damaged files and no good copy of some of them.",
                "Make sure that Windows is online and run the repair once more. If it goes on, a repair installation of Windows keeps programs and files and puts everything new.",
            )
            .with([open("Reinstall Windows, keep everything", "ms-settings:recovery")]),
            Some(outcome) => Finding::new(
                Area::Libraries,
                Level::Good,
                if outcome == Outcome::Done { "Windows' files were repaired" } else { "Windows' files are whole" },
                if outcome == Outcome::Done { "The last check found damaged files and put good copies in their place." } else { "The last check compared every file of Windows and found nothing wrong." },
                "",
            ),
            None => Finding::new(
                Area::Libraries,
                Level::Info,
                "Windows' files have not been checked yet",
                "Windows can compare every one of its files with a good copy and repair what is damaged. That takes 5 to 20 minutes, and you can go on working.",
                "Worth it when many programs crash, when updates fail, or after a power cut.",
            ),
        }
    };
    if finding.t.is_none() {
        finding.t = last.map(|run| run.t);
    }
    finding.steps.insert(0, mend);
    vec![finding]
}

// ---- registry ------------------------------------------------------------------------------

fn registry(dead: Vec<Dead>, application: &[Raw], system: &[Raw]) -> Vec<Finding> {
    let can = crate::sources::mend::can_take_out();
    let mut found = Vec::new();
    for entry in dead {
        let (level, title, what, advice) = match entry.list {
            List::StartUser | List::StartAll | List::StartAll32 => (
                Level::Warn,
                format!("{} starts with Windows, but it is gone", entry.name),
                "Windows looks for this program every time you sign in and does not find it.",
                "Take the entry out of the list. The program is not there any more anyway.",
            ),
            List::InstalledUser | List::InstalledAll | List::InstalledAll32 if entry.certain => (
                Level::Info,
                format!("{} is gone, but still in the list of programs", entry.name),
                "It stands in \"Installed apps\", and nothing of it is left where it was.",
                "Take the entry out of the list.",
            ),
            List::InstalledUser | List::InstalledAll | List::InstalledAll32 => (
                Level::Info,
                format!("{} cannot be removed any more", entry.name),
                "It stands in \"Installed apps\", but the file that would remove or repair it is gone.",
                "If the program is gone, take the entry out of the list. If you still use it, leave it: installing the same version again brings the missing file back.",
            ),
            List::PathUser | List::PathAll => (
                Level::Info,
                format!("Windows looks for {} in the wrong place", entry.name),
                "The registry says where this program lies, and there is nothing there. Whoever starts it by its name gets an error.",
                "Take the entry out. It is a leftover of a program that was removed or moved.",
            ),
            List::Service => (
                Level::Info,
                format!("The service {} has lost its file", entry.name),
                "Windows has a background service in its list whose program is not there any more. It can only fail.",
                "Take the entry out. It is a leftover of a program or a driver that was removed.",
            ),
            List::Task => (
                Level::Info,
                format!("The task {} starts nothing", entry.name),
                "A planned task wants to start a program that is not there any more.",
                "Take the task out of the scheduler.",
            ),
        };
        let mut finding = Finding::new(Area::Registry, level, title, what, advice).fact("Points to", entry.gone.clone()).fact("Stands in", place_in_words(&entry));
        if can {
            finding = finding.with([step("Take it out", Way::TakeOut(vec![entry.clone()]))]);
        }
        found.push(finding.with([step("Search the web", Way::Search(entry.name.clone()))]));
    }
    for (name, all) in wincheck::locks() {
        let part = match name {
            "DisableTaskMgr" => "The Task Manager",
            "DisableRegistryTools" => "Registry Editor",
            "NoControlPanel" => "The Control Panel",
            "NoRun" => "The window \"Run\"",
            _ => "The options of folders",
        };
        found.push(
            Finding::new(
                Area::Registry,
                Level::Warn,
                format!("{part} is locked"),
                format!("A setting in the registry keeps {} out of it.", if all { "everybody" } else { "you" }),
                "On a PC of a company that is on purpose. On your own PC a pest or a tuning program may have done it: let your virus scanner look through the PC, then remove the setting.",
            )
            .fact("Setting", name)
            .with([open("Look for pests", "windowsdefender://threat"), step("Search the web", Way::Search(format!("{name} registry remove")))]),
        );
    }
    for (ending, opens) in wincheck::wrong_kinds() {
        found.push(
            Finding::new(
                Area::Registry,
                Level::Bad,
                format!("Files that end in {ending} are opened in a wrong way"),
                "Every start of a program depends on this entry. When it is changed, programs do not start, or something else starts with them.",
                "Let your virus scanner look through the PC first. A restore point from before the change brings the right entry back.",
            )
            .fact("Opened by", opens)
            .with([open("Look for pests", "windowsdefender://threat"), open("Go back to a restore point", "rstrui.exe"), step("Search the web", Way::Search(format!("restore default {ending} file association Windows")))]),
        );
    }
    if let Some(raw) = system.iter().find(|raw| raw.source.ends_with("Kernel-General") && raw.id == 5) {
        let mut finding = Finding::new(
            Area::Registry,
            Level::Bad,
            "A part of the registry was damaged",
            "Windows found a damaged file of the registry at a start and put an older state in its place. Mostly the power went away while it was writing, or the drive has a problem.",
            "Look at the health of the drive on the Storage page and check the file system.",
        )
        .with([step("Check the file system", Way::Mend(Tool::Drive))]);
        finding.t = Some(raw.t);
        found.push(finding);
    }
    if let Some(raw) = application.iter().find(|raw| raw.source.ends_with("User Profiles Service")) {
        let mut finding = Finding::new(
            Area::Registry,
            Level::Bad,
            "Windows could not load your account",
            "The part of the registry that belongs to your account could not be read, and Windows gave you an empty one for that time. Your files were not lost.",
            "Sign out and in again. If it comes back, check the file system and Windows' files.",
        )
        .with([step("Check the file system", Way::Mend(Tool::Drive)), step("Check Windows' files", Way::Mend(Tool::Files)), step("Search the web", Way::Search(format!("Windows User Profiles Service {}", raw.id)))]);
        finding.t = Some(raw.t);
        found.push(finding);
    }
    if found.is_empty() {
        found.push(Finding::new(Area::Registry, Level::Good, "No dead entries", "Every program that starts with Windows, every service, every planned task and every installed program was found where the registry says.", ""));
    }
    found
}

fn place_in_words(entry: &Dead) -> String {
    let (root, base, is_value) = entry.list.place();
    if entry.list == List::Task {
        return format!("Task Scheduler, {}", entry.key);
    }
    let root = if crate::sources::reg::root_name(root) == "HKEY_CURRENT_USER" { "HKCU" } else { "HKLM" };
    if is_value { format!(r"{root}\{base}, {}", entry.key) } else { format!(r"{root}\{base}\{}", entry.key) }
}

// ---- safety --------------------------------------------------------------------------------

/// Until when a version of Windows gets updates: its build, for Home and Pro, and for companies and schools.
const ENDS: [(u32, (i64, u32, u32), (i64, u32, u32), &str); 8] = [
    (19_045, (2025, 10, 14), (2025, 10, 14), "Windows 10"),
    (22_000, (2023, 10, 10), (2024, 10, 8), "Windows 11 21H2"),
    (22_621, (2024, 10, 8), (2025, 10, 14), "Windows 11 22H2"),
    (22_631, (2025, 11, 11), (2026, 11, 10), "Windows 11 23H2"),
    (26_100, (2026, 10, 13), (2027, 10, 12), "Windows 11 24H2"),
    (26_200, (2027, 10, 12), (2028, 10, 10), "Windows 11 25H2"),
    (26_300, (2028, 10, 10), (2029, 10, 9), "Windows 11 26H2"),
    (28_000, (2028, 3, 14), (2029, 3, 13), "Windows 11 26H1"),
];

fn end_of_updates(build: u32, edition: &str, now: f64) -> Option<Finding> {
    // editions with ten years of updates, and servers
    if edition.ends_with('S') || edition.starts_with("Server") {
        return None;
    }
    let (_, home, company, name) = ENDS.into_iter().find(|(one, ..)| *one == build)?;
    let (year, month, day) = if edition.starts_with("Core") || edition.starts_with("Professional") { home } else { company };
    let end = when::unix(year, month, day, 0.0, 0);
    let date = format!("{} {year}", when::day(end, 0));
    let steps = [open("Windows Update", "ms-settings:windowsupdate")];
    Some(if now > end {
        let more = if build < 22_000 { " Microsoft offers more time for Windows 10 with its Extended Security Updates; the page of Windows Update says whether this PC has them." } else { "" };
        Finding::new(Area::Safety, Level::Bad, format!("{name} gets no more updates"), format!("Since {date} new holes in this version stay open.{more}"), "Install the newer version of Windows that Windows Update offers. Programs and files stay.").with(steps)
    } else if end - now < 60.0 * DAY_S {
        Finding::new(Area::Safety, Level::Warn, format!("{name} gets updates until {date}"), "After that day new holes in this version stay open.", "Install the newer version that Windows Update offers when it suits you.").with(steps)
    } else {
        Finding::new(Area::Safety, Level::Good, format!("{name} gets updates until {date}"), "This version of Windows is looked after.", "").with(steps)
    })
}

fn safety(safe: &Safety, failing: &[Failing], now: f64, utc_offset: i64) -> Vec<Finding> {
    let new = |level: Level, title: &str, what: &str, advice: &str| Finding::new(Area::Safety, level, title, what, advice);
    let mut found = Vec::new();
    let scanner = open("Windows Security", "windowsdefender://threat");
    if let Some(guards) = &safe.antivirus {
        let on: Vec<_> = guards.iter().filter(|guard| guard.on).collect();
        let names = on.iter().map(|guard| guard.name.as_str()).collect::<Vec<_>>().join(" and ");
        found.push(match on.first() {
            None => new(Level::Bad, "No virus scanner is on", "Nothing looks at the files that arrive on this PC.", "Switch the one of Windows on. It costs nothing and is as good as most others.").with([scanner]),
            Some(_) if on.iter().all(|guard| !guard.fresh) => new(Level::Warn, "The virus scanner knows only old pests", "Its list has not been renewed for a while, so it misses new ones.", "Let it look for updates.").fact("Scanner", names).with([scanner]),
            Some(_) => new(Level::Good, "A virus scanner is on", "It looks at every file that arrives, and its list is up to date.", "").fact("Scanner", names).with([scanner]),
        });
    }
    if !safe.firewall.is_empty() {
        let off: Vec<&str> = safe.firewall.iter().filter(|(_, on)| !on).map(|(name, _)| *name).collect();
        let page = open("Firewall", "windowsdefender://network");
        found.push(if let Some(other) = safe.other_firewall.as_ref().filter(|_| !off.is_empty()) {
            new(Level::Good, "Another firewall is on", "Windows left this work to the firewall of another maker.", "").fact("Firewall", other.clone()).with([page])
        } else if off.is_empty() {
            new(Level::Good, "The firewall is on", "Nobody in your network reaches a program on this PC that you did not allow.", "").with([page])
        } else {
            new(Level::Bad, "The firewall is off", "Every other device in this network can try the open doors of this PC.", "Switch it on again. If another firewall does this work, it should say so to Windows.").fact("Kind of network", off.join(", ")).with([page])
        });
    }
    let updates = || open("Windows Update", "ms-settings:windowsupdate");
    if safe.restart {
        found.push(new(Level::Warn, "An update waits for a restart", "Windows has put new files aside. They only come into their place when the PC starts anew, not when it is shut down and switched on.", "Save your work and restart.").with([updates()]));
    }
    found.extend(monthly(safe, failing, now, utc_offset));
    let edition = win::registry_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "EditionID").unwrap_or_default();
    found.extend(end_of_updates(safe.build, &edition, now));
    if safe.asks == Some(false) {
        found.push(new(Level::Bad, "Windows does not ask any more", "Every program gets the rights of an administrator without a question, and so does every pest.", "Switch the question on again. The change needs a restart.").with([open("User Account Control", "UserAccountControlSettings.exe")]));
    }
    if safe.test_drivers {
        found.push(new(Level::Warn, "Drivers without a signature are let in", "Windows runs in its test mode. Any driver may load, also one that nobody checked.", "If you do not make drivers yourself, switch the test mode off.").with([step("Search the web", Way::Search("turn off Windows test signing mode".to_owned()))]));
    }
    match safe.core_guard {
        Some(true) => found.push(new(Level::Good, "Memory integrity is on", "The core of Windows only loads drivers that were checked, and the processor watches over it.", "").with([open("Core isolation", "windowsdefender://coreisolation")])),
        Some(false) => found.push(new(Level::Info, "Memory integrity is off", "It keeps bad drivers out of the core of Windows. Some games lose a few frames with it, and a few old drivers do not get along with it.", "Switch it on when no driver of yours stands in the way; Windows names those that do.").with([open("Core isolation", "windowsdefender://coreisolation")])),
        None => {}
    }
    match safe.secure_boot {
        Some(true) => found.push(new(Level::Good, "Secure Boot is on", "Only a signed system starts on this PC.", "")),
        Some(false) => found.push(new(Level::Info, "Secure Boot is off", "A pest that starts before Windows would not be noticed. Some games also ask for it.", "It is a switch in the BIOS. With a Linux beside Windows, look first whether that starts with it.")),
        None => {}
    }
    match safe.encryption {
        Some(1) => found.push(new(Level::Good, "The drive of Windows is encrypted", "Whoever takes the drive out cannot read it. Keep the recovery key where you find it without this PC.", "").with([open("Your recovery key", "https://aka.ms/myrecoverykey")])),
        Some(2) => found.push(new(Level::Info, "The drive of Windows is not encrypted", "Whoever has the PC in hand can read everything on it, also without your password.", "On a laptop that leaves the house it is worth switching on. Keep the recovery key in a safe place.").with([open("Encryption", "ms-settings:deviceencryption")])),
        _ => {}
    }
    if safe.open_password {
        found.push(new(Level::Bad, "Your password lies open in the registry", "Windows signs in by itself, and for that the password stands there in plain letters. Every program can read it.", "Switch the automatic sign-in off, then change the password.").with([open("User accounts", "netplwiz.exe")]));
    }
    if safe.remote_desktop {
        found.push(new(Level::Info, "Remote Desktop is on", "Whoever is in your network and knows a password can take over this desktop.", "Leave it on only when you use it, and never open it to the internet.").with([open("Remote Desktop", "ms-settings:remotedesktop")]));
    }
    if let Some(proxy) = &safe.proxy {
        found.push(new(Level::Warn, "Web traffic takes a detour", "A proxy is set: everything your browsers load goes through it, and it can look at a part of that.", "If you or your company did not set it up, switch it off.").fact("Through", proxy.clone()).with([open("Proxy", "ms-settings:network-proxy")]));
    }
    if safe.restore == Some(false) {
        found.push(new(Level::Info, "Windows makes no restore points", "After a bad driver or a failed update there is nothing to go back to.", "Switch the protection on for the drive of Windows. It takes a few GB.").with([open("System protection", "SystemPropertiesProtection.exe")]));
    }
    let (sent, blocked) = wincheck::hosts();
    let hosts = format!(r"{}\System32\drivers\etc\hosts", wincheck::windows_folder());
    if !sent.is_empty() {
        let names: Vec<String> = sent.iter().take(5).map(|(name, address)| format!("{name} to {address}")).collect();
        let more = if sent.len() > names.len() { format!(" and {} more", sent.len() - names.len()) } else { String::new() };
        found.push(
            new(Level::Warn, "The hosts file sends names elsewhere", &format!("{} not to the address the internet knows, but to one that stands in this file.", if sent.len() == 1 { "One name leads on this PC".to_owned() } else { format!("{} names lead on this PC", sent.len()) }), "Some people and programs do that on purpose. A pest does it, too, to lead you to a false page of your bank. Remove the lines you do not know.")
                .fact("Sent", names.join(", ") + &more)
                .with([step("Show the file", Way::Show(hosts))]),
        );
    } else if blocked > 0 {
        found.push(new(Level::Good, "The hosts file only blocks", &format!("{blocked} names are blocked on this PC, usually advertising. None is led to a false address."), "").with([step("Show the file", Way::Show(hosts))]));
    }
    for (meant, comes) in wincheck::stand_ins() {
        found.push(new(Level::Warn, &format!("Another program starts in the place of {meant}"), "Windows was told to start this one whenever the other is called. Tools for programmers do that, and so do pests.", "If you did not set it up yourself, let your virus scanner look through the PC.").fact("Starts", comes.clone()).with([scanner_step(), step("Search the web", Way::Search(format!("{meant} debugger {comes}")))]));
    }
    for (place, what) in wincheck::uninvited() {
        found.push(new(Level::Bad, &format!("Something foreign starts with {place}"), "This place in the registry belongs to Windows alone. Almost only pests write themselves into it.", "Let your virus scanner look through the PC, best with its offline scan.").fact("Starts", what.clone()).with([scanner_step(), step("Search the web", Way::Search(what))]));
    }
    found
}

/// Whether the updates that Windows gets every month arrive.
fn monthly(safe: &Safety, failing: &[Failing], now: f64, utc_offset: i64) -> Vec<Finding> {
    let updates = || open("Windows Update", "ms-settings:windowsupdate");
    let empty_store = || step("Repair Windows Update", Way::Mend(Tool::Updates));
    let mut found = Vec::new();
    // the ones with a gap are told where the files of Windows are
    let (gaps, others): (Vec<&Failing>, Vec<&Failing>) = failing.iter().partition(|one| has_gap(one));
    // an edition without monthly packages at least installs something now and then
    if let Some(last) = safe.monthly.or(safe.updated) {
        let days = ((now - last) / DAY_S).floor();
        let mut finding = if days > 45.0 {
            let failed = if failing.is_empty() { String::new() } else { format!(" Since then {} failed.", if failing.len() == 1 { "one".to_owned() } else { failing.len().to_string() }) };
            let what = format!("Every month Microsoft closes the holes that have become known. The last of these updates went in {days} days ago.{failed}");
            let (advice, steps) = if gaps.is_empty() {
                ("Look for updates now. If it only gives errors, let Pulse give Windows Update an empty store.", vec![updates(), empty_store()])
            } else {
                ("Windows' own files stand in the way. Let Pulse check and repair them first, then look for updates again.", vec![step("Check and repair them", Way::Mend(Tool::Files)), updates(), empty_store()])
            };
            Finding::new(Area::Safety, if days > 75.0 || !failing.is_empty() { Level::Bad } else { Level::Warn }, format!("No monthly update since {}", when::day(last, utc_offset)), what, advice).with(steps)
        } else {
            Finding::new(Area::Safety, Level::Good, "Windows gets its monthly updates", "The holes that became known last month are closed.", "").with([updates()])
        };
        finding = finding.fact("Last one", when::friendly(last, now, utc_offset));
        if let Some(looked) = safe.looked {
            finding = finding.fact("Looked last", when::friendly(looked, now, utc_offset));
        }
        finding.t = Some(last);
        found.push(finding);
    }
    for one in others {
        let mut finding = Finding::new(
            Area::Safety,
            if one.times > 1 { Level::Warn } else { Level::Info },
            format!("An update fails: {}", one.title),
            format!("Windows tried it {} and could not install it. Windows says: {}", times(one.times), win::error_text(one.code as u32)),
            "Restart and look for updates again. If it goes on, let Pulse give Windows Update an empty store.",
        )
        .fact("Error", format!("0x{:08X}", one.code))
        .with([updates(), empty_store(), step("Search the web", Way::Search(format!("{} 0x{:08x}", one.title, one.code)))]);
        finding.t = Some(one.last);
        found.push(finding);
    }
    found
}

fn scanner_step() -> Step {
    open("Look for pests", "windowsdefender://threat")
}

// ---- pictures ------------------------------------------------------------------------------

/// Made-up findings for pictures.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    /// What was repaired and taken out in this run, so that a film goes on as it would.
    static MENDED: Mutex<Vec<Run>> = Mutex::new(Vec::new());
    static NEWS: Mutex<Option<Progress>> = Mutex::new(None);
    static OUT: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub fn active() -> bool {
        std::env::var_os("PULSE_SAMPLE_WINDOWS").is_some()
    }

    pub fn progress() -> Option<Progress> {
        NEWS.lock().unwrap().clone()
    }

    pub fn take_out(entries: &[Dead]) {
        OUT.lock().unwrap().extend(entries.iter().map(|entry| entry.key.clone()));
    }

    /// As if the tools ran, in seconds instead of minutes.
    pub fn mend(ctx: &egui::Context, tools: &[Tool]) -> Vec<(Tool, Outcome)> {
        std::thread::sleep(std::time::Duration::from_millis(900));
        let mut results = Vec::new();
        for tool in tools {
            let (steps, word) = match tool {
                Tool::Point => (12, "Makes a restore point"),
                Tool::Files => (110, "Compares the store of Windows' parts with Microsoft"),
                Tool::Drive => (50, "Looks through the file system"),
                Tool::Updates => (20, "Gives Windows Update an empty store"),
                Tool::Network => (20, "Sets the network back to how Windows brought it"),
            };
            for step in 0..steps {
                let share = step as f32 / steps as f32;
                let word = if *tool == Tool::Files && share >= 0.5 { "Checks every file of Windows" } else { word };
                *NEWS.lock().unwrap() = Some(Progress { tool: *tool, share: matches!(tool, Tool::Files | Tool::Drive).then_some(share), words: word.to_owned() });
                ctx.request_repaint();
                std::thread::sleep(std::time::Duration::from_millis(55));
            }
            let outcome = match tool {
                Tool::Files => Outcome::Done,
                Tool::Drive => Outcome::Clean,
                Tool::Network => Outcome::AfterRestart,
                _ => Outcome::Done,
            };
            MENDED.lock().unwrap().push(Run { t: when::now(), tool: *tool, outcome });
            results.push((*tool, outcome));
        }
        *NEWS.lock().unwrap() = None;
        results
    }

    /// A month with a bad week in it.
    fn events(now: f64) -> Vec<Event> {
        const LIST: [(f64, Kind, &str); 22] = [
            (0.2, Kind::Crash, "Blender"), (0.3, Kind::Update, "2026-12 Update (KB5143899)"), (1.2, Kind::Crash, "Blender"), (1.3, Kind::Memory, ""), (1.3, Kind::Crash, "python"), (1.31, Kind::Crash, "python"),
            (2.1, Kind::Crash, "Blender"), (4.4, Kind::Hang, "Photo Editor"), (6.2, Kind::Service, "GameGuard"), (8.3, Kind::Crash, "Photo Editor"), (12.1, Kind::Service, "GameGuard"),
            (12.2, Kind::Hang, "Explorer"), (13.4, Kind::Crash, "Racing Legends"), (13.5, Kind::Crash, "Racing Legends"), (13.6, Kind::Crash, "Racing Legends"), (14.2, Kind::Crash, "Racing Legends"),
            (14.3, Kind::Memory, ""), (15.7, Kind::Hang, "Photo Editor"), (19.5, Kind::Service, "GameGuard"), (22.4, Kind::Crash, "python"), (26.6, Kind::Hang, "Explorer"), (27.0, Kind::Update, "2026-11 Update (KB5140012)"),
        ];
        LIST.iter().map(|(days, kind, who)| Event { t: now - days * DAY_S, kind: *kind, who: who.to_string() }).collect()
    }

    pub fn runs(now: f64) -> Vec<Run> {
        let mut runs = vec![Run { t: now - 9.0 * DAY_S, tool: Tool::Drive, outcome: Outcome::Clean }, Run { t: now - 9.0 * DAY_S, tool: Tool::Network, outcome: Outcome::AfterRestart }];
        runs.extend(MENDED.lock().unwrap().iter().cloned());
        runs
    }

    pub fn report(now: f64) -> Report {
        let crash = |file: &str, path: &str, module: &str, module_path: &str, code: u64, hours: &[f64]| Sick {
            file: file.to_owned(),
            crashes: hours.iter().map(|ago| Crash { t: now - ago * 3600.0, path: path.to_owned(), module: module.to_owned(), module_path: module_path.to_owned(), code }).collect(),
            hangs: Vec::new(),
            words: String::new(),
        };
        let installed = [("Blender", r"C:\Program Files\Blender Foundation\Blender"), ("Photo Editor", r"C:\Program Files\Photo Editor")].map(|(name, folder)| (name.to_owned(), folder.to_owned()));
        let mut findings = vec![
            one_program(&crash("Blender.exe", r"C:\Program Files\Blender Foundation\Blender\blender.exe", "nvoglv64.dll", r"C:\Windows\System32\DriverStore\nvoglv64.dll", 0xC000_0005, &[5.0, 29.0, 50.0]), &[], &installed, now),
            one_program(&crash("Photo Editor.exe", r"C:\Program Files\Photo Editor\Photo Editor.exe", "Photo Editor.exe", r"C:\Program Files\Photo Editor\Photo Editor.exe", 0xC000_0409, &[200.0]), &[], &installed, now),
            one_program(&crash("python.exe", r"C:\Python313\python.exe", "ntdll.dll", r"C:\Windows\System32\ntdll.dll", 0xC000_0005, &[31.0, 31.1]), &[now - 31.0 * 3600.0], &installed, now),
        ];
        let missing = vec![Missing { program: "Racing Legends".to_owned(), path: r"D:\Games\Racing Legends\Racing Legends.exe".to_owned(), library: "msvcp120.dll".to_owned(), t: Some(now - 2.0 * 3600.0) }];
        findings.extend(libraries(missing, &mut Finder::new()));
        let failing = [Failing { title: "2026-12 Update (KB5143899)".to_owned(), code: 0x800F_0831, times: 4, first: now - 6.0 * DAY_S, last: now - 7.0 * 3600.0 }];
        findings.extend(system_files(&failing, now, 0));
        let dead = |list: List, key: &str, name: &str, gone: &str| Dead { list, key: key.to_owned(), name: name.to_owned(), gone: gone.to_owned(), certain: true };
        findings.extend(registry(
            vec![
                dead(List::StartUser, "Old Launcher", "Old Launcher", r"C:\Users\demo\AppData\Local\Old Launcher\launcher.exe"),
                dead(List::InstalledAll, "Scanner Suite 4", "Scanner Suite 4", r"C:\Program Files (x86)\Scanner Suite\unins000.exe"),
                dead(List::Service, "GameGuard", "GameGuard", r"C:\Program Files\GameGuard\service.exe"),
                dead(List::Task, r"\Updater\Tune Up", "Tune Up", r"C:\Program Files\Tune Up\tuneup.exe"),
            ],
            &[],
            &[],
        ));
        let guards = vec![wincheck::Guard { name: "Microsoft Defender Antivirus".to_owned(), on: true, fresh: true }];
        let safe = Safety { antivirus: Some(guards), firewall: vec![("private", true)], asks: Some(true), secure_boot: Some(true), core_guard: Some(false), encryption: Some(2), monthly: Some(now - 17.0 * DAY_S), restart: true, restore: Some(true), build: 26_200, ..Safety::default() };
        findings.extend(safety(&safe, &failing, now, 0));
        findings.retain(|finding| !finding.title.contains("hosts"));
        let out = OUT.lock().unwrap().clone();
        findings.retain(|finding| !finding.steps.iter().any(|step| matches!(&step.way, Way::TakeOut(entries) if entries.iter().all(|entry| out.contains(&entry.key)))));
        in_order(&mut findings);
        Report { read_at: now, findings, events: events(now), programs: 148, error: None, restore: Some(true) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(source: &str, id: u32, t: f64, data: &[(&str, &str)]) -> Raw {
        Raw { t, source: source.to_owned(), id, data: data.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect(), ..Raw::default() }
    }

    fn crashed(app: &str, module: &str, code: &str, t: f64) -> Raw {
        raw("Application Error", 1000, t, &[("AppName", app), ("ModuleName", module), ("ExceptionCode", code), ("AppPath", &format!(r"C:\Apps\{app}")), ("ModulePath", &format!(r"C:\Windows\System32\{module}"))])
    }

    #[test]
    fn crashes_are_put_together_and_explained() {
        let now = 100.0 * DAY_S;
        let log = [
            crashed("game.exe", "nvwgf2umx.dll", "c0000005", now - 100.0),
            crashed("Game.exe", "nvwgf2umx.dll", "c0000005", now - 5000.0),
            crashed("game.exe", "ntdll.dll", "c0000374", now - 9000.0),
            crashed("tool.exe", "DiscordHook64.dll", "c0000005", now - 20.0 * DAY_S),
            crashed("train.exe", "ntdll.dll", "c0000005", now - 3.0 * DAY_S),
            raw("Application Hang", 1002, now - 50.0, &[("", "slow.exe")]),
            raw(".NET Runtime", 1026, now - 60.0, &[("", "Application: net.exe\nFramework Version: v4\nException Info: System.NullReferenceException\n   at x")]),
            crashed("net.exe", "KERNELBASE.dll", "e0434352", now - 60.0),
        ];
        let system = [raw("Microsoft-Windows-Resource-Exhaustion-Detector", 2004, now - 3.0 * DAY_S - 60.0, &[])];
        let found = program_errors(&log, &system, &[("Tool 3".to_owned(), r"C:\Apps\tools".to_owned())], now);
        let of = |start: &str| found.iter().find(|finding| finding.title.starts_with(start)).unwrap_or_else(|| panic!("{start}: {found:#?}"));
        assert!(of("game").title.ends_with("crashed 3 times") && of("game").what.contains("graphics driver") && of("game").level == Level::Warn);
        assert!(of("tool").what.contains("overlay of Discord") && of("tool").level == Level::Info);
        assert!(of("train").what.contains("no memory left") && of("train").steps.iter().any(|step| step.way == Way::Leaks));
        assert_eq!(of("slow").title, "slow stopped answering once");
        assert!(of("net").what.contains("System.NullReferenceException."));
        assert_eq!(of("Windows ran out").title, "Windows ran out of memory once");
        assert_eq!(found.len(), 6);
    }

    #[test]
    fn missing_libraries_are_read_in_any_language() {
        assert_eq!(library_in("The code execution cannot proceed because VCRUNTIME140_1.dll was not found. Reinstalling the program may fix this problem."), Some("VCRUNTIME140_1.dll".to_owned()));
        assert_eq!(library_in("Die Ausf\u{fc}hrung des Codes kann nicht fortgesetzt werden, da \u{201e}MSVCP120.dll\u{201c} nicht gefunden wurde."), Some("MSVCP120.dll".to_owned()));
        assert_eq!(library_in(r"The procedure entry point X could not be located in the dynamic link library C:\a\b.DLL."), Some("b.DLL".to_owned()));
        assert_eq!(library_in("Your system is low on virtual memory."), None);
        let system = [
            raw("Application Popup", 26, 10.0, &[("Caption", "game.exe - System Error"), ("Message", "... because d3dx9_43.dll was not found.")]),
            raw("Application Popup", 26, 11.0, &[("Caption", "Windows - Out of Virtual Memory"), ("Message", "low on memory")]),
        ];
        let application = [raw("SideBySide", 33, 12.0, &[("", "Microsoft.VC90.CRT,processorArchitecture=\"amd64\",version=\"9.0.21022.8\""), ("", r"C:\Old\old.exe")])];
        let found = said_missing(&application, &system);
        assert_eq!(found.iter().map(|one| (one.program.as_str(), one.library.as_str())).collect::<Vec<_>>(), [("game", "d3dx9_43.dll"), ("old", "msvcr90.dll")]);
    }

    #[test]
    fn every_library_has_somebody_who_brings_it() {
        assert!(who_brings("MSVCP140.dll").0.contains("2015 to 2022"));
        assert!(who_brings("msvcr120.dll").1.iter().any(|step| step.way == Way::Fetch("Microsoft.VCRedist.2013.x64")));
        assert!(who_brings("XINPUT1_3.dll").0.contains("June 2010"));
        assert!(who_brings("nvcuda.dll").0.contains("graphics card"));
        assert!(who_brings("whatever.dll").0.contains("the program itself"));
    }

    #[test]
    fn the_graph_counts_everything_once() {
        let application = [crashed("game.exe", "x.dll", "c0000005", 5.0), raw("Application Hang", 1002, 9.0, &[("", "slow.exe")]), raw(".NET Runtime", 1026, 5.0, &[("", "words")])];
        let system = [raw("Service Control Manager", 7009, 7.0, &[("param1", "30000"), ("param2", "Slow One")]), raw("Service Control Manager", 7000, 7.1, &[("param1", "Slow One"), ("param2", "%%1053")])];
        let all = events(&application, &system);
        assert_eq!(all.iter().map(|event| (event.kind, event.who.as_str())).collect::<Vec<_>>(), [(Kind::Hang, "slow"), (Kind::Service, "Slow One"), (Kind::Crash, "game")]);
    }

    #[test]
    fn services_are_counted() {
        let now = 50.0 * DAY_S;
        let system = [
            raw("Service Control Manager", 7009, now - 10.0, &[("param1", "30000"), ("param2", "Slow One")]),
            raw("Service Control Manager", 7000, now - 9.0, &[("param1", "Slow One"), ("param2", "%%1053")]),
            raw("Service Control Manager", 7034, now - 10.0 * DAY_S, &[("param1", "Once"), ("param2", "1")]),
        ];
        let found = services(&system, now);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Service does not start: Slow One");
        assert!(found[0].what.contains("twice") && found[0].what.contains("Windows says"));
    }

    #[test]
    fn updates_that_never_arrive_are_noticed() {
        let update = |id: u32, title: &str, code: &str, t: f64| raw("Microsoft-Windows-WindowsUpdateClient", id, t, &[("updateTitle", title), ("errorCode", code)]);
        let now = 100.0 * DAY_S;
        let log = [
            update(20, "2026-12 Update (KB1)", "0x800f0831", now - 10.0),
            update(20, "2026-12 Update (KB1)", "0x800f0831", now - DAY_S),
            update(20, "2026-11 Update (KB2)", "0x800f0831", now - 20.0 * DAY_S),
            update(20, "A driver", "0x80070103", now - 5.0 * DAY_S),
            update(20, "Came later (KB3)", "0x80070643", now - 5.0 * DAY_S),
            update(19, "Came later (KB3)", "", now - 4.0 * DAY_S),
            update(20, "9PLM9XGG6VKS-OpenAI.Codex", "0x80073d02", now - 60.0),
            update(20, "Security Intelligence Update - KB2267602 (Version 1)", "0x80070643", now - 60.0),
        ];
        let all = failing(&log);
        assert_eq!(all.iter().map(|one| (one.title.as_str(), one.times)).collect::<Vec<_>>(), [("2026-12 Update (KB1)", 2), ("A driver", 1), ("2026-11 Update (KB2)", 1)]);
        let safe = Safety { monthly: Some(now - 58.0 * DAY_S), ..Safety::default() };
        let found = monthly(&safe, &all, now, 0);
        assert_eq!((found.len(), found[0].level), (2, Level::Bad));
        assert!(found[0].what.contains("58 days ago. Since then 3 failed") && found[0].steps[0].way == Way::Mend(Tool::Files));
        assert!(found[1].title.contains("A driver") && found[1].level == Level::Info);
        assert_eq!(monthly(&Safety { monthly: Some(now - 20.0 * DAY_S), ..Safety::default() }, &[], now, 0)[0].level, Level::Good);
        assert_eq!(events(&[], &log).len(), 5);
    }

    #[test]
    fn updates_end_some_day() {
        let day = |year, month, day| when::unix(year, month, day, 0.0, 0);
        let level = |build, edition, now| end_of_updates(build, edition, now).map(|finding| finding.level);
        assert_eq!(level(26_100, "Professional", day(2026, 12, 27)), Some(Level::Bad));
        assert_eq!(level(26_100, "Enterprise", day(2026, 12, 27)), Some(Level::Good));
        assert_eq!(level(26_200, "Core", day(2027, 9, 27)), Some(Level::Warn));
        assert_eq!(level(26_300, "Professional", day(2026, 12, 27)), Some(Level::Good));
        assert_eq!((level(26_100, "EnterpriseS", 0.0), level(99_999, "Core", 0.0)), (None, None));
    }

    #[test]
    fn runs_are_read_back() {
        let run = Run { t: 1000.0, tool: Tool::Files, outcome: Outcome::Done };
        assert_eq!(read_runs("1000\tfiles\t2\nnonsense\n5\tfiles\t99\n"), [run]);
    }

    /// Whatever this PC says, every finding can be read and helps.
    #[test]
    fn this_pc_is_looked_at() {
        let begun = std::time::Instant::now();
        let report = check(when::now(), 0);
        println!("{} findings in {:.1} s, {} programs, {:?}", report.findings.len(), begun.elapsed().as_secs_f32(), report.programs, report.error);
        for finding in &report.findings {
            println!("{:?} {:?}: {}\n    {}\n    {}\n    {:?}\n    {:?}", finding.level, finding.area, finding.title, finding.what, finding.advice, finding.facts, finding.steps.iter().map(|step| step.words.as_str()).collect::<Vec<_>>());
            assert!(!finding.title.is_empty() && !finding.what.is_empty());
            assert!(finding.level == Level::Good || finding.level == Level::Info || !finding.advice.is_empty());
        }
    }
}
