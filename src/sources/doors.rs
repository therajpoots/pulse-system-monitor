//! What leads into this PC from outside, as Windows has it written down: folders it shares, certificates that
//! somebody has added, who may sign in, who works on it from elsewhere, and services that take orders.

use windows_sys::Win32::Foundation::PSID;
use windows_sys::Win32::NetworkManagement::NetManagement::{
    NetApiBufferFree, NetLocalGroupGetMembers, NetUserEnum, FILTER_NORMAL_ACCOUNT, LOCALGROUP_MEMBERS_INFO_1, MAX_PREFERRED_LENGTH, UF_ACCOUNTDISABLE, USER_INFO_20,
};
use windows_sys::Win32::Security::Cryptography::{
    CertCloseStore, CertEnumCertificatesInStore, CertGetNameStringW, CertOpenStore, CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_REGISTRY_W,
    CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG,
};
use windows_sys::Win32::Security::{CreateWellKnownSid, LookupAccountSidW, WinBuiltinAdministratorsSid};
use windows_sys::Win32::System::RemoteDesktop::{
    WTSActive, WTSClientName, WTSClientProtocolType, WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW,
};
use windows_sys::Win32::System::Services::{CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS};

use super::eventlog::{self, Want};
use super::reg::{Key, MACHINE};
use super::win::wide;

/// Text that Windows owns, up to its zero.
unsafe fn text(from: *const u16) -> String {
    if from.is_null() {
        return String::new();
    }
    let mut length = 0;
    while *from.add(length) != 0 {
        length += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(from, length))
}

// ---- folders ----------------------------------------------------------------------------------------

/// Folders that other computers can open: their names in the network, and where they lie. The ones Windows
/// itself makes for administrators are not among them.
pub fn shares() -> Vec<(String, String)> {
    let Some(key) = Key::read(MACHINE, r"SYSTEM\CurrentControlSet\Services\LanmanServer\Shares") else { return Vec::new() };
    key.raw_values().into_iter().filter(|(name, ..)| !name.ends_with('$')).filter_map(|(name, _, data)| Some((name, shared_folder(&data)?))).collect()
}

/// The entry of a share is a list of texts: "Path=C:\Pictures", "Type=0" for a folder, and others.
fn shared_folder(data: &[u8]) -> Option<String> {
    let units: Vec<u16> = data.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    let parts: Vec<String> = units.split(|unit| *unit == 0).map(String::from_utf16_lossy).collect();
    let value = |key: &str| parts.iter().find_map(|part| part.strip_prefix(key));
    let folder = value("Path=")?;
    // a printer that is shared stands in the same list
    (value("Type=").is_none_or(|kind| kind == "0") && folder.contains(":\\")).then(|| folder.to_owned())
}

// ---- certificates -------------------------------------------------------------------------------------

/// The roots that every Windows brings along besides the list Microsoft keeps up to date: the beginnings of
/// their SHA-256.
const OF_WINDOWS: [&str; 12] = [
    "6ef914723f089d2adaff98d470a3651c",
    "4898b1749717a594a2030f47c83c272b",
    "caca93b9d23d2b6fa76e8b8471931e0d",
    "3fd4be8baad2f26e1bde06c7584bb720",
    "f38406e540d7a9d90cb4a9479299640f",
    "885de64c340e3ea70658f01e1145f957",
    "df545bf919a2439c36983b54cdfc903d",
    "847df6a78497943f27fc72eb93f9a637",
    "65af95f4be86847344634282f941b2e6",
    "5b789987f3c4055b8700941b33783a5f",
    "8a5e4881d42f7475e8ec3726fcd5e518",
    "6b6c1e01f590f5afc5fcf85cd0b93968",
];

/// The certificates of a store with their names.
fn certificates(of_the_registry: bool, whole_pc: bool, store: &str) -> Vec<(Vec<u8>, String)> {
    const MACHINE_STORE: u32 = 0x2_0000;
    const USER_STORE: u32 = 0x1_0000;
    let place = if whole_pc { MACHINE_STORE } else { USER_STORE };
    let provider = if of_the_registry { CERT_STORE_PROV_SYSTEM_REGISTRY_W } else { CERT_STORE_PROV_SYSTEM_W };
    let mut found = Vec::new();
    // SAFETY: a store that is only read; every certificate is released by asking for the next one.
    unsafe {
        let name = wide(store);
        let handle = CertOpenStore(provider, 0, 0, place | CERT_STORE_READONLY_FLAG | CERT_STORE_OPEN_EXISTING_FLAG, name.as_ptr().cast());
        if handle.is_null() {
            return found;
        }
        let mut one = CertEnumCertificatesInStore(handle, std::ptr::null());
        while !one.is_null() {
            let raw = std::slice::from_raw_parts((*one).pbCertEncoded, (*one).cbCertEncoded as usize).to_vec();
            let mut shown = [0u16; 200];
            CertGetNameStringW(one, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, std::ptr::null(), shown.as_mut_ptr(), shown.len() as u32);
            found.push((raw, text(shown.as_ptr())));
            one = CertEnumCertificatesInStore(handle, one);
        }
        CertCloseStore(handle, 0);
    }
    found
}

/// Roots this PC trusts although neither Windows brought them along nor Microsoft lists them, and whether the
/// whole PC trusts them or only this user. None when the list of Microsoft is not there: then nothing can be said.
pub fn added_roots() -> Option<Vec<(String, bool)>> {
    let listed: std::collections::HashSet<Vec<u8>> = certificates(true, true, "AuthRoot").into_iter().map(|(raw, _)| raw).collect();
    if listed.is_empty() {
        return None;
    }
    let added = |raw: &[u8]| {
        let mut hash = crate::sha256::Sha256::default();
        hash.add(raw);
        !listed.contains(raw) && !OF_WINDOWS.contains(&&hash.finish()[..32])
    };
    // the store of a user also hands out what the whole PC trusts, so that one comes first
    let mut names: Vec<(String, bool)> = Vec::new();
    for whole_pc in [true, false] {
        for (raw, name) in certificates(false, whole_pc, "ROOT") {
            if added(&raw) && !names.iter().any(|(known, _)| *known == name) {
                names.push((name, whole_pc));
            }
        }
    }
    names.sort();
    Some(names)
}

// ---- people -------------------------------------------------------------------------------------------

/// Somebody who can sign in to this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub administrator: bool,
}

pub fn accounts() -> Vec<Account> {
    let administrators = administrators();
    let mut found = Vec::new();
    // SAFETY: Windows hands out a list with `read` entries, released below.
    unsafe {
        let (mut list, mut read, mut total) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
        NetUserEnum(std::ptr::null(), 20, FILTER_NORMAL_ACCOUNT, &mut list, MAX_PREFERRED_LENGTH, &mut read, &mut total, std::ptr::null_mut());
        if list.is_null() {
            return found;
        }
        for one in std::slice::from_raw_parts(list as *const USER_INFO_20, read as usize) {
            if one.usri20_flags & UF_ACCOUNTDISABLE == 0 {
                let name = text(one.usri20_name);
                found.push(Account { administrator: administrators.iter().any(|known| known.eq_ignore_ascii_case(&name)), name });
            }
        }
        NetApiBufferFree(list.cast());
    }
    found
}

/// The members of the group of administrators, whose name is another one in every language.
fn administrators() -> Vec<String> {
    let mut found = Vec::new();
    // SAFETY: the buffers are as large as stated, and the list is released below.
    unsafe {
        let mut sid = [0u8; 68];
        let mut size = sid.len() as u32;
        let id: PSID = sid.as_mut_ptr().cast();
        if CreateWellKnownSid(WinBuiltinAdministratorsSid, std::ptr::null_mut(), id, &mut size) == 0 {
            return found;
        }
        let (mut name, mut domain, mut kind) = ([0u16; 260], [0u16; 260], 0);
        let (mut name_length, mut domain_length) = (name.len() as u32, domain.len() as u32);
        if LookupAccountSidW(std::ptr::null(), id, name.as_mut_ptr(), &mut name_length, domain.as_mut_ptr(), &mut domain_length, &mut kind) == 0 {
            return found;
        }
        let (mut list, mut read, mut total) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
        NetLocalGroupGetMembers(std::ptr::null(), name.as_ptr(), 1, &mut list, MAX_PREFERRED_LENGTH, &mut read, &mut total, std::ptr::null_mut());
        if list.is_null() {
            return found;
        }
        found.extend(std::slice::from_raw_parts(list as *const LOCALGROUP_MEMBERS_INFO_1, read as usize).iter().map(|one| text(one.lgrmi1_name)));
        NetApiBufferFree(list.cast());
    }
    found
}

/// Whoever works on this PC over the network at this moment: the account, and the name of the other computer.
pub fn guests() -> Vec<(String, String)> {
    /// "Remote desktop", as Windows counts the ways to a session.
    const REMOTE: u16 = 2;
    let mut found = Vec::new();
    // SAFETY: Windows hands out a list with `count` entries, released below.
    unsafe {
        let (mut list, mut count) = (std::ptr::null_mut::<WTS_SESSION_INFOW>(), 0u32);
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut list, &mut count) == 0 || list.is_null() {
            return found;
        }
        let ask = |session: u32, what: i32| -> Option<Vec<u16>> {
            let (mut answer, mut bytes) = (std::ptr::null_mut::<u16>(), 0u32);
            if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, session, what, &mut answer, &mut bytes) == 0 || answer.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(answer, bytes as usize / 2).to_vec();
            WTSFreeMemory(answer.cast());
            Some(units)
        };
        let words = |units: Option<Vec<u16>>| units.map(|units| String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned()).unwrap_or_default();
        for one in std::slice::from_raw_parts(list, count as usize) {
            let remote = ask(one.SessionId, WTSClientProtocolType).and_then(|units| units.first().copied()) == Some(REMOTE);
            if remote && one.State == WTSActive {
                found.push((words(ask(one.SessionId, WTSUserName)), words(ask(one.SessionId, WTSClientName))));
            }
        }
        WTSFreeMemory(list.cast());
    }
    found
}

/// Somebody signed in from another computer, or tried to. Whether refused tries are written down at all depends on
/// a setting of Windows.
#[derive(Clone, Debug, PartialEq)]
pub struct SignIn {
    pub t: f64,
    pub who: String,
    pub from: String,
    pub failed: bool,
}

/// What the log of the sign-ins says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignIns {
    /// The newest first.
    pub list: Vec<SignIn>,
    /// Where the log begins: a small one forgets after a few days.
    pub since: Option<f64>,
    /// Somebody has emptied it.
    pub emptied: Option<f64>,
}

/// Of the last days. Only administrators may read that log. `own`: the addresses of this PC, which signs in to
/// itself when it opens its own shared folders.
pub fn sign_ins(days: f64, own: &[std::net::IpAddr]) -> Result<SignIns, String> {
    const SOURCE: &str = "Microsoft-Windows-Security-Auditing";
    const EMPTIED: u32 = 1102;
    let wants = [
        Want { source: SOURCE, ids: &[4624], also: " and EventData[Data[@Name='LogonType']='10' or Data[@Name='LogonType']='3']" },
        Want { source: SOURCE, ids: &[4625], also: "" },
        Want { source: "Microsoft-Windows-Eventlog", ids: &[EMPTIED], also: "" },
    ];
    let found = eventlog::read_strictly("Security", &wants, days * 86_400.0, 2_000)?;
    let here = super::win::host_name();
    // whoever only asks which PCs there are is written down as "anonymous" and may do nothing
    const NOBODY: &str = "S-1-5-7";
    let from_others = found.iter().filter(|raw| !raw.get("WorkstationName").eq_ignore_ascii_case(&here) && raw.get("TargetUserSid") != NOBODY);
    let list = from_others.filter_map(|raw| from_elsewhere(raw.t, raw.id, raw.get("TargetUserName"), raw.get("IpAddress"))).filter(|one| !own.iter().any(|ip| ip.to_string() == one.from));
    Ok(SignIns { list: list.collect(), since: eventlog::oldest("Security"), emptied: found.iter().find(|raw| raw.id == EMPTIED).map(|raw| raw.t) })
}

/// Windows signs in to itself all day long; only what comes from another address counts.
fn from_elsewhere(t: f64, id: u32, who: &str, from: &str) -> Option<SignIn> {
    let ip: std::net::IpAddr = from.trim().trim_start_matches("::ffff:").parse().ok()?;
    let elsewhere = !ip.is_loopback() && !ip.is_unspecified();
    elsewhere.then(|| SignIn { t, who: who.to_owned(), from: ip.to_string(), failed: id == 4625 })
}

// ---- services ------------------------------------------------------------------------------------------

/// Whether a service of this name is at work.
pub fn is_running(service: &str) -> bool {
    // SAFETY: handles that are closed again, and room for one state.
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager == 0 {
            return false;
        }
        let handle = OpenServiceW(manager, wide(service).as_ptr(), SERVICE_QUERY_STATUS);
        let mut state: SERVICE_STATUS = std::mem::zeroed();
        let known = handle != 0 && QueryServiceStatus(handle, &mut state) != 0;
        if handle != 0 {
            CloseServiceHandle(handle);
        }
        CloseServiceHandle(manager);
        known && state.dwCurrentState == SERVICE_RUNNING
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(parts: &[&str]) -> Vec<u8> {
        parts.iter().flat_map(|part| part.encode_utf16().chain([0])).chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn shared_folders_are_read() {
        assert_eq!(shared_folder(&list(&["CSCFlags=0", "MaxUses=4294967295", r"Path=C:\Pictures", "Permissions=0", "Type=0"])).as_deref(), Some(r"C:\Pictures"));
        assert_eq!(shared_folder(&list(&["Path=Laser,LocalsplOnly", "Type=1"])), None);
        assert_eq!(shared_folder(&list(&["Type=0"])), None);
        assert_eq!(shared_folder(&[1]), None);
    }

    #[test]
    fn only_others_count() {
        assert_eq!(from_elsewhere(1.0, 4624, "ada", "192.168.1.7"), Some(SignIn { t: 1.0, who: "ada".to_owned(), from: "192.168.1.7".to_owned(), failed: false }));
        assert!(from_elsewhere(1.0, 4625, "admin", "::ffff:203.0.113.9").is_some_and(|sign| sign.failed && sign.from == "203.0.113.9"));
        for own in ["-", "", "127.0.0.1", "::1"] {
            assert_eq!(from_elsewhere(1.0, 4624, "SYSTEM", own), None, "{own}");
        }
    }

    /// Whatever the answers are on this PC, there has to be one.
    #[test]
    fn this_pc_answers() {
        let accounts = accounts();
        assert!(!accounts.is_empty() && accounts.iter().all(|account| !account.name.is_empty()));
        assert!(!certificates(false, true, "ROOT").is_empty());
        let added = added_roots().unwrap_or_default();
        println!("{} accounts, {} administrators, {} shares, {} roots were added, {} guests", accounts.len(), administrators().len(), shares().len(), added.len(), guests().len());
        // whoever may not read the log hears that, and not that nothing has happened
        let sign_ins = sign_ins(7.0, &[]);
        assert_eq!(sign_ins.is_ok(), crate::sources::etw::is_elevated(), "{sign_ins:?}");
        assert!(sign_ins.is_err() || sign_ins.is_ok_and(|found| found.since.is_some()));
        assert!(!is_running("there is no such service"));
        assert!(is_running("Dnscache") || is_running("RpcSs"));
    }
}
