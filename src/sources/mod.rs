pub mod cardpower;
pub mod charge;
pub mod command;
pub mod console;
#[cfg(feature = "samples")]
pub mod demo;
pub mod display;
pub mod dxgi;
pub mod etw;
pub mod eventlog;
pub mod fans;
pub mod firewall;
pub mod firmware;
#[cfg(feature = "samples")]
pub mod flow_samples;
#[cfg(feature = "samples")]
pub mod frame_samples;
pub mod flows;
pub mod folder;
pub mod front;
pub mod fullscreen;
pub mod helper;
#[cfg(feature = "samples")]
pub mod history_samples;
pub mod hpbios;
pub mod http;
pub mod keeper;
pub mod limit;
pub mod nvml;
pub mod pdh;
pub mod net;
pub mod osd;
pub mod ping;
pub mod powermode;
pub mod proc;
pub mod reg;
#[cfg(feature = "samples")]
pub mod sample_laptop;
pub mod startup;
pub mod win;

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
