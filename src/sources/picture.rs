//! The picture inside a program file.

use egui::Color32;

use super::win;

/// The first icon of a program file as `side` x `side` pixels.
pub fn extract(path: &str, side: usize) -> Option<Vec<Color32>> {
    use windows_sys::Win32::Graphics::Gdi::DeleteObject;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PrivateExtractIconsW, ICONINFO};

    let file = win::wide(path);
    let (mut icon, mut id) = (0isize, 0u32);
    let found = unsafe { PrivateExtractIconsW(file.as_ptr(), 0, side as i32, side as i32, &mut icon, &mut id, 1, 0) };
    if found == 0 || found == u32::MAX || icon == 0 {
        return None;
    }
    let mut info: ICONINFO = unsafe { std::mem::zeroed() };
    let known = unsafe { GetIconInfo(icon, &mut info) } != 0;
    let color = if known && info.hbmColor != 0 { bitmap(info.hbmColor, side) } else { None };
    let mask = if known && info.hbmMask != 0 && color.is_some() { bitmap(info.hbmMask, side) } else { None };
    unsafe {
        if info.hbmColor != 0 {
            DeleteObject(info.hbmColor);
        }
        if info.hbmMask != 0 {
            DeleteObject(info.hbmMask);
        }
        DestroyIcon(icon);
    }
    let color = color?;
    // old icons carry no transparency of their own but a mask: white is see-through
    let own = color.chunks_exact(4).any(|p| p[3] != 0);
    let pixels: Vec<Color32> = color
        .chunks_exact(4)
        .enumerate()
        .map(|(i, p)| {
            let alpha = if own {
                p[3]
            } else if mask.as_ref().is_some_and(|m| m[i * 4] > 127) {
                0
            } else {
                255
            };
            Color32::from_rgba_unmultiplied(p[2], p[1], p[0], alpha)
        })
        .collect();
    pixels.iter().any(|p| p.a() > 0).then_some(pixels)
}

/// Pixels of a bitmap as blue, green, red, alpha from the top row down.
fn bitmap(handle: isize, side: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::Graphics::Gdi::{GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};

    let mut header: BITMAPINFO = unsafe { std::mem::zeroed() };
    header.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    header.bmiHeader.biWidth = side as i32;
    header.bmiHeader.biHeight = -(side as i32);
    header.bmiHeader.biPlanes = 1;
    header.bmiHeader.biBitCount = 32;
    let mut pixels = vec![0u8; side * side * 4];
    let lines = unsafe {
        let screen = GetDC(0);
        let lines = GetDIBits(screen, handle, 0, side as u32, pixels.as_mut_ptr() as *mut std::ffi::c_void, &mut header, DIB_RGB_COLORS);
        ReleaseDC(0, screen);
        lines
    };
    (lines == side as i32).then_some(pixels)
}
