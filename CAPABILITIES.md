# Pulse — full capabilities

Pulse is a lightweight Windows system-vitals monitor written in Rust (egui/OpenGL).
Every number it shows is read live from the operating system, the drivers or the
hardware itself; nothing is estimated or simulated. Where a platform does not
expose a value, Pulse says so ("not reported", "not metered", "n/a") instead of
inventing one.

Binary: `pulse.exe` (~5 MB, no installer). Data: `%LOCALAPPDATA%\Pulse\`
(`history.bin`, `settings.txt`).

---

## 1. Data sources (all real)

| Source | What it provides | Vendor / scope |
|---|---|---|
| Windows performance counters (PDH, English names) | CPU utility / performance / per-core, kernel/user/interrupt/DPC time, C-states, interrupts, DPC rate, context switches, system calls, run queue, processes/threads/handles, memory (standby, modified, free, pools, cache, page faults, hard faults), paging file, physical disk (busy, R/W rates, IOPS, latency, queue), logical disk free space, network interfaces (rates, link speed, packets, errors, discards, queue), TCP connections / segments / retransmits, **GPU Engine utilisation per process and adapter**, **GPU adapter / process memory**, ACPI thermal zones (temperature, passive limit, throttle reasons), energy meter | any CPU / GPU / disk / NIC |
| NVML (`nvml.dll`, same as `nvidia-smi`) | CUDA kernel load, memory-controller load, VRAM, temperature + slowdown / shutdown thresholds, power draw and enforced limit, graphics/SM/memory/video clocks and maxima, PCIe generation/width/throughput, encoder/decoder load, fan, P-state, throttle reasons, performance-policy violation time (power / thermal / board / low-utilisation / reliability), energy counter, per-process SM / memory / encoder / decoder utilisation and compute vs graphics context | NVIDIA |
| DXGI | Adapter identity (name, vendor, device IDs, LUID), dedicated / shared memory sizes, per-process memory budgets | any GPU |
| ETW real-time trace (opt-in, administrator) | DXGI / D3D9 / DxgKrnl **Present** events of every process → FPS, frame times, 1 % / 0.1 % lows, stutters — the PresentMon technique, no injection; the same session also carries the **kernel network provider**: every TCP / UDP send and receive with process, remote address and port → per-app bandwidth, long-term talker profiles and per-app endpoints | any DirectX / Vulkan / OpenGL app; any process that touches the network |
| ICMP echo (`IcmpSendEcho`, no administrator) | One probe per second to a configurable Internet target (default 1.1.1.1) and to the default gateway: last / average / min / max latency, jitter (mean change between replies), loss %, 30-probe and 15-minute histories | all |
| TCP / UDP tables (`GetExtendedTcpTable` / `UdpTable`, IPv4 + IPv6) | Every connection with owning process, local and remote address / port, state, LAN vs Internet classification, well-known service names, reverse-DNS host names (resolved in the background) | all |
| Adapter inventory (`GetAdaptersAddresses`) and WLAN API (loaded at run time) | Every adapter: type, operational state, MAC, IPv4 / IPv6 addresses, gateway, DNS, DHCP vs static, link speed; the Wi-Fi link: SSID, BSSID, signal %, receive / transmit rate, PHY (Wi-Fi 4 / 5 / 6 / 7), authentication and cipher | all (Wi-Fi where present) |
| Battery class driver (IOCTL) | Charge / discharge rate (= system draw on battery), voltage, remaining / full / design capacity, cycle count, chemistry, estimated time, temperature when exposed, device name and manufacturer | laptops |
| Win32 power APIs | AC / battery state, battery %, estimated life, battery saver, active power plan, Windows power-mode slider | all |
| Storage property IOCTLs | Drive model / serial / firmware / bus type, device temperature with warning & critical thresholds, **NVMe SMART / health log** (critical-warning flags, spare, wear %, data read/written, host commands, controller busy time, power cycles, power-on hours, unsafe shutdowns, media errors, error-log entries, time over temperature thresholds) | NVMe (SATA shows identity only) |
| GlobalMemoryStatusEx / GetPerformanceInfo | Physical memory, commit charge / limit / peak, system cache, kernel pools, page size, handle / process / thread counts | all |
| SMBIOS (firmware tables) | BIOS vendor / version / date, system and mainboard model, processor socket / model / cores / threads / max & current speed, every memory module (size, type DDR3/4/5/LPDDR, form factor, speed, configured speed, voltage, manufacturer, part number) | all |
| Registry | OS edition / version / build, CPU name, Windows light/dark theme, pending-reboot markers | all |
| File system | Crash dumps in `%SystemRoot%\Minidump`, `MEMORY.DMP` | all |
| Measured benchmark | CPU FP32 FLOPS from a real AVX2/FMA loop on every logical core (1 s) | x86-64 |
| CPUID + processor topology | Vendor, brand, family / model / stepping, every instruction-set flag (SSE … AVX2, FMA3, AVX-512 variants, AMX, AES, SHA, BMI, VT-x / AMD-V), hypervisor flag, address bits, reported base / max / bus clocks; cores, threads, SMT, performance / efficient core classes, packages, NUMA nodes, every cache level with size, count, ways, line size and sharing | any x86-64 CPU |
| SMBIOS (extended) | Processor socket, family code, voltage, external clock, characteristics; cache table (type 7); memory array (slots, maximum capacity, error correction); per module: rated and configured MT/s, data / total bus width (ECC), ranks, serial, min / max / configured voltage, technology | all |
| PCI device properties | PCIe link generation and lane count (current and maximum) of every PCI device, matched to graphics adapters and to the NVMe controller behind each drive | all |
| NVMe Identify (controller + namespace) | NVMe version, namespaces, total capacity, maximum transfer per command, sector size, volatile write cache, every power state with its maximum power and entry / exit latency, warning / critical temperatures | NVMe |

Sampling tiers keep it light: every tick (CPU, memory, disks, NICs, GPU adapter
memory, NVML), every ≥ 2 s (per-process counters, GPU engines, GPU process
memory, NVML process lists), every ≥ 10 s (thermal zones, volumes, TCP, NIC
statistics), every 30 s (drive health), every 4th tick (NVML PCIe throughput).

---

## 2. Views

### Overview chips (every mode)
CPU · Memory · one chip per GPU · FPS · Power · Disk · Network — big value,
two detail lines, 90 s sparkline, animated fill bar. The network chip shows
download and upload side by side (▼ / ▲, both sparklines on one scale) plus the
ping. Chips adapt their rows to the tile height, so a one-row dashboard tile
never cuts text; the full detail stays in the tooltip. Chip selection is
configurable ("custom widget"). Default layouts only include a second-GPU chip
on machines that have two adapters.

### Tabs (widget mode)
* **Overview** — GPU rings per adapter (load, VRAM, temperature, power, and
  for NVIDIA an **FP32 TFLOPS gauge**: throughput at the current clock, peak at
  boost, utilised share = clock × SM load — derived from measured clock and
  load, not a synthetic benchmark),
  component cards, energy/activity flow, CPU + memory rings with per-core
  grid, last-90-seconds strip, heavy loads (top CPU / GPU / RAM processes),
  drive health rings.
* **Diagnosis** — rule findings with evidence (see §4) plus on-disk evidence
  (pending reboot, crash dumps).
* **FPS** — capture controls, presenting-process table (FPS, avg, 1 % low,
  0.1 % low, worst frame, stutters, API), frame-time bar chart with 30/60/120/240
  fps guides and hover readout.
* **GPU** — per adapter: identity, rings, Windows engine utilisation list,
  memory (dedicated / shared / committed / budgets / NVML VRAM), clocks vs max,
  NVML details (NVENC/NVDEC, fan, PCIe link & throughput, energy, thermal
  thresholds, architecture, CUDA cores, bus width, VBIOS, PCI bus, FP32 TFLOPS
  now / boost), throttle & violation tags, processes on the GPU (engine, %,
  dedicated / shared memory, NVML SM % and CUDA/3D type).
* **CPU** — utility / GHz / temperature / kernel rings, per-core bars and
  per-core frequency, time breakdown (user, privileged, interrupt, DPC,
  C-states), rates (interrupts, DPC, context switches, syscalls, exceptions),
  run queue, process / thread / handle counts, uptime, FLOPS card (theoretical
  + measured), SMBIOS processor data, thermal zones.
* **Memory** — in-use / available / commit / pagefile rings, composition bar
  (in use · modified · standby · free), details (commit peak, cache, kernel
  pools, system code / drivers, standby priorities, page faults, hard faults,
  page reads/writes, page size), memory modules table.
* **Storage** — per physical disk busy ring + throughput / IOPS / latency /
  queue, drive health block (temperature, SMART), volumes free-space bars,
  system file I/O.
* **Network** — SPEED (download / upload of all interfaces, 90 s), LINK
  QUALITY (ping / jitter / loss to the Internet target and to the gateway with
  min / avg / max and sparklines), APPS USING BANDWIDTH (top down / top up,
  needs the administrator capture; rates are a 3 s average, a row stays 15 s
  after its traffic stops and the order only changes when a lower row clearly
  overtakes, so the list does not flicker), ADAPTERS (state, addresses, gateway, DNS,
  DHCP, link, Wi-Fi line), then per interface receive/send bars vs link speed,
  packets, errors, discards, output queue; TCP connections / segments /
  retransmits. A button opens the **network window**.
* **FPS** — a *Monitor* selector (Auto — busiest app, every presenting app, or
  a typed process name) decides which window the FPS chip, panel, overlay and
  tab follow; display mode (resolution @ Hz) is shown next to it.
* **Power** — EV-style animated battery bar, battery % / rate / health / GPU
  power rings, voltage, capacity, estimated time, temperature, cycles,
  chemistry, device, power plan & power mode, battery saver, energy meter,
  per-GPU draw vs limit with throttle tags, thermal zones.
* **Processes** — sortable (CPU, GPU, memory, I/O, name) and filterable table:
  CPU %, GPU % + engine, private bytes, GPU memory, I/O rate, threads,
  handles, private-bytes growth over 10 min (leak detection), uptime.
* **History 24h** — every metric at 1 s / 10 s / 60 s resolution with min /
  avg / max per slot, ranges 5 min … 24 h, groups (CPU, Memory, GPU, Storage,
  Network, Power, Thermal, System, FPS), hover crosshair with exact values,
  min/max band, persisted to disk every minute.
* **System** — OS, host, uptime, boot time, SMBIOS hardware, graphics
  adapters (DXGI + NVML identity), battery statics, data sources, app info.
* **Raw** — every live counter path and value (thousands), filterable; only
  collected while the tab is open.
* **Settings** — see §3.

### Widget window (▦ in the title bar) — your own layout, any shape
A separate window you switch on and off from the main window's title bar
(like the overlay): it shows your own tile layout, keeps running while the
main window is minimised, is dragged by its strip and resized by its corner,
remembers its size and position, and has its own pencil button to arrange the
layout in place. The same layout can also be shown as the main window
("board" mode, Settings › General › Switch now). Editing: **＋ add tile** (26 kinds: every overview chip, GPU panel, second GPU,
CPU panel, CPU cores, memory, storage · network, drive health, FPS, heavy
loads, diagnosis, history charts, thermal · power, energy flow, component
cards, battery bar, clock · date, system · uptime), **drag** a tile to move it,
**drag its corner** to resize in cell steps, **✕** removes it. Tiles snap to
the grid, overlapping tiles are pushed down and the layout floats back up
(auto-arrange), so it re-flows when you reshape the window — shape presets
*landscape · portrait · bar* resize the window and load a matching layout, and
the cell size is adjustable (56–140 pt). The layout, window size and position
are saved.

### Network window — plots, talkers, endpoints, connections
Opened from the Network tab button, the dashboard panel's button, a
double-click on the network panel or the network chip (any mode, including the
maximised dashboard), or `--network`. Its own window with: totals and link quality in the header, an **Export
CSV** button; **ADAPTERS** (every adapter + the Wi-Fi link); **TRAFFIC** plots
(download / upload, packets, TCP connections, ping and gateway ping, ranges
5 min … 24 h from the history, plus the 15-minute probe history); **WHO IS
TALKING, AND HOW OFTEN** — every process seen on the network since Pulse
started, with current up / down, totals, upload share, how often it transmits
and how regular those bursts are, last upload, Internet endpoint count, where
the program runs from (Windows / Program Files / AppData / TEMP / removable)
and a pattern tag: CONTINUOUS UPLOAD, BEACON (regular periodic uploads — the
spyware / telemetry signature), CONTINUOUS DOWNLOAD, BURSTY, ACTIVE, QUIET
(hover a tag for what it means and the thresholds behind it). Totals count
since Pulse started and live only in memory — nothing is stored on disk;
loopback traffic between programs on this PC (Pulse's own loopback benchmark,
local servers) is not counted, since it never leaves the machine;
click or double-click a row → **WHERE <app> SENDS TO AND RECEIVES FROM**: the
program path, every remote endpoint with port · service, host name (reverse
DNS), protocol, state, bytes sent / received, LAN or INTERNET; and
**CONNECTIONS** — the whole TCP / UDP table with filter, Internet-only and
established-only switches. Connections, adapters and ping work without
administrator; per-app bytes and the talker profiles need the administrator
capture (same ETW session as the FPS capture).

### Benchmarks tab — real, bounded, non-destructive
Six sections with a Run button each, *Run everything* and a *Run…* picker for
any set of sections; every test runs on its own thread while the window keeps
animating (progress ring, live counter, live sparkline of the measured rate),
results grow into animated bars with a marker for the previous run, and
everything is saved to `benchmarks.txt` in the data folder.

Under the Run buttons every section lists its individual tests as tick marks
(32 tests: π digits, FMA peak, ray tracer, rasterizer, AI kernels, prime
sieve, parallel sort, video and audio encode; memory bandwidth and latency;
sequential and random storage; eleven GPU workloads; gateway ping, TCP connect,
DNS resolver and loopback; DNS lookups, ping, download and upload). Hovering a
tick explains the test; the row shows how many are selected and a time
estimate from the current settings. A section runs only its ticked tests and
keeps the earlier numbers of the others, so one test can be repeated on its
own. The selection is saved with the settings.

The two network sections have an *adapter* picker. *Automatic* lets Windows
choose the route and uses WinHTTP (HTTPS, proxy-aware). A named adapter binds
every socket to that adapter's IPv4 address: the ICMP echoes leave from it
(`IcmpSendEcho2Ex`), the DNS queries go to that adapter's own resolver from
its address, the TCP connect to its gateway is bound to it, and the speed test
runs as plain HTTP/1.1 to the same Cloudflare endpoint on bound sockets
(Windows' strong-host routing keeps bound traffic on that interface, and an
adapter without a route reports *unreachable network* instead of silently
using another one). The result cards say which route and protocol produced
the numbers. The Windows HTTP stack itself cannot be pinned to one adapter,
which is why the per-adapter speed test is HTTP rather than HTTPS.

* **CPU** — hexadecimal digits of π computed one by one with the
  Bailey–Borwein–Plouffe digit-extraction formula, first on one thread, then
  on every thread, for 10 / 30 / 60 s each: digits produced (scrolling ticker),
  series-term rate (the linear score, since later digits cost more terms),
  scaling factor, a self-check against the known expansion, plus FP32 FMA
  GFLOPS of one core and of all cores. Then the workload cards, all plain
  multi-threaded Rust on every thread (2–3 s each):
  * *Rendering* — a Whitted ray tracer (spheres, checker floor, shadows,
    reflections, 4 samples per pixel at 480×270): M rays/s and fps;
  * *3D* — a software rasterizer (25 600-triangle torus, z-buffer, Gouraud
    shading at 640×360): M triangles/s and fps. Both renderers hand their
    frames to the **WHAT THE CPU IS DRAWING** card live and keep a thumbnail;
  * *AI workload* — FP32 SGEMM 512³, a 3×3 convolution layer (32→32 channels,
    96×96) and an MLP forward pass (784→256→10, batch 64): GFLOPS, GFLOPS,
    inferences/s, with the SGEMM's share of the FMA peak;
  * *Mathematics* — π above plus an odd-only sieve of Eratosthenes to 10⁸ on
    one thread (M numbers/s, checked against the known 5 761 455 primes);
  * *Parallel compute* — 16 M 32-bit keys sorted on one thread and with a
    parallel chunk sort + parallel merges (M keys/s, scaling, result compared);
  * *Video encoding* — the transform stage of an intra-frame encoder on
    1920×1080 frames: RGB → YUV 4:2:0, 8×8 DCT, JPEG quantisation (fps,
    Mpix/s);
  * *Audio encoding* — the analysis stage of a transform coder on 48 kHz
    stereo: Hann-windowed 2048-point FFTs and band bit allocation (× realtime
    on one thread and on all threads).
  These are compute stages written in Rust, comparable between machines; they
  are not the speed of a particular codec or framework.
* **Memory** — streaming read / write / copy bandwidth on every thread and on
  one thread (24 MiB per thread, 128 MiB single), compared with the bus ceiling
  (MT/s × bus width × channels), and a latency ladder: dependent pointer chase
  over 16 KiB (L1), 256 KiB (L2), 4 MiB (L3), 32 MiB and 512 MiB (DRAM + TLB).
* **Storage** — on the chosen fixed volume: a 50 MB file written and read in
  1 MiB blocks with the Windows cache bypassed (no buffering + write-through),
  then one second each of random 4 KiB reads and writes at queue depth 1 (IOPS
  and latency). The file lives in `<volume>\Pulse-bench\`, is created
  delete-on-close and the folder is removed afterwards; the result is set
  against the drive's PCIe link ceiling.
* **GPU** — every adapter in turn through its own Direct3D 11 device (GPU time
  from timestamp queries): FP32 FMA peak of the shader cores, FP32 and FP16
  2048×2048 tiled matrix multiplies (the AI load), 6 000 lit, textured,
  instanced cubes at 1920×1080 with four lights (game load: fps, Mtri/s), a
  ray-marched scene with soft shadows and ambient occlusion (render load: fps,
  Gsamples/s), 24 alpha-blended full-screen layers (fill rate) and a 128 MiB
  device-to-device copy (VRAM bandwidth). The card notes when other work kept
  the GPU busy during the run (training does). A second card per adapter holds
  the compute workloads: *mathematics* — FP64 dependent chains (GFLOPS, or
  "not supported" when the driver has no doubles); *parallel compute* — an
  all-pairs N-body step on 16 384 bodies through shared-memory tiles (GFLOPS,
  G interactions/s) and a shared-memory tree reduction of 16 M values (GB/s,
  G values/s); *AI* — a 3×3 convolution layer, 64→64 channels over 128×128
  (GFLOPS); *video* — 8×8 DCT + quantisation of every block of 1080p frames on
  the shader cores (frames/s; the transform stage, not the NVENC / AMF /
  QuickSync hardware encoder). **WHAT THE GPU IS DRAWING** shows the live
  frame of the game, render and fill tests while they run and keeps thumbnails
  (`Pulse-data\benchmarks\*.png`).
* **Local network** — 40 ICMP echoes to the default gateway every 100 ms
  (min / avg / max / jitter / loss on gauges), TCP connect time to the gateway,
  a raw DNS query to the configured resolver, the TCP stack over loopback, the
  adapter and its link speed — on a GATEWAY card, a TCP · DNS · LOOPBACK card
  with a plain-language verdict, a LIVE LINK card (download / upload now,
  gateway probe, packets, TCP connections) and the adapters card.
* **Internet** — DNS lookups, 20 echoes to 1.1.1.1, then HTTPS through the
  Windows HTTP stack (WinHTTP) to Cloudflare's speed-test endpoint: first-byte
  time, 8 s of download on 4 streams, 8 s of upload on 2 streams (25 MB
  requests repeated). Cards: INTERNET SPEED (speedometer gauges, bars with the
  previous run, the share of the adapter's link the download used), LATENCY ·
  DNS · FIRST BYTE (with a verdict for calls and games), LIVE NETWORK ACTIVITY
  (what the line is doing right now) and HOW THE INTERNET TEST WORKS.

Settings › Benchmarks: π seconds, GPU seconds per test, storage file size,
Internet seconds and streams, worker threads, the volume. Command line:
`--bench cpu,ram,storage,gpu,lan,web | all`, `--pi-seconds N`,
`--bench-view <section>`.

### Clean tab — disk cleaner, scan first, you decide
A read-only scan on its own thread lists nine categories with sizes, file counts
and the folders behind them: temporary files (user and system temp, older than an
hour), browser caches (Edge, Chrome, Brave, Vivaldi, Opera profiles, Firefox),
app caches (Discord, Teams, Slack, VS Code, Zoom, OBS, Spotify, pip, npm, Yarn,
Windows Internet cache, thumbnails, Office web add-ins, Adobe media cache),
shader caches (NVIDIA DX / GL / OptiX, Intel, AMD, D3DSCache, DirectX), crash
dumps and error reports (CrashDumps, WER archives and queues, Minidump,
LiveKernelReports, MEMORY.DMP), Windows leftovers (SoftwareDistribution
downloads, Delivery Optimization cache, CBS / DISM / Windows Update logs,
Downloaded Program Files, Windows.old, $WINDOWS.~BT), the Recycle Bin of all
drives, installers and archives in Downloads older than 30 days (per file), and
duplicate files in Documents, Pictures, Videos, Music, Desktop and Downloads
(≥ 1 MiB, same size, same 1 MiB head, same full content; grouped, with "tick all
but the oldest / newest copy"). Each category carries a risk tag (safe · careful ·
review each file) and a tick; the safe ones are ticked by default, Windows
leftovers are not.

Clean shows a confirmation with the exact list, then runs with a live progress
band, bytes freed and files handled; the drive ring animates with a radar sweep
while it works. Safety rules: only files inside the listed folders, never a
junction or symlink, never a file modified in the last ten minutes or changed
since the scan, in-use files are skipped and counted, caches are deleted for
good, installers and duplicates go to the Recycle Bin (undo in Explorer), empty
cache sub-folders are removed but the roots stay, Pulse's own data is excluded.
Folders under `C:\Windows` / `ProgramData` are counted but need administrator
rights to clean - the card says so and offers the relaunch. A Windows-tools card
starts `defrag C: /O` (TRIM / optimize, elevated), `DISM /StartComponentCleanup`
(elevated), Disk Cleanup and Storage Sense.

### Specification cards (CPU-Z style)
On the Benchmarks sections and at the end of the System tab: PROCESSOR
(brand, vendor, family / model / stepping, signature, cores / threads / SMT /
core classes, packages, NUMA, socket, clocks, voltage, address bits,
characteristics, every instruction-set flag), CACHES (every level with size,
count, ways, line, sharing, plus the firmware's view), MEMORY (installed,
channels, slots, type, bus width, ECC, rated MT/s with the DRAM clock,
configured MT/s, bus ceiling, maximum capacity, error correction, and per
module: slot, size, type, rated / configured speed, ranks and widths, voltages,
manufacturer · part, serial), DRIVES (model, bus, firmware, serial, PCIe link
and its ceiling, NVMe version / namespaces / capacity / transfer size / sector
/ write cache / power states / thermal limits, SMART health, temperature) and
GRAPHICS (vendor and IDs, memory, PCIe link, driver, silicon, maximum clocks,
power limit).

### Full-screen dashboard (F11) — editable too
The same tile engine on a 12-column grid sized from the screen, under a tab
bar: *Dashboard* is the grid, every other tab (Overview … Benchmarks, System,
Raw, Settings) opens at full size in the same window and Esc returns to the
grid. It never scrolls as a whole: extra rows shrink the cells, and only panels with more
content than their size (heavy loads, diagnosis, thermal zones, storage ·
network columns, drive health) scroll inside. The detail tabs use the same
rule: their cards are laid out from explicit rectangles (so nothing can overlap
or run into a neighbouring column), the column count is the fewest in which
the measured cards still fit at their natural height (so four tall cards go
two per column instead of one stretched card per column; a count that turns
out to overflow is not tried again until the window or the cards change),
the measured card heights are scaled so every column fills the screen exactly,
flexible cards (live history rows, the top-consumer lists, charts) take the
spare height, and a card with more content than its slot scrolls inside the
card. Only when the cards would not fit even at their minimum height (the 24 h
history with every metric) does that tab scroll as a page. Tables drop their
least important columns when a card is narrow and long values truncate with
the full text on hover. Cards keep their columns from frame to frame (no
hopping when a neighbour re-wraps); the Diagnosis tab's CHECKS BY AREA card is
pinned to the right side. Findings are re-evaluated every 2 s and stay listed
for 30 s after they clear, so the list can be read. The Processes tab has
quick filters (Active · GPU · I/O · Memory ≥ 100 MiB · Growing · New) next to
the name / PID filter; the Power tab shows the energy flow under the GPU power
card; the System tab's instruction-set pills explain each extension on hover.
The Raw counter dump is no longer in the tab strip (`--tab raw` still opens
it). Settings › Look: any accent colour from a picker next to the presets.

**Closing** — the close button (and Alt+F4 / the taskbar) asks: *Keep the
widget running*, *Close Pulse* or *Cancel*, with a remember-my-choice box
(Settings › Widget · board › Close button). Keeping the widget turns the main
window into the widget (your board layout) and switches the sampler to its
lean schedule: process list, GPU-per-process table and connection table every
10 s / 30 s instead of 2 s, no connection polling — the light counters, GPU
and history keep running every interval. The strip's buttons bring the full
app back. **Widget window look** (same settings section): opacity 20–100 %
(the widget viewport is transparent, background and cards take the alpha) and
a custom background colour. The Memory tab has a MEMORY FAULTS · CHECKS card
(the memory rules, which fire, hard faults/s). The component cards include a
NETWORK card with down and up rates (painted arrows, ping, adapter, link) and
a SYSTEM card (uptime, processes, threads, OS), nine cards filling a 3 × 3
grid; on the widget board they default to two rows so the animated icons show. The widget window uses this grid
when it is maximised. Default layout: chips row + clock + system, component cards
strip, then GPU / FPS / heavy loads · CPU / memory / storage + network · energy
flow / diagnosis / history / thermal + power. Press ✎ to add, remove, drag and
resize dashboard tiles; the dashboard layout is saved separately from the
board. Lists inside panels scroll on their own. Narrow screens use 8 columns; a
widget window resized past 1250×640 switches to the dashboard grid. Full
screen is a plain window laid over the monitor (one point taller than the
display) that tells the shell it is full screen: the compositor keeps composing
it, so switching in and out does not blank the display the way an exact-size
full-screen window does on hybrid-graphics laptops.

### Bar mode — editable too
A compact strip (double-click the title or ▭) that is itself a tile board:
the pencil button edits it (add / remove / drag / resize any tile, not only
chips), shape presets *row · two rows · square · column*, free resizing with
the corner grip (tiles wrap like text when the window is narrow and flow back
when it widens), plus *make it a widget* / *make it a board* buttons. Size,
position and layout are saved.

### Gaming overlay (Ctrl+Shift+O) — its own window
A separate always-on-top window (never steals focus, hidden from Alt-Tab):
the main window stays usable, can be minimised, and the overlay keeps
updating. Rows: FPS + frame time, GPU load / temp / power, VRAM, CPU load /
GHz / temp, RAM, network, clock. Click-through (mouse goes to the game),
adjustable scale and opacity. Placement like an OSD: nine anchor zones on a
miniature of your monitor (corners, edges, centre) plus pixel offsets, or
switch click-through off and drag the overlay itself anywhere — the dragged
position is remembered. Toggle with the title-bar button, the hotkey or the
settings; a live, actual-size preview sits in the Overlay settings. Works over
borderless / windowed games (exclusive full-screen hides every overlay).

### Settings window (⚙)
Settings open in their own window in every mode, including maximised and
full screen, with Afterburner-style section tabs: General · Look · Widget ·
board · Overlay · Capture · Thresholds · Data. The same sections are the
Settings tab of the widget.

### Component cards
2D vector components with embedded stats: GPU board with fans spinning by load
(or reported fan %) and VRAM chips lighting with usage, CPU chip whose core
tiles light per core, RAM sticks whose chips fill with usage, NVMe stick with
activity LED and health bar, battery with fill wave and charging bolt, power
adapter with pulse travelling along the cable.

### Energy · activity flow
Tree diagram: AC adapter / battery → system → GPU, CPU, memory, storage,
network. Curves glow and carry particles whose speed follows the measured
value (watts, load %, MB/s, Mb/s); unmetered links are grey and labelled.

---

## 3. Settings (all persisted)

* **General** — refresh interval (0.25–10 s), always on top (automatically
  released while the window is maximised or full screen so the snipping tool,
  dialogs and other overlays stay reachable), animations, remember position;
  window modes: start in widget / board / bar / dashboard, switch now, show /
  hide overlay.
* **Look** — theme dark / light / follow Windows, dotted texture, component
  cards on/off, flow diagram on/off, UI scale, card columns of the tabs (auto
  or locked 1–4, so resizing never re-packs cards), accent colour (8 presets),
  °C / °F, network bits/s or bytes/s.
* **Widget · board** — which chips appear, heavy-loads list length, edit the
  bar / the board / the dashboard, board cell size, reset any layout.
* **Overlay** — on/off, anchor picker (3 × 3 zones on a monitor miniature) with
  x / y offsets or free placement by dragging, scale, opacity, click-through,
  rows, live preview.
* **Capture** — FPS capture (ETW, administrator; relaunch button), the FPS
  *Monitor* app selector, ping probe on/off and target, history saving.
* **Diagnosis thresholds** — GPU hot, VRAM warning, GPU-starved load, CPU hot,
  CPU saturated, interrupt+DPC, memory pressure, commit limit, heavy paging,
  leak size, disk latency, volume free space, SSD wear, battery health, stutter
  count — every rule reads these.
* **Data** — shows the data folder and whether it is the portable one, open
  it, clear the 24 h history, reset settings, **Export system report** (text:
  hardware, OS, GPUs, memory modules, drives, adapters, current readings).

Title-bar buttons: settings window, always-on-top, overlay on/off, edit
layout (bar / board / dashboard), full-screen dashboard, widget window on/off,
bar/widget, minimise, maximise, close. Keys: F11 dashboard · Esc leaves it /
ends editing · Ctrl+Shift+O overlay.

Command line: `--widget | --board | --bar | --dashboard`, `--overlay` (start
with the overlay shown), `--edit` (start editing the layout), `--settings`
(open the settings window), `--network` (open the network window), `--bench
<list>|all`, `--pi-seconds N`, `--bench-view <section>`, `--fps`, `--interval ms`, `--size WxH`, `--tab`,
`--theme dark|light|system`, `--screenshot file --delay s`. `PULSE_DEBUG=1`
writes renderer / window logs to `%TEMP%\pulse-debug.log`. A build with
`cargo build --release --features dx12` adds `--wgpu` (DirectX 12 renderer) for
troubleshooting; the normal build is OpenGL only.

---

## 4. Diagnosis rules

GPU: at thermal slowdown · running hot · hardware throttle (thermal, power
brake, slowdown) · power-limited (with violation %) · thermal violation ·
VRAM full / nearly full · CUDA process starved by the CPU · CUDA process idle
(I/O-bound hint) · memory-bandwidth bound · PCIe link below maximum ·
reliability clock limit · non-NVIDIA adapter saturated.
CPU: saturated (with top process) · high interrupt / DPC time · clocks below
base under load · thermal zone hot / critical · passive cooling active · run
queue backed up.
Memory: physical exhausted · memory pressure · commit near limit · heavy
paging · process growing (leak suspect) · handle leak suspect.
Storage: very slow / high-latency I/O · NVMe critical warning flags · media
errors · endurance used · spare exhausted · drive hot · volume low / almost full.
Network: link saturated · receive errors · output queue · TCP retransmissions.
Power: battery critical · high draw on battery · battery hot · battery worn ·
GPU workload on battery.
FPS: stuttering · GPU-bound · CPU-bound · uneven frame pacing.
System: long uptime · reboot pending · recent / older crash dumps · many
processes.

Rules are re-evaluated every 2 s and a finding stays listed 30 s after it
clears, so the list is readable. The status at the bottom-left ("4 warnings",
"1 critical", "Ready") is a button: it opens a popup with every current
finding — severity, area, title and detail — and a jump to the Diagnosis tab.

---

## 5. Footprint · portability

One instance at a time: a second `Pulse.exe` brings the running window to the
front and exits (a named mutex; elevated relaunches hand over cleanly).


**Portable.** One 5.9 MB exe, no installer, no runtime, no registry writes:
it imports only Windows system DLLs (NVML and the WLAN API are loaded at run
time and skipped when absent). Settings, the 24 h history and reports live in
`Pulse-data` next to the exe whenever that folder can be written — copy exe +
folder to any PC or USB stick. A read-only location falls back to
`%LOCALAPPDATA%\Pulse`. Nothing is tied to this hardware: performance
counters are opened by their English names (any Windows language), every GPU
vendor is handled through DXGI + the Windows GPU counters, NVIDIA extras come
from NVML when `nvml.dll` exists, the CPU benchmark picks AVX2 at run time and
falls back to scalar code, layouts adapt to the number of GPUs and to the
monitor size.

≈ 0.3–0.4 % of a 16-thread CPU at the 1 s interval (≈ 6 % of one core),
≈ 85–90 MB private memory, 5.6 MB executable — pure Rust, no runtime. Opaque window with native Windows 11
rounded corners, animations capped (20–30 fps only while something animates),
nothing drawn while minimised, raw dump only while visible, FPS trace only
when switched on.

---

## 6. Known limits (honest)

* AMD / Intel GPUs: load, memory and per-process usage are real (Windows
  counters); temperature, clocks and power need vendor SDKs and are shown as
  not reported (an iGPU gets the ACPI GFX zone temperature when present).
* CUDA work is invisible to the Windows GPU-engine counters on some NVIDIA
  drivers (this is why Task Manager shows 0 % during training); Pulse uses NVML
  for the load and merges NVML per-process SM % into the process list.
* Per-process VRAM comes from Windows; NVML cannot report it under WDDM.
* CPU package power and per-core temperatures need a kernel driver; the ACPI
  thermal zone is used instead. CPU FLOPS "theoretical" assumes 2×256-bit FMA
  per core; the measured value is real.
* System power draw is only metered on battery (discharge rate); on AC it is
  shown as not metered unless the platform exposes an energy meter.
* FPS capture needs an elevated process (Windows restricts ETW sessions).
* WSL2 training: load / VRAM / temperature correct, Linux PIDs not visible.
* Gaming overlay cannot appear over exclusive full-screen games.
* Per-app bandwidth, talker profiles and per-app endpoints need the
  administrator capture; two Pulse instances cannot both own the ETW session
  (the second reports error 183).
* Benchmarks: the GPU numbers depend on whatever else uses the GPU (a
  training run shares the T1200); FP16 through Direct3D 11 `min16float` gives
  no packed-math speed-up on most drivers, so it mostly confirms FP32; the
  Internet test is bounded by Cloudflare's endpoint and the ISP line, the LAN
  test by the gateway's willingness to answer ICMP / TCP. DRAM timings
  (CL-tRCD-tRP-tRAS) and a drive's vendor-rated speeds are not readable without
  a kernel driver / a database: Pulse shows measured values instead.
* Link quality is ICMP to one target plus the gateway; a network that drops
  ICMP shows "lost" even when TCP works. Reverse DNS names are whatever the
  resolver returns (CDN names, not the service you see in the browser).
