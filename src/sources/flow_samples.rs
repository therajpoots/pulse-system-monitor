//! Made-up traffic for looking at the network window without administrator rights. Only part of
//! test builds (`--features samples`), never of the program people get.

use std::net::IpAddr;

use super::flows::{self, Endpoint};
use super::win;

/// One program of the play: what it sends and receives in the second `second`.
struct Part {
    pid: u32,
    name: &'static str,
    /// (address, port, tcp, bytes sent, bytes received) for a second
    plays: fn(i64) -> Vec<(&'static str, u16, bool, u64, u64)>,
}

const PAST_S: i64 = 400;

/// Starts the play when `PULSE_SAMPLE_NET` is set.
pub fn start() -> bool {
    if std::env::var_os("PULSE_SAMPLE_NET").is_none() {
        return false;
    }
    let rows = win::process_table(&mut Vec::new());
    // programs of this PC by name, so that path, symbol and process details exist; otherwise an ended one
    let pid = |name: &str, otherwise: u32| rows.iter().find(|row| row.name.eq_ignore_ascii_case(name)).map_or(otherwise, |row| row.pid);
    let parts = vec![
        Part {
            pid: pid("python", 990_001),
            name: "python",
            plays: |second| {
                let mut moves = vec![("142.250.181.10", 443, true, 910_000 + (second % 7) as u64 * 40_000, 9_000)];
                if second % 11 == 0 {
                    moves.push(("151.101.0.223", 443, true, 900, 48_000));
                }
                moves
            },
        },
        Part {
            pid: pid("msedge", 990_002),
            name: "msedge",
            plays: |second| vec![("13.107.42.14", 443, true, 21_000, 2_900_000 + (second % 5) as u64 * 300_000)],
        },
        Part {
            pid: pid("chrome", 990_003),
            name: "chrome",
            plays: |second| match second % 17 {
                0 | 1 => vec![("142.250.184.206", 443, false, 14_000, 720_000), ("172.217.18.3", 443, true, 3_000, 88_000)],
                6 => vec![("104.18.32.47", 443, true, 5_200, 130_000)],
                _ => Vec::new(),
            },
        },
        Part {
            pid: pid("Discord", 990_004),
            name: "Discord",
            plays: |second| if second % 41 == 0 { vec![("162.159.135.234", 443, true, 420, 180)] } else { Vec::new() },
        },
        Part {
            pid: pid("explorer", 990_005),
            name: "explorer",
            plays: |second| if second % 120 == 5 { vec![("20.190.159.4", 443, true, 5_100, 9_800)] } else { Vec::new() },
        },
        Part {
            pid: 4,
            name: "System",
            plays: |second| if second % 30 < 6 { vec![("192.168.0.20", 445, true, 61_000, 240_000)] } else { Vec::new() },
        },
        Part {
            pid: 990_006,
            name: "OneDriveSetup",
            plays: |second| if second < -200 { vec![("13.107.136.10", 443, true, 2_000, 1_400_000)] } else { Vec::new() },
        },
    ];
    let own = Endpoint { ip: IpAddr::from([127, 0, 0, 1]), port: 50_000, tcp: true };
    let started = flows::clock();
    let play = move |second: i64| {
        for part in &parts {
            for (index, (address, port, tcp, sent, received)) in (part.plays)(second).into_iter().enumerate() {
                let Ok(ip) = address.parse() else {
                    continue;
                };
                let other = Endpoint { ip, port, tcp };
                let at = started + second as f64 + 0.1 * index as f64;
                let first = flows::between(part.pid, true, sent, own, other, at);
                flows::between(part.pid, false, received, own, other, at + 0.05);
                if first {
                    flows::set_name(part.pid, part.name.to_owned());
                }
            }
        }
    };
    for second in -PAST_S..0 {
        play(second);
    }
    std::thread::Builder::new()
        .name("sample-traffic".into())
        .spawn(move || {
            for second in 0.. {
                play(second);
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        })
        .is_ok()
}
