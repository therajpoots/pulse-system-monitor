//! Exportable reports (CSV / text) written to the `reports` folder inside the data folder
//! (`Pulse-data` next to the exe, see `settings::data_dir`).

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::snapshot::{ConnSample, Snapshot, StaticInfo};
use crate::sources::flows;
use crate::sources::net::{host_name, is_local, program_origin, service_name};
use crate::sources::win;
use crate::owners;
use crate::when::stamp;
use crate::widgets::fmt_bytes;

pub fn reports_dir() -> PathBuf {
    let dir = crate::settings::data_dir().join("reports");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn csv(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// Programs, their other ends and the open connections as CSV. Returns the file path.
pub fn network_csv(snap: &Snapshot, utc_offset: i64) -> std::io::Result<PathBuf> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "section,app,pid,origin,path,total_up_bytes,total_down_bytes,seen_s,upload_activity_pct,download_activity_pct,sending_for_s,receiving_for_s,upload_interval_s,regularity,bursts_per_min,connections,internet_endpoints"
    );
    let number = |value: Option<f32>, decimals: usize| value.map(|v| format!("{v:.decimals$}")).unwrap_or_default();
    let mut talkers = flows::talkers();
    talkers.sort_by_key(|t| std::cmp::Reverse(t.bytes.total()));
    for t in &talkers {
        let path = win::process_image_name(t.pid).unwrap_or_default();
        let own = |c: &&ConnSample| c.pid == t.pid;
        let _ = writeln!(
            out,
            "talker,{},{},{},{},{},{},{:.0},{:.1},{:.1},{},{},{},{},{:.2},{},{}",
            csv(&flows::shown_name(t.pid, &t.name)),
            t.pid,
            csv(program_origin(&path)),
            csv(&path),
            t.bytes.sent,
            t.bytes.received,
            t.seen_s,
            t.up_pct,
            t.down_pct,
            number(t.sending_s, 0),
            number(t.receiving_s, 0),
            number(t.every_s, 1),
            number(t.unsteady, 2),
            t.bursts_per_min,
            snap.connections.iter().filter(own).filter(|c| c.established || !c.tcp).count(),
            snap.connections.iter().filter(own).filter(|c| c.remote.is_some_and(|r| !is_local(&r))).count()
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "section,pid,remote_ip,remote_port,service,host,proto,sent_bytes,received_bytes,where,network_of");
    for t in &talkers {
        for (end, bytes) in flows::endpoints(t.pid) {
            let _ = writeln!(
                out,
                "endpoint,{},{},{},{},{},{},{},{},{},{}",
                t.pid,
                end.ip,
                end.port,
                service_name(end.port, end.tcp).unwrap_or(""),
                csv(&host_name(end.ip).unwrap_or_default()),
                if end.tcp { "tcp" } else { "udp" },
                bytes.sent,
                bytes.received,
                if is_local(&end.ip) { "lan" } else { "internet" },
                csv(owners::of(&end.ip).unwrap_or(""))
            );
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "section,pid,app,proto,local,local_port,remote,remote_port,service,host,state,network_of");
    let names: std::collections::HashMap<u32, &str> = snap.processes.iter().map(|p| (p.pid, p.name.as_str())).collect();
    for c in &snap.connections {
        let _ = writeln!(
            out,
            "connection,{},{},{},{},{},{},{},{},{},{},{}",
            c.pid,
            csv(names.get(&c.pid).copied().unwrap_or("")),
            if c.tcp { "tcp" } else { "udp" },
            c.local,
            c.local_port,
            c.remote.map(|r| r.to_string()).unwrap_or_default(),
            c.remote_port,
            service_name(c.remote_port, c.tcp).unwrap_or(""),
            csv(&c.remote.and_then(host_name).unwrap_or_default()),
            c.state,
            csv(c.remote.and_then(|ip| owners::of(&ip)).unwrap_or(""))
        );
    }
    let path = reports_dir().join(format!("network-{}.csv", stamp(snap.t_unix, utc_offset)));
    std::fs::write(&path, out)?;
    Ok(path)
}

/// Any table, as "<name>-<time>.csv" in the folder of the reports. Returns the file path.
pub fn save_table(name: &str, table: &str, utc_offset: i64) -> std::io::Result<PathBuf> {
    let path = reports_dir().join(format!("{name}-{}.csv", stamp(crate::when::now(), utc_offset)));
    // the mark at the beginning tells Excel how the letters are written
    std::fs::write(&path, format!("\u{feff}{table}"))?;
    Ok(path)
}

/// Human-readable system report: hardware, adapters, current readings.
pub fn system_text(snap: &Snapshot, info: &StaticInfo, utc_offset: i64) -> std::io::Result<PathBuf> {
    let mut o = String::new();
    let _ = writeln!(o, "PULSE SYSTEM REPORT  {}", stamp(snap.t_unix, utc_offset));
    let _ = writeln!(o, "host {}  user {}  {} {}", info.host, info.user, info.os_name, info.os_version);
    let _ = writeln!(o, "cpu {}  ({} logical)", info.cpu_name, info.logical_cpus);
    let s = &info.smbios;
    let _ = writeln!(o, "system {}  board {} {}  bios {} {} {}", s.machine(), s.board_manufacturer, s.board_product, s.bios_vendor, s.bios_version, s.bios_date);
    for m in &s.memory {
        let _ = writeln!(o, "memory module {}: {} {} {} MT/s {} {}", m.locator, fmt_bytes(m.size_bytes), m.type_name, m.speed_mts, m.manufacturer, m.part_number);
    }
    let _ = writeln!(o);
    let _ = writeln!(o, "GPUs");
    for g in &snap.gpus {
        let _ = writeln!(o, "  {} ({}) load {:?}% dedicated {} ", g.name, g.vendor, g.load, fmt_bytes(g.dedicated_total));
        if let Some(n) = &g.nvml {
            let _ = writeln!(o, "    driver {} cuda {} temp {:?} power {:?} W clocks {:?}/{:?} MHz", n.driver, n.cuda, n.temp, n.power_w, n.clk_graphics, n.max_clk_graphics);
        }
    }
    let _ = writeln!(o);
    let _ = writeln!(o, "Network adapters");
    for a in &snap.adapters {
        let _ = writeln!(
            o,
            "  {} [{}] {} {} mac {} speed {}/{} Mb/s dhcp {} suffix {}",
            a.name,
            a.kind,
            a.description,
            if a.up { "up" } else { "down" },
            a.mac,
            a.rx_speed_bps / 1_000_000,
            a.tx_speed_bps / 1_000_000,
            a.dhcp,
            a.dns_suffix
        );
        let _ = writeln!(o, "    addresses {:?}", a.addresses);
        let _ = writeln!(o, "    gateways {:?} dns {:?} dhcp server {:?}", a.gateways, a.dns_servers, a.dhcp_server);
    }
    if let Some(w) = &snap.wifi {
        let _ = writeln!(o, "Wi-Fi {} ssid {} bssid {} signal {}% rx {:.0} tx {:.0} Mb/s {} {}", w.interface, w.ssid, w.bssid, w.signal_pct, w.rx_rate_mbps, w.tx_rate_mbps, w.phy, w.security);
    }
    for q in &snap.net_quality {
        let _ = writeln!(o, "probe {} {}: last {:?} ms avg {:?} jitter {:?} loss {:.1}%", q.label, q.target, q.last_ms, q.avg_ms, q.jitter_ms, q.loss_pct);
    }
    let _ = writeln!(o);
    let _ = writeln!(o, "Readings now: cpu {:?}% mem {} / {} disk busy {:?}%", snap.cpu.load, fmt_bytes(snap.mem.used), fmt_bytes(snap.mem.total), snap.disks.iter().find(|d| d.name == "_Total").and_then(|d| d.busy_pct));
    for d in snap.disks.iter().filter(|d| d.health.is_some()) {
        let h = d.health.as_ref().unwrap();
        let _ = writeln!(o, "drive {} {} {} temp {:?}", d.name, h.model, h.bus_type, h.temperature_c);
        if let Some(n) = &h.nvme {
            let _ = writeln!(o, "  nvme wear {}% spare {}% power-on {} h cycles {} unsafe shutdowns {} media errors {} written {}", n.percentage_used, n.available_spare, n.power_on_hours, n.power_cycles, n.unsafe_shutdowns, n.media_errors, fmt_bytes(n.data_written_bytes.min(u64::MAX as u128) as u64));
        }
    }
    for z in &snap.thermal {
        let _ = writeln!(o, "thermal {} {:?} °C", z.friendly, z.temp_c);
    }
    let path = reports_dir().join(format!("system-{}.txt", stamp(snap.t_unix, utc_offset)));
    std::fs::write(&path, o)?;
    Ok(path)
}
