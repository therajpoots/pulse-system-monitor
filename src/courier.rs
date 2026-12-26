//! Takes the alerts to where they are read: a Windows notification, a sound, and the phone (ntfy,
//! Telegram or a Discord channel). On a thread of its own, since a sound takes a second and the internet
//! may take long or be gone.
//!
//! On a slow line a message often arrives while the answer to it gets lost. Such a message must not go
//! out again and again: ntfy is asked first whether it has it, and the services that cannot be asked get
//! it only once.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use crate::alerts::{Channel, Delivery, Entry, Hub, Job, Level, Went};
use crate::json::Json;
use crate::settings::UserSettings;
use crate::sources::http::{self, json_string, NoAnswer, Reply};
use crate::when;

/// The services on the phone.
const PHONE: [Channel; 3] = [Channel::Ntfy, Channel::Telegram, Channel::Discord];
/// A state of the PC is no news any more after this time; an event, such as a finished job, is for longer.
const STATE_S: f64 = 3600.0;
const EVENT_S: f64 = 12.0 * 3600.0;
/// Pauses before the next tries, in seconds.
const PAUSES: [f64; 5] = [60.0, 120.0, 300.0, 600.0, 900.0];

/// A message for the phone that is on its way.
#[derive(Clone, Debug)]
struct Parcel {
    channel: Channel,
    entry: Entry,
    /// The words it went out with, when no answer came: it may be on the phone already.
    sent: Option<String>,
    tries: usize,
    /// Not to be tried before this time.
    due: f64,
}

impl Parcel {
    fn new(channel: Channel, entry: &Entry) -> Parcel {
        Parcel { channel, entry: entry.clone(), sent: None, tries: 0, due: 0.0 }
    }

    fn is_old(&self, now: f64) -> bool {
        let state = matches!(self.entry.rule.as_str(), "vram" | "gpu_hot" | "cpu_hot" | "ram" | "net_down" | "power" | "train_stall" | "camera" | "microphone" | "test");
        now - self.entry.t > if state { STATE_S } else { EVENT_S }
    }

    /// Says nothing any more once `newer` is there: the internet is back, or the same once more.
    fn is_outdated_by(&self, newer: &Parcel) -> bool {
        let same = self.entry.rule == newer.entry.rule && (self.entry.rule == "net_down" || self.entry.title == newer.entry.title);
        self.channel == newer.channel && same && self.entry.rule != "test"
    }
}

#[derive(Debug, PartialEq)]
enum Fate {
    Arrived,
    /// It went out, no answer came, and the service cannot be asked.
    Unsure,
    /// Another try makes sense.
    Later(String),
    Never(String),
}

/// The way to the services; the tests have one of their own.
trait Web {
    fn post(&self, url: &str, body: &str) -> Result<Reply, NoAnswer>;
    fn get(&self, url: &str) -> Result<Reply, String>;
}

struct Internet;

impl Web for Internet {
    fn post(&self, url: &str, body: &str) -> Result<Reply, NoAnswer> {
        http::post_json(url, body)
    }
    fn get(&self, url: &str) -> Result<Reply, String> {
        http::get(url, "application/x-ndjson")
    }
}

/// The name by which ntfy knows a message. A second one with the same name takes the place of the first
/// on the phone.
fn name_of(entry: &Entry, host: &str) -> String {
    let mut hasher = DefaultHasher::new();
    (&entry.title, &entry.text, host).hash(&mut hasher);
    format!("pulse-{:.0}-{}-{:04x}", entry.t, entry.rule, hasher.finish() & 0xffff)
}

/// Address and body of the message for a phone service.
fn letter(channel: Channel, set: &UserSettings, title: &str, text: &str, level: Level, name: &str) -> Result<(String, String), String> {
    match channel {
        Channel::Ntfy => {
            if set.ntfy_topic.trim().is_empty() {
                return Err("no topic chosen yet".to_owned());
            }
            let (tag, priority) = match level {
                Level::Good => ("white_check_mark", 3),
                Level::Info => ("information_source", 3),
                Level::Warn => ("warning", 4),
                Level::Bad => ("rotating_light", 4),
            };
            let body = format!(
                "{{\"topic\":{},\"title\":{},\"message\":{},\"priority\":{priority},\"tags\":[\"{tag}\"],\"sequence_id\":{}}}",
                json_string(set.ntfy_topic.trim()),
                json_string(title),
                json_string(text),
                json_string(name)
            );
            Ok((format!("{}/", set.ntfy_server.trim().trim_end_matches('/')), body))
        }
        Channel::Telegram => {
            let token = set.telegram_token.trim();
            if !valid_token(token) {
                return Err("the bot token is missing or incomplete".to_owned());
            }
            if set.telegram_chat.trim().is_empty() {
                return Err("no chat yet: press \"Find my chat\"".to_owned());
            }
            let body = format!("{{\"chat_id\":{},\"text\":{}}}", json_string(set.telegram_chat.trim()), json_string(&format!("{title}\n{text}")));
            Ok((format!("https://api.telegram.org/bot{token}/sendMessage"), body))
        }
        Channel::Discord => {
            let url = set.discord_url.trim();
            let known = ["https://discord.com/api/webhooks/", "https://discordapp.com/api/webhooks/", "https://ptb.discord.com/api/webhooks/", "https://canary.discord.com/api/webhooks/"];
            if !known.iter().any(|k| url.starts_with(k)) {
                return Err("this is not a Discord webhook address".to_owned());
            }
            let body = format!("{{\"username\":\"Pulse\",\"content\":{},\"allowed_mentions\":{{\"parse\":[]}}}}", json_string(&format!("**{title}**\n{text}")));
            Ok((url.to_owned(), body))
        }
        Channel::Windows | Channel::Sound => Err(String::new()),
    }
}

pub fn valid_token(token: &str) -> bool {
    token.split_once(':').map(|(bot, key)| bot.len() >= 6 && bot.bytes().all(|b| b.is_ascii_digit()) && key.len() >= 20 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).unwrap_or(false)
}

/// What a service says about a message that went out before.
enum There {
    Yes,
    No,
    Silent(String),
    /// It does not let anybody read.
    Closed,
}

/// Asks ntfy whether the message is there already.
fn look_for(web: &dyn Web, set: &UserSettings, entry: &Entry, text: &str, name: &str, now: f64) -> There {
    // counted back from now: the clocks need not agree
    let since = (now - entry.t).max(0.0) + 120.0;
    let url = format!("{}/{}/json?poll=1&since={since:.0}s", set.ntfy_server.trim().trim_end_matches('/'), set.ntfy_topic.trim());
    let reply = match web.get(&url) {
        Ok(reply) => reply,
        Err(why) => return There::Silent(why),
    };
    match reply.status {
        200..=299 => {}
        429 | 500.. => return There::Silent(format!("the server answered {}", reply.status)),
        _ => return There::Closed,
    }
    let is_ours = |message: &Json| {
        let field = |key: &str| message.get(key).and_then(Json::text);
        // older servers do not give the name back
        field("sequence_id") == Some(name) || (field("title") == Some(&entry.title) && field("message") == Some(text))
    };
    if reply.body.lines().filter_map(Json::parse).any(|message| is_ours(&message)) { There::Yes } else { There::No }
}

fn deliver(web: &dyn Web, parcel: &mut Parcel, set: &UserSettings, host: &str, now: f64, utc_offset: i64) -> Fate {
    let entry = &parcel.entry;
    let name = name_of(entry, host);
    if let Some(text) = &parcel.sent {
        match look_for(web, set, entry, text, &name, now) {
            There::Yes => return Fate::Arrived,
            There::No => {}
            There::Silent(why) => return Fate::Later(why),
            There::Closed => return Fate::Unsure,
        }
    }
    // a message that had to wait says when it happened
    let late = if now - entry.t > 90.0 { format!(" ({})", when::time(entry.t, utc_offset)) } else { String::new() };
    let text = format!("{}{late}\n{host}", entry.text);
    let (url, body) = match letter(parcel.channel, set, &entry.title, &text, entry.level, &name) {
        Ok(letter) => letter,
        Err(why) => return Fate::Never(why),
    };
    let ask_first = parcel.channel == Channel::Ntfy;
    match web.post(&url, &body) {
        Ok(reply) if (200..300).contains(&reply.status) => Fate::Arrived,
        Ok(reply) => {
            let said = ["description", "error", "message"].iter().find_map(|key| http::json_field(&reply.body, key)).unwrap_or_else(|| "no reason given".to_owned());
            let why = format!("refused: {said} ({})", reply.status);
            // something between here and the service gave up waiting: the service may have it
            let between = matches!(reply.status, 502 | 504);
            if between && !ask_first {
                return Fate::Unsure;
            }
            parcel.sent = between.then_some(text);
            if reply.status == 429 || reply.status >= 500 { Fate::Later(why) } else { Fate::Never(why) }
        }
        Err(NoAnswer { sent: true, .. }) if !ask_first => Fate::Unsure,
        Err(why) => {
            if why.sent {
                parcel.sent = Some(text);
            }
            Fate::Later(why.text)
        }
    }
}

/// The new messages go behind the ones that wait, and what they make pointless goes.
fn put_behind(waiting: &mut Vec<Parcel>, new: Vec<Parcel>) {
    if !new.is_empty() {
        // perhaps the internet is there again: everything is tried once more
        waiting.iter_mut().for_each(|parcel| parcel.due = 0.0);
    }
    for parcel in new {
        waiting.retain(|old| !old.is_outdated_by(&parcel));
        waiting.push(parcel);
    }
}

/// Sends what is due through one service, the oldest first. Returns how the last one went.
fn send_through(web: &dyn Web, channel: Channel, waiting: &mut Vec<Parcel>, set: &UserSettings, host: &str, now: &dyn Fn() -> f64, utc_offset: i64) -> Option<Went> {
    let mut last = None;
    let mut index = 0;
    while index < waiting.len() {
        let t = now();
        let parcel = &mut waiting[index];
        if parcel.channel != channel {
            index += 1;
            continue;
        }
        if parcel.due > t {
            break;
        }
        match deliver(web, parcel, set, host, t, utc_offset) {
            Fate::Arrived => last = Some(Went::Sent),
            Fate::Unsure => last = Some(Went::Unsure),
            Fate::Never(why) => last = Some(Went::Failed(why)),
            Fate::Later(why) => {
                last = Some(Went::Failed(why));
                let due = now() + PAUSES[parcel.tries.min(PAUSES.len() - 1)];
                parcel.tries += 1;
                if !parcel.is_old(t) && parcel.entry.rule != "test" {
                    // the others would fare no better, and would arrive before it
                    waiting.iter_mut().filter(|other| other.channel == channel).for_each(|other| other.due = due);
                    break;
                }
            }
        }
        waiting.remove(index);
    }
    last
}

fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Hours (local) in which no sound is made.
fn is_quiet(now: f64, utc_offset: i64, from: u32, to: u32) -> bool {
    let hour = when::civil(now, utc_offset).hour;
    match from.cmp(&to) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => (from..to).contains(&hour),
        std::cmp::Ordering::Greater => hour >= from || hour < to,
    }
}

/// Lives as long as Pulse and takes one job after the other.
pub fn run(inbox: Receiver<Job>, hub: Hub) {
    let utc_offset = crate::sources::win::local_utc_offset_seconds();
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    let mut waiting: Vec<Parcel> = Vec::new();
    let note = |channel: Channel, change: &dyn Fn(&mut Delivery)| {
        if let Ok(mut st) = hub.lock() {
            change(st.channels.entry(channel).or_default());
        }
        if let Some(services) = crate::engine::get() {
            services.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    };
    loop {
        let next = waiting.iter().map(|parcel| parcel.due).reduce(f64::min);
        let first = match next.map(|due| Duration::from_secs_f64((due - unix_now()).clamp(1.0, 900.0))) {
            None => inbox.recv().map(Some).map_err(|_| ()),
            Some(pause) => match inbox.recv_timeout(pause) {
                Ok(job) => Ok(Some(job)),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(()),
            },
        };
        let Ok(first) = first else { return };
        let set = crate::engine::settings();
        let mut new = Vec::new();
        for job in first.into_iter().chain(inbox.try_iter()) {
            let wanted = |channel: Channel| match job.only {
                Some(only) => only == channel,
                None => match channel {
                    Channel::Windows => set.alert_notify,
                    Channel::Sound => set.alert_sound != "off" && !is_quiet(unix_now(), utc_offset, set.alert_quiet_from, set.alert_quiet_to),
                    Channel::Ntfy => set.ntfy_on,
                    Channel::Telegram => set.telegram_on,
                    Channel::Discord => set.discord_on,
                },
            };
            if wanted(Channel::Windows) {
                crate::tray::notify(&job.entry.title, &job.entry.text, job.entry.level);
                note(Channel::Windows, &|d| *d = Delivery { at: unix_now(), went: Some(Went::Sent), ..Default::default() });
            }
            if wanted(Channel::Sound) {
                let kind = if set.alert_sound == "off" { "chime" } else { set.alert_sound.as_str() };
                let played = crate::chime::play(kind, job.entry.level, set.alert_volume);
                let went = if played { Went::Sent } else { Went::Failed(here!("Windows could not play the sound").to_owned()) };
                note(Channel::Sound, &|d| *d = Delivery { at: unix_now(), went: Some(went.clone()), ..Default::default() });
            }
            new.extend(PHONE.into_iter().filter(|channel| wanted(*channel)).map(|channel| Parcel::new(channel, &job.entry)));
        }
        put_behind(&mut waiting, new);
        for channel in PHONE {
            if !waiting.iter().any(|parcel| parcel.channel == channel && parcel.due <= unix_now()) {
                continue;
            }
            note(channel, &|d| d.sending = true);
            let went = send_through(&Internet, channel, &mut waiting, &set, &host, &unix_now, utc_offset);
            let count = waiting.iter().filter(|parcel| parcel.channel == channel).count();
            note(channel, &|d| *d = Delivery { at: unix_now(), went: went.clone(), sending: false, waiting: count });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// What happens to one message on its way.
    #[derive(Clone, Copy, PartialEq)]
    enum Road {
        Good,
        /// It arrives, the answer does not.
        AnswerLost,
        NoInternet,
        Status(u32),
    }

    /// A phone at the end of a road that changes with every message.
    struct Phone {
        roads: RefCell<Vec<Road>>,
        got: RefCell<Vec<String>>,
        asked: RefCell<usize>,
        /// An old server does not know the names of messages.
        old: bool,
        closed: bool,
    }

    impl Phone {
        fn new(roads: &[Road]) -> Phone {
            Phone { roads: RefCell::new(roads.iter().rev().copied().collect()), got: RefCell::default(), asked: RefCell::default(), old: false, closed: false }
        }
        fn road(&self) -> Road {
            self.roads.borrow_mut().pop().unwrap_or(Road::Good)
        }
    }

    impl Web for Phone {
        fn post(&self, _url: &str, body: &str) -> Result<Reply, NoAnswer> {
            let road = self.road();
            if matches!(road, Road::Good | Road::AnswerLost | Road::Status(504)) {
                self.got.borrow_mut().push(body.to_owned());
            }
            match road {
                Road::Good => Ok(Reply { status: 200, body: "{\"id\":\"x\"}".to_owned() }),
                Road::Status(status) => Ok(Reply { status, body: String::new() }),
                Road::AnswerLost => Err(NoAnswer { text: "no answer in time".to_owned(), sent: true }),
                Road::NoInternet => Err(NoAnswer { text: "could not connect".to_owned(), sent: false }),
            }
        }
        fn get(&self, url: &str) -> Result<Reply, String> {
            assert!(url.starts_with("https://ntfy.sh/pulse-abc/json?poll=1&since="), "{url}");
            *self.asked.borrow_mut() += 1;
            if self.closed {
                return Ok(Reply { status: 403, body: String::new() });
            }
            if self.road() != Road::Good {
                return Err("no answer in time".to_owned());
            }
            let lines = self.got.borrow().iter().map(|body| if self.old { body.replace("sequence_id", "unknown") } else { body.clone() }).collect::<Vec<_>>();
            Ok(Reply { status: 200, body: format!("{{\"id\":\"a\",\"event\":\"open\"}}\n{}\n", lines.join("\n")) })
        }
    }

    fn settings() -> UserSettings {
        UserSettings {
            ntfy_topic: "pulse-abc".into(),
            telegram_token: "1234567890:AAExampleExampleExampleExample_-1".into(),
            telegram_chat: "42".into(),
            ..Default::default()
        }
    }

    fn entry(t: f64, rule: &str, title: &str) -> Entry {
        Entry { t, rule: rule.into(), level: Level::Warn, title: title.into(), text: "97 % of the memory\nis \"in use\".".into(), told: true }
    }

    /// Lets an hour and a half pass, with a look every ten seconds.
    fn wait(phone: &Phone, waiting: &mut Vec<Parcel>, from: f64) -> Option<Went> {
        let mut last = None;
        for step in 0..540 {
            let now = from + f64::from(step) * 10.0;
            for channel in PHONE {
                last = send_through(phone, channel, waiting, &settings(), "HOME-PC", &|| now, 0).or(last);
            }
        }
        last
    }

    #[test]
    fn a_lost_answer_does_not_bring_the_message_twice() {
        for old in [false, true] {
            // the answers to the message and to the first question get lost
            let phone = Phone { old, ..Phone::new(&[Road::AnswerLost, Road::NoInternet]) };
            let mut waiting = vec![Parcel::new(Channel::Ntfy, &entry(1_000.0, "ram", "Memory nearly full"))];
            assert_eq!(wait(&phone, &mut waiting, 1_000.0), Some(Went::Sent));
            assert_eq!((phone.got.borrow().len(), *phone.asked.borrow(), waiting.len()), (1, 2, 0));
        }
    }

    #[test]
    fn what_never_arrived_goes_out_again() {
        // it went out, but nobody has seen it: 504 without a message, and a dead line at first
        let phone = Phone::new(&[Road::NoInternet, Road::Status(502), Road::Good]);
        let mut waiting = vec![Parcel::new(Channel::Ntfy, &entry(1_000.0, "train_done", "train.py is done"))];
        assert_eq!(wait(&phone, &mut waiting, 1_000.0), Some(Went::Sent));
        assert_eq!((phone.got.borrow().len(), *phone.asked.borrow(), waiting.len()), (1, 1, 0));
        // it says when it happened
        assert!(phone.got.borrow()[0].contains("(00:16)"), "{}", phone.got.borrow()[0]);
    }

    #[test]
    fn who_cannot_be_asked_gets_it_once() {
        let phone = Phone::new(&[Road::AnswerLost]);
        let mut waiting = vec![Parcel::new(Channel::Telegram, &entry(1_000.0, "ram", "Memory nearly full"))];
        assert_eq!(wait(&phone, &mut waiting, 1_000.0), Some(Went::Unsure));
        assert_eq!((phone.got.borrow().len(), waiting.len()), (1, 0));
        // the same for a topic that only its owner may read
        let phone = Phone { closed: true, ..Phone::new(&[Road::AnswerLost]) };
        let mut waiting = vec![Parcel::new(Channel::Ntfy, &entry(1_000.0, "ram", "Memory nearly full"))];
        assert_eq!(wait(&phone, &mut waiting, 1_000.0), Some(Went::Unsure));
        assert_eq!((phone.got.borrow().len(), waiting.len()), (1, 0));
    }

    #[test]
    fn a_dead_line_is_not_tried_for_ever() {
        let phone = Phone::new(&[Road::NoInternet; 600]);
        let mut waiting = vec![Parcel::new(Channel::Ntfy, &entry(1_000.0, "ram", "Memory nearly full")), Parcel::new(Channel::Ntfy, &entry(1_000.0, "train_done", "train.py is done"))];
        wait(&phone, &mut waiting, 1_000.0);
        // the state is old news after an hour, the finished job still waits
        assert_eq!(waiting.iter().map(|parcel| parcel.entry.rule.as_str()).collect::<Vec<_>>(), ["train_done"]);
        let tries = 600 - phone.roads.borrow().len();
        assert!((8..=16).contains(&tries), "{tries} tries");
    }

    #[test]
    fn back_takes_the_place_of_lost() {
        let mut waiting = vec![
            Parcel { due: 9e9, ..Parcel::new(Channel::Ntfy, &entry(1.0, "net_down", "Internet connection lost")) },
            Parcel { due: 9e9, ..Parcel::new(Channel::Ntfy, &entry(2.0, "ram", "Memory nearly full")) },
            Parcel { due: 9e9, ..Parcel::new(Channel::Telegram, &entry(1.0, "net_down", "Internet connection lost")) },
        ];
        put_behind(&mut waiting, vec![Parcel::new(Channel::Ntfy, &entry(300.0, "net_down", "Internet is back")), Parcel::new(Channel::Ntfy, &entry(301.0, "ram", "Memory nearly full"))]);
        let left: Vec<(Channel, f64)> = waiting.iter().map(|parcel| (parcel.channel, parcel.entry.t)).collect();
        assert_eq!(left, [(Channel::Telegram, 1.0), (Channel::Ntfy, 300.0), (Channel::Ntfy, 301.0)]);
        assert!(waiting.iter().all(|parcel| parcel.due == 0.0));
    }

    #[test]
    fn quiet_hours_over_midnight() {
        let at = |hour: f64| hour * 3600.0;
        assert!(is_quiet(at(23.5), 0, 22, 7) && is_quiet(at(3.0), 0, 22, 7) && !is_quiet(at(12.0), 0, 22, 7));
        assert!(is_quiet(at(13.0), 0, 12, 14) && !is_quiet(at(14.0), 0, 12, 14));
        assert!(!is_quiet(at(3.0), 0, 0, 0));
    }

    #[test]
    fn letters_for_the_phone() {
        let mut set = UserSettings { ntfy_topic: "pulse-abc".into(), ..Default::default() };
        let (url, body) = letter(Channel::Ntfy, &set, "Done \"now\"", "a\nb", Level::Good, "pulse-1-ram-00ff").unwrap();
        assert_eq!(url, "https://ntfy.sh/");
        assert_eq!(body, r#"{"topic":"pulse-abc","title":"Done \"now\"","message":"a\nb","priority":3,"tags":["white_check_mark"],"sequence_id":"pulse-1-ram-00ff"}"#);
        assert!(letter(Channel::Telegram, &set, "", "", Level::Good, "").is_err());
        set.telegram_token = "1234567890:AAExampleExampleExampleExample_-1".into();
        assert!(letter(Channel::Telegram, &set, "", "", Level::Good, "").unwrap_err().contains("Find my chat"));
        set.telegram_chat = "-10042".into();
        assert!(letter(Channel::Telegram, &set, "T", "x", Level::Bad, "").unwrap().1.contains(r#""chat_id":"-10042","text":"T\nx""#));
        set.discord_url = "https://example.com/api/webhooks/1/2".into();
        assert!(letter(Channel::Discord, &set, "T", "x", Level::Bad, "").is_err());
    }

    #[test]
    fn names_that_ntfy_accepts() {
        let name = name_of(&entry(1_766_693_376.4, "disk_low", "Drive E: is nearly full"), "HOME-PC");
        assert!(name.starts_with("pulse-1766693376-disk_low-") && name.len() <= 64, "{name}");
        assert!(name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "{name}");
        assert_ne!(name, name_of(&entry(1_766_693_376.4, "disk_low", "Drive C: is nearly full"), "HOME-PC"));
    }
}
