//! Rule-based fault diagnosis on top of the live snapshot. Every finding
//! quotes the numbers it was derived from; nothing here is a guess about
//! hardware that was not measured.

use crate::settings::Thresholds;
use crate::snapshot::*;
use crate::widgets::{fmt_bytes, fmt_duration, fmt_gib, group_thousands};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warn,
    Crit,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "INFO",
            Severity::Warn => "WARN",
            Severity::Crit => "CRIT",
        }
    }
}

/// Where there is more about a finding than its two sentences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum More {
    #[default]
    Nothing,
    /// The leak finder.
    Leaks,
    /// The note of a Pulse that has ended by itself.
    Fault,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub severity: Severity,
    pub area: &'static str,
    /// Never contains a reading: the same problem keeps its title, or it would be listed anew with
    /// every reading.
    pub title: String,
    pub detail: String,
    /// Seconds since it was last seen; 0 while it lasts.
    pub over_s: f32,
    pub more: More,
}

struct Rules {
    out: Vec<Finding>,
}

impl Rules {
    fn push(&mut self, severity: Severity, area: &'static str, title: impl Into<String>, detail: impl Into<String>) {
        self.out.push(Finding {
            severity,
            area,
            title: title.into(),
            detail: detail.into(),
            over_s: 0.0,
            more: More::Nothing,
        });
    }
}

pub fn diagnose(snap: &Snapshot, info: &StaticInfo, t: &Thresholds) -> Vec<Finding> {
    let mut r = Rules { out: Vec::new() };
    let cpu = &snap.cpu;
    let mem = &snap.mem;

    // ---- link quality (ICMP probe) ----
    for q in &snap.net_quality {
        if q.sent < 5 || q.error.is_some() {
            continue;
        }
        let where_ = if q.label == "gateway" { format!("to the gateway {}", q.target) } else { format!("to {}", q.target) };
        let loss = q.steady_loss_pct();
        if loss >= 10.0 {
            r.push(Severity::Crit, "Network", format!("Packets get lost {where_}"), format!("{loss:.0} % of them. ") + "Echo replies are missing: a bad Wi-Fi link, an overloaded router or an upstream outage. Gateway loss points at the local link, internet-only loss at the provider.");
        } else if loss >= 2.0 {
            r.push(Severity::Warn, "Network", format!("Packets get lost {where_}"), format!("{loss:.0} % of them. ") + "Several echo replies of the last two minutes are missing. Calls and games notice that first.");
        }
        if let Some(avg) = q.avg_ms {
            if avg >= 150.0 && q.label != "gateway" {
                r.push(Severity::Warn, "Network", format!("High latency {where_}"), format!("{avg:.0} ms on average. ") + "Round trips above 150 ms make interactive traffic (calls, remote sessions, games) feel laggy.");
            }
            if avg >= 20.0 && q.label == "gateway" {
                r.push(Severity::Warn, "Network", "Slow local link", format!("{avg:.0} ms to the gateway. ") + "The first hop should answer in a few ms; a slow gateway reply means Wi-Fi congestion or a weak signal.");
            }
        }
        if let Some(j) = q.jitter_ms {
            if j >= 30.0 {
                r.push(Severity::Warn, "Network", format!("Unsteady connection {where_}"), format!("The ping jumps by {j:.0} ms. ") + "Round-trip time varies a lot between consecutive probes: unstable link (Wi-Fi interference, congestion).");
            }
        }
    }

    // ---- GPU ----
    for gpu in &snap.gpus {
        let short = gpu.name.clone();
        if let Some(n) = &gpu.nvml {
            let util = n.gpu_util.unwrap_or(0) as f32;
            if let (Some(temp), Some(limit)) = (n.temp, n.temp_slowdown) {
                if temp + 3 >= limit {
                    r.push(Severity::Crit, "GPU", format!("{short}: at thermal slowdown"), format!("{temp} °C, and it slows down at {limit} °C. The clocks are being cut: look at airflow, dust and the fan."));
                } else if temp as f32 >= t.gpu_hot_c {
                    r.push(Severity::Warn, "GPU", format!("{short}: running hot"), format!("{temp} °C (slowdown at {limit} °C, warning threshold {:.0} °C).", t.gpu_hot_c));
                }
            }
            if let Some(list) = &n.throttle {
                for (label, severity) in list {
                    match *severity {
                        2 => r.push(Severity::Crit, "GPU", format!("{short}: hardware throttle, {label}"), format!("Driver reports {label}; clocks {}/{} MHz.", n.clk_graphics.unwrap_or(0), n.max_clk_graphics.unwrap_or(0))),
                        1 if util >= 60.0 => r.push(
                            Severity::Warn,
                            "GPU",
                            format!("{short}: power-limited"),
                            format!(
                                "{} at {:.1} W of the {:.0} W cap, clocks {}/{} MHz{}. This is the laptop power budget, not a fault, but it caps the speed of GPU jobs.",
                                label,
                                n.power_w.unwrap_or(0.0),
                                n.power_limit_w.unwrap_or(0.0),
                                n.clk_graphics.unwrap_or(0),
                                n.max_clk_graphics.unwrap_or(0),
                                n.violation_power_pct.map(|v| format!(" · power-capped {v:.0}% of the last interval")).unwrap_or_default()
                            ),
                        ),
                        _ => {}
                    }
                }
            }
            if let Some(v) = n.violation_thermal_pct {
                if v >= 5.0 {
                    r.push(Severity::Warn, "GPU", format!("{short}: held back by heat"), format!("The driver lowered the clocks because of the temperature for {v:.0} % of the time."));
                }
            }
            if let (Some(used), total) = (n.mem_used, n.mem_total) {
                if total > 0 {
                    let frac = used as f64 / total as f64;
                    if frac >= 0.97 {
                        r.push(Severity::Crit, "GPU", format!("{short}: VRAM full"), format!("{} of {} used ({:.0}%). CUDA will soon run out of memory: use a smaller batch or a smaller model.", fmt_gib(used), fmt_gib(total), frac * 100.0));
                    } else if frac >= t.gpu_vram_warn_pct as f64 / 100.0 {
                        r.push(Severity::Warn, "GPU", format!("{short}: VRAM nearly full"), format!("{} of {} used ({:.0}%).", fmt_gib(used), fmt_gib(total), frac * 100.0));
                    }
                }
            }
            let cuda_procs: Vec<&NvmlProc> = n.procs.iter().filter(|p| p.compute).collect();
            if !cuda_procs.is_empty() {
                let cpu_util = cpu.load.unwrap_or(0.0);
                if util < t.gpu_starved_util_pct && cpu_util >= 80.0 {
                    r.push(Severity::Warn, "GPU", format!("{short}: the GPU waits for the processor"), format!("CUDA process attached but kernels active only {util:.0}% while the CPU is at {cpu_util:.0}%. Loading and preparing the data is the bottleneck (more DataLoader workers, pinned memory, tokenise beforehand)."));
                } else if util < 25.0 {
                    let disk = snap.disks.iter().find(|d| d.name == "_Total");
                    let disk_busy = disk.and_then(|d| d.busy_pct).unwrap_or(0.0);
                    let hint = if disk_busy > 60.0 { "the drive is busy, the data does not come fast enough" } else { "waiting on host sync, small batches, or an idle session" };
                    r.push(Severity::Info, "GPU", format!("{short}: CUDA process idle-ish"), format!("Kernels active {util:.0}% with {} CUDA process(es); {hint}.", cuda_procs.len()));
                }
                if let Some(m) = n.mem_util {
                    if m >= 90 && util >= 85.0 {
                        r.push(Severity::Info, "GPU", format!("{short}: memory-bandwidth bound"), format!("Memory controller {m}% busy with kernels {util:.0}% active. Larger batches will not help; mixed precision and fused operations do."));
                    }
                }
            }
            if let (Some(g), Some(w), Some(mg), Some(mw)) = (n.pcie_gen, n.pcie_width, n.pcie_max_gen, n.pcie_max_width) {
                if (g < mg || w < mw) && util >= 50.0 {
                    r.push(Severity::Info, "GPU", format!("{short}: PCIe link below maximum"), format!("Running Gen{g} x{w} (max Gen{mg} x{mw}) under load. This is normal power saving, unless copies between memory and GPU dominate."));
                }
            }
            if let Some(v) = n.violation_reliability_pct {
                if v >= 1.0 {
                    r.push(Severity::Warn, "GPU", format!("{short}: reliability clock limit active"), format!("Reliability performance policy limited the clocks {v:.0}% of the time: the driver protects the chip."));
                }
            }
        } else if let Some(load) = gpu.load {
            if load >= 95.0 {
                r.push(Severity::Info, "GPU", format!("{short}: saturated"), format!("Busiest engine at {load:.0}%."));
            }
        }
    }

    // ---- CPU ----
    if let Some(u) = cpu.load {
        if u >= t.cpu_saturated_pct {
            let top = snap.processes.first().map(|p| format!(". Most of it: {} {:.0}%", p.name, p.cpu_pct)).unwrap_or_default();
            r.push(Severity::Warn, "CPU", "CPU saturated", format!("The cores are busy {u:.0}% of the time{top}."));
        }
    }
    if let (Some(irq), Some(dpc)) = (cpu.interrupt, cpu.dpc) {
        if irq + dpc >= t.cpu_irq_dpc_pct {
            r.push(Severity::Warn, "CPU", "High interrupt / DPC time", format!("Interrupt {irq:.1}% + DPC {dpc:.1}% of CPU time. A driver (network, audio, GPU) is misbehaving; LatencyMon shows which."));
        }
    }
    if let (Some(clock), Some(base), Some(load)) = (cpu.freq_mhz, cpu.base_mhz, cpu.load) {
        if load >= 50.0 && clock < 0.75 * base {
            let reasons = snap.thermal.iter().filter_map(|z| z.throttle_reasons).fold(0u32, |all, one| all | one as u32);
            let hot = cpu.temp_c.is_some_and(|c| c >= t.cpu_hot_c) || reasons & 1 != 0;
            let (severity, cause) = if hot {
                (Severity::Warn, "Heat is the reason: clean the fans and let air in from below.")
            } else if snap.power.ac_online == Some(false) {
                (Severity::Info, here!("On battery Windows saves power this way: plug the charger in for full speed."))
            } else if snap.power.energy_saver {
                (Severity::Warn, here!("Windows' energy saver is on and holds the clock down: switch it off for full speed."))
            } else {
                (Severity::Warn, "It is not hot, so this is a power limit: choose the \"Best performance\" power mode, use the original charger, and expect less while the graphics card draws from the same power budget.")
            };
            r.push(
                severity,
                "CPU",
                "The processor is held below its base clock",
                format!("{:.2} GHz, {:.0}% of the base clock. Busy {load:.0}% of the time, but at this clock it does the work of {:.0}%. {cause}", clock / 1000.0, clock / base * 100.0, load * clock / base),
            );
        }
    }
    if let Some(temp) = cpu.temp_c {
        if temp >= 95.0 {
            r.push(Severity::Crit, "CPU", "CPU thermal zone critical", format!("{temp:.0} °C."));
        } else if temp >= t.cpu_hot_c {
            r.push(Severity::Warn, "CPU", "CPU running hot", format!("{temp:.0} °C in the ACPI CPU zone (threshold {:.0} °C).", t.cpu_hot_c));
        }
    }
    for z in &snap.thermal {
        if let Some(p) = z.passive_limit {
            if p < 100.0 {
                r.push(Severity::Warn, "Thermal", format!("Passive cooling active on zone {}", z.name), format!("{} zone at {} with passive limit {p:.0}%. The firmware slows the PC down to cool it.", z.friendly, z.temp_c.map(|t| format!("{t:.0} °C")).unwrap_or_else(|| "?".to_owned())));
            }
        }
        if let Some(temp) = z.temp_c {
            if temp >= 100.0 {
                r.push(Severity::Crit, "Thermal", format!("Zone {} is extremely hot", z.name), format!("{}: {temp:.0} °C.", z.friendly));
            }
        }
    }
    if let Some(q) = cpu.queue_len {
        let cores = cpu.cores.len().max(1) as f32;
        if q > 2.0 * cores {
            r.push(Severity::Warn, "CPU", "Run queue backed up", format!("{q:.0} threads waiting for {cores:.0} logical processors."));
        }
    }

    // ---- memory ----
    if mem.total > 0 {
        let frac = mem.used as f64 / mem.total as f64;
        if mem.available < 1 << 30 {
            r.push(Severity::Crit, "Memory", "Physical memory exhausted", format!("Only {} available of {}.", fmt_bytes(mem.available), fmt_gib(mem.total)));
        } else if frac >= t.mem_warn_pct as f64 / 100.0 {
            r.push(Severity::Warn, "Memory", "Memory pressure", format!("{:.0}% in use ({} of {}).", frac * 100.0, fmt_gib(mem.used), fmt_gib(mem.total)));
        }
    }
    if mem.commit_limit > 0 {
        let frac = mem.commit_total as f64 / mem.commit_limit as f64;
        if frac >= t.commit_warn_pct as f64 / 100.0 {
            r.push(Severity::Warn, "Memory", "Commit charge near limit", format!("{} of {} promised to programs ({:.0}%). At 100 % programs fail: close some, or allow Windows a larger page file.", fmt_gib(mem.commit_total), fmt_gib(mem.commit_limit), frac * 100.0));
        }
    }
    if let Some(h) = mem.hard_faults_ps {
        if h >= t.hard_faults_ps {
            r.push(Severity::Warn, "Memory", "Heavy paging", format!("{h:.0} hard page faults/s: what the programs use does not fit into the memory."));
        }
    }
    for p in &snap.processes {
        if let Some(g) = p.private_growth {
            if g as f32 > t.leak_mb_per_10min * 1_048_576.0 && p.growth_span_s >= 120.0 {
                r.push(Severity::Info, "Memory", format!("{} is growing", p.name), format!("+{} private bytes in {} (now {}). Either a leak, or it is still loading.", fmt_bytes(g as u64), fmt_duration(p.growth_span_s as f64), fmt_bytes(p.private_bytes)));
            }
        }
        if p.handles >= 100_000 {
            let number = group_thousands(p.handles as u64);
            // process 4 is the kernel with its drivers
            let (title, detail) = if p.pid == 4 {
                ("A driver does not give its handles back".to_owned(), crate::words::here(format!("Windows itself holds {number} handles; a few thousand are normal. The leak finder shows which driver it is. A restart of the PC frees them. If the number climbs again afterwards, update the drivers, those of the graphics card, the network and any antivirus or anti-cheat first.")))
            } else {
                (format!("{} holds very many handles", p.name), format!("{number} of them; a few thousand are normal. It opens files or other things and does not close them. Restarting the program frees them."))
            };
            r.push(Severity::Warn, "Memory", title, detail);
            if let Some(finding) = r.out.last_mut() {
                finding.more = if crate::sources::kernel::AVAILABLE { More::Leaks } else { More::Nothing };
            }
        }
    }

    // ---- storage ----
    for d in &snap.disks {
        let label = if d.name == "_Total" { "all disks".to_owned() } else { format!("disk {}", d.name) };
        let latency = match (d.read_latency_ms, d.write_latency_ms) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if let Some(l) = latency {
            if l >= t.disk_latency_ms * 3.0 && d.name != "_Total" {
                r.push(Severity::Crit, "Storage", format!("{label}: very slow I/O"), format!("{l:.0} ms per request on average: a failing drive, a USB drive, or a full queue ({:.1}).", d.queue.unwrap_or(0.0)));
            } else if l >= t.disk_latency_ms && d.name != "_Total" {
                r.push(Severity::Warn, "Storage", format!("{label}: high latency"), format!("{l:.1} ms average request time, queue {:.1}.", d.queue.unwrap_or(0.0)));
            }
        }
        if let Some(h) = &d.health {
            if let Some(n) = &h.nvme {
                if n.critical_warning != 0 {
                    let mut flags = Vec::new();
                    if n.critical_warning & 1 != 0 {
                        flags.push("spare capacity below threshold");
                    }
                    if n.critical_warning & 2 != 0 {
                        flags.push("temperature over/under threshold");
                    }
                    if n.critical_warning & 4 != 0 {
                        flags.push("NVM subsystem reliability degraded");
                    }
                    if n.critical_warning & 8 != 0 {
                        flags.push("media in read-only mode");
                    }
                    if n.critical_warning & 16 != 0 {
                        flags.push("volatile backup failed");
                    }
                    r.push(Severity::Crit, "Storage", format!("{}: NVMe critical warning", h.model), flags.join(", "));
                }
                if n.media_errors > 0 {
                    r.push(Severity::Warn, "Storage", format!("{}: media errors", h.model), format!("{} errors that could not be corrected are in the log of the SSD. Back up, and watch whether the number grows.", n.media_errors));
                }
                if n.percentage_used as f32 >= t.ssd_wear_warn_pct {
                    r.push(Severity::Warn, "Storage", format!("{}: worn", h.model), format!("{}% of the rated life is used, {} written, {} power-on hours.", n.percentage_used, fmt_bytes(n.data_written_bytes.min(u64::MAX as u128) as u64), n.power_on_hours));
                }
                if n.available_spare <= n.spare_threshold.max(1) {
                    r.push(Severity::Crit, "Storage", format!("{}: spare blocks exhausted", h.model), format!("available spare {}% (threshold {}%).", n.available_spare, n.spare_threshold));
                }
            }
            if let (Some(temp), Some(w)) = (h.temperature_c, h.warning_temp_c) {
                if temp >= w {
                    r.push(Severity::Warn, "Storage", format!("{}: drive hot", h.model), format!("{temp:.0} °C (warning threshold {w:.0} °C)."));
                }
            } else if let Some(temp) = h.temperature_c {
                if temp >= 70.0 {
                    r.push(Severity::Warn, "Storage", format!("{}: drive hot", h.model), format!("{temp:.0} °C."));
                }
            }
        }
    }
    for v in &snap.volumes {
        if let Some(f) = v.free_pct {
            if f < t.volume_free_warn_pct / 2.0 {
                r.push(Severity::Crit, "Storage", format!("Volume {} almost full", v.name), format!("{f:.1}% free ({} MB).", v.free_mb.unwrap_or(0.0) as u64));
            } else if f < t.volume_free_warn_pct {
                r.push(Severity::Warn, "Storage", format!("Volume {} low on space", v.name), format!("{f:.1}% free."));
            }
        }
    }

    // ---- network ----
    for n in &snap.nets {
        let busy = n.rx_bps.unwrap_or(0.0) + n.tx_bps.unwrap_or(0.0);
        if let Some(bw) = n.bandwidth_bps.filter(|b| *b > 0.0) {
            let util = n.rx_bps.unwrap_or(0.0).max(n.tx_bps.unwrap_or(0.0)) / bw;
            if util >= 0.9 {
                r.push(Severity::Info, "Network", format!("{} saturated", n.name), format!("{:.0}% of link speed.", util * 100.0));
            }
        }
        if let Some(e) = n.errors_rx {
            if e > 0.0 && busy > 0.0 {
                r.push(Severity::Info, "Network", format!("{}: receive errors", n.name), format!("{e:.0} inbound packets with errors since the adapter came up."));
            }
        }
        if let Some(q) = n.out_queue {
            if q > 2.0 {
                r.push(Severity::Warn, "Network", format!("{}: packets pile up", n.name), format!("{q:.0} packets wait to be sent: the link is full or its driver hangs."));
            }
        }
    }
    if let (Some(seg), Some(re)) = (snap.system.tcp_segments_ps, snap.system.tcp_retransmits_ps) {
        if seg > 50.0 && re / seg >= 0.05 {
            r.push(Severity::Warn, "Network", "TCP retransmissions high", format!("{re:.1} of {seg:.0} segments/s sent again ({:.0}%): the connection loses data.", re / seg * 100.0));
        }
    }

    // ---- power ----
    let pw = &snap.power;
    if let Some(b) = &pw.battery {
        if b.critical {
            r.push(Severity::Crit, "Power", "Battery critical", "The battery driver reports critical charge.".to_owned());
        }
        if let Some(rate) = b.rate_mw {
            if rate < -45_000 {
                r.push(Severity::Info, "Power", "High system draw on battery", format!("{:.1} W. The battery will not last long, and the GPU runs with lower clocks on battery.", -rate as f32 / 1000.0));
            }
        }
        if let Some(temp) = b.temperature_c {
            if temp >= 45.0 {
                r.push(Severity::Warn, "Power", "Battery hot", format!("{temp:.0} °C."));
            }
        }
    }
    if let (Some(full), Some(design)) = (info.battery.full_charged_mwh, info.battery.designed_mwh) {
        if design > 0 {
            let health = full as f32 / design as f32;
            if health < t.battery_health_warn_pct / 100.0 {
                r.push(Severity::Warn, "Power", "Battery worn", format!("Full-charge capacity {:.1} Wh is {:.0}% of the {:.1} Wh design ({} cycles).", full as f32 / 1000.0, health * 100.0, design as f32 / 1000.0, info.battery.cycle_count.unwrap_or(0)));
            }
        }
    }
    if pw.energy_saver && pw.ac_online == Some(true) {
        let (severity, mode) = match pw.mode_chosen {
            chosen @ ("Best performance" | "Balanced") => (Severity::Warn, format!("the power mode you chose ({chosen})")),
            _ => (Severity::Info, "your power mode".to_owned()),
        };
        r.push(
            severity,
            "Power",
            "Energy saver is on while plugged in",
            crate::words::here(format!("Windows holds the processor back, and {mode} has no effect. Switch it off: Settings > System > Power & battery > Energy saver.")),
        );
    }
    if pw.ac_online == Some(false) {
        if let Some(gpu) = snap.gpus.iter().find(|g| g.nvml.is_some()) {
            if gpu.nvml.as_ref().and_then(|n| n.gpu_util).unwrap_or(0) >= 50 {
                r.push(Severity::Info, "Power", "GPU workload on battery", "Plug in: on battery the GPU power limit and clocks are reduced.".to_owned());
            }
        }
    }

    // ---- frame rate ----
    if let Some(top) = snap.fps.processes.iter().find(|p| !p.compositor && p.steady() && p.paused.is_none()) {
        let (name, minute) = (&top.name, &top.minute);
        let gpu_load = snap.gpus.first().and_then(|g| g.nvml.as_ref().and_then(|n| n.gpu_util.map(|u| u as f32)).or(g.load)).unwrap_or(0.0);
        let cpu_util = cpu.load.unwrap_or(0.0);
        if minute.stutters >= t.fps_stutters {
            r.push(
                Severity::Warn,
                "FPS",
                format!("{name}: stuttering"),
                format!(
                    "{} frames of the last minute came late, the slowest took {:.0} ms instead of {:.1} ms. Usual causes: other programs at work, shaders being built, full graphics memory.",
                    minute.stutters, minute.worst_ms, minute.median_ms
                ),
            );
        }
        if top.fps < 30.0 {
            if gpu_load >= 90.0 {
                r.push(Severity::Info, "FPS", format!("{name}: the graphics card is the limit"), format!("{:.0} fps, and the card is {gpu_load:.0} % busy. A lower resolution or lower settings give more frames.", top.fps));
            } else if cpu_util >= 75.0 {
                r.push(
                    Severity::Warn,
                    "FPS",
                    format!("{name}: the processor is the limit"),
                    format!("{:.0} fps. The graphics card is only {gpu_load:.0} % busy while the processor is at {cpu_util:.0} %. The game or another program keeps it busy.", top.fps),
                );
            }
        }
        if let Some(low) = top.low_1pct().filter(|low| *low < 500.0 / minute.median_ms.max(0.01) && top.fps >= 20.0) {
            r.push(Severity::Info, "FPS", format!("{name}: uneven frames"), format!("{:.0} fps now, but one frame in a hundred is slower than {low:.0} fps.", top.fps));
        }
    }

    // ---- system ----
    if let Some(up) = snap.system.uptime_s {
        if up >= 30.0 * 86_400.0 {
            r.push(Severity::Info, "System", "Long uptime", format!("Up {}. A restart tidies up the memory of Windows and its drivers and finishes waiting updates.", fmt_duration(up)));
        }
    }
    if crate::theme::drawn_by_cpu() {
        let words = "The graphics driver offers no OpenGL 2, so Pulse draws its windows with the processor and moves less. The newest driver from the maker of the graphics card brings it; over Remote Desktop it is often missing.";
        r.push(Severity::Info, "System", "Drawn without the graphics card", words);
    }
    if info.pending_reboot {
        r.push(Severity::Warn, "System", "Reboot pending", here!("Windows Update / servicing has staged changes that need a restart.").to_owned());
    }
    let recent_dumps: Vec<&(String, f64)> = info.minidumps.iter().filter(|(_, t)| snap.t_unix - t < 30.0 * 86_400.0).collect();
    if !recent_dumps.is_empty() {
        r.push(Severity::Warn, "System", format!("{} crash dump(s) in the last 30 days", recent_dumps.len()), format!("Latest: {} ({} ago) in %SystemRoot%\\Minidump. WinDbg (!analyze -v) finds the driver behind it.", recent_dumps[0].0, fmt_duration(snap.t_unix - recent_dumps[0].1)));
    } else if !info.minidumps.is_empty() {
        r.push(Severity::Info, "System", format!("{} older crash dump(s) on disk", info.minidumps.len()), format!("Latest {} ago.", fmt_duration(snap.t_unix - info.minidumps[0].1)));
    }
    if let Some(p) = snap.system.processes {
        if p >= 500.0 {
            r.push(Severity::Info, "System", "Many processes", format!("{p:.0} processes running."));
        }
    }

    r.out.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.area.cmp(b.area)));
    r.out
}
