//! The card of the charge limit on the Power tab: charge up to a level, then run from the charger.
//! It is only there on laptops whose firmware lets programs stop the charging.

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Shape, Ui};

use crate::hold;
use crate::icons::Icon;
use crate::shell::notice;
#[cfg(windows)]
use crate::sources::charge::Maker;
use crate::sources::charge::{self, Doing, Offer, Plan, Reach, State};
use crate::sources::keeper::{self, Order};
use crate::tabs::{TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;

#[derive(Default)]
pub struct View {
    /// The levels while they are being dragged; they count when the button is let go.
    draft: Option<Plan>,
}

/// Whether there is anything to show.
pub fn offered(cx: &TabCtx, state: &TabState) -> bool {
    hold::charge_offer(&state.settings, cx.info).is_some()
}

pub fn card(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let Some(offer) = hold::charge_offer(&state.settings, cx.info) else { return };
    let set = &mut state.settings;
    let held = cx.snap.keeper.as_ref().and_then(|keeper| keeper.charge);
    let note = if set.charge_on { format!("stops at {} %", offer.reach.fit(chosen(set)).limit) } else { "off".to_owned() };
    section(ui, "CHARGE LIMIT", Some(&note));

    let mut on = set.charge_on;
    if switch_row(ui, &mut on, "Stop charging at the limit", "Then the laptop runs from the charger and the battery rests, which makes it last longer.") {
        set.charge_on = on;
        state.actions.settings_changed = true;
        hold::job().forget();
        if on || !hold::KEEPER {
            hold::ask(ui.ctx(), set, cx.info);
        }
    }

    let saved = offer.reach.fit(chosen(set));
    let mut plan = state.charge.draft.unwrap_or(saved);
    ui.add_space(3.0);
    picture(ui, cx, &offer.reach, held.as_ref().filter(|_| set.charge_on), &mut plan, set.charge_on);
    levels(ui, &offer.reach, &mut plan);
    let plan = offer.reach.fit(plan);
    let dragging = ui.input(|i| i.pointer.any_down());
    if plan == saved {
        state.charge.draft = None;
    } else if dragging {
        state.charge.draft = Some(plan);
    } else {
        state.charge.draft = None;
        (set.charge_limit, set.charge_resume) = (plan.limit, plan.resume);
        state.actions.settings_changed = true;
        if set.charge_on && hold::KEEPER {
            // right away, so that the card tells at the next reading how it stands
            keeper::send(Order::Limit(plan));
        } else if set.charge_on {
            hold::ask(ui.ctx(), set, cx.info);
        }
    }

    ui.add_space(2.0);
    standing(ui, cx, offer, held.as_ref(), set);
    small(ui, &about(offer));
}

fn chosen(set: &crate::settings::UserSettings) -> Plan {
    Plan { limit: set.charge_limit, resume: set.charge_resume }
}

/// The sliders, or a choice where the laptop knows only some levels.
fn levels(ui: &mut Ui, reach: &Reach, plan: &mut Plan) {
    if reach.only.len() > 1 {
        let items: Vec<(String, String)> = reach.only.iter().map(|level| (level.to_string(), format!("{level} %"))).collect();
        let items: Vec<(&str, &str, &str)> = items.iter().map(|(key, words)| (key.as_str(), words.as_str(), "")).collect();
        if let Some(key) = choice_field(ui, "Stop charging at", "", &plan.limit.to_string(), &items) {
            plan.limit = key.parse().unwrap_or(plan.limit);
        }
        return;
    }
    if reach.only.is_empty() {
        let mut limit = plan.limit as f32;
        let hint = "From here on the laptop runs from the charger. 50 to 60 % is kind to a laptop that is always plugged in, 80 % leaves more for the road.";
        if slider_row(ui, "Stop charging at", hint, &mut limit, reach.lowest as f32..=reach.highest as f32, 1.0, " %") {
            // the lower level moves along
            let gap = plan.limit - plan.resume;
            plan.limit = limit as u8;
            plan.resume = plan.limit.saturating_sub(gap);
        }
    }
    if reach.start {
        let mut resume = plan.resume as f32;
        let most = (plan.limit - Reach::GAP) as f32;
        let hint = "A battery loses a little even while it rests. Below this level it is filled up again.";
        if slider_row(ui, "Charge again below", hint, &mut resume, (reach.first_start() as f32).min(most)..=most, 1.0, " %") {
            plan.resume = resume as u8;
        }
    }
}

/// The battery with its limit, which can be pulled along, and the way the power takes.
fn picture(ui: &mut Ui, cx: &TabCtx, reach: &Reach, held: Option<&State>, plan: &mut Plan, on: bool) {
    let power = &cx.snap.power;
    let percent = power.battery_pct.unwrap_or(0) as f32;
    let charging = power.battery.as_ref().is_some_and(|b| b.charging);
    let mains = power.ac_online == Some(true);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
    let body = Rect::from_min_max(pos2(rect.left() + 1.0, rect.top() + 18.0), pos2(rect.right() - 12.0, rect.bottom() - 2.0));
    let inner = body.shrink(4.0);
    let x_of = |level: f32| inner.left() + inner.width() * level.clamp(0.0, 100.0) / 100.0;

    // pulled before it is painted, so that the line stays under the pointer
    if reach.only.is_empty() {
        let grip = Rect::from_center_size(pos2(x_of(plan.limit as f32), rect.center().y), vec2(22.0, rect.height()));
        let response = ui.interact(grip, ui.id().with("charge limit"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if let (true, Some(at)) = (response.dragged(), crate::zoom::pointer(ui)) {
            let gap = plan.limit - plan.resume;
            plan.limit = ((at.x - inner.left()) / inner.width() * 100.0).round().clamp(reach.lowest as f32, reach.highest as f32) as u8;
            plan.resume = plan.limit.saturating_sub(gap);
        }
        named(response, "Charge limit").on_hover_text("Pull to change the limit");
    }

    let painter = ui.painter();
    painter.rect_filled(body, 8.0, TRACK());
    painter.rect_stroke(body, 8.0, stroke(1.5, BORDER()), egui::StrokeKind::Inside);
    painter.rect_filled(Rect::from_center_size(pos2(body.right() + 4.5, body.center().y), vec2(5.0, body.height() * 0.42)), 2.0, BORDER());

    let limit_x = x_of(plan.limit as f32);
    if on {
        // what stays empty
        let empty = Rect::from_min_max(pos2(limit_x, inner.top()), inner.max);
        let clipped = painter.with_clip_rect(empty);
        let lines = (empty.width() + empty.height()) / 9.0;
        for i in 0..lines.ceil() as usize {
            let x = empty.left() - empty.height() + i as f32 * 9.0;
            clipped.line_segment([pos2(x, empty.bottom()), pos2(x + empty.height(), empty.top())], stroke(1.0, BORDER()));
        }
    }
    let full = held.is_some_and(|held| held.doing == Doing::Full);
    let color = match () {
        _ if charging => GREEN,
        _ if percent < 20.0 => RED,
        _ if mains => TEAL,
        _ => accent(),
    };
    let filled = Rect::from_min_max(inner.min, pos2(x_of(percent), inner.bottom()));
    painter.rect_filled(filled, 5.0, color.gamma_multiply(0.85));
    if charging && animations() && filled.width() > 4.0 {
        // light runs to the end of the fill and into what is still to come
        let clipped = painter.with_clip_rect(inner);
        let goal = if on && !full { limit_x } else { inner.right() };
        let t = ui.input(|i| i.time);
        let run = (goal - inner.left()).max(1.0);
        for i in 0..3 {
            let along = (t * 0.45 + i as f64 / 3.0).fract() as f32;
            let x = inner.left() + run * along;
            let strength = (along * std::f32::consts::PI).sin();
            let ink = if x <= filled.right() { Color32::WHITE.gamma_multiply(0.30 * strength) } else { color.gamma_multiply(0.45 * strength) };
            let (top, bottom, middle) = (inner.top() + 5.0, inner.bottom() - 5.0, inner.center().y);
            clipped.add(Shape::line(vec![pos2(x - 6.0, top), pos2(x + 3.0, middle), pos2(x - 6.0, bottom)], stroke(4.0, ink)));
        }
        anim_tick(ui.ctx());
    }
    let words = format!("{percent:.0} %");
    let (words, font) = fit_text(painter, &words, 19.0, 12.0, inner.width() * 0.5, TEXT());
    painter.text(pos2(inner.left() + 12.0, inner.center().y), Align2::LEFT_CENTER, words, font, TEXT());

    // the flag of the limit
    let ink = if on { accent() } else { DIM() };
    painter.vline(limit_x, rect.top() + 13.0..=body.bottom(), stroke(2.0, ink));
    let flag = painter.layout_no_wrap(format!("{} %", plan.limit), FontId::proportional(10.5), if on { Color32::WHITE } else { MUTED() });
    let width = flag.size().x + 12.0;
    let left = (limit_x - width / 2.0).clamp(rect.left(), rect.right() - width);
    let at = Rect::from_min_size(pos2(left, rect.top()), vec2(width, 15.0));
    painter.rect_filled(at, 5.0, if on { ink } else { TRACK() });
    painter.galley(at.center() - flag.size() / 2.0, flag, TEXT());
    if on && reach.start {
        let x = x_of(plan.resume as f32);
        painter.add(Shape::dashed_line(&[pos2(x, inner.top()), pos2(x, inner.bottom())], stroke(1.0, ink.gamma_multiply(0.7)), 3.0, 3.0));
    }
}

/// How it stands, and what can be done about it.
fn standing(ui: &mut Ui, cx: &TabCtx, offer: &Offer, held: Option<&State>, set: &crate::settings::UserSettings) {
    let job = hold::job();
    let info = cx.info;
    if let Some((false, why)) = job.said() {
        notice(ui, Icon::Warn, AMBER, &why);
    }
    ui.horizontal_wrapped(|ui| {
        // as tall as a button, so that the words stand level with it
        ui.set_row_height(26.0);
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        if let Some(what) = job.running() {
            status_pill(ui, concat!(system!(), " asks you"), AMBER, true).on_hover_text(format!("Say yes to let Pulse {what}."));
            return;
        }
        if !set.charge_on {
            let power = &cx.snap.power;
            let stuck = power.ac_online == Some(true) && power.battery_pct.is_some_and(|p| p < 95) && power.battery.as_ref().is_some_and(|b| !b.charging);
            status_pill(ui, "Charges to 100 % as usual", MUTED(), false);
            // a pause that was left behind, after a forced end for example
            if stuck && offer.reach.watched && held.is_none() && set.charge_known == offer.model {
                let tip = "The battery is not charging although the limit is off. This tells the firmware to charge as usual.";
                if ghost_button(ui, Some(Icon::Bolt), "Charge normally", accent()).on_hover_text(tip).clicked() {
                    job.start(ui.ctx(), &["charge", "release"], "charge the battery normally again", "The battery charges as usual again.", |_| {});
                }
            }
            return;
        }
        let Some(held) = held else {
            let alone = !offer.reach.watched;
            let words = if alone { "The laptop holds the level by itself" } else { "Waits for your yes" };
            let tip = if hold::KEEPER {
                "The firmware listens only to a program with administrator rights, so Windows asks you once after each start of the PC."
            } else {
                "Only root may change the level, so Linux asks you for the password once for each change."
            };
            status_pill(ui, words, if alone { TEAL } else { AMBER }, false).on_hover_text(tip);
            if hold::missing(set, info, cx.snap.keeper.as_ref()) {
                let words = if alone { "Set it again" } else { "Switch it on" };
                if action_button(ui, Some(Icon::Shield), words, accent(), true).on_hover_text(tip).clicked() {
                    job.forget();
                    hold::ask(ui.ctx(), set, info);
                }
            }
            return;
        };
        let (color, alive) = match held.doing {
            Doing::Charging | Doing::Full => (GREEN, true),
            Doing::Resting => (TEAL, false),
            Doing::OnBattery => (MUTED(), false),
            Doing::Trouble => (AMBER, false),
        };
        let words = charge::sentence(held);
        let mut letters = words.chars();
        let words: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        let pill = status_pill(ui, &words, color, alive);
        if held.error == charge::HOLDS_HIGHER {
            pill.on_hover_text("This laptop may hold a level of its own, often 60 or 80 %, or another program of the maker decides about charging.");
        }
        if !hold::KEEPER {
            return;
        }
        let (words, tip) = if held.full {
            ("Back to the limit", "Holds the battery at the limit again.")
        } else {
            ("Charge to 100 % once", "Before a trip: fills the battery up this one time. When the charger is unplugged, the limit counts again.")
        };
        if ghost_button(ui, Some(if held.full { Icon::Refresh } else { Icon::Bolt }), words, accent()).on_hover_text(tip).clicked() {
            keeper::send(Order::Full(!held.full));
        }
    });
}

/// What to know about this laptop.
#[cfg(not(windows))]
fn about(_offer: &Offer) -> String {
    "The laptop keeps the level itself, also while Pulse is closed. Some forget it when they are switched off; Pulse then offers to set it again.".to_owned()
}

#[cfg(windows)]
fn about(offer: &Offer) -> String {
    let maker = match offer.maker {
        Maker::Hp => return "Goes on while Pulse is closed; then a small battery icon shows it. While the laptop is switched off or asleep it charges as usual.".to_owned(),
        Maker::ThinkPad | Maker::IdeaPad => "Lenovo",
        Maker::Asus => "ASUS",
        Maker::Acer => "Acer",
        Maker::Msi => "MSI",
        Maker::Huawei => "Huawei",
        Maker::Lg => "LG",
        Maker::Gigabyte => "Gigabyte",
        Maker::Framework => "Framework",
        Maker::Dell => "Dell",
    };
    format!("Uses the {maker} way that open-source drivers use. It has not been tried on every model: watch it once until the battery stops at the limit.")
}
