//! Holding a program back with control groups. The service manager of the user (systemd) puts running
//! processes into a group of their own when it is asked to, without the rights of root, and the kernel
//! keeps the group at its share of processor and memory. The internet speed and the graphics card
//! cannot be limited this way.
//!
//! Before systemd 250 the share of the processor is not handed to users. There Pulse does what the
//! kernel would do: it counts the time of the group and stops the group for moments.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::win::{alive, stat_of};
use super::{read, told};

/// A process that can be measured and held back.
pub struct Grip {
    pub pid: u32,
    born: String,
}

impl Grip {
    pub fn open(pid: u32, created: f64) -> Result<Grip, String> {
        let gone = || super::proc::explain(libc::ESRCH as u32);
        let (name, fields) = stat_of(pid).ok_or_else(gone)?;
        super::proc::guard(pid, &name)?;
        if created > 0.0 && super::proc::started_unix(pid).is_some_and(|born| (born - created).abs() > 2.0) {
            return Err(gone());
        }
        if super::win::is_elevated_process(pid) == Some(true) && unsafe { libc::geteuid() } != 0 {
            return Err("The program belongs to root, so it cannot be limited by you.".to_owned());
        }
        Ok(Grip { pid, born: fields.get(19).cloned().unwrap_or_default() })
    }

    pub fn runs(&self) -> bool {
        stat_of(self.pid).is_some_and(|(_, f)| f.get(19) == Some(&self.born))
    }

    pub fn network(&self) -> Option<(u64, u64)> {
        None
    }

    pub fn cap_memory(&self, _most: Option<u64>) -> Result<(), String> {
        Ok(())
    }

    pub fn memory_cap(&self) -> Option<u64> {
        None
    }
}

/// What a program sends and receives is not counted for it alone.
pub struct Traffic;

impl Traffic {
    pub fn of(_pid: u32) -> Option<Traffic> {
        None
    }

    pub fn totals(&self) -> Option<(u64, u64)> {
        None
    }
}

/// Several processes that share limits: one transient scope of the user's systemd.
pub struct Group {
    unit: String,
    made: Cell<bool>,
    cpu: Cell<Option<f64>>,
    memory: Option<u64>,
    /// Where the kernel does not limit the processor for users.
    brake: RefCell<Option<Brake>>,
}

const MANAGER: [&str; 4] = ["org.freedesktop.systemd1", "/org/freedesktop/systemd1", "org.freedesktop.systemd1.Manager", ""];

impl Group {
    pub fn new(_family: bool) -> Result<Group, String> {
        static COUNT: AtomicU32 = AtomicU32::new(1);
        if !super::has("busctl") || !super::has("systemctl") {
            return Err("Limits need systemd, which this Linux does not use.".to_owned());
        }
        let unit = format!("pulse-{}-{}.scope", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        Ok(Group { unit, made: Cell::new(false), cpu: Cell::new(None), memory: None, brake: RefCell::new(None) })
    }

    /// Where the kernel keeps the group.
    fn folder(&self) -> Option<String> {
        let path = told("systemctl", &["--user", "show", "-p", "ControlGroup", "--value", &self.unit])?;
        (!path.is_empty()).then(|| format!("/sys/fs/cgroup{path}"))
    }

    /// Joins a process; the error is the code of the kernel.
    pub fn add(&self, grip: &Grip) -> Result<(), u32> {
        let pid = grip.pid.to_string();
        let [service, object, interface, _] = MANAGER;
        let done = if self.made.get() {
            told("busctl", &["--user", "call", service, object, interface, "AttachProcessesToUnit", "ssau", &self.unit, "", "1", &pid])
        } else {
            let start = [
                "--user", "call", service, object, interface, "StartTransientUnit", "ssa(sv)a(sa(sv))", &self.unit, "fail", "2", "PIDs", "au", "1", &pid, "Description", "s",
                "Held back by Pulse", "0",
            ];
            told("busctl", &start)
        };
        if done.is_none() {
            return Err(if alive(grip.pid) { libc::EPERM as u32 } else { libc::ESRCH as u32 });
        }
        if !self.made.replace(true) {
            // the unit is made in the background
            for _ in 0..50 {
                if self.pids().contains(&grip.pid) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let _ = self.apply();
        }
        Ok(())
    }

    /// The living members, also those that were started by one.
    pub fn pids(&self) -> Vec<u32> {
        let listed = self.folder().and_then(|folder| read(format!("{folder}/cgroup.procs"))).unwrap_or_default();
        listed.lines().filter_map(|pid| pid.trim().parse().ok()).collect()
    }

    fn apply(&self) -> Result<(), String> {
        if !self.made.get() {
            return Ok(());
        }
        // systemd counts in processors, Pulse in shares of all of them
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let quota = self.cpu.get().map_or("CPUQuota=".to_owned(), |percent| format!("CPUQuota={:.0}%", (percent * processors).max(1.0)));
        let memory = self.memory.map_or("MemoryMax=infinity".to_owned(), |bytes| format!("MemoryMax={bytes}"));
        told("systemctl", &["--user", "set-property", "--runtime", &self.unit, &quota, &memory]).ok_or("systemd did not accept the limit.")?;
        let share = self.cpu.get().map(|percent| (percent * processors / 100.0).max(0.01));
        let mut brake = self.brake.borrow_mut();
        match (share, self.folder()) {
            // the kernel has a place for the limit: it does the rest
            (Some(_), Some(folder)) if std::path::Path::new(&folder).join("cpu.max").exists() => *brake = None,
            (Some(share), Some(folder)) => match brake.as_ref() {
                Some(brake) => brake.set(share),
                None => *brake = Brake::start(folder, share),
            },
            _ => *brake = None,
        }
        Ok(())
    }

    pub fn set_family(&mut self, _family: bool) -> Result<(), String> {
        // what a member starts is always a member
        Ok(())
    }

    pub fn set_memory(&mut self, most: Option<u64>) -> Result<(), String> {
        self.memory = most;
        self.apply()
    }

    /// Share of all processors in percent.
    pub fn set_cpu(&self, percent: Option<f64>) -> Result<(), String> {
        self.cpu.set(percent);
        self.apply()
    }

    pub fn set_sending(&self, _rate: Option<u64>) -> Result<(), String> {
        Ok(())
    }

    pub fn end_sending(&self) {}
}

/// Stops a group for moments, so that on average it uses no more than its share.
struct Brake {
    /// Processors that may be busy, as the bits of a number.
    share: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Brake {
    fn start(folder: String, share: f64) -> Option<Brake> {
        let (share, stop) = (Arc::new(AtomicU64::new(share.to_bits())), Arc::new(AtomicBool::new(false)));
        let (of_thread, end) = (Arc::clone(&share), Arc::clone(&stop));
        let work = move || hold_back(&folder, &of_thread, &end);
        let thread = std::thread::Builder::new().name("hold back".to_owned()).spawn(work).ok()?;
        Some(Brake { share, stop, thread: Some(thread) })
    }

    fn set(&self, share: f64) {
        self.share.store(share.to_bits(), Ordering::Relaxed);
    }
}

impl Drop for Brake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Microseconds of processor time a group has used so far.
fn time_used(folder: &str) -> Option<f64> {
    let text = read(format!("{folder}/cpu.stat"))?;
    text.lines().find_map(|line| line.strip_prefix("usage_usec "))?.trim().parse().ok()
}

fn hold_back(folder: &str, share: &AtomicU64, stop: &AtomicBool) {
    const LOOK: Duration = Duration::from_millis(8);
    /// Time that was not used is not saved up for longer than this.
    const SAVED_US: f64 = 100_000.0;
    let switch = format!("{folder}/cgroup.freeze");
    // lets the program go on if Pulse ends the wrong way: its end closes the input of this one
    let guard = std::process::Command::new("sh")
        .args(["-c", "cat; echo 0 > \"$1\"", "pulse", &switch])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    let Ok(mut guard) = guard else { return };
    let mut may_use = time_used(folder).unwrap_or(0.0);
    let mut last = Instant::now();
    let mut frozen = false;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(LOOK);
        // the group is gone with its last member
        let Some(used) = time_used(folder) else { break };
        let share = f64::from_bits(share.load(Ordering::Relaxed));
        let now = Instant::now();
        may_use = (may_use + share * now.duration_since(last).as_micros() as f64).min(used + share * SAVED_US);
        last = now;
        if (used > may_use) != frozen {
            frozen = !frozen;
            let _ = std::fs::write(&switch, if frozen { "1" } else { "0" });
        }
    }
    let _ = std::fs::write(&switch, "0");
    drop(guard.stdin.take());
    let _ = guard.wait();
}

/// Pausing a program for the sake of the graphics card needs numbers that Linux does not give.
pub struct Hold;

impl Hold {
    pub fn possible() -> bool {
        false
    }

    pub fn new(_grip: &Grip) -> Result<Hold, String> {
        Err("Only on Windows.".to_owned())
    }

    pub fn pause(&mut self, _grip: &Grip, _on: bool) {}
}

pub struct Cards;

impl Cards {
    pub fn new() -> Cards {
        Cards
    }

    pub fn engines(&self) -> usize {
        0
    }

    pub fn time_of(&self, _grip: &Grip) -> Vec<u64> {
        Vec::new()
    }

    pub fn nvidia_loads(&mut self) -> Vec<Vec<(u32, u32)>> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the service manager of the user: `cargo test -- --ignored live_limit`
    #[test]
    #[ignore]
    fn live_limit_holds_a_busy_program() {
        let mut busy = std::process::Command::new("sh").args(["-c", "while :; do :; done"]).spawn().unwrap();
        let grip = Grip::open(busy.id(), 0.0).unwrap();
        let ticks = || stat_of(grip.pid).map_or(0.0, |(_, f)| f[11].parse::<f64>().unwrap() + f[12].parse::<f64>().unwrap());
        // percent of one processor
        let share = |seconds: f64| {
            let (before, began) = (ticks(), Instant::now());
            std::thread::sleep(Duration::from_secs_f64(seconds));
            (ticks() - before) / unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64 / began.elapsed().as_secs_f64() * 100.0
        };
        let free = share(1.5);
        let mut group = Group::new(true).unwrap();
        let processors = std::thread::available_parallelism().unwrap().get() as f64;
        let asked = 30.0;
        let results = (group.set_cpu(Some(asked / processors)), group.set_memory(Some(200 << 20)), group.add(&grip));
        std::thread::sleep(Duration::from_millis(500));
        let (held, members, folder) = (share(3.0), group.pids(), group.folder());
        let memory = folder.as_ref().and_then(|folder| read(format!("{folder}/memory.max")));
        busy.kill().unwrap();
        let _ = busy.wait();
        println!("{results:?}, free {free:.0} %, held {held:.0} %, members {members:?}, {folder:?}, memory {memory:?}");
        assert!(free > 70.0 && held < asked * 1.3 && held > asked * 0.5);
        assert!(members.contains(&grip.pid) && memory.as_deref() == Some("209715200"));

        // lifted: nothing stays frozen
        let mut busy = std::process::Command::new("sh").args(["-c", "while :; do :; done"]).spawn().unwrap();
        let grip = Grip::open(busy.id(), 0.0).unwrap();
        let group = Group::new(true).unwrap();
        group.set_cpu(Some(5.0)).unwrap();
        group.add(&grip).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        group.set_cpu(None).unwrap();
        let ticks = || stat_of(grip.pid).map_or(0.0, |(_, f)| f[11].parse::<f64>().unwrap());
        let before = ticks();
        std::thread::sleep(Duration::from_millis(1000));
        let after = ticks();
        busy.kill().unwrap();
        let _ = busy.wait();
        assert!(after - before > 60.0, "{before} {after}");
    }
}
