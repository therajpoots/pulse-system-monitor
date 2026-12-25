//! TCP connections that leave through a chosen adapter (std cannot bind before connecting).

use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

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
