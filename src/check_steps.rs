//! The steps of the check at work: what is drawn for each, what it listens to, and what it has found.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use egui::{pos2, vec2, Align2, Color32, Context, FontId, Id, Pos2, Rect, Sense, Shape, StrokeKind, Ui, Vec2};

use crate::check::{self, Finding, Here, Sold, Step, Weight};
use crate::check_art::{self as art, Sound};
use crate::check_screen;
use crate::check_work::{testable, LoadTest, MemoryTest};
use crate::edid::Link;
use crate::hearing::{Recording, PIECE, RATE};
use crate::icons::Icon;
use crate::keyboard::{self, Button, Cap, Event, What, NO_PLACE};
use crate::sockets::{Seen, Watch};
use crate::sounds::{self, Piece};
use crate::sources::finger::{Touch, Waiting};
use crate::sources::{keys, win};
use crate::tabs::{self, TabCtx};
use crate::theme::*;
use crate::widgets::*;
use crate::{drive_card, zoom};

/// How long the microphone listens.
const LISTEN_S: f32 = 5.0;
const MEMORY_S: f64 = 50.0;
const LOAD_S: f32 = 120.0;

/// Everything the steps have collected so far.
#[derive(Default)]
pub struct Work {
    pub keys: Keys,
    pointer: Field,
    pub buttons: Buttons,
    touch: Field,
    fingers: Fingers,
    pub screen: check_screen::View,
    recording: Option<Recording>,
    sockets: Option<Watch>,
    /// What was seen before the watch began anew.
    pub seen: Seen,
    dead_sockets: Vec<String>,
    others: Others,
    waiting: Option<Waiting>,
    pub felt: usize,
    sensor_error: Option<u32>,
    memory: Option<MemoryTest>,
    load: Option<LoadTest>,
    drain: Drain,
    polled: f64,
    bluetooth: Option<Option<bool>>,
    /// The sockets are those of a picture for the guide.
    made_up: bool,
}

// ---- keyboard ---------------------------------------------------------------------------------------------

/// Two presses of one key within so many milliseconds are one press of a worn key.
const TWICE_MS: u32 = 35;
/// Nobody holds a key for so long while trying every one of them.
const HANGS_S: f64 = 8.0;

#[derive(Default)]
pub struct Keys {
    /// Which keyboard is drawn; None until it was guessed.
    shape: Option<(bool, bool)>,
    tried: BTreeSet<u16>,
    /// Marked by the user: it does nothing.
    dead: BTreeSet<u16>,
    twice: BTreeMap<u16, u32>,
    hanging: BTreeSet<u16>,
    /// Held down since when.
    down: HashMap<u16, f64>,
    let_go: HashMap<u16, u32>,
    /// Keys for sound and the like, which every keyboard has somewhere else.
    others: Vec<&'static str>,
}

impl Keys {
    fn take(&mut self, event: Event, now: f64) {
        let What::Key { place, kind, down, again } = event.what else { return };
        if let Some(name) = keyboard::special(kind) {
            if !self.others.contains(&name) {
                self.others.push(name);
            }
            return;
        }
        if place >= NO_PLACE {
            return;
        }
        if !down {
            self.down.remove(&place);
            self.let_go.insert(place, event.ms);
            // some keys only tell when they are let go
            self.tried.insert(place);
            return;
        }
        if again {
            if self.down.get(&place).is_some_and(|since| now - since > HANGS_S) {
                self.hanging.insert(place);
            }
            return;
        }
        if self.let_go.get(&place).is_some_and(|before| event.ms.wrapping_sub(*before) < TWICE_MS) {
            *self.twice.entry(place).or_default() += 1;
        }
        self.down.insert(place, now);
        self.tried.insert(place);
        self.dead.remove(&place);
        // only the keyboard of Europe has this one
        if place == 0x56 {
            if let Some(shape) = &mut self.shape {
                shape.0 = true;
            }
        }
    }

    /// Esc is held to go on: for a PC whose pointer cannot be moved.
    pub fn wants_to_go_on(&self, now: f64) -> bool {
        const ESC: u16 = 0x01;
        self.down.get(&ESC).is_some_and(|since| now - since > 2.0)
    }

    fn caps(&self) -> Vec<Cap> {
        let (iso, pad) = self.shape.unwrap_or_default();
        keyboard::caps(iso, pad)
    }

    fn name(&self, place: u16) -> String {
        let written = keys::letter(place).map(|letter| letter.to_uppercase().to_string());
        written.or_else(|| self.caps().iter().find(|cap| cap.place == place).map(|cap| cap.name.to_owned())).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("0x{place:02x}"))
    }

    fn names(&self, places: impl Iterator<Item = u16>) -> String {
        places.map(|place| self.name(place)).collect::<Vec<_>>().join(", ")
    }

    /// Keys that every keyboard has: tried, and all.
    fn count(&self) -> (usize, usize) {
        let caps = self.caps();
        let needed = caps.iter().filter(|cap| cap.needed);
        (needed.clone().filter(|cap| self.tried.contains(&cap.place)).count(), needed.count())
    }

    fn found(&self) -> Vec<Finding> {
        let mut found = Vec::new();
        let mut add = |weight: Weight, words: String, means: &str| found.push(Finding { words, means: means.to_owned(), weight });
        if !self.dead.is_empty() {
            let names = self.names(self.dead.iter().copied());
            let one = self.dead.len() == 1;
            add(if self.dead.len() > 2 { Weight::Big } else { Weight::Middle }, format!("Key{} without effect: {names}", if one { "" } else { "s" }), "On most laptops the whole keyboard has to be replaced. Look up what one costs for this model.");
        }
        if !self.twice.is_empty() {
            add(Weight::Middle, format!("One press counts twice: {}", self.names(self.twice.keys().copied())), "The contact below the key is worn. It gets worse with time.");
        }
        if !self.hanging.is_empty() {
            add(Weight::Middle, format!("Did not let go: {}", self.names(self.hanging.iter().copied())), "The key sticks, or something was spilled on it.");
        }
        found
    }

    fn facts(&self) -> Vec<(String, String)> {
        let (tried, all) = self.count();
        let mut facts = vec![("Keys tried".to_owned(), format!("{tried} of {all}"))];
        let missing: Vec<u16> = self.caps().iter().filter(|cap| cap.needed && !self.tried.contains(&cap.place)).map(|cap| cap.place).collect();
        if !missing.is_empty() && missing.len() <= 14 && tried > 0 {
            facts.push(("Not tried".to_owned(), self.names(missing.into_iter())));
        }
        if !self.others.is_empty() {
            facts.push(("Also heard".to_owned(), self.others.join(", ")));
        }
        facts
    }
}

/// For keys that are drawn too small for their name.
fn short_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "Backspace" => "Back",
        "Caps Lock" => "Caps",
        "Enter" => "Ent",
        "Home" => "Hm",
        "Menu" => "Mn",
        "Pause" => "Ps",
        "PgDn" => "PD",
        "PgUp" => "PU",
        "PrtSc" => "Prt",
        "Scroll" => "Scr",
        _ => return None,
    })
}

fn keyboard_board(ui: &mut Ui, rect: Rect, work: &mut Keys, color: Color32, now: f64) {
    let (iso, pad) = work.shape.unwrap_or_default();
    let caps = keyboard::caps(iso, pad);
    let inner = rect.shrink2(vec2(14.0, 12.0));
    let unit = (inner.width() / keyboard::width(pad)).min(inner.height() / keyboard::ROWS).min(58.0);
    let size = vec2(keyboard::width(pad), keyboard::ROWS) * unit;
    let origin = (inner.center() - size / 2.0).round();
    let body = Rect::from_min_size(origin, size).expand(8.0).intersect(rect.shrink(2.0));
    ui.painter().rect_filled(body, 10.0, lerp_color(CARD(), color, 0.07));
    ui.painter().rect_stroke(body, 10.0, stroke(1.2, color.gamma_multiply(0.4)), StrokeKind::Inside);
    for cap in caps {
        let place = Rect::from_min_size(origin + vec2(cap.x, cap.y) * unit, vec2(cap.w, cap.h) * unit).shrink(1.6);
        let held = work.down.contains_key(&cap.place);
        let (dead, tried) = (work.dead.contains(&cap.place), work.tried.contains(&cap.place));
        let odd = work.twice.contains_key(&cap.place) || work.hanging.contains(&cap.place);
        let ink = if dead { RED } else if odd { AMBER } else { GREEN };
        // a key that was just pressed glows and fades
        let glow = work.down.get(&cap.place).map_or(0.0, |since| 1.0 - ((now - since) / 0.4).clamp(0.0, 1.0) as f32);
        let name = work.name(cap.place);
        let response = named(ui.interact(place, ui.id().with(("cap", cap.place)), Sense::click()), &format!("Key {name}"));
        let painter = ui.painter();
        if glow > 0.0 {
            painter.rect_stroke(place.expand(1.0 + 5.0 * (1.0 - glow)), 7.0, stroke(2.0, color.gamma_multiply(glow)), StrokeKind::Outside);
        }
        let fill = if held { lerp_color(color, Color32::WHITE, 0.12) } else if dead || tried { lerp_color(CARD(), ink, if dead { 0.5 } else { 0.30 }) } else { lerp_color(CARD(), TEXT(), if response.hovered() { 0.16 } else { 0.07 }) };
        painter.rect_filled(if held { place.translate(vec2(0.0, 1.0)) } else { place }, 5.0, fill);
        let edge = if dead || tried { ink.gamma_multiply(0.85) } else { CARD_BORDER() };
        if cap.needed || tried || dead {
            painter.rect_stroke(place, 5.0, stroke(1.0, edge), StrokeKind::Inside);
        } else {
            // only some keyboards have it
            painter.add(Shape::Vec(Shape::dashed_line(&[place.left_top(), place.right_top(), place.right_bottom(), place.left_bottom(), place.left_top()], stroke(1.0, edge), 3.0, 3.0)));
        }
        let words = if held { Color32::BLACK } else if cap.needed || tried { TEXT() } else { DIM() };
        let arrow = match cap.name {
            "Up" => Some(vec2(0.0, -1.0)),
            "Down" => Some(vec2(0.0, 1.0)),
            "Left" => Some(vec2(-1.0, 0.0)),
            "Right" => Some(vec2(1.0, 0.0)),
            _ => None,
        };
        match arrow {
            Some(aim) => {
                let (tip, side, half) = (place.center() + aim * unit * 0.15, vec2(aim.y, aim.x) * unit * 0.13, aim * unit * 0.07);
                painter.add(Shape::line(vec![tip - aim * unit * 0.14 + side - half * 0.0, tip, tip - aim * unit * 0.14 - side], stroke(1.6, words)));
            }
            None => {
                let largest = if name.chars().count() <= 2 { 0.40 } else { 0.27 } * unit;
                let (mut shown, mut font) = fit_text(painter, &name, largest.clamp(8.0, 17.0), 6.5, place.width() - 3.0, words);
                if let Some(short) = short_name(&name).filter(|_| shown != name) {
                    (shown, font) = fit_text(painter, short, largest.clamp(7.5, 17.0), 6.0, place.width() - 2.0, words);
                }
                painter.text(place.center(), Align2::CENTER_CENTER, shown, font, words);
            }
        }
        if response.clicked() && !work.dead.remove(&cap.place) {
            work.dead.insert(cap.place);
        }
        response.on_hover_text(if dead { "Marked as broken. Click again, or press it, to take that back." } else if tried { "Works. Click it if it is broken after all." } else { "Not pressed yet. Click it if it does nothing." });
    }
}

// ---- pointer and touch ------------------------------------------------------------------------------------

const COLUMNS: usize = 24;
const ROWS: usize = 12;

/// A field that is painted by moving over it.
#[derive(Default)]
struct Field {
    painted: Vec<bool>,
    last: HashMap<u64, Pos2>,
}

impl Field {
    fn paint(&mut self, rect: Rect, who: u64, at: Pos2, wide: f32) {
        self.painted.resize(COLUMNS * ROWS, false);
        let from = self.last.insert(who, at).unwrap_or(at);
        let steps = ((at - from).length() / 6.0).ceil().clamp(1.0, 200.0) as usize;
        for n in 0..=steps {
            let point = from + (at - from) * (n as f32 / steps as f32);
            for aside in [vec2(0.0, 0.0), vec2(wide, 0.0), vec2(-wide, 0.0), vec2(0.0, wide), vec2(0.0, -wide)] {
                let share = (point + aside - rect.min) / rect.size();
                if (0.0..1.0).contains(&share.x) && (0.0..1.0).contains(&share.y) {
                    self.painted[(share.y * ROWS as f32) as usize * COLUMNS + (share.x * COLUMNS as f32) as usize] = true;
                }
            }
        }
    }

    fn lift(&mut self, who: u64) {
        self.last.remove(&who);
    }

    fn share(&self) -> f32 {
        self.painted.iter().filter(|painted| **painted).count() as f32 / (COLUMNS * ROWS) as f32
    }

    fn draw(&self, ui: &Ui, rect: Rect, color: Color32) {
        let cell = rect.size() / vec2(COLUMNS as f32, ROWS as f32);
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                let at = Rect::from_min_size(rect.min + vec2(column as f32, row as f32) * cell, cell).shrink(1.0);
                let painted = self.painted.get(row * COLUMNS + column).copied().unwrap_or(false);
                ui.painter().rect_filled(at, 3.0, if painted { color.gamma_multiply(0.45) } else { faint(7) });
            }
        }
    }
}

#[derive(Default)]
pub struct Buttons {
    pressed: BTreeMap<&'static str, u32>,
    let_go: HashMap<&'static str, u32>,
    /// One click that came twice.
    twice: u32,
    /// The hands are off: since when, where the pointer stood, how far it went.
    rest: Option<(f64, Option<Pos2>, f32)>,
    rested: Option<f32>,
}

const REST_S: f64 = 5.0;

impl Buttons {
    fn take(&mut self, event: Event) {
        match event.what {
            What::Button { button, down } => {
                let name = match button {
                    Button::Left => "Left",
                    Button::Right => "Right",
                    Button::Middle => "Middle",
                    Button::Back => "Back",
                    Button::Forward => "Forward",
                };
                if !down {
                    self.let_go.insert(name, event.ms);
                    return;
                }
                if self.let_go.get(name).is_some_and(|before| event.ms.wrapping_sub(*before) < TWICE_MS) {
                    self.twice += 1;
                }
                *self.pressed.entry(name).or_default() += 1;
            }
            What::Wheel { turn, sideways } if turn != 0.0 => {
                let name = match (sideways, turn > 0.0) {
                    (false, true) => "Scroll up",
                    (false, false) => "Scroll down",
                    _ => "Sideways",
                };
                *self.pressed.entry(name).or_default() += 1;
            }
            _ => {}
        }
    }

    fn found(&self) -> Vec<Finding> {
        let mut found = Vec::new();
        if self.twice > 0 {
            found.push(Finding { words: "One click counts twice".to_owned(), means: "The switch of the button is worn. It opens things you only wanted to mark.".to_owned(), weight: Weight::Middle });
        }
        if self.rested.is_some_and(|moved| moved > 4.0) {
            found.push(Finding { words: "The pointer moves by itself".to_owned(), means: "With the hands off it has to stand still. Clean the touchpad, pull the charger out and try again. If it stays, touchpad or little stick is broken.".to_owned(), weight: Weight::Middle });
        }
        found
    }
}

/// The names of the buttons, and whether every mouse and touchpad has them.
const BUTTONS: [(&str, bool); 8] = [("Left", true), ("Right", true), ("Scroll up", true), ("Scroll down", true), ("Middle", false), ("Sideways", false), ("Back", false), ("Forward", false)];

#[derive(Default)]
struct Fingers {
    now: Vec<u64>,
    most: usize,
}

// ---- sockets and battery ----------------------------------------------------------------------------------

/// What else was plugged in: how it was at first, and whether that changed.
#[derive(Default)]
struct Others {
    charger: Option<bool>,
    charger_changed: bool,
    screens: Option<usize>,
    more_screens: bool,
    cable: Option<bool>,
}

#[derive(Default)]
struct Drain {
    /// Without the charger since when, and what was in it then.
    since: Option<(f64, Option<u32>)>,
    /// Seconds without the charger, and watts taken from the battery.
    longest: f64,
    watts: Option<f32>,
    /// It ran without the charger for long enough.
    done: bool,
}

const DRAIN_S: f64 = 60.0;

// ---- all of them ------------------------------------------------------------------------------------------

fn finding(weight: Weight, words: impl Into<String>, means: impl Into<String>) -> Finding {
    Finding { words: words.into(), means: means.into(), weight }
}

pub fn color_of(step: Step) -> Color32 {
    use crate::check::Group;
    match step.group() {
        Group::Papers => BLUE,
        Group::Outside => TEAL,
        Group::Hands => CYAN,
        Group::Senses => PINK,
        Group::Links => PURPLE,
        Group::Inside => AMBER,
    }
}

pub fn icon_of(step: Step) -> Icon {
    match step {
        Step::Parts => Icon::Chip,
        Step::Owner => Icon::Key,
        Step::Keyboard => Icon::Keyboard,
        Step::Pointer => Icon::Mouse,
        Step::Touch => Icon::Target,
        Step::Screen => Icon::Tv,
        Step::Speakers => Icon::Speaker,
        Step::Microphone => Icon::Microphone,
        Step::Camera => Icon::Camera,
        Step::Finger => Icon::Finger,
        Step::Sockets => Icon::Plug,
        Step::Radio => Icon::Wifi,
        Step::Battery => Icon::Battery,
        Step::Drives => Icon::Disk,
        Step::Memory => Icon::Ram,
        Step::Load => Icon::Thermo,
        Step::Case => Icon::Laptop,
    }
}

impl Work {
    /// Everything that listens, plays or works comes to rest.
    pub fn rest(&mut self, ctx: &Context) {
        keys::listen(ctx, false, false);
        if self.recording.is_some() || sounds::playing().is_some() {
            sounds::stop();
        }
        // nobody needs the voice any more once the step is left
        if let Some(recording) = self.recording.take() {
            recording.stop();
        }
        if let Some(watch) = self.sockets.take() {
            self.keep(watch.seen());
        }
        self.waiting = None;
        self.keys.down.clear();
        self.pointer.last.clear();
        self.touch.last.clear();
        self.buttons.rest = None;
        self.drain.since = None;
        if let Some(memory) = &self.memory {
            memory.stop();
        }
        if let Some(load) = &mut self.load {
            load.end();
        }
        self.screen.close();
    }

    /// What one watch has seen counts for the next one, too.
    fn keep(&mut self, seen: Seen) {
        for (key, device) in seen.tried {
            if !self.seen.tried.iter().any(|(known, _)| *known == key) {
                self.seen.tried.push((key, device));
            }
        }
        if !seen.now.is_empty() {
            self.seen.now = seen.now;
        }
    }

    /// Once per frame, for the step that is open.
    pub fn follow(&mut self, ctx: &Context, step: Step, cx: &TabCtx, here: &Here) {
        let now = ctx.input(|i| i.time);
        let front = ctx.input(|i| i.focused) && !ctx.memory(|m| m.top_modal_layer().is_some());
        keys::listen(ctx, step == Step::Keyboard && front, step == Step::Pointer && front);
        match step {
            Step::Keyboard => {
                if self.keys.shape.is_none() {
                    // a laptop with a wide screen has room for the numbers
                    let wide = here.inside().is_none_or(|panel| panel.size_mm.0 >= 335);
                    self.keys.shape = Some((keys::european(), wide));
                }
                let mut events = keys::take();
                if !keys::EXACT {
                    events.extend(told_by_window(ctx));
                }
                events.into_iter().for_each(|event| self.keys.take(event, now));
                if !front {
                    self.keys.down.clear();
                }
                if !self.keys.down.is_empty() {
                    repaint_in(ctx, std::time::Duration::from_millis(33));
                }
            }
            Step::Pointer => {
                let mut events = keys::take();
                if !keys::EXACT {
                    events.extend(told_by_window(ctx));
                }
                events.into_iter().for_each(|event| self.buttons.take(event));
                self.watch_the_rest(ctx, now);
            }
            Step::Sockets => {
                #[cfg(feature = "samples")]
                if self.made_up {
                    self.plug_in(now);
                }
                if !self.made_up {
                    let watch = self.sockets.get_or_insert_with(|| Watch::start(ctx));
                    let seen = watch.seen();
                    self.keep(seen);
                }
                self.look_at_others(cx, now);
            }
            Step::Radio if now - self.polled > 2.0 => {
                self.polled = now;
                self.bluetooth = Some(crate::sources::whose::bluetooth());
            }
            Step::Finger => {
                match self.waiting.as_ref().map(Waiting::touch) {
                    Some(Touch::Felt) => {
                        self.felt += 1;
                        self.sensor_error = None;
                        self.waiting = (self.felt < 3).then(Waiting::start);
                    }
                    Some(Touch::Failed(code)) => {
                        self.sensor_error = Some(code);
                        self.waiting = None;
                    }
                    Some(Touch::Waiting) => repaint_in(ctx, std::time::Duration::from_millis(60)),
                    None => {}
                }
            }
            Step::Battery => self.watch_the_battery(cx, now),
            Step::Load => {
                if let Some(load) = &mut self.load {
                    if load.follow(cx.snap) {
                        repaint_in(ctx, std::time::Duration::from_millis(50));
                    }
                }
            }
            _ => {}
        }
        self.screen.show(ctx);
    }

    fn watch_the_rest(&mut self, ctx: &Context, now: f64) {
        let Some((since, from, moved)) = &mut self.buttons.rest else { return };
        let at = ctx.input(|i| i.pointer.latest_pos());
        // the hand needs a moment to leave
        if now - *since > 1.0 {
            match (*from, at) {
                (None, Some(at)) => *from = Some(at),
                (Some(from), Some(at)) => *moved = moved.max((at - from).length()),
                _ => {}
            }
        }
        if now - *since > 1.0 + REST_S {
            self.buttons.rested = Some(*moved);
            self.buttons.rest = None;
        }
        repaint_in(ctx, std::time::Duration::from_millis(60));
    }

    fn look_at_others(&mut self, cx: &TabCtx, now: f64) {
        if now - self.polled < 1.0 {
            return;
        }
        self.polled = now;
        let others = &mut self.others;
        if let Some(plugged) = cx.snap.power.ac_online {
            others.charger_changed |= *others.charger.get_or_insert(plugged) != plugged;
        }
        let screens = crate::sources::screens::panels();
        let outside = screens.iter().filter(|panel| panel.link != Link::Inside).count();
        others.more_screens |= outside > *others.screens.get_or_insert(outside) || outside > 0;
        let cable = cx.snap.adapters.iter().any(|a| a.up && a.kind == "Ethernet" && !a.gateways.is_empty());
        others.cable = Some(others.cable.unwrap_or(false) || cable);
    }

    fn watch_the_battery(&mut self, cx: &TabCtx, now: f64) {
        let power = &cx.snap.power;
        let sample = power.battery.as_ref();
        if power.ac_online == Some(false) {
            let (since, _) = *self.drain.since.get_or_insert((now, sample.and_then(|battery| battery.capacity_mwh)));
            self.drain.longest = self.drain.longest.max(now - since);
            if let Some(rate) = sample.and_then(|battery| battery.rate_mw).filter(|rate| *rate < 0) {
                self.drain.watts = Some(-rate as f32 / 1000.0);
            }
            self.drain.done |= now - since >= DRAIN_S;
        } else {
            self.drain.since = None;
        }
    }

    // ---- what is drawn -------------------------------------------------------------------------------

    /// The large picture of a step, with everything in it that can be tried.
    pub fn draw(&mut self, ui: &mut Ui, rect: Rect, step: Step, cx: &TabCtx, here: &Here) {
        let color = color_of(step);
        let now = ui.input(|i| i.time);
        let t = if animations() { now } else { 2.0 };
        // the live parts draw their own pace; the others move like everything in Pulse
        anim_tick(ui.ctx());
        art::ground(ui.painter(), rect, color);
        let inner = rect.shrink(12.0);
        let painter = ui.painter().clone();
        match step {
            Step::Parts => art::parts(&painter, inner, t, color),
            Step::Owner => art::owner(&painter, inner, t, color, Some(here.ties.belongs_to().is_some())),
            Step::Case => art::case(&painter, inner, t, color),
            Step::Keyboard => keyboard_board(ui, rect, &mut self.keys, color, now),
            Step::Pointer => self.pointer_field(ui, rect, color, now),
            Step::Touch => self.touch_field(ui, rect, color),
            Step::Screen => self.marked_screen(ui, inner, t, color),
            Step::Speakers => {
                let sound = sounds::playing().map(|(piece, since, loud)| Sound {
                    left: if piece == Piece::Right { 0.0 } else { loud * 1.4 },
                    right: if piece == Piece::Left { 0.0 } else { loud * 1.4 },
                    note: (piece == Piece::Slide).then(|| sounds::note_at(since)),
                });
                if sound.is_some() {
                    repaint_in(ui.ctx(), std::time::Duration::from_millis(33));
                }
                art::speakers(&painter, inner, t, color, sound);
            }
            Step::Microphone => {
                let (levels, now_at) = self.heard(ui.ctx());
                art::microphone(&painter, inner, t, color, &levels, now_at);
            }
            Step::Camera => art::camera(&painter, inner, t, color),
            Step::Finger => art::finger(&painter, inner, t, color, self.felt, self.waiting.is_some()),
            Step::Sockets => {
                let others = [("charger", self.others.charger == Some(true) || self.others.charger_changed), ("second screen", self.others.more_screens), ("network cable", self.others.cable == Some(true))];
                art::sockets(&painter, inner, t, color, &self.seen, &others);
                if self.seen.now.is_empty() {
                    painter.text(inner.center(), Align2::CENTER_CENTER, "The PC does not tell its sockets. Try them one by one.", FontId::proportional(13.0), TEXT());
                }
            }
            Step::Radio => art::radio(&painter, inner, t, color, cx.snap.wifi.as_ref().map(|wifi| wifi.signal_pct), self.bluetooth.unwrap_or(here.bluetooth)),
            Step::Battery => {
                let share = check::battery_share(&cx.info.battery).map(|share| share / 100.0);
                let level = cx.snap.power.battery_pct.map(|level| f32::from(level) / 100.0);
                let charging = cx.snap.power.battery.as_ref().is_some_and(|battery| battery.charging);
                art::battery(&painter, inner, t, color, share, level, charging);
            }
            Step::Drives => self.drives(ui, rect, cx, t),
            Step::Memory => {
                let state = self.memory.as_ref().map(MemoryTest::state);
                let done = state.as_ref().filter(|state| !state.over || state.passes > 0).map(|state| if state.over { 1.0 } else { state.done });
                if state.as_ref().is_some_and(|state| !state.over) {
                    repaint_in(ui.ctx(), std::time::Duration::from_millis(50));
                }
                art::memory(&painter, inner, t, color, done, state.is_some_and(|state| state.wrong > 0));
            }
            Step::Load => self.under_load(ui, inner, cx, t, color),
        }
    }

    fn pointer_field(&mut self, ui: &mut Ui, rect: Rect, color: Color32, now: f64) {
        let row = 34.0;
        let field = Rect::from_min_max(rect.min + vec2(12.0, 12.0), pos2(rect.right() - 12.0, rect.bottom() - 16.0 - row));
        let response = ui.interact(field, ui.id().with("field"), Sense::click_and_drag());
        if let Some(at) = response.hover_pos().or_else(|| response.interact_pointer_pos()) {
            self.pointer.paint(field, 0, at, 9.0);
        } else {
            self.pointer.lift(0);
        }
        self.pointer.draw(ui, field, color);
        let share = tabs::anim(ui, Id::new("pointer share"), self.pointer.share());
        let painter = ui.painter();
        let middle = field.center();
        if let Some((since, from, moved)) = self.buttons.rest {
            let left = (1.0 + REST_S - (now - since)).max(0.0);
            let words = if from.is_none() { "Hands off now".to_owned() } else if moved > 4.0 { "It moves".to_owned() } else { format!("Still for {left:.0} more seconds") };
            painter.rect_filled(Rect::from_center_size(middle, vec2(300.0, 64.0)), 12.0, CARD().gamma_multiply(0.92));
            painter.text(middle, Align2::CENTER_CENTER, words, FontId::proportional(19.0), if moved > 4.0 { RED } else { TEXT() });
        } else if share < 0.995 {
            let words = if share < 0.02 { "Move over the whole field".to_owned() } else { format!("{:.0} %", share * 100.0) };
            painter.text(middle, Align2::CENTER_CENTER, words, FontId::proportional(if share < 0.02 { 17.0 } else { 30.0 }), TEXT().gamma_multiply(0.85));
        } else {
            painter.text(middle, Align2::CENTER_CENTER, "Every place reacts", FontId::proportional(19.0), GREEN);
        }
        // the buttons in a row below
        let width = field.width();
        let gap = 6.0;
        let each = (width - gap * (BUTTONS.len() as f32 - 1.0)) / BUTTONS.len() as f32;
        for (n, (name, needed)) in BUTTONS.iter().enumerate() {
            let at = Rect::from_min_size(pos2(field.left() + n as f32 * (each + gap), field.bottom() + 8.0), vec2(each, row - 6.0));
            let count = self.buttons.pressed.get(name).copied().unwrap_or(0);
            let ink = if count > 0 { GREEN } else if *needed { MUTED() } else { DIM() };
            painter.rect_filled(at, 7.0, if count > 0 { lerp_color(CARD(), GREEN, 0.28) } else { lerp_color(CARD(), TEXT(), 0.05) });
            painter.rect_stroke(at, 7.0, stroke(1.0, if count > 0 { GREEN.gamma_multiply(0.8) } else { CARD_BORDER() }), StrokeKind::Inside);
            let (words, font) = fit_text(painter, name, 11.5, 8.0, at.width() - 8.0, ink);
            painter.text(at.center(), Align2::CENTER_CENTER, words, font, if count > 0 { TEXT() } else { ink });
        }
    }

    fn touch_field(&mut self, ui: &mut Ui, rect: Rect, color: Color32) {
        let field = rect.shrink(12.0);
        ui.interact(field, ui.id().with("touch field"), Sense::click_and_drag());
        let events: Vec<(u64, egui::TouchPhase, Pos2)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Touch { id, phase, pos, .. } => Some((id.0, *phase, *pos)),
                    _ => None,
                })
                .collect()
        });
        for (id, phase, at) in events {
            match phase {
                egui::TouchPhase::Start | egui::TouchPhase::Move => {
                    if !self.fingers.now.contains(&id) {
                        self.fingers.now.push(id);
                    }
                    self.fingers.most = self.fingers.most.max(self.fingers.now.len());
                    self.touch.paint(field, id, at, 14.0);
                }
                egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                    self.fingers.now.retain(|known| *known != id);
                    self.touch.lift(id);
                }
            }
        }
        self.touch.draw(ui, field, color);
        let painter = ui.painter();
        for at in self.touch.last.values() {
            painter.circle_stroke(*at, 30.0, stroke(3.0, color));
        }
        let share = self.touch.share();
        let words = match share {
            s if s < 0.01 => "Paint the field with a finger".to_owned(),
            s if s > 0.995 => "Every place reacts".to_owned(),
            s => format!("{:.0} %", s * 100.0),
        };
        painter.text(field.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, words, FontId::proportional(22.0), if share > 0.995 { GREEN } else { TEXT() });
        if self.fingers.most > 0 {
            painter.text(field.center() + vec2(0.0, 16.0), Align2::CENTER_CENTER, format!("{} fingers at once", self.fingers.most), FontId::proportional(13.0), MUTED());
        }
    }

    /// The marks on a small copy of the screen, or the drawing as long as there are none.
    fn marked_screen(&self, ui: &Ui, rect: Rect, t: f64, color: Color32) {
        if self.screen.marks.is_empty() {
            return art::screen(ui.painter(), rect, t, color);
        }
        let shape = vec2(16.0, 9.0);
        let factor = (rect.width() / shape.x).min((rect.height() - 24.0) / shape.y) * 0.92;
        let small = Rect::from_center_size(rect.center() - vec2(0.0, 10.0), shape * factor);
        let painter = ui.painter();
        painter.rect_filled(small.expand(5.0), 6.0, lerp_color(CARD(), color, 0.25));
        painter.rect_filled(small, 2.0, Color32::from_gray(12));
        for mark in &self.screen.marks {
            let at = small.min + small.size() * Vec2::from(mark.at);
            painter.circle_filled(at, 3.0, RED);
            painter.circle_stroke(at, 7.0 + 3.0 * ((t * 3.0).sin() as f32 * 0.5 + 0.5), stroke(1.6, RED.gamma_multiply(0.8)));
        }
        let count = self.screen.marks.len();
        painter.text(pos2(rect.center().x, small.bottom() + 18.0), Align2::CENTER_CENTER, format!("{count} spot{} marked", if count == 1 { "" } else { "s" }), FontId::proportional(13.0), TEXT());
    }

    /// How loud the recording is in each moment, and which moment is being recorded or heard.
    fn heard(&self, ctx: &Context) -> (Vec<f32>, Option<f32>) {
        let Some(recording) = &self.recording else { return (Vec::new(), None) };
        let Ok(heard) = recording.heard.lock() else { return (Vec::new(), None) };
        let all = (LISTEN_S * RATE as f32) as usize / PIECE;
        let mut levels: Vec<f32> = heard.samples.chunks(PIECE).map(|piece| piece.iter().map(|value| value.unsigned_abs()).max().unwrap_or(0) as f32 / 32_768.0).collect();
        // quiet speech is still to be seen
        levels.iter_mut().for_each(|level| *level = level.powf(0.6));
        let done = heard.done;
        drop(heard);
        let now = if done { sounds::playing().filter(|(piece, ..)| *piece == Piece::Own).map(|(_, since, _)| since / LISTEN_S) } else { Some(levels.len() as f32 / all as f32) };
        levels.resize(all, 0.0);
        if now.is_some() {
            repaint_in(ctx, std::time::Duration::from_millis(33));
        }
        (levels, now)
    }

    fn drives(&self, ui: &mut Ui, rect: Rect, cx: &TabCtx, t: f64) {
        let drives = check::drives(cx.info, cx.snap);
        let inner = rect.shrink(12.0);
        if drives.is_empty() {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "No drive tells anything about itself.", FontId::proportional(13.0), MUTED());
            return;
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
        let height = inner.height();
        zoom::scroll(&mut child, "check drives", height, |ui| {
            let single = (drives.len() == 1).then_some(height);
            for (about, size) in &drives {
                let busy = cx.snap.disks.iter().find(|disk| disk.health.as_ref().is_some_and(|health| health.serial.trim() == about.serial)).and_then(|disk| disk.busy_pct).unwrap_or(0.0) / 100.0;
                drive_card::about(ui, about, *size, busy, t, single);
                ui.add_space(10.0);
            }
        });
    }

    fn under_load(&self, ui: &Ui, rect: Rect, cx: &TabCtx, t: f64, color: Color32) {
        let runs = self.load.as_ref().is_some_and(LoadTest::runs);
        let latest = self.load.as_ref().and_then(|load| load.moments.last().copied());
        let gpu = latest.and_then(|moment| moment.gpu).or_else(|| cx.snap.gpus.iter().find_map(tabs::gpu_temp));
        let cpu = latest.and_then(|moment| moment.cpu).or(cx.snap.cpu.temp_c);
        let Some(load) = self.load.as_ref().filter(|load| load.moments.len() > 1) else {
            return art::load(ui.painter(), rect, t, color, cpu, gpu, runs);
        };
        let (above, below) = rect.split_top_bottom_at_fraction(0.56);
        art::load(ui.painter(), above, t, color, cpu, gpu, runs);
        let painter = ui.painter();
        let graph = below.with_min_y(below.min.y + 20.0);
        painter.rect_filled(graph, 7.0, chart_bg());
        for level in [40.0, 60.0, 80.0, 100.0f32] {
            let y = graph.bottom() - graph.height() * (level - 20.0) / 90.0;
            painter.line_segment([pos2(graph.left() + 34.0, y), pos2(graph.right() - 6.0, y)], stroke(0.7, grid_color()));
            painter.text(pos2(graph.left() + 30.0, y), Align2::RIGHT_CENTER, fmt_temp(level, 0), FontId::proportional(8.5), DIM());
        }
        let place = |at: f32, value: f32| pos2(graph.left() + 34.0 + (graph.width() - 40.0) * (at / load.seconds).clamp(0.0, 1.0), graph.bottom() - graph.height() * ((value - 20.0) / 90.0).clamp(0.0, 1.0));
        let mut x = graph.left() + 4.0;
        type Of = fn(&crate::check_work::Moment) -> Option<f32>;
        let lines: [(&str, Color32, Of); 2] = [("processor", ORANGE, |moment| moment.cpu), ("graphics card", GREEN, |moment| moment.gpu)];
        for (name, ink, of) in lines {
            let points: Vec<Pos2> = load.moments.iter().filter_map(|moment| of(moment).map(|value| place(moment.at, value))).collect();
            if points.len() < 2 {
                continue;
            }
            painter.add(Shape::line(points, stroke(2.0, ink)));
            painter.circle_filled(pos2(x + 4.0, below.min.y + 10.0), 3.5, ink);
            x = painter.text(pos2(x + 12.0, below.min.y + 10.0), Align2::LEFT_CENTER, name, FontId::proportional(10.5), MUTED()).right() + 14.0;
        }
        if let Some(pace) = latest.and_then(|moment| moment.pace) {
            painter.text(pos2(graph.right(), below.min.y + 10.0), Align2::RIGHT_CENTER, format!("processor at {pace:.0} % of its usual clock"), FontId::proportional(10.5), MUTED());
        }
    }

    // ---- the buttons below the picture ---------------------------------------------------------------

    pub fn controls(&mut self, ui: &mut Ui, step: Step, cx: &TabCtx, here: &Here) {
        let color = color_of(step);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            match step {
                Step::Parts => {
                    let list = check::parts(cx.info, cx.snap, here);
                    if ghost_button(ui, Some(Icon::Doc), "Copy the list", color).clicked() {
                        ui.ctx().copy_text(list.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("\n"));
                    }
                    self.warranty(ui, cx, here, color);
                }
                Step::Case => {
                    if !here.ties.serial.is_empty() {
                        status_pill(ui, &format!("Serial number inside: {}", shown_serial(&here.ties.serial)), color, false).on_hover_text("The label on the bottom, the box and the invoice should say the same.");
                    }
                    self.warranty(ui, cx, here, color);
                }
                Step::Owner => {
                    if cfg!(windows) {
                        if ghost_button(ui, Some(Icon::User), "Accounts", color).on_hover_text("Settings of Windows: who is signed in").clicked() {
                            win::shell_open("ms-settings:emailandaccounts");
                        }
                        if ghost_button(ui, Some(Icon::Windows), "Activation", color).on_hover_text("Settings of Windows: the licence").clicked() {
                            win::shell_open("ms-settings:activation");
                        }
                    }
                }
                Step::Keyboard => {
                    let (tried, all) = self.keys.count();
                    status_pill(ui, &format!("{tried} of {all} keys"), if tried == all { GREEN } else { color }, false);
                    if let Some((iso, pad)) = &mut self.keys.shape {
                        if pill_button(ui, None, "High Enter key", *iso, color).on_hover_text("The keyboard of most countries in Europe").clicked() {
                            *iso = !*iso;
                        }
                        if pill_button(ui, None, "Number pad", *pad, color).on_hover_text("Numbers in a block on the right").clicked() {
                            *pad = !*pad;
                        }
                    }
                    if tried > 0 && ghost_button(ui, Some(Icon::Refresh), "Again", color).clicked() {
                        let shape = self.keys.shape;
                        self.keys = Keys { shape, ..Keys::default() };
                    }
                    if !self.keys.others.is_empty() {
                        ui.label(egui::RichText::new(format!("also heard: {}", self.keys.others.join(", "))).size(11.0).color(MUTED()));
                    }
                }
                Step::Pointer => {
                    let still = self.buttons.rested.map(|moved| moved <= 4.0);
                    let words = match still {
                        Some(true) => "The pointer stood still. Again",
                        Some(false) => "The pointer moved. Again",
                        None => "Hands off for 5 seconds",
                    };
                    let busy = self.buttons.rest.is_some();
                    if action_button(ui, Some(Icon::Clock), words, if still == Some(true) { GREEN } else { color }, !busy).clicked() {
                        self.buttons.rest = Some((ui.input(|i| i.time), None, 0.0));
                        self.buttons.rested = None;
                    }
                    if ghost_button(ui, Some(Icon::Refresh), "Empty the field", color).clicked() {
                        self.pointer = Field::default();
                    }
                }
                Step::Touch => {
                    if ghost_button(ui, Some(Icon::Refresh), "Empty the field", color).clicked() {
                        self.touch = Field::default();
                    }
                    ui.label(egui::RichText::new(format!("this screen can tell {} fingers apart", here.touch)).size(11.0).color(MUTED()));
                }
                Step::Screen => {
                    if action_button(ui, Some(Icon::Expand), "Open the colours", color, true).clicked() {
                        self.screen.open(ui.ctx());
                    }
                    let seen = self.screen.seen.iter().filter(|seen| **seen).count();
                    if seen > 0 {
                        status_pill(ui, &format!("{seen} of {} looked at", check_screen::COUNT), if seen == check_screen::COUNT { GREEN } else { color }, false);
                    }
                    if !self.screen.marks.is_empty() && ghost_button(ui, Some(Icon::Trash), "Remove the marks", color).clicked() {
                        self.screen.marks.clear();
                    }
                }
                Step::Speakers => {
                    let playing = sounds::playing().map(|(piece, ..)| piece);
                    for (piece, name) in [(Piece::Left, "Left"), (Piece::Right, "Right"), (Piece::Both, "Both"), (Piece::Slide, "Deepest to highest")] {
                        if pill_button(ui, Some(if playing == Some(piece) { Icon::Pause } else { Icon::Play }), name, playing == Some(piece), color).clicked() {
                            if playing == Some(piece) {
                                sounds::stop();
                            } else {
                                sounds::play(piece);
                            }
                        }
                    }
                }
                Step::Microphone => self.microphone_controls(ui, color),
                Step::Camera => {
                    if action_button(ui, Some(Icon::Camera), "Open the camera", color, true).on_hover_text("Opens the camera program of the system").clicked() {
                        open_camera();
                    }
                    if !here.camera {
                        ui.label(egui::RichText::new("No camera was found. Most laptops have one.").size(11.0).color(AMBER));
                    }
                }
                Step::Finger => {
                    let waits = self.waiting.is_some();
                    if !here.fingers.is_empty() && action_button(ui, Some(Icon::Finger), if waits { "Touch the sensor" } else if self.felt >= 3 { "Again" } else { "Start" }, color, !waits).clicked() {
                        if self.felt >= 3 {
                            self.felt = 0;
                        }
                        self.sensor_error = None;
                        self.waiting = Some(Waiting::start());
                    }
                    if cfg!(windows) && ghost_button(ui, Some(Icon::User), "Settings of Windows Hello", color).clicked() {
                        win::shell_open("ms-settings:signinoptions");
                    }
                    if let Some(code) = self.sensor_error {
                        ui.label(egui::RichText::new(format!("Windows did not let the sensor be used ({code:#x}). Try it in the settings instead.")).size(11.0).color(AMBER));
                    }
                }
                Step::Sockets => {
                    let all = self.seen.now.len();
                    if all > 0 {
                        status_pill(ui, &format!("{} of {all} have answered", self.seen.working()), if self.seen.working() == all { GREEN } else { color }, false);
                    }
                    let silent: Vec<(String, bool)> = self.seen.now.iter().filter(|socket| !self.seen.works(&socket.key)).map(|socket| (socket.key.clone(), socket.type_c)).collect();
                    for (key, type_c) in silent {
                        let dead = self.dead_sockets.contains(&key);
                        let name = format!("{} is dead", socket_name(&self.seen, &key, type_c));
                        if pill_button(ui, Some(Icon::Close), &name, dead, RED).on_hover_text("Tick it when a plug that works elsewhere does nothing here").clicked() {
                            if dead {
                                self.dead_sockets.retain(|known| *known != key);
                            } else {
                                self.dead_sockets.push(key);
                            }
                        }
                    }
                }
                Step::Radio => {
                    if cfg!(windows) {
                        if ghost_button(ui, Some(Icon::Wifi), "Networks", color).on_hover_text("Settings of Windows").clicked() {
                            win::shell_open("ms-settings:network-wifi");
                        }
                        if ghost_button(ui, Some(Icon::Phone), "Bluetooth", color).on_hover_text("Settings of Windows").clicked() {
                            win::shell_open("ms-settings:bluetooth");
                        }
                    }
                }
                Step::Battery => {
                    if cx.snap.power.ac_online == Some(false) {
                        let left = (DRAIN_S - self.drain.longest).max(0.0);
                        let words = if self.drain.done { "Runs without the charger".to_owned() } else { format!("Without the charger, {left:.0} s to go") };
                        status_pill(ui, &words, if self.drain.done { GREEN } else { color }, !self.drain.done);
                    } else {
                        status_pill(ui, if self.drain.done { "Ran without the charger" } else { "Pull the charger out" }, if self.drain.done { GREEN } else { color }, false);
                    }
                }
                Step::Drives => {}
                Step::Memory => self.memory_controls(ui, cx, color),
                Step::Load => self.load_controls(ui, cx, color),
            }
        });
    }

    fn warranty(&self, ui: &mut Ui, cx: &TabCtx, here: &Here, color: Color32) {
        let Some((maker, page)) = warranty_page(&cx.info.smbios.sys_manufacturer) else { return };
        if ghost_button(ui, Some(Icon::Globe), "Look up the warranty", color).on_hover_text(format!("Opens the page of {maker} in the browser and copies the serial number for you to paste")).clicked() {
            if !here.ties.serial.is_empty() {
                ui.ctx().copy_text(here.ties.serial.clone());
            }
            win::shell_open(page);
        }
    }

    fn microphone_controls(&mut self, ui: &mut Ui, color: Color32) {
        let (done, long, peak, error) = match self.recording.as_ref().and_then(|recording| recording.heard.lock().ok()) {
            Some(heard) => (heard.done, heard.samples.len(), heard.peak(), heard.error.clone()),
            None => (true, 0, 0.0, None),
        };
        let words = if !done { "Listening" } else if long > 0 { "Record again" } else { "Record" };
        if action_button(ui, Some(Icon::Microphone), words, color, done).on_hover_text("Five seconds. They stay in the memory and are never saved or sent.").clicked() {
            sounds::stop();
            self.recording = Some(Recording::start(LISTEN_S));
        }
        let plays = sounds::playing().is_some_and(|(piece, ..)| piece == Piece::Own);
        if done && long > PIECE && pill_button(ui, Some(if plays { Icon::Pause } else { Icon::Play }), "Listen to it", plays, color).clicked() {
            if plays {
                sounds::stop();
            } else if let Some(heard) = self.recording.as_ref().and_then(|recording| recording.heard.lock().ok()) {
                sounds::play_own(&heard.samples, RATE);
            }
        }
        if let Some(error) = error {
            ui.label(egui::RichText::new(error).size(11.0).color(AMBER));
        } else if done && long > 0 {
            let (words, ink) = loud_words(peak);
            ui.label(egui::RichText::new(words).size(11.0).color(ink));
        }
    }

    fn memory_controls(&mut self, ui: &mut Ui, cx: &TabCtx, color: Color32) {
        let state = self.memory.as_ref().map(MemoryTest::state);
        let runs = state.as_ref().is_some_and(|state| !state.over);
        if runs {
            if ghost_button(ui, Some(Icon::Close), "Stop", RED).clicked() {
                if let Some(test) = &self.memory {
                    test.stop();
                }
            }
            if let Some(state) = &state {
                ui.label(egui::RichText::new(format!("{:.0} %   {}   {}", state.done * 100.0, fmt_bytes(state.bytes), state.pattern)).size(11.5).color(MUTED()));
            }
            return;
        }
        let room = testable(&cx.snap.mem);
        let words = if state.is_some() { "Test again" } else { "Start" };
        if action_button(ui, Some(Icon::Play), words, color, room > 0).on_hover_text(format!("Tests {} of free memory, for about a minute", fmt_bytes(room))).clicked() {
            self.memory = Some(MemoryTest::start(ui.ctx(), room, MEMORY_S));
        }
        match state {
            Some(state) if state.error.is_some() => {
                ui.label(egui::RichText::new(state.error.unwrap_or_default()).size(11.0).color(AMBER));
            }
            Some(state) if state.wrong > 0 => {
                ui.label(egui::RichText::new(format!("{} wrong places in {}", group_thousands(state.wrong), fmt_bytes(state.bytes))).size(12.0).color(RED));
            }
            Some(state) if state.passes > 0 => {
                ui.label(egui::RichText::new(format!("{} tested {} times, every bit was right", fmt_bytes(state.bytes), state.passes)).size(11.5).color(GREEN));
            }
            _ if room == 0 => {
                ui.label(egui::RichText::new("Too little memory is free. Close some programs first.").size(11.0).color(AMBER));
            }
            _ => {
                ui.label(egui::RichText::new(format!("{} are free for the test", fmt_bytes(room))).size(11.0).color(MUTED()));
            }
        }
        if cfg!(windows) && ghost_button(ui, Some(Icon::Windows), "All of it, at the next start", color).on_hover_text("Opens the memory test of Windows, which also reaches what is in use now").clicked() {
            win::shell_open("mdsched.exe");
        }
    }

    fn load_controls(&mut self, ui: &mut Ui, cx: &TabCtx, color: Color32) {
        if let Some(load) = self.load.as_mut().filter(|load| load.runs()) {
            if ghost_button(ui, Some(Icon::Close), "Stop", RED).clicked() {
                load.end();
            }
            let left = load.seconds * (1.0 - load.done());
            ui.label(egui::RichText::new(format!("{left:.0} seconds to go")).size(11.5).color(MUTED()));
            if let Some(why) = load.card.lock().ok().and_then(|said| said.clone()) {
                ui.label(egui::RichText::new(format!("Without the graphics card: {why}")).size(10.5).color(DIM()));
            }
            return;
        }
        let words = if self.load.is_some() { "Again" } else { "Start" };
        if action_button(ui, Some(Icon::Play), words, color, true).on_hover_text("Two minutes of full load. You can stop at any time.").clicked() {
            let card = cx.snap.gpus.iter().filter(|gpu| !gpu.software).max_by_key(|gpu| gpu.dedicated_total).map(|gpu| gpu.name.clone());
            self.load = Some(LoadTest::start(LOAD_S, card.filter(|_| cfg!(windows))));
        }
        if cx.snap.power.ac_online == Some(false) {
            ui.label(egui::RichText::new("The charger is out. With it the PC may be faster and hotter.").size(11.0).color(AMBER));
        }
    }

    // ---- what came of it -----------------------------------------------------------------------------

    /// Flaws that Pulse has found by itself in this step.
    pub fn found(&self, step: Step, cx: &TabCtx, here: &Here, sold: Sold) -> Vec<Finding> {
        match step {
            Step::Parts => check::of_parts(cx.info),
            Step::Owner => check::of_owner(&here.ties, cx.info.os_build.split('.').next().and_then(|build| build.parse().ok()).unwrap_or(0)),
            Step::Keyboard => self.keys.found(),
            Step::Pointer => self.buttons.found(),
            Step::Screen => {
                let spots = match self.screen.marks.len() {
                    0 => return Vec::new(),
                    n @ 1..=2 => (if sold == Sold::New { Weight::Middle } else { Weight::Small }, n),
                    n @ 3..=5 => (Weight::Middle, n),
                    n => (Weight::Big, n),
                };
                vec![finding(spots.0, format!("{} spot{} on the screen", spots.1, if spots.1 == 1 { "" } else { "s" }), "Dead dots stay dead. Makers allow one or two; more are a reason to ask for a better price or another PC.")]
            }
            Step::Microphone => {
                let heard = self.recording.as_ref().and_then(|recording| recording.heard.lock().ok().map(|heard| (heard.done, heard.samples.len(), heard.peak())));
                match heard {
                    Some((true, long, peak)) if long > PIECE && peak < 0.004 => vec![finding(Weight::Middle, "The microphone stays silent", "Not even noise came. It is switched off, or broken.")],
                    _ => Vec::new(),
                }
            }
            Step::Camera if !here.camera => vec![finding(Weight::Small, "No camera was found", "Compare with the offer: it may be missing, switched off with a key or in the firmware, or without a driver.")],
            Step::Sockets => {
                let mut found = Vec::new();
                if !self.dead_sockets.is_empty() {
                    let n = self.dead_sockets.len();
                    found.push(finding(if n > 1 { Weight::Big } else { Weight::Middle }, if n == 1 { "A USB socket is dead".to_owned() } else { format!("{n} USB sockets are dead") }, "Sockets are soldered to the board on most laptops. A small hub helps, but the board may have more to hide."));
                }
                if self.seen.tried.iter().any(|(_, device)| device.trouble) {
                    found.push(finding(Weight::Middle, "Something in a USB socket could not be started", "Try the same thing in another socket. If it works there, this socket is damaged."));
                }
                found
            }
            Step::Radio => {
                let wifi = cx.snap.adapters.iter().any(|a| a.kind.contains("Wi-Fi") || a.kind.contains("wireless")) || cx.snap.wifi.is_some();
                check::of_radio(wifi, cx.snap.wifi.as_ref().map(|wifi| wifi.signal_pct), self.bluetooth.unwrap_or(here.bluetooth), here.ties.portable)
            }
            Step::Battery => check::of_battery(&cx.info.battery, sold),
            Step::Drives => check::drives(cx.info, cx.snap).iter().flat_map(|(about, _)| check::of_drive(about, sold)).collect(),
            Step::Memory => match self.memory.as_ref().map(MemoryTest::state) {
                Some(state) if state.wrong > 0 => vec![finding(Weight::Stop, "The memory makes mistakes", format!("{} places did not keep what was written. The PC will crash and damage files. If the modules can be changed, reckon with new ones; if they are soldered, leave it.", group_thousands(state.wrong)))],
                _ => Vec::new(),
            },
            Step::Load => {
                let mut found = self.load.as_ref().filter(|load| !load.runs() && load.done() > 0.4).map(|load| check::of_load(&load.heat())).unwrap_or_default();
                found.extend(here.past.iter().flat_map(check::of_past));
                found
            }
            _ => Vec::new(),
        }
    }

    /// What was measured, for the page and for the report.
    pub fn facts(&self, step: Step, cx: &TabCtx, here: &Here) -> Vec<(String, String)> {
        let mut facts: Vec<(String, String)> = Vec::new();
        let mut add = |name: &str, value: String| {
            if !value.is_empty() {
                facts.push((name.to_owned(), value));
            }
        };
        match step {
            Step::Parts => {
                let mut parts = check::parts(cx.info, cx.snap, here);
                if !here.ties.serial.is_empty() {
                    parts.insert(1.min(parts.len()), ("Serial number".to_owned(), shown_serial(&here.ties.serial)));
                }
                return parts;
            }
            Step::Owner => {
                let ties = &here.ties;
                let told = |state: Option<bool>, yes: &str, no: &str| state.map_or("not told".to_owned(), |on| if on { yes } else { no }.to_owned());
                if cfg!(windows) {
                    add("Company", ties.belongs_to().map_or("no trace of one".to_owned(), str::to_owned));
                    add("Password to start", told(ties.start_password, "set", "none"));
                    add("Password for its settings", told(ties.setup_password, "set", "none"));
                    add("Windows", format!("{}{}", told(ties.genuine, "activated", "not activated"), if ties.key_inside { ", licence in the PC" } else { "" }));
                    if let Some(when) = ties.set_up {
                        add("Set up", crate::when::date(when, cx.utc_offset));
                    }
                }
                add("Security chip", told(ties.chip, "TPM 2.0", "none, or switched off"));
            }
            Step::Case => {}
            Step::Keyboard => return self.keys.facts(),
            Step::Pointer => {
                add("Field", format!("{:.0} % reacted", self.pointer.share() * 100.0));
                let tried: Vec<&str> = BUTTONS.iter().filter(|(name, _)| self.buttons.pressed.contains_key(name)).map(|(name, _)| *name).collect();
                add("Buttons", if tried.is_empty() { "none tried".to_owned() } else { tried.join(", ").to_lowercase() });
                if let Some(moved) = self.buttons.rested {
                    add("Hands off", if moved <= 4.0 { "stood still".to_owned() } else { "moved by itself".to_owned() });
                }
            }
            Step::Touch => {
                add("Field", format!("{:.0} % reacted", self.touch.share() * 100.0));
                add("Fingers at once", format!("{} of {}", self.fingers.most, here.touch));
            }
            Step::Screen => {
                if let Some(panel) = here.inside().or(here.panels.first()) {
                    add("Screen", panel.shape());
                    add("Maker", [panel.maker.as_str(), panel.model.as_str()].join(" ").trim().to_owned());
                    if let Some((week, year)) = panel.made {
                        add("Made", if week > 0 { format!("week {week} of {year}, as it says itself") } else { format!("{year}") });
                    }
                    if let (Some(share), Some(words)) = (panel.colours, panel.colour_words()) {
                        add("Colours", format!("{share:.0} % of sRGB, {words}"));
                    }
                }
                for panel in here.panels.iter().filter(|panel| panel.link != Link::Inside).skip(usize::from(here.inside().is_none())) {
                    add("Also connected", format!("{} {}, {}, {}", panel.maker, panel.model, panel.shape(), panel.link.label()));
                }
                let seen = self.screen.seen.iter().filter(|seen| **seen).count();
                if seen > 0 {
                    add("Looked at", format!("{seen} of {} pictures", check_screen::COUNT));
                }
            }
            Step::Speakers => {}
            Step::Microphone => {
                if let Some(heard) = self.recording.as_ref().and_then(|recording| recording.heard.lock().ok()).filter(|heard| heard.done && !heard.samples.is_empty()) {
                    add("Loudest moment", format!("{:.0} %", heard.peak() * 100.0));
                }
            }
            Step::Camera => {}
            Step::Finger => {
                add("Sensor", here.fingers.join(", "));
                add("Camera for faces", here.faces.join(", "));
                if self.felt > 0 {
                    add("Noticed", format!("{} of 3 touches", self.felt.min(3)));
                }
            }
            Step::Sockets => {
                let all = self.seen.now.len();
                if all > 0 {
                    add("USB sockets", format!("{} of {all} have answered", self.seen.working()));
                }
                let on = [("charger", self.others.charger == Some(true) || self.others.charger_changed), ("second screen", self.others.more_screens), ("network cable", self.others.cable == Some(true))];
                let names: Vec<&str> = on.iter().filter(|(_, on)| *on).map(|(name, _)| *name).collect();
                add("Also noticed", names.join(", "));
                for socket in &self.seen.now {
                    if let Some(device) = self.seen.device(&socket.key) {
                        let slow = if device.held_back { ". It could be faster than this socket" } else { "" };
                        add(&socket_name(&self.seen, &socket.key, socket.type_c), format!("{}, {}{slow}", device.name, device.speed.label()));
                    }
                }
            }
            Step::Radio => {
                if let Some(wifi) = &cx.snap.wifi {
                    add("Wi-Fi", format!("{} %, {} Mbit/s, {}", wifi.signal_pct, wifi.rx_rate_mbps.round(), wifi.phy));
                } else {
                    add("Wi-Fi", "not connected".to_owned());
                }
                add("Bluetooth", match self.bluetooth.unwrap_or(here.bluetooth) {
                    Some(true) => "on".to_owned(),
                    Some(false) => "there, but switched off".to_owned(),
                    None => "none found".to_owned(),
                });
            }
            Step::Battery => {
                let battery = &cx.info.battery;
                if let Some(share) = check::battery_share(battery) {
                    add("Holds", format!("{share:.0} % of what it did when new"));
                }
                if let (Some(new), Some(now)) = (battery.designed_mwh, battery.full_charged_mwh) {
                    if !battery.relative_units {
                        add("Energy", format!("{:.1} of {:.1} Wh", f64::from(now) / 1000.0, f64::from(new) / 1000.0));
                    }
                }
                add("Charged", battery.cycle_count.map(|cycles| format!("{} times", group_thousands(u64::from(cycles)))).unwrap_or_else(|| "not told how often".to_owned()));
                if let Some((year, month)) = battery.made {
                    add("Made", format!("{year}-{month:02}"));
                }
                if let (Some(watts), Some(now)) = (self.drain.watts.filter(|watts| *watts > 0.5), battery.full_charged_mwh) {
                    add("Without the charger", format!("takes {watts:.0} W, so a full one lasts {}", fmt_duration(f64::from(now) / 1000.0 / f64::from(watts) * 3600.0)));
                }
            }
            Step::Drives => {
                for (about, size) in check::drives(cx.info, cx.snap) {
                    let size = size.map(|size| format!("{}, ", drive_card::size_words(size))).unwrap_or_default();
                    add(&about.name, format!("{size}{}; {}", about.signs().join(", "), about.verdict.words));
                    if let Some(hours) = about.hours {
                        add("In use", format!("{} hours", group_thousands(hours)));
                    }
                }
            }
            Step::Memory => {
                if let Some(state) = self.memory.as_ref().map(MemoryTest::state).filter(|state| state.passes > 0) {
                    add("Tested", format!("{}, {} times", fmt_bytes(state.bytes), state.passes));
                    add("Mistakes", if state.wrong == 0 { "none".to_owned() } else { group_thousands(state.wrong) });
                }
                add("Installed", check::memory_words(cx.info).unwrap_or_default());
            }
            Step::Load => {
                if let Some(load) = self.load.as_ref().filter(|load| !load.runs() && load.moments.len() > 2) {
                    let heat = load.heat();
                    add("Processor", heat.cpu_most.map(|most| format!("up to {}", fmt_temp(most, 0))).unwrap_or_else(|| "does not tell its heat".to_owned()));
                    add("Graphics card", heat.gpu_most.map(|most| format!("up to {}", fmt_temp(most, 0))).unwrap_or_default());
                    add("Pace at the end", heat.pace.map(|pace| format!("{pace:.0} % of the usual clock")).unwrap_or_default());
                    add("Lasted", format!("{:.0} seconds", heat.seconds));
                }
                if let Some(past) = &here.past {
                    add("In the log of Windows", format!("{} since {}", past.words(), crate::when::day(past.since, cx.utc_offset)));
                }
            }
        }
        facts
    }

    /// The step has given an answer, so that nobody has to be asked whether he looked at it.
    pub fn is_done(&self, step: Step) -> bool {
        match step {
            Step::Keyboard => {
                let (tried, all) = self.keys.count();
                tried == all && all > 0
            }
            Step::Pointer => self.pointer.share() > 0.995 && BUTTONS.iter().filter(|(_, needed)| *needed).all(|(name, _)| self.buttons.pressed.contains_key(name)),
            Step::Touch => self.touch.share() > 0.995 && self.fingers.most > 1,
            Step::Screen => self.screen.seen.iter().all(|seen| *seen),
            Step::Finger => self.felt >= 3,
            Step::Sockets => !self.seen.now.is_empty() && self.seen.working() == self.seen.now.len(),
            Step::Battery => self.drain.done,
            Step::Memory => self.memory.as_ref().is_some_and(|test| {
                let state = test.state();
                state.over && state.passes > 0
            }),
            Step::Load => self.load.as_ref().is_some_and(|load| !load.runs() && load.done() > 0.9),
            _ => false,
        }
    }

    /// A test that has to run before anybody can say that all is fine.
    pub fn waits_for_test(&self, step: Step) -> bool {
        matches!(step, Step::Memory | Step::Load) && !self.is_done(step) && !self.is_busy() && !(step == Step::Load && self.load.as_ref().is_some_and(|load| load.done() > 0.4))
    }

    /// It is at work and should not be left in the middle.
    pub fn is_busy(&self) -> bool {
        self.load.as_ref().is_some_and(LoadTest::runs) || self.memory.as_ref().is_some_and(|test| !test.state().over)
    }
}

#[cfg(feature = "samples")]
impl Work {
    /// In a film somebody puts a stick into the third socket after a while.
    fn plug_in(&mut self, now: f64) {
        use crate::sockets::{Device, Speed};
        let mut sockets = self.seen.now.clone();
        if let Some(third) = sockets.get_mut(2).filter(|third| now > 6.0 && third.device.is_none()) {
            third.device = Some(Device { name: "USB Mass Storage Device".into(), speed: Speed::Fast, ..Device::default() });
            self.seen.follow(sockets);
        }
    }

    /// What the pictures of the guide show in the step that is open.
    pub fn sample(&mut self, step: Option<Step>) {
        use crate::sockets::{Device, Socket, Speed};
        match step {
            Some(Step::Keyboard) => {
                self.keys.shape = Some((false, true));
                let caps = self.keys.caps();
                self.keys.tried = caps.iter().filter(|cap| cap.needed && cap.y < 4.0 && cap.place != 0x41).map(|cap| cap.place).collect();
                self.keys.dead = [0x41].into_iter().collect();
                self.keys.others = vec!["Mute", "Volume up"];
            }
            Some(Step::Pointer) => {
                self.pointer.painted = (0..COLUMNS * ROWS).map(|n| n % COLUMNS < 17 - (n / COLUMNS) % 5).collect();
                self.buttons.pressed = [("Left", 3), ("Right", 1), ("Scroll down", 4)].into_iter().collect();
            }
            Some(Step::Touch) => {
                self.touch.painted = (0..COLUMNS * ROWS).map(|n| n % COLUMNS != 9 && n / COLUMNS < 8).collect();
                self.fingers.most = 5;
            }
            Some(Step::Finger) => self.felt = 2,
            Some(Step::Load) => self.load = Some(LoadTest::sample()),
            Some(Step::Sockets) => {
                self.made_up = true;
                let socket = |key: &str, type_c: bool, speed: Option<Speed>| Socket { key: key.into(), type_c, fast: true, device: speed.map(|speed| Device { name: "USB Mass Storage Device".into(), speed, ..Device::default() }) };
                self.seen.follow(vec![socket("1", false, Some(Speed::Usb3)), socket("2", false, Some(Speed::Usb3)), socket("3", false, None), socket("4", true, None)]);
                self.others.charger_changed = true;
            }
            _ => {}
        }
    }
}

/// What the window library itself tells, for systems without exact news of keys and buttons.
fn told_by_window(ctx: &Context) -> Vec<Event> {
    ctx.input(|i| {
        let ms = (i.time * 1000.0) as u32;
        i.events
            .iter()
            .filter_map(|event| {
                let what = match event {
                    egui::Event::Key { key, physical_key, pressed, repeat, .. } => What::Key { place: keyboard::place_of(physical_key.unwrap_or(*key))?, kind: 0, down: *pressed, again: *repeat },
                    egui::Event::PointerButton { button, pressed, .. } => {
                        let button = match button {
                            egui::PointerButton::Primary => Button::Left,
                            egui::PointerButton::Secondary => Button::Right,
                            egui::PointerButton::Middle => Button::Middle,
                            egui::PointerButton::Extra1 => Button::Back,
                            egui::PointerButton::Extra2 => Button::Forward,
                        };
                        What::Button { button, down: *pressed }
                    }
                    egui::Event::MouseWheel { delta, .. } => {
                        let sideways = delta.x.abs() > delta.y.abs();
                        What::Wheel { turn: if sideways { delta.x } else { delta.y }, sideways }
                    }
                    _ => return None,
                };
                Some(Event { what, ms })
            })
            .collect()
    })
}

/// "USB-A 2": counted among those of its kind, from the left of the drawing.
pub fn socket_name(seen: &Seen, key: &str, type_c: bool) -> String {
    // Linux does not tell the shape of a socket
    let kind = if type_c { "USB-C" } else if cfg!(windows) { "USB-A" } else { "USB" };
    let same: Vec<&str> = seen.now.iter().filter(|socket| socket.type_c == type_c).map(|socket| socket.key.as_str()).collect();
    match same.iter().position(|known| *known == key) {
        Some(at) if same.len() > 1 => format!("{kind} {}", at + 1),
        _ => kind.to_owned(),
    }
}

fn loud_words(peak: f32) -> (&'static str, Color32) {
    match peak {
        p if p < 0.004 => ("Nothing at all was heard.", RED),
        p if p < 0.03 => ("Very quiet. Speak louder, or look at the settings for sound.", AMBER),
        p if p > 0.985 => ("Too loud: it will sound distorted. Lower it in the settings for sound.", AMBER),
        _ => ("Heard well.", GREEN),
    }
}

fn open_camera() {
    if cfg!(windows) {
        win::shell_open("microsoft.windows.camera:");
        return;
    }
    #[cfg(not(windows))]
    {
        use crate::sources::linux::{has, start};
        for program in ["snapshot", "cheese", "kamoso", "guvcview", "webcamoid"] {
            if has(program) && start(program, &[]) {
                return;
            }
        }
    }
}

/// In pictures for others the number of this PC has no place.
fn shown_serial(serial: &str) -> String {
    #[cfg(feature = "samples")]
    if crate::sources::demo::on() {
        return "5CD1482K7M".to_owned();
    }
    serial.to_owned()
}

/// Where the makers tell how long a PC is under warranty.
fn warranty_page(maker: &str) -> Option<(&'static str, &'static str)> {
    const PAGES: [(&str, &str, &str); 12] = [
        ("hp", "HP", "https://support.hp.com/us-en/check-warranty"),
        ("hewlett", "HP", "https://support.hp.com/us-en/check-warranty"),
        ("dell", "Dell", "https://www.dell.com/support/home/en-us?app=warranty"),
        ("lenovo", "Lenovo", "https://pcsupport.lenovo.com/us/en/warranty-lookup"),
        ("asus", "ASUS", "https://www.asus.com/support/warranty-status-inquiry/"),
        ("acer", "Acer", "https://www.acer.com/us-en/support/warranty"),
        ("micro-star", "MSI", "https://register.msi.com/"),
        ("msi", "MSI", "https://register.msi.com/"),
        ("microsoft", "Microsoft", "https://account.microsoft.com/devices"),
        ("samsung", "Samsung", "https://www.samsung.com/us/support/warranty/"),
        ("toshiba", "Dynabook", "https://support.dynabook.com/warranty"),
        ("dynabook", "Dynabook", "https://support.dynabook.com/warranty"),
    ];
    let maker = maker.trim().to_lowercase();
    PAGES.iter().find(|(mark, ..)| maker.starts_with(mark)).map(|(_, name, page)| (*name, *page))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(place: u16, down: bool, again: bool, ms: u32) -> Event {
        Event { what: What::Key { place, kind: 0, down, again }, ms }
    }

    #[test]
    fn worn_keys_are_noticed() {
        let mut keys = Keys { shape: Some((false, true)), ..Keys::default() };
        for (down, ms) in [(true, 1000), (false, 1080), (true, 1095), (false, 1150)] {
            keys.take(key(0x12, down, false, ms), 1.0);
        }
        // a quick hand is not a worn key
        for (down, ms) in [(true, 2000), (false, 2060), (true, 2140), (false, 2200)] {
            keys.take(key(0x13, down, false, ms), 2.0);
        }
        assert_eq!(keys.twice.keys().copied().collect::<Vec<_>>(), [0x12]);
        keys.take(key(0x20, true, false, 3000), 3.0);
        keys.take(key(0x20, true, true, 9000), 9.0);
        assert!(keys.hanging.is_empty());
        keys.take(key(0x20, true, true, 12_000), 12.0);
        assert_eq!(keys.hanging.len(), 1);
        let (tried, all) = keys.count();
        assert_eq!(tried, 3);
        assert!(all > 85, "{all}");
        assert_eq!(keys.found().len(), 2);
    }

    #[test]
    fn a_dead_key_that_answers_after_all_is_none() {
        let mut keys = Keys { shape: Some((false, false)), dead: [0x1e, 0x1f, 0x20].into_iter().collect(), ..Keys::default() };
        assert_eq!(keys.found()[0].weight, Weight::Big);
        keys.take(key(0x1e, true, false, 10), 0.0);
        assert_eq!(keys.found()[0].weight, Weight::Middle);
        // a key for the sound is no key of the drawing
        keys.take(Event { what: What::Key { place: 0x130, kind: 0xaf, down: true, again: false }, ms: 20 }, 0.0);
        assert_eq!((keys.others.as_slice(), keys.tried.len()), (&["Volume up"][..], 1));
        // the key that only Europe has turns the drawing into its keyboard
        keys.take(key(0x56, true, false, 30), 0.0);
        assert_eq!(keys.shape, Some((true, false)));
    }

    #[test]
    fn a_field_is_painted_where_the_pointer_went() {
        let mut field = Field::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(240.0, 120.0));
        assert_eq!(field.share(), 0.0);
        for row in 0..12 {
            field.paint(rect, 0, pos2(2.0, row as f32 * 10.0 + 5.0), 1.0);
            field.paint(rect, 0, pos2(238.0, row as f32 * 10.0 + 5.0), 1.0);
            field.lift(0);
        }
        assert_eq!(field.share(), 1.0, "a fast move leaves no gaps");
    }

    #[test]
    fn clicks_are_counted() {
        let mut buttons = Buttons::default();
        for (down, ms) in [(true, 100), (false, 160), (true, 170), (false, 200), (true, 900), (false, 950)] {
            buttons.take(Event { what: What::Button { button: Button::Left, down }, ms });
        }
        buttons.take(Event { what: What::Wheel { turn: -1.0, sideways: false }, ms: 1000 });
        assert_eq!((buttons.pressed["Left"], buttons.twice, buttons.pressed["Scroll down"]), (3, 1, 1));
        assert_eq!(buttons.found().len(), 1);
    }

    #[test]
    fn makers_have_their_pages() {
        assert_eq!(warranty_page("HP").unwrap().0, "HP");
        assert_eq!(warranty_page("Micro-Star International Co., Ltd.").unwrap().0, "MSI");
        assert_eq!(warranty_page("ASUSTeK COMPUTER INC.").unwrap().0, "ASUS");
        assert!(warranty_page("Somebody").is_none());
    }
}
