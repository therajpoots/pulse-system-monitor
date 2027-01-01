//! Whether somebody else could be on this PC: every way that leads in from outside, and every place where
//! others could read along, each with whether it is open. Nothing is changed here; the page only leads to the
//! setting of Windows.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use crate::alerts::Level;
use crate::snapshot::{ConnSample, Snapshot};
use crate::sources::{doors, nets, wincheck, win};
use crate::trust::{self, Seal};
use crate::{owners, when};

/// So far back the log of the sign-ins is read.
const DAYS: f64 = 7.0;

/// Programs with which somebody else can see the screen and use the mouse: the beginning of the file, and the
/// name.
const REMOTE: [(&str, &str); 46] = [
    ("anydesk", "AnyDesk"),
    ("teamviewer", "TeamViewer"),
    ("tv_w32", "TeamViewer"),
    ("rustdesk", "RustDesk"),
    ("ultraviewer", "UltraViewer"),
    ("supremo", "Supremo"),
    ("srservice", "Splashtop"),
    ("srmanager", "Splashtop"),
    ("strwinclt", "Splashtop"),
    ("logmein", "LogMeIn"),
    ("lmiguardian", "LogMeIn"),
    ("g2comm", "GoToMyPC"),
    ("g2svc", "GoToMyPC"),
    ("screenconnect", "ScreenConnect"),
    ("aa_v3", "Ammyy Admin"),
    ("aeroadmin", "AeroAdmin"),
    ("rserver3", "Radmin"),
    ("rutserv", "Remote Utilities"),
    ("rfusclient", "Remote Utilities"),
    ("tvnserver", "TightVNC"),
    ("winvnc", "VNC"),
    ("vncserver", "VNC"),
    ("uvnc_service", "UltraVNC"),
    ("remoting_host", "Chrome Remote Desktop"),
    ("parsecd", "Parsec"),
    ("dwagsvc", "DWService"),
    ("dwagent", "DWService"),
    ("meshagent", "MeshCentral"),
    ("client32", "NetSupport"),
    ("quickassist", "Quick Assist"),
    ("msra", "Remote Assistance"),
    ("ateraagent", "Atera"),
    ("ninjarmmagent", "NinjaOne"),
    ("zohours", "Zoho Assist"),
    ("zohomeeting", "Zoho Assist"),
    ("hoptodesk", "HopToDesk"),
    ("fixmeit", "FixMe.IT"),
    ("bomgar", "BeyondTrust"),
    ("sunloginclient", "Sunlogin"),
    ("todesk", "ToDesk"),
    ("distant-desktop", "Distant Desktop"),
    ("getscreen", "Getscreen"),
    ("remotepc", "RemotePC"),
    ("iperiusremote", "Iperius Remote"),
    ("alpemix", "Alpemix"),
    ("sunshine", "Sunshine"),
];

/// Services that take orders over the network, and what they are.
const SERVICES: [(&str, &str); 4] = [
    ("sshd", "SSH server: a command line for whoever knows a password or has a key"),
    ("WinRM", "Remote management: commands for administrators of a company"),
    ("RemoteRegistry", "Remote registry: others can read and change the settings of Windows"),
    ("TlntSvr", "Telnet: a command line without any protection"),
];

/// What a button of the page opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// A page of the settings, or a program of Windows.
    Open(&'static str),
    /// The connections of every program, in Pulse.
    Network,
    /// From where this PC may be looked at, in Pulse.
    Pcs,
    /// The file that leads names to other addresses.
    Hosts,
    /// Pulse opens again with the rights of an administrator.
    Raise,
}

/// One way in.
#[derive(Clone, Debug, PartialEq)]
pub struct Door {
    pub title: &'static str,
    /// Good: closed. Info: nothing wrong, but worth knowing. Warn: open. Bad: somebody is in.
    pub level: Level,
    /// For the sign: "closed", "2 folders".
    pub word: String,
    pub text: String,
    /// What it is about, one by one.
    pub list: Vec<String>,
    pub step: Option<(&'static str, Step)>,
}

impl Door {
    fn new(title: &'static str, level: Level, word: impl Into<String>, text: impl Into<String>) -> Door {
        Door { title, level, word: word.into(), text: text.into(), list: Vec::new(), step: None }
    }

    fn of(mut self, list: Vec<String>) -> Door {
        self.list = list;
        self
    }

    fn leads(mut self, words: &'static str, to: &'static str) -> Door {
        self.step = Some((words, Step::Open(to)));
        self
    }

    /// Leads to the connections in Pulse itself.
    fn connects(mut self) -> Door {
        self.step = Some(("See the connections", Step::Network));
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub doors: Vec<Door>,
    pub at: f64,
}

impl Report {
    /// Ways that stand open, and somebody who is in.
    pub fn open(&self) -> impl Iterator<Item = &Door> {
        self.doors.iter().filter(|door| matches!(door.level, Level::Warn | Level::Bad))
    }
}

/// What the look needs of the last reading.
struct Now {
    /// The running programs with their numbers.
    programs: Vec<(u32, String)>,
    /// Ports that wait for others in the network, with the number of the program.
    waiting: Vec<(u32, u16)>,
    /// Who tells the addresses of names.
    names: Vec<std::net::IpAddr>,
    /// The addresses of this PC.
    own: Vec<std::net::IpAddr>,
    /// Whether Pulse shows this PC to others, in the own network and over the internet, and who looks.
    shown: (bool, bool),
    viewers: Vec<String>,
}

#[derive(Default)]
pub struct State {
    pub report: Option<Arc<Report>>,
    pub busy: bool,
    asked: f64,
}

pub fn hub() -> MutexGuard<'static, State> {
    static HUB: OnceLock<Mutex<State>> = OnceLock::new();
    HUB.get_or_init(Mutex::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Looks again when the last look is `every` seconds old, on a thread of its own.
pub fn keep_fresh(ctx: &egui::Context, snap: &Snapshot, utc_offset: i64, every: f64) {
    #[cfg(feature = "samples")]
    if crate::trailview::samples::wanted() {
        let mut state = hub();
        if state.report.is_none() {
            state.report = Some(Arc::new(samples::report(snap.t_unix)));
        }
        return;
    }
    let now = snap.t_unix;
    let mut state = hub();
    // the very first readings are not complete
    if state.busy || snap.processes.is_empty() || state.report.is_some() && (now - state.asked).abs() < every {
        return;
    }
    state.busy = true;
    state.asked = now;
    drop(state);
    let set = crate::engine::settings();
    let mut facts = Now {
        programs: snap.processes.iter().map(|process| (process.pid, process.name.clone())).collect(),
        waiting: ports(&snap.connections),
        names: snap.adapters.iter().filter(|adapter| adapter.up && !adapter.gateways.is_empty()).flat_map(|adapter| adapter.dns_servers.iter().copied()).collect(),
        own: snap.adapters.iter().flat_map(|adapter| adapter.addresses.iter().copied()).collect(),
        shown: (set.share_on, set.share_far),
        viewers: crate::share::status().viewers,
    };
    let ctx = ctx.clone();
    let begun = std::thread::Builder::new().name("ways into the PC".to_owned()).spawn(move || {
        // the connections are read only while a page needs them
        if facts.waiting.is_empty() {
            facts.waiting = ports(&crate::sources::net::connections());
        }
        let report = Report { doors: look(&facts, now, utc_offset), at: now };
        let mut state = hub();
        state.report = Some(Arc::new(report));
        state.busy = false;
        drop(state);
        ctx.request_repaint();
    });
    if begun.is_err() {
        hub().busy = false;
    }
}

/// Somebody wants to know it now.
pub fn look_again() {
    hub().asked = 0.0;
}

/// The ports on which programs wait for others in the network.
fn ports(links: &[ConnSample]) -> Vec<(u32, u16)> {
    links.iter().filter(|link| link.tcp && link.remote.is_none() && !link.local.is_loopback()).map(|link| (link.pid, link.local_port)).collect()
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn look(facts: &Now, now: f64, utc_offset: i64) -> Vec<Door> {
    let safe = wincheck::safety();
    let files: Vec<(u32, String)> = facts.waiting.iter().map(|(pid, _)| *pid).filter(|pid| *pid > 4).filter_map(|pid| Some((pid, win::process_image_name(pid)?))).collect();
    let mut doors = vec![
        desktop(safe.remote_desktop, &doors::guests()),
        control(&facts.programs, &wincheck::installed()),
        folders(&doors::shares()),
        signed_in(doors::sign_ins(DAYS, &facts.own), now, utc_offset),
        people(&doors::accounts(), safe.open_password),
        services(&SERVICES.map(|(service, what)| (what, doors::is_running(service)))),
        pulse(facts.shown, &facts.viewers),
        firewall(&safe.firewall, safe.other_firewall.as_deref()),
        waiting(&facts.waiting, &facts.programs, &files),
        detour(safe.proxy.as_deref(), &wincheck::hosts().0),
        names(&facts.names),
        roots(doors::added_roots().as_deref()),
    ];
    put_in_order(&mut doors);
    doors.push(blind());
    doors
}

/// Pulse shows this PC to the other PCs of its user when he wants that: a way in like any other.
fn pulse((near, far): (bool, bool), viewers: &[String]) -> Door {
    const TITLE: &str = "PULSE ITSELF";
    let from = match (near, far) {
        (false, false) => "",
        (true, false) => "from your own network",
        (false, true) => "from anywhere on the internet",
        (true, true) => "from your own network and from anywhere on the internet",
    };
    let door = if from.is_empty() {
        Door::new(TITLE, Level::Good, "closed", "No other PC can look at this one through Pulse. That changes only when you switch it on under My PCs.")
    } else {
        let word = if viewers.is_empty() { "with your code" } else { "looked at now" };
        let text = format!("Whoever has your code can see the load, the heat and the busiest programs of this PC {from}, and change nothing. A new code locks everybody out.");
        Door::new(TITLE, Level::Info, word, text).of(viewers.iter().map(|who| format!("{who} looks at this moment")).collect())
    };
    Door { step: Some(("Open My PCs", Step::Pcs)), ..door }
}

/// What no program can promise.
fn blind() -> Door {
    let text = "What is in the data that a program sends: it is encrypted, so Pulse sees only where it goes, when and how much.";
    let list = vec!["Who records the screen: Windows does not tell reliably".to_owned(), "What hides in the core of Windows: an offline scan can find it".to_owned()];
    Door::new("WHAT PULSE CANNOT SEE", Level::Info, "its limits", text).of(list).leads("Open the virus scan", "windowsdefender://threat")
}

/// What is open stands in front, then what is worth knowing, and what is closed at the end.
fn put_in_order(doors: &mut [Door]) {
    doors.sort_by_key(|door| match door.level {
        Level::Bad => 0,
        Level::Warn => 1,
        Level::Info => 2,
        Level::Good => 3,
    });
}

fn desktop(allowed: bool, guests: &[(String, String)]) -> Door {
    const TITLE: &str = "REMOTE DESKTOP";
    let door = if !guests.is_empty() {
        let who = guests.iter().map(|(who, from)| if from.is_empty() { who.clone() } else { format!("{who} from {from}") }).collect();
        Door::new(TITLE, Level::Bad, "in use now", "Somebody works on this PC over the network at this moment. If that is not you, switch it off and change your password.").of(who)
    } else if allowed {
        Door::new(TITLE, Level::Warn, "open", "Whoever is in your network and knows a password of this PC can take over the desktop. Leave it on only if you use it yourself.")
    } else {
        Door::new(TITLE, Level::Good, "closed", "Nobody can take over the desktop with the tool of Windows.")
    };
    door.leads("Open the setting", "ms-settings:remotedesktop")
}

/// The known programs of this kind that run, and those that are only installed.
fn control(running: &[(u32, String)], installed: &[(String, String)]) -> Door {
    let of = |name: &str| REMOTE.iter().find(|(file, _)| name.to_ascii_lowercase().starts_with(file)).map(|(_, shown)| *shown);
    let mut now: Vec<&str> = running.iter().filter_map(|(_, name)| of(name)).collect();
    now.sort_unstable();
    now.dedup();
    let there = |shown: &str| installed.iter().any(|(name, _)| name.to_lowercase().starts_with(&shown.to_lowercase()));
    let mut resting: Vec<&str> = REMOTE.iter().map(|(_, shown)| *shown).filter(|shown| shown.len() > 3 && !now.contains(shown) && there(shown)).collect();
    resting.sort_unstable();
    resting.dedup();
    let list = now.iter().map(|name| format!("{name}, runs now")).chain(resting.iter().map(|name| format!("{name}, installed"))).collect();
    let text = if !now.is_empty() {
        "Whoever has its number and its password sees your screen and moves your mouse. Fine if you use it yourself. If a stranger asked you to install it, take it off."
    } else if !resting.is_empty() {
        "Such a program is installed, but it does not run. Take it off if you no longer need it."
    } else {
        "None of the well-known programs for this is installed or runs, such as AnyDesk, TeamViewer or VNC."
    };
    let (level, word) = match (now.len(), resting.len()) {
        (0, 0) => (Level::Good, "none".to_owned()),
        (0, _) => (Level::Info, "installed".to_owned()),
        (n, _) => (Level::Warn, if n == 1 { "runs now".to_owned() } else { format!("{n} run now") }),
    };
    Door::new("REMOTE CONTROL", level, word, text).of(list).leads("Installed apps", "ms-settings:appsfeatures")
}

fn folders(shares: &[(String, String)]) -> Door {
    const TITLE: &str = "SHARED FOLDERS";
    if shares.is_empty() {
        return Door::new(TITLE, Level::Good, "none", "No folder of this PC is shared with other devices. Only Windows keeps hidden shares, for administrators.").leads("Open the list", "fsmgmt.msc");
    }
    // a whole drive, or the folder with everybody's files
    let wide = |folder: &str| folder.trim_end_matches('\\').len() <= 2 || folder.to_lowercase().trim_end_matches('\\').ends_with(r":\users");
    let text = if shares.iter().any(|(_, folder)| wide(folder)) {
        "Far more is shared than anybody needs. Other devices in your network can open it with a name and a password of this PC."
    } else {
        "Other devices in your network can open them. Stop sharing what you do not need."
    };
    let list = shares.iter().map(|(name, folder)| format!("{folder} as \"{name}\"")).collect();
    Door::new(TITLE, Level::Warn, count(shares.len(), "folder", "folders"), text).of(list).leads("Open the list", "fsmgmt.msc")
}

fn signed_in(found: Result<doors::SignIns, String>, now: f64, utc_offset: i64) -> Door {
    const TITLE: &str = "SIGN-INS FROM OUTSIDE";
    /// A few wrong passwords happen to everybody.
    const MANY: usize = 5;
    let Ok(found) = found else {
        let door = Door::new(TITLE, Level::Info, "not known", "Windows shows the list of sign-ins only to administrators. Start Pulse as administrator, and it stands here.");
        return Door { step: Some(("As administrator", Step::Raise)), ..door };
    };
    // the log may not reach back that far
    let since = match found.since {
        Some(since) if since > now - DAYS * 86_400.0 + 3600.0 => format!("since {}, where the log of Windows begins", when::friendly(since, now, utc_offset)),
        _ => format!("in the last {DAYS:.0} days"),
    };
    let emptied = found.emptied;
    let (failed, came): (Vec<_>, Vec<_>) = found.list.into_iter().partition(|one| one.failed);
    let line = |one: &doors::SignIn| format!("{}: {} from {}", when::friendly(one.t, now, utc_offset), one.who, one.from);
    let mut list: Vec<String> = Vec::new();
    for one in &came {
        // the same guest signs in anew for every folder
        if !list.iter().any(|known| known.ends_with(&format!("{} from {}", one.who, one.from))) {
            list.push(line(one));
        }
    }
    let guests = list.len();
    list.extend(failed.iter().take(3).map(|one| line(one) + ", refused"));
    if let Some(at) = emptied {
        let text = format!("Somebody has emptied the log of the sign-ins {}. What was before that nobody can know. A cleaning program does that, and so does a burglar.", when::friendly(at, now, utc_offset));
        return Door::new(TITLE, Level::Warn, "log emptied", text).of(list).leads("Change the password", "ms-settings:signinoptions");
    }
    let (level, word, text) = match (guests, failed.len()) {
        (0, 0) => (Level::Good, "none".to_owned(), format!("Nobody has signed in to this PC from another device {since}.")),
        (0, n) if n <= MANY => (Level::Info, count(n, "try", "tries"), format!("Nobody got in from another device {since}. A few tries were refused.")),
        (0, n) => (Level::Warn, count(n, "try", "tries"), format!("Somebody tries passwords from another device. Nobody got in {since}. Check who is in your network, and use a long password.")),
        (n, _) => (Level::Warn, count(n, "guest", "guests"), format!("Somebody signed in to this PC from another device {since}. If that was not one of your own devices, change your password.")),
    };
    Door::new(TITLE, level, word, text).of(list).leads("Change the password", "ms-settings:signinoptions")
}

fn people(accounts: &[doors::Account], open_password: bool) -> Door {
    let list: Vec<String> = accounts.iter().map(|one| if one.administrator { format!("{}, administrator", one.name) } else { one.name.clone() }).collect();
    let word = count(accounts.len(), "account", "accounts");
    let door = if accounts.is_empty() {
        Door::new("WHO MAY SIGN IN", Level::Info, "not known", "Windows does not say which accounts there are.")
    } else if open_password {
        Door::new("WHO MAY SIGN IN", Level::Warn, word, "Windows signs in by itself, and your password stands in the registry for every program to read. Switch the automatic sign-in off.")
    } else if accounts.len() <= 1 {
        Door::new("WHO MAY SIGN IN", Level::Good, word, "There is no other account on this PC than this one.")
    } else {
        Door::new("WHO MAY SIGN IN", Level::Info, word, "Do you know all of them? An account that nobody has made is a sign of a break-in.")
    };
    door.of(list).leads("Open the accounts", "ms-settings:otherusers")
}

fn services(found: &[(&str, bool)]) -> Door {
    const TITLE: &str = "REMOTE COMMANDS";
    let list: Vec<String> = found.iter().filter(|(_, on)| *on).map(|(what, _)| (*what).to_owned()).collect();
    if list.is_empty() {
        return Door::new(TITLE, Level::Good, "closed", "No service waits for commands from other computers: no SSH, no Telnet, no remote registry.").leads("Open the services", "services.msc");
    }
    Door::new(TITLE, Level::Warn, count(list.len(), "service", "services"), "Windows takes commands from other computers. Good for people who set it up on purpose; else stop the service.").of(list).leads("Open the services", "services.msc")
}

fn firewall(kinds: &[(&str, bool)], other: Option<&str>) -> Door {
    const TITLE: &str = "FIREWALL";
    let off: Vec<String> = kinds.iter().filter(|(_, on)| !on).map(|(kind, _)| format!("Off in {kind} networks")).collect();
    let door = match (off.is_empty(), other) {
        (true, None) if kinds.is_empty() => Door::new(TITLE, Level::Info, "not known", "Windows does not say whether its firewall is on."),
        (true, _) => Door::new(TITLE, Level::Good, "on", "No device in your network reaches a program on this PC that was not allowed."),
        (false, Some(other)) => Door::new(TITLE, Level::Good, "on", format!("The firewall of {other} does this work.")),
        (false, None) => Door::new(TITLE, Level::Warn, "off", "Every device in your network can try the open doors of this PC. Switch it on again.").of(off),
    };
    door.leads("Open the firewall", "windowsdefender://network")
}

/// Programs that wait for others. Windows' own always do that, so only the rest is listed.
fn waiting(ports: &[(u32, u16)], programs: &[(u32, String)], files: &[(u32, String)]) -> Door {
    const TITLE: &str = "OPEN TO THE NETWORK";
    let windows = wincheck::windows_folder().to_lowercase();
    let file_of = |pid: u32| files.iter().find(|(known, _)| *known == pid).map(|(_, file)| file.as_str());
    let mut found: Vec<(String, Vec<u16>, bool)> = Vec::new();
    for (pid, port) in ports {
        // the core of Windows, and what nobody may look at, which belongs to it as well
        let Some(file) = file_of(*pid).filter(|file| !file.to_lowercase().starts_with(&windows)) else { continue };
        let name = programs.iter().find(|(known, _)| known == pid).map_or_else(|| file.rsplit('\\').next().unwrap_or(file).to_owned(), |(_, name)| name.clone());
        let strange = matches!(trust::seal_of(file), Some(Seal::None | Seal::Broken(..)));
        match found.iter_mut().find(|(known, ..)| *known == name) {
            Some((_, ports, _)) if ports.contains(port) => {}
            Some((_, ports, _)) => ports.push(*port),
            None => found.push((name, vec![*port], strange)),
        }
    }
    found.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    let strange = found.iter().filter(|(.., strange)| *strange).count();
    let list = found.iter().map(|(name, ports, strange)| {
        let mut ports = ports.clone();
        ports.sort_unstable();
        let shown = ports.iter().take(3).map(u16::to_string).collect::<Vec<_>>().join(", ");
        format!("{name}, port {shown}{}{}", if ports.len() > 3 { " and more" } else { "" }, if *strange { ", not signed" } else { "" })
    });
    let list: Vec<String> = list.collect();
    if list.is_empty() {
        return Door::new(TITLE, Level::Good, "none", "Only parts of Windows wait for connections from your network.").connects();
    }
    let text = "They let other devices connect to them, as games, sharing programs and tools for programmers do. The firewall decides who gets through.";
    Door::new(TITLE, if strange > 0 { Level::Warn } else { Level::Info }, count(list.len(), "program", "programs"), text).of(list).connects()
}

fn detour(proxy: Option<&str>, sent: &[(String, String)]) -> Door {
    const TITLE: &str = "PROXY AND DETOURS";
    let mut list: Vec<String> = proxy.map(|proxy| format!("Proxy: {proxy}")).into_iter().collect();
    // names that go to the same place stand in one line
    let mut places: Vec<(&str, Vec<&str>)> = Vec::new();
    for (name, address) in sent {
        match places.iter_mut().find(|(known, _)| known == address) {
            Some((_, names)) => names.push(name),
            None => places.push((address, vec![name])),
        }
    }
    places.sort_by_key(|(_, names)| std::cmp::Reverse(names.len()));
    list.extend(places.iter().map(|(address, names)| match names[..] {
        [name] => format!("{name} is sent to {address}"),
        [name, ..] => format!("{} names are sent to {address}, such as {name}", names.len()),
        [] => String::new(),
    }));
    if list.is_empty() {
        return Door::new(TITLE, Level::Good, "none", "No proxy is set, and the hosts file leads no name to another address.").leads("Open the setting", "ms-settings:network-proxy");
    }
    if proxy.is_some() {
        let text = "What your browsers load goes through another computer first. If you or your company did not set that up, switch it off.";
        return Door::new(TITLE, Level::Warn, "proxy", text).of(list).leads("Open the setting", "ms-settings:network-proxy");
    }
    let text = "The hosts file leads names elsewhere than the internet does. Some games do that; a pest does it to show you a false page. Remove what you do not know.";
    Door { step: Some(("Show the file", Step::Hosts)), ..Door::new(TITLE, Level::Warn, count(sent.len(), "name", "names"), text).of(list) }
}

/// Whoever turns names into addresses learns which websites are visited.
fn names(servers: &[std::net::IpAddr]) -> Door {
    const TITLE: &str = "WHO SEES YOUR WEBSITES";
    let mut list: Vec<String> = servers
        .iter()
        .map(|ip| match owners::of(ip) {
            _ if nets::is_local(ip) => format!("Your router ({ip})"),
            Some(owner) => format!("{owner} ({ip})"),
            None => format!("{ip}, probably your provider"),
        })
        .collect();
    list.dedup();
    let near = !servers.is_empty() && servers.iter().all(nets::is_local);
    let text = if servers.is_empty() {
        "Pulse does not know who looks up the addresses of websites for this PC."
    } else if near {
        "Your router looks up the address of every website you open, and asks your provider for it. Both learn the names, not the pages."
    } else {
        "This service looks up the address of every website you open. It learns the names, not the pages."
    };
    let word = if servers.is_empty() { "not known".to_owned() } else if near { "router".to_owned() } else { count(list.len(), "service", "services") };
    Door::new(TITLE, Level::Info, word, text).of(list).leads("Open the network", "ms-settings:network-status")
}

fn roots(added: Option<&[(String, bool)]>) -> Door {
    const TITLE: &str = "ADDED CERTIFICATES";
    let Some(added) = added else {
        return Door::new(TITLE, Level::Info, "not known", "The list of Microsoft is not on this PC, so Pulse cannot tell which certificates somebody has added.").leads("Open the list", "certmgr.msc");
    };
    if added.is_empty() {
        return Door::new(TITLE, Level::Good, "none", "This PC trusts only the certificates that Microsoft lists. Nobody can read along in encrypted traffic with one of their own.").leads("Open the list", "certmgr.msc");
    }
    let text = "They vouch for websites although Microsoft does not list them: whoever holds the key of one could read along. Virus scanners and companies add them. Remove those you do not know.";
    // what the whole PC trusts can only be taken out in the list of the PC
    let list = if added.iter().any(|(_, whole_pc)| *whole_pc) { "certlm.msc" } else { "certmgr.msc" };
    Door::new(TITLE, Level::Warn, count(added.len(), "added", "added"), text).of(added.iter().map(|(name, _)| name.clone()).collect()).leads("Open the list", list)
}

/// Made-up ways for pictures.
#[cfg(feature = "samples")]
mod samples {
    use super::*;

    pub fn report(now: f64) -> Report {
        let programs = vec![(1, "Steam".to_owned()), (2, "AnyDesk".to_owned()), (3, "node".to_owned())];
        let files = vec![(1, r"C:\Program Files (x86)\Steam\steam.exe".to_owned()), (3, r"C:\Program Files\nodejs\node.exe".to_owned())];
        let account = |name: &str, administrator: bool| doors::Account { name: name.to_owned(), administrator };
        let mut doors = vec![
            desktop(false, &[]),
            control(&programs, &[]),
            folders(&[("Pictures".to_owned(), r"C:\Users\demo\Pictures".to_owned())]),
            signed_in(Ok(doors::SignIns::default()), now, 0),
            people(&[account("demo", true), account("Guest room", false)], false),
            services(&SERVICES.map(|(_, what)| (what, false))),
            pulse((true, false), &[]),
            firewall(&[("private", true), ("public", true)], None),
            waiting(&[(1, 27036), (3, 3000)], &programs, &files),
            detour(None, &[]),
            names(&["192.168.1.1".parse().unwrap()]),
            roots(Some(&[])),
        ];
        put_in_order(&mut doors);
        doors.push(blind());
        Report { doors, at: now }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(t: f64, who: &str, failed: bool) -> doors::SignIn {
        doors::SignIn { t, who: who.to_owned(), from: "192.168.1.7".to_owned(), failed }
    }

    #[test]
    fn a_closed_house() {
        let closed = [desktop(false, &[]), control(&[(1, "explorer".to_owned())], &[]), folders(&[]), signed_in(Ok(doors::SignIns::default()), 0.0, 0), services(&[("x", false)]), pulse((false, false), &[]), firewall(&[("private", true)], None), detour(None, &[]), roots(Some(&[]))];
        assert!(closed.iter().all(|door| door.level == Level::Good && door.list.is_empty()));
    }

    #[test]
    fn open_doors_are_named() {
        let tools = control(&[(1, "AnyDesk".to_owned()), (2, "AnyDesk".to_owned()), (3, "winvnc4".to_owned())], &[("TeamViewer".to_owned(), String::new())]);
        assert_eq!((tools.level, tools.word.as_str()), (Level::Warn, "2 run now"));
        assert_eq!(tools.list, ["AnyDesk, runs now", "VNC, runs now", "TeamViewer, installed"]);
        assert_eq!(control(&[], &[("RustDesk 1.3".to_owned(), String::new())]).level, Level::Info);

        let shared = folders(&[("Users".to_owned(), r"C:\Users".to_owned())]);
        assert!(shared.level == Level::Warn && shared.text.starts_with("Far more") && shared.list == [r#"C:\Users as "Users""#]);
        assert!(folders(&[("Pictures".to_owned(), r"C:\Users\ada\Pictures".to_owned())]).text.starts_with("Other devices"));
        assert!(folders(&[("E".to_owned(), r"E:\".to_owned())]).text.starts_with("Far more"));

        assert_eq!(desktop(true, &[("ada".to_owned(), "LAPTOP".to_owned())]).level, Level::Bad);
        assert_eq!(firewall(&[("private", true), ("public", false)], None).list, ["Off in public networks"]);
        assert_eq!(firewall(&[("public", false)], Some("Norton")).level, Level::Good);
        assert_eq!(detour(Some("10.0.0.1:8080"), &[]).word, "proxy");
        let shown = pulse((false, true), &["DESK (internet)".to_owned()]);
        assert_eq!((shown.level, shown.word.as_str(), shown.step.map(|(_, step)| step)), (Level::Info, "looked at now", Some(Step::Pcs)));
        assert!(shown.text.contains("anywhere") && shown.list == ["DESK (internet) looks at this moment"]);
        assert!(!pulse((true, false), &[]).text.contains("internet"));
        let sent = |name: &str, address: &str| (name.to_owned(), address.to_owned());
        let away = detour(None, &[sent("bank.example", "203.0.113.5"), sent("a.example", "203.0.113.9"), sent("b.example", "203.0.113.9")]);
        assert_eq!(away.list, ["2 names are sent to 203.0.113.9, such as a.example", "bank.example is sent to 203.0.113.5"]);
        assert_eq!((away.word.as_str(), away.step.map(|(_, step)| step)), ("3 names", Some(Step::Hosts)));
        let mine = roots(Some(&[("Office".to_owned(), true), ("Mine".to_owned(), false)]));
        assert_eq!((mine.level, mine.step.map(|(_, step)| step)), (Level::Warn, Some(Step::Open("certlm.msc"))));
    }

    #[test]
    fn what_is_not_known_calms_nobody() {
        let unknown = [firewall(&[], None), roots(None), people(&[], false), signed_in(Err("no".to_owned()), 0.0, 0), names(&[])];
        assert!(unknown.iter().all(|door| door.level == Level::Info && door.word == "not known"), "{unknown:?}");
    }

    #[test]
    fn who_came_in() {
        let of = |list: Vec<doors::SignIn>, since: Option<f64>, emptied: Option<f64>| signed_in(Ok(doors::SignIns { list, since, emptied }), 1000.0, 0);
        let level = |found: Vec<doors::SignIn>| {
            let door = of(found, None, None);
            (door.level, door.word, door.list.len())
        };
        assert_eq!(level(vec![sign(900.0, "ada", false), sign(800.0, "ada", false)]), (Level::Warn, "1 guest".to_owned(), 1));
        assert_eq!(level(vec![sign(900.0, "x", true)]), (Level::Info, "1 try".to_owned(), 1));
        assert_eq!(level(vec![sign(900.0, "x", true); 9]), (Level::Warn, "9 tries".to_owned(), 3));
        // a log that begins yesterday says nothing about the day before
        assert!(of(Vec::new(), None, None).text.ends_with("in the last 7 days."));
        assert!(of(Vec::new(), Some(500.0), None).text.contains("where the log of Windows begins"));
        let emptied = of(vec![sign(900.0, "ada", false)], Some(500.0), Some(500.0));
        assert_eq!((emptied.level, emptied.word.as_str(), emptied.list.len()), (Level::Warn, "log emptied", 1));
    }

    #[test]
    fn windows_itself_may_wait() {
        let windows = wincheck::windows_folder();
        let files = vec![(10, format!(r"{windows}\System32\svchost.exe")), (11, r"C:\Games\game.exe".to_owned())];
        let programs = vec![(10, "svchost".to_owned()), (11, "game".to_owned())];
        assert_eq!(waiting(&[(10, 135), (4, 445)], &programs, &files).level, Level::Good);
        let door = waiting(&[(10, 135), (11, 9000), (11, 80), (11, 81), (11, 82), (11, 80)], &programs, &files);
        assert_eq!((door.level, door.list), (Level::Info, vec!["game, port 80, 81, 82 and more".to_owned()]));
    }

    #[test]
    fn this_pc_has_an_answer_for_every_door() {
        let facts = Now { programs: Vec::new(), waiting: Vec::new(), names: vec!["8.8.8.8".parse().unwrap()], own: Vec::new(), shown: (false, false), viewers: Vec::new() };
        let doors = look(&facts, when::now(), 0);
        assert_eq!((doors.len(), doors.last().map(|door| door.title)), (13, Some("WHAT PULSE CANNOT SEE")));
        assert!(doors.iter().all(|door| !door.word.is_empty() && !door.text.is_empty()));
        assert!(doors.iter().any(|door| door.list == ["Google (8.8.8.8)"]));
    }
}
