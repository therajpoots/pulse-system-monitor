//! Echo requests through the ping sockets of the kernel, which need no special rights; where they are
//! not allowed, through the program `ping`.

use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

pub struct Icmp {
    socket: Option<OwnedFd>,
    /// The adapter the socket is tied to.
    source: Option<Ipv4Addr>,
    number: u16,
}

const ECHO_REQUEST: u8 = 8;
const ECHO_REPLY: u8 = 0;

fn address(ip: Ipv4Addr) -> libc::sockaddr_in {
    let mut address: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    address.sin_family = libc::AF_INET as libc::sa_family_t;
    address.sin_addr = libc::in_addr { s_addr: u32::from_ne_bytes(ip.octets()) };
    address
}

const ADDRESS_SIZE: libc::socklen_t = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;

fn socket(source: Option<Ipv4Addr>) -> Option<OwnedFd> {
    unsafe {
        let raw = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::IPPROTO_ICMP);
        if raw < 0 {
            return None;
        }
        let socket = OwnedFd::from_raw_fd(raw);
        if let Some(source) = source {
            super::bound::tie(raw, source);
            let from = address(source);
            if libc::bind(raw, (&from as *const libc::sockaddr_in).cast(), ADDRESS_SIZE) != 0 {
                return None;
            }
        }
        Some(socket)
    }
}

/// The milliseconds in a line like "64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=12.3 ms".
fn time_in(text: &str) -> Option<f32> {
    let (_, rest) = text.split_once("time=").or_else(|| text.split_once("time<"))?;
    rest.split_whitespace().next()?.trim_end_matches("ms").parse().ok()
}

fn through_the_program(source: Option<Ipv4Addr>, to: Ipv4Addr, patience_ms: u32) -> Option<f32> {
    let (seconds, to) = (patience_ms.div_ceil(1000).to_string(), to.to_string());
    let mut arguments = vec!["-n", "-c", "1", "-W", &seconds];
    let source = source.map(|ip| ip.to_string());
    if let Some(source) = &source {
        arguments.extend(["-I", source]);
    }
    arguments.push(&to);
    time_in(&super::told("ping", &arguments)?)
}

impl Icmp {
    pub fn open() -> Option<Icmp> {
        let socket = socket(None);
        (socket.is_some() || super::has("ping")).then_some(Icmp { socket, source: None, number: 0 })
    }

    /// One question; the milliseconds until the answer, `None` when nobody answers in time. With
    /// `source` it leaves through the adapter that has this address.
    pub fn echo(&mut self, source: Option<Ipv4Addr>, to: Ipv4Addr, patience_ms: u32) -> Option<f32> {
        if source != self.source {
            self.socket = socket(source);
            self.source = source;
        }
        let Some(socket) = self.socket.as_ref().map(|socket| socket.as_raw_fd()) else { return through_the_program(source, to, patience_ms) };
        self.number = self.number.wrapping_add(1);
        // the kernel fills in the check sum and the mark that brings the answer back to this socket
        let mut packet = [0x50u8; 40];
        packet[..8].copy_from_slice(&[ECHO_REQUEST, 0, 0, 0, 0, 0, 0, 0]);
        packet[6..8].copy_from_slice(&self.number.to_be_bytes());
        let target = address(to);
        let started = Instant::now();
        let sent = unsafe { libc::sendto(socket, packet.as_ptr().cast(), packet.len(), 0, (&target as *const libc::sockaddr_in).cast(), ADDRESS_SIZE) };
        if sent < 0 {
            return None;
        }
        let patience = Duration::from_millis(patience_ms.into());
        loop {
            let left = patience.checked_sub(started.elapsed())?;
            let mut wait = libc::pollfd { fd: socket, events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut wait, 1, left.as_millis() as i32 + 1) } <= 0 {
                return None;
            }
            let mut answer = [0u8; 256];
            let length = unsafe { libc::recv(socket, answer.as_mut_ptr().cast(), answer.len(), 0) };
            // an answer to an earlier question may still come in
            if length >= 8 && answer[0] == ECHO_REPLY && answer[6..8] == self.number.to_be_bytes() {
                return Some(started.elapsed().as_secs_f32() * 1000.0);
            }
            if length < 0 {
                return None;
            }
        }
    }
}

/// Default IPv4 gateway from the routing table.
pub fn default_gateway() -> Option<Ipv4Addr> {
    super::net::gateways().first().map(|(_, gateway, _)| *gateway)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_answers() {
        let Some(mut icmp) = Icmp::open() else { return };
        for _ in 0..3 {
            let ms = icmp.echo(None, Ipv4Addr::LOCALHOST, 1500).expect("an answer");
            assert!(ms < 500.0, "{ms} ms");
        }
        assert!(icmp.echo(Some(Ipv4Addr::LOCALHOST), Ipv4Addr::LOCALHOST, 1500).is_some());
    }

    #[test]
    fn reads_what_the_program_says() {
        assert_eq!(time_in("64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=12.3 ms\n\n--- 1.1.1.1 ping statistics ---"), Some(12.3));
        assert_eq!(time_in("64 bytes from 10.0.0.1: seq=0 ttl=64 time<1 ms"), Some(1.0));
        assert_eq!(time_in("1 packets transmitted, 0 received, 100% packet loss, time 0ms"), None);
    }
}
