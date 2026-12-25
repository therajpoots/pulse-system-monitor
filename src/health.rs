//! Slow wear: battery, drives, heat under load and free space, followed over weeks and months.
//! Once a day one line goes to `Pulse-data\health.txt`. The trends are worked out from it, from the
//! long history and from Windows' own battery report, only when the page is opened or the weekly
//! report is due.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::alerts::{self, Level};
use crate::engine::{self, Services};
use crate::longterm::Table;
use crate::reliability::{self, Report};
use crate::settings::UserSettings;
use crate::snapshot::{Snapshot, StaticInfo};
use crate::sources::eventlog::attribute;
use crate::training::Record;
use crate::when;
use crate::widgets::{fmt_bytes, fmt_duration, fmt_energy, fmt_money};

const DAY_S: f64 = 86_400.0;
const GIB: f64 = 1_073_741_824.0;

// ---- one line a day ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    pub t: f64,
    /// Full charge and design capacity in mWh, charge cycles.
    pub battery: Option<(f64, f64, f64)>,
    pub drives: Vec<DriveDay>,
    /// Letter, free bytes, size in bytes.
    pub volumes: Vec<(String, f64, f64)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DriveDay {
    pub model: String,
    /// Share of the rated life that is used up, spare blocks left, both in percent.
    pub wear: f64,
    pub spare: f64,
    pub written: f64,
    pub hours: f64,
    /// Times the power went away while it was working, blocks it could not read back.
    pub cut_off: f64,
    pub damaged: f64,
}

fn file() -> PathBuf {
    crate::settings::data_dir().join("health.txt")
}

fn note(snap: &Snapshot, info: &StaticInfo) -> Day {
    let battery = info.battery.full_charged_mwh.filter(|full| *full > 0).zip(info.battery.designed_mwh);
    let drives = snap.disks.iter().filter_map(|d| {
        let health = d.health.as_ref()?;
        let n = health.nvme.as_ref()?;
        Some(DriveDay {
            model: health.model.trim().to_owned(),
            wear: n.percentage_used as f64,
            spare: n.available_spare as f64,
            written: n.data_written_bytes as f64,
            hours: n.power_on_hours as f64,
            cut_off: n.unsafe_shutdowns as f64,
            damaged: n.media_errors as f64,
        })
    });
    let volumes = snap.volumes.iter().filter_map(|v| {
        let (free, pct) = (v.free_mb? * 1_048_576.0, v.free_pct? as f64);
        (v.name.len() == 2 && pct > 0.0).then(|| (v.name.clone(), free, free / pct * 100.0))
    });
    Day {
        t: snap.t_unix,
        battery: battery.map(|(full, design)| (full as f64, design as f64, info.battery.cycle_count.unwrap_or(0) as f64)),
        drives: drives.collect(),
        volumes: volumes.collect(),
    }
}

fn write_line(d: &Day) -> String {
    let mut line = format!("{:.0}", d.t);
    if let Some((full, design, cycles)) = d.battery {
        let _ = write!(line, "\tbattery {full:.0} {design:.0} {cycles:.0}");
    }
    for v in &d.drives {
        let name = v.model.replace(['\t', '\n'], " ");
        let _ = write!(line, "\tdrive {:.0} {:.0} {:.0} {:.0} {:.0} {:.0} {name}", v.wear, v.spare, v.written, v.hours, v.cut_off, v.damaged);
    }
    for (name, free, size) in &d.volumes {
        let _ = write!(line, "\tvolume {free:.0} {size:.0} {name}");
    }
    line + "\n"
}

fn read_line(line: &str) -> Option<Day> {
    let mut parts = line.split('\t');
    let mut day = Day { t: parts.next()?.trim().parse().ok()?, ..Default::default() };
    for part in parts {
        let (kind, rest) = part.split_once(' ')?;
        let count = match kind {
            "battery" => 3,
            "drive" => 6,
            "volume" => 2,
            _ => continue,
        };
        let mut words = rest.splitn(count + 1, ' ');
        let n: Vec<f64> = words.by_ref().take(count).filter_map(|w| w.trim().parse().ok()).collect();
        let name = words.next().unwrap_or_default().trim().to_owned();
        match (kind, n.as_slice()) {
            ("battery", [full, design, cycles]) => day.battery = Some((*full, *design, *cycles)),
            ("drive", [wear, spare, written, hours, cut_off, damaged]) => {
                day.drives.push(DriveDay { model: name, wear: *wear, spare: *spare, written: *written, hours: *hours, cut_off: *cut_off, damaged: *damaged });
            }
            ("volume", [free, size]) => day.volumes.push((name, *free, *size)),
            _ => {}
        }
    }
    Some(day)
}

fn read_days() -> Vec<Day> {
    let mut days: Vec<Day> = std::fs::read_to_string(file()).unwrap_or_default().lines().filter_map(read_line).collect();
    days.sort_by(|a, b| a.t.total_cmp(&b.t));
    days
}

/// The last line without reading the whole file.
fn last_day() -> Option<Day> {
    let mut f = std::fs::File::open(file()).ok()?;
    let size = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(size.saturating_sub(4096))).ok()?;
    let mut end = Vec::new();
    f.read_to_end(&mut end).ok()?;
    String::from_utf8_lossy(&end).lines().rev().find_map(read_line)
}

/// Lives on the sampler thread; after the note of the day it costs one comparison per sample.
#[derive(Default)]
pub struct Keeper {
    begun: f64,
    noted: Option<i64>,
}

impl Keeper {
    pub fn tick(&mut self, snap: &Snapshot, info: &StaticInfo, services: &'static Services, set: &UserSettings) {
        let now = snap.t_unix;
        let today = when::day_number(now, services.utc_offset);
        if self.noted == Some(today) {
            return;
        }
        if self.begun == 0.0 {
            self.begun = now;
        }
        // the slow readings of the drives need a moment after the start
        if now - self.begun < 90.0 {
            return;
        }
        if self.noted.is_none() && last_day().is_some_and(|d| when::day_number(d.t, services.utc_offset) == today) {
            self.noted = Some(today);
            return;
        }
        self.noted = Some(today);
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file()) {
            let _ = f.write_all(write_line(&note(snap, info)).as_bytes());
        }
        if set.weekly_report && report_due(now) {
            write_report_soon(services, snap.clone(), info.clone(), None);
        }
    }
}

// ---- trends -------------------------------------------------------------------------------------

/// Change per day of a straight line through the points, when they span at least `days`.
fn per_day(points: &[(f64, f64)], days: f64) -> Option<f64> {
    let (first, last) = (points.first()?.0, points.last()?.0);
    if points.len() < 3 || last - first < days * DAY_S {
        return None;
    }
    let n = points.len() as f64;
    let mean_t = points.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_v = points.iter().map(|p| p.1).sum::<f64>() / n;
    let spread: f64 = points.iter().map(|p| (p.0 - mean_t).powi(2)).sum();
    let common: f64 = points.iter().map(|p| (p.0 - mean_t) * (p.1 - mean_v)).sum();
    (spread > 0.0).then(|| common / spread * DAY_S)
}

pub struct Battery {
    pub full: f64,
    pub design: f64,
    pub cycles: f64,
    /// Capacity in percent of the design capacity over time.
    pub points: Vec<(f64, f64)>,
    /// Percentage points lost per month.
    pub per_month: Option<f64>,
}

impl Battery {
    pub fn pct(&self) -> f64 {
        self.full / self.design.max(1.0) * 100.0
    }
    pub fn verdict(&self) -> (Level, &'static str) {
        match self.pct() {
            p if p >= 80.0 => (Level::Good, "in good shape"),
            p if p >= 60.0 => (Level::Info, "worn, still useful"),
            p if p >= 40.0 => (Level::Warn, "worn out, think of a new one"),
            _ => (Level::Bad, "due for replacement"),
        }
    }
}

pub struct Drive {
    pub now: DriveDay,
    pub warning: bool,
    /// Written per day in bytes, from the notes or since the drive was new.
    pub per_day: Option<f64>,
    /// Years until the rated life is used up, at the pace so far.
    pub years_left: Option<f64>,
}

impl Drive {
    pub fn verdict(&self) -> (Level, &'static str) {
        let d = &self.now;
        if self.warning || d.wear >= 100.0 || d.spare < 10.0 {
            (Level::Bad, "back up and replace it")
        } else if d.damaged > 0.0 || d.wear >= 80.0 {
            (Level::Warn, if d.damaged > 0.0 { "blocks could not be read" } else { "close to the end of its rated life" })
        } else {
            (Level::Good, "healthy")
        }
    }
}

pub struct Volume {
    pub name: String,
    pub free: f64,
    pub size: f64,
    /// Bytes per day that disappear (above zero: it is filling up).
    pub loses: Option<f64>,
    pub points: Vec<(f64, f64)>,
}

impl Volume {
    pub fn days_left(&self) -> Option<f64> {
        self.loses.filter(|l| *l > 50.0 * 1_048_576.0).map(|l| self.free / l)
    }
    pub fn verdict(&self) -> Level {
        match (self.free / self.size.max(1.0), self.days_left()) {
            (share, _) if share < 0.05 || self.free < 5.0 * GIB => Level::Bad,
            (_, Some(days)) if days < 14.0 => Level::Warn,
            (share, _) if share < 0.10 => Level::Warn,
            _ => Level::Good,
        }
    }
}

/// Temperature under load, week by week.
pub struct Heat {
    pub name: String,
    pub weeks: Vec<(f64, f64)>,
}

impl Heat {
    /// Degrees the newest week is above the first one.
    pub fn change(&self) -> Option<f64> {
        (self.weeks.len() >= 2).then(|| self.weeks[self.weeks.len() - 1].1 - self.weeks[0].1)
    }
}

pub struct Trends {
    pub read_at: f64,
    pub battery: Option<Battery>,
    pub drives: Vec<Drive>,
    pub volumes: Vec<Volume>,
    pub heat: Vec<Heat>,
    /// When the first daily note was written, and how many there are.
    pub first_note: Option<f64>,
    pub notes: usize,
}

/// The daily notes with the state of this moment at the end, and how many notes there are.
fn days_so_far(snap: &Snapshot, info: &StaticInfo, utc_offset: i64) -> (Vec<Day>, usize) {
    let mut days = read_days();
    let notes = days.len();
    let today = note(snap, info);
    if days.last().is_some_and(|d| when::day_number(d.t, utc_offset) == when::day_number(today.t, utc_offset)) {
        days.pop();
    }
    days.push(today);
    (days, notes)
}

/// The free room of every drive and how fast it goes.
fn volumes_of(days: &[Day]) -> Vec<Volume> {
    let Some(today) = days.last() else { return Vec::new() };
    let volume = |(name, free, size): &(String, f64, f64)| {
        let points: Vec<(f64, f64)> = days.iter().filter_map(|d| d.volumes.iter().find(|v| v.0 == *name).map(|v| (d.t, v.1))).collect();
        // what happened months ago says little about the next weeks
        let lately = points.iter().position(|p| p.0 > today.t - 30.0 * DAY_S).unwrap_or(0);
        Volume { name: name.clone(), free: *free, size: *size, loses: per_day(&points[lately..], 2.5).map(|slope| -slope), points }
    };
    today.volumes.iter().map(volume).collect()
}

/// How full the drives are and when they will be, and from how many daily notes that comes.
pub struct Space {
    pub volumes: Vec<Volume>,
    pub notes: usize,
}

pub fn space(snap: &Snapshot, info: &StaticInfo, utc_offset: i64) -> Space {
    let (days, notes) = days_so_far(snap, info, utc_offset);
    Space { volumes: volumes_of(&days), notes }
}

/// Works everything out; Windows' battery report alone takes most of a second.
pub fn work_out(snap: &Snapshot, info: &StaticInfo, utc_offset: i64) -> Trends {
    let (days, notes) = days_so_far(snap, info, utc_offset);
    let first_note = (notes > 0).then(|| days[0].t);
    let today = days[days.len() - 1].clone();

    let battery = today.battery.map(|(full, design, cycles)| {
        let mut points = if info.battery.relative_units { Vec::new() } else { battery_report() };
        let known = points.last().map(|p| p.0).unwrap_or(0.0);
        points.extend(days.iter().filter(|d| d.t > known).filter_map(|d| d.battery.map(|(full, design, _)| (d.t, full / design.max(1.0) * 100.0))));
        Battery { full, design, cycles, per_month: per_day(&points, 45.0).map(|slope| -slope * 30.4), points }
    });

    let drives = today.drives.iter().map(|now| {
        let points: Vec<(f64, f64)> = days.iter().filter_map(|d| d.drives.iter().find(|v| v.model == now.model).map(|v| (d.t, v.written))).collect();
        let hours: Vec<(f64, f64)> = days.iter().filter_map(|d| d.drives.iter().find(|v| v.model == now.model).map(|v| (d.t, v.hours))).collect();
        let hours_a_day = per_day(&hours, 6.0).filter(|h| *h > 0.1).unwrap_or(8.0).min(24.0);
        let years_left = (now.wear > 0.0).then(|| now.hours / now.wear * (100.0 - now.wear) / hours_a_day / 365.0);
        let warning = snap.disks.iter().filter_map(|d| d.health.as_ref()).any(|h| h.model.trim() == now.model && h.nvme.as_ref().is_some_and(|n| n.critical_warning != 0));
        Drive { now: now.clone(), warning, per_day: per_day(&points, 2.0).filter(|b| *b > 0.0), years_left }
    });

    let table = Table::read(snap.t_unix - 180.0 * DAY_S, snap.t_unix);
    let mut heat = Vec::new();
    if let Some(table) = &table {
        let mut parts: Vec<(String, String, String, f32)> = snap
            .gpus
            .iter()
            .take(2)
            .enumerate()
            .map(|(i, g)| (crate::tabs::short_gpu_name(&g.name), format!("gpu{i}.temp"), format!("gpu{i}.load"), 70.0))
            .collect();
        parts.push(("Processor".to_owned(), "cpu.temp".to_owned(), "cpu.util".to_owned(), 40.0));
        for (name, temperature, load, busy) in parts {
            let weeks = by_week(table, &temperature, &load, busy, utc_offset);
            if !weeks.is_empty() {
                heat.push(Heat { name, weeks });
            }
        }
    }
    Trends { read_at: snap.t_unix, battery, drives: drives.collect(), volumes: volumes_of(&days), heat, first_note, notes }
}

/// Average temperature of the ten-minute lines with at least `busy` percent load, for every week
/// with an hour or more of them.
fn by_week(table: &Table, temperature: &str, load: &str, busy: f32, utc_offset: i64) -> Vec<(f64, f64)> {
    let loads: HashMap<i64, f32> = table.values(load).iter().map(|p| (p.t as i64, p.avg)).collect();
    let mut weeks: Vec<(i64, f64, u32)> = Vec::new();
    for p in table.values(temperature) {
        if loads.get(&(p.t as i64)).is_none_or(|load| *load < busy) {
            continue;
        }
        let week = when::day_number(p.t, utc_offset).div_euclid(7);
        match weeks.last_mut().filter(|w| w.0 == week) {
            Some(w) => (w.1, w.2) = (w.1 + p.avg as f64, w.2 + 1),
            None => weeks.push((week, p.avg as f64, 1)),
        }
    }
    let middle = |week: i64| (week * 7 * 86_400 - utc_offset) as f64 + 3.5 * DAY_S;
    weeks.into_iter().filter(|w| w.2 >= 6).map(|(week, sum, n)| (middle(week), sum / n as f64)).collect()
}

/// Linux keeps no such history; the one of Pulse grows by a point a day.
#[cfg(not(windows))]
fn battery_report() -> Vec<(f64, f64)> {
    Vec::new()
}

/// The capacity history Windows keeps, in percent of the design capacity.
#[cfg(windows)]
fn battery_report() -> Vec<(f64, f64)> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let path = std::env::temp_dir().join(format!("pulse-battery-{}.xml", std::process::id()));
    let done = std::process::Command::new("powercfg").args(["/batteryreport", "/xml", "/output"]).arg(&path).creation_flags(NO_WINDOW).output();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    if done.is_ok() { read_battery_report(&text) } else { Vec::new() }
}

fn read_battery_report(xml: &str) -> Vec<(f64, f64)> {
    let mut points = Vec::new();
    for entry in xml.split("<HistoryEntry").skip(1) {
        let entry = entry.split_once("/>").map(|(head, _)| head).unwrap_or(entry);
        if attribute(entry, "BatteryChanged") == "1" {
            points.clear();
        }
        let number = |name: &str| attribute(entry, name).parse::<f64>().unwrap_or(0.0);
        let (full, design) = (number("FullChargeCapacity"), number("DesignCapacity"));
        if let Some(t) = when::parse_utc(attribute(entry, "EndDate")).filter(|_| full > 0.0 && design > 0.0) {
            points.push((t, full / design * 100.0));
        }
    }
    points
}

// ---- for the page -------------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub trends: Option<Arc<Trends>>,
    pub reading: bool,
    pub writing: bool,
    /// The report asked for by hand: where it is, or what went wrong.
    pub written: Option<Result<PathBuf, String>>,
}

pub type Hub = Arc<Mutex<State>>;

/// Works the trends out on a thread of its own, once per hour at most.
pub fn keep_fresh(hub: &Hub, ctx: &egui::Context, snap: &Arc<Snapshot>, info: &Arc<StaticInfo>, utc_offset: i64) {
    let Ok(mut st) = hub.lock() else { return };
    if st.reading || st.trends.as_ref().is_some_and(|t| when::now() - t.read_at < 3600.0) {
        return;
    }
    let (shared, ctx, snap, info) = (Arc::clone(hub), ctx.clone(), Arc::clone(snap), Arc::clone(info));
    st.reading = std::thread::Builder::new()
        .name("health".to_owned())
        .spawn(move || {
            let trends = work_out(&snap, &info, utc_offset);
            if let Ok(mut st) = shared.lock() {
                st.trends = Some(Arc::new(trends));
                st.reading = false;
            }
            ctx.request_repaint();
        })
        .is_ok();
}

// ---- the weekly report ----------------------------------------------------------------------------

fn report_name(t: f64, utc_offset: i64) -> PathBuf {
    crate::report::reports_dir().join(format!("health-{}.html", when::date(t, utc_offset)))
}

/// The newest health report and when it was written.
pub fn newest_report() -> Option<(PathBuf, f64)> {
    let files = std::fs::read_dir(crate::settings::data_dir().join("reports")).ok()?;
    let reports = files.flatten().filter_map(|f| {
        let name = f.file_name().to_string_lossy().into_owned();
        let t = f.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
        (name.starts_with("health-") && name.ends_with(".html")).then(|| (f.path(), t))
    });
    reports.max_by(|a, b| a.1.total_cmp(&b.1))
}

/// A week of notes is there and the last report is a week old.
fn report_due(now: f64) -> bool {
    let week = 6.5 * DAY_S;
    // half of it is what Windows wrote down
    crate::sources::eventlog::AVAILABLE && read_days().first().is_some_and(|d| now - d.t > week) && newest_report().is_none_or(|(_, t)| now - t > week)
}

/// Writes the report on a thread; asked for by hand it answers in `hub`, else with an alert.
pub fn write_report_soon(services: &'static Services, snap: Snapshot, info: StaticInfo, hub: Option<Hub>) {
    if let Some(Ok(mut st)) = hub.as_ref().map(|h| h.lock()) {
        if st.writing {
            return;
        }
        st.writing = true;
    }
    let work = move || {
        let now = snap.t_unix;
        let path = report_name(now, services.utc_offset);
        let page = write_page(services, &snap, &info);
        let done = std::fs::write(&path, &page.html).map(|_| path).map_err(|e| format!("The report could not be written: {e}"));
        match hub {
            Some(hub) => {
                if let Ok(mut st) = hub.lock() {
                    (st.writing, st.written) = (false, Some(done));
                }
            }
            None if done.is_ok() => {
                let entry = alerts::Entry { t: now, rule: "health_report".to_owned(), level: page.level, title: "Weekly health report".to_owned(), text: page.summary, told: true };
                alerts::push(&services.alerts, &engine::settings(), services.persist, entry);
            }
            None => {}
        }
        services.ctx.request_repaint();
    };
    let _ = std::thread::Builder::new().name("health report".to_owned()).spawn(work);
}

struct Page {
    html: String,
    summary: String,
    level: Level,
}

fn write_page(services: &Services, snap: &Snapshot, info: &StaticInfo) -> Page {
    let (now, offset) = (snap.t_unix, services.utc_offset);
    let trends = work_out(snap, info, offset);
    let trouble = reliability::read(now, offset);
    let week = Table::read(now - 7.0 * DAY_S, now);
    let runs: Vec<Record> = services.training.lock().map(|t| t.past.iter().filter(|r| now - r.ended < 7.0 * DAY_S && r.seconds(now) >= 180.0).cloned().collect()).unwrap_or_default();
    page(&trends, &trouble, &runs, week.as_ref(), info, now, offset)
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

struct Curve<'a> {
    name: &'a str,
    color: &'a str,
    unit: &'a str,
    points: Vec<(f64, f64)>,
}

/// A line chart as a drawing inside the page. `range` = None fits the values.
fn chart(curves: &[Curve], from: f64, to: f64, range: Option<(f64, f64)>, utc_offset: i64) -> String {
    let values = || curves.iter().flat_map(|c| c.points.iter()).filter(|p| p.1.is_finite()).map(|p| p.1);
    if values().count() < 2 || to <= from {
        return "<p class=\"dim\">Not enough readings yet.</p>".to_owned();
    }
    let (low, high) = range.unwrap_or_else(|| {
        let (low, high) = values().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
        let room = ((high - low) * 0.15).max(high.abs() * 0.02).max(1.0);
        ((low - room).max(0.0), high + room)
    });
    let (left, right, top, bottom) = (52.0, 990.0, 12.0, 210.0);
    let x = |t: f64| left + (t - from) / (to - from) * (right - left);
    let y = |v: f64| bottom - (v.clamp(low, high) - low) / (high - low).max(1e-9) * (bottom - top);
    let mut out = String::from("<svg viewBox=\"0 0 1000 240\" role=\"img\">");
    for i in 0..=4 {
        let v = low + (high - low) * i as f64 / 4.0;
        let digits = if high - low < 8.0 { 1 } else { 0 };
        let _ = write!(out, "<line x1=\"{left}\" x2=\"{right}\" y1=\"{0:.1}\" y2=\"{0:.1}\" class=\"grid\"/><text x=\"44\" y=\"{1:.1}\" text-anchor=\"end\">{v:.digits$}</text>", y(v), y(v) + 4.0);
    }
    let (first, last) = (when::day_number(from, utc_offset) + 1, when::day_number(to, utc_offset));
    let step = ((last - first) / 8 + 1).max(1);
    for day in (first..=last).step_by(step as usize) {
        let t = (day * 86_400 - utc_offset) as f64;
        let _ = write!(out, "<line x1=\"{0:.1}\" x2=\"{0:.1}\" y1=\"{top}\" y2=\"{bottom}\" class=\"grid\"/><text x=\"{0:.1}\" y=\"228\" text-anchor=\"middle\">{1}</text>", x(t), when::day(t, utc_offset));
    }
    for c in curves {
        let mut path = String::new();
        let mut pen_down = false;
        for (t, v) in &c.points {
            if v.is_finite() {
                let _ = write!(path, "{}{:.1} {:.1}", if pen_down { "L" } else { "M" }, x(*t), y(*v));
            }
            pen_down = v.is_finite();
        }
        let _ = write!(out, "<path d=\"{path}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2.2\" stroke-linejoin=\"round\" stroke-linecap=\"round\"/>", c.color);
    }
    out += "</svg><p class=\"legend\">";
    for c in curves {
        let _ = write!(out, "<span><i style=\"background:{}\"></i>{} ({})</span>", c.color, esc(c.name), c.unit);
    }
    out + "</p>"
}

const STYLE: &str = "\
:root{--bg:#0b1020;--card:#121a2e;--line:#22304d;--text:#e8eefb;--dim:#8fa0c0;--good:#35d07f;--info:#4da3ff;--warn:#f5b13d;--bad:#ff5d5d}\
@media (prefers-color-scheme:light){:root{--bg:#f3f6fb;--card:#fff;--line:#dbe3f0;--text:#16203a;--dim:#5d6b88}}\
@media print{:root{--bg:#fff;--card:#fff;--line:#d5dbe6;--text:#111;--dim:#555}}\
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:15px/1.5 'Segoe UI',system-ui,sans-serif}\
main{max-width:1080px;margin:0 auto;padding:32px 20px 48px}h1{font-size:28px;margin:0}h2{font-size:18px;margin:32px 0 10px}\
.dim,small{color:var(--dim)}.grid4{display:grid;grid-template-columns:repeat(auto-fit,minmax(230px,1fr));gap:12px;margin-top:20px}\
.card{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px 18px;break-inside:avoid}\
.card h3{margin:0;font-size:13px;color:var(--dim);font-weight:600}.card b{display:block;font-size:24px;margin:2px 0}\
.good b{color:var(--good)}.info b{color:var(--info)}.warn b{color:var(--warn)}.bad b{color:var(--bad)}\
table{width:100%;border-collapse:collapse}th,td{text-align:left;padding:8px 10px;border-bottom:1px solid var(--line);vertical-align:top}th{color:var(--dim);font-weight:600;font-size:13px}\
svg{width:100%;height:auto}svg text{fill:var(--dim);font-size:12px}.grid{stroke:var(--line);stroke-width:1}\
.legend{margin:4px 0 0;color:var(--dim);font-size:13px}.legend span{margin-right:18px}.legend i{display:inline-block;width:10px;height:10px;border-radius:3px;margin-right:6px}";

fn tone(level: Level) -> &'static str {
    match level {
        Level::Good => "good",
        Level::Info => "info",
        Level::Warn => "warn",
        Level::Bad => "bad",
    }
}

fn rank(level: Level) -> u8 {
    match level {
        Level::Good => 0,
        Level::Info => 1,
        Level::Warn => 2,
        Level::Bad => 3,
    }
}

fn page(trends: &Trends, trouble: &Report, runs: &[Record], week: Option<&Table>, info: &StaticInfo, now: f64, utc_offset: i64) -> Page {
    let since = now - 7.0 * DAY_S;
    let mut cards = String::new();
    let mut worst = Level::Good;
    let mut said: Vec<String> = Vec::new();
    let mut card = |level: Level, title: &str, value: String, text: String, message: Option<String>| {
        if rank(level) > rank(worst) {
            worst = level;
        }
        said.extend(message);
        let _ = write!(cards, "<div class=\"card {}\"><h3>{}</h3><b>{}</b><small>{}</small></div>", tone(level), esc(title), esc(&value), esc(&text));
    };

    let lately: Vec<reliability::Incident> = trouble.incidents.iter().filter(|i| i.t >= since && !i.ordinary).cloned().collect();
    let bad: u32 = lately.iter().filter(|i| i.level == Level::Bad).map(|i| i.times).sum();
    let warned: u32 = lately.iter().filter(|i| i.level == Level::Warn).map(|i| i.times).sum();
    card(
        if bad > 0 { Level::Bad } else if warned > 0 { Level::Info } else { Level::Good },
        "Reliability",
        if bad > 0 { format!("{bad} serious") } else { "No crash".to_owned() },
        format!("{bad} serious events and {warned} warnings in Windows' log this week"),
        Some(if bad > 0 { format!("{bad} serious events") } else { "no crash".to_owned() }),
    );
    if let Some(b) = &trends.battery {
        let (level, verdict) = b.verdict();
        let pace = b.per_month.filter(|m| *m > 0.05).map(|m| format!(", losing {m:.1} % per month")).unwrap_or_default();
        card(level, "Battery", format!("{:.0} %", b.pct()), format!("of its original capacity after {:.0} charge cycles: {verdict}{pace}", b.cycles), Some(format!("battery {:.0} %", b.pct())));
    }
    for d in &trends.drives {
        let (level, verdict) = d.verdict();
        let pace = d.per_day.map(|b| format!(", {} written per day", fmt_bytes(b as u64))).unwrap_or_default();
        let text = format!("of the rated life used, {} written in total{pace}: {verdict}", fmt_bytes(d.now.written as u64));
        card(level, &d.now.model, format!("{:.0} %", d.now.wear), text, Some(format!("SSD {:.0} % used", d.now.wear)));
    }
    for h in &trends.heat {
        let Some((_, last)) = h.weeks.last() else { continue };
        let change = h.change();
        let level = if change.is_some_and(|c| c >= 6.0) { Level::Warn } else { Level::Good };
        let text = match change {
            Some(c) => format!("average under load this week, {c:+.0} °C since {}", when::day(h.weeks[0].0, utc_offset)),
            None => "average under load this week".to_owned(),
        };
        card(level, &h.name, format!("{last:.0} °C"), text, None);
    }
    for v in &trends.volumes {
        let text = match v.days_left() {
            Some(days) if days < 400.0 => format!("free of {}; at the pace of the last weeks it is full in about {days:.0} days", fmt_bytes(v.size as u64)),
            _ => format!("free of {}", fmt_bytes(v.size as u64)),
        };
        let level = v.verdict();
        let message = (rank(level) >= 2).then(|| format!("{} only {} free", v.name, fmt_bytes(v.free as u64)));
        card(level, &format!("Drive {}", v.name), fmt_bytes(v.free as u64), text, message);
    }
    let hours: f64 = runs.iter().map(|r| r.seconds(now)).sum();
    if hours > 0.0 {
        let energy: f64 = runs.iter().map(|r| r.energy_wh).sum();
        let cost: f64 = runs.iter().filter_map(|r| r.cost()).sum();
        let money = runs.iter().find(|r| r.cost().is_some()).map(|r| format!(", {}", fmt_money(cost, &r.currency))).unwrap_or_default();
        let text = format!("on the GPU in {} runs, {}{money}", runs.len(), fmt_energy(energy));
        card(Level::Info, "GPU jobs", fmt_duration(hours), text, Some(format!("{} of GPU jobs", fmt_duration(hours))));
    }

    let mut body = String::new();
    if let Some(table) = week {
        let line = |key: &str| table.series(key, since, now, 3600).iter().map(|p| (p.t, p.avg as f64)).collect::<Vec<_>>();
        let _ = write!(body, "<h2>Load of the week</h2><div class=\"card\">{}</div>", chart(&[Curve { name: "GPU", color: "#76b900", unit: "%", points: line("gpu0.load") }, Curve { name: "Processor", color: "#4da3ff", unit: "%", points: line("cpu.util") }, Curve { name: "Memory", color: "#b48cff", unit: "%", points: line("mem.pct") }], since, now, Some((0.0, 100.0)), utc_offset));
        let _ = write!(body, "<h2>Temperatures of the week</h2><div class=\"card\">{}</div>", chart(&[Curve { name: "GPU", color: "#76b900", unit: "°C", points: line("gpu0.temp") }, Curve { name: "Processor", color: "#ff8a3d", unit: "°C", points: line("cpu.temp") }], since, now, None, utc_offset));
    }
    if !lately.is_empty() {
        body += "<h2>What Windows wrote down</h2><div class=\"card\"><table><tr><th>When</th><th>What</th><th>What to do</th></tr>";
        for group in reliability::groups(&lately, |i| i.level != Level::Info).iter().take(20) {
            let i = &lately[group.members[0]];
            let times = if group.count > 1 { format!(" ({} times)", group.count) } else { String::new() };
            let _ = write!(body, "<tr><td>{}</td><td><strong>{}</strong>{times}<br><small>{}</small></td><td>{}</td></tr>", when::date_time(i.t, utc_offset), esc(&i.title), esc(&i.what), esc(&i.advice));
        }
        body += "</table></div>";
    }
    if !runs.is_empty() {
        body += "<h2>GPU jobs</h2><div class=\"card\"><table><tr><th>Run</th><th>Started</th><th>Length</th><th>GPU load</th><th>Peak GPU memory</th><th>GPU energy</th><th>End</th></tr>";
        for r in runs.iter().take(40) {
            let load = r.load.get().map(|v| format!("{v:.0} %")).unwrap_or_default();
            let _ = write!(body, "<tr><td>{}</td><td>{}</td><td>{}</td><td>{load}</td><td>{}</td><td>{}</td><td>{}</td></tr>", esc(&r.title), when::date_time(r.started, utc_offset), fmt_duration(r.seconds(now)), fmt_bytes(r.peak_vram), fmt_energy(r.energy_wh), r.outcome.label());
        }
        body += "</table></div>";
    }
    if let Some(b) = trends.battery.as_ref().filter(|b| b.points.len() >= 3) {
        let points = b.points.clone();
        let _ = write!(body, "<h2>Battery capacity</h2><div class=\"card\">{}</div>", chart(&[Curve { name: "Capacity", color: "#35d07f", unit: "% of new", points: points.clone() }], points[0].0, now, None, utc_offset));
    }
    let colors = ["#4da3ff", "#f5b13d", "#b48cff", "#2ad4c8"];
    let free: Vec<Curve> = trends
        .volumes
        .iter()
        .zip(colors.iter().cycle())
        .filter(|(v, _)| v.points.len() >= 3)
        .map(|(v, color)| Curve { name: &v.name, color, unit: "GiB free", points: v.points.iter().map(|(t, b)| (*t, b / GIB)).collect() })
        .collect();
    if let Some(first) = free.iter().map(|c| c.points[0].0).min_by(f64::total_cmp) {
        let _ = write!(body, "<h2>Free space</h2><div class=\"card\">{}</div>", chart(&free, first, now, None, utc_offset));
    }

    let title = format!("{} to {}", when::day(since, utc_offset), when::day(now, utc_offset));
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Health report {title}</title><style>{STYLE}</style></head>\
         <body><main><h1>Health report</h1><p class=\"dim\">{} · {title} {} · {}</p><div class=\"grid4\">{cards}</div>{body}\
         <p class=\"dim\">Written by Pulse {} from the readings and the event log of this PC. Nothing was sent anywhere.</p></main></body></html>",
        esc(&info.host),
        when::civil(now, utc_offset).year,
        esc(&info.smbios.machine()),
        env!("CARGO_PKG_VERSION"),
    );
    let mut summary = said.join(", ");
    if let Some(first) = summary.get(..1).map(str::to_uppercase) {
        summary.replace_range(..1, &first);
    }
    Page { html, summary: summary + ".", level: worst }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(t: f64, free: f64, written: f64) -> Day {
        Day {
            t,
            battery: Some((56_290.0, 83_029.0, 317.0)),
            drives: vec![DriveDay { model: "SAMSUNG MZVL2 1T0".to_owned(), wear: 3.0, spare: 100.0, written, hours: 5000.0, cut_off: 40.0, damaged: 0.0 }],
            volumes: vec![("C:".to_owned(), free, 5e11), ("E:".to_owned(), 5e9, 5e11)],
        }
    }

    #[test]
    fn a_day_survives_the_file() {
        let d = day(1_798_014_222.0, 2e10, 4.5e13);
        assert_eq!(read_line(write_line(&d).trim_end()), Some(d));
        assert_eq!(read_line("1798014222\tsomething 1 2 3\tbattery 5 6"), Some(Day { t: 1_798_014_222.0, ..Default::default() }));
        assert_eq!(read_line(""), None);
    }

    #[test]
    fn a_filling_drive() {
        let points: Vec<(f64, f64)> = (0..10).map(|i| (i as f64 * DAY_S, 100.0 * GIB - i as f64 * 5.0 * GIB)).collect();
        let v = Volume { name: "C:".to_owned(), free: 55.0 * GIB, size: 500.0 * GIB, loses: per_day(&points, 2.5).map(|s| -s), points };
        assert!((v.days_left().unwrap() - 11.0).abs() < 0.01);
        assert_eq!(v.verdict(), Level::Warn);
        assert_eq!(per_day(&[(0.0, 1.0), (DAY_S, 2.0)], 0.5), None);
    }

    #[test]
    fn windows_battery_report() {
        let xml = "<History>\n<HistoryEntry\n StartDate=\"2026-05-25T07:35:34Z\"\n EndDate=\"2026-06-08T06:14:19Z\"\n DesignCapacity=\"80000\"\n FullChargeCapacity=\"60000\"\n BatteryChanged=\"0\"\n/>\
                   <HistoryEntry EndDate=\"2026-06-15T00:12:00Z\" DesignCapacity=\"80000\" FullChargeCapacity=\"56000\" BatteryChanged=\"0\" /></History>";
        let points = read_battery_report(xml);
        assert_eq!(points.iter().map(|p| p.1).collect::<Vec<_>>(), [75.0, 70.0]);
        assert_eq!(points[1].0, when::unix(2026, 6, 15, 720.0, 0));
    }

    #[test]
    fn the_page() {
        let now = 1_798_014_222.0;
        let points = |v: fn(f64) -> f64| (0..20).map(|i| (now - (20 - i) as f64 * DAY_S, v(i as f64))).collect::<Vec<_>>();
        let trends = Trends {
            read_at: now,
            battery: Some(Battery { full: 56_290.0, design: 83_029.0, cycles: 317.0, points: points(|i| 70.0 - i * 0.1), per_month: Some(3.0) }),
            drives: vec![Drive { now: day(now, 0.0, 4.5e13).drives.remove(0), warning: false, per_day: Some(4e10), years_left: Some(20.0) }],
            volumes: vec![Volume { name: "C:".to_owned(), free: 4.0 * GIB, size: 400.0 * GIB, loses: Some(GIB), points: points(|i| (30.0 - i) * GIB) }],
            heat: vec![Heat { name: "T1200 <GPU>".to_owned(), weeks: vec![(now - 40.0 * DAY_S, 61.0), (now, 68.5)] }],
            first_note: None,
            notes: 20,
        };
        let done = page(&trends, &Report::default(), &[], None, &StaticInfo::default(), now, 0);
        assert_eq!(done.level, Level::Bad);
        assert_eq!(done.summary, "No crash, battery 68 %, SSD 3 % used, C: only 4.00 GiB free.");
        assert!(done.html.contains("T1200 &lt;GPU&gt;") && done.html.contains("+8 °C since 13 Nov"), "{}", done.html);
        assert_eq!(done.html.matches("<svg").count(), done.html.matches("</svg>").count());
    }
}
