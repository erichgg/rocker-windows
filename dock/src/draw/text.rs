//! Words, drawn by Windows' own text code (GDI) into memory and then laid on in the theme's colour. It's the lightest
//! documented way to draw text in software: nothing new is loaded, and no graphics card is used.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::core::PCWSTR;

use super::paint::Colour;
use super::picture::Canvas;

static REGULAR: &[u8] = include_bytes!("../../../app/brand/font/Barlow-Regular.ttf");
static SEMIBOLD: &[u8] = include_bytes!("../../../app/brand/font/Barlow-SemiBold.ttf");

/// Rocker's font at the sizes asked for so far, and a place in memory to draw on.
pub struct Words {
    dc: HDC,
    fonts: RefCell<HashMap<(u32, bool), HFONT>>,
    added: [HANDLE; 2],
}

/// How wide some words are, in pixels. The dock's layout asks this, and tests answer it with a stand-in.
pub trait Measure {
    fn width(&self, text: &str, px: f32, bold: bool) -> f32;
}

impl Words {
    pub fn new() -> Words {
        // Safety: both fonts live in the program for as long as it runs, and are only for this program.
        let added = [REGULAR, SEMIBOLD].map(|f| {
            // Windows writes how many fonts it found here.
            let found = 0u32;
            unsafe { AddFontMemResourceEx(f.as_ptr() as *const c_void, f.len() as u32, None, &found) }
        });
        // Safety: a drawing place in memory, with no window behind it.
        let dc = unsafe { CreateCompatibleDC(None) };
        Words { dc, fonts: RefCell::default(), added }
    }

    fn font(&self, px: f32, bold: bool) -> HFONT {
        let key = ((px * 4.0).round() as u32, bold);
        *self.fonts.borrow_mut().entry(key).or_insert_with(|| {
            let face: Vec<u16> = if bold { "Barlow SemiBold\0" } else { "Barlow\0" }.encode_utf16().collect();
            // Safety: every argument is a plain number or a string that ends in a zero.
            unsafe {
                CreateFontW(
                    -(px.round() as i32),
                    0,
                    0,
                    0,
                    if bold { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    PCWSTR(face.as_ptr()),
                )
            }
        })
    }

    /// Draw one line with its baseline at `base`, starting at `x`. Returns how wide it was.
    pub fn draw(&self, to: &mut Canvas, text: &str, x: f32, base: f32, px: f32, bold: bool, colour: Colour) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return 0.0;
        }
        // Safety: the drawing place and the picture are made here, used only here, and freed before returning.
        unsafe {
            let old_font = SelectObject(self.dc, self.font(px, bold).into());
            let (mut size, mut tm) = (SIZE::default(), TEXTMETRICW::default());
            let _ = GetTextExtentPoint32W(self.dc, &wide, &mut size);
            let _ = GetTextMetricsW(self.dc, &mut tm);
            let (w, h) = (size.cx + 2, tm.tmHeight.max(1));
            let head = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(picture) = CreateDIBSection(Some(self.dc), &head, DIB_RGB_COLORS, &mut bits, None, 0) else {
                SelectObject(self.dc, old_font);
                return size.cx as f32;
            };
            let old = SelectObject(self.dc, picture.into());
            // White on black, so each pixel's brightness says how much of it a letter covers.
            SetTextColor(self.dc, COLORREF(0x00FF_FFFF));
            SetBkMode(self.dc, TRANSPARENT);
            let _ = TextOutW(self.dc, 1, 0, &wide);
            let _ = GdiFlush();
            let px32 = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
            let mask: Vec<u8> = px32.iter().map(|p| (p >> 8) as u8).collect();
            to.cover(&mask, w, h, x.round() as i32 - 1, base.round() as i32 - tm.tmAscent, colour);
            SelectObject(self.dc, old);
            SelectObject(self.dc, old_font);
            let _ = DeleteObject(picture.into());
            size.cx as f32
        }
    }
}

impl Measure for Words {
    fn width(&self, text: &str, px: f32, bold: bool) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        // Safety: the font is ours, and it's put back before returning.
        unsafe {
            let old = SelectObject(self.dc, self.font(px, bold).into());
            let _ = GetTextExtentPoint32W(self.dc, &wide, &mut size);
            SelectObject(self.dc, old);
        }
        size.cx as f32
    }
}

impl Default for Words {
    fn default() -> Words {
        Words::new()
    }
}

impl Drop for Words {
    fn drop(&mut self) {
        // Safety: these were made in `new` and `font`, and nothing else holds them.
        unsafe {
            for (_, f) in self.fonts.borrow_mut().drain() {
                let _ = DeleteObject(f.into());
            }
            let _ = DeleteDC(self.dc);
            for a in self.added {
                let _ = RemoveFontMemResourceEx(a);
            }
        }
    }
}
