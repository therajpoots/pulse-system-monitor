//! A pretend mouse and keyboard for pictures and films of the program: only with `--screenshot` or while
//! it is filmed, from
//! `PULSE_TEST_INPUT="2 move 400,200; 2.5 click 500,300; 4 key Escape; 5 wheel 0,-90; 6 key Ctrl+F; 7 type cpu"`
//! (seconds after the start, positions in points). For the widget when its picture is taken
//! (`PULSE_WIDGET_PICTURE`), else for the main window.

use eframe::egui::{pos2, vec2, Context, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, ViewportId};
use std::collections::VecDeque;
use std::time::Duration;

/// Between two steps of one action, so that each gets a frame of its own.
const APART: f64 = 0.06;
/// Steps of a drag and the seconds from one to the next.
const QUICK_DRAG: (u32, f64) = (8, APART);
/// For a film, as slow as a hand.
const SLOW_DRAG: (u32, f64) = (30, 0.045);

pub struct Script {
    steps: VecDeque<(f64, Event)>,
    window: ViewportId,
}

impl Script {
    /// None without a script.
    pub fn from_env() -> Option<Script> {
        let film = cfg!(feature = "samples") && std::env::var_os("PULSE_RECORD").is_some();
        let mut script = Script::parse(&std::env::var("PULSE_TEST_INPUT").ok()?, if film { SLOW_DRAG } else { QUICK_DRAG });
        if film {
            script.glide();
        }
        if std::env::var_os("PULSE_WIDGET_PICTURE").is_some() {
            script.window = crate::widget_window::viewport_id();
        }
        (!script.steps.is_empty()).then_some(script)
    }

    /// For a film: the pointer travels to where it is needed next, as a hand would move it.
    fn glide(&mut self) {
        const TRAVEL: f64 = 0.6;
        const PIECES: i32 = 18;
        let mut more = Vec::new();
        let mut from: Option<(f64, Pos2)> = None;
        for (t, event) in &self.steps {
            if let Event::PointerMoved(at) = event {
                if let Some((since, start)) = from.filter(|(_, start)| start.distance(*at) > 12.0) {
                    let travel = TRAVEL.min(t - since - 0.02).max(0.0);
                    for i in 1..PIECES {
                        let part = i as f32 / PIECES as f32;
                        let eased = part * part * (3.0 - 2.0 * part);
                        more.push((t - travel * (1.0 - part as f64), Event::PointerMoved(start + (*at - start) * eased)));
                    }
                }
                from = Some((*t, *at));
            } else if let Some((since, _)) = &mut from {
                *since = *t;
            }
        }
        self.steps.extend(more);
        self.steps.make_contiguous().sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    fn parse(text: &str, (pieces, apart): (u32, f64)) -> Script {
        let mut steps = Vec::new();
        for action in text.split(';') {
            let mut words = action.split_whitespace();
            let (Some(t), Some(what)) = (words.next().and_then(|t| t.parse::<f64>().ok()), words.next()) else {
                continue;
            };
            let rest: Vec<&str> = words.collect();
            let place = |i: usize| rest.get(i).and_then(|p| position(p));
            match what {
                "move" => steps.extend(place(0).map(|at| (t, Event::PointerMoved(at)))),
                "click" | "double" | "right" => {
                    let Some(at) = place(0) else { continue };
                    let button = if what == "right" { PointerButton::Secondary } else { PointerButton::Primary };
                    steps.push((t, Event::PointerMoved(at)));
                    for i in 0..if what == "double" { 2 } else { 1 } {
                        let t = t + APART * (1 + 2 * i) as f64;
                        steps.push((t, press(at, button, true)));
                        steps.push((t + APART, press(at, button, false)));
                    }
                }
                "drag" => {
                    let (Some(from), Some(to)) = (place(0), place(1)) else { continue };
                    steps.push((t, Event::PointerMoved(from)));
                    steps.push((t + APART, press(from, PointerButton::Primary, true)));
                    for i in 1..=pieces {
                        let part = i as f32 / pieces as f32;
                        let at = from + (to - from) * (part * part * (3.0 - 2.0 * part));
                        steps.push((t + APART + apart * i as f64, Event::PointerMoved(at)));
                    }
                    steps.push((t + 2.0 * APART + apart * pieces as f64, press(to, PointerButton::Primary, false)));
                }
                "wheel" => steps.extend(place(0).map(|by| {
                    let delta = vec2(by.x, by.y);
                    (t, Event::MouseWheel { unit: MouseWheelUnit::Point, delta, modifiers: Modifiers::NONE })
                })),
                "key" => {
                    let name = rest.first().copied().unwrap_or_default();
                    let (modifiers, name) = match name.strip_prefix("Ctrl+") {
                        Some(name) => (Modifiers { ctrl: true, command: true, ..Modifiers::NONE }, name),
                        None => (Modifiers::NONE, name),
                    };
                    if let Some(key) = Key::from_name(name) {
                        for (pressed, t) in [(true, t), (false, t + APART)] {
                            steps.push((t, Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }));
                        }
                    }
                }
                "type" => steps.push((t, Event::Text(rest.join(" ")))),
                _ => {}
            }
        }
        steps.sort_by(|a, b| a.0.total_cmp(&b.0));
        Script { steps: steps.into(), window: ViewportId::ROOT }
    }

    /// Hands the steps that are due to egui, one button movement per frame.
    pub fn play(&mut self, ctx: &Context, raw: &mut RawInput) {
        if raw.viewport_id != self.window {
            return;
        }
        raw.focused = true;
        let now = raw.time.unwrap_or(0.0);
        while self.steps.front().is_some_and(|(t, _)| *t <= now) {
            let (_, event) = self.steps.pop_front().expect("checked just above");
            let last = matches!(event, Event::PointerButton { .. } | Event::Key { .. });
            raw.events.push(event);
            if last {
                break;
            }
        }
        if let Some((t, _)) = self.steps.front() {
            ctx.request_repaint_after_for(Duration::from_secs_f64((t - now).clamp(0.01, 1.0)), self.window);
        }
    }
}

fn position(text: &str) -> Option<Pos2> {
    let (x, y) = text.split_once(',')?;
    Some(pos2(x.parse().ok()?, y.parse().ok()?))
}

fn press(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_script() {
        let script = Script::parse("3 click 10,20; 1 move 5,6 ; nonsense; 2 key Escape; 4 type two words; 5 key Ctrl+F", QUICK_DRAG);
        let times: Vec<i32> = script.steps.iter().map(|(t, _)| (t * 100.0).round() as i32).collect();
        assert_eq!(times, [100, 200, 206, 300, 306, 312, 400, 500, 506]);
        assert!(matches!(&script.steps[0].1, Event::PointerMoved(at) if *at == pos2(5.0, 6.0)));
        assert!(matches!(&script.steps[6].1, Event::Text(t) if t == "two words"));
        assert!(matches!(&script.steps[7].1, Event::Key { key: Key::F, pressed: true, modifiers, .. } if modifiers.command));
    }
}
