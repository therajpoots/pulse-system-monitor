//! Plain words about programs: what the common ones are for, and what tells several processes of
//! the same name apart (the services of a svchost, the script of a python, the page of a browser).
//! Command lines are read once per process, on a short-lived worker, for rows on screen only.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use crate::sources::proc;
use crate::training;

/// What a program is for, for the parts of Windows and the programs people ask about.
pub fn about(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let name = lower.strip_suffix(".exe").unwrap_or(&lower);
    Some(match name {
        "system" => "The core of Windows with its drivers. Load here comes from a driver: network, drive or graphics.",
        "registry" => "Keeps the settings of Windows and of the programs in memory.",
        "memory compression" => "Memory that Windows squeezed together instead of writing it to the drive. A big number means memory is short.",
        "secure system" | "lsaiso" => "Guards passwords and keys in a part of the memory nothing else can read.",
        "smss" => "Starts the sessions of Windows.",
        "csrss" => "Part of the core of Windows. Windows stops without it.",
        "wininit" => "Starts the services when the PC comes up.",
        "winlogon" => "Signs you in, locks and unlocks the PC.",
        "services" => "Starts and stops the services of Windows.",
        "lsass" => "Checks passwords and rights.",
        "svchost" => "Shell for services of Windows. Which ones live in it is listed below.",
        "fontdrvhost" => "Reads fonts, kept apart from the rest for safety.",
        "dwm" => "Puts all windows together to the picture on the screen. Some GPU load here is normal.",
        "explorer" => "The desktop, the taskbar and the folder windows.",
        "sihost" | "shellhost" => "Carries parts of the desktop: the notification area, quick settings, the share window.",
        "shellexperiencehost" => "Draws the clock, notifications and quick settings.",
        "startmenuexperiencehost" => "The start menu.",
        "searchhost" | "searchapp" => "The search window of the taskbar.",
        "searchindexer" => "Reads new files so that the search finds them. Busy after many files changed.",
        "searchprotocolhost" | "searchfilterhost" => "Helps the search to read files.",
        "textinputhost" => "The emoji window and the touch keyboard.",
        "ctfmon" => "Keyboard layouts and typing aids.",
        "runtimebroker" => "Watches what apps from the store may use, such as the camera.",
        "applicationframehost" => "Draws the frame around apps from the store.",
        "backgroundtaskhost" | "taskhostw" | "taskhost" => "Runs scheduled work of Windows and of apps.",
        "dllhost" => "Runs a part of another program on its own, for example the preview pictures of videos.",
        "rundll32" => "Runs one function of a library for another program.",
        "conhost" | "openconsole" => "The window behind a program without graphics.",
        "windowsterminal" => "The terminal window.",
        "cmd" | "powershell" | "pwsh" | "bash" => "A command line. It waits for what it started.",
        "audiodg" => "Sound and its effects. Load here comes from the sound driver's effects.",
        "spoolsv" => "Printing.",
        "wudfhost" => "Runs drivers of simple devices such as sensors and phones.",
        "wmiprvse" => "Answers questions about the hardware for other programs. Constant load means some program asks too often.",
        "msmpeng" => "Windows Defender. It reads every file that is opened or written, and scans in quiet times.",
        "mpdefendercoreservice" | "nissrv" | "mpcmdrun" => "Part of Windows Defender.",
        "securityhealthservice" | "securityhealthsystray" => "The security page of Windows and its icon.",
        "smartscreen" => "Checks downloaded programs before they start.",
        "tiworker" | "trustedinstaller" => "Installs Windows updates. Busy for some minutes after an update.",
        "mousocoreworker" | "usoclient" | "wuauclt" => "Looks for Windows updates.",
        "compattelrunner" => "Collects data for Microsoft about how programs run on this PC. Can load the drive for minutes.",
        "widgets" | "widgetservice" => "The widgets of the taskbar: weather and news.",
        "lockapp" => "The lock screen.",
        "systemsettings" => "The settings of Windows. Apps from the store sleep while they are not shown.",
        "useroobebroker" => "Offers of Windows after setting up the PC.",
        "vmmem" | "vmmemwsl" => "The memory and processor time of Linux (WSL) or a virtual machine.",
        "vmms" | "vmcompute" | "vmwp" => "Virtual machines, WSL and the sandbox.",
        "wslservice" | "wsl" => "Linux inside Windows.",
        "nvdisplay.container" | "nvcontainer" => "Services of the NVIDIA driver: control panel, updates, settings per game.",
        "nvidia-smi" => "Reads the NVIDIA card.",
        "igfxemn" | "igfxcuiservice" | "intelcphdcpsvc" | "intelcphecisvc" => "Service of the Intel graphics driver.",
        "atiesrxx" | "atieclxx" | "radeonsoftware" => "Part of the AMD graphics driver.",
        "esrv" | "esrv_svc" | "surwinsrv" => "Intel's program that collects usage data.",
        "dptf_helper" | "ipf_helper" | "ipfsvc" | "esif_uf" => "Intel's thermal control: keeps the laptop inside its heat and power limits.",
        "onedrive" => "Keeps your OneDrive folder and the cloud the same.",
        "msedge" => "The Edge browser. It may keep running after its window is closed.",
        "msedgewebview2" => "Edge as a part of another program. Teams, Outlook and Widgets draw their windows with it.",
        "chrome" => "The Chrome browser. Every page and every extension has its own process.",
        "firefox" => "The Firefox browser. Pages are spread over several processes.",
        "brave" | "opera" | "vivaldi" => "A browser built like Chrome: one process for each page.",
        "python" | "pythonw" | "python3" => "Runs a Python script. The script is what matters: see the command below.",
        "node" => "Runs JavaScript outside a browser, often a helper of an editor or a build tool.",
        "java" | "javaw" => "Runs a Java program.",
        "code" | "cursor" => "The code editor. Extensions have processes of their own.",
        "cargo" | "rustc" => "Builds a Rust program. Full processor load is normal while it does.",
        "cl" | "link" | "msbuild" | "cc1plus" | "ninja" | "cmake" => "Builds a program. Full processor load is normal while it does.",
        "docker desktop" | "com.docker.backend" | "com.docker.service" => "Containers with Docker. The memory is taken by vmmem.",
        "steam" | "steamwebhelper" | "steamservice" => "The Steam store and library.",
        "epicgameslauncher" => "The Epic store and library.",
        "discord" => "Chat and calls.",
        "teams" | "ms-teams" => "Meetings and chat.",
        "outlook" | "olk" => "Mail and calendar.",
        "obs64" | "obs" => "Records or streams the screen.",
        "ffmpeg" => "Converts sound and video.",
        "blender" => "3D modelling and rendering.",
        "7zfm" | "7zg" | "7z" | "winrar" => "Packs and unpacks archives.",
        "pulse" => "This program.",
        _ => return None,
    })
}

/// Programs whose processes only their command line tells apart.
fn needs_a_note(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("python")
        || matches!(
            lower.as_str(),
            "svchost" | "chrome" | "msedge" | "msedgewebview2" | "brave" | "vivaldi" | "opera" | "code" | "discord" | "teams" | "ms-teams" | "steamwebhelper" | "node" | "java"
                | "javaw" | "cmd" | "powershell" | "pwsh" | "bash" | "rundll32" | "cursor" | "electron" | "claude" | "slack"
        )
}

/// What one of these processes does, from its command line; empty when that says nothing.
fn note(name: &str, command: &str, folder: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if let Some(kind) = command.split("--type=").nth(1).map(|rest| rest.split([' ', '"']).next().unwrap_or("")) {
        // programs built on Chromium
        let part = if command.contains("--extension-process") {
            "extension"
        } else if command.contains("NetworkService") {
            "network"
        } else if command.contains("AudioService") {
            "sound"
        } else if command.contains("StorageService") {
            "storage"
        } else if command.contains("NodeService") {
            "helper for extensions"
        } else {
            match kind {
                "renderer" => "page",
                "gpu-process" => "graphics",
                "utility" => "helper",
                "crashpad-handler" => "crash reports",
                other => other,
            }
        };
        return part.to_owned();
    }
    training::script_title(&lower, command, folder).unwrap_or_default()
}

#[derive(Default)]
struct State {
    /// By process id; empty when there is nothing to tell.
    known: HashMap<u32, String>,
    wanted: VecDeque<(u32, String)>,
    working: bool,
}

/// Notes of the rows on screen.
#[derive(Clone, Default)]
pub struct Notes(Arc<Mutex<State>>);

impl Notes {
    /// The note of a process once it is known; asks for it the first time.
    pub fn of(&self, pid: u32, name: &str) -> Option<String> {
        if !needs_a_note(name) {
            return None;
        }
        let mut state = self.0.lock().ok()?;
        if let Some(note) = state.known.get(&pid) {
            return (!note.is_empty()).then(|| note.clone());
        }
        state.known.insert(pid, String::new());
        state.wanted.push_back((pid, name.to_owned()));
        None
    }

    /// Reads what `of` asked for since the last call.
    pub fn read_wanted(&self, ctx: &egui::Context) {
        let Ok(mut state) = self.0.lock() else { return };
        if state.wanted.is_empty() || state.working {
            return;
        }
        let (notes, ctx) = (self.clone(), ctx.clone());
        state.working = std::thread::Builder::new().name("program notes".to_owned()).spawn(move || notes.work(&ctx)).is_ok();
    }

    fn work(&self, ctx: &egui::Context) {
        let mut services: Option<HashMap<u32, Vec<String>>> = None;
        loop {
            let Some((pid, name)) = self.0.lock().ok().and_then(|mut state| {
                let next = state.wanted.pop_front();
                state.working = next.is_some();
                next
            }) else {
                break;
            };
            let text = if name.eq_ignore_ascii_case("svchost") {
                services.get_or_insert_with(proc::services).get(&pid).map(|names| names.join(", ")).unwrap_or_default()
            } else {
                match proc::command_line(pid) {
                    Some(command) => note(&name, &command, &proc::working_folder(pid).unwrap_or_default()),
                    None => String::new(),
                }
            };
            if let Ok(mut state) = self.0.lock() {
                state.known.insert(pid, text);
            }
        }
        ctx.request_repaint();
    }

    /// Forgets processes that ended: Windows gives their number to new ones.
    pub fn keep(&self, alive: &HashSet<u32>) {
        if let Ok(mut state) = self.0.lock() {
            state.known.retain(|pid, _| alive.contains(pid));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::way;

    #[test]
    fn notes_tell_processes_apart() {
        let edge = r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --type="#;
        assert_eq!(note("msedge", &format!("{edge}renderer --lang=en-US"), ""), "page");
        assert_eq!(note("msedge", &format!("{edge}renderer --extension-process"), ""), "extension");
        assert_eq!(note("msedge", &format!("{edge}gpu-process --x"), ""), "graphics");
        assert_eq!(note("msedge", &format!("{edge}utility --utility-sub-type=network.mojom.NetworkService"), ""), "network");
        assert_eq!(note("msedge", r#""C:\x\msedge.exe" --no-startup-window"#, ""), "");
        assert_eq!(note("python", &way(r#"python.exe -u C:\work\unet\train_c0.py --epochs 5"#), &way(r"C:\work")), "train_c0");
        assert_eq!(note("python", "python.exe", &way(r"C:\work")), "");
        assert_eq!(note("node", r#""C:\Program Files\nodejs\node.exe" C:\work\server.js --port 1"#, ""), "server.js");
        assert_eq!(note("java", r#"java -Xmx4g -jar C:\tools\viewer.jar"#, ""), "viewer.jar");
        assert_eq!(note("cmd", r#"cmd.exe /c "C:\work\run all.bat""#, ""), "run all.bat");
        assert_eq!(note("cmd", "cmd.exe", ""), "");
    }

    #[test]
    fn common_programs_are_explained() {
        for name in ["System", "svchost", "MsMpEng", "dwm.exe", "python"] {
            assert!(about(name).is_some(), "{name}");
        }
        assert!(about("something else").is_none());
    }
}
