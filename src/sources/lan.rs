//! The table of the devices this PC has spoken with in its own network: Windows keeps the hardware
//! address of each.

use std::net::Ipv4Addr;

use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIpNetTable2, MIB_IPNET_TABLE2};
use windows_sys::Win32::Networking::WinSock::{NlnsIncomplete, NlnsPermanent, NlnsReachable, NlnsUnreachable, AF_INET};

use crate::neighbours::Entry;

pub fn table() -> Vec<Entry> {
    let mut out = Vec::new();
    let mut table: *mut MIB_IPNET_TABLE2 = std::ptr::null_mut();
    // SAFETY: Windows makes the table and says how many rows it has; it is given back at the end.
    unsafe {
        if GetIpNetTable2(AF_INET, &mut table) != 0 || table.is_null() {
            return out;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for row in rows.iter().filter(|row| row.PhysicalAddressLength == 6) {
            let mut mac = [0; 6];
            mac.copy_from_slice(&row.PhysicalAddress[..6]);
            // in every other state it was there a while ago
            let known = [(NlnsReachable, true), (NlnsPermanent, true), (NlnsUnreachable, false), (NlnsIncomplete, false)];
            let answers = known.iter().find(|(state, _)| *state == row.State).map(|(_, there)| *there);
            out.push(Entry { ip: Ipv4Addr::from(row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes()), mac, answers });
        }
        FreeMibTable(table.cast());
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_table_is_read() {
        // a PC without a network has only its fixed entries, for groups and for everybody
        assert!(super::table().iter().all(|entry| !entry.ip.is_unspecified()));
    }
}
