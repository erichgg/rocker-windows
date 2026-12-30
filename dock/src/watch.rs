//! The real desk: what Windows says about its windows, and the three ways it tells us one changed.
//!
//! 1. The shell's own messages: made, closed, in front, renamed, flashing, and minimized or maximized.
//! 2. One hook for "cloaked", which is how Windows hides a window on another virtual desktop without closing it.
//! 3. One hook for "a drag or a resize ended", which is when a window may have been snapped under the dock.
//!
//! None of them fires at rest, and none is the hook on every event that wakes a program for each caret move. Each one
//! posts a message to the dock's own window and does nothing else.
//!
//! How a window is read is PixelPerch's (`facts`, `process_of`, and `start` in `src/taskbar/winwatch.rs`, and `see` in
//! `src/taskbar/tuck.rs`, at commit 0137615, MIT, Copyright (c) 2026 Rover1218). The notice is in dock/COPIED.md.

use std::cell::Cell;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

use crate::cover::On;
use crate::model::Rect;
use crate::real::hwnd;
// How a window is read is in real.rs, which the app shares.
pub use crate::real::{Real, class_of, name_of};
#[cfg(feature = "released")]
pub(crate) use crate::real::process;

/// Posted to the dock's window by the two hooks. wParam is the window, and lParam is `CLOAK` or `MOVED`.
pub const WM_WINDOW: u32 = WM_APP + 24;
pub const CLOAK: isize = 1;
pub const MOVED: isize = 2;

/// The main screen, whole, and the part of it Windows leaves free of its own taskbar.
pub fn screens() -> (Rect, Rect) {
    let mut info = windows::Win32::Graphics::Gdi::MONITORINFO { cbSize: size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32, ..Default::default() };
    // Safety: asks about the main screen into a struct of the size it says.
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::GetMonitorInfoW(MonitorFromPoint(Default::default(), MONITOR_DEFAULTTOPRIMARY), &mut info);
    }
    let rect = |r: RECT| Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
    (rect(info.rcMonitor), rect(info.rcWork))
}

/// One window as the cover rules want it. `None` when it's minimized, gone, or on another screen.
pub fn on_main_screen(id: isize) -> Option<On> {
    let window = hwnd(id);
    let mut r = RECT::default();
    // Safety: plain questions about a window. A window that's gone fails the first.
    unsafe {
        GetWindowRect(window, &mut r).ok()?;
        if IsIconic(window).as_bool() || MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) != MonitorFromPoint(Default::default(), MONITOR_DEFAULTTOPRIMARY) {
            return None;
        }
        Some(On {
            at: Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
            maximized: IsZoomed(window).as_bool(),
            snapped: IsWindowArranged(window).as_bool(),
            framed: GetWindowLongW(window, GWL_STYLE) as u32 & (WS_THICKFRAME.0 | WS_CAPTION.0) != 0,
            class: class_of(id),
        })
    }
}

/// The desktop's own window, when it's showing across the whole screen. There are small helpers of its class too.
pub fn is_whole_desktop(id: isize, screen: Rect) -> bool {
    let mut r = RECT::default();
    // Safety: plain questions about a window.
    unsafe { IsWindowVisible(hwnd(id)).as_bool() && crate::cover::is_desktop(&class_of(id)) && GetWindowRect(hwnd(id), &mut r).is_ok() && r.right - r.left >= screen.w && r.bottom - r.top >= screen.h }
}

/// Where the dock stands: on the top of Windows' taskbar while that shows along the bottom of this screen, and on the
/// bottom of the screen once it doesn't. Asked when the screen changes, never on a timer.
pub fn floor(monitor: Rect) -> i32 {
    let mut r = RECT::default();
    // Safety: finds Windows' own taskbar by its class and asks where it is. Nothing of it is changed.
    unsafe {
        let Some((bar, _)) = crate::taskbar::explorer_tray(0) else { return monitor.bottom() };
        if !IsWindowVisible(bar).as_bool() || GetWindowRect(bar, &mut r).is_err() {
            return monitor.bottom();
        }
    }
    // A taskbar set to hide itself leaves two rows on the screen. That isn't one to stand on.
    let along_the_bottom = r.left <= monitor.x && r.right >= monitor.right() && r.bottom >= monitor.bottom() && r.top > monitor.y + monitor.h / 2;
    if along_the_bottom && monitor.bottom() - r.top >= 8 { r.top } else { monitor.bottom() }
}

/// Whether Windows' "Animation effects" setting is on.
pub fn animations_on() -> bool {
    let mut on = BOOL(1);
    // Safety: reads one setting into a number of the size it wants.
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&mut on as *mut BOOL).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

/// Where the pointer is on the screen.
pub fn pointer() -> (i32, i32) {
    let mut p = windows::Win32::Foundation::POINT::default();
    // Safety: fills one point.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// Whether the pointer is over a window whose class starts with `class`: one of the dock's own.
pub fn pointer_is_over(class: &str) -> bool {
    let (x, y) = pointer();
    // Safety: asks which window is under a point.
    let under = unsafe { WindowFromPoint(windows::Win32::Foundation::POINT { x, y }) };
    !under.is_invalid() && class_of(under.0 as isize).starts_with(class)
}

/// Windows' own word on the screen: "a Direct3D game holds it", or "busy", which Microsoft says some games give
/// instead. Asked when a window changes, never on a timer.
pub fn windows_says_full_screen() -> bool {
    // Safety: a plain question with no arguments.
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_BUSY)
}

thread_local! {
    /// The dock's window, for the hooks to post to. They're called on the thread that set them.
    static TARGET: Cell<isize> = const { Cell::new(0) };
}

unsafe extern "system" fn on_event(_hook: HWINEVENTHOOK, event: u32, window: HWND, object: i32, child: i32, _thread: u32, _time: u32) {
    // Whole windows only, never a part inside one.
    if object != OBJID_WINDOW.0 || child != 0 || window.is_invalid() {
        return;
    }
    let target = TARGET.get();
    if target != 0 {
        let what = if event == EVENT_SYSTEM_MOVESIZEEND { MOVED } else { CLOAK };
        // Safety: posts two numbers to the dock's own window.
        unsafe {
            let _ = PostMessageW(Some(hwnd(target)), WM_WINDOW, WPARAM(window.0 as usize), LPARAM(what));
        }
    }
}

/// The two hooks, and the number of the shell's message.
pub struct Watch {
    pub shell_message: u32,
    hooks: [isize; 2],
    window: isize,
    registered: bool,
}

impl Watch {
    /// Whether Windows took the shell registration, and each of the two hooks.
    pub fn hooks_set(&self) -> (bool, bool, bool) {
        (self.registered, self.hooks[0] != 0, self.hooks[1] != 0)
    }
}

/// Start hearing about windows, at `window`. Call it on the thread that owns that window.
pub fn start(window: isize) -> Watch {
    TARGET.set(window);
    // Safety: registers our own window for the shell's messages, and sets two hooks that run on this thread, outside
    // other programs, and skip our own windows. Nothing is put into any other program.
    unsafe {
        let registered = RegisterShellHookWindow(hwnd(window)).as_bool();
        let shell_message = RegisterWindowMessageW(w!("SHELLHOOK"));
        if shell_message != 0 {
            // Lets a window that runs as administrator tell us about itself.
            let _ = ChangeWindowMessageFilterEx(hwnd(window), shell_message, MSGFLT_ALLOW, None);
        }
        let hook = |from: u32, to: u32| SetWinEventHook(from, to, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS).0 as isize;
        Watch { shell_message, hooks: [hook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED), hook(EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND)], window, registered }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Safety: takes back exactly what `start` set.
        unsafe {
            let _ = DeregisterShellHookWindow(hwnd(self.window));
            for hook in self.hooks {
                if hook != 0 {
                    let _ = UnhookWinEvent(HWINEVENTHOOK(hook as *mut c_void));
                }
            }
        }
        TARGET.set(0);
    }
}
