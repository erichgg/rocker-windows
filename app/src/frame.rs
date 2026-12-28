//! The window's own title bar. Windows still does everything a title bar does, such
//! as dragging, snapping, its menu, and the layouts over the maximise button. Only the drawing of it is ours.

use std::cell::{Cell, RefCell};

use slint::{ComponentHandle, Weak};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{Desk, DeskWindow, single};

/// As in ui/window.slint.
const TALL: i32 = 31;
const BUTTON: i32 = 46;
/// How much of the top edge resizes the window.
const EDGE: i32 = 6;

thread_local! {
    static UI: RefCell<Option<Weak<DeskWindow>>> = const { RefCell::new(None) };
    /// Which of the three buttons went down, as Windows numbers them.
    static PRESSED: Cell<u32> = const { Cell::new(0) };
}

/// Take over the drawing. What's inside keeps its size, so the window loses the bar Windows drew.
pub fn attach(ui: &DeskWindow, window: HWND) {
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    unsafe {
        let mut before = RECT::default();
        GetClientRect(window, &mut before);
        if SetWindowSubclass(window, Some(on_message), 1, 0) == 0 {
            return; // Windows' own bar stays, with ours under it
        }
        ui.global::<Desk>().set_own_title(true);
        let keep = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(window, std::ptr::null_mut(), 0, 0, 0, 0, keep | SWP_NOSIZE | SWP_FRAMECHANGED);
        let (mut now, mut outer) = (RECT::default(), RECT::default());
        GetClientRect(window, &mut now);
        GetWindowRect(window, &mut outer);
        let tall = outer.bottom - outer.top - (now.bottom - before.bottom);
        SetWindowPos(window, std::ptr::null_mut(), 0, 0, outer.right - outer.left, tall, keep);
    }
}

fn with(what: impl FnOnce(&DeskWindow)) {
    let ui = UI.with(|u| u.borrow().as_ref().and_then(Weak::upgrade));
    if let Some(ui) = ui {
        what(&ui);
    }
}

fn hover(button: u32) {
    with(|ui| ui.global::<Desk>().set_title_hover(button as i32));
}

fn is_button(hit: u32) -> bool {
    matches!(hit, HTMINBUTTON | HTMAXBUTTON | HTCLOSE)
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match message {
            WM_NCCALCSIZE if w != 0 => {
                let area = l as *mut RECT;
                let top = (*area).top;
                let answer = DefWindowProcW(window, message, w, l);
                // A maximised window is bigger than the screen by its own edge.
                (*area).top = top + if IsZoomed(window) != 0 { edge(window) } else { 0 };
                return answer;
            }
            WM_NCHITTEST => {
                let hit = DefSubclassProc(window, message, w, l);
                return if hit as u32 == HTCLIENT { inside(window, l) as LRESULT } else { hit };
            }
            WM_NCMOUSEMOVE => {
                hover(if is_button(w as u32) { w as u32 } else { 0 });
                let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: window, dwHoverTime: 0 };
                TrackMouseEvent(&mut track);
            }
            WM_NCMOUSELEAVE | WM_MOUSELEAVE => hover(0),
            WM_MOUSEMOVE => hover(0),
            // Left to itself, Windows would draw its old buttons over ours.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_button(w as u32) => {
                PRESSED.set(w as u32);
                return 0;
            }
            WM_NCLBUTTONUP if is_button(w as u32) => {
                if PRESSED.replace(0) == w as u32 {
                    let what = match w as u32 {
                        HTCLOSE => SC_CLOSE,
                        HTMINBUTTON => SC_MINIMIZE,
                        _ if IsZoomed(window) != 0 => SC_RESTORE,
                        _ => SC_MAXIMIZE,
                    };
                    hover(0);
                    PostMessageW(window, WM_SYSCOMMAND, what as WPARAM, 0);
                }
                return 0;
            }
            WM_SIZE => with(|ui| ui.global::<Desk>().set_zoomed(w as u32 == SIZE_MAXIMIZED)),
            m if m == single::show_tab() => with(|ui| ui.global::<Desk>().invoke_top_picked(w as i32)),
            _ => {}
        }
        DefSubclassProc(window, message, w, l)
    }
}

fn edge(window: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(window);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// What's under this place on the screen: a button, or somewhere to drag the window by.
unsafe fn inside(window: HWND, l: LPARAM) -> u32 {
    unsafe {
        let mut at = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
        ScreenToClient(window, &mut at);
        let mut area = RECT::default();
        GetClientRect(window, &mut area);
        let scale = GetDpiForWindow(window) as f32 / 96.0;
        let px = |v: i32| (v as f32 * scale).round() as i32;
        if IsZoomed(window) == 0 && at.y < px(EDGE) {
            return match at.x {
                x if x < px(EDGE) => HTTOPLEFT,
                x if x >= area.right - px(EDGE) => HTTOPRIGHT,
                _ => HTTOP,
            };
        }
        if at.y >= px(TALL) {
            return HTCLIENT;
        }
        match (area.right - 1 - at.x) / px(BUTTON) {
            0 => HTCLOSE,
            1 => HTMAXBUTTON,
            2 => HTMINBUTTON,
            _ => HTCAPTION,
        }
    }
}
