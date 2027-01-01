<div align="center">

# Pulse - system monitor for Windows and Linux

**See what your PC really does: true GPU load (also while an AI model trains), FPS of every game, temperatures, network, battery, screen time and much more. One small portable file, written in Rust.**

[![CI](https://github.com/therajpoots/pulse-system-monitor/actions/workflows/ci.yml/badge.svg)](https://github.com/therajpoots/pulse-system-monitor/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/therajpoots/pulse-system-monitor?color=76b900)](https://github.com/therajpoots/pulse-system-monitor/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/therajpoots/pulse-system-monitor/total?color=58a6ff)](https://github.com/therajpoots/pulse-system-monitor/releases)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078d4)
![Linux x86-64](https://img.shields.io/badge/Linux-x86--64-e8a33d)
![Written in Rust](https://img.shields.io/badge/written%20in-Rust-b7410e)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-4c9a2a)](LICENSE)

| | Installer | One file, nothing to install | Package |
|---|---|---|---|
| **Windows 10 and 11** | [Pulse-Setup.exe](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/Pulse-Setup.exe) | [Pulse.exe](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/Pulse.exe) | [Pulse.msix](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/Pulse.msix) ([how](#the-msix-package)) |
| **Linux, x86-64** | [one command for every distribution](#install-on-linux) | [pulse-linux-x86_64](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64) | [.deb](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-amd64.deb) · [.rpm](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64.rpm) · [Arch](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64.pkg.tar.zst) · [Alpine](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64.apk) |

free and open source, no account, no advertisements

[Quick start](#quick-start) · [Install on Linux](#install-on-linux) · [Features](#features) · [Guide](#guide) · [Questions](#questions) · [All capabilities](CAPABILITIES.md) · [What is new](CHANGELOG.md)

![A walk through Pulse: everything at a glance, a world map of the internet traffic, benchmarks with 3D scenes, the check of a PC, what is wrong with Windows, and the drives](docs/dashboard.gif)

</div>

Pulse is a performance monitor for Windows and Linux in the place of five separate tools: a hardware monitor, an FPS counter with overlay, a network monitor, a disk space viewer and a better Task Manager. Every number is read live from the system, the drivers or the hardware. What your PC does not report is shown as "not reported", never guessed.

| | Task Manager | Pulse |
|---|---|---|
| GPU load while PyTorch, CUDA or another AI job runs | often 0 % | the real load, as `nvidia-smi` sees it |
| FPS, 1 % lows, stutters of games and programs | no | yes, for several programs at once, with an overlay |
| History | 60 seconds | 24 hours in detail, the main values for up to a year |
| Limit a program's processor, memory, GPU or internet speed | no | yes |
| Which program sends data, how often and where to | no | yes, with a world map |
| How much was downloaded and uploaded, by the day, the network and the program, and what is left of a data limit | no | yes, for years |
| How a game ran yesterday or last week | no | yes, every session with its curve |
| Stop charging at 50 % (or any level) and run from the charger | no | yes, where the laptop's firmware allows it |
| Pause a training when the power goes, and go on when it is back | no | yes |
| Shut down when a download, a render or the night is over | no | yes |
| What is broken in Windows, and a button that repairs it | no | yes |
| Whether a laptop is worth its price: keys, dead dots, sockets, battery, drives, a lock of its former company | no | yes, step by step, with a report |
| Take memory back from programs nobody uses | no | yes, and it says how much came free |
| Time spent in every program and on every website | no | yes, and it stays on your PC |
| Where every program has sent your data, how much, when, and whether anybody was at the PC | no | yes, and it stays on your PC |
| Which ways lead into this PC from outside: shares, remote control, sign-ins, added certificates | no | yes, with the button that closes each |
| Which program used the camera or the microphone, and when | no | yes, with a message the moment one starts |
| Your other PCs and servers in the same window | no | yes, in your own network and over the internet, directly from PC to PC |

## Install on Linux

One command for your distribution. The package manager fetches everything Pulse needs, puts it into the menu, and the same command brings the next version.

**Ubuntu · Debian · Linux Mint · Pop!_OS · Zorin OS · Kali Linux · elementary OS · MX Linux**

<!-- debian -->
```sh
wget -O pulse.deb https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-amd64.deb && sudo apt install -y ./pulse.deb
```

**Fedora · Red Hat Enterprise Linux · Rocky Linux · AlmaLinux · CentOS Stream**

<!-- fedora -->
```sh
sudo dnf install -y --nogpgcheck https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64.rpm
```

**openSUSE Tumbleweed and Leap**

<!-- opensuse -->
```sh
sudo zypper install -y --allow-unsigned-rpm https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64.rpm
```

**Arch Linux · Manjaro · EndeavourOS · CachyOS · Garuda**

<!-- arch -->
```sh
curl -LO https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64.pkg.tar.zst && sudo pacman -U --noconfirm pulse-linux-x86_64.pkg.tar.zst
```

**Alpine Linux**

<!-- alpine -->
```sh
wget -O pulse.apk https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64.apk && doas apk add --allow-untrusted ./pulse.apk
```

**NixOS, and Nix on any other system**

<!-- nix -->
```sh
nix --extra-experimental-features "nix-command flakes" run github:therajpoots/pulse-system-monitor
```

**Every other one** (Void, Gentoo, Solus, Slackware ...), and wherever you like a Pulse that updates itself with one click:

<!-- any -->
```sh
(curl -fsSL https://raw.githubusercontent.com/therajpoots/pulse-system-monitor/main/install.sh || wget -qO- https://raw.githubusercontent.com/therajpoots/pulse-system-monitor/main/install.sh) | sh
```

[The script](install.sh) checks the fingerprint of the file, puts it into `~/.local/bin`, and asks for your password only when a library is missing that the package manager has to install.

After that Pulse is in the menu of your desktop, or starts with `pulse-system-monitor`. Before every release each of these commands runs on a fresh system: [Ubuntu 22.04, 24.04 and 26.04, Debian 12 and 13, Linux Mint, Kali, Fedora, Rocky Linux 9 and 10, AlmaLinux, CentOS Stream, openSUSE Tumbleweed and Leap, Arch, Manjaro, CachyOS, Alpine and Void](.github/workflows/distributions.yml). [More about Linux](#linux): how to remove it, servers without a screen, building it yourself, and what is still missing there.

## Quick start

1. **[Download `Pulse.exe`](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/Pulse.exe)** and put it in any folder, or on a USB stick. Or take the [installer](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/Pulse-Setup.exe): it makes an entry in the start menu and needs no administrator.
2. **Start it.** Windows may say "Windows protected your PC", because the file is new and not signed: choose *More info*, then *Run anyway*. [Why?](#windows-or-my-antivirus-warns-about-the-file)
3. **Look around.** Click a tab, hover over a value to read what it means, double-click a card to see it large.

Everything works without administrator rights except FPS and the data use of each program: Windows tells these only to an administrator. Pulse has a button for it and asks when you want it.

The portable Pulse keeps its settings and history in the folder `Pulse-data` next to the file; to remove it, delete both. The installed one keeps them in `%LOCALAPPDATA%\Pulse` and goes away through *Settings > Apps* like any other program.

### The MSIX package

`Pulse.msix` is for those who install their programs as packages: Windows keeps the program and all its data in one place and removes both without a trace. The package has no paid signature, so a double click is not enough. Windows 11 installs it with these two lines, in a PowerShell that was started *as administrator*:

```powershell
Invoke-WebRequest https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/Pulse.msix -OutFile $env:TEMP\Pulse.msix
Add-AppxPackage -Path $env:TEMP\Pulse.msix -AllowUnsigned
```

The same lines bring a newer version. *Settings > Apps* takes it away, or `Get-AppxPackage Pulse.SystemMonitor | Remove-AppxPackage`. On Windows 10, take the installer.

## Linux

[The commands for every distribution](#install-on-linux) stand further up.

### Remove it

| Installed with | Take it away with |
|---|---|
| `apt` | `sudo apt remove pulse-system-monitor` |
| `dnf` | `sudo dnf remove pulse-system-monitor` |
| `zypper` | `sudo zypper remove pulse-system-monitor` |
| `pacman` | `sudo pacman -R pulse-system-monitor` |
| `apk` | `doas apk del pulse-system-monitor` |
| the script | `(curl -fsSL https://raw.githubusercontent.com/therajpoots/pulse-system-monitor/main/install.sh \|\| wget -qO- https://raw.githubusercontent.com/therajpoots/pulse-system-monitor/main/install.sh) \| sh -s -- --remove` |

Your settings and the history stay in `~/.local/share/pulse` until you delete that folder.

### A server without a screen

```sh
pulse-system-monitor --share
```

prints an address and a code of twelve characters. Type both into the Pulse on your own PC (click the name of the PC at the top left, *Add a PC*), and the server stands beside it with load, temperatures, memory, drives and GPU jobs. For this it needs no desktop and none of its libraries: the single file does the same with `./pulse-linux-x86_64 --share`.

Is the server somewhere else, at a provider or in the office? Then

```sh
pulse-system-monitor --share --internet
```

and the code alone is enough: *Add a PC*, *Over the internet*. No port has to be opened for it. It needs the program `curl`, which nearly every server has.

### Without installing anything

```sh
wget https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/pulse-linux-x86_64
chmod +x pulse-linux-x86_64
./pulse-linux-x86_64
```

### Packages from the source

The [PKGBUILD](https://github.com/therajpoots/pulse-system-monitor/releases/latest/download/PKGBUILD) of a release builds it on Arch with `makepkg -si`, the [APKBUILD](installer/alpine/APKBUILD) on Alpine with `abuild -r`, and the [flake](flake.nix) with Nix.

### Build it on Linux

First a C compiler, Git and curl, with the line of your distribution:

```sh
sudo apt install -y build-essential git curl    # Debian, Ubuntu, Mint
sudo dnf install -y gcc git curl                # Fedora
sudo pacman -S --needed base-devel git curl     # Arch, Manjaro
```

Then [Rust](https://rustup.rs), if it is not there yet, and Pulse:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
. "$HOME/.cargo/env"

git clone https://github.com/therajpoots/pulse-system-monitor
cd pulse-system-monitor
cargo build --release
./target/release/pulse
```

On Debian, Ubuntu and Mint this makes a package of it and installs it, with an entry in the menu:

```sh
.github/build-deb.sh
sudo apt install ./pulse-linux-amd64.deb
```

### What to know on Linux

It runs on x86-64 distributions since about 2018 (glibc 2.28 or later) under X11 and Wayland, and needs no root. The pages are the same as on Windows: graphics card, processor, memory, drives, network, history, load monitoring, alerts, processes, screen time, disk map, cleaner, profiles and benchmarks. NVIDIA cards need NVIDIA's own driver; load and temperature of AMD cards come from the kernel.

What Linux does not have yet: FPS and the overlay, the benchmark and the best clock of the graphics card, the reliability page, Windows health and Optimize, the leak finder, signatures of programs, blocking a program from the internet and the traffic of each program. Limits work for processor and memory, through systemd. Screen time needs X11, Hyprland or Sway, because other Wayland desktops do not tell which window is in front.

Settings and history lie in `~/.local/share/pulse`, or in a folder `Pulse-data` next to the program if you make one there.

## Features

### Real GPU load, also during AI training

Task Manager looks at the 3D engine of the graphics card and shows 0 % while CUDA works at full power. Pulse asks the driver itself: load, video memory, temperature, power, clocks, throttle reasons, FP32 TFLOPS and the programs behind it. NVIDIA, AMD and Intel cards are supported, also several at once.

![The GPU page while a job runs at full load](docs/gpu.gif)

### FPS counter for every game and program

FPS, average, 1 % and 0.1 % low, the time of every frame and every stutter, for all programs that draw at the same time. When a game is minimised, its last numbers stay on the page. Pulse only listens to what Windows notes about each frame. Nothing is put into the game.

![Frame rates of several programs side by side](docs/fps.gif)

### History of every game session

While the frame rate is measured, Pulse keeps every session of a game: average, 1 % and 0.1 % lows, stutters, temperatures, load and the curve from the first minute to the last. One graph shows how the game changes over the days, so you see at once what a driver, a patch or other settings did. Click two sessions to compare them, and write a note to each.

![Sessions of a game over the weeks, and two of them compared](docs/fps-history.gif)

### Overlay for games

FPS, GPU, processor, memory, network and ping on top of the game. Choose the corner, the size, the colours and the lines, with a preview in real size. `Ctrl+Shift+O` shows and hides it.

![Settings of the game overlay with its preview](docs/overlay.gif)

### Battery charge limit: stop at 50 % and run from the charger

A laptop that is always plugged in wears its battery out. Pull the limit to the level you like: the battery charges up to it and rests, and the laptop runs from the charger. *Charge to 100 % once* fills it before a trip. The card only appears on laptops whose firmware lets programs do this.

On Windows a small battery next to the clock shows what the charging does: blue while the limit is on, green when it charges to 100 %. A click on it or `Ctrl`+`Win`+`B` switches between the two, from any program.

![The charge limit is pulled from 80 to 50 percent](docs/charge-limit.gif)

![Messages after Ctrl+Win+B: charging is off at 62 %, and charging to 100 %](docs/charge-keys.png)

### GPU jobs pause when the power goes

A training empties the battery of a laptop within an hour or two, and is lost with it. Switch *GPU jobs on battery* on: a few seconds after the charger is off, the job stands still with everything it has in the memory, and needs next to nothing. When the power is back, it goes on where it stopped. It can also run on battery first and pause at 50 % or 20 %. The program you are working in is left alone, and no job stays paused when Pulse closes.

![A training stands still while the charger is off, and goes on](docs/pause-on-battery.gif)

### Limits for a program: processor, memory, GPU, internet speed

Right-click a program and choose *Limits...* to keep a render job at 25 % of the processor, or a download at 2 MB/s, while you work or play. Limits can come back each time the program starts, and they include the programs it starts itself.

![A program is held at a quarter of the processor](docs/limits.gif)

### Shut down by plan

Shut down, restart, sleep or hibernate in a while, at a time (once or on chosen days), when a program has ended, when a download is done, or when nobody has touched the PC for a while. A minute before, a window asks: cancel, ten minutes later, or now. A program with unsaved work can still keep the PC on, unless you say otherwise.

![A planned shutdown counts down](docs/shutdown.png)

### Send a command to a program

What `kill`, `nice`, `renice`, `ionice` and `taskset` do on Linux: 49 commands with their Linux names beside them. Interrupt, pause, pause for an hour, end with everything it started, change the priority, choose the processor cores, give back memory, restart, mute, move or hide its window.

![Commands for a program, with search](docs/commands.gif)

### Network monitor: who sends what, and where to

Speed, ping, jitter and packet loss, and every program with what it sends and receives. Pulse recognises patterns: a program that uploads without a pause, or one that calls home every 41 seconds. One click shows the addresses behind it, another one blocks the program or limits its speed.

![Programs on the network and their patterns](docs/network.gif)

### Data usage: how much down, how much up, and by whom

Today, yesterday, the last 7 and 30 days, this month, the last one and since the start of the PC: how much was downloaded and how much uploaded, over which network, and by which program. Click a day to see its hours, a program to see it alone, a network to count only that one. Windows has been counting for two months anyway, so the page is full from the first minute, and Pulse keeps the days for years.

With internet that is sold by the gigabyte, set your limit. Pulse shows what is left, how much that is for each day, and the day on which it will be used up at this pace. It tells you at 80 % and when it is over.

![Data by the day, one program alone, the hours of a day, and a limit that is counted down](docs/data-usage.gif)

### World map of your internet traffic

A line from your PC to every place in the world it talks to. Green light is data that comes in, blue light is data that goes out. Click a line and see which programs are behind it, which servers, how fast, how far away and how quickly they answer. The map knows places from public lists inside the program: your addresses are not sent to any service.

![Lines from the PC to servers all over the world](docs/world-map.gif)

### Windows health: what is broken, and the button that repairs it

Which programs crash and why, which DLL is missing and which package of Microsoft brings it, whether Windows' own files are whole, which updates fail, what in the registry points to programs that are gone, and whether virus scanner, firewall, updates and encryption are on. Every finding says in plain words what it means and what helps, and most of them have the button for it.

The repairs are those that Windows has on board: compare and replace system files, check the file system, begin Windows Update with an empty store, set the network back. Windows asks once, a restore point comes first, and you can go on working. Before a dead entry leaves the registry, a copy is saved that brings it back with a double click.

![Findings with what helps, a repair of Windows' files, and dead entries that are taken out](docs/windows-health.gif)

### Optimize: room and pace for the program in front

**Memory:** Pulse shows which programs hold memory although you have not used them for five minutes. One click takes it back, and Pulse measures how much really came free. If you like, it does that by itself when the memory gets tight.

**Processor:** while it is busy, programs in the background step back, so that the game or the program in front goes first. When it is calm they come forward again. Programs that play sound, the guards of games and Windows itself are never touched.

![Memory of programs at rest is taken back](docs/optimize.gif)

### Check a PC before you buy it, new or used

A test for buying a laptop or PC, for the shop, the flea market or the parcel that has just arrived. Put `Pulse.exe` on a USB stick, start it on the PC, and it leads you through up to 17 steps in about 20 minutes. Every step shows what to do and what to look for, and tells what each flaw means for the price.

- **Under your hands:** every key once (dead ones, sticking ones, those that write twice), touchpad and mouse with all buttons, a pointer that has to stand still, touch screen, fingerprint sensor
- **Picture and sound:** eleven colours and patterns over the whole screen for dead dots, clouds, stripes and burnt-in pictures, where a click marks a spot; each speaker alone and a slide from the deepest to the highest note; microphone with playback; camera
- **Sockets:** plug something into every one of them, and those that answer turn green with their speed. Charger, second screen, network cable, Wi-Fi and Bluetooth, too
- **Inside:** what the battery still holds, how far the drives are worn, patterns through the free memory, and two minutes of full load that show heat, noise and weak parts
- **Whose it is:** a PC that is still registered for a company can be locked long after you have paid. Pulse finds that, a password on the firmware, a program against theft, and whether Windows is paid for
- **From outside:** hinges, screws, liquid, and the serial number to compare with the label and the invoice

![Keys light up, sockets answer, and the report adds up what was found](docs/pc-check.gif)

At the end there is a fitness report with a score of 100 points. Every point that is missing belongs to a flaw that is named, so the list is your argument for a better price. Save it as a picture, print it, or keep it on the stick beside those of the other PCs you have looked at.

![A fitness report](docs/fitness-report.png)

### SSD or hard disk, which generation, with or without DRAM cache?

Every drive with a picture of its kind and everything it tells: NVMe, SATA SSD or hard disk with its speed, PCIe or SATA generation and whether its slot holds it back, a DRAM cache of its own or none, memory cells (TLC, QLC), brand, model and the year it came out, hours, data written, errors, and how much of its life is left.

![An NVMe drive, a SATA SSD without a DRAM cache and a hard disk with bad places](docs/drives.png)

### My PCs: all of them in one window

The PC that trains, the one in the living room, the server at the office: click the name of your PC at the top left and add them. Load, temperatures, memory, a running GPU job with its loss and the time left, the busiest programs, and whatever Pulse finds wrong there.

On top of the page stand the address and the code of your PC, ready to be copied, and two buttons for who may look at it:

- **In my network:** the other PC takes the address and the code. It works in a tunnel such as Tailscale or WireGuard, too
- **Over the internet:** the code alone is enough, from anywhere. Nothing has to be opened in the router. The two PCs find each other with one sealed letter each, which a mailbox at [ntfy](https://ntfy.sh) hands on, and then the numbers go directly from PC to PC: at most about 4 MB in an hour, and only while somebody looks

Everything on the way is sealed with the code, so nobody in between can read along. There is no account, and another PC can only look, never change anything. Linux servers join with `pulse-system-monitor --share`, and with `--internet` from anywhere.

![Five PCs side by side, the address and the code of this one, and another PC that is added over the internet](docs/my-pcs.gif)

### Was I spied on? Where your data goes

Every program with what it has sent, how much of that while nobody was at the PC, and the computers it talked to, with company and country. The picture of the hours shows what goes on at night. A program that nobody has signed, or one that has opened the folder where a browser keeps your passwords, is marked with every reason for it. If you like, Pulse also writes down which of your files each program reads.

You need not believe Pulse: *Save as a table* writes every program, address, hour and file into a list, and a right click on an address asks a website whose it is. What is in the data nobody can see from outside, because it is encrypted. All of this stays on your PC.

![Every program with what it sent and when, and one from the TEMP folder that sends at night](docs/where-data-goes.gif)

### Who could get into this PC?

Shared folders, Remote Desktop, AnyDesk, TeamViewer and 35 other programs for remote control, sign-ins from other devices, accounts, services that take commands, the firewall, proxies, certificates that somebody has added, and whether Pulse itself shows this PC to others: thirteen lines, what is open on top, and each with the button that leads to the right setting.

![The ways into a PC: remote control and a shared folder are open, the rest is closed](docs/ways-in.png)

### Camera, microphone and suspicious programs

A message appears the moment a program switches the camera or the microphone on. Who it was, when and for how long stays on a time line of the last day, week or month. The same page lists programs that deserve a look: without a valid signature, started from a temporary folder, or sending without a pause.

![Who used camera and microphone during the week](docs/privacy.gif)

### Who is in my Wi-Fi?

Every device in your network with name, maker and address, drawn around the router, and a message when somebody new joins. Give them names, and wake a sleeping one up.

![The devices of a home network around their router](docs/devices.gif)

### The best clock for the graphics card

What does the last bit of clock bring, and what does it cost? Pulse lets the card work with nine clocks for about a minute, draws speed, power and work per watt, and says how many minutes longer a job takes with a cooler clock. One click lets a profile hold the one you like. For NVIDIA cards on Windows.

![Speed, power and work per watt of an NVIDIA T1200, measured by Pulse](docs/best-clock.gif)

### Why does the PC start so slowly, and where did the memory go?

*Reliability > Starts* shows how long every start of Windows took and which programs, drivers and services held it up.

![How long the starts took, and one of them in detail](docs/starts.png)

The leak finder on the *Memory* page names the driver or the program that opens things and never gives them back.

![A driver that keeps two million files open](docs/leak-finder.png)

### Disk map: where the space went

Every folder is as large as what lies in it. Double-click to go inside, and find the biggest files, the kinds of files and what came in the last days.

![Walking through the folders of a drive](docs/disk-map.gif)

### Disk cleaner

Finds temporary files, browser and program caches, shader caches, crash dumps, leftovers of updates, old installers and duplicate files. You see everything first and only what you tick is removed. Cookies, logins and passwords are never touched, so you stay signed in. If you like, the caches go by themselves every day, week or month at the hour you choose, never in the middle of a game.

![The cleaner looks through a drive](docs/cleaner.gif)

### Screen time for programs and websites

How long you used each program and each website, by the hour, day, week or month. It is counted on your PC and stays there.

![Screen time of a day, a week and a month](docs/screen-time.gif)

### 24 hours of history

Every value, second by second at first and minute by minute for a whole day, and the main ones for up to a year. Point at a graph to read all values of that moment, or compare with the day before.

![A day of GPU load, temperature, processor and memory](docs/history.gif)

### Diagnosis: what is wrong with this PC

60 rules look at heat, throttling, memory, drives, drivers, network and battery, and say in plain words what they found and what to do. The *Reliability* page reads what Windows wrote down about crashes, blue screens and failed updates.

![Findings with their explanation](docs/diagnosis.gif)

### Benchmarks with 3D scenes

33 tests for the graphics card, processor, memory, drive and network: a city at dusk, a path-traced studio, a mountain lake, colliding galaxies, AI kernels, digits of pi, video and audio encoding. The scene opens large while it renders. All tests are short and harmless.

![The benchmark scenes](docs/benchmarks.gif)

Run all of them or only the ones you tick: then the new numbers carry a **NEW** badge, and everything else says how old it is. Every test keeps its history, so you see whether the PC gets slower, and all results fit into one picture to keep or to share.

![All results as one picture](docs/benchmark-results.png)

### Profiles

*Heavy load*, *Gaming* and *Quiet* change the power mode, processor boost, display rate, overlay and more with one click, or by themselves when a game or a GPU job starts. What was set before comes back afterwards.

![Switching from one profile to another](docs/profiles.gif)

### Your own layout

A window, a full-screen dashboard, a slim bar and a small widget that stays on the desktop. Drag the tiles where you want them.

![Tiles are moved and resized](docs/widget.gif)

### Find a program in any list

Type a few letters into the small field behind the title, or press `Ctrl+F`: only what fits stays in the list, by name, file or signer. `Enter` opens the first line, `Esc` brings the others back.

![A program is found by a few letters of its name, others by who has signed them](docs/search.gif)

### Everything in one card

Double-click any card to open it large, with all its rows.

![A card opens with a double click](docs/popup.gif)

### Light, dark and any colour

![The light and the dark theme with different colours](docs/themes.gif)

### Every part moves behind its tile

Point at a tile, and the part itself comes up behind the numbers: the processor with its tracks, the card with its fans, a memory module lit as far as it is full, the drive with the data on its lanes, a turning globe with what you load in green and what you send in blue, the battery, the screen. The busier a part is, the faster it moves.

Intel is blue, AMD is red, NVIDIA is green: processor and graphics card have the colour of their maker in tiles, graphs, the widget and the overlay over games, so that you never take one for the other.

![The pointer goes over the tiles, and each shows its part; at the end the same PC with parts from AMD](docs/tiles.gif)

The list of processes does the same in its columns: what a program uses moves, what it does not use stands still.

![Processor, graphics card, memory, drive and network move in the cells of the program under the pointer](docs/processes.gif)

### Updates with one click

Pulse looks for a new release on GitHub once a day and shows what is new. One click downloads it, checks its fingerprint (SHA-256), swaps the file and starts it again.

![A new version is installed](docs/update.gif)

### And also

- **Load monitoring:** follows long GPU jobs run by run (load, video memory, energy, cost, time left from the progress in the log), keeps the PC awake and can shut it down when the job is done.
- **Alerts** on the PC or on your phone (ntfy, Telegram, Discord): a job is finished or failed, too hot, a drive is nearly full, the network is down. With quiet hours.
- **Hardware details** like CPU-Z: caches, instruction sets, memory modules with MT/s, PCIe link, drives, SMART health and wear.
- **Start-up programs** can be switched on and off, and programs can be kept off the internet.
- **Heavy loads:** the programs that use most of the processor, memory and graphics card, always in view.
- **Weekly report** about the health of the PC as a page for the browser.

The complete list is in [CAPABILITIES.md](CAPABILITIES.md).

## Guide

**Switch the FPS counter on.** Open *FPS* and press *Switch on*. Windows asks for administrator rights once, and Pulse opens again at the same place. Tick several programs to follow them all.

**Show the overlay in a game.** Press `Ctrl+Shift+O` or the overlay button in the title bar. Place and content are under *Settings > Overlay*. If a game hides it, set the game to *borderless window* or *windowed full screen*: nothing can be drawn over exclusive full screen without putting code into the game, and Pulse does not do that.

**Hold the battery at a level.** Open *Power*, switch *Stop charging at the limit* on and pull the mark. The firmware listens to administrators only, so Windows asks once after each start of the PC. A small battery icon shows the limit while Pulse itself is closed.

**Let the PC switch itself off.** *Control > Shut down and sleep*: choose what and when, then *Plan it*. Pulse has to keep running for it, hidden next to the clock is enough. The line at the bottom of the window shows the plan, and the menu of the icon next to the clock has it too.

**Slow a program down.** *Processes*, right-click the program, *Limits...*, switch a limit on and pull the slider. Limits hold while Pulse runs, also when it is hidden next to the clock.

**Find out what sends data.** *Network > Open the network details > Apps*, or type the name of a program into *Look up a program* on the Network page. Point at a pattern to read what it means. Without administrator rights only the connections are known, not the amounts.

**See another PC.** On that PC: click its name at the top left and switch *Show this PC to my other PCs* on. Windows' firewall asks once. On this PC: click the name at the top left, *Add a PC*, pick the one that was found and type its code.

**Count down a data package.** *Data usage > Data limit*: choose how much you have, for how long and from which day on. *Only some* under *It counts in* picks the networks, for example only the phone that shares its internet.

**Pause a training while the power is off.** *Load monitoring > GPU jobs on battery*, or the menu of the icon next to the clock. A right click on a program in *Processes* and *Pause on battery* does the same for that program. A job that was started as administrator can only be paused by a Pulse that runs as administrator, too.

**Let long jobs run cooler.** *GPU > Best clock > Measure*, then choose which profile holds the clock. Windows asks once for administrator rights. Without the profile, and when Pulse closes, the card is free again.

**Free some space.** *Clean > Scan the drive*, look through the list, *Clean selected*. *Disk map* shows the rest. *Clean by itself* on the same page does it on a schedule; the list below it shows what was removed and when.

**Check a PC.** *Benchmarks > PC check > Begin the check*. Choose first whether it is sold as new: then hours of the drive and charges of the battery count, too. You can stop at any time; the check goes on where you left it. The microphone is only opened when you press *Record*, and the recording stays in the memory.

**Repair Windows.** *Windows health*: click a finding to read what it means, and press the button that belongs to it. For a general check tick the first two tools under *Repair* and press *Check and repair*. *Settings > General > Release notes* shows what is new in Pulse itself.

**Give a game or a render more room.** *Optimize*: press *Take ... back*, or switch both *by itself* on. The right button of the mouse on a program makes Pulse leave it alone.

**Make it yours.** The pencil in the title bar moves, resizes, adds and removes tiles. *Settings > Look* has the theme, colours and size.

**Keep only the widget.** Close the window and choose *Keep the widget*: Pulse then reads much less and needs even less of the PC.

| Key | What it does |
|---|---|
| `F11` | full-screen dashboard on and off |
| `Esc` | leaves the full screen, a large card or the editing of tiles; empties a search field |
| `Ctrl+F` | search field of the page: every list of programs can be searched |
| `Ctrl+Shift+O` | overlay on and off, also in a game |
| `F9` in *Processes* | send a command |
| `Del` in *Processes* | end the program |
| double-click on a card | shows it large |

<details>
<summary>Options for the command line</summary>

| Option | What it does |
|---|---|
| `--widget`, `--board`, `--bar`, `--dashboard` | how Pulse starts |
| `--tab gpu` | opens a page: overview, diagnosis, gpu, cpu, memory, storage, network, data, power, fps, training, history, screen, reliability, windows, privacy, alerts, processes, clean, optimize, control, bench, system, settings |
| `--overlay`, `--settings`, `--network`, `--pcs` | opens that as well |
| `--share` | shows this PC to your other PCs; on Linux without any window, for servers |
| `--share --internet` | the same, and from anywhere |
| `--bench cpu,gpu` or `--bench all` | starts benchmarks: cpu, ram, storage, gpu, lan, web |
| `--interval 500` | reads every 500 ms |
| `--theme dark`, `light` or `system` | the theme |
| `--size 1100x800`, `--maximized`, `--tray` | size of the window, or only the icon next to the clock |
| `--screenshot file.png --delay 10` | saves a picture after 10 seconds and ends |

</details>

## Questions

### Why does Task Manager show 0 % GPU while my model trains?

Task Manager draws the *3D* engine first, and CUDA does not use it. The work runs on a compute engine that Windows often does not count at all. Pulse reads the load from NVIDIA's own library, the same source `nvidia-smi` uses, so PyTorch, TensorFlow, Blender or a local language model show up with their real load.

### Windows or my antivirus warns about the file

The program is new, few people have it yet, and it is not signed with a paid certificate. That is enough for SmartScreen and for guesses such as `Trojan:Win32/Wacatac!ml` (*ml* means that a machine guessed). A tool that reads other programs, measures frames and sets limits also looks unusual to such a guess.

You can check it yourself: every release is built by GitHub from this source, in public, and its SHA-256 is on the release page. `gh attestation verify Pulse.exe --repo therajpoots/pulse-system-monitor` proves where a file comes from. If a scanner complains, please [report the name it gives](https://github.com/therajpoots/pulse-system-monitor/issues), and send the file to [Microsoft](https://www.microsoft.com/wdsi/filesubmission) as *incorrectly detected*.

### Does Pulse send anything about me?

No. There is no account and no telemetry. Pulse uses the internet only for what you can see: the ping of the network page (and of the servers on the world map while it is open), the internet benchmark when you start it, the daily look for a new release (*Settings > General* switches it off), and messages to your phone if you set them up. Your own PCs see each other only when you switch that on, sealed with a code that only you have. Screen time, history, settings and the list of where your data went stay on your PC. [Every case in detail](PRIVACY.md).

### Does cleaning log me out of websites or programs?

No. Only caches are removed. Cookies, logins, passwords, bookmarks and history are left alone.

### Does a tidy registry or free memory make the PC faster?

A tidy registry does not, whatever other programs promise. Pulse takes out entries that point to programs which are gone, because they cause error messages and slow sign-ins, and it says which ones. Memory helps only when it is tight: then the program in front no longer waits for the page file. With plenty of free memory there is nothing to gain, and Pulse says so.

### How much of my PC does Pulse need itself?

About 0.1 to 0.7 % of the processor and 60 to 110 MB of memory. *Settings > General* shows what it costs right now. The widget alone needs less.

### Which graphics cards and laptops work?

Load, memory and programs are read on every graphics card. Temperature, power, clocks, fans and throttle reasons need an NVIDIA card for now (on Linux the temperature of AMD cards is read as well). The charge limit knows HP, Lenovo, ASUS, Acer, MSI, Huawei, LG, Gigabyte, Framework and Dell; it has been tried on real HP hardware only, the others follow what open-source drivers do. Reports are welcome.

Pulse also opens where there is no graphics driver: on a fresh Windows, in a virtual machine, over Remote Desktop. There the processor draws its windows.

### Is there a version for Linux?

Yes, since 0.6.0. [What it can do and what is missing](#linux). It is tried on GitHub's machines with Ubuntu and Arch only, so [reports from real desktops](https://github.com/therajpoots/pulse-system-monitor/issues) are very welcome.

## What Pulse cannot do

- Draw over a game in exclusive full screen.
- Set the fan speed of most laptops: their firmware does not offer it.
- Measure the power of a whole PC that runs from the socket. On battery the laptop reports it.
- Read the address of a website in browsers that hide the address bar.
- Hold limits while it is closed. The charge limit is the exception.
- Tell what goes to the internet from what stays inside your own network, when it counts the data used: both go through the same adapter.
- Look into the data that a program sends: it is encrypted. Pulse shows where it goes, when and how much.
- Know the addresses of the past: Windows keeps only the amounts and the hours.

## Build it yourself

On Linux, take [the commands above](#build-it-on-linux). On Windows you need [Rust](https://rustup.rs) and either Microsoft's build tools or MinGW:

```
git clone https://github.com/therajpoots/pulse-system-monitor
cd pulse-system-monitor
cargo build --release
```

The program is then `target/release/pulse.exe`. `cargo test` runs the tests. Every change is built and tested on Windows and Linux by GitHub ([ci.yml](.github/workflows/ci.yml)), and a tag like `v0.6.0` makes a release ([release.yml](.github/workflows/release.yml)).

## Licence

[MIT](LICENSE): use, change and share it as you like, also in software of your own, as long as the notice in the licence stays with it.

## Help and ideas

Something is wrong or missing? [Open an issue](https://github.com/therajpoots/pulse-system-monitor/issues) and tell the version (*Settings > General*), the graphics card and what you expected. If Pulse is useful to you, a star helps other people find it.

---

<sub>The world map is made from [Natural Earth](https://www.naturalearthdata.com), and from what network operators, cloud providers, the registries of the internet and [OurAirports](https://ourairports.com) publish about their addresses and places.</sub>

<sub>The pictures were made with Pulse itself. Program names, addresses, frame rates, the battery, the drive and the times in them are made up, so that nothing private is shown. Windows, Linux, NVIDIA, CUDA and other names belong to their owners. Pulse is not connected with them.</sub>
