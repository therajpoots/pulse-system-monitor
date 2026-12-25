//! TCP connections that leave through a chosen adapter (std cannot bind before connecting). Linux goes by
//! the address of the other side, so the socket is tied to the adapter as well.

use std::io::{Error, ErrorKind, Result};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::Duration;

const SIZE: libc::socklen_t = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;

fn address(ip: Ipv4Addr, port: u16) -> libc::sockaddr_in {
    let mut address: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    address.sin_family = libc::AF_INET as libc::sa_family_t;
    address.sin_port = port.to_be();
    address.sin_addr = libc::in_addr { s_addr: u32::from_ne_bytes(ip.octets()) };
    address
}

/// Sends everything of a socket through the adapter that has this address. Older kernels allow that to
/// root only; then the way is the one Linux chooses.
pub fn tie(socket: i32, local: Ipv4Addr) {
    let Some(name) = super::net::adapter_with(local) else { return };
    unsafe { libc::setsockopt(socket, libc::SOL_SOCKET, libc::SO_BINDTODEVICE, name.as_ptr().cast(), name.as_bytes_with_nul().len() as libc::socklen_t) };
}

/// Connects to `remote` with the socket bound to `local`; never waits longer than `timeout`.
pub fn connect_from(local: Ipv4Addr, remote: SocketAddr, timeout: Duration) -> Result<TcpStream> {
    let SocketAddr::V4(remote) = remote else {
        return Err(Error::new(ErrorKind::Unsupported, "IPv4 only"));
    };
    unsafe {
        let raw = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0);
        if raw < 0 {
            return Err(Error::last_os_error());
        }
        let socket = OwnedFd::from_raw_fd(raw);
        tie(raw, local);
        let from = address(local, 0);
        if libc::bind(raw, (&from as *const libc::sockaddr_in).cast(), SIZE) != 0 {
            return Err(Error::last_os_error());
        }
        let to = address(*remote.ip(), remote.port());
        if libc::connect(raw, (&to as *const libc::sockaddr_in).cast(), SIZE) != 0 {
            let error = Error::last_os_error();
            if error.raw_os_error() != Some(libc::EINPROGRESS) {
                return Err(error);
            }
            let mut wait = libc::pollfd { fd: raw, events: libc::POLLOUT, revents: 0 };
            match libc::poll(&mut wait, 1, timeout.as_millis() as i32) {
                0 => return Err(Error::new(ErrorKind::TimedOut, "connect timed out")),
                n if n < 0 => return Err(Error::last_os_error()),
                _ => {}
            }
        }
        let stream = TcpStream::from(socket);
        if let Some(error) = stream.take_error()? {
            return Err(error);
        }
        stream.set_nonblocking(false)?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(8)));
        debug_assert!(stream.as_raw_fd() == raw);
        Ok(stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn connects_within_this_computer() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let place = listener.local_addr().unwrap();
        let answer = std::thread::spawn(move || {
            let (mut other, _) = listener.accept().unwrap();
            let mut word = [0u8; 4];
            other.read_exact(&mut word).unwrap();
            word
        });
        let mut stream = connect_from(Ipv4Addr::LOCALHOST, place, Duration::from_secs(2)).unwrap();
        stream.write_all(b"ping").unwrap();
        assert_eq!(&answer.join().unwrap(), b"ping");
        // nobody listens there
        assert!(connect_from(Ipv4Addr::LOCALHOST, "127.0.0.1:1".parse().unwrap(), Duration::from_secs(2)).is_err());
    }
}
