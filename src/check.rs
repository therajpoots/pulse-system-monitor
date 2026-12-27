//! The check before somebody buys a PC, new or used: the steps, what can be wrong in each of them, what Pulse
//! finds by itself, and the score at the end. Every point that is taken off belongs to one flaw that is named.

use std::path::PathBuf;

use crate::alerts::Level;
use crate::drives::{About, Kind};
use crate::edid::{Link, Panel};
use crate::snapshot::{BatteryStatic, Snapshot, StaticInfo};
use crate::sources::whose::Ties;
use crate::widgets::{fmt_bytes, group_thousands};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Step {
    Parts,
    Owner,
    Keyboard,
    Pointer,
    Touch,
    Screen,
    Speakers,
    Microphone,
    Camera,
    Finger,
    Sockets,
    Radio,
    Battery,
    Drives,
    Memory,
    Load,
    Case,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Papers,
    Hands,
    Senses,
    Links,
    Inside,
    Outside,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Papers => "BEFORE ANYTHING ELSE",
            Group::Hands => "UNDER YOUR HANDS",
            Group::Senses => "PICTURE AND SOUND",
            Group::Links => "SOCKETS AND RADIO",
            Group::Inside => "HEALTH INSIDE",
            Group::Outside => "FROM OUTSIDE",
        }
    }
}

/// How much a flaw weighs.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Weight {
    Small,
    Middle,
    Big,
    /// Nobody should pay for it before this is put right.
    Stop,
}

impl Weight {
    const ALL: [Weight; 4] = [Weight::Small, Weight::Middle, Weight::Big, Weight::Stop];

    pub fn points(self) -> u32 {
        match self {
            Weight::Small => 3,
            Weight::Middle => 8,
            Weight::Big => 18,
            Weight::Stop => 45,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Weight::Small => "small",
            Weight::Middle => "worth a discount",
            Weight::Big => "serious",
            Weight::Stop => "do not buy",
        }
    }

    pub fn level(self) -> Level {
        match self {
            Weight::Small => Level::Info,
            Weight::Middle => Level::Warn,
            Weight::Big | Weight::Stop => Level::Bad,
        }
    }

    fn key(self) -> &'static str {
        ["small", "middle", "big", "stop"][self as usize]
    }
}

/// Something that can be wrong, for the user to tick.
#[derive(Debug)]
pub struct Flaw {
    pub key: &'static str,
    pub words: &'static str,
    pub weight: Weight,
    /// What it means and what to do about it.
    pub means: &'static str,
}

const fn flaw(key: &'static str, words: &'static str, weight: Weight, means: &'static str) -> Flaw {
    Flaw { key, words, weight, means }
}

use Weight::{Big, Middle, Small, Stop};

const PARTS: &[Flaw] = &[
    flaw("less", "There is less in it than promised", Big, "Less memory, a smaller drive or a slower processor than in the offer. Ask for the difference, or leave it."),
    flaw("serial", "The serial numbers do not match", Big, "The board or the case comes from another PC, or the papers do. Without a good answer it may be stolen."),
];
const OWNER: &[Flaw] = &[
    flaw("account", "The account of the seller is still signed in", Middle, "He could see where it is, or lock it. He has to sign out and take the PC out of his account first."),
    flaw("invoice", "No invoice, and no good answer why", Middle, "Without one there is no warranty, and nobody can tell whether it was his to sell."),
];
const KEYBOARD: &[Flaw] = &[
    flaw("sticks", "Keys stick or need force", Middle, "Dirt or an old drink below them. It rarely gets better by itself."),
    flaw("light", "The light behind the keys stays off", Small, "Try the key for it, often F3, F5, F9 or Fn with Space. Not every keyboard has a light."),
    flaw("worn", "Letters are worn off", Small, "A sign of long use, more than the seller may have said."),
    flaw("language", "It is made for another language", Small, "Another keyboard has to be bought and built in, or you live with it."),
    flaw("bends", "It bends or rattles", Small, "Often badly put together after a repair."),
];
const POINTER: &[Flaw] = &[
    flaw("dead", "Parts of the touchpad do not react", Big, "The touchpad has to be replaced."),
    flaw("jumps", "The pointer jumps", Middle, "Clean the touchpad and try again without the charger. If it stays, touchpad or charger is broken."),
    flaw("click", "A button is hard to press or does not click", Middle, "The switch below it is worn out."),
    flaw("raised", "The touchpad stands higher on one side", Stop, "Most often the battery below it has swollen. That can burn: do not charge it, and do not buy it before the battery was replaced."),
    flaw("fingers", "Two fingers do not scroll", Small, "Usually the driver or a setting. Look at Settings > Bluetooth and devices > Touchpad."),
];
const TOUCH: &[Flaw] = &[
    flaw("dead", "Some places do not react", Big, "The glass with the sensor has to be replaced, on most laptops together with the screen."),
    flaw("ghost", "It reacts where nobody touches it", Big, "A broken sensor. It clicks by itself and only gets worse."),
    flaw("pen", "The pen does not write", Small, "Try a new battery in the pen first."),
];
const SCREEN: &[Flaw] = &[
    flaw("lines", "Lines from top to bottom or from side to side", Big, "The screen or its cable is dying. Move the lid: if the lines come and go, it is the cable."),
    flaw("flicker", "It flickers", Big, "Try another brightness and move the lid. If it stays, screen or cable has to be replaced."),
    flaw("pressure", "Dark or bright patches from pressure", Middle, "Something heavy lay on it. They stay, and often grow."),
    flaw("burnt", "An old picture stays visible", Middle, "Burnt in, as it happens to OLED screens. It cannot be repaired."),
    flaw("dim", "Too dark at full brightness", Middle, "The lamp behind the screen is worn out."),
    flaw("clouds", "Bright clouds or corners on black", Small, "Light comes through at the edge. A little is normal, much of it disturbs at night."),
    flaw("yellow", "White is yellow or uneven", Small, "Age, or the night light of Windows. Switch that off first."),
    flaw("trails", "Moving things leave a trail", Small, "A slow screen. Fine for writing, not for games."),
];
const SPEAKERS: &[Flaw] = &[
    flaw("side", "One side is silent", Middle, "One speaker or its cable is broken."),
    flaw("rattle", "It rattles or crackles", Middle, "A torn speaker. It only gets worse."),
    flaw("quiet", "Quiet or muffled", Small, "Dust, or a sound driver of Windows instead of the one of the maker."),
    flaw("swapped", "Left and right are swapped", Small, "Built in the wrong way round after a repair, or a setting of the sound driver."),
    flaw("jack", "The headphone socket crackles or is silent", Middle, "A worn socket. USB headphones still work."),
];
const MICROPHONE: &[Flaw] = &[
    flaw("none", "Nothing to hear", Middle, "Look first whether a key or Settings > Privacy > Microphone has switched it off."),
    flaw("noise", "Hum, noise or crackling", Small, "Others will hear it in every call. Try again without the charger."),
    flaw("quiet", "Far too quiet", Small, "Raise it in Settings > System > Sound. If that does not help, the hole of the microphone is blocked."),
];
const CAMERA: &[Flaw] = &[
    flaw("none", "No picture", Middle, "Look for a cover, a switch or a key with a camera on it first."),
    flaw("blurred", "Blurred, spotted or in wrong colours", Small, "Wipe the lens. If it stays, the camera is scratched."),
    flaw("light", "The light beside it stays off", Small, "Then nobody can see when it is on."),
    flaw("cover", "The cover is broken", Small, "A piece of tape does the same."),
];
const FINGER: &[Flaw] = &[
    flaw("none", "The sensor does not react", Middle, "Clean it and try again. If it stays, the sensor or its cable is broken."),
    flaw("slow", "It takes many attempts", Small, "A dirty or worn sensor."),
    flaw("face", "It does not know the face", Small, "Try again with more light. The camera for faces is another one than for pictures."),
];
const SOCKETS: &[Flaw] = &[
    flaw("loose", "A plug sits loose or falls out", Middle, "A worn socket. It fails completely one day."),
    flaw("angle", "It only charges when the plug is held at an angle", Big, "The charging socket is breaking, and on many laptops it is part of the board."),
    flaw("screen", "A second screen gets no picture", Middle, "Try another cable. If it stays, the socket or the graphics card is broken."),
    flaw("network", "The network cable is not noticed", Small, "An adapter for USB does the same."),
    flaw("card", "Memory cards are not read", Small, "A reader for USB does the same."),
];
const RADIO: &[Flaw] = &[
    flaw("weak", "Weak right beside the router", Middle, "An antenna in the lid is loose or was torn off during a repair."),
    flaw("drops", "The connection comes and goes", Middle, "Try the newest driver of the maker first. Otherwise the card has to be replaced."),
    flaw("bluetooth", "Bluetooth finds nothing", Small, "Switch it on in the settings first."),
];
const BATTERY: &[Flaw] = &[
    flaw("off", "It switches off without the charger", Big, "The battery is dead. Until it is replaced, this is no laptop."),
    flaw("swollen", "The case bulges, or the lid does not close", Stop, "A swollen battery can burn. Do not charge it, and do not buy it before the battery was replaced."),
    flaw("hot", "It gets hot while it charges", Middle, "An old battery or the wrong charger."),
];
const DRIVES: &[Flaw] = &[flaw("noise", "It clicks or grinds", Big, "A hard disk that clicks is about to fail. Reckon with a new drive.")];
const MEMORY: &[Flaw] = &[flaw("crash", "It crashed during the test", Stop, "Memory or board is broken. Do not buy it before that was put right.")];
const LOAD: &[Flaw] = &[
    flaw("crash", "It froze or switched off", Stop, "Under load every weak part shows. Do not buy it before the reason was found."),
    flaw("glitch", "Flashes, blocks or wrong colours on the screen", Big, "The graphics card is dying."),
    flaw("fan", "The fan rattles or grinds", Middle, "It has to be replaced soon, or the PC gets too hot."),
    flaw("air", "Hardly any air comes out", Middle, "Full of dust, or the fan stands still. Cleaning often helps."),
];
const CASE: &[Flaw] = &[
    flaw("liquid", "Stains, sticky keys or rust at sockets and screws", Big, "Something was spilled. Damage from it goes on for months."),
    flaw("hinge", "A hinge is loose, creaks or lifts the frame", Big, "It breaks the case and the cable of the screen one day."),
    flaw("crack", "Cracks or broken corners", Middle, "It was dropped. Look more closely at everything else."),
    flaw("screws", "Screws are missing or worn", Middle, "Somebody has opened it. Ask what was done, and by whom."),
    flaw("smell", "It smells burnt, of smoke or of mould", Middle, "Smoke and mould stay in the fan for ever. A burnt smell means a broken part."),
    flaw("charger", "Not the charger of the maker, or a damaged cable", Small, "A good one costs something, and a cheap one can harm the battery."),
    flaw("scratches", "Scratches and dents", Small, "They do no harm, but they lower the price."),
    flaw("feet", "Rubber feet are missing", Small, "It slides and gets less air from below."),
];

impl Step {
    pub const ALL: [Step; 17] = [
        Step::Parts, Step::Owner, Step::Case, Step::Keyboard, Step::Pointer, Step::Touch, Step::Finger, Step::Screen, Step::Speakers, Step::Microphone, Step::Camera, Step::Sockets, Step::Radio, Step::Battery,
        Step::Drives, Step::Memory, Step::Load,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Step::Parts => "parts",
            Step::Owner => "owner",
            Step::Keyboard => "keyboard",
            Step::Pointer => "pointer",
            Step::Touch => "touch",
            Step::Screen => "screen",
            Step::Speakers => "speakers",
            Step::Microphone => "microphone",
            Step::Camera => "camera",
            Step::Finger => "finger",
            Step::Sockets => "sockets",
            Step::Radio => "radio",
            Step::Battery => "battery",
            Step::Drives => "drives",
            Step::Memory => "memory",
            Step::Load => "load",
            Step::Case => "case",
        }
    }

    pub fn from_key(key: &str) -> Option<Step> {
        Step::ALL.into_iter().find(|step| step.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Step::Parts => "What is in it",
            Step::Owner => "Whose it is",
            Step::Keyboard => "Keyboard",
            Step::Pointer => "Touchpad and mouse",
            Step::Touch => "Touch screen",
            Step::Screen => "Screen",
            Step::Speakers => "Speakers",
            Step::Microphone => "Microphone",
            Step::Camera => "Camera",
            Step::Finger => "Fingerprint and face",
            Step::Sockets => "Sockets",
            Step::Radio => "Wi-Fi and Bluetooth",
            Step::Battery => "Battery",
            Step::Drives => "Drives",
            Step::Memory => "Memory",
            Step::Load => "Under load",
            Step::Case => "Case and hinges",
        }
    }

    pub fn group(self) -> Group {
        match self {
            Step::Parts | Step::Owner => Group::Papers,
            Step::Case => Group::Outside,
            Step::Keyboard | Step::Pointer | Step::Touch | Step::Finger => Group::Hands,
            Step::Screen | Step::Speakers | Step::Microphone | Step::Camera => Group::Senses,
            Step::Sockets | Step::Radio => Group::Links,
            Step::Battery | Step::Drives | Step::Memory | Step::Load => Group::Inside,
        }
    }

    /// What is looked at, short enough for two lines of a small tile.
    pub fn brief(self) -> &'static str {
        match self {
            Step::Parts => "What the PC itself reports, not what a sticker or an offer says",
            Step::Owner => "Whether a company can still lock it, and whether Windows is paid for",
            Step::Case => "Hinges, screws, cracks, and traces of a spilled drink",
            Step::Keyboard => "Every key once: dead ones, sticking ones, those that write twice",
            Step::Pointer => "Every place of the touchpad, every button, and a pointer that stands still",
            Step::Touch => "Dead strips and false touches, with up to ten fingers at once",
            Step::Finger => "Whether the sensor notices you. No fingerprint is read",
            Step::Screen => "Dead dots, clouds, stripes and burnt-in pictures on full colours",
            Step::Speakers => "Each side alone, then a slide from the deepest to the highest note",
            Step::Microphone => "Five seconds of you, to hear as others do in a call",
            Step::Camera => "Picture, colours, and the light that shows when it is on",
            Step::Sockets => "A plug into every one of them. Those that answer turn green",
            Step::Radio => "The signal beside the router, and whether Bluetooth finds your phone",
            Step::Battery => "What it holds now, against what it held when it was new",
            Step::Drives => "Kind, brand, age, wear and errors, as the drives tell them",
            Step::Memory => "Patterns through the free memory. One wrong bit is one too many",
            Step::Load => "Two minutes of real work: heat, noise and weak parts show",
        }
    }

    /// Why it is worth the time.
    pub fn aim(self) -> &'static str {
        match self {
            Step::Parts => "This is what the PC itself reports, not what a sticker or an offer says.",
            Step::Owner => "A PC that still belongs to a company can be locked from afar, long after you have paid.",
            Step::Keyboard => "One dead key on a laptop often means a whole new keyboard.",
            Step::Pointer => "Every place of the touchpad, every button, the wheel, and a pointer that stays where you leave it.",
            Step::Touch => "A touch screen often has one dead strip that nobody mentions.",
            Step::Screen => "The dearest part to replace. Full colours show what a normal picture hides.",
            Step::Speakers => "Each side alone, then a slide from the deepest to the highest note.",
            Step::Microphone => "Speak for five seconds and hear yourself as others do in a call.",
            Step::Camera => "Windows opens its own camera program. Pulse itself never sees the picture.",
            Step::Finger => "The sensor only has to notice you. No fingerprint is read or kept.",
            Step::Sockets => "Every socket gets a plug once. A dead one is often on the board and cannot be replaced.",
            Step::Radio => "Stand near the router: here the signal has to be strong.",
            Step::Battery => "Compares what it holds now with what it held when it was new.",
            Step::Drives => "What the drives tell about themselves: kind, brand, age, wear and errors.",
            Step::Memory => "Fills the free memory with patterns and reads them back. A single wrong bit is one too many.",
            Step::Load => "Two minutes of real work for processor and graphics card: heat, noise and weak parts show now.",
            Step::Case => "Five minutes with your eyes and hands tell more about its past than the seller.",
        }
    }

    pub fn todo(self) -> &'static [&'static str] {
        match self {
            Step::Parts => &["Compare the list with the offer.", "Compare the serial number with the label on the bottom, on the box and on the invoice."],
            Step::Owner => &["Pulse looks for the traces by itself.", "Ask for the invoice, and let the seller sign out of his accounts.", "Best is a Windows that is set up anew before your eyes. If it then asks for the account of a company, leave."],
            Step::Keyboard => &["Press every key once. One that does nothing: click it here with the pointer.", "The Windows key opens the start menu; press it again. Fn tells nobody anything: try it with the keys for sound.", "Without a pointer: hold Esc for two seconds to go on."],
            Step::Pointer => &["Move over the field until it is full.", "Press left, right and the middle, and scroll with two fingers or the wheel.", "Then take your hands off: the pointer has to stay still."],
            Step::Touch => &["Paint the whole field with one finger.", "Then put all five fingers of a hand on it at once."],
            Step::Screen => &["Wipe it, and set it to full brightness.", "Open the colours. A click marks a spot, the arrow keys go on, Esc ends."],
            Step::Speakers => &["Set the sound to about half.", "Play each side, then both, then the slide.", "Plug in headphones and play again."],
            Step::Microphone => &["Press Record and speak normally from half a metre away.", "Then listen to it."],
            Step::Camera => &["Open the camera and look at your face, a white wall and something dark.", "The light beside it has to come on."],
            Step::Finger => &["Press Start, then touch the sensor with one finger.", "Try it three times."],
            Step::Sockets => &["Plug a stick or a mouse into every USB socket, one after the other. Those that answer turn green.", "Then the charger, a second screen, a network cable and headphones, whatever you have with you."],
            Step::Radio => &["Connect to a network, or to the hotspot of your phone.", "Switch Bluetooth on and look whether it finds your phone."],
            Step::Battery => &["Pull the charger out and wait for a minute.", "Look at the case from the side: it has to be flat."],
            Step::Drives => &["Nothing to do but read. With administrator rights Pulse sees more of some drives.", "Hard disks: listen closely."],
            Step::Memory => &["Close what you do not need, then press Start.", "The more memory is free, the more of it is tested."],
            Step::Load => &["Plug the charger in and press Start.", "Listen to the fan, feel the air, and watch the screen for flashes."],
            Step::Case => &["Open and close the lid slowly, then lift the PC at one corner.", "Look into the sockets with a light, and at every screw.", "Turn it over: labels, feet, stains."],
        }
    }

    pub fn flaws(self) -> &'static [Flaw] {
        match self {
            Step::Parts => PARTS,
            Step::Owner => OWNER,
            Step::Keyboard => KEYBOARD,
            Step::Pointer => POINTER,
            Step::Touch => TOUCH,
            Step::Screen => SCREEN,
            Step::Speakers => SPEAKERS,
            Step::Microphone => MICROPHONE,
            Step::Camera => CAMERA,
            Step::Finger => FINGER,
            Step::Sockets => SOCKETS,
            Step::Radio => RADIO,
            Step::Battery => BATTERY,
            Step::Drives => DRIVES,
            Step::Memory => MEMORY,
            Step::Load => LOAD,
            Step::Case => CASE,
        }
    }

    /// About how long it takes, in seconds.
    pub fn seconds(self) -> u32 {
        match self {
            Step::Case | Step::Load => 150,
            Step::Keyboard | Step::Sockets | Step::Memory => 90,
            Step::Screen | Step::Battery | Step::Pointer => 70,
            Step::Parts | Step::Speakers => 45,
            _ => 25,
        }
    }
}

/// What the PC is sold as.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sold {
    New,
    #[default]
    Used,
    /// Nobody sells it: the user looks at his own PC.
    Mine,
}

impl Sold {
    pub const ALL: [Sold; 3] = [Sold::New, Sold::Used, Sold::Mine];

    pub fn label(self) -> &'static str {
        match self {
            Sold::New => "Sold as new",
            Sold::Used => "Used",
            Sold::Mine => "My own PC",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Sold::New => "Then traces of use count, too: hours of the drive, charges of the battery.",
            Sold::Used => "Bought from somebody, refurbished or from a shop for used PCs.",
            Sold::Mine => "To see in what shape your own PC is, or before you sell it.",
        }
    }

    fn key(self) -> &'static str {
        ["new", "used", "mine"][self as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Outcome {
    #[default]
    Open,
    Looked,
    Skipped,
}

/// Something Pulse has found by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub words: String,
    pub means: String,
    pub weight: Weight,
}

fn finding(weight: Weight, words: impl Into<String>, means: impl Into<String>) -> Finding {
    Finding { words: words.into(), means: means.into(), weight }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Done {
    pub outcome: Outcome,
    /// The flaws the user has ticked, by their keys.
    pub ticked: Vec<String>,
    pub found: Vec<Finding>,
    /// What was measured, for the report.
    pub facts: Vec<(String, String)>,
}

/// One flaw of the PC, wherever it comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct Bad {
    pub step: Step,
    pub words: String,
    pub means: String,
    pub weight: Weight,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Too little was looked at.
    Open,
    Good,
    Fair,
    Bargain,
    Avoid,
}

/// The check of one PC.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Check {
    /// Tells this PC from others when Pulse runs from a stick.
    pub id: u64,
    pub machine: String,
    pub sold: Sold,
    pub began: f64,
    /// When something was last added.
    pub changed: f64,
    pub steps: Vec<(Step, Done)>,
    /// Processor, memory and so on, for the report.
    pub parts: Vec<(String, String)>,
}

impl Check {
    pub fn new(id: u64, machine: &str, sold: Sold, steps: &[Step], now: f64) -> Check {
        Check { id, machine: machine.to_owned(), sold, began: now, changed: now, steps: steps.iter().map(|step| (*step, Done::default())).collect(), parts: Vec::new() }
    }

    pub fn of(&self, step: Step) -> Option<&Done> {
        self.steps.iter().find(|(own, _)| *own == step).map(|(_, done)| done)
    }

    pub fn of_mut(&mut self, step: Step) -> Option<&mut Done> {
        self.steps.iter_mut().find(|(own, _)| *own == step).map(|(_, done)| done)
    }

    pub fn looked_at(&self) -> usize {
        self.steps.iter().filter(|(_, done)| done.outcome == Outcome::Looked).count()
    }

    pub fn open(&self) -> usize {
        self.steps.iter().filter(|(_, done)| done.outcome == Outcome::Open).count()
    }

    pub fn is_over(&self) -> bool {
        !self.steps.is_empty() && self.open() == 0
    }

    /// The step after `step` that is still open, from the front again at the end.
    pub fn next_open(&self, step: Option<Step>) -> Option<Step> {
        let from = step.and_then(|step| self.steps.iter().position(|(own, _)| *own == step)).map_or(0, |at| at + 1);
        let count = self.steps.len();
        (0..count).map(|n| &self.steps[(from + n) % count]).find(|(_, done)| done.outcome == Outcome::Open).map(|(step, _)| *step)
    }

    /// The flaws of one step, heaviest first.
    pub fn bad_in(&self, step: Step) -> Vec<Bad> {
        let Some(done) = self.of(step).filter(|done| done.outcome != Outcome::Skipped) else { return Vec::new() };
        let ticked = step.flaws().iter().filter(|flaw| done.ticked.iter().any(|key| key == flaw.key)).map(|flaw| Bad { step, words: flaw.words.to_owned(), means: flaw.means.to_owned(), weight: flaw.weight });
        let found = done.found.iter().map(|found| Bad { step, words: found.words.clone(), means: found.means.clone(), weight: found.weight });
        let mut all: Vec<Bad> = found.chain(ticked).collect();
        all.sort_by_key(|bad| std::cmp::Reverse(bad.weight));
        all
    }

    /// Every flaw, heaviest first.
    pub fn bad(&self) -> Vec<Bad> {
        let mut all: Vec<Bad> = self.steps.iter().flat_map(|(step, _)| self.bad_in(*step)).collect();
        all.sort_by_key(|bad| std::cmp::Reverse(bad.weight));
        all
    }

    /// 100 less the points of every flaw. With one that forbids to buy it, at most 35.
    pub fn score(&self) -> u32 {
        let bad = self.bad();
        let score = 100u32.saturating_sub(bad.iter().map(|bad| bad.weight.points()).sum());
        if bad.iter().any(|bad| bad.weight == Stop) { score.min(35) } else { score }
    }

    pub fn verdict(&self) -> Verdict {
        let bad = self.bad();
        let heaviest = bad.first().map(|bad| bad.weight);
        // whatever is still open, this does not get better
        if heaviest == Some(Stop) {
            return Verdict::Avoid;
        }
        if self.looked_at() * 10 < self.steps.len() * 6 || self.steps.is_empty() {
            return Verdict::Open;
        }
        match self.score() {
            88.. if heaviest < Some(Big) => Verdict::Good,
            70.. => Verdict::Fair,
            45.. => Verdict::Bargain,
            _ => Verdict::Avoid,
        }
    }

    pub fn headline(&self) -> &'static str {
        match (self.verdict(), self.sold) {
            (Verdict::Open, _) if self.looked_at() == 0 => "Not looked at yet",
            (Verdict::Open, _) => "Still open",
            (Verdict::Good, Sold::Mine) => "In very good shape",
            (Verdict::Good, _) => "Good to buy",
            (Verdict::Fair, Sold::Mine) => "In good shape",
            (Verdict::Fair, _) => "Good, with small flaws",
            (Verdict::Bargain, Sold::Mine) => "Some things need repair",
            (Verdict::Bargain, _) => "Only at a lower price",
            (Verdict::Avoid, Sold::Mine) => "Something serious is wrong",
            (Verdict::Avoid, _) => "Better not",
        }
    }

    /// What to make of it, in a sentence or two.
    pub fn advice(&self) -> String {
        let bad = self.bad();
        let count = |weight: Weight| bad.iter().filter(|bad| bad.weight == weight).count();
        let skipped = self.steps.iter().filter(|(_, done)| done.outcome == Outcome::Skipped).count();
        let first = bad.first().map(|bad| bad.words.clone()).unwrap_or_default();
        let words = match (self.verdict(), self.sold) {
            (Verdict::Open, _) => {
                let minutes = self.steps.iter().filter(|(_, done)| done.outcome == Outcome::Open).map(|(step, _)| step.seconds()).sum::<u32>().div_ceil(60);
                let so_far = if bad.is_empty() { String::new() } else { format!(" So far: {}.", first.trim_end_matches('.')) };
                format!("{} of {} steps are left, about {minutes} minutes.{so_far}", self.open(), self.steps.len())
            }
            (Verdict::Avoid, Sold::Mine) if count(Stop) > 0 => format!("{first}. Take care of this first."),
            (Verdict::Avoid, _) if count(Stop) > 0 => format!("{first}. Do not pay before that is put right."),
            (Verdict::Avoid, Sold::Mine) => "Too much is broken for a small repair. Ask what it costs before you put money into it.".to_owned(),
            (Verdict::Avoid, _) => "Too much is wrong with it. Another one will give you less trouble.".to_owned(),
            (_, Sold::New) if count(Middle) + count(Big) > 0 => "A new PC should have none of this. Let the shop exchange it, as long as you can still give it back.".to_owned(),
            (Verdict::Bargain, Sold::Mine) => "The list below says what, the heaviest first.".to_owned(),
            (Verdict::Bargain, _) => "Ask what the repairs cost, and take that off the price. The list below is your argument.".to_owned(),
            (_, Sold::Mine) if bad.is_empty() => "Nothing wrong was found.".to_owned(),
            (_, _) if bad.is_empty() => "Nothing wrong was found. Keep this report together with the invoice.".to_owned(),
            (_, Sold::Mine) => "Nothing serious. The list below says what could be better.".to_owned(),
            (_, _) => "Nothing speaks against it. The flaws below are a reason to ask for a little less.".to_owned(),
        };
        if skipped > 0 && self.verdict() != Verdict::Open { format!("{words} {skipped} step{} skipped.", if skipped == 1 { " was" } else { "s were" }) } else { words }
    }
}

// ---- what Pulse finds by itself -----------------------------------------------------------------------

/// What this PC has, asked once when the check begins.
#[derive(Clone, Debug, Default)]
pub struct Here {
    pub ties: Ties,
    pub panels: Vec<Panel>,
    /// How many fingers the screen notices at once; 0 when it is none for touching.
    pub touch: u32,
    pub bluetooth: Option<bool>,
    pub camera: bool,
    pub fingers: Vec<String>,
    pub faces: Vec<String>,
    pub microphones: usize,
    /// What Windows has written down about trouble; None where nobody writes.
    pub past: Option<Past>,
}

/// How often something serious went wrong in the last 30 days, as far as the log of Windows goes back.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Past {
    pub since: f64,
    /// Blue screens, and times the PC went off without a shutdown.
    pub crashes: usize,
    pub graphics: usize,
    pub hardware: usize,
    pub drives: usize,
}

impl Past {
    fn read() -> Option<Past> {
        use crate::reliability::{self, Lane};
        if !crate::sources::eventlog::AVAILABLE {
            return None;
        }
        let report = reliability::read(crate::when::now(), 0);
        let count = |lane: Lane| report.incidents.iter().filter(|incident| incident.lane == lane && incident.level == Level::Bad && !incident.ordinary).count();
        report.error.is_none().then(|| Past { since: report.since, crashes: count(Lane::Windows), graphics: count(Lane::Graphics), hardware: count(Lane::Hardware), drives: count(Lane::Drives) })
    }

    /// "2 crashes, 1 reset of the graphics driver"
    pub fn words(&self) -> String {
        let of = |n: usize, one: &str, many: &str| (n > 0).then(|| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") });
        let all: Vec<String> = [
            of(self.crashes, "crash or sudden end", "crashes and sudden ends"),
            of(self.graphics, "failure of the graphics driver", "failures of the graphics driver"),
            of(self.hardware, "error of the hardware", "errors of the hardware"),
            of(self.drives, "error of a drive", "errors of a drive"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if all.is_empty() { "nothing serious".to_owned() } else { all.join(", ") }
    }
}

impl Here {
    /// Takes a moment, so not on the thread that draws.
    pub fn look() -> Here {
        use crate::sources::{finger, hear, screens, whose};
        Here {
            ties: whose::ties(),
            panels: screens::panels(),
            touch: whose::touch_points(),
            bluetooth: whose::bluetooth(),
            camera: whose::has_camera(),
            fingers: finger::finger_sensors(),
            faces: finger::face_sensors(),
            microphones: hear::microphones().len(),
            past: Past::read(),
        }
    }

    pub fn inside(&self) -> Option<&Panel> {
        self.panels.iter().find(|panel| panel.link == Link::Inside)
    }

    /// The steps that make sense for this PC.
    pub fn steps(&self, info: &StaticInfo) -> Vec<Step> {
        let portable = self.ties.portable || info.battery.present;
        let there = |step: &Step| match step {
            Step::Touch => self.touch > 0,
            Step::Camera => self.camera || portable,
            Step::Microphone => self.microphones > 0 || portable,
            Step::Finger => !self.fingers.is_empty() || !self.faces.is_empty(),
            Step::Battery => portable,
            _ => true,
        };
        Step::ALL.into_iter().filter(there).collect()
    }
}

/// The year in which a processor came out, to about a year; None for one that is not known.
pub fn processor_year(name: &str) -> Option<u16> {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let words: Vec<&str> = name.split([' ', '-']).filter(|word| !word.is_empty()).collect();
    let after = |mark: &str| words.iter().position(|word| word.eq_ignore_ascii_case(mark)).map(|at| &words[at + 1..]);
    let digits = |word: &str| word.chars().take_while(char::is_ascii_digit).collect::<String>();
    if let Some(rest) = after("Ultra") {
        // "Core Ultra 7 155H": the first of three digits
        let number = rest.iter().map(|word| digits(word)).find(|number| number.len() == 3)?;
        return Some(match number.as_bytes()[0] {
            b'1' => 2023,
            b'2' => 2024,
            _ => 2026,
        });
    }
    if let Some(at) = words.iter().position(|word| matches!(*word, "i3" | "i5" | "i7" | "i9")) {
        let number = digits(words.get(at + 1)?);
        // "8250" is the 8th generation, "11850" the 11th; "1165G7" and "1065G7" are written with four digits, too
        let generation: u32 = match number.len() {
            3 => 1,
            4 if number.starts_with('1') => number[..2].parse().ok()?,
            4 => number[..1].parse().ok()?,
            5 => number[..2].parse().ok()?,
            _ => return None,
        };
        const YEARS: [u16; 14] = [2010, 2011, 2012, 2013, 2015, 2015, 2017, 2018, 2019, 2020, 2021, 2022, 2023, 2023];
        return YEARS.get(generation.checked_sub(1)? as usize).copied();
    }
    if words.contains(&"Ryzen") {
        if words.contains(&"AI") {
            return Some(2024);
        }
        let number = words.iter().map(|word| digits(word)).find(|number| number.len() == 4)?;
        return Some(match number.as_bytes()[0] {
            b'1' => 2017,
            b'2' => 2018,
            b'3' => 2019,
            b'4' => 2020,
            b'5' => 2021,
            b'6' => 2022,
            b'7' => 2023,
            b'8' => 2024,
            b'9' => 2024,
            _ => return None,
        });
    }
    None
}

/// The year before which this PC cannot have been built, and which part tells it.
pub fn not_before(info: &StaticInfo, here: &Here) -> Option<(u16, &'static str)> {
    let screen = here.inside().and_then(|panel| panel.made).map(|(_, year)| (year, "its screen"));
    let processor = processor_year(&info.cpu_name).map(|year| (year, "its processor"));
    let battery = info.battery.made.map(|(year, _)| (year, "its battery"));
    [processor, screen, battery].into_iter().flatten().max_by_key(|(year, _)| *year)
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.0} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// "32 GB DDR4-3200, 2 modules"
pub fn memory_words(info: &StaticInfo) -> Option<String> {
    let modules: Vec<_> = info.smbios.memory.iter().filter(|module| module.size_bytes > 0).collect();
    let first = modules.first()?;
    let speed = if first.configured_mts > 0 { format!("-{}", first.configured_mts) } else { String::new() };
    let kind = if first.type_name.is_empty() || first.type_name == "Unknown" { String::new() } else { format!(" {}{speed}", first.type_name) };
    let slots = if info.smbios.mem_slots as usize > modules.len() { format!(" in {} slots", info.smbios.mem_slots) } else { String::new() };
    Some(format!("{}{kind}, {} module{}{slots}", gigabytes(modules.iter().map(|module| module.size_bytes).sum()), modules.len(), if modules.len() == 1 { "" } else { "s" }))
}

fn without_marks(name: &str) -> String {
    name.replace("(R)", "").replace("(TM)", "").split(" @ ").next().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The drives of this PC, without sticks and cards.
pub fn drives(info: &StaticInfo, snap: &Snapshot) -> Vec<(About, Option<u64>)> {
    let own = |about: &About| !matches!(about.kind, Kind::Usb | Kind::Card | Kind::Virtual);
    let mut seen = Vec::new();
    let mut drives: Vec<(About, Option<u64>)> = Vec::new();
    for health in snap.disks.iter().filter_map(|disk| disk.health.as_ref()) {
        if seen.contains(&health.index) {
            continue;
        }
        seen.push(health.index);
        let spec = info.specs.disk(health.index);
        drives.push((About::of(health, spec), spec.and_then(|spec| spec.bytes())));
    }
    // a PC that only has such drives still shows them
    if drives.iter().any(|(about, _)| own(about)) {
        drives.retain(|(about, _)| own(about));
    }
    drives
}

/// The list to compare with the offer.
pub fn parts(info: &StaticInfo, snap: &Snapshot, here: &Here) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let mut add = |name: &str, value: String| {
        if !value.trim().is_empty() {
            parts.push((name.to_owned(), value));
        }
    };
    add("PC", info.smbios.machine());
    let year = processor_year(&info.cpu_name).map(|year| format!(", from about {year}")).unwrap_or_default();
    let threads = if info.logical_cpus > 0 { format!(", {} threads", info.logical_cpus) } else { String::new() };
    add("Processor", format!("{}{threads}{year}", without_marks(&info.cpu_name)));
    add("Memory", memory_words(info).unwrap_or_else(|| gigabytes(snap.mem.total)));
    for gpu in snap.gpus.iter().filter(|gpu| !gpu.software) {
        let own = if gpu.dedicated_total >= 1 << 30 { format!(", {} of its own memory", gigabytes(gpu.dedicated_total)) } else { ", shares the memory of the PC".to_owned() };
        add("Graphics", format!("{}{own}", without_marks(&gpu.name)));
    }
    for (about, size) in drives(info, snap) {
        let size = size.map(|size| format!("{}, ", crate::drive_card::size_words(size))).unwrap_or_default();
        add("Drive", format!("{size}{}, {}", about.name, about.kind.label()));
    }
    for panel in here.panels.iter().filter(|panel| panel.link == Link::Inside) {
        add("Screen", format!("{}{}", panel.shape(), panel.colours.map(|share| format!(", {share:.0} % of sRGB")).unwrap_or_default()));
    }
    if let Some(battery) = battery_words(&info.battery) {
        add("Battery", battery);
    }
    add("System", format!("{} {}{}", info.os_name, info.os_version, if here.ties.key_inside { ", with a licence stored in the PC" } else { "" }).trim().to_owned());
    if let Some((year, part)) = not_before(info, here) {
        add("Built", format!("in {year} or later, as {part} tells"));
    }
    parts
}

/// "83 Wh when new, holds 81 % of that"
fn battery_words(battery: &BatteryStatic) -> Option<String> {
    let full = battery.designed_mwh.filter(|_| battery.present && !battery.relative_units)?;
    let left = battery_share(battery).map(|share| format!(", holds {share:.0} % of that now")).unwrap_or_default();
    Some(format!("{:.0} Wh when new{left}", f64::from(full) / 1000.0))
}

/// How much of its first capacity a battery still holds, in percent.
pub fn battery_share(battery: &BatteryStatic) -> Option<f32> {
    let (new, now) = (battery.designed_mwh?, battery.full_charged_mwh?);
    (new > 0 && now > 0).then(|| (now as f32 / new as f32 * 100.0).min(100.0))
}

pub fn of_parts(info: &StaticInfo) -> Vec<Finding> {
    let mut found = Vec::new();
    let modules: Vec<_> = info.smbios.memory.iter().filter(|module| module.size_bytes > 0).collect();
    let bytes: u64 = modules.iter().map(|module| module.size_bytes).sum();
    let name = info.cpu_name.to_lowercase();
    if name.contains("0000") || name.contains("eng sample") || name.contains("engineering") {
        found.push(finding(Big, "The processor is a sample for tests", "It was never meant to be sold, may be slower than the real one, and has no warranty."));
    }
    if bytes > 0 && bytes < 7 << 30 {
        found.push(finding(Middle, format!("Only {} of memory", gigabytes(bytes)), "Too little for Windows today. Ask whether more can be put in, and what it costs."));
    }
    let soldered = modules.iter().any(|module| module.form_factor.to_lowercase().contains("chip") || module.type_name.starts_with("LP"));
    if modules.len() == 1 && !soldered && info.smbios.mem_slots > 1 {
        found.push(finding(Small, "One memory module instead of two", "The memory works at half its width. A second module of the same kind makes games and the built-in graphics clearly faster."));
    }
    let slow = modules.iter().find(|module| module.configured_mts > 0 && f64::from(module.configured_mts) < f64::from(module.speed_mts) * 0.9);
    if let Some(module) = slow {
        found.push(finding(Small, format!("The memory runs at {} instead of {} MT/s", module.configured_mts, module.speed_mts), "Often a setting of the firmware (XMP or EXPO), or the processor takes no more."));
    }
    found
}

/// `build`: the number of Windows, 0 on Linux.
pub fn of_owner(ties: &Ties, build: u32) -> Vec<Finding> {
    const LEAVE: &str = "The company can lock it or ask for its own account at any time. Only the company can let it go, so do not pay before that has happened and Windows was set up anew.";
    let mut found = Vec::new();
    let mut tied = |who: &Option<String>, how: &str| {
        if let Some(who) = who {
            found.push(finding(Stop, format!("It still belongs to {who} ({how})"), LEAVE));
        }
    };
    tied(&ties.autopilot, "registered for the setup of a company");
    tied(&ties.managed, "managed from afar");
    tied(&ties.cloud, "joined to its network at Microsoft");
    tied(&ties.domain, "joined to its network");
    // the same company in several places is one reason, not four
    found.truncate(1);
    if ties.tracker {
        found.push(finding(Big, "A program against theft is at work", "Absolute, also known as Computrace, sits in the firmware and reports where the PC is. The former owner has to end it."));
    }
    if ties.start_password == Some(true) {
        found.push(finding(Big, "A password is asked before it starts", "Have it told and switched off. After a dead battery on the board nobody else can start it."));
    }
    if ties.setup_password == Some(true) {
        found.push(finding(Middle, "A password guards the settings of the firmware", "Without it you cannot start from a stick or change those settings, and only the maker can remove it. Ask the seller for it, or to take it out."));
    }
    if let Some(server) = &ties.key_server {
        if ties.belongs_to().is_none() {
            found.push(finding(Middle, "Windows is kept alive by a key server", format!("It asks \"{server}\". Companies do that, and so do cracks. Reckon with the price of a licence.")));
        }
    } else if ties.genuine == Some(false) {
        found.push(finding(Middle, "Windows is not activated", if ties.key_inside { "A licence is stored in the PC, so a fresh setup of the right edition should bring it back." } else { "Reckon with the price of a licence." }));
    }
    if (1..22_000).contains(&build) {
        let (weight, means) = match ties.chip {
            Some(true) => (Small, "Windows 10 gets no more updates since October 2025. This PC has the security chip that Windows 11 asks for, so look whether Settings > Windows Update offers it."),
            _ => (Middle, "Windows 10 gets no more updates since October 2025, and the security chip that Windows 11 asks for is missing or switched off."),
        };
        found.push(finding(weight, "Still Windows 10", means));
    }
    found
}

pub fn of_battery(battery: &BatteryStatic, sold: Sold) -> Vec<Finding> {
    let mut found = Vec::new();
    if !battery.present {
        found.push(finding(Big, "No battery was found", "It is missing or completely dead."));
        return found;
    }
    if let Some(share) = battery_share(battery).filter(|_| !battery.relative_units) {
        let words = format!("The battery holds {share:.0} % of what it did when new");
        match share {
            s if s < 50.0 => found.push(finding(Big, words, "It has to be replaced soon. Look up what a new one costs for this model, and take that off the price.")),
            s if s < 70.0 => found.push(finding(Middle, words, "It works for shorter and shorter times. Reckon with a new one within a year.")),
            s if s < 80.0 => found.push(finding(Small, words, "Below 80 % makers call a battery worn. It still does its work.")),
            s if s < 97.0 && sold == Sold::New => found.push(finding(Middle, words, "A new battery holds all of it. This one was used or lay around for long.")),
            _ => {}
        }
    }
    if let Some(cycles) = battery.cycle_count.filter(|cycles| *cycles > 5 && sold == Sold::New) {
        found.push(finding(Big, format!("The battery was charged {cycles} times"), "This PC is not new."));
    } else if let Some(cycles) = battery.cycle_count.filter(|cycles| *cycles > 800) {
        found.push(finding(Small, format!("The battery was charged {} times", group_thousands(u64::from(cycles))), "Most are made for 500 to 1,000 full charges."));
    }
    found
}

pub fn of_drive(about: &About, sold: Sold) -> Vec<Finding> {
    let mut found = Vec::new();
    let words = format!("{} {}", about.name, about.verdict.words);
    match about.verdict.level {
        Level::Bad => found.push(finding(Stop, words, "A drive that announces its end. Reckon with a new one, and keep no files on this one.")),
        Level::Warn => found.push(finding(Middle, words, "It works, but it will not for long. Reckon with a new drive.")),
        _ => {}
    }
    if about.verdict.level == Level::Info && about.verdict.left.is_some() {
        found.push(finding(Small, format!("{} was {}", about.name, about.verdict.words), "It has been written to a lot. Enough is left for years of normal work."));
    }
    if sold == Sold::New {
        // the maker and the shop need an hour or two for their own tests
        if let Some(hours) = about.hours.filter(|hours| *hours > 24) {
            found.push(finding(Big, format!("The drive has run for {} hours", group_thousands(hours)), "This PC is not new."));
        } else if let Some(bytes) = about.written.filter(|bytes| *bytes > 400 << 30) {
            found.push(finding(Middle, format!("{} were written to the drive", fmt_bytes(bytes.min(u128::from(u64::MAX)) as u64)), "More than the setup of Windows needs. Ask what it was used for."));
        }
    }
    if matches!(about.kind, Kind::HardDisk(_)) {
        found.push(finding(Small, format!("{} is a hard disk", about.name), "It works, but an SSD makes the whole PC many times quicker. Reckon with the price of one if Windows is on it."));
    }
    if let Some(more) = about.link.as_ref().and_then(|link| link.held_back.as_ref()) {
        if !matches!(about.kind, Kind::HardDisk(_)) {
            found.push(finding(Small, format!("{} could do {more}", about.name), "Its slot or the processor is slower. In daily work nobody notices that."));
        }
    }
    found
}

/// What the test under load has seen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heat {
    pub seconds: f32,
    /// The highest temperature of the processor and of the graphics card, in degrees.
    pub cpu_most: Option<f32>,
    pub gpu_most: Option<f32>,
    /// Clock of the processor at the end compared with the one it is sold with, in percent.
    pub pace: Option<f32>,
    /// The graphics card was slowed down by its heat for this share of the time, in percent.
    pub gpu_slowed: Option<f32>,
}

pub fn of_load(heat: &Heat) -> Vec<Finding> {
    let mut found = Vec::new();
    if let Some(pace) = heat.pace.filter(|pace| *pace < 85.0) {
        let hot = heat.cpu_most.is_some_and(|most| most >= 90.0);
        let why = if hot { "It gets too hot. Often dust, or dried paste between processor and cooler; cleaning helps." } else { "Held back by its power settings, the charger or its cooling. Look whether the right charger is plugged in." };
        found.push(finding(if pace < 60.0 { Big } else { Middle }, format!("The processor falls to {pace:.0} % of its pace"), why));
    } else if let Some(most) = heat.cpu_most.filter(|most| *most >= 97.0) {
        found.push(finding(Small, format!("The processor reaches {most:.0} \u{b0}C"), "Many thin laptops do that and stay quick. Cleaning the fan does no harm."));
    }
    if let Some(slowed) = heat.gpu_slowed.filter(|slowed| *slowed > 25.0) {
        found.push(finding(Middle, "The graphics card is slowed down by its heat", format!("For {slowed:.0} % of the test. Often dust in the cooler.")));
    }
    found
}

/// What the log of Windows says about weak parts.
pub fn of_past(past: &Past) -> Vec<Finding> {
    const LOOK: &str = "The page Reliability tells each of them with its reason.";
    let mut found = Vec::new();
    if past.hardware > 0 {
        found.push(finding(Middle, format!("Windows has noted {}", Past { hardware: past.hardware, ..Past::default() }.words()), format!("Processor, memory or a card made mistakes. {LOOK}")));
    }
    if past.drives > 0 {
        found.push(finding(Middle, format!("Windows has noted {}", Past { drives: past.drives, ..Past::default() }.words()), format!("A drive or its cable did not answer as it should. {LOOK}")));
    }
    let falls = past.crashes + past.graphics;
    if falls > 0 {
        let words = Past { crashes: past.crashes, graphics: past.graphics, ..Past::default() }.words();
        found.push(finding(if falls > 2 { Middle } else { Small }, format!("Windows has noted {words}"), format!("Once can be bad luck, often is a weak part or a bad driver. {LOOK}")));
    }
    found
}

pub fn of_radio(has_wifi: bool, signal: Option<u32>, bluetooth: Option<bool>, portable: bool) -> Vec<Finding> {
    let mut found = Vec::new();
    if portable && !has_wifi {
        found.push(finding(Middle, "No Wi-Fi was found", "The card is missing, broken or has no driver."));
    }
    if let Some(signal) = signal.filter(|signal| *signal < 40) {
        found.push(finding(Small, format!("The Wi-Fi signal is at {signal} %"), "Go nearer to the router and look again. If it stays, an antenna is loose."));
    }
    if portable && bluetooth.is_none() {
        found.push(finding(Small, "No Bluetooth was found", "Missing, switched off in the firmware, or without a driver."));
    }
    found
}

// ---- kept in a file -----------------------------------------------------------------------------------

/// One line for each fact, its parts apart by tabs.
fn clean(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

impl Check {
    pub fn write(&self) -> String {
        let mut out = format!("pulse check 1\nid\t{:016x}\nmachine\t{}\nsold\t{}\nbegan\t{}\nchanged\t{}\n", self.id, clean(&self.machine), self.sold.key(), self.began, self.changed);
        for (name, value) in &self.parts {
            out += &format!("part\t{}\t{}\n", clean(name), clean(value));
        }
        for (step, done) in &self.steps {
            let key = step.key();
            out += &format!("step\t{key}\t{}\n", ["open", "looked", "skipped"][done.outcome as usize]);
            for ticked in &done.ticked {
                out += &format!("tick\t{key}\t{}\n", clean(ticked));
            }
            for found in &done.found {
                out += &format!("find\t{key}\t{}\t{}\t{}\n", found.weight.key(), clean(&found.words), clean(&found.means));
            }
            for (name, value) in &done.facts {
                out += &format!("fact\t{key}\t{}\t{}\n", clean(name), clean(value));
            }
        }
        out
    }

    pub fn read(text: &str) -> Option<Check> {
        let mut lines = text.lines();
        if lines.next()?.trim() != "pulse check 1" {
            return None;
        }
        let mut check = Check::default();
        for line in lines {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[..] {
                ["id", id] => check.id = u64::from_str_radix(id, 16).ok()?,
                ["machine", name] => check.machine = name.to_owned(),
                ["sold", sold] => check.sold = Sold::ALL.into_iter().find(|own| own.key() == sold)?,
                ["began", when] => check.began = when.parse().ok()?,
                ["changed", when] => check.changed = when.parse().ok()?,
                ["part", name, value] => check.parts.push((name.to_owned(), value.to_owned())),
                ["step", key, outcome] => {
                    // a step that a newer Pulse knows is left out
                    let Some(step) = Step::from_key(key) else { continue };
                    let outcome = match outcome {
                        "looked" => Outcome::Looked,
                        "skipped" => Outcome::Skipped,
                        _ => Outcome::Open,
                    };
                    check.steps.push((step, Done { outcome, ..Done::default() }));
                }
                ["tick", key, flaw] => {
                    if let Some(done) = Step::from_key(key).and_then(|step| check.of_mut(step)) {
                        done.ticked.push(flaw.to_owned());
                    }
                }
                ["find", key, weight, words, means] => {
                    let weight = Weight::ALL.into_iter().find(|own| own.key() == weight);
                    if let (Some(done), Some(weight)) = (Step::from_key(key).and_then(|step| check.of_mut(step)), weight) {
                        done.found.push(finding(weight, words, means));
                    }
                }
                ["fact", key, name, value] => {
                    if let Some(done) = Step::from_key(key).and_then(|step| check.of_mut(step)) {
                        done.facts.push((name.to_owned(), value.to_owned()));
                    }
                }
                _ => {}
            }
        }
        (!check.steps.is_empty() && check.began > 0.0).then_some(check)
    }
}

/// One file for every PC that was checked, so that a stick with Pulse on it can compare them.
pub fn folder() -> PathBuf {
    crate::settings::data_dir().join("checks")
}

pub fn file(check: &Check) -> PathBuf {
    folder().join(format!("{:016x}-{:.0}.txt", check.id, check.began))
}

pub fn save(check: &Check) {
    let _ = std::fs::create_dir_all(folder());
    let _ = std::fs::write(file(check), check.write());
}

pub fn remove(check: &Check) {
    let _ = std::fs::remove_file(file(check));
}

/// All that were kept, the newest first.
pub fn past() -> Vec<Check> {
    let entries = std::fs::read_dir(folder()).into_iter().flatten().flatten();
    let mut all: Vec<Check> = entries.filter_map(|entry| std::fs::read_to_string(entry.path()).ok()).filter_map(|text| Check::read(&text)).collect();
    all.sort_by(|a, b| b.changed.total_cmp(&a.changed));
    all
}

/// Tells one PC from another by its maker, its model, its number and its board.
pub fn id_of(info: &StaticInfo, ties: &Ties) -> u64 {
    let words = [&info.smbios.sys_manufacturer, &info.smbios.sys_product, &info.smbios.board_product, &ties.serial, &info.cpu_name];
    words.iter().flat_map(|word| word.bytes().chain([0])).fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drives;
    use crate::snapshot::{AtaSmart, DriveHealth, MemModule, NvmeSmart};

    fn sample() -> Check {
        Check::new(7, "HP ZBook", Sold::Used, &Step::ALL, 1000.0)
    }

    fn look(check: &mut Check, step: Step, ticked: &[&str]) {
        let done = check.of_mut(step).unwrap();
        done.outcome = Outcome::Looked;
        done.ticked = ticked.iter().map(|key| (*key).to_owned()).collect();
    }

    #[test]
    fn every_step_is_there_once_and_says_what_to_do() {
        for (n, step) in Step::ALL.into_iter().enumerate() {
            assert!(!Step::ALL[..n].contains(&step));
            assert_eq!(Step::from_key(step.key()), Some(step));
            assert!(!step.flaws().is_empty() && !step.todo().is_empty() && step.aim().ends_with('.'));
            for (i, flaw) in step.flaws().iter().enumerate() {
                assert!(flaw.means.ends_with('.') && !flaw.words.ends_with('.'), "{}", flaw.words);
                assert!(!step.flaws()[..i].iter().any(|other| other.key == flaw.key), "{} twice", flaw.key);
            }
        }
        // the groups stand together in the list
        let groups: Vec<Group> = Step::ALL.map(Step::group).to_vec();
        let mut order = groups.clone();
        order.dedup();
        assert_eq!(order.len(), 6, "{order:?}");
    }

    #[test]
    fn the_score_is_what_the_flaws_take_off() {
        let mut check = sample();
        assert_eq!((check.score(), check.verdict(), check.headline()), (100, Verdict::Open, "Not looked at yet"));
        for step in Step::ALL {
            look(&mut check, step, &[]);
        }
        assert_eq!((check.score(), check.verdict()), (100, Verdict::Good));
        look(&mut check, Step::Case, &["scratches", "feet"]);
        assert_eq!((check.score(), check.verdict()), (94, Verdict::Good));
        look(&mut check, Step::Speakers, &["side"]);
        assert_eq!((check.score(), check.verdict()), (86, Verdict::Fair));
        // one serious flaw alone is never "good to buy"
        look(&mut check, Step::Speakers, &[]);
        look(&mut check, Step::Case, &["hinge"]);
        assert_eq!((check.score(), check.verdict()), (82, Verdict::Fair));
        look(&mut check, Step::Screen, &["lines"]);
        assert_eq!((check.score(), check.verdict(), check.headline()), (64, Verdict::Bargain, "Only at a lower price"));
        look(&mut check, Step::Pointer, &["raised"]);
        assert_eq!((check.score(), check.verdict()), (19, Verdict::Avoid));
        assert_eq!(check.bad()[0].weight, Weight::Stop);
        assert!(check.advice().starts_with("The touchpad stands higher on one side."), "{}", check.advice());
    }

    #[test]
    fn something_that_forbids_to_buy_it_counts_before_the_end() {
        let mut check = sample();
        look(&mut check, Step::Battery, &["swollen"]);
        assert_eq!((check.verdict(), check.score()), (Verdict::Avoid, 35));
        // a step that was skipped after all takes nothing off
        check.of_mut(Step::Battery).unwrap().outcome = Outcome::Skipped;
        assert_eq!((check.verdict(), check.score()), (Verdict::Open, 100));
    }

    #[test]
    fn steps_follow_each_other() {
        let mut check = sample();
        assert_eq!(check.next_open(None), Some(Step::Parts));
        assert_eq!(check.next_open(Some(Step::Parts)), Some(Step::Owner));
        look(&mut check, Step::Owner, &[]);
        assert_eq!(check.next_open(Some(Step::Parts)), Some(Step::Case));
        assert_eq!(check.next_open(Some(Step::Load)), Some(Step::Parts), "from the front again");
        for step in Step::ALL {
            look(&mut check, step, &[]);
        }
        assert!(check.is_over() && check.next_open(None).is_none());
    }

    #[test]
    fn a_check_survives_its_file() {
        let mut check = sample();
        check.parts = vec![("Processor".into(), "Intel i7".into()), ("Odd".into(), "tab\there".into())];
        look(&mut check, Step::Keyboard, &["worn"]);
        check.of_mut(Step::Drives).unwrap().found = vec![finding(Weight::Big, "The drive has run for 3,199 hours", "This PC is not new.")];
        check.of_mut(Step::Drives).unwrap().facts = vec![("Model".into(), "Samsung PM981".into())];
        check.of_mut(Step::Touch).unwrap().outcome = Outcome::Skipped;
        let again = Check::read(&check.write()).unwrap();
        check.parts[1].1 = "tab here".into();
        assert_eq!(again, check);
        assert_eq!(Check::read("something else"), None);
        assert_eq!(Check::read("pulse check 1\nstep\tkeyboard\topen"), None, "without a beginning it is none");
    }

    #[test]
    fn processors_have_their_year() {
        let year = |name: &str| processor_year(name);
        assert_eq!(year("11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz"), Some(2021));
        assert_eq!(year("Intel(R) Core(TM) i5-8250U CPU @ 1.60GHz"), Some(2018));
        assert_eq!(year("11th Gen Intel(R) Core(TM) i5-1135G7 @ 2.40GHz"), Some(2021));
        assert_eq!(year("Intel(R) Core(TM) i5-1035G1 CPU @ 1.00GHz"), Some(2020));
        assert_eq!(year("Intel(R) Core(TM) i7-4770K CPU"), Some(2013));
        assert_eq!(year("Intel(R) Core(TM) Ultra 7 155H"), Some(2023));
        assert_eq!(year("AMD Ryzen 7 5800H with Radeon Graphics"), Some(2021));
        assert_eq!(year("AMD Ryzen AI 9 HX 370 w/ Radeon 890M"), Some(2024));
        assert_eq!(year("Intel(R) Celeron(R) N4020"), None);
    }

    #[test]
    fn a_pc_of_a_company_is_not_for_sale() {
        let free = Ties { genuine: Some(true), key_inside: true, chip: Some(true), ..Ties::default() };
        assert!(of_owner(&free, 26_200).is_empty());
        let tied = Ties { autopilot: Some("example.com".into()), managed: Some("example.com".into()), ..free.clone() };
        let found = of_owner(&tied, 26_200);
        assert_eq!((found.len(), found[0].weight), (1, Weight::Stop));
        assert!(found[0].words.contains("example.com"));
        let found = of_owner(&Ties { setup_password: Some(true), genuine: Some(false), ..free.clone() }, 19_045);
        assert_eq!(found.iter().map(|f| f.weight).collect::<Vec<_>>(), [Weight::Middle, Weight::Middle, Weight::Small]);
        // the key server of a company that owns the PC is not one of a crack
        let found = of_owner(&Ties { key_server: Some("kms.example.com".into()), domain: Some("EXAMPLE".into()), ..free }, 26_200);
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn batteries_and_drives_tell_their_age() {
        let battery = |now: u32, cycles: u32| BatteryStatic { present: true, designed_mwh: Some(80_000), full_charged_mwh: Some(now), cycle_count: Some(cycles), ..BatteryStatic::default() };
        let weights = |found: Vec<Finding>| found.iter().map(|f| f.weight).collect::<Vec<_>>();
        assert!(of_battery(&battery(79_000, 2), Sold::New).is_empty());
        assert_eq!(weights(of_battery(&battery(72_000, 60), Sold::New)), [Weight::Middle, Weight::Big]);
        assert!(of_battery(&battery(72_000, 60), Sold::Used).is_empty());
        assert_eq!(weights(of_battery(&battery(36_000, 900), Sold::Used)), [Weight::Big, Weight::Small]);
        assert_eq!(weights(of_battery(&BatteryStatic::default(), Sold::Used)), [Weight::Big]);

        let drive = |health: DriveHealth| drives::About::of(&health, None);
        let nvme = |used: u8, hours: u64| DriveHealth { model: "Samsung SSD 980 PRO 1TB".into(), bus_type: "NVMe".into(), nvme: Some(NvmeSmart { percentage_used: used, power_on_hours: hours, available_spare: 100, spare_threshold: 10, ..NvmeSmart::default() }), ..DriveHealth::default() };
        assert!(of_drive(&drive(nvme(4, 3000)), Sold::Used).is_empty());
        assert_eq!(weights(of_drive(&drive(nvme(4, 3000)), Sold::New)), [Weight::Big]);
        assert!(of_drive(&drive(nvme(0, 3)), Sold::New).is_empty());
        let failing = DriveHealth { model: "ST1000LM035".into(), bus_type: "SATA".into(), ata: Some(AtaSmart { failing: true, ..AtaSmart::default() }), ..DriveHealth::default() };
        assert_eq!(weights(of_drive(&drive(failing), Sold::Used)), [Weight::Stop]);
    }

    #[test]
    fn the_past_speaks() {
        assert!(of_past(&Past::default()).is_empty());
        assert_eq!(Past::default().words(), "nothing serious");
        let past = Past { crashes: 2, graphics: 1, hardware: 1, ..Past::default() };
        assert_eq!(past.words(), "2 crashes and sudden ends, 1 failure of the graphics driver, 1 error of the hardware");
        assert_eq!(of_past(&past).iter().map(|f| f.weight).collect::<Vec<_>>(), [Weight::Middle, Weight::Middle]);
        assert_eq!(of_past(&Past { crashes: 1, ..Past::default() })[0].weight, Weight::Small);
    }

    #[test]
    fn heat_and_memory() {
        assert!(of_load(&Heat { pace: Some(104.0), cpu_most: Some(88.0), ..Heat::default() }).is_empty());
        assert_eq!(of_load(&Heat { pace: Some(55.0), cpu_most: Some(96.0), ..Heat::default() })[0].weight, Weight::Big);
        assert_eq!(of_load(&Heat { gpu_slowed: Some(60.0), ..Heat::default() })[0].weight, Weight::Middle);
        let module = |size: u64, now: u32| MemModule { size_bytes: size << 30, configured_mts: now, speed_mts: 3200, type_name: "DDR4".into(), form_factor: "SODIMM".into(), ..MemModule::default() };
        let mut info = StaticInfo::default();
        info.smbios.mem_slots = 2;
        info.smbios.memory = vec![module(16, 3200), module(16, 3200)];
        assert!(of_parts(&info).is_empty());
        assert_eq!(memory_words(&info).unwrap(), "32 GB DDR4-3200, 2 modules");
        info.smbios.memory = vec![module(4, 2400)];
        assert_eq!(of_parts(&info).iter().map(|f| f.weight).collect::<Vec<_>>(), [Weight::Middle, Weight::Small, Weight::Small]);
        assert_eq!(memory_words(&info).unwrap(), "4 GB DDR4-2400, 1 module in 2 slots");
    }
}
