//! Outages of the internet. A mobile line loses pings without being gone, so a second question decides;
//! and a connection that comes and goes is told once, not every time.

use std::sync::{Arc, Mutex};

const HOUR_S: f64 = 3600.0;
/// After so many outages within an hour it counts as one that comes and goes.
const MANY: usize = 3;
/// A second outage so shortly after the first is only counted.
const SHORTLY_S: f64 = 600.0;

/// Filled in when the second question is answered: whether the internet works all the same.
pub type Reply = Arc<Mutex<Option<bool>>>;

/// What the user should hear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    Lost,
    /// It was gone for so many seconds.
    Back(f64),
    ComesAndGoes { times: usize, seconds: f64 },
    /// It has held for an hour again.
    Steady,
}

#[derive(Default)]
pub struct Line {
    down_since: Option<f64>,
    second: Option<Reply>,
    /// This outage was long enough to count, and the user has heard of it.
    counted: bool,
    told: bool,
    /// When the outages of the last hour began, and when the last one was over.
    outages: Vec<f64>,
    ended: f64,
    unstable: bool,
}

impl Line {
    /// Once per reading. `answer`: a ping came back; `ask` puts the second question after `hold` seconds
    /// without one.
    pub fn tick(&mut self, answer: bool, hold: f64, now: f64, ask: impl FnOnce() -> Reply) -> Option<News> {
        if answer {
            return self.answered(now);
        }
        let since = *self.down_since.get_or_insert(now);
        if self.counted || now - since < hold {
            return None;
        }
        let reply = self.second.get_or_insert_with(ask).lock().ok().and_then(|reply| *reply);
        match reply {
            None => return None,
            // it works, only the pings get lost: wait as long as before
            Some(true) => {
                (self.second, self.down_since) = (None, Some(now));
                return None;
            }
            Some(false) => self.second = None,
        }
        self.counted = true;
        self.outages.retain(|began| now - began < HOUR_S);
        self.outages.push(since);
        let first = self.outages[0];
        if self.unstable {
            return None;
        }
        if self.outages.len() >= MANY {
            self.unstable = true;
            return Some(News::ComesAndGoes { times: self.outages.len(), seconds: now - first });
        }
        if self.outages.len() > 1 && since - first < SHORTLY_S {
            return None;
        }
        self.told = true;
        Some(News::Lost)
    }

    fn answered(&mut self, now: f64) -> Option<News> {
        self.second = None;
        let began = self.down_since.take();
        if std::mem::take(&mut self.counted) {
            self.ended = now;
        }
        if std::mem::take(&mut self.told) {
            return began.map(|began| News::Back(now - began));
        }
        if self.unstable && now - self.ended >= HOUR_S {
            self.unstable = false;
            self.outages.clear();
            return Some(News::Steady);
        }
        None
    }

    /// The PC slept: what was building up starts again, and an hour asleep is no hour that held.
    pub fn slept(&mut self, now: f64) {
        if !self.counted {
            (self.second, self.down_since) = (None, None);
        }
        self.ended = now;
    }
}

/// Tries to open a connection, on a thread of its own. Some networks swallow pings, and a slow line
/// answers them too late.
#[cfg(not(test))]
pub fn second_question(target: &str) -> Reply {
    let reply = Reply::default();
    let (answer, target) = (Arc::clone(&reply), target.to_owned());
    let asked = std::thread::Builder::new().name("is the internet there".to_owned()).spawn(move || {
        let works = [target.as_str(), "1.1.1.1", "8.8.8.8"].into_iter().any(reaches);
        if let Ok(mut answer) = answer.lock() {
            *answer = Some(works);
        }
    });
    if asked.is_err() {
        *reply.lock().unwrap_or_else(|broken| broken.into_inner()) = Some(false);
    }
    reply
}

#[cfg(test)]
pub fn second_question(_target: &str) -> Reply {
    Arc::new(Mutex::new(Some(false)))
}

#[cfg(not(test))]
fn reaches(host: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let patience = std::time::Duration::from_secs(5);
    (host, 443).to_socket_addrs().is_ok_and(|mut addresses| addresses.next().is_some_and(|address| TcpStream::connect_timeout(&address, patience).is_ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gone() -> Reply {
        Arc::new(Mutex::new(Some(false)))
    }

    /// Outages as (beginning, end) in seconds; what the user hears, with the second it comes.
    fn play(outages: &[(i32, i32)], until: i32) -> Vec<(i32, News)> {
        let mut line = Line::default();
        (0..until).filter_map(|t| line.tick(!outages.iter().any(|(from, to)| (*from..*to).contains(&t)), 20.0, f64::from(t), gone).map(|news| (t, news))).collect()
    }

    #[test]
    fn one_outage_is_told_with_its_end() {
        assert_eq!(play(&[(100, 400)], 1_000), [(120, News::Lost), (400, News::Back(300.0))]);
        // shorter than the limit
        assert!(play(&[(100, 115), (200, 219)], 1_000).is_empty());
    }

    #[test]
    fn a_line_that_comes_and_goes_is_told_once() {
        // every four minutes for half a minute, for two hours
        let outages: Vec<(i32, i32)> = (0..30).map(|n| (60 + n * 240, 90 + n * 240)).collect();
        let heard = play(&outages, 12_000);
        let news: Vec<News> = heard.iter().map(|(_, news)| *news).collect();
        assert!(matches!(news[..], [News::Lost, News::Back(_), News::ComesAndGoes { times: 3, .. }, News::Steady]), "{heard:?}");
        // the quiet lasts until it has held for an hour
        assert_eq!(heard[3].0, outages[29].1 + 3_600);
    }

    #[test]
    fn two_outages_far_apart_are_both_told() {
        let news = play(&[(100, 200), (1_000, 1_100)], 2_000);
        assert_eq!(news.len(), 4, "{news:?}");
        // and two close ones only once
        assert_eq!(play(&[(100, 200), (300, 400)], 2_000).len(), 2);
    }

    #[test]
    fn a_slow_line_is_no_outage() {
        let mut line = Line::default();
        let works = || Arc::new(Mutex::new(Some(true)));
        assert!((0..600).all(|t| line.tick(false, 20.0, f64::from(t), works).is_none()));
        // nobody has answered the second question yet
        let open = Reply::default();
        let mut line = Line::default();
        assert!((0..60).all(|t| line.tick(false, 20.0, f64::from(t), || Arc::clone(&open)).is_none()));
        *open.lock().unwrap() = Some(false);
        assert_eq!(line.tick(false, 20.0, 60.0, gone), Some(News::Lost));
        assert_eq!(line.tick(true, 20.0, 61.0, gone), Some(News::Back(61.0)));
    }

    #[test]
    fn a_sleep_ends_what_was_building_up() {
        let mut line = Line::default();
        assert_eq!(line.tick(false, 20.0, 10.0, gone), None);
        line.slept(5_000.0);
        assert_eq!(line.tick(false, 20.0, 5_001.0, gone), None);
        assert_eq!(line.tick(false, 20.0, 5_021.0, gone), Some(News::Lost));
    }
}
