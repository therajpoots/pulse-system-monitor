//! What the page "Where your data goes" shows for a span of days: the programs with their amounts as Windows
//! tells them, together with the places, the hours and the files out of the trail. All of it stands in small
//! files, one for each day, so a thread of its own reads those; the days that are over it reads only once.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::datause::{self, Amount};
use crate::sources::reads;
use crate::trail::{self, Hours, Place, Read, Told};
use crate::{dataview, longterm, screentime, when};

const DAY_S: f64 = 86_400.0;

/// So many days, today among them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Span {
    Today,
    #[default]
    Week,
    Month,
}

impl Span {
    pub const ALL: [(Span, &'static str); 3] = [(Span::Today, "Today"), (Span::Week, "7 days"), (Span::Month, "30 days")];

    pub fn days(self) -> i64 {
        match self {
            Span::Today => 1,
            Span::Week => 7,
            Span::Month => 30,
        }
    }
}

/// Files of a person that a program has read, by the folder they lie in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub name: String,
    /// The profile of a browser: passwords, cookies, visited pages.
    pub secret: bool,
    pub bytes: u64,
    pub last: f64,
    /// The one that was read last comes first.
    pub files: Vec<(String, Read)>,
}

/// One program over the whole span.
#[derive(Clone, Debug, Default)]
pub struct Row {
    /// The same for all of its versions.
    pub family: String,
    pub file: String,
    pub name: String,
    pub note: String,
    pub amount: Amount,
    /// What Pulse has seen with its places; the rest passed while Pulse was closed, or before it wrote them down.
    pub seen: Amount,
    /// Sent in hours in which nobody has touched the PC.
    pub away: u64,
    /// Most first.
    pub places: Vec<Place>,
    /// The hours of every day of the span.
    pub cells: Vec<Hours>,
    pub folders: Vec<Folder>,
    /// More files than are listed.
    pub more: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub first: i64,
    pub today: i64,
    pub offset: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub question: Question,
    /// What has sent most comes first.
    pub rows: Vec<Row>,
    /// Whether anybody was at the PC, by day and hour; none when nobody can say.
    pub there: Vec<[Option<bool>; 24]>,
    /// What the networks have carried, and how much of that belongs to a program.
    pub total: Amount,
    pub named: Amount,
    /// The first day of the span on which the places were written down.
    pub since: Option<i64>,
}

impl Picture {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Sent in hours in which nobody has touched the PC, by all programs.
    pub fn away(&self) -> u64 {
        self.rows.iter().map(|row| row.away).sum()
    }

    /// Sent in hours of which nobody knows whether somebody was there, by all programs.
    pub fn unwatched(&self) -> u64 {
        let of_row = |row: &Row| -> u64 { row.cells.iter().zip(&self.there).flat_map(|(hours, there)| hours.iter().zip(there)).filter(|(_, there)| there.is_none()).map(|(hour, _)| hour.up).sum() };
        self.rows.iter().map(of_row).sum()
    }

    /// Share of what the programs have sent whose hour is known, 0 to 1: Windows is asked for the hours of the
    /// past one by one.
    pub fn timed(&self) -> f32 {
        let hours: u64 = self.rows.iter().flat_map(|row| row.cells.iter().flatten()).map(|hour| hour.up).sum();
        if self.named.up == 0 { 1.0 } else { (hours as f64 / self.named.up as f64).min(1.0) as f32 }
    }

    /// Share of what was sent that has a name, 0 to 1.
    pub fn accounted(&self) -> Option<f32> {
        (self.total.up > 0).then(|| (self.named.up as f64 / self.total.up as f64).min(1.0) as f32)
    }
}

/// Everything that is known of one day.
#[derive(Clone, Debug, Default)]
struct Parts {
    used: datause::Day,
    trail: Option<trail::Day>,
    told: Option<Told>,
    there: [Option<bool>; 24],
}

/// The same for all versions of a program. Windows counts an app of the Store by the name of its package,
/// the trail by its file: both get the same one.
pub fn family_of(id: &str) -> String {
    let small = id.to_lowercase();
    let package = || {
        let (_, inside) = small.split_once(r"\windowsapps\")?;
        let folder = inside.split('\\').next()?;
        let (name, _) = folder.split_once('_')?;
        let (_, publisher) = folder.rsplit_once('_')?;
        Some(format!("{name}_{publisher}"))
    };
    package().unwrap_or_else(|| datause::family(id))
}

/// The days that are over, once they were read.
type Known = Arc<Mutex<HashMap<i64, Arc<Parts>>>>;

/// Whether anybody was at the PC in each hour: from the trail, and for the time before it from the screen
/// time and from the hours in which Pulse was running at all.
fn there(number: i64, trail: Option<&trail::Day>, counted: Option<(i64, i64)>, ran: &HashMap<i64, [bool; 24]>) -> [Option<bool>; 24] {
    let screen = screentime::read_day(number);
    std::array::from_fn(|hour| {
        if let Some(known) = trail.and_then(|day| day.somebody(hour)) {
            return Some(known);
        }
        let seconds: f32 = screen.as_ref().map_or(0.0, |screen| screen.of(screentime::Kind::Program).map(|used| used.hours[hour]).sum());
        if seconds > 0.0 {
            return Some(true);
        }
        // the first day of the screen time counts from the moment it was switched on
        let begun = match counted {
            Some((first, last)) if number == first && number <= last => screen.as_ref().and_then(|screen| screen.first).is_some_and(|first| (hour as f32 + 1.0) * 3600.0 > first),
            Some((first, last)) => number > first && number <= last,
            None => false,
        };
        (begun && ran.get(&number).is_some_and(|hours| hours[hour])).then_some(false)
    })
}

/// Reads the days of a span, the first one first.
fn days_of(question: &Question, known: &Known) -> Vec<Arc<Parts>> {
    let Question { first, today, offset } = *question;
    let midnight = |number: i64| number as f64 * DAY_S - offset as f64;
    let kept = screentime::days_kept();
    let counted = kept.first().copied().zip(kept.last().copied());
    let table = longterm::Table::read(midnight(first), midnight(today + 1));
    let ran: HashMap<i64, [bool; 24]> = table.map(|table| table.hours("cpu.util", offset).into_iter().map(|(day, hours)| (day, hours.map(|load| !load.is_nan()))).collect()).unwrap_or_default();
    (first..=today)
        .map(|number| {
            if number == today {
                let trail = Some(trail::hub().today.clone()).filter(|day| day.number == today);
                let used = Some(datause::hub().today.clone()).filter(|day| day.number == today).unwrap_or_default();
                let there = there(number, trail.as_ref(), counted, &ran);
                return Arc::new(Parts { used, there, trail, told: trail::read_told(number) });
            }
            let before = known.lock().ok().and_then(|known| known.get(&number).cloned());
            if let Some(parts) = before.filter(|parts| parts.told.is_some()) {
                return parts;
            }
            let trail = trail::read_day(number);
            let there = there(number, trail.as_ref(), counted, &ran);
            let parts = Arc::new(Parts { used: datause::read_day(number).unwrap_or_default(), there, trail, told: trail::read_told(number) });
            if let Ok(mut known) = known.lock() {
                known.insert(number, Arc::clone(&parts));
            }
            parts
        })
        .collect()
}

/// The folder a file is counted under, and whether it is a secret one.
fn folder_of(file: &str, home: &str) -> (String, bool) {
    if let Some(whose) = reads::secret_of(file) {
        return (format!("Profile of {whose}"), true);
    }
    let parent = file.rsplit_once('\\').map_or("", |(parent, _)| parent);
    let below = |folder: &str, depth: usize| folder.split('\\').take(depth).collect::<Vec<_>>().join("\\");
    let home = home.trim_end_matches('\\');
    let inside = !home.is_empty() && parent.get(..home.len()).is_some_and(|start| start.eq_ignore_ascii_case(home)) && matches!(parent.as_bytes().get(home.len()), None | Some(b'\\'));
    match inside {
        // "Documents" says more than the whole way to it
        true => {
            let rest = parent[home.len()..].trim_start_matches('\\');
            (if rest.is_empty() { "Your user folder".to_owned() } else { below(rest, 1) }, false)
        }
        // on another drive two folders: the first one is often only a name
        false => {
            let folder = below(parent, 3);
            (if folder.ends_with(':') { folder + "\\" } else { folder }, false)
        }
    }
}

impl Picture {
    fn of(question: Question, days: &[Arc<Parts>], home: &str) -> Picture {
        /// The hour was watched from one end to the other, so its own numbers count.
        const WHOLE_HOUR: f32 = 3_400.0;
        let mut rows: BTreeMap<String, Row> = BTreeMap::new();
        let mut places: HashMap<String, BTreeMap<String, Place>> = HashMap::new();
        // by program, folder and file
        let mut folders: HashMap<String, BTreeMap<String, (bool, BTreeMap<String, Read>)>> = HashMap::new();
        let mut picture = Picture { there: days.iter().map(|day| day.there).collect(), ..Picture::default() };
        let most = |a: Amount, b: Amount| Amount { down: a.down.max(b.down), up: a.up.max(b.up) };
        for (n, day) in days.iter().enumerate() {
            let mut of_day: BTreeMap<String, Amount> = BTreeMap::new();
            let mut row = |id: &str| -> String {
                let family = family_of(id);
                let row = rows.entry(family.clone()).or_insert_with(|| Row { family: family.clone(), cells: vec![Hours::default(); days.len()], ..Row::default() });
                // Windows writes names in small letters, the trail as they are
                if row.file.is_empty() || !id.eq_ignore_ascii_case(&row.file) {
                    row.file = id.to_owned();
                }
                family
            };
            for used in day.used.networks.values() {
                picture.total += used.total();
                for (id, amount) in &used.programs {
                    picture.named += *amount;
                    *of_day.entry(row(id)).or_default() += *amount;
                }
            }
            let mut hours: Vec<(String, Hours)> = Vec::new();
            for (id, told) in day.told.iter().flat_map(|told| &told.programs) {
                hours.push((row(id), *told));
            }
            let mut own: Vec<(String, &trail::Program)> = Vec::new();
            for program in day.trail.iter().flat_map(|trail| trail.programs.values()) {
                own.push((row(&program.file), program));
            }
            for (family, told) in hours {
                if let Some(row) = rows.get_mut(&family) {
                    row.cells[n].iter_mut().zip(told).for_each(|(cell, told)| *cell += told);
                }
            }
            for (family, program) in own {
                let seen = program.total();
                let whole = day.trail.as_ref().map(|trail| trail.watched.map(|seconds| seconds >= WHOLE_HOUR)).unwrap_or_default();
                if let Some(row) = rows.get_mut(&family) {
                    row.file.clone_from(&program.file);
                    row.seen += seen;
                    row.more += program.more.bytes;
                    for (hour, cell) in row.cells[n].iter_mut().enumerate() {
                        let exact = whole[hour] && program.hours[hour].sum() > 0;
                        *cell = if exact { program.hours[hour] } else { most(*cell, program.hours[hour]) };
                    }
                }
                let sum = of_day.entry(family.clone()).or_default();
                *sum = most(*sum, seen);
                let mine = places.entry(family.clone()).or_default();
                for (key, place) in &program.places {
                    mine.entry(key.clone()).or_default().add(place);
                }
                if !program.places.is_empty() {
                    picture.since = picture.since.or(Some(question.first + n as i64));
                }
                let mine = folders.entry(family).or_default();
                for (file, read) in &program.reads {
                    let (name, secret) = folder_of(file, home);
                    let (_, files) = mine.entry(name).or_insert_with(|| (secret, BTreeMap::new()));
                    let sum = files.entry(file.clone()).or_default();
                    *sum = Read { bytes: sum.bytes + read.bytes, last: sum.last.max(read.last) };
                }
            }
            for (family, amount) in of_day {
                if let Some(row) = rows.get_mut(&family) {
                    row.amount += amount;
                }
            }
        }
        picture.rows = rows.into_values().filter(|row| row.amount.sum() > 0 || places.contains_key(&row.family) || folders.contains_key(&row.family)).collect();
        for row in &mut picture.rows {
            row.places = places.remove(&row.family).unwrap_or_default().into_values().collect();
            row.places.sort_by(|a, b| b.amount.up.cmp(&a.amount.up).then(b.amount.down.cmp(&a.amount.down)).then(b.open_s.total_cmp(&a.open_s)));
            let mine = folders.remove(&row.family).unwrap_or_default().into_iter().map(|(name, (secret, files))| {
                let (bytes, last) = files.values().fold((0, 0.0), |(bytes, last): (u64, f64), read| (bytes + read.bytes, last.max(read.last)));
                let mut files: Vec<(String, Read)> = files.into_iter().collect();
                files.sort_by(|a, b| b.1.last.total_cmp(&a.1.last).then_with(|| a.0.cmp(&b.0)));
                Folder { name, secret, bytes, last, files }
            });
            row.folders = mine.collect();
            row.folders.sort_by(|a, b| b.secret.cmp(&a.secret).then(b.bytes.cmp(&a.bytes)));
            row.away = row.cells.iter().zip(&picture.there).flat_map(|(hours, there)| hours.iter().zip(there)).filter(|(_, there)| **there == Some(false)).map(|(hour, _)| hour.up).sum();
        }
        picture.rows.sort_by(|a, b| b.amount.up.cmp(&a.amount.up).then(b.amount.down.cmp(&a.amount.down)).then_with(|| a.family.cmp(&b.family)));
        picture.question = question;
        picture
    }
}

/// Whether Windows reports every transfer with its address to Pulse, and every file that is read.
pub fn reports() -> (bool, bool) {
    #[cfg(feature = "samples")]
    if samples::wanted() {
        return (true, true);
    }
    let hub = trail::hub();
    (hub.exact, hub.files)
}

/// What the page keeps between two frames.
#[derive(Default)]
pub struct View {
    pub span: Span,
    /// The program that is looked at, by its family.
    pub chosen: Option<String>,
    pub picture: Picture,
    slot: Arc<Mutex<Option<Picture>>>,
    known: Known,
    /// What was asked last, with the versions of what it was made from.
    asked: Option<(Question, (u64, u64), Instant)>,
    pub busy: bool,
    named: Option<u64>,
}

impl View {
    /// Nobody looks at it: everything that was read is given back, except for what was chosen.
    pub fn rest(&mut self) {
        *self = View { span: self.span, chosen: self.chosen.take(), ..View::default() };
    }

    /// The chosen program, or the one that has sent most.
    pub fn row(&self) -> Option<&Row> {
        let chosen = self.chosen.as_ref().and_then(|family| self.picture.rows.iter().find(|row| row.family == *family));
        chosen.or(self.picture.rows.first())
    }

    /// Brings everything up to date; between two readings it costs nothing.
    pub fn follow(&mut self, ctx: &egui::Context, now: f64, offset: i64) {
        /// The numbers of today go on all the time.
        const EVERY: Duration = Duration::from_secs(4);
        if let Some(new) = self.slot.lock().ok().and_then(|mut slot| slot.take()) {
            self.picture = new;
            self.busy = false;
            self.named = None;
        }
        let named = dataview::named();
        if self.named != Some(named) {
            self.named = Some(named);
            for row in &mut self.picture.rows {
                (row.name, row.note) = dataview::name(&row.file);
            }
            dataview::look_up(self.picture.rows.iter().map(|row| row.file.clone()));
        }
        #[cfg(feature = "samples")]
        if samples::wanted() {
            let today = when::day_number(now, offset);
            let question = Question { first: today - self.span.days() + 1, today, offset };
            if self.picture.question != question {
                self.picture = samples::picture(question);
                self.named = None;
            }
            return;
        }
        datause::watched();
        trail::watched(self.span.days(), offset);
        let today = when::day_number(now, offset);
        let question = Question { first: today - self.span.days() + 1, today, offset };
        let versions = (trail::hub().version, datause::hub().version);
        let due = match &self.asked {
            Some((asked, known, at)) => *asked != question || *known != versions && at.elapsed() >= EVERY,
            None => true,
        };
        if due && !self.busy {
            self.asked = Some((question.clone(), versions, Instant::now()));
            let (slot, known, ctx) = (Arc::clone(&self.slot), Arc::clone(&self.known), ctx.clone());
            let read = move || {
                let home = std::env::var("USERPROFILE").unwrap_or_default();
                let days = days_of(&question, &known);
                let picture = Picture::of(question, &days, &home);
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some(picture);
                }
                ctx.request_repaint();
            };
            self.busy = std::thread::Builder::new().name("where data went".to_owned()).spawn(read).is_ok();
        }
    }
}

/// Everything that is known of the programs of a span, as a table for others to check: a line for every
/// place, every hour with traffic and every file.
pub fn table(picture: &Picture, only: Option<&str>, offset: i64) -> String {
    use crate::report::csv;
    let mut out = "what,program,file,place,address,port,protocol,company,sent_bytes,received_or_read_bytes,first,last,nobody_at_the_pc\n".to_owned();
    let moment = |t: f64| if t > 0.0 { when::date_time(t, offset) } else { String::new() };
    for row in picture.rows.iter().filter(|row| only.is_none_or(|only| only == row.family)) {
        let head = format!("{},{}", csv(&row.name), csv(&row.file));
        out += &format!("total,{head},,,,,,{},{},,,\n", row.amount.up, row.amount.down);
        for place in &row.places {
            let ip = place.ip.map(|ip| ip.to_string()).unwrap_or_default();
            let owner = place.ip.and_then(|ip| crate::owners::of(&ip)).unwrap_or_default();
            let wire = if place.tcp { "TCP" } else { "UDP" };
            let Place { host, port, amount, first, last, .. } = place;
            out += &format!("place,{head},{},{ip},{port},{wire},{},{},{},{},{},\n", csv(host), csv(owner), amount.up, amount.down, moment(*first), moment(*last));
        }
        for (n, hours) in row.cells.iter().enumerate() {
            for (hour, amount) in hours.iter().enumerate().filter(|(_, amount)| amount.sum() > 0) {
                let from = (picture.question.first + n as i64) as f64 * DAY_S + hour as f64 * 3600.0;
                let nobody = match picture.there.get(n).and_then(|there| there[hour]) {
                    Some(true) => "no",
                    Some(false) => "yes",
                    None => "not known",
                };
                out += &format!("hour,{head},,,,,,{},{},{},{},{nobody}\n", amount.up, amount.down, when::date_time(from, 0), when::date_time(from + 3600.0, 0));
            }
        }
        for (file, read) in row.folders.iter().flat_map(|folder| &folder.files) {
            out += &format!("file read,{head},{},,,,,,{},,{},\n", csv(file), read.bytes, moment(read.last));
        }
    }
    out
}

/// Made-up weeks for pictures: what a usual PC sends, and a program out of the TEMP folder that sends at night.
#[cfg(feature = "samples")]
pub mod samples {
    use super::*;

    pub fn wanted() -> bool {
        std::env::var_os("PULSE_SAMPLE_TRAIL").is_some()
    }

    /// Always the same number from 0 to 1 for the same day and thing.
    fn chance(day: i64, thing: u64) -> f64 {
        let mut x = (day as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ thing.wrapping_mul(0xD1B5_4A32_D192_ED03);
        x ^= x >> 31;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 29;
        (x % 100_000) as f64 / 100_000.0
    }

    struct Made {
        id: &'static str,
        /// Gigabytes of a usual day, and how often it runs at all.
        up: f64,
        down: f64,
        often: f64,
        hours: std::ops::Range<usize>,
        /// Name, address, port and share; no address for what a browser talks to.
        places: &'static [(&'static str, &'static str, u16, f64)],
        /// Files with their number at `#`, how many of them, and the bytes of each.
        reads: &'static [(&'static str, usize, u64)],
    }

    const MADE: [Made; 16] = [
        Made {
            id: r"C:\Program Files\Microsoft OneDrive\OneDrive.exe",
            up: 2.6,
            down: 0.2,
            often: 1.0,
            hours: 9..23,
            places: &[("storage.live.com", "13.107.42.12", 443, 0.93), ("api.onedrive.com", "13.107.43.12", 443, 0.06), ("login.live.com", "20.190.160.20", 443, 0.01)],
            reads: &[(r"C:\Users\demo\Pictures\Camera\IMG_#.jpg", 160, 4_300_000), (r"C:\Users\demo\Documents\Letters\letter #.docx", 22, 48_000), (r"C:\Users\demo\Desktop\notes #.txt", 4, 2_000)],
        },
        Made {
            id: r"C:\Program Files\Python312\python.exe",
            up: 4.6,
            down: 1.9,
            often: 0.42,
            hours: 0..7,
            places: &[("huggingface.co", "18.155.129.4", 443, 0.97), ("pypi.org", "151.101.0.223", 443, 0.01), ("api.wandb.ai", "35.186.228.49", 443, 0.02)],
            reads: &[(r"D:\Training\checkpoints\step-#.safetensors", 9, 510_000_000), (r"D:\Training\data\part-#.parquet", 64, 27_000_000)],
        },
        Made {
            id: r"C:\Users\demo\AppData\Local\Discord\app-1.0.9180\Discord.exe",
            up: 0.34,
            down: 0.41,
            often: 0.8,
            hours: 17..24,
            places: &[("gateway.discord.gg", "162.159.135.234", 443, 0.2), ("media.discordapp.net", "162.159.130.232", 443, 0.72), ("", "66.22.231.40", 50_004, 0.08)],
            reads: &[(r"C:\Users\demo\Videos\clip #.mp4", 3, 9_100_000)],
        },
        Made {
            id: r"C:\Users\demo\AppData\Local\Temp\7zS4A2\helper.exe",
            up: 0.62,
            down: 0.002,
            often: 0.9,
            hours: 2..5,
            places: &[("", "192.0.2.77", 8443, 0.97), ("", "198.51.100.23", 443, 0.03)],
            reads: &[
                (r"C:\Users\demo\AppData\Local\Google\Chrome\User Data\Default\Login Data", 1, 40_960),
                (r"C:\Users\demo\AppData\Local\Google\Chrome\User Data\Default\Network\Cookies", 1, 1_310_720),
                (r"C:\Users\demo\Documents\Letters\letter #.docx", 22, 48_000),
                (r"C:\Users\demo\Documents\Bank\statement #.pdf", 31, 212_000),
                (r"C:\Users\demo\Pictures\Camera\IMG_#.jpg", 118, 4_300_000),
            ],
        },
        Made {
            id: r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            up: 0.13,
            down: 2.3,
            often: 1.0,
            hours: 8..24,
            places: &[("Google", "", 443, 0.55), ("Cloudflare", "", 443, 0.18), ("Meta", "", 443, 0.14), ("Fastly", "", 443, 0.07), ("other websites", "", 443, 0.06)],
            reads: &[(r"C:\Users\demo\Downloads\application #.pdf", 2, 900_000)],
        },
        Made {
            id: r"C:\Program Files (x86)\Steam\steam.exe",
            up: 0.05,
            down: 11.0,
            often: 0.3,
            hours: 15..24,
            places: &[("cache1-fra1.steamcontent.com", "155.133.226.68", 443, 0.95), ("api.steampowered.com", "23.40.36.130", 443, 0.05)],
            reads: &[],
        },
        Made {
            id: r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            up: 0.09,
            down: 0.9,
            often: 0.9,
            hours: 8..24,
            places: &[("Microsoft", "", 443, 0.6), ("Akamai", "", 443, 0.25), ("Google", "", 443, 0.15)],
            reads: &[],
        },
        Made {
            id: r"C:\Program Files\obs-studio\bin\64bit\obs64.exe",
            up: 3.1,
            down: 0.02,
            often: 0.3,
            hours: 19..23,
            places: &[("fra02.contribute.live-video.net", "52.223.203.12", 443, 1.0)],
            reads: &[(r"D:\Stream\intro #.mp4", 2, 31_000_000)],
        },
        Made {
            id: "5319275A.WhatsAppDesktop_cv1g1gvanyjgm",
            up: 0.07,
            down: 0.2,
            often: 1.0,
            hours: 9..24,
            places: &[("media-fra5-2.cdn.whatsapp.net", "157.240.0.60", 443, 0.8), ("web.whatsapp.com", "157.240.0.61", 443, 0.2)],
            reads: &[(r"C:\Users\demo\Pictures\Camera\IMG_#.jpg", 7, 4_300_000)],
        },
        Made {
            id: r"C:\Users\demo\AppData\Local\Programs\Microsoft VS Code\Code.exe",
            up: 0.03,
            down: 0.16,
            often: 0.7,
            hours: 9..20,
            places: &[("marketplace.visualstudio.com", "13.107.42.18", 443, 0.6), ("api.github.com", "140.82.121.6", 443, 0.4)],
            reads: &[(r"D:\Work\shop\src\part #.ts", 40, 6_000)],
        },
        Made {
            id: r"C:\Program Files\Git\mingw64\bin\git-remote-https.exe",
            up: 0.05,
            down: 0.09,
            often: 0.6,
            hours: 10..19,
            places: &[("github.com", "140.82.121.4", 443, 1.0)],
            reads: &[(r"D:\Work\shop\.git\objects\pack\pack-#.idx", 3, 900_000)],
        },
        Made {
            id: "System",
            up: 0.02,
            down: 0.03,
            often: 0.9,
            hours: 9..23,
            places: &[("living-room-tv", "192.168.1.20", 445, 0.9), ("everybody in your network", "224.0.0.251", 5353, 0.1)],
            reads: &[],
        },
        Made {
            id: r"C:\Program Files\Zoom\bin\Zoom.exe",
            up: 0.6,
            down: 0.8,
            often: 0.3,
            hours: 10..16,
            places: &[("zoomfra121.fra.zoom.us", "144.195.9.121", 8801, 1.0)],
            reads: &[],
        },
        Made {
            id: r"C:\Program Files\NVIDIA Corporation\NVIDIA App\CEF\NVIDIA App.exe",
            up: 0.004,
            down: 0.05,
            often: 0.5,
            hours: 9..22,
            places: &[("gfe.nvidia.com", "152.199.4.33", 443, 1.0)],
            reads: &[],
        },
        Made {
            id: "SpotifyAB.SpotifyMusic_zpdnekdrzrea0",
            up: 0.004,
            down: 0.12,
            often: 0.8,
            hours: 9..23,
            places: &[("audio-fa.scdn.co", "151.101.2.248", 443, 0.8), ("gew4-spclient.spotify.com", "35.186.224.24", 443, 0.2)],
            reads: &[],
        },
        Made {
            id: r"C:\Windows\System32\svchost.exe",
            up: 0.018,
            down: 0.4,
            often: 1.0,
            hours: 0..24,
            places: &[("download.windowsupdate.com", "23.40.36.146", 80, 0.3), ("settings-win.data.microsoft.com", "51.104.136.2", 443, 0.7)],
            reads: &[],
        },
    ];

    fn made_up(number: i64, until: usize, offset: i64) -> Parts {
        let hours_past = until.clamp(1, 24);
        let there = std::array::from_fn(|hour| (hour < hours_past).then(|| hour >= 8 && chance(number * 24 + hour as i64, 1) > 0.12));
        let mut used = datause::Used::default();
        let mut trail = trail::Day { number, ..trail::Day::default() };
        for hour in 0..hours_past {
            trail.watched[hour] = 3600.0;
            trail.touched[hour] = if there[hour] == Some(true) { 1500.0 } else { 0.0 };
        }
        let midnight = number as f64 * DAY_S - offset as f64;
        for (n, made) in MADE.iter().enumerate() {
            let n = n as u64;
            let hours: Vec<usize> = made.hours.clone().filter(|hour| *hour < hours_past).collect();
            if hours.is_empty() || chance(number, n + 10) > made.often {
                continue;
            }
            let busy = 0.5 + chance(number, n + 40);
            let weights: Vec<f64> = hours.iter().map(|hour| 0.05 + chance(number * 31 + *hour as i64, n + 900).powi(2)).collect();
            let whole: f64 = weights.iter().sum();
            let mut program = trail::Program { file: made.id.to_owned(), ..Default::default() };
            for (hour, weight) in hours.iter().zip(&weights) {
                let part = 1e9 * busy * weight / whole;
                program.hours[*hour] = Amount { down: (made.down * part) as u64, up: (made.up * part) as u64 };
                used.hours[*hour] += program.hours[*hour];
            }
            let sum = program.total();
            let (first, last) = (midnight + hours[0] as f64 * 3600.0 + 900.0, midnight + hours[hours.len() - 1] as f64 * 3600.0 + 3000.0 * chance(number, n + 77));
            for (host, ip, port, share) in made.places {
                let amount = Amount { down: (sum.down as f64 * share) as u64, up: (sum.up as f64 * share) as u64 };
                let place = Place { host: (*host).to_owned(), asked: !host.is_empty(), ip: ip.parse().ok(), port: *port, tcp: true, amount, first, last, open_s: 0.0 };
                program.places.insert(place.key(), place);
            }
            for (files, count, bytes) in made.reads {
                for k in 0..*count {
                    // every day some of them
                    if chance(number, 5_000 + n * 1_000 + k as u64) < 0.6 {
                        let read = Read { bytes: *bytes, last: first + (last - first).max(0.0) * k as f64 / *count as f64 };
                        program.reads.insert(files.replace('#', &format!("{:03}", k + 1)), read);
                    }
                }
            }
            used.programs.push((made.id.to_owned(), sum));
            trail.programs.insert(datause::family(made.id), program);
        }
        // a little that belongs to nobody
        used.hours[0] += Amount { down: 900_000, up: 700_000 };
        let mut day = datause::Day::new(number);
        day.networks.insert("Home".to_owned(), used);
        Parts { used: day, trail: Some(trail), told: Some(Told::default()), there }
    }

    pub fn picture(question: Question) -> Picture {
        let hour = when::civil(when::now(), question.offset).hour as usize;
        let days: Vec<Arc<Parts>> = (question.first..=question.today).map(|number| Arc::new(made_up(number, if number == question.today { hour } else { 24 }, question.offset))).collect();
        Picture::of(question, &days, r"C:\Users\demo")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = r"C:\Users\Ada\AppData\Local\App\app-1.0\App.exe";

    fn amount(down: u64, up: u64) -> Amount {
        Amount { down, up }
    }

    fn used(number: i64, programs: &[(&str, Amount)]) -> datause::Day {
        let mut day = datause::Day::new(number);
        let mut used = datause::Used { programs: programs.iter().map(|(id, amount)| ((*id).to_owned(), *amount)).collect(), ..Default::default() };
        used.hours[9] = programs.iter().map(|(_, amount)| *amount).sum();
        day.networks.insert("Home".to_owned(), used);
        day
    }

    #[test]
    fn windows_and_the_trail_come_together() {
        let small = APP.to_lowercase();
        let mut hours = Hours::default();
        (hours[3], hours[9]) = (amount(1, 400), amount(5, 600));
        let mut night = [Some(true); 24];
        night[3] = Some(false);
        let old = Parts { used: used(10, &[(&small, amount(6, 1000)), ("", amount(0, 5))]), told: Some(Told { programs: vec![(small.clone(), hours)], ..Told::default() }), there: night, ..Parts::default() };

        let mut trail = trail::Day { number: 11, ..trail::Day::default() };
        trail.watched[9] = 3600.0;
        let mut program = trail::Program { file: APP.replace("1.0", "1.1"), ..Default::default() };
        program.hours[9] = amount(2, 700);
        let place = Place { host: "api.example.com".to_owned(), asked: true, ip: "1.2.3.4".parse().ok(), port: 443, tcp: true, amount: amount(2, 700), first: 1.0, last: 2.0, open_s: 0.0 };
        program.places.insert(place.key(), place);
        program.reads.insert(r"E:\Photos\2026\a.jpg".to_owned(), Read { bytes: 10, last: 5.0 });
        trail.programs.insert(datause::family(APP), program);
        // Windows is late with the last minutes
        let new = Parts { used: used(11, &[(&small, amount(1, 300))]), trail: Some(trail), told: None, there: [None; 24] };

        let question = Question { first: 10, today: 11, offset: 0 };
        let picture = Picture::of(question, &[Arc::new(old), Arc::new(new)], r"C:\Users\Ada");
        assert_eq!(picture.rows.len(), 2);
        let row = &picture.rows[0];
        assert_eq!((row.file.as_str(), row.amount, row.seen, row.away), (APP.replace("1.0", "1.1").as_str(), amount(8, 1700), amount(2, 700), 400));
        assert_eq!((row.cells[0][3].up, row.cells[1][9].up, row.places.len(), picture.since), (400, 700, 1, Some(11)));
        assert_eq!((row.folders[0].name.as_str(), row.folders[0].files.len()), (r"E:\Photos\2026", 1));
        assert_eq!((picture.total.up, picture.named.up, picture.away(), picture.unwatched()), (1305, 1305, 400, 700));

        let table = table(&picture, Some(&row.family), 0);
        assert!(table.contains("place,") && table.contains(",api.example.com,1.2.3.4,443,TCP,") && table.contains(",yes\n") && table.contains("file read,"), "{table}");
        let columns = table.lines().next().unwrap().split(',').count();
        assert!(table.lines().all(|line| line.split(',').count() == columns), "{table}");
    }

    #[test]
    fn files_stand_under_their_folder() {
        let of = |file: &str| folder_of(file, r"C:\Users\Ada\");
        assert_eq!(of(r"C:\Users\Ada\Documents\Taxes\2026.pdf"), ("Documents".to_owned(), false));
        assert_eq!(of(r"c:\users\ada\notes.txt"), ("Your user folder".to_owned(), false));
        assert_eq!(of(r"C:\Users\Adam\Desktop\a.txt"), (r"C:\Users\Adam".to_owned(), false));
        assert_eq!(of(r"E:\Work\Film\cut\a.mov"), (r"E:\Work\Film".to_owned(), false));
        assert_eq!(of(r"E:\a.mov"), (r"E:\".to_owned(), false));
        assert_eq!(of(r"C:\Users\Ada\AppData\Local\Google\Chrome\User Data\Default\Login Data"), ("Profile of Chrome".to_owned(), true));
    }

    #[test]
    fn an_app_of_the_store_is_one_program() {
        let file = r"C:\Program Files\WindowsApps\Maker.Player_1.24.3.0_x64__abc123\Player.exe";
        assert_eq!(family_of(file), "maker.player_abc123");
        assert_eq!(family_of("Maker.Player_abc123"), "maker.player_abc123");
        assert_eq!(family_of(APP), datause::family(APP));
    }

    #[test]
    fn whoever_was_there_before_the_trail() {
        let mut ran = HashMap::new();
        ran.insert(5_i64, [true; 24]);
        // no screen time was kept on that day, but on the days around it
        assert_eq!(there(5, None, Some((3, 9)), &ran)[4], Some(false));
        assert_eq!(there(5, None, Some((6, 9)), &ran)[4], None);
        assert_eq!(there(5, None, None, &ran)[4], None);
        assert_eq!(there(6, None, Some((3, 9)), &ran)[4], None);
        let mut trail = trail::Day { number: 5, ..trail::Day::default() };
        (trail.watched[4], trail.touched[4]) = (3600.0, 30.0);
        assert_eq!(there(5, Some(&trail), Some((3, 9)), &ran)[4], Some(true));
    }
}
