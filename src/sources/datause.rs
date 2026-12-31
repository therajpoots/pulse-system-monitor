//! What Windows has counted: the data of every network and of every program, by the hour, for the last
//! sixty days. They are the numbers behind Settings > Network > Data usage, and anybody may read them.

use std::collections::HashMap;

use windows::Foundation::DateTime;
use windows::Networking::Connectivity::{ConnectionProfile, DataUsageGranularity, NetworkConnectivityLevel, NetworkCostType, NetworkInformation, NetworkUsage, NetworkUsageStates, TriStates};

use crate::datause::{Amount, Kind, Network};

/// Windows tells what every network and every program has used, also from the time before Pulse was there.
pub const KNOWS_THE_PAST: bool = true;
/// What is older is forgotten.
pub const DAYS_KEPT: i64 = 59;

/// A network this PC knows, with the way to ask for its numbers.
pub struct Source {
    pub network: Network,
    profile: ConnectionProfile,
}

fn date(t_unix: f64) -> DateTime {
    DateTime { UniversalTime: ((t_unix + 11_644_473_600.0) * 1e7) as i64 }
}

/// Everything, at home and abroad, shared with others or not.
fn all() -> NetworkUsageStates {
    NetworkUsageStates { Roaming: TriStates::DoNotCare, Shared: TriStates::DoNotCare }
}

/// The networks this PC has been in. A tunnel (VPN) is left out: its data runs through one of the others
/// and would count twice, like that of the virtual switches of Hyper-V.
pub fn sources() -> Result<Vec<Source>, String> {
    let read = || -> windows::core::Result<Vec<Source>> {
        let hardware = hardware();
        let mut found = Vec::new();
        for profile in NetworkInformation::GetConnectionProfiles()? {
            let adapter = profile.NetworkAdapter().ok();
            let id = adapter.as_ref().and_then(|a| a.NetworkAdapterId().ok()).map_or(0, |id| id.to_u128());
            let kind = match (profile.IsWlanConnectionProfile().unwrap_or(false), profile.IsWwanConnectionProfile().unwrap_or(false), adapter.as_ref().and_then(|a| a.IanaInterfaceType().ok())) {
                (true, ..) | (_, _, Some(71)) => Kind::Wifi,
                (_, true, _) | (_, _, Some(243 | 244)) => Kind::Mobile,
                (_, _, Some(6) | None) => Kind::Cable,
                _ => continue,
            };
            if kind == Kind::Cable && hardware.get(&id) == Some(&false) {
                continue;
            }
            let cost = profile.GetConnectionCost().and_then(|cost| cost.NetworkCostType()).unwrap_or(NetworkCostType::Unknown);
            let network = Network {
                name: profile.ProfileName().map(|name| name.to_string()).unwrap_or_default().replace(['\t', '\n', '\r'], " "),
                kind,
                connected: profile.GetNetworkConnectivityLevel().is_ok_and(|level| level != NetworkConnectivityLevel::None),
                limited: matches!(cost, NetworkCostType::Fixed | NetworkCostType::Variable),
                adapter: id,
            };
            found.push(Source { network, profile });
        }
        Ok(found)
    };
    read().map_err(|error| error.message())
}

impl Source {
    fn usage(&self, from: f64, until: f64, step: DataUsageGranularity) -> Option<Vec<NetworkUsage>> {
        let list = self.profile.GetNetworkUsageAsync(date(from), date(until), step, all()).ok()?.get().ok()?;
        Some(list.into_iter().collect())
    }

    /// One amount for each hour after `from`; the last one may still be going on.
    pub fn hours(&self, from: f64, until: f64) -> Option<Vec<Amount>> {
        Some(self.usage(from, until, DataUsageGranularity::PerHour)?.iter().map(amount).collect())
    }

    /// What every program has used in this network: the file, or the name of an app from the Store.
    pub fn programs(&self, from: f64, until: f64) -> Option<Vec<(String, Amount)>> {
        let list = self.profile.GetAttributedNetworkUsageAsync(date(from), date(until), all()).ok()?.get().ok()?;
        let drives = drives();
        let read = list.into_iter().map(|used| {
            let id = used.AttributionId().map(|id| id.to_string()).unwrap_or_default();
            let amount = Amount { down: used.BytesReceived().unwrap_or(0), up: used.BytesSent().unwrap_or(0) };
            (with_letter(&id, &drives), amount)
        });
        Some(read.filter(|(_, amount)| amount.sum() > 0).collect())
    }
}

/// What Windows answers from where this program runs: a package of the Store may be told less.
pub fn examine() -> String {
    let sources = match sources() {
        Ok(sources) => sources,
        Err(why) => return format!("data use: no list of networks, {why}\n"),
    };
    let now = crate::when::now();
    let line = |source: &Source| {
        let hours = source.hours(now - 86_400.0, now).map_or("not told".to_owned(), |hours| hours.len().to_string());
        let asked = source.profile.GetAttributedNetworkUsageAsync(date(now - 86_400.0), date(now), all()).and_then(|answer| answer.get());
        let programs = match asked {
            Ok(list) => list.Size().unwrap_or(0).to_string(),
            Err(error) => format!("not told, {} {}", error.code(), error.message()),
        };
        format!("data use: a network of the kind {:?}, hours {hours}, programs {programs}\n", source.network.kind)
    };
    format!("data use: {} networks\n", sources.len()) + &sources.iter().map(line).collect::<String>()
}

fn amount(used: &NetworkUsage) -> Amount {
    Amount { down: used.BytesReceived().unwrap_or(0), up: used.BytesSent().unwrap_or(0) }
}

/// Whether the adapters are real ones, by their numbers.
fn hardware() -> HashMap<u128, bool> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return HashMap::new();
    }
    unsafe {
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let found = rows.iter().map(|row| (guid_number(&row.InterfaceGuid), row.InterfaceAndOperStatusFlags._bitfield & 1 != 0)).collect();
        FreeMibTable(table as *const _);
        found
    }
}

pub fn guid_number(id: &windows_sys::core::GUID) -> u128 {
    let tail = id.data4.iter().fold(0u64, |sum, byte| sum << 8 | *byte as u64);
    (id.data1 as u128) << 96 | (id.data2 as u128) << 80 | (id.data3 as u128) << 64 | tail as u128
}

/// The name of each drive for the kernel, and its letter.
pub(super) fn drives() -> Vec<(String, String)> {
    use windows_sys::Win32::Storage::FileSystem::{GetLogicalDrives, QueryDosDeviceW};
    let present = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|n| present & (1 << n) != 0)
        .filter_map(|n| {
            let letter = format!("{}:", (b'A' + n) as char);
            let mut target = [0u16; 512];
            let length = unsafe { QueryDosDeviceW(super::win::wide(&letter).as_ptr(), target.as_mut_ptr(), target.len() as u32) };
            let end = target.iter().position(|c| *c == 0)?;
            (length > 0).then(|| (String::from_utf16_lossy(&target[..end]).to_ascii_lowercase() + "\\", letter + "\\"))
        })
        .collect()
}

/// `\device\harddiskvolume3\windows\system32\curl.exe` as `C:\windows\system32\curl.exe`.
fn with_letter(id: &str, drives: &[(String, String)]) -> String {
    let small = id.to_ascii_lowercase();
    match drives.iter().find(|(kernel, _)| small.starts_with(kernel)) {
        Some((kernel, letter)) => format!("{letter}{}", id.get(kernel.len()..).unwrap_or_default()),
        None => id.replace(['\t', '\n', '\r'], " "),
    }
}

/// The same for the files that Windows names in its reports; asks for the drives now and then only.
pub(super) fn file_of(kernel_path: &str) -> String {
    use std::time::{Duration, Instant};
    type Known = Option<(Instant, Vec<(String, String)>)>;
    static DRIVES: std::sync::Mutex<Known> = std::sync::Mutex::new(None);
    let Ok(mut known) = DRIVES.lock() else { return kernel_path.to_owned() };
    if known.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(60)) {
        *known = Some((Instant::now(), drives()));
    }
    with_letter(kernel_path, known.as_ref().map_or(&[], |(_, drives)| drives))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn files_get_their_letter() {
        let drives = [(r"\device\harddiskvolume3\".to_owned(), r"C:\".to_owned()), (r"\device\harddiskvolume33\".to_owned(), r"D:\".to_owned())];
        assert_eq!(with_letter(r"\Device\HarddiskVolume3\Windows\curl.exe", &drives), r"C:\Windows\curl.exe");
        assert_eq!(with_letter(r"\device\harddiskvolume33\games\a.exe", &drives), r"D:\games\a.exe");
        assert_eq!(with_letter("5319275A.WhatsAppDesktop_cv1g1gvanyjgm", &drives), "5319275A.WhatsAppDesktop_cv1g1gvanyjgm");
        assert!(self::drives().iter().any(|(_, letter)| letter == r"C:\"));
    }

    /// What this PC tells, how long it takes and how fresh it is. Without names.
    #[test]
    #[ignore = "asks this PC for a minute"]
    fn reads_this_pc() {
        let sources = sources().unwrap();
        let now = crate::when::now();
        let offset = crate::sources::win::local_utc_offset_seconds();
        let today = crate::when::day_number(now, offset);
        let midnight = |day: i64| day as f64 * 86_400.0 - offset as f64;
        for source in &sources {
            let begun = Instant::now();
            let hours = source.hours(midnight(today - DAYS_KEPT + 1), midnight(today)).unwrap_or_default();
            let days: Vec<Amount> = hours.chunks(24).map(|day| day.iter().copied().sum()).collect();
            let used: Vec<usize> = days.iter().enumerate().filter(|(_, day)| day.sum() > 0).map(|(i, _)| i).collect();
            println!(
                "{:?} connected {} limited {}: {} days with data, {:.2} GB down, {:.2} GB up, {} ms",
                source.network.kind,
                source.network.connected,
                source.network.limited,
                used.len(),
                days.iter().map(|day| day.down).sum::<u64>() as f64 / 1e9,
                days.iter().map(|day| day.up).sum::<u64>() as f64 / 1e9,
                begun.elapsed().as_millis()
            );
            if let Some(last) = used.last() {
                let from = midnight(today - DAYS_KEPT + 1 + *last as i64);
                let begun = Instant::now();
                let hours = source.hours(from, (from + 86_400.0).min(now)).unwrap_or_default();
                let hours_ms = begun.elapsed().as_millis();
                let begun = Instant::now();
                let programs = source.programs(from, (from + 86_400.0).min(now)).unwrap_or_default();
                println!(
                    "    its last day: {} hours ({hours_ms} ms) with {:.3} GB down; {} programs ({} ms) with {:.3} GB down",
                    hours.len(),
                    hours.iter().map(|hour| hour.down).sum::<u64>() as f64 / 1e9,
                    programs.len(),
                    begun.elapsed().as_millis(),
                    programs.iter().map(|(_, amount)| amount.down).sum::<u64>() as f64 / 1e9
                );
            }
        }
        // how fresh: against the counters of the adapters
        let Some(here) = sources.iter().find(|s| s.network.connected) else { return };
        let counters = || super::super::net::if_table().iter().filter(|row| row.up).map(|row| row.in_octets).sum::<u64>();
        let told = || here.hours(now - 3600.0, crate::when::now()).unwrap_or_default().iter().map(|hour| hour.down).sum::<u64>();
        let (first_told, first_counted) = (told(), counters());
        for _ in 0..6 {
            std::thread::sleep(std::time::Duration::from_secs(10));
            println!("after 10 s more: Windows {:.2} MB, adapters {:.2} MB", (told() - first_told) as f64 / 1e6, (counters() - first_counted) as f64 / 1e6);
        }
    }
}
