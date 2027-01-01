# What is new

## 0.16.0 - 2027-01-02

Every part of the PC comes up behind its tile.

### New

- **Point at a tile, and its part moves behind the numbers**, now for all of them and no longer only for processor and graphics card: a memory module that is lit as far as it is full, an SSD with data on its lanes or a hard disk with its platter and arm, a turning globe with what is loaded in green and what is sent in blue, a battery that fills or empties, the current from the wall, a screen for the FPS, a tray for the data of the day, and the list of what runs. The busier a part is, the faster it moves
- **The same in the lists of programs:** memory, GPU memory, disk and network have their picture behind the number, as CPU and GPU had before. Each moves as fast as that program uses it
- Every tile has the colour of its part, so that you find memory, drive or network without reading

## 0.15.0 - 2027-01-02

See your other PCs from anywhere.

### New

- **My PCs over the internet.** Until now another PC had to be in the same network. Switch *Over the internet* on there, type its code here, and it stands beside yours with load, temperatures, memory, GPU jobs and everything Pulse finds, wherever it is. No port has to be opened in the router, and there is no account. The two PCs find each other with one sealed letter each, which a mailbox at [ntfy](https://ntfy.sh) hands on, and then the numbers go directly from PC to PC, sealed with the code
- **Address and code of this PC** stand on top of *My PCs*. A click copies them
- **For servers:** `pulse-system-monitor --share --internet` shows a Linux server without a screen to your PC at home. The code it prints is all you need
- A PC in your own network can be followed over the internet as well, for example when you take the laptop along

### Better

- Two buttons on top of *My PCs* say from where this PC may be seen: in your network, over the internet, both or not at all. Each says at once whether it works
- When two networks let nothing through directly, the numbers still come, in a sealed letter every minute and later less often
- A PC keeps the name it has told, so that one that is switched off is no longer called by its address
- **Ways into this PC** names Pulse itself, too: from where it shows this PC, and who looks at the moment

## 0.14.0 - 2027-01-01

Processor and graphics card are told apart at a glance.

### New

- **The colours of the makers.** The processor is blue when Intel has made it and red when it is from AMD; the graphics card is green for NVIDIA, blue for Intel and red for AMD. Tiles, dials, graphs, lists, the overlay over games, the widget, the number next to the clock and the cards of *My PCs* all use them, so that you see which part is meant before you have read a word. Where both parts are from one maker, the card has the lighter tone in graphs that show both
- **Point at a tile, and its part comes up behind the numbers:** the processor with the tracks of its board, or the graphics card with its fans. The busier it is, the faster it moves. The picture fades towards the words, and the words get brighter and a dark edge, so that they stay in front
- **The same in the list of processes:** point at a program, and a small processor comes up in its CPU cell and a card with three fans in its GPU cell. Each moves as fast as that program uses it, and stands still when it does not. The headings of both columns have it too, and so have the programs on a graphics card, the heaviest programs and the FPS page
- **The graphics card has a sign of its own:** two fans on a board. Until now it had the same chip as the processor

### Better

- **GPU no longer reads like CPU.** The G in the letters of Pulse had no bar and looked like a C; now it has a clear one
- Memory is purple on every page, because blue belongs to the processor

### Fixed

- A card like *AMD Radeon RX 7800 XT* had only a dot as its sign, and a processor like *Ryzen 7 5800H with Radeon Graphics* got the sign of a graphics card

## 0.13.1 - 2027-01-01

The search finds every running program.

### Fixed

- **The heaviest programs of processor, memory and drive:** the search looked only at the hundred that need the most. Now it finds every program that runs, also one that does nothing at the moment

## 0.13.0 - 2027-01-01

Find a program in every list.

### New

- **Every list of programs can be searched.** From four lines on, a small field stands behind the title: type a few letters, and only what fits stays in the list. It looks at the name, the file and who has signed the program, on the FPS page also at the title of the window. Enter takes the first line, the cross or Esc brings all of them back. It is there for *Where your data goes*, data usage, FPS and the games so far, screen time and websites, camera and microphone, programs worth a look, programs at rest and in the background, what starts with Windows and what holds the start up, the programs on a graphics card, and those that need the most processor, memory and drive
- **`Ctrl+F`** leads to the search field of a page, and from there to the next one

## 0.12.1 - 2026-12-31

The two new pages say nothing calming any more that Pulse does not know.

### Fixed

- **Sign-ins from outside:** without administrator rights the page said that nobody had signed in. Windows only does not show that list then, and now the page says so. It also tells how far back the log reaches, and warns when somebody has emptied it. A PC that opens its own shared folders is no guest, and neither is somebody who only asks which PCs there are
- **Names that the hosts file leads elsewhere** had a button to the wrong setting. It shows the file now, and names that go to the same place stand in one line
- **Added certificates:** the button opens the list from which they can be taken out
- *Nothing went out while nobody was here* and *every program carries a valid signature* only stand there when that is known for all of it

## 0.12.0 - 2026-12-31

Was somebody spying on me? A page that shows where every byte went, and another one that shows who could get in.

### New

- **Where your data goes**, the first page under *Privacy*: every program with what it has sent and received in the last day, week or month, and how much of that went out while nobody touched the PC. Click a program to see the computers it talked to, with company, country, amount and time, the hours of every day on one picture, who has signed it, and whether it used the camera or the microphone. Programs, amounts and hours of the last weeks are there from the first minute, because Windows has counted them; the addresses are written down from now on, with their amounts when Pulse runs as administrator
- **Worth a look:** programs that nobody has signed and that send, and programs that have opened the folder where a browser keeps your passwords and cookies, are marked with every reason. What you know you mark as known
- **Which of your files does it read?** Switch it on, and Pulse writes down which files of yours every program opens and reads: the names and how much, never what is in them
- **Ways into this PC:** shared folders, Remote Desktop, AnyDesk, TeamViewer and 35 other programs for remote control, sign-ins from other devices, accounts, SSH and other services, the firewall, programs that are open to the network, proxies, certificates that somebody has added, and who learns which websites you open. What is open stands on top, each with the button that leads to its setting
- **A message** when a program sends more than 500 MB while nobody is at the PC
- **To check it elsewhere:** *Save as a table* writes every program, address, hour and file into a list for Excel, and a right click on an address asks a website whose it is

### Better

- The names of the servers are those the programs have asked for. Before, Pulse could only ask an address for its name, and many have none
- The traffic of each program is counted as soon as Pulse runs as administrator, also when no frames are measured
- On a processor core all of this costs a few thousandths: 0.1 to 0.2 seconds more while 211 MB were loaded and files were read 224,000 times

### Fixed

- Some programs had a few wrong letters behind their name, such as the NVIDIA App

## 0.11.1 - 2026-12-31

The update with one click opens the new version again.

### Fixed

- **"The new version did not start: The handle is invalid"** came after Pulse had looked into the terminal of a GPU job to read its progress. From then on it could start no other program until it was closed. The same fault kept a planned shutdown after a training from happening, and *Restart it*, *Show the file* and Ctrl+C under *Send a command* from working
- Coming from 0.11.0 or older, that message can appear one last time. The new version is in its place then: close Pulse and open it again

### Better

- When a new version does not open by itself, the window says what to do, and another try does not load the file again
- When Windows refuses a planned shutdown, a notification tells you

## 0.11.0 - 2026-12-31

How much data does this PC use, and for what? And a training that waits when the power goes.

### New

- **Data usage**, a page of its own: how much was downloaded and how much uploaded today, yesterday, in the last 7 and 30 days, this month, last month and since the start of the PC. As bars by the hour, the day or the month, by program, by network, and by the hour of the day. Windows has been counting for two months already, and Pulse takes that over, so the page is full from the first minute
- **Data limit** for internet that is sold by the gigabyte: what is left, how much that is for each day, and the day on which it will be used up at this pace. A message comes at 80 % and when it is over. It can count a single network only, such as the phone that shares its internet
- **Save as a table**: every day, network and program, for Excel
- **GPU jobs pause on battery**: when the charger goes off, a training or a render stands still with everything it has in the memory, and goes on where it stopped when the power is back. At once, or only when the battery is down to 50 % or 20 %. Switch it on under *Load monitoring > GPU jobs on battery* or in the menu next to the clock; a right click on any other program adds it, too
- **Tiles** for the widget and the dashboard: the data of today and this month, what is left of your limit, and the last 30 days

### Better

- The row of tabs stays in one line on a full-HD screen, also when an alert puts a number on it
- **Load monitoring** notices when a script counts its steps over the whole run and not anew in every epoch. The share done, the time left and the curve of the loss are right then, too

## 0.10.1 - 2026-12-27

Words that are easier to read in the light theme, and a widget that uses its whole place.

### Better

- **Light theme:** yellow, green, blue and orange words have a deeper shade, so that they can be read on white. Bars and curves glow as before
- **Widget:** in high tiles the curve fills the place below the words, over the whole width
- **Widget with a background of your own:** it takes the dark or the light look that suits the colour, and its words stay readable on it
- **Heavy loads** shows the names of the programs in narrow tiles, too: the three lists stand below each other there, and on the dashboard the bars lie behind the words
- Small grey words are a little stronger in both themes

### Fixed

- In a flat battery tile the line below the battery lay on top of it. Now its power and the time left stand next to the percentage
- **Linux:** Pulse has its picture in the menu after the one-line installation, also when GitHub does not hand the picture out at that moment

## 0.10.0 - 2026-12-27

Is this laptop worth its price? A check for everybody who buys a PC, new or used, and everything there is to know about the drives.

### New

- **PC check**, in the row of the benchmarks: up to 17 steps with moving pictures, what to do and what to look for. Every key, touchpad and mouse, touch screen, fingerprint sensor, eleven colours and patterns over the whole screen, speakers, microphone, camera, every USB socket, Wi-Fi and Bluetooth, battery, drives, memory, two minutes of full load, and the case. Works from a USB stick without installing anything
- **Whose is it?** The check finds out whether the PC still belongs to a company that could lock it, whether a password guards its firmware, and whether Windows is paid for
- **Fitness report** with a score. Every point that is missing belongs to a flaw that is named, with what it means for the price. As a picture, to print or as text, and all reports stay in a list to compare several PCs
- **Drives in full**, on the pages Storage and System: NVMe, SATA SSD or hard disk, PCIe or SATA generation, DRAM cache or none, memory cells, brand, model and the year it came out, with a moving drawing of each kind
- **SMART data of SATA drives**: replaced and unreadable places, hours, life left, and a plain verdict

### Better

- The microphone watch does not announce the five seconds that you record yourself in the check

## 0.9.0 - 2026-12-27

What is broken in Windows, with the button that repairs it, and more room for the program in front.

### New

- **Windows health**, a page of its own: programs that crash and why, missing DLLs and the package that brings them, damaged system files, updates that fail, dead entries in the registry, and whether the PC is protected. Every finding says what it means and has a button that helps, and a graph shows what went wrong in the last 30 days
- **Repairs** after one question of Windows: its own files, the file system, Windows Update and the network, with a restore point first where Windows allows one. Before a dead entry leaves the registry, a copy is saved that brings it back with a double click
- **Optimize**, the memory: which programs keep memory although nobody has used them for five minutes. One click takes it back and says how much really came free, and if you like it happens by itself when the memory gets tight
- **Optimize**, the processor: while it is busy, programs in the background step back so that the one in front goes first, and they come forward again when it is calm. Sound, games' guards and Windows itself are left alone
- **Release notes** of every version, at any time: Settings > General > Release notes

### Better

- The sentences of the interface are shorter, and none of them has a long dash any more
- The installer and the update wait until the old Pulse has really ended

## 0.8.0 - 2026-12-27

Your other PCs in the same window, an eye on camera and microphone, everybody who is in your network, the best clock for the graphics card, and one command for every Linux distribution.

### New

- **My PCs:** the PC that trains, the one in the living room or a server beside this one, with load, temperatures, memory, GPU jobs and everything Pulse found there. Click the name of the PC at the top left. They talk directly to each other in your own network, sealed with a code of twelve characters, without an account or a cloud, and can only look. A Linux server without a screen shows itself with `pulse-system-monitor --share`
- **Privacy:** which program uses the camera or the microphone, since when and for how long, with a message the moment one starts and a time line of the last weeks. The same page lists programs worth a look: without a valid signature, started from a folder where programs do not belong, or sending all the time
- **Devices in your network:** everybody else in your Wi-Fi or LAN with name, maker and address, drawn around the router, and a message when somebody new joins
- **Best clock** for NVIDIA cards on Windows: Pulse measures in about a minute how much speed the last bit of clock is worth and what it costs in power and heat. Any profile can hold the clock you like, for long jobs that stay cool and quiet
- **Starts of Windows:** how long every start took, which programs held it up, and which drivers and services were slower than usual
- **Leak finder:** what keeps the memory of Windows itself and never gives it back, and which driver is behind it
- **Look up a program** on the Network page: type a name and go straight to what it sends, where to, and its limits
- **Packages for every Linux:** next to the one for Debian, Ubuntu and Mint there is one for Fedora, Red Hat, Rocky, AlmaLinux and openSUSE, one for Arch, Manjaro and EndeavourOS, one for Alpine, and a flake for NixOS. One command installs each with everything it needs, and before every release each command runs on 19 fresh systems, from Ubuntu to Void

### Better

- The network details and the world map open above the page, like every other card, and no longer in a window of their own
- The **NEW** marks in the benchmarks appear only when you ran some of the tests, so they show where to look. After a complete run everything is new, and nothing is marked
- The network page names programs without a valid signature
- When Pulse ends by a fault of its own, the next start tells what happened, with a report that is ready to send and that you read first
- The general install command for Linux lets the package manager bring missing libraries instead of only naming them
- A Pulse that was installed as a package on Linux shows the command that brings the new version

### Fixed

- **Alerts on the phone arrived again and again**, above all on mobile networks: when the answer of the service got lost on the way, Pulse sent the same message once more every minute. Now it asks first whether the message has arrived
- "Internet lost" needs a second opinion before it is sent, and a line that comes and goes makes one message instead of many
- **The widget shrank by itself** and jumped back to its size
- **Private windows** of browsers could be counted in the screen time when the browser was too busy to answer. As long as it is not certain that a window is a normal one, nothing is written down
- An arrow key on an empty list of programs ended Pulse, and so could a chart in a very narrow card
- The number of handles on the Memory page counted those of Windows itself twice

## 0.7.4 - 2026-12-25

Pulse on small screens, like that of a 14-inch laptop at 150 % or one with 1366 × 768 pixels.

### Better

- **Pages:** three columns fit there now, and a page whose cards would be cut to a few lines each scrolls as a whole instead
- **Dashboard:** fewer and higher rows, so that nothing in them is cut. "Reset layout" gives back the one that suits the screen
- On a very large screen the curves of the benchmark runs fill their card

### Fixed

- On a small screen the hint about the keys lay on the facts about the PC, the clock was cut, and the title of the network tile lay on its numbers
- When a great many connections open at once, the list of connections can no longer be empty for a moment

## 0.7.3 - 2026-12-25

The benchmark pages before their first run, and small corrections.

### Better

- **Before the first run** the page of the graphics test says what each of its twelve tests measures, and the page of the memory test shows what the memory is doing right now
- On a large screen Pulse looks at every arrangement of the cards of a page and takes the best

### Fixed

- In a narrow window the choice of the network adapter ran out of its card on the benchmark pages
- The small line below the graphics card, in the widget and on the dashboard, ended in half a word. It begins with the traffic of the card now and leaves out what has no room; the pointer shows the rest
- A row of facts that needs a second line no longer begins it with a dot

## 0.7.2 - 2026-12-25

The benchmark pages use the whole screen, like all others.

### New

- **Live drives:** the storage benchmark shows what all drives are doing right now, because one that is busy with something else measures slower

### Better

- **No card stands half empty on a large screen:** numbers, bars, pictures and lists of facts take the height their card has, and cards move to the column that would stay empty
- The pictures of the graphics test fill their card, and none of them is cut
- The live graphs of a network page are all equally high

## 0.7.1 - 2026-12-25

Every page looked at again, in every size of the window: what was cut has room now, and what stood half empty is filled.

### New

- **Now and your limits:** the page Alerts shows how near the temperatures, the memory and the free space of every drive are to the limits you gave them
- **All runs so far:** on a full screen the curves of all runs stand beside the benchmark results of memory, drives and network

### Better

- **The world map is twice as wide** on a full screen, so that the whole world fits in
- **A larger window keeps the page that is open;** only the overview becomes the dashboard, and back
- **Full screen:** where the cards of a page do not all fit, only the longest one scrolls and the others stay whole. Cards move to the column with room before anything is cut
- **Cleaner:** the page shows what Pulse looks for as tiles that light up during a scan, the folders it finds are called by their program ("Edge: Code Cache"), and the tools of Windows say what they do
- **Benchmarks:** numbers and pictures fill their cards, and the results come before the facts about the hardware
- A line that is too long loses whole statements, not half a word, and a long value gets more room instead of dots
- The GPU page has its engines and clocks in two columns, and graphs below them
- What was said twice is said once: the modules on the Memory page, the cards on the System page, the sum of all drives beside a single one
- A narrow widget keeps its name clear of its buttons

### Fixed

- The memory benchmark showed 0.0 GB/s when only the latency had been measured
- The lists of the heaviest programs scrolled inside a page that scrolls itself

## 0.7.0 - 2026-12-25

Where in the world your data goes, and how every game ran.

### New

- **World map of the internet traffic:** a line from your PC to every place it talks to, with light that runs the way the data goes. Green comes in, blue goes out. Click a line for its programs, servers, speeds, distance and answer time. It is on the Network page, large in the network window, and a tile for the dashboard and the widget. Where a server stands is looked up on your own PC, nobody is asked
- **History of your games:** while the frame rate is measured, every session is kept with its average, 1 % and 0.1 % lows, stutters, temperatures and its whole curve. See how a game changes over the days, compare two sessions, write down what you changed, and save everything for Excel
- **A short message when a game is over:** how long, how many frames per second, how evenly. It can be switched off under *Alerts*

### Better

- After *Restart as administrator* the network window comes back on the same page
- The speeds on the network tile of the dashboard are no longer cut off

## 0.6.1 - 2026-12-25

Two more ways to install Pulse.

### New

- **One line for Linux:** a command for the terminal installs Pulse on any x86-64 distribution, with an entry in the menu and without root
- **Pulse.msix:** Pulse as a package for Windows 11, beside the installer and the portable file

Both are explained in the README.

### Better

- Installed as a package, Pulse looks for new versions on GitHub. Only the one from the Microsoft Store leaves that to the Store

## 0.6.0 - 2026-12-25

Pulse runs on Linux, switches the PC off by plan, shows the charging next to the clock, and its benchmarks remember.

### New

- **Linux:** the same program for x86-64 Linux, one file without an installer. What is missing there is in the README
- **Shut down by plan:** shut down, restart, sleep or hibernate in a while, at a time, when a program or a download is done, or when nobody is there. A minute before, a window asks
- **A battery next to the clock:** a small icon shows what the charging does. A click on it or `Ctrl`+`Win`+`B` switches between your charge limit and 100 %, from any program and also while Pulse is closed, and a short message says how it stands. For laptops with a charge limit, on Windows
- **Installers:** `Pulse-Setup.exe` for Windows and a `.deb` package for Debian, Ubuntu and Mint, beside the portable files
- **NEW badges on benchmark results:** run only some of the tests, and what they measured is marked, on the page and on the buttons of the sections. Older results say how old they are
- **Benchmark history:** every run of every test is kept. Click a result to see its curve, the best and the average number and all runs
- **Results as a picture:** all numbers with the scenes and the hardware in one picture, to save or to copy. Names and addresses stay out of it
- **Cleaning by itself:** every day, week or month at the hour you choose, only the caches you choose. It waits while a game or a GPU job runs, and lists what it removed

### Better

- **Opens on every Windows:** without a graphics driver, in a virtual machine and over Remote Desktop Pulse did not open and did not say why. Now the processor draws there
- When the server of the internet test refuses, Pulse says why and what helps
- The power page of a PC without a battery shows only what is there
- An adapter that does not tell its speed no longer reads "link down"
- Pulse is open source now, under the MIT licence

### Fixed

- Where Windows is set to light colours, some buttons, letters and gaps did not follow the look of Pulse
- After a run with other settings the results of the skipped tests showed the wrong number of threads
- Results older than a day showed only a time of day instead of the date
- `--bench` on the command line ran all tests, also those that were switched off
- A scroll bar without use on the pages Processes, History and FPS

## 0.5.0 - 2026-12-25

The first version on GitHub. From now on Pulse finds new versions by itself and installs them with one click.

### New

- **Send a command** to a program: 49 commands with their Linux names beside them, from interrupt and pause to priority, processor cores, memory, windows and sound
- **Battery charge limit:** the battery stops at 50 % or any level you choose, and the laptop runs from the charger. Shown only where the laptop's firmware allows it
- **Screen time** for every program and every website, by the hour, day, week and month
- **Benchmarks** with new 3D scenes that open large while they render: a city at dusk, a path-traced studio, a mountain lake, colliding galaxies
- **Updates:** a new version is offered with its notes, checked by its fingerprint and installed with one click

### Better

- The widget and the board fill their window at every size, without empty places
- The charge of the battery stands on a plate of its own, so nothing runs through the digits
- A changed charge limit is in force at once
- The lists of the cleaner line up, show whole numbers and the date of each file

### Fixed

- Lines of a menu could not be clicked on their words, only beside them
- The cleaner counted the Discord cache twice
- The card "What the rules watch" of the diagnosis stayed empty in a small window
- "-0.0 h" in the history when the graphics card had no work
