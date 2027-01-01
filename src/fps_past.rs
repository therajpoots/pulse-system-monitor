//! The history of the games on the FPS page: every session with its curve, its lows and what the PC did
//! meanwhile, the days in one graph, and two sessions next to each other.

use std::cmp::Ordering;
use std::sync::Arc;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::brand;
use crate::dashboard::panel;
use crate::engine;
use crate::finder::{self, Finder};
use crate::fpsruns::{self, Session};
use crate::framestats::Minute;
use crate::icons::Icon;
use crate::plot::{Across, Line, Plot};
use crate::shell::notice;
use crate::table::{numbers, words, Clicks, Column, Sort, Table, NOTHING};
use crate::tabs::{TabCtx, TabState};
use crate::tabs_fps::{milliseconds, plain_name, rate, spread, GAP, SIDE_BY_SIDE};
use crate::tabs_processes::nothing_to_show;
use crate::tabs_training::{compare_rows, Row};
use crate::theme::*;
use crate::widgets::*;
use crate::{appicon, when};

/// Second session of a comparison.
const OTHER: Color32 = ORANGE;
const LINE: f32 = 24.0;
/// Seconds a message about a saved file stays.
const SAID_S: f64 = 10.0;

#[derive(Default)]
pub struct View {
    /// The game whose sessions are listed; None = all.
    game: Option<String>,
    /// The session that is shown, and the second one of a comparison.
    open: Option<u64>,
    against: Option<u64>,
    /// The next click in the list chooses the second session.
    picking: bool,
    sort: Option<Sort>,
    note: (u64, String),
    delete: Option<u64>,
    said: Option<(bool, String, f64)>,
}

/// The sessions as they are now.
struct Data {
    past: Arc<Vec<Session>>,
    running: Vec<Session>,
}

impl Data {
    /// Read once per second while somebody looks.
    fn now(ui: &Ui) -> Arc<Data> {
        kept(ui, "fps_sessions", 0.95, || {
            let (past, running) = engine::get().map(|services| fpsruns::all(&services.fps)).unwrap_or_default();
            Arc::new(Data { past, running })
        })
    }

    /// The newest first, the running ones before them.
    fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.running.iter().chain(self.past.iter().rev())
    }

    fn runs(&self, session: &Session) -> bool {
        self.running.iter().any(|other| other.id == session.id)
    }
}

/// All sessions of one game.
struct Game<'a> {
    program: &'a str,
    path: &'a str,
    /// The newest first.
    sessions: Vec<&'a Session>,
    played_s: f64,
    /// Over all of its frames.
    average: Option<f32>,
}

/// The most played first.
fn games(data: &Data) -> Vec<Game<'_>> {
    let mut found: Vec<Game> = Vec::new();
    for session in data.sessions() {
        match found.iter_mut().find(|game| game.program == session.program) {
            Some(game) => game.sessions.push(session),
            None => found.push(Game { program: &session.program, path: &session.path, sessions: vec![session], played_s: 0.0, average: None }),
        }
    }
    for game in &mut found {
        game.played_s = game.sessions.iter().map(|session| session.played_s).sum();
        let frames: u64 = game.sessions.iter().map(|session| session.frames).sum();
        game.average = (game.played_s > 0.0).then(|| (frames as f64 / game.played_s) as f32);
        game.path = game.sessions.iter().map(|session| session.path.as_str()).find(|path| !path.is_empty()).unwrap_or("");
    }
    found.sort_by(|a, b| b.played_s.total_cmp(&a.played_s));
    found
}

/// Whether there is anything to look at for this program, or at all.
pub fn has(ui: &Ui, program: Option<&str>) -> bool {
    let data = Data::now(ui);
    let found = data.sessions().any(|session| program.is_none_or(|name| session.program == name));
    found
}

impl View {
    /// Shows the sessions of one game.
    pub fn look_at(&mut self, program: &str) {
        *self = View { game: Some(program.to_owned()), ..View::default() };
    }
}

/// "14 sessions of 2 games, 17 h 20 min of play."
pub fn sentence(ui: &Ui) -> String {
    let data = Data::now(ui);
    let games = games(&data);
    let sessions: usize = games.iter().map(|game| game.sessions.len()).sum();
    let played: f64 = games.iter().map(|game| game.played_s).sum();
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    match sessions {
        0 => "Every game that is played for more than a minute gets an entry here.".to_owned(),
        n => format!("{} of {}, {} of play. Click a session to see how it went, or two to compare them.", count(n, "session"), count(games.len(), "game"), fmt_duration(played)),
    }
}

/// What can be done with all sessions, in the head of the page.
pub fn tools(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View) {
    let on = state.settings.fps_log;
    let tip = "Writes down every session while the frame rate is measured. Off: nothing new is added; what is there stays.";
    let (icon, words, color) = if on { (Icon::Check, "Recording is on", GREEN) } else { (Icon::Pause, "Recording is off", AMBER) };
    if ghost_button(ui, Some(icon), words, color).on_hover_text(tip).clicked() {
        state.settings.fps_log = !on;
        state.actions.settings_changed = true;
    }
    let data = Data::now(ui);
    let listed: Vec<&Session> = data.sessions().filter(|session| view.game.as_ref().is_none_or(|game| session.program == *game)).collect();
    if listed.is_empty() {
        return;
    }
    let now = cx.snap.t_unix;
    if ghost_button(ui, Some(Icon::Doc), "Save as CSV", TEXT()).on_hover_text("The listed sessions as a table for Excel. The folder opens afterwards.").clicked() {
        let table = fpsruns::csv(&listed, cx.utc_offset);
        view.said = Some(match crate::report::save_table("fps", &table, cx.utc_offset) {
            Ok(path) => {
                crate::sources::win::show_in_folder(&path);
                (true, format!("Saved as {}", path.file_name().unwrap_or_default().to_string_lossy()), now)
            }
            Err(error) => (false, format!("Not saved: {error}"), now),
        });
    }
    if let Some((worked, words, _)) = view.said.as_ref().filter(|(_, _, since)| now - since < SAID_S) {
        ui.label(RichText::new(words).size(10.5).color(if *worked { GREEN } else { RED }));
    }
}

/// The page below its head.
pub fn page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, height: f32) {
    let data = Data::now(ui);
    let games = games(&data);
    let width = ui.available_width();
    if games.is_empty() {
        let (area, _) = ui.allocate_exact_size(vec2(width, height.max(260.0)), Sense::hover());
        panel(ui, area, "SESSIONS", None, |ui| {
            let words = if !state.settings.fps_log {
                "The recording is switched off. Switch it on, and every game you play is written down."
            } else if cx.snap.fps.running {
                "Play something: after one minute it shows up here, with its frame rate, its lows, temperatures and the curve of the whole session. Videos and browsers are left out unless you watch them."
            } else {
                "Switch the measurement on (under \"Now\") and play: every session is kept, with its frame rate, its lows, temperatures and its curve."
            };
            nothing_to_show(ui, Icon::Clock, "No session yet", words);
        });
        return;
    }
    if view.game.as_ref().is_some_and(|name| !games.iter().any(|game| game.program == *name)) {
        view.game = None;
    }
    let mut listed: Vec<&Session> = match &view.game {
        Some(name) => games.iter().find(|game| game.program == *name).map(|game| game.sessions.clone()).unwrap_or_default(),
        None => data.sessions().collect(),
    };
    listed.sort_by(|a, b| compare(a, b, view.sort));
    let find = |id: Option<u64>| id.and_then(|id| data.sessions().find(|session| session.id == id));
    let shown = find(view.open).filter(|session| listed.iter().any(|other| other.id == session.id)).or_else(|| listed.iter().copied().max_by(|a, b| a.started.total_cmp(&b.started)));
    let Some(shown) = shown else { return };
    let against = find(view.against).filter(|other| other.id != shown.id);

    let (above, days, list, about);
    let games_high = LINE * (games.len() as f32 + 1.0 + f32::from(games.len() > 1)) + 40.0;
    if width >= SIDE_BY_SIDE {
        let least = if cx.fit { 0.0 } else { 660.0 };
        let (area, _) = ui.allocate_exact_size(vec2(width, height.max(least)), Sense::hover());
        let details = (width * 0.42).clamp(400.0, 680.0);
        let left = area.with_max_x(area.right() - details - GAP);
        let room = left.height() - 2.0 * GAP;
        above = left.with_max_y(left.top() + games_high.min(room * 0.30));
        let sessions = (LINE * (listed.len() as f32 + 1.0) + 47.0).clamp(room * 0.28, room * 0.45);
        list = left.with_min_y(left.bottom() - sessions);
        days = Rect::from_min_max(pos2(left.left(), above.bottom() + GAP), pos2(left.right(), list.top() - GAP));
        about = area.with_min_x(left.right() + GAP);
    } else {
        let heights = [games_high.min(190.0), 210.0, (LINE * (listed.len() as f32 + 1.0) + 47.0).min(300.0), 720.0];
        let (area, _) = ui.allocate_exact_size(vec2(width, heights.iter().sum::<f32>() + 3.0 * GAP), Sense::hover());
        let mut top = area.top();
        let [a, b, c, d] = heights.map(|high| {
            let part = Rect::from_min_size(pos2(area.left(), top), vec2(width, high));
            top += high + GAP;
            part
        });
        (above, days, list, about) = (a, b, c, d);
    }

    panel(ui, above, "GAMES", None, |ui| game_list(ui, view, &games));
    let words = view.game.as_deref().map_or("average of every session", plain_name).to_owned();
    panel(ui, days, "OVER TIME", Some(&words), |ui| over_time(ui, cx, view, &games, &listed, shown));
    let note = if view.picking { "click the session to compare with".to_owned() } else { listed.len().to_string() };
    let mut clicked = None;
    panel(ui, list, "SESSIONS", Some(&note), |ui| clicked = session_list(ui, cx, view, &data, &listed, shown, against));
    if let Some(id) = clicked {
        if view.picking && id != shown.id {
            (view.open, view.against, view.picking) = (Some(shown.id), Some(id), false);
        } else {
            (view.open, view.against, view.picking) = (Some(id), None, false);
        }
        view.delete = None;
    }
    match against {
        Some(other) => {
            let (a, b) = if shown.started <= other.started { (shown, other) } else { (other, shown) };
            panel(ui, about, "TWO SESSIONS", Some("change from the older to the newer"), |ui| comparison(ui, cx, a, b, view));
        }
        None => {
            let span = format!("{} to {}", when::friendly(shown.started, cx.snap.t_unix, cx.utc_offset), when::time(shown.ended, cx.utc_offset));
            panel(ui, about, "SESSION", Some(&span), |ui| details(ui, cx, state, view, &data, shown));
        }
    }
}

const GAMES: [Column; 6] = [
    words("Game", 0.0, 0, "The programs in the history, the most played first."),
    numbers("Sessions", 60.0, 3, "How often it was played for more than a minute."),
    numbers("Played", 72.0, 1, "All sessions together, without the time it was minimised."),
    numbers("Average", 62.0, 0, "Frames per second over all sessions."),
    numbers("1 % low", 60.0, 2, "The rate that 99 % of the frames of the last session reached."),
    words("Trend", 86.0, 4, "The average of every session, the newest on the right."),
];

fn game_list(ui: &mut Ui, view: &mut View, games: &[Game]) {
    let height = ui.available_height();
    finder::over(ui, "fps_games", "Search a game", games.len(), height, |ui, find, height| {
        let mut left: Vec<&Game> = games.iter().collect();
        if find.sift(ui, &mut left, |find, game| find.finds_program(plain_name(game.program), game.path, &[game.program])) {
            game_lines(ui, view, &left, find, height);
        }
    });
}

fn game_lines(ui: &mut Ui, view: &mut View, games: &[&Game], find: &Finder, height: f32) {
    // with several games the first line stands for all of them
    let all = usize::from(games.len() > 1 && !find.is_on());
    let table = Table { clicks: Clicks::Choose, row: LINE, rest: 120.0, least: 380.0, jump: find.jump(), ..Table::new("fps_games", &GAMES, height) };
    let answer = table.show(ui, games.len() + all, &mut |line, pen| {
        if line < all {
            pen.about("all games", view.game.is_none());
            pen.name("All games", "");
            pen.number(&games.iter().map(|game| game.sessions.len()).sum::<usize>().to_string());
            pen.number(&fmt_duration(games.iter().map(|game| game.played_s).sum()));
            return;
        }
        let game = games[line - all];
        pen.about(game.program, view.game.as_deref() == Some(game.program));
        pen.file(game.path, plain_name(game.program), "");
        pen.number(&game.sessions.len().to_string());
        pen.number(&fmt_duration(game.played_s));
        pen.colored_number(&game.average.map_or(NOTHING.to_owned(), rate), GREEN);
        pen.number(&game.sessions.first().and_then(|session| session.low_1pct()).map_or(NOTHING.to_owned(), rate));
        if let Some(cell) = pen.cell() {
            let values: Vec<f32> = game.sessions.iter().rev().filter_map(|session| session.average()).collect();
            let top = values.iter().copied().fold(1.0, f32::max) * 1.12;
            let painter = pen.ui.painter().with_clip_rect(cell.intersect(pen.ui.clip_rect()));
            sparkline_in(&painter, cell.shrink2(vec2(7.0, 4.0)), &values, top, GREEN, values.len(), false);
        }
    });
    if let Some(line) = answer.clicked.or(find.first()) {
        let game = line.checked_sub(all).and_then(|at| games.get(at)).map(|game| game.program.to_owned());
        if view.game != game {
            *view = View { game, sort: view.sort, ..View::default() };
        }
    }
}

/// One point for every session: the average and the lows of one game, or the averages of several.
fn over_time(ui: &mut Ui, cx: &TabCtx, view: &mut View, games: &[Game], listed: &[&Session], shown: &Session) {
    let mut lines = Vec::new();
    let points = |sessions: &[&Session], value: &dyn Fn(&Session) -> Option<f32>| -> Vec<(f64, f64)> {
        let mut points: Vec<(f64, f64)> = sessions.iter().filter_map(|session| Some((session.started, f64::from(value(session)?)))).collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points
    };
    if view.game.is_some() || games.len() == 1 {
        lines.push(Line::new("Average", GREEN, points(listed, &|session| session.average()), "fps").decimals(0).dots());
        lines.push(Line::new("1 % low", AMBER, points(listed, &|session| session.low_1pct()), "fps").decimals(0).dots());
        lines.push(Line::new("0.1 % low", RED, points(listed, &|session| session.low_01pct()), "fps").decimals(0).dots());
    } else {
        for (game, color) in games.iter().zip([GREEN, BLUE, ORANGE, PURPLE, CYAN]) {
            lines.push(Line::new(plain_name(game.program), color, points(&game.sessions, &|session| session.average()), "fps").decimals(0).dots());
        }
    }
    let first = listed.iter().map(|session| session.started).fold(f64::INFINITY, f64::min);
    let last = listed.iter().map(|session| session.started).fold(0.0, f64::max);
    // with a little room at both ends, and at least a day
    let edge = ((last - first) * 0.03).max(if last - first < 43_200.0 { 43_200.0 } else { 0.0 });
    let height = ui.available_height();
    let plot = Plot {
        across: Across::Time { utc_offset: cx.utc_offset },
        height: if height.is_finite() && height < 1.0e4 { height.max(70.0) } else { 220.0 },
        x_range: Some((first - edge, last + edge)),
        marks: vec![(shown.started, accent(), "the session that is shown".to_owned())],
        ..Plot::default()
    };
    let area = plot.show(ui, Id::new("fps_over_time"), &lines);
    // a click on a point opens its session
    let response = named(ui.interact(area, Id::new("fps_over_time_click"), Sense::click()), "Sessions over time");
    if let Some(at) = response.interact_pointer_pos().filter(|_| response.clicked()) {
        let wanted = first - edge + f64::from((at.x - area.left()) / area.width().max(1.0)) * (last - first + 2.0 * edge);
        let nearest = listed.iter().min_by(|a, b| (a.started - wanted).abs().total_cmp(&(b.started - wanted).abs()));
        if let Some(session) = nearest {
            (view.open, view.against, view.picking) = (Some(session.id), None, false);
        }
    }
}

const SESSIONS: [Column; 8] = [
    words("Started", 0.0, 0, "When it was played."),
    numbers("Played", 66.0, 0, "Without the time it was minimised or behind other windows."),
    numbers("Average", 58.0, 0, "Frames per second over the whole session."),
    numbers("1 % low", 56.0, 1, "The rate that 99 % of the frames reached."),
    numbers("0.1 % low", 62.0, 3, "The rate that 999 of 1000 frames reached."),
    numbers("Late/min", 56.0, 4, "Frames per minute that took much longer than the usual one: stutters."),
    numbers("Card", 50.0, 5, "Average load of the graphics card."),
    numbers("Hottest", 56.0, 2, "The highest temperature of the graphics card."),
];

fn value(session: &Session, column: usize) -> Option<f64> {
    let wide = |v: Option<f32>| v.map(f64::from);
    match column {
        0 => Some(session.started),
        1 => Some(session.played_s),
        2 => wide(session.average()),
        3 => wide(session.low_1pct()),
        4 => wide(session.low_01pct()),
        5 => Some(f64::from(session.stutters_per_min())),
        6 => wide(session.card.get()),
        _ => Some(f64::from(session.max_temp)).filter(|temp| *temp > 0.0),
    }
}

/// The largest first, and what has no number at the end.
fn compare(a: &Session, b: &Session, sort: Option<Sort>) -> Ordering {
    let sort = sort.unwrap_or(Sort::by(0));
    let order = match (value(a, sort.column), value(b, sort.column)) {
        (Some(a), Some(b)) if sort.reversed => a.total_cmp(&b),
        (Some(a), Some(b)) => b.total_cmp(&a),
        (a, b) => b.is_some().cmp(&a.is_some()),
    };
    order.then(b.started.total_cmp(&a.started))
}

fn session_list(ui: &mut Ui, cx: &TabCtx, view: &mut View, data: &Data, listed: &[&Session], shown: &Session, against: Option<&Session>) -> Option<u64> {
    let table = Table { clicks: Clicks::Choose, sort: Some(view.sort.unwrap_or(Sort::by(0))), row: LINE, rest: 150.0, least: 430.0, ..Table::new("fps_sessions", &SESSIONS, ui.available_height()) };
    let several = view.game.is_none();
    let answer = table.show(ui, listed.len(), &mut |line, pen| {
        let session = listed[line];
        pen.about(session.id, session.id == shown.id || against.is_some_and(|other| other.id == session.id));
        let when = if data.runs(session) { "now".to_owned() } else { when::friendly(session.started, cx.snap.t_unix, cx.utc_offset) };
        pen.tip(|| if session.note.is_empty() { format!("{}, {}", plain_name(&session.program), when) } else { format!("{}, {}\n{}", plain_name(&session.program), when, session.note) });
        if several {
            pen.file(&session.path, plain_name(&session.program), &when);
        } else {
            pen.name(&when, &session.note);
        }
        let form = |v: Option<f32>| v.map_or(NOTHING.to_owned(), rate);
        pen.number(&fmt_duration(session.played_s));
        pen.colored_number(&form(session.average()), GREEN);
        pen.number(&form(session.low_1pct()));
        pen.number(&form(session.low_01pct()));
        pen.number(&format!("{:.1}", session.stutters_per_min()));
        pen.number(&session.card.get().map_or(NOTHING.to_owned(), |load| format!("{load:.0} %")));
        pen.number(&if session.max_temp > 0.0 { fmt_temp(session.max_temp, 0) } else { NOTHING.to_owned() });
    });
    if let Some(column) = answer.heading {
        view.sort.get_or_insert(Sort::by(0)).click(Some(column));
    }
    answer.clicked.map(|line| listed[line].id)
}

/// How this session went, compared with the ones before it.
fn verdict(session: &Session, before: &[&Session]) -> (Icon, Color32, String) {
    let average = session.average().unwrap_or(0.0);
    let hz: f32 = session.screen.rsplit(", ").next().and_then(|hz| hz.trim_end_matches(" Hz").parse().ok()).unwrap_or(0.0);
    let card = session.card.get().unwrap_or(0.0);
    let (mut icon, mut color, mut text) = if session.on_battery() {
        (Icon::Battery, AMBER, "Played on battery, where Windows and the driver hold the speed back.".to_owned())
    } else if hz > 1.0 && (average - hz).abs() <= hz * 0.04 {
        (Icon::Check, GREEN, format!("Held the full rate of the screen, {hz:.0} Hz."))
    } else if card >= 90.0 {
        (Icon::Card, BLUE, format!("The graphics card was the limit, {card:.0} % busy on average. Lower settings bring more frames."))
    } else if session.thread.get().is_some_and(|load| load >= 85.0) {
        (Icon::Chip, BLUE, "The processor was the limit: one of its threads was nearly full.".to_owned())
    } else {
        (Icon::Info, BLUE, "Neither the graphics card nor the processor was full: a limit in the game or the driver held it, or it waited for something else.".to_owned())
    };
    let same: Vec<f32> = before.iter().filter(|other| other.on_battery() == session.on_battery()).take(5).filter_map(|other| other.average()).collect();
    if same.len() >= 2 {
        let usual = same.iter().sum::<f32>() / same.len() as f32;
        let change = (average / usual - 1.0) * 100.0;
        if change <= -7.0 {
            (icon, color) = (Icon::Warn, AMBER);
            text = format!("{:.0} % fewer frames than in the {} sessions before it. {text}", -change, same.len());
        } else if change >= 7.0 {
            (icon, color) = (Icon::Check, GREEN);
            text = format!("{change:.0} % more frames than in the {} sessions before it. {text}", same.len());
        }
    }
    (icon, color, text)
}

fn details(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, view: &mut View, data: &Data, s: &Session) {
    let persist = engine::get().is_some_and(|services| services.persist);
    let running = data.runs(s);
    ui.horizontal(|ui| {
        let (picture, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        appicon::draw_file(ui, picture, &s.path, &s.program);
        let pill = if running { 70.0 } else { 0.0 };
        let (name, font) = fit_text(ui.painter(), plain_name(&s.program), 16.0, 12.0, ui.available_width() - pill - 8.0, TEXT());
        ui.label(RichText::new(name).font(font).strong().color(TEXT())).on_hover_text(&s.path);
        if running {
            status_pill(ui, "running", GREEN, true);
        }
    });
    let before: Vec<&Session> = data.past.iter().rev().filter(|other| other.program == s.program && other.started < s.started).collect();
    let (icon, color, text) = verdict(s, &before);
    notice(ui, icon, color, &text);

    let form = |v: Option<f32>| v.map_or(crate::widgets::dash(), rate);
    let late = s.stutters_per_min();
    let tiles = [
        (form(s.average()), "average fps", GREEN, "All frames of the session by the time it drew.".to_owned()),
        (form(s.low_1pct()), "1 % low", AMBER, "The rate that 99 % of the frames reached. The closer to the average, the smoother.".to_owned()),
        (form(s.low_01pct()), "0.1 % low", RED, "The rate that 999 of 1000 frames reached.".to_owned()),
        (milliseconds(s.worst_ms), "longest frame", MUTED(), "Loading a level counts as well.".to_owned()),
        (format!("{late:.1}"), "late per minute", if late >= 6.0 { AMBER } else { TEAL }, format!("{} frames took much longer than the usual one.", s.stutters)),
        (fmt_duration(s.played_s), "played", BLUE, "Without the time it was minimised or behind other windows.".to_owned()),
    ];
    number_tiles(ui, 88.0, &tiles);

    // the graphs share what the facts, the note and the buttons below them leave
    let facts = facts(s);
    let columns = match ui.available_width() {
        wide if wide >= 540.0 => 3,
        wide if wide >= 360.0 => 2,
        _ => 1,
    };
    let below = facts.len().div_ceil(columns) as f32 * 18.0 + if running { 58.0 } else { 86.0 };
    let room = ui.available_height();
    let graphs = if room.is_finite() && room < 1.0e4 { (room - below).max(170.0) } else { 380.0 };
    // how the frames are spread is left out first
    let shares = if graphs >= 220.0 { [0.44, 0.32, 0.24] } else { [0.60, 0.40, 0.0] };
    let points = |pick: &dyn Fn(&fpsruns::Point) -> f32| -> Vec<(f64, f64)> { s.curve.iter().enumerate().map(|(i, point)| ((i as f64 + 0.5) * f64::from(s.step), f64::from(pick(point)))).collect() };
    let whole = Some((0.0, (s.curve.len().max(2) as f64) * f64::from(s.step)));
    let speed = [Line::new("Frame rate", GREEN, points(&|p| p.fps), "fps").decimals(0).area(), Line::new("1 % low", AMBER, points(&|p| p.low), "fps").decimals(0)];
    Plot { height: graphs * shares[0], x_range: whole, ..Plot::default() }.show(ui, Id::new(("fps_past_speed", s.id)), &speed);
    let mut pc = Vec::new();
    let [processor, card] = brand::both();
    if s.card.get().is_some() {
        pc.push(Line::new("Graphics card", card, points(&|p| p.card), "%").decimals(0));
    }
    if s.cpu.get().is_some() {
        pc.push(Line::new("Processor", processor, points(&|p| p.cpu), "%").decimals(0));
    }
    if s.temp.get().is_some() {
        let (unit, form): (&'static str, fn(f32) -> f32) = if fahrenheit() { ("\u{b0}F", |c| c * 1.8 + 32.0) } else { ("\u{b0}C", |c| c) };
        pc.push(Line::new("Temperature", ORANGE, points(&|p| form(p.temp)), unit).decimals(0).own_top(f64::from(form(100.0))));
    }
    if !pc.is_empty() {
        Plot { height: graphs * shares[1], x_range: whole, range: Some((0.0, 100.0)), ..Plot::default() }.show(ui, Id::new(("fps_past_pc", s.id)), &pc);
    }
    if let Some(usual) = s.times.exceeded_by(0.5).filter(|_| shares[2] > 0.0) {
        let step = usual * 3.0 / 36.0;
        let minute = Minute { spread: s.times.even_columns(step, 37), spread_step: step, median_ms: usual, ..Minute::default() };
        spread(ui, Id::new(("fps_past_spread", s.id)), &minute, graphs * shares[2]);
    }
    fact_rows(ui, &facts, columns, 66.0);

    if view.note.0 != s.id {
        view.note = (s.id, s.note.clone());
    }
    if !running {
        let hint = RichText::new("Note, for example the settings of the game").size(11.0).color(DIM());
        let edit = ui.add(egui::TextEdit::singleline(&mut view.note.1).hint_text(hint).char_limit(300).desired_width(f32::INFINITY));
        if edit.lost_focus() && view.note.1 != s.note {
            if let Some(services) = engine::get() {
                fpsruns::set_note(&services.fps, s.id, &view.note.1, persist);
                forget(ui);
            }
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let text = if view.picking { "Cancel the comparison" } else { "Compare" };
        if ghost_button(ui, Some(Icon::Gauge), text, OTHER).on_hover_text("Then click another session in the list").clicked() {
            view.picking = !view.picking;
            view.open = Some(s.id);
        }
        if ghost_button(ui, Some(Icon::Doc), "Copy numbers", MUTED()).clicked() {
            ui.ctx().copy_text(as_text(cx, s));
        }
        if running {
            return;
        }
        let sure = view.delete == Some(s.id);
        if ghost_button(ui, Some(Icon::Trash), if sure { "Really delete it?" } else { "Delete" }, RED).clicked() {
            if sure {
                if let Some(services) = engine::get() {
                    fpsruns::delete(&services.fps, &[s.id], persist);
                }
                forget(ui);
                (view.open, view.delete) = (None, None);
            } else {
                view.delete = Some(s.id);
            }
        }
        let tip = "Deletes nothing, but from now on no session of this program is written down. The settings of the FPS page bring it back.";
        if sure && ghost_button(ui, Some(Icon::Block), "Never record this program", MUTED()).on_hover_text(tip).clicked() {
            state.settings.fps_not.push(s.program.clone());
            state.actions.settings_changed = true;
            view.delete = None;
        }
    });
}

/// The list is read again at once.
fn forget(ui: &Ui) {
    forget_kept::<Arc<Data>>(ui, "fps_sessions");
}

/// What is known about a session beyond its tiles.
fn facts(s: &Session) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut add = |name: &'static str, value: String| {
        if !value.trim().is_empty() {
            out.push((name, value));
        }
    };
    add("Screen", s.screen.clone());
    add("Graphics", s.gpu.replace("NVIDIA ", ""));
    add("Driver", s.driver.clone());
    let share = |mean: Option<f32>| mean.map_or(String::new(), |v| format!("{v:.0} % on average"));
    add("Card load", share(s.card.get()));
    if s.max_temp > 0.0 {
        add("Card heat", format!("{}, at most {}", s.temp.get().map_or("?".to_owned(), |temp| fmt_temp(temp, 0)), fmt_temp(s.max_temp, 0)));
    }
    add("Card power", s.power.get().map_or(String::new(), |watts| format!("{watts:.0} W on average")));
    if s.vram_total > 0 && s.vram > 0 {
        let gib = |bytes: u64| bytes as f64 / f64::from(1u32 << 30);
        add("Card RAM", format!("{:.1} of {:.1} GiB", gib(s.vram), gib(s.vram_total)));
    }
    add("Processor", share(s.cpu.get()));
    add("Main thread", share(s.thread.get()));
    add("Power", if s.on_battery() { "on battery".to_owned() } else { String::new() });
    out
}

fn as_text(cx: &TabCtx, s: &Session) -> String {
    let form = |v: Option<f32>| v.map_or("?".to_owned(), rate);
    let mut text = format!(
        "{}, {}, {} of play\n{} fps on average, 1 % low {}, 0.1 % low {}, longest frame {}, {} stutters",
        plain_name(&s.program),
        when::date_time(s.started, cx.utc_offset),
        fmt_duration(s.played_s),
        form(s.average()),
        form(s.low_1pct()),
        form(s.low_01pct()),
        milliseconds(s.worst_ms),
        s.stutters,
    );
    for (name, value) in facts(s) {
        text += &format!("\n{name}: {value}");
    }
    if !s.note.is_empty() {
        text += &format!("\nNote: {}", s.note);
    }
    text
}

/// Two sessions side by side.
fn comparison(ui: &mut Ui, cx: &TabCtx, a: &Session, b: &Session, view: &mut View) {
    for (letter, s, color) in [("A", a, accent()), ("B", b, OTHER)] {
        ui.horizontal(|ui| {
            let (at, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().circle_filled(at.center(), 9.0, color);
            ui.painter().text(at.center(), Align2::CENTER_CENTER, letter, FontId::proportional(11.0), Color32::BLACK);
            let date = when::friendly(s.started, cx.snap.t_unix, cx.utc_offset);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(date).size(10.5).color(DIM()));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let words = if s.note.is_empty() { plain_name(&s.program).to_owned() } else { format!("{}: {}", plain_name(&s.program), s.note) };
                    let (shown, font) = fit_text(ui.painter(), &words, 13.0, 11.0, ui.available_width() - 8.0, TEXT());
                    ui.label(RichText::new(shown).font(font).color(TEXT())).on_hover_text(words);
                });
            });
        });
    }
    ui.add_space(2.0);
    let wide = |v: Option<f32>| v.map(f64::from);
    let some = |v: f64| (v > 0.0).then_some(v);
    let whole: fn(f64) -> String = |v| format!("{v:.0}");
    let percent: fn(f64) -> String = |v| format!("{v:.0} %");
    let rows: [Row; 13] = [
        ("Average fps", wide(a.average()), wide(b.average()), whole, Some(false)),
        ("1 % low", wide(a.low_1pct()), wide(b.low_1pct()), whole, Some(false)),
        ("0.1 % low", wide(a.low_01pct()), wide(b.low_01pct()), whole, Some(false)),
        ("Longest frame", some(f64::from(a.worst_ms)), some(f64::from(b.worst_ms)), |v| milliseconds(v as f32), Some(true)),
        ("Late frames per minute", Some(f64::from(a.stutters_per_min())), Some(f64::from(b.stutters_per_min())), |v| format!("{v:.1}"), Some(true)),
        ("Played", Some(a.played_s), Some(b.played_s), |v| fmt_duration(v), None),
        ("Graphics card", wide(a.card.get()), wide(b.card.get()), percent, None),
        ("Its temperature", wide(a.temp.get()), wide(b.temp.get()), |v| fmt_temp(v as f32, 0), Some(true)),
        ("Hottest", some(f64::from(a.max_temp)), some(f64::from(b.max_temp)), |v| fmt_temp(v as f32, 0), Some(true)),
        ("Its power", wide(a.power.get()), wide(b.power.get()), |v| format!("{v:.0} W"), Some(true)),
        ("Its memory", some(a.vram as f64), some(b.vram as f64), |v| fmt_bytes(v as u64), None),
        ("Processor", wide(a.cpu.get()), wide(b.cpu.get()), percent, None),
        ("Main thread", wide(a.thread.get()), wide(b.thread.get()), percent, None),
    ];
    compare_rows(ui, &rows);
    let mut different = Vec::new();
    for (name, one, two) in [("Screen", &a.screen, &b.screen), ("Graphics card", &a.gpu, &b.gpu), ("Driver", &a.driver, &b.driver)] {
        if one != two && !one.is_empty() && !two.is_empty() {
            different.push(format!("{name}: {one} and {two}"));
        }
    }
    if a.on_battery() != b.on_battery() {
        different.push(format!("{} was played on battery", if a.on_battery() { "A" } else { "B" }));
    }
    if !different.is_empty() {
        ui.add_space(2.0);
        small(ui, &format!("Not the same in both: {}.", different.join("; ")));
    }
    ui.add_space(4.0);
    let points = |s: &Session, pick: &dyn Fn(&fpsruns::Point) -> f32| -> Vec<(f64, f64)> { s.curve.iter().enumerate().map(|(i, point)| ((i as f64 + 0.5) * f64::from(s.step), f64::from(pick(point)))).collect() };
    let room = ui.available_height();
    let graphs = if room.is_finite() && room < 1.0e4 { (room - 46.0).max(200.0) } else { 340.0 };
    let speed = [Line::new("Frame rate of A", accent(), points(a, &|p| p.fps), "fps").decimals(0), Line::new("Frame rate of B", OTHER, points(b, &|p| p.fps), "fps").decimals(0)];
    Plot { height: graphs * 0.55, ..Plot::default() }.show(ui, Id::new("fps_compare_speed"), &speed);
    ui.add_space(4.0);
    let low = [Line::new("1 % low of A", accent(), points(a, &|p| p.low), "fps").decimals(0), Line::new("1 % low of B", OTHER, points(b, &|p| p.low), "fps").decimals(0)];
    Plot { height: graphs * 0.45, ..Plot::default() }.show(ui, Id::new("fps_compare_low"), &low);
    if ghost_button(ui, Some(Icon::Close), "Back to one session", accent()).clicked() {
        view.against = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: u64, program: &str, average: f32, played_s: f64) -> Session {
        let frames = (f64::from(average) * played_s) as u64;
        Session { id, program: program.to_owned(), started: id as f64 * 86_400.0, played_s, frames, ..Session::default() }
    }

    #[test]
    fn sessions_are_grouped_by_game() {
        let past = vec![session(1, "Racer", 60.0, 100.0), session(2, "Drift", 90.0, 500.0), session(3, "Racer", 120.0, 300.0)];
        let data = Data { past: Arc::new(past), running: vec![session(4, "Racer", 100.0, 60.0)] };
        let games = games(&data);
        assert_eq!(games.iter().map(|game| (game.program, game.sessions.len())).collect::<Vec<_>>(), [("Drift", 1), ("Racer", 3)]);
        // the running one is the newest
        assert_eq!(games[1].sessions[0].id, 4);
        assert!((games[1].average.unwrap() - 48_000.0 / 460.0).abs() < 0.1);
    }

    #[test]
    fn the_list_is_put_in_order() {
        let sessions = [session(1, "a", 60.0, 900.0), session(2, "a", 120.0, 100.0), session(3, "a", 90.0, 500.0)];
        let order = |sort: Option<Sort>| {
            let mut list: Vec<&Session> = sessions.iter().collect();
            list.sort_by(|a, b| compare(a, b, sort));
            list.iter().map(|session| session.id).collect::<Vec<_>>()
        };
        assert_eq!(order(None), [3, 2, 1]);
        assert_eq!(order(Some(Sort::by(2))), [2, 3, 1]);
        assert_eq!(order(Some(Sort { column: 1, reversed: true })), [2, 3, 1]);
        // without a temperature the newest stand first
        assert_eq!(order(Some(Sort::by(7))), [3, 2, 1]);
    }

    #[test]
    fn a_session_is_judged_by_the_ones_before() {
        let usual = [session(1, "a", 100.0, 600.0), session(2, "a", 104.0, 600.0), session(3, "a", 96.0, 600.0)];
        let before: Vec<&Session> = usual.iter().collect();
        let (_, color, text) = verdict(&session(4, "a", 80.0, 600.0), &before);
        assert!(color == AMBER && text.starts_with("20 % fewer frames than in the 3 sessions"), "{text}");
        let (_, color, text) = verdict(&session(4, "a", 125.0, 600.0), &before);
        assert!(color == GREEN && text.starts_with("25 % more frames"), "{text}");
        let mut full = session(4, "a", 143.0, 600.0);
        full.screen = "1920 x 1080, 144 Hz".to_owned();
        assert!(verdict(&full, &[]).2.contains("144 Hz"));
    }
}
