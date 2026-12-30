//! A see-through window that Windows draws from a picture we hand it once (a layered window). Nothing is redrawn until
//! we hand over a new picture, moving it costs no drawing, and the picture isn't kept in this program's memory.
//!
//! None of these windows ever takes the keyboard, and none is in Alt+Tab.

use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use super::picture::Canvas;
use crate::wide;

pub type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// The one window class every dock window is made from. Safe to call again.
pub fn register(class: &str, proc: Proc) {
    let name = wide(class);
    // Safety: the name outlives the call, and registering the same class twice only fails, which is fine.
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Glass(pub isize);

impl Glass {
    /// Not shown until `present` and `show`. `through` lets every press pass to whatever is underneath, for shadows
    /// and the corner mark.
    pub fn make(class: &str, title: &str, through: bool) -> Option<Glass> {
        Self::make_with_style(class, title, through, false)
    }

    pub fn make_activatable(class: &str, title: &str, active: bool) -> Option<Glass> {
        Self::make_with_style(class, title, false, active)
    }

    fn make_with_style(class: &str, title: &str, through: bool, active: bool) -> Option<Glass> {
        let (class, title) = (wide(class), wide(title));
        let mut style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        if !active {
            style |= WS_EX_NOACTIVATE;
        }
        if through {
            style |= WS_EX_TRANSPARENT;
        }
        // Safety: both names outlive the call. The window belongs to this thread.
        let made = unsafe { CreateWindowExW(style, PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr()), WS_POPUP, 0, 0, 0, 0, None, None, None, None) };
        made.ok().map(|h| Glass(h.0 as isize))
    }

    pub fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    /// Hand Windows the picture, with its top left corner at this place on the screen.
    pub fn present(self, picture: &Canvas, x: i32, y: i32) -> bool {
        // Safety: the bitmap is made, filled from a slice of exactly its size, given to Windows, and freed, all here.
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let head = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: picture.wide, biHeight: -picture.tall, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let mut ok = false;
            if let Ok(bitmap) = CreateDIBSection(Some(screen), &head, DIB_RGB_COLORS, &mut bits, None, 0) {
                std::ptr::copy_nonoverlapping(picture.px.as_ptr(), bits as *mut u32, picture.px.len());
                let old = SelectObject(memory, bitmap.into());
                let (to, size, from) = (POINT { x, y }, SIZE { cx: picture.wide, cy: picture.tall }, POINT::default());
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
                ok = UpdateLayeredWindow(self.hwnd(), Some(screen), Some(&to), Some(&size), Some(memory), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA).is_ok();
                SelectObject(memory, old);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            ok
        }
    }

    /// Move it without drawing anything again.
    pub fn place(self, x: i32, y: i32) {
        // Safety: a window of ours, moved without activating it or changing its order.
        unsafe {
            let _ = SetWindowPos(self.hwnd(), None, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING);
        }
    }

    pub fn show(self) {
        // Safety: shown without being made the active window.
        unsafe {
            let _ = ShowWindow(self.hwnd(), SW_SHOWNOACTIVATE);
        }
    }

    pub fn destroy(self) {
        // Safety: a window of ours, on its own thread.
        unsafe {
            let _ = DestroyWindow(self.hwnd());
        }
    }
}
