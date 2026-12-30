//! The window's own title bar. Windows still does everything a title bar does, such
//! as dragging, snapping, its menu, and the layouts over the maximise button. Only the drawing of it is ours.

use std::cell::{Cell, RefCell};

use slint::{ComponentHandle, Weak};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, MonitorFromWindow, ScreenToClient};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_F4};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::last_word::{alt_f4, is_button, press};
use crate::{Desk, DeskWindow, Wide, single};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};

/// As in ui/window.slint.
const TALL: i32 = 31;
pub const BUTTON: i32 = 46;
/// How much of the top edge resizes the window.
const EDGE: i32 = 6;

thread_local! {
    static PENDING: Cell<bool> = const { Cell::new(false) };
    static UI: RefCell<Option<Weak<DeskWindow>>> = const { RefCell::new(None) };
    /// Which of the three buttons went down, as Windows numbers them.
    static PRESSED: Cell<(u32, i32)> = const { Cell::new((0, 0)) };
    /// The window is without its full-size button for the moment. See `without_button`.
    static NO_BUTTON: Cell<bool> = const { Cell::new(false) };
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
        animations();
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
/// Whether Windows' "Animation effects" are on. The wide layout is the only one that moves anything.
fn animations() {
    let mut on: windows_sys::core::BOOL = 0;
    // SAFETY: it only fills in a number of ours.
    let known = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) } != 0;
    with(|ui| ui.global::<Wide>().set_moves(known && on != 0));
}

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

/// The one of the three buttons that's down, or 0, and when it went down.
pub fn pressed() -> (u32, i32) {
    PRESSED.get()
}

fn hover(button: u32) {
    with(|ui| ui.global::<Desk>().set_title_hover(button as i32));
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        // Every press and release counts here, also the ones that go on to Windows, such as on the title to drag the window by.
        let (was, since) = PRESSED.get();
        let (down, clicked) = press(was, message, w);
        PRESSED.set((down, if matches!(message, WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK) { single::asked_at() } else { since }));
        if matches!(message, WM_CANCELMODE | WM_CAPTURECHANGED | WM_ENABLE) {
            single::aside(window, message, w);
        }
        if message == WM_SETTINGCHANGE {
            animations();
        }
        if matches!(message, WM_WINDOWPOSCHANGED | WM_SHOWWINDOW | WM_DISPLAYCHANGE | WM_SETTINGCHANGE) {
            look_at_bar(window);
        }
        // The last two are for a size that was asked for and turned out to be the one it had.
        if matches!(message, WM_WINDOWPOSCHANGED | WM_NCHITTEST | WM_SYSCOMMAND) {
            without_button(window, false);
        }
        match message {
            WM_NCCALCSIZE if w != 0 => {
                let area = l as *mut RECT;
                let top = (*area).top;
                let answer = DefWindowProcW(window, message, w, l);
                // A maximised window is bigger than the screen by its own edge.
                (*area).top = top + if IsZoomed(window) != 0 { edge(window) } else { 0 };
                return answer;
            }
            // On the wide touch screen a full-size window covers all of it, also where Windows has its own bar.
            WM_GETMINMAXINFO => {
                let answer = DefSubclassProc(window, message, w, l);
                if let Some((all, screen)) = whole_screen(window, MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST)) {
                    let most = &mut *(l as *mut MINMAXINFO);
                    most.ptMaxPosition = POINT { x: all.left - screen.left, y: all.top - screen.top };
                    most.ptMaxSize = POINT { x: all.right - all.left, y: all.bottom - all.top };
                    most.ptMaxTrackSize.x = most.ptMaxTrackSize.x.max(most.ptMaxSize.x);
                    most.ptMaxTrackSize.y = most.ptMaxTrackSize.y.max(most.ptMaxSize.y);
                }
                return answer;
            }
            // Whatever else gives it a size while it's full size, such as a taskbar that changed, gives it that one too.
            WM_WINDOWPOSCHANGING if IsZoomed(window) != 0 && IsIconic(window) == 0 => {
                let place = &mut *(l as *mut WINDOWPOS);
                // Only a size, and no place, is the toolkit saying the one it has again, with a title bar added that isn't there. It
                // does that after any change to the window, such as a new theme.
                let again = place.flags & (SWP_NOSIZE | SWP_NOMOVE) == SWP_NOMOVE;
                // The screen it's going to. Coming back from the taskbar, it's still where Windows keeps small windows.
                let mut to = RECT { left: place.x, top: place.y, right: place.x + place.cx, bottom: place.y + place.cy };
                if again {
                    GetWindowRect(window, &mut to);
                }
                if place.flags & SWP_NOSIZE == 0
                    && let Some((all, _)) = whole_screen(window, MonitorFromRect(&to, MONITOR_DEFAULTTONEAREST))
                    && to.left >= all.left && to.top >= all.top && to.right <= all.right && to.bottom <= all.bottom
                {
                    without_button(window, true);
                    (place.x, place.y, place.cx, place.cy) = (all.left, all.top, all.right - all.left, all.bottom - all.top);
                }
            }
            WM_NCHITTEST => {
                let hit = DefSubclassProc(window, message, w, l);
                return if hit as u32 == HTCLIENT { inside(window, l) as LRESULT } else { hit };
            }
            WM_NCMOUSEMOVE => {
                hover(if is_button(w) { w as u32 } else { 0 });
                let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: window, dwHoverTime: 0 };
                TrackMouseEvent(&mut track);
            }
            WM_NCMOUSELEAVE | WM_MOUSELEAVE => hover(0),
            WM_MOUSEMOVE => hover(0),
            // Left to itself, Windows would draw its old buttons over ours.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_button(w) => return 0,
            WM_NCLBUTTONUP if is_button(w) => {
                if let Some(button) = clicked {
                    let what = match button {
                        HTCLOSE => SC_CLOSE,
                        HTMINBUTTON => SC_MINIMIZE,
                        _ if IsZoomed(window) != 0 => SC_RESTORE,
                        _ => SC_MAXIMIZE,
                    };
                    hover(0);
                    if what == SC_CLOSE {
                        single::shut_soon(window);
                    } else {
                        PostMessageW(window, WM_SYSCOMMAND, what as WPARAM, 0);
                    }
                }
                return 0;
            }
            // Alt+F4 goes the way of the X. Left to itself, Windows would put its own message in the line, and nothing tells that
            // from one he sends from the taskbar. The key held down is still the same press.
            WM_SYSKEYDOWN if w == VK_F4 as WPARAM && l & 1 << 29 != 0 && IsWindowEnabled(window) != 0 => {
                if alt_f4(w, l) {
                    single::shut_soon(window);
                }
                return 0;
            }
            m if m == single::shut() => {
                return single::try_to_close(Some(l as i32), || DefSubclassProc(window, WM_SYSCOMMAND, SC_CLOSE as WPARAM, 0));
            }
            WM_SYSCOMMAND if w as u32 & 0xFFF0 == SC_CLOSE => return single::try_to_close(None, || DefSubclassProc(window, message, w, l)),
            WM_CLOSE => single::closes(w, l),
            WM_SIZING => crate::panel::sizing(),
            // The layout stays as it is while an edge is being dragged, and changes once at the end if it has to.
            WM_ENTERSIZEMOVE => with(|ui| ui.global::<Wide>().set_sizing(true)),
            WM_EXITSIZEMOVE => with(|ui| ui.global::<Wide>().set_sizing(false)),
            // The taskbar or the screen changed, so there may be less room.
            WM_SETTINGCHANGE if w == SPI_SETWORKAREA as usize => {
                with(crate::panel::room_changed);
                changed();
            }
            WM_DISPLAYCHANGE => with(|ui| {
                crate::panel::room_changed(ui);
                crate::screens::look(ui);
            }),
            WM_POWERBROADCAST if w as u32 == PBT_APMRESUMEAUTOMATIC => with(crate::screens::look),
            WM_ENDSESSION if w != 0 => {
                crate::panel::save();
                // Windows can end this program before its loop does, and his own setting has to be back by then.
                crate::edge_bar::leave();
                desk_control::log::flush();
            }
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
            WM_ACTIVATE | WM_WINDOWPOSCHANGED | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SHOWWINDOW => {
                if message == WM_WINDOWPOSCHANGED { with(|ui| crate::screens::moved(ui, window)); }
                changed();
            }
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
            m if m != 0 && m == new_taskbar() => crate::edge_bar::explorer_is_new(window),
            crate::pickers::CHANGED => with(|ui| match ui.global::<Desk>().get_top() {
                crate::FIND if w == crate::FIND as usize && l == 1 => ui.global::<crate::Finder>().invoke_details(),
                crate::FIND if w == 0 || w == crate::FIND as usize => ui.global::<crate::Finder>().invoke_refresh(),
                crate::HISTORY if w == 0 || w == crate::HISTORY as usize => ui.global::<crate::History>().invoke_refresh(),
                _ => {}
            }),
            m if m == single::show_tab() => {
                if let Some(page) = single::hear(window, w, l) {
                    with(|ui| ui.global::<Desk>().invoke_top_picked(page));
                }
            }
            _ => {}
        }
        DefSubclassProc(window, message, w, l)
    }
}

/// Windows' own bar goes away while the wide layout fills a second screen: edge_bar.rs. The small panel never asks.
pub fn look_at_bar(window: HWND) {
    with(|ui| {
        if !ui.global::<Desk>().get_panel_only() {
            crate::edge_bar::look(window, ui.global::<Wide>().get_on());
        }
    });
}

/// What the wide layout's menu does to the window. It goes the way of the title bar's own buttons.
pub fn window_do(window: HWND, what: &str) {
    unsafe {
        match what {
            // Without a tray to leave running, leaving is all there is.
            "close" | "quit" => single::shut_soon(window),
            "small" => { PostMessageW(window, WM_SYSCOMMAND, SC_MINIMIZE as WPARAM, 0); }
            "size" => { PostMessageW(window, WM_SYSCOMMAND, if IsZoomed(window) != 0 { SC_RESTORE } else { SC_MAXIMIZE } as WPARAM, 0); }
            _ => {}
        }
    }
}

/// Where a full-size window goes on a screen that's wide enough for the second layout, with its invisible edges past the screen's
/// own, and where that screen is. None on any other screen, where Windows leaves room for the taskbar.
fn whole_screen(window: HWND, on: HMONITOR) -> Option<(RECT, RECT)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: a record of our own, with its size in it.
    if unsafe { GetMonitorInfoW(on, &mut info) } == 0 {
        return None;
    }
    let screen = info.rcMonitor;
    let scale = unsafe { GetDpiForWindow(window) } as f32 / 96.0;
    let mut wide = false;
    with(|ui| {
        let side = |long: i32| long as f32 / scale;
        wide = !ui.global::<Desk>().get_panel_only() && ui.global::<Wide>().invoke_fits(side(screen.right - screen.left), side(screen.bottom - screen.top));
    });
    wide.then(|| (past_edges(screen, edge(window)), screen))
}

/// Windows cuts a full-size window down to the room beside its taskbar after this has given it a size, but only a window that has
/// a full-size button. So on the wide screen it has none from the moment Windows asks until the size is set.
///
/// Measured on 29 December 2026: with the button, 736 was asked for and 688 was set. Without it, 736 was set.
fn without_button(window: HWND, on: bool) {
    // The toolkit writes the whole style again now and then, button included, so "gone already" isn't taken on trust.
    if !NO_BUTTON.replace(on) && !on {
        return;
    }
    // SAFETY: our own window's style, on its own thread.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_STYLE);
        let button = WS_MAXIMIZEBOX as isize;
        SetWindowLongPtrW(window, GWL_STYLE, if on { style & !button } else { style | button });
    }
}

fn past_edges(screen: RECT, edge: i32) -> RECT {
    RECT { left: screen.left - edge, top: screen.top - edge, right: screen.right + edge, bottom: screen.bottom + edge }
}

/// What Explorer sends every window when it has made its taskbar.
fn new_taskbar() -> u32 {
    static NUMBER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *NUMBER.get_or_init(|| unsafe { RegisterWindowMessageW(windows_sys::core::w!("TaskbarCreated")) })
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
        // The wide layout has no title bar, so all of it is the page.
        let mut wide = false;
        with(|ui| wide = ui.global::<Wide>().get_on());
        if wide || at.y >= px(TALL) {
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
