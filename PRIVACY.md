# Privacy

Pulse has no account, no advertisements, no telemetry and no analysis of its users. The people who make it receive nothing about you or your PC.

## What Pulse keeps, and where

Everything Pulse reads stays on your PC, in one folder: `Pulse-data` next to the program, or `%LOCALAPPDATA%\Pulse` when it was installed. For the version from the Microsoft Store it is the folder that Windows sets aside for the app, on Linux `~/.local/share/pulse`.

- your settings, and a history of readings such as load, temperatures, network speed and frames per second
- alerts, records of GPU jobs and of game sessions, and results of benchmarks
- the time you spend with programs and websites, only if you switch the screen time on. Of a website only its name is kept, such as `youtube.com`, never the page or what you search for. Programs and websites can be left out. Private windows (InPrivate, Incognito) are not counted, and as long as it is not certain that a window is a normal one, nothing is written down
- how much was downloaded and uploaded, by the hour, with the name of the network and of the program. Windows counts this anyway; Pulse asks it and writes it down. It never sees what the data was, or where it came from. *Settings > Data* switches it off and deletes the days
- where your programs send data: for every program the names and addresses of the computers it talked to, how much and when, and whether anybody was at the PC in that hour. Of browsers only the company behind a website is kept, never the website. The days are deleted after 60 days, or when you say so; *Settings > Data* switches it off
- which of your files each program has opened and read, only if you switch it on: the name of the file, how much was read and when, never what is in it
- which program used the camera or the microphone, and when; where Windows tells it, also the location. Pulse asks the system who is using them, and writes it down so that you can look it up. What they pick up is never touched
- the checks of PCs you made: the parts of the PC, the flaws and the measured values, so that you can go on later and compare. In the check of a PC you can press *Record*: only then Pulse listens to the microphone, for five seconds. The recording stays in the memory, is never saved or sent, and is gone as soon as you leave that step. Pulse never opens a camera itself (the check opens the camera program of the system), and of the fingerprint sensor it only learns that somebody has touched it. While the keyboard is checked Pulse sees which keys are pressed in its own window, and keeps only which of them have worked
- the names and addresses of the devices in your own network, so that a new one is noticed
- the signatures of the programs that ran, so that an unsigned one is noticed. The files themselves are only read, never sent
- copies of dead entries you took out of the registry, the results of repairs, and when memory was taken back or programs stepped back
- the picture or report you save yourself, where you save it

You can read, copy and delete this folder at any time. Uninstalling the version from the Microsoft Store deletes it too.

## When Pulse uses the internet

| When | What is sent, and to whom |
|---|---|
| While the ping is switched on | small echo packets to the address in the settings, at first `1.1.1.1` (Cloudflare) |
| While the world map is open and the ping is switched on | now and then one small echo packet to servers your programs are connected to anyway, to see how quickly they answer |
| While you look at the network pages, and while it is written down where your data goes | your PC's own DNS server is asked for the names of addresses your programs are connected to, when they have not asked for a name themselves |
| When you start the internet benchmark | made-up data to and from `speed.cloudflare.com`, and lookups of five well-known names |
| Once a day, if it is not switched off | the question for the newest version, to GitHub. The version from the Microsoft Store does not ask, the Store updates it |
| When the ping stays without an answer | one question for a connection to the same address, to `1.1.1.1` (Cloudflare) and to `8.8.8.8` (Google), before "Internet lost" is said |
| When you set up messages to your phone | the text of your alerts, to the service you chose: ntfy, Telegram, Discord or an address of your own. When the answer of ntfy gets lost, Pulse asks the same service whether the message has arrived, instead of sending it again |
| When you switch *Over the internet* on under My PCs, or look at a PC that is somewhere else | one letter to the mailbox at `ntfy.sh`, or a server of your own, so that the two PCs find each other. It holds the name of the PC and its addresses, and is sealed with your code: ntfy hands it on without being able to read it, and is asked not to keep it. The question for the address of your internet line goes to STUN servers of Google, Cloudflare and Nextcloud. From then on load, temperatures, memory, drives, traffic in numbers, the busiest programs by name, GPU jobs and what Pulse found go directly from PC to PC, sealed as well. Where the two networks let nothing through directly, the sealed numbers go through the mailbox. It is off until you switch it on, and nothing can be changed from there |
| When you press *Install it* or *Look for an update* under Windows health | the name of the package or program, to Microsoft: the installer for packages of Windows itself (winget) does this |
| When you let Pulse check Windows' own files | Windows loads good copies from Windows Update when some are damaged |
| When you click a button that says it opens a web page | your browser opens it; a search takes the name of the program or the error along, to Google. *Look up the warranty* opens the page of the maker, and you paste the serial number there yourself. *Whose address is this?* opens `ipinfo.io` with that address |

Where a server stands on the world map, and which company it belongs to, is looked up in lists inside of Pulse. No service is asked about it.

As with every connection, the other side sees the address of your internet line.

## In your own network

| When | What is sent, and to whom |
|---|---|
| While you look at the devices of your network, or want to hear about new ones | small questions such as "who has this address?" to the devices of this network, and questions for their names. Nothing leaves the network. In every network Pulse asks you once before it looks around |
| When you switch *In my own network* on under My PCs | load, temperatures, memory, drives, traffic in numbers, the busiest programs by name, GPU jobs and what Pulse found, only to a PC in your own network or tunnel that knows the code, and sealed with it. It is off until you switch it on, and nothing can be changed from there |
| When you search for another PC of yours | one question into your own network who shows itself |

## Administrator rights

Pulse runs without them. Windows asks you before it gives them to Pulse for the functions that need them, for example measuring frames, the data use of each program and where it goes, the charge limit, the clock of the graphics card, a rule of the firewall for your other PCs, or a repair of Windows.

## Questions

Open an [issue](https://github.com/therajpoots/pulse-system-monitor/issues). The source code is open, so every sentence here can be checked.

As of January 2, 2027.
