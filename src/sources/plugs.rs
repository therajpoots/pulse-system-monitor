//! Asks the USB hubs inside the PC for their sockets. Two connections of a hub can belong to one socket: the
//! quick one and the one for old devices. Hubs that somebody has plugged in are not looked into.

use std::ffi::c_void;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::win::{registry_string, wide};
use crate::sockets::{Device, Socket, Speed};

const fn usb(function: u32) -> u32 {
    0x22 << 16 | function << 2
}
const HUB: u32 = usb(258);
const HUB_BEHIND: u32 = usb(261);
const DRIVER: u32 = usb(264);
const CONNECTION: u32 = usb(274);
const SOCKET: u32 = usb(278);
const PROTOCOLS: u32 = usb(279);

struct Hub(HANDLE);

impl Drop for Hub {
    fn drop(&mut self) {
        // SAFETY: opened by `Hub::open`, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

impl Hub {
    fn open(path: &str) -> Option<Hub> {
        // SAFETY: a path that ends with 0.
        let hub = unsafe { CreateFileW(wide(path).as_ptr(), GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, 0) };
        (hub != INVALID_HANDLE_VALUE && hub != 0).then_some(Hub(hub))
    }

    /// Asks with the number of a connection in front; the answer takes the place of the question.
    fn ask<const N: usize>(&self, code: u32, port: u32, prepare: impl FnOnce(&mut [u8; N])) -> Option<[u8; N]> {
        let mut room = [0u8; N];
        room[..4].copy_from_slice(&port.to_le_bytes());
        prepare(&mut room);
        let mut size = 0u32;
        // SAFETY: the room is as large as stated.
        let told = unsafe { DeviceIoControl(self.0, code, room.as_ptr().cast::<c_void>(), N as u32, room.as_mut_ptr().cast::<c_void>(), N as u32, &mut size, std::ptr::null_mut()) };
        (told != 0).then_some(room)
    }

    fn ports(&self) -> u32 {
        self.ask::<80>(HUB, 0, |_| {}).map_or(0, |told| u32::from(told[6]))
    }

    /// A name that comes with its length in front.
    fn name(&self, code: u32, port: u32) -> Option<String> {
        let told = self.ask::<520>(code, port, |_| {})?;
        let units: Vec<u16> = told[8..].chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|unit| *unit != 0).collect();
        (!units.is_empty()).then(|| String::from_utf16_lossy(&units))
    }

    fn device(&self, port: u32) -> Option<(Device, bool)> {
        const NOTHING: u32 = 0;
        const WORKS: u32 = 1;
        let told = self.ask::<1024>(CONNECTION, port, |_| {})?;
        let state = u32::from_le_bytes(told[31..35].try_into().ok()?);
        if state == NOTHING {
            return None;
        }
        let quick = self.ask::<16>(PROTOCOLS, port, |room| {
            room[4..8].copy_from_slice(&16u32.to_le_bytes());
            // USB 1.1, 2 and 3
            room[8..12].copy_from_slice(&7u32.to_le_bytes());
        });
        let flags = quick.map_or(0, |told| u32::from_le_bytes([told[12], told[13], told[14], told[15]]));
        let speed = match told[23] {
            _ if flags & 4 != 0 => Speed::Fast,
            _ if flags & 1 != 0 => Speed::Usb3,
            3 => Speed::Usb3,
            2 => Speed::Usb2,
            _ => Speed::Slow,
        };
        let name = self.name(DRIVER, port).and_then(|driver| registry_string(&format!(r"SYSTEM\CurrentControlSet\Control\Class\{driver}"), "DriverDesc"));
        // it can do USB 3, but talks as slowly as USB 2
        let held_back = flags & 2 != 0 && flags & 1 == 0;
        Some((Device { name: name.unwrap_or_else(|| "a device".to_owned()), speed, held_back, trouble: state != WORKS }, told[24] != 0))
    }

    fn socket(&self, port: u32) -> Option<Wiring> {
        let told = self.ask::<600>(SOCKET, port, |_| {})?;
        let flags = u32::from_le_bytes([told[8], told[9], told[10], told[11]]);
        let name: Vec<u16> = told[16..].chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|unit| *unit != 0).collect();
        let port = u32::from(u16::from_le_bytes([told[14], told[15]]));
        let twin = (port > 0).then(|| (hub_id(&String::from_utf16_lossy(&name)).to_owned(), port));
        Some(Wiring { outside: flags & 1 != 0, type_c: flags & 8 != 0, twin })
    }
}

/// How a connection of a hub is wired.
struct Wiring {
    /// Somebody can plug something in.
    outside: bool,
    type_c: bool,
    /// The connection that belongs to the same socket: its hub, empty for the same one, and its number.
    twin: Option<(String, u32)>,
}

/// The part of the path that tells one hub from the others.
fn hub_id(path: &str) -> &str {
    path.split('#').nth(2).unwrap_or_default()
}

fn hubs() -> Vec<String> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT};
    const CLASS: GUID = GUID::from_u128(0xf18a0e88_c30c_11d0_8815_00a0c906bed8);
    let mut size = 0u32;
    // SAFETY: Windows tells how much room it needs and gets that much.
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(&mut size, &CLASS, std::ptr::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != 0 || size < 2 {
            return Vec::new();
        }
        let mut list = vec![0u16; size as usize];
        if CM_Get_Device_Interface_ListW(&CLASS, std::ptr::null(), list.as_mut_ptr(), size, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != 0 {
            return Vec::new();
        }
        list.split(|unit| *unit == 0).filter(|path| !path.is_empty()).map(String::from_utf16_lossy).collect()
    }
}

/// Every socket that somebody can reach, with what is in it now.
pub fn sockets() -> Vec<Socket> {
    let mut found = Vec::new();
    let mut open: Vec<(String, usize)> = hubs().into_iter().filter(|path| path.to_ascii_uppercase().contains("ROOT_HUB")).map(|path| (path, 0)).collect();
    open.sort();
    while let Some((path, depth)) = open.pop() {
        look_into(&path, depth, &mut found, &mut open);
    }
    found.sort_by(|a, b| a.key.cmp(&b.key));
    found
}

fn look_into(path: &str, depth: usize, found: &mut Vec<Socket>, open: &mut Vec<(String, usize)>) {
    let Some(hub) = Hub::open(path) else { return };
    let own = hub_id(path);
    for port in 1..=hub.ports().min(64) {
        let Some(wiring) = hub.socket(port) else { continue };
        let device = hub.device(port);
        if !wiring.outside {
            // a hub that is built in has sockets of its own
            if depth < 3 && device.as_ref().is_some_and(|(_, is_hub)| *is_hub) {
                if let Some(name) = hub.name(HUB_BEHIND, port) {
                    open.push((format!(r"\\.\{name}"), depth + 1));
                }
            }
            continue;
        }
        let here = format!("{own}:{port:02}").to_lowercase();
        let twin = wiring.twin.map(|(hub, port)| format!("{}:{port:02}", if hub.is_empty() { own } else { hub.as_str() }).to_lowercase()).filter(|twin| *twin != here);
        let fast = twin.is_some();
        // the smaller name stands for both sides
        let key = twin.into_iter().chain([here]).min().unwrap_or_default();
        let socket = Socket { key, type_c: wiring.type_c, fast, device: device.map(|(device, _)| device) };
        add(found, socket);
    }
}

/// Both sides of a socket have the same key. Of a hub that shows on both, the quick side counts.
fn add(found: &mut Vec<Socket>, new: Socket) {
    let Some(old) = found.iter_mut().find(|old| old.key == new.key) else { return found.push(new) };
    old.type_c |= new.type_c;
    old.fast |= new.fast;
    if new.device.as_ref().is_some_and(|new| old.device.as_ref().is_none_or(|old| new.speed > old.speed)) {
        old.device = new.device;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_are_one_socket() {
        let side = |fast: bool, speed: Option<Speed>| Socket { key: "4&1:09".into(), type_c: true, fast, device: speed.map(|speed| Device { speed, ..Device::default() }) };
        let mut found = Vec::new();
        add(&mut found, side(true, Some(Speed::Usb2)));
        add(&mut found, side(true, Some(Speed::Fast)));
        add(&mut found, Socket { key: "4&1:01".into(), ..Socket::default() });
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].device.as_ref().unwrap().speed, Speed::Fast);
        assert_eq!(hub_id(r"USB#ROOT_HUB30#4&1474365&0&0#{f18a0e88-c30c-11d0-8815-00a0c906bed8}"), "4&1474365&0&0");
    }

    #[test]
    fn the_sockets_of_this_pc() {
        assert_eq!((HUB, CONNECTION, SOCKET, PROTOCOLS), (0x220408, 0x220448, 0x220458, 0x22045c));
        let began = std::time::Instant::now();
        let all = sockets();
        println!("{} sockets in {:.0} ms", all.len(), began.elapsed().as_secs_f64() * 1000.0);
        for socket in all {
            println!("  {}  type C {}  fast {}  {:?}", socket.key, socket.type_c, socket.fast, socket.device);
        }
        for path in hubs() {
            let Some(hub) = Hub::open(&path) else { continue };
            for port in 1..=hub.ports() {
                let wiring = hub.socket(port).map(|w| (w.outside, w.type_c, w.twin));
                println!("    {} port {port}: {wiring:?} {:?}", hub_id(&path), hub.device(port).map(|(device, is_hub)| (device.name, is_hub)));
            }
        }
    }
}
