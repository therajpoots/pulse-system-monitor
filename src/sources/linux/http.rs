//! HTTP(S) through `curl` or `wget`, one of which is on every desktop: they know the proxy and the
//! certificates of the system. What is asked goes in through standard input, so that no address with a
//! secret in it shows up in the list of processes.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

use super::has;

pub use crate::json::{json_field, json_string};

pub struct Reply {
    pub status: u32,
    pub body: String,
}

/// Why there is no answer.
#[derive(Clone, Debug, PartialEq)]
pub struct NoAnswer {
    pub text: String,
    /// The whole request was on its way, so the other side may have it all the same.
    pub sent: bool,
}

impl From<NoAnswer> for String {
    fn from(why: NoAnswer) -> String {
        why.text
    }
}

const AGENT: &str = concat!("Pulse/", env!("CARGO_PKG_VERSION"));

/// A value between quotes, the way the settings of curl want it.
fn quoted(text: &str) -> String {
    let text = text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "").replace('\t', "\\t");
    format!("\"{text}\"")
}

fn curl(url: &str, headers: &[&str], body: Option<&str>, extra: &[&str]) -> Result<Child, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.contains(char::is_whitespace) {
        return Err("the address has to start with https:// or http://".to_owned());
    }
    let mut child = Command::new("curl")
        .args(["-sS", "-L", "--proto-redir", "=https", "--connect-timeout", "10", "-A", AGENT, "-K", "-"])
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "Pulse needs the program curl for this. Install it with the package manager.".to_owned())?;
    let mut order = format!("url = {}\n", quoted(url));
    for header in headers {
        order += &format!("header = {}\n", quoted(header));
    }
    if let Some(body) = body {
        order += &format!("data-binary = {}\n", quoted(body));
    }
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(order.as_bytes());
    }
    Ok(child)
}

/// What curl complains about, in our words.
fn reason(code: Option<i32>, said: &str) -> String {
    match code {
        Some(6) => "the address could not be found (no internet, or a typing error)".to_owned(),
        Some(7) => "could not connect".to_owned(),
        Some(28) => "no answer in time".to_owned(),
        Some(35 | 51 | 58 | 60) => "the secure connection failed (certificate or clock)".to_owned(),
        Some(52 | 56) => "the connection was cut".to_owned(),
        _ => said.trim().trim_start_matches("curl: ").to_owned(),
    }
}

fn ask(url: &str, headers: &[&str], body: Option<&str>) -> Result<Reply, NoAnswer> {
    let never = |text: String| NoAnswer { text, sent: false };
    let done = curl(url, headers, body, &["--max-time", "40", "-w", "\\n%{http_code} %{size_upload}"]).map_err(never)?.wait_with_output().map_err(|e| never(e.to_string()))?;
    let text = String::from_utf8_lossy(&done.stdout).into_owned();
    let (answer, numbers) = text.rsplit_once('\n').unwrap_or(("", &text));
    let mut numbers = numbers.split(' ').map(|number| number.trim().parse::<f64>().unwrap_or(0.0));
    let (status, sent) = (numbers.next().unwrap_or(0.0) as u32, numbers.next().unwrap_or(0.0));
    if status > 0 {
        return Ok(Reply { status, body: answer.to_owned() });
    }
    let whole = body.is_some_and(|body| sent >= body.len() as f64);
    Err(NoAnswer { text: reason(done.status.code(), &String::from_utf8_lossy(&done.stderr)), sent: whole })
}

pub fn post_json(url: &str, json: &str) -> Result<Reply, NoAnswer> {
    ask(url, &["Content-Type: application/json; charset=utf-8"], Some(json))
}

/// `accept`: the kind of answer wanted.
pub fn get(url: &str, accept: &str) -> Result<Reply, String> {
    if !has("curl") && has("wget") {
        let done = Command::new("wget").args(["-q", "-O", "-", "-T", "20", "-U", AGENT, &format!("--header=Accept: {accept}"), url]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        // wget tells no numbers: 8 is an error of the server, mostly "not found"
        return match done.status.code() {
            Some(0) => Ok(Reply { status: 200, body: String::from_utf8_lossy(&done.stdout).into_owned() }),
            Some(8) => Ok(Reply { status: 404, body: String::new() }),
            _ => Err("could not connect".to_owned()),
        };
    }
    Ok(ask(url, &[&format!("Accept: {accept}")], None)?)
}

/// Reads an answer that has no end, line by line, until `take` says no, the other side hangs up, or nothing
/// came for so many seconds.
pub fn follow(url: &str, silence_s: u32, take: &mut dyn FnMut(&str) -> bool) -> Result<(), String> {
    let mut child = curl(url, &["Accept: application/x-ndjson"], None, &["--fail", "-N", "--speed-limit", "1", "--speed-time", &silence_s.to_string()])?;
    let Some(stream) = child.stdout.take() else { return Err("nothing came".to_owned()) };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        if !take(line.trim()) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(());
        }
    }
    let done = child.wait_with_output().map_err(|e| e.to_string())?;
    if done.status.success() { Ok(()) } else { Err(reason(done.status.code(), &String::from_utf8_lossy(&done.stderr))) }
}

/// Hands the bytes of a file to `take`, piece by piece, until it says no.
pub fn download(url: &str, mut take: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut child = if !has("curl") && has("wget") {
        Command::new("wget").args(["-q", "-O", "-", "-T", "20", "-U", AGENT, url]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?
    } else {
        curl(url, &["Accept: application/octet-stream"], None, &["--fail", "--speed-limit", "1", "--speed-time", "30"])?
    };
    let Some(mut stream) = child.stdout.take() else { return Err("nothing came".to_owned()) };
    let mut buffer = vec![0u8; 64 << 10];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(got) => {
                if let Err(why) = take(&buffer[..got]) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(why);
                }
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string());
            }
        }
    }
    let done = child.wait_with_output().map_err(|e| e.to_string())?;
    if done.status.success() {
        Ok(())
    } else {
        Err(reason(done.status.code(), &String::from_utf8_lossy(&done.stderr)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(get("ftp://nowhere", "*/*").is_err());
    }
}
