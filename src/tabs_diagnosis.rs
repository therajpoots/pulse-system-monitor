//! Diagnosis tab: what is wrong right now, why, and what helps. Every problem has one line that stays
//! where it is while the readings behind it change, and stays readable for a while after it is over.

use std::time::Instant;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Ui};

use crate::dashboard::{panel, severity_color};
use crate::crash;
use crate::diagnostics::{diagnose, Finding, More, Severity};
use crate::icons::{self, Icon};
use crate::sources::win;
use crate::tabs::{self, TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;
use crate::zoom;

/// How long a finding stays listed after it was seen last, so that it can be read.
const HOLD_S: f32 = 30.0;
/// The rules run at most this often.
const EVERY_S: f32 = 2.0;
const BETWEEN: f32 = 10.0;

/// The areas, how many rules look after each, and what they look at.
const AREAS: &[(&str, usize, &str)] = &[
    ("GPU", 12, "Heat, clocks that were cut, the power limit, full memory, a card that waits for the processor, the link to the board."),
    ("CPU", 6, "Load, heat, a clock below its base, time lost to interrupts and drivers, programs waiting for a free core."),
    ("Thermal", 2, "Every temperature sensor of the PC, and whether the firmware slows something down to cool it."),
    ("Memory", 6, "Free memory, memory promised to programs, swapping to the drive, programs that grow or never give anything back."),
    ("Storage", 10, "Delay, heat, wear and errors of the drives, and the free space on them."),
    ("Network", 9, "Lost packets, delay, an unsteady connection, a full link, errors of the adapter."),
    ("Power", 5, "Battery wear and heat, the draw on battery, and an energy saver that holds the PC back."),
    #[cfg(windows)]
    ("FPS", 4, "Stutters, uneven frames, and which part limits the frame rate. Only while the frame rate is measured."),
    #[cfg(windows)]
    ("System", 6, "A waiting restart, blue screens of the last month, a very long time without a restart, and the worst that Windows health has found."),
    #[cfg(not(windows))]
    ("System", 5, "A waiting restart, blue screens of the last month, a very long time without a restart."),
];

/// A finding with the times it was seen first and last.
#[derive(Clone)]
pub struct Held {
    finding: Finding,
    first: Instant,
    last: Instant,
}

#[derive(Default)]
pub struct View {
    held: Vec<Held>,
    looked: Option<Instant>,
    seq: Option<u64>,
    /// Only the findings of this area are listed.
    area: Option<&'static str>,
}

/// Puts what was found now into the list: a known problem keeps its place.
fn hold(held: &mut Vec<Held>, fresh: Vec<Finding>, now: Instant) {
    for finding in fresh {
        match held.iter_mut().find(|h| h.finding.area == finding.area && h.finding.title == finding.title) {
            Some(known) => {
                known.finding = finding;
                known.last = now;
            }
            None => held.push(Held { finding, first: now, last: now }),
        }
    }
    held.retain(|h| now.duration_since(h.last).as_secs_f32() <= HOLD_S);
    let place = |area: &str| AREAS.iter().position(|(name, ..)| *name == area);
    held.sort_by(|a, b| b.finding.severity.cmp(&a.finding.severity).then(place(a.finding.area).cmp(&place(b.finding.area))).then(a.first.cmp(&b.first)));
}

/// Looks again when there is a new reading; everything that shows findings calls it.
pub fn refresh_findings(cx: &TabCtx, state: &mut TabState) {
    if state.diagnosis.seq == Some(cx.snap.seq) {
        return;
    }
    state.diagnosis.seq = Some(cx.snap.seq);
    let now = Instant::now();
    if state.diagnosis.looked.is_some_and(|at| now.duration_since(at).as_secs_f32() < EVERY_S) {
        return;
    }
    state.diagnosis.looked = Some(now);
    let mut fresh = diagnose(cx.snap, cx.info, &state.settings.thresholds);
    match crash::finding(cx.snap.t_unix, cx.utc_offset) {
        Some(fault) => fresh.push(fault),
        None => state.diagnosis.held.retain(|h| h.finding.more != More::Fault),
    }
    #[cfg(windows)]
    fresh.extend(crate::winhealth::for_diagnosis());
    hold(&mut state.diagnosis.held, fresh, now);
    state.findings = state.diagnosis.held.iter().map(|h| Finding { over_s: now.duration_since(h.last).as_secs_f32(), ..h.finding.clone() }).collect();
}

// ---- the page -----------------------------------------------------------------------------

pub fn diagnosis_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    refresh_findings(cx, state);
    card(ui, |ui| hero(ui, state));
    ui.add_space(BETWEEN);
    if cx.fit {
        // two columns that stay where they are, however many findings there are
        let (area, _) = ui.allocate_exact_size(ui.available_size().floor(), Sense::hover());
        let (left, right) = area.split_left_right_at_fraction(0.55);
        let left = left.with_max_x(left.max.x - BETWEEN);
        const EVIDENCE: f32 = 66.0;
        let (list, evidence_at) = left.split_top_bottom_at_y(left.bottom() - EVIDENCE);
        let note = listed(state);
        panel(ui, list.with_max_y(list.max.y - BETWEEN), "WHAT PULSE FOUND", Some(&note), |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "findings", height, |ui| findings(ui, cx, state));
        });
        panel(ui, evidence_at, "EVIDENCE ON DISK", None, |ui| evidence(ui, cx));
        let checks_h = 56.0 + AREAS.len() as f32 * 26.0;
        let (top, below) = right.split_top_bottom_at_y(right.top() + checks_h.min(right.height() * 0.6));
        panel(ui, top.with_max_y(top.max.y - BETWEEN), "CHECKS BY AREA", Some("a click shows one area"), |ui| {
            let height = ui.available_height();
            zoom::scroll(ui, "checks", height, |ui| checks(ui, state));
        });
        panel(ui, below, "WHAT THE RULES WATCH", None, |ui| readings(ui, cx));
    } else {
        let note = listed(state);
        card(ui, |ui| {
            section_icon(ui, Icon::Search, "WHAT PULSE FOUND", Some(&note));
            findings(ui, cx, state);
        });
        ui.add_space(BETWEEN);
        card(ui, |ui| {
            section_icon(ui, Icon::Check, "CHECKS BY AREA", Some("a click shows one area"));
            checks(ui, state);
        });
        ui.add_space(BETWEEN);
        card(ui, |ui| {
            section_icon(ui, Icon::Chart, "WHAT THE RULES WATCH", None);
            // the rows share out the height there is, and a page that scrolls has no end
            ui.allocate_ui(vec2(ui.available_width(), 8.0 * 34.0), |ui| readings(ui, cx));
        });
        ui.add_space(BETWEEN);
        card(ui, |ui| {
            section(ui, "EVIDENCE ON DISK", None);
            evidence(ui, cx);
        });
    }
}

/// How many are serious, a warning, or only worth knowing.
fn count(findings: &[Finding]) -> [usize; 3] {
    [Severity::Crit, Severity::Warn, Severity::Info].map(|severity| findings.iter().filter(|f| f.severity == severity).count())
}

fn hero(ui: &mut Ui, state: &TabState) {
    let all = &state.findings;
    let [critical, warnings, notes] = count(all);
    let (icon, color, verdict) = match (critical, warnings) {
        (0, 0) if notes == 0 => (Icon::Check, GREEN, "all clear"),
        (0, 0) => (Icon::Check, GREEN, "nothing to worry about"),
        (0, _) => (Icon::Warn, AMBER, "worth a look"),
        _ => (Icon::Warn, RED, "needs attention"),
    };
    ui.horizontal(|ui| {
        let (at, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
        ui.painter().circle_filled(at.center(), 25.0, color.gamma_multiply(0.16));
        ui.painter().circle_stroke(at.center(), 25.0, stroke(1.5, color.gamma_multiply(0.6)));
        icons::draw(ui.painter(), at.shrink(14.0), icon, color);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            const TILE: f32 = 88.0;
            let wide = ui.available_width() > 720.0;
            let text_w = if wide { ui.available_width() - 4.0 * (TILE + 8.0) - 12.0 } else { ui.available_width() };
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Diagnosis").size(18.0).strong().color(TEXT()));
                        status_pill(ui, verdict, color, false);
                    });
                    let words = match all.first() {
                        None => "Every rule is within its limit. They run on the readings of this moment and look every two seconds.".to_owned(),
                        Some(first) => format!("{}: {}", first.title, first.detail),
                    };
                    // one line, so that nothing below moves when the words change
                    let (words, font) = fit_text(ui.painter(), &words, 11.5, 11.5, text_w, MUTED());
                    ui.label(RichText::new(words).font(font).color(MUTED()));
                });
                if wide {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let rules: usize = AREAS.iter().map(|(_, rules, _)| rules).sum();
                    let shade = |n: usize, color: Color32| if n == 0 { GREEN } else { color };
                    number_tile(ui, TILE, &critical.to_string(), "critical", shade(critical, RED)).on_hover_text("Something breaks or is lost soon.");
                    number_tile(ui, TILE, &warnings.to_string(), "warnings", shade(warnings, AMBER)).on_hover_text("Slows the PC down or gets worse with time.");
                    number_tile(ui, TILE, &notes.to_string(), "notes", BLUE).on_hover_text("Good to know, nothing to repair.");
                    number_tile(ui, TILE, &rules.to_string(), "rules", MUTED()).on_hover_text("Each compares live readings with a limit. The limits are under Settings > Warnings.");
                }
            });
        });
    });
}

fn listed(state: &TabState) -> String {
    let [critical, warnings, notes] = count(&state.findings);
    match state.diagnosis.area {
        Some(area) => format!("only {area}"),
        None => format!("{critical} critical · {warnings} warning{} · {notes} note{}", if warnings == 1 { "" } else { "s" }, if notes == 1 { "" } else { "s" }),
    }
}

/// One block for each finding: the level, the title, what was read and what helps.
fn findings(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let area = state.diagnosis.area;
    if area.is_some() && ghost_button(ui, Some(Icon::Close), "Show all areas", accent()).clicked() {
        state.diagnosis.area = None;
    }
    let shown: Vec<&Finding> = state.findings.iter().filter(|f| area.is_none_or(|area| f.area == area)).collect();
    if shown.is_empty() {
        crate::tabs_processes::nothing_to_show(ui, Icon::Check, "All clear", "No rule has found anything in the readings of this moment.");
        return;
    }
    ui.spacing_mut().item_spacing.y = 6.0;
    for finding in shown {
        block(ui, cx, finding);
    }
}

fn block(ui: &mut Ui, cx: &TabCtx, finding: &Finding) {
    let over = finding.over_s > EVERY_S * 1.6;
    let color = if over { MUTED() } else { severity_color(finding.severity) };
    let width = ui.available_width();
    let inner = width - 26.0;
    let title_ink = if over { MUTED() } else { TEXT() };
    let end = if over { format!("over for {:.0} s", finding.over_s) } else { finding.area.to_owned() };
    let end = ui.painter().layout_no_wrap(end, FontId::proportional(10.0), DIM());
    let title = ui.painter().layout(finding.title.clone(), FontId::proportional(12.5), title_ink, inner - end.size().x - 12.0);
    let detail = ui.painter().layout(finding.detail.clone(), FontId::proportional(11.0), if over { DIM() } else { MUTED() }, inner);
    let more = if finding.more == More::Nothing { 0.0 } else { 33.0 };
    let height = 8.0 + title.size().y + 2.0 + detail.size().y + more + 8.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 7.0, faint(4));
    painter.rect_filled(Rect::from_min_max(rect.min, pos2(rect.left() + 4.0, rect.bottom())), egui::CornerRadius { nw: 7, sw: 7, ne: 0, se: 0 }, color);
    let left = rect.left() + 14.0;
    let top = rect.top() + 8.0;
    let below = top + title.size().y + 2.0;
    painter.galley(pos2(rect.right() - 10.0 - end.size().x, top + 2.0), end, DIM());
    painter.galley(pos2(left, top), title, title_ink);
    let button_at = pos2(left, below + detail.size().y + 7.0);
    painter.galley(pos2(left, below), detail, MUTED());
    let mut place = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(button_at, vec2(inner, 26.0))).layout(Layout::left_to_right(Align::Center)));
    place.spacing_mut().item_spacing.x = 6.0;
    match finding.more {
        More::Nothing => {}
        More::Leaks => {
            if ghost_button(&mut place, Some(Icon::Search), "Find out who it is", accent()).clicked() {
                crate::tabs_leaks::ask(ui.ctx());
            }
        }
        More::Windows => {
            if ghost_button(&mut place, Some(Icon::Windows), "See what helps", accent()).clicked() {
                if let Some(services) = crate::engine::get() {
                    services.send(crate::engine::UiCmd::OpenTab("windows"));
                }
            }
        }
        More::Fault => {
            let fault = crash::last();
            let tip = "Opens the page of the project in your browser with a report that you can read and change. Nothing is sent before you press the button there.";
            if ghost_button(&mut place, Some(Icon::Globe), "Report it", accent()).on_hover_text(tip).clicked() {
                fault.iter().for_each(|fault| win::shell_open(&fault.report(format!("{} {}", cx.info.os_name, cx.info.os_version).trim())));
            }
            if ghost_button(&mut place, Some(Icon::Doc), "Copy", accent()).clicked() {
                fault.iter().for_each(|fault| ui.ctx().copy_text(fault.text()));
            }
            if ghost_button(&mut place, Some(Icon::Check), "I have seen it", MUTED()).clicked() {
                crash::forget();
            }
        }
    }
    response.on_hover_text(match finding.severity {
        Severity::Crit => "Critical: something breaks or is lost soon.",
        Severity::Warn => "Warning: slows the PC down or gets worse with time.",
        Severity::Info => "Good to know, nothing to repair.",
    });
}

/// The areas with the state of their rules; a click lists only one of them.
fn checks(ui: &mut Ui, state: &mut TabState) {
    ui.spacing_mut().item_spacing.y = 1.0;
    let width = ui.available_width();
    let mut picked = None;
    for &(area, rules, about) in AREAS {
        let found: Vec<&Finding> = state.findings.iter().filter(|f| f.area == area).collect();
        let worst = found.iter().map(|f| f.severity).max();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 25.0), Sense::click());
        let chosen = state.diagnosis.area == Some(area);
        let painter = ui.painter();
        if chosen || response.hovered() {
            painter.rect_filled(rect, 6.0, if chosen { accent().gamma_multiply(0.16) } else { HOVER() });
        }
        let y = rect.center().y;
        let color = worst.map_or(GREEN, severity_color);
        painter.circle_filled(pos2(rect.left() + 9.0, y), 3.5, color);
        painter.text(pos2(rect.left() + 21.0, y), Align2::LEFT_CENTER, area, FontId::proportional(11.5), TEXT());
        painter.text(pos2(rect.left() + 84.0, y), Align2::LEFT_CENTER, format!("{rules} rules"), FontId::proportional(10.0), DIM());
        let words = match found.len() {
            0 => "clear".to_owned(),
            1 => "1 finding".to_owned(),
            n => format!("{n} findings"),
        };
        let galley = painter.layout_no_wrap(words, FontId::proportional(10.0), color);
        let pill = Rect::from_min_size(pos2(rect.right() - galley.size().x - 20.0, y - 8.0), vec2(galley.size().x + 14.0, 16.0));
        painter.rect_filled(pill, 6.0, color.gamma_multiply(0.16));
        painter.galley(pill.min + vec2(7.0, 2.0), galley, color);
        // as many marks as rules: the ones that have found something are coloured
        let marks = Rect::from_min_max(pos2(rect.left() + 144.0, y - 3.5), pos2(rect.right() - 92.0, y + 3.5));
        let step = (marks.width() / rules as f32).min(26.0);
        if step > 6.0 {
            for i in 0..rules {
                let mark = Rect::from_min_size(pos2(marks.left() + i as f32 * step, marks.top()), vec2(step - 4.0, marks.height()));
                painter.rect_filled(mark, 3.0, if i < found.len() { color } else { GREEN.gamma_multiply(0.28) });
            }
        }
        if named(response, area).on_hover_text(about).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            picked = Some(area);
        }
    }
    if let Some(area) = picked {
        state.diagnosis.area = if state.diagnosis.area == Some(area) { None } else { Some(area) };
    }
}

fn readings(ui: &mut Ui, cx: &TabCtx) {
    tabs::fill_history(
        ui,
        cx,
        &[
            ("GPU temp", "gpu0.temp", AMBER, Some(100.0), "°C", 0),
            ("CPU temp", "cpu.temp", RED, Some(100.0), "°C", 0),
            ("CPU clock", "cpu.freq", CYAN, None, " MHz", 0),
            ("memory", "mem.pct", BLUE, Some(100.0), "%", 0),
            ("disk latency", "disk.latency", TEAL, None, " ms", 1),
            ("hard faults", "mem.hard_faults", PURPLE, None, "/s", 0),
            ("GPU power", "gpu0.power", ORANGE, None, " W", 1),
            ("packets", "net.packets", GREEN, None, "/s", 0),
        ],
    );
}

/// What Windows has kept of earlier trouble.
fn evidence(ui: &mut Ui, cx: &TabCtx) {
    let info = cx.info;
    let ago = |t: f64| format!("{} ago", fmt_duration(cx.snap.t_unix - t));
    let dumps = match info.minidumps.first() {
        None => "none".to_owned(),
        Some((_, t)) => format!("{}, latest {}", info.minidumps.len(), ago(*t)),
    };
    let facts = [
        ("Restart waiting", if info.pending_reboot { "yes" } else { "no" }.to_owned(), here!("Windows Update has changes that need a restart.")),
        ("Blue screens kept", dumps, here!("Small memory dumps Windows writes after a blue screen, in the folder Minidump.")),
        ("Full memory dump", info.memory_dmp_unix.map(ago).unwrap_or_else(|| "none".to_owned()), "MEMORY.DMP, the large record of the last blue screen."),
    ];
    let width = (ui.available_width() - 2.0 * 8.0) / 3.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (name, value, tip) in facts {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
            ui.painter().rect_filled(rect, 5.0, faint(5));
            let name = ui.painter().text(pos2(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, name, FontId::proportional(10.5), MUTED());
            let (value, font) = fit_text(ui.painter(), &value, 11.0, 9.0, rect.right() - name.right() - 16.0, TEXT());
            ui.painter().text(pos2(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER, value, font, TEXT());
            response.on_hover_text(tip);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Thresholds;
    use crate::snapshot::*;
    use std::time::Duration;

    /// A PC with a lot of trouble; `n` changes every reading a little.
    fn troubled(n: f32) -> Snapshot {
        let probe = |label: &str| crate::sources::ping::ProbeStats { label: label.to_owned(), target: "1.1.1.1".to_owned(), sent: 100, avg_ms: Some(160.0 + n), jitter_ms: Some(40.0 + n), ..Default::default() };
        let hog = |pid: u32, name: &str| ProcSample { pid, name: name.to_owned(), handles: 2_000_000 + n as u32, private_growth: Some(9 << 30), growth_span_s: 600.0 + n, ..Default::default() };
        Snapshot {
            cpu: CpuSample { load: Some(97.0 + n * 0.1), freq_mhz: Some(900.0 + n), base_mhz: Some(2500.0), temp_c: Some(96.0 + n * 0.1), queue_len: Some(90.0 + n), cores: vec![1.0; 16], ..Default::default() },
            mem: MemSample { total: 32 << 30, used: 31 << 30, available: 900 << 20, commit_total: 60 << 30, commit_limit: 61 << 30, hard_faults_ps: Some(9_000.0 + n), ..Default::default() },
            volumes: vec![VolumeSample { name: "C:".to_owned(), free_pct: Some(1.0 + n * 0.01), free_mb: Some(900.0 + n as f64) }, VolumeSample { name: "D:".to_owned(), free_pct: Some(1.0), free_mb: Some(5.0) }],
            thermal: vec![ThermalZone { name: "CPUZ".to_owned(), temp_c: Some(101.0 + n * 0.1), passive_limit: Some(60.0 + n * 0.1), ..Default::default() }],
            net_quality: vec![probe("internet"), probe("gateway")],
            processes: vec![hog(4, "System"), hog(88, "leaky")],
            ..Default::default()
        }
    }

    #[test]
    fn a_problem_keeps_its_line_while_its_numbers_change() {
        let (info, limits) = (StaticInfo::default(), Thresholds::default());
        let begun = Instant::now();
        let mut held = Vec::new();
        hold(&mut held, diagnose(&troubled(0.0), &info, &limits), begun);
        let lines = |held: &[Held]| held.iter().map(|h| (h.finding.area, h.finding.title.clone())).collect::<Vec<_>>();
        let first = lines(&held);
        assert!(first.len() >= 12, "{first:?}");
        for i in 1..20u32 {
            hold(&mut held, diagnose(&troubled(i as f32), &info, &limits), begun + Duration::from_secs(2 * i as u64));
            assert_eq!(lines(&held), first);
        }
        // the worst comes first
        assert!(held.windows(2).all(|two| two[0].finding.severity >= two[1].finding.severity));
    }

    #[test]
    fn what_is_over_stays_a_while() {
        let (info, limits) = (StaticInfo::default(), Thresholds::default());
        let begun = Instant::now();
        let mut held = Vec::new();
        hold(&mut held, diagnose(&troubled(0.0), &info, &limits), begun);
        let many = held.len();
        hold(&mut held, Vec::new(), begun + Duration::from_secs(20));
        assert_eq!(held.len(), many);
        hold(&mut held, Vec::new(), begun + Duration::from_secs(31));
        assert!(held.is_empty());
    }

    #[test]
    fn every_finding_belongs_to_an_area() {
        for finding in diagnose(&troubled(3.0), &StaticInfo { pending_reboot: true, ..Default::default() }, &Thresholds::default()) {
            assert!(AREAS.iter().any(|(area, ..)| *area == finding.area), "{}", finding.area);
        }
    }
}
