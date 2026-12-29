//! The window's own title bar. Windows still does everything a title bar does, such
//! as dragging, snapping, its menu, and the layouts over the maximise button. Only the drawing of it is ours.

use std::cell::{Cell, RefCell};

use slint::{ComponentHandle, Weak};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_F4};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{Desk, DeskWindow, single};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};

/// As in ui/window.slint.
const TALL: i32 = 31;
const BUTTON: i32 = 46;
/// How much of the top edge resizes the window.
const EDGE: i32 = 6;

thread_local! {
    static PENDING: Cell<bool> = const { Cell::new(false) };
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

// Defer until the native message has finished so IsIconic and the toolkit
// agree. A burst of moves needs just one pass over the windows above us.
fn changed() {
    if !PENDING.replace(true) {
        slint::Timer::single_shot(std::time::Duration::from_millis(40), || {
            PENDING.set(false);
            with(|ui| ui.global::<Desk>().invoke_observe_window());
        });
    }
}

/// Only needed while another window might be covering us. Focus, a move
/// of our own window and restoring from the taskbar arrive directly.
#[derive(Default)]
pub struct Cover(Vec<HWINEVENTHOOK>);

impl Cover {
    pub fn listen(&mut self, behind: bool) -> bool {
        if !behind {
            self.clear();
        } else if self.0.is_empty() {
            for (first, last) in [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            ] {
                // SAFETY: callback runs on this UI thread, outside the other processes.
                let hook = unsafe { SetWinEventHook(first, last, None, Some(cover_event), 0, 0, WINEVENT_OUTOFCONTEXT) };
                if hook.0.is_null() {
                    self.clear();
                    return false;
                }
                self.0.push(hook);
            }
        }
        true
    }

    fn clear(&mut self) {
        for hook in self.0.drain(..) {
            // SAFETY: on the installing thread, once per successful registration.
            unsafe { let _ = UnhookWinEvent(hook); }
        }
    }
}

impl Drop for Cover {
    fn drop(&mut self) { self.clear(); }
}

unsafe extern "system" fn cover_event(_: HWINEVENTHOOK, _: u32, hwnd: windows::Win32::Foundation::HWND,
                                      object: i32, child: i32, _: u32, _: u32) {
    if object != 0 || child != 0 { return; }
    // SAFETY: no borrowed data, just a query about the supplied window.
    if unsafe { GetAncestor(hwnd.0, GA_ROOT) } == hwnd.0 {
        changed();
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
                    if what == SC_CLOSE && IsWindowEnabled(window) != 0 {
                        single::told_to_close();
                    }
                    PostMessageW(window, WM_SYSCOMMAND, what as WPARAM, 0);
                }
                return 0;
            }
            // Alt+F4, which Windows turns into the one below, and every other way to close it. The bit says Alt is down: without the
            // keyboard, as when it's minimised, F4 alone comes this way too and closes nothing.
            WM_SYSKEYDOWN if w == VK_F4 as WPARAM && l & 1 << 29 != 0 && IsWindowEnabled(window) != 0 => single::told_to_close(),
            // Windows ignores these while a file box over the window keeps it off, so then it isn't closing. WM_CLOSE it does obey.
            WM_SYSCOMMAND if w as u32 & 0xFFF0 == SC_CLOSE && IsWindowEnabled(window) != 0 => single::told_to_close(),
            WM_CLOSE => single::told_to_close(),
            WM_SIZE => {
                with(|ui| {
                    let desk = ui.global::<Desk>();
                    desk.set_zoomed(w as u32 == SIZE_MAXIMIZED);
                    // Resume the readers before the first restored paint, without
                    // waiting for the coalesced move notifications.
                    if w as u32 == SIZE_MINIMIZED || desk.get_asleep() {
                        desk.invoke_observe_window();
                    } else {
                        changed();
                    }
                });
            }
            WM_ACTIVATE | WM_WINDOWPOSCHANGED | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SHOWWINDOW => changed(),
            m if m != 0 && m == update_page() => {
                // Zero keeps the installer from closing a page it can't reopen.
                // A normal tab is returned one-based so tab zero is distinct.
                let mut page = 0;
                with(|ui| {
                    let d = ui.global::<Desk>();
                    let tab = match d.get_panel().as_str() {
                        "setup" if d.get_launcher() == "search" => crate::tray::SEARCH_TAB,
                        "setup" if d.get_launcher() == "list" => crate::tray::SETTINGS_TAB,
                        "" if d.get_top() == 1 && ui.global::<crate::Pc>().get_page() == "jobs" => crate::tray::JOBS_TAB,
                        "" if matches!(d.get_top(), 0..=4 | 6 | crate::FIND | crate::HISTORY) => d.get_top(),
                        _ => return,
                    };
                    page = (tab + 1) as LRESULT;
                });
                return page;
            }
            crate::pickers::CHANGED => with(|ui| match ui.global::<Desk>().get_top() {
                crate::FIND if w == crate::FIND as usize && l == 1 => ui.global::<crate::Finder>().invoke_details(),
                crate::FIND if w == 0 || w == crate::FIND as usize => ui.global::<crate::Finder>().invoke_refresh(),
                crate::HISTORY if w == 0 || w == crate::HISTORY as usize => ui.global::<crate::History>().invoke_refresh(),
                _ => {}
            }),
            m if m == single::show_tab() => {
                single::hear(window, l);
                if w as i32 != single::SAME_PAGE {
                    with(|ui| ui.global::<Desk>().invoke_top_picked(w as i32));
                }
            }
            _ => {}
        }
        DefSubclassProc(window, message, w, l)
    }
}

fn update_page() -> u32 {
    static NUMBER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *NUMBER.get_or_init(|| unsafe { RegisterWindowMessageW(single::name("update-page").as_ptr()) })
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
