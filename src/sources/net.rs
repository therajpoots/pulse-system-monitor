//! Connection tables (TCP / UDP, v4 / v6, with owning process) and a
//! background reverse-DNS resolver. No administrator rights needed.

use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Once;

pub use super::nets::*;

/// Every physical / virtual Ethernet, Wi-Fi and mobile interface (no loopback, tunnels or filters).
pub fn if_table() -> Vec<IfRow> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return Vec::new();
    }
    let mut out = Vec::new();
    unsafe {
        let n = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), n);
        for r in rows {
            // 6 = Ethernet, 71 = Wi-Fi, 237 / 243 / 244 = mobile broadband; 24 = loopback, 131 = tunnel
            if !matches!(r.Type, 6 | 71 | 237 | 243 | 244) {
                continue;
            }
            // NDIS filter / lightweight-filter instances ("…-QoS Packet Scheduler-0000") sit
            // on top of the real adapter and would count every byte twice
            let filter_interface = r.InterfaceAndOperStatusFlags._bitfield & 0x02 != 0;
            if filter_interface {
                continue;
            }
            let desc_len = r.Description.iter().position(|c| *c == 0).unwrap_or(r.Description.len());
            let description = String::from_utf16_lossy(&r.Description[..desc_len]);
            let lower = description.to_ascii_lowercase();
            if lower.contains("wan miniport") || lower.contains("-0000") || lower.contains("filter driver") || lower.contains("packet scheduler") || lower.contains("wi-fi direct virtual") || lower.contains("kernel debug") || lower.contains("isatap") || lower.contains("teredo") || lower.contains("pseudo") {
                continue;
            }
            out.push(IfRow {
                luid: r.InterfaceLuid.Value,
                description,
                up: r.OperStatus == 1,
                hardware: r.InterfaceAndOperStatusFlags._bitfield & 0x01 != 0,
                in_octets: r.InOctets,
                out_octets: r.OutOctets,
                in_packets: r.InUcastPkts + r.InNUcastPkts,
                out_packets: r.OutUcastPkts + r.OutNUcastPkts,
                in_errors: r.InErrors,
                in_discards: r.InDiscards,
                out_queue: r.OutQLen,
                rx_speed_bps: r.ReceiveLinkSpeed,
            });
        }
        FreeMibTable(table as *const _);
    }
    // physical adapters only (a Bluetooth network only while it is connected); a machine
    // without any, for example inside some virtual machines, keeps what there is
    if out.iter().any(|r| r.hardware) {
        out.retain(|r| r.hardware && (r.up || !r.description.to_ascii_lowercase().contains("bluetooth")));
    }
    out
}

use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
    UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{getnameinfo, WSAStartup, AF_INET, AF_INET6, NI_NAMEREQD, SOCKADDR, WSADATA};

use crate::snapshot::ConnSample;

pub fn tcp_state_name(state: u32) -> &'static str {
    match state {
        1 => "closed",
        2 => "listening",
        3 => "syn sent",
        4 => "syn received",
        5 => "established",
        6 => "fin wait 1",
        7 => "fin wait 2",
        8 => "close wait",
        9 => "closing",
        10 => "last ack",
        11 => "time wait",
        12 => "delete",
        _ => "?",
    }
}

fn port(dw: u32) -> u16 {
    u16::from_be((dw & 0xFFFF) as u16)
}

/// One of the connection tables, which say themselves how much room they need. A table can grow
/// between the question and the reading: there is some slack, and more of it with every other try.
/// An empty one would look as if every connection had ended.
fn read_table(read: impl Fn(*mut c_void, &mut u32) -> u32) -> Vec<u64> {
    const SLACK: u32 = 2048;
    let mut size = 0;
    read(std::ptr::null_mut(), &mut size);
    for attempt in 0..7 {
        size += SLACK << attempt;
        let mut buffer = vec![0u64; size as usize / 8];
        size = std::mem::size_of_val(&buffer[..]) as u32;
        if read(buffer.as_mut_ptr().cast(), &mut size) == 0 {
            return buffer;
        }
    }
    vec![0]
}

/// The rows of such a table: a count, and behind it that many rows of four-byte fields.
///
/// # Safety
/// `Row` must be the row type of the table that `read_table` returned.
unsafe fn rows<Row>(table: &[u64]) -> &[Row] {
    let start = table.as_ptr().cast::<u32>();
    let room = (std::mem::size_of_val(table) - 4) / std::mem::size_of::<Row>();
    std::slice::from_raw_parts(start.add(1).cast(), (*start as usize).min(room))
}

fn tcp_row(pid: u32, local: IpAddr, local_port: u32, remote: IpAddr, remote_port: u32, state: u32) -> ConnSample {
    const LISTENING: u32 = 2;
    // newer versions of Windows 11 note other states for most of the waiting ports; what
    // they have in common is that there is no other end
    let waits = state == LISTENING || (remote.is_unspecified() && remote_port == 0);
    ConnSample {
        pid,
        tcp: true,
        local,
        local_port: port(local_port),
        remote: (!waits).then_some(remote),
        remote_port: if waits { 0 } else { port(remote_port) },
        state: tcp_state_name(if waits { LISTENING } else { state }).to_owned(),
        established: !waits && state == 5,
    }
}

fn udp_row(pid: u32, local: IpAddr, local_port: u32) -> ConnSample {
    ConnSample { pid, tcp: false, local, local_port: port(local_port), remote: None, remote_port: 0, state: "udp".to_owned(), established: false }
}

/// All TCP connections / listeners and UDP sockets with their owning PID.
pub fn connections() -> Vec<ConnSample> {
    let v4 = |address: u32| IpAddr::V4(Ipv4Addr::from(u32::from_be(address)));
    let v6 = |address: [u8; 16]| IpAddr::V6(Ipv6Addr::from(address));
    let tcp = |family: u16| read_table(|at, size| unsafe { GetExtendedTcpTable(at, size, 0, family as u32, TCP_TABLE_OWNER_PID_ALL, 0) });
    let udp = |family: u16| read_table(|at, size| unsafe { GetExtendedUdpTable(at, size, 0, family as u32, UDP_TABLE_OWNER_PID, 0) });
    let mut out = Vec::new();
    unsafe {
        let table = tcp(AF_INET);
        out.extend(rows::<MIB_TCPROW_OWNER_PID>(&table).iter().map(|r| tcp_row(r.dwOwningPid, v4(r.dwLocalAddr), r.dwLocalPort, v4(r.dwRemoteAddr), r.dwRemotePort, r.dwState)));
        let table = tcp(AF_INET6);
        out.extend(rows::<MIB_TCP6ROW_OWNER_PID>(&table).iter().map(|r| tcp_row(r.dwOwningPid, v6(r.ucLocalAddr), r.dwLocalPort, v6(r.ucRemoteAddr), r.dwRemotePort, r.dwState)));
        let table = udp(AF_INET);
        out.extend(rows::<MIB_UDPROW_OWNER_PID>(&table).iter().map(|r| udp_row(r.dwOwningPid, v4(r.dwLocalAddr), r.dwLocalPort)));
        let table = udp(AF_INET6);
        out.extend(rows::<MIB_UDP6ROW_OWNER_PID>(&table).iter().map(|r| udp_row(r.dwOwningPid, v6(r.ucLocalAddr), r.dwLocalPort)));
    }
    out
}

/// The name of an address, from the name servers. Waits for the answer.
pub fn reverse_lookup(ip: IpAddr) -> Option<String> {
    static BEGUN: Once = Once::new();
    BEGUN.call_once(|| unsafe {
        let mut data: WSADATA = std::mem::zeroed();
        WSAStartup(0x0202, &mut data);
    });
    let mut host = vec![0u8; 256];
    let (buf, len): (Vec<u8>, i32) = match ip {
        IpAddr::V4(v4) => {
            let mut b = vec![0u8; 16];
            b[0..2].copy_from_slice(&(AF_INET as u16).to_ne_bytes());
            b[4..8].copy_from_slice(&v4.octets());
            (b, 16)
        }
        IpAddr::V6(v6) => {
            let mut b = vec![0u8; 28];
            b[0..2].copy_from_slice(&(AF_INET6 as u16).to_ne_bytes());
            b[8..24].copy_from_slice(&v6.octets());
            (b, 28)
        }
    };
    let rc = unsafe { getnameinfo(buf.as_ptr() as *const SOCKADDR, len, host.as_mut_ptr(), host.len() as u32, std::ptr::null_mut(), 0, NI_NAMEREQD as i32) };
    if rc != 0 {
        return None;
    }
    let end = host.iter().position(|b| *b == 0).unwrap_or(host.len());
    let name = String::from_utf8_lossy(&host[..end]).to_string();
    (!name.is_empty()).then_some(name)
}

// ---- adapter inventory ------------------------------------------------------

use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH};
use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

use crate::snapshot::{AdapterInfo, WifiInfo};

/// Decodes a SOCKADDR (v4 / v6) into an IpAddr.
unsafe fn sockaddr_ip(sa: *const SOCKADDR, len: i32) -> Option<IpAddr> {
    if sa.is_null() || len < 8 {
        return None;
    }
    let bytes = std::slice::from_raw_parts(sa as *const u8, len as usize);
    let family = u16::from_ne_bytes([bytes[0], bytes[1]]);
    if family == AF_INET as u16 && len >= 8 {
        Some(IpAddr::V4(Ipv4Addr::new(bytes[4], bytes[5], bytes[6], bytes[7])))
    } else if family == AF_INET6 as u16 && len >= 24 {
        let mut o = [0u8; 16];
        o.copy_from_slice(&bytes[8..24]);
        Some(IpAddr::V6(Ipv6Addr::from(o)))
    } else {
        None
    }
}

unsafe fn pwstr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

fn if_type_name(t: u32) -> &'static str {
    match t {
        6 => "Ethernet",
        71 => "Wi-Fi",
        24 => "loopback",
        131 => "tunnel",
        23 => "PPP",
        237 => "WWAN",
        _ => "other",
    }
}

/// Every network adapter with its addresses, gateways, DNS servers, DHCP, link speed and status.
pub fn adapters() -> Vec<AdapterInfo> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size: u32 = 16 * 1024;
    let mut buf = vec![0u8; size as usize];
    let mut rc = unsafe { GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut size) };
    if rc == 111 {
        // ERROR_BUFFER_OVERFLOW: retry with the required size
        buf = vec![0u8; size as usize];
        rc = unsafe { GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut size) };
    }
    if rc != 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    unsafe {
        while !p.is_null() {
            let a = &*p;
            let mut info = AdapterInfo {
                name: pwstr(a.FriendlyName),
                description: pwstr(a.Description),
                kind: if_type_name(a.IfType).to_owned(),
                up: a.OperStatus == 1,
                mac: {
                    let n = (a.PhysicalAddressLength as usize).min(8);
                    (0..n).map(|i| format!("{:02X}", a.PhysicalAddress[i])).collect::<Vec<_>>().join(":")
                },
                // a disconnected port reports -1 (ULONG64 max) for "unknown"
                tx_speed_bps: if a.TransmitLinkSpeed == u64::MAX { 0 } else { a.TransmitLinkSpeed },
                rx_speed_bps: if a.ReceiveLinkSpeed == u64::MAX { 0 } else { a.ReceiveLinkSpeed },
                dhcp: a.Anonymous2.Flags & 0x4 != 0,
                dns_suffix: pwstr(a.DnsSuffix),
                addresses: Vec::new(),
                networks: Vec::new(),
                gateways: Vec::new(),
                dns_servers: Vec::new(),
                dhcp_server: None,
            };
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                if let Some(ip) = sockaddr_ip((*u).Address.lpSockaddr, (*u).Address.iSockaddrLength) {
                    info.addresses.push(ip);
                    if let IpAddr::V4(ip) = ip {
                        info.networks.push((ip, (*u).OnLinkPrefixLength));
                    }
                }
                u = (*u).Next;
            }
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() {
                if let Some(ip) = sockaddr_ip((*g).Address.lpSockaddr, (*g).Address.iSockaddrLength) {
                    info.gateways.push(ip);
                }
                g = (*g).Next;
            }
            let mut d = a.FirstDnsServerAddress;
            while !d.is_null() {
                if let Some(ip) = sockaddr_ip((*d).Address.lpSockaddr, (*d).Address.iSockaddrLength) {
                    info.dns_servers.push(ip);
                }
                d = (*d).Next;
            }
            info.dhcp_server = sockaddr_ip(a.Dhcpv4Server.lpSockaddr, a.Dhcpv4Server.iSockaddrLength);
            out.push(info);
            p = a.Next;
        }
    }
    out.sort_by(|a, b| b.up.cmp(&a.up).then(a.kind.cmp(&b.kind)));
    out
}

// ---- Wi-Fi link -------------------------------------------------------------

/// WLAN API loaded at run time: `wlanapi.dll` is missing on some Windows Server
/// installs, and a static import would stop the exe from starting there.
struct Wlan {
    open: unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut windows_sys::Win32::Foundation::HANDLE) -> u32,
    enum_interfaces: unsafe extern "system" fn(windows_sys::Win32::Foundation::HANDLE, *const c_void, *mut *mut windows_sys::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO_LIST) -> u32,
    query: unsafe extern "system" fn(windows_sys::Win32::Foundation::HANDLE, *const windows_sys::core::GUID, i32, *const c_void, *mut u32, *mut *mut c_void, *mut i32) -> u32,
    free: unsafe extern "system" fn(*const c_void),
    close: unsafe extern "system" fn(windows_sys::Win32::Foundation::HANDLE, *const c_void) -> u32,
}

fn wlan() -> Option<&'static Wlan> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    static LIB: std::sync::OnceLock<Option<Wlan>> = std::sync::OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let name: Vec<u16> = "wlanapi.dll".encode_utf16().chain(std::iter::once(0)).collect();
        let lib = LoadLibraryW(name.as_ptr());
        if lib == 0 {
            return None;
        }
        macro_rules! sym {
            ($name:literal) => {
                std::mem::transmute(GetProcAddress(lib, concat!($name, "\0").as_ptr())?)
            };
        }
        Some(Wlan {
            open: sym!("WlanOpenHandle"),
            enum_interfaces: sym!("WlanEnumInterfaces"),
            query: sym!("WlanQueryInterface"),
            free: sym!("WlanFreeMemory"),
            close: sym!("WlanCloseHandle"),
        })
    })
    .as_ref()
}

/// Current Wi-Fi connection (SSID, signal, rates, PHY, security) of the first wireless interface.
pub fn wifi() -> Option<WifiInfo> {
    use windows_sys::Win32::NetworkManagement::WiFi::{WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST};
    const WLAN_INTF_OPCODE_CURRENT_CONNECTION: i32 = 7;
    let api = wlan()?;
    unsafe {
        let mut version = 0u32;
        let mut handle: windows_sys::Win32::Foundation::HANDLE = 0;
        if (api.open)(2, std::ptr::null(), &mut version, &mut handle) != 0 {
            return None;
        }
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let mut result = None;
        if (api.enum_interfaces)(handle, std::ptr::null(), &mut list) == 0 && !list.is_null() {
            let count = (*list).dwNumberOfItems as usize;
            let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), count);
            for intf in items {
                if intf.isState != 1 {
                    // wlan_interface_state_connected
                    continue;
                }
                let mut size = 0u32;
                let mut data: *mut c_void = std::ptr::null_mut();
                let mut opcode_type = 0;
                let rc = (api.query)(handle, &intf.InterfaceGuid, WLAN_INTF_OPCODE_CURRENT_CONNECTION, std::ptr::null(), &mut size, &mut data, &mut opcode_type);
                if rc == 0 && !data.is_null() {
                    let attrs = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                    let assoc = &attrs.wlanAssociationAttributes;
                    let ssid_len = (assoc.dot11Ssid.uSSIDLength as usize).min(32);
                    let ssid = String::from_utf8_lossy(&assoc.dot11Ssid.ucSSID[..ssid_len]).to_string();
                    let phy = match assoc.dot11PhyType {
                        4 => "802.11a",
                        5 => "802.11g",
                        6 => "802.11n (Wi-Fi 4)",
                        7 => "802.11ac (Wi-Fi 5)",
                        8 => "802.11ax (Wi-Fi 6)",
                        9 => "802.11be (Wi-Fi 7)",
                        _ => "802.11",
                    };
                    let sec = &attrs.wlanSecurityAttributes;
                    let auth = match sec.dot11AuthAlgorithm {
                        1 => "open",
                        2 => "shared key",
                        3 => "WPA",
                        4 => "WPA-PSK",
                        6 => "WPA2",
                        7 => "WPA2-PSK",
                        8 => "WPA3",
                        9 => "WPA3-SAE",
                        10 => "OWE",
                        11 => "WPA3-Enterprise",
                        _ => "?",
                    };
                    let cipher = match sec.dot11CipherAlgorithm {
                        0 => "none",
                        1 | 5 => "WEP",
                        2 => "TKIP",
                        4 => "AES-CCMP",
                        6 => "WEP",
                        8 => "GCMP",
                        9 => "GCMP-256",
                        _ => "?",
                    };
                    result = Some(WifiInfo {
                        interface: pwstr(intf.strInterfaceDescription.as_ptr()),
                        ssid,
                        bssid: assoc.dot11Bssid.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":"),
                        signal_pct: assoc.wlanSignalQuality,
                        rx_rate_mbps: assoc.ulRxRate as f32 / 1000.0,
                        tx_rate_mbps: assoc.ulTxRate as f32 / 1000.0,
                        phy: phy.to_owned(),
                        security: format!("{auth} · {cipher}"),
                    });
                    (api.free)(data);
                    break;
                }
            }
            (api.free)(list as *mut c_void);
        }
        (api.close)(handle, std::ptr::null());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream, UdpSocket};

    #[test]
    fn a_table_that_grows_is_read_again() {
        // needs two thousand bytes more every time it is asked
        let asked = std::cell::Cell::new(0u32);
        let table = read_table(|at, size| {
            asked.set(asked.get() + 1);
            let needed = 40_000 + 2_500 * asked.get();
            if at.is_null() || *size < needed {
                *size = needed;
                return 122;
            }
            unsafe { at.cast::<u32>().write(7) };
            0
        });
        assert_eq!((table[0] as u32, asked.get()), (7, 3));
        // one that never answers is empty
        assert_eq!(read_table(|_, _| 5), [0]);
    }

    #[test]
    fn sees_its_own_sockets() {
        let waiting = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = waiting.local_addr().unwrap().port();
        let asking = TcpStream::connect(("127.0.0.1", at)).unwrap();
        let from = asking.local_addr().unwrap().port();
        let _answered = waiting.accept().unwrap();
        let datagrams = UdpSocket::bind("[::1]:0").unwrap();

        let mine: Vec<ConnSample> = connections().into_iter().filter(|c| c.pid == std::process::id()).collect();
        let listener = mine.iter().find(|c| c.tcp && c.local_port == at && c.remote.is_none()).expect("the waiting port");
        assert_eq!((listener.state.as_str(), listener.established), ("listening", false));
        let link = mine.iter().find(|c| c.local_port == from && c.remote.is_some()).expect("the open connection");
        assert_eq!((link.remote_port, link.state.as_str(), link.established), (at, "established", true));
        assert!(mine.iter().any(|c| !c.tcp && c.local_port == datagrams.local_addr().unwrap().port() && c.local.is_ipv6()));
    }

    #[test]
    fn a_port_without_another_end_waits_whatever_its_state_says() {
        let nobody = IpAddr::from([0, 0, 0, 0]);
        let far = IpAddr::from([1, 1, 1, 1]);
        for state in [0, 1, 2, 6] {
            let row = tcp_row(4, nobody, 0x8700, nobody, 0, state);
            assert_eq!((row.local_port, row.remote, row.state.as_str()), (135, None, "listening"));
        }
        assert_eq!(tcp_row(4, nobody, 0, far, 0xBB01, 8).state, "close wait");
        assert_eq!(tcp_row(4, nobody, 0, far, 0xBB01, 8).remote_port, 443);
    }
}
