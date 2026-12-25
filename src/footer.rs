//! The line at the bottom of the window: state, new alerts, the training that runs, live
//! numbers and the refresh rate. What has no room is left out instead of being cut.

use egui::Color32;

use super::*;
use crate::diagnostics::{Finding, Severity};
use crate::icons::Icon;

/// Width of the refresh choice on the right.
const REFRESH_WIDTH: f32 = 214.0;

impl App {
    pub(super) fn footer(&mut self, ui: &mut Ui, ctx: &egui::Context, snap: &Snapshot, history_slots: usize) {
        ui.horizontal(|ui| {
            self.status_button(ui, ctx, snap);
            self.news(ui);
            if ui.available_width() - REFRESH_WIDTH > 250.0 {
                separator(ui);
                ui.label(
                    RichText::new(format!("sample #{}  ·  {:.0} ms/read  ·  {} history slots", snap.seq, snap.sample_ms, history_slots))
                        .size(10.0)
                        .color(DIM()),
                );
            }
            if ui.available_width() - REFRESH_WIDTH > 420.0 {
                separator(ui);
                self.live_numbers(ui, snap);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.refresh_choice(ui, ctx));
        });
    }

    /// Worst finding right now; a click lists all of them.
    fn status_button(&mut self, ui: &mut Ui, ctx: &egui::Context, snap: &Snapshot) {
        let count = |severity: Severity| self.tab_state.findings.iter().filter(|f| f.severity == severity).count();
        let (critical, warnings) = (count(Severity::Crit), count(Severity::Warn));
        let (color, status) = if snap.seq == 0 {
            (DIM(), "starting".to_owned())
        } else if critical > 0 {
            (RED, format!("{critical} critical"))
        } else if warnings > 0 {
            (AMBER, format!("{warnings} warning{}", if warnings == 1 { "" } else { "s" }))
        } else {
            (GREEN, "Ready".to_owned())
        };
        let id = Id::new("findings_popup");
        let mut open = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or_else(|| std::env::var_os("PULSE_SHOW_FINDINGS").is_some());
        let button = chip(ui, Icon::Check, &[status], color, TEXT(), "click: every current finding, with details", f32::INFINITY);
        let Some(button) = button else { return };
        if button.clicked() {
            open = !open;
        }
        if open {
            let mut findings = self.tab_state.findings.clone();
            findings.sort_by_key(|f| match f.severity {
                Severity::Crit => 0,
                Severity::Warn => 1,
                Severity::Info => 2,
            });
            let mut close = false;
            let area = egui::Area::new(id.with("area"))
                .order(egui::Order::Foreground)
                .pivot(Align2::LEFT_BOTTOM)
                .fixed_pos(pos2(button.rect.left(), button.rect.top() - 6.0))
                .show(ctx, |ui| {
                    if findings_list(ui, &findings, &mut close) {
                        self.tab_state.actions.open_tab = Some(Tab::Diagnostics);
                        close = true;
                    }
                });
            if close || (!button.clicked() && area.response.clicked_elsewhere()) {
                open = false;
            }
        }
        ctx.data_mut(|d| d.insert_temp(id, open));
    }

    /// Alerts nobody has read yet and the training that is running; both open their tab.
    fn news(&mut self, ui: &mut Ui) {
        let Some(services) = engine::get() else { return };
        let unseen = services.alerts.lock().map(|a| a.unseen).unwrap_or(0);
        if unseen > 0 {
            let texts = [format!("{unseen} new alert{}", if unseen == 1 { "" } else { "s" }), unseen.to_string()];
            let hint = "what Pulse told you since you last looked, click to read it";
            let room = ui.available_width() - REFRESH_WIDTH;
            if chip(ui, Icon::Bell, &texts, AMBER, AMBER, hint, room).map(|r| r.clicked()).unwrap_or(false) {
                self.tab_state.actions.open_tab = Some(Tab::Alerts);
            }
        }
        if let Some(texts) = off_card::short(services, &self.tab_state.settings, services.utc_offset) {
            let hint = "a shutdown is planned, click to change or cancel it";
            let room = ui.available_width() - REFRESH_WIDTH;
            if chip(ui, Icon::Clock, &texts, AMBER, TEXT(), hint, room).map(|r| r.clicked()).unwrap_or(false) {
                self.tab_state.actions.open_tab = Some(Tab::Control);
            }
        }
        let now = when::now();
        let running = services.training.lock().ok().and_then(|t| t.main_run().map(|r| training_texts(r, now)));
        if let Some(texts) = running {
            let hint = "the GPU job that is running now, click for its curves, loss and cost";
            let room = ui.available_width() - REFRESH_WIDTH;
            if chip(ui, Icon::Brain, &texts, accent(), TEXT(), hint, room).map(|r| r.clicked()).unwrap_or(false) {
                self.tab_state.actions.open_tab = Some(Tab::Training);
            }
        }
    }

    fn live_numbers(&self, ui: &mut Ui, snap: &Snapshot) {
        let stat = |ui: &mut Ui, icon: Icon, label: &str, value: String, color: Color32| {
            let (rect, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
            icons::draw(ui.painter(), rect, icon, MUTED());
            ui.label(RichText::new(label).size(10.0).color(DIM()));
            ui.label(RichText::new(value).size(10.5).monospace().color(color));
            ui.add_space(6.0);
        };
        stat(ui, Icon::Chip, "CPU", snap.cpu.load.map(|u| format!("{u:.0}%")).unwrap_or_else(dash), BLUE);
        let mem_pct = if snap.mem.total > 0 { snap.mem.used as f64 / snap.mem.total as f64 * 100.0 } else { 0.0 };
        stat(ui, Icon::Ram, "Memory", format!("{mem_pct:.0}%"), PURPLE);
        let disk = snap.disks.iter().find(|d| d.name == "_Total").and_then(|d| d.busy_pct);
        stat(ui, Icon::Disk, "Disk", disk.map(|b| format!("{:.0}%", b.min(100.0))).unwrap_or_else(dash), AMBER);
        let rx: f64 = snap.nets.iter().filter_map(|n| n.rx_bps).sum();
        let tx: f64 = snap.nets.iter().filter_map(|n| n.tx_bps).sum();
        stat(ui, Icon::Globe, "Net", format!("▼{} ▲{}", fmt_net_rate(rx), fmt_net_rate(tx)), TEAL);
        if ui.available_width() - REFRESH_WIDTH > 150.0 {
            let series = self.sampler.shared.lock().ok().and_then(|s| history::metric_index("cpu.util").map(|i| s.history.recent(i, 60))).unwrap_or_default();
            if !series.is_empty() {
                sparkline(ui, &series, 100.0, accent(), vec2(120.0, 14.0), 60);
            }
        }
    }

    fn refresh_choice(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let (grip, grip_resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::drag());
        if grip_resp.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(ResizeDirection::SouthEast));
        }
        grip_resp.on_hover_cursor(CursorIcon::ResizeNwSe);
        let painter = ui.painter();
        for i in 0..3 {
            let off = 4.0 * i as f32;
            painter.line_segment(
                [pos2(grip.right() - off, grip.bottom() - 11.0 + off), pos2(grip.right() - 11.0 + off, grip.bottom() - off)],
                stroke(1.0, DIM()),
            );
        }
        let current = self.tab_state.settings.interval_ms;
        for (ms, label) in [(5000u64, "5 s"), (2000, "2 s"), (1000, "1 s"), (500, "½ s")] {
            if ui.selectable_label(current == ms, RichText::new(label).size(10.0)).clicked() {
                self.tab_state.settings.interval_ms = ms;
                self.tab_state.actions.settings_changed = true;
            }
        }
        if ui.available_width() > 60.0 {
            ui.label(RichText::new("refresh").size(10.0).color(DIM()));
            let (icon_rect, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
            icons::draw(ui.painter(), icon_rect, Icon::Refresh, DIM());
        }
    }
}

fn separator(ui: &mut Ui) {
    ui.label(RichText::new("|").size(10.0).color(CARD_BORDER()));
}

/// Clickable text with an icon. Takes the first of `texts` that fits into `room`, nothing when
/// none does.
fn chip(ui: &mut Ui, icon: Icon, texts: &[String], icon_color: Color32, color: Color32, hint: &str, room: f32) -> Option<egui::Response> {
    const ICON: f32 = 14.0;
    const PAD: f32 = 5.0;
    let layout = |text: &String| ui.painter().layout_no_wrap(text.clone(), FontId::proportional(10.5), color);
    let galley = texts.iter().map(layout).find(|g| g.size().x + ICON + 4.0 + 2.0 * PAD <= room)?;
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + ICON + 4.0 + 2.0 * PAD, 18.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 9.0, icon_color.gamma_multiply(0.16));
    }
    let icon_rect = Rect::from_center_size(pos2(rect.left() + PAD + ICON / 2.0, rect.center().y), vec2(ICON, ICON));
    icons::draw(ui.painter(), icon_rect, icon, icon_color);
    ui.painter().galley(pos2(icon_rect.right() + 4.0, rect.center().y - galley.size().y / 2.0), galley, color);
    let response = named(response, &texts[0]);
    Some(response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint))
}

/// "train · 2h 05m · 40m left", then shorter versions of it.
fn training_texts(run: &training::Run, now: f64) -> [String; 3] {
    let mut title: String = run.record.title.chars().take(28).collect();
    if title.len() < run.record.title.len() {
        title.push('…');
    }
    if run.idle() {
        return [format!("{title} · GPU idle for {}", fmt_duration(run.idle_s)), format!("{title} · idle"), "GPU idle".to_owned()];
    }
    let length = fmt_duration(run.record.seconds(now));
    let left = match run.time_left(now) {
        Some((left, true)) => format!(" · {} left", fmt_duration(left)),
        _ => String::new(),
    };
    [format!("{title} · {length}{left}"), format!("{title} · {length}"), length]
}

/// Popup with every finding. True when its button to the Diagnosis tab was used.
fn findings_list(ui: &mut Ui, findings: &[Finding], close: &mut bool) -> bool {
    let mut open_tab = false;
    let p = theme::palette();
    egui::Frame::new()
        .fill(p.card)
        .stroke(stroke(1.0, p.card_border))
        .corner_radius(10.0)
        .shadow(egui::epaint::Shadow { offset: [0, 2], blur: 12, spread: 0, color: p.shadow })
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_max_width(560.0_f32.min(ui.ctx().screen_rect().width() - 60.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("FINDINGS · {}", findings.len())).size(11.5).strong().color(MUTED()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if word_button(ui, "Close", MUTED()).clicked() {
                        *close = true;
                    }
                    if word_button(ui, "Open the Diagnosis tab", accent()).on_hover_text("the rules, thresholds and live readings behind these").clicked() {
                        open_tab = true;
                    }
                });
            });
            ui.add_space(4.0);
            if findings.is_empty() {
                ui.label(RichText::new("No findings: everything is inside its threshold.").size(11.0).color(DIM()));
            }
            egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                for f in findings {
                    let (label, color) = match f.severity {
                        Severity::Crit => ("CRIT", RED),
                        Severity::Warn => ("WARN", AMBER),
                        Severity::Info => ("INFO", BLUE),
                    };
                    ui.horizontal(|ui| {
                        tag(ui, label, color);
                        tag(ui, f.area, DIM());
                        ui.add(egui::Label::new(RichText::new(&f.title).size(11.5).strong()).wrap());
                    });
                    ui.add(egui::Label::new(RichText::new(&f.detail).size(10.5).color(MUTED())).wrap());
                    ui.add_space(6.0);
                }
            });
        });
    open_tab
}
