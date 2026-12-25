//! Reads what a terminal window currently shows, to find the progress bar of a training
//! job that writes no log file. Pulse has no console of its own: it attaches to the
//! job's console for a few milliseconds, copies the visible text and lets go again.
//! Nothing is sent to the terminal and the text is only searched for progress numbers.

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{CloseHandle, BOOL, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleScreenBufferInfo, ReadConsoleOutputCharacterW, SetConsoleCtrlHandler, CONSOLE_SCREEN_BUFFER_INFO, COORD,
};

/// While attached, Ctrl+C typed in that terminal reaches Pulse too: ignore it.
unsafe extern "system" fn ignore_ctrl_c(event: u32) -> BOOL {
    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    (event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT) as BOOL
}

/// The last `lines` lines of the terminal `pid` runs in; `None` when the process has no
/// console or it belongs to another user / an elevated window.
pub fn screen_text(pid: u32, lines: i16) -> Option<String> {
    // a process can be attached to one console at a time
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().ok()?;
    unsafe {
        SetConsoleCtrlHandler(Some(ignore_ctrl_c), 1);
        if AttachConsole(pid) == 0 {
            SetConsoleCtrlHandler(Some(ignore_ctrl_c), 0);
            return None;
        }
        let text = read_attached(lines);
        FreeConsole();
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
