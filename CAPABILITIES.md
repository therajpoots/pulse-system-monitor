# Everything Pulse can do

The complete list for version 0.11. For a first look see the [README](README.md).

Every number is read live from the system, the drivers or the hardware. Nothing is estimated or made up: what a PC does not report is shown as "not reported".

**In short:** one file of about 15 MB, no installer, 0.1 to 0.7 % of the processor and 60 to 110 MB of memory, written in Rust (egui, OpenGL). Without a graphics driver, in a virtual machine or over Remote Desktop the processor draws, with fewer pictures per second.

- [Pages](#pages)
- [Windows of Pulse](#windows-of-pulse)
- [Where the numbers come from](#where-the-numbers-come-from)
- [Diagnosis rules](#diagnosis-rules)
- [Alerts](#alerts)
- [Settings](#settings)
- [Command line](#command-line)
- [On Linux](#on-linux)
- [Files and privacy](#files-and-privacy)
- [What it cannot do](#what-it-cannot-do)

## Pages

Every value explains itself when you point at it. A double-click opens a card large, with all its rows.

### Overview

Rings for every graphics card (load, memory, temperature, power, FP32 TFLOPS), animated pictures of the parts (cards with turning fans, processor cores, memory modules, drive, battery, network), the way the energy takes, processor and memory with every core, the last 90 seconds, the programs that use most of the processor, graphics card and memory, and the health of the drives.

Processor and graphics cards have the colour of their maker on every page, in the widget, the overlay and next to the clock: blue for Intel, red for AMD, green for NVIDIA. Under the pointer every tile shows its part behind the numbers, and it moves as fast as it is busy: processor, graphics card, a memory module as full as it is, an SSD or a hard disk (whichever the PC has), a globe with what is loaded and sent, a battery that fills or empties, the current from the wall, the screen, the data of the day, and the list of what runs. In the lists of programs the cells for CPU, GPU, GPU memory, memory, disk and network do the same for each program.

### Diagnosis

60 rules in nine areas say what is wrong and what helps. The areas keep their place, a click shows only one of them, and a finding stays for a while after it is over so that it can be read. The number at the bottom left of every page opens the same list.

### GPU

For every card: load as the driver sees it, Windows' engines, dedicated, shared and committed memory, clocks against their maximum, encoder and decoder, fan, PCIe link and traffic, energy, temperature limits, architecture, CUDA cores, memory bus, VBIOS, reasons for throttling, and every program on the card with its load, kernels, memory and kind (CUDA or 3D).

**Best clock** (NVIDIA, Windows): the card multiplies matrices for about a minute, first as fast as it likes, then with eight lower clocks. Pulse draws speed, power and work per watt over the clock and names two of them: the one with the most work per watt, and the one that is nearly as fast as without a limit. Each profile can hold a clock. Needs administrator rights once; without a profile, and when Pulse closes, the card is free again.

### CPU

Load, clock, temperature, every core, user, kernel, interrupt and DPC time, sleep states, interrupts, context switches, system calls, run queue, theoretical and measured FLOPS, the processor's own data and the thermal zones.

### Memory

In use, available, commit and page file, what the memory is made of (in use, modified, standby, free), kernel pools, page faults, the rules about memory and which of them have found something, and every module with type, size, rated and present MT/s.

**Leak finder:** what is kept open on this PC, by kind and by program, and what the memory of Windows itself is made of. When something grows without end it names the program, or the driver by the marks it leaves on the memory, says what is known about it and what helps, and draws the last 24 hours.

### Storage

Every drive with load, speed, operations, answer time and queue, health data (wear, spare, hours, starts, errors, temperature; for SATA drives also replaced and unreadable places), and the free space of every volume.

**About each drive:** a moving drawing of its kind (NVMe, SATA SSD, hard disk with its speed, USB), the generation of its link and whether its slot holds it back, a DRAM cache of its own, none, or how much memory of the PC it borrows, memory cells (MLC, TLC, QLC), brand, model, the year the model came out, hours, data written, firmware, and how much of its life is left in plain words. What a drive keeps to itself comes from a list of about 170 models inside of Pulse; what nobody knows is said to be unknown.

### Network

Speed, ping, jitter and loss to the internet and to the router, the programs that use the line, adapters with addresses, Wi-Fi signal and link speed, TCP connections and packets that had to be sent twice. A world map shows where the data goes. A field looks up any program: its traffic, where it sends to, its limits, and a search on the web. The network details go further, see below.

### Data usage

What was downloaded and uploaded, as bars for a day by the hour, for 7 days, 30 days, a month of the calendar, or 12 months, with *Earlier* and *Later*. A click on a bar goes into that month or day.

- **So far:** today, yesterday, the last 7 and 30 days, this month, last month, everything there is, and since the start of the PC, each with down, up and together
- **By program:** share, down, up and together, sorted by any heading. A click shows one alone in the bars; the right button limits its speed, takes the internet from it, shows its file or looks it up. All versions of a program count as one
- **Networks:** every Wi-Fi, cable and mobile network with its share. A click counts only that one on the whole page
- **By hour of the day:** when the traffic is, on average
- **At a glance:** busiest and quietest day, busiest hour, what 30 days come to at this pace, the part that goes up, the most ever
- **Data limit:** so many gigabytes for a month (from any day on), 30 days, a week or a day, in all networks or in some, with or without the upload. What is left, how much that is for each day, and the day on which it will be used up. Messages at 80 % and at 100 %
- **As a table** for Excel: a line for every day, network and program

Windows keeps this record for 60 days, for every network and program, and needs no administrator to tell it. Pulse reads it once at the first start and keeps the days for as long as you like (two years, if you say nothing). 1 GB is 1000 MB here, as the providers count.

### Power

The battery like the one of an electric car, charge rate, voltage, capacity, wear, cycles, power plan and mode, energy saver, draw of the graphics cards, fan speeds and thermal zones.

**Charge limit:** the battery charges up to the level you choose and rests there, the laptop runs from the charger, and it charges again below a second level. *Charge to 100 % once* is for the next trip. A small keeper goes on when Pulse is closed. On Windows a battery icon next to the clock shows the mode (blue: limit, green: to 100 %; pause sign, bolt, level or exclamation mark: what happens now); a click on it or `Ctrl+Win+B` switches the limit, a right click offers the levels, and a short message on the screen says how it stands. The card is only there on laptops whose firmware lets programs do this. Tried on HP; Lenovo, ASUS, Acer, MSI, Huawei, LG, Gigabyte, Framework and Dell follow what open-source drivers do.

### FPS

All programs that draw, at the same time: FPS, average, 1 % and 0.1 % low, time of every frame, stutters with their reason, how evenly the frames come, and whether the graphics card or the processor holds the program back. Programs can be ticked to follow several at once. When a program is minimised its last values stay. DirectX 9 to 12, Vulkan and OpenGL. Nothing is put into a game. Needs administrator rights.

**History:** every session of a game that lasts more than a minute, with average, 1 % and 0.1 % low, longest frame, stutters, load, temperature, power and memory of the graphics card, processor, screen, driver, and the curve of frame rate, lows, load and temperature. All sessions of a game in one graph, two sessions compared, a note to each, a table for Excel. The last 400 sessions are kept. Browsers, video players and chat programs are left out unless they are watched; the time a game is minimised or behind other windows does not count.

### Load monitoring

Recognises long GPU jobs by themselves and writes a record of each: length, load, peak memory, temperature, energy and cost, how it ended. Reads the log of a script for steps, epochs, loss and accuracy, draws the curve and works out when the job is done. Compares two runs. Keeps the PC awake while a job runs, and can shut down, sleep, sign out or restart when it is over. Finds TensorBoard and similar pages of the job.

**GPU jobs on battery:** when the charger is off for some seconds, the jobs stand still with everything they have started and keep their memory; when the power is back they go on. At once, or below 50 % or 20 %. Other programs can be added (*Pause on battery* in their menu). The program you work in is left alone, *Go on now* wakes a job without the charger, and the record of the run says how long it rested. No program stays paused: they go on when Pulse closes, and after a crash or a power cut the next start wakes them. A PC with a paused job stays awake, below 15 % it may sleep.

### History

Every value of the last 24 hours (second by second for 20 minutes, then every 10 seconds, then every minute) with average, lowest and highest value, and the 25 main ones for months. Any number of graphs above each other with one hair line through all of them, the events of the PC and the GPU jobs on the same time line, the day or week before in comparison, the usual pattern of a day, and export as CSV.

### Screen time

Time per program and website, by the hour, day, week and month, the longest stretch, first and last use, how often you switched. Single programs can be left out, and their times deleted. It counts only what is in front while somebody is at the PC, and stays on the PC.

### Reliability

What Windows wrote down: blue screens, power cuts, crashes, hung programs, driver resets, hardware errors, failed updates. One line per problem with what it means, what to do and what happened just before. Wear of battery and drives over the months, when a drive will be full, heat under load compared with earlier, and a weekly report for the browser.

**Starts:** how long every start of Windows took (Windows itself, signing in, your programs), which programs held it up on average, one start on a time line, and, when you ask Windows as administrator, the drivers and services that were slower than usual.

### Windows health

What is broken in Windows and in the programs on it, in four areas. The list has the worst first, a click says what it means and what helps, and a graph shows every crash, hang, failed service and failed update of the last 30 days.

- **Program errors:** which program crashed or stopped answering, how often, and why: no memory left, a missing or wrong DLL, the graphics driver, an overlay of another program, an error of its own. Services that do not start, and times when Windows had no memory left to give. *Look for an update* asks Microsoft's list of programs for a newer version and installs it
- **DLLs and system files:** the programs of the start menu, and those that Windows finds by their name, are asked for the DLLs they need. One that is missing is named together with the package that brings it (Visual C++ 2005 to 2022, DirectX of June 2010, a graphics driver, a part of Windows), and Microsoft's packages are installed with one click. Damaged parts of Windows show themselves in updates that fail
- **Registry:** entries of programs, services and planned tasks whose file is gone, program names that lead nowhere, settings that lock you out of the Task Manager or the Registry Editor, file types that open the wrong way, a damaged registry. Dead entries go one by one or together, after each was looked at once more and copied. The copy, a `.reg` file, brings them back with a double click
- **Safety:** virus scanner, firewall, age of the last monthly update, until when this version of Windows gets updates, a waiting restart, Secure Boot, memory integrity, encryption, the question before a program gets administrator rights, a password that lies open, drivers without a signature, Remote Desktop, a proxy, the hosts file, programs that start in the place of others, restore points
- **Repairs** with the tools of Windows, after one question: its own files (`DISM` and `sfc`), the file system (`chkdsk`), an empty store for Windows Update, the network as after the installation, each with a restore point before if you like. With progress, a stop button and the last results. The memory test, restore points and other tools of Windows are one click away
- **Once a day** Pulse looks by itself and tells when something serious is new

### Privacy

**Where your data goes** (Windows): for today, the last 7 or the last 30 days.

- **Programs:** sent, received, sent in hours in which nobody touched the PC, and to how many places. The ring says how much of everything that was sent belongs to a program in the list. All versions of a program count as one
- **Where it went:** the name the program asked for (or the one an address gives itself), company, country, sent, received, first and last time. A right click asks ipinfo.io about the address or copies it. Of browsers only the company behind a website is kept, never the website
- **When it sent:** a field for every hour of every day, blue when somebody was at the PC and yellow when nobody was; for a single day bars
- **Files it has read** (off until you want it): files in your user folder and on other drives that a program has opened or read, by folder, with amount and time. Left out are files of Windows, of the program itself and the virus scanner of Windows. The profile of a browser, where passwords, cookies and visited pages lie, stands on top when another program opens something in it
- **This program:** who signed it, where it lies, its last use of camera and microphone, and buttons to keep it off the internet
- **Worth a look:** not signed and has sent more than 1 MB, or has opened something in the profile of a browser that is not its own. With every reason, and *I know it*
- **As a table** for Excel: every program, place, hour and file

Amounts and hours of the past come from the record of Windows and need no administrator. Amounts for each address and the files are reported to administrators only, from the moment Pulse runs; without them Pulse shows which connections were open. Whether anybody was at the PC comes from mouse and keyboard, and for the time before from the screen time.

**Ways into this PC** (Windows): Remote Desktop and who uses it now, 37 programs for remote control, shared folders, sign-ins from other devices in the last 7 days and refused tries, accounts, SSH, Telnet, WinRM and remote registry, firewall, programs that wait for others in the network, proxy and hosts file, who looks up the names of websites, certificates beyond the list of Microsoft, and Pulse itself: from where it shows this PC to your other PCs, and who looks at the moment. Pulse changes nothing here, the buttons lead to the settings of Windows.

**Camera and microphone:** which program uses them, since when and for how long, with a message the moment one starts, and a time line of the last day, week or month. Windows 10 and older versions of Windows 11 also tell who asked for the location and what happened while Pulse was closed; newer ones keep that list to themselves, and there Pulse sees every use that lasts longer than two or three seconds while it runs. The same page checks the signature of every running program and lists those worth a look: not signed, signature broken or withdrawn, started from a temporary folder, sending all the time. None of this proves anything bad, and every entry says why it is there. Programs you know can be marked as known.

### Alerts

See [below](#alerts).

### Processes

All programs, one line per program or per process, with processor, graphics card, memory, growth, drive, network and running time. Search, filters, sorting, and a panel with everything known about a program: file, publisher, command line, folder, services, priority, processor cores, where it came from.

- **End, pause, resume**, priority, efficiency mode
- **Send a command:** 49 commands with their Linux names: interrupt (`SIGINT`), break off (`SIGQUIT`), hang up (`SIGHUP`), end (`SIGKILL`), pause and go on (`SIGSTOP`, `SIGCONT`), pause for a minute, ten minutes or an hour, restart, restart as administrator, `nice`, `ionice` and `taskset` in several steps, give back memory, minimise, move, hide or show its window, keep it on top, make it see-through, mute its sound, copy its command line, look it up
- **Limits** for processor, memory, download, upload and graphics card, for one process or each time the program runs, also for the programs it starts
- **Block internet** through a rule of Windows' firewall
- Look a program up on the web

### Clean

- **Clean:** temporary files, caches of browsers and programs, shader caches, crash dumps, leftovers of Windows updates, the Recycle Bin, old installers and duplicate files. First it only counts, you see every folder, and only what is ticked goes. Files in use, files changed a moment ago, cookies, logins, passwords and sessions are never touched. Installers and duplicates go to the Recycle Bin. Windows' own tools (TRIM, component store, Disk Cleanup, Storage Sense) are one click away.
- **Clean by itself:** every day, week or month at an hour of your choice, with the caches you choose. It waits while a game fills the screen and, if you like, while a GPU job runs. When the PC was off at that hour it happens some minutes after the next start. The last times are listed with their size.
- **Disk map:** every folder as large as what lies in it, the biggest files, the kinds of files, what came in the last 30 days, and when the drive will be full.

### Optimize

- **Where the memory is:** the program in front, other programs in use, programs at rest, Windows with its drivers, cache and empty memory, and how much Windows has promised to programs
- **Take memory back:** from programs that were not in front for five minutes and have had nothing to do for one. With one click, for all or for one, or by itself when more memory is in use than you allow (at most every ten minutes). Pulse measures what really came free, and never empties the cache, because that only slows a PC down
- **The background steps back:** when the processor is busier than you allow, programs in the background that use 3 % or more of it get a lower priority, and if you like efficiency mode. They come forward again when it is calm, when you bring them to the front, and when Pulse closes. Their work gets everything the program in front leaves over
- **Never touched:** the program in front with everything it has started, programs that play sound, programs with a limit of yours, the guards of games against cheating, everything in the folder of Windows, programs of other users, and whatever you leave out with the right button of the mouse
- Everything that was done is listed with its time

### Control

- **Profiles** *Heavy load*, *Gaming* and *Quiet*: power mode, processor boost, overlay, pace of Pulse, display rate, keeping awake, and the least fan speed of NVIDIA cards that allow it. By hand or by themselves. What was set before comes back.
- **Program limits** in one list
- **Shut down by plan:** shut down, restart, sleep or hibernate in so many minutes, at a time (once or on chosen days of the week), when a program has ended, when the network has been quiet for some minutes, or when nobody has touched the PC for a while; a film, a call or a GPU job holds the last one off. One minute before, a window asks, with *Cancel*, *10 min later* and *now*. A plan that was missed because the PC slept is not made up for
- **Starts with Windows:** switch start-up programs on and off
- **Programs without internet**

### Benchmarks

33 tests, each can be chosen alone. Nothing they do harms the PC.

- **Graphics card:** *City at dusk* (a game scene with shadows and reflections), *Studio* (path tracing), *Mountain lake* (ray marching), *City lights* (fill rate), *Two galaxies* (N-body), FP32 and FP64 peak, AI matrix multiply in FP32 and FP16, convolution, memory copy, reduction, video transform
- **Processor:** digits of pi with one thread and with all, FMA peak, *Flower of mirrors* (ray tracing), *Island* (3D without a graphics card), AI kernels, primes, sorting, video and audio encoding
- **Memory:** bandwidth and latency from L1 to DRAM
- **Drive:** 50 MB one after the other and random 4 KiB, without Windows' cache. Live graphs beside it show whether a drive is busy with something else
- **Local network and internet:** ping, DNS, connection time, download and upload, also for one chosen adapter

The scene opens large while it is drawn, with the card's temperature, clock and power beside it.

- **What is new:** after a run of only some tests their results carry a NEW badge and the sections with new results a counter, and older results say how old they are. A row on top shows the new numbers with their change
- **History:** 200 runs of each test on each device, with a curve, the best, the average and the first number. Only runs with the same settings are compared. On a full screen the curves stand beside the results of memory, drives and network
- **Picture:** all results with the scenes and the hardware as a PNG file or in the clipboard, without names or addresses

### PC check

In the row of the benchmarks: what one should look at before buying a laptop or PC, new or used. Up to 17 steps, only those this PC has parts for, about 20 minutes, and a check can go on another day. Runs from a stick without installation.

- **What is in it:** the parts as the PC itself reports them, to compare with the offer; one memory module instead of two, memory below its speed, a processor that was only a sample
- **Whose it is:** joined to the network of a company or its cloud, managed from afar, registered for the setup of a company (Autopilot), a program against theft, passwords in the firmware, Windows activated or kept alive by a key server, the security chip
- **Keyboard:** drawn with the letters of the language in use, with or without number pad, American or European; every key exactly, also left and right Shift, the arrows and the number pad. Finds keys that write twice and keys that do not let go
- **Touchpad and mouse, touch screen:** a field to paint, all buttons, wheel, one click that counts twice, a pointer that moves by itself, fingers at once
- **Screen:** maker, size, week it was made, range of colours, and eleven colours and patterns over the whole screen
- **Speakers, microphone, camera, fingerprint:** left, right, both, a slide from 60 Hz to 14 kHz; five seconds of recording to listen to; the camera program of the system; whether the sensor notices a finger
- **Sockets:** every USB socket that can be reached, by type, with the speed of what is in it; charger, second screen, network cable
- **Wi-Fi and Bluetooth, battery, drives:** signal and speed, what is left of the capacity, charges, month it was made, how long it lasts without the charger, everything about the drives
- **Memory:** six patterns through half of the free memory for about a minute, and the memory test of Windows for the rest
- **Under load:** processor and graphics card for two minutes, with the curves of their heat and the clock that is left when everything is warm
- **Case and hinges:** a list for the eyes, the serial number, and the page of the maker about the warranty
- **Fitness report:** 100 points less 3, 8, 18 or 45 for every flaw, each with what it means; "good to buy", "good, with small flaws", "only at a lower price" or "better not". As a picture, as a page to print, as text. Neither your name nor the serial number is on it. All reports stay in a list, so that several PCs can be compared

### System

Everything about the hardware, like CPU-Z: processor with caches and instruction sets, memory modules, mainboard, BIOS, graphics cards, drives with NVMe data and PCIe generation, battery.

## Windows of Pulse

- **Window** with all pages, cards arrange themselves in one to four columns
- **Full screen** (`F11`): a dashboard in your own arrangement, nothing scrolls but the cards that hold more than they show
- **Search** in every list of programs, with a small field behind its title: by name, file and signer, on the FPS page also by the title of the window. `Ctrl+F` leads there, `Enter` takes the first line, `Esc` brings all of them back
- **Bar:** a slim strip or a small block
- **Widget:** a window of its own, 29 kinds of tiles on a grid, any shape, with its own colour, opacity and pace. The tiles fill the window at every size. It can stay alone when the main window is closed, and Pulse then reads much less
- **Overlay** for games: nine places or dragged anywhere, size, opacity, and nine lines to choose from. `Ctrl+Shift+O`
- **My PCs:** the other PCs of the user beside this one, each with load, temperatures, memory, traffic, a GPU job and the worst finding, and everything about the chosen one: curves of the last minutes, graphics cards, busiest programs, drives, findings. A click on the name of the PC at the top left opens it. Address and code of this PC stand on top, and a click copies them. A PC is shown only when its owner switches that on, and only to PCs that know its code; everything on the line is sealed (ChaCha20-Poly1305, a key for every connection). They can look, and change nothing
  - **In my network:** the same network or tunnel. Pulse finds the others by a question into the network, or by an address
  - **Over the internet:** the code is enough, and no port has to be opened. Each PC leaves one sealed letter in a mailbox at ntfy (or a server of your own) whose name follows from the code, learns its outside address from a STUN server, and then both open the way to each other at the same moment. From then on the numbers go directly from PC to PC, at most one reading a second with about 1 KB, so up to 4 MB in an hour, and only while somebody looks. Where two networks let nothing through directly, sealed letters bring the numbers: every minute at first, every 20 minutes later. Pulse sends at most 100 letters a day, so that your alerts on the phone keep their share of what ntfy allows
- **Network details** above the page (from the bar and the widget in a window of their own): traffic of up to 24 hours, all programs with a pattern (*uploads nonstop*, *regular signal* with its rhythm, *bursts*, *active*), where each one sends to with name, owner of the address and service, which ones have no valid signature, all open connections, the adapters, and what is blocked
- **Devices** in the network details: everybody else in the own network with name, kind, maker, address, first and last seen, drawn around the router. New ones are marked and can be announced. They can be given names, a sleeping PC can be woken up. Every network is asked only after a yes
- **World map** in the network details, on the Network page and as a tile: a line to every place, light in the direction of the data, zoom with the wheel, drag to move. A click on a line opens its programs, servers, speeds of the last two minutes, distance and answer time. Places come from lists inside the program: the names of servers, what operators and clouds publish, and the countries of the registries. Addresses that answer in many cities at once (Cloudflare, Google and others) stand near your PC, and so does a server that answers faster than its supposed distance allows. Without administrator rights it shows the open connections, with them also how much goes where
- **Icon next to the clock** with the load of the graphics card, the processor or a temperature, and on laptops with a charge limit a battery icon beside it

## Where the numbers come from

| Source | What it gives |
|---|---|
| Windows performance counters | processor, memory, drives, network, load of the graphics engines by program, thermal zones |
| NVML, the library of `nvidia-smi` | load including CUDA, memory, temperature, power, clocks, throttling, encoder, PCIe, programs (NVIDIA) |
| DXGI | name, memory and identity of every graphics card |
| Event tracing for Windows | every frame of every program, the traffic of every program with its addresses and the names it asked for, and the files that programs open and read (administrator) |
| Windows' record of the data used (the one behind *Settings > Network > Data usage*) | what every network carried in each hour, and what every program used on each day, for the last 60 days |
| ICMP echo | ping, jitter and loss to the internet and the router, once a second |
| Connection tables, adapter list, WLAN API | connections with their program, addresses, Wi-Fi |
| Lists inside the program (December 2026) | company and place of an address: registries, network operators, cloud providers, airports; the map itself from Natural Earth |
| Battery driver, firmware | charge, rate, voltage, wear, charge limit, fan speeds |
| NVMe health log and identify data, SATA identify data and SMART | wear, spare, errors, temperature, limits of the drive, its link, whether it borrows memory of the PC |
| Descriptions of the screens (EDID), USB hubs | maker, week and colours of a screen; sockets and the speed of what is in them |
| SMBIOS, CPUID, PCI | mainboard, memory modules, processor, link speeds |
| Windows' event log | crashes, driver resets, hardware errors, updates, how long the starts took |
| Heads of program files, lists of programs in the registry, Task Scheduler, Windows' Security Center | missing DLLs, dead entries, virus scanner and firewall |
| Recording sessions of the sound system, Windows' reports about its cameras, and its list of permissions where programs may read it | who uses the microphone and the camera; from the list also the location and what happened before |
| Signatures of the program files | who vouches for a program |
| Handles and pool memory of the kernel | what is never given back, and whose it is |
| ARP, mDNS, NetBIOS, SSDP | the devices of the own network |

Fast values are read at every step, slow ones every 2, 10 or 30 seconds. That keeps Pulse light.

## Diagnosis rules

- **GPU:** slowed down by heat, hot, throttled by hardware or power, memory full, card waits for the processor, job without work, held back by memory bandwidth, PCIe link below its best, a card asleep or missing
- **CPU:** saturated (and by whom), time lost to drivers, clock below its base under load, long queue
- **Thermal:** hot zones, passive cooling
- **Memory:** nearly full, commit nearly full, heavy paging, a program that grows, handles that are never given back
- **Storage:** slow answers, critical warnings, media errors, wear, no spare, hot, volume nearly full
- **Network:** line full, errors, packets sent twice, loss, unsteady ping, slow router
- **Power:** battery critical, hot or worn, high draw, a GPU job on battery, energy saver while plugged in
- **FPS:** stutters, uneven frames, held back by the graphics card or by the processor
- **System:** restart pending, recent crashes, very long without a restart, the worst that Windows health has found

The limits can be changed under *Settings > Warnings*.

## Alerts

GPU job finished, failed, stalled, loss not a number, on battery during a job, GPU memory nearly full, GPU or processor too hot, driver reset, hardware error, crash or power cut, drive reports a problem, memory nearly full, drive nearly full, internet lost, weekly report ready, scheduled cleaning done, a game is over with its frame rate, planned shutdown in one minute, a program uses the camera or the microphone, a program worth a look, a new device in the network, Windows needs a repair, most of the data limit is used, the data limit is used up, a GPU job was paused on battery or goes on.

As a notification of Windows, with a sound of your choice, or on the phone through ntfy, Telegram or Discord. With quiet hours, and every message can be tried. When the answer of the service gets lost, Pulse asks whether the message has arrived before it sends it once more. Before "Internet lost" a second question goes out, and a line that comes and goes makes one message instead of many.

The page shows how near every value is to the limit you gave it: graphics memory, temperatures, memory in use and the free space of each drive.

## Settings

- **General:** start with Windows, as administrator, what opens, what the close button does, icon next to the clock, pace (from four readings a second to one every ten seconds), movement, new versions and the release notes of all versions
- **Look:** dark, light or like Windows, any accent colour, size of everything, columns, units
- **Layouts:** tiles on top, arrangement of dashboard, board and bar, the widget with colour, opacity and pace
- **Overlay:** place, lines, size, background, preview in real size
- **Readings:** FPS and data use, history of the games, ping target, history and how long it is kept
- **Load monitoring, Alerts, Benchmarks, Warnings, Data**

## Command line

| Option | What it does |
|---|---|
| `--widget`, `--board`, `--bar`, `--dashboard` | how Pulse starts |
| `--tab <page>` | overview, diagnosis, gpu, cpu, memory, storage, network, data, power, fps, training, history, screen, reliability, windows, privacy, alerts, processes, clean, optimize, control, bench, system, settings |
| `--section <name>` | a section of a page: `Overlay` in the settings, `History` with `--tab fps`, `Starts` with `--tab reliability`, `Trail`, `Senses` or `Ways` with `--tab privacy`, `Map` or `Devices` with `--network` |
| `--overlay`, `--settings`, `--network`, `--pcs` | opens that as well |
| `--share` | shows this PC to your other PCs. On Linux without a window: it prints address and code, and says who looks |
| `--share --internet` | the same for PCs anywhere else, which need only the code |
| `--edit` | starts with the arrangement of the tiles |
| `--fps` | measures frames (administrator) |
| `--bench cpu,ram,storage,gpu,lan,web` or `all` | starts benchmarks |
| `--bench-view gpu`, `--pi-seconds 10` | a section of the benchmarks (`check` for the check of a PC), length of the pi test |
| `--interval 500`, `--theme dark`, `--size 1100x800`, `--maximized`, `--tray` | pace, theme, size, only the icon |
| `--screenshot file.png --delay 10` | saves a picture and ends |
| `--software` | the processor draws instead of the graphics card; Pulse does so by itself where OpenGL is missing |
| `--quit` | asks the running Pulse to save and quit |

One Pulse runs at a time: a second start brings the first one to the front.

## On Linux

The same program for x86-64 Linux with glibc 2.28 or later, under X11 and Wayland, without root.

- **As on Windows:** the pages Overview, Diagnosis, GPU, CPU, Memory, Storage, Network, Power, Load monitoring, History, Alerts, Processes, Clean, Control, Benchmarks with the check of a PC, System and Settings, screen time, the widget, the bar, the full screen, profiles, updates
- **Graphics cards:** NVIDIA through its own library, AMD and Intel through the kernel (load, memory and programs, temperature of AMD cards)
- **Send a command:** all 31 signals of Linux, `nice`, `ionice`, `taskset`, pauses for a while and restarts: 57 commands
- **Limits:** processor and memory of a program, through control groups of systemd
- **Charge limit:** where the kernel offers it (`charge_control_end_threshold`); the change asks for the password
- **Packages:** `.deb` for Debian, Ubuntu, Linux Mint and what comes from them, `.rpm` for Fedora, Red Hat, Rocky, AlmaLinux, CentOS and openSUSE, one for Arch, Manjaro and EndeavourOS, one for Alpine (built for musl), a flake for NixOS, and one file with an install script for all others
- **Data usage:** Linux keeps no such record, so Pulse counts with the counters of the adapters, from the day it is started first. What passed while Pulse was closed is added, too, except for the time between closing Pulse and switching the PC off. By network, not by program
- **Without a screen:** `--share` needs none of the libraries of a desktop
- **Not there yet:** FPS with its history and the overlay, the benchmark and the best clock of the graphics card, the reliability page, Windows health, Optimize, the leak finder, the signatures of programs, the firewall, the traffic of each program (the world map shows the open connections), the icon in the panel. Screen time needs X11, Hyprland or Sway, and knows programs but not websites

## Files and privacy

Everything lies in the folder `Pulse-data` next to the program: settings, history, screen time, the data used (a small text file for each day in `data-use`), where it went (the same in `trail`, for 60 days if you say nothing), records of GPU jobs and game sessions, benchmark results and reports. If that place cannot be written, Pulse uses `%LOCALAPPDATA%\Pulse`. On Linux it is `~/.local/share/pulse`. The installed Pulse always uses that place. Delete the folder to begin anew.

There is no account and no telemetry. Pulse goes to the internet only for the ping (also of the servers on the world map while it is open), for an internet benchmark you start, for a second question when the ping stays without an answer, for messages to your phone you set up, and once a day to GitHub to look for a new version (can be switched off). In your own network it asks for the devices only after a yes. It shows this PC to your other PCs only when you switch that on: in the own network, and with a switch of its own over the internet.

What it changes outside its folder is what you ask for yourself: the start with Windows and rules of the firewall, both of which are taken back in Pulse, and repairs of Windows. The copies of what was taken out of the registry lie in the folder too.

## What it cannot do

- **AMD and Intel graphics cards:** load, memory and programs are read, temperature, power and clocks are not yet
- **Processor power and the temperature of single cores** would need a driver in the kernel of Windows. Pulse shows the thermal zone instead
- **Power of the whole PC** is known only on battery
- **Fan speed:** read on HP laptops, set only on NVIDIA cards with a fan of their own whose driver allows it
- **World map:** the lists know the city of servers in clouds and of many networks, of others only the country. They are as old as this version of Pulse
- **Overlay:** never over exclusive full screen, because that needs code inside the game
- **Check of a PC:** it cannot look into the case, and no drive tells the day it was made. The test of the memory reaches what is free; the one of Windows, for which the PC starts anew, reaches the rest. What a company has done to a PC that was wiped shows only when Windows is set up anew with the internet on
- **Clock of the graphics card:** held only on NVIDIA cards and on Windows, while Pulse runs
- **Repairs of Windows** use the tools that Windows has. What they cannot put right, Pulse cannot either, and it says so
- **Crashes** are explained from what Windows wrote down. It names the file in which a program fell over, which is mostly but not always the one to blame
- **Leak finder:** it names a driver by its marks on the memory. When a driver uses only those of Windows, it says so instead of guessing
- **Devices of the network:** phones hide their maker, and a device that answers nothing at all stays invisible
- **Limits, pauses and hidden windows** end when Pulse closes. The charge limit goes on. While a laptop is switched off or asleep it charges as usual
- **Screen time** counts only while Pulse runs, and websites only where the browser shows the address
- **Data usage** counts what goes through the adapters, also inside your own network, for example copying to another PC. What Windows cannot assign stands under *Windows and others*. A tunnel (VPN) counts through the adapter it uses
- **Where your data goes:** what is in the data is encrypted and stays unknown. Addresses are known from the first day with Pulse on, and only while it runs. A file that a program takes into its memory as a whole shows as *opened*, without an amount. Something that hides in the core of Windows could hide from Pulse, too, and who records the screen Windows does not tell reliably
- **Paused jobs** stay in the memory. When the battery runs empty, they are lost like everything that is open
- **CUDA inside WSL2:** the load is right, the programs are not visible
- **Rated speed of a drive and the timings of the memory** are not told by the hardware. The benchmarks measure instead
