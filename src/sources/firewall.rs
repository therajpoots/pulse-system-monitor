//! Programs that Windows' firewall keeps off the network. Reading needs no special rights: the
//! rules are in the registry. Adding or removing one is done by the helper (`helper.rs`).

use std::path::Path;

use windows::core::BSTR;
use windows::Win32::Foundation::VARIANT_TRUE;
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NetFwPolicy2, NetFwRule, NET_FW_ACTION_ALLOW, NET_FW_ACTION_BLOCK, NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};

use super::reg::{Key, MACHINE};
use super::startup::expand;

const POLICY: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy";
/// In front of the program's path: the name of the rules Pulse makes.
const NAME: &str = "Pulse block: ";
const GROUP: &str = "Pulse";
const INVALID: u32 = 87;
/// Single programs can be blocked on this system.
pub const AVAILABLE: bool = true;

#[derive(Clone, Debug, PartialEq)]
pub struct Blocked {
    pub path: String,
    /// The rule was made here and can be taken back here.
    pub by_pulse: bool,
    pub outgoing: bool,
    pub incoming: bool,
}

/// The blocked programs, and whether the firewall is on for every kind of network.
#[derive(Clone, Debug, Default)]
pub struct Rules {
    pub blocked: Vec<Blocked>,
    pub off: bool,
}

impl Rules {
    pub fn of(&self, path: &str) -> Option<&Blocked> {
        self.blocked.iter().find(|b| b.outgoing && b.path.eq_ignore_ascii_case(path))
    }
}

pub fn read() -> Rules {
    let mut rules = Rules::default();
    for (_, value) in Key::read(MACHINE, &format!(r"{POLICY}\FirewallRules")).map(|k| k.values()).unwrap_or_default() {
        let Some(rule) = value.text().and_then(parse) else { continue };
        match rules.blocked.iter_mut().find(|b| b.path.eq_ignore_ascii_case(&rule.path)) {
            Some(known) => {
                known.by_pulse |= rule.by_pulse;
                known.outgoing |= rule.outgoing;
                known.incoming |= rule.incoming;
            }
            None => rules.blocked.push(rule),
        }
    }
    rules.blocked.sort_by_key(|b| (!b.by_pulse, file_name(&b.path).to_lowercase()));
    rules.off = ["StandardProfile", "PublicProfile"]
        .iter()
        .any(|profile| Key::read(MACHINE, &format!(r"{POLICY}\{profile}")).and_then(|k| k.number("EnableFirewall")) == Some(0));
    rules
}

pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// One rule as the registry holds it: "v2.33|Action=Block|Active=TRUE|Dir=Out|App=C:\…|Name=…|".
/// Only rules that block a whole program are of interest.
fn parse(text: &str) -> Option<Blocked> {
    let (mut block, mut active, mut path, mut by_pulse, mut outgoing, mut incoming) = (false, false, "", false, false, false);
    for part in text.split('|').skip(1) {
        let Some((key, value)) = part.split_once('=') else { continue };
        match key {
            "Action" => block = value.eq_ignore_ascii_case("block"),
            "Active" => active = value.eq_ignore_ascii_case("true"),
            "Dir" => {
                outgoing |= value.eq_ignore_ascii_case("out");
                incoming |= value.eq_ignore_ascii_case("in");
            }
            "App" => path = value,
            "Name" => by_pulse = value.starts_with(NAME),
            // a rule for some ports, addresses or one service of a shared process
            "LPort" | "RPort" | "LPort2_10" | "RPort2_10" | "RA4" | "RA6" | "LA4" | "LA6" | "Svc" => return None,
            _ => {}
        }
    }
    (block && active && !path.is_empty() && !path.eq_ignore_ascii_case("system")).then(|| Blocked { path: expand(path), by_pulse, outgoing, incoming })
}

// ---- letting the own PCs in -----------------------------------------------------------------

/// The rules that let the other PCs of the user ask this one (`share`).
const MY_PCS: &str = "Pulse: my other PCs";

/// Whether this rule lets somebody ask `path` at `port` over TCP.
fn opens(text: &str, path: &str, port: u16) -> bool {
    let (mut allow, mut active, mut inwards, mut ours, mut fits) = (false, false, false, false, true);
    for part in text.split('|').skip(1) {
        let Some((key, value)) = part.split_once('=') else { continue };
        match key {
            "Action" => allow = value.eq_ignore_ascii_case("allow"),
            "Active" => active = value.eq_ignore_ascii_case("true"),
            "Dir" => inwards = value.eq_ignore_ascii_case("in"),
            "App" => ours = expand(value).eq_ignore_ascii_case(path),
            "Protocol" => fits &= value == "6",
            "LPort" => fits &= value.parse() == Ok(port),
            _ => {}
        }
    }
    allow && active && inwards && ours && fits
}

pub fn lets_in(path: &str, port: u16) -> bool {
    let rules = Key::read(MACHINE, &format!(r"{POLICY}\FirewallRules")).map(|k| k.values()).unwrap_or_default();
    let off = |profile: &str| Key::read(MACHINE, &format!(r"{POLICY}\{profile}")).and_then(|k| k.number("EnableFirewall")) == Some(0);
    rules.iter().any(|(_, value)| value.text().is_some_and(|text| opens(text, path, port))) || (off("StandardProfile") && off("PublicProfile"))
}

/// Lets the own network ask this program at this port, and nobody else. Needs administrator rights.
pub fn open(path: &str, port: u16) -> Result<(), u32> {
    let own = std::env::current_exe().is_ok_and(|exe| exe.display().to_string().eq_ignore_ascii_case(path));
    if !own || port < 1024 {
        return Err(INVALID);
    }
    with_rules(|rules| unsafe {
        let name = BSTR::from(MY_PCS);
        for _ in 0..8 {
            if rules.Item(&name).is_err() || rules.Remove(&name).is_err() {
                break;
            }
        }
        // TCP for the numbers, UDP for the question who is there
        for protocol in [6, 17] {
            let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
            rule.SetName(&name)?;
            rule.SetDescription(&BSTR::from("Made by Pulse: the other PCs of this network may ask how this one does, with its code. Switch it off in Pulse, page My PCs."))?;
            rule.SetApplicationName(&BSTR::from(path))?;
            rule.SetProtocol(protocol)?;
            rule.SetLocalPorts(&BSTR::from(port.to_string()))?;
            // the own network, and the addresses of private tunnels such as Tailscale
            rule.SetRemoteAddresses(&BSTR::from("LocalSubnet,100.64.0.0/255.192.0.0"))?;
            rule.SetDirection(NET_FW_RULE_DIR_IN)?;
            rule.SetAction(NET_FW_ACTION_ALLOW)?;
            rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
            rule.SetGrouping(&BSTR::from(GROUP))?;
            rule.SetEnabled(VARIANT_TRUE)?;
            rules.Add(&rule)?;
        }
        Ok(())
    })
}

/// Why a program must not be blocked: Windows needs it to be on the network at all.
pub fn refused(path: &str) -> Option<&'static str> {
    const NEEDED: [&str; 9] = ["svchost.exe", "lsass.exe", "services.exe", "wininit.exe", "winlogon.exe", "csrss.exe", "smss.exe", "system", "registry"];
    let name = file_name(path).to_ascii_lowercase();
    if path.is_empty() {
        Some("Windows does not say which program file this is, so there is nothing to block.")
    } else if NEEDED.contains(&name.as_str()) {
        Some("Windows needs this program for the network itself: without it nothing gets online.")
    } else {
        None
    }
}

/// What else is blocked along with it: one program file can run many different programs.
pub fn shared_by(path: &str) -> Option<&'static str> {
    let name = file_name(path).to_ascii_lowercase();
    if name.starts_with("python") {
        Some("Every Python program run by this python.exe is blocked, downloads with pip included.")
    } else {
        match name.as_str() {
            "java.exe" | "javaw.exe" => Some("Every Java program run by this file is blocked."),
            "node.exe" => Some("Every Node program run by this file is blocked, npm included."),
            "powershell.exe" | "pwsh.exe" | "cmd.exe" | "bash.exe" | "wsl.exe" => Some("Everything typed into this shell loses the internet, but programs it starts keep it."),
            _ => None,
        }
    }
}

/// Keeps a program off the network in both directions. Needs administrator rights.
pub fn block(path: &str) -> Result<(), u32> {
    if !Path::new(path).is_absolute() || path.contains('|') || refused(path).is_some() || !Path::new(path).is_file() {
        return Err(INVALID);
    }
    with_rules(|rules| unsafe {
        remove(rules, path);
        for (direction, words) in [(NET_FW_RULE_DIR_OUT, "sends nothing"), (NET_FW_RULE_DIR_IN, "receives nothing")] {
            let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
            rule.SetName(&BSTR::from(format!("{NAME}{path}")))?;
            rule.SetDescription(&BSTR::from(format!("Made by Pulse: this program {words}. Take it back in Pulse: network details, page Blocked.")))?;
            rule.SetApplicationName(&BSTR::from(path))?;
            rule.SetDirection(direction)?;
            rule.SetAction(NET_FW_ACTION_BLOCK)?;
            rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
            rule.SetGrouping(&BSTR::from(GROUP))?;
            rule.SetEnabled(VARIANT_TRUE)?;
            rules.Add(&rule)?;
        }
        Ok(())
    })
}

/// Takes the rules of `block` back. Needs administrator rights.
pub fn allow(path: &str) -> Result<(), u32> {
    with_rules(|rules| unsafe {
        remove(rules, path);
        match rules.Item(&BSTR::from(format!("{NAME}{path}"))) {
            // still there: Windows refused
            Ok(_) => rules.Remove(&BSTR::from(format!("{NAME}{path}"))),
            Err(_) => Ok(()),
        }
    })
}

type RuleList = windows::Win32::NetworkManagement::WindowsFirewall::INetFwRules;

unsafe fn remove(rules: &RuleList, path: &str) {
    let name = BSTR::from(format!("{NAME}{path}"));
    // both directions carry the same name
    for _ in 0..16 {
        if rules.Item(&name).is_err() || rules.Remove(&name).is_err() {
            break;
        }
    }
}

fn with_rules(change: impl FnOnce(&RuleList) -> windows::core::Result<()>) -> Result<(), u32> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = CoCreateInstance::<_, INetFwPolicy2>(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER).and_then(|policy| policy.Rules()).and_then(|rules| change(&rules));
        if com {
            CoUninitialize();
        }
        result.map_err(|e| e.code().0 as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_read() {
        let out = parse(r"v2.33|Action=Block|Active=TRUE|Dir=Out|App=C:\Apps\a b\tool.exe|Name=Pulse block: C:\Apps\a b\tool.exe|Desc=x|EmbedCtxt=Pulse|").unwrap();
        assert_eq!(out, Blocked { path: r"C:\Apps\a b\tool.exe".to_owned(), by_pulse: true, outgoing: true, incoming: false });
        let own = parse(r"v2.33|Action=Block|Active=TRUE|Dir=In|App=%SystemRoot%\notepad.exe|Name=Other|").unwrap();
        assert!(!own.by_pulse && own.incoming && !own.path.contains('%'));
        // allowed, switched off, for one port, for one service, without a program
        assert!(parse(r"v2.33|Action=Allow|Active=TRUE|Dir=Out|App=C:\a.exe|Name=x|").is_none());
        assert!(parse(r"v2.33|Action=Block|Active=FALSE|Dir=Out|App=C:\a.exe|Name=x|").is_none());
        assert!(parse(r"v2.33|Action=Block|Active=TRUE|Dir=Out|Protocol=6|RPort=443|App=C:\a.exe|Name=x|").is_none());
        assert!(parse(r"v2.33|Action=Block|Active=TRUE|Dir=Out|App=C:\Windows\System32\svchost.exe|Svc=wuauserv|Name=x|").is_none());
        assert!(parse(r"v2.33|Action=Block|Active=TRUE|Dir=Out|Name=x|").is_none());
    }

    #[test]
    fn a_rule_that_lets_the_own_pcs_in() {
        let exe = r"C:\Apps\Pulse.exe";
        let rule = r"v2.33|Action=Allow|Active=TRUE|Dir=In|Protocol=6|LPort=47617|RA4=LocalSubnet|App=C:\Apps\Pulse.exe|Name=Pulse: my other PCs|";
        assert!(opens(rule, exe, 47617) && opens(rule, r"c:\apps\PULSE.exe", 47617));
        assert!(!opens(rule, exe, 5000) && !opens(rule, r"C:\Other.exe", 47617));
        for (from, to) in [("Allow", "Block"), ("TRUE", "FALSE"), ("Dir=In", "Dir=Out"), ("Protocol=6", "Protocol=17")] {
            assert!(!opens(&rule.replace(from, to), exe, 47617), "{to}");
        }
        // what Windows makes when somebody agrees to its own question
        assert!(opens(r"v2.33|Action=Allow|Active=TRUE|Dir=In|Protocol=6|Profile=Private|App=C:\Apps\Pulse.exe|Name=pulse.exe|", exe, 47617));
        assert_eq!(open(r"C:\Windows\notepad.exe", 47617), Err(INVALID));
    }

    #[test]
    fn the_rules_of_this_pc_are_readable() {
        let started = std::time::Instant::now();
        let rules = read();
        println!("{} blocked, firewall off: {}, read in {:?}", rules.blocked.len(), rules.off, started.elapsed());
    }

    /// After the rule was made: `PULSE_RULE_EXE=<program> cargo test -- --ignored live_rule`.
    #[test]
    #[ignore]
    fn live_rule_is_found() {
        let path = std::env::var("PULSE_RULE_EXE").expect("the program of the rule");
        assert!(lets_in(&path, 47_617), "nobody can reach {path}");
    }

    #[test]
    fn windows_keeps_its_network() {
        assert!(refused(r"C:\Windows\System32\svchost.exe").is_some());
        assert!(refused("").is_some());
        assert!(refused(r"C:\Program Files\App\app.exe").is_none());
        assert_eq!(block(r"C:\Windows\System32\svchost.exe"), Err(INVALID));
        assert_eq!(block(r"C:\there is no such file.exe"), Err(INVALID));
    }
}
