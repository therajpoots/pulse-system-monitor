//! HTTP(S) through WinHTTP, the web client that is part of Windows: it uses the system proxy and
//! certificate store and needs no library.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::*;

pub use crate::json::{json_field, json_string};

pub struct Reply {
    pub status: u32,
    pub body: String,
}

/// Why there is no answer.
#[derive(Clone, Debug, PartialEq)]
pub struct NoAnswer {
    pub text: String,
    /// The whole request was on its way, so the other side may have it all the same: on a slow line only
    /// the answer comes too late.
    pub sent: bool,
}

impl From<NoAnswer> for String {
    fn from(why: NoAnswer) -> String {
        why.text
    }
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
struct Url<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

fn parse(url: &str) -> Option<Url<'_>> {
    let url = url.trim();
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, url.strip_prefix("http://")?),
    };
    let (address, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (address, if secure { 443 } else { 80 }),
    };
    (!host.is_empty() && !host.contains(char::is_whitespace)).then_some(Url { secure, host, port, path })
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Error number of WinHTTP in words.
fn reason() -> String {
    match unsafe { GetLastError() } {
        12002 => "no answer in time".to_owned(),
        12007 => "the address could not be found (no internet, or a typing error)".to_owned(),
        12029 => "could not connect".to_owned(),
        12030 => "the connection was cut".to_owned(),
        12175 => "the secure connection failed (certificate or clock)".to_owned(),
        code => format!("Windows error {code}"),
    }
}

/// An answer that is read piece by piece.
struct Answer {
    // closed in this order
    request: Handle,
    _connection: Handle,
    _session: Handle,
    status: u32,
}

impl Answer {
    /// Fills the buffer as far as it goes; 0 at the end.
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, String> {
        let mut got = 0u32;
        let done = unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut got) };
        if done == 0 { Err(reason()) } else { Ok(got as usize) }
    }

    /// Waits until something is there and takes it; empty at the end.
    fn next_piece(&mut self) -> Result<Vec<u8>, String> {
        let mut waiting = 0u32;
        if unsafe { WinHttpQueryDataAvailable(self.request.0, &mut waiting) } == 0 {
            return Err(reason());
        }
        let mut piece = vec![0u8; waiting.min(8192) as usize];
        if !piece.is_empty() {
            let got = self.read(&mut piece)?;
            piece.truncate(got);
        }
        Ok(piece)
    }

    /// Text of at most `most` bytes.
    fn text(&mut self, most: usize) -> Result<String, String> {
        let mut all = Vec::new();
        let mut buffer = [0u8; 8192];
        while all.len() < most {
            match self.read(&mut buffer)? {
                0 => break,
                got => all.extend_from_slice(&buffer[..got]),
            }
        }
        Ok(String::from_utf8_lossy(&all).into_owned())
    }
}

/// Sends a request and waits for the beginning of the answer. Windows follows redirections, but
/// never from a secure address to an open one.
fn ask(verb: &str, url: &str, headers: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
    // a mobile line may take half a minute for an answer
    ask_with(verb, url, headers, body, if verb == "POST" { 30_000 } else { 15_000 })
}

/// `patience`: how long the other side may say nothing, in milliseconds.
fn ask_with(verb: &str, url: &str, headers: &str, body: &[u8], patience: i32) -> Result<Answer, NoAnswer> {
    let fail = |sent: bool| NoAnswer { text: reason(), sent };
    let target = parse(url).ok_or_else(|| NoAnswer { text: "the address has to start with https:// or http://".to_owned(), sent: false })?;
    let agent = wide(concat!("Pulse/", env!("CARGO_PKG_VERSION")));
    unsafe {
        // 4 = automatic proxy
        let session = Handle(WinHttpOpen(agent.as_ptr(), 4, std::ptr::null(), std::ptr::null(), 0));
        if session.0.is_null() {
            return Err(fail(false));
        }
        WinHttpSetTimeouts(session.0, 8_000, 8_000, 10_000, patience);
        let connection = Handle(WinHttpConnect(session.0, wide(target.host).as_ptr(), target.port, 0));
        if connection.0.is_null() {
            return Err(fail(false));
        }
        let flags = if target.secure { WINHTTP_FLAG_SECURE } else { 0 };
        let request = Handle(WinHttpOpenRequest(connection.0, wide(verb).as_ptr(), wide(target.path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), flags));
        if request.0.is_null() {
            return Err(fail(false));
        }
        let headers: Vec<u16> = headers.encode_utf16().collect();
        if WinHttpSendRequest(request.0, headers.as_ptr(), headers.len() as u32, body.as_ptr().cast(), body.len() as u32, body.len() as u32, 0) == 0 {
            return Err(fail(false));
        }
        if WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
            return Err(fail(true));
        }
        let mut status = 0u32;
        let mut length = 4u32;
        WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&mut status as *mut u32).cast(), &mut length, std::ptr::null_mut());
        Ok(Answer { request, _connection: connection, _session: session, status })
    }
}

pub fn post_json(url: &str, json: &str) -> Result<Reply, NoAnswer> {
    let mut answer = ask("POST", url, "Content-Type: application/json; charset=utf-8\r\n", json.as_bytes())?;
    // the status counts, whatever becomes of the words behind it
    let body = answer.text(16_384).unwrap_or_default();
    Ok(Reply { status: answer.status, body })
}

/// `accept`: the kind of answer wanted.
pub fn get(url: &str, accept: &str) -> Result<Reply, String> {
    let mut answer = ask("GET", url, &format!("Accept: {accept}\r\n"), &[])?;
    Ok(Reply { status: answer.status, body: answer.text(2 << 20)? })
}

/// Reads an answer that has no end, line by line, until `take` says no, the other side hangs up, or nothing
/// came for so many seconds.
pub fn follow(url: &str, silence_s: u32, take: &mut dyn FnMut(&str) -> bool) -> Result<(), String> {
    const LONGEST: usize = 1 << 20;
    let mut answer = ask_with("GET", url, "Accept: application/x-ndjson\r\n", &[], silence_s as i32 * 1000)?;
    if answer.status != 200 {
        return Err(format!("the server answered {}", answer.status));
    }
    let mut rest: Vec<u8> = Vec::new();
    loop {
        let piece = answer.next_piece()?;
        if piece.is_empty() || rest.len() > LONGEST {
            return Ok(());
        }
        rest.extend(piece);
        while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = rest.drain(..=end).collect();
            if !take(String::from_utf8_lossy(&line).trim()) {
                return Ok(());
            }
        }
    }
}

/// Hands the bytes of a file to `take`, piece by piece, until it says no.
pub fn download(url: &str, mut take: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut answer = ask("GET", url, "Accept: application/octet-stream\r\n", &[])?;
    if answer.status != 200 {
        return Err(format!("the server answered {}", answer.status));
    }
    let mut buffer = vec![0u8; 64 << 10];
    loop {
        match answer.read(&mut buffer)? {
            0 => return Ok(()),
            got => take(&buffer[..got])?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn addresses() {
        assert_eq!(parse("https://ntfy.sh/pulse"), Some(Url { secure: true, host: "ntfy.sh", port: 443, path: "/pulse" }));
        assert_eq!(parse(" http://192.168.0.5:8080 "), Some(Url { secure: false, host: "192.168.0.5", port: 8080, path: "/" }));
        assert_eq!(parse("ntfy.sh/pulse"), None);
        assert_eq!(parse("https://"), None);
    }

    #[test]
    fn json_text() {
        assert_eq!(json_string("a \"b\"\\c\n°C"), "\"a \\\"b\\\"\\\\c\\n°C\"");
        assert_eq!(json_field(r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#, "description").as_deref(), Some("Unauthorized"));
        assert_eq!(json_field("{}", "description"), None);
    }

    /// The other side hangs up: with the whole message in hand, or before there was a line at all.
    #[test]
    fn a_lost_answer_is_not_a_lost_message() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/hook", listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0u8; 2048];
            while !String::from_utf8_lossy(&seen).contains("\"end\"}") {
                let n = stream.read(&mut buffer).unwrap();
                seen.extend_from_slice(&buffer[..n]);
            }
        });
        assert!(post_json(&url, "{\"text\":\"end\"}").is_err_and(|why| why.sent));
        server.join().unwrap();
        assert!(post_json(&url, "{\"text\":\"end\"}").is_err_and(|why| !why.sent));
    }

    /// Against a listener on this PC: request line, headers, UTF-8 body and the answer.
    #[test]
    fn posts_to_a_local_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0u8; 2048];
            while !String::from_utf8_lossy(&seen).contains("°C\"}") {
                let n = stream.read(&mut buffer).unwrap();
                seen.extend_from_slice(&buffer[..n]);
            }
            stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"error\":\"slow\"}").unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        let reply = post_json(&format!("http://127.0.0.1:{port}/hook"), "{\"text\":\"80 °C\"}").unwrap();
        let seen = server.join().unwrap();
        assert_eq!((reply.status, reply.body.as_str()), (429, "{\"error\":\"slow\"}"));
        assert!(seen.starts_with("POST /hook HTTP/1.1") && seen.contains("application/json"));
    }
}
