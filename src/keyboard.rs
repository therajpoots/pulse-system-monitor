//! A keyboard to draw and to try: where each key lies, what is written on it, and what happened to it.
//! Keys are known by their place, the number that the keyboard itself sends, not by what they write.

/// The bit of the second set of keys, such as the arrows and the right Ctrl.
pub const SECOND: u16 = 0x100;
/// In front of the number of a key that tells no place, such as a key for the volume.
pub const NO_PLACE: u16 = 0x8000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    /// `kind` is Windows' own number for what the key does; `again` when it is held down.
    Key { place: u16, kind: u16, down: bool, again: bool },
    Button { button: Button, down: bool },
    /// 1 for a notch of a wheel; up and to the right are positive.
    Wheel { turn: f32, sideways: bool },
}

/// Something that was pressed, and when, in milliseconds of the system.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Event {
    pub what: What,
    pub ms: u32,
}

/// A key of the drawing, in widths of a letter.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cap {
    pub place: u16,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// What is on it when no letter is.
    pub name: &'static str,
    /// Every keyboard has it. The others are only there on some.
    pub needed: bool,
}

/// The gap below the row with F1 to F12, and the one in front of the arrows and of the number pad.
const SPLIT: f32 = 0.4;
pub const ROWS: f32 = 6.0 + SPLIT;
const MAIN_W: f32 = 15.0;
const ARROWS: f32 = MAIN_W + SPLIT;
const PAD: f32 = ARROWS + 3.0 + SPLIT;

/// How wide the drawing is.
pub fn width(pad: bool) -> f32 {
    if pad { PAD + 4.0 } else { ARROWS + 3.0 }
}

/// The keys. `iso`: the keyboard of Europe with one key more and a high Enter. `pad`: with numbers on
/// the right.
pub fn caps(iso: bool, pad: bool) -> Vec<Cap> {
    let mut keys = Vec::with_capacity(105);
    let mut row = |y: f32, from: f32, list: &[(u16, f32, &'static str, bool)]| {
        let mut x = from;
        for (place, w, name, needed) in list {
            // 0 stands for a gap
            if *place != 0 {
                keys.push(Cap { place: *place, x, y, w: *w, h: 1.0, name, needed: *needed });
            }
            x += w;
        }
    };
    let letters = |from: u16, count: u16| (from..from + count).map(|place| (place, 1.0, "", true)).collect::<Vec<_>>();
    // the row of Esc
    row(
        0.0,
        0.0,
        &[
            (0x01, 1.0, "Esc", true), (0, 1.0, "", false),
            (0x3b, 1.0, "F1", true), (0x3c, 1.0, "F2", true), (0x3d, 1.0, "F3", true), (0x3e, 1.0, "F4", true), (0, 0.5, "", false),
            (0x3f, 1.0, "F5", true), (0x40, 1.0, "F6", true), (0x41, 1.0, "F7", true), (0x42, 1.0, "F8", true), (0, 0.5, "", false),
            (0x43, 1.0, "F9", true), (0x44, 1.0, "F10", true), (0x57, 1.0, "F11", true), (0x58, 1.0, "F12", true),
        ],
    );
    let y = |n: usize| 1.0 + SPLIT + n as f32;
    let mut numbers = vec![(0x29, 1.0, "", true)];
    numbers.extend(letters(0x02, 12));
    numbers.push((0x0e, 2.0, "Backspace", true));
    row(y(0), 0.0, &numbers);
    let mut first = vec![(0x0f, 1.5, "Tab", true)];
    first.extend(letters(0x10, 12));
    if !iso {
        first.push((0x2b, 1.5, "", true));
    }
    row(y(1), 0.0, &first);
    let mut second = vec![(0x3a, 1.75, "Caps Lock", true)];
    second.extend(letters(0x1e, 11));
    if iso {
        second.push((0x2b, 1.0, "", true));
    } else {
        second.push((0x1c, 2.25, "Enter", true));
    }
    row(y(2), 0.0, &second);
    let mut third = if iso { vec![(0x2a, 1.25, "Shift", true), (0x56, 1.0, "", true)] } else { vec![(0x2a, 2.25, "Shift", true)] };
    third.extend(letters(0x2c, 10));
    third.push((0x36, 2.75, "Shift", true));
    row(y(3), 0.0, &third);
    row(
        y(4),
        0.0,
        &[
            (0x1d, 1.25, "Ctrl", true), (SECOND | 0x5b, 1.25, "Win", false), (0x38, 1.25, "Alt", true), (0x39, 6.25, "Space", true),
            (SECOND | 0x38, 1.25, "Alt", true), (SECOND | 0x5c, 1.25, "Win", false), (SECOND | 0x5d, 1.25, "Menu", false), (SECOND | 0x1d, 1.25, "Ctrl", false),
        ],
    );
    row(0.0, ARROWS, &[(SECOND | 0x37, 1.0, "PrtSc", false), (0x46, 1.0, "Scroll", false), (0x45, 1.0, "Pause", false)]);
    row(y(0), ARROWS, &[(SECOND | 0x52, 1.0, "Ins", false), (SECOND | 0x47, 1.0, "Home", true), (SECOND | 0x49, 1.0, "PgUp", true)]);
    row(y(1), ARROWS, &[(SECOND | 0x53, 1.0, "Del", true), (SECOND | 0x4f, 1.0, "End", true), (SECOND | 0x51, 1.0, "PgDn", true)]);
    row(y(3), ARROWS + 1.0, &[(SECOND | 0x48, 1.0, "Up", true)]);
    row(y(4), ARROWS, &[(SECOND | 0x4b, 1.0, "Left", true), (SECOND | 0x50, 1.0, "Down", true), (SECOND | 0x4d, 1.0, "Right", true)]);
    if pad {
        row(y(0), PAD, &[(SECOND | 0x45, 1.0, "Num", true), (SECOND | 0x35, 1.0, "/", true), (0x37, 1.0, "*", true), (0x4a, 1.0, "-", true)]);
        row(y(1), PAD, &[(0x47, 1.0, "7", true), (0x48, 1.0, "8", true), (0x49, 1.0, "9", true)]);
        row(y(2), PAD, &[(0x4b, 1.0, "4", true), (0x4c, 1.0, "5", true), (0x4d, 1.0, "6", true)]);
        row(y(3), PAD, &[(0x4f, 1.0, "1", true), (0x50, 1.0, "2", true), (0x51, 1.0, "3", true)]);
        row(y(4), PAD, &[(0x52, 2.0, "0", true), (0x53, 1.0, ".", true)]);
        keys.push(Cap { place: 0x4e, x: PAD + 3.0, y: y(1), w: 1.0, h: 2.0, name: "+", needed: true });
        keys.push(Cap { place: SECOND | 0x1c, x: PAD + 3.0, y: y(3), w: 1.0, h: 2.0, name: "Enter", needed: true });
    }
    if iso {
        // the high Enter; its upper part is a little wider, which a rectangle leaves out
        keys.push(Cap { place: 0x1c, x: 13.75, y: y(1), w: 1.25, h: 2.0, name: "Enter", needed: true });
    }
    keys
}

/// The letters of the American keyboard, for where nobody tells what a key writes.
#[cfg_attr(windows, allow(dead_code))]
pub fn plain(place: u16) -> Option<char> {
    const ROWS: [(u16, &str); 5] = [(0x02, "1234567890-="), (0x10, "QWERTYUIOP[]"), (0x1e, "ASDFGHJKL;'`"), (0x2b, "\\ZXCVBNM,./"), (0x56, "\\")];
    ROWS.iter().find_map(|(first, letters)| letters.chars().nth(usize::from(place.checked_sub(*first)?)))
}

/// What the keys for sound, films and the like are called, by Windows' number for what they do.
pub fn special(kind: u16) -> Option<&'static str> {
    Some(match kind {
        0x5f => "Sleep",
        0xa6 => "Browser back",
        0xa7 => "Browser forward",
        0xa8 => "Browser refresh",
        0xaa => "Search",
        0xac => "Browser home",
        0xad => "Mute",
        0xae => "Volume down",
        0xaf => "Volume up",
        0xb0 => "Next track",
        0xb1 => "Previous track",
        0xb2 => "Stop",
        0xb3 => "Play or pause",
        0xb4 => "Mail",
        0xb5 => "Player",
        0xb6 => "Own key 1",
        0xb7 => "Calculator",
        _ => return None,
    })
}

/// The place of a key where only the window library tells of it; it does not know all of them.
pub fn place_of(key: egui::Key) -> Option<u16> {
    use egui::Key::*;
    Some(match key {
        Escape => 0x01,
        Num1 => 0x02, Num2 => 0x03, Num3 => 0x04, Num4 => 0x05, Num5 => 0x06, Num6 => 0x07, Num7 => 0x08, Num8 => 0x09, Num9 => 0x0a, Num0 => 0x0b,
        Minus => 0x0c, Equals => 0x0d, Backspace => 0x0e, Tab => 0x0f,
        Q => 0x10, W => 0x11, E => 0x12, R => 0x13, T => 0x14, Y => 0x15, U => 0x16, I => 0x17, O => 0x18, P => 0x19,
        OpenBracket => 0x1a, CloseBracket => 0x1b, Enter => 0x1c,
        A => 0x1e, S => 0x1f, D => 0x20, F => 0x21, G => 0x22, H => 0x23, J => 0x24, K => 0x25, L => 0x26, Semicolon => 0x27, Quote => 0x28, Backtick => 0x29, Backslash => 0x2b,
        Z => 0x2c, X => 0x2d, C => 0x2e, V => 0x2f, B => 0x30, N => 0x31, M => 0x32, Comma => 0x33, Period => 0x34, Slash => 0x35, Space => 0x39,
        F1 => 0x3b, F2 => 0x3c, F3 => 0x3d, F4 => 0x3e, F5 => 0x3f, F6 => 0x40, F7 => 0x41, F8 => 0x42, F9 => 0x43, F10 => 0x44, F11 => 0x57, F12 => 0x58,
        ArrowUp => SECOND | 0x48, ArrowDown => SECOND | 0x50, ArrowLeft => SECOND | 0x4b, ArrowRight => SECOND | 0x4d,
        Home => SECOND | 0x47, End => SECOND | 0x4f, PageUp => SECOND | 0x49, PageDown => SECOND | 0x51, Insert => SECOND | 0x52, Delete => SECOND | 0x53,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_key_lies_on_another_and_none_is_there_twice() {
        for (iso, pad) in [(false, false), (false, true), (true, false), (true, true)] {
            let keys = caps(iso, pad);
            for (i, a) in keys.iter().enumerate() {
                assert!(a.x + a.w <= width(pad) + 0.001 && a.y + a.h <= ROWS + 0.001, "{a:?}");
                for b in &keys[i + 1..] {
                    assert_ne!(a.place, b.place, "{a:?} {b:?}");
                    let apart = a.x + a.w <= b.x + 0.001 || b.x + b.w <= a.x + 0.001 || a.y + a.h <= b.y + 0.001 || b.y + b.h <= a.y + 0.001;
                    assert!(apart, "{iso} {pad}: {a:?} {b:?}");
                }
            }
            let expected = 87 + usize::from(iso) + if pad { 17 } else { 0 };
            assert_eq!(keys.len(), expected, "{iso} {pad}");
        }
    }

    #[test]
    fn letters_are_where_they_belong() {
        assert_eq!([0x02, 0x0d, 0x10, 0x1b, 0x1e, 0x29, 0x2b, 0x35].map(plain), ['1', '=', 'Q', ']', 'A', '`', '\\', '/'].map(Some));
        assert_eq!([0x01, 0x1c, 0x1d, 0x3b, 0x148].map(plain), [None; 5]);
    }

    #[test]
    fn the_window_library_and_the_drawing_agree() {
        let keys = caps(false, true);
        let known: Vec<u16> = egui::Key::ALL.iter().filter_map(|key| place_of(*key)).collect();
        assert!(known.len() > 70, "{}", known.len());
        assert!(known.iter().all(|place| keys.iter().any(|cap| cap.place == *place)));
    }
}
