//! Reading and changing single processes. Like everywhere on Linux, a user may change only the
//! programs that belong to him.

use std::collections::HashMap;

use super::win::{alive, boot_unix, send_signal, stat_of, ticks};

/// An error of the kernel in plain words.
pub fn explain(code: u32) -> String {
    match code as i32 {
        libc::EPERM | libc::EACCES => "Linux refused: the program belongs to root or to another user.".to_owned(),
        libc::ESRCH => "The process has already ended.".to_owned(),
        _ => format!("{}.", super::win::error_text(code)),
    }
}

fn last_error() -> String {
    explain(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32)
}

// ---- reading -----------------------------------------------------------------

/// The words a process was started with, as they are.
pub fn arguments(pid: u32) -> Option<Vec<String>> {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let words: Vec<String> = line.split(|b| *b == 0).map(|word| String::from_utf8_lossy(word).into_owned()).collect();
    let words = words[..words.len().saturating_sub(1)].to_vec();
    (!words.is_empty()).then_some(words)
}

/// Full command line, with quotes around the words that need them.
pub fn command_line(pid: u32) -> Option<String> {
    let quoted = |word: &String| if word.is_empty() || word.contains([' ', '"', '\t']) { format!("\"{}\"", word.replace('"', "\\\"")) } else { word.clone() };
    Some(arguments(pid)?.iter().map(quoted).collect::<Vec<_>>().join(" "))
}

pub fn working_folder(pid: u32) -> Option<String> {
    Some(std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?.display().to_string())
}

pub fn started_unix(pid: u32) -> Option<f64> {
    let (_, fields) = stat_of(pid)?;
    Some(boot_unix() + fields.get(19)?.parse::<f64>().ok()? / ticks())
}

pub fn still_runs(pid: u32, started: f64) -> bool {
    Watch::new(pid).is_some_and(|watch| watch.exit_code().is_none()) && started_unix(pid).is_some_and(|t| (t - started).abs() < 5.0)
}

/// Remembers a running process to learn when it ended. How it ended is told only to the program that
/// started it, so that is taken from its log.
pub struct Watch {
    pid: u32,
    born: String,
}

impl Watch {
    pub fn new(pid: u32) -> Option<Self> {
        let (_, fields) = stat_of(pid)?;
        Some(Watch { pid, born: fields.get(19)?.clone() })
    }

    pub fn exit_code(&self) -> Option<u32> {
        let same = stat_of(self.pid).filter(|(_, f)| f.get(19) == Some(&self.born) && !matches!(f[0].as_str(), "Z" | "X"));
        same.is_none().then_some(0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Priority {
    Idle,
    Below,
    Normal,
    Above,
    High,
    Realtime,
}

impl Priority {
    /// The levels offered for setting; real time can freeze the PC and is only displayed.
    pub const OFFERED: [Priority; 5] = [Priority::Idle, Priority::Below, Priority::Normal, Priority::Above, Priority::High];

    pub fn label(self) -> &'static str {
        match self {
            Priority::Idle => "Lowest",
            Priority::Below => "Low",
            Priority::Normal => "Normal",
            Priority::Above => "Raised",
            Priority::High => "High",
            Priority::Realtime => "Real time",
        }
    }

    pub fn is_above(self, other: Priority) -> bool {
        self.nice() < other.nice()
    }

    fn nice(self) -> i32 {
        match self {
            Priority::Idle => 19,
            Priority::Below => 10,
            Priority::Normal => 0,
            Priority::Above => -5,
            Priority::High => -10,
            Priority::Realtime => -20,
        }
    }

    fn of(nice: i64) -> Priority {
        match nice {
            15.. => Priority::Idle,
            4..=14 => Priority::Below,
            -2..=3 => Priority::Normal,
            -7..=-3 => Priority::Above,
            _ => Priority::High,
        }
    }
}

/// Everything the detail panel of the Processes tab shows about one process.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub path: String,
    pub company: String,
    pub description: String,
    pub command_line: String,
    pub folder: String,
    pub priority: Option<Priority>,
    pub efficiency: Option<bool>,
    /// Processors the process may use and processors of the PC.
    pub affinity: Option<(usize, usize)>,
    /// The unit of systemd this process belongs to.
    pub services: Vec<String>,
    /// Why Pulse does not end or pause it, whatever its rights.
    pub refused: Option<String>,
    /// The process belongs to somebody else.
    pub locked: bool,
}

/// The unit a process belongs to, from the name of its control group.
fn unit_of(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let group = text.lines().find_map(|line| line.strip_prefix("0::"))?;
    let unit = group.rsplit('/').find(|part| part.ends_with(".service"))?;
    Some(unit.trim_end_matches(".service").to_owned())
}

pub fn details(pid: u32, name: &str) -> Details {
    use std::os::unix::fs::MetadataExt;
    let fields = stat_of(pid).map(|(_, fields)| fields).unwrap_or_default();
    let owner = std::fs::metadata(format!("/proc/{pid}")).map(|m| m.uid()).unwrap_or(0);
    let me = unsafe { libc::geteuid() };
    let count = |mask: usize| (0..usize::BITS).filter(|bit| mask & (1 << bit) != 0).count();
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    let all = if processors >= usize::BITS as usize { usize::MAX } else { (1usize << processors) - 1 };
    Details {
        path: super::win::process_image_name(pid).unwrap_or_default(),
        command_line: command_line(pid).unwrap_or_default(),
        folder: working_folder(pid).unwrap_or_default(),
        priority: fields.get(16).and_then(|nice| nice.parse().ok()).map(Priority::of),
        // asked of the kernel itself: the C library of Alpine leaves this out
        efficiency: Some(unsafe { libc::syscall(libc::SYS_sched_getscheduler, pid as i32) } == i64::from(libc::SCHED_IDLE)),
        affinity: affinity(pid).filter(|mask| count(*mask) > 0).map(|mask| (mask, all)),
        services: unit_of(pid).into_iter().collect(),
        refused: guard(pid, name).err(),
        locked: me != 0 && owner != me,
        ..Details::default()
    }
}

pub fn services() -> HashMap<u32, Vec<String>> {
    HashMap::new()
}

/// Programs carry no such text on Linux.
pub fn file_version_text(_path: &str, _key: &str) -> Option<String> {
    None
}

// ---- changing ----------------------------------------------------------------

/// Without these the desktop or the whole system is gone.
pub fn protected_name(name: &str) -> bool {
    const NAMES: [&str; 18] = [
        "systemd", "init", "Xorg", "Xwayland", "gnome-shell", "gnome-session-b", "kwin_wayland", "kwin_x11", "plasmashell", "dbus-daemon", "dbus-broker", "sddm", "gdm3", "gdm", "lightdm",
        "systemd-logind", "sway", "Hyprland",
    ];
    NAMES.iter().any(|known| known.eq_ignore_ascii_case(name))
}

pub(super) fn guard(pid: u32, name: &str) -> Result<(), String> {
    if pid <= 2 || protected_name(name) {
        return Err(format!("{name} is part of the system or of the desktop: without it your session ends."));
    }
    if pid == std::process::id() {
        return Err("That is Pulse itself: use its close button.".to_owned());
    }
    Ok(())
}

fn threads(pid: u32) -> Vec<i32> {
    super::names(format!("/proc/{pid}/task")).iter().filter_map(|t| t.parse().ok()).collect()
}

/// Whether this user may give a program of his this priority: root may, and others down to a level
/// that the system sets, usually none above the present one.
pub fn may_have(priority: Priority) -> bool {
    let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
    let told = unsafe { libc::getrlimit(libc::RLIMIT_NICE, &mut limit) } == 0;
    unsafe { libc::geteuid() == 0 || (told && limit.rlim_cur >= (20 - priority.nice()) as libc::rlim_t) }
}

pub fn set_priority(pid: u32, priority: Priority) -> Result<(), String> {
    let mut result = Err(explain(libc::ESRCH as u32));
    for thread in threads(pid) {
        if unsafe { libc::setpriority(libc::PRIO_PROCESS, thread as libc::id_t, priority.nice()) } == 0 {
            result = Ok(());
        } else if result.is_err() {
            let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            let refused = matches!(code, libc::EACCES | libc::EPERM) && super::win::is_elevated_process(pid) == Some(false);
            result = Err(if refused { "Linux lets only root raise a priority. Lower ones work.".to_owned() } else { explain(code as u32) });
        }
    }
    result
}

/// The kernel gives such a program only the time nobody else wants.
pub fn set_efficiency(pid: u32, on: bool) -> Result<(), String> {
    let mut result = Err(explain(libc::ESRCH as u32));
    // what the kernel calls its parameters: only the priority, which is none here
    let how = 0i32;
    for thread in threads(pid) {
        let policy = if on { libc::SCHED_IDLE } else { libc::SCHED_OTHER };
        if unsafe { libc::syscall(libc::SYS_sched_setscheduler, thread, policy, &how as *const i32) } == 0 {
            result = Ok(());
        } else if result.is_err() {
            result = Err(last_error());
        }
    }
    result
}

fn affinity(pid: u32) -> Option<usize> {
    let mut mask = 0usize;
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(pid as i32, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
            return None;
        }
        for processor in 0..usize::BITS as usize {
            if libc::CPU_ISSET(processor, &set) {
                mask |= 1 << processor;
            }
        }
    }
    Some(mask)
}

pub fn set_affinity(pid: u32, mask: usize) -> Result<(), String> {
    if mask == 0 {
        return Err("At least one processor must stay on.".to_owned());
    }
    let mut result = Err(explain(libc::ESRCH as u32));
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        for processor in 0..usize::BITS as usize {
            if mask & (1 << processor) != 0 {
                libc::CPU_SET(processor, &mut set);
            }
        }
        for thread in threads(pid) {
            if libc::sched_setaffinity(thread, std::mem::size_of::<libc::cpu_set_t>(), &set) == 0 {
                result = Ok(());
            } else if result.is_err() {
                result = Err(last_error());
            }
        }
    }
    result
}

pub fn end(pid: u32, name: &str) -> Result<(), String> {
    guard(pid, name)?;
    send_signal(pid, libc::SIGKILL)
}

/// Freezes every thread of the process; its memory and GPU memory stay allocated.
pub fn pause(pid: u32, name: &str) -> Result<(), String> {
    guard(pid, name)?;
    send_signal(pid, libc::SIGSTOP)
}

pub fn resume(pid: u32) -> Result<(), String> {
    send_signal(pid, libc::SIGCONT)
}

/// `pid` and everything it started; `table` holds (pid, parent, start time). The starters come
/// first: ended in this order, none is left to start its helpers again.
pub fn tree(pid: u32, table: &[(u32, u32, f64)]) -> Vec<u32> {
    let mut order = vec![pid];
    let mut index = 0;
    while index < order.len() && order.len() < 512 {
        let parent = order[index];
        for (child, of, _) in table {
            if *of == parent && *child != parent && !order.contains(child) {
                order.push(*child);
            }
        }
        index += 1;
    }
    order
}

/// Waits for the end of a process; false when it is still there afterwards.
pub fn ends_within(pid: u32, patience: std::time::Duration) -> bool {
    let begun = std::time::Instant::now();
    while alive(pid) && stat_of(pid).is_some_and(|(_, f)| f.first().is_some_and(|state| state != "Z")) {
        if begun.elapsed() > patience {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_own_process() {
        let pid = std::process::id();
        assert!(command_line(pid).is_some());
        assert_eq!(working_folder(pid).unwrap(), std::env::current_dir().unwrap().display().to_string());
        let started = started_unix(pid).unwrap();
        assert!(still_runs(pid, started) && !still_runs(pid, started - 60.0));
        let details = details(pid, "pulse");
        assert!(!details.locked && details.refused.is_some() && details.affinity.is_some());
        assert_eq!(details.priority, Some(Priority::Normal));
    }

    #[test]
    fn a_program_can_be_paused_slowed_and_ended() {
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        let state = |pid: u32| stat_of(pid).map(|(_, f)| f[0].clone()).unwrap_or_default();
        let wait_for = |wanted: &str| (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            state(pid) == wanted
        });
        pause(pid, "sleep").unwrap();
        assert!(wait_for("T"));
        resume(pid).unwrap();
        assert!(wait_for("S"));
        set_priority(pid, Priority::Below).unwrap();
        assert_eq!(details(pid, "sleep").priority, Some(Priority::Below));
        set_efficiency(pid, true).unwrap();
        assert_eq!(details(pid, "sleep").efficiency, Some(true));
        set_affinity(pid, 1).unwrap();
        assert_eq!(details(pid, "sleep").affinity.map(|(mask, _)| mask), Some(1));
        let watch = Watch::new(pid).unwrap();
        assert_eq!(watch.exit_code(), None);
        end(pid, "sleep").unwrap();
        let _ = child.wait();
        assert_eq!(watch.exit_code(), Some(0));
        assert!(end(1, "systemd").is_err() && pause(std::process::id(), "pulse").is_err());
    }
}
