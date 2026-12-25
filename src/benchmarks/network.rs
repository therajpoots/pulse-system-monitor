//! Network benchmarks.
//! Local: ICMP to the default gateway (latency, jitter, loss), TCP connect time
//! to the gateway, a raw DNS query to the configured resolver, and the TCP
//! stack's own throughput over loopback.
//! Internet: DNS lookups, ICMP to the probe target, then HTTPS first-byte time,
//! download and upload against Cloudflare's speed-test endpoint through WinHTTP
//! (the Windows HTTP stack - no extra libraries).

use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{now_unix, Kind, LanResult, Options, Reporter, Slots, Test, WebResult};
use crate::snapshot::AdapterInfo;
use crate::sources::{net, ping};

/// The adapter a run is pinned to: sockets bind to its IPv4 address, so Windows routes
/// through that interface (strong host model) and the echoes leave from it.
#[derive(Clone)]
pub struct Via {
    pub name: String,
    pub ip: Ipv4Addr,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Option<IpAddr>,
    pub link_mbps: f64,
}

impl Via {
    pub fn of(adapter: &AdapterInfo) -> Result<Via, String> {
        let ip = adapter
            .addresses
            .iter()
            .find_map(|a| match a {
                IpAddr::V4(v4) if !v4.is_link_local() && !v4.is_loopback() => Some(*v4),
                _ => None,
            })
            .ok_or_else(|| format!("{} has no IPv4 address", adapter.name))?;
        Ok(Via {
            name: adapter.name.clone(),
            ip,
            gateway: adapter.gateways.iter().find_map(|g| match g {
                IpAddr::V4(v4) => Some(*v4),
                _ => None,
            }),
            dns: adapter.dns_servers.iter().find(|d| d.is_ipv4()).or(adapter.dns_servers.first()).cloned(),
            link_mbps: if adapter.rx_speed_bps > 0 && adapter.rx_speed_bps != u64::MAX { adapter.rx_speed_bps as f64 / 1e6 } else { 0.0 },
        })
    }
}

/// TCP connections bound to a chosen local address (std cannot bind before connecting).
mod bound {
    use super::*;
    use std::os::windows::io::FromRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        bind, closesocket, connect, getsockopt, ioctlsocket, select, socket, WSAGetLastError, WSAStartup, AF_INET, FD_SET, FIONBIO, INVALID_SOCKET, IN_ADDR, IPPROTO_TCP, SOCKADDR,
        SOCKADDR_IN, SOCKET_ERROR, SOCK_STREAM, SOL_SOCKET, SO_ERROR, TIMEVAL, WSADATA, WSAEWOULDBLOCK,
    };

    fn init() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| unsafe {
            let mut data: WSADATA = std::mem::zeroed();
            WSAStartup(0x0202, &mut data);
        });
    }

    fn sockaddr(ip: Ipv4Addr, port: u16) -> SOCKADDR_IN {
        let mut addr: SOCKADDR_IN = unsafe { std::mem::zeroed() };
        addr.sin_family = AF_INET;
        addr.sin_port = port.to_be();
        addr.sin_addr = IN_ADDR { S_un: windows_sys::Win32::Networking::WinSock::IN_ADDR_0 { S_addr: u32::from_be_bytes(ip.octets()).to_be() } };
        addr
    }

    fn last_error() -> std::io::Error {
        std::io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
    }

    /// Connects to `remote` with the socket bound to `local` (a non-blocking connect with `select`, so it never hangs).
    pub fn connect_from(local: Ipv4Addr, remote: SocketAddr, timeout: Duration) -> std::io::Result<TcpStream> {
        let SocketAddr::V4(remote) = remote else {
            return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "IPv4 only"));
        };
        init();
        unsafe {
            let s = socket(AF_INET as i32, SOCK_STREAM, IPPROTO_TCP);
            if s == INVALID_SOCKET {
                return Err(last_error());
            }
            let fail = |e: std::io::Error| {
                closesocket(s);
                Err(e)
            };
            let local_addr = sockaddr(local, 0);
            if bind(s, &local_addr as *const SOCKADDR_IN as *const SOCKADDR, std::mem::size_of::<SOCKADDR_IN>() as i32) == SOCKET_ERROR {
                return fail(last_error());
            }
            let mut nonblocking: u32 = 1;
            ioctlsocket(s, FIONBIO, &mut nonblocking);
            let remote_addr = sockaddr(*remote.ip(), remote.port());
            if connect(s, &remote_addr as *const SOCKADDR_IN as *const SOCKADDR, std::mem::size_of::<SOCKADDR_IN>() as i32) == SOCKET_ERROR {
                let e = WSAGetLastError();
                if e != WSAEWOULDBLOCK {
                    return fail(std::io::Error::from_raw_os_error(e));
                }
            }
            let mut write_set: FD_SET = std::mem::zeroed();
            write_set.fd_count = 1;
            write_set.fd_array[0] = s;
            let mut error_set = write_set;
            let tv = TIMEVAL { tv_sec: timeout.as_secs() as i32, tv_usec: timeout.subsec_micros() as i32 };
            let ready = select(0, std::ptr::null_mut(), &mut write_set, &mut error_set, &tv);
            if ready == 0 {
                return fail(std::io::Error::new(std::io::ErrorKind::TimedOut, "connect timed out"));
            }
            if ready == SOCKET_ERROR || error_set.fd_count > 0 {
                let mut code: i32 = 0;
                let mut len = std::mem::size_of::<i32>() as i32;
                getsockopt(s, SOL_SOCKET, SO_ERROR, &mut code as *mut i32 as *mut u8, &mut len);
                return fail(std::io::Error::from_raw_os_error(if code != 0 { code } else { WSAGetLastError() }));
            }
            let mut blocking: u32 = 0;
            ioctlsocket(s, FIONBIO, &mut blocking);
            let stream = TcpStream::from_raw_socket(s as std::os::windows::io::RawSocket);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(8)));
            Ok(stream)
        }
    }
}

/// Minimal HTTP/1.1 client over a bound socket (plain HTTP: the Windows HTTP stack cannot be
/// pinned to one adapter). Keep-alive with Content-Length, otherwise read to close.
mod plain {
    use super::*;

    pub struct Conn {
        stream: TcpStream,
        pending: Vec<u8>,
        pub alive: bool,
    }

    pub struct Head {
        pub status: u32,
        pub length: Option<u64>,
        pub close: bool,
    }

    pub fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
        (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("DNS lookup of {host} failed: {e}"))?
            .find(|a| a.is_ipv4())
            .ok_or_else(|| format!("{host} has no IPv4 address"))
    }

    impl Conn {
        pub fn open(local: Ipv4Addr, remote: SocketAddr) -> Result<Conn, String> {
            let stream = bound::connect_from(local, remote, Duration::from_secs(6)).map_err(|e| format!("connect from {local} failed: {e}"))?;
            let _ = stream.set_nodelay(true);
            Ok(Conn { stream, pending: Vec::new(), alive: true })
        }
        pub fn request(&mut self, verb: &str, host: &str, path: &str, body_len: Option<u64>) -> bool {
            let mut req = format!("{verb} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Pulse/0.3 (benchmark)\r\nAccept: */*\r\n");
            if let Some(len) = body_len {
                req.push_str(&format!("Content-Length: {len}\r\nContent-Type: application/octet-stream\r\n"));
            }
            req.push_str("\r\n");
            self.stream.write_all(req.as_bytes()).is_ok()
        }
        pub fn write(&mut self, data: &[u8]) -> bool {
            self.stream.write_all(data).is_ok()
        }
        /// Reads the status line and headers; body bytes that arrived with them stay in `pending`.
        pub fn head(&mut self) -> Result<Head, String> {
            let mut buf = std::mem::take(&mut self.pending);
            let mut chunk = [0u8; 16 << 10];
            let end = loop {
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
                if buf.len() > 64 << 10 {
                    return Err("response headers too large".to_owned());
                }
                match self.stream.read(&mut chunk) {
                    Ok(0) => return Err("connection closed before the response".to_owned()),
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(e) => return Err(format!("read failed: {e}")),
                }
            };
            let text = String::from_utf8_lossy(&buf[..end]).to_string();
            self.pending = buf[end..].to_vec();
            let status = text.split_whitespace().nth(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            let mut length = None;
            let mut close = false;
            let mut chunked = false;
            for line in text.lines().skip(1) {
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse::<u64>().ok();
                } else if lower.starts_with("connection:") && lower.contains("close") {
                    close = true;
                } else if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
                    chunked = true;
                }
            }
            if chunked {
                length = None;
            }
            Ok(Head { status, length, close })
        }
        /// Reads a body of `length` bytes (or to close); `f` sees every chunk size; returns the bytes read.
        pub fn body(&mut self, length: Option<u64>, stop: &AtomicBool, mut f: impl FnMut(usize)) -> u64 {
            let mut got = 0u64;
            if !self.pending.is_empty() {
                let take = length.map(|l| (l as usize).min(self.pending.len())).unwrap_or(self.pending.len());
                got += take as u64;
                f(take);
                self.pending.drain(..take);
            }
            let mut chunk = vec![0u8; 256 << 10];
            while !stop.load(Ordering::Relaxed) {
                if let Some(l) = length {
                    if got >= l {
                        break;
                    }
                }
                let want = length.map(|l| ((l - got) as usize).min(chunk.len())).unwrap_or(chunk.len());
                match self.stream.read(&mut chunk[..want]) {
                    Ok(0) | Err(_) => {
                        self.alive = false;
                        break;
                    }
                    Ok(n) => {
                        got += n as u64;
                        f(n);
                    }
                }
            }
            if length.is_none() {
                self.alive = false;
            }
            got
        }
    }
}

fn stats(samples: &[Option<f32>]) -> (f64, f64, f64, f64, u32) {
    let ok: Vec<f64> = samples.iter().filter_map(|s| s.map(|v| v as f64)).collect();
    if ok.is_empty() {
        return (0.0, 0.0, 0.0, 0.0, 0);
    }
    let min = ok.iter().cloned().fold(f64::MAX, f64::min);
    let max = ok.iter().cloned().fold(0.0, f64::max);
    let avg = ok.iter().sum::<f64>() / ok.len() as f64;
    let jitter = if ok.len() > 1 { ok.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (ok.len() - 1) as f64 } else { 0.0 };
    (min, avg, max, jitter, ok.len() as u32)
}

fn ping_series(reporter: &Reporter, from: Option<Ipv4Addr>, ip: Ipv4Addr, count: u32, interval: Duration, fraction: (f32, f32)) -> Vec<Option<f32>> {
    let mut out = Vec::new();
    for i in 0..count {
        if reporter.cancelled() {
            break;
        }
        let t = Instant::now();
        let rtt = match from {
            Some(src) => ping::ping_once_from(src, ip),
            None => ping::ping_once(ip),
        };
        out.push(rtt);
        if let Some(r) = rtt {
            reporter.push(r);
        }
        let (min, avg, max, jitter, received) = stats(&out);
        reporter.number(avg, "ms", fraction.0 + fraction.1 * (i + 1) as f32 / count as f32);
        reporter.values(vec![
            ("replies".to_owned(), format!("{received} / {}", i + 1)),
            ("min / avg / max".to_owned(), format!("{min:.1} / {avg:.1} / {max:.1} ms")),
            ("jitter".to_owned(), format!("{jitter:.2} ms")),
        ]);
        let spent = t.elapsed();
        if spent < interval {
            std::thread::sleep(interval - spent);
        }
    }
    out
}

/// Raw DNS A query (one UDP datagram) to `server`; round trip in ms.
fn dns_query(server: IpAddr, name: &str, timeout: Duration, from: Option<Ipv4Addr>) -> Option<f64> {
    let socket = match (from, server.is_ipv4()) {
        (Some(ip), true) => UdpSocket::bind(SocketAddr::new(IpAddr::V4(ip), 0)).ok()?,
        (_, true) => UdpSocket::bind("0.0.0.0:0").ok()?,
        (_, false) => UdpSocket::bind("[::]:0").ok()?,
    };
    socket.set_read_timeout(Some(timeout)).ok()?;
    let id = (now_unix() * 1000.0) as u16;
    let mut q = Vec::with_capacity(64);
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // recursion desired, 1 question
    for label in name.split('.') {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]); // root, type A, class IN
    let started = Instant::now();
    socket.send_to(&q, SocketAddr::new(server, 53)).ok()?;
    let mut buf = [0u8; 512];
    let (n, _) = socket.recv_from(&mut buf).ok()?;
    (n >= 12 && buf[0..2] == id.to_be_bytes()).then(|| started.elapsed().as_secs_f64() * 1000.0)
}

fn tcp_connect_ms(ip: IpAddr, port: u16, timeout: Duration, from: Option<Ipv4Addr>) -> Option<f64> {
    let started = Instant::now();
    let ok = match from {
        Some(local) => bound::connect_from(local, SocketAddr::new(ip, port), timeout).is_ok(),
        None => TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout).is_ok(),
    };
    ok.then(|| started.elapsed().as_secs_f64() * 1000.0)
}

/// Throughput of the TCP stack itself: one connection over loopback for a second.
fn loopback_gbs(reporter: &Reporter, fraction: (f32, f32)) -> f64 {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else { return 0.0 };
    let Ok(addr) = listener.local_addr() else { return 0.0 };
    let received = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (r2, s2) = (Arc::clone(&received), Arc::clone(&stop));
    let server = std::thread::spawn(move || {
        if let Ok((mut conn, _)) = listener.accept() {
            let mut buf = vec![0u8; 256 << 10];
            while !s2.load(Ordering::Relaxed) {
                match conn.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        r2.fetch_add(n as u64, Ordering::Relaxed);
                    }
                }
            }
        }
    });
    let Ok(mut client) = TcpStream::connect(addr) else { return 0.0 };
    let _ = client.set_nodelay(true);
    let chunk = vec![0x5Au8; 256 << 10];
    let started = Instant::now();
    let deadline = started + Duration::from_millis(1200);
    let mut last = Instant::now();
    while Instant::now() < deadline && !reporter.cancelled() {
        if client.write_all(&chunk).is_err() {
            break;
        }
        if last.elapsed().as_millis() > 100 {
            last = Instant::now();
            let gbs = received.load(Ordering::Relaxed) as f64 * 8.0 / started.elapsed().as_secs_f64() / 1e9;
            reporter.number(gbs, "Gb/s", fraction.0 + fraction.1 * (started.elapsed().as_secs_f32() / 1.2).min(1.0));
            reporter.push(gbs as f32);
        }
    }
    let _ = client.shutdown(std::net::Shutdown::Both);
    stop.store(true, Ordering::Relaxed);
    let secs = started.elapsed().as_secs_f64().max(1e-3);
    let _ = server.join();
    received.load(Ordering::Relaxed) as f64 * 8.0 / secs / 1e9
}

pub fn run_lan(reporter: &Reporter, o: &Options, adapter: Option<&AdapterInfo>, old: Option<&LanResult>) -> LanResult {
    // switched-off tests keep the earlier numbers
    let mut r = old.cloned().unwrap_or_default();
    r.when = now_unix();
    r.error.clear();
    reporter.note("ICMP echo to the gateway every 100 ms, TCP connect to the gateway, a raw DNS query to the configured resolver, and the TCP stack over loopback.");
    let via = match adapter.map(Via::of) {
        Some(Ok(v)) => Some(v),
        Some(Err(e)) => {
            r.error = e;
            return r;
        }
        None => None,
    };
    let adapters = net::adapters();
    let active = adapters.iter().find(|a| a.up && !a.gateways.is_empty() && a.kind != "loopback");
    let (gateway, dns) = match &via {
        Some(v) => {
            r.adapter = v.name.clone();
            r.link_mbps = v.link_mbps;
            (v.gateway, v.dns)
        }
        None => {
            if let Some(a) = active {
                r.adapter = a.name.clone();
                r.link_mbps = if a.rx_speed_bps > 0 && a.rx_speed_bps != u64::MAX { a.rx_speed_bps as f64 / 1e6 } else { 0.0 };
            }
            let gw = ping::default_gateway().or_else(|| {
                active.and_then(|a| {
                    a.gateways.iter().find_map(|g| match g {
                        IpAddr::V4(v4) => Some(*v4),
                        _ => None,
                    })
                })
            });
            (gw, active.and_then(|a| a.dns_servers.iter().find(|d| d.is_ipv4()).or(a.dns_servers.first()).cloned()))
        }
    };
    let from = via.as_ref().map(|v| v.ip);
    let Some(gw) = gateway else {
        r.error = match &via {
            Some(v) => format!("{} has no gateway: not connected to a network on that adapter", v.name),
            None => "no default gateway: not connected to a network".to_owned(),
        };
        return r;
    };
    r.gateway = gw.to_string();
    let mut slots = Slots::new(&Kind::Lan.tests(), o, o.tests);
    if o.has(Test::LanPing) {
        let (fromf, span) = slots.next(Test::LanPing, o);
        reporter.begin(Test::LanPing, &format!("ping gateway {gw}{}", via.as_ref().map(|v| format!(" from {}", v.ip)).unwrap_or_default()), fromf);
        let samples = ping_series(reporter, from, gw, 40, Duration::from_millis(100), (fromf, span));
        let (min, avg, max, jitter, received) = stats(&samples);
        r.sent = samples.len() as u32;
        r.received = received;
        r.ping_min = min;
        r.ping_avg = avg;
        r.ping_max = max;
        r.jitter = jitter;
        if reporter.cancelled() {
            return r;
        }
    }
    if o.has(Test::LanTcp) && !reporter.cancelled() {
        let (fromf, span) = slots.next(Test::LanTcp, o);
        reporter.begin(Test::LanTcp, "TCP connect to the gateway", fromf);
        r.tcp_port = 0;
        r.tcp_connect_ms = 0.0;
        for port in [80u16, 443, 53, 8080, 22] {
            if let Some(ms) = tcp_connect_ms(IpAddr::V4(gw), port, Duration::from_millis(800), from) {
                // second connect is the steady-state number (ARP already resolved)
                let ms = tcp_connect_ms(IpAddr::V4(gw), port, Duration::from_millis(800), from).unwrap_or(ms);
                r.tcp_port = port;
                r.tcp_connect_ms = ms;
                reporter.number(ms, "ms", fromf + span);
                break;
            }
        }
    }
    if o.has(Test::LanDns) && !reporter.cancelled() {
        let (fromf, span) = slots.next(Test::LanDns, o);
        reporter.begin(Test::LanDns, "DNS resolver round trip", fromf);
        r.dns_ms = 0.0;
        r.dns_server.clear();
        if let Some(server) = dns {
            r.dns_server = server.to_string();
            let names = ["www.microsoft.com", "www.google.com", "www.cloudflare.com", "www.wikipedia.org", "www.github.com"];
            let mut sum = 0.0;
            let mut n = 0;
            for name in names {
                if let Some(ms) = dns_query(server, name, Duration::from_millis(1500), from) {
                    sum += ms;
                    n += 1;
                    reporter.push(ms as f32);
                    reporter.number(sum / n as f64, "ms", fromf + span * n as f32 / names.len() as f32);
                }
            }
            r.dns_ms = if n > 0 { sum / n as f64 } else { 0.0 };
        }
    }
    if o.has(Test::LanLoopback) && !reporter.cancelled() {
        let (fromf, span) = slots.next(Test::LanLoopback, o);
        reporter.begin(Test::LanLoopback, "TCP stack over loopback", fromf);
        r.loopback_gbs = loopback_gbs(reporter, (fromf, span));
    }
    r
}

// ---- WinHTTP ----------------------------------------------------------------

mod http {
    use super::*;
    use windows_sys::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
        WinHttpWriteData, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    };
    const ACCESS_AUTOMATIC_PROXY: u32 = 4;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct Request {
        session: *mut c_void,
        connect: *mut c_void,
        request: *mut c_void,
    }

    impl Drop for Request {
        fn drop(&mut self) {
            unsafe {
                if !self.request.is_null() {
                    WinHttpCloseHandle(self.request);
                }
                if !self.connect.is_null() {
                    WinHttpCloseHandle(self.connect);
                }
                if !self.session.is_null() {
                    WinHttpCloseHandle(self.session);
                }
            }
        }
    }

    impl Request {
        pub fn open(host: &str, path: &str, verb: &str) -> Option<Request> {
            unsafe {
                let agent = wide("Pulse/0.3 (benchmark)");
                let session = WinHttpOpen(agent.as_ptr(), ACCESS_AUTOMATIC_PROXY, null(), null(), 0);
                if session.is_null() {
                    return None;
                }
                WinHttpSetTimeouts(session, 8000, 8000, 15000, 15000);
                let host_w = wide(host);
                let connect = WinHttpConnect(session, host_w.as_ptr(), 443, 0);
                if connect.is_null() {
                    WinHttpCloseHandle(session);
                    return None;
                }
                let verb_w = wide(verb);
                let path_w = wide(path);
                let request = WinHttpOpenRequest(connect, verb_w.as_ptr(), path_w.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE);
                if request.is_null() {
                    WinHttpCloseHandle(connect);
                    WinHttpCloseHandle(session);
                    return None;
                }
                Some(Request { session, connect, request })
            }
        }
        pub fn send(&self, total_len: u32) -> bool {
            unsafe { WinHttpSendRequest(self.request, null(), 0, null(), 0, total_len, 0) != 0 }
        }
        pub fn write(&self, data: &[u8]) -> bool {
            let mut written = 0u32;
            unsafe { WinHttpWriteData(self.request, data.as_ptr() as *const c_void, data.len() as u32, &mut written) != 0 && written as usize == data.len() }
        }
        pub fn receive(&self) -> bool {
            unsafe { WinHttpReceiveResponse(self.request, std::ptr::null_mut()) != 0 }
        }
        pub fn status(&self) -> u32 {
            let mut code = 0u32;
            let mut len = 4u32;
            unsafe { WinHttpQueryHeaders(self.request, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), &mut code as *mut u32 as *mut c_void, &mut len, std::ptr::null_mut()) };
            code
        }
        pub fn read(&self, buf: &mut [u8]) -> Option<usize> {
            let mut read = 0u32;
            let ok = unsafe { WinHttpReadData(self.request, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut read) != 0 };
            ok.then_some(read as usize)
        }
    }
}

const SPEED_HOST: &str = "speed.cloudflare.com";

/// Downloads for up to `secs` on `streams` connections; returns (bytes, seconds, first-byte ms).
/// With `via`, every stream is a plain-HTTP connection bound to that adapter's address;
/// otherwise WinHTTP (HTTPS, proxy-aware) on Windows' own route.
fn download(reporter: &Reporter, via: Option<&Via>, streams: usize, secs: f64, fraction: (f32, f32)) -> Result<(u64, f64, f64), String> {
    let total = Arc::new(AtomicU64::new(0));
    let ttfb = Arc::new(AtomicU64::new(u64::MAX));
    let stop = Arc::new(AtomicBool::new(false));
    let error = Arc::new(std::sync::Mutex::new(String::new()));
    let started = Instant::now();
    let remote = match via {
        Some(_) => Some(plain::resolve(SPEED_HOST, 80)?),
        None => None,
    };
    let local = via.map(|v| v.ip);
    let workers: Vec<_> = (0..streams)
        .map(|_| {
            let (total, ttfb, stop, error) = (Arc::clone(&total), Arc::clone(&ttfb), Arc::clone(&stop), Arc::clone(&error));
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 256 << 10];
                let mut conn: Option<plain::Conn> = None;
                // the endpoint serves at most a few tens of MB per request: ask for 25 MB and repeat
                while !stop.load(Ordering::Relaxed) {
                    if let (Some(local), Some(remote)) = (local, remote) {
                        if conn.as_ref().map(|c| !c.alive).unwrap_or(true) {
                            match plain::Conn::open(local, remote) {
                                Ok(c) => conn = Some(c),
                                Err(e) => {
                                    *error.lock().unwrap() = e;
                                    return;
                                }
                            }
                        }
                        let c = conn.as_mut().unwrap();
                        let t0 = Instant::now();
                        if !c.request("GET", SPEED_HOST, "/__down?bytes=25000000", None) {
                            *error.lock().unwrap() = "request failed (connection dropped)".to_owned();
                            return;
                        }
                        let head = match c.head() {
                            Ok(h) => h,
                            Err(e) => {
                                *error.lock().unwrap() = e;
                                return;
                            }
                        };
                        if head.status != 200 {
                            *error.lock().unwrap() = format!("HTTP {} from {SPEED_HOST}", head.status);
                            return;
                        }
                        ttfb.fetch_min((t0.elapsed().as_secs_f64() * 1000.0) as u64, Ordering::Relaxed);
                        c.body(head.length, &stop, |n| {
                            total.fetch_add(n as u64, Ordering::Relaxed);
                        });
                        if head.close {
                            c.alive = false;
                        }
                        continue;
                    }
                    let Some(req) = http::Request::open(SPEED_HOST, "/__down?bytes=25000000", "GET") else {
                        *error.lock().unwrap() = "WinHTTP could not open the request".to_owned();
                        return;
                    };
                    let t0 = Instant::now();
                    if !req.send(0) || !req.receive() {
                        *error.lock().unwrap() = format!("request failed ({})", std::io::Error::last_os_error());
                        return;
                    }
                    let status = req.status();
                    if status != 200 {
                        *error.lock().unwrap() = format!("HTTP {status} from {SPEED_HOST}");
                        return;
                    }
                    let first = (t0.elapsed().as_secs_f64() * 1000.0) as u64;
                    ttfb.fetch_min(first, Ordering::Relaxed);
                    while !stop.load(Ordering::Relaxed) {
                        match req.read(&mut buf) {
                            Some(0) | None => break,
                            Some(n) => {
                                total.fetch_add(n as u64, Ordering::Relaxed);
                            }
                        }
                    }
                }
            })
        })
        .collect();
    let mut last = 0u64;
    let mut last_t = Instant::now();
    while started.elapsed().as_secs_f64() < secs && !reporter.cancelled() {
        std::thread::sleep(Duration::from_millis(100));
        let now = total.load(Ordering::Relaxed);
        let inst = (now - last) as f64 * 8.0 / last_t.elapsed().as_secs_f64().max(1e-3) / 1e6;
        last = now;
        last_t = Instant::now();
        let el = started.elapsed().as_secs_f64();
        reporter.number(now as f64 * 8.0 / el / 1e6, "Mb/s", fraction.0 + fraction.1 * (el / secs) as f32);
        reporter.push(inst as f32);
        if workers.iter().all(|w| w.is_finished()) {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let secs_used = started.elapsed().as_secs_f64().max(1e-3);
    for w in workers {
        let _ = w.join();
    }
    let bytes = total.load(Ordering::Relaxed);
    let err = error.lock().unwrap().clone();
    if bytes == 0 && !err.is_empty() {
        return Err(err);
    }
    let first = ttfb.load(Ordering::Relaxed);
    Ok((bytes, secs_used, if first == u64::MAX { 0.0 } else { first as f64 }))
}

/// Uploads random data for up to `secs` on `streams` connections; returns (bytes, seconds).
fn upload(reporter: &Reporter, via: Option<&Via>, streams: usize, secs: f64, fraction: (f32, f32)) -> Result<(u64, f64), String> {
    let total = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let error = Arc::new(std::sync::Mutex::new(String::new()));
    let started = Instant::now();
    const BODY: u32 = 25_000_000; // per request; requests repeat until the time is up
    let remote = match via {
        Some(_) => Some(plain::resolve(SPEED_HOST, 80)?),
        None => None,
    };
    let local = via.map(|v| v.ip);
    let workers: Vec<_> = (0..streams)
        .map(|i| {
            let (total, stop, error) = (Arc::clone(&total), Arc::clone(&stop), Arc::clone(&error));
            std::thread::spawn(move || {
                let mut chunk = vec![0u8; 128 << 10];
                let mut x = 0x1234_5678u32 ^ i as u32;
                for b in chunk.iter_mut() {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    *b = x as u8;
                }
                let mut conn: Option<plain::Conn> = None;
                while !stop.load(Ordering::Relaxed) {
                    if let (Some(local), Some(remote)) = (local, remote) {
                        if conn.as_ref().map(|c| !c.alive).unwrap_or(true) {
                            match plain::Conn::open(local, remote) {
                                Ok(c) => conn = Some(c),
                                Err(e) => {
                                    *error.lock().unwrap() = e;
                                    return;
                                }
                            }
                        }
                        let c = conn.as_mut().unwrap();
                        if !c.request("POST", SPEED_HOST, "/__up", Some(BODY as u64)) {
                            *error.lock().unwrap() = "upload request failed (connection dropped)".to_owned();
                            return;
                        }
                        let mut sent = 0u32;
                        while !stop.load(Ordering::Relaxed) && sent < BODY {
                            let n = chunk.len().min((BODY - sent) as usize);
                            if !c.write(&chunk[..n]) {
                                c.alive = false;
                                break;
                            }
                            sent += n as u32;
                            total.fetch_add(n as u64, Ordering::Relaxed);
                        }
                        if sent < BODY {
                            // stopped mid-body: the connection cannot be reused
                            c.alive = false;
                            continue;
                        }
                        match c.head() {
                            Ok(h) => {
                                if h.status != 200 {
                                    *error.lock().unwrap() = format!("HTTP {} from {SPEED_HOST} (upload)", h.status);
                                    return;
                                }
                                c.body(h.length, &stop, |_| {});
                                if h.close {
                                    c.alive = false;
                                }
                            }
                            Err(e) => {
                                *error.lock().unwrap() = e;
                                return;
                            }
                        }
                        continue;
                    }
                    let Some(req) = http::Request::open(SPEED_HOST, "/__up", "POST") else {
                        *error.lock().unwrap() = "WinHTTP could not open the request".to_owned();
                        return;
                    };
                    if !req.send(BODY) {
                        *error.lock().unwrap() = format!("upload request failed ({})", std::io::Error::last_os_error());
                        return;
                    }
                    let mut sent = 0u32;
                    while !stop.load(Ordering::Relaxed) && sent < BODY {
                        let n = chunk.len().min((BODY - sent) as usize);
                        if !req.write(&chunk[..n]) {
                            break;
                        }
                        sent += n as u32;
                        total.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    if sent >= BODY {
                        let _ = req.receive();
                        let status = req.status();
                        if status != 200 {
                            *error.lock().unwrap() = format!("HTTP {status} from {SPEED_HOST} (upload)");
                            return;
                        }
                    }
                }
            })
        })
        .collect();
    let mut last = 0u64;
    let mut last_t = Instant::now();
    while started.elapsed().as_secs_f64() < secs && !reporter.cancelled() {
        std::thread::sleep(Duration::from_millis(100));
        let now = total.load(Ordering::Relaxed);
        let inst = (now - last) as f64 * 8.0 / last_t.elapsed().as_secs_f64().max(1e-3) / 1e6;
        last = now;
        last_t = Instant::now();
        let el = started.elapsed().as_secs_f64();
        reporter.number(now as f64 * 8.0 / el / 1e6, "Mb/s", fraction.0 + fraction.1 * (el / secs) as f32);
        reporter.push(inst as f32);
        if workers.iter().all(|w| w.is_finished()) {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let secs_used = started.elapsed().as_secs_f64().max(1e-3);
    for w in workers {
        let _ = w.join();
    }
    let bytes = total.load(Ordering::Relaxed);
    let err = error.lock().unwrap().clone();
    if bytes == 0 && !err.is_empty() {
        return Err(err);
    }
    Ok((bytes, secs_used))
}

pub fn run_web(reporter: &Reporter, o: &Options, adapter: Option<&AdapterInfo>, old: Option<&WebResult>) -> WebResult {
    let (secs, down_streams, up_streams) = (o.net_seconds, o.down_streams, o.up_streams);
    // switched-off tests keep the earlier numbers
    let mut r = old.cloned().unwrap_or_default();
    r.when = now_unix();
    r.server = SPEED_HOST.to_owned();
    r.error.clear();
    let via = match adapter.map(Via::of) {
        Some(Ok(v)) => Some(v),
        Some(Err(e)) => {
            r.error = e;
            return r;
        }
        None => None,
    };
    let from = via.as_ref().map(|v| v.ip);
    match &via {
        Some(v) => {
            r.adapter = v.name.clone();
            r.protocol = format!("HTTP · sockets bound to {}", v.ip);
            reporter.note(&format!("Everything leaves through {} ({}): raw DNS queries to its resolver, ICMP from its address, then plain HTTP to Cloudflare's speed-test endpoint on sockets bound to it - {down_streams}-stream download, {up_streams}-stream upload ({secs:.0} s each).", v.name, v.ip));
        }
        None => {
            r.adapter.clear();
            r.protocol = "HTTPS · WinHTTP".to_owned();
            reporter.note(&format!("DNS lookups, ICMP to 1.1.1.1, then HTTPS to Cloudflare's speed-test endpoint through the Windows HTTP stack: first byte, {down_streams}-stream download, {up_streams}-stream upload ({secs:.0} s each)."));
        }
    }
    let mut slots = Slots::new(&Kind::Web.tests(), o, o.tests);
    if o.has(Test::WebDns) {
        let (fromf, span) = slots.next(Test::WebDns, o);
        reporter.begin(Test::WebDns, "DNS lookups", fromf);
        let hosts = ["www.google.com", "www.microsoft.com", "www.wikipedia.org", "www.cloudflare.com", SPEED_HOST];
        let mut sum = 0.0;
        let mut n = 0;
        for (i, host) in hosts.iter().enumerate() {
            let ms = match (&via, via.as_ref().and_then(|v| v.dns)) {
                (Some(v), Some(server)) => dns_query(server, host, Duration::from_millis(1500), Some(v.ip)),
                _ => {
                    let t = Instant::now();
                    (*host, 443u16).to_socket_addrs().map(|mut a| a.next().is_some()).unwrap_or(false).then(|| t.elapsed().as_secs_f64() * 1000.0)
                }
            };
            if let Some(ms) = ms {
                sum += ms;
                n += 1;
                reporter.push(ms as f32);
                reporter.number(sum / n as f64, "ms", fromf + span * (i + 1) as f32 / hosts.len() as f32);
            }
        }
        if n == 0 {
            r.error = match &via {
                Some(v) => format!("no DNS answer through {} (resolver {})", v.name, v.dns.map(|d| d.to_string()).unwrap_or_else(|| "none".to_owned())),
                None => "DNS resolution failed: no Internet access".to_owned(),
            };
            return r;
        }
        r.dns_ms = sum / n as f64;
    }
    if o.has(Test::WebPing) && !reporter.cancelled() {
        let (fromf, span) = slots.next(Test::WebPing, o);
        let target = Ipv4Addr::new(1, 1, 1, 1);
        r.ping_target = target.to_string();
        reporter.begin(Test::WebPing, &format!("ping 1.1.1.1{}", from.map(|ip| format!(" from {ip}")).unwrap_or_default()), fromf);
        let samples = ping_series(reporter, from, target, 20, Duration::from_millis(100), (fromf, span));
        let (min, avg, _max, jitter, received) = stats(&samples);
        r.ping_min = min;
        r.ping_avg = avg;
        r.jitter = jitter;
        r.loss_pct = if samples.is_empty() { 0.0 } else { 100.0 * (samples.len() as u32 - received) as f64 / samples.len() as f64 };
    }
    if reporter.cancelled() {
        return r;
    }
    if o.has(Test::WebDownload) {
        let (fromf, span) = slots.next(Test::WebDownload, o);
        reporter.begin(Test::WebDownload, &format!("download · {down_streams} stream(s)"), fromf);
        match download(reporter, via.as_ref(), down_streams, secs, (fromf, span)) {
            Ok((bytes, secs, ttfb)) => {
                r.download_mbps = bytes as f64 * 8.0 / secs / 1e6;
                r.download_mb = bytes as f64 / 1e6;
                r.ttfb_ms = ttfb;
            }
            Err(e) => {
                r.error = e;
                return r;
            }
        }
    }
    if reporter.cancelled() {
        return r;
    }
    if o.has(Test::WebUpload) {
        let (fromf, span) = slots.next(Test::WebUpload, o);
        reporter.begin(Test::WebUpload, &format!("upload · {up_streams} stream(s)"), fromf);
        match upload(reporter, via.as_ref(), up_streams, secs, (fromf, span)) {
            Ok((bytes, secs)) => {
                r.upload_mbps = bytes as f64 * 8.0 / secs / 1e6;
                r.upload_mb = bytes as f64 / 1e6;
            }
            Err(e) => r.error = e,
        }
    }
    r
}
