//! The screens in use, with what each of them says about itself.

use windows_sys::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};

use super::reg::{Key, Value, MACHINE};
use crate::edid::{Link, Panel};

pub fn panels() -> Vec<Panel> {
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: Windows tells how much room it needs and gets that much.
    let paths = unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != 0 {
            return Vec::new();
        }
        let mut list: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); paths as usize];
        let mut details: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, list.as_mut_ptr(), &mut modes, details.as_mut_ptr(), std::ptr::null_mut()) != 0 {
            return Vec::new();
        }
        list.truncate(paths as usize);
        list
    };
    paths.iter().filter_map(panel).collect()
}

fn panel(path: &DISPLAYCONFIG_PATH_INFO) -> Option<Panel> {
    // SAFETY: a question with its size and its kind, answered in place.
    let told = unsafe {
        let mut told: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
        told.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        told.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        told.header.adapterId = path.targetInfo.adapterId;
        told.header.id = path.targetInfo.id;
        if DisplayConfigGetDeviceInfo(&mut told.header) != 0 {
            return None;
        }
        told
    };
    let link = match told.outputTechnology {
        // HDMI, DisplayPort inside and outside, through USB, DVI, VGA, LVDS and the general "inside"
        i32::MIN | 6 | 11 | 13 => Link::Inside,
        0 => Link::Vga,
        4 => Link::Dvi,
        5 => Link::Hdmi,
        10 => Link::DisplayPort,
        18 => Link::UsbC,
        15 => Link::Wireless,
        _ => Link::Other,
    };
    let length = told.monitorDevicePath.iter().position(|unit| *unit == 0).unwrap_or(0);
    let place = String::from_utf16_lossy(&told.monitorDevicePath[..length]);
    // some drivers leave the place empty and tell only the maker and the model
    let bytes = in_registry(&place).and_then(|place| words(&place)).or_else(|| {
        let model = format!(r"{LIST}\{}", model(told.edidManufactureId, told.edidProductCodeId));
        let mut which = Key::read(MACHINE, &model)?.subkeys();
        let own = format!("UID{}", path.targetInfo.id);
        which.sort_by_key(|name| !name.ends_with(&own));
        which.iter().find_map(|name| words(&format!(r"{model}\{name}")))
    })?;
    Panel::parse(&bytes, link)
}

const LIST: &str = r"SYSTEM\CurrentControlSet\Enum\DISPLAY";

fn words(place: &str) -> Option<Vec<u8>> {
    match Key::read(MACHINE, &format!(r"{place}\Device Parameters"))?.get("EDID")? {
        Value::Bytes(bytes) => Some(bytes),
        _ => None,
    }
}

/// Three letters packed into two bytes, the high one first, and the number of the model: "BOE0A2C".
fn model(maker: u16, product: u16) -> String {
    let maker = maker.swap_bytes();
    let letters: String = [10, 5, 0].into_iter().filter_map(|shift| char::from_u32(64 + u32::from(maker >> shift & 0x1f))).collect();
    format!("{letters}{product:04X}")
}

/// `\\?\DISPLAY#BOE0A2C#5&1b2#{...}` is `...\Enum\DISPLAY\BOE0A2C\5&1b2` in the registry.
fn in_registry(place: &str) -> Option<String> {
    let mut parts = place.trim_start_matches(r"\\?\").split('#');
    let (class, model, which) = (parts.next()?, parts.next()?, parts.next()?);
    Some(format!(r"SYSTEM\CurrentControlSet\Enum\{class}\{model}\{which}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_is_found_in_the_registry() {
        let place = r"\\?\DISPLAY#BOE0A2C#5&1b2c3d4&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(in_registry(place).as_deref(), Some(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\BOE0A2C\5&1b2c3d4&0&UID8388688"));
        assert_eq!(in_registry("nothing"), None);
        assert_eq!(in_registry(""), None);
        assert_eq!(model(0xaf06, 0xa68b), "AUOA68B");
    }

    #[test]
    fn the_screens_of_this_pc() {
        for panel in panels() {
            println!("{panel:?}\n  {} {:?}", panel.shape(), panel.colour_words());
        }
    }
}
