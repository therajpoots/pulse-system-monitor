//! The long history: one short line per ten minutes with the average, the lowest and the highest
//! of the values that matter most, in `Pulse-data\longterm.bin`. The sampler thread cuts the
//! lines out of the 24-hour history; the file is read only while its page is on screen.
//!
//! Next to it the black box: the newest values every ten seconds in a small ring file that goes
//! straight to the drive. After a blue screen or a power cut the history goes on until the last
//! seconds instead of the last time it was saved.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::history::{self, pack, Cell, History, Point};
use crate::sampler::Shared;
use crate::when;

/// One line covers this many seconds.
pub const STEP: i64 = 600;

const MAGIC: &str = "pulse-longterm 1 ";

/// What is kept. The order may change: every file names its own columns.
pub const KEPT: &[&str] = &[
    "cpu.util", "cpu.temp", "cpu.freq", "mem.pct", "mem.commit_pct", "disk.busy", "disk.read", "disk.write", "disk.latency", "net.rx", "net.tx",
    "power.battery", "power.gpu", "gpu0.load", "gpu0.vram", "gpu0.temp", "gpu0.power", "gpu0.clock", "gpu1.load", "gpu1.vram", "gpu1.shared", "gpu1.temp",
    "gpu1.power", "fps.top", "sys.processes",
];

const ROW: usize = 4 + KEPT.len() * 6;

pub fn file() -> PathBuf {
    crate::settings::data_dir().join("longterm.bin")
}

fn header(columns: &[&str]) -> String {
    format!("{MAGIC}{}\n", columns.join(","))
}

// ---- writing --------------------------------------------------------------------------------

/// What the settings allow.
#[derive(Clone, Copy)]
pub struct Rules {
    pub black_box: bool,
    /// Days of long history, None = switched off.
    pub days: Option<u32>,
    /// On battery the drive is left alone more.
    pub sparing: bool,
}

/// Lives on the sampler thread.
#[derive(Default)]
pub struct Keeper {
    ready: bool,
    /// Ten-minute slot of the last line in the file.
    written: i64,
    /// Slot in which writing was last tried, so that a full drive is not asked every second.
    tried: i64,
    black: Option<File>,
    black_at: f64,
    no_black_box: bool,
}

impl Keeper {
    /// Called once per sample, after the values went into the history.
    pub fn tick(&mut self, now: f64, values: &[f32], shared: &Mutex<Shared>, rules: Rules) {
        if rules.black_box && !self.no_black_box && now - self.black_at >= if rules.sparing { 60.0 } else { 10.0 } {
            self.black_at = now;
            self.note(now, values);
        }
        let Some(days) = rules.days else { return };
        let slot = now as i64 / STEP;
        if self.tried == slot {
            return;
        }
        self.tried = slot;
        let path = file();
        if !self.ready {
            self.ready = true;
            self.written = prepare(&path, slot, days);
        }
        // the first time this fills in whatever the 24-hour history knows and the file does not
        let first = (self.written + 1).max(slot - 150);
        let lines = match shared.lock() {
            Ok(guard) => cut_lines(&guard.history, first, slot),
            Err(_) => return,
        };
        if let Some(last) = lines.last().map(|(slot, _)| *slot) {
            if append(&path, &lines).is_ok() {
                self.written = last;
            }
        }
    }

    fn note(&mut self, now: f64, values: &[f32]) {
        use std::os::windows::fs::OpenOptionsExt;
        if self.black.is_none() {
            let path = black_box();
            if on_a_stick(&path) {
                self.no_black_box = true;
                return;
            }
            let _ = std::fs::create_dir_all(crate::settings::data_dir());
            const WRITE_THROUGH: u32 = 0x8000_0000;
            self.black = OpenOptions::new().write(true).create(true).truncate(false).custom_flags(WRITE_THROUGH).open(path).ok();
        }
        if let Some(file) = &mut self.black {
            let record = black_record(now as i64, values);
            let place = (now as i64 / 10).rem_euclid(BLACK_COUNT) as u64 * BLACK_SIZE as u64;
            if file.seek(SeekFrom::Start(place)).and_then(|_| file.write_all(&record)).is_err() {
                self.black = None;
            }
        }
    }
}

/// A program on a USB stick does not wear the stick out with a write every ten seconds.
fn on_a_stick(path: &Path) -> bool {
    let root: String = path.to_string_lossy().chars().take(3).collect();
    let wide = crate::sources::win::wide(&root);
    // SAFETY: a zero-terminated root path.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) == 2 }
}

/// The lines of the slots `first..end` that have any value.
fn cut_lines(history: &History, first: i64, end: i64) -> Vec<(i64, Vec<Cell>)> {
    let mut lines: Vec<(i64, Vec<[f32; 4]>)> = Vec::new();
    let (from, to) = ((first * STEP) as f64, (end * STEP) as f64);
    let minutes = history.level_for_range(24.0 * 3600.0);
    for (column, key) in KEPT.iter().enumerate() {
        let Some(metric) = history::metric_index(key) else { continue };
        for p in history.series(metric, minutes, from, to) {
            let slot = (p.t as i64).div_euclid(STEP);
            if slot < first || slot >= end || p.avg.is_nan() {
                continue;
            }
            let at = match lines.binary_search_by_key(&slot, |(s, _)| *s) {
                Ok(at) => at,
                Err(at) => {
                    lines.insert(at, (slot, vec![[f32::NAN, f32::NAN, 0.0, 0.0]; KEPT.len()]));
                    at
                }
            };
            let cell = &mut lines[at].1[column];
            *cell = [cell[0].min(p.min), cell[1].max(p.max), cell[2] + p.avg, cell[3] + 1.0];
        }
    }
    lines
        .into_iter()
        .map(|(slot, cells)| {
            let packed = cells
                .iter()
                .map(|[min, max, sum, n]| if *n > 0.0 { [pack::pack(sum / n), pack::pack(*min), pack::pack(*max)] } else { [pack::NOTHING; 3] })
                .collect();
            (slot, packed)
        })
        .collect()
}

fn append(path: &Path, lines: &[(i64, Vec<Cell>)]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    let mut bytes = Vec::with_capacity(lines.len() * ROW + 512);
    if file.metadata()?.len() == 0 {
        bytes.extend_from_slice(header(KEPT).as_bytes());
    }
    for (slot, cells) in lines {
        bytes.extend_from_slice(&(*slot as u32).to_le_bytes());
        for v in cells.iter().flatten() {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
    }
    file.write_all(&bytes)
}

/// Makes the file ready for new lines (today's columns, nothing far too old, no half line at the
/// end) and returns the slot of its last line.
fn prepare(path: &Path, now: i64, days: u32) -> i64 {
    let Some(mut reader) = Reader::open(path) else {
        // not one of ours, or empty: start a new one
        let _ = std::fs::remove_file(path);
        return 0;
    };
    let last = reader.count.checked_sub(1).and_then(|i| reader.slot(i)).unwrap_or(0);
    let oldest = now - days as i64 * 86_400 / STEP;
    let too_old = reader.slot(0).is_some_and(|first| first < oldest - 7 * 86_400 / STEP);
    let other = reader.columns.iter().map(|c| c.as_str()).ne(KEPT.iter().copied());
    if !(too_old || other || reader.torn) {
        return last;
    }
    let Some(table) = reader.rows(oldest, i64::MAX) else { return last };
    drop(reader);
    let places: Vec<Option<usize>> = KEPT.iter().map(|k| table.column(k)).collect();
    let lines: Vec<(i64, Vec<Cell>)> = (0..table.count())
        .map(|i| (table.slot(i), places.iter().map(|p| p.map(|c| table.cell(i, c)).unwrap_or([pack::NOTHING; 3])).collect()))
        .collect();
    let fresh = path.with_extension("tmp");
    let _ = std::fs::remove_file(&fresh);
    if append(&fresh, &lines).is_ok() {
        let _ = std::fs::rename(&fresh, path);
    }
    lines.last().map(|(slot, _)| *slot).unwrap_or(0)
}

/// Removes the long history; new lines start a new file.
pub fn clear() -> std::io::Result<()> {
    match std::fs::remove_file(file()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

// ---- reading --------------------------------------------------------------------------------

struct Reader {
    file: File,
    columns: Vec<String>,
    start: u64,
    row: usize,
    count: usize,
    /// The last line is incomplete.
    torn: bool,
}

impl Reader {
    fn open(path: &Path) -> Option<Reader> {
        let mut file = File::open(path).ok()?;
        let size = file.metadata().ok()?.len();
        let mut head = vec![0u8; size.min(4096) as usize];
        file.read_exact(&mut head).ok()?;
        let end = head.iter().position(|b| *b == b'\n')?;
        let columns: Vec<String> = std::str::from_utf8(&head[..end]).ok()?.strip_prefix(MAGIC)?.split(',').map(str::to_owned).collect();
        let (start, row) = (end as u64 + 1, 4 + columns.len() * 6);
        let body = size - start;
        Some(Reader { file, columns, start, row, count: (body / row as u64) as usize, torn: body % row as u64 != 0 })
    }

    fn slot(&mut self, i: usize) -> Option<i64> {
        if i >= self.count {
            return None;
        }
        let mut bytes = [0u8; 4];
        self.file.seek(SeekFrom::Start(self.start + (i * self.row) as u64)).ok()?;
        self.file.read_exact(&mut bytes).ok()?;
        Some(u32::from_le_bytes(bytes) as i64)
    }

    /// Index of the first line at or after a slot.
    fn first_from(&mut self, slot: i64) -> usize {
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = (low + high) / 2;
            match self.slot(middle) {
                Some(s) if s < slot => low = middle + 1,
                _ => high = middle,
            }
        }
        low
    }

    fn rows(&mut self, from: i64, to: i64) -> Option<Table> {
        let first = self.first_from(from);
        let end = if to == i64::MAX { self.count } else { self.first_from(to) };
        let mut bytes = vec![0u8; end.saturating_sub(first) * self.row];
        self.file.seek(SeekFrom::Start(self.start + (first * self.row) as u64)).ok()?;
        self.file.read_exact(&mut bytes).ok()?;
        Some(Table { columns: self.columns.clone(), row: self.row, bytes })
    }
}

/// How far the long history reaches: its first and last moment, its lines and its size.
pub fn reach() -> Option<(f64, f64, usize, u64)> {
    let mut reader = Reader::open(&file())?;
    let first = reader.slot(0)?;
    let last = reader.slot(reader.count - 1)?;
    let size = reader.start + (reader.count * reader.row) as u64;
    Some(((first * STEP) as f64, ((last + 1) * STEP) as f64, reader.count, size))
}

/// The lines between two moments, as they are in the file.
pub struct Table {
    columns: Vec<String>,
    row: usize,
    bytes: Vec<u8>,
}

impl Table {
    pub fn read(from: f64, to: f64) -> Option<Table> {
        Self::read_from(&file(), from, to)
    }

    fn read_from(path: &Path, from: f64, to: f64) -> Option<Table> {
        Reader::open(path)?.rows((from as i64).div_euclid(STEP), (to as i64).div_euclid(STEP) + 1)
    }

    pub fn count(&self) -> usize {
        self.bytes.len() / self.row
    }

    fn column(&self, key: &str) -> Option<usize> {
        self.columns.iter().position(|c| c == key)
    }

    fn slot(&self, i: usize) -> i64 {
        let at = i * self.row;
        u32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap_or_default()) as i64
    }

    fn cell(&self, i: usize, column: usize) -> Cell {
        let at = i * self.row + 4 + column * 6;
        let number = |k: usize| u16::from_le_bytes([self.bytes[at + k * 2], self.bytes[at + k * 2 + 1]]);
        [number(0), number(1), number(2)]
    }

    /// Every line of one metric: start of the ten minutes and its values.
    pub fn values(&self, key: &str) -> Vec<Point> {
        let Some(column) = self.column(key) else { return Vec::new() };
        (0..self.count())
            .map(|i| {
                let [avg, min, max] = self.cell(i, column).map(pack::unpack);
                Point { t: (self.slot(i) * STEP) as f64, min, max, avg }
            })
            .filter(|p| !p.avg.is_nan())
            .collect()
    }

    /// One point per `step` seconds; where Pulse was not running the line has a gap.
    pub fn series(&self, key: &str, from: f64, to: f64, step: i64) -> Vec<Point> {
        let mut points: Vec<Point> = Vec::new();
        let first = (from as i64).div_euclid(step);
        let last = (to as i64).div_euclid(step);
        let half = step as f64 / 2.0;
        let mut weight = 0.0f32;
        let mut next = first;
        for p in self.values(key) {
            let bucket = (p.t as i64).div_euclid(step);
            if bucket < first || bucket > last {
                continue;
            }
            if bucket < next {
                // the same step as the line before
                if let Some(open) = points.last_mut() {
                    open.avg = (open.avg * weight + p.avg) / (weight + 1.0);
                    open.min = open.min.min(p.min);
                    open.max = open.max.max(p.max);
                    weight += 1.0;
                }
                continue;
            }
            for gap in next..bucket {
                points.push(nothing((gap * step) as f64 + half));
            }
            points.push(Point { t: (bucket * step) as f64 + half, ..p });
            weight = 1.0;
            next = bucket + 1;
        }
        if !points.is_empty() {
            for gap in next..=last {
                points.push(nothing((gap * step) as f64 + half));
            }
        }
        points
    }

    /// Average of every local hour: one row of 24 per day, newest day last, with its day number.
    pub fn hours(&self, key: &str, utc_offset: i64) -> Vec<(i64, [f32; 24])> {
        let mut days: Vec<(i64, [(f32, f32); 24])> = Vec::new();
        for p in self.values(key) {
            let local = p.t as i64 + utc_offset;
            let day = local.div_euclid(86_400);
            let hour = (local.rem_euclid(86_400) / 3600) as usize;
            if days.last().map(|(d, _)| *d) != Some(day) {
                days.push((day, [(0.0, 0.0); 24]));
            }
            if let Some((_, hours)) = days.last_mut() {
                hours[hour].0 += p.avg;
                hours[hour].1 += 1.0;
            }
        }
        days.into_iter().map(|(day, hours)| (day, hours.map(|(sum, n)| if n > 0.0 { sum / n } else { f32::NAN }))).collect()
    }

    /// Everything as a table for a spreadsheet.
    pub fn write_csv(&self, out: &mut impl Write, utc_offset: i64) -> std::io::Result<()> {
        write!(out, "time")?;
        let known: Vec<(usize, &history::MetricDef)> =
            self.columns.iter().enumerate().filter_map(|(i, key)| history::metric_index(key).map(|m| (i, &history::metrics()[m]))).collect();
        let used: Vec<&(usize, &history::MetricDef)> =
            known.iter().filter(|(column, _)| (0..self.count()).any(|i| self.cell(i, *column)[0] != pack::NOTHING)).collect();
        for (_, def) in &used {
            write!(out, ",{} avg,{} min,{} max", def.key, def.key, def.key)?;
        }
        writeln!(out)?;
        for i in 0..self.count() {
            write!(out, "{}", when::date_time((self.slot(i) * STEP) as f64, utc_offset))?;
            for (column, _) in &used {
                for v in self.cell(i, *column).map(pack::unpack) {
                    if v.is_nan() {
                        write!(out, ",")?;
                    } else {
                        write!(out, ",{:.2}", v)?;
                    }
                }
            }
            writeln!(out)?;
        }
        Ok(())
    }
}

fn nothing(t: f64) -> Point {
    Point { t, min: f32::NAN, max: f32::NAN, avg: f32::NAN }
}

// ---- the black box --------------------------------------------------------------------------

const BLACK_SIZE: usize = 64;
/// Forty minutes at one record per ten seconds; the history itself is saved more often.
const BLACK_COUNT: i64 = 240;

fn black_box() -> PathBuf {
    crate::settings::data_dir().join("blackbox.bin")
}

fn check_sum(bytes: &[u8]) -> u32 {
    // the names of the columns are part of it, so a file of another version is not misread
    let mut sum: u32 = 0x811c_9dc5;
    for b in KEPT.iter().flat_map(|k| k.bytes()).chain(bytes.iter().copied()) {
        sum = (sum ^ b as u32).wrapping_mul(0x0100_0193);
    }
    sum
}

fn black_record(t: i64, values: &[f32]) -> [u8; BLACK_SIZE] {
    let mut record = [0u8; BLACK_SIZE];
    record[..4].copy_from_slice(&(t as u32).to_le_bytes());
    for (i, key) in KEPT.iter().enumerate() {
        let v = history::metric_index(key).and_then(|m| values.get(m).copied()).unwrap_or(f32::NAN);
        record[8 + i * 2..10 + i * 2].copy_from_slice(&pack::pack(v).to_le_bytes());
    }
    let sum = check_sum(&[&record[..4], &record[8..]].concat());
    record[4..8].copy_from_slice(&sum.to_le_bytes());
    record
}

fn read_record(record: &[u8]) -> Option<(i64, Vec<f32>)> {
    let sum = u32::from_le_bytes(record.get(4..8)?.try_into().ok()?);
    if sum != check_sum(&[&record[..4], &record[8..]].concat()) {
        return None;
    }
    let mut values = vec![f32::NAN; history::metrics().len()];
    for (i, key) in KEPT.iter().enumerate() {
        let packed = u16::from_le_bytes([record[8 + i * 2], record[9 + i * 2]]);
        values[history::metric_index(key)?] = pack::unpack(packed);
    }
    Some((u32::from_le_bytes(record[..4].try_into().ok()?) as i64, values))
}

/// Adds what the black box knows beyond the end of the saved history; returns how many records.
pub fn restore(history: &mut History, now: f64) -> usize {
    let bytes = std::fs::read(black_box()).unwrap_or_default();
    restore_from(history, &bytes, now)
}

fn restore_from(history: &mut History, bytes: &[u8], now: f64) -> usize {
    let newest = history.newest().unwrap_or(0.0) as i64;
    let mut records: Vec<(i64, Vec<f32>)> = bytes.chunks_exact(BLACK_SIZE).filter_map(read_record).filter(|(t, _)| *t > newest && *t <= now as i64).collect();
    records.sort_by_key(|(t, _)| *t);
    for (t, values) in &records {
        history.push(*t as f64, values);
    }
    records.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(load: f32, temp: f32) -> Vec<f32> {
        let mut v = vec![f32::NAN; history::metrics().len()];
        v[history::metric_index("gpu0.load").unwrap()] = load;
        v[history::metric_index("gpu0.temp").unwrap()] = temp;
        v
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 0.02 + b.abs() * 0.001
    }

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("pulse-{name}-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    const DAY: i64 = 1_700_000_400; // a multiple of ten minutes

    #[test]
    fn cuts_ten_minute_lines_and_reads_them_back() {
        let mut h = History::new();
        for m in 0..50 {
            for s in [0, 20, 40] {
                if !(20..30).contains(&m) {
                    h.push((DAY + m * 60 + s) as f64, &values(m as f32, 50.0 + (s / 20) as f32));
                }
            }
        }
        let first = DAY / STEP;
        let lines = cut_lines(&h, first, first + 5);
        assert_eq!(lines.iter().map(|(s, _)| s - first).collect::<Vec<_>>(), [0, 1, 3, 4]);
        let path = scratch("longterm");
        append(&path, &lines[..2]).unwrap();
        append(&path, &lines[2..]).unwrap();

        let table = Table::read_from(&path, DAY as f64, (DAY + 5 * STEP - 1) as f64).unwrap();
        assert_eq!(table.count(), 4);
        let load = table.series("gpu0.load", DAY as f64, (DAY + 5 * STEP - 1) as f64, STEP);
        assert_eq!(load.len(), 5);
        assert!(close(load[0].avg, 4.5) && close(load[0].max, 9.0) && close(load[1].min, 10.0));
        assert!(load[2].avg.is_nan(), "Pulse was not running: a gap");
        let coarse = table.series("gpu0.temp", DAY as f64, (DAY + 5 * STEP - 1) as f64, 3 * STEP);
        assert!(coarse.iter().filter(|p| !p.avg.is_nan()).all(|p| close(p.avg, 51.0) && close(p.min, 50.0) && close(p.max, 52.0)));
        // a part of the file
        assert_eq!(Table::read_from(&path, (DAY + 3 * STEP) as f64, (DAY + 4 * STEP) as f64).unwrap().count(), 2);
        let mut csv = Vec::new();
        table.write_csv(&mut csv, 0).unwrap();
        let csv = String::from_utf8(csv).unwrap();
        assert!(csv.starts_with("time,gpu0.load avg,gpu0.load min,gpu0.load max,gpu0.temp avg"), "{csv}");
        assert_eq!(csv.lines().count(), 5);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn prepares_old_foreign_and_torn_files() {
        let path = scratch("longterm-prepare");
        assert_eq!(prepare(&path, 100, 30), 0);
        // a file of another version: other columns in another order, an old line, half a line
        let mut bytes = header(&["gpu0.temp", "gone.metric", "gpu0.load"]).into_bytes();
        let now = 1_000_000i64;
        for (slot, v) in [(now - 40 * 144, 10.0f32), (now - 144, 20.0), (now - 1, 30.0)] {
            bytes.extend_from_slice(&(slot as u32).to_le_bytes());
            for value in [v, 1.0, v + 5.0] {
                (0..3).for_each(|_| bytes.extend_from_slice(&pack::pack(value).to_le_bytes()));
            }
        }
        bytes.extend_from_slice(&[1, 2, 3]);
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(prepare(&path, now, 30), now - 1);
        let mut reader = Reader::open(&path).unwrap();
        assert!(!reader.torn && reader.count == 2 && reader.columns.len() == KEPT.len());
        let table = reader.rows(0, i64::MAX).unwrap();
        let temps = table.values("gpu0.temp");
        let load = table.values("gpu0.load");
        assert!(close(temps[0].avg, 20.0) && close(temps[1].avg, 30.0) && close(load[1].avg, 35.0));
        assert!(table.values("cpu.util").is_empty());
        // something that is not ours is replaced
        std::fs::write(&path, b"hello").unwrap();
        assert_eq!(prepare(&path, now, 30), 0);
        assert!(!path.exists());
    }

    #[test]
    fn averages_by_the_local_hour() {
        let mut h = History::new();
        for m in 0..180 {
            h.push((DAY + m * 60) as f64, &values(if m < 60 { 100.0 } else { 0.0 }, 60.0));
        }
        let path = scratch("longterm-hours");
        append(&path, &cut_lines(&h, DAY / STEP, DAY / STEP + 18)).unwrap();
        let table = Table::read_from(&path, 0.0, 4e9).unwrap();
        let offset = -(DAY.rem_euclid(3600)); // let the hour begin with the first line
        let days = table.hours("gpu0.load", offset);
        let hour = ((DAY + offset).rem_euclid(86_400) / 3600) as usize;
        let hours: Vec<f32> = days.iter().flat_map(|(_, h)| h.iter().copied()).filter(|v| !v.is_nan()).collect();
        assert_eq!(hours.len(), 3, "from hour {hour}: {hours:?}");
        assert!(close(hours[0], 100.0) && close(hours[1], 0.0) && close(hours[2], 0.0));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn black_box_continues_the_history() {
        let mut h = History::new();
        h.push(DAY as f64, &values(50.0, 60.0));
        let mut ring = vec![0u8; BLACK_SIZE * BLACK_COUNT as usize];
        for i in 0..300i64 {
            let t = DAY - 100 + i * 10;
            let at = (t / 10).rem_euclid(BLACK_COUNT) as usize * BLACK_SIZE;
            ring[at..at + BLACK_SIZE].copy_from_slice(&black_record(t, &values(90.0, 88.0)));
        }
        ring[BLACK_SIZE * 7 + 20] ^= 0x55; // a record that was being written when the power went
        let count = restore_from(&mut h, &ring, (DAY + 5000) as f64);
        assert_eq!(count, 239);
        assert_eq!(h.newest(), Some((DAY - 100 + 299 * 10) as f64));
        let temp = history::metric_index("gpu0.temp").unwrap();
        assert!(close(h.recent(temp, 1)[0], 88.0));
        assert_eq!(restore_from(&mut h, &ring, (DAY + 5000) as f64), 0, "nothing twice");
    }
}
