//! Keys and buttons as Windows hands them to Pulse's own windows, for the check of a PC: the window library
//! tells neither which of two equal keys it was nor the exact moment. It listens only while that check is
//! open, only to what is meant for Pulse, and keeps nothing beyond the next picture of the window.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK_EX};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDBLCLK, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::keyboard::{Button, Event, What, NO_PLACE, SECOND};

/// Every key can be told from every other one here.
pub const EXACT: bool = true;

const KEYS: u8 = 1;
const BUTTONS: u8 = 2;
/// More than anybody presses between two pictures.
const MOST: usize = 512;

static LISTENING: AtomicU8 = AtomicU8::new(0);
static HEARD: Mutex<Vec<Event>> = Mutex::new(Vec::new());
static WINDOW: OnceLock<egui::Context> = OnceLock::new();

/// Which of them are wanted. Keys are then kept from the window, so that Tab and Enter do nothing else.
pub fn listen(ctx: &egui::Context, keys: bool, buttons: bool) {
    let _ = WINDOW.set(ctx.clone());
    let wanted = if keys { KEYS } else { 0 } | if buttons { BUTTONS } else { 0 };
    if LISTENING.swap(wanted, Ordering::Relaxed) != wanted {
        take();
    }
}

/// What happened since the last call.
pub fn take() -> Vec<Event> {
    HEARD.lock().map(|mut heard| std::mem::take(&mut *heard)).unwrap_or_default()
}

/// For every message on its way to a window of Pulse. True when it goes no further.
pub fn pass(message: *const c_void) -> bool {
    let wanted = LISTENING.load(Ordering::Relaxed);
    if wanted == 0 || message.is_null() {
        return false;
    }
    // SAFETY: the window library hands over the message it has just taken from the queue.
    let message = unsafe { &*message.cast::<MSG>() };
    let what = read(message.message, message.wParam, message.lParam);
    let Some(what) = what.filter(|what| wanted & if matches!(what, What::Key { .. }) { KEYS } else { BUTTONS } != 0) else { return false };
    if let Ok(mut heard) = HEARD.lock() {
        // "Alt Gr" is sent as Ctrl and Alt at the same moment, and only one of them was pressed
        let twin = |last: &Event| last.ms == message.time && matches!(last.what, What::Key { place: 0x1d, .. });
        if matches!(what, What::Key { place, .. } if place == SECOND | 0x38) && heard.last().is_some_and(twin) {
            heard.pop();
        }
        if heard.len() < MOST {
            heard.push(Event { what, ms: message.time });
        }
    }
    if let Some(window) = WINDOW.get() {
        window.request_repaint();
    }
    // buttons still do in the window what they always do
    matches!(what, What::Key { .. })
}

fn read(message: u32, first: usize, second: isize) -> Option<What> {
    let button = |button: Button, down: bool| Some(What::Button { button, down });
    // back and forward tell in the upper half which of them it was
    let side = if first >> 16 & 0xffff == 2 { Button::Forward } else { Button::Back };
    let turn = f32::from((first >> 16) as u16 as i16) / 120.0;
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            const VK_F4: usize = 0x73;
            // Alt+F4 closes the window as ever
            if first == VK_F4 && message == WM_SYSKEYDOWN {
                return None;
            }
            let told = second as u32;
            let number = (told >> 16 & 0xff) as u16;
            let place = match number | if told >> 24 & 1 != 0 { SECOND } else { 0 } {
                // a shift that nobody has pressed: the keyboard sends it along with an arrow
                0x12a => return None,
                0x136 => 0x36,
                0 | SECOND => NO_PLACE | first as u16,
                place => place,
            };
            let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
            Some(What::Key { place, kind: first as u16, down, again: down && told >> 30 & 1 != 0 })
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => button(Button::Left, true),
        WM_LBUTTONUP => button(Button::Left, false),
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => button(Button::Right, true),
        WM_RBUTTONUP => button(Button::Right, false),
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => button(Button::Middle, true),
        WM_MBUTTONUP => button(Button::Middle, false),
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => button(side, true),
        WM_XBUTTONUP => button(side, false),
        WM_MOUSEWHEEL => Some(What::Wheel { turn, sideways: false }),
        WM_MOUSEHWHEEL => Some(What::Wheel { turn, sideways: true }),
        _ => None,
    }
}

/// What the key at this place writes with the language that is chosen now.
pub fn letter(place: u16) -> Option<char> {
    if place >= SECOND {
        return None;
    }
    // SAFETY: plain questions to the list of the keyboard.
    let told = unsafe {
        let kind = MapVirtualKeyW(u32::from(place), MAPVK_VSC_TO_VK_EX);
        MapVirtualKeyW(kind, MAPVK_VK_TO_CHAR)
    };
    // the highest bit marks an accent that waits for the next letter
    char::from_u32(told & 0x7fff_ffff).filter(|letter| !letter.is_control() && !letter.is_whitespace())
}

/// The keyboard of Europe has one key more. The language tells which one is likely.
pub fn european() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
    // SAFETY: 0 stands for this thread.
    let language = (unsafe { GetKeyboardLayout(0) } as usize & 0xffff) as u16;
    is_european(language)
}

fn is_european(language: u16) -> bool {
    // English of Britain and Ireland; of the others the main language decides
    if language & 0x3ff == 0x09 {
        return matches!(language, 0x0809 | 0x1809);
    }
    // Czech, Danish, German, Greek, Spanish, Finnish, French, Hungarian, Icelandic, Italian, Norwegian, Portuguese, Romanian, Croatian and
    // Serbian, Slovak, Swedish, Turkish, Slovenian, Estonian, Latvian
    const WITH_ONE_MORE: [u16; 20] = [0x05, 0x06, 0x07, 0x08, 0x0a, 0x0b, 0x0c, 0x0e, 0x0f, 0x10, 0x14, 0x16, 0x18, 0x1a, 0x1b, 0x1d, 0x1f, 0x24, 0x25, 0x26];
    WITH_ONE_MORE.contains(&(language & 0x3ff)) && language != 0x0c0c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_read() {
        let key = |place: u16, kind: u16, down: bool, again: bool| Some(What::Key { place, kind, down, again });
        assert_eq!(read(WM_KEYDOWN, 0x41, 0x001e_0001), key(0x1e, 0x41, true, false));
        assert_eq!(read(WM_KEYDOWN, 0x41, 0x401e_0001), key(0x1e, 0x41, true, true), "held down");
        assert_eq!(read(WM_KEYUP, 0x41, 0xc01e_0001u32 as i32 as isize), key(0x1e, 0x41, false, false));
        assert_eq!(read(WM_KEYDOWN, 0x25, 0x014b_0001), key(0x14b, 0x25, true, false), "an arrow, not the 4 of the pad");
        assert_eq!(read(WM_KEYDOWN, 0x10, 0x0136_0001), key(0x36, 0x10, true, false), "the right shift has one place");
        assert_eq!(read(WM_KEYDOWN, 0x10, 0x012a_0001), None, "sent by the keyboard on its own");
        assert_eq!(read(WM_KEYDOWN, 0xaf, 1), key(NO_PLACE | 0xaf, 0xaf, true, false));
        assert_eq!(read(WM_SYSKEYDOWN, 0x73, 0x203e_0001), None, "Alt+F4 still closes");
        assert_eq!(read(WM_XBUTTONDOWN, 0x0002_0040, 0), Some(What::Button { button: Button::Forward, down: true }));
        assert_eq!(read(WM_MOUSEWHEEL, 0xff88_0000, 0), Some(What::Wheel { turn: -1.0, sideways: false }));
        assert_eq!(read(0x0200, 0, 0), None);
    }

    #[test]
    fn languages_have_their_keyboards() {
        assert!(is_european(0x0407) && is_european(0x0809) && is_european(0x040c));
        assert!(!is_european(0x0409) && !is_european(0x0420) && !is_european(0x4009) && !is_european(0x0c0c));
        println!("here: european {}, A is {:?}, the key left of 1 is {:?}", european(), letter(0x1e), letter(0x29));
    }
}
