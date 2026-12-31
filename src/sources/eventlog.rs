//! Windows' own log (the one behind Event Viewer): reads the entries that tell of trouble and
//! waits for new ones. Nothing polls: the list is read when its page is opened, and the watcher
//! sleeps inside Windows until an entry is written.

use std::ffi::c_void;
use std::ptr::null;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::EventLog as evt;

use super::win::wide;
use crate::when;

/// The log of Windows is read here.
pub const AVAILABLE: bool = true;

/// What to ask for: one source and its event numbers (none = all of them).
pub struct Want {
    pub source: &'static str,
    pub ids: &'static [u32],
    /// One more condition in the query language of the log, with " and " in front.
    pub also: &'static str,
}

/// One entry as it stands in the log.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Raw {
    pub t: f64,
    pub source: String,
    pub id: u32,
    pub record: u64,
    /// 1 critical, 2 error, 3 warning, 4 information.
    pub level: u8,
    /// Name and text of every value in the order of the log; old sources give no names.
    pub data: Vec<(String, String)>,
    pub binary: Vec<u8>,
}

impl Raw {
    /// The text of a value, "" when there is none.
    pub fn get(&self, name: &str) -> &str {
        let found = self.data.iter().find(|(n, _)| n == name || n.strip_suffix(name).is_some_and(|before| before.ends_with('/')));
        found.map(|(_, text)| text.as_str()).unwrap_or_default()
    }

    pub fn at(&self, i: usize) -> &str {
        self.data.get(i).map(|(_, text)| text.as_str()).unwrap_or_default()
    }

    /// A value that is a number: "141", "0x8d" or "true".
    pub fn number(&self, name: &str) -> u64 {
        number(self.get(name))
    }
}

pub fn number(text: &str) -> u64 {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).unwrap_or(0),
        None if text.eq_ignore_ascii_case("true") => 1,
        None => text.parse().unwrap_or(0),
    }
}

fn query(log: &str, wants: &[Want], seconds: Option<f64>) -> String {
    let lately = seconds.map(|s| format!(" and TimeCreated[timediff(@SystemTime) &lt;= {:.0}]", s * 1000.0)).unwrap_or_default();
    let mut text = format!("<QueryList><Query Id=\"0\" Path=\"{log}\">");
    for want in wants {
        let ids: Vec<String> = want.ids.iter().map(|id| format!("EventID={id}")).collect();
        let ids = if ids.is_empty() { String::new() } else { format!(" and ({})", ids.join(" or ")) };
        text += &format!("<Select Path=\"{log}\">*[System[Provider[@Name='{}']{ids}{lately}]{}]</Select>", want.source, want.also);
    }
    text + "</Query></QueryList>"
}

/// Closes a handle of the log at the end of its scope.
struct Handle(isize);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this module opened, closed once.
        unsafe { evt::EvtClose(self.0) };
    }
}

fn open(log: Option<&str>, query: &str, direction: u32) -> Result<Handle, String> {
    open_with(log, query, direction | evt::EvtQueryTolerateQueryErrors)
}

fn open_with(log: Option<&str>, query: &str, flags: u32) -> Result<Handle, String> {
    let (path, query) = (log.map(wide), wide(query));
    let flags = evt::EvtQueryChannelPath | flags;
    // SAFETY: zero-terminated strings that live across the call.
    let handle = unsafe { evt::EvtQuery(0, path.as_ref().map(|p| p.as_ptr()).unwrap_or(null()), query.as_ptr(), flags) };
    if handle == 0 {
        // SAFETY: reads the error of the call above.
        let code = unsafe { GetLastError() };
        return Err(if code == 5 { "Windows does not let this user read its log.".to_owned() } else { format!("Windows' log could not be read (error {code}).") });
    }
    Ok(Handle(handle))
}

/// Calls `each` with every entry until it returns false.
fn walk(results: &Handle, mut each: impl FnMut(isize) -> bool) {
    let mut batch = [0isize; 32];
    loop {
        let mut got = 0u32;
        // SAFETY: room for `batch.len()` handles, all closed below.
        if unsafe { evt::EvtNext(results.0, batch.len() as u32, batch.as_mut_ptr(), 5000, 0, &mut got) } == 0 {
            return;
        }
        let mut more = true;
        for event in &batch[..got as usize] {
            let event = Handle(*event);
            more = more && each(event.0);
        }
        if !more {
            return;
        }
    }
}

/// The entries of the last `seconds`, newest first, at most `most` of them.
pub fn read(log: &str, wants: &[Want], seconds: f64, most: usize) -> Result<Vec<Raw>, String> {
    collect(&open(None, &query(log, wants, Some(seconds)), evt::EvtQueryReverseDirection)?, most)
}

/// The same for an answer that has to be right: without the right to read this log Windows otherwise hands out an
/// empty list, which looks as if nothing had happened.
pub fn read_strictly(log: &str, wants: &[Want], seconds: f64, most: usize) -> Result<Vec<Raw>, String> {
    collect(&open_with(None, &query(log, wants, Some(seconds)), evt::EvtQueryReverseDirection)?, most)
}

fn collect(results: &Handle, most: usize) -> Result<Vec<Raw>, String> {
    let mut found = Vec::new();
    let mut buffer = Vec::new();
    walk(results, |event| {
        if let Some(raw) = as_xml(event, &mut buffer).and_then(|xml| parse(&xml)) {
            found.push(raw);
        }
        found.len() < most
    });
    Ok(found)
}

/// When the oldest entry of a log was written: further back nothing is known.
pub fn oldest(log: &str) -> Option<f64> {
    let results = open(Some(log), "*", evt::EvtQueryForwardDirection).ok()?;
    let (mut buffer, mut found) = (Vec::new(), None);
    walk(&results, |event| {
        found = as_xml(event, &mut buffer).and_then(|xml| parse(&xml)).map(|raw| raw.t);
        false
    });
    found
}

fn as_xml(event: isize, buffer: &mut Vec<u16>) -> Option<String> {
    if buffer.is_empty() {
        buffer.resize(8192, 0);
    }
    loop {
        let (mut used, mut values) = (0u32, 0u32);
        let room = buffer.len() as u32 * 2;
        // SAFETY: the buffer is as large as stated.
        let ok = unsafe { evt::EvtRender(0, event, evt::EvtRenderEventXml, room, buffer.as_mut_ptr() as *mut c_void, &mut used, &mut values) } != 0;
        if ok {
            let text = &buffer[..(used as usize / 2).min(buffer.len())];
            return Some(String::from_utf16_lossy(text).trim_end_matches('\0').to_owned());
        }
        if used <= room || used > 1 << 22 {
            return None;
        }
        buffer.resize(used as usize / 2 + 1, 0);
    }
}

/// The sentence Event Viewer shows for an entry, when its source brought one along.
pub fn words(log: &str, record: u64) -> Option<String> {
    let results = open(Some(log), &format!("*[System[EventRecordID={record}]]"), evt::EvtQueryForwardDirection).ok()?;
    let (mut buffer, mut found) = (Vec::new(), None);
    walk(&results, |event| {
        found = message(event, &mut buffer);
        false
    });
    found
}

fn message(event: isize, buffer: &mut Vec<u16>) -> Option<String> {
    let source = wide(&parse(&as_xml(event, buffer)?)?.source);
    // SAFETY: a zero-terminated name; the handle is closed by `Handle`.
    let publisher = unsafe { evt::EvtOpenPublisherMetadata(0, source.as_ptr(), null(), 0, 0) };
    if publisher == 0 {
        return None;
    }
    let publisher = Handle(publisher);
    let mut used = 0u32;
    let mut text = vec![0u16; 4096];
    // SAFETY: the buffer holds `text.len()` characters.
    let ok = unsafe { evt::EvtFormatMessage(publisher.0, event, 0, 0, null(), evt::EvtFormatMessageEvent as u32, text.len() as u32, text.as_mut_ptr(), &mut used) } != 0;
    let text = String::from_utf16_lossy(&text[..(used as usize).min(text.len())]);
    let text = text.trim_end_matches('\0').trim();
    (ok && !text.is_empty()).then(|| text.to_owned())
}

// ---- waiting for new entries ----------------------------------------------------------------

type Tell = Box<dyn Fn(Raw) + Send + Sync>;

/// Calls `tell` on a thread of Windows whenever a wanted entry is written, as long as Pulse runs.
pub fn watch(log: &str, wants: &[Want], tell: impl Fn(Raw) + Send + Sync + 'static) -> bool {
    let query = wide(&query(log, wants, None));
    let context: *mut Tell = Box::into_raw(Box::new(Box::new(tell)));
    let flags = evt::EvtSubscribeToFutureEvents | evt::EvtSubscribeTolerateQueryErrors;
    // SAFETY: the context stays alive for the life of the program.
    let handle = unsafe { evt::EvtSubscribe(0, 0, null(), query.as_ptr(), 0, context as *const c_void, Some(arrived), flags) };
    if handle == 0 {
        // SAFETY: Windows did not take the context.
        drop(unsafe { Box::from_raw(context) });
    }
    handle != 0
}

unsafe extern "system" fn arrived(action: i32, context: *const c_void, event: isize) -> u32 {
    if action == evt::EvtSubscribeActionDeliver && !context.is_null() {
        if let Some(raw) = as_xml(event, &mut Vec::new()).and_then(|xml| parse(&xml)) {
            // SAFETY: the context given to `EvtSubscribe` above.
            let tell = unsafe { &*(context as *const Tell) };
            tell(raw);
        }
    }
    0
}

// ---- the XML of one entry -------------------------------------------------------------------

enum Node<'a> {
    Open { name: &'a str, attributes: &'a str, closed: bool },
    Close,
    Text(&'a str),
}

fn next<'a>(rest: &mut &'a str) -> Option<Node<'a>> {
    let Some(tag) = rest.strip_prefix('<') else {
        if rest.is_empty() {
            return None;
        }
        let (text, after) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
        *rest = after;
        return Some(Node::Text(text));
    };
    let (tag, after) = tag.split_once('>')?;
    *rest = after;
    if tag.starts_with('/') {
        return Some(Node::Close);
    }
    let closed = tag.ends_with('/');
    let tag = tag.trim_end_matches('/');
    let (name, attributes) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
    Some(Node::Open { name, attributes, closed })
}

/// The value of `name="..."` in the head of an XML element.
pub fn attribute<'a>(attributes: &'a str, name: &str) -> &'a str {
    let mut rest = attributes;
    while let Some((key, after)) = rest.split_once('=') {
        let Some(quote) = after.chars().next() else { break };
        let Some((value, after)) = after[1..].split_once(quote) else { break };
        if key.trim() == name {
            return value;
        }
        rest = after;
    }
    ""
}

fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out += before;
        let Some((name, after)) = after.split_once(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let character = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name.strip_prefix("#x").map(|hex| u32::from_str_radix(hex, 16)).or_else(|| name.strip_prefix('#').map(str::parse)).and_then(|n| n.ok()).and_then(char::from_u32),
        };
        out.extend(character);
        rest = after;
    }
    // Windows puts invisible direction marks into dates
    (out + rest).replace(['\u{200e}', '\u{200f}'], "").trim().to_owned()
}

fn bytes(hex: &str) -> Vec<u8> {
    let digits: Vec<u8> = hex.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8).collect();
    digits.chunks_exact(2).map(|pair| pair[0] << 4 | pair[1]).collect()
}

pub fn parse(xml: &str) -> Option<Raw> {
    let mut raw = Raw::default();
    let mut path: Vec<(&str, &str)> = Vec::new();
    let (mut leaf, mut content) = (false, "");
    let mut rest = xml;
    while let Some(node) = next(&mut rest) {
        match node {
            Node::Open { name, attributes, closed: true } => {
                take(&mut raw, &path, name, attributes, "");
                leaf = false;
            }
            Node::Open { name, attributes, .. } => {
                path.push((name, attributes));
                (leaf, content) = (true, "");
            }
            Node::Text(text) => content = text,
            Node::Close => {
                let (name, attributes) = path.pop()?;
                if leaf {
                    take(&mut raw, &path, name, attributes, content);
                }
                leaf = false;
            }
        }
    }
    (raw.t > 0.0 && !raw.source.is_empty()).then_some(raw)
}

/// One element without children: `path` are its parents.
fn take(raw: &mut Raw, path: &[(&str, &str)], name: &str, attributes: &str, text: &str) {
    match path.get(1).map(|(section, _)| *section) {
        Some("System") => match name {
            "Provider" => raw.source = decode(attribute(attributes, "Name")),
            "EventID" => raw.id = text.trim().parse().unwrap_or(0),
            "Level" => raw.level = text.trim().parse().unwrap_or(0),
            "EventRecordID" => raw.record = text.trim().parse().unwrap_or(0),
            "TimeCreated" => raw.t = when::parse_utc(attribute(attributes, "SystemTime")).unwrap_or(0.0),
            _ => {}
        },
        Some("EventData") => match name {
            "Binary" => raw.binary = bytes(text),
            _ => raw.data.push((decode(attribute(attributes, "Name")), decode(text))),
        },
        Some("UserData") => {
            let parent = path.last().filter(|_| path.len() > 3).map(|(parent, _)| format!("{parent}/")).unwrap_or_default();
            raw.data.push((parent + name, decode(text)));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_values() {
        let raw = parse(
            "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Microsoft-Windows-Kernel-Power' Guid='{331c}'/>\
             <EventID>41</EventID><Version>10</Version><Level>1</Level><TimeCreated SystemTime='2026-12-21T17:38:32.3555322Z'/><EventRecordID>33857</EventRecordID>\
             <Correlation/><Execution ProcessID='4' ThreadID='8'/><Security UserID='S-1-5-18'/></System><EventData><Data Name='BugcheckCode'>278</Data>\
             <Data Name='BugcheckParameter1'>0xffffa1</Data><Data Name='ConnectedStandbyInProgress'>true</Data><Data Name='Empty'></Data></EventData></Event>",
        )
        .unwrap();
        assert_eq!((raw.source.as_str(), raw.id, raw.level, raw.record), ("Microsoft-Windows-Kernel-Power", 41, 1, 33857));
        assert_eq!(raw.t.floor(), when::unix(2026, 12, 21, 17.0 * 3600.0 + 38.0 * 60.0 + 32.0, 0));
        assert_eq!((raw.number("BugcheckCode"), raw.number("BugcheckParameter1"), raw.number("ConnectedStandbyInProgress")), (0x116, 0xffffa1, 1));
        assert_eq!((raw.get("Empty"), raw.get("not there"), raw.data.len()), ("", "", 4));
    }

    #[test]
    fn old_sources_and_binary() {
        let raw = parse(
            "<Event><System><Provider Name='nvlddmkm'/><EventID Qualifiers='0'>153</EventID><Level>2</Level><TimeCreated SystemTime='2026-12-22T04:11:48Z'/></System>\
             <EventData><Data>\\Device\\UVMLiteController0x1</Data><Data>Error &lt;1&gt; &amp; more&#10;\u{200e}12/\u{200e}21</Data><Binary>EA070c00</Binary></EventData></Event>",
        )
        .unwrap();
        assert_eq!((raw.id, raw.at(0), raw.at(1), raw.at(2)), (153, "\\Device\\UVMLiteController0x1", "Error <1> & more\n12/21", ""));
        assert_eq!(raw.binary, [0xea, 0x07, 0x0c, 0x00]);
    }

    #[test]
    fn nested_user_data() {
        let raw = parse(
            "<Event><System><Provider Name='X'/><TimeCreated SystemTime='2026-12-16T11:36:12Z'/></System><UserData><Info xmlns='http://a/b/'><SystemInfo>\
             <Limit>58427949056</Limit></SystemInfo><ProcessInfo><Process_1><Name>python.exe</Name><Commit>5484728320</Commit></Process_1></ProcessInfo>\
             <Plain>7</Plain></Info></UserData></Event>",
        )
        .unwrap();
        assert_eq!((raw.number("Limit"), raw.get("Process_1/Name"), raw.number("Process_1/Commit"), raw.get("Plain")), (58427949056, "python.exe", 5484728320, "7"));
    }

    #[test]
    fn asks_in_the_language_of_the_log() {
        let wants = [Want { source: "disk", ids: &[7, 11], also: "" }, Want { source: "Windows Error Reporting", ids: &[], also: " and EventData[Data='LiveKernelEvent']" }];
        let text = query("System", &wants, Some(60.0));
        assert!(text.contains("*[System[Provider[@Name='disk'] and (EventID=7 or EventID=11) and TimeCreated[timediff(@SystemTime) &lt;= 60000]]]"), "{text}");
        assert!(text.contains("*[System[Provider[@Name='Windows Error Reporting'] and TimeCreated[timediff(@SystemTime) &lt;= 60000]] and EventData[Data='LiveKernelEvent']]"), "{text}");
        assert!(!query("System", &wants, None).contains("TimeCreated"));
    }

    #[test]
    fn reads_the_log_of_this_pc() {
        // Windows writes one of these at every start
        let wants = [Want { source: "EventLog", ids: &[6005, 6006, 6008, 6009, 6013], also: "" }];
        let found = read("System", &wants, 30.0 * 86_400.0, 5).unwrap();
        assert!(found.len() <= 5 && found.iter().all(|r| r.source == "EventLog"));
        assert!(found.windows(2).all(|two| two[0].t >= two[1].t));
        assert!(oldest("System").is_some());
    }
}
