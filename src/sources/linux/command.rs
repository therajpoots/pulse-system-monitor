//! What the list "Send a command" can do to a running program here besides ending it, pausing it and
//! changing its priority: every signal of the kernel, its turn at the drive, what happens to it when
//! the memory runs out, its sound, and starting it again. Windows of other programs belong to the
//! desktop, which lets nobody move them.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Stdio;

pub use crate::sources::naps::{forget_nap, nap, restart, wake};

use super::win::{self, send_signal, stat_of};
use super::{names, number, proc};

/// What the commands could work on, and how that is now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reach {
    /// It has a terminal.
    pub terminal: bool,
    /// Whether it is muted; `None` when it makes no sound.
    pub muted: Option<bool>,
    /// Its place in the queue at the drive, 0 to 2.
    pub drive: Option<u32>,
    /// 1: the first to go when the memory runs out, 5: like every program.
    pub memory: Option<u32>,
}

pub fn reach(pids: &[u32]) -> Reach {
    let first = pids.first().copied().unwrap_or(0);
    Reach { terminal: pids.iter().any(|pid| has_terminal(*pid)), muted: muted(pids), drive: drive_turn(first), memory: end_first(first) }
}

// ---- signals ------------------------------------------------------------------------------------

/// The signals that every Linux on PCs has, by number.
pub const SIGNALS: [&str; 31] = [
    "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "BUS", "FPE", "KILL", "USR1", "SEGV", "USR2", "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CONT", "STOP", "TSTP", "TTIN", "TTOU", "URG", "XCPU",
    "XFSZ", "VTALRM", "PROF", "WINCH", "IO", "PWR", "SYS",
];

/// The name of a signal, as `kill -l` writes it.
pub fn signal_name(number: i32) -> &'static str {
    usize::try_from(number - 1).ok().and_then(|i| SIGNALS.get(i)).copied().unwrap_or("?")
}

/// Sends one of them to a process that may be ended.
pub fn signal(pid: u32, name: &str, number: i32) -> Result<(), String> {
    proc::guard(pid, name)?;
    send_signal(pid, number)
}

pub fn has_terminal(pid: u32) -> bool {
    stat_of(pid).and_then(|(_, fields)| fields.get(4)?.parse::<i64>().ok()).is_some_and(|terminal| terminal != 0)
}

/// Whether a program is still there and what it does, like `kill -0` and `ps`.
pub fn answers(pids: &[u32]) -> Result<String, String> {
    let states: Vec<char> = pids.iter().filter_map(|pid| stat_of(*pid)?.1.first()?.chars().next()).collect();
    let count = |wanted: &[char]| states.iter().filter(|state| wanted.contains(state)).count();
    if states.is_empty() || count(&['Z', 'X']) == states.len() {
        return Err("It has ended.".to_owned());
    }
    if count(&['D']) > 0 {
        return Err("It waits for a drive or for the network drive and cannot be stopped until that answers.".to_owned());
    }
    Ok(match () {
        _ if count(&['T', 't']) > 0 => "It is paused.",
        _ if count(&['R']) > 0 => "It runs and works at this moment.",
        _ => "It runs and waits for something to do.",
    }
    .to_owned())
}

// ---- drive and memory ----------------------------------------------------------------------------

const ONE_THREAD: i32 = 1;
const CLASS_BITS: i64 = 13;
const BEST_EFFORT: i64 = 2;
const IDLE: i64 = 3;

fn drive_turn(pid: u32) -> Option<u32> {
    let told = unsafe { libc::syscall(libc::SYS_ioprio_get, ONE_THREAD, pid as i32) };
    (told >= 0).then(|| match (told >> CLASS_BITS, told & 7) {
        (IDLE, _) => 0,
        (BEST_EFFORT, 6..) => 1,
        _ => 2,
    })
}

/// 0: after everything else, 1: low, 2: like every program. Counts for every thread.
pub fn set_drive_priority(pid: u32, level: u32) -> Result<(), String> {
    let wanted = match level {
        0 => IDLE << CLASS_BITS,
        1 => BEST_EFFORT << CLASS_BITS | 7,
        _ => 0,
    };
    let mut result = Err(proc::explain(libc::ESRCH as u32));
    for thread in names(format!("/proc/{pid}/task")).iter().filter_map(|thread| thread.parse::<i32>().ok()) {
        if unsafe { libc::syscall(libc::SYS_ioprio_set, ONE_THREAD, thread, wanted) } == 0 {
            result = Ok(());
        } else if result.is_err() {
            result = Err(proc::explain(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32));
        }
    }
    result
}

fn end_first(pid: u32) -> Option<u32> {
    Some(if number(format!("/proc/{pid}/oom_score_adj"))? >= 500.0 { 1 } else { 5 })
}

/// 1: when the memory runs out Linux ends this program first, 5: like every program.
pub fn set_memory_priority(pid: u32, level: u32) -> Result<(), String> {
    let put = |points: u32| std::fs::write(format!("/proc/{pid}/oom_score_adj"), points.to_string());
    let done = if level == 1 {
        put(800)
    } else {
        // the desktop may have set a lowest value above zero
        put(0).or_else(|_| put(100)).or_else(|_| put(200))
    };
    done.map_err(|e| proc::explain(e.raw_os_error().unwrap_or(0) as u32))
}

// ---- sound ----------------------------------------------------------------------------------------

/// A program that is making a sound: its number at the sound server, its process, whether it is muted.
fn sounds() -> Vec<(u32, u32, bool)> {
    let told = std::process::Command::new("pactl").args(["list", "sink-inputs"]).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).output();
    told.map(|done| read_sounds(&String::from_utf8_lossy(&done.stdout))).unwrap_or_default()
}

fn read_sounds(text: &str) -> Vec<(u32, u32, bool)> {
    let mut list = Vec::new();
    for part in text.split("Sink Input #").skip(1) {
        let value = |key: &str| part.lines().find_map(|line| line.trim().strip_prefix(key)).map(|v| v.trim().trim_matches('"'));
        let number = part.lines().next().and_then(|line| line.trim().parse().ok());
        let owner = value("application.process.id = ").and_then(|pid| pid.parse().ok());
        if let (Some(number), Some(owner)) = (number, owner) {
            list.push((number, owner, value("Mute:") == Some("yes")));
        }
    }
    list
}

/// `None`: these processes make no sound.
fn muted(pids: &[u32]) -> Option<bool> {
    let states: Vec<bool> = sounds().into_iter().filter(|(_, owner, _)| pids.contains(owner)).map(|(.., muted)| muted).collect();
    (!states.is_empty()).then(|| states.iter().all(|muted| *muted))
}

pub fn mute(pids: &[u32], on: bool) -> Result<(), String> {
    let list: Vec<u32> = sounds().into_iter().filter(|(_, owner, _)| pids.contains(owner)).map(|(number, ..)| number).collect();
    if list.is_empty() {
        return Err("It makes no sound at the moment.".to_owned());
    }
    let done = list.iter().filter(|number| super::told("pactl", &["set-sink-input-mute", &number.to_string(), if on { "1" } else { "0" }]).is_some()).count();
    if done == 0 {
        return Err("The sound server refused.".to_owned());
    }
    Ok(())
}

// ---- starting again ----------------------------------------------------------------------------

/// How a program was started: enough to start it once more.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub path: String,
    /// The words it was started with; the first is the name it knows itself by.
    words: Vec<OsString>,
    folder: String,
    environment: Vec<(OsString, OsString)>,
    /// Where it reads and writes: a terminal, a file, or nothing.
    streams: [String; 3],
}

/// The environment of a process as pairs; every entry ends with a zero.
fn pairs(block: &[u8]) -> Vec<(OsString, OsString)> {
    block
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let at = entry.iter().position(|b| *b == b'=').filter(|at| *at > 0)?;
            Some((OsString::from_vec(entry[..at].to_vec()), OsString::from_vec(entry[at + 1..].to_vec())))
        })
        .collect()
}

impl Start {
    pub fn of(pid: u32, name: &str) -> Result<Start, String> {
        proc::guard(pid, name)?;
        let path = win::process_image_name(pid).ok_or("Linux does not tell where its file is.")?;
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let mut words: Vec<OsString> = line.split(|b| *b == 0).map(|word| OsString::from_vec(word.to_vec())).collect();
        words.pop();
        if words.is_empty() {
            return Err("Linux does not tell how it was started.".to_owned());
        }
        let stream = |number: i32| std::fs::read_link(format!("/proc/{pid}/fd/{number}")).map(|to| to.display().to_string()).unwrap_or_default();
        Ok(Start {
            words,
            folder: proc::working_folder(pid).unwrap_or_default(),
            environment: pairs(&std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default()),
            streams: [stream(0), stream(1), stream(2)],
            path,
        })
    }

    /// The same terminal or file as before; a file is written on behind what stands in it.
    fn stream(&self, number: usize) -> Stdio {
        let path = &self.streams[number];
        if !path.starts_with('/') || path == "/dev/null" || !Path::new(path).exists() {
            return Stdio::null();
        }
        let file = if number == 0 { File::open(path) } else { OpenOptions::new().append(true).open(path) };
        file.map_or_else(|_| Stdio::null(), Stdio::from)
    }

    /// Starts it with the same words in the same folder.
    pub fn go(&self) -> Result<(), String> {
        let mut command = std::process::Command::new(&self.path);
        command.arg0(&self.words[0]).args(&self.words[1..]);
        if Path::new(&self.folder).is_dir() {
            command.current_dir(&self.folder);
        }
        if !self.environment.is_empty() {
            command.env_clear().envs(self.environment.iter().map(|(name, value)| (name, value)));
        }
        // a group of its own: what is typed in the terminal of Pulse does not reach it
        command.stdin(self.stream(0)).stdout(self.stream(1)).stderr(self.stream(2)).process_group(0);
        let mut child = command.spawn().map_err(|e| proc::explain(e.raw_os_error().unwrap_or(0) as u32))?;
        // somebody has to hear that it ended, or it stays in the table of processes
        let _ = std::thread::Builder::new().name("wait for a program".to_owned()).spawn(move || child.wait());
        Ok(())
    }

    /// A program for the desktop cannot run as root on most desktops, so this is not offered.
    pub fn go_as_administrator(&self, _owner: isize) -> Result<(), String> {
        Err("Pulse does not start programs as root.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::process::Command;
    use std::time::Duration;

    fn soon(what: &str, mut is_so: impl FnMut() -> bool) {
        for _ in 0..80 {
            if is_so() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("{what}: not within 4 seconds");
    }

    #[test]
    fn signals_have_the_numbers_of_the_kernel() {
        for (number, name) in [(libc::SIGHUP, "HUP"), (libc::SIGKILL, "KILL"), (libc::SIGTERM, "TERM"), (libc::SIGSTOP, "STOP"), (libc::SIGWINCH, "WINCH"), (libc::SIGSYS, "SYS")] {
            assert_eq!(signal_name(number), name);
        }
        assert_eq!((signal_name(0), signal_name(32)), ("?", "?"));
    }

    #[test]
    fn a_signal_arrives() {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        soon("at rest", || answers(&[pid]).is_ok_and(|words| words == "It runs and waits for something to do."));
        signal(pid, "sleep", libc::SIGUSR1).unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&child.wait().unwrap()), Some(libc::SIGUSR1));
        assert!(answers(&[pid]).is_err());
        assert!(signal(1, "systemd", libc::SIGUSR1).is_err());
    }

    #[test]
    fn drive_and_memory_step_back() {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        for level in [0, 1, 2] {
            set_drive_priority(pid, level).unwrap();
            assert_eq!(reach(&[pid]).drive, Some(level));
        }
        set_memory_priority(pid, 1).unwrap();
        assert_eq!(reach(&[pid]).memory, Some(1));
        set_memory_priority(pid, 5).unwrap();
        assert_eq!(reach(&[pid]).memory, Some(5));
        child.kill().unwrap();
        let _ = child.wait();
    }

    #[test]
    fn a_program_is_started_again_as_before() {
        let folder = std::env::temp_dir();
        let log = folder.join(format!("pulse-again-{}.txt", std::process::id()));
        let mut child = Command::new("sh")
            .args(["-c", "echo \"$PULSE_MARK in $PWD\"; exec sleep 61.5"])
            .env("PULSE_MARK", "kept = yes")
            .current_dir(&folder)
            .stdin(Stdio::null())
            .stdout(File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let pid = child.id();
        soon("sleeping", || proc::arguments(pid).is_some_and(|words| words[0] == "sleep"));
        let start = Start::of(pid, "sleep").unwrap();
        assert!(start.environment.iter().any(|(name, value)| name == "PULSE_MARK" && value == "kept = yes"));
        assert_eq!(start.folder, folder.canonicalize().unwrap().display().to_string());
        assert_eq!(start.streams[1], log.canonicalize().unwrap().display().to_string());
        let started = proc::started_unix(pid).unwrap();
        // the end is heard by whoever started it, here by this test
        let waiting = std::thread::spawn(move || child.wait());
        restart(&[(pid, started, "sleep".to_owned())], &[pid], None).unwrap();
        let _ = waiting.join();
        let mut again = None;
        soon("a new one", || {
            again = win::process_table(&mut Vec::new()).iter().map(|row| row.pid).find(|other| *other != pid && proc::arguments(*other).is_some_and(|words| words == ["sleep", "61.5"]));
            again.is_some()
        });
        proc::end(again.unwrap(), "sleep").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), format!("kept = yes in {}", folder.display()));
        let _ = std::fs::remove_file(&log);
    }

    #[test]
    fn sounds_are_read_from_the_list() {
        let text = "Sink Input #42\n\tDriver: protocol-native.c\n\tMute: no\n\tProperties:\n\t\tapplication.name = \"Firefox\"\n\t\tapplication.process.id = \"12345\"\n\nSink Input #43\n\tMute: yes\n\tProperties:\n\t\tapplication.process.id = \"77\"\n";
        assert_eq!(read_sounds(text), [(42, 12345, false), (43, 77, true)]);
        assert!(read_sounds("").is_empty());
    }

    #[test]
    fn environment_is_read_in_pairs() {
        let list = pairs(b"PATH=/usr/bin:/bin\0A=b=c\0=odd\0EMPTY=\0");
        let text: Vec<(&[u8], &[u8])> = list.iter().map(|(a, b)| (a.as_bytes(), b.as_bytes())).collect();
        assert_eq!(text, [(&b"PATH"[..], &b"/usr/bin:/bin"[..]), (b"A", b"b=c"), (b"EMPTY", b"")]);
    }
}
