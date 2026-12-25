//! Active link-quality probe: one ICMP echo per second to the chosen internet
//! target and to the default gateway (Windows ICMP API, no raw sockets).
//! Reports round-trip time, average, jitter (mean change between consecutive
//! replies) and packet loss over the last 30 probes. Everything is measured.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::net::{Ipv4Addr, ToSocketAddrs};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::NetworkManagement::IpHelper::{GetIpForwardTable, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY, MIB_IPFORWARDTABLE};

const WINDOW: usize = 30;
const TIMEOUT_MS: u32 = 1500;

#[derive(Clone, Debug, Default)]
pub struct ProbeStats {
    pub label: String,
    pub target: String,
    /// Last reply in ms (None = the last probe timed out).
    pub last_ms: Option<f32>,
    pub avg_ms: Option<f32>,
    pub min_ms: Option<f32>,
    pub max_ms: Option<f32>,
    pub jitter_ms: Option<f32>,
    pub loss_pct: f32,
    pub sent: u32,
    /// Recent replies, oldest first (NaN = lost), for a sparkline.
    pub recent: Vec<f32>,
    /// Last 15 minutes of replies (NaN = lost) for the network window plot.
    pub long: Vec<f32>,
    pub error: Option<String>,
}

#[derive(Default)]
struct Window {
    replies: VecDeque<Option<f32>>,
    long: VecDeque<Option<f32>>,
}

const LONG: usize = 900;

impl ProbeStats {
    /// Share of the questions of the last two minutes that nobody answered. A single lost
    /// packet counts as none: that happens on every Wi-Fi now and then.
    pub fn steady_loss_pct(&self) -> f32 {
        let recent = &self.long[self.long.len().saturating_sub(120)..];
        let lost = recent.iter().filter(|ms| ms.is_nan()).count();
        if lost < 2 {
            0.0
        } else {
            lost as f32 * 100.0 / recent.len().max(60) as f32
        }
    }
    /// How many of the newest questions in a row are without an answer.
    pub fn silent_for(&self) -> usize {
        self.long.iter().rev().take_while(|ms| ms.is_nan()).count()
    }
}

impl Window {
    fn push(&mut self, reply: Option<f32>) {
        self.replies.push_back(reply);
        while self.replies.len() > WINDOW {
            self.replies.pop_front();
        }
        self.long.push_back(reply);
        while self.long.len() > LONG {
            self.long.pop_front();
        }
    }
    fn stats(&self, label: &str, target: &str, error: Option<String>) -> ProbeStats {
        let ok: Vec<f32> = self.replies.iter().filter_map(|r| *r).collect();
        let sent = self.replies.len() as u32;
        let lost = self.replies.iter().filter(|r| r.is_none()).count() as f32;
        let jitter = if ok.len() >= 2 { Some(ok.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>() / (ok.len() - 1) as f32) } else { None };
        ProbeStats {
            label: label.to_owned(),
            target: target.to_owned(),
            last_ms: self.replies.back().copied().flatten(),
            avg_ms: (!ok.is_empty()).then(|| ok.iter().sum::<f32>() / ok.len() as f32),
            min_ms: ok.iter().copied().reduce(f32::min),
            max_ms: ok.iter().copied().reduce(f32::max),
            jitter_ms: jitter,
            loss_pct: if sent > 0 { lost / sent as f32 * 100.0 } else { 0.0 },
            sent,
            recent: self.replies.iter().map(|r| r.unwrap_or(f32::NAN)).collect(),
            long: self.long.iter().map(|r| r.unwrap_or(f32::NAN)).collect(),
            error,
        }
    }
}

/// Shared with the sampler: the target comes from settings, the results go to the snapshot.
pub struct Probe {
    pub target: Mutex<String>,
    pub enabled: AtomicBool,
    pub stats: Mutex<Vec<ProbeStats>>,
}

impl Probe {
    pub fn new(target: &str) -> Arc<Self> {
        Arc::new(Self {
            target: Mutex::new(target.to_owned()),
            enabled: AtomicBool::new(true),
            stats: Mutex::new(Vec::new()),
        })
    }
}

fn resolve(target: &str) -> Option<Ipv4Addr> {
    if let Ok(ip) = target.trim().parse::<Ipv4Addr>() {
        return Some(ip);
    }
    (target.trim(), 0u16).to_socket_addrs().ok()?.find_map(|a| match a {
        std::net::SocketAddr::V4(v4) => Some(*v4.ip()),
        _ => None,
    })
}

/// Default IPv4 gateway from the routing table (destination 0.0.0.0).
pub fn default_gateway() -> Option<Ipv4Addr> {
    let mut size: u32 = 0;
    unsafe {
        GetIpForwardTable(std::ptr::null_mut(), &mut size, 0);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetIpForwardTable(buf.as_mut_ptr() as *mut MIB_IPFORWARDTABLE, &mut size, 1) != 0 {
            return None;
        }
        let table = &*(buf.as_ptr() as *const MIB_IPFORWARDTABLE);
        let rows = std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
        rows.iter()
            .filter(|r| r.dwForwardDest == 0 && r.dwForwardNextHop != 0)
            .min_by_key(|r| r.dwForwardMetric1)
            .map(|r| Ipv4Addr::from(u32::from_be(r.dwForwardNextHop)))
    }
}

/// One echo request; Some(rtt ms) on a reply, None on timeout / unreachable.
fn echo(handle: isize, ip: Ipv4Addr) -> Result<Option<f32>, String> {
    let payload = [0x50u8; 32];
    let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 8];
    let dest = u32::from_be_bytes(ip.octets()).to_be();
    let started = Instant::now();
    let count = unsafe {
        IcmpSendEcho(
            handle,
            dest,
            payload.as_ptr() as *const c_void,
            payload.len() as u16,
            null(),
            reply.as_mut_ptr() as *mut c_void,
            reply.len() as u32,
            TIMEOUT_MS,
        )
    };
    if count == 0 {
        return Ok(None);
    }
    let r = unsafe { &*(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
    if r.Status != 0 {
        return Ok(None);
    }
    // sub-millisecond precision from our own clock when the stack reports 0 ms
    let rtt = if r.RoundTripTime == 0 { started.elapsed().as_secs_f32() * 1000.0 } else { r.RoundTripTime as f32 };
    Ok(Some(rtt))
}

/// One ICMP echo with its own handle (benchmarks); Some(rtt ms) on a reply.
pub fn ping_once(ip: Ipv4Addr) -> Option<f32> {
    let handle = unsafe { IcmpCreateFile() };
    if handle == -1 || handle == 0 {
        return None;
    }
    let rtt = echo(handle, ip).ok().flatten();
    unsafe { IcmpCloseHandle(handle) };
    rtt
}

/// One ICMP echo sent from a specific local address (`IcmpSendEcho2Ex`), so the reply
/// measures the adapter that owns `source`; Some(rtt ms) on a reply.
pub fn ping_once_from(source: Ipv4Addr, ip: Ipv4Addr) -> Option<f32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::IcmpSendEcho2Ex;
    let handle = unsafe { IcmpCreateFile() };
    if handle == -1 || handle == 0 {
        return None;
    }
    let payload = [0x50u8; 32];
    let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 8];
    let src = u32::from_be_bytes(source.octets()).to_be();
    let dest = u32::from_be_bytes(ip.octets()).to_be();
    let started = Instant::now();
    let count = unsafe {
        IcmpSendEcho2Ex(
            handle,
            0,
            None,
            null(),
            src,
            dest,
            payload.as_ptr() as *const c_void,
            payload.len() as u16,
            null(),
            reply.as_mut_ptr() as *mut c_void,
            reply.len() as u32,
            TIMEOUT_MS,
        )
    };
    let rtt = if count == 0 {
        None
    } else {
        let r = unsafe { &*(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
        (r.Status == 0).then(|| if r.RoundTripTime == 0 { started.elapsed().as_secs_f32() * 1000.0 } else { r.RoundTripTime as f32 })
    };
    unsafe { IcmpCloseHandle(handle) };
    rtt
}

/// Starts the probe thread.
pub fn spawn(probe: Arc<Probe>) {
    std::thread::Builder::new()
        .name("ping".into())
        .spawn(move || {
            let handle = unsafe { IcmpCreateFile() };
            if handle == -1 || handle == 0 {
                if let Ok(mut s) = probe.stats.lock() {
                    s.push(ProbeStats {
                        label: "internet".to_owned(),
                        error: Some("ICMP handle could not be created".to_owned()),
                        ..Default::default()
                    });
                }
                return;
            }
            let mut internet = Window::default();
            let mut gateway = Window::default();
            let mut resolved_target: Option<(String, Option<Ipv4Addr>, Instant)> = None;
            let mut gateway_ip: Option<(Option<Ipv4Addr>, Instant)> = None;
            loop {
                if !probe.enabled.load(Ordering::Relaxed) {
                    if let Ok(mut s) = probe.stats.lock() {
                        s.clear();
                    }
                    std::thread::sleep(Duration::from_millis(1000));
                    continue;
                }
                let target = probe.target.lock().map(|t| t.clone()).unwrap_or_else(|_| "1.1.1.1".to_owned());
                let target = if target.trim().is_empty() { "1.1.1.1".to_owned() } else { target };
                // re-resolve every 5 minutes or when the target changes
                let needs = match &resolved_target {
                    Some((t, _, at)) => *t != target || at.elapsed() > Duration::from_secs(300),
                    None => true,
                };
                if needs {
                    resolved_target = Some((target.clone(), resolve(&target), Instant::now()));
                }
                let gw_needs = gateway_ip.map(|(_, at)| at.elapsed() > Duration::from_secs(60)).unwrap_or(true);
                if gw_needs {
                    gateway_ip = Some((default_gateway(), Instant::now()));
                }
                let ip = resolved_target.as_ref().and_then(|(_, ip, _)| *ip);
                let gw = gateway_ip.and_then(|(ip, _)| ip);
                let tick = Instant::now();
                let mut internet_err = None;
                match ip {
                    Some(ip) => match echo(handle, ip) {
                        Ok(r) => internet.push(r),
                        Err(e) => internet_err = Some(e),
                    },
                    None => internet_err = Some(format!("cannot resolve {target}")),
                }
                if let Some(gw) = gw {
                    if let Ok(r) = echo(handle, gw) {
                        gateway.push(r);
                    }
                }
                if let Ok(mut s) = probe.stats.lock() {
                    s.clear();
                    s.push(internet.stats("internet", &target, internet_err));
                    if let Some(gw) = gw {
                        s.push(gateway.stats("gateway", &gw.to_string(), None));
                    }
                }
                let spent = tick.elapsed();
                if spent < Duration::from_millis(1000) {
                    std::thread::sleep(Duration::from_millis(1000) - spent);
                }
            }
            #[allow(unreachable_code)]
            unsafe {
                IcmpCloseHandle(handle);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_lost_packet_is_no_loss() {
        let mut probe = ProbeStats { long: vec![5.0; 40], ..ProbeStats::default() };
        assert_eq!((probe.steady_loss_pct(), probe.silent_for()), (0.0, 0));
        probe.long.push(f32::NAN);
        assert_eq!((probe.steady_loss_pct(), probe.silent_for()), (0.0, 1));
        probe.long.extend([f32::NAN; 5]);
        assert_eq!((probe.steady_loss_pct(), probe.silent_for()), (10.0, 6));
        // what is older than two minutes does not count any more
        probe.long.extend([5.0; 120]);
        assert_eq!((probe.steady_loss_pct(), probe.silent_for()), (0.0, 0));
    }
}
