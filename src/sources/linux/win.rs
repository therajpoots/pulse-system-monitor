//! The computer and its processes, read from `/proc` and `/sys`.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{has, names, number, read, start, told};
use crate::snapshot::{BatterySample, BatteryStatic, DriveHealth, MemModule, SmbiosInfo};

// ---- memory -------------------------------------------------------------------------------------

/// A line of `/proc/meminfo` in bytes.
fn meminfo() -> HashMap<String, u64> {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let (key, rest) = line.split_once(':')?;
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            Some((key.to_owned(), kib * 1024))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MemStatus {
    pub load_pct: u32,
    pub total: u64,
    pub available: u64,
    pub pagefile_total: u64,
    pub pagefile_available: u64,
}

pub fn memory_status() -> Option<MemStatus> {
    let info = meminfo();
    let get = |key: &str| info.get(key).copied().unwrap_or(0);
    let total = get("MemTotal");
    if total == 0 {
        return None;
    }
    let available = get("MemAvailable");
    let load_pct = ((total - available.min(total)) as f64 / total as f64 * 100.0).round() as u32;
    Some(MemStatus { load_pct, total, available, pagefile_total: get("SwapTotal"), pagefile_available: get("SwapFree") })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PerfInfo {
    pub commit_total: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    pub system_cache: u64,
    pub kernel_total: u64,
    pub kernel_paged: u64,
    pub kernel_nonpaged: u64,
    pub page_size: u64,
    pub handles: u32,
    pub processes: u32,
    pub threads: u32,
}

static PROCESSES: AtomicU32 = AtomicU32::new(0);

/// Linux hands out more memory than there is, so what programs were promised says little. What counts
/// is what is really taken of memory and swap together.
pub fn performance_info() -> Option<PerfInfo> {
    let info = meminfo();
    let get = |key: &str| info.get(key).copied().unwrap_or(0);
    let (total, swap) = (get("MemTotal"), get("SwapTotal"));
    let taken = (total - get("MemAvailable").min(total)) + (swap - get("SwapFree").min(swap));
    let threads = read("/proc/loadavg").and_then(|text| text.split_whitespace().nth(3)?.split_once('/')?.1.parse().ok()).unwrap_or(0);
    Some(PerfInfo {
        commit_total: taken,
        commit_limit: total + swap,
        commit_peak: 0,
        system_cache: get("Cached") + get("Buffers"),
        kernel_total: get("Slab") + get("KernelStack") + get("PageTables"),
        kernel_paged: get("SReclaimable"),
        kernel_nonpaged: get("SUnreclaim") + get("KernelStack") + get("PageTables"),
        page_size: page_size(),
        handles: number("/proc/sys/fs/file-nr").unwrap_or(0.0) as u32,
        processes: PROCESSES.load(Ordering::Relaxed),
        threads,
    })
}

pub fn page_size() -> u64 {
    static SIZE: OnceLock<u64> = OnceLock::new();
    *SIZE.get_or_init(|| unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64)
}

/// Ticks per second in which the kernel counts processor time.
pub fn ticks() -> f64 {
    static TICKS: OnceLock<f64> = OnceLock::new();
    *TICKS.get_or_init(|| unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64)
}

/// Gives back to the system what is free in here.
pub fn trim_memory() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}

// ---- power --------------------------------------------------------------------------------------

const SUPPLIES: &str = "/sys/class/power_supply";

#[derive(Clone, Copy, Debug, Default)]
pub struct PowerStatus {
    pub ac_online: Option<bool>,
    pub battery_present: bool,
    pub charging: bool,
    pub percent: Option<u8>,
    pub life_s: Option<u32>,
    pub battery_saver: bool,
}

/// Folder of the battery that runs the computer, not of a mouse or a headset.
pub fn battery_folder() -> Option<PathBuf> {
    names(SUPPLIES).into_iter().map(|name| Path::new(SUPPLIES).join(name)).find(|folder| {
        read(folder.join("type")).as_deref() == Some("Battery") && read(folder.join("scope")).as_deref() != Some("Device") && read(folder.join("present")).as_deref() != Some("0")
    })
}

pub fn power_status() -> Option<PowerStatus> {
    let mut mains: Option<bool> = None;
    for name in names(SUPPLIES) {
        let folder = Path::new(SUPPLIES).join(name);
        if matches!(read(folder.join("type")).as_deref(), Some("Mains" | "USB")) {
            if let Some(online) = number(folder.join("online")) {
                mains = Some(mains.unwrap_or(false) || online > 0.0);
            }
        }
    }
    let battery = battery_folder();
    let state = battery.as_ref().and_then(|folder| read(folder.join("status"))).unwrap_or_default();
    // a desktop has neither: it runs from the socket
    let ac_online = mains.or(if battery.is_none() { Some(true) } else { Some(state != "Discharging") });
    let sample = Battery::open().and_then(|b| b.status());
    let life_s = sample.as_ref().filter(|s| s.discharging).and_then(|s| {
        let (left, rate) = (s.capacity_mwh? as f64, s.rate_mw?.unsigned_abs() as f64);
        (rate > 100.0).then(|| (left / rate * 3600.0) as u32)
    });
    Some(PowerStatus {
        ac_online,
        battery_present: battery.is_some(),
        charging: state == "Charging",
        percent: battery.as_ref().and_then(|folder| number(folder.join("capacity"))).map(|p| p.clamp(0.0, 100.0) as u8),
        life_s,
        battery_saver: false,
    })
}

pub fn power_plan_name() -> Option<String> {
    read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
}

pub struct Battery {
    folder: PathBuf,
    pub info: BatteryStatic,
}

impl Battery {
    /// In mWh, also where the battery counts in ampere hours.
    fn energy(folder: &Path, what: &str) -> Option<u32> {
        if let Some(uwh) = number(folder.join(format!("energy_{what}"))) {
            return Some((uwh / 1000.0) as u32);
        }
        let volts = number(folder.join("voltage_min_design")).or_else(|| number(folder.join("voltage_now")))? / 1e6;
        number(folder.join(format!("charge_{what}"))).map(|uah| (uah / 1000.0 * volts) as u32)
    }

    pub fn open() -> Option<Self> {
        let folder = battery_folder()?;
        let text = |name: &str| read(folder.join(name)).map(|t| t.trim().to_owned()).unwrap_or_default();
        let info = BatteryStatic {
            present: true,
            name: text("model_name"),
            manufacturer: text("manufacturer"),
            chemistry: text("technology"),
            designed_mwh: Self::energy(&folder, "full_design").filter(|v| *v > 0),
            full_charged_mwh: Self::energy(&folder, "full").filter(|v| *v > 0),
            cycle_count: number(folder.join("cycle_count")).map(|c| c as u32).filter(|c| *c > 0),
            relative_units: false,
            made: Option::zip(number(folder.join("manufacture_year")), number(folder.join("manufacture_month"))).map(|(year, month)| (year as u16, month as u8)).filter(|(year, month)| *year > 2004 && (1..=12).contains(month)),
        };
        Some(Battery { folder, info })
    }

    pub fn status(&self) -> Option<BatterySample> {
        let state = read(self.folder.join("status"))?;
        let volts = number(self.folder.join("voltage_now"));
        let power = number(self.folder.join("power_now")).or_else(|| Some(number(self.folder.join("current_now"))? * volts? / 1e6));
        let (charging, discharging) = (state == "Charging", state == "Discharging");
        let rate_mw = power.map(|uw| (uw.abs() / 1000.0) as i32).map(|mw| if discharging { -mw } else if charging { mw } else { 0 });
        Some(BatterySample {
            on_ac: !discharging,
            charging,
            discharging,
            critical: false,
            capacity_mwh: Self::energy(&self.folder, "now"),
            voltage_mv: volts.map(|uv| (uv / 1000.0) as u32),
            rate_mw,
            estimated_time_s: None,
            temperature_c: number(self.folder.join("temp")).map(|t| t as f32 / 10.0),
        })
    }
}

// ---- the computer -------------------------------------------------------------------------------

/// The memory modules as the device manager has noted them down when the PC started (systemd 249 and
/// later); the tables of the firmware themselves are for root only.
fn note_modules(info: &mut SmbiosInfo, notes: &str) {
    let known: HashMap<&str, &str> = notes.lines().filter_map(|line| line.strip_prefix("E:")?.split_once('=')).collect();
    let text = |key: &str| known.get(key).map(|value| value.trim().to_owned()).unwrap_or_default();
    info.mem_slots = text("MEMORY_ARRAY_NUM_DEVICES").parse().unwrap_or(0);
    info.mem_max_capacity = text("MEMORY_ARRAY_MAX_CAPACITY").parse().unwrap_or(0);
    info.mem_error_correction = text("MEMORY_ARRAY_EC_TYPE");
    for number in 0..64 {
        let device = |key: &str| text(&format!("MEMORY_DEVICE_{number}_{key}"));
        let size_bytes: u64 = device("SIZE").parse().unwrap_or(0);
        if size_bytes == 0 {
            continue;
        }
        let millivolts = |key: &str| (device(key).parse::<f32>().unwrap_or(0.0) * 1000.0).round() as u32;
        info.memory.push(MemModule {
            locator: device("LOCATOR"),
            bank: device("BANK_LOCATOR"),
            size_bytes,
            type_name: device("TYPE"),
            form_factor: device("FORM_FACTOR"),
            speed_mts: device("SPEED_MTS").parse().unwrap_or(0),
            configured_mts: device("CONFIGURED_SPEED_MTS").parse().unwrap_or(0),
            configured_mv: millivolts("CONFIGURED_VOLTAGE"),
            min_mv: millivolts("MINIMUM_VOLTAGE"),
            max_mv: millivolts("MAXIMUM_VOLTAGE"),
            manufacturer: device("MANUFACTURER"),
            part_number: device("PART_NUMBER"),
            serial: device("SERIAL_NUMBER"),
            technology: device("MEMORY_TECHNOLOGY"),
            data_width: device("DATA_WIDTH").parse().unwrap_or(0),
            total_width: device("TOTAL_WIDTH").parse().unwrap_or(0),
            ranks: device("RANK").parse().unwrap_or(0),
        });
    }
}

/// What the firmware tells everybody.
pub fn smbios_info() -> SmbiosInfo {
    let text = |name: &str| read(format!("/sys/class/dmi/id/{name}")).map(|t| t.trim().to_owned()).unwrap_or_default();
    let mut info = SmbiosInfo {
        bios_vendor: text("bios_vendor"),
        bios_version: text("bios_version"),
        bios_date: text("bios_date"),
        sys_manufacturer: text("sys_vendor"),
        sys_product: text("product_name"),
        sys_version: text("product_version"),
        board_manufacturer: text("board_vendor"),
        board_product: text("board_name"),
        cpu_version: cpu_name(),
        ..SmbiosInfo::default()
    };
    note_modules(&mut info, &read("/run/udev/data/+dmi:id").unwrap_or_default());
    info
}

/// Name, version and build of the system.
pub struct Os {
    pub name: String,
    pub version: String,
    pub build: String,
}

pub fn os() -> Os {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let value = |key: &str| text.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim_matches('"').to_owned()).unwrap_or_default();
    let name = Some(value("NAME")).filter(|name| !name.is_empty()).unwrap_or_else(|| "Linux".to_owned());
    Os { name, version: value("VERSION_ID"), build: read("/proc/sys/kernel/osrelease").unwrap_or_default() }
}

pub fn cpu_name() -> String {
    let text = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let value = |key: &str| text.lines().find(|line| line.starts_with(key)).and_then(|line| line.split_once(':')).map(|(_, v)| v.trim().to_owned());
    value("model name").or_else(|| value("Model")).unwrap_or_default()
}

pub fn host_name() -> String {
    read("/proc/sys/kernel/hostname").unwrap_or_default()
}

/// What this PC says about where it stands: its time zone, "Asia/Karachi", and the two letters of the
/// country behind the language.
pub fn whereabouts() -> (String, String) {
    #[cfg(feature = "samples")]
    if crate::sources::demo::on() {
        return crate::sources::demo::whereabouts();
    }
    let link = || {
        let path = std::fs::read_link("/etc/localtime").ok()?;
        Some(path.to_string_lossy().split_once("zoneinfo/")?.1.to_owned())
    };
    let zone = std::env::var("TZ").ok().map(|zone| zone.trim_start_matches(':').to_owned()).filter(|zone| zone.contains('/'));
    let zone = zone.or_else(link).or_else(|| read("/etc/timezone")).unwrap_or_default();
    let language = ["LC_ALL", "LC_TIME", "LANG"].iter().find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty())).unwrap_or_default();
    let country = language.split_once('_').map(|(_, rest)| rest.chars().take_while(char::is_ascii_uppercase).collect()).unwrap_or_default();
    (zone, country)
}

/// Whether the desktop is set to light colours.
pub fn system_light_theme() -> bool {
    static SEEN: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.lock() else { return false };
    if let Some((at, light)) = *seen {
        if at.elapsed() < Duration::from_secs(20) {
            return light;
        }
    }
    let scheme = told("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]).unwrap_or_default();
    let light = if scheme.contains("dark") {
        false
    } else if scheme.contains("light") {
        true
    } else {
        let theme = told("gsettings", &["get", "org.gnome.desktop.interface", "gtk-theme"]).unwrap_or_default().to_lowercase();
        !theme.is_empty() && !theme.contains("dark")
    };
    *seen = Some((Instant::now(), light));
    light
}

pub fn uptime_seconds() -> f64 {
    number("/proc/uptime").unwrap_or(0.0)
}

/// When the kernel started, in unix time.
pub fn boot_unix() -> f64 {
    static BOOT: OnceLock<f64> = OnceLock::new();
    *BOOT.get_or_init(|| {
        let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        stat.lines().find_map(|line| line.strip_prefix("btime ")?.trim().parse().ok()).unwrap_or_else(|| crate::when::now() - uptime_seconds())
    })
}

pub fn local_utc_offset_seconds() -> i64 {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut parts: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut parts).is_null() {
            0
        } else {
            parts.tm_gmtoff
        }
    }
}

/// Without a window the words go to the terminal.
pub fn message_box(title: &str, text: &str) {
    eprintln!("{title}\n{text}");
}

pub fn pending_reboot() -> bool {
    ["/run/reboot-required", "/var/run/reboot-required"].iter().any(|file| Path::new(file).exists())
}

pub fn crash_dumps() -> (Vec<(String, f64)>, Option<f64>) {
    (Vec::new(), None)
}

/// Width and height of the first display; the rate is not told.
pub fn display_mode() -> (u32, u32, u32) {
    for name in names("/sys/class/drm") {
        let folder = format!("/sys/class/drm/{name}");
        if read(format!("{folder}/status")).as_deref() != Some("connected") {
            continue;
        }
        let size = read(format!("{folder}/modes")).and_then(|modes| {
            let (w, h) = modes.lines().next()?.split_once('x')?;
            Some((w.parse().ok()?, h.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?))
        });
        if let Some((w, h)) = size {
            return (w, h, 0);
        }
    }
    (1920, 1080, 0)
}

// ---- drives -------------------------------------------------------------------------------------

/// The real drives, in the order their numbers count.
pub fn drives() -> Vec<String> {
    let real = |name: &String| {
        let made = ["loop", "ram", "zram", "dm-", "md", "sr", "fd", "nbd"];
        !made.iter().any(|start| name.starts_with(start)) && number(format!("/sys/block/{name}/size")).unwrap_or(0.0) > 0.0
    };
    names("/sys/block").into_iter().filter(real).collect()
}

/// Reads a sensor that hangs below a device.
fn sensor(device: &str, what: &str) -> Option<f32> {
    for folder in [format!("{device}/hwmon"), device.to_owned()] {
        for name in names(&folder).iter().filter(|name| name.starts_with("hwmon")) {
            if let Some(value) = number(format!("{folder}/{name}/{what}")) {
                return Some(value as f32 / 1000.0);
            }
        }
    }
    None
}

pub fn drive_health(index: u32) -> Option<DriveHealth> {
    let name = drives().into_iter().nth(index as usize)?;
    let device = format!("/sys/block/{name}/device");
    let text = |file: &str| read(format!("{device}/{file}")).map(|t| t.trim().to_owned()).unwrap_or_default();
    let real = std::fs::canonicalize(&device).map(|p| p.display().to_string()).unwrap_or_default();
    let bus_type = if name.starts_with("nvme") {
        "NVMe"
    } else if name.starts_with("mmc") {
        "SD / eMMC"
    } else if real.contains("/usb") {
        "USB"
    } else if real.contains("/ata") {
        "SATA"
    } else if real.contains("virtio") || real.contains("vmbus") {
        "virtual"
    } else {
        "SCSI"
    };
    let limit = |what: &str| sensor(&device, what).filter(|t| (30.0..150.0).contains(t));
    Some(DriveHealth {
        index,
        model: Some(text("model")).filter(|m| !m.is_empty()).unwrap_or(name),
        serial: text("serial"),
        firmware: Some(text("firmware_rev")).filter(|m| !m.is_empty()).unwrap_or_else(|| text("rev")),
        bus_type: bus_type.to_owned(),
        temperature_c: sensor(&device, "temp1_input").filter(|t| *t > 0.0),
        warning_temp_c: limit("temp1_max"),
        critical_temp_c: limit("temp1_crit"),
        // what a drive has counted is for root only
        nvme: None,
        ata: None,
    })
}

/// Free and whole room of the file system a folder is on.
pub fn drive_room(path: &str) -> Option<(u64, u64)> {
    let path = CString::new(path).ok()?;
    unsafe {
        let mut room: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut room) != 0 {
            return None;
        }
        let block = room.f_frsize as u64;
        Some((room.f_bavail as u64 * block, room.f_blocks as u64 * block))
    }
}

/// Opens a file to write in it; everything goes to the drive at once, not into a cache first.
pub fn open_through(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create(true).truncate(false).custom_flags(libc::O_DSYNC).open(path)
}

/// The mount a file lies on: place, device, kind of file system.
pub fn mount_of(path: &Path) -> Option<(String, String, String)> {
    let path = path.ancestors().find_map(|p| std::fs::canonicalize(p).ok())?;
    let text = std::fs::read_to_string("/proc/self/mounts").ok()?;
    let rows = text.lines().filter_map(|line| {
        let mut words = line.split(' ').map(|word| word.replace("\\040", " "));
        Some((words.next()?, words.next()?, words.next()?))
    });
    // the longest way wins, and of several at one place the last
    rows.filter(|(_, place, _)| path.starts_with(place)).max_by_key(|(_, place, _)| place.len()).map(|(device, place, kind)| (place, device, kind))
}

/// The drive ("sda", "nvme0n1") behind a device like "/dev/sda2" or "/dev/mapper/home".
pub fn drive_of(device: &str) -> Option<String> {
    let real = std::fs::canonicalize(device).ok()?;
    let mut name = real.file_name()?.to_string_lossy().into_owned();
    // an encrypted or joined volume sits on others
    while let Some(below) = names(format!("/sys/class/block/{name}/slaves")).into_iter().next() {
        name = below;
    }
    let place = std::fs::canonicalize(format!("/sys/class/block/{name}")).ok()?;
    if place.join("partition").exists() {
        return Some(place.parent()?.file_name()?.to_string_lossy().into_owned());
    }
    Some(name)
}

/// Whether a file lies on a drive that can be pulled out.
pub fn on_a_stick(path: &Path) -> bool {
    let drive = mount_of(path).and_then(|(_, device, _)| drive_of(&device));
    drive.is_some_and(|drive| number(format!("/sys/block/{drive}/removable")) == Some(1.0))
}

/// Whether a volume of the counters is a file system that hangs in the tree.
pub fn is_volume(name: &str) -> bool {
    name.starts_with('/')
}

/// Every file system on a real drive: where it hangs and which device it is on.
pub fn mounts() -> Vec<(String, String)> {
    let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let mut words = line.split(' ');
        let (Some(device), Some(place), Some(kind)) = (words.next(), words.next(), words.next()) else { continue };
        let place = place.replace("\\040", " ");
        let made = matches!(kind, "squashfs" | "overlay" | "tmpfs" | "iso9660") || device.starts_with("/dev/loop");
        let own = place.starts_with("/boot") || place.starts_with("/snap") || place.starts_with("/var/snap");
        // a drive that hangs in several places counts once, where its way is shortest
        if !device.starts_with("/dev/") || made || own || out.iter().any(|(_, known)| known == device) {
            continue;
        }
        out.push((place, device.to_owned()));
    }
    out.sort();
    out
}

// ---- processes ----------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct ProcRow {
    pub pid: u32,
    pub parent_pid: u32,
    pub name: String,
    pub threads: u32,
    pub handles: u32,
    pub cpu_100ns: u64,
    pub created_unix: f64,
    pub working_set: u64,
    pub working_set_private: u64,
    pub private_bytes: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub suspended: bool,
}

/// The fields of `/proc/<pid>/stat` behind the name, which may hold blanks and brackets itself.
pub fn stat_of(pid: u32) -> Option<(String, Vec<String>)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (open, close) = (text.find('(')?, text.rfind(')')?);
    Some((text[open + 1..close].to_owned(), text[close + 1..].split_whitespace().map(str::to_owned).collect()))
}

/// The name of a program as people know it: the kernel cuts it after 15 letters.
fn full_name(pid: u32, short: &str) -> String {
    if short.len() < 15 {
        return short.to_owned();
    }
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let first = String::from_utf8_lossy(line.split(|b| *b == 0).next().unwrap_or_default()).into_owned();
    let file = first.split(' ').next().unwrap_or_default().rsplit('/').next().unwrap_or_default().to_owned();
    if file.starts_with(short) {
        file
    } else {
        short.to_owned()
    }
}

pub fn process_table(_buffer: &mut Vec<u8>) -> Vec<ProcRow> {
    static NAMES: Mutex<Option<HashMap<(u32, u64), String>>> = Mutex::new(None);
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let old = names.take().unwrap_or_default();
    let mut known = HashMap::with_capacity(old.len() + 16);
    let (page, ticks, boot) = (page_size(), ticks(), boot_unix());
    let mut rows = Vec::with_capacity(old.len() + 16);
    let Ok(entries) = std::fs::read_dir("/proc") else { return rows };
    for pid in entries.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()) {
        let Some((short, f)) = stat_of(pid) else { continue };
        let field = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        // counted from the state, which is the third field of the file
        let (state, parent, user, kernel, threads, born) = (f.first().map_or("", String::as_str), field(1), field(11), field(12), field(17), field(19));
        let name = old.get(&(pid, born)).cloned().unwrap_or_else(|| full_name(pid, &short));
        known.insert((pid, born), name.clone());
        let sizes: Vec<u64> = std::fs::read_to_string(format!("/proc/{pid}/statm")).map(|t| t.split_whitespace().filter_map(|v| v.parse().ok()).collect()).unwrap_or_default();
        let (resident, shared) = (sizes.get(1).copied().unwrap_or(0) * page, sizes.get(2).copied().unwrap_or(0) * page);
        // only for the programs of this user
        let traffic = std::fs::read_to_string(format!("/proc/{pid}/io")).unwrap_or_default();
        let bytes = |key: &str| traffic.lines().find_map(|line| line.strip_prefix(key)?.trim().parse().ok()).unwrap_or(0);
        let handles = std::fs::read_dir(format!("/proc/{pid}/fd")).map(|d| d.count()).unwrap_or(0);
        rows.push(ProcRow {
            pid,
            parent_pid: parent as u32,
            name,
            threads: threads as u32,
            handles: handles as u32,
            cpu_100ns: ((user + kernel) as f64 / ticks * 1e7) as u64,
            created_unix: boot + born as f64 / ticks,
            working_set: resident,
            working_set_private: resident.saturating_sub(shared),
            private_bytes: resident.saturating_sub(shared),
            read_bytes: bytes("read_bytes:"),
            write_bytes: bytes("write_bytes:"),
            suspended: matches!(state, "T" | "t"),
        });
    }
    *names = Some(known);
    PROCESSES.store(rows.len() as u32, Ordering::Relaxed);
    rows
}

pub fn thread_times(_buffer: &[u8], _pids: &[u32]) -> Vec<(u32, u32, u64)> {
    Vec::new()
}

/// Program file of a process; nothing for the programs of others and for parts of the kernel.
pub fn process_image_name(pid: u32) -> Option<String> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?.display().to_string();
    Some(path.strip_suffix(" (deleted)").unwrap_or(&path).to_owned())
}

pub fn is_elevated_process(pid: u32) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{pid}")).ok().map(|m| m.uid() == 0)
}

pub fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Sends a signal; the error in words.
pub fn send_signal(pid: u32, signal: i32) -> Result<(), String> {
    if pid < 2 {
        return Err("Linux cannot run without this program.".to_owned());
    }
    if unsafe { libc::kill(pid as i32, signal) } == 0 {
        Ok(())
    } else {
        Err(super::proc::explain(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32))
    }
}

// ---- one Pulse at a time ------------------------------------------------------------------------

fn lock_file() -> PathBuf {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(std::env::temp_dir);
    folder.join(format!("pulse-{}.lock", unsafe { libc::getuid() }))
}

pub fn claim_single_instance() -> bool {
    static HELD: Mutex<Option<std::fs::File>> = Mutex::new(None);
    let Ok(file) = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(lock_file()) else { return true };
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return false;
    }
    let _ = file.set_len(0);
    let _ = std::io::Write::write_all(&mut &file, std::process::id().to_string().as_bytes());
    if let Ok(mut held) = HELD.lock() {
        *held = Some(file);
    }
    true
}

/// The Pulse that runs already.
pub fn running_instance() -> Option<u32> {
    read(lock_file())?.parse().ok().filter(|pid| *pid != std::process::id() && alive(*pid))
}

/// Waits until the Pulse that ran before has saved and gone; one that hangs is told once more.
pub fn take_over(pid: u32, patience: Duration) {
    let gone = |patience: Duration| super::proc::ends_within(pid, patience);
    if !gone(patience) {
        let _ = send_signal(pid, libc::SIGTERM);
        gone(Duration::from_secs(3));
    }
}

pub fn raise_existing(_title: &str) -> bool {
    false
}

// ---- windows: they belong to the desktop, not to programs ----------------------------------------

#[derive(Clone, Debug, Default)]
pub struct AppWindow {
    pub pid: u32,
    pub title: String,
    pub hung: bool,
    pub minimised: bool,
}

impl AppWindow {
    pub fn window(&self) -> isize {
        0
    }
}

pub fn app_windows() -> Vec<AppWindow> {
    Vec::new()
}

/// Asks programs to end; how many were asked. Those the desktop needs are left alone.
pub fn ask_to_close(pids: &[u32]) -> usize {
    let free = |pid: u32| stat_of(pid).is_some_and(|(name, _)| super::proc::guard(pid, &name).is_ok());
    pids.iter().filter(|pid| free(**pid) && send_signal(**pid, libc::SIGTERM).is_ok()).count()
}

pub fn program_in_front() -> Option<u32> {
    super::front::active().map(|(pid, _)| pid)
}

pub fn full_screen_program() -> Option<u32> {
    None
}

pub fn full_screen_window() -> Option<(isize, u32)> {
    None
}

pub fn window_monitor_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    None
}

pub fn find_window(_title: &str) -> Option<isize> {
    None
}

pub fn active_window() -> isize {
    0
}

pub fn style_window(_hwnd: isize, _border_rgb: (u8, u8, u8)) {}

pub fn mark_fullscreen(_hwnd: isize, _on: bool) {}

pub fn cloak(_hwnd: isize, _on: bool) {}

pub fn park_window(_hwnd: isize, _parked: bool) {}

pub fn step_back(_out_of_sight: bool) {}

pub fn step_forward() {}

// ---- the desktop --------------------------------------------------------------------------------

/// Lets the user choose a file. Blocks until the window is closed.
pub fn pick_file(_owner: isize, title: &str, folder: &str, filters: &[(&str, &str)]) -> Option<PathBuf> {
    let folder = format!("{}/", folder.trim_end_matches('/'));
    let chosen = if has("zenity") {
        let mut arguments = vec!["--file-selection".to_owned(), format!("--title={title}"), format!("--filename={folder}")];
        arguments.extend(filters.iter().map(|(name, ending)| format!("--file-filter={name} | {}", ending.replace(';', " "))));
        told("zenity", &arguments.iter().map(String::as_str).collect::<Vec<_>>())
    } else {
        told("kdialog", &["--title", title, "--getopenfilename", &folder])
    };
    chosen.filter(|path| !path.is_empty()).map(PathBuf::from)
}

/// The folder of the user for pictures, whatever it is called in his language.
pub fn pictures_folder() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    told("xdg-user-dir", &["PICTURES"]).filter(|path| !path.is_empty()).map_or_else(|| home.join("Pictures"), PathBuf::from)
}

pub fn show_in_folder(path: &Path) {
    let place = format!("array:string:file://{}", path.display());
    let shown = told(
        "dbus-send",
        &["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems", &place, "string:"],
    );
    if shown.is_none() {
        if let Some(folder) = path.parent() {
            shell_open(&folder.display().to_string());
        }
    }
}

pub fn search_web(words: &str) {
    shell_open(&format!("https://www.google.com/search?q={}", crate::sources::in_address(words)));
}

pub fn shell_open(path: &str) {
    start("xdg-open", &[path]);
}

pub fn error_text(code: u32) -> String {
    let text = std::io::Error::from_raw_os_error(code as i32).to_string();
    text.split(" (os error").next().unwrap_or(&text).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_computer() {
        let memory = memory_status().unwrap();
        assert!(memory.total > 100 << 20 && memory.available <= memory.total);
        let info = performance_info().unwrap();
        assert!(info.commit_total <= info.commit_limit && info.page_size >= 4096);
        assert!(uptime_seconds() > 0.0 && boot_unix() < crate::when::now());
        assert!(!os().name.is_empty() && !cpu_name().is_empty());
        assert!(drive_room("/").is_some_and(|(free, total)| free <= total && total > 0));
    }

    #[test]
    fn finds_itself_among_the_processes() {
        let rows = process_table(&mut Vec::new());
        let me = rows.iter().find(|row| row.pid == std::process::id()).unwrap();
        assert!(me.working_set > 0 && me.threads > 0 && me.handles > 0, "{me:?}");
        assert!((crate::when::now() - me.created_unix).abs() < 3600.0);
        assert!(process_image_name(me.pid).is_some());
        assert!(rows.iter().any(|row| row.pid == me.parent_pid));
    }

    #[test]
    fn memory_modules_are_read_from_the_notes() {
        let notes = "E:MEMORY_ARRAY_NUM_DEVICES=2\nE:MEMORY_ARRAY_MAX_CAPACITY=68719476736\nE:MEMORY_DEVICE_0_SIZE=17179869184\nE:MEMORY_DEVICE_0_LOCATOR=DIMM A\n\
E:MEMORY_DEVICE_0_TYPE=DDR4\nE:MEMORY_DEVICE_0_SPEED_MTS=3200\nE:MEMORY_DEVICE_0_CONFIGURED_SPEED_MTS=2933\nE:MEMORY_DEVICE_0_CONFIGURED_VOLTAGE=1.2\nE:MEMORY_DEVICE_1_PRESENT=0\n";
        let mut info = SmbiosInfo::default();
        note_modules(&mut info, notes);
        assert_eq!((info.mem_slots, info.mem_max_capacity, info.memory.len()), (2, 64 << 30, 1));
        let module = &info.memory[0];
        assert_eq!((module.locator.as_str(), module.type_name.as_str(), module.speed_mts, module.configured_mts, module.configured_mv), ("DIMM A", "DDR4", 3200, 2933, 1200));
    }

    #[test]
    fn nobody_can_signal_the_first_process() {
        assert!(send_signal(1, 0).is_err() && send_signal(0, 0).is_err());
    }
}
