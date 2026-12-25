//! HTTPS requests whose body runs through piece by piece, for the internet benchmark: `curl` knows the
//! proxy and the certificates of the system.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::process::{Child, Command, Stdio};

pub struct Request {
    child: RefCell<Child>,
    input: RefCell<Option<File>>,
    output: RefCell<File>,
    /// What came in behind the headers, not handed out yet.
    rest: RefCell<Vec<u8>>,
    status: Cell<u32>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.input.borrow_mut().take();
        let mut child = self.child.borrow_mut();
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// The status in "HTTP/1.1 200 OK" and where the headers end; other answers may come before the last.
fn read_head(bytes: &[u8]) -> Option<(u32, usize)> {
    let end = bytes.windows(4).position(|four| four == b"\r\n\r\n")? + 4;
    let line = String::from_utf8_lossy(&bytes[..end]);
    let status: u32 = line.split_whitespace().nth(1)?.parse().ok()?;
    if (100..200).contains(&status) {
        let (last, more) = read_head(&bytes[end..])?;
        return Some((last, end + more));
    }
    Some((status, end))
}

impl Request {
    pub fn open(host: &str, path: &str, verb: &str) -> Option<Request> {
        let sends = verb != "GET";
        let mut command = Command::new("curl");
        command.args(["-sS", "-i", "--http1.1", "--connect-timeout", "8", "-A", concat!("Pulse/", env!("CARGO_PKG_VERSION"), " (benchmark)"), "-X", verb]);
        if sends {
            command.args(["-T", "-", "-H", "Expect:", "-H", "Content-Type: application/octet-stream"]);
        }
        command.arg(format!("https://{host}{path}"));
        let mut child = command.stdin(if sends { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let input = child.stdin.take().map(|input| File::from(OwnedFd::from(input)));
        let output = File::from(OwnedFd::from(child.stdout.take()?));
        Some(Request { child: RefCell::new(child), input: RefCell::new(input), output: RefCell::new(output), rest: RefCell::default(), status: Cell::new(0) })
    }

    /// The request is on its way since it was opened.
    pub fn send(&self, _total_len: u32) -> bool {
        true
    }

    pub fn write(&self, data: &[u8]) -> bool {
        self.input.borrow_mut().as_mut().is_some_and(|input| input.write_all(data).is_ok())
    }

    /// Ends the body and waits for the headers of the answer.
    pub fn receive(&self) -> bool {
        self.input.borrow_mut().take();
        let mut seen = Vec::new();
        let mut piece = [0u8; 4096];
        loop {
            if let Some((status, end)) = read_head(&seen) {
                self.status.set(status);
                *self.rest.borrow_mut() = seen.split_off(end);
                return true;
            }
            match self.output.borrow_mut().read(&mut piece) {
                Ok(count) if count > 0 && seen.len() < 64 << 10 => seen.extend_from_slice(&piece[..count]),
                _ => return false,
            }
        }
    }

    pub fn status(&self) -> u32 {
        self.status.get()
    }

    /// `Some(0)` at the end of the body.
    pub fn read(&self, buf: &mut [u8]) -> Option<usize> {
        let mut rest = self.rest.borrow_mut();
        if !rest.is_empty() {
            let count = rest.len().min(buf.len());
            buf[..count].copy_from_slice(&rest[..count]);
            rest.drain(..count);
            return Some(count);
        }
        self.output.borrow_mut().read(buf).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads_are_read() {
        let answer = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 429 Too Many Requests\r\nServer: x\r\n\r\nbody";
        let (status, end) = read_head(answer).unwrap();
        assert_eq!((status, &answer[end..]), (429, &b"body"[..]));
        assert!(read_head(b"HTTP/1.1 200 OK\r\nServer").is_none());
    }

    /// Needs the internet.
    #[test]
    #[ignore]
    fn live_download_and_upload() {
        let host = "speed.cloudflare.com";
        let request = Request::open(host, "/__down?bytes=300000", "GET").unwrap();
        assert!(request.send(0) && request.receive());
        assert_eq!(request.status(), 200);
        let (mut sum, mut buffer) = (0, vec![0u8; 65_536]);
        while let Some(count) = request.read(&mut buffer).filter(|count| *count > 0) {
            sum += count;
        }
        assert_eq!(sum, 300_000);
        let request = Request::open(host, "/__up", "POST").unwrap();
        assert!(request.send(100_000) && request.write(&vec![0u8; 100_000]) && request.receive());
        assert_eq!(request.status(), 200);
    }
}
