//! Vector icons drawn with the painter (the bundled font has no icon glyphs).
//! Every icon fits a square `rect`; `color` is the line colour.

use std::f32::consts::PI;

use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Pulse,
    Home,
    Grid,
    Search,
    /// A processor: a square with legs on all four sides.
    Chip,
    /// A graphics card: two fans on a board, with the metal that holds it. Never the sign of the processor.
    Card,
    Ram,
    Disk,
    Gauge,
    Gear,
    Doc,
    Sliders,
    Globe,
    Battery,
    List,
    Clock,
    Info,
    Play,
    Refresh,
    Check,
    Database,
    Chart,
    Bolt,
    User,
    Windows,
    Net,
    Thermo,
    Fps,
    Dot,
    Clean,
    Bell,
    Brain,
    Shield,
    Power,
    Moon,
    Close,
    Block,
    Trash,
    Folder,
    Phone,
    Warn,
    Pause,
    /// An arrow into a tray: hide next to the clock, save a file.
    Tray,
    Calendar,
    /// Two arrows pointing away from each other: show it large.
    Expand,
    Plus,
    Minus,
    /// A ring with a cross: a place on a map.
    Target,
    Back,
    Cube,
    /// The sign for a sum.
    Sum,
    Camera,
    Microphone,
    /// A place on a map: a drop with a hole.
    Pin,
    Eye,
    Tv,
    Speaker,
    Printer,
    Gamepad,
    Bulb,
    Key,
    Keyboard,
    Mouse,
    Finger,
    Plug,
    Wifi,
    Laptop,
    /// A list with a tick: a check of many things.
    Checklist,
    /// Only the tick, for a sign that has a ground of its own.
    Tick,
    /// An arrow down and one up: what is loaded and sent.
    Data,
}

/// The pages about where the data goes and which ways lead into the PC.
fn of_a_way(title: &str) -> Option<Icon> {
    Some(match title {
        "WHERE IT WENT" => Icon::Globe,
        "FILES IT HAS READ" | "SHARED FOLDERS" => Icon::Folder,
        "WHEN IT SENT" => Icon::Clock,
        "THIS PROGRAM" => Icon::Info,
        "REMOTE DESKTOP" => Icon::Tv,
        "REMOTE CONTROL" => Icon::Mouse,
        "SIGN-INS FROM OUTSIDE" => Icon::Key,
        "WHO MAY SIGN IN" => Icon::User,
        "REMOTE COMMANDS" => Icon::Keyboard,
        "FIREWALL" => Icon::Shield,
        "OPEN TO THE NETWORK" => Icon::Net,
        "PROXY AND DETOURS" => Icon::Globe,
        "WHO SEES YOUR WEBSITES" => Icon::Search,
        "ADDED CERTIFICATES" => Icon::Check,
        "WHAT PULSE CANNOT SEE" => Icon::Eye,
        "PULSE ITSELF" => Icon::Pulse,
        _ => return None,
    })
}

/// Icon that fits a card title (first matching keyword wins).
pub fn for_title(title: &str) -> Icon {
    let t = title.to_ascii_uppercase();
    let has = |k: &str| t.contains(k);
    if let Some(icon) = of_check(&t) {
        icon
    } else if has("SHUT DOWN") {
        Icon::Power
    } else if t == "COMPONENTS" {
        Icon::Grid
    } else if has("RAY TRACING") || has("RENDER") || has("3D GAME") {
        Icon::Cube
    } else if has("MATHEMATICS") {
        Icon::Sum
    } else if has("AI WORKLOAD") {
        Icon::Brain
    } else if has("COMPUTE WORKLOADS") {
        Icon::Chip
    } else if has("TCP ·") {
        Icon::Net
    } else if has("VIDEO") || has("AUDIO") {
        Icon::Play
    } else if t == "LAST 90 SECONDS" {
        Icon::Clock
    } else if t == "PLACES" || t == "WORLD MAP" {
        Icon::Globe
    } else if t == "SERVERS" {
        Icon::Database
    } else if t == "THIS LINE" {
        Icon::Target
    } else if t == "WHAT IS KEPT OPEN" || t.starts_with("HANDLES IN") {
        Icon::List
    } else if t == "HOW LONG IT TOOK" {
        Icon::Power
    } else if t == "ONE START" {
        Icon::Clock
    } else if t == "WHO IS HERE" {
        Icon::Net
    } else if t == "DEVICES" || t == "THIS DEVICE" {
        Icon::Phone
    } else if t == "WHO AND WHEN" {
        Icon::Clock
    } else if t == "LAST USES" {
        Icon::List
    } else if t == "WHAT WAS FOUND" || t == "AT WORK IN THE BACKGROUND" {
        Icon::List
    } else if t == "WHERE THE MEMORY IS" {
        Icon::Ram
    } else if t == "PROGRAMS AT REST" {
        Icon::Moon
    } else if t == "PACE OF THE PROCESSOR" {
        Icon::Gauge
    } else if t == "WHAT WAS DONE" {
        Icon::Clock
    } else if t == "WHAT IT MEANS AND WHAT HELPS" {
        Icon::Info
    } else if t == "REPAIR" {
        Icon::Gear
    } else if t == "THE LAST 30 DAYS" {
        Icon::Chart
    } else if t == "PROGRAMS WORTH A LOOK" {
        Icon::Shield
    } else if let Some(icon) = of_a_way(&t) {
        icon
    } else if t == "WATCHING" {
        Icon::Sliders
    } else if t == "GAMES" {
        Icon::Fps
    } else if t == "OVER TIME" {
        Icon::Chart
    } else if t == "SO FAR" {
        Icon::Sum
    } else if t == "BY HOUR OF THE DAY" {
        Icon::Clock
    } else if t == "AT A GLANCE" {
        Icon::Target
    } else if t == "BY PROGRAM" || t == "ONE BY ONE" {
        Icon::List
    } else if t == "NETWORKS" {
        Icon::Wifi
    } else if t == "DATA LIMIT" {
        Icon::Gauge
    } else if t == "DATA USED" {
        Icon::Data
    } else if t == "SESSIONS" || t == "WHAT IS MEASURED" {
        Icon::List
    } else if t == "SESSION" {
        Icon::Clock
    } else if t == "TWO SESSIONS" {
        Icon::Gauge
    } else if has("HEAVY") {
        Icon::Gauge
    } else if has("LIMITS") {
        Icon::Sliders
    } else if has("DOWNLOAD") || has("UPLOAD") {
        Icon::Net
    } else if t == "SPEED" {
        Icon::Gauge
    } else if t == "TCP" {
        Icon::Globe
    } else if has("ANSWER TIMES") {
        Icon::Clock
    } else if has("WITHOUT INTERNET") {
        Icon::Block
    } else if has("PROGRAMS") {
        Icon::List
    } else if has("OTHER ADAPTERS") {
        Icon::Net
    } else if has("INSTRUCTION") || has("FLOPS") {
        Icon::Bolt
    } else if has("CACHE") || has("DATA SOURCES") || has("DATA") {
        Icon::Database
    } else if has("DIGITS") || has("BANDWIDTH") || has("THROUGHPUT") || has("LATENCY") || has("SEQUENTIAL") || has("HISTORY") || has("TRAFFIC") {
        Icon::Chart
    } else if ["RYZEN", "THREADRIPPER", "EPYC", "ATHLON", "XEON", "CORE(TM)"].into_iter().any(has) {
        // before the cards: a "Ryzen 7 5800H with Radeon Graphics" is a processor
        Icon::Chip
    } else if ["GPU", "NVIDIA", "GRAPHICS", "RADEON", "GEFORCE", "RTX", "ADRENO"].into_iter().any(has) || has("ADAPTERS") && !has("NETWORK") {
        Icon::Card
    } else if has("MEMORY") || has("MODULES") {
        Icon::Ram
    } else if has("DISK") || has("STORAGE") || has("DRIVE") || has("VOLUME") || has("WHAT IS ON") {
        Icon::Disk
    } else if title == "WHEN" || title == "WHAT THE RULES WATCH" {
        Icon::Chart
    } else if title == "WHAT PULSE FOUND" {
        Icon::Search
    } else if title == "CHECKS BY AREA" {
        Icon::Check
    } else if title == "COUNTING" {
        Icon::Sliders
    } else if has("NETWORK") || has("WEBSITES") || has("INTERNET") || has("ETHERNET") || has("WI-FI") || has("WIRELESS") || has("GATEWAY") || has("LINK") || has("CONNECTIONS") || has("TALKING") || has("WHERE") {
        Icon::Globe
    } else if has("POWER") || has("BATTERY") || has("ENERGY") || has("CHARGE") {
        Icon::Battery
    } else if has("THERMAL") || has("TEMPERATURE") {
        Icon::Thermo
    } else if has("PROCESS") && !has("PROCESSOR") {
        Icon::List
    } else if has("FPS") || has("FRAME") {
        Icon::Fps
    } else if has("DIAGNOS") || has("FINDINGS") {
        Icon::Search
    } else if has("SETTINGS") || has("GENERAL") || has("LOOK") || has("OVERLAY") || has("CAPTURE") || has("THRESHOLD") || has("WIDGET") || has("BENCHMARKS") {
        Icon::Sliders
    } else if has("PROCESSOR") || has("CPU") || has("CORE") && !has("SCORE") || has("RYZEN") || has("INTEL") {
        Icon::Chip
    } else if has("SYSTEM") || has("HARDWARE") || has("OPERATING") || has("ABOUT") {
        Icon::Gear
    } else if has("CLOCK") || has("UPTIME") || has("TIME BREAKDOWN") {
        Icon::Clock
    } else if has("LOSS") || has("PROGRESS") {
        Icon::Chart
    } else if has("FINISHES") {
        Icon::Moon
    } else if has("RUN") || has("TRACKER") || has("MONITORING") || has("GPU JOB") {
        Icon::Brain
    } else if has("CLEAN") || has("OPTIMIZE") {
        Icon::Clean
    } else if has("NVML") || has("ENGINES") {
        Icon::Card
    } else if has("WHAT HAPPENED") || has("ALERT") {
        Icon::Bell
    } else if has("TELL ME") || has("PROFILE") {
        Icon::Sliders
    } else if has("THIS PC") {
        if cfg!(windows) { Icon::Windows } else { Icon::Tv }
    } else if has("ADD A PC") {
        Icon::Plus
    } else if has("PHONE") {
        Icon::Phone
    } else if has("STARTS WITH") || has("STARTUP") {
        Icon::Power
    } else if has("BLOCKED") || has("FIREWALL") {
        Icon::Block
    } else if has("EVENTS") || has("TROUBLE") || has("CRASH") {
        Icon::Shield
    } else if has("FOLDER") {
        Icon::Folder
    } else if has("GRAPHS") || has("BY KIND") {
        Icon::Chart
    } else if has("VALUES") {
        Icon::List
    } else if has("PATTERN") {
        Icon::Grid
    } else if has("FILES") || has("REPORT") {
        Icon::Doc
    } else if has("SCHEDULE") || has("FORECAST") || has("NEW IN") || has("IS IT FULL") || has("BY ITSELF") {
        Icon::Calendar
    } else if has("WHAT YOU") || has("HOW ") || has("DETAILS") {
        Icon::Info
    } else {
        crate::layoutlog::no_icon(title);
        Icon::Dot
    }
}

/// The pages of the check of a PC: every step has its own sign.
fn of_check(title: &str) -> Option<Icon> {
    let step = crate::check::Step::ALL.into_iter().find(|step| step.label().eq_ignore_ascii_case(title));
    step.map(crate::check_steps::icon_of).or(match title {
        "BEFORE YOU PAY" | "STEPS" | "STEP BY STEP" => Some(Icon::Checklist),
        "WHAT IS LOOKED AT" => Some(Icon::List),
        "CHECKED SO FAR" => Some(Icon::Clock),
        "WHAT TO LOOK FOR" => Some(Icon::Search),
        "WHAT SPEAKS AGAINST IT" => Some(Icon::Warn),
        "WHAT WAS MEASURED" => Some(Icon::Gauge),
        "ABOUT THIS DRIVE" => Some(Icon::Disk),
        _ => None,
    })
}

pub fn draw(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let w = (s * 0.09).clamp(1.2, 2.0);
    let st = Stroke::new(w, color);
    let thin = Stroke::new((w * 0.7).max(1.0), color.gamma_multiply(0.8));
    let p = |dx: f32, dy: f32| -> Pos2 { pos2(c.x + s * dx, c.y + s * dy) };
    let line = |a: Pos2, b: Pos2, stroke: Stroke| painter.line_segment([a, b], stroke);
    let poly = |pts: Vec<Pos2>, stroke: Stroke| painter.add(Shape::line(pts, stroke));
    let arc = |center: Pos2, radius: f32, from: f32, to: f32, steps: usize| -> Vec<Pos2> {
        (0..=steps)
            .map(|i| {
                let angle = from + (to - from) * i as f32 / steps as f32;
                center + radius * vec2(angle.cos(), angle.sin())
            })
            .collect()
    };
    match icon {
        Icon::Pulse => {
            poly(vec![p(-0.46, 0.0), p(-0.28, 0.0), p(-0.18, -0.3), p(-0.04, 0.34), p(0.08, -0.2), p(0.16, 0.0), p(0.46, 0.0)], Stroke::new(w * 1.1, color));
        }
        Icon::Home => {
            poly(vec![p(-0.42, 0.02), p(0.0, -0.38), p(0.42, 0.02)], st);
            poly(vec![p(-0.3, -0.08), p(-0.3, 0.38), p(0.3, 0.38), p(0.3, -0.08)], st);
            painter.rect_stroke(Rect::from_min_max(p(-0.09, 0.1), p(0.09, 0.38)), 1.0, thin, egui::StrokeKind::Inside);
        }
        Icon::Grid => {
            for (x, y) in [(-0.38, -0.38), (0.04, -0.38), (-0.38, 0.04), (0.04, 0.04)] {
                painter.rect_stroke(Rect::from_min_size(p(x, y), vec2(s * 0.34, s * 0.34)), 2.0, st, egui::StrokeKind::Inside);
            }
        }
        Icon::Search => {
            painter.circle_stroke(p(-0.08, -0.08), s * 0.26, st);
            line(p(0.12, 0.12), p(0.4, 0.4), Stroke::new(w * 1.3, color));
        }
        Icon::Chip => {
            let body = Rect::from_min_max(p(-0.28, -0.28), p(0.28, 0.28));
            painter.rect_stroke(body, 2.0, st, egui::StrokeKind::Inside);
            painter.rect_stroke(body.shrink(s * 0.12), 1.0, thin, egui::StrokeKind::Inside);
            for f in [-0.16f32, 0.0, 0.16] {
                line(p(f, -0.28), p(f, -0.44), thin);
                line(p(f, 0.28), p(f, 0.44), thin);
                line(p(-0.28, f), p(-0.44, f), thin);
                line(p(0.28, f), p(0.44, f), thin);
            }
        }
        Icon::Card => {
            line(p(-0.47, -0.36), p(-0.47, 0.4), st);
            painter.rect_stroke(Rect::from_min_max(p(-0.4, -0.28), p(0.5, 0.22)), 2.0, st, egui::StrokeKind::Inside);
            for x in [-0.16f32, 0.26] {
                painter.circle_filled(p(x, -0.03), s * 0.115, color.gamma_multiply(0.85));
            }
            line(p(-0.26, 0.34), p(0.1, 0.34), thin);
        }
        Icon::Ram => {
            painter.rect_stroke(Rect::from_min_max(p(-0.46, -0.22), p(0.46, 0.18)), 2.0, st, egui::StrokeKind::Inside);
            for i in 0..5 {
                let x = -0.36 + 0.17 * i as f32;
                painter.rect_filled(Rect::from_min_max(p(x, -0.12), p(x + 0.1, 0.06)), 1.0, color.gamma_multiply(0.8));
                line(p(x + 0.05, 0.18), p(x + 0.05, 0.3), thin);
            }
        }
        Icon::Disk => {
            painter.rect_stroke(Rect::from_min_max(p(-0.44, -0.3), p(0.44, 0.3)), 3.0, st, egui::StrokeKind::Inside);
            painter.circle_stroke(p(-0.12, 0.0), s * 0.17, st);
            painter.circle_filled(p(-0.12, 0.0), s * 0.04, color);
            painter.circle_filled(p(0.3, 0.16), s * 0.04, color);
        }
        Icon::Gauge => {
            let r = s * 0.38;
            let pts: Vec<Pos2> = (0..=20).map(|i| {
                let a = std::f32::consts::PI * (1.0 + i as f32 / 20.0);
                pos2(c.x + r * a.cos(), c.y + s * 0.12 + r * a.sin())
            }).collect();
            poly(pts, st);
            line(p(0.0, 0.12), p(0.22, -0.18), Stroke::new(w * 1.2, color));
            painter.circle_filled(p(0.0, 0.12), s * 0.05, color);
        }
        Icon::Gear => {
            painter.circle_stroke(c, s * 0.2, st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                line(pos2(c.x + s * 0.28 * a.cos(), c.y + s * 0.28 * a.sin()), pos2(c.x + s * 0.44 * a.cos(), c.y + s * 0.44 * a.sin()), Stroke::new(w * 1.3, color));
            }
        }
        Icon::Doc => {
            poly(vec![p(-0.3, -0.42), p(0.1, -0.42), p(0.3, -0.22), p(0.3, 0.42), p(-0.3, 0.42), p(-0.3, -0.42)], st);
            poly(vec![p(0.1, -0.42), p(0.1, -0.22), p(0.3, -0.22)], thin);
            for y in [-0.05f32, 0.1, 0.25] {
                line(p(-0.16, y), p(0.16, y), thin);
            }
        }
        Icon::Sliders => {
            for (i, k) in [0.3f32, -0.2, 0.1].iter().enumerate() {
                let y = -0.28 + 0.28 * i as f32;
                line(p(-0.42, y), p(0.42, y), thin);
                painter.circle_filled(p(*k, y), s * 0.08, color);
            }
        }
        Icon::Globe => {
            let r = s * 0.4;
            painter.circle_stroke(c, r, st);
            line(pos2(c.x - r, c.y), pos2(c.x + r, c.y), thin);
            line(pos2(c.x, c.y - r), pos2(c.x, c.y + r), thin);
            for k in [0.45f32, -0.45] {
                let pts: Vec<Pos2> = (0..=16).map(|i| {
                    let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 16.0;
                    pos2(c.x + r * k * a.cos(), c.y + r * a.sin())
                }).collect();
                poly(pts, thin);
            }
        }
        Icon::Battery => {
            painter.rect_stroke(Rect::from_min_max(p(-0.44, -0.22), p(0.34, 0.22)), 2.0, st, egui::StrokeKind::Inside);
            painter.rect_filled(Rect::from_min_max(p(0.36, -0.1), p(0.44, 0.1)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(p(-0.38, -0.15), p(0.1, 0.15)), 1.0, color.gamma_multiply(0.8));
        }
        Icon::List => {
            for y in [-0.26f32, 0.0, 0.26] {
                painter.circle_filled(p(-0.36, y), s * 0.05, color);
                line(p(-0.22, y), p(0.42, y), st);
            }
        }
        Icon::Clock => {
            painter.circle_stroke(c, s * 0.4, st);
            line(c, p(0.0, -0.24), st);
            line(c, p(0.18, 0.1), st);
        }
        Icon::Info => {
            painter.circle_stroke(c, s * 0.4, st);
            painter.circle_filled(p(0.0, -0.18), s * 0.05, color);
            line(p(0.0, -0.04), p(0.0, 0.22), Stroke::new(w * 1.2, color));
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(vec![p(-0.26, -0.38), p(0.38, 0.0), p(-0.26, 0.38)], color, Stroke::NONE));
        }
        Icon::Refresh => {
            let r = s * 0.36;
            let pts: Vec<Pos2> = (0..=18).map(|i| {
                let a = -2.2 + 4.6 * i as f32 / 18.0;
                pos2(c.x + r * a.cos(), c.y + r * a.sin())
            }).collect();
            poly(pts, st);
            let tip = pos2(c.x + r * (2.4f32).cos(), c.y + r * (2.4f32).sin());
            painter.add(Shape::convex_polygon(vec![tip + vec2(-s * 0.12, -s * 0.02), tip + vec2(s * 0.08, -s * 0.16), tip + vec2(0.06 * s, 0.1 * s)], color, Stroke::NONE));
        }
        Icon::Check => {
            painter.circle_filled(c, s * 0.42, color.gamma_multiply(0.25));
            painter.circle_stroke(c, s * 0.42, st);
            poly(vec![p(-0.2, 0.02), p(-0.05, 0.18), p(0.24, -0.16)], Stroke::new(w * 1.3, color));
        }
        Icon::Database => {
            for y in [-0.3f32, 0.0, 0.3] {
                let pts: Vec<Pos2> = (0..=16).map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 16.0;
                    pos2(c.x + s * 0.36 * a.cos(), c.y + s * y + s * 0.12 * a.sin())
                }).collect();
                poly(pts, if y < 0.0 { st } else { thin });
            }
            let top: Vec<Pos2> = (0..=16).map(|i| {
                let a = std::f32::consts::PI + std::f32::consts::PI * i as f32 / 16.0;
                pos2(c.x + s * 0.36 * a.cos(), c.y - s * 0.3 + s * 0.12 * a.sin())
            }).collect();
            poly(top, st);
            line(p(-0.36, -0.3), p(-0.36, 0.3), st);
            line(p(0.36, -0.3), p(0.36, 0.3), st);
        }
        Icon::Chart => {
            line(p(-0.42, 0.4), p(0.42, 0.4), thin);
            line(p(-0.42, -0.42), p(-0.42, 0.4), thin);
            poly(vec![p(-0.34, 0.2), p(-0.12, -0.08), p(0.08, 0.06), p(0.36, -0.3)], Stroke::new(w * 1.2, color));
        }
        Icon::Bolt => {
            painter.add(Shape::convex_polygon(vec![p(0.08, -0.44), p(-0.26, 0.06), p(-0.02, 0.06), p(-0.1, 0.44), p(0.26, -0.08), p(0.02, -0.08)], color, Stroke::NONE));
        }
        Icon::User => {
            painter.circle_stroke(p(0.0, -0.16), s * 0.18, st);
            let pts: Vec<Pos2> = (0..=12).map(|i| {
                let a = std::f32::consts::PI + std::f32::consts::PI * i as f32 / 12.0;
                pos2(c.x + s * 0.34 * a.cos(), c.y + s * 0.42 + s * 0.3 * a.sin())
            }).collect();
            poly(pts, st);
        }
        // a window with a prompt: Linux has no sign that everybody may use
        Icon::Windows if !cfg!(windows) => {
            painter.rect_stroke(Rect::from_min_max(p(-0.42, -0.36), p(0.42, 0.36)), 2.0, st, egui::StrokeKind::Inside);
            poly(vec![p(-0.24, -0.14), p(-0.06, 0.02), p(-0.24, 0.18)], st);
            line(p(0.04, 0.18), p(0.24, 0.18), st);
        }
        Icon::Windows => {
            for (x, y) in [(-0.4, -0.4), (0.04, -0.4), (-0.4, 0.04), (0.04, 0.04)] {
                painter.rect_filled(Rect::from_min_size(p(x, y), vec2(s * 0.36, s * 0.36)), 1.0, color);
            }
        }
        Icon::Data => {
            for (x, side) in [(-0.2f32, 1.0f32), (0.2, -1.0)] {
                line(p(x, -0.36 * side), p(x, 0.34 * side), Stroke::new(w * 1.2, color));
                poly(vec![p(x - 0.17, 0.16 * side), p(x, 0.36 * side), p(x + 0.17, 0.16 * side)], Stroke::new(w * 1.2, color));
            }
        }
        Icon::Net => {
            painter.rect_stroke(Rect::from_min_max(p(-0.44, 0.1), p(0.44, 0.38)), 2.0, st, egui::StrokeKind::Inside);
            line(p(0.0, 0.1), p(0.0, -0.2), st);
            for i in 1..=2 {
                let r = s * 0.16 * i as f32;
                let pts: Vec<Pos2> = (0..=10).map(|k| {
                    let a = -2.3 + 1.5 * k as f32 / 10.0;
                    pos2(c.x + r * a.cos(), c.y - s * 0.2 + r * a.sin())
                }).collect();
                poly(pts, thin);
            }
        }
        Icon::Thermo => {
            painter.rect_stroke(Rect::from_min_max(p(-0.1, -0.44), p(0.1, 0.1)), 4.0, st, egui::StrokeKind::Inside);
            painter.circle_stroke(p(0.0, 0.24), s * 0.18, st);
            painter.circle_filled(p(0.0, 0.24), s * 0.1, color);
            line(p(0.0, 0.1), p(0.0, -0.2), Stroke::new(w * 1.5, color));
        }
        Icon::Fps => {
            painter.rect_stroke(Rect::from_min_max(p(-0.44, -0.3), p(0.44, 0.22)), 2.0, st, egui::StrokeKind::Inside);
            line(p(-0.2, 0.4), p(0.2, 0.4), st);
            line(p(0.0, 0.22), p(0.0, 0.4), thin);
            poly(vec![p(-0.32, 0.06), p(-0.16, -0.12), p(0.0, 0.0), p(0.14, -0.18), p(0.3, -0.06)], thin);
        }
        Icon::Dot => {
            painter.circle_filled(c, s * 0.14, color);
        }
        Icon::Clean => {
            // a four-point sparkle with a small companion: "fresh"
            let star = |center: Pos2, r: f32, alpha: f32| {
                let pts: Vec<Pos2> = (0..8)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::FRAC_PI_4 - std::f32::consts::FRAC_PI_2;
                        let rr = if i % 2 == 0 { r } else { r * 0.38 };
                        pos2(center.x + rr * a.cos(), center.y + rr * a.sin())
                    })
                    .collect();
                painter.add(Shape::convex_polygon(pts, color.gamma_multiply(alpha), Stroke::NONE));
            };
            star(pos2(c.x - s * 0.08, c.y + s * 0.05), s * 0.38, 1.0);
            star(pos2(c.x + s * 0.28, c.y - s * 0.26), s * 0.16, 0.8);
        }
        Icon::Bell => {
            let mut rim = vec![p(-0.36, 0.22), p(-0.27, 0.1)];
            rim.extend(arc(p(0.0, -0.1), s * 0.27, PI, 2.0 * PI, 12));
            rim.extend([p(0.27, 0.1), p(0.36, 0.22)]);
            painter.add(Shape::closed_line(rim, st));
            line(p(0.0, -0.37), p(0.0, -0.44), st);
            painter.circle_filled(p(0.0, 0.34), s * 0.07, color);
        }
        Icon::Brain => {
            // a small network: three inputs, two in the middle, one answer
            for from in [-0.28f32, 0.0, 0.28] {
                for to in [-0.16f32, 0.16] {
                    line(p(-0.36, from), p(0.0, to), thin);
                }
            }
            for from in [-0.16f32, 0.16] {
                line(p(0.0, from), p(0.36, 0.0), thin);
            }
            for (x, y) in [(-0.36, -0.28), (-0.36, 0.0), (-0.36, 0.28), (0.0, -0.16), (0.0, 0.16), (0.36, 0.0)] {
                painter.circle_filled(p(x, y), s * 0.08, color);
            }
        }
        Icon::Shield => {
            let edge = [(0.0f32, -0.44f32), (0.34, -0.3), (0.34, 0.02), (0.3, 0.18), (0.18, 0.32), (0.0, 0.44)];
            let mut outline: Vec<Pos2> = edge.iter().map(|&(x, y)| p(x, y)).collect();
            outline.extend(edge[1..5].iter().rev().map(|&(x, y)| p(-x, y)));
            painter.add(Shape::closed_line(outline, st));
            poly(vec![p(-0.15, 0.0), p(-0.03, 0.13), p(0.17, -0.12)], st);
        }
        Icon::Key => {
            painter.circle_stroke(p(-0.22, 0.0), s * 0.2, st);
            line(p(-0.02, 0.0), p(0.44, 0.0), st);
            line(p(0.24, 0.0), p(0.24, 0.17), st);
            line(p(0.42, 0.0), p(0.42, 0.21), st);
        }
        Icon::Power => {
            poly(arc(p(0.0, 0.04), s * 0.34, -PI / 2.0 + 0.65, 1.5 * PI - 0.65, 20), st);
            line(p(0.0, -0.42), p(0.0, -0.02), st);
        }
        Icon::Moon => {
            let mut outline = arc(c, s * 0.38, 0.301, 4.6765, 20);
            // without the two ends: a point that comes twice makes the line shoot out of the sign
            let inside = arc(p(0.17, -0.13), s * 0.31, 4.0784, 0.8991, 14);
            outline.extend_from_slice(&inside[1..inside.len() - 1]);
            painter.add(Shape::closed_line(outline, st));
        }
        Icon::Close => {
            line(p(-0.28, -0.28), p(0.28, 0.28), st);
            line(p(0.28, -0.28), p(-0.28, 0.28), st);
        }
        Icon::Block => {
            painter.circle_stroke(c, s * 0.38, st);
            line(p(-0.27, -0.27), p(0.27, 0.27), st);
        }
        Icon::Trash => {
            line(p(-0.36, -0.26), p(0.36, -0.26), st);
            poly(vec![p(-0.12, -0.26), p(-0.12, -0.4), p(0.12, -0.4), p(0.12, -0.26)], thin);
            poly(vec![p(-0.26, -0.26), p(-0.2, 0.42), p(0.2, 0.42), p(0.26, -0.26)], st);
            for x in [-0.08f32, 0.08] {
                line(p(x, -0.1), p(x, 0.27), thin);
            }
        }
        Icon::Folder => {
            let outline = [(-0.42f32, 0.32f32), (-0.42, -0.3), (-0.12, -0.3), (-0.02, -0.18), (0.42, -0.18), (0.42, 0.32)];
            painter.add(Shape::closed_line(outline.iter().map(|&(x, y)| p(x, y)).collect(), st));
        }
        Icon::Phone => {
            painter.rect_stroke(Rect::from_min_max(p(-0.24, -0.44), p(0.24, 0.44)), 3.0, st, egui::StrokeKind::Inside);
            line(p(-0.07, 0.31), p(0.07, 0.31), st);
        }
        Icon::Warn => {
            painter.add(Shape::closed_line(vec![p(0.0, -0.4), p(0.44, 0.36), p(-0.44, 0.36)], st));
            line(p(0.0, -0.14), p(0.0, 0.1), st);
            painter.circle_filled(p(0.0, 0.23), s * 0.045, color);
        }
        Icon::Pause => {
            for x in [-0.24f32, 0.08] {
                painter.rect_filled(Rect::from_min_max(p(x, -0.32), p(x + 0.16, 0.32)), 1.0, color);
            }
        }
        Icon::Tray => {
            line(p(0.0, -0.42), p(0.0, 0.14), st);
            poly(vec![p(-0.2, -0.06), p(0.0, 0.14), p(0.2, -0.06)], st);
            poly(vec![p(-0.42, 0.08), p(-0.42, 0.38), p(0.42, 0.38), p(0.42, 0.08)], st);
        }
        Icon::Expand => {
            line(p(-0.38, 0.38), p(-0.07, 0.07), st);
            line(p(0.07, -0.07), p(0.38, -0.38), st);
            poly(vec![p(-0.38, 0.06), p(-0.38, 0.38), p(-0.06, 0.38)], st);
            poly(vec![p(0.06, -0.38), p(0.38, -0.38), p(0.38, -0.06)], st);
        }
        Icon::Plus => {
            line(p(-0.36, 0.0), p(0.36, 0.0), Stroke::new(w * 1.2, color));
            line(p(0.0, -0.36), p(0.0, 0.36), Stroke::new(w * 1.2, color));
        }
        Icon::Minus => {
            line(p(-0.36, 0.0), p(0.36, 0.0), Stroke::new(w * 1.2, color));
        }
        Icon::Target => {
            painter.circle_stroke(c, s * 0.28, st);
            painter.circle_filled(c, s * 0.08, color);
            for (x, y) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                line(p(x * 0.28, y * 0.28), p(x * 0.46, y * 0.46), st);
            }
        }
        Icon::Cube => {
            let corner = |i: usize| c + s * 0.42 * egui::Vec2::angled(i as f32 * PI / 3.0 - PI / 2.0);
            painter.add(Shape::closed_line((0..6).map(corner).collect(), st));
            for i in [1, 3, 5] {
                line(c, corner(i), st);
            }
        }
        Icon::Sum => {
            poly(vec![p(0.3, -0.22), p(0.3, -0.38), p(-0.3, -0.38), p(0.06, 0.0), p(-0.3, 0.38), p(0.3, 0.38), p(0.3, 0.22)], st);
        }
        Icon::Camera => {
            painter.rect_stroke(Rect::from_min_max(p(-0.44, -0.24), p(0.18, 0.28)), 2.5, st, egui::StrokeKind::Inside);
            painter.add(Shape::closed_line(vec![p(0.22, -0.04), p(0.44, -0.2), p(0.44, 0.24), p(0.22, 0.08)], st));
        }
        Icon::Microphone => {
            painter.rect_stroke(Rect::from_min_max(p(-0.13, -0.44), p(0.13, 0.1)), s * 0.13, st, egui::StrokeKind::Inside);
            poly(arc(p(0.0, -0.04), s * 0.28, 0.0, PI, 14), st);
            line(p(0.0, 0.24), p(0.0, 0.42), st);
            line(p(-0.16, 0.42), p(0.16, 0.42), st);
        }
        Icon::Tv => {
            painter.rect_stroke(Rect::from_min_max(p(-0.44, -0.2), p(0.44, 0.34)), 3.0, st, egui::StrokeKind::Inside);
            poly(vec![p(-0.18, -0.44), p(0.0, -0.22), p(0.18, -0.44)], st);
            line(p(-0.2, 0.44), p(0.2, 0.44), st);
        }
        Icon::Speaker => {
            painter.rect_stroke(Rect::from_min_max(p(-0.27, -0.44), p(0.27, 0.44)), 3.0, st, egui::StrokeKind::Inside);
            painter.circle_stroke(p(0.0, 0.14), s * 0.15, st);
            painter.circle_filled(p(0.0, 0.14), s * 0.05, color);
            painter.circle_filled(p(0.0, -0.24), s * 0.06, color);
        }
        Icon::Printer => {
            poly(vec![p(-0.24, -0.12), p(-0.24, -0.42), p(0.24, -0.42), p(0.24, -0.12)], st);
            painter.rect_stroke(Rect::from_min_max(p(-0.42, -0.12), p(0.42, 0.24)), 2.0, st, egui::StrokeKind::Inside);
            painter.rect_filled(Rect::from_min_max(p(-0.24, 0.1), p(0.24, 0.42)), 1.0, color.gamma_multiply(0.8));
            painter.circle_filled(p(0.28, -0.02), s * 0.04, color);
        }
        Icon::Gamepad => {
            let edge = [(-0.24f32, -0.22f32), (0.24, -0.22), (0.38, -0.06), (0.46, 0.24), (0.34, 0.3), (0.18, 0.12), (-0.18, 0.12), (-0.34, 0.3), (-0.46, 0.24), (-0.38, -0.06)];
            painter.add(Shape::closed_line(edge.iter().map(|&(x, y)| p(x, y)).collect(), st));
            line(p(-0.28, -0.04), p(-0.12, -0.04), thin);
            line(p(-0.2, -0.12), p(-0.2, 0.04), thin);
            painter.circle_filled(p(0.16, -0.08), s * 0.04, color);
            painter.circle_filled(p(0.26, -0.01), s * 0.04, color);
        }
        Icon::Bulb => {
            let mut outline = arc(p(0.0, -0.12), s * 0.28, 0.75 * PI, 2.25 * PI, 16);
            outline.extend([p(0.12, 0.22), p(-0.12, 0.22)]);
            painter.add(Shape::closed_line(outline, st));
            line(p(-0.1, 0.32), p(0.1, 0.32), st);
            line(p(-0.05, 0.42), p(0.05, 0.42), st);
        }
        Icon::Eye => {
            // two flat curves that meet at the corners
            let lid = |up: f32| -> Vec<Pos2> { (0..=16).map(|i| i as f32 / 16.0).map(|t| p(0.46 * (2.0 * t - 1.0), up * 0.3 * (PI * t).sin())).collect() };
            let mut outline = lid(-1.0);
            outline.extend(lid(1.0).into_iter().rev().skip(1));
            outline.pop();
            painter.add(Shape::closed_line(outline, st));
            painter.circle_filled(c, s * 0.12, color);
        }
        Icon::Pin => {
            let mut outline = arc(p(0.0, -0.12), s * 0.3, PI - 0.35, 2.0 * PI + 0.35, 18);
            outline.push(p(0.0, 0.44));
            painter.add(Shape::closed_line(outline, st));
            painter.circle_stroke(p(0.0, -0.12), s * 0.1, st);
        }
        Icon::Keyboard => {
            painter.rect_stroke(Rect::from_min_max(p(-0.46, -0.28), p(0.46, 0.28)), 3.0, st, egui::StrokeKind::Inside);
            for row in 0..2 {
                for column in 0..4 {
                    painter.circle_filled(p(-0.28 + 0.187 * column as f32, -0.11 + 0.13 * row as f32), s * 0.045, color);
                }
            }
            line(p(-0.17, 0.15), p(0.17, 0.15), st);
        }
        Icon::Mouse => {
            painter.rect_stroke(Rect::from_min_max(p(-0.26, -0.44), p(0.26, 0.44)), s * 0.26, st, egui::StrokeKind::Inside);
            line(p(0.0, -0.44), p(0.0, -0.08), thin);
            line(p(-0.26, -0.08), p(0.26, -0.08), thin);
        }
        Icon::Finger => {
            for (radius, from, to) in [(0.42f32, 0.92f32, 2.02f32), (0.29, 0.88, 2.12), (0.16, 0.9, 2.1)] {
                let mut lines = arc(p(0.0, 0.02), s * radius, from * PI, to * PI, 16);
                let last = lines[lines.len() - 1];
                lines.push(last + vec2(0.0, s * 0.18));
                poly(lines, st);
            }
            line(p(0.0, 0.0), p(0.0, 0.34), st);
        }
        Icon::Plug => {
            painter.rect_stroke(Rect::from_min_max(p(-0.26, -0.18), p(0.26, 0.2)), 3.0, st, egui::StrokeKind::Inside);
            line(p(-0.13, -0.18), p(-0.13, -0.42), Stroke::new(w * 1.2, color));
            line(p(0.13, -0.18), p(0.13, -0.42), Stroke::new(w * 1.2, color));
            line(p(0.0, 0.2), p(0.0, 0.46), st);
        }
        Icon::Wifi => {
            for radius in [0.22f32, 0.42, 0.62] {
                poly(arc(p(0.0, 0.32), s * radius, 1.27 * PI, 1.73 * PI, 12), st);
            }
            painter.circle_filled(p(0.0, 0.3), s * 0.06, color);
        }
        Icon::Laptop => {
            painter.rect_stroke(Rect::from_min_max(p(-0.34, -0.34), p(0.34, 0.16)), 2.5, st, egui::StrokeKind::Inside);
            poly(vec![p(-0.34, 0.16), p(-0.48, 0.32), p(0.48, 0.32), p(0.34, 0.16)], st);
        }
        Icon::Checklist => {
            painter.rect_stroke(Rect::from_min_max(p(-0.34, -0.34), p(0.34, 0.44)), 3.0, st, egui::StrokeKind::Inside);
            painter.rect_filled(Rect::from_min_max(p(-0.14, -0.44), p(0.14, -0.24)), 1.5, color);
            poly(vec![p(-0.17, 0.08), p(-0.04, 0.21), p(0.19, -0.08)], Stroke::new(w * 1.15, color));
        }
        Icon::Tick => {
            poly(vec![p(-0.3, 0.02), p(-0.08, 0.26), p(0.32, -0.24)], Stroke::new((s * 0.17).max(1.4), color));
        }
        Icon::Back => {
            line(p(-0.36, 0.0), p(0.38, 0.0), st);
            poly(vec![p(-0.08, -0.28), p(-0.36, 0.0), p(-0.08, 0.28)], st);
        }
        Icon::Calendar => {
            painter.rect_stroke(Rect::from_min_max(p(-0.4, -0.32), p(0.4, 0.4)), 2.0, st, egui::StrokeKind::Inside);
            line(p(-0.4, -0.12), p(0.4, -0.12), thin);
            for x in [-0.2f32, 0.2] {
                line(p(x, -0.44), p(x, -0.24), st);
            }
            for (x, y) in [(-0.2, 0.05), (0.0, 0.05), (0.2, 0.05), (-0.2, 0.22), (0.0, 0.22)] {
                painter.circle_filled(p(x, y), s * 0.04, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_and_graphics_card_have_signs_of_their_own() {
        let cards = ["GPU LOAD", "NVIDIA T1200 LAPTOP GPU", "INTEL(R) UHD GRAPHICS", "AMD RADEON RX 7800 XT", "GRAPHICS CARDS", "ENGINES"];
        assert_eq!(cards.map(for_title), [Icon::Card; 6]);
        let processors = ["CPU LOAD", "11TH GEN INTEL(R) CORE(TM) I7-11850H @ 2.50GHZ", "PROCESSOR", "AMD RYZEN 7 7800X3D", "AMD RYZEN 7 5800H WITH RADEON GRAPHICS"];
        assert_eq!(processors.map(for_title), [Icon::Chip; 5]);
    }
}
