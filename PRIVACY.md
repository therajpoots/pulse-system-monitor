# Privacy

Pulse has no account, no advertisements, no telemetry and no analysis of its users. The people who make it receive nothing about you or your PC.

## What Pulse keeps, and where

Everything Pulse reads stays on your PC, in one folder: `Pulse-data` next to the program, or `%LOCALAPPDATA%\Pulse` when it was installed. For the version from the Microsoft Store it is the folder that Windows sets aside for the app, on Linux `~/.local/share/pulse`.

- your settings, and a history of readings such as load, temperatures, network speed and frames per second
- alerts, records of GPU jobs and of game sessions, and results of benchmarks
- the time you spend with programs and websites, only if you switch the screen time on. Of a website only its name is kept, such as `youtube.com`, never the page or what you search for. Programs and websites can be left out, and private windows are not counted
- the picture or report you save yourself, where you save it

You can read, copy and delete this folder at any time. Uninstalling the version from the Microsoft Store deletes it too.

## When Pulse uses the internet

| When | What is sent, and to whom |
|---|---|
| While the ping is switched on | small echo packets to the address in the settings, at first `1.1.1.1` (Cloudflare) |
| While the world map is open and the ping is switched on | now and then one small echo packet to servers your programs are connected to anyway, to see how quickly they answer |
| While you look at the network pages | your PC's own DNS server is asked for the names of the addresses your programs are connected to |
| When you start the internet benchmark | made-up data to and from `speed.cloudflare.com`, and lookups of five well-known names |
| Once a day, if it is not switched off | the question for the newest version, to GitHub. The version from the Microsoft Store does not ask, the Store updates it |
| When you set up messages to your phone | the text of your alerts, to the service you chose: ntfy, Telegram, Discord or an address of your own |
| When you click a button that says it opens a web page | your browser opens it; a search takes the name of the program or the error along, to Google |

Where a server stands on the world map, and which company it belongs to, is looked up in lists inside of Pulse. No service is asked about it.

As with every connection, the other side sees the address of your internet line.

## Administrator rights

Pulse runs without them. Windows asks you before it gives them to Pulse for the functions that need them, for example measuring frames, the data use of each program or the charge limit.

## Questions

Open an [issue](https://github.com/therajpoots/pulse-system-monitor/issues). The source code is open, so every sentence here can be checked.

As of December 25, 2026.
