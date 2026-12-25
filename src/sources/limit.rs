//! What Windows offers to hold one program back, without administrator rights and without a
//! driver: a job object (processor time, sending rate, memory it may ask for), the working
//! set (memory it may keep in the RAM) and a pause that ends by itself when its owner is
//! gone. `limits` decides what to use when; nothing in here runs on its own.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SUSPEND_RESUME,
    PROCESS_TERMINATE,
};

use super::proc::{self, Handle};

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> HANDLE;
    fn AssignProcessToJobObject(job: HANDLE, process: HANDLE) -> i32;
    fn SetInformationJobObject(job: HANDLE, class: u32, info: *const c_void, length: u32) -> i32;
    fn QueryInformationJobObject(job: HANDLE, class: u32, info: *mut c_void, length: u32, needed: *mut u32) -> i32;
    fn SetProcessWorkingSetSizeEx(process: HANDLE, least: usize, most: usize, flags: u32) -> i32;
    fn GetProcessWorkingSetSizeEx(process: HANDLE, least: *mut usize, most: *mut usize, flags: *mut u32) -> i32;
}

/// Sending rate that is as good as none. Windows only holds back connections that were
/// opened while a rate was in force, so an unlimited job still gets this one: a limit set
/// later then works on the connections that are open by that time.
const FREE_RATE: u64 = 10_000_000_000;

/// A process that can be measured and held back.
pub struct Grip {
    process: Handle,
    pub pid: u32,
}

impl Grip {
    /// Opens the process `pid`, provided that it still is the one started at `created`
    /// (unix seconds, 0 = not known).
    pub fn open(pid: u32, created: f64) -> Result<Grip, String> {
        let access = PROCESS_QUERY_LIMITED_INFORMATION
            | PROCESS_QUERY_INFORMATION
            | PROCESS_SET_QUOTA
            | PROCESS_TERMINATE
            | PROCESS_SET_INFORMATION
            | PROCESS_SUSPEND_RESUME;
        let process = proc::open(pid, access)?;
        if proc::critical(&process) {
            return Err("Windows cannot run without this program, so Pulse does not limit it.".to_owned());
        }
        let grip = Grip { process, pid };
        match grip.created() {
            Some(born) if created > 0.0 && (born - created).abs() > 1.0 => Err(proc::explain(87)),
            _ => Ok(grip),
        }
    }

    fn created(&self) -> Option<f64> {
        let mut times = [0u64; 4];
        let base = times.as_mut_ptr() as *mut windows_sys::Win32::Foundation::FILETIME;
        let ok = unsafe { GetProcessTimes(self.process.0, base, base.add(1), base.add(2), base.add(3)) };
        (ok != 0 && times[0] > 0).then(|| times[0] as f64 / 1e7 - 11_644_473_600.0)
    }

    /// Bytes received and sent since the program started.
    pub fn network(&self) -> Option<(u64, u64)> {
        network_of(&self.process)
    }

    /// Most memory the program may keep in the RAM; what does not fit goes to the page file
    /// and the program becomes slower. `None` lifts the cap.
    pub fn cap_memory(&self, most: Option<u64>) -> Result<(), String> {
        const MIN_DISABLE: u32 = 0x2;
        const MAX_ENABLE: u32 = 0x4;
        const MAX_DISABLE: u32 = 0x8;
        const LEAST: usize = 200 << 10;
        // Windows' own starting values, which without the flag are only a hint
        const USUAL: usize = 1_413_120;
        let (most, flags) = match most {
            Some(bytes) => ((bytes as usize).max(LEAST * 4), MIN_DISABLE | MAX_ENABLE),
            None => (USUAL, MIN_DISABLE | MAX_DISABLE),
        };
        if unsafe { SetProcessWorkingSetSizeEx(self.process.0, LEAST, most, flags) } == 0 {
            return Err(proc::explain(unsafe { GetLastError() }));
        }
        Ok(())
    }

    /// The cap in force, whoever set it.
    pub fn memory_cap(&self) -> Option<u64> {
        let (mut least, mut most, mut flags) = (0usize, 0usize, 0u32);
        let ok = unsafe { GetProcessWorkingSetSizeEx(self.process.0, &mut least, &mut most, &mut flags) };
        (ok != 0 && flags & 0x4 != 0).then_some(most as u64)
    }
}

/// Bytes received and sent since the start of a process (`ProcessNetworkIoCounters`). Older
/// versions of Windows do not know the question.
fn network_of(process: &Handle) -> Option<(u64, u64)> {
    const NETWORK_COUNTERS: u32 = 114;
    let mut bytes = [0u64; 2];
    let status = unsafe { proc::NtQueryInformationProcess(process.0, NETWORK_COUNTERS, bytes.as_mut_ptr() as *mut c_void, 16, std::ptr::null_mut()) };
    (status == 0).then_some((bytes[0], bytes[1]))
}

/// A view on the same numbers of a process that nobody holds back. Kept open, a reading costs
/// next to nothing.
pub struct Traffic(Handle);

impl Traffic {
    /// Nothing when Windows refuses.
    pub fn of(pid: u32) -> Option<Traffic> {
        let traffic = Traffic(proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?);
        traffic.totals().map(|_| traffic)
    }

    pub fn totals(&self) -> Option<(u64, u64)> {
        network_of(&self.0)
    }
}

/// Several processes that share limits. A process can join but never leave: limits are
/// lifted by switching them off, and the group stays usable for the next limit.
pub struct Group {
    job: Handle,
    family: bool,
    memory: Option<u64>,
}

impl Group {
    /// With `family`, programs started by a member belong to the group as well.
    pub fn new(family: bool) -> Result<Group, String> {
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job == 0 {
            return Err(proc::explain(unsafe { GetLastError() }));
        }
        let group = Group { job: Handle(job), family, memory: None };
        group.bounds()?;
        Ok(group)
    }

    fn set<T>(&self, class: u32, value: &T) -> Result<(), String> {
        let ok = unsafe { SetInformationJobObject(self.job.0, class, value as *const T as *const c_void, std::mem::size_of::<T>() as u32) };
        if ok == 0 {
            Err(proc::explain(unsafe { GetLastError() }))
        } else {
            Ok(())
        }
    }

    /// Joins a process; the error is Windows' code.
    pub fn add(&self, grip: &Grip) -> Result<(), u32> {
        if unsafe { AssignProcessToJobObject(self.job.0, grip.process.0) } == 0 {
            Err(unsafe { GetLastError() })
        } else {
            Ok(())
        }
    }

    /// The living members, also those that joined by being started from one.
    pub fn pids(&self) -> Vec<u32> {
        const PROCESS_LIST: u32 = 3;
        // two counters, then the numbers; a longer list is asked for once more
        let mut words = vec![0usize; 64];
        for _ in 0..4 {
            let bytes = std::mem::size_of_val(&words[..]) as u32;
            let ok = unsafe { QueryInformationJobObject(self.job.0, PROCESS_LIST, words.as_mut_ptr() as *mut c_void, bytes, std::ptr::null_mut()) };
            let (assigned, listed) = (words[0] as u32 as usize, words[0] >> 32);
            if ok != 0 || listed >= assigned && listed > 0 {
                return words[1..].iter().take(listed).map(|pid| *pid as u32).collect();
            }
            words = vec![0; assigned + 64];
        }
        Vec::new()
    }

    /// Who belongs to the group, and how much memory its members may ask for together.
    fn bounds(&self) -> Result<(), String> {
        const EXTENDED_LIMITS: u32 = 9;
        const JOB_MEMORY: u64 = 0x200;
        // a program that starts others outside its own job keeps being able to
        const BREAKAWAY_OK: u64 = 0x800;
        const SILENT_BREAKAWAY_OK: u64 = 0x1000;
        // JOBOBJECT_EXTENDED_LIMIT_INFORMATION: the flags are the third field, the memory of
        // the job the sixteenth
        let mut limits = [0u64; 18];
        limits[2] = BREAKAWAY_OK | if self.family { 0 } else { SILENT_BREAKAWAY_OK };
        if let Some(bytes) = self.memory {
            limits[2] |= JOB_MEMORY;
            limits[15] = bytes;
        }
        self.set(EXTENDED_LIMITS, &limits)
    }

    pub fn set_family(&mut self, family: bool) -> Result<(), String> {
        self.family = family;
        self.bounds()
    }

    /// Memory the members may ask for together; more is refused by Windows.
    pub fn set_memory(&mut self, most: Option<u64>) -> Result<(), String> {
        self.memory = most;
        self.bounds()
    }

    /// Share of all processors in percent.
    pub fn set_cpu(&self, percent: Option<f64>) -> Result<(), String> {
        const CPU_RATE: u32 = 15;
        const ENABLE: u32 = 1;
        const HARD_CAP: u32 = 4;
        match percent {
            Some(p) => self.set(CPU_RATE, &[ENABLE | HARD_CAP, (p * 100.0).round().clamp(1.0, 10_000.0) as u32]),
            None => self.set(CPU_RATE, &[0u32, 0]),
        }
    }

    /// Bytes per second the members may send together, or no limit. Has to be called after
    /// the first process joined.
    pub fn set_sending(&self, rate: Option<u64>) -> Result<(), String> {
        const ENABLE_AND_CAP: u64 = 1 | 2;
        self.set(NET_RATE, &[rate.unwrap_or(FREE_RATE).clamp(1, FREE_RATE), ENABLE_AND_CAP])
    }

    /// Switches the sending rate off for good.
    pub fn end_sending(&self) {
        let _ = self.set(NET_RATE, &[0u64, 0]);
    }
}

const NET_RATE: u32 = 32;

type CreateStateChange = unsafe extern "system" fn(*mut HANDLE, u32, *const c_void, HANDLE, u64) -> i32;
type ChangeState = unsafe extern "system" fn(HANDLE, HANDLE, u32, *const c_void, usize, u64) -> i32;

/// The two calls of Windows 11; an import by name would keep Pulse from starting on 10.
fn state_calls() -> Option<(CreateStateChange, ChangeState)> {
    static CALLS: OnceLock<Option<(CreateStateChange, ChangeState)>> = OnceLock::new();
    *CALLS.get_or_init(|| {
        let create = library_call("ntdll.dll", b"NtCreateProcessStateChange\0")?;
        let change = library_call("ntdll.dll", b"NtChangeProcessState\0")?;
        Some(unsafe { (std::mem::transmute::<usize, CreateStateChange>(create), std::mem::transmute::<usize, ChangeState>(change)) })
    })
}

fn library_call(library: &str, name: &[u8]) -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
    let library = super::win::wide(library);
    unsafe {
        let mut module = GetModuleHandleW(library.as_ptr());
        if module == 0 {
            module = LoadLibraryW(library.as_ptr());
        }
        if module == 0 {
            return None;
        }
        GetProcAddress(module, name.as_ptr()).map(|call| call as usize)
    }
}

/// The right to pause a process. The process goes on by itself when this is dropped, also
/// when Pulse is ended by force.
pub struct Hold {
    state: Handle,
    paused: bool,
}

impl Hold {
    /// Only Windows 11 has a pause that cannot be left behind.
    pub fn possible() -> bool {
        state_calls().is_some()
    }

    pub fn new(grip: &Grip) -> Result<Hold, String> {
        let (create, _) = state_calls().ok_or("Needs Windows 11: only there can Pulse pause a program in a way that ends by itself when Pulse is closed.")?;
        const CHANGE_STATE: u32 = 1;
        let mut state: HANDLE = 0;
        let status = unsafe { create(&mut state, CHANGE_STATE, std::ptr::null(), grip.process.0, 0) };
        if status != 0 || state == 0 {
            return Err(proc::explain(if status as u32 == 0xC000_0022 { 5 } else { status as u32 }));
        }
        Ok(Hold { state: Handle(state), paused: false })
    }

    pub fn pause(&mut self, grip: &Grip, on: bool) {
        if self.paused == on {
            return;
        }
        if let Some((_, change)) = state_calls() {
            const SUSPEND: u32 = 0;
            const RESUME: u32 = 1;
            let status = unsafe { change(self.state.0, grip.process.0, if on { SUSPEND } else { RESUME }, std::ptr::null(), 0, 0) };
            if status == 0 {
                self.paused = on;
            }
        }
    }
}

// ---- time on the graphics cards -------------------------------------------------

type KernelCall = unsafe extern "system" fn(*mut c_void) -> i32;

fn graphics_call(name: &[u8]) -> Option<KernelCall> {
    library_call("gdi32.dll", name).map(|call| unsafe { std::mem::transmute::<usize, KernelCall>(call) })
}

/// Counts how long one program keeps the graphics cards busy. Windows does this for every
/// card, except for the CUDA work of NVIDIA cards, which only NVIDIA's driver knows.
pub struct Cards {
    ask: Option<KernelCall>,
    /// Address of each card and how many engines it has.
    cards: Vec<([u32; 2], u32)>,
    nvidia: Option<nvml_wrapper::Nvml>,
    /// Newest sample seen of each NVIDIA card.
    seen: Vec<u64>,
}

impl Cards {
    pub fn new() -> Cards {
        let ask = graphics_call(b"D3DKMTQueryStatistics\0");
        let mut cards = Cards { ask, cards: Vec::new(), nvidia: nvml_wrapper::Nvml::init().ok(), seen: Vec::new() };
        for address in adapters() {
            const ADAPTER: u32 = 0;
            if let Some(answer) = cards.question(ADAPTER, address, 0, 0) {
                let engines = answer[1];
                if (1..=64).contains(&engines) {
                    cards.cards.push((address, engines));
                }
            }
        }
        cards.seen = vec![0; cards.nvidia.as_ref().and_then(|n| n.device_count().ok()).unwrap_or(0) as usize];
        cards
    }

    fn question(&self, kind: u32, card: [u32; 2], process: HANDLE, engine: u32) -> Option<[u32; 2]> {
        // D3DKMT_QUERYSTATISTICS: kind, card, process, the answer (0x308 bytes), the engine
        const PROCESS: usize = 16 / 8;
        const ANSWER: usize = 24 / 8;
        const ENGINE: usize = ANSWER + 0x308 / 8;
        let mut words = [0u64; 512];
        words[0] = kind as u64 | (card[0] as u64) << 32;
        words[1] = card[1] as u64;
        words[PROCESS] = process as u64;
        words[ENGINE] = engine as u64;
        let status = unsafe { self.ask?(words.as_mut_ptr() as *mut c_void) };
        (status == 0).then_some([words[ANSWER] as u32, (words[ANSWER] >> 32) as u32])
    }

    pub fn engines(&self) -> usize {
        self.cards.iter().map(|(_, engines)| *engines as usize).sum()
    }

    /// Running time of a program on every engine so far, in units of 100 ns, one after the
    /// other for all cards.
    pub fn time_of(&self, grip: &Grip) -> Vec<u64> {
        const PROCESS_ENGINE: u32 = 6;
        let mut times = Vec::with_capacity(self.engines());
        for (card, engines) in &self.cards {
            for engine in 0..*engines {
                let answer = self.question(PROCESS_ENGINE, *card, grip.process.0, engine);
                times.push(answer.map_or(0, |a| a[0] as u64 | (a[1] as u64) << 32));
            }
        }
        times
    }

    /// New samples of NVIDIA's driver, which come about once a second: for every card the
    /// load by program in percent. A card without news is left out.
    pub fn nvidia_loads(&mut self) -> Vec<Vec<(u32, u32)>> {
        let mut loads = Vec::new();
        let Some(nvml) = &self.nvidia else { return loads };
        for (index, seen) in self.seen.iter_mut().enumerate() {
            let Ok(card) = nvml.device_by_index(index as u32) else { continue };
            let Ok(samples) = card.process_utilization_stats(*seen) else { continue };
            let newest = samples.iter().map(|s| s.timestamp).max().unwrap_or(0);
            if newest <= *seen {
                continue;
            }
            let mut load: Vec<(u32, u32)> = Vec::new();
            for sample in samples.iter().filter(|s| s.timestamp > *seen) {
                // of several samples of one program only the last counts
                match load.iter_mut().find(|(pid, _)| *pid == sample.pid) {
                    Some(entry) => entry.1 = sample.sm_util,
                    None => load.push((sample.pid, sample.sm_util)),
                }
            }
            *seen = newest;
            loads.push(load);
        }
        loads
    }
}

/// The addresses of all graphics cards, as Windows numbers them since the last start.
fn adapters() -> Vec<[u32; 2]> {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Adapter {
        handle: u32,
        address: [u32; 2],
        sources: u32,
        regions: i32,
    }
    #[repr(C)]
    struct Adapters {
        count: u32,
        list: *mut Adapter,
    }
    let (Some(list_all), Some(close)) = (graphics_call(b"D3DKMTEnumAdapters2\0"), graphics_call(b"D3DKMTCloseAdapter\0")) else {
        return Vec::new();
    };
    let mut list = [Adapter::default(); 32];
    let mut request = Adapters { count: list.len() as u32, list: list.as_mut_ptr() };
    if unsafe { list_all(&mut request as *mut Adapters as *mut c_void) } != 0 {
        return Vec::new();
    }
    let found = &mut list[..(request.count as usize).min(32)];
    for adapter in found.iter_mut() {
        unsafe {
            close(&mut adapter.handle as *mut u32 as *mut c_void);
        }
    }
    found.iter().map(|a| a.address).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_can_be_measured() {
        let me = Grip::open(std::process::id(), 0.0).unwrap();
        assert!(me.created().unwrap() > 1.6e9);
        assert!(me.memory_cap().is_none());
        let cards = Cards::new();
        assert_eq!(cards.time_of(&me).len(), cards.engines());
        assert!(Grip::open(std::process::id(), 1.0).is_err(), "another start time is another program");
    }

    #[test]
    fn a_group_takes_every_limit() {
        let mut group = Group::new(false).unwrap();
        group.set_cpu(Some(25.0)).unwrap();
        group.set_cpu(None).unwrap();
        group.set_memory(Some(1 << 30)).unwrap();
        group.set_memory(None).unwrap();
        group.set_family(true).unwrap();
    }
}
