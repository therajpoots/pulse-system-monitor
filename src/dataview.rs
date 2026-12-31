//! What the page "Data usage" shows for a span of time. The sums of the days are in the memory
//! (`datause::State`); the programs, and the hours of an older day, stand in the file of each day, so a
//! thread of its own reads those.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::datause::{self, Amount, Day, Kind, Network, Plan, State};
use crate::settings::UserSettings;
use crate::sources::front;
use crate::when;

const DAY_S: f64 = 86_400.0;
/// The programs are known by the day only. One that is looked at alone on a single day stands in the bars
/// of so many days up to it.
const AROUND: i64 = 30;
/// Days before today that say what is usual, and how many of them have to be known.
const USUAL: i64 = 30;
const USUAL_LEAST: usize = 3;

// ---- the calendar -------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Span {
    Day,
    Week,
    #[default]
    Thirty,
    /// One of the calendar.
    Month,
    Year,
}

impl Span {
    pub const ALL: [(Span, &'static str, &'static str); 5] = [
        (Span::Day, "Day", "One day by its hours"),
        (Span::Week, "7 days", "A week by its days"),
        (Span::Thirty, "30 days", "By the day"),
        (Span::Month, "Month", "A month of the calendar by its days"),
        (Span::Year, "12 months", "A year by its months"),
    ];

    /// First and last day of the span that lies `back` spans before the present one. The last day can
    /// still be to come.
    pub fn range(self, back: i64, today: i64) -> (i64, i64) {
        let of_days = |length: i64| (today - (back + 1) * length + 1, today - back * length);
        let month = month_of(today);
        match self {
            Span::Day => of_days(1),
            Span::Week => of_days(7),
            Span::Thirty => of_days(30),
            Span::Month => (month_start(month - back), month_start(month - back + 1) - 1),
            Span::Year => (month_start(month - 12 * back - 11), month_start(month - 12 * back + 1) - 1),
        }
    }

    /// How many spans back a day lies.
    pub fn back_to(self, number: i64, today: i64) -> i64 {
        let months = month_of(today) - month_of(number);
        match self {
            Span::Day => today - number,
            Span::Week => (today - number) / 7,
            Span::Thirty => (today - number) / 30,
            Span::Month => months,
            Span::Year => months / 12,
        }
        .max(0)
    }
}

/// Months since the year 0.
fn month_of(number: i64) -> i64 {
    let date = when::civil(number as f64 * DAY_S, 0);
    date.year * 12 + date.month as i64 - 1
}

fn month_start(month: i64) -> i64 {
    when::day_number(when::unix(month.div_euclid(12), month.rem_euclid(12) as u32 + 1, 1, 0.0, 0), 0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Unit {
    Hour,
    #[default]
    Day,
    Month,
}

/// The bars of a chart: what one of them stands for, how many there are, and the day of the first.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Axis {
    pub unit: Unit,
    pub first: i64,
    pub count: usize,
}

impl Axis {
    fn of(span: Span, first: i64, last: i64) -> Axis {
        match span {
            Span::Day => Axis { unit: Unit::Hour, first, count: 24 },
            Span::Year => Axis { unit: Unit::Month, first, count: 12 },
            _ => Axis { unit: Unit::Day, first, count: (last - first + 1).max(1) as usize },
        }
    }

    /// The bars that programs can fill.
    fn of_programs(span: Span, first: i64, last: i64) -> Axis {
        match span {
            Span::Day => Axis { unit: Unit::Day, first: last - AROUND + 1, count: AROUND as usize },
            _ => Axis::of(span, first, last),
        }
    }

    /// The bar a day belongs to; none where the bars are hours.
    pub fn bar(&self, number: i64) -> Option<usize> {
        let at = match self.unit {
            Unit::Hour => return None,
            Unit::Day => number - self.first,
            Unit::Month => month_of(number) - month_of(self.first),
        };
        usize::try_from(at).ok().filter(|at| *at < self.count)
    }

    /// First and last day of a bar.
    pub fn days(&self, bar: usize) -> (i64, i64) {
        match self.unit {
            Unit::Hour => (self.first, self.first),
            Unit::Day => (self.first + bar as i64, self.first + bar as i64),
            Unit::Month => {
                let month = month_of(self.first) + bar as i64;
                (month_start(month), month_start(month + 1) - 1)
            }
        }
    }

    fn last(&self) -> i64 {
        self.days(self.count.saturating_sub(1)).1
    }
}

// ---- the programs -------------------------------------------------------------------------------

/// One program over the whole span.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sum {
    /// The same for all of its versions.
    pub family: String,
    /// The file it was last, or its name in the Store.
    pub id: String,
    pub name: String,
    /// What tells it from others of that name.
    pub note: String,
    pub amount: Amount,
    pub bars: Vec<Amount>,
}

/// What is asked of the files.
#[derive(Clone, Debug, Default, PartialEq)]
struct Question {
    span: Span,
    first: i64,
    last: i64,
    only: Option<String>,
    /// It is not asked for: its numbers are in the memory.
    today: i64,
    /// Changes when another old day has been read.
    past: u64,
}

#[derive(Default)]
struct Answer {
    question: Question,
    programs: HashMap<String, Sum>,
    /// Everything of the days before today by the hour of the day, and how many days that were.
    hours: [Amount; 24],
    days: usize,
}

impl Answer {
    fn to(question: Question) -> Answer {
        let axis = Axis::of_programs(question.span, question.first, question.last);
        let mut answer = Answer { question, ..Answer::default() };
        let asked = answer.question.clone();
        for number in (axis.first..=axis.last()).filter(|number| *number < asked.today) {
            if let Some(day) = datause::read_day(number) {
                add_programs(&mut answer.programs, &day, &asked, axis);
                let before: Amount = answer.hours.iter().copied().sum();
                for (_, used) in day.of(asked.only.as_deref()) {
                    answer.hours.iter_mut().zip(used.hours).for_each(|(sum, hour)| *sum += hour);
                }
                answer.days += usize::from(answer.hours.iter().copied().sum::<Amount>() != before);
            }
        }
        answer
    }

    /// What passes in each hour of a day on average. None after less than two days.
    fn usual_hours(&self) -> Option<Vec<Amount>> {
        let days = self.days as u64;
        (days >= 2).then(|| self.hours.iter().map(|sum| Amount { down: sum.down / days, up: sum.up / days }).collect())
    }

    /// With the programs of today, the busiest first.
    fn with(&self, today: &Day) -> Vec<Sum> {
        let mut all = self.programs.clone();
        add_programs(&mut all, today, &self.question, Axis::of_programs(self.question.span, self.question.first, self.question.last));
        let mut list: Vec<Sum> = all.into_values().filter(|sum| sum.amount.sum() > 0).collect();
        list.sort_by(|a, b| b.amount.sum().cmp(&a.amount.sum()).then_with(|| a.family.cmp(&b.family)));
        list
    }
}

/// The bars can begin before the span; only what lies in it counts for the sum.
fn add_programs(all: &mut HashMap<String, Sum>, day: &Day, asked: &Question, axis: Axis) {
    let Some(bar) = axis.bar(day.number) else { return };
    let counts = (asked.first..=asked.last).contains(&day.number);
    for (_, used) in day.of(asked.only.as_deref()) {
        for (id, amount) in &used.programs {
            let family = datause::family(id);
            let sum = all.entry(family.clone()).or_insert_with(|| Sum { family, bars: vec![Amount::default(); axis.count], ..Sum::default() });
            sum.id.clone_from(id);
            sum.bars[bar] += *amount;
            if counts {
                sum.amount += *amount;
            }
        }
    }
}

// ---- how the programs are called ------------------------------------------------------------------

/// The name a program gives itself stands in its file: a thread opens those.
#[derive(Default)]
struct Names {
    known: HashMap<String, (String, String)>,
    asked: Vec<String>,
    busy: bool,
}

static NAMES: Mutex<Option<Names>> = Mutex::new(None);
/// Changes when more names are known.
static NAMED: AtomicU64 = AtomicU64::new(0);

/// How often more names have become known.
pub fn named() -> u64 {
    NAMED.load(Ordering::Relaxed)
}

/// Name and note: at first after its file, later as it calls itself.
pub fn name(id: &str) -> (String, String) {
    let known = NAMES.lock().ok().and_then(|names| names.as_ref()?.known.get(id).cloned());
    known.unwrap_or_else(|| tidy(datause::name_of(id)))
}

/// A note that only says the name again says nothing.
fn tidy((name, note): (String, String)) -> (String, String) {
    let said = name.to_lowercase().contains(&note.to_lowercase());
    (name, if said { String::new() } else { note })
}

fn title(id: &str) -> (String, String) {
    if !id.contains(['\\', '/']) {
        return tidy(datause::name_of(id));
    }
    // Windows tells it in small letters; the file knows the large ones
    let file = std::fs::canonicalize(id).ok().map(|real| real.display().to_string());
    let file = file.as_deref().map(|real| real.strip_prefix(r"\\?\").unwrap_or(real)).filter(|real| real.eq_ignore_ascii_case(id)).unwrap_or(id);
    let (stem, note) = datause::name_of(file);
    if stem.eq_ignore_ascii_case("svchost") {
        return ("Windows services".to_owned(), "updates and others".to_owned());
    }
    let own = front::title(&stem, file);
    // "The curl executable" says no more than its file
    let own = if own.to_lowercase().contains("executable") { stem } else { own };
    tidy((own, note))
}

/// Has a thread find out how these programs call themselves.
pub fn look_up(ids: impl Iterator<Item = String>) {
    let Ok(mut guard) = NAMES.lock() else { return };
    let names = guard.get_or_insert_with(Names::default);
    let new: Vec<String> = ids.filter(|id| !names.known.contains_key(id) && !names.asked.contains(id)).collect();
    names.asked.extend(new);
    if names.busy || names.asked.is_empty() {
        return;
    }
    names.busy = std::thread::Builder::new().name("program names".to_owned()).spawn(follow_names).is_ok();
}

fn follow_names() {
    loop {
        let asked = {
            let Ok(mut guard) = NAMES.lock() else { return };
            let names = guard.get_or_insert_with(Names::default);
            if names.asked.is_empty() {
                names.busy = false;
                return;
            }
            std::mem::take(&mut names.asked)
        };
        // the busiest stand in front, so they are right first
        for few in asked.chunks(25) {
            let found: Vec<(String, (String, String))> = few.iter().map(|id| (id.clone(), title(id))).collect();
            if let Ok(mut guard) = NAMES.lock() {
                guard.get_or_insert_with(Names::default).known.extend(found);
            }
            NAMED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

// ---- everything about the span --------------------------------------------------------------------

/// A line of "So far".
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub words: String,
    pub amount: Amount,
    /// The span it can be looked at in.
    pub leads: Option<(Span, i64)>,
}

/// What changes with every second.
#[derive(Clone, Debug, Default)]
pub struct Sums {
    pub axis: Axis,
    pub bars: Vec<Amount>,
    pub total: Amount,
    /// Days of the span that had any traffic.
    pub days: usize,
    pub networks: Vec<(String, Kind, Amount)>,
    pub today: Amount,
    /// Bytes of a usual day.
    pub usual: Option<u64>,
    /// The day of the span with the most and the one with the least (of the last weeks, when the span is a
    /// single day), and the one with the most ever.
    pub most: Option<(i64, u64)>,
    pub least: Option<(i64, u64)>,
    pub record: Option<(i64, u64)>,
    pub so_far: Vec<Row>,
    pub plan: Option<Plan>,
    /// The networks as the system knows them now.
    pub known: Vec<Network>,
    /// All networks there ever was anything from.
    pub ever: Vec<(String, Kind)>,
    pub reading: Option<(usize, usize)>,
    /// Pulse counts by itself.
    pub own: bool,
    /// Nothing is known of the programs.
    pub silent: bool,
    pub oldest: Option<i64>,
}

/// The start of the PC, and the day of it when that is not today.
#[derive(Default)]
struct Start {
    at: f64,
    day: Option<Day>,
    /// The day that was read, and what was known of the past then.
    read: Option<(i64, u64)>,
}

impl Start {
    fn follow(&mut self, now: f64, offset: i64, today: i64, past: u64) {
        let at = now - crate::sources::win::uptime_seconds();
        // the clock of the PC is set now and then
        if (at - self.at).abs() > 90.0 {
            *self = Start { at, ..Start::default() };
        }
        let number = when::day_number(self.at, offset);
        if number != today && self.day.is_none() && self.read != Some((number, past)) {
            self.read = Some((number, past));
            self.day = datause::read_day(number);
        }
    }
}

impl Sums {
    fn of(state: &State, asked: &Question, axis: Axis, day: Option<&Day>, set: &UserSettings, start: &Start, offset: i64) -> Sums {
        let today = asked.today;
        let only = asked.only.as_deref();
        let counts = |name: &str| only.is_none_or(|only| only == name);
        let mut sums = Sums {
            axis,
            bars: vec![Amount::default(); axis.count],
            today: state.between(today, today, &counts),
            plan: Plan::of(set, state, today),
            known: state.networks.clone(),
            reading: state.reading,
            own: state.own,
            silent: state.own || state.silent,
            oldest: state.oldest(),
            ..Sums::default()
        };
        // the hours come from the one day
        if axis.unit == Unit::Hour {
            let shown = if axis.first == today { Some(&state.today) } else { day.filter(|day| day.number == axis.first) };
            for (_, used) in shown.into_iter().flat_map(|day| day.of(only)) {
                sums.bars.iter_mut().zip(used.hours).for_each(|(bar, hour)| *bar += hour);
            }
        }
        let mut networks: HashMap<&str, (Kind, Amount)> = HashMap::new();
        let mut ever: HashMap<&str, Kind> = HashMap::new();
        let now = state.today.past(false);
        let days = state.days.iter().filter(|(number, _)| **number != today).map(|(number, past)| (*number, past)).chain([(today, &now)]);
        for (number, past) in days {
            let of_day = past.total(only);
            if let Some(bar) = axis.bar(number) {
                sums.bars[bar] += of_day;
            }
            let inside = (asked.first..=asked.last).contains(&number);
            // beside a single day stand the records of the weeks up to it
            let compared = inside || asked.span == Span::Day && (asked.last - AROUND + 1..=asked.last).contains(&number);
            for (name, (kind, amount)) in &past.networks {
                ever.insert(name, *kind);
                if inside {
                    let sum = networks.entry(name).or_insert((*kind, Amount::default()));
                    sum.1 += *amount;
                }
            }
            let bytes = of_day.sum();
            let more = |than: Option<(i64, u64)>| than.is_none_or(|(_, most)| bytes > most);
            if inside {
                sums.total += of_day;
                sums.days += usize::from(bytes > 0);
            }
            if bytes == 0 {
                continue;
            }
            if more(sums.record) {
                sums.record = Some((number, bytes));
            }
            // a day that is not over yet is no quiet one
            if compared && more(sums.most) {
                sums.most = Some((number, bytes));
            }
            if compared && number != today && sums.least.is_none_or(|(_, least)| bytes < least) {
                sums.least = Some((number, bytes));
            }
        }
        sums.networks = networks.into_iter().map(|(name, (kind, amount))| (name.to_owned(), kind, amount)).filter(|(.., amount)| amount.sum() > 0).collect();
        sums.networks.sort_by(|a, b| b.2.sum().cmp(&a.2.sum()).then_with(|| a.0.cmp(&b.0)));
        sums.ever = ever.into_iter().map(|(name, kind)| (name.to_owned(), kind)).collect();
        sums.ever.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));

        let before: Vec<u64> = state.days.range(today - USUAL..today).map(|(_, past)| past.total(only).sum()).filter(|bytes| *bytes > 0).collect();
        sums.usual = (before.len() >= USUAL_LEAST).then(|| before.iter().sum::<u64>() / before.len() as u64);
        sums.so_far = so_far(state, today, &counts, since_start(state, start, today, only, offset));
        sums
    }
}

fn so_far(state: &State, today: i64, counts: &dyn Fn(&str) -> bool, start: Option<Amount>) -> Vec<Row> {
    let month = Span::Month.range(0, today).0;
    let last_month = Span::Month.range(1, today);
    let row = |words: &str, first: i64, last: i64, span: Span, back: i64| Row { words: words.to_owned(), amount: state.between(first, last, counts), leads: Some((span, back)) };
    let mut rows = vec![
        row("Today", today, today, Span::Day, 0),
        row("Yesterday", today - 1, today - 1, Span::Day, 1),
        row("Last 7 days", today - 6, today, Span::Week, 0),
        row("Last 30 days", today - 29, today, Span::Thirty, 0),
        row("This month", month, today, Span::Month, 0),
        row("Last month", last_month.0, last_month.1, Span::Month, 1),
    ];
    if let Some(oldest) = state.oldest().filter(|oldest| *oldest < today - 29) {
        let words = if today - oldest < 300 { when::day(oldest as f64 * DAY_S, 0) } else { when::friendly(oldest as f64 * DAY_S, today as f64 * DAY_S, 0) };
        rows.push(row(&format!("All since {words}"), oldest, today, Span::Year, 0));
    }
    if let Some(amount) = start {
        rows.push(Row { words: "Since the start of the PC".to_owned(), amount, leads: None });
    }
    rows
}

/// What was used since the PC is on, by full hours.
fn since_start(state: &State, start: &Start, today: i64, only: Option<&str>, offset: i64) -> Option<Amount> {
    let number = when::day_number(start.at, offset);
    let hour = when::civil(start.at, offset).hour as usize;
    let day = if number == today { &state.today } else { start.day.as_ref()? };
    let on_that_day: Amount = day.of(only).flat_map(|(_, used)| used.hours[hour..].iter().copied()).sum();
    if number == today {
        return Some(on_that_day);
    }
    let counts = |name: &str| only.is_none_or(|only| only == name);
    let mut sum = on_that_day;
    sum += state.between(number + 1, today, &counts);
    Some(sum)
}

// ---- what the page keeps between two frames ---------------------------------------------------------

#[derive(Default)]
pub struct View {
    pub span: Span,
    /// How many spans back.
    pub back: i64,
    /// Only this network counts.
    pub only: Option<String>,
    /// The program that is looked at alone, by its family.
    pub chosen: Option<String>,
    pub sums: Sums,
    /// The busiest first.
    pub programs: Vec<Sum>,
    /// What passes in each hour of a day on average.
    pub hours: Option<Vec<Amount>>,
    asked: Option<Question>,
    /// The files are being read at this moment.
    pub busy: bool,
    slot: Arc<Mutex<Option<Answer>>>,
    answer: Option<Answer>,
    /// An older day that is looked at by its hours, and what was known of the past when it was read.
    day: Option<(Day, u64)>,
    start: Start,
    summed: Option<(u64, Question, Axis)>,
    listed: Option<(u64, u64, Question)>,
}

impl View {
    pub fn range(&self, today: i64) -> (i64, i64) {
        self.span.range(self.back, today)
    }

    /// Some of its days have not been read yet, so the programs are not complete. The latest come first.
    pub fn incomplete(&self, today: i64) -> bool {
        self.sums.reading.is_some_and(|(done, _)| self.range(today).0 < today - done as i64)
    }

    pub fn alone(&self) -> Option<&Sum> {
        let family = self.chosen.as_ref()?;
        self.programs.iter().find(|sum| sum.family == *family)
    }

    pub fn go(&mut self, span: Span, back: i64) {
        (self.span, self.back) = (span, back.max(0));
    }

    /// Brings everything up to date. Costs nothing between two readings.
    pub fn follow(&mut self, ctx: &egui::Context, set: &UserSettings, seq: u64, t_unix: f64, offset: i64) {
        let today = when::day_number(t_unix, offset);
        let state = datause::hub();
        // while the record of the last weeks is being read, the lists follow it every few seconds
        let past = if state.reading.is_some() { state.past / 8 } else { state.past };
        let (first, last) = self.range(today);
        let question = Question { span: self.span, first, last, only: self.only.clone(), today, past };

        if let Some(answer) = self.slot.lock().ok().and_then(|mut slot| slot.take()) {
            self.busy = false;
            self.hours = answer.usual_hours();
            self.answer = Some(answer);
        }
        if self.asked.as_ref() != Some(&question) && !self.busy {
            self.asked = Some(question.clone());
            let (slot, ctx, question) = (self.slot.clone(), ctx.clone(), question.clone());
            let read = move || {
                let answer = Answer::to(question);
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some(answer);
                }
                ctx.request_repaint();
            };
            self.busy = std::thread::Builder::new().name("days of data".to_owned()).spawn(read).is_ok();
        }

        self.start.follow(t_unix, offset, today, past);
        // a single small file, so its hours are there at once
        if self.span == Span::Day && first != today && self.day.as_ref().is_none_or(|(day, known)| (day.number, *known) != (first, past)) {
            self.day = Some((datause::read_day(first).unwrap_or(Day::new(first)), past));
        }

        let axis = if self.chosen.is_some() { Axis::of_programs(self.span, first, last) } else { Axis::of(self.span, first, last) };
        let key = (seq, question.clone(), axis);
        if self.summed.as_ref() != Some(&key) || self.listed.as_ref().is_none_or(|(version, ..)| *version != state.version) {
            self.sums = Sums::of(&state, &question, axis, self.day.as_ref().map(|(day, _)| day), set, &self.start, offset);
            self.summed = Some(key);
        }

        let named = NAMED.load(Ordering::Relaxed);
        if let Some(answer) = &self.answer {
            let key = (state.version, named, answer.question.clone());
            if self.listed.as_ref() != Some(&key) {
                self.programs = answer.with(&state.today);
                drop(state);
                for sum in &mut self.programs {
                    (sum.name, sum.note) = name(&sum.id);
                }
                look_up(self.programs.iter().map(|sum| sum.id.clone()));
                self.listed = Some(key);
                let there: HashSet<&str> = self.programs.iter().map(|sum| sum.family.as_str()).collect();
                if self.asked.as_ref() == Some(&answer.question) && self.chosen.as_ref().is_some_and(|family| !there.contains(family.as_str())) {
                    self.chosen = None;
                }
            }
        }
    }

    /// Everything of the span as a table: a line for every day, network and program.
    pub fn table(&self, today: i64) -> impl FnOnce() -> String + Send + 'static {
        let (first, last) = self.range(today);
        let only = self.only.clone();
        move || {
            let mut out = "day,network,kind,program,file,down_bytes,up_bytes\n".to_owned();
            for number in first..=last.min(today) {
                let day = if number == today { datause::hub().today.clone() } else { datause::read_day(number).unwrap_or(Day::new(number)) };
                let date = when::date(number as f64 * DAY_S, 0);
                for (network, used) in day.of(only.as_deref()) {
                    let head = format!("{date},{},{}", crate::report::csv(network), used.kind.words());
                    let total = used.total();
                    out += &format!("{head},(all programs),,{},{}\n", total.down, total.up);
                    for (id, amount) in &used.programs {
                        out += &format!("{head},{},{},{},{}\n", crate::report::csv(&name(id).0), crate::report::csv(id), amount.down, amount.up);
                    }
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datause::Used;

    const MB: u64 = 1_000_000;

    fn amount(down: u64, up: u64) -> Amount {
        Amount { down: down * MB, up: up * MB }
    }

    fn number(date: &str) -> i64 {
        when::day_number(when::parse_utc(date).unwrap(), 0)
    }

    fn date(number: i64) -> String {
        when::date(number as f64 * DAY_S, 0)
    }

    fn day(number: i64, network: &str, hour: usize, programs: &[(&str, Amount)]) -> Day {
        let mut used = Used { programs: programs.iter().map(|(id, amount)| ((*id).to_owned(), *amount)).collect(), ..Used::default() };
        used.hours[hour] = programs.iter().map(|(_, amount)| *amount).sum();
        let mut day = Day::new(number);
        day.networks.insert(network.to_owned(), used);
        day
    }

    #[test]
    fn spans_of_the_calendar() {
        let today = number("2026-12-31");
        let of = |span: Span, back: i64| {
            let (first, last) = span.range(back, today);
            (date(first), date(last))
        };
        let expect = |first: &str, last: &str| (first.to_owned(), last.to_owned());
        assert_eq!(of(Span::Day, 1), expect("2026-12-30", "2026-12-30"));
        assert_eq!(of(Span::Week, 0), expect("2026-12-25", "2026-12-31"));
        assert_eq!(of(Span::Week, 1), expect("2026-12-18", "2026-12-24"));
        assert_eq!(of(Span::Thirty, 0), expect("2026-12-02", "2026-12-31"));
        assert_eq!(of(Span::Month, 0), expect("2026-12-01", "2026-12-31"));
        assert_eq!(of(Span::Month, 10), expect("2026-02-01", "2026-02-28"));
        assert_eq!(of(Span::Year, 0), expect("2026-01-01", "2026-12-31"));
        assert_eq!(Span::Year.range(1, number("2027-03-05")), (number("2025-04-01"), number("2026-03-31")));
        // a click on a bar finds the way back to it
        for span in [Span::Day, Span::Week, Span::Thirty, Span::Month, Span::Year] {
            for back in [0, 1, 5] {
                let (first, last) = span.range(back, today);
                assert_eq!((span.back_to(first, today), span.back_to(last.min(today), today)), (back, back), "{span:?}");
            }
        }
    }

    #[test]
    fn bars_know_their_days() {
        let (first, last) = Span::Year.range(0, number("2026-12-31"));
        let year = Axis::of(Span::Year, first, last);
        assert_eq!((year.bar(number("2026-02-28")), year.bar(number("2025-12-31")), year.bar(number("2027-01-01"))), (Some(1), None, None));
        assert_eq!((date(year.days(1).0), date(year.days(1).1)), ("2026-02-01".to_owned(), "2026-02-28".to_owned()));
        assert_eq!(year.last(), last);

        let alone = Axis::of_programs(Span::Day, 1000, 1000);
        assert_eq!((alone.unit, alone.count, alone.bar(1000), alone.bar(971), alone.bar(970)), (Unit::Day, 30, Some(29), Some(0), None));
        assert_eq!(Axis::of(Span::Day, 1000, 1000).bar(1000), None);
    }

    #[test]
    fn programs_add_up_over_versions_and_networks() {
        let asked = Question { span: Span::Day, first: 1000, last: 1000, only: None, today: 1000, past: 0 };
        let axis = Axis::of_programs(asked.span, asked.first, asked.last);
        let mut answer = Answer { question: asked.clone(), ..Answer::default() };
        let old = day(999, "Home", 8, &[(r"C:\Discord\app-1.0.1\Discord.exe", amount(5, 1)), (r"C:\a.exe", amount(1, 1))]);
        add_programs(&mut answer.programs, &old, &asked, axis);
        let mut now = day(1000, "Home", 9, &[(r"C:\Discord\app-1.0.2\Discord.exe", amount(7, 2))]);
        now.networks.insert("Phone".to_owned(), day(1000, "", 9, &[(r"C:\Discord\app-1.0.2\Discord.exe", amount(1, 0)), ("", amount(20, 0))]).networks.remove("").unwrap());
        let list = answer.with(&now);
        // yesterday's other program is not in the list of today
        assert_eq!(list.iter().map(|sum| (sum.id.as_str(), sum.amount)).collect::<Vec<_>>(), [("", amount(20, 0)), (r"C:\Discord\app-1.0.2\Discord.exe", amount(8, 2))]);
        assert_eq!((list[1].bars[28], list[1].bars[29]), (amount(5, 1), amount(8, 2)));

        let home = Question { only: Some("Home".to_owned()), ..asked };
        let mut only = Answer { question: home.clone(), ..Answer::default() };
        add_programs(&mut only.programs, &old, &home, axis);
        assert_eq!(only.with(&now)[0].amount, amount(7, 2));
    }

    #[test]
    fn sums_of_a_week() {
        let mut state = State::default();
        let today = number("2026-12-31");
        for back in 1..=40 {
            let one = day(today - back, if back == 3 { "Phone" } else { "Home" }, 10, &[("a", amount(100, 10))]);
            state.days.insert(today - back, one.past(true));
        }
        state.today = day(today, "Home", 1, &[("a", amount(50, 5))]);
        let asked = |span: Span, only: Option<&str>| {
            let (first, last) = span.range(0, today);
            Question { span, first, last, only: only.map(str::to_owned), today, past: 0 }
        };
        let set = UserSettings::default();
        let midnight = today as f64 * DAY_S;
        let start = Start { at: midnight + 1.5 * 3600.0, ..Start::default() };
        let of = |question: &Question| Sums::of(&state, question, Axis::of(question.span, question.first, question.last), None, &set, &start, 0);

        let week = of(&asked(Span::Week, None));
        assert_eq!((week.bars.len(), week.bars[6], week.bars[5], week.total, week.days), (7, amount(50, 5), amount(100, 10), amount(650, 65), 7));
        assert_eq!(week.networks.iter().map(|(name, _, amount)| (name.as_str(), *amount)).collect::<Vec<_>>(), [("Home", amount(550, 55)), ("Phone", amount(100, 10))]);
        assert_eq!((week.usual, week.today), (Some(110 * MB), amount(50, 5)));
        // the first of the days that are alike; today is not over yet
        assert_eq!((week.most, week.least, week.record), (Some((today - 6, 110 * MB)), Some((today - 6, 110 * MB)), Some((today - 40, 110 * MB))));
        let words: Vec<(&str, u64)> = week.so_far.iter().map(|row| (row.words.as_str(), row.amount.down / MB)).collect();
        assert_eq!(words[..6], [("Today", 50), ("Yesterday", 100), ("Last 7 days", 650), ("Last 30 days", 2950), ("This month", 3050), ("Last month", 1000)]);
        assert_eq!(words[6..], [("All since 21 Nov", 4050), ("Since the start of the PC", 50)]);

        let phone = of(&asked(Span::Week, Some("Phone")));
        assert_eq!((phone.total, phone.days, phone.networks.len(), phone.today), (amount(100, 10), 1, 2, Amount::default()));
        let hours = of(&asked(Span::Day, None));
        assert_eq!((hours.bars.len(), hours.bars[1], hours.total), (24, amount(50, 5), amount(50, 5)));
    }

    #[test]
    fn since_the_start_of_the_pc() {
        let mut state = State::default();
        state.days.insert(999, day(999, "Home", 20, &[("a", amount(9, 9))]).past(true));
        state.today = day(1000, "Home", 1, &[("a", amount(5, 5))]);
        // switched on at 20:30 two days ago
        let mut first = day(998, "Home", 19, &[("a", amount(100, 0))]);
        first.networks.get_mut("Home").unwrap().hours[21] = amount(3, 0);
        let start = Start { at: 998.0 * DAY_S + 20.5 * 3600.0, day: Some(first), read: None };
        assert_eq!(since_start(&state, &start, 1000, None, 0), Some(amount(17, 14)));
        assert_eq!(since_start(&state, &Start { day: None, ..start }, 1000, None, 0), None);
    }
}
