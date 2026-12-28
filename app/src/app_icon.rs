//! An app's own picture, taken out of its program file.

use std::ptr::null_mut;

use desk_control::pc::read::wide;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW};

/// Square, four bytes a pixel, with the colour already multiplied by how solid it is.
#[derive(Debug)]
pub struct Pixels {
    pub size: usize,
    pub rgba: Vec<u8>,
}

/// Nearly every program has one drawn at this size, and it's at least as big as the page ever shows.
const SIZE: i32 = 32;

/// None when the program has no picture, or can't be read.
pub fn of(program: &str) -> Option<Pixels> {
    unsafe {
        let mut icon: HICON = null_mut();
        // The path goes in a fixed box of 260 letters, and a longer one has no picture.
        let mut path = [0u16; 260];
        let name = wide(program);
        path.get_mut(..name.len())?.copy_from_slice(&name);
        let n = PrivateExtractIconsW(path.as_ptr(), 0, SIZE, SIZE, &mut icon, null_mut(), 1, 0);
        if n == 0 || n == u32::MAX || icon.is_null() {
            return None;
        }
        let pixels = pixels(icon);
        DestroyIcon(icon);
        pixels
    }
}

unsafe fn pixels(icon: HICON) -> Option<Pixels> {
    unsafe {
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info) == 0 {
            return None;
        }
        let n = (SIZE * SIZE) as usize;
        let read = |bitmap: HBITMAP| {
            let mut head = BITMAPINFO::default();
            head.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: SIZE, biHeight: -SIZE, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut bits = vec![0u8; n * 4];
            let dc = CreateCompatibleDC(null_mut());
            let lines = GetDIBits(dc, bitmap, 0, SIZE as u32, bits.as_mut_ptr() as *mut _, &mut head, DIB_RGB_COLORS);
            DeleteDC(dc);
            (lines == SIZE).then_some(bits)
        };
        let (colour, mask) = (read(info.hbmColor), read(info.hbmMask));
        for b in [info.hbmColor, info.hbmMask] {
            if !b.is_null() {
                DeleteObject(b);
            }
        }
        let mut px = colour?;
        // An old one says what's see-through in a second picture, not in this one.
        if px.iter().skip(3).step_by(4).all(|a| *a == 0) {
            let mask = mask?;
            px.chunks_exact_mut(4).zip(mask.chunks_exact(4)).for_each(|(p, m)| p[3] = if m[0] == 0 { 255 } else { 0 });
        }
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
            let a = p[3] as u16;
            p[..3].iter_mut().for_each(|c| *c = (*c as u16 * a / 255) as u8);
        }
        Some(Pixels { size: SIZE as usize, rgba: px })
    }
}
