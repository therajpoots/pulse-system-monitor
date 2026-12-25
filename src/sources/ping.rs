//! Active link-quality probe: one ICMP echo per second to the chosen internet
//! target and to the default gateway (`icmp`, without special rights).
//! Reports round-trip time, average, jitter (mean change between consecutive
//! replies) and packet loss over the last 30 probes. Everything is measured.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::icmp::{default_gateway, Icmp};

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

/// One echo request of its own (benchmarks); the milliseconds until the answer.
pub fn ping_once(ip: Ipv4Addr) -> Option<f32> {
    Icmp::open()?.echo(None, ip, TIMEOUT_MS)
}

/// The same from a given address of this computer: the answer measures the adapter that has it.
pub fn ping_once_from(source: Ipv4Addr, ip: Ipv4Addr) -> Option<f32> {
    Icmp::open()?.echo(Some(source), ip, TIMEOUT_MS)
}

/// Starts the probe thread.
pub fn spawn(probe: Arc<Probe>) {
    std::thread::Builder::new()
        .name("ping".into())
        .spawn(move || {
            let Some(mut icmp) = Icmp::open() else {
                if let Ok(mut s) = probe.stats.lock() {
                    s.push(ProbeStats {
                        label: "internet".to_owned(),
                        error: Some("the system does not let programs send pings".to_owned()),
                        ..Default::default()
                    });
                }
                return;
            };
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
                    Some(ip) => internet.push(icmp.echo(None, ip, TIMEOUT_MS)),
                    None => internet_err = Some(format!("cannot resolve {target}")),
                }
                if let Some(gw) = gw {
                    gateway.push(icmp.echo(None, gw, TIMEOUT_MS));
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
