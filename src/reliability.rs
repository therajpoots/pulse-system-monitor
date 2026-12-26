//! What went wrong on this PC: blue screens, cut-offs, driver resets, hardware errors, full
//! memory, crashed programs and failed updates, taken from Windows' own log and put into plain
//! words. The log is read when the page is opened; for new entries Windows wakes Pulse up.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::alerts::{self, Level};
use crate::engine::{self, Services};
use crate::sources::eventlog::{self, Raw, Want};
use crate::sources::win;
use crate::when;
use crate::widgets::{fmt_bytes, fmt_duration};

pub const DAYS: f64 = 30.0;
const DAY_S: f64 = 86_400.0;
/// Newest entries that are looked at.
const MOST: usize = 4000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Lane {
    Windows,
    Graphics,
    Hardware,
    Drives,
    Memory,
    Network,
    Programs,
    Updates,
}

impl Lane {
    pub const ALL: [Lane; 8] = [Lane::Windows, Lane::Graphics, Lane::Hardware, Lane::Drives, Lane::Memory, Lane::Network, Lane::Programs, Lane::Updates];

    pub fn label(self) -> &'static str {
        match self {
            Lane::Windows => "Windows",
            Lane::Graphics => "Graphics",
            Lane::Hardware => "Hardware",
            Lane::Drives => "Drives",
            Lane::Memory => "Memory",
            Lane::Network => "Network",
            Lane::Programs => "Programs",
            Lane::Updates => "Updates",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Incident {
    pub t: f64,
    pub lane: Lane,
    pub level: Level,
    pub title: String,
    /// What it means.
    pub what: String,
    /// What can be done about it.
    pub advice: String,
    pub facts: Vec<(&'static str, String)>,
    /// Log and number of the entry, to look up Windows' own words.
    pub entry: Option<(&'static str, u64)>,
    /// Who wrote it and under which number, the words to search the web for.
    pub origin: String,
    /// So many of the same within a minute.
    pub times: u32,
    /// Belongs to normal life: a start, a shutdown, an installed update.
    pub ordinary: bool,
}

/// A time in which the PC was off or asleep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Away {
    pub from: f64,
    pub to: f64,
    pub asleep: bool,
}

#[derive(Default)]
pub struct Report {
    pub read_at: f64,
    /// The log knows nothing before this moment.
    pub since: f64,
    /// Newest first.
    pub incidents: Vec<Incident>,
    pub away: Vec<Away>,
    pub error: Option<String>,
}

impl Report {
    /// The last event that interrupted the user's work: the PC, its graphics, a drive or memory.
    pub fn last_trouble(&self) -> Option<&Incident> {
        self.incidents.iter().find(|i| i.level == Level::Bad)
    }
}

const fn want(source: &'static str, ids: &'static [u32]) -> Want {
    Want { source, ids, also: "" }
}

const DRIVE_DRIVERS: [&str; 8] = ["stornvme", "storahci", "iaStorAC", "iaStorAVC", "iaStorVD", "iaStorA", "iaStorV", "secnvme"];
const GPU_DRIVERS: [&str; 7] = ["nvlddmkm", "amdkmdag", "amdwddmg", "amdkmdap", "igfx", "igfxn", "igfxnd"];

/// Entries that tell of trouble by themselves; Windows also reports them while Pulse runs.
fn trouble() -> Vec<Want> {
    let mut wants = vec![
        want("Display", &[4101]),
        want("Microsoft-Windows-WHEA-Logger", &[]),
        want("disk", &[7, 11, 15, 51, 52, 153, 154, 157]),
        want("Ntfs", &[55, 140]),
        want("Microsoft-Windows-Ntfs", &[55, 140]),
        want("Microsoft-Windows-Kernel-Processor-Power", &[37]),
        want("Microsoft-Windows-Resource-Exhaustion-Detector", &[2004]),
        want("Microsoft-Windows-NDIS", &[10400]),
    ];
    wants.extend(GPU_DRIVERS.map(|name| want(name, &[])));
    wants.extend(DRIVE_DRIVERS.map(|name| want(name, &[11, 129])));
    wants
}

/// Reads the log of the last 30 days; takes about half a second.
pub fn read(now: f64, utc_offset: i64) -> Report {
    let mut wants = trouble();
    wants.extend([
        want("Microsoft-Windows-Kernel-Power", &[41, 506, 507]),
        want("Microsoft-Windows-Power-Troubleshooter", &[1]),
        want("Microsoft-Windows-Kernel-General", &[12, 13]),
        want("EventLog", &[6008]),
        want("Microsoft-Windows-WER-SystemErrorReporting", &[1001]),
        want("User32", &[1074]),
        want("volmgr", &[161]),
        want("Microsoft-Windows-WindowsUpdateClient", &[19, 20]),
        want("Service Control Manager", &[7031, 7034]),
    ]);
    let programs = [
        want("Application Error", &[1000]),
        want("Application Hang", &[1002]),
        Want { source: "Windows Error Reporting", ids: &[1001], also: " and EventData[Data='LiveKernelEvent']" },
    ];
    let system = eventlog::read("System", &wants, DAYS * DAY_S, MOST);
    let application = eventlog::read("Application", &programs, DAYS * DAY_S, MOST);
    let error = system.as_ref().err().or(application.as_ref().err()).cloned();
    let (incidents, away) = assemble(system.unwrap_or_default(), application.unwrap_or_default(), utc_offset);
    Report { read_at: now, since: eventlog::oldest("System").unwrap_or(now - DAYS * DAY_S), incidents, away, error }
}

// ---- one entry at a time ----------------------------------------------------------------------

/// Name, meaning and advice for the codes of a blue screen.
fn stop_code(code: u64) -> (&'static str, &'static str, &'static str) {
    const DRIVER: &str = "A driver did something it must not do.";
    const DRIVER_ADVICE: &str = "Think of what was installed or updated last: graphics, network and antivirus drivers first. If the code changes from time to time, test the memory.";
    const MEMORY: &str = "Windows found damaged data in memory.";
    const MEMORY_ADVICE: &str = "Test the memory (Windows Memory Diagnostic, better MemTest86), undo overclocks and XMP, then update the drivers.";
    const GPU: &str = "The graphics driver hung and could not be restarted.";
    const GPU_ADVICE: &str = "Install a fresh graphics driver, undo overclocks, look at the GPU temperature just before. During AI work one very long GPU step can trigger it as well.";
    match code {
        0x0A => ("IRQL_NOT_LESS_OR_EQUAL", DRIVER, DRIVER_ADVICE),
        0x1A => ("MEMORY_MANAGEMENT", MEMORY, MEMORY_ADVICE),
        0x1E => ("KMODE_EXCEPTION_NOT_HANDLED", DRIVER, DRIVER_ADVICE),
        0x24 => ("NTFS_FILE_SYSTEM", "The file system on a drive is damaged or the drive failed to answer.", "Run chkdsk /scan, look at the health of the drive and make a backup."),
        0x3B => ("SYSTEM_SERVICE_EXCEPTION", DRIVER, DRIVER_ADVICE),
        0x50 => ("PAGE_FAULT_IN_NONPAGED_AREA", MEMORY, MEMORY_ADVICE),
        0x7A => ("KERNEL_DATA_INPAGE_ERROR", "Windows could not read its own data back from the drive.", "Check the drive's health and its cable or slot; make a backup first."),
        0x7B => ("INACCESSIBLE_BOOT_DEVICE", "Windows could not reach the drive it starts from.", "Check the storage mode in the BIOS (AHCI, RAID, VMD) and the drive itself."),
        0x7E | 0x1000_007E => ("SYSTEM_THREAD_EXCEPTION_NOT_HANDLED", DRIVER, DRIVER_ADVICE),
        0x7F => ("UNEXPECTED_KERNEL_MODE_TRAP", "The processor ran into an error Windows could not handle.", MEMORY_ADVICE),
        0x9F => ("DRIVER_POWER_STATE_FAILURE", "A device did not wake up or go to sleep in time.", "Update chipset, network and graphics drivers; as a stopgap switch off sleep for the device in Device Manager."),
        0xA0 => ("INTERNAL_POWER_ERROR", "Sleep or hibernation went wrong.", "Update BIOS and chipset drivers; there must be free space on C: for hibernation."),
        0xBE => ("ATTEMPTED_WRITE_TO_READONLY_MEMORY", DRIVER, DRIVER_ADVICE),
        0xC2 => ("BAD_POOL_CALLER", DRIVER, DRIVER_ADVICE),
        0xC4 => ("DRIVER_VERIFIER_DETECTED_VIOLATION", "Driver Verifier is switched on and caught a driver.", "Switch it off with verifier /reset when you no longer need the test."),
        0xC5 => ("DRIVER_CORRUPTED_EXPOOL", DRIVER, DRIVER_ADVICE),
        0xD1 => ("DRIVER_IRQL_NOT_LESS_OR_EQUAL", DRIVER, DRIVER_ADVICE),
        0xE2 => ("MANUALLY_INITIATED_CRASH", "Somebody started this crash on purpose with the keyboard or a tool.", ""),
        0xEF => ("CRITICAL_PROCESS_DIED", "A part of Windows that must never end was ended.", "Run sfc /scannow and look at the health of the Windows drive."),
        0xF4 => ("CRITICAL_OBJECT_TERMINATION", "A part of Windows that must never end was ended.", "Look at the health and the connection of the Windows drive."),
        0xFC => ("ATTEMPTED_EXECUTE_OF_NOEXECUTE_MEMORY", DRIVER, DRIVER_ADVICE),
        0xFE => ("BUGCODE_USB_DRIVER", "The USB driver ran into an error.", "Unplug hubs, docks and older USB devices, update the chipset driver."),
        0x101 => ("CLOCK_WATCHDOG_TIMEOUT", "One processor core stopped answering.", "Undo overclocks and undervolts, update the BIOS, look at the processor temperature."),
        0x109 => ("CRITICAL_STRUCTURE_CORRUPTION", MEMORY, MEMORY_ADVICE),
        0x113 => ("VIDEO_DXGKRNL_FATAL_ERROR", GPU, GPU_ADVICE),
        0x116 => ("VIDEO_TDR_FAILURE", GPU, GPU_ADVICE),
        0x117 => ("VIDEO_TDR_TIMEOUT_DETECTED", GPU, GPU_ADVICE),
        0x119 => ("VIDEO_SCHEDULER_INTERNAL_ERROR", GPU, GPU_ADVICE),
        0x124 => ("WHEA_UNCORRECTABLE_ERROR", "The hardware reported an error it could not correct.", "Undo overclocks and undervolts, update the BIOS, check temperatures and the power supply, test the memory."),
        0x133 => ("DPC_WATCHDOG_VIOLATION", "A driver kept the processor busy for too long.", "Update the drivers of storage, network and graphics and the firmware of the SSD."),
        0x139 => ("KERNEL_SECURITY_CHECK_FAILURE", MEMORY, MEMORY_ADVICE),
        0x13A => ("KERNEL_MODE_HEAP_CORRUPTION", DRIVER, DRIVER_ADVICE),
        0x144 => ("BUGCODE_USB3_DRIVER", "The USB driver ran into an error.", "Unplug hubs, docks and older USB devices, update the chipset driver."),
        0x14F => ("PDC_WATCHDOG_TIMEOUT", "Sleep or wake-up took too long.", "Update BIOS, chipset and network drivers."),
        0x154 => ("UNEXPECTED_STORE_EXCEPTION", "The compressed memory of Windows could not be read back.", "Look at the health of the drive and test the memory."),
        _ => ("", "Windows stopped to protect your data.", "Search for the code together with your PC model."),
    }
}

/// "\Device\Harddisk1\DR1" -> "Disk 1"
fn drive_name(device: &str) -> String {
    let digits: String = device.split("Harddisk").nth(1).unwrap_or_default().chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        device.trim_start_matches("\\Device\\").to_owned()
    } else {
        format!("Disk {digits}")
    }
}

pub(crate) fn exception(code: u64) -> &'static str {
    match code {
        0xC000_0005 => "it used memory that is not its own",
        0xC000_0374 => "it damaged its own memory",
        0xC000_0409 | 0xC000_0602 => "it stopped itself after a serious internal error",
        0xC000_00FD => "it ran out of stack, usually endless recursion",
        0xC000_001D => "it used an instruction this processor does not have",
        0xC000_0094 => "it divided by zero",
        0xC000_0017 => "it ran out of memory",
        0xC000_0135 | 0xC000_0142 => "a library it needs is missing or did not start",
        0xC000_0006 => "its file could not be read from the drive any more",
        0xC000_027B => "a Windows app gave up after an error",
        0xE043_4352 => "an unhandled .NET error",
        0xE06D_7363 => "an unhandled C++ error",
        0x8000_0003 => "it hit a breakpoint left in the program",
        _ => "",
    }
}

/// "Microsoft-Windows-Kernel-Power" 41 -> "Kernel-Power 41"
fn origin(raw: &Raw) -> String {
    format!("{} {}", raw.source.trim_start_matches("Microsoft-Windows-"), raw.id)
}

fn without_exe(name: &str) -> &str {
    name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name)
}

/// The incident behind an entry that speaks for itself.
fn single(raw: &Raw) -> Option<Incident> {
    let log = if matches!(raw.source.as_str(), "Application Error" | "Application Hang" | "Windows Error Reporting") { "Application" } else { "System" };
    let new = |lane: Lane, level: Level, title: String, what: &str, advice: &str| Incident {
        t: raw.t,
        lane,
        level,
        title,
        what: what.to_owned(),
        advice: advice.to_owned(),
        facts: Vec::new(),
        entry: Some((log, raw.record)),
        origin: origin(raw),
        times: 1,
        ordinary: false,
    };
    let source = raw.source.as_str();
    let found = match (source, raw.id) {
        ("Display", 4101) => driver_reset(new, raw.at(0)),
        (s, _) if GPU_DRIVERS.contains(&s) => {
            let text = raw.data.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join(" ");
            let lower = text.to_ascii_lowercase();
            if raw.level >= 4 {
                return None;
            }
            if lower.contains("tdr") || lower.contains("has recovered") {
                driver_reset(new, s)
            } else if lower.contains("fallen off the bus") || lower.contains("lost") && lower.contains("gpu") {
                let mut i = new(
                    Lane::Graphics,
                    Level::Bad,
                    "The graphics card dropped off".to_owned(),
                    "The card stopped answering on its PCI Express link. Everything that used it ends.",
                    "Look at power supply, heat and the seat of the card; on a laptop update the BIOS and the driver.",
                );
                i.facts.push(("Driver", s.to_owned()));
                i
            } else {
                let cuda = lower.contains("uvmlite");
                let mut i = new(
                    Lane::Graphics,
                    Level::Warn,
                    if s == "nvlddmkm" { "NVIDIA driver reported an error".to_owned() } else { format!("Graphics driver reported an error ({s})") },
                    if cuda {
                        "It comes from the part of the driver that runs CUDA programs: usually a program made a wrong memory access on the GPU or was ended in the middle of its work. The card and Windows went on."
                    } else {
                        "The driver noticed a problem on the GPU and wrote it down. Windows went on."
                    },
                    "Single ones are harmless. If a training dies at the same moment, look at its last error message; if it happens with several programs, try another driver version.",
                );
                i.facts.push(("Driver", s.to_owned()));
                if !text.trim().is_empty() {
                    i.facts.push(("Message", text));
                }
                i
            }
        }
        ("Microsoft-Windows-WHEA-Logger", id) => {
            if raw.level >= 4 || raw.level == 0 {
                return None;
            }
            let corrected = raw.level == 3;
            let (part, advice) = match id {
                16 | 17 => ("on a PCI Express link (graphics card, SSD or network chip)", "Many per day: update BIOS, chipset driver and SSD firmware; in a desktop reseat the card."),
                18 | 19 => ("in the processor or its cache", "If it repeats: undo overclocks and undervolts, update the BIOS, look at the temperature."),
                46 | 47 => ("in the memory", "Test the memory; one of the modules may be failing."),
                _ => ("in the hardware", "Undo overclocks and undervolts, update the BIOS, check temperatures and test the memory."),
            };
            let mut i = if corrected {
                new(Lane::Hardware, Level::Warn, "Hardware error, corrected".to_owned(), &format!("An error {part} was found and repaired. Nothing was lost."), advice)
            } else {
                new(Lane::Hardware, Level::Bad, "Hardware error".to_owned(), &format!("An error {part} could not be repaired. Windows usually stops when this happens."), advice)
            };
            for (name, label) in [("ErrorSource", "Error source"), ("ApicId", "Processor thread"), ("MCABank", "Machine check bank"), ("PrimaryDeviceName", "Device"), ("DeviceId", "Device")] {
                if !raw.get(name).is_empty() {
                    i.facts.push((label, raw.get(name).to_owned()));
                }
            }
            i
        }
        ("disk", id) => {
            let name = drive_name(raw.at(0));
            let (level, title, what, advice) = match id {
                7 => (Level::Bad, "Bad block on a drive", "A place on the drive cannot be read any more.", "Make a backup now and look at the drive's health in the Storage tab."),
                52 => (Level::Bad, "A drive expects to fail", "The drive itself says that it will fail soon.", "Make a backup today and replace it."),
                154 => (Level::Bad, "Hardware error on a drive", "A read or write failed because of the drive's hardware.", "Make a backup and check the cable, the slot and the drive's health."),
                157 => (Level::Warn, "A drive was pulled out", "The drive disappeared while Windows was using it: unplugged, or a loose cable.", "Eject USB drives before you unplug them. For a built-in drive check cable and slot."),
                153 => (Level::Warn, "A drive answered too late", "A read or write had to be repeated.", "Now and then is harmless. Often: cable, slot, firmware or a drive that is wearing out."),
                51 => (Level::Warn, "Error while writing to a drive", "Windows could not write to the drive at that moment. With USB sticks this is usually an early unplugging.", "For a built-in drive look at its health in the Storage tab."),
                15 => (Level::Warn, "A drive was not ready", "The drive did not accept commands yet.", ""),
                _ => (Level::Warn, "Drive controller error", "The connection to the drive reported an error.", "Check cable and slot, another USB port, or the driver of the controller."),
            };
            let mut i = new(Lane::Drives, level, title.to_owned(), what, advice);
            i.facts.push(("Drive", name));
            i
        }
        (s, 11 | 129) if DRIVE_DRIVERS.contains(&s) => {
            let mut i = new(
                Lane::Drives,
                Level::Bad,
                "A drive hung and was reset".to_owned(),
                "The drive did not answer for a long time, so Windows restarted the connection. Everything waits meanwhile.",
                "Update the SSD's firmware and the storage driver, look at its temperature and health. For NVMe drives a stricter power plan can cause it too.",
            );
            i.facts.push(("Driver", s.to_owned()));
            i
        }
        ("Ntfs" | "Microsoft-Windows-Ntfs", 55) => new(Lane::Drives, Level::Bad, "The file system is damaged".to_owned(), "Windows found a contradiction in the list of files on a drive.", "Run chkdsk /scan for the drive and look at its health."),
        ("Ntfs" | "Microsoft-Windows-Ntfs", 140) => new(Lane::Drives, Level::Warn, "Data could not be written".to_owned(), "Windows could not finish writing to a drive; with USB sticks this is usually an early unplugging.", "Eject USB drives before you unplug them."),
        ("Microsoft-Windows-Kernel-Processor-Power", 37) => {
            let seconds = raw.data.iter().map(|(name, text)| if name.contains("Duration") || name.contains("Seconds") { eventlog::number(text) } else { 0 }).max().unwrap_or(0);
            let mut i = new(
                Lane::Hardware,
                Level::Warn,
                "The firmware slowed the processor down".to_owned(),
                "Not Windows but the PC itself limited the speed: heat, a weak charger or its power limit.",
                "Use the original charger, clean the air vents and compare with the processor temperature of that time.",
            );
            if seconds > 0 {
                i.facts.push(("For", fmt_duration(seconds as f64)));
            }
            i
        }
        ("Microsoft-Windows-Resource-Exhaustion-Detector", 2004) => {
            let mut i = new(
                Lane::Memory,
                Level::Bad,
                "Windows ran out of memory".to_owned(),
                "Everything Windows can hand out, RAM and page file together, was taken. Programs fail or crash at such a moment.",
                "Close one of the big programs, use fewer data-loader workers in a training, or allow Windows a larger page file.",
            );
            let (charge, limit) = (raw.number("SystemCommitCharge"), raw.number("SystemCommitLimit"));
            if limit > 0 {
                i.facts.push(("In use", format!("{} of {}", fmt_bytes(charge), fmt_bytes(limit))));
            }
            for n in 1..=3 {
                let (name, bytes) = (raw.get(&format!("Process_{n}/Name")), raw.number(&format!("Process_{n}/CommitCharge")));
                if !name.is_empty() && bytes > 0 {
                    i.facts.push((["Biggest", "Second", "Third"][n - 1], format!("{} {}", without_exe(name), fmt_bytes(bytes))));
                }
            }
            i
        }
        ("Microsoft-Windows-NDIS", 10400) => {
            let mut i = new(
                Lane::Network,
                Level::Info,
                "A network adapter was restarted".to_owned(),
                "Its driver started over, so the connection was gone for a moment.",
                "Now and then is harmless. Often: update the network driver, or switch off its power saving.",
            );
            i.facts.push(("Adapter", raw.get("AdapterName").to_owned()));
            i
        }
        ("Service Control Manager", 7031 | 7034) => {
            let mut i = new(Lane::Programs, Level::Info, format!("Service stopped: {}", raw.at(0)), "A background service ended unexpectedly. Windows usually starts it again by itself.", "");
            i.facts.push(("Times so far", raw.at(1).to_owned()));
            i
        }
        ("Application Error", 1000) => {
            // older versions of Windows give the values without names, in the same order
            let value = |name: &str, place: usize| if raw.get(name).is_empty() { raw.at(place).to_owned() } else { raw.get(name).to_owned() };
            let (app, module) = (value("AppName", 0), value("ModuleName", 3));
            let code = u64::from_str_radix(value("ExceptionCode", 6).trim_start_matches("0x"), 16).unwrap_or(0);
            let meaning = exception(code);
            let own = module.is_empty() || module.eq_ignore_ascii_case(&app);
            let mut what = if meaning.is_empty() { "The program crashed.".to_owned() } else { format!("The program crashed: {meaning}.") };
            if !own {
                what += &format!(" It happened inside {module}.");
            }
            let mut i = new(Lane::Programs, Level::Warn, format!("{} crashed", without_exe(&app)), &what, "If it repeats, update or reinstall the program.");
            i.facts.push(("Code", format!("0x{code:08X}")));
            i.facts.push(("Program", value("AppPath", 10)));
            if !own {
                i.facts.push(("Module", value("ModulePath", 11)));
            }
            i
        }
        ("Application Hang", 1002) => {
            let app = if raw.get("AppName").is_empty() { raw.at(0) } else { raw.get("AppName") };
            new(Lane::Programs, Level::Info, format!("{} stopped answering", without_exe(app)), "The window did not react any more and was closed.", "")
        }
        ("Windows Error Reporting", 1001) => live_dump(new, raw)?,
        ("Microsoft-Windows-WindowsUpdateClient", 19 | 20) => update(new, raw)?,
        _ => return None,
    };
    Some(found)
}

fn driver_reset(new: impl Fn(Lane, Level, String, &str, &str) -> Incident, driver: &str) -> Incident {
    let mut i = new(
        Lane::Graphics,
        Level::Bad,
        "The graphics driver hung and was restarted".to_owned(),
        "The GPU did not answer for two seconds, so Windows restarted its driver. Games and AI jobs that were using it usually end.",
        "If it comes back: undo overclocks, look at the GPU temperature just before, try another driver version. A single very long GPU step can cause it as well.",
    );
    i.facts.push(("Driver", driver.to_owned()));
    i
}

/// A problem deep in Windows that it survived: it saved a memory picture and went on.
fn live_dump(new: impl Fn(Lane, Level, String, &str, &str) -> Incident, raw: &Raw) -> Option<Incident> {
    let code = u64::from_str_radix(raw.get("P1"), 16).ok()?;
    let mut i = match code {
        0x117 | 0x141 | 0x142 | 0x187 | 0x193 | 0x1A8 | 0x1B0 | 0x1B8 => driver_reset(new, "Windows graphics system"),
        0x156 | 0x15E => new(Lane::Network, Level::Info, "A network driver ran into a problem".to_owned(), "Windows noticed it, saved a report and went on.", "Update the driver of the network adapter if your connection drops from time to time."),
        0x144 | 0x1A5 | 0x1A6 | 0x1D4 | 0x198 => new(Lane::Hardware, Level::Info, "A USB or Bluetooth driver ran into a problem".to_owned(), "Windows noticed it, saved a report and went on.", "Think of hubs, docks and adapters; update the chipset driver."),
        _ => new(Lane::Windows, Level::Info, "Windows recovered from an internal problem".to_owned(), "It saved a report and went on.", ""),
    };
    i.facts.insert(0, ("Code", format!("0x{code:X}")));
    if let Some(dump) = dump_file(raw) {
        i.facts.push(("Report", dump.to_owned()));
    }
    Some(i)
}

fn dump_file(raw: &Raw) -> Option<&str> {
    raw.get("AttachedFiles").lines().map(|line| line.trim().trim_start_matches("\\\\?\\")).find(|line| line.ends_with(".dmp"))
}

/// The moment in a name like "NDIS-20261123-1855.dmp" (local time).
fn dump_time(path: &str, utc_offset: i64) -> Option<f64> {
    let name = path.rsplit('\\').next()?.strip_suffix(".dmp")?;
    let mut parts = name.rsplit('-');
    let (clock, date) = (parts.next()?, parts.next()?);
    let digits = |s: &str, from: usize, to: usize| s.get(from..to).and_then(|d| d.parse::<u32>().ok());
    (clock.len() >= 4 && date.len() == 8).then_some(())?;
    let seconds = digits(clock, 0, 2)? as f64 * 3600.0 + digits(clock, 2, 4)? as f64 * 60.0;
    Some(when::unix(digits(date, 0, 4)? as i64, digits(date, 4, 6)?, digits(date, 6, 8)?, seconds, utc_offset))
}

fn update(new: impl Fn(Lane, Level, String, &str, &str) -> Incident, raw: &Raw) -> Option<Incident> {
    let title = raw.get("updateTitle");
    // virus definitions and store apps come several times a day and never explain a fault
    let store_app = title.split_once('-').is_some_and(|(id, _)| id.len() == 12 && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
    if title.is_empty() || store_app || title.contains("Security Intelligence Update") || title.contains("Definition Update") {
        return None;
    }
    if raw.id == 19 {
        let mut i = new(Lane::Updates, Level::Info, format!("Installed: {title}"), "Windows Update installed this.", "If trouble started right after it, this is the first suspect. Drivers can be rolled back in Device Manager.");
        i.ordinary = true;
        return Some(i);
    }
    let code = raw.number("errorCode");
    let advice = match code {
        0x800F_0831 | 0x8007_3712 | 0x800F_081F | 0x800F_0922 => "Windows' own store of parts has a gap. In a terminal as administrator: DISM /Online /Cleanup-Image /RestoreHealth, then sfc /scannow, then try the update again.",
        0x8007_0070 => "There is not enough free space on the Windows drive. The Clean tab shows what can go.",
        0x8024_0017 => "The update does not fit this PC. Windows normally stops offering it.",
        _ => "Restart the PC and try again; if it keeps failing, search for the code together with the KB number.",
    };
    let mut i = new(Lane::Updates, Level::Warn, format!("Failed: {title}"), "Windows Update could not install this.", advice);
    i.facts.push(("Code", format!("0x{code:08X}")));
    Some(i)
}

// ---- the whole log -------------------------------------------------------------------------------

const POWER: &str = "Microsoft-Windows-Kernel-Power";
const KERNEL: &str = "Microsoft-Windows-Kernel-General";

/// What Windows wrote down after a session that ended without a shutdown.
struct Cut<'a> {
    noticed: f64,
    /// Kernel-Power 41, EventLog 6008 and the note about the saved blue screen.
    parts: [Option<&'a Raw>; 3],
}

/// Entries of the same case are written within this time after the start.
const SAME_START_S: f64 = 1800.0;

fn cuts(system: &[Raw]) -> Vec<Cut<'_>> {
    let mut found: Vec<Cut> = Vec::new();
    for raw in system {
        let part = match (raw.source.as_str(), raw.id) {
            (POWER, 41) => 0,
            ("EventLog", 6008) => 1,
            ("Microsoft-Windows-WER-SystemErrorReporting", 1001) => 2,
            _ => continue,
        };
        match found.last_mut().filter(|c| raw.t - c.noticed < SAME_START_S && c.parts[part].is_none()) {
            Some(cut) => cut.parts[part] = Some(raw),
            None => {
                let mut parts = [None; 3];
                parts[part] = Some(raw);
                found.push(Cut { noticed: raw.t, parts });
            }
        }
    }
    found
}

/// Bytes 16 to 31 of entry 6008 hold the last moment the log was alive, in UTC.
fn last_life(raw: &Raw) -> Option<f64> {
    let word = |i: usize| raw.binary.get(16 + i * 2..18 + i * 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32);
    let (year, month, day) = (word(0)?, word(1)?, word(3)?);
    let seconds = word(4)? as f64 * 3600.0 + word(5)? as f64 * 60.0 + word(6)? as f64;
    ((2000..2200).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)).then(|| when::unix(year as i64, month, day, seconds, 0))
}

impl Cut<'_> {
    fn last_life(&self, started: f64) -> Option<f64> {
        self.parts[1].and_then(last_life).filter(|t| *t <= started + 1.0)
    }

    /// `started` is the start of Windows after it, `no_dump` whether saving a crash report failed.
    fn incident(&self, started: f64, no_dump: bool, utc_offset: i64) -> Incident {
        let [power, unexpected, dump] = self.parts;
        let last = self.last_life(started);
        // "0x00000116 (0xffff…, …)"
        let from_note = || dump.map(|r| eventlog::number(r.at(0).split_whitespace().next().unwrap_or_default()));
        let code = power.map(|r| r.number("BugcheckCode")).filter(|c| *c != 0).or_else(from_note).filter(|c| *c != 0);
        let flag = |name: &str| power.is_some_and(|r| r.number(name) != 0);
        let (title, what, advice) = if let Some(code) = code {
            let (name, what, advice) = stop_code(code);
            (if name.is_empty() { format!("Blue screen 0x{code:X}") } else { format!("Blue screen: {name}") }, what, advice)
        } else if flag("PowerButtonTimestamp") || flag("LongPowerButtonPressDetected") {
            (
                "Switched off with the power button".to_owned(),
                "The power button was held down until the PC went off.",
                "If the PC no longer reacted, look at what was running just before: a complete freeze leaves no other trace.",
            )
        } else if no_dump {
            (
                "Probably a blue screen".to_owned(),
                "Windows stopped and tried to save a crash report, but could not write it.",
                "Make room on the Windows drive and leave the page file switched on, then the next one leaves a report with its cause.",
            )
        } else if flag("SleepInProgress") || flag("ConnectedStandbyInProgress") {
            (
                "PC went off while it was asleep".to_owned(),
                "The power went away, or the PC hung while falling asleep or waking up.",
                "A battery that ran empty is the usual reason. If it was charged, update the BIOS and the chipset drivers.",
            )
        } else {
            (
                "PC went off without shutting down".to_owned(),
                "There was no shutdown and no blue screen: the power went away, the PC cut itself off to protect itself, or it froze and was restarted by hand.",
                "Look at heat and load just before. Check charger, battery and mains; under full GPU load a weak power supply is a common cause.",
            )
        };
        let mut facts = Vec::new();
        if let Some(code) = code {
            facts.push(("Code", format!("0x{code:X}")));
        }
        if let Some(last) = last {
            facts.push(("Last sign of life", when::date_time(last, utc_offset)));
        }
        facts.push(("Started again", when::date_time(started, utc_offset)));
        if let Some(last) = last.filter(|t| started - t > 1.0) {
            facts.push(("Off for", fmt_duration(started - last)));
        }
        if let Some(file) = dump.map(|r| r.at(1)).filter(|f| !f.is_empty()) {
            facts.push(("Report", file.to_owned()));
        }
        let entry = power.or(dump).or(unexpected);
        Incident {
            t: last.unwrap_or(started),
            lane: Lane::Windows,
            level: Level::Bad,
            title,
            what: what.to_owned(),
            advice: advice.to_owned(),
            facts,
            entry: entry.map(|r| ("System", r.record)),
            origin: entry.map(origin).unwrap_or_default(),
            times: 1,
            ordinary: false,
        }
    }
}

/// Who asked for a shutdown: "C:\Windows\System32\shutdown.exe (PC)" -> name of the program.
fn asked_by(raw: &Raw) -> String {
    let path = raw.at(0);
    let path = path.rsplit_once(" (").map(|(path, _)| path).unwrap_or(path);
    let name = without_exe(path.rsplit('\\').next().unwrap_or(path));
    match name.to_ascii_lowercase().as_str() {
        "startmenuexperiencehost" => "the Start menu".to_owned(),
        "shutdown" => "the shutdown command".to_owned(),
        "winlogon" | "logonui" => "the sign-in screen".to_owned(),
        _ => name.to_owned(),
    }
}

fn is_updater(name: &str) -> bool {
    ["mousocoreworker", "usoclient", "usocoreworker", "trustedinstaller", "tiworker", "wuauclt"].contains(&name.to_ascii_lowercase().as_str())
}

fn normal(t: f64, title: &str, what: &str, raw: &Raw) -> Incident {
    Incident {
        t,
        lane: Lane::Windows,
        level: Level::Info,
        title: title.to_owned(),
        what: what.to_owned(),
        advice: String::new(),
        facts: Vec::new(),
        entry: Some(("System", raw.record)),
        origin: origin(raw),
        times: 1,
        ordinary: true,
    }
}

fn assemble(mut system: Vec<Raw>, mut application: Vec<Raw>, utc_offset: i64) -> (Vec<Incident>, Vec<Away>) {
    system.sort_by(|a, b| a.t.total_cmp(&b.t));
    application.sort_by(|a, b| a.t.total_cmp(&b.t));
    let of = |source: &str, id: u32| system.iter().filter(|r| r.id == id && r.source == source).collect::<Vec<&Raw>>();
    let mut found: Vec<Incident> = Vec::new();

    // starts, shutdowns and what lies between them
    let start_of = |r: &Raw| when::parse_utc(r.get("StartTime")).unwrap_or(r.t);
    let stop_of = |r: &Raw| when::parse_utc(r.get("StopTime")).unwrap_or(r.t);
    let starts: Vec<f64> = of(KERNEL, 12).into_iter().map(start_of).collect();
    let requests = of("User32", 1074);
    let mut ends: Vec<f64> = Vec::new();
    for cut in cuts(&system) {
        let started = starts.iter().rev().copied().find(|s| *s <= cut.noticed + 60.0 && cut.noticed - *s < SAME_START_S).unwrap_or(cut.noticed);
        let no_dump = system.iter().any(|r| r.source == "volmgr" && (r.t - started).abs() < SAME_START_S);
        ends.extend(cut.last_life(started));
        found.push(cut.incident(started, no_dump, utc_offset));
    }
    for raw in of(KERNEL, 12) {
        found.push(normal(start_of(raw), "Windows started", "", raw));
    }
    for raw in of(KERNEL, 13) {
        let t = stop_of(raw);
        ends.push(t);
        let again = starts.iter().any(|s| (0.0..180.0).contains(&(s - t)));
        let mut i = normal(t, if again { "Windows was restarted" } else { "Windows was shut down" }, "", raw);
        let before: Vec<&&Raw> = requests.iter().filter(|r| (0.0..SAME_START_S).contains(&(t - r.t))).collect();
        if let Some(asked) = before.last() {
            i.facts.push(("Asked for by", asked_by(asked)));
            i.facts.push(("User", asked.at(6).to_owned()));
        }
        // a restart nobody asked for ends every training
        if !before.is_empty() && before.iter().all(|r| is_updater(&asked_by(r))) {
            i.title = "Windows Update restarted the PC".to_owned();
            i.what = "Windows restarted on its own to finish updates. Everything that was running ended.".to_owned();
            i.advice = "Before a long job, pause updates or set the active hours in Settings > Windows Update.".to_owned();
            (i.lane, i.level, i.ordinary) = (Lane::Updates, Level::Warn, false);
        }
        found.push(i);
    }
    let mut away: Vec<Away> = Vec::new();
    for (i, start) in starts.iter().enumerate() {
        let before = if i == 0 { f64::MIN } else { starts[i - 1] };
        if let Some(end) = ends.iter().copied().filter(|e| *e > before && e < start).max_by(f64::total_cmp) {
            away.push(Away { from: end, to: *start, asleep: false });
        }
    }
    let mut entered: Option<f64> = None;
    for raw in &system {
        match (raw.source.as_str(), raw.id) {
            (KERNEL, 12) => entered = None,
            (POWER, 506) => entered = Some(raw.t),
            (POWER, 507) => {
                if let Some(from) = entered.take().filter(|from| raw.t - from > 300.0) {
                    away.push(Away { from, to: raw.t, asleep: true });
                }
            }
            ("Microsoft-Windows-Power-Troubleshooter", 1) => {
                if let (Some(from), Some(to)) = (when::parse_utc(raw.get("SleepTime")), when::parse_utc(raw.get("WakeTime"))) {
                    away.push(Away { from, to, asleep: true });
                }
            }
            _ => {}
        }
    }
    away.retain(|a| a.to > a.from);
    away.sort_by(|a, b| a.from.total_cmp(&b.from));

    // entries that speak for themselves
    found.extend(system.iter().filter_map(single));
    let mut dumps: HashSet<&str> = HashSet::new();
    for raw in &application {
        let dump = dump_file(raw).unwrap_or_default();
        // Windows reports the same file again and again; its name tells when it was written
        if !dump.is_empty() && !dumps.insert(dump) {
            continue;
        }
        if let Some(mut i) = single(raw) {
            i.t = dump_time(dump, utc_offset).unwrap_or(i.t);
            found.push(i);
        }
    }

    // an update that got in later is no trouble any more
    let installed: HashMap<String, f64> = found.iter().filter_map(|i| i.title.strip_prefix("Installed: ").map(|title| (title.to_owned(), i.t))).collect();
    for i in found.iter_mut() {
        if i.title.strip_prefix("Failed: ").and_then(|title| installed.get(title)).is_some_and(|later| *later > i.t) {
            i.level = Level::Info;
            i.what += " A later attempt worked.";
            i.advice.clear();
        }
    }
    (merge(found), away)
}

/// Newest first, and the same again within a minute as one incident.
fn merge(mut found: Vec<Incident>) -> Vec<Incident> {
    found.sort_by(|a, b| a.t.total_cmp(&b.t));
    let mut merged: Vec<Incident> = Vec::new();
    for mut i in found {
        let same = merged.iter_mut().rev().take(20).find(|o| o.lane == i.lane && o.title == i.title && i.t - o.t < 60.0 + 10.0 * o.times as f64);
        match same {
            // several parts of Windows may tell of the same case
            Some(o) => o.times += (o.origin == i.origin) as u32,
            None => {
                i.facts.retain(|(_, text)| !text.trim().is_empty());
                merged.push(i);
            }
        }
    }
    merged.reverse();
    merged
}

/// The same trouble several times, as one line of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Places in the list of incidents, newest first.
    pub members: Vec<usize>,
    pub count: u32,
}

pub fn groups(incidents: &[Incident], shown: impl Fn(&Incident) -> bool) -> Vec<Group> {
    let mut found: Vec<Group> = Vec::new();
    let mut places: HashMap<(Lane, &str), usize> = HashMap::new();
    for (i, incident) in incidents.iter().enumerate().filter(|(_, i)| shown(i)) {
        let place = *places.entry((incident.lane, incident.title.as_str())).or_insert(found.len());
        if place == found.len() {
            found.push(Group { members: Vec::new(), count: 0 });
        }
        found[place].members.push(i);
        found[place].count += incident.times;
    }
    found
}

// ---- for the page ---------------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub report: Option<Arc<Report>>,
    pub reading: bool,
    /// Windows' own sentences: None while they are looked up, "" when there is none.
    words: HashMap<(&'static str, u64), Option<String>>,
}

pub type Hub = Arc<Mutex<State>>;

/// Something new was written since the page read the log.
static NEWS: AtomicBool = AtomicBool::new(false);

/// Reads the log on a thread of its own, unless that is going on already.
pub fn refresh(hub: &Hub, ctx: &egui::Context, utc_offset: i64) {
    let Ok(mut st) = hub.lock() else { return };
    if st.reading {
        return;
    }
    NEWS.store(false, Ordering::Relaxed);
    let (shared, ctx) = (Arc::clone(hub), ctx.clone());
    st.reading = std::thread::Builder::new()
        .name("event log".to_owned())
        .spawn(move || {
            let report = read(when::now(), utc_offset);
            if let Ok(mut st) = shared.lock() {
                st.report = Some(Arc::new(report));
                st.reading = false;
            }
            ctx.request_repaint();
        })
        .is_ok();
}

/// The page is open: read again when the list is missing, old or out of date.
pub fn keep_fresh(hub: &Hub, ctx: &egui::Context, utc_offset: i64) {
    let old = hub.lock().map(|st| st.report.as_ref().map(|r| when::now() - r.read_at > 600.0).unwrap_or(true)).unwrap_or(false);
    if old || NEWS.load(Ordering::Relaxed) {
        refresh(hub, ctx, utc_offset);
    }
}

/// What Event Viewer says about an entry: None while it is being looked up, "" for nothing.
pub fn words(hub: &Hub, ctx: &egui::Context, entry: (&'static str, u64)) -> Option<String> {
    let mut st = hub.lock().ok()?;
    if let Some(known) = st.words.get(&entry) {
        return known.clone();
    }
    st.words.insert(entry, None);
    let (hub, ctx) = (Arc::clone(hub), ctx.clone());
    let look = move || {
        let text = eventlog::words(entry.0, entry.1).unwrap_or_default();
        if let Ok(mut st) = hub.lock() {
            st.words.insert(entry, Some(text));
        }
        ctx.request_repaint();
    };
    let _ = std::thread::Builder::new().name("event text".to_owned()).spawn(look);
    None
}

// ---- while Pulse runs ---------------------------------------------------------------------------

/// The alert an incident belongs to and whether it is worth disturbing the user.
fn rule_of(i: &Incident) -> Option<(&'static str, bool)> {
    match i.lane {
        Lane::Graphics => Some(("gpu_reset", i.level == Level::Bad)),
        Lane::Hardware => Some(("hw_error", i.origin.starts_with("WHEA"))),
        Lane::Drives => Some(("drive_health", i.level != Level::Info)),
        Lane::Memory => Some(("ram", true)),
        Lane::Windows => Some(("crash", true)),
        _ => None,
    }
}

/// Tells of a crash before this start, then has Windows wake Pulse up for new trouble.
pub fn start_watching(services: &'static Services) {
    let work = move || {
        let mut known = trouble();
        known.extend([want(POWER, &[41]), want("EventLog", &[6008]), want("Microsoft-Windows-WER-SystemErrorReporting", &[1001]), want(KERNEL, &[12])]);
        let up_for = win::uptime_seconds();
        let since_start = eventlog::read("System", &known, up_for + 120.0, MOST).unwrap_or_default();
        let (incidents, _) = assemble(since_start, Vec::new(), services.utc_offset);
        let crash = incidents.iter().find(|i| i.lane == Lane::Windows && i.level == Level::Bad);
        if let Some(i) = crash.filter(|i| when::now() - i.t < 2.0 * DAY_S) {
            let told = services.alerts.lock().map(|a| a.log.iter().any(|e| e.rule == "crash" && (e.t - i.t).abs() < 2.0)).unwrap_or(true);
            if !told {
                pass_on(services, i, i.t);
            }
        }
        let said: Mutex<HashMap<String, f64>> = Mutex::new(HashMap::new());
        eventlog::watch("System", &trouble(), move |raw| {
            let Some(i) = single(&raw) else { return };
            NEWS.store(true, Ordering::Relaxed);
            let now = when::now();
            let again = said.lock().map(|mut said| said.insert(i.title.clone(), now).is_some_and(|before| now - before < 600.0)).unwrap_or(false);
            if !again {
                pass_on(services, &i, now);
            }
        });
    };
    let _ = std::thread::Builder::new().name("event watch".to_owned()).spawn(work);
}

fn pass_on(services: &Services, i: &Incident, t: f64) {
    let Some((rule, told)) = rule_of(i) else { return };
    let facts: Vec<String> = i.facts.iter().filter(|(name, _)| *name != "Program").take(3).map(|(name, text)| format!("{name}: {text}")).collect();
    let text = format!("{} {}", i.what, facts.join(", ")).trim().to_owned();
    let entry = alerts::Entry { t, rule: rule.to_owned(), level: i.level, title: i.title.clone(), text, told };
    alerts::push(&services.alerts, &engine::settings(), services.persist, entry);
    services.ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: f64 = 1_797_872_307.0;

    fn raw(source: &str, id: u32, t: f64, data: &[(&str, &str)]) -> Raw {
        let data = data.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect();
        Raw { t, source: source.to_owned(), id, record: t as u64, level: 2, data, binary: Vec::new() }
    }

    fn died(t: f64, last: &str) -> Raw {
        let digits: Vec<u8> = (0..last.len() / 2).map(|i| u8::from_str_radix(&last[i * 2..i * 2 + 2], 16).unwrap()).collect();
        Raw { binary: digits, ..raw("EventLog", 6008, t, &[]) }
    }

    #[test]
    fn a_cut_off() {
        // the entries this very PC wrote on 21 December 2026
        let last = when::unix(2026, 12, 21, 16.0 * 3600.0 + 23.0 * 60.0 + 21.0, 0);
        let start = when::parse_utc("2026-12-21T17:38:27.500000000Z").unwrap();
        let system = vec![
            died(start + 26.0, "EA070C00010015001500170015003903EA070C00010015001000170015003903DC0500003C000000"),
            raw(POWER, 41, start + 5.0, &[("BugcheckCode", "0"), ("SleepInProgress", "0"), ("ConnectedStandbyInProgress", "false")]),
            raw(KERNEL, 12, start + 1.0, &[("StartTime", "2026-12-21T17:38:27.500000000Z")]),
        ];
        let (incidents, away) = assemble(system, Vec::new(), 18_000);
        let bad: Vec<&Incident> = incidents.iter().filter(|i| i.level == Level::Bad).collect();
        assert_eq!(bad.len(), 1);
        assert_eq!((bad[0].title.as_str(), bad[0].t), ("PC went off without shutting down", last));
        assert!(bad[0].facts.iter().any(|(name, text)| *name == "Off for" && text.contains("1h 15m")), "{:?}", bad[0].facts);
        assert_eq!(away, [Away { from: last, to: start, asleep: false }]);
        assert!(incidents.iter().any(|i| i.ordinary && i.title == "Windows started" && i.t == start));
    }

    #[test]
    fn a_blue_screen_told_twice() {
        let system = vec![
            raw(KERNEL, 12, T, &[]),
            raw(POWER, 41, T + 3.0, &[("BugcheckCode", "278")]),
            raw("Microsoft-Windows-WER-SystemErrorReporting", 1001, T + 40.0, &[("param1", "0x00000116 (0xffffa1, 0x0)"), ("param2", "C:\\Windows\\MEMORY.DMP")]),
            // the next one, hours later, is known from its report only
            raw("Microsoft-Windows-WER-SystemErrorReporting", 1001, T + 9000.0, &[("param1", "0x0000001a (0x1)")]),
        ];
        let (incidents, _) = assemble(system, Vec::new(), 0);
        let titles: Vec<&str> = incidents.iter().filter(|i| i.level == Level::Bad).map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Blue screen: MEMORY_MANAGEMENT", "Blue screen: VIDEO_TDR_FAILURE"]);
        assert!(incidents.iter().any(|i| i.facts.contains(&("Report", "C:\\Windows\\MEMORY.DMP".to_owned()))));
    }

    #[test]
    fn who_restarted_the_pc() {
        let asked = |t: f64, by: &str| raw("User32", 1074, t, &[("param1", by), ("param2", ""), ("param3", ""), ("param4", ""), ("param5", "restart"), ("param6", ""), ("param7", "PC\\Me")]);
        let system = vec![
            asked(T, "C:\\Windows\\explorer.exe (PC)"),
            asked(T + 5.0, "C:\\Windows\\servicing\\TrustedInstaller.exe (PC)"),
            raw(KERNEL, 13, T + 20.0, &[]),
            raw(KERNEL, 12, T + 60.0, &[]),
            asked(T + 7000.0, "C:\\Windows\\System32\\MoUsoCoreWorker.exe (PC)"),
            raw(KERNEL, 13, T + 7020.0, &[]),
            raw(KERNEL, 12, T + 7060.0, &[]),
        ];
        let (incidents, away) = assemble(system, Vec::new(), 0);
        let told: Vec<(&str, bool)> = incidents.iter().map(|i| (i.title.as_str(), i.ordinary)).collect();
        assert_eq!(told, [("Windows started", true), ("Windows Update restarted the PC", false), ("Windows started", true), ("Windows was restarted", true)]);
        assert_eq!(away.len(), 2);
    }

    #[test]
    fn the_same_again_is_one_incident() {
        let gpu = |t: f64| raw("nvlddmkm", 153, t, &[("", "\\Device\\UVMLiteController0x1"), ("", "Error occurred on GPUID: 100")]);
        let mut system: Vec<Raw> = (0..12).map(|i| gpu(T + i as f64 * 9.0)).collect();
        // two parts of Windows tell of the same restart
        system.push(raw("Display", 4101, T + 500.0, &[("", "nvlddmkm")]));
        system.push(raw("nvlddmkm", 14, T + 500.4, &[("", "TDR recovered")]));
        let picture = |t: f64| raw("Windows Error Reporting", 1001, t, &[("P1", "15e"), ("AttachedFiles", "\r\n\\\\?\\C:\\Windows\\LiveKernelReports\\NDIS\\NDIS-20261123-1855.dmp\r\n\\\\?\\C:\\x.xml")]);
        let (incidents, _) = assemble(system, vec![picture(T), picture(T + 4000.0)], 18_000);
        assert_eq!(incidents.iter().map(|i| (i.lane, i.times)).collect::<Vec<_>>(), [(Lane::Graphics, 1), (Lane::Graphics, 12), (Lane::Network, 1)]);
        assert_eq!(incidents[2].t, when::unix(2026, 11, 23, 18.0 * 3600.0 + 55.0 * 60.0, 18_000));
        assert_eq!(groups(&incidents, |i| i.lane == Lane::Graphics), [Group { members: vec![0], count: 1 }, Group { members: vec![1], count: 12 }]);
    }

    #[test]
    fn asleep_and_updates() {
        let update = |id: u32, t: f64, title: &str| raw("Microsoft-Windows-WindowsUpdateClient", id, t, &[("updateTitle", title), ("errorCode", "0x800f0831")]);
        let system = vec![
            raw(POWER, 506, T, &[]),
            raw(POWER, 507, T + 100.0, &[]),
            raw(POWER, 506, T + 1000.0, &[]),
            raw(POWER, 507, T + 8000.0, &[]),
            update(20, T + 8100.0, "KB1"),
            update(20, T + 8200.0, "KB2"),
            update(19, T + 9000.0, "KB2"),
            update(19, T + 9100.0, "9NBLGGH4NNS1-Microsoft.App"),
        ];
        let (incidents, away) = assemble(system, Vec::new(), 0);
        assert_eq!(away, [Away { from: T + 1000.0, to: T + 8000.0, asleep: true }]);
        let told: Vec<(&str, Level)> = incidents.iter().map(|i| (i.title.as_str(), i.level)).collect();
        assert_eq!(told, [("Installed: KB2", Level::Info), ("Failed: KB2", Level::Info), ("Failed: KB1", Level::Warn)]);
    }

    /// Prints what the page would show on this PC: cargo test --release this_pc -- --ignored --nocapture
    #[test]
    #[ignore]
    fn this_pc() {
        let begun = std::time::Instant::now();
        let offset = win::local_utc_offset_seconds();
        let report = read(when::now(), offset);
        println!("read in {:?}, back to {}, error {:?}", begun.elapsed(), when::date_time(report.since, offset), report.error);
        for group in groups(&report.incidents, |_| true) {
            let i = &report.incidents[group.members[0]];
            println!("{:4}x {} {:?} {:?} {}{} | {:?}", group.count, when::date_time(i.t, offset), i.lane, i.level, i.title, if i.ordinary { " (ordinary)" } else { "" }, i.facts);
        }
        println!("{} spans away", report.away.len());
        for a in report.away.iter().filter(|a| !a.asleep) {
            println!("off {} -> {}", when::date_time(a.from, offset), when::date_time(a.to, offset));
        }
        let first = report.incidents.iter().find_map(|i| i.entry).unwrap();
        println!("{:?}", eventlog::words(first.0, first.1));
    }
}
