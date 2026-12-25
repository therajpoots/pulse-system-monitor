//! Clean tab: scan the system drive for junk and duplicates, pick what goes, clean
//! with live progress. Everything heavy happens in `cleaner.rs` on its own thread.

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Stroke, Ui};

use crate::cleaner::{self, Kind, Risk};
use crate::icons::Icon;
use crate::shell::notice;
use crate::tabs::{anim, flow_salted, TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;
use crate::{autoclean, tabs_disk, zoom};

pub(crate) fn kind_color(kind: Kind) -> Color32 {
    match kind {
        Kind::Temp => AMBER,
        Kind::Browser => CYAN,
        Kind::Apps => BLUE,
        Kind::Shader => NV_GREEN,
        Kind::Dumps => RED,
        Kind::Windows => PURPLE,
        Kind::RecycleBin => TEAL,
        Kind::Installers => ORANGE,
        Kind::Duplicates => PINK,
    }
}

pub(crate) fn risk_tag(risk: Risk) -> (&'static str, Color32) {
    match risk {
        Risk::Safe => ("safe", GREEN),
        Risk::Careful => ("careful", AMBER),
        Risk::Review => ("review each file", PINK),
    }
}

/// Drive ring with the reclaimable share drawn on top of the used share; a radar sweep while scanning.
fn drive_ring(ui: &mut Ui, size: f32, used_frac: f32, junk_frac: f32, scanning: bool, cleaning: bool, label: &str, sub: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let stroke_w = size * 0.085;
    let radius = size / 2.0 - stroke_w / 2.0 - 2.0;
    let start = 135f32.to_radians();
    let sweep = 270f32.to_radians();
    let arc = |from: f32, to: f32| -> Vec<egui::Pos2> {
        let n = (((to - from).abs() / sweep) * 110.0).ceil().max(2.0) as usize;
        (0..=n).map(|i| center + radius * egui::Vec2::angled(from + (to - from) * i as f32 / n as f32)).collect()
    };
    painter.add(egui::Shape::line(arc(start, start + sweep), Stroke::new(stroke_w, TRACK())));
    let used = anim(ui, Id::new("clean_ring_used"), used_frac.clamp(0.0, 1.0));
    if used > 0.002 {
        painter.add(egui::Shape::line(arc(start, start + sweep * used), Stroke::new(stroke_w, BLUE.gamma_multiply(0.85))));
    }
    let junk = anim(ui, Id::new("clean_ring_junk"), junk_frac.clamp(0.0, used.max(0.0)));
    if junk > 0.002 {
        // the reclaimable part sits at the end of the used arc
        painter.add(egui::Shape::line(arc(start + sweep * (used - junk).max(0.0), start + sweep * used), Stroke::new(stroke_w, AMBER)));
    }
    let t = ui.input(|i| i.time);
    if scanning || cleaning {
        // radar sweep
        let a = (t * 2.2) as f32 % std::f32::consts::TAU;
        for k in 0..14 {
            let aa = a - k as f32 * 0.07;
            let alpha = 0.5 * (1.0 - k as f32 / 14.0);
            painter.line_segment([center, center + (radius - stroke_w) * egui::Vec2::angled(aa)], Stroke::new(2.0_f32, (if cleaning { GREEN } else { CYAN }).gamma_multiply(alpha)));
        }
        painter.circle_stroke(center, (radius - stroke_w) * (0.3 + 0.7 * ((t * 0.8) % 1.0) as f32), Stroke::new(1.0_f32, CYAN.gamma_multiply(0.25 * (1.0 - ((t * 0.8) % 1.0) as f32))));
        anim_tick(ui.ctx());
    }
    let (shown, font) = fit_mono(painter, label, size * 0.17, 9.0, size * 0.62, TEXT());
    painter.text(center + vec2(0.0, -size * 0.02), Align2::CENTER_CENTER, shown, font, TEXT());
    let (sub_shown, sub_font) = fit_text(painter, sub, size * 0.08, 8.0, size * 0.7, MUTED());
    painter.text(center + vec2(0.0, size * 0.11), Align2::CENTER_CENTER, sub_shown, sub_font, MUTED());
}

/// The strip at the top of both pages of the tab.
pub(crate) struct Band {
    pub title: &'static str,
    /// The state in a few words, its colour, and whether something is going on.
    pub pill: (String, Color32, bool),
    pub sentence: String,
    /// Value, caption, colour and explanation.
    pub tiles: Vec<(String, &'static str, Color32, String)>,
}

/// Draws the strip and returns whether the disk map is wanted. `ring` gets its size, `row` adds
/// buttons behind the names of the pages, `below` has the whole width.
pub(crate) fn band(ui: &mut Ui, on_map: bool, band: &Band, ring: &mut dyn FnMut(&mut Ui, f32), row: &mut dyn FnMut(&mut Ui), below: &mut dyn FnMut(&mut Ui)) -> bool {
    const TILE: f32 = 96.0;
    let mut map = on_map;
    card(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.available_width() > 420.0 {
                ring(ui, 88.0);
                ui.add_space(6.0);
            }
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                let wide = ui.available_width() > 860.0;
                let taken = if wide { band.tiles.len() as f32 * (TILE + 8.0) + 12.0 } else { 0.0 };
                let text_w = ui.available_width() - taken;
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(text_w, 48.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(text_w);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(band.title).size(18.0).strong().color(TEXT()));
                            let (text, color, alive) = &band.pill;
                            status_pill(ui, text, *color, *alive);
                        });
                        ui.add(egui::Label::new(RichText::new(&band.sentence).size(11.5).color(MUTED())).wrap());
                    });
                    if wide {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for (value, caption, color, tip) in &band.tiles {
                            number_tile(ui, TILE, value, caption, *color).on_hover_text(tip);
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    let pages = [(false, Icon::Clean, "Clean", "What programs leave behind, and what may go"), (true, Icon::Grid, "Disk map", "Where the room went: every folder and the biggest files")];
                    for (is_map, icon, name, tip) in pages {
                        if pill_button(ui, Some(icon), name, on_map == is_map, accent()).on_hover_text(tip).clicked() {
                            map = is_map;
                        }
                    }
                    ui.add_space(4.0);
                    row(ui);
                });
                below(ui);
            });
        });
    });
    map
}

/// Colour of the free share of a drive.
pub(crate) fn free_color(share: Option<f32>) -> Color32 {
    match share {
        Some(share) if share < 0.05 => RED,
        Some(share) if share < 0.10 => AMBER,
        _ => BLUE,
    }
}

/// What the last clean did, in one line.
fn last_time(result: &cleaner::CleanResult) -> String {
    let mut parts: Vec<String> = result.per_kind.iter().filter(|(_, bytes, _)| *bytes > 0).map(|(kind, bytes, files)| format!("{} {} ({files})", kind.label(), fmt_bytes(*bytes))).collect();
    parts.insert(0, format!("Last time {} files went in {:.1} s", group_thousands(result.removed as u64), result.seconds));
    for (count, what) in [(result.skipped_in_use, "in use, kept"), (result.failed, "could not be removed")] {
        if count > 0 {
            parts.push(format!("{} {what}", group_thousands(count as u64)));
        }
    }
    parts.join(" · ")
}

pub fn clean_tab(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    if state.disk.open {
        tabs_disk::map_page(ui, cx, state);
        return;
    }
    let hub = state.clean_hub.clone();
    let (scanning, cleaning, progress, scanned_at, scan_seconds, scan_files, last_clean, error, on, selected, categories) = {
        let s = hub.lock().unwrap();
        (
            s.scanning,
            s.cleaning,
            s.progress.clone(),
            s.scanned_at,
            s.scan_seconds,
            s.scan_files,
            s.last_clean.clone(),
            s.error.clone(),
            s.on.clone(),
            cleaner::selected_bytes(&s),
            s.categories.clone(),
        )
    };
    let busy = scanning || cleaning;
    if busy {
        crate::theme::repaint_in(ui.ctx(), std::time::Duration::from_millis(80));
    }
    let space = cleaner::drive_space(None);
    let (free, total) = space.unwrap_or((0, 0));
    let used_frac = if total > 0 { 1.0 - free as f32 / total as f32 } else { 0.0 };
    let found: u64 = categories.values().map(|c| c.bytes).sum();
    let junk_frac = if total > 0 { found as f32 / total as f32 } else { 0.0 };
    let ctx = ui.ctx().clone();
    // automation hooks: PULSE_AUTO_SCAN=1 starts a scan when the tab opens;
    // PULSE_AUTO_CLEAN=<seconds> later cleans the temporary-files category only (used with PULSE_CLEAN_ROOT)
    if std::env::var_os("PULSE_AUTO_SCAN").is_some() && categories.is_empty() && !busy && scanned_at == 0.0 {
        cleaner::start_scan(&hub, ctx.clone());
    }
    let pause = std::env::var("PULSE_AUTO_CLEAN").ok().and_then(|seconds| seconds.parse::<f64>().ok());
    let rested = pause.is_some_and(|pause| scanned_at > 0.0 && crate::when::now() - scanned_at > pause);
    if rested && std::env::var_os("PULSE_CLEAN_ROOT").is_some() && !busy && last_clean.is_none() {
        if let Ok(mut s) = hub.lock() {
            for k in Kind::ALL {
                s.on.insert(k, k == Kind::Temp);
            }
        }
        cleaner::start_clean(&hub, ctx.clone(), true);
    }

    let shown = space.map(|(free, total)| free as f32 / total.max(1) as f32);
    let (files, room) = if scanning { (progress.files_seen, progress.bytes_found) } else { (scan_files, found) };
    let pill = if scanning {
        ("looking through the drive".to_owned(), CYAN, true)
    } else if cleaning {
        ("cleaning".to_owned(), GREEN, true)
    } else if found > 0 {
        (format!("{} can go", fmt_bytes(found)), AMBER, false)
    } else if scanned_at > 0.0 {
        ("tidy".to_owned(), GREEN, false)
    } else {
        ("not looked at yet".to_owned(), accent(), false)
    };
    let known = |value: String| if scanned_at > 0.0 || scanning { value } else { dash() };
    let freed = match &last_clean {
        _ if cleaning => fmt_bytes(progress.bytes_found),
        Some(result) => fmt_bytes(result.freed),
        None => crate::autoclean::past(1).first().map_or_else(dash, |done| fmt_bytes(done.freed)),
    };
    let strip = Band {
        title: "Clean",
        pill,
        sentence: here!("Finds what programs leave behind: temporary files, caches of browsers and apps, shader caches, crash dumps, leftovers of updates, the Recycle Bin, old installers and duplicate files. Only what you tick is removed. Caches are deleted for good, programs make them again; installers and duplicates go to the Recycle Bin.").to_owned(),
        tiles: vec![
            (fmt_bytes(free), "free", free_color(shown), format!("{} of {} are used", fmt_bytes(total.saturating_sub(free)), fmt_bytes(total))),
            (known(fmt_bytes(room)), "can go", AMBER, "Everything that was found, ticked or not.".to_owned()),
            (known(group_thousands(files)), "files looked at", BLUE, "Pulse reads names, sizes and dates; only possible duplicates are compared in full.".to_owned()),
            (freed, if cleaning { "freed so far" } else { "freed last time" }, GREEN, "Files in use are skipped.".to_owned()),
        ],
    };
    let mut scan = false;
    state.disk.open = band(
        ui,
        false,
        &strip,
        &mut |ui, size| {
            let (label, sub) = (format!("{:.0} %", used_frac * 100.0), format!("{} free", fmt_bytes(free)));
            drive_ring(ui, size, used_frac, junk_frac, scanning, cleaning, &label, &sub);
        },
        &mut |ui| {
            if busy {
                if action_button(ui, Some(Icon::Close), "Stop", RED, true).clicked() {
                    if let Ok(s) = hub.lock() {
                        s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                return;
            }
            let label = if categories.is_empty() { "Scan the drive" } else { "Scan again" };
            let tip = "Only counts what could go. Takes a few seconds to a few minutes: possible duplicates are compared in full.";
            scan |= action_button(ui, Some(Icon::Search), label, CYAN, true).on_hover_text(tip).clicked();
            if !categories.is_empty() {
                let text = if selected > 0 { format!("Clean selected · {}", fmt_bytes(selected)) } else { "Nothing is ticked".to_owned() };
                if action_button(ui, Some(Icon::Clean), &text, GREEN, selected > 0).clicked() {
                    state.clean_confirm = true;
                }
            }
            if scanned_at > 0.0 {
                small(ui, &format!("scanned {} ago in {scan_seconds:.1} s", fmt_duration(cx.snap.t_unix - scanned_at)));
            }
            if cx.elevated {
                tag(ui, "ADMINISTRATOR", GREEN);
            }
        },
        &mut |ui| {
            if busy {
                progress_bar(ui, "clean", progress.fraction, if cleaning { GREEN } else { CYAN }, true);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&progress.phase).size(11.0).strong());
                    ui.add(egui::Label::new(RichText::new(&progress.current).size(10.0).color(DIM())).truncate());
                });
            } else if let Some(result) = &last_clean {
                small(ui, &last_time(result));
            }
            if !error.is_empty() {
                notice(ui, Icon::Warn, RED, &error);
            }
        },
    );
    if scan {
        cleaner::start_scan(&hub, ctx.clone());
    }

    // ---- confirmation ----
    if state.clean_confirm {
        let modal = egui::Modal::new(Id::new("clean_confirm")).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new("Clean the system drive?").size(15.0).strong());
            ui.add_space(4.0);
            let mut rows: Vec<String> = Vec::new();
            for kind in Kind::ALL {
                let Some(cat) = categories.get(&kind) else { continue };
                match kind.risk() {
                    Risk::Review => {
                        let (n, b) = {
                            let s = hub.lock().unwrap();
                            let picked: Vec<&cleaner::Entry> = cat.entries.iter().filter(|e| s.picked.contains(&e.path)).collect();
                            (picked.len(), picked.iter().map(|e| e.bytes).sum::<u64>())
                        };
                        if n > 0 {
                            rows.push(crate::words::here(format!("{} · {n} files · {} · to the Recycle Bin", kind.label(), fmt_bytes(b))));
                        }
                    }
                    _ => {
                        if on.get(&kind).copied().unwrap_or(false) && cat.bytes > 0 {
                            rows.push(format!("{} · {} files · {}{}", kind.label(), group_thousands(cat.files as u64), fmt_bytes(cat.bytes), if kind == Kind::RecycleBin { "" } else { " · deleted" }));
                        }
                    }
                }
            }
            for r in &rows {
                ui.label(RichText::new(format!("• {r}")).size(11.0));
            }
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{} in total. Files in use are skipped; nothing outside the listed folders is touched.", fmt_bytes(selected))).size(10.5).color(MUTED()));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if action_button(ui, Some(Icon::Clean), "Clean now", GREEN, true).clicked() {
                    cleaner::start_clean(&hub, ctx.clone(), true);
                    state.clean_confirm = false;
                }
                if ghost_button(ui, None, "Cancel", accent()).clicked() {
                    state.clean_confirm = false;
                }
            });
        });
        if modal.should_close() {
            state.clean_confirm = false;
        }
    }

    if scanning || categories.is_empty() {
        let now = crate::clean_start::Now { hub: &hub, found: &categories, ticked: &on, looking: scanning.then_some(progress.phase.as_str()) };
        crate::clean_start::page(ui, cx, state, &now);
        return;
    }

    // ---- categories ----
    let mut flow = flow_salted(ui, cx, 7);
    for kind in Kind::ALL {
        let cat = categories.get(&kind).cloned();
        let color = kind_color(kind);
        flow.card(|ui| {
            let (risk_label, risk_color) = risk_tag(kind.risk());
            let narrow = ui.available_width() < 400.0;
            let needs_admin = cat.as_ref().map(|c| !c.locked_roots.is_empty() || !c.admin_roots.is_empty()).unwrap_or(false);
            ui.horizontal(|ui| {
                match kind.risk() {
                    Risk::Review => {
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(r, 3.0, color);
                    }
                    _ => {
                        let mut checked = on.get(&kind).copied().unwrap_or(false);
                        if ui.add_enabled(!busy, egui::Checkbox::without_text(&mut checked)).changed() {
                            if let Ok(mut s) = hub.lock() {
                                s.on.insert(kind, checked);
                            }
                        }
                    }
                }
                ui.label(RichText::new(kind.label().to_uppercase()).size(11.5).strong().color(MUTED()));
                if !narrow {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        tag(ui, risk_label, risk_color);
                        if needs_admin {
                            tag(ui, "NEEDS ADMINISTRATOR", AMBER);
                        }
                    });
                }
            });
            let tags = |ui: &mut Ui| {
                tag(ui, risk_label, risk_color);
                if needs_admin {
                    tag(ui, "NEEDS ADMINISTRATOR", AMBER);
                }
            };
            if narrow && cat.is_none() {
                ui.horizontal(tags);
            }
            match &cat {
                None => {
                    ui.add(egui::Label::new(RichText::new(kind.describe()).size(10.5).color(DIM())).wrap());
                    if scanning {
                        ui.label(RichText::new("scanning…").size(10.5).color(DIM()));
                    }
                }
                Some(c) => {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(150.0, 46.0), Sense::hover());
                        let painter = ui.painter();
                        painter.rect_filled(rect, 6.0, color.gamma_multiply(0.08));
                        painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 2.0, color);
                        let (v, f) = fit_mono(painter, &fmt_bytes(c.bytes), 19.0, 11.0, rect.width() - 16.0, TEXT());
                        painter.text(pos2(rect.left() + 10.0, rect.top() + 17.0), Align2::LEFT_CENTER, v, f, TEXT());
                        let cap = match kind {
                            Kind::Duplicates => format!("{} files in {} groups", group_thousands(c.files as u64), c.entries.iter().map(|e| e.group).max().map(|g| g + 1).unwrap_or(0)),
                            Kind::RecycleBin => format!("{} items", group_thousands(c.files as u64)),
                            _ => format!("{} files", group_thousands(c.files as u64)),
                        };
                        painter.text(pos2(rect.left() + 10.0, rect.top() + 35.0), Align2::LEFT_CENTER, cap, FontId::proportional(9.5), MUTED());
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            if narrow {
                                tags(ui);
                            } else {
                                ui.add(egui::Label::new(RichText::new(kind.describe()).size(10.0).color(DIM())).wrap());
                            }
                        });
                    });
                    if narrow {
                        ui.add(egui::Label::new(RichText::new(kind.describe()).size(10.0).color(DIM())).wrap());
                    }
                    if !c.locked_roots.is_empty() {
                        ui.label(RichText::new(crate::words::here(format!("not readable without administrator rights: {}", c.locked_roots.join(", ")))).size(10.0).color(AMBER));
                    }
                    if !c.admin_roots.is_empty() {
                        ui.label(RichText::new(crate::words::here(format!("counted, but removing needs administrator rights: {}", c.admin_roots.join(", ")))).size(10.0).color(AMBER));
                    }
                    if needs_admin {
                        if !cx.elevated && crate::words::CAN_RAISE && ghost_button(ui, Some(Icon::Shield), "Restart as administrator", AMBER).clicked() {
                            crate::tabs::relaunch(ui.ctx(), state, cx.args, crate::tabs::Tab::Clean, &[]);
                        }
                    }
                    match kind.risk() {
                        Risk::Review => file_picker(ui, &hub, kind, c, busy, cx.utc_offset),
                        _ => {
                            if !c.roots.is_empty() {
                                let max = c.roots.first().map(|r| r.1).unwrap_or(1).max(1) as f64;
                                let shown = if zoom::in_sheet() { 24 } else { 6 };
                                let titles = folder_titles(c.roots.iter().map(|root| root.0.as_str()));
                                for ((name, bytes, files), title) in c.roots.iter().zip(titles).take(shown) {
                                    folder_row(ui, &title, name, *bytes, *files as u64, (*bytes as f64 / max) as f32, color);
                                }
                                if c.roots.len() > shown {
                                    ui.label(RichText::new(format!("and {} more folders", c.roots.len() - shown)).size(9.5).color(DIM()));
                                }
                            }
                        }
                    }
                }
            }
        });
    }
    flow.card(|ui| drives(ui, cx));
    flow.card(|ui| by_itself(ui, cx, state));
    flow.yielding(110.0).card(tools);
}

/// How full every drive is, and what waits in the Recycle Bin.
pub(crate) fn drives(ui: &mut Ui, cx: &TabCtx) {
    section(ui, "DRIVES", Some("free space"));
    crate::tabs::volume_bars(ui, cx.snap);
    ui.add_space(2.0);
    let bin = match cleaner::recycle_bin_now(ui.ctx()) {
        Some((bytes, items)) => crate::words::here(format!("Recycle Bin right now: {} in {} items", fmt_bytes(bytes), group_thousands(items))),
        None => here!("Recycle Bin: counting…").to_owned(),
    };
    ui.label(RichText::new(bin).size(10.5).color(MUTED()));
}

/// Windows' own cleaners, started from here.
#[cfg(windows)]
pub(crate) fn tools(ui: &mut Ui) {
    section(ui, "OPTIMIZE · WINDOWS TOOLS", Some("the system's own cleaners"));
    ui.spacing_mut().item_spacing.y = 6.0;
    let tools = [
        ("optimize", Icon::Disk, "Optimize the drive", "Trims an SSD, defragments a hard disk. Asks for administrator rights.", "defrag C: /O", TEAL),
        ("dism", Icon::Windows, "Clean the component store", "Removes the parts of Windows that updates have replaced. Asks for administrator rights.", "DISM /Online /Cleanup-Image /StartComponentCleanup", BLUE),
        ("cleanmgr", Icon::Clean, "Disk Cleanup", "Windows' own program with its own list.", "cleanmgr", AMBER),
        ("storage-sense", Icon::Gear, "Storage Sense", "The settings of Windows for cleaning by itself.", "ms-settings:storagesense", PURPLE),
    ];
    let wide = ui.available_width() >= 560.0;
    let row = |ui: &mut Ui, (key, icon, name, text, command, color): &(&str, Icon, &str, &str, &str, Color32)| {
        if choice_row(ui, *icon, name, text, *color).on_hover_text(*command).clicked() {
            cleaner::open_tool(key);
        }
    };
    for pair in tools.chunks(if wide { 2 } else { 1 }) {
        match pair {
            [one, other] => ui.columns(2, |halves| {
                row(&mut halves[0], one);
                row(&mut halves[1], other);
            }),
            _ => pair.iter().for_each(|one| row(ui, one)),
        }
    }
}

/// What only root may clean here: the commands for it, to paste them into a terminal.
#[cfg(not(windows))]
pub(crate) fn tools(ui: &mut Ui) {
    section(ui, "WHAT ONLY ROOT MAY CLEAN", Some("commands for a terminal"));
    ui.add(egui::Label::new(RichText::new("The system and its packages clean up after themselves with these. A click copies the command.").size(10.5).color(MUTED())).wrap());
    ui.add_space(4.0);
    for (command, what) in crate::sources::junk::commands() {
        ui.horizontal(|ui| {
            if ghost_button(ui, Some(Icon::Doc), "Copy", accent()).clicked() {
                ui.ctx().copy_text((*command).to_owned());
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(*command).monospace().size(11.0).color(TEXT()));
                ui.label(RichText::new(*what).size(10.0).color(DIM()));
            });
        });
    }
}

/// Cleaning on a schedule, and what the last cleanings have brought.
pub(crate) fn by_itself(ui: &mut Ui, cx: &TabCtx, state: &mut TabState) {
    let now = crate::when::now();
    let set = &mut state.settings;
    let before = set.clone();
    let on = autoclean::days(&set.clean_schedule).is_some();
    let running = autoclean::running();
    let note = match (running, on) {
        (true, _) => "cleaning now",
        (_, true) => "on",
        _ => "off",
    };
    section_icon(ui, Icon::Clock, "CLEAN BY ITSELF", Some(note));
    let often = [("off", "Off", ""), ("daily", "Every day", ""), ("weekly", "Every week", ""), ("monthly", "Every month", "Every 30 days")];
    if let Some(key) = choice_field(ui, "How often", "", &set.clean_schedule, &often) {
        set.clean_schedule = key.to_owned();
    }
    if on {
        let mut hour = set.clean_hour as f32;
        let text = "When the PC is off at that hour, it happens some minutes after Pulse starts again. Pulse has to run for it, with or without a window.";
        if slider_row(ui, "At", text, &mut hour, 0.0..=23.0, 1.0, ":00") {
            set.clean_hour = hour.round() as u32;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for kind in Kind::ALL.into_iter().filter(|kind| kind.may_go_by_itself()) {
                let chosen = set.clean_kinds.iter().any(|key| key == kind.key());
                if pill_button(ui, chosen.then_some(Icon::Check), kind.label(), chosen, kind_color(kind)).on_hover_text(kind.describe()).clicked() {
                    crate::settings::toggle(&mut set.clean_kinds, kind.key(), !chosen);
                }
            }
        });
        switch_row(ui, &mut set.clean_in_training, "Also during a GPU job", "Otherwise it waits until the job is over");
        let next = match autoclean::next(set, cx.utc_offset) {
            _ if running => "Cleaning now.".to_owned(),
            _ if autoclean::kinds(set).is_empty() => "Nothing is chosen, so nothing goes.".to_owned(),
            Some(due) if due <= now => "Due now: it starts as soon as Pulse has run for some minutes and nothing fills the screen.".to_owned(),
            Some(due) => format!("Next: {}.", crate::when::friendly(due, now, cx.utc_offset)),
            None => String::new(),
        };
        ui.label(RichText::new(next).size(11.0).color(if running { GREEN } else { MUTED() }));
    } else {
        small(ui, "The caches you choose go at a fixed hour, without a question. Nothing that needs a look, like duplicates and installers, ever goes by itself.");
    }
    if (&set.clean_schedule, set.clean_hour) != (&before.clean_schedule, before.clean_hour) {
        set.clean_since = now;
    }
    if *set != before {
        state.actions.settings_changed = true;
    }

    let past = autoclean::past(if zoom::in_sheet() { 40 } else { 4 });
    if past.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new("LAST TIMES").size(9.5).color(accent()));
    for done in &past {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 17.0), Sense::hover());
        let (painter, y) = (ui.painter(), rect.center().y);
        let small = FontId::proportional(10.5);
        painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, crate::when::friendly(done.t, now, cx.utc_offset), small.clone(), MUTED());
        painter.text(pos2(rect.left() + rect.width() * 0.42, y), Align2::LEFT_CENTER, fmt_bytes(done.freed), FontId::monospace(10.5), TEXT());
        painter.text(pos2(rect.left() + rect.width() * 0.64, y), Align2::LEFT_CENTER, format!("{} files", group_thousands(done.files as u64)), small.clone(), DIM());
        painter.text(pos2(rect.right(), y), Align2::RIGHT_CENTER, if done.by_itself { "by itself" } else { "by hand" }, small, DIM());
        response.on_hover_text(done.in_words());
    }
}

/// What the folders of a category are called here. "Edge: Code Cache" tells more than the end of a
/// long way; the way itself is shown on hover. The names are "<folder> · <what it is>".
fn folder_titles<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    const VENDORS: [&str; 9] = ["Microsoft", "Google", "BraveSoftware", "Mozilla", "mozilla", "NVIDIA Corporation", "Packages", "Opera Software", "app"];
    const PLACES: [&str; 9] = ["Local", "Roaming", "LocalLow", "ProgramData", ".cache", ".config", "snap", ".var", "share"];
    let capital = |word: &str| word.chars().take(1).flat_map(char::to_uppercase).chain(word.chars().skip(1)).collect::<String>();
    let names: Vec<(Vec<&str>, &str)> = names
        .map(|name| {
            let (way, what) = name.rsplit_once(" · ").unwrap_or((name, ""));
            (way.split(['\\', '/']).filter(|part| !part.is_empty()).collect(), what)
        })
        .collect();
    let title = |parts: &[&str], what: &str| -> String {
        let last = parts.last().copied().unwrap_or_default();
        if !what.is_empty() && !what.ends_with("cache") {
            // these say what it is better than the folder does; it comes along where two are alike
            let alike = names.iter().filter(|other| other.1 == what).count() > 1;
            return if alike { format!("{}: {last}", capital(what)) } else { capital(what) };
        }
        let inside = &parts[parts.iter().rposition(|part| PLACES.contains(part)).map_or(0, |at| at + 1)..];
        let inside = if inside.len() > 2 && VENDORS.contains(&inside[0]) { &inside[1..] } else { inside };
        let app = capital(inside.first().copied().unwrap_or(last).trim_end_matches("-Browser"));
        match inside.len() {
            0 | 1 => app,
            count => match inside[1..count - 1].iter().find(|part| part.starts_with("Profile ")) {
                Some(profile) => format!("{app}: {last} ({profile})"),
                None => format!("{app}: {last}"),
            },
        }
    };
    names.iter().map(|(parts, what)| title(parts, what)).collect()
}

/// One folder of a category: its name, a bar against the largest one, its size and its files, in
/// columns that line up from row to row.
fn folder_row(ui: &mut Ui, title: &str, way: &str, bytes: u64, files: u64, share: f32, color: Color32) {
    const FILES: f32 = 70.0;
    const SIZE: f32 = 62.0;
    const BAR: f32 = 60.0;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 15.0), Sense::hover());
    let painter = ui.painter();
    let y = rect.center().y;
    let count = if files == 1 { "1 file".to_owned() } else { format!("{} files", group_thousands(files)) };
    let (count, font) = fit_text(painter, &count, 9.5, 8.0, FILES - 8.0, DIM());
    painter.text(pos2(rect.right(), y), Align2::RIGHT_CENTER, count, font, DIM());
    painter.text(pos2(rect.right() - FILES, y), Align2::RIGHT_CENTER, fmt_bytes(bytes), FontId::monospace(10.0), TEXT());
    let mut end = rect.right() - FILES - SIZE - 8.0;
    if rect.width() > 330.0 {
        let bar = Rect::from_min_max(pos2(end - BAR, y - 3.0), pos2(end, y + 3.0));
        painter.rect_filled(bar, 2.0, TRACK());
        painter.rect_filled(bar.with_max_x(bar.left() + (BAR * share.clamp(0.0, 1.0)).max(2.0)), 2.0, color);
        end = bar.left() - 10.0;
    }
    let (title, font) = fit_text(painter, title, 10.5, 9.0, (end - rect.left()).max(20.0), MUTED());
    painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, title, font, MUTED());
    response.on_hover_text(way);
}

/// Per-file selection list for installers and duplicate groups.
fn file_picker(ui: &mut Ui, hub: &cleaner::Hub, kind: Kind, cat: &cleaner::Category, busy: bool, utc_offset: i64) {
    if cat.entries.is_empty() {
        ui.label(RichText::new(if kind == Kind::Duplicates { "no duplicates found" } else { "nothing older than 30 days" }).size(10.5).color(DIM()));
        return;
    }
    let picked: std::collections::HashSet<std::path::PathBuf> = hub.lock().map(|s| s.picked.clone()).unwrap_or_default();
    let color = kind_color(kind);
    ui.horizontal_wrapped(|ui| {
        if kind == Kind::Duplicates {
            if word_button(ui, "Tick all but the oldest copy", color).clicked() && !busy {
                if let Ok(mut s) = hub.lock() {
                    let mut seen = std::collections::HashSet::new();
                    for e in &cat.entries {
                        // entries of a group are in modified order (oldest first)
                        if seen.insert(e.group) {
                            s.picked.remove(&e.path);
                        } else {
                            s.picked.insert(e.path.clone());
                        }
                    }
                }
            }
            if word_button(ui, "Tick all but the newest copy", color).clicked() && !busy {
                if let Ok(mut s) = hub.lock() {
                    let mut newest: std::collections::HashMap<u32, std::path::PathBuf> = std::collections::HashMap::new();
                    for e in &cat.entries {
                        let entry = newest.entry(e.group).or_insert_with(|| e.path.clone());
                        let cur = cat.entries.iter().find(|x| &x.path == entry).map(|x| x.modified).unwrap_or(0.0);
                        if e.modified > cur {
                            *entry = e.path.clone();
                        }
                    }
                    for e in &cat.entries {
                        if newest.get(&e.group) == Some(&e.path) {
                            s.picked.remove(&e.path);
                        } else {
                            s.picked.insert(e.path.clone());
                        }
                    }
                }
            }
        } else if word_button(ui, "Tick all", color).clicked() && !busy {
            if let Ok(mut s) = hub.lock() {
                for e in &cat.entries {
                    s.picked.insert(e.path.clone());
                }
            }
        }
        if word_button(ui, "Untick", color).clicked() && !busy {
            if let Ok(mut s) = hub.lock() {
                for e in &cat.entries {
                    s.picked.remove(&e.path);
                }
            }
        }
        let n = cat.entries.iter().filter(|e| picked.contains(&e.path)).count();
        let b: u64 = cat.entries.iter().filter(|e| picked.contains(&e.path)).map(|e| e.bytes).sum();
        ui.label(RichText::new(format!("{n} ticked · {}", fmt_bytes(b))).size(10.0).color(DIM()));
    });
    let row_h = 18.0;
    let height = if zoom::in_sheet() {
        ui.available_height()
    } else {
        // as high as the list, as far as the card has the room
        let all = cat.entries.len() as f32 * (row_h + ui.spacing().item_spacing.y);
        all.min((ui.available_height() - 4.0).max(row_h * 4.0).min(row_h * 40.0))
    };
    zoom::rows(ui, ("clean_files", kind.label()), row_h, cat.entries.len(), height, 520.0, |ui, range| {
        let mut last_group: Option<u32> = None;
        for i in range {
            let e = &cat.entries[i];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if kind == Kind::Duplicates {
                    let first_of_group = last_group != Some(e.group) && (i == 0 || cat.entries[i - 1].group != e.group);
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    if first_of_group {
                        ui.painter().circle_filled(r.center(), 3.0, PINK);
                    } else {
                        ui.painter().circle_stroke(r.center(), 3.0, Stroke::new(1.0_f32, PINK.gamma_multiply(0.6)));
                    }
                    last_group = Some(e.group);
                }
                let mut checked = picked.contains(&e.path);
                if ui.add_enabled(!busy, egui::Checkbox::without_text(&mut checked)).changed() {
                    if let Ok(mut s) = hub.lock() {
                        if checked {
                            s.picked.insert(e.path.clone());
                        } else {
                            s.picked.remove(&e.path);
                        }
                    }
                }
                const DAY: f32 = 74.0;
                const SIZE: f32 = 68.0;
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(80.0), row_h - 2.0), Sense::hover());
                let p = ui.painter();
                let y = r.center().y;
                p.text(pos2(r.right(), y), Align2::RIGHT_CENTER, crate::when::date(e.modified, utc_offset), FontId::proportional(9.5), DIM());
                p.text(pos2(r.right() - DAY, y), Align2::RIGHT_CENTER, fmt_bytes(e.bytes), FontId::monospace(10.0), MUTED());
                let (way, font) = fit_path(p, &cleaner::shown(&e.path), 10.5, 9.5, (r.width() - DAY - SIZE).max(20.0), TEXT());
                p.text(r.left_center(), Align2::LEFT_CENTER, way, font, TEXT());
            })
            .response
            .on_hover_text(cleaner::shown(&e.path));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_called_by_their_program() {
        let titles = |names: &[&str]| folder_titles(names.iter().copied());
        assert_eq!(
            titles(&[
                r"C:\Users\a\AppData\Local\Microsoft\Edge\User Data\Default\Code Cache · browser cache",
                r"C:\Users\a\AppData\Local\Google\Chrome\User Data\Profile 3\Cache · browser cache",
                r"C:\Users\a\AppData\Local\BraveSoftware\Brave-Browser\User Data\GrShaderCache · browser shader cache",
                r"C:\Users\a\AppData\Roaming\discord\Service Worker\CacheStorage · app cache",
                r"C:\Users\a\AppData\Local\D3DSCache · shader cache",
                "/home/a/.cache/mesa_shader_cache · shader cache",
            ]),
            ["Edge: Code Cache", "Chrome: Cache (Profile 3)", "Brave: GrShaderCache", "Discord: CacheStorage", "D3DSCache", "Mesa_shader_cache"]
        );
        let windows = [r"C:\Windows\SoftwareDistribution\Download · update downloads", r"C:\Windows\Logs\CBS · servicing logs", r"C:\Windows\Logs\DISM · servicing logs"];
        assert_eq!(titles(&windows), ["Update downloads", "Servicing logs: CBS", "Servicing logs: DISM"]);
        assert_eq!(titles(&[r"C:\Users\a\AppData\Local\Temp · user temp"]), ["User temp"]);
    }
}
