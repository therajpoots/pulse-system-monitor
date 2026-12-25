# What is new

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
