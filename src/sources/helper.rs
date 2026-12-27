//! The few changes that need administrator rights (a firewall rule, a startup entry for all
//! users) are made by a second, short run of the program file: `--helper <task> …`. The system
//! asks the user once, the change is made, the helper ends. Pulse itself keeps running
//! without those rights.

use std::sync::{Arc, Mutex};

#[cfg(windows)]
use super::{command, mend, wincheck};
use super::{charge, firewall, firmware, keeper, startup, win};

/// What the helper does, straight from its command line. Returns the exit code: 0 or the
/// Windows error of what went wrong.
pub fn run(args: &[String]) -> i32 {
    match task(args) {
        Ok(()) => 0,
        Err(e) => e as i32,
    }
}

const INVALID: u32 = 87;

fn task(args: &[String]) -> Result<(), u32> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["firewall", "block", ref paths @ ..] if !paths.is_empty() => each(paths, firewall::block),
        ["firewall", "allow", ref paths @ ..] if !paths.is_empty() => each(paths, firewall::allow),
        ["firewall", "open", path, port] => firewall::open(path, port.parse().map_err(|_| INVALID)?),
        ["startup", place, key, state @ ("on" | "off")] => {
            let place = startup::Place::from_key(place).ok_or(INVALID)?;
            // only entries that are really in the list
            if !startup::list().iter().any(|i| i.place == place && i.key == key) {
                return Err(INVALID);
            }
            startup::set(place, key, state == "on").map_err(|_| 5)
        }
        // the charge limit, the fans and the clock of the graphics card; 0 = not wanted
        ["keeper", limit, resume, least, clock] => {
            let number = |text: &str| text.parse::<u8>().map_err(|_| INVALID);
            let plan = charge::Plan { limit: number(limit)?, resume: number(resume)? };
            keeper::start((plan.limit > 0).then_some(plan), number(least)?, clock.parse().map_err(|_| INVALID)?)
        }
        ["charge", "release"] => charge::release(),
        ["starts"] => crate::starts::write_slow(),
        // dead entries of the registry, each as its list and its name
        #[cfg(windows)]
        ["take-out", ref entries @ ..] if !entries.is_empty() && entries.len() % 2 == 0 => {
            let read = |pair: &[&str]| wincheck::List::from_key(pair[0]).map(|list| (list, pair[1].to_owned()));
            mend::take_out(&entries.chunks_exact(2).map(read).collect::<Option<Vec<_>>>().ok_or(INVALID)?)
        }
        // the repairs that Windows has on board; the exit code carries their results
        #[cfg(windows)]
        ["mend", tools] => Err(mend::run(tools)),
        // needs no rights, but a process of its own: it sits down in the terminal of the program
        #[cfg(windows)]
        ["signal", pid, which] => command::signal_from_here(pid.parse().map_err(|_| INVALID)?, command::Signal::from_key(which).ok_or(INVALID)?),
        _ => Err(INVALID),
    }
}

/// Whether this program may make the change itself: Windows needs no question then.
fn may(args: &[String]) -> bool {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    super::etw::is_elevated() || (matches!(args[..], ["keeper", _, _, "0", "0"] | ["charge", ..]) && charge::open_to_us())
}

/// The same change for several program files, even when it does not work for one of them.
fn each(paths: &[&str], change: fn(&str) -> Result<(), u32>) -> Result<(), u32> {
    paths.iter().fold(Ok(()), |so_far, path| change(path).and(so_far))
}

/// Why a change was not made.
struct Failure {
    code: Option<u32>,
    words: String,
}

impl Failure {
    fn words(words: &str) -> Failure {
        Failure { code: None, words: words.to_owned() }
    }
}

/// Windows' code for "not here"; only the firmware tasks mean the firmware by it.
const NOT_SUPPORTED: u32 = 50;

fn failure(args: &[String], code: u32) -> Failure {
    let firmware = args.first().is_some_and(|task| task == "keeper" || task == "charge");
    let words = if code == NOT_SUPPORTED && !firmware { concat!(system!(), " does not offer this here.").to_owned() } else { firmware::error_text(code) };
    Failure { code: Some(code), words }
}

/// Makes the change, with the question of the desktop for the password when Pulse does not run as root.
/// Blocks until it is answered.
#[cfg(not(windows))]
fn ask(_owner: isize, args: &[String]) -> Result<(), Failure> {
    if may(args) {
        return task(args).map_err(|code| failure(args, code));
    }
    let exe = std::env::current_exe().map_err(|e| Failure::words(&e.to_string()))?;
    let done = std::process::Command::new("pkexec").arg(exe).arg("--helper").args(args).stdin(std::process::Stdio::null()).status();
    match done.map(|status| status.code()) {
        Ok(Some(0)) => Ok(()),
        // what it answers itself: the window was closed, or the password was wrong
        Ok(Some(126 | 127)) => Err(Failure::words("Nobody confirmed it with the password, so nothing was changed.")),
        Ok(Some(code)) => Err(failure(args, code as u32)),
        Ok(None) => Err(Failure::words("The helper did not finish.")),
        Err(_) => Err(Failure::words("This needs the program \"pkexec\", which asks for the password, and it is not installed.")),
    }
}

/// Makes the change, with Windows' question to the user when Pulse has no administrator
/// rights. Blocks until it is answered. `owner` is the window the question belongs to.
#[cfg(windows)]
fn ask(owner: isize, args: &[String]) -> Result<(), Failure> {
    match ask_for_code(owner, args, 60_000)? {
        0 => Ok(()),
        code => Err(failure(args, code)),
    }
}

/// The code the helper ended with, after `patience` milliseconds at the latest, or why it did not begin.
#[cfg(windows)]
fn ask_for_code(owner: isize, args: &[String], patience: u32) -> Result<u32, Failure> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    /// Windows' code for "the user said no".
    const CANCELLED: u32 = 1223;
    if may(args) {
        return Ok(task(args).err().unwrap_or(0));
    }
    let exe = std::env::current_exe().map_err(|e| Failure::words(&e.to_string()))?;
    let line: Vec<String> = std::iter::once("--helper").chain(args.iter().map(String::as_str)).map(quote).collect();
    let (file, line) = (win::wide(&exe.display().to_string()), win::wide(&line.join(" ")));
    // PULSE_RELAUNCH_PLAIN: without the question (tests)
    let verb = win::wide(if std::env::var_os("PULSE_RELAUNCH_PLAIN").is_some() { "open" } else { "runas" });
    unsafe {
        let com = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) >= 0;
        let mut run: SHELLEXECUTEINFOW = std::mem::zeroed();
        run.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        run.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        run.hwnd = owner;
        run.lpVerb = verb.as_ptr();
        run.lpFile = file.as_ptr();
        run.lpParameters = line.as_ptr();
        let started = ShellExecuteExW(&mut run) != 0;
        let error = if started { 0 } else { GetLastError() };
        if com {
            CoUninitialize();
        }
        if !started {
            return Err(if error == CANCELLED { Failure::words("You said no to Windows' question, so nothing was changed.") } else { failure(args, error) });
        }
        if run.hProcess == 0 {
            return Err(Failure::words("Windows did not say how it went."));
        }
        let ended = WaitForSingleObject(run.hProcess, patience) == WAIT_OBJECT_0;
        let mut code = 0u32;
        GetExitCodeProcess(run.hProcess, &mut code);
        CloseHandle(run.hProcess);
        if ended { Ok(code) } else { Err(Failure::words("The helper did not finish in time.")) }
    }
}

/// One argument the way every Windows program reads it back.
pub fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                // backslashes in front of a quote count double, the quote gets one of its own
                out.extend(std::iter::repeat('\\').take(slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat('\\').take(slashes));
    out.push('"');
    out
}

#[derive(Default)]
struct State {
    running: Option<String>,
    /// How the last change went: whether it worked, and the words for it.
    said: Option<(bool, String)>,
    /// Windows' code when it did not work.
    failed: Option<u32>,
}

/// A change on its way: runs beside the window, which shows how far it is.
#[derive(Clone, Default)]
pub struct Job(Arc<Mutex<State>>);

impl Job {
    /// `what` names the change while it waits, `done` when it worked. One at a time.
    pub fn start(&self, ctx: &egui::Context, args: &[&str], what: &str, done: &str, after: impl FnOnce(bool) + Send + 'static) {
        {
            let Ok(mut state) = self.0.lock() else { return };
            if state.running.is_some() {
                return;
            }
            *state = State { running: Some(what.to_owned()), ..State::default() };
        }
        // asked for here: only the thread of the window knows it
        let owner = win::active_window();
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let (slot, ctx, done) = (self.clone(), ctx.clone(), done.to_owned());
        let started = std::thread::Builder::new().name("administrator change".to_owned()).spawn(move || {
            // without a window in use the question would only blink in the taskbar
            let front = if owner == 0 { crate::tray::come_to_front() } else { None };
            let result = ask(front.map_or(owner, |(hidden, _)| hidden), &args);
            if let Some((_, before)) = front {
                crate::tray::give_back(before);
            }
            after(result.is_ok());
            if let Ok(mut state) = slot.0.lock() {
                state.running = None;
                state.said = Some(match result {
                    Ok(()) => (true, done),
                    Err(why) => {
                        state.failed = why.code;
                        (false, why.words)
                    }
                });
            }
            ctx.request_repaint();
        });
        if started.is_err() {
            if let Ok(mut state) = self.0.lock() {
                state.running = None;
            }
        }
    }

    /// Work with administrator rights that takes its time, up to three hours. `after` makes the words for
    /// it out of the code the helper ended with, or hears why it did not begin.
    #[cfg(windows)]
    pub fn start_long(&self, ctx: &egui::Context, args: &[&str], what: &str, after: impl FnOnce(Result<u32, String>) -> Result<String, String> + Send + 'static) {
        // asked for here: only the thread of the window knows it
        let owner = win::active_window();
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        self.run(ctx, what, move || after(ask_for_code(owner, &args, 3 * 3_600_000).map_err(|why| why.words)));
    }

    /// Anything else that takes a moment: `work` returns the words for it, whether it worked or not.
    pub fn run(&self, ctx: &egui::Context, what: &str, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
        {
            let Ok(mut state) = self.0.lock() else { return };
            if state.running.is_some() {
                return;
            }
            *state = State { running: Some(what.to_owned()), ..State::default() };
        }
        let (slot, ctx) = (self.clone(), ctx.clone());
        let started = std::thread::Builder::new().name("command".to_owned()).spawn(move || {
            let result = work();
            if let Ok(mut state) = slot.0.lock() {
                state.running = None;
                state.said = Some(match result {
                    Ok(words) => (true, words),
                    Err(why) => (false, why),
                });
            }
            ctx.request_repaint();
        });
        if started.is_err() {
            if let Ok(mut state) = self.0.lock() {
                state.running = None;
            }
        }
    }

    pub fn running(&self) -> Option<String> {
        self.0.lock().ok().and_then(|s| s.running.clone())
    }

    /// How the last change went: (worked, words).
    pub fn said(&self) -> Option<(bool, String)> {
        self.0.lock().ok().and_then(|s| s.said.clone())
    }

    /// The code of what went wrong, when there is one.
    pub fn failed(&self) -> Option<u32> {
        self.0.lock().ok().and_then(|s| s.failed)
    }

    pub fn forget(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.said = None;
            state.failed = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Windows makes of a command line.
    #[cfg(windows)]
    fn read_back(line: &str) -> Vec<String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
        let wide = win::wide(&format!("pulse.exe {line}"));
        let mut count = 0i32;
        let list = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut count) };
        assert!(!list.is_null());
        let out = (1..count as usize)
            .map(|i| unsafe {
                let text = *list.add(i);
                let length = (0..).take_while(|n| *text.add(*n) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
            })
            .collect();
        unsafe { LocalFree(list as _) };
        out
    }

    #[test]
    #[cfg(windows)]
    fn arguments_arrive_unchanged() {
        let args = ["startup", "machine", "Name with \"quotes\"", "", "C:\\Program Files\\A b\\", "C:\\plain\\", "a\\\\\"b", "tab\there", "\u{fc}\u{df}\u{1f642}"];
        let line: Vec<String> = args.iter().map(|a| quote(a)).collect();
        assert_eq!(read_back(&line.join(" ")), args);
    }

    #[test]
    fn unknown_tasks_are_refused() {
        let run = |args: &[&str]| run(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert_eq!(run(&[]), INVALID as i32);
        assert_eq!(run(&["startup", "machine", "there is no such entry", "off"]), INVALID as i32);
        assert_eq!(run(&["startup", "nowhere", "x", "on"]), INVALID as i32);
        assert_eq!(run(&["firewall", "block"]), INVALID as i32);
        if firewall::AVAILABLE {
            assert_eq!(run(&["firewall", "block", "relative.exe"]), INVALID as i32);
            assert_eq!(run(&["firewall", "block", "relative.exe", "other.exe"]), INVALID as i32);
        }
        assert_eq!(run(&["firewall", "open", "C:\\Windows\\notepad.exe"]), INVALID as i32);
        assert_eq!(run(&["keeper", "50", "45"]), INVALID as i32);
        assert_eq!(run(&["keeper", "50", "45", "0"]), INVALID as i32);
        assert_eq!(run(&["keeper", "50", "45", "fast", "0"]), INVALID as i32);
        assert_eq!(run(&["keeper", "50", "45", "0", "fast"]), INVALID as i32);
        assert_eq!(run(&["charge", "more"]), INVALID as i32);
        assert_eq!(run(&["signal", "x", "interrupt"]), INVALID as i32);
        assert_eq!(run(&["signal", "12", "kill"]), INVALID as i32);
        assert_eq!(run(&["take-out", "nowhere", "x"]), INVALID as i32);
        assert_eq!(run(&["take-out", "start-user"]), INVALID as i32);
        assert_eq!(run(&["mend", "everything"]), INVALID as i32);
    }
}
