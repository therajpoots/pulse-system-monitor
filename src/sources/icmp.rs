//! Echo requests through the ICMP functions of Windows, which need no special rights.

use std::ffi::c_void;
use std::net::Ipv4Addr;
use std::ptr::{null, null_mut};
use std::time::Instant;

use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetIpForwardTable, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, IcmpSendEcho2Ex, ICMP_ECHO_REPLY, MIB_IPFORWARDTABLE,
};

pub struct Icmp(isize);

impl Icmp {
    pub fn open() -> Option<Icmp> {
        let handle = unsafe { IcmpCreateFile() };
        (handle != -1 && handle != 0).then_some(Icmp(handle))
    }

    /// One question; the milliseconds until the answer, `None` when nobody answers in time. With
    /// `source` it leaves through the adapter that has this address.
    pub fn echo(&mut self, source: Option<Ipv4Addr>, to: Ipv4Addr, patience_ms: u32) -> Option<f32> {
        let network_order = |ip: Ipv4Addr| u32::from_be_bytes(ip.octets()).to_be();
        let payload = [0x50u8; 32];
        let (words, count) = (payload.as_ptr() as *const c_void, payload.len() as u16);
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 8];
        let (room, size) = (reply.as_mut_ptr() as *mut c_void, reply.len() as u32);
        let started = Instant::now();
        let answers = unsafe {
            match source {
                None => IcmpSendEcho(self.0, network_order(to), words, count, null(), room, size, patience_ms),
                Some(source) => IcmpSendEcho2Ex(self.0, 0, None, null(), network_order(source), network_order(to), words, count, null(), room, size, patience_ms),
            }
        };
        if answers == 0 {
            return None;
        }
        let told = unsafe { &*(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
        // below a millisecond Windows says 0: the own clock knows better
        let ms = if told.RoundTripTime == 0 { started.elapsed().as_secs_f32() * 1000.0 } else { told.RoundTripTime as f32 };
        (told.Status == 0).then_some(ms)
    }
}

impl Drop for Icmp {
    fn drop(&mut self) {
        unsafe { IcmpCloseHandle(self.0) };
    }
}

/// Default IPv4 gateway from the routing table (destination 0.0.0.0).
pub fn default_gateway() -> Option<Ipv4Addr> {
    let mut size: u32 = 0;
    unsafe {
        GetIpForwardTable(null_mut(), &mut size, 0);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetIpForwardTable(buf.as_mut_ptr() as *mut MIB_IPFORWARDTABLE, &mut size, 1) != 0 {
            return None;
        }
        let table = &*(buf.as_ptr() as *const MIB_IPFORWARDTABLE);
        let rows = std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
        rows.iter()
            .filter(|r| r.dwForwardDest == 0 && r.dwForwardNextHop != 0)
            .min_by_key(|r| r.dwForwardMetric1)
            .map(|r| Ipv4Addr::from(u32::from_be(r.dwForwardNextHop)))
    }
}
