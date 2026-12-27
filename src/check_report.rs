//! The fitness report at the end of the check of a PC: on the page, as a picture to send to somebody, as a page
//! for the browser and the printer, and as text. The name of the user and the serial number stay out of it.

use std::path::PathBuf;
use std::sync::mpsc;

use egui::{pos2, vec2, Align2, Color32, ColorImage, FontId, Id, LayerId, Order, Painter, Rect, RichText, Sense, TextureHandle, Ui, Vec2};

use crate::bench_card::ADDRESS;
use crate::check::{Bad, Check, Outcome, Sold, Step, Verdict, Weight};
use crate::check_steps::{color_of, icon_of};
use crate::dashboard::panel;
use crate::icons::{self, Icon};
use crate::sources::win;
use crate::tabs::TabCtx;
use crate::tabs_alerts::level_color;
use crate::tabs_check::{color_of_verdict, finding, score_share, score_words};
use crate::theme::*;
use crate::widgets::*;
use crate::{offscreen, when, zoom};

const BETWEEN: f32 = 10.0;

pub enum Wish {
    /// Look at this step again.
    Step(Step),
    Back,
    Again,
    Delete,
}

// ---- the page ---------------------------------------------------------------------------------------------

pub fn page(ui: &mut Ui, cx: &TabCtx, check: &Check, own: bool, picture: &mut Picture) -> Option<Wish> {
    let mut wish = None;
    card(ui, |ui| hero(ui, cx, check, own, picture, &mut wish));
    ui.add_space(BETWEEN);
    let bad = check.bad();
    if cx.fit {
        let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
        let column = |from: f32, to: f32| {
            let half = BETWEEN / 2.0;
            let left = area.left() + (area.width() * from).floor() + if from > 0.0 { half } else { 0.0 };
            let right = area.left() + (area.width() * to).floor() - if to < 1.0 { half } else { 0.0 };
            Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()))
        };
        // the flaws get what they need, at most most of the column; what was measured fills the rest
        let left = column(0.0, 0.38);
        let needed = Id::new(("report flaws", left.width() as i32, bad.len()));
        let high = ui.data(|d| d.get_temp::<f32>(needed)).unwrap_or(left.height() * 0.5) + 50.0;
        let measured = facts_of(check);
        let share = if measured.is_empty() { left.height() } else { high.clamp(90.0, left.height() * 0.68) };
        let (above, below) = left.split_top_bottom_at_y(left.top() + share);
        panel(ui, above, AGAINST, None, |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "report flaws", height, |ui| {
                let from = ui.min_rect().height();
                flaws(ui, check, &bad);
                let now = ui.min_rect().height() - from;
                if ui.data(|d| d.get_temp::<f32>(needed)).is_none_or(|old| (old - now).abs() > 0.5) {
                    ui.data_mut(|d| d.insert_temp(needed, now));
                    ui.ctx().request_repaint();
                }
            });
        });
        if !measured.is_empty() {
            panel(ui, below.with_min_y(below.min.y + BETWEEN), MEASURED, None, |ui| {
                let height = ui.available_height();
                zoom::scroll(ui, "report measured", height, |ui| rows(ui, &measured, 0.0));
            });
        }
        panel(ui, column(0.38, 0.70), INSIDE, None, |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "report parts", height, |ui| rows(ui, &check.parts, height));
        });
        panel(ui, column(0.70, 1.0), STEP_BY_STEP, None, |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "report steps", height, |ui| steps(ui, check, own, height, &mut wish));
        });
        return wish;
    }
    let columns = crate::tabs::columns(cx, ui.available_width()).min(2);
    let mut flow = Flow::with_fit(ui, columns, None, 62);
    flow.card_pinned(false, |ui| {
        section_icon(ui, Icon::Warn, AGAINST, None);
        flaws(ui, check, &bad);
    });
    flow.card_pinned(true, |ui| {
        section_icon(ui, Icon::Chip, INSIDE, None);
        rows(ui, &check.parts, 0.0);
    });
    flow.card_pinned(true, |ui| {
        section_icon(ui, Icon::Checklist, STEP_BY_STEP, None);
        steps(ui, check, own, 0.0, &mut wish);
    });
    let measured = facts_of(check);
    if !measured.is_empty() {
        flow.card_pinned(false, |ui| {
            section_icon(ui, Icon::Gauge, MEASURED, None);
            rows(ui, &measured, 0.0);
        });
    }
    drop(flow);
    wish
}

const AGAINST: &str = "WHAT SPEAKS AGAINST IT";
const INSIDE: &str = "WHAT IS IN IT";
const STEP_BY_STEP: &str = "STEP BY STEP";
const MEASURED: &str = "WHAT WAS MEASURED";

/// The measured values of all steps; what is in the PC has a card of its own.
fn facts_of(check: &Check) -> Vec<(String, String)> {
    let of = |(step, done): &(Step, crate::check::Done)| -> Vec<(String, String)> {
        if *step == Step::Parts || done.facts.is_empty() {
            return Vec::new();
        }
        let words = done.facts.iter().filter(|(name, _)| name != "Installed").map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("\n");
        vec![(step.label().to_owned(), words)]
    };
    check.steps.iter().flat_map(of).filter(|(_, words)| !words.is_empty()).collect()
}

fn hero(ui: &mut Ui, cx: &TabCtx, check: &Check, own: bool, picture: &mut Picture, wish: &mut Option<Wish>) {
    let color = color_of_verdict(check.verdict());
    ui.horizontal(|ui| {
        let share = score_share(ui, check);
        progress_ring(ui, 104.0, share, color, &score_words(check), if check.verdict() == Verdict::Open { "steps done" } else { "of 100 points" });
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(check.headline()).size(22.0).strong().color(TEXT()));
                status_pill(ui, check.sold.label(), color, false);
            });
            ui.add(egui::Label::new(RichText::new(check.advice()).size(12.5).color(TEXT())).wrap());
            one_line(ui, &together([check.machine.clone(), when::friendly(check.changed, when::now(), cx.utc_offset)]), 11.0, MUTED());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                if own && check.open() > 0 && action_button(ui, Some(Icon::Play), "Go on with the check", GREEN, true).clicked() {
                    *wish = Some(Wish::Back);
                }
                if action_button(ui, Some(Icon::Expand), "Report as a picture", accent(), true).on_hover_text("To keep it, or to send it to somebody").clicked() {
                    picture.open(ui, check.clone(), cx.utc_offset);
                }
                if ghost_button(ui, Some(Icon::Printer), "Open to print", accent()).on_hover_text("As a page in the browser, with every measured value. Saved in your folder for pictures.").clicked() {
                    match save_page(check, cx.utc_offset) {
                        Ok(path) => win::shell_open(&path.display().to_string()),
                        Err(why) => picture.said = Some(Err(why)),
                    }
                }
                if ghost_button(ui, Some(Icon::Doc), "Copy as text", accent()).clicked() {
                    ui.ctx().copy_text(text(check, cx.utc_offset));
                    picture.said = Some(Ok("Copied. Paste it into a message.".to_owned()));
                }
                if own {
                    if ghost_button(ui, Some(Icon::Refresh), "New check", MUTED()).on_hover_text("This report stays in the list").clicked() {
                        *wish = Some(Wish::Again);
                    }
                } else {
                    if ghost_button(ui, Some(Icon::Back), "Back", MUTED()).clicked() {
                        *wish = Some(Wish::Back);
                    }
                    if sure_button(ui, Icon::Trash, "Delete", "Delete this report?") {
                        *wish = Some(Wish::Delete);
                    }
                }
                match &picture.said {
                    Some(Ok(words)) => ui.label(RichText::new(words).size(11.0).color(GREEN)),
                    Some(Err(words)) => ui.label(RichText::new(words).size(11.0).color(RED)),
                    None => ui.label(""),
                };
            });
        });
    });
}

fn flaws(ui: &mut Ui, check: &Check, bad: &[Bad]) {
    ui.spacing_mut().item_spacing.y = 6.0;
    if bad.is_empty() {
        let words = if check.looked_at() == 0 { "Nothing was looked at yet." } else { "Nothing. Every step that was looked at was fine." };
        ui.horizontal(|ui| {
            let (sign, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            ui.painter().circle_filled(sign.center(), 12.0, GREEN.gamma_multiply(0.22));
            icons::draw(ui.painter(), sign.shrink(6.0), Icon::Tick, GREEN);
            ui.label(RichText::new(words).size(12.5).color(TEXT()));
        });
        return;
    }
    let off: u32 = bad.iter().map(|bad| bad.weight.points()).sum();
    small(ui, &format!("Every flaw takes points off, {off} together. {} small, {} worth a discount, {} serious, {} for \u{201c}do not buy\u{201d}.", Weight::Small.points(), Weight::Middle.points(), Weight::Big.points(), Weight::Stop.points()));
    for bad in bad {
        finding(ui, &format!("{}: {}", bad.step.label(), bad.words), &bad.means, bad.weight, None, true);
    }
}

/// A name on the left and its value beside it. With a `height` the rows are spread over it.
fn rows(ui: &mut Ui, list: &[(String, String)], height: f32) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let width = ui.available_width();
    let widest = list.iter().map(|(name, _)| ui.painter().layout_no_wrap(name.clone(), FontId::proportional(11.0), MUTED()).size().x).fold(0.0, f32::max);
    let left = (widest + 16.0).clamp(60.0, width * 0.42);
    let texts: Vec<_> = list.iter().map(|(_, value)| ui.painter().layout(value.clone(), FontId::proportional(12.0), TEXT(), width - left - 4.0)).collect();
    let natural: f32 = texts.iter().map(|text| text.size().y + 10.0).sum();
    let more = ((height - 2.0 - natural) / list.len().max(1) as f32).clamp(0.0, 16.0);
    for ((name, _), text) in list.iter().zip(texts) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, text.size().y + 10.0 + more), Sense::hover());
        let top = rect.top() + 5.0 + more / 2.0;
        ui.painter().text(pos2(rect.left() + 2.0, top + 1.0), Align2::LEFT_TOP, name, FontId::proportional(11.0), MUTED());
        ui.painter().galley(pos2(rect.left() + left, top), text, TEXT());
        ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], stroke(0.7, CARD_BORDER()));
    }
}

/// With a `height` all of them find room in it where that is possible.
fn steps(ui: &mut Ui, check: &Check, own: bool, height: f32, wish: &mut Option<Wish>) {
    ui.spacing_mut().item_spacing.y = 2.0;
    let count = check.steps.len().max(1) as f32;
    let tall = if height > 0.0 { ((height - 2.0) / count - 2.0).clamp(21.0, 34.0) } else { 27.0 };
    for (step, done) in &check.steps {
        let bad = check.bad_in(*step);
        let (words, color) = state_words(done.outcome, &bad);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), tall), if own { Sense::click() } else { Sense::hover() });
        let hot = own && response.hovered();
        ui.painter().rect_filled(rect, 7.0, if hot { faint(16) } else { faint(5) });
        icons::draw(ui.painter(), Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), vec2(14.0, 14.0)), icon_of(*step), color_of(*step));
        ui.painter().text(pos2(rect.left() + 30.0, rect.center().y), Align2::LEFT_CENTER, step.label(), FontId::proportional(12.0), TEXT());
        ui.painter().text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, &words, FontId::proportional(11.0), color);
        let tip = done.facts.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("\n");
        let response = if own { named(response, step.label()).on_hover_cursor(egui::CursorIcon::PointingHand) } else { response };
        let response = if tip.is_empty() { response } else { response.on_hover_text(tip) };
        if own && response.clicked() {
            *wish = Some(Wish::Step(*step));
        }
    }
}

fn state_words(outcome: Outcome, bad: &[Bad]) -> (String, Color32) {
    match outcome {
        Outcome::Skipped => ("skipped".to_owned(), MUTED()),
        _ if !bad.is_empty() => (if bad.len() == 1 { "1 flaw".to_owned() } else { format!("{} flaws", bad.len()) }, level_color(bad[0].weight.level())),
        Outcome::Looked => ("fine".to_owned(), GREEN),
        Outcome::Open => ("not looked at".to_owned(), DIM()),
    }
}

// ---- as text and as a page for the browser ----------------------------------------------------------------

fn date(check: &Check, utc_offset: i64) -> String {
    when::date(check.changed, utc_offset)
}

pub fn text(check: &Check, utc_offset: i64) -> String {
    let mut out = format!("FITNESS REPORT\n{}\n{}, {}\n\n", check.machine, check.sold.label(), date(check, utc_offset));
    let score = if check.verdict() == Verdict::Open { format!("{} steps done", score_words(check)) } else { format!("{} of 100 points", check.score()) };
    out += &format!("{}: {score}\n{}\n", check.headline(), check.advice());
    let bad = check.bad();
    if !bad.is_empty() {
        out += "\nWhat speaks against it\n";
        for bad in &bad {
            out += &format!("- {}: {} ({}, {} points). {}\n", bad.step.label(), bad.words, bad.weight.label(), bad.weight.points(), bad.means);
        }
    }
    out += "\nWhat is in it\n";
    for (name, value) in &check.parts {
        out += &format!("- {name}: {value}\n");
    }
    out += "\nStep by step\n";
    for (step, done) in &check.steps {
        out += &format!("- {}: {}\n", step.label(), state_words(done.outcome, &check.bad_in(*step)).0);
    }
    out + &format!("\nMade with Pulse {}, {ADDRESS}\n", env!("CARGO_PKG_VERSION"))
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn css(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

pub fn html(check: &Check, utc_offset: i64) -> String {
    let color = match check.verdict() {
        Verdict::Open => "#7a8396".to_owned(),
        verdict => css(color_of_verdict(verdict)),
    };
    let share = if check.verdict() == Verdict::Open { 100 * (check.steps.len() - check.open()) / check.steps.len().max(1) } else { check.score() as usize };
    let mut out = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Fitness report: {machine}</title>\n<style>\n\
        body{{font:15px/1.5 'Segoe UI',system-ui,sans-serif;color:#1c2230;background:#f3f4f8;margin:0}}\n\
        main{{max-width:860px;margin:24px auto;background:#fff;border-radius:14px;padding:34px 40px;box-shadow:0 2px 16px #0001}}\n\
        h1{{font-size:27px;margin:0}} h2{{font-size:13px;letter-spacing:.08em;text-transform:uppercase;color:#6a7385;margin:30px 0 10px}}\n\
        .top{{display:flex;gap:26px;align-items:center}} .ring{{width:118px;height:118px;border-radius:50%;flex:none;display:grid;place-items:center;background:radial-gradient(#fff 62%,transparent 63%),conic-gradient({color} {share}%,#e4e7ee 0)}}\n\
        .ring b{{font-size:33px;font-weight:600}} .soft{{color:#6a7385}}\n\
        .flaw{{border-left:4px solid;padding:7px 14px;margin:8px 0;background:#f8f9fb;border-radius:0 8px 8px 0}} .flaw small{{float:right;color:#6a7385}}\n\
        table{{border-collapse:collapse;width:100%}} td{{padding:6px 8px;border-bottom:1px solid #e9ebf1;vertical-align:top}} td:first-child{{color:#6a7385;width:31%}}\n\
        @media print{{body{{background:#fff}} main{{box-shadow:none;margin:0;max-width:none;padding:0}}}}\n</style></head><body><main>\n",
        machine = escaped(&check.machine),
    );
    out += &format!(
        "<div class=\"top\"><div class=\"ring\"><b>{}</b></div><div><h1>{}</h1><p style=\"margin:6px 0\">{}</p><div class=\"soft\">{} &middot; {} &middot; {}</div></div></div>\n",
        score_words(check),
        escaped(check.headline()),
        escaped(&check.advice()),
        escaped(&check.machine),
        check.sold.label(),
        date(check, utc_offset)
    );
    let bad = check.bad();
    out += "<h2>What speaks against it</h2>\n";
    if bad.is_empty() {
        out += "<p>Nothing that was looked at.</p>\n";
    }
    for bad in &bad {
        out += &format!(
            "<div class=\"flaw\" style=\"border-color:{}\"><small>{}, {} points</small><b>{}: {}</b><br>{}</div>\n",
            css(level_color(bad.weight.level())),
            bad.weight.label(),
            bad.weight.points(),
            bad.step.label(),
            escaped(&bad.words),
            escaped(&bad.means)
        );
    }
    let table = |rows: &[(String, String)]| -> String { rows.iter().map(|(name, value)| format!("<tr><td>{}</td><td>{}</td></tr>\n", escaped(name), escaped(value))).collect() };
    out += &format!("<h2>What is in it</h2>\n<table>{}</table>\n<h2>Step by step</h2>\n<table>", table(&check.parts));
    for (step, done) in &check.steps {
        let bad = check.bad_in(*step);
        let facts: Vec<String> = if *step == Step::Parts { Vec::new() } else { done.facts.iter().filter(|(name, _)| name != "Serial number").map(|(name, value)| format!("{}: {}", escaped(name), escaped(value))).collect() };
        let facts = if facts.is_empty() { String::new() } else { format!("<br><span class=\"soft\">{}</span>", facts.join("<br>")) };
        out += &format!("<tr><td>{}</td><td>{}{facts}</td></tr>\n", step.label(), state_words(done.outcome, &bad).0);
    }
    out + &format!("</table>\n<p class=\"soft\" style=\"margin-top:26px\">Made with Pulse {} &middot; <a href=\"https://{ADDRESS}\">{ADDRESS}</a></p></main></body></html>\n", env!("CARGO_PKG_VERSION"))
}

fn file_name(check: &Check, utc_offset: i64, end: &str) -> PathBuf {
    let name: String = check.machine.chars().map(|c| if c.is_alphanumeric() || " .-_()".contains(c) { c } else { ' ' }).collect();
    win::pictures_folder().join(format!("Fitness report {} {}.{end}", name.split_whitespace().collect::<Vec<_>>().join(" "), when::stamp(check.changed, utc_offset)))
}

fn save_page(check: &Check, utc_offset: i64) -> Result<PathBuf, String> {
    let path = file_name(check, utc_offset, "html");
    std::fs::write(&path, html(check, utc_offset)).map(|()| path).map_err(|why| format!("The report could not be saved: {why}"))
}

// ---- as a picture -----------------------------------------------------------------------------------------

// it looks the same in both themes
const BACK: Color32 = Color32::from_rgb(10, 12, 18);
const SHEET: Color32 = Color32::from_rgb(19, 23, 32);
const LINE: Color32 = Color32::from_rgb(38, 45, 60);
const BRIGHT: Color32 = Color32::from_rgb(234, 238, 246);
const SOFT: Color32 = Color32::from_rgb(154, 164, 184);
const FAINT: Color32 = Color32::from_rgb(104, 114, 134);

const WIDTH: f32 = 1080.0;
const EDGE: f32 = 32.0;
const GAP: f32 = 16.0;
/// So many flaws have a place on the picture.
const MOST: usize = 9;

/// `scale` dots for each point.
pub fn draw(check: &Check, utc_offset: i64, scale: f32) -> ColorImage {
    let half = (WIDTH - 2.0 * EDGE - GAP) / 2.0;
    let bad = check.bad();
    // the height comes from the texts, and those are only known when the letters are there
    let size = std::cell::Cell::new(vec2(WIDTH, 900.0));
    let measure = |painter: &Painter| -> [f32; 3] {
        let text = |words: &str, size: f32, room: f32| painter.layout(words.to_owned(), FontId::proportional(size), BRIGHT, room).size().y;
        let left: f32 = bad.iter().take(MOST).map(|bad| flaw_height(&text, bad, half)).sum::<f32>() + 52.0 + if bad.len() > MOST { 22.0 } else { 0.0 } + if bad.is_empty() { 34.0 } else { 0.0 };
        let right: f32 = check.parts.iter().map(|(_, value)| text(value, 12.0, half - 126.0) + 11.0).sum::<f32>() + 52.0;
        let rows = check.steps.len().div_ceil(4) as f32;
        [left.max(right), 52.0 + rows * 27.0, 0.0]
    };
    offscreen::draw(vec2(WIDTH, 20.0), 1.0, BACK, |ctx| {
        let [table, steps, _] = measure(&ctx.layer_painter(LayerId::background()));
        size.set(vec2(WIDTH, (252.0 + table + GAP + steps + 44.0).ceil()));
    });
    let size = size.get();
    offscreen::draw(size, scale, BACK, |ctx| {
        let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::new("report")));
        let [table, steps, _] = measure(&painter);
        top(&painter, check, utc_offset);
        let left = Rect::from_min_size(pos2(EDGE, 252.0), vec2(half, table));
        sheet(&painter, left, AGAINST);
        let mut y = left.top() + 44.0;
        if bad.is_empty() {
            painter.text(pos2(left.left() + 18.0, y + 8.0), Align2::LEFT_CENTER, "Nothing that was looked at.", FontId::proportional(13.0), BRIGHT);
        }
        for bad in bad.iter().take(MOST) {
            y += flaw(&painter, pos2(left.left(), y), half, bad);
        }
        if bad.len() > MOST {
            painter.text(pos2(left.left() + 18.0, y + 8.0), Align2::LEFT_CENTER, format!("and {} more", bad.len() - MOST), FontId::proportional(11.5), SOFT);
        }
        let right = Rect::from_min_size(pos2(EDGE + half + GAP, 252.0), vec2(half, table));
        sheet(&painter, right, INSIDE);
        let mut y = right.top() + 44.0;
        for (name, value) in &check.parts {
            painter.text(pos2(right.left() + 18.0, y + 1.0), Align2::LEFT_TOP, name, FontId::proportional(11.0), FAINT);
            let words = painter.layout(value.clone(), FontId::proportional(12.0), BRIGHT, half - 126.0);
            let high = words.size().y + 11.0;
            painter.galley(pos2(right.left() + 108.0, y), words, BRIGHT);
            y += high;
        }
        let below = Rect::from_min_size(pos2(EDGE, 252.0 + table + GAP), vec2(WIDTH - 2.0 * EDGE, steps));
        sheet(&painter, below, STEP_BY_STEP);
        let each = (below.width() - 36.0) / 4.0;
        for (n, (step, done)) in check.steps.iter().enumerate() {
            let at = pos2(below.left() + 18.0 + (n % 4) as f32 * each, below.top() + 54.0 + (n / 4) as f32 * 27.0);
            let bad = check.bad_in(*step);
            let color = state_words(done.outcome, &bad).1;
            let color = if done.outcome == Outcome::Open || done.outcome == Outcome::Skipped { FAINT } else { color };
            painter.circle_filled(at + vec2(7.0, 0.0), 7.5, color);
            match (done.outcome, bad.len()) {
                (Outcome::Skipped | Outcome::Open, _) => {
                    painter.line_segment([at + vec2(4.0, 0.0), at + vec2(10.0, 0.0)], stroke(1.6, BACK));
                }
                (_, 0) => icons::draw(&painter, Rect::from_center_size(at + vec2(7.0, 0.0), vec2(11.0, 11.0)), Icon::Tick, BACK),
                (_, count) => {
                    painter.text(at + vec2(7.0, 0.0), Align2::CENTER_CENTER, count.to_string(), FontId::proportional(10.0), BACK);
                }
            }
            painter.text(at + vec2(22.0, 0.0), Align2::LEFT_CENTER, step.label(), FontId::proportional(12.5), BRIGHT);
        }
        painter.text(pos2(EDGE, size.y - 22.0), Align2::LEFT_CENTER, format!("Made with Pulse {}", env!("CARGO_PKG_VERSION")), FontId::proportional(11.5), FAINT);
        painter.text(pos2(size.x - EDGE, size.y - 22.0), Align2::RIGHT_CENTER, ADDRESS, FontId::proportional(11.5), FAINT);
    })
}

fn sheet(painter: &Painter, rect: Rect, title: &str) {
    painter.rect_filled(rect, 11.0, SHEET);
    painter.rect_stroke(rect, 11.0, stroke(1.0, LINE), egui::StrokeKind::Inside);
    painter.text(rect.min + vec2(18.0, 22.0), Align2::LEFT_CENTER, title, FontId::proportional(11.0), SOFT);
}

fn top(painter: &Painter, check: &Check, utc_offset: i64) {
    let color = if check.verdict() == Verdict::Open { SOFT } else { color_of_verdict(check.verdict()) };
    let mark = Rect::from_min_size(pos2(EDGE, 24.0), vec2(34.0, 34.0));
    painter.rect_filled(mark, 9.0, accent().gamma_multiply(0.18));
    icons::draw(painter, mark.shrink(8.0), Icon::Pulse, accent());
    painter.text(pos2(mark.right() + 12.0, mark.center().y), Align2::LEFT_CENTER, "Fitness report", FontId::proportional(17.0), BRIGHT);
    painter.text(pos2(WIDTH - EDGE, mark.center().y - 8.0), Align2::RIGHT_CENTER, "PULSE", FontId::proportional(14.0), accent());
    painter.text(pos2(WIDTH - EDGE, mark.center().y + 9.0), Align2::RIGHT_CENTER, date(check, utc_offset), FontId::proportional(11.5), FAINT);
    let middle = pos2(EDGE + 72.0, 156.0);
    let share = if check.verdict() == Verdict::Open { (check.steps.len() - check.open()) as f32 / check.steps.len().max(1) as f32 } else { check.score() as f32 / 100.0 };
    painter.circle_stroke(middle, 62.0, stroke(11.0, LINE));
    let points: Vec<egui::Pos2> = (0..=90).map(|n| middle + 62.0 * Vec2::angled(-std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * share * n as f32 / 90.0)).collect();
    painter.add(egui::Shape::line(points, stroke(11.0, color)));
    painter.text(middle - vec2(0.0, 5.0), Align2::CENTER_CENTER, score_words(check), FontId::proportional(38.0), BRIGHT);
    painter.text(middle + vec2(0.0, 22.0), Align2::CENTER_CENTER, if check.verdict() == Verdict::Open { "steps done" } else { "of 100" }, FontId::proportional(11.5), SOFT);
    let left = EDGE + 164.0;
    painter.text(pos2(left, 116.0), Align2::LEFT_CENTER, check.headline(), FontId::proportional(30.0), color);
    let (machine, font) = fit_text(painter, &together([check.machine.clone(), if check.sold == Sold::Mine { String::new() } else { check.sold.label().to_owned() }]), 14.0, 10.0, WIDTH - EDGE - left, SOFT);
    painter.text(pos2(left, 145.0), Align2::LEFT_CENTER, machine, font, SOFT);
    let words = painter.layout(check.advice(), FontId::proportional(14.0), BRIGHT, WIDTH - EDGE - left);
    painter.galley(pos2(left, 164.0), words, BRIGHT);
}

fn flaw_height(text: &dyn Fn(&str, f32, f32) -> f32, bad: &Bad, width: f32) -> f32 {
    text(&format!("{}: {}", bad.step.label(), bad.words), 12.5, width - 80.0) + text(&bad.means, 11.0, width - 52.0) + 19.0
}

fn flaw(painter: &Painter, at: egui::Pos2, width: f32, bad: &Bad) -> f32 {
    let color = level_color(bad.weight.level());
    let head = painter.layout(format!("{}: {}", bad.step.label(), bad.words), FontId::proportional(12.5), BRIGHT, width - 80.0);
    let text = painter.layout(bad.means.clone(), FontId::proportional(11.0), SOFT, width - 52.0);
    let high = head.size().y + text.size().y + 5.0;
    painter.rect_filled(Rect::from_min_size(at + vec2(18.0, 1.0), vec2(3.5, high)), 2.0, color);
    painter.text(at + vec2(width - 16.0, 8.0), Align2::RIGHT_CENTER, format!("-{}", bad.weight.points()), FontId::monospace(12.0), color);
    let below = head.size().y + 3.0;
    painter.galley(at + vec2(32.0, 0.0), head, BRIGHT);
    painter.galley(at + vec2(32.0, below), text, SOFT);
    high + 14.0
}

/// The picture above the page, to save or to copy.
#[derive(Default)]
pub struct Picture {
    open_since: Option<f64>,
    coming: Option<mpsc::Receiver<ColorImage>>,
    ready: Option<(ColorImage, TextureHandle)>,
    file: PathBuf,
    /// What came of the last click.
    pub said: Option<Result<String, String>>,
}

impl Picture {
    fn open(&mut self, ui: &Ui, check: Check, utc_offset: i64) {
        let (send, receive) = mpsc::channel();
        let ctx = ui.ctx().clone();
        let file = file_name(&check, utc_offset, "png");
        let work = move || {
            let _ = send.send(draw(&check, utc_offset, 2.0));
            ctx.request_repaint();
        };
        let _ = std::thread::Builder::new().name("draw the report".to_owned()).spawn(work);
        *self = Picture { open_since: Some(ui.input(|i| i.time)), coming: Some(receive), file, ..Picture::default() };
    }

    pub fn show(&mut self, ctx: &egui::Context, _cx: &TabCtx) {
        let Some(since) = self.open_since else { return };
        if let Some(picture) = self.coming.as_ref().and_then(|coming| coming.try_recv().ok()) {
            let texture = ctx.load_texture("fitness report", picture.clone(), egui::TextureOptions::LINEAR);
            self.ready = Some((picture, texture));
            self.coming = None;
        }
        let now = ctx.input(|i| i.time);
        let screen = ctx.screen_rect();
        let mut close = false;
        let modal = egui::Modal::new(Id::new("fitness report")).backdrop_color(Color32::from_black_alpha(if dark() { 170 } else { 110 })).frame(crate::shell::popup_frame()).show(ctx, |ui| {
            close = self.content(ui, (screen.size() - vec2(76.0, 72.0)).max(vec2(260.0, 220.0)));
        });
        if close || (now - since > 0.4 && modal.should_close()) {
            // the picture takes some megabytes
            *self = Picture::default();
        }
    }

    fn content(&mut self, ui: &mut Ui, room: Vec2) -> bool {
        let shape = self.ready.as_ref().map_or(vec2(WIDTH, 760.0), |(picture, _)| vec2(picture.size[0] as f32, picture.size[1] as f32));
        let factor = (room.x / shape.x).min((room.y - 78.0) / shape.y).min(WIDTH / shape.x);
        let size = shape * factor;
        let (bar, _) = ui.allocate_exact_size(vec2(size.x.max(260.0), 24.0), Sense::hover());
        let close = zoom::close_dot(ui, pos2(bar.left() + 7.0, bar.center().y), ui.id().with("close"));
        ui.painter().text(pos2(bar.left() + 26.0, bar.center().y), Align2::LEFT_CENTER, "Report as a picture", FontId::proportional(13.0), TEXT());
        ui.painter().text(pos2(bar.right(), bar.center().y), Align2::RIGHT_CENTER, "Esc closes", FontId::proportional(10.0), DIM());
        ui.add_space(4.0);
        match &self.ready {
            Some((_, texture)) => {
                ui.add(egui::Image::new((texture.id(), size)).corner_radius(8.0));
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_filled(rect, 8.0, BACK);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Drawing", FontId::proportional(14.0), SOFT);
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let ready = self.ready.is_some();
            if action_button(ui, Some(Icon::Folder), "Save it", accent(), ready).on_hover_text("As a PNG file in your folder for pictures").clicked() {
                self.said = Some(self.save());
            }
            if action_button(ui, Some(Icon::Doc), "Copy it", BLUE, ready).on_hover_text("To paste it into a message").clicked() {
                if let Some((picture, _)) = &self.ready {
                    ui.ctx().copy_image(picture.clone());
                    self.said = Some(Ok("Copied. Paste it with Ctrl+V.".to_owned()));
                }
            }
            match &self.said {
                Some(Ok(words)) => {
                    ui.label(RichText::new(words).size(11.0).color(GREEN));
                    if self.file.is_file() && ghost_button(ui, Some(Icon::Folder), "Show the file", accent()).clicked() {
                        win::show_in_folder(&self.file);
                    }
                }
                Some(Err(words)) => {
                    ui.label(RichText::new(words).size(11.0).color(RED));
                }
                None => {
                    ui.label(RichText::new("Neither your name nor the serial number is on it.").size(11.0).color(MUTED()));
                }
            }
        });
        close
    }

    fn save(&self) -> Result<String, String> {
        let Some((picture, _)) = &self.ready else { return Err("The picture is not ready yet.".to_owned()) };
        let data: Vec<u8> = picture.pixels.iter().flat_map(|p| p.to_array()).collect();
        let (wide, high) = (picture.size[0] as u32, picture.size[1] as u32);
        match image::save_buffer(&self.file, &data, wide, high, image::ColorType::Rgba8) {
            Ok(()) => Ok(format!("Saved as {}", self.file.file_name().unwrap_or_default().to_string_lossy())),
            Err(why) => Err(format!("The picture could not be saved: {why}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Finding;

    fn sample() -> Check {
        let mut check = Check::new(3, "HP ZBook Power 15.6 inch G8", Sold::Used, &Step::ALL, 1_798_000_000.0);
        let part = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        check.parts = vec![
            part("PC", "HP ZBook Power 15.6 inch G8"),
            part("Processor", "Intel Core i7-11850H, 16 threads, from about 2021"),
            part("Memory", "32 GB DDR4-3200, 2 modules"),
            part("Graphics", "NVIDIA T1200 Laptop GPU, 4 GB of its own memory"),
            part("Drive", "512 GB, Samsung PM981, NVMe SSD"),
            part("Screen", "15.5 inch, 1920 \u{d7} 1080, 60 Hz, 97 % of sRGB"),
            part("Battery", "83 Wh when new, holds 62 % of that now"),
            part("System", "Windows 11 Pro 26H2, with a licence stored in the PC"),
            part("Built", "in 2021 or later, as its processor tells"),
        ];
        for (step, done) in &mut check.steps {
            done.outcome = if *step == Step::Touch { Outcome::Skipped } else { Outcome::Looked };
        }
        check.of_mut(Step::Case).unwrap().ticked = vec!["scratches".into(), "screws".into()];
        check.of_mut(Step::Battery).unwrap().found = vec![Finding { words: "The battery holds 62 % of what it did when new".into(), means: "It works for shorter and shorter times. Reckon with a new one within a year.".into(), weight: Weight::Middle }];
        check.of_mut(Step::Battery).unwrap().facts = vec![("Energy".into(), "51.0 of 83.0 <Wh>".into())];
        check
    }

    #[test]
    fn text_and_page_tell_the_same() {
        let check = sample();
        let (words, page) = (text(&check, 0), html(&check, 0));
        for part in ["Good, with small flaws", "HP ZBook Power 15.6 inch G8", "Samsung PM981", "Screws are missing or worn", "The battery holds 62 %"] {
            assert!(words.contains(part), "{part} in the text");
            assert!(page.contains(part), "{part} in the page");
        }
        assert!(words.contains("81 of 100 points") && page.contains("<b>81</b>"), "{words}");
        assert!(page.contains("51.0 of 83.0 &lt;Wh&gt;"), "signs of the language are written out");
        assert_eq!(page.matches("<tr>").count(), page.matches("</tr>").count());
    }

    #[test]
    fn the_picture_is_as_high_as_what_is_on_it() {
        let check = sample();
        let picture = draw(&check, 0, 1.0);
        assert_eq!(picture.size[0], 1080);
        assert!((500..900).contains(&picture.size[1]), "{:?}", picture.size);
        if let Some(file) = std::env::var_os("PULSE_SHEET") {
            let data: Vec<u8> = picture.pixels.iter().flat_map(|p| p.to_array()).collect();
            image::save_buffer(file, &data, picture.size[0] as u32, picture.size[1] as u32, image::ColorType::Rgba8).unwrap();
        }
        if let Some(file) = std::env::var_os("PULSE_SHEET_PAGE") {
            std::fs::write(file, html(&check, 0)).unwrap();
        }
    }
}
