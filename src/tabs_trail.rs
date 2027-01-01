//! Two pages of the Privacy tab. "Where your data goes": what every program has sent, where to and when,
//! whether anybody was at the PC, and which files it has read. "Ways into this PC": whether somebody else
//! could be in.

use std::collections::HashMap;
use std::net::IpAddr;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui};

use crate::alerts::Level;
use crate::chart::{self, Readout};
use crate::dashboard::panel;
use crate::datause::{spoken, Amount};
use crate::finder::{self, Finder};
use crate::icons::{self, Icon};
use crate::privacy::{self, Sense as Organ};
use crate::program_panel::menu_row;
use crate::savetable::Saver;
use crate::settings::UserSettings;
use crate::shell::notice;
use crate::sources::nets::{self, program_origin};
use crate::sources::{front, win};
use crate::table::{numbers, words, Clicks, Column, Sort, Table, NOTHING};
use crate::tabs::{self, Tab, TabCtx, TabState};
use crate::tabs_alerts::level_color;
use crate::tabs_data::{self, Wish};
use crate::tabs_privacy::{self, Sheet};
use crate::tabs_processes::nothing_to_show;
use crate::theme::*;
use crate::trail::{Place, Read, OTHERS};
use crate::trailview::{self, Folder, Row, Span, View};
use crate::trust::{self, Seal};
use crate::waysin::{self, Door, Step};
use crate::widgets::*;
use crate::{appicon, geo, owners, trail, when, zoom};

const BETWEEN: f32 = 10.0;
const DAY_S: f64 = 86_400.0;
/// So much of what was sent has to have its hour before anything is said about the hours.
const TIMED: f32 = 0.9;
/// Somebody was at the PC, nobody was, nobody knows.
const HERE: Color32 = BLUE;
const AWAY: Color32 = AMBER;

pub struct Page {
    pub view: View,
    programs: Sort,
    places: Sort,
    /// The folder that is unfolded.
    folder: Option<String>,
    saver: Saver,
    /// Company and country of the addresses that were shown.
    owners: HashMap<IpAddr, (String, String)>,
    /// The programs that are worth a second look, by their family, and why; and for which reading that was found.
    doubts: HashMap<String, Doubt>,
    judged: Option<u64>,
    /// Of the programs that have sent something worth a word: whose signature is still being read, whose file is
    /// gone, and who is unsigned but known to the user.
    unread: usize,
    gone: usize,
    known: usize,
    /// When the page was drawn last.
    seen_at: Option<f64>,
}

/// With less than this a program has told nobody much.
const MUCH: u64 = 1_000_000;

/// Why a program is worth a second look.
#[derive(Clone, Debug, PartialEq)]
struct Doubt {
    serious: bool,
    /// The main reason in two or three words, and all of them.
    short: &'static str,
    text: String,
}

impl Doubt {
    fn color(&self) -> Color32 {
        if self.serious { RED } else { AMBER }
    }

    /// `seal`: none while it is not read.
    fn of(row: &Row, seal: Option<&Seal>) -> Option<Doubt> {
        // what belongs to a program itself is not among them
        let secrets: Vec<&Folder> = row.folders.iter().filter(|folder| folder.secret).collect();
        let unsigned = matches!(seal, Some(Seal::None | Seal::Broken(..)));
        if secrets.is_empty() && !(unsigned && row.amount.up >= MUCH) {
            return None;
        }
        let mut why: Vec<String> = Vec::new();
        if !secrets.is_empty() {
            let whose: Vec<&str> = secrets.iter().map(|folder| folder.name.strip_prefix("Profile of ").unwrap_or(&folder.name)).collect();
            let how = if secrets.iter().any(|folder| folder.bytes > 0) { "read" } else { "opened" };
            why.push(format!("{how} the profile of {}, where passwords and cookies lie", whose.join(" and ")));
        }
        if unsigned {
            why.push(if seal == Some(&Seal::None) { "not signed".to_owned() } else { "its signature does not hold".to_owned() });
        }
        if row.away >= MUCH {
            why.push(format!("{} sent while nobody was here", spoken(row.away)));
        }
        if program_origin(&row.file) == "TEMP folder" {
            why.push("runs from the TEMP folder".to_owned());
        }
        let nameless: u64 = row.places.iter().filter(|place| place.host.is_empty() && place.ip.is_some_and(|ip| !nets::is_local(&ip))).map(|place| place.amount.up).sum();
        if nameless >= MUCH {
            why.push(format!("{} sent to addresses without a name", spoken(nameless)));
        }
        let mut text = format!("Worth a look: {}.", why.join(", "));
        let scanner = !secrets.is_empty() && matches!(seal, Some(Seal::Good(_)));
        if scanner {
            text += " Virus scanners and backup programs do that, others have no reason to.";
        }
        Some(Doubt { serious: !secrets.is_empty() && !scanner, short: if secrets.is_empty() { "not signed" } else { "in a browser profile" }, text })
    }
}

impl Default for Page {
    fn default() -> Self {
        Page { view: View::default(), programs: Sort::by(2), places: Sort::by(3), folder: None, saver: Saver::default(), owners: HashMap::new(), doubts: HashMap::new(), judged: None, unread: 0, gone: 0, known: 0, seen_at: None }
    }
}

/// How much is above the line, for a place in the lists.
fn amount_words(bytes: u64) -> String {
    if bytes == 0 { NOTHING.to_owned() } else { spoken(bytes) }
}

/// The same for a file: one that was opened and not read in pieces may have been read all the same.
fn read_words(bytes: u64) -> String {
    if bytes == 0 { "opened".to_owned() } else { spoken(bytes) }
}

/// "99.9 %": never more than it is.
fn percent(share: f32) -> String {
    if share >= 1.0 { "100 %".to_owned() } else { format!("{:.1} %", (share as f64 * 1000.0).floor() / 10.0) }
}

fn is_file(program: &str) -> bool {
    program.contains(['\\', '/'])
}

// ==== where the data goes ===============================================================================

pub fn trail_page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, sheet: &mut Sheet) {
    if state.settings.trail_on {
        page.view.follow(ui.ctx(), cx.snap.t_unix, cx.utc_offset);
    }
    card(ui, |ui| hero(ui, cx, state, page, sheet));
    ui.add_space(BETWEEN - ui.spacing().item_spacing.y);
    if !state.settings.trail_on {
        let words = "Pulse can write down where every program sends data, how much and when, and whether anybody was at the PC. It stays on this PC.";
        if tabs_data::switched_off(ui, cx.fit, Icon::Eye, "Pulse does not write down where your data goes", words) {
            state.settings.trail_on = true;
        }
        return;
    }
    page.seen_at = Some(cx.snap.t_unix);
    page.look_up();
    page.judge(&state.settings, cx.snap.seq);
    if cx.fit {
        in_view(ui, cx, state, page);
    } else {
        in_cards(ui, cx, state, page);
    }
}

impl Page {
    /// Called now and then, also while Pulse is hidden: what nobody looks at is given back.
    pub fn rest(&mut self, now: f64) {
        const REST_S: f64 = 120.0;
        if self.seen_at.is_some_and(|at| (now - at).abs() > REST_S) {
            self.view.rest();
            (self.seen_at, self.judged) = (None, None);
            self.owners = HashMap::new();
            self.doubts = HashMap::new();
        }
    }

    /// Company and country of the places that are shown. The book of the world is only unfolded for an address
    /// that was not there before.
    fn look_up(&mut self) {
        let Some(row) = self.view.row() else { return };
        let new: Vec<(IpAddr, &str)> = row.places.iter().filter_map(|place| Some((place.ip?, place.host.as_str()))).filter(|(ip, _)| !self.owners.contains_key(ip)).collect();
        if new.is_empty() {
            return;
        }
        let book = geo::book();
        for (ip, host) in new {
            let near = nets::is_local(&ip) || trail::for_everybody(&ip);
            let company = if near { "your network" } else { owners::of(&ip).unwrap_or(NOTHING) };
            let country = match book.locate(&ip, Some(host).filter(|host| !host.is_empty())) {
                _ if near => NOTHING.to_owned(),
                Some((place, _)) => book.country(place).unwrap_or("near you").to_owned(),
                None => NOTHING.to_owned(),
            };
            self.owners.insert(ip, (company.to_owned(), country));
        }
    }

    /// Finds the programs that are worth a second look, once for every reading.
    fn judge(&mut self, set: &UserSettings, reading: u64) {
        if self.judged == Some(reading) {
            return;
        }
        self.judged = Some(reading);
        let rows = &self.view.picture.rows;
        let own = std::env::current_exe().map(|path| path.to_string_lossy().to_lowercase()).unwrap_or_default();
        let theirs = || rows.iter().filter(|row| is_file(&row.file) && row.file.to_lowercase() != own);
        if set.signatures_on {
            trust::ask_for(theirs().filter(|row| row.amount.up > 0).map(|row| row.file.as_str()));
        }
        (self.unread, self.gone, self.known) = (0, 0, 0);
        let mut doubts = HashMap::new();
        for row in theirs() {
            let seal = trust::seal_of(&row.file);
            let doubt = Doubt::of(row, seal.as_ref());
            if privacy::is_known(set, &row.file) {
                self.known += doubt.is_some() as usize;
                continue;
            }
            if row.amount.up >= MUCH {
                self.unread += seal.is_none() as usize;
                self.gone += (seal == Some(Seal::Unread)) as usize;
            }
            if let Some(doubt) = doubt {
                doubts.insert(row.family.clone(), doubt);
            }
        }
        self.doubts = doubts;
    }

    /// What the signatures and the files say about all of them together.
    fn verdict(&self, set: &UserSettings) -> String {
        let mut names: Vec<&Row> = self.view.picture.rows.iter().filter(|row| self.doubts.contains_key(&row.family)).collect();
        names.sort_by_key(|row| !self.doubts[&row.family].serious);
        match (&names[..], set.signatures_on, self.unread) {
            ([], true, 0) if !self.view.picture.is_empty() => {
                let but = match (self.known, self.gone) {
                    (0, 0) => String::new(),
                    (_, 0) => ", or you know it".to_owned(),
                    (_, 1) => ", except for one whose file is gone".to_owned(),
                    (_, gone) => format!(", except for {gone} whose files are gone"),
                };
                format!(" Every program that sent more than 1 MB carries a valid signature{but}.")
            }
            ([], ..) => String::new(),
            ([one], ..) => format!(" Worth a look: {}.", one.name),
            ([first, second], ..) => format!(" Worth a look: {} and {}.", first.name, second.name),
            ([first, second, rest @ ..], ..) => format!(" Worth a look: {}, {} and {} more.", first.name, second.name, rest.len()),
        }
    }

    fn owner(&self, ip: Option<IpAddr>) -> (&str, &str) {
        ip.and_then(|ip| self.owners.get(&ip)).map_or((NOTHING, NOTHING), |(company, country)| (company, country))
    }

    fn choose(&mut self, family: String) {
        self.view.chosen = Some(family);
        self.folder = None;
    }
}

/// Everything at once, without scrolling the page.
fn in_view(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page) {
    let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
    let left = area.with_max_x(area.left() + (area.width() * 0.37).clamp(360.0, 620.0).floor());
    let right = area.with_min_x(left.right() + BETWEEN);
    panel(ui, left, "PROGRAMS", Some(&page.view.span_words()), |ui| {
        let height = ui.available_height();
        programs(ui, cx, state, page, height);
    });
    let name = page.view.row().map(|row| row.name.clone());
    let split = right.top() + (right.height() * 0.51).floor();
    let edge = right.right() - (right.width() * 0.42).clamp(290.0, 520.0).floor();
    let (top, below) = (right.with_max_y(split), right.with_min_y(split + BETWEEN));
    panel(ui, top.with_max_x(edge - BETWEEN), "WHERE IT WENT", name.as_deref(), |ui| {
        let height = ui.available_height();
        places(ui, cx, page, height);
    });
    panel(ui, top.with_min_x(edge), "FILES IT HAS READ", None, |ui| {
        let height = ui.available_height();
        files(ui, cx, state, page, height);
    });
    panel(ui, below.with_max_x(edge - BETWEEN), "WHEN IT SENT", name.as_deref(), |ui| {
        let height = ui.available_height();
        hours(ui, &page.view, height);
    });
    panel(ui, below.with_min_x(edge), "THIS PROGRAM", None, |ui| {
        let height = ui.available_height();
        zoom::scroll(ui, "trail_facts", height, |ui| facts(ui, cx, state, page));
    });
}

fn in_cards(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page) {
    let columns = tabs::columns(cx, ui.available_width()).min(2);
    let mut flow = Flow::with_fit(ui, columns, None, 43);
    flow.card(|ui| {
        section(ui, "PROGRAMS", Some(&page.view.span_words()));
        programs(ui, cx, state, page, Table::natural(page.view.picture.rows.len().max(4), 14, false));
    });
    let name = page.view.row().map(|row| row.name.clone());
    flow.card(|ui| {
        section(ui, "WHERE IT WENT", name.as_deref());
        let lines = page.view.row().map_or(0, |row| row.places.len());
        places(ui, cx, page, Table::natural(lines.max(3), 12, false) + 28.0);
    });
    flow.card(|ui| {
        section(ui, "THIS PROGRAM", None);
        facts(ui, cx, state, page);
    });
    flow.card(|ui| {
        section(ui, "WHEN IT SENT", name.as_deref());
        hours(ui, &page.view, 200.0);
    });
    flow.card(|ui| {
        section(ui, "FILES IT HAS READ", name.as_deref());
        let lines = page.view.row().map_or(0, |row| row.folders.len() + if page.folder.is_some() { 10 } else { 0 });
        files(ui, cx, state, page, Table::natural(lines.max(3), 16, false));
    });
}

impl View {
    fn span_words(&self) -> String {
        match self.span {
            Span::Today => "today".to_owned(),
            Span::Week => "last 7 days".to_owned(),
            Span::Month => "last 30 days".to_owned(),
        }
    }
}

// ---- the band at the top ------------------------------------------------------------------------------

fn sentence(view: &View) -> String {
    let picture = &view.picture;
    if picture.total.up == 0 {
        return if view.busy || picture.rows.is_empty() { "Reading what was sent.".to_owned() } else { "Nothing was sent in this time.".to_owned() };
    }
    let span = match view.span {
        Span::Today => "today",
        Span::Week => "in the last 7 days",
        Span::Month => "in the last 30 days",
    };
    let mut words = format!("{} left this PC {span}", spoken(picture.total.up));
    let nameless = picture.total.up.saturating_sub(picture.named.up);
    words += &match picture.accounted() {
        Some(share) if share >= 0.98 => ", and Pulse knows which programs sent it.".to_owned(),
        _ => format!(". Of {} Windows does not say which program it was.", spoken(nameless)),
    };
    // nothing is said about hours that are not read yet
    if picture.timed() < TIMED {
        return words;
    }
    let away = picture.away();
    let most = picture.rows.iter().max_by_key(|row| row.away).filter(|row| row.away > 0);
    if let Some(most) = most {
        words += &format!(" {} went out while nobody touched the PC, most of it by {} ({}).", spoken(away), most.name, spoken(most.away));
    } else if picture.timed() > 0.995 && picture.unwatched() == 0 && picture.there.iter().flatten().any(|hour| *hour == Some(false)) {
        words += " Nothing went out while nobody was here.";
    }
    words
}

fn hero(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, sheet: &mut Sheet) {
    let (exact, _) = trailview::reports();
    let reading = trail::hub().reading;
    let on = state.settings.trail_on;
    let picture = &page.view.picture;
    let share = picture.accounted().filter(|_| on);
    let color = if share.is_some_and(|share| share < 0.9) { AMBER } else { GREEN };
    let places: usize = picture.rows.iter().map(|row| row.places.iter().filter(|place| place.host != OTHERS).count()).sum();
    let tiles: Vec<(String, &str, Color32, String)> = vec![
        (spoken(picture.total.up), "sent", HERE, "Everything that left this PC through its network adapters. What went to another PC in your own network is in it, too.".to_owned()),
        if picture.timed() < TIMED {
            (dash(), "while nobody was here", AWAY, "The hours are still being read out of the record of Windows. That is done once for every day.".to_owned())
        } else {
            let unknown = match picture.unwatched() {
                0 => String::new(),
                bytes => format!(" For {} it is not known whether anybody was there: Pulse did not run then, or did not count the screen time.", spoken(bytes)),
            };
            (spoken(picture.away()), "while nobody was here", AWAY, format!("Sent in hours in which nobody has touched the mouse or the keyboard.{unknown}"))
        },
        (picture.rows.len().to_string(), "programs", PURPLE, "Programs that have sent or received something in this time.".to_owned()),
        (places.to_string(), "places", CYAN, "Other computers they talked to, as far as Pulse has written them down. Of a browser only the companies.".to_owned()),
    ];
    ui.horizontal(|ui| {
        if on && ui.available_width() > 420.0 {
            let full = tabs::anim(ui, Id::new("trail_ring"), share.unwrap_or(0.0));
            let value = share.map_or_else(dash, percent);
            let ring = ui.scope(|ui| progress_ring(ui, 84.0, full.max(0.02), color, &value, "has a name")).response;
            ring.on_hover_text("Windows counts what goes through the network adapters, and what each program sends. So much of the first belongs to a program that is in the list.");
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 112.0;
            let wide = on && ui.available_width() > 900.0;
            let text_w = if wide { ui.available_width() - tiles.len() as f32 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Where your data goes").size(18.0).strong().color(TEXT()));
                        match (on, reading) {
                            (false, _) => status_pill(ui, "switched off", MUTED(), false),
                            (_, Some((done, all))) => status_pill(ui, &format!("reading the hours, {done} of {all} days"), BLUE, true),
                            _ if exact => status_pill(ui, "sees every transfer", GREEN, true).on_hover_text("Windows reports every transfer to Pulse, with the program and the address, as long as Pulse runs. What is in it stays encrypted: nobody but the two ends can read that."),
                            _ if cx.elevated => status_pill(ui, "sees connections", BLUE, true).on_hover_text("Windows does not report the single transfers right now. The amounts of every program are exact all the same."),
                            _ => status_pill(ui, "sees connections only", AMBER, false).on_hover_text("How much went to each address Windows tells only administrators. The amounts of every program are exact without that."),
                        };
                    });
                    if on {
                        ui.add(egui::Label::new(RichText::new(sentence(&page.view) + &page.verdict(&state.settings)).size(11.5).color(MUTED())).wrap());
                    }
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (value, caption, color, tip) in &tiles {
                        number_tile(ui, TILE, value, caption, *color).on_hover_text(tip);
                    }
                }
            });
            if on && !wide {
                number_tiles(ui, 100.0, &tiles);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                tabs_privacy::sheets(ui, sheet);
                if !on {
                    return;
                }
                ui.add_space(8.0);
                for (span, name) in Span::ALL {
                    if pill_button(ui, None, name, page.view.span == span, accent()).clicked() {
                        page.view.span = span;
                    }
                }
                ui.add_space(8.0);
                let tip = "A line for every program, place, hour and file of this time, for Excel and others. With the addresses, so that you can check them elsewhere.";
                let something = !page.view.picture.is_empty();
                let offset = cx.utc_offset;
                page.saver.button(ui, "where-data-went", tip, offset, something, || {
                    let picture = page.view.picture.clone();
                    move || trailview::table(&picture, None, offset)
                });
                if !exact && !cx.elevated {
                    let tip = "Pulse closes and opens again at this place. Windows then reports every transfer with its address.";
                    if ghost_button(ui, Some(Icon::Shield), "Restart as administrator", AMBER).on_hover_text(tip).clicked() {
                        tabs::relaunch(ui.ctx(), state, cx.args, Tab::Privacy, &["--section", "trail"]);
                    }
                }
            });
        });
    });
}

// ---- the programs ---------------------------------------------------------------------------------------

/// The list, and what was typed into its search field.
pub(crate) const PROGRAMS: &str = "trail_programs";

fn programs(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, height: f32) {
    if page.view.picture.rows.is_empty() {
        let (title, text) = if page.view.busy || page.view.picture.question.today == 0 { ("Reading", "Windows has counted for weeks already.") } else { ("Nothing yet", "Every program that sends something gets a line here.") };
        nothing_to_show(ui, Icon::Data, title, text);
        return;
    }
    let lines = page.view.picture.rows.len();
    finder::over(ui, PROGRAMS, "Search a program", lines, height, |ui, find, height| program_lines(ui, cx, state, page, find, height));
}

fn program_lines(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, find: &Finder, height: f32) {
    const COLUMNS: [Column; 6] = [
        words("Program", 0.0, 0, "Click one to see where its data went"),
        words("Share", 54.0, 3, "Compared with the one that has sent most"),
        numbers("Sent", 72.0, 0, ""),
        numbers("Received", 74.0, 2, ""),
        numbers("Nobody here", 80.0, 0, "Sent in hours in which nobody has touched the mouse or the keyboard"),
        numbers("Places", 48.0, 1, "Other computers it talked to, as far as Pulse has written them down"),
    ];
    let rows = &page.view.picture.rows;
    let sort = page.programs;
    let mut order: Vec<&Row> = rows.iter().collect();
    match sort.column {
        0 => order.sort_by_key(|row| row.name.to_lowercase()),
        3 => order.sort_by_key(|row| std::cmp::Reverse(row.amount.down)),
        4 => order.sort_by_key(|row| std::cmp::Reverse(row.away)),
        5 => order.sort_by_key(|row| std::cmp::Reverse(row.places.len())),
        _ => {}
    }
    if sort.reversed {
        order.reverse();
    }
    let doubt_of = |row: &Row| page.doubts.get(&row.family).map_or("", |doubt| doubt.short);
    if !find.sift(ui, &mut order, |find, row| find.finds_program(&row.name, &row.file, &[&row.note, doubt_of(row)])) {
        return;
    }
    let most = rows.iter().map(|row| row.amount.up).max().unwrap_or(0).max(1) as f64;
    let chosen = page.view.row().map(|row| row.family.clone());
    let mut table = Table::new(PROGRAMS, &COLUMNS, height);
    table.clicks = Clicks::Choose;
    table.sort = Some(sort);
    table.jump = find.jump();
    table.least = 470.0;
    let answer = table.show(ui, order.len(), &mut |i, pen| {
        let row = order[i];
        pen.about(&row.family, chosen.as_ref() == Some(&row.family));
        let doubt = page.doubts.get(&row.family);
        pen.tip(|| match doubt {
            Some(doubt) => format!("{}\n{}", row.file, doubt.text),
            None if row.file.is_empty() => "Parts of Windows, and what it could not assign to a program".to_owned(),
            None => row.file.clone(),
        });
        if is_file(&row.file) {
            pen.file(&row.file, &row.name, doubt.map_or(row.note.as_str(), |doubt| doubt.short));
        } else {
            pen.signed(if row.file.is_empty() || row.file == "System" { Icon::Gear } else { Icon::Grid }, MUTED(), &row.name, &row.note);
        }
        pen.bar(row.amount.up as f64 / most, doubt.map_or(HERE, Doubt::color));
        pen.colored_number(&amount_words(row.amount.up), TEXT());
        pen.number(&amount_words(row.amount.down));
        pen.colored_number(&amount_words(row.away), AWAY);
        pen.number(&if row.places.is_empty() { NOTHING.to_owned() } else { row.places.len().to_string() });
    });
    let now = cx.snap.t_unix;
    let asked = answer.rows.iter().any(|(_, response)| response.context_menu_opened());
    let rules = asked.then(|| state.blocker.rules(ui.ctx(), now)).flatten();
    let mut wish = None;
    for (i, response) in &answer.rows {
        let row = order[*i];
        response.context_menu(|ui| {
            if let Some(what) = tabs_data::program_menu(ui, &row.file, rules.as_deref(), Some((Icon::Data, "How much, by the day"))) {
                wish = Some((row.file.clone(), row.name.clone(), row.family.clone(), what));
            }
        });
    }
    let clicked = answer.clicked.or(find.first()).map(|i| order[i].family.clone());
    page.programs.click(answer.heading.filter(|heading| *heading != 1));
    if let Some(family) = clicked {
        page.choose(family);
    }
    match wish {
        Some((_, _, family, Wish::Elsewhere)) => {
            state.data.choose(ui.ctx(), family);
            state.actions.open_tab = Some(Tab::Data);
        }
        Some((file, name, _, what)) => tabs_data::fulfil(ui.ctx(), cx, state, &file, &name, what),
        None => {}
    }
}

// ---- where it went --------------------------------------------------------------------------------------

/// What the list cannot say by itself.
fn remark(row: &Row, exact: bool) -> Option<String> {
    let counted = row.places.iter().any(|place| place.amount.sum() > 0);
    if front::is_browser(&row.file) {
        return Some("Of a browser Pulse keeps only the company behind a website, never the website itself. Private windows stay private.".to_owned());
    }
    if !counted && !exact {
        return Some("Without administrator rights Windows tells only that a connection was open, not how much went over it.".to_owned());
    }
    let hidden = row.amount.up.saturating_sub(row.seen.up);
    (hidden > row.amount.up / 50 && hidden > 1_000_000)
        .then(|| format!("Of {} the places are known. {} left while Pulse was closed or did not write places down yet: Windows keeps only how much that was, and when.", spoken(row.seen.up), spoken(hidden)))
}

fn name_of(place: &Place) -> String {
    match place.ip {
        _ if !place.host.is_empty() => place.host.clone(),
        // found out in the background, so it is there a moment later
        Some(ip) => nets::host_name(ip).unwrap_or_else(|| ip.to_string()),
        None => "unknown".to_owned(),
    }
}

fn places(ui: &mut Ui, cx: &TabCtx, page: &mut Page, height: f32) {
    const PLACE: Column = words("Place", 0.0, 0, "The name the program asked for, or the one its address gives itself. The right button of the mouse has more.");
    const COMPANY: Column = words("Company", 98.0, 1, "Whose network the address belongs to");
    const COUNTRY: Column = words("Country", 84.0, 2, "Where the server stands, as far as that is known");
    const LAST: Column = words("Last", 92.0, 3, "When it was used last");
    const COUNTED: [Column; 6] = [PLACE, COMPANY, COUNTRY, numbers("Sent", 70.0, 0, ""), numbers("Received", 72.0, 4, ""), LAST];
    const SEEN: [Column; 5] = [PLACE, COMPANY, COUNTRY, numbers("Connected", 80.0, 0, "How long a connection was open"), LAST];
    let (exact, _) = trailview::reports();
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    let sort = page.places;
    let Some(row) = page.view.row() else {
        nothing_to_show(ui, Icon::Globe, "No program yet", "Click a program in the list.");
        return;
    };
    if row.places.is_empty() {
        let text = if row.seen.sum() == 0 { "Pulse has not seen this program at work yet. Windows keeps the amounts of the past, but never the addresses." } else { "It has talked to nobody outside of this PC." };
        nothing_to_show(ui, Icon::Globe, "No place is known", text);
        return;
    }
    let top = ui.cursor().top();
    if let Some(words) = remark(row, exact) {
        small(ui, &words);
    }
    let height = height - (ui.cursor().top() - top);
    let counted = row.places.iter().any(|place| place.amount.sum() > 0);
    let mut order: Vec<&Place> = row.places.iter().collect();
    match (sort.column, counted) {
        (0, _) => order.sort_by_key(|place| name_of(place).to_lowercase()),
        (1, _) => order.sort_by(|a, b| page.owner(a.ip).0.cmp(page.owner(b.ip).0)),
        (2, _) => order.sort_by(|a, b| page.owner(a.ip).1.cmp(page.owner(b.ip).1)),
        (3, false) => order.sort_by(|a, b| b.open_s.total_cmp(&a.open_s)),
        (4, true) => order.sort_by_key(|place| std::cmp::Reverse(place.amount.down)),
        (4, false) | (5, _) => order.sort_by(|a, b| b.last.total_cmp(&a.last)),
        _ => {}
    }
    if sort.reversed {
        order.reverse();
    }
    let columns: &[Column] = if counted { &COUNTED } else { &SEEN };
    let mut table = Table::new("trail_places", columns, height);
    table.clicks = Clicks::Choose;
    table.sort = Some(sort);
    table.rest = 158.0;
    let answer = table.show(ui, order.len(), &mut |i, pen| {
        let place = order[i];
        let (company, country) = page.owner(place.ip);
        let name = name_of(place);
        let near = company == "your network";
        // a stranger without a name or a company is worth a second look
        let color = if near { GREEN } else if place.host.is_empty() && company == NOTHING { AMBER } else { MUTED() };
        pen.about((&name, place.port, place.ip), false);
        pen.tip(|| place_words(place, now, offset));
        pen.signed(if near { Icon::Home } else { Icon::Globe }, color, &name, "");
        pen.text(company);
        pen.text(country);
        if counted {
            pen.colored_number(&amount_words(place.amount.up), TEXT());
            pen.number(&amount_words(place.amount.down));
        } else {
            pen.number(&fmt_duration(place.open_s as f64));
        }
        pen.text(&when::friendly(place.last, now, offset));
    });
    for (i, response) in &answer.rows {
        let place = order[*i];
        response.context_menu(|ui| {
            ui.set_min_width(250.0);
            let outside = place.ip.filter(|ip| !nets::is_local(ip) && !trail::for_everybody(ip));
            if let Some(ip) = outside {
                if menu_row(ui, Icon::Search, accent(), true, "Whose address is this? (ipinfo.io)") {
                    win::shell_open(&format!("https://ipinfo.io/{ip}"));
                    ui.close_menu();
                }
            }
            if let Some(ip) = place.ip {
                if menu_row(ui, Icon::Doc, MUTED(), true, "Copy the address") {
                    ui.ctx().copy_text(ip.to_string());
                    ui.close_menu();
                }
            }
            if menu_row(ui, Icon::Doc, MUTED(), true, "Copy the name") {
                ui.ctx().copy_text(name_of(place));
                ui.close_menu();
            }
            if !place.host.is_empty() && place.host != OTHERS && menu_row(ui, Icon::Search, MUTED(), true, "Search the web for it") {
                win::search_web(&place.host);
                ui.close_menu();
            }
        });
    }
    page.places.click(answer.heading);
}

fn place_words(place: &Place, now: f64, offset: i64) -> String {
    let wire = if place.tcp { "TCP" } else { "UDP" };
    let kind = nets::service_name(place.port, place.tcp).map(|name| format!(" ({name})")).unwrap_or_default();
    let mut words = match place.ip {
        Some(ip) => format!("{}\nAddress {ip}, port {}{kind}, {wire}", name_of(place), place.port),
        None => name_of(place),
    };
    if place.asked && place.ip.is_some() && !place.ip.is_some_and(|ip| trail::for_everybody(&ip)) {
        words += "\nThe program asked for this name itself.";
    }
    words += &format!("\nFirst {}, last {}", when::friendly(place.first, now, offset), when::friendly(place.last, now, offset));
    if place.amount.sum() > 0 {
        words += &format!("\n{} bytes sent, {} received", group_thousands(place.amount.up), group_thousands(place.amount.down));
    }
    words
}

// ---- the files it has read --------------------------------------------------------------------------------

/// So many files of a folder are listed.
const LISTED: usize = 400;

enum Line<'a> {
    Folder(&'a Folder),
    File(&'a str, &'a Read),
    More(usize),
}

fn files(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &mut Page, height: f32) {
    const COLUMNS: [Column; 4] = [
        words("Folder and file", 0.0, 0, "Click a folder to see its files"),
        numbers("Files", 46.0, 2, ""),
        numbers("Read", 68.0, 0, "How much of them it has read. \"Opened\" means that Windows has reported no reading: the program only looked, or it has taken the file into its memory as a whole."),
        words("Last", 92.0, 1, "When it read there last"),
    ];
    let (_, watched) = trailview::reports();
    let Some(row) = page.view.row() else {
        nothing_to_show(ui, Icon::Folder, "No program yet", "Click a program in the list.");
        return;
    };
    if row.folders.is_empty() {
        if state.settings.trail_files && (watched || cx.elevated) {
            nothing_to_show(ui, Icon::Folder, "None of your files", "Pulse has not seen this program read any file of yours. What it reads of Windows and of itself is left out.");
        } else {
            ask_for_files(ui, cx, state);
        }
        return;
    }
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    let mut lines: Vec<Line> = Vec::new();
    for folder in &row.folders {
        lines.push(Line::Folder(folder));
        if page.folder.as_ref() == Some(&folder.name) {
            lines.extend(folder.files.iter().take(LISTED).map(|(file, read)| Line::File(file, read)));
            if folder.files.len() > LISTED {
                lines.push(Line::More(folder.files.len() - LISTED));
            }
        }
    }
    let mut table = Table::new("trail_files", &COLUMNS, height);
    table.clicks = Clicks::Choose;
    table.rest = 160.0;
    let answer = table.show(ui, lines.len(), &mut |i, pen| match &lines[i] {
        Line::Folder(folder) => {
            pen.about(&folder.name, page.folder.as_ref() == Some(&folder.name));
            let (icon, color) = if folder.secret { (Icon::Key, RED) } else { (Icon::Folder, AMBER) };
            pen.signed(icon, color, &folder.name, if folder.secret { "passwords, cookies" } else { "" });
            pen.number(&folder.files.len().to_string());
            pen.colored_number(&read_words(folder.bytes), TEXT());
            pen.text(&when::friendly(folder.last, now, offset));
        }
        Line::File(file, read) => {
            pen.about(file, false);
            pen.tip(|| (*file).to_owned());
            pen.quiet(true);
            let name = file.rsplit('\\').next().unwrap_or(file);
            pen.name(&format!("        {name}"), "");
            pen.skip();
            pen.number(&read_words(read.bytes));
            pen.text(&when::friendly(read.last, now, offset));
        }
        Line::More(n) => {
            pen.about("more", false);
            pen.quiet(true);
            pen.name(&format!("        and {n} more, all of them in the table you can save"), "");
        }
    });
    for (i, response) in &answer.rows {
        let Line::File(file, _) = &lines[*i] else { continue };
        response.context_menu(|ui| {
            ui.set_min_width(200.0);
            if menu_row(ui, Icon::Folder, accent(), true, "Show the file") {
                win::show_in_folder(std::path::Path::new(file));
                ui.close_menu();
            }
        });
    }
    let clicked = answer.clicked.and_then(|i| if let Line::Folder(folder) = &lines[i] { Some(folder.name.clone()) } else { None });
    if let Some(name) = clicked {
        page.folder = if page.folder.as_ref() == Some(&name) { None } else { Some(name) };
    }
}

/// The files are only written down when somebody wants it.
fn ask_for_files(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let on = state.settings.trail_files;
    let room = ui.available_width();
    let width = room.min(470.0);
    if let Some(height) = room_left(ui) {
        ui.add_space(((height - 120.0) / 2.0).max(4.0));
    }
    ui.horizontal(|ui| {
        ui.add_space((room - width) / 2.0);
        ui.vertical_centered(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 7.0;
            ui.label(RichText::new("Which of your files does it read?").size(13.0).strong().color(TEXT()));
            let text = if on {
                "Windows reports to administrators only which files a program reads. Start Pulse as administrator, and it writes them down from then on."
            } else {
                "Pulse can write down which of your files every program reads: the names and how much, never what stands in them. Files of Windows and of the programs themselves are left out. It needs administrator rights and a little of the processor."
            };
            ui.add(egui::Label::new(RichText::new(text).size(11.0).color(MUTED())).wrap());
            if !on && action_button(ui, Some(Icon::Play), "Write them down from now on", accent(), true).clicked() {
                state.settings.trail_files = true;
            }
            if on && !cx.elevated && ghost_button(ui, Some(Icon::Shield), "Restart as administrator", AMBER).clicked() {
                tabs::relaunch(ui.ctx(), state, cx.args, Tab::Privacy, &["--section", "trail"]);
            }
        });
    });
}

// ---- when it sent ----------------------------------------------------------------------------------------

fn color_of(there: Option<bool>) -> Color32 {
    match there {
        Some(true) => HERE,
        Some(false) => AWAY,
        None => Color32::from_gray(if dark() { 130 } else { 150 }),
    }
}

/// A field for every hour: the more went out, the stronger its colour. For a single day bars.
fn hours(ui: &mut Ui, view: &View, height: f32) {
    const LEGEND: f32 = 18.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height.max(80.0)), Sense::hover());
    let painter = ui.painter();
    let mut x = area.left();
    for (there, words) in [(Some(true), "somebody at the PC"), (Some(false), "nobody"), (None, "not known")] {
        let color = color_of(there);
        painter.rect_filled(Rect::from_min_size(pos2(x, area.top() + 3.0), vec2(9.0, 9.0)), 2.0, color);
        let end = painter.text(pos2(x + 14.0, area.top() + 7.5), Align2::LEFT_CENTER, words, FontId::proportional(10.0), MUTED()).right();
        x = end + 14.0;
    }
    let Some(row) = view.row() else { return };
    let days = row.cells.len();
    let most = row.cells.iter().flatten().map(|hour| hour.up).max().unwrap_or(0);
    let plot = Rect::from_min_max(pos2(area.left() + 46.0, area.top() + LEGEND), pos2(area.right() - 2.0, area.bottom() - 15.0));
    if plot.height() < 20.0 || plot.width() < 100.0 || days == 0 {
        return;
    }
    if most == 0 {
        let words = match (row.amount.up > 0, trail::hub().reads()) {
            (true, true) => "The hours are being read out of the record of Windows",
            (true, false) => "The hours are not known",
            _ => "It has sent nothing in this time",
        };
        painter.text(plot.center(), Align2::CENTER_CENTER, words, FontId::proportional(11.5), MUTED());
        return;
    }
    let slot = vec2(plot.width() / 24.0, plot.height() / days as f32);
    let there = |day: usize, hour: usize| view.picture.there.get(day).and_then(|hours| hours[hour]);
    if days == 1 {
        painter.rect_filled(plot, 4.0, chart_bg());
        painter.text(pos2(plot.left() - 6.0, plot.top() + 5.0), Align2::RIGHT_CENTER, spoken(most), FontId::proportional(9.0), DIM());
        painter.text(pos2(plot.left() - 6.0, plot.bottom() - 5.0), Align2::RIGHT_CENTER, "0", FontId::proportional(9.0), DIM());
        for (hour, amount) in row.cells[0].iter().enumerate().filter(|(_, amount)| amount.up > 0) {
            let high = ((plot.height() - 4.0) * (amount.up as f64 / most.max(1) as f64) as f32).max(1.5);
            let bar = Rect::from_min_max(pos2(plot.left() + (hour as f32 + 0.15) * slot.x, plot.bottom() - high), pos2(plot.left() + (hour as f32 + 0.85) * slot.x, plot.bottom()));
            painter.rect_filled(bar, 2.0, color_of(there(0, hour)));
        }
    } else {
        let gap = if slot.y > 9.0 { 1.5 } else { 0.75 };
        // the names of the days need this much room
        let every = (13.0 / slot.y).ceil().max(1.0) as usize;
        for (day, hours) in row.cells.iter().enumerate() {
            let top = plot.top() + day as f32 * slot.y;
            // counted from the last day, so that today always has its name
            if (days - 1 - day) % every == 0 {
                let number = view.picture.question.first + day as i64;
                let words = if days <= 7 { format!("{} {}", when::weekday(number as f64 * DAY_S, 0), when::civil(number as f64 * DAY_S, 0).day) } else { when::day(number as f64 * DAY_S, 0) };
                painter.text(pos2(plot.left() - 6.0, top + slot.y / 2.0), Align2::RIGHT_CENTER, words, FontId::proportional(9.5), DIM());
            }
            for (hour, amount) in hours.iter().enumerate() {
                let field = Rect::from_min_size(pos2(plot.left() + hour as f32 * slot.x, top), slot).shrink(gap);
                painter.rect_filled(field, 2.0, faint(5));
                if amount.up > 0 && most > 0 {
                    // the root lets a little be seen beside a lot
                    let strength = (amount.up as f64 / most as f64).sqrt() as f32;
                    painter.rect_filled(field, 2.0, color_of(there(day, hour)).gamma_multiply(0.18 + 0.82 * strength));
                }
            }
        }
    }
    for hour in [0, 6, 12, 18, 24] {
        let align = if hour == 0 { Align2::LEFT_CENTER } else if hour == 24 { Align2::RIGHT_CENTER } else { Align2::CENTER_CENTER };
        painter.text(pos2(plot.left() + hour as f32 * slot.x, area.bottom() - 6.0), align, format!("{hour}:00"), FontId::proportional(9.5), DIM());
    }
    let Some(at) = zoom::pointer(ui).filter(|at| plot.contains(*at)) else { return };
    let (day, hour) = ((((at.y - plot.top()) / slot.y) as usize).min(days - 1), (((at.x - plot.left()) / slot.x) as usize).min(23));
    let amount: Amount = row.cells[day][hour];
    let date = (view.picture.question.first + day as i64) as f64 * DAY_S;
    let who = match there(day, hour) {
        Some(true) => "somebody was at the PC",
        Some(false) => "nobody touched the PC",
        None => "whether anybody was there is not known",
    };
    let rows = [
        Readout::plain(format!("{} {}, {hour}:00 to {}:00", when::weekday(date, 0), when::day(date, 0), hour + 1), TEXT()),
        Readout { text: format!("sent  {}", spoken(amount.up)), color: MUTED(), dot: Some(color_of(there(day, hour))) },
        Readout::plain(format!("received  {}", spoken(amount.down)), MUTED()),
        Readout::plain(who.to_owned(), DIM()),
    ];
    chart::readout(ui, ui.id().with("trail_hour"), area, plot.left() + (hour as f32 + 1.0) * slot.x, &rows);
}

// ---- the program that is looked at --------------------------------------------------------------------------

/// "never", "3 times, last Tue 14:05" or "right now".
fn uses(row: &Row, organ: Organ, now: f64, offset: i64) -> String {
    let Ok(state) = privacy::hub().lock() else { return NOTHING.to_owned() };
    let mine: Vec<&privacy::Use> = state.book.uses.iter().filter(|used| used.sense == organ && trailview::family_of(&used.program) == row.family).collect();
    match (mine.len(), mine.iter().max_by(|a, b| a.since.total_cmp(&b.since))) {
        (_, Some(last)) if last.until.is_none() => "in use right now".to_owned(),
        (1, Some(last)) => format!("once, {}", when::friendly(last.since, now, offset)),
        (n, Some(last)) => format!("{n} times, last {}", when::friendly(last.since, now, offset)),
        _ => "never, as far as Pulse knows".to_owned(),
    }
}

fn seal_words(seal: Option<&Seal>) -> (String, Color32) {
    match seal {
        Some(Seal::Good(signer)) if signer.is_empty() => ("signature is valid".to_owned(), GREEN),
        Some(Seal::Good(signer)) => (format!("signed: {signer}"), GREEN),
        Some(Seal::None) => ("not signed".to_owned(), AMBER),
        Some(seal @ Seal::Broken(..)) => (format!("signature: {}", seal.words()), RED),
        Some(Seal::Unread) => ("its file could not be read".to_owned(), MUTED()),
        None => ("signature not read yet".to_owned(), MUTED()),
    }
}

fn facts(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, page: &Page) {
    let (now, offset) = (cx.snap.t_unix, cx.utc_offset);
    let Some(row) = page.view.row() else {
        nothing_to_show(ui, Icon::List, "No program yet", "Click a program in the list.");
        return;
    };
    ui.spacing_mut().item_spacing.y = 5.0;
    if state.blocker.speaks(now) {
        state.blocker.message(ui, now);
    }
    let file = is_file(&row.file);
    ui.horizontal(|ui| {
        let (place, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        if file {
            appicon::draw_file(ui, place, &row.file, &row.name);
        } else {
            icons::draw(ui.painter(), place.shrink(3.0), Icon::Gear, MUTED());
        }
        let half = ui.available_width() * 0.5;
        let (name, font) = fit_text(ui.painter(), &row.name, 14.0, 11.0, half, TEXT());
        ui.label(RichText::new(name).font(font).strong().color(TEXT()));
        if file {
            let seal = trust::seal_of(&row.file);
            let (words, color) = seal_words(seal.as_ref());
            status_pill(ui, &words, color, false).on_hover_text("Who has signed the program file. A name here means that Windows has checked it and that nobody has changed the file since.");
        }
    });
    let doubt = page.doubts.get(&row.family);
    if let Some(doubt) = doubt {
        notice(ui, Icon::Warn, doubt.color(), &doubt.text);
    }
    let mut list: Vec<(&'static str, String)> = Vec::new();
    if file {
        list.push(("File", row.file.clone()));
        list.push(("Lies in", program_origin(&row.file).to_owned()));
    }
    list.push(("Camera", uses(row, Organ::Camera, now, offset)));
    list.push(("Microphone", uses(row, Organ::Microphone, now, offset)));
    let count: usize = row.folders.iter().map(|folder| folder.files.len()).sum();
    let secret = row.folders.iter().any(|folder| folder.secret);
    list.push(("Your files", if count > 0 {
        let bytes: u64 = row.folders.iter().map(|folder| folder.bytes).sum::<u64>() + row.more;
        let files = if count == 1 { "1 file".to_owned() } else { format!("{} files", group_thousands(count as u64)) };
        let how = if bytes > 0 { format!("read, {}", spoken(bytes)) } else { "opened".to_owned() };
        format!("{files} {how}{}", if secret { ", the profile of a browser among them" } else { "" })
    } else if state.settings.trail_files {
        "none was seen".to_owned()
    } else {
        "not written down".to_owned()
    }));
    if row.amount.up > 0 && row.seen.up > 0 {
        let share = (row.seen.up as f64 / row.amount.up as f64).min(1.0) as f32;
        list.push(("Places known", format!("for {} of what it sent", percent(share))));
    }
    let (path, name, family) = (row.file.clone(), row.name.clone(), row.family.clone());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if file {
            let known = privacy::is_known(&state.settings, &path);
            let (words, tip) = match known {
                true => ("Known", "Pulse does not mark it and sends no messages about it. A click ends that."),
                false => ("I know it", "Pulse does not mark it any more and sends no messages about it."),
            };
            let button = if doubt.is_some() { action_button(ui, Some(Icon::Check), words, GREEN, true) } else { ghost_button(ui, Some(Icon::Check), words, if known { GREEN } else { accent() }) };
            if button.on_hover_text(tip).clicked() {
                privacy::know(&mut state.settings, &path, !known);
            }
            state.blocker.button(ui, &path, now);
            if ghost_button(ui, Some(Icon::Folder), "Show its file", accent()).clicked() {
                win::show_in_folder(std::path::Path::new(&path));
            }
        }
        if ghost_button(ui, Some(Icon::Data), "By the day", accent()).on_hover_text("How much it has loaded and sent, on the page \"Data usage\"").clicked() {
            state.data.choose(ui.ctx(), family);
            state.actions.open_tab = Some(Tab::Data);
        }
        if file && ghost_button(ui, Some(Icon::List), "In Processes", accent()).on_hover_text("What it uses now, how to end it and how to limit it").clicked() {
            let file = path.rsplit(['\\', '/']).next().unwrap_or(&name);
            state.processes.find(file.strip_suffix(".exe").unwrap_or(file));
            state.actions.open_tab = Some(Tab::Processes);
        }
    });
    ui.add_space(1.0);
    fact_rows(ui, &list, 1, 84.0);
}

// ==== the ways into this PC ==============================================================================

pub fn ways_page(ui: &mut Ui, cx: &TabCtx, state: &mut TabState, sheet: &mut Sheet) {
    let (report, busy) = {
        let hub = waysin::hub();
        (hub.report.clone(), hub.busy)
    };
    let doors: &[Door] = report.as_ref().map_or(&[], |report| &report.doors);
    card(ui, |ui| ways_hero(ui, doors, busy, sheet));
    ui.add_space(BETWEEN - ui.spacing().item_spacing.y);
    let note = report.as_ref().map(|report| format!("looked at {}", when::time(report.at, cx.utc_offset)));
    let mut step = None;
    if cx.fit {
        let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
        panel(ui, area, "ONE BY ONE", note.as_deref(), |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "ways_in", height, |ui| step = ways(ui, doors, Some(height)));
        });
    } else {
        card(ui, |ui| {
            section(ui, "ONE BY ONE", note.as_deref());
            step = ways(ui, doors, None);
        });
    }
    match step {
        Some(Step::Open(what)) => win::shell_open(what),
        Some(Step::Network) => tabs::open_network_page(ui, "connections"),
        Some(Step::Pcs) => crate::tabs_pcs::ask(ui.ctx()),
        Some(Step::Raise) => tabs::relaunch(ui.ctx(), state, cx.args, Tab::Privacy, &["--section", "ways"]),
        Some(Step::Hosts) => win::show_in_folder(&std::path::Path::new(&crate::sources::wincheck::windows_folder()).join(r"System32\drivers\etc\hosts")),
        None => {}
    }
}

fn ways_hero(ui: &mut Ui, doors: &[Door], busy: bool, sheet: &mut Sheet) {
    let count = |level: Level| doors.iter().filter(|door| door.level == level).count();
    let (inside, open, closed) = (count(Level::Bad), count(Level::Warn), count(Level::Good));
    // the last line is about what cannot be seen
    let known = count(Level::Info).saturating_sub(1);
    let all = inside + open + known + closed;
    let color = if inside > 0 { RED } else if open > 0 { AMBER } else { GREEN };
    let tiles: Vec<(String, &str, Color32, String)> = vec![
        ((inside + open).to_string(), "open", color, "Ways that lead into this PC now. Fine if you have opened them yourself.".to_owned()),
        (known.to_string(), "worth knowing", BLUE, "Nothing wrong with them, but good to know.".to_owned()),
        (closed.to_string(), "closed", GREEN, "Nobody gets in this way.".to_owned()),
    ];
    let words = if doors.is_empty() {
        "Pulse looks at every way that leads into this PC from outside.".to_owned()
    } else if inside + open > 0 {
        let names: Vec<String> = doors.iter().filter(|door| matches!(door.level, Level::Warn | Level::Bad)).map(|door| door.title.to_lowercase()).collect();
        format!("Look at these first: {}. The buttons open the setting of Windows, Pulse changes nothing by itself.", names.join(", "))
    } else {
        "None of the ways that Pulse knows stands open. The buttons open the setting of Windows, Pulse changes nothing by itself.".to_owned()
    };
    ui.horizontal(|ui| {
        if ui.available_width() > 420.0 {
            let share = if all > 0 { (closed + known) as f32 / all as f32 } else { 0.0 };
            let full = tabs::anim(ui, Id::new("ways_ring"), share);
            progress_ring(ui, 84.0, full.max(0.02), color, &if all > 0 { (closed + known).to_string() } else { dash() }, &format!("of {all} are fine"));
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            const TILE: f32 = 100.0;
            let wide = ui.available_width() > 760.0;
            let text_w = if wide { ui.available_width() - tiles.len() as f32 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Ways into this PC").size(18.0).strong().color(TEXT()));
                        match (doors.is_empty(), inside, open) {
                            (true, ..) => status_pill(ui, "looking", BLUE, true),
                            (_, 1.., _) => status_pill(ui, "somebody is in", RED, true),
                            (_, _, 0) => status_pill(ui, "none is open", GREEN, false),
                            (_, _, 1) => status_pill(ui, "one is open", AMBER, false),
                            (_, _, n) => status_pill(ui, &format!("{n} are open"), AMBER, false),
                        };
                    });
                    ui.add(egui::Label::new(RichText::new(words).size(11.5).color(MUTED())).wrap());
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (value, caption, color, tip) in &tiles {
                        number_tile(ui, TILE, value, caption, *color).on_hover_text(tip);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                tabs_privacy::sheets(ui, sheet);
                ui.add_space(8.0);
                if !doors.is_empty() && ghost_button(ui, Some(Icon::Refresh), if busy { "Looking …" } else { "Look again" }, accent()).clicked() {
                    waysin::look_again();
                }
            });
        });
    });
}

/// Every way in as a line, those that stand open first. The button that was clicked leads somewhere.
fn ways(ui: &mut Ui, doors: &[Door], height: Option<f32>) -> Option<Step> {
    if doors.is_empty() {
        nothing_to_show(ui, Icon::Shield, "Looking", "It takes a few seconds.");
        return None;
    }
    let gap = 4.0;
    ui.spacing_mut().item_spacing.y = gap;
    let mut step = None;
    if ui.available_width() < 860.0 {
        for door in doors {
            step = step.or(way_below(ui, door));
        }
        return step;
    }
    let count = doors.len() as f32;
    let row = height.filter(|_| !zoom::in_sheet()).map_or(46.0, |height| ((height - 2.0 - gap * (count - 1.0)) / count).floor().clamp(38.0, 66.0));
    for door in doors {
        // the sheet has room for everything
        let lines = if zoom::in_sheet() { door.list.len() } else { 0 };
        step = step.or(way(ui, door, row.max(12.0 + 14.0 * lines as f32)));
    }
    step
}

/// Text in at most so many lines, and whether something of it is missing.
fn few_lines(ui: &Ui, text: &str, size: f32, color: Color32, width: f32, lines: usize) -> (std::sync::Arc<egui::Galley>, bool) {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), color, width);
    job.wrap.max_rows = lines.max(1);
    let galley = ui.painter().layout_job(job);
    let cut = galley.elided;
    (galley, cut)
}

/// One way in a wide card: what it is, what it is about, whether it is open, and the way to the setting.
fn way(ui: &mut Ui, door: &Door, height: f32) -> Option<Step> {
    const SIGN: f32 = 118.0;
    const BUTTON: f32 = 150.0;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let color = level_color(door.level);
    let open = matches!(door.level, Level::Warn | Level::Bad);
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, if open { color.gamma_multiply(0.09) } else { faint(4) });
    painter.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 7.0), vec2(3.0, rect.height() - 14.0)), 1.5, color);
    let sign = Rect::from_center_size(pos2(rect.left() + 26.0, rect.center().y), vec2(28.0, 28.0));
    painter.rect_filled(sign, 8.0, color.gamma_multiply(0.16));
    icons::draw(painter, sign.shrink(7.0), icons::for_title(door.title), color);

    let left = sign.right() + 12.0;
    let edge = rect.right() - 10.0 - BUTTON - SIGN;
    // the list gets what it needs, the words get the rest
    let longest = door.list.iter().map(|item| painter.layout_no_wrap(item.clone(), FontId::proportional(10.5), TEXT()).size().x).fold(0.0, f32::max) + 26.0;
    let fits = ((height - 8.0) / 14.0).floor().max(1.0) as usize;
    let all = edge - left - 14.0;
    let list_w = if door.list.is_empty() { 0.0 } else { (longest * door.list.len().div_ceil(fits).min(3) as f32).clamp(150.0, all * 0.46) };
    let words_w = (all - list_w).floor();
    let lines = ((height - 24.0) / 13.0).floor().max(1.0) as usize;
    let (text, mut cut) = few_lines(ui, &door.text, 10.5, MUTED(), words_w, lines);
    let high = 15.0 + text.size().y;
    let top = rect.center().y - high / 2.0;
    painter.text(pos2(left, top + 6.5), Align2::LEFT_CENTER, door.title, FontId::proportional(11.5), TEXT());
    painter.galley(pos2(left, top + 15.0), text, MUTED());

    if !door.list.is_empty() {
        // short ones stand beside each other when there are too many for one column
        let columns = if door.list.len() > fits { ((1.2 * list_w / longest).floor() as usize).max(1) } else { 1 };
        let column_w = list_w / columns as f32;
        let shown = if door.list.len() > fits * columns { fits * columns - 1 } else { door.list.len() };
        let mut lines: Vec<(String, bool)> = door.list.iter().take(shown).map(|item| (item.clone(), true)).collect();
        if shown < door.list.len() {
            cut = true;
            lines.push((if shown == 0 { format!("{} of them", door.list.len()) } else { format!("and {} more", door.list.len() - shown) }, false));
        }
        let begin = rect.center().y - lines.len().min(fits) as f32 * 7.0 + 7.0;
        for (n, (item, own)) in lines.iter().enumerate() {
            let at = pos2(left + words_w + 14.0 + (n / fits) as f32 * column_w, begin + (n % fits) as f32 * 14.0);
            if *own {
                painter.circle_filled(at + vec2(3.0, 0.0), 2.0, color);
            }
            let ink = if *own { TEXT() } else { DIM() };
            let (words, font) = fit_text(painter, item, 10.5, 9.5, column_w - 20.0, ink);
            cut |= words != *item;
            painter.text(at + vec2(12.0, 0.0), Align2::LEFT_CENTER, words, font, ink);
        }
    }

    let mut pill = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(edge, rect.top()), pos2(edge + SIGN - 8.0, rect.bottom()))).layout(Layout::left_to_right(Align::Center)));
    status_pill(&mut pill, &door.word, color, door.level == Level::Bad);
    let mut step = None;
    if let Some((words, leads)) = door.step {
        let place = Rect::from_min_max(pos2(rect.right() - 10.0 - BUTTON, rect.top()), pos2(rect.right() - 10.0, rect.bottom()));
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(Layout::right_to_left(Align::Center)));
        if ghost_button(&mut side, None, words, if open { color } else { accent() }).clicked() {
            step = Some(leads);
        }
    }
    if cut {
        response.on_hover_text(std::iter::once(door.text.clone()).chain(door.list.iter().cloned()).collect::<Vec<_>>().join("\n"));
    }
    step
}

/// The same in a narrow card: everything below each other.
fn way_below(ui: &mut Ui, door: &Door) -> Option<Step> {
    let color = level_color(door.level);
    let open = matches!(door.level, Level::Warn | Level::Bad);
    let mut step = None;
    let back = if open { color.gamma_multiply(0.09) } else { faint(4) };
    egui::Frame::new().fill(back).corner_radius(8.0).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            let (sign, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            icons::draw(ui.painter(), sign.shrink(2.0), icons::for_title(door.title), color);
            ui.label(RichText::new(door.title).size(11.5).color(TEXT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| status_pill(ui, &door.word, color, door.level == Level::Bad));
        });
        ui.add(egui::Label::new(RichText::new(&door.text).size(10.5).color(MUTED())).wrap());
        for item in &door.list {
            ui.add(egui::Label::new(RichText::new(item).size(10.5).color(TEXT())).wrap());
        }
        if let Some((words, leads)) = door.step {
            if ghost_button(ui, None, words, if open { color } else { accent() }).clicked() {
                step = Some(leads);
            }
        }
    });
    step
}

// ==== the settings =========================================================================================

/// The card in the settings.
pub fn settings_card(ui: &mut Ui, set: &mut UserSettings) -> bool {
    section_icon(ui, Icon::Eye, "WHERE YOUR DATA GOES", None);
    switch_row(ui, &mut set.trail_on, "Write down where programs send data", "The computers they talk to, how much and when, and whether anybody was at the PC. It stays on this PC.");
    ui.add_enabled_ui(set.trail_on, |ui| {
        switch_row(ui, &mut set.trail_files, "Your files that they read, too", "Only the names and how much was read. Needs administrator rights and a little of the processor.");
    });
    let ages = [("14", "2 weeks", ""), ("30", "1 month", ""), ("60", "2 months", ""), ("365", "1 year", "")];
    if let Some(key) = choice_field(ui, "Keep the days for", "", &set.trail_days.to_string(), &ages) {
        set.trail_days = key.parse().unwrap_or(60);
    }
    let mut open = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        open = ghost_button(ui, Some(Icon::Eye), "Open the page", accent()).clicked();
        if sure_button(ui, Icon::Trash, "Delete everything of it", "Really delete it?") {
            trail::delete_all();
        }
    });
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_never_made_larger() {
        assert_eq!([1.0, 0.99999, 0.9997, 0.5, 0.0].map(percent), ["100 %", "99.9 %", "99.9 %", "50.0 %", "0.0 %"]);
    }

    #[test]
    fn a_second_look_has_its_reasons() {
        let row = |file: &str, up: u64, secret: bool| Row {
            file: file.to_owned(),
            amount: Amount { down: 0, up },
            away: up / 2,
            folders: vec![Folder { name: "Profile of Chrome".to_owned(), secret, ..Folder::default() }],
            ..Row::default()
        };
        let (signed, none) = (Seal::Good("Somebody".to_owned()), Seal::None);
        let tool = r"C:\Users\a\AppData\Local\Temp\x\tool.exe";
        assert_eq!(Doubt::of(&row(tool, 9_000_000, false), Some(&signed)), None);
        // unsigned, but it has hardly said a word; or nobody has looked yet
        assert_eq!(Doubt::of(&row(tool, 9_000, false), Some(&none)), None);
        assert_eq!(Doubt::of(&row(tool, 9_000_000, false), None), None);
        let doubt = Doubt::of(&row(tool, 9_000_000, false), Some(&none)).unwrap();
        assert!(!doubt.serious && doubt.short == "not signed");
        assert_eq!(doubt.text, "Worth a look: not signed, 4 MB sent while nobody was here, runs from the TEMP folder.");
        // whoever goes into the profile of a browser is looked at, signed or not
        assert!(Doubt::of(&row(tool, 0, true), Some(&none)).is_some_and(|doubt| doubt.serious && doubt.text.contains("opened the profile of Chrome, where")));
        assert!(Doubt::of(&row(tool, 0, true), Some(&signed)).is_some_and(|doubt| !doubt.serious && doubt.text.contains("Virus scanners")));
    }

    #[test]
    fn what_a_list_cannot_say() {
        let place = |up: u64| Place { host: "a".to_owned(), amount: Amount { down: 0, up }, ..Place::default() };
        let row = |file: &str, all: u64, seen: u64| Row { file: file.to_owned(), amount: Amount { down: 0, up: all }, seen: Amount { down: 0, up: seen }, places: vec![place(seen)], ..Row::default() };
        assert!(remark(&row(r"C:\x\chrome.exe", 5, 5), true).is_some_and(|words| words.contains("browser")));
        assert!(remark(&row(r"C:\x\a.exe", 90_000_000, 0), false).is_some_and(|words| words.starts_with("Without administrator")));
        let words = remark(&row(r"C:\x\a.exe", 90_000_000, 30_000_000), true).unwrap();
        assert!(words.contains("Of 30 MB") && words.contains("60 MB left"), "{words}");
        assert_eq!(remark(&row(r"C:\x\a.exe", 90_000_000, 89_900_000), true), None);
    }
}
