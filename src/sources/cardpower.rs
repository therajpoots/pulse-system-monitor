//! Whether a graphics card sleeps.
//!
//! In laptops Windows switches the second graphics card off (power state D3) as soon as no program needs it.
//! Asking its driver for a temperature, or Windows for its memory budget, switches it on again: half a second
//! of waiting and some watts from the battery, every time. The state itself stands in Windows' list of devices,
//! and reading it there leaves the card alone.

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW, CM_Locate_DevNodeW,
};

use super::win::wide;
use super::devices::{ids_from_instance, DevPropKey};

/// Windows' device class of graphics cards.
const DISPLAY_CLASS: &str = "{4d36e968-e325-11ce-bfc1-08002be10318}";
/// Only devices of a class, and only those that are there.
const OF_CLASS: u32 = 0x200;
const PRESENT: u32 = 0x100;
/// DEVPKEY_Device_PowerData: a CM_POWER_DATA whose second number is the state the device is in.
const POWER_DATA: DevPropKey = DevPropKey {
    fmtid: GUID { data1: 0xa45c_254e, data2: 0xdf1c, data3: 0x4efd, data4: [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0] },
    pid: 32,
};
/// D0, the state in which a device works; D1 to D3 are 2 to 4, and 0 is unknown.
const AWAKE: u32 = 1;

struct Card {
    vendor: u32,
    device: u32,
    node: u32,
}

/// The graphics cards of this PC, by the numbers of their maker and model.
#[derive(Default)]
pub struct Cards(Vec<Card>);

impl Cards {
    pub fn list() -> Cards {
        let cards = instances().into_iter().filter_map(|id| {
            let (vendor, device) = ids_from_instance(&id);
            let mut node = 0u32;
            let found = unsafe { CM_Locate_DevNodeW(&mut node, wide(&id).as_ptr(), 0) } == 0;
            (found && vendor != 0).then_some(Card { vendor: vendor as u32, device: device as u32, node })
        });
        Cards(cards.collect())
    }

    /// Whether the card is switched off. Of two cards of the same model both have to be.
    pub fn asleep(&self, vendor: u32, device: u32) -> bool {
        #[cfg(feature = "samples")]
        if vendor == 0x10DE && std::env::var_os("PULSE_SAMPLE_ASLEEP").is_some() {
            return true;
        }
        let mut states = self.0.iter().filter(|c| c.vendor == vendor && c.device == device).map(|c| state(c.node)).peekable();
        states.peek().is_some() && states.all(|state| state > AWAKE)
    }
}

/// The names under which Windows keeps the graphics cards.
fn instances() -> Vec<String> {
    let class = wide(DISPLAY_CLASS);
    let mut room = 0u32;
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut room, class.as_ptr(), OF_CLASS | PRESENT) } != 0 {
        return Vec::new();
    }
    let mut names = vec![0u16; room as usize + 1];
    if unsafe { CM_Get_Device_ID_ListW(class.as_ptr(), names.as_mut_ptr(), room, OF_CLASS | PRESENT) } != 0 {
        return Vec::new();
    }
    names.split(|c| *c == 0).filter(|name| !name.is_empty()).map(String::from_utf16_lossy).collect()
}

fn state(node: u32) -> u32 {
    let mut data = [0u32; 16];
    let mut size = std::mem::size_of_val(&data) as u32;
    let mut kind = 0u32;
    let key = &POWER_DATA as *const DevPropKey;
    let answer = unsafe { CM_Get_DevNode_PropertyW(node, key as *const _, &mut kind, data.as_mut_ptr() as *mut u8, &mut size, 0) };
    if answer == 0 && size >= 8 { data[1] } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_card_says_how_it_is() {
        let cards = Cards::list();
        for card in &cards.0 {
            println!("vendor {:04x} device {:04x}: state {}", card.vendor, card.device, state(card.node));
            assert!(state(card.node) <= 4);
        }
        assert!(!cards.asleep(0x1234, 0x5678), "a card that is not there does not sleep");
        assert!(!Cards::default().asleep(0x10DE, 0x1FBC));
    }
}
