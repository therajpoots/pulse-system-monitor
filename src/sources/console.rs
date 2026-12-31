//! Reads what a terminal window currently shows, to find the progress bar of a training
//! job that writes no log file. Pulse has no console of its own: it attaches to the
//! job's console for a few milliseconds, copies the visible text and lets go again.
//! Nothing is sent to the terminal and the text is only searched for progress numbers.

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{CloseHandle, BOOL, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleOutputCharacterW, SetConsoleCtrlHandler, SetStdHandle, CONSOLE_SCREEN_BUFFER_INFO,
    COORD, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};

/// While attached, Ctrl+C typed in that terminal reaches Pulse too: ignore it.
unsafe extern "system" fn ignore_ctrl_c(event: u32) -> BOOL {
    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    (event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT) as BOOL
}

/// What Pulse itself was given to read from and write to; nothing, when it was opened from the desktop.
/// Attaching puts the terminal in its place, and letting go leaves dead numbers behind. Every program
/// started later is handed those, and Windows refuses to start it: "The handle is invalid".
struct Own([(u32, isize); 3]);

impl Own {
    fn remember() -> Own {
        Own([STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|which| (which, unsafe { GetStdHandle(which) })))
    }

    fn put_back(&self) {
        for (which, handle) in self.0 {
            unsafe { SetStdHandle(which, handle) };
        }
    }
}

/// The last `lines` lines of the terminal `pid` runs in; `None` when the process has no
/// console or it belongs to another user / an elevated window.
pub fn screen_text(pid: u32, lines: i16) -> Option<String> {
    // a process can be attached to one console at a time
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().ok()?;
    let own = Own::remember();
    unsafe {
        SetConsoleCtrlHandler(Some(ignore_ctrl_c), 1);
        if AttachConsole(pid) == 0 {
            SetConsoleCtrlHandler(Some(ignore_ctrl_c), 0);
            return None;
        }
        // at once: nothing else in Pulse shall write into that terminal
        own.put_back();
        let text = read_attached(lines);
        FreeConsole();
        own.put_back();
        SetConsoleCtrlHandler(Some(ignore_ctrl_c), 0);
        text
    }
}

unsafe fn read_attached(lines: i16) -> Option<String> {
    let name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
    let handle = CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, 0);
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
    if GetConsoleScreenBufferInfo(handle, &mut info) == 0 || info.dwSize.X <= 0 || info.dwSize.Y <= 0 {
        CloseHandle(handle);
        return None;
    }
    let width = info.dwSize.X.min(2000);
    // progress bars that redraw several lines can sit below the cursor: read to the end of the visible part
    let last = info.dwCursorPosition.Y.max(info.srWindow.Bottom).min(info.dwSize.Y - 1);
    let first = (last - lines + 1).max(0);
    let mut out = String::new();
    let mut row = vec![0u16; width as usize];
    for y in first..=last {
        let mut read = 0u32;
        if ReadConsoleOutputCharacterW(handle, row.as_mut_ptr(), width as u32, COORD { X: 0, Y: y }, &mut read) == 0 {
            break;
        }
        let text = String::from_utf16_lossy(&row[..(read as usize).min(row.len())]);
        out.push_str(text.trim_end());
        out.push('\n');
    }
    CloseHandle(handle);
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::time::Duration;

    use super::*;

    /// After a look into the terminal of a GPU job Pulse could start no program any more, not even its own
    /// new version.
    #[test]
    fn programs_start_after_a_look_into_a_terminal() {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const SECOND_RUN: &str = "PULSE_WITHOUT_TERMINAL";
        if std::env::var_os(SECOND_RUN).is_none() {
            // a test has a terminal and Pulse has none: a second run without one does the trial
            let name = "sources::console::tests::programs_start_after_a_look_into_a_terminal";
            let mut run = Command::new(std::env::current_exe().unwrap());
            let done = run.args(["--exact", name, "--nocapture"]).env(SECOND_RUN, "1").creation_flags(DETACHED_PROCESS).output().unwrap();
            let said = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
            assert!(done.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let pipes = Own::remember();
        // a program that is opened from the desktop has none
        let none = Own(pipes.0.map(|(which, _)| (which, 0)));
        none.put_back();
        let ping = |times: &str| {
            let mut command = Command::new("ping");
            command.args(["-n", times, "127.0.0.1"]).creation_flags(CREATE_NO_WINDOW);
            command
        };
        let mut job = ping("30").spawn().unwrap();
        let text = (0..50).find_map(|_| {
            std::thread::sleep(Duration::from_millis(100));
            screen_text(job.id(), 120).filter(|text| text.contains("127.0.0.1"))
        });
        let left = Own::remember();
        let next = ping("1").status();
        let _ = job.kill();
        let _ = job.wait();
        pipes.put_back();
        assert!(text.is_some(), "the terminal was not read");
        assert_eq!(left.0, none.0, "something was left behind");
        assert!(next.expect("a program starts").success());
    }
}
