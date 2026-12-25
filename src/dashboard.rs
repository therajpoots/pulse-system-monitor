//! Dashboard panels: each draws into a rectangle the board hands it, so the
//! full-screen dashboard and the board window share them.

use std::sync::Arc;

use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Ui, UiBuilder};

use crate::chart::{self, ChartStyle};
use crate::diagnostics::{Finding, Severity};
use crate::framestats::Pace;
use crate::history;
use crate::plot::{Across, Line, Plot};
use crate::snapshot::*;
use crate::table::{numbers, unless_zero, words, Column, Table};
use crate::tabs_fps;
use crate::tabs::{anim, core_grid, drive_health_row, fps_controls, gpu_load, gpu_rings, gpu_temp, gpu_vram, heavy_loads, TabCtx, TabState};
use crate::theme::*;
use crate::widgets::*;
use crate::zoom;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

pub(crate) fn panel<R>(ui: &mut Ui, rect: Rect, title: &str, note: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    zoom::by_reference(add, |add| panel_impl(ui, rect, title, note, add))
}

fn panel_impl(ui: &mut Ui, rect: Rect, title: &str, note: Option<&str>, add: &mut dyn FnMut(&mut Ui)) {
    if !dark() {
        ui.painter().rect_filled(rect.translate(vec2(0.0, 2.0)).expand(1.0), 11.0, palette().shadow);
    }
    ui.painter().rect_filled(rect, 10.0, CARD());
    ui.painter().rect_stroke(rect, 10.0, stroke(1.0, CARD_BORDER()), egui::StrokeKind::Inside);
    dot_grid(ui.painter(), rect);
    let mut content = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        section(ui, title, note);
        // panels size their rows from the remaining height; the clip rect keeps rounding errors inside the tile
        add(ui);
    };
    let card = ui.id().with(("panel", title));
    if zoom::is_open(ui.ctx(), card) {
        let ctx = ui.ctx().clone();
        zoom::show(&ctx, card, rect, &mut content);
        return;
    }
    let first = ui.painter().add(egui::Shape::Noop);
    // one-row tiles keep their padding small so a line of text still fits under the header
    let pad_y = if rect.height() < 60.0 { 4.0 } else { 8.0 };
    let inner = rect.shrink2(vec2(12.0, pad_y));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(ui.clip_rect().intersect(inner));
    let returning = zoom::returning(ui.ctx(), card);
    if let Some(opacity) = returning {
        child.set_opacity(opacity);
    }
    zoom::begin_card(ui);
    content(&mut child);
    let cut = returning.is_none() && child.min_rect().bottom() > inner.bottom() + 4.0;
    zoom::offer(ui, card, rect, rect, first, cut);
}

fn engine_color(name: &str) -> Color32 {
    match name.to_ascii_lowercase().as_str() {
        "3d" => BLUE,
        "cuda" | "compute" | "compute_0" | "compute_1" => NV_GREEN,
        "copy" => CYAN,
        "videodecode" => PINK,
        "videoencode" => ORANGE,
        "videoprocessing" => PURPLE,
        _ => MUTED(),
    }
}

pub(crate) fn fps_panel(ui: &mut Ui, rect: Rect, cx: &TabCtx, state: &mut TabState) {
    let fps = &cx.snap.fps;
    let (wide, high, hz) = crate::sources::win::display_mode();
    let mut note = format!("display {wide}×{high} @ {hz} Hz");
    if fps.running {
        note = match fps.processes.iter().filter(|p| !p.compositor && p.pace_now() != Pace::Idle).count() {
            1 => format!("1 program draws · {note}"),
            count => format!("{count} programs draw · {note}"),
        };
    }
    panel(ui, rect, "FPS", Some(&note), |ui| {
        let load = ("GPU load", "gpu0.load", NV_GREEN, Some(100.0), "%", 0);
        if !fps.running {
            fps_controls(ui, cx, state);
            crate::tabs::fill_history(ui, cx, &[load, ("CPU load", "cpu.util", BLUE, Some(100.0), "%", 0)]);
            return;
        }
        let Some(main) = tabs_fps::target(cx.snap, cx.settings) else {
            ui.label(RichText::new(tabs_fps::silence(cx.snap)).size(11.0).color(DIM()));
            crate::tabs::fill_history(ui, cx, &[("top app fps", "fps.top", GREEN, None, " fps", 0), load]);
            return;
        };
        let mut shown = tabs_fps::watched_now(cx.snap, cx.settings);
        if shown.is_empty() {
            shown.push((0, main));
        }
        let color = shown.iter().find(|(_, p)| p.name == main.name).map_or(GREEN, |(slot, _)| tabs_fps::COLORS[*slot]);
        ui.horizontal(|ui| {
            let ink = match (main.paused.is_some(), main.steady()) {
                (true, _) => MUTED(),
                (_, true) => color,
                _ => TEXT(),
            };
            ui.label(RichText::new(tabs_fps::rate(main.fps)).size(22.0).color(ink));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(format!("fps · {}", tabs_fps::plain_name(&main.name))).size(11.5));
                let mut detail = tabs_fps::in_short(main);
                if let Some(low) = main.low_1pct() {
                    detail = format!("{detail} · 1% low {low:.0} fps");
                }
                ui.label(RichText::new(detail).size(10.0).color(DIM()));
            });
        });
        let others: Vec<(&str, Color32, String)> = shown
            .iter()
            .filter(|(_, p)| p.name != main.name)
            .map(|(slot, p)| (tabs_fps::plain_name(&p.name), tabs_fps::COLORS[*slot], tabs_fps::rate(p.fps)))
            .collect();
        if !others.is_empty() && ui.available_height() >= 60.0 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (name, color, rate) in &others {
                    let text = ui.painter().layout_no_wrap(format!("{name} {rate}"), FontId::proportional(10.0), MUTED());
                    if ui.available_width() < text.size().x + 14.0 {
                        break;
                    }
                    let (dot, _) = ui.allocate_exact_size(vec2(6.0, 14.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.0, *color);
                    ui.label(text);
                }
            });
        }
        let height = ui.available_height() - 2.0;
        if height >= 30.0 {
            let lines: Vec<(String, Color32, Arc<crate::framestats::Minute>)> =
                shown.iter().map(|(slot, p)| (tabs_fps::plain_name(&p.name).to_owned(), tabs_fps::COLORS[*slot], Arc::clone(&p.minute))).collect();
            tabs_fps::minute_plot(ui, "dashboard", cx.utc_offset, &lines, height, false);
        }
    });
}

// ---- GPU panels ------------------------------------------------------------

pub(crate) fn gpu_panel(ui: &mut Ui, rect: Rect, gpu: &GpuSample, index: usize, cx: &TabCtx) {
    let note = match &gpu.nvml {
        Some(n) => format!("{} · driver {} · CUDA {} · {}", gpu.vendor, n.driver, n.cuda, n.pstate.clone().unwrap_or_default()),
        None => format!("{} · {}", gpu.vendor, if cfg!(windows) { "Windows GPU scheduler counters" } else { "counters of the driver" }),
    };
    panel(ui, rect, &gpu.name.to_uppercase(), Some(&note), |ui| {
        // the row of rings shrinks with the tile so the captions under them stay inside it
        let ring = ((ui.available_width() - 40.0) / 4.0 - 8.0).clamp(52.0, 72.0)
            .min((ui.available_height() - 34.0).max(36.0));
        gpu_rings(ui, gpu, 300 + index, ring);
        let nv = gpu.nvml.as_ref();
        // engines: fit as many rows as the height allows, keeping room for the NVML lines
        let side_by_side = ui.available_width() >= 400.0;
        let reserved = match (nv.is_some(), side_by_side) {
            (true, true) => 96.0,
            (true, false) => 126.0,
            _ => 22.0,
        };
        let rows = (((ui.available_height() - reserved) / 26.0).floor() as usize).clamp(0, 6);
        if rows > 0 {
            if gpu.engines.is_empty() {
                ui.label(RichText::new("no engine activity").size(10.5).color(DIM()));
            }
            for (name, pct) in gpu.engines.iter().take(rows) {
                hbar(ui, &format!("engine {name}"), &format!("{pct:.1}%"), Some(pct / 100.0), engine_color(name));
            }
        }
        if let Some(n) = nv {
            let clk = |label: &str, cur: Option<u32>, max: Option<u32>, color: Color32| {
                let value = match (cur, max) {
                    (Some(c), Some(m)) => format!("{c} / {m} MHz"),
                    (Some(c), None) => format!("{c} MHz"),
                    _ => dash(),
                };
                let frac = match (cur, max) {
                    (Some(c), Some(m)) if m > 0 => Some(c as f32 / m as f32),
                    _ => None,
                };
                (value, frac, color, label.to_owned())
            };
            let clocks = [
                clk("graphics clock", n.clk_graphics, n.max_clk_graphics, CYAN),
                clk("memory clock", n.clk_mem, n.max_clk_mem, PURPLE),
            ];
            if side_by_side {
                ui.columns(2, |cols| {
                    for (col, (value, frac, color, label)) in cols.iter_mut().zip(&clocks) {
                        hbar(col, label, value, *frac, *color);
                    }
                });
            } else {
                for (value, frac, color, label) in &clocks {
                    hbar(ui, label, value, *frac, *color);
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("throttle").size(10.0).color(MUTED()));
                match &n.throttle {
                    Some(list) if list.is_empty() => tag(ui, "none — full boost", GREEN),
                    Some(list) => {
                        for (label, severity) in list {
                            tag(ui, label, match severity { 0 => MUTED(), 1 => AMBER, _ => RED });
                        }
                    }
                    None => tag(ui, "n/a", DIM()),
                }
                if let Some(v) = n.violation_power_pct {
                    if v >= 1.0 {
                        tag(ui, &format!("power-capped {v:.0}% of interval"), AMBER);
                    }
                }
                if let Some(v) = n.violation_thermal_pct {
                    if v >= 1.0 {
                        tag(ui, &format!("thermal-capped {v:.0}%"), RED);
                    }
                }
            });
            if ui.available_height() >= 14.0 {
            ui.add(egui::Label::new(
                RichText::new(format!(
                    "mem ctrl {}  ·  enc {} dec {}  ·  PCIe Gen{} x{}  RX {} TX {}  ·  fan {}  ·  {}",
                    opt_pct(n.mem_util),
                    opt_pct(n.enc_util),
                    opt_pct(n.dec_util),
                    n.pcie_gen.map(|g| g.to_string()).unwrap_or_else(dash),
                    n.pcie_width.map(|w| w.to_string()).unwrap_or_else(dash),
                    n.pcie_rx_kbs.map(|k| fmt_rate(k as f64 * 1024.0)).unwrap_or_else(dash),
                    n.pcie_tx_kbs.map(|k| fmt_rate(k as f64 * 1024.0)).unwrap_or_else(dash),
                    n.fan.map(|f| format!("{f}%")).unwrap_or_else(|| "n/a".to_owned()),
                    match (n.cuda_cores, n.clk_graphics) {
                        (Some(c), Some(clk)) => format!("{:.2} TFLOPS FP32 now", c as f64 * 2.0 * clk as f64 * 1e6 / 1e12),
                        _ => n.energy_mj.map(|mj| format!("{:.1} Wh", mj as f64 / 3_600_000.0)).unwrap_or_default(),
                    }
                ))
                .size(10.0)
                .color(DIM()),
            ).truncate());
            }
        } else {
            ui.label(
                RichText::new(format!(
                    "dedicated {} / {}  ·  shared {} / {}  ·  committed {}",
                    gpu.dedicated_used.map(fmt_bytes).unwrap_or_else(dash),
                    fmt_bytes(gpu.dedicated_total),
                    gpu.shared_used.map(fmt_bytes).unwrap_or_else(dash),
                    fmt_bytes(gpu.shared_total),
                    gpu.committed.map(fmt_bytes).unwrap_or_else(dash)
                ))
                .size(10.0)
                .color(DIM()),
            );
        }
        // whatever height is left: the last 90 s
        let g = index.to_string();
        let keys = [format!("gpu{g}.load"), format!("gpu{g}.vram"), format!("gpu{g}.temp"), format!("gpu{g}.power"), format!("gpu{g}.clock"), format!("gpu{g}.memctrl")];
        crate::tabs::fill_history(
            ui,
            cx,
            &[
                ("load", &keys[0], NV_GREEN, Some(100.0), "%", 0),
                ("VRAM", &keys[1], BLUE, None, " GiB", 2),
                ("temp", &keys[2], AMBER, Some(100.0), "°C", 0),
                ("power", &keys[3], ORANGE, None, " W", 1),
                ("clock", &keys[4], CYAN, None, " MHz", 0),
                ("mem ctrl", &keys[5], PURPLE, Some(100.0), "%", 0),
            ],
        );
    });
}

pub(crate) fn gpu_compact_panel(ui: &mut Ui, rect: Rect, gpu: &GpuSample, index: usize) {
    panel(ui, rect, &gpu.name.to_uppercase(), Some(&gpu.vendor), |ui| {
        let load = gpu_load(gpu);
        let (used, total) = gpu_vram(gpu);
        let temp = gpu_temp(gpu);
        ui.horizontal(|ui| {
            let size = 54.0;
            let f = load.map(|l| anim(ui, Id::new("dash_gpu_load").with(index), l / 100.0));
            ring_gauge(ui, size, f, CYAN, &opt_pct(load), "LOAD", "busiest engine");
            let frac = match (used, total) {
                (Some(u), t) if t > 0 => Some(u as f32 / t as f32),
                _ => None,
            };
            let f = frac.map(|f| anim(ui, Id::new("dash_gpu_mem").with(index), f));
            ring_gauge(
                ui,
                size,
                f,
                BLUE,
                &used.map(|u| format!("{:.1}G", u as f64 / GIB)).unwrap_or_else(dash),
                "MEMORY",
                if gpu.dedicated_total >= 512 << 20 { "dedicated" } else { "shared" },
            );
            let f = temp.map(|t| anim(ui, Id::new("dash_gpu_temp").with(index), t / 100.0));
            ring_gauge(ui, size, f, temp.map(|t| temp_color(t, 95.0)).unwrap_or(MUTED()), &temp.map(|t| format!("{t:.0}°")).unwrap_or_else(dash), "TEMP", "ACPI zone");
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (name, pct) in gpu.engines.iter().take(3) {
                    ui.horizontal(|ui| {
                        mini_bar(ui, pct / 100.0, engine_color(name), 50.0, 6.0);
                        ui.label(RichText::new(format!("{name} {pct:.0}%")).size(10.0).color(MUTED()));
                    });
                }
                if gpu.engines.is_empty() {
                    ui.label(RichText::new("idle").size(10.0).color(DIM()));
                }
                ui.label(RichText::new(format!("{} processes", gpu.procs.len())).size(10.0).color(DIM()));
            });
        });
    });
}

/// The heavy loads in their sheet: by processor, graphics and memory side by side, as many programs
/// as there is room for.
fn heavy_lists(ui: &mut Ui, snap: &Snapshot) {
    const PID: &str = "The number Windows gave the process.";
    const CPU: [Column; 4] = [
        words("By processor", 0.0, 0, ""),
        numbers("ID", 50.0, 2, PID),
        numbers("CPU", 58.0, 0, "Share of the whole processor, all cores together."),
        words("", 72.0, 1, ""),
    ];
    const GPU: [Column; 4] = [
        words("By graphics", 0.0, 0, ""),
        words("Engine", 74.0, 1, "The part of the graphics card it uses most."),
        numbers("GPU", 50.0, 0, "Load of that engine."),
        numbers("Memory", 72.0, 0, "Memory of the graphics card, and normal memory the card uses."),
    ];
    const RAM: [Column; 4] = [
        words("By memory", 0.0, 0, ""),
        numbers("ID", 50.0, 2, PID),
        numbers("Memory", 72.0, 0, "Memory that only this program uses."),
        words("", 72.0, 1, ""),
    ];
    const MOST: usize = 60;
    // names need room: a wide sheet
    flow_flex(ui, 1.0);
    let height = ui.available_height();
    let lines = (1..MOST).take_while(|n| Table::natural(*n, MOST, false) <= height).last().unwrap_or(1);
    let vram = |p: &ProcSample| p.gpu_dedicated + p.gpu_shared;
    let mut by_cpu: Vec<&ProcSample> = snap.processes.iter().collect();
    let mut by_ram = by_cpu.clone();
    let mut by_gpu: Vec<&ProcSample> = snap.processes.iter().filter(|p| p.gpu_pct > 0.0 || vram(p) > 0).collect();
    by_cpu.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct));
    by_ram.sort_by(|a, b| b.ws_private.cmp(&a.ws_private));
    by_gpu.sort_by(|a, b| b.gpu_pct.total_cmp(&a.gpu_pct).then(vram(b).cmp(&vram(a))));
    let total = snap.mem.total.max(1) as f64;
    fn table<'a>(salt: &'a str, columns: &'a [Column], height: f32) -> Table<'a> {
        Table { rest: 100.0, least: 240.0, ..Table::new(salt, columns, height) }
    }
    ui.spacing_mut().item_spacing.x = 16.0;
    ui.columns(3, |lists| {
        table("heavy_cpu", &CPU, height).show(&mut lists[0], by_cpu.len().min(lines), &mut |line, pen| {
            let p = by_cpu[line];
            pen.about(p.pid, false);
            pen.process(p.pid, &p.name, "");
            pen.number(&p.pid.to_string());
            pen.colored_number(&unless_zero((p.cpu_pct * 10.0).round() as f64, || format!("{:.1}%", p.cpu_pct)), BLUE);
            pen.bar(p.cpu_pct as f64 / 100.0, BLUE);
        });
        table("heavy_gpu", &GPU, height).show(&mut lists[1], by_gpu.len().min(lines), &mut |line, pen| {
            let p = by_gpu[line];
            pen.about(p.pid, false);
            pen.process(p.pid, &p.name, "");
            pen.text(&p.gpu_engine);
            pen.colored_number(&unless_zero(p.gpu_pct.round() as f64, || format!("{:.0}%", p.gpu_pct)), accent());
            pen.number(&fmt_bytes(vram(p)));
        });
        table("heavy_ram", &RAM, height).show(&mut lists[2], by_ram.len().min(lines), &mut |line, pen| {
            let p = by_ram[line];
            pen.about(p.pid, false);
            pen.process(p.pid, &p.name, "");
            pen.number(&p.pid.to_string());
            pen.colored_number(&fmt_bytes(p.ws_private), PURPLE);
            pen.bar(p.ws_private as f64 / total, PURPLE);
        });
    });
}

pub(crate) fn heavy_loads_panel(ui: &mut Ui, rect: Rect, snap: &Snapshot, top_n: usize) {
    panel(ui, rect, "HEAVY LOADS", Some(&format!("{} processes · the top by CPU / GPU / RAM", snap.processes.len())), |ui| {
        const HEAD: f32 = 17.0;
        const LINE: f32 = 22.0;
        if zoom::in_sheet() {
            heavy_lists(ui, snap);
            return;
        }
        let gpu_rows: Vec<(&GpuSample, &GpuProc)> = snap.gpus.iter().flat_map(|g| g.procs.iter().map(move |p| (g, p))).collect();
        let height = ui.available_height();
        let engines_too = height >= HEAD + top_n as f32 * LINE + 22.0 + gpu_rows.len() as f32 * 17.0;
        let lines = if engines_too { top_n } else { (((height - HEAD) / LINE).floor() as usize).max(1) };
        zoom::scroll(ui, "dash_heavy", height, |ui| {
            heavy_loads(ui, snap, lines);
            if engines_too && !gpu_rows.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("GPU PROCESSES").size(10.0).color(DIM()));
                egui::Grid::new("dash_gpu_procs").num_columns(5).striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
                    for (g, p) in gpu_rows {
                        ui.label(RichText::new(&p.name).size(11.0));
                        mono_colored(ui, &p.pid.to_string(), MUTED());
                        ui.label(RichText::new(format!("{} · {}", crate::tabs::short_gpu_name(&g.name), p.engine)).size(10.0).color(MUTED()));
                        mono_colored(ui, &format!("{:.0}%", p.pct), if p.pct >= 50.0 { accent() } else { TEXT() });
                        mono(ui, &fmt_mib(p.dedicated + p.shared));
                        ui.end_row();
                    }
                });
            }
        });
    });
}

// ---- CPU / memory / I/O ----------------------------------------------------

pub(crate) fn cpu_panel(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    let cpu = &cx.snap.cpu;
    let sys = &cx.snap.system;
    panel(ui, rect, &cx.info.cpu_name.to_uppercase(), Some(&format!("{} logical · {}", cx.info.logical_cpus, sys.uptime_s.map(|u| format!("up {}", fmt_duration(u))).unwrap_or_default())), |ui| {
        // the row of rings shrinks with the tile so the captions under them stay inside it
        // and the core bars under them keep a height that can be read
        let room = ui.available_height();
        let bars = if room >= 124.0 { 40.0 } else { 0.0 };
        let ring = ((ui.available_width() - 40.0) / 4.0 - 8.0).clamp(52.0, 70.0)
            .min((room - bars - 34.0).max(36.0));
        ui.columns(4, |cols| {
            cols[0].vertical_centered(|ui| {
                let f = cpu.load.map(|u| anim(ui, Id::new("dash_cpu_util"), u / 100.0));
                ring_gauge(ui, ring, f, BLUE, &opt_pct(cpu.load), "LOAD", &format!("kernel {}", opt_pct(cpu.privileged)));
            });
            cols[1].vertical_centered(|ui| {
                let f = cpu.perf_pct.map(|p| anim(ui, Id::new("dash_cpu_freq"), (p / 100.0).min(1.0)));
                ring_gauge(ui, ring, f, CYAN, &cpu.freq_mhz.map(|m| format!("{:.2}", m / 1000.0)).unwrap_or_else(dash), "GHz", &cpu.base_mhz.map(|b| format!("base {:.2}", b / 1000.0)).unwrap_or_default());
            });
            cols[2].vertical_centered(|ui| {
                let f = cpu.temp_c.map(|t| anim(ui, Id::new("dash_cpu_temp"), t / 100.0));
                ring_gauge(ui, ring, f, cpu.temp_c.map(|t| temp_color(t, 100.0)).unwrap_or(MUTED()), &cpu.temp_c.map(|t| format!("{t:.0}°C")).unwrap_or_else(dash), "TEMP", "ACPI CPU zone");
            });
            cols[3].vertical_centered(|ui| {
                let irq = match (cpu.interrupt, cpu.dpc) {
                    (Some(a), Some(b)) => Some(a + b),
                    (a, b) => a.or(b),
                };
                let f = irq.map(|v| anim(ui, Id::new("dash_cpu_irq"), (v / 20.0).min(1.0)));
                ring_gauge(ui, ring, f, irq.map(|v| if v >= 10.0 { RED } else { PURPLE }).unwrap_or(MUTED()), &opt_f(irq, 1, "%"), "IRQ + DPC", "driver latency");
            });
        });
        if !cpu.cores.is_empty() {
            core_grid(ui, &cpu.cores, 15.0, 54.0);
        }
        let items = vec![
            ("User / kernel".to_owned(), format!("{} / {}", opt_pct(cpu.user), opt_pct(cpu.privileged))),
            ("Context switches".to_owned(), sys.context_switches_ps.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("System calls".to_owned(), sys.syscalls_ps.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("Interrupts".to_owned(), cpu.interrupts_ps.map(|v| format!("{}/s", fmt_count(v as f64))).unwrap_or_else(dash)),
            ("Run queue".to_owned(), cpu.queue_len.map(|v| format!("{v:.0}")).unwrap_or_else(dash)),
            ("Processes / threads".to_owned(), format!("{} / {}", sys.processes.map(|v| format!("{v:.0}")).unwrap_or_else(dash), sys.threads.map(|v| format!("{v:.0}")).unwrap_or_else(dash))),
            ("Handles".to_owned(), sys.handles.map(|v| group_thousands(v as u64)).unwrap_or_else(dash)),
            ("C1 / C2 / C3".to_owned(), format!("{} / {} / {}", opt_pct(cpu.c1), opt_pct(cpu.c2), opt_pct(cpu.c3))),
        ];
        let rows = ((ui.available_height()) / 34.0).floor().clamp(0.0, 2.0) as usize;
        stat_grid(ui, "dash_cpu_stats", 4, &items[..(rows * 4).min(items.len())]);
        crate::tabs::fill_history(
            ui,
            cx,
            &[
                ("load", "cpu.util", BLUE, Some(100.0), "%", 0),
                ("clock", "cpu.freq", CYAN, None, " MHz", 0),
                ("temp", "cpu.temp", AMBER, Some(100.0), "°C", 0),
                ("kernel", "cpu.kernel", PURPLE, Some(100.0), "%", 0),
                ("IRQ + DPC", "cpu.interrupt", RED, None, "%", 1),
            ],
        );
    });
}

pub(crate) fn memory_panel(ui: &mut Ui, rect: Rect, snap: &Snapshot, cx: &TabCtx) {
    let mem = &snap.mem;
    panel(ui, rect, "MEMORY", Some(&format!("{} installed · page size {} B", fmt_gib(mem.total), mem.page_size)), |ui| {
        // the row of rings shrinks with the tile so the captions under them stay inside it
        let ring = ((ui.available_width() - 40.0) / 4.0 - 8.0).clamp(48.0, 62.0)
            .min((ui.available_height() - 34.0).max(36.0));
        let used_frac = (mem.total > 0).then(|| mem.used as f32 / mem.total as f32);
        let commit_frac = (mem.commit_limit > 0).then(|| mem.commit_total as f32 / mem.commit_limit as f32);
        ui.columns(4, |cols| {
            cols[0].vertical_centered(|ui| {
                let f = used_frac.map(|f| anim(ui, Id::new("dash_mem_used"), f));
                ring_gauge(ui, ring, f, used_frac.map(|f| if f > 0.9 { RED } else { BLUE }).unwrap_or(BLUE), &used_frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash), "IN USE", &fmt_gib(mem.used));
            });
            cols[1].vertical_centered(|ui| {
                let f = used_frac.map(|f| anim(ui, Id::new("dash_mem_avail"), 1.0 - f));
                ring_gauge(ui, ring, f, GREEN, &format!("{:.1}G", mem.available as f64 / GIB), "AVAILABLE", "incl. standby");
            });
            cols[2].vertical_centered(|ui| {
                let f = commit_frac.map(|f| anim(ui, Id::new("dash_mem_commit"), f));
                ring_gauge(ui, ring, f, PURPLE, &commit_frac.map(|f| format!("{:.0}%", f * 100.0)).unwrap_or_else(dash), "COMMIT", &format!("{:.1} / {:.1} G", mem.commit_total as f64 / GIB, mem.commit_limit as f64 / GIB));
            });
            cols[3].vertical_centered(|ui| {
                let hard = mem.hard_faults_ps;
                let f = hard.map(|h| anim(ui, Id::new("dash_mem_faults"), (h / 500.0).min(1.0)));
                ring_gauge(ui, ring, f, hard.map(|h| if h >= 200.0 { RED } else { AMBER }).unwrap_or(MUTED()), &hard.map(|h| format!("{h:.0}")).unwrap_or_else(dash), "HARD FAULTS/s", &mem.page_faults_ps.map(|p| format!("{} soft/s", fmt_count(p as f64))).unwrap_or_default());
            });
        });
        let standby = mem.standby_core.unwrap_or(0.0) + mem.standby_normal.unwrap_or(0.0) + mem.standby_reserve.unwrap_or(0.0);
        let modified = mem.modified.unwrap_or(0.0);
        let free = mem.free_zero.unwrap_or(0.0);
        let total = mem.total as f64;
        // composition bar + its caption need 30 pt; a two-row tile has none left after the rings
        if total > 0.0 && ui.available_height() >= 30.0 {
            let in_use = (total - standby - modified - free).max(0.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(bar, 3.0, TRACK());
            let mut x = bar.left();
            for (bytes, color) in [(in_use, BLUE), (modified, ORANGE), (standby, TEAL), (free, DIM())] {
                let w = (bytes / total) as f32 * bar.width();
                if w > 0.5 {
                    painter.rect_filled(Rect::from_min_size(pos2(x, bar.top()), vec2(w, bar.height())), 2.0, color);
                }
                x += w;
            }
            ui.label(
                RichText::new(format!(
                    "in use {}  ·  modified {}  ·  standby {}  ·  free {}  ·  kernel paged {} / nonpaged {}  ·  pagefile {}",
                    fmt_gib(in_use as u64),
                    fmt_bytes(modified as u64),
                    fmt_gib(standby as u64),
                    fmt_bytes(free as u64),
                    fmt_bytes(mem.kernel_paged),
                    fmt_bytes(mem.kernel_nonpaged),
                    opt_pct(mem.pagefile_pct)
                ))
                .size(10.0)
                .color(DIM()),
            );
        }
        crate::tabs::fill_history(
            ui,
            cx,
            &[
                ("in use", "mem.pct", BLUE, Some(100.0), "%", 0),
                ("commit", "mem.commit", PURPLE, None, " GiB", 1),
                ("hard faults", "mem.hard_faults", RED, None, "/s", 0),
            ],
        );
    });
}

/// One line of text that shrinks and then ends in "…" where it does not fit; the whole of it on hover.
fn dense_line(ui: &mut Ui, text: &str, color: Color32) {
    let (place, response) = ui.allocate_exact_size(vec2(ui.available_width(), DENSE), Sense::hover());
    let (shown, font) = fit_text(ui.painter(), text, 10.5, 9.0, place.width(), color);
    let cut = shown != text;
    ui.painter().text(place.left_center(), Align2::LEFT_CENTER, shown, font, color);
    if cut {
        response.on_hover_text(text);
    }
}

/// Pieces of text in their own colours behind each other, as many as fit.
fn dense_pieces(ui: &mut Ui, pieces: &[(String, Color32)], font: FontId) {
    let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), DENSE), Sense::hover());
    let mut x = place.left();
    for (text, color) in pieces {
        let galley = ui.painter().layout_no_wrap(text.clone(), font.clone(), *color);
        if x + galley.size().x > place.right() {
            break;
        }
        let width = galley.size().x;
        ui.painter().galley(pos2(x, place.center().y - galley.size().y / 2.0), galley, *color);
        x += width + 7.0;
    }
}

const DENSE: f32 = 14.5;

fn volume_color(used: Option<f32>) -> Color32 {
    used.map(|u| if u > 0.9 { RED } else { TEAL }).unwrap_or(TEAL)
}

fn volume_free(v: &VolumeSample) -> u64 {
    (v.free_mb.unwrap_or(0.0) * 1024.0 * 1024.0) as u64
}

/// Reads and writes, their latency and the operations per second of all drives together.
fn disk_words(total: Option<&DiskSample>) -> [String; 3] {
    let rate = |v: Option<f64>| v.map(fmt_rate).unwrap_or_else(dash);
    let latency = |v: Option<f32>| v.map(|l| format!("{l:.1} ms")).unwrap_or_else(dash);
    [
        format!("R {}   W {}", rate(total.and_then(|d| d.read_bps)), rate(total.and_then(|d| d.write_bps))),
        format!("latency R {} · W {}", latency(total.and_then(|d| d.read_latency_ms)), latency(total.and_then(|d| d.write_latency_ms))),
        format!(
            "IOPS {} · queue {}",
            total.map(|d| format!("{:.0}", d.reads_ps.unwrap_or(0.0) + d.writes_ps.unwrap_or(0.0))).unwrap_or_else(dash),
            total.and_then(|d| d.queue).map(|q| format!("{q:.2}")).unwrap_or_else(dash)
        ),
    ]
}

/// The low tile: everything in a few dense lines instead of rows of bars.
fn io_dense(cols: &mut [Ui], snap: &Snapshot, total: Option<&DiskSample>, nets: &[&NetSample], tcp: &str, height: f32) {
    for col in cols.iter_mut() {
        col.spacing_mut().item_spacing.y = 0.0;
    }
    let lines = |height: f32| (height / DENSE).floor() as usize;
    cols[0].horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let busy = total.and_then(|d| d.busy_pct.map(|b| b.min(100.0)));
        let frac = busy.map(|b| anim(ui, Id::new("dash_disk_busy"), b / 100.0)).unwrap_or(0.0);
        if height >= 44.0 {
            progress_ring(ui, height.min(64.0), frac, AMBER, &opt_pct(busy), "BUSY");
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let fit = lines(height);
            let volumes: Vec<(String, Color32)> = snap
                .volumes
                .iter()
                .map(|v| (format!("{} {:.1}", v.name.trim_end_matches('\\'), volume_free(v) as f64 / GIB), volume_color(v.free_pct.map(|p| 1.0 - p / 100.0))))
                .collect();
            // the free space is worth more than the queue where not everything fits
            let words = disk_words(total);
            let shown = fit.saturating_sub(if volumes.is_empty() { 0 } else { 1 }).min(words.len());
            for text in &words[..shown] {
                dense_line(ui, text, if text.starts_with('R') { TEXT() } else { MUTED() });
            }
            if fit > shown && !volumes.is_empty() {
                let mut pieces = vec![("free GiB".to_owned(), DIM())];
                pieces.extend(volumes);
                dense_pieces(ui, &pieces, FontId::proportional(10.5));
            }
        });
    });
    let ui = &mut cols[1];
    let fit = lines(height);
    let adapters = nets.len().min(fit / 2);
    for n in &nets[..adapters] {
        let link = n.bandwidth_bps.filter(|b| *b > 0.0);
        dense_line(ui, &format!("{}  ·  {}", n.name, link.map(fmt_link).unwrap_or_else(|| "link down".to_owned())), MUTED());
        dense_pieces(
            ui,
            &[
                (format!("▼ {}", fmt_bits_rate(n.rx_bps.unwrap_or(0.0))), GREEN),
                (format!("▲ {}", fmt_bits_rate(n.tx_bps.unwrap_or(0.0))), BLUE),
            ],
            FontId::monospace(10.5),
        );
    }
    if fit > adapters * 2 {
        dense_line(ui, tcp, DIM());
    }
}

pub(crate) fn io_panel(ui: &mut Ui, rect: Rect, snap: &Snapshot) {
    let total = snap.disks.iter().find(|d| d.name == "_Total");
    let physical: Vec<&DiskSample> = snap.disks.iter().filter(|d| d.name != "_Total").collect();
    let mut nets: Vec<&NetSample> = snap.nets.iter().collect();
    // busiest first; among idle interfaces the ones with a link come before "link down" ports
    let rank = |n: &NetSample| (n.rx_bps.unwrap_or(0.0) + n.tx_bps.unwrap_or(0.0), n.bandwidth_bps.unwrap_or(0.0) > 0.0);
    nets.sort_by(|a, b| rank(b).partial_cmp(&rank(a)).unwrap_or(std::cmp::Ordering::Equal));
    let sys = &snap.system;
    let count = |v: Option<f32>| v.map(|v| format!("{v:.0}")).unwrap_or_else(dash);
    let tcp = format!(
        "TCP {} v4 / {} v6 connections  ·  {} seg/s  ·  {} retrans/s",
        count(sys.tcp4_connections),
        count(sys.tcp6_connections),
        count(sys.tcp_segments_ps),
        sys.tcp_retransmits_ps.map(|v| format!("{v:.1}")).unwrap_or_else(dash)
    );
    panel(ui, rect, "STORAGE · NETWORK", None, |ui| {
        let h = ui.available_height();
        ui.columns(2, |cols| {
            if !zoom::in_sheet() && h < 110.0 {
                io_dense(cols, snap, total, &nets, &tcp, h);
                return;
            }
            zoom::scroll(&mut cols[0], "io_storage", h, |ui| {
                ui.horizontal(|ui| {
                    let busy = total.and_then(|d| d.busy_pct.map(|b| b.min(100.0)));
                    let f = busy.map(|b| anim(ui, Id::new("dash_disk_busy"), b / 100.0));
                    ring_gauge(ui, 54.0, f, AMBER, &opt_pct(busy), "DISK BUSY", "all disks");
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for (i, text) in disk_words(total).into_iter().enumerate() {
                            ui.label(RichText::new(text).size(if i == 0 { 11.0 } else { 10.5 }).color(if i == 0 { TEXT() } else { MUTED() }));
                        }
                    });
                });
                for d in physical.iter().take(if zoom::in_sheet() { usize::MAX } else { 2 }) {
                    if d.health.is_some() {
                        drive_health_row(ui, d);
                    }
                }
                for v in snap.volumes.iter() {
                    let used = v.free_pct.map(|p| 1.0 - p / 100.0);
                    hbar(ui, &v.name, &format!("{} free", fmt_bytes(volume_free(v))), used, volume_color(used));
                }
            });
            zoom::scroll(&mut cols[1], "io_network", h, |ui| {
                for n in nets.iter() {
                    let bw = n.bandwidth_bps.unwrap_or(0.0);
                    ui.label(RichText::new(format!("{}  ·  {}", n.name, if bw > 0.0 { fmt_link(bw) } else { "link down".to_owned() })).size(10.5).color(MUTED()));
                    let rx = n.rx_bps.unwrap_or(0.0);
                    let tx = n.tx_bps.unwrap_or(0.0);
                    hbar(ui, "receive", &fmt_bits_rate(rx), (bw > 0.0).then(|| (rx / bw) as f32), GREEN);
                    hbar(ui, "send", &fmt_bits_rate(tx), (bw > 0.0).then(|| (tx / bw) as f32), BLUE);
                }
                ui.label(RichText::new(&tcp).size(10.0).color(DIM()));
            });
        });
    });
}

/// Detailed network panel: download / upload, link quality, top apps.
pub(crate) fn network_panel(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    let snap = cx.snap;
    let rx: f64 = snap.nets.iter().filter_map(|n| n.rx_bps).sum();
    let tx: f64 = snap.nets.iter().filter_map(|n| n.tx_bps).sum();
    let active = snap
        .nets
        .iter()
        .max_by(|a, b| (a.rx_bps.unwrap_or(0.0) + a.tx_bps.unwrap_or(0.0)).partial_cmp(&(b.rx_bps.unwrap_or(0.0) + b.tx_bps.unwrap_or(0.0))).unwrap());
    let note = active
        .map(|n| format!("{} · link {}", n.name, n.bandwidth_bps.filter(|b| *b > 0.0).map(fmt_link).unwrap_or_else(|| "down".to_owned())))
        .unwrap_or_default();
    panel(ui, rect, "NETWORK", Some(&note), |ui| {
        if !zoom::in_sheet() && title_button(ui, crate::icons::Icon::Globe, "Network window", "Graphs, programs, connections and adapters in a window of their own") {
            crate::tabs::state_open_network(ui);
        }
        let recent = |key: &str| -> Vec<f32> {
            history::metric_index(key).map(|i| cx.shared.lock().map(|s| s.history.recent(i, 90)).unwrap_or_default()).unwrap_or_default()
        };
        let rx_hist = recent("net.rx");
        let tx_hist = recent("net.tx");
        let max = rx_hist.iter().chain(tx_hist.iter()).copied().filter(|v| v.is_finite()).fold(0.0f32, f32::max).max(1.0) * 1.1;
        let wide = ui.available_width() >= 430.0;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(118.0, 34.0), Sense::hover());
            ui.painter().text(pos2(r.left(), r.top() + 10.0), Align2::LEFT_CENTER, fmt_net_rate(rx), FontId::monospace(16.0), GREEN);
            ui.painter().text(pos2(r.left(), r.top() + 26.0), Align2::LEFT_CENTER, "DOWNLOAD", FontId::proportional(9.0), DIM());
            sparkline(ui, &rx_hist, max, GREEN, vec2(if wide { 110.0 } else { 70.0 }, 30.0), 90);
            ui.add_space(8.0);
            let (r, _) = ui.allocate_exact_size(vec2(118.0, 34.0), Sense::hover());
            ui.painter().text(pos2(r.left(), r.top() + 10.0), Align2::LEFT_CENTER, fmt_net_rate(tx), FontId::monospace(16.0), BLUE);
            ui.painter().text(pos2(r.left(), r.top() + 26.0), Align2::LEFT_CENTER, "UPLOAD", FontId::proportional(9.0), DIM());
            sparkline(ui, &tx_hist, max, BLUE, vec2(if wide { 110.0 } else { 70.0 }, 30.0), 90);
        });
        crate::tabs::link_quality(ui, cx, !wide);
        ui.add_space(2.0);
        crate::tabs::top_net_apps(ui, cx, 3, !wide);
        crate::tabs::fill_history(
            ui,
            cx,
            &[
                ("download", "net.rx", GREEN, None, " Mb/s", 2),
                ("upload", "net.tx", BLUE, None, " Mb/s", 2),
                ("packets", "net.packets", CYAN, None, "/s", 0),
            ],
        );
    });
}

// ---- right column ----------------------------------------------------------

pub fn severity_color(s: Severity) -> Color32 {
    match s {
        Severity::Crit => RED,
        Severity::Warn => AMBER,
        Severity::Info => BLUE,
    }
}

/// A finding in one line: level, title and as much of the explanation as fits; all of it on hover.
fn finding_line(ui: &mut Ui, f: &Finding) {
    let (place, response) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    let painter = ui.painter();
    let color = severity_color(f.severity);
    let level = painter.layout_no_wrap(f.severity.label().to_owned(), FontId::proportional(9.0), color);
    let pill = Rect::from_min_size(pos2(place.left(), place.center().y - 7.0), vec2(level.size().x + 10.0, 14.0));
    painter.rect_filled(pill, 4.0, color.gamma_multiply(0.16));
    painter.galley(pill.center() - level.size() / 2.0, level, color);
    let x = pill.right() + 6.0;
    let (title, font) = fit_text(painter, &f.title, 11.5, 9.5, place.right() - x, TEXT());
    let after = painter.text(pos2(x, place.center().y), Align2::LEFT_CENTER, title, font, TEXT()).right() + 8.0;
    if place.right() - after > 70.0 {
        let (detail, font) = fit_text(painter, &f.detail, 10.0, 10.0, place.right() - after, MUTED());
        painter.text(pos2(after, place.center().y), Align2::LEFT_CENTER, detail, font, MUTED());
    }
    response.on_hover_text(format!("{} · {}\n{}", f.area, f.title, f.detail));
}

pub(crate) fn diagnostics_panel(ui: &mut Ui, rect: Rect, findings: &[Finding]) {
    let crit = findings.iter().filter(|f| f.severity == Severity::Crit).count();
    let warn = findings.iter().filter(|f| f.severity == Severity::Warn).count();
    let info = findings.iter().filter(|f| f.severity == Severity::Info).count();
    panel(ui, rect, "DIAGNOSIS", Some(&format!("{crit} critical · {warn} warning · {info} info")), |ui| {
        if findings.is_empty() {
            ui.horizontal(|ui| {
                tag(ui, "ALL CLEAR", GREEN);
                ui.label(RichText::new("no rule fired on the current readings").size(11.0).color(MUTED()));
            });
            return;
        }
        let height = ui.available_height();
        // one line each where the full explanations would not all fit
        let lines = !zoom::in_sheet() && height < findings.len() as f32 * 48.0;
        zoom::scroll(ui, "dash_diag", height, |ui| {
            if lines {
                ui.spacing_mut().item_spacing.y = 2.0;
                for f in findings {
                    finding_line(ui, f);
                }
                return;
            }
            for f in findings {
                ui.horizontal(|ui| {
                    tag(ui, f.severity.label(), severity_color(f.severity));
                    ui.label(RichText::new(&f.title).size(11.5).strong());
                    ui.label(RichText::new(f.area).size(10.0).color(DIM()));
                });
                ui.add(egui::Label::new(RichText::new(&f.detail).size(10.0).color(MUTED())).wrap());
            }
        });
    });
}

/// The three loads over a stretch of time, read once a second and not for every frame.
struct Past {
    points: Vec<Vec<history::Point>>,
    lines: Vec<Line>,
}

fn past(cx: &TabCtx, range: f64) -> Past {
    let now = cx.snap.t_unix;
    let wanted = [
        ("GPU load", history::gpu_metric(0, 0), NV_GREEN),
        ("CPU load", history::metric_index("cpu.util"), BLUE),
        ("Memory in use", history::metric_index("mem.pct"), PURPLE),
    ];
    let mut past = Past { points: Vec::new(), lines: Vec::new() };
    let Ok(shared) = cx.shared.lock() else { return past };
    let level = shared.history.level_for_range(range);
    for (name, metric, color) in wanted {
        let Some(metric) = metric else { continue };
        let points = shared.history.series(metric, level, now - range, now);
        past.lines.push(Line::new(name, color, chart::averages(&points), "%").decimals(0));
        past.points.push(points);
    }
    past
}

pub(crate) fn history_panel(ui: &mut Ui, rect: Rect, cx: &TabCtx, state: &mut TabState) {
    const RANGES: &[(&str, f64)] = &[("5m", 300.0), ("15m", 900.0), ("1h", 3600.0), ("6h", 21600.0), ("24h", 86400.0)];
    panel(ui, rect, "HISTORY", None, |ui| {
        ui.horizontal(|ui| {
            for (i, (label, _)) in RANGES.iter().enumerate() {
                if ui.selectable_label(state.dash_range == i, RichText::new(*label).size(10.5)).clicked() {
                    state.dash_range = i;
                }
            }
            ui.label(RichText::new("hover for values").size(10.0).color(DIM()));
        });
        let range = RANGES[state.dash_range.min(RANGES.len() - 1)].1;
        let now = cx.snap.t_unix;
        let seconds = if range > 3600.0 { 5.0 } else { 1.0 };
        let past = kept(ui, &format!("dashboard history {range}"), seconds, || Arc::new(past(cx, range)));
        let count = past.lines.len().max(1) as f32;
        let gap = ui.spacing().item_spacing.y;
        // a line of text of 18 points above each graph
        let each = (ui.available_height() + gap) / count - 18.0 - 2.0 * gap;
        if each < 62.0 {
            // too low for a graph each: the three lines share one
            let plot = Plot {
                across: Across::Time { utc_offset: cx.utc_offset },
                height: ui.available_height(),
                range: Some((0.0, 100.0)),
                x_range: Some((now - range, now)),
                ..Default::default()
            };
            plot.show(ui, Id::new("dash_history"), &past.lines);
            return;
        }
        for (line, points) in past.lines.iter().zip(&past.points) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&line.name).size(10.5).color(MUTED()));
                let latest = points.iter().rev().find(|p| p.avg.is_finite()).map(|p| p.avg);
                ui.label(RichText::new(latest.map(|v| chart::format_value(v, line.unit, 0)).unwrap_or_else(dash)).size(10.5).monospace().color(line.color));
            });
            let style = ChartStyle { color: line.color, unit: line.unit, y_max: Some(100.0), height: each, decimals: 0, band: true, ..Default::default() };
            chart::time_chart(ui, Id::new("dash_chart").with(&line.name), points, range, now, cx.utc_offset, &style);
        }
    });
}

pub(crate) fn thermal_power_panel(ui: &mut Ui, rect: Rect, cx: &TabCtx) {
    let snap = cx.snap;
    let pw = &snap.power;
    let bs = &cx.info.battery;
    panel(ui, rect, "THERMAL · POWER", Some(&format!("{} zones", snap.thermal.len())), |ui| {
        if pw.battery_present && ui.available_height() >= 120.0 {
            battery_bar(ui, pw, snap.charge_limit(), vec2(ui.available_width(), 44.0));
        }
        let zones: Vec<&ThermalZone> = snap.thermal.iter().filter(|z| z.temp_c.is_some()).collect();
        let ncols = ((ui.available_width() + 8.0) / 176.0).floor().clamp(1.0, 4.0) as usize;
        let per_col = zones.len().div_ceil(ncols).max(1);
        // the footer (two lines) always stays visible; the zone list scrolls in what is left
        let footer_h = 34.0;
        let list_h = (ui.available_height() - footer_h).max(18.0);
        zoom::scroll(ui, "dash_thermal", list_h, |ui| {
            ui.columns(ncols, |cols| {
                for (i, z) in zones.iter().enumerate() {
                    let col = &mut cols[i / per_col];
                    let t = z.temp_c.unwrap_or(0.0);
                    col.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let (r, _) = ui.allocate_exact_size(vec2(64.0, 14.0), Sense::hover());
                        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, &z.friendly, FontId::proportional(10.0), MUTED());
                        mini_bar(ui, t / 100.0, temp_color(t, 95.0), 50.0, 6.0);
                        let (r, _) = ui.allocate_exact_size(vec2(48.0, 14.0), Sense::hover());
                        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, fmt_temp(t, 0), FontId::monospace(10.5), temp_color(t, 95.0));
                    });
                }
            });
        });
        let b = pw.battery.as_ref();
        let health = match (bs.full_charged_mwh, bs.designed_mwh) {
            (Some(f), Some(d)) if d > 0 => format!("health {:.0}%", f as f32 / d as f32 * 100.0),
            _ => String::new(),
        };
        ui.label(
            RichText::new(format!(
                "{}  ·  {}  ·  {}  ·  {} cycles",
                match pw.ac_online {
                    Some(true) => "AC",
                    Some(false) => "on battery",
                    None => "power ?",
                },
                b.and_then(|b| b.voltage_mv).map(|v| format!("{:.2} V", v as f32 / 1000.0)).unwrap_or_else(dash),
                health,
                bs.cycle_count.map(|c| c.to_string()).unwrap_or_else(dash)
            ))
            .size(10.5),
        );
        ui.label(
            RichText::new(format!(
                "{}  ·  plan {}  ·  GPU {}  ·  {}",
                if pw.overlay_mode.is_empty() { "power mode —".to_owned() } else { pw.overlay_mode.clone() },
                if pw.plan_name.is_empty() { dash() } else { pw.plan_name.clone() },
                pw.gpu_power_w.map(|g| format!("{g:.1} W")).unwrap_or_else(dash),
                if pw.energy_saver { "energy saver on" } else { "energy saver off" }
            ))
            .size(10.0)
            .color(DIM()),
        );
    });
}
