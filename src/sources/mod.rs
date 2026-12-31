//! Where the readings come from. What speaks to the system itself is there once for Windows and once for
//! Linux (`linux/`), under the same names.

#[cfg(windows)]
pub mod bound;
#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod cardpower;
#[cfg(windows)]
pub mod clocks;
#[cfg(windows)]
pub mod command;
#[cfg(windows)]
pub mod console;
#[cfg(windows)]
pub mod datause;
#[cfg(windows)]
pub mod devices;
#[cfg(windows)]
pub mod display;
#[cfg(windows)]
pub mod doors;
#[cfg(windows)]
pub mod dxgi;
#[cfg(windows)]
pub mod etw;
#[cfg(windows)]
pub mod eventlog;
#[cfg(windows)]
pub mod fans;
#[cfg(windows)]
pub mod finger;
#[cfg(windows)]
pub mod firewall;
#[cfg(windows)]
pub mod firmware;
#[cfg(windows)]
pub mod front;
#[cfg(windows)]
pub mod fullscreen;
#[cfg(windows)]
pub mod hear;
#[cfg(windows)]
pub mod hpbios;
#[cfg(windows)]
pub mod http;
#[cfg(windows)]
pub mod icmp;
#[cfg(windows)]
pub mod junk;
#[cfg(windows)]
pub mod keeper;
#[cfg(windows)]
pub mod kernel;
#[cfg(windows)]
pub mod keys;
#[cfg(windows)]
pub mod lan;
#[cfg(windows)]
pub mod limit;
#[cfg(windows)]
pub mod mend;
#[cfg(windows)]
pub mod net;
#[cfg(windows)]
pub mod osd;
#[cfg(windows)]
pub mod package;
#[cfg(windows)]
pub mod pdh;
#[cfg(windows)]
pub mod picture;
#[cfg(windows)]
pub mod plugs;
#[cfg(windows)]
pub mod powermode;
#[cfg(windows)]
pub mod proc;
#[cfg(windows)]
pub mod rawfile;
#[cfg(windows)]
pub mod reads;
#[cfg(windows)]
pub mod reg;
#[cfg(windows)]
pub mod screens;
#[cfg(windows)]
pub mod sensors;
#[cfg(windows)]
pub mod signature;
#[cfg(windows)]
pub mod sleep;
#[cfg(windows)]
pub mod startup;
#[cfg(windows)]
pub mod stream;
#[cfg(windows)]
pub mod whose;
#[cfg(windows)]
pub mod win;
#[cfg(windows)]
pub mod wincheck;

#[cfg(not(windows))]
pub mod linux;
#[cfg(not(windows))]
pub use linux::{bound, cardpower, clocks, command, console, datause, devices, display, dxgi, etw, eventlog, fans, finger, firewall, firmware, front, fullscreen, hear, http, icmp, junk, keeper, kernel, keys, lan, limit, net, osd, package, pdh, picture, plugs, powermode, proc, rawfile, screens, sensors, signature, sleep, startup, stream, whose, win};

pub mod charge;
pub mod flows;
pub mod folder;
pub mod helper;
pub mod naps;
pub mod nets;
pub mod nvml;
pub mod ping;
#[cfg(feature = "samples")]
pub mod demo;
#[cfg(feature = "samples")]
pub mod flow_samples;
#[cfg(all(feature = "samples", windows))]
pub mod frame_samples;
#[cfg(feature = "samples")]
pub mod history_samples;
#[cfg(feature = "samples")]
pub mod sample_laptop;

/// Words as they stand in the address of a web search.
pub fn in_address(words: &str) -> String {
    let mut query = String::new();
    for b in words.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => query.push(b as char),
            b' ' => query.push('+'),
            _ => query += &format!("%{b:02X}"),
        }
    }
    query
}

#[test]
fn a_search_survives_the_address() {
    assert_eq!(in_address("what is C++ & co.exe"), "what+is+C%2B%2B+%26+co.exe");
    assert_eq!(in_address("nvlddmkm 153 (0x1) \u{fc}"), "nvlddmkm+153+%280x1%29+%C3%BC");
}
