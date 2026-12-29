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

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, PROPERTYKEY, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{IShellItem, IShellItem2, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHCreateItemFromParsingName, SHQueryUserNotificationState, SIGDN_NORMALDISPLAY};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, GUID, HSTRING, PCWSTR, PWSTR, w};

use crate::count::Facts;
use crate::cover::On;
use crate::list::{Desk, Seen};
use crate::model::Rect;

/// Posted to the dock's window by the two hooks. wParam is the window, and lParam is `CLOAK` or `MOVED`.
pub const WM_WINDOW: u32 = WM_APP + 24;
pub const CLOAK: isize = 1;
pub const MOVED: isize = 2;

const PKEY_APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };
/// What a program calls itself in its own file: "Notepad" for notepad.exe.
const PKEY_FILE_DESCRIPTION: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x0cef7d53_fa64_11d1_a203_0000f81fedee), pid: 3 };

fn hwnd(id: isize) -> HWND {
    HWND(id as *mut c_void)
}

pub fn class_of(id: isize) -> String {
    let mut buf = [0u16; 256];
    // Safety: fills a buffer of the size it's told. A window that's gone gives nothing.
    let n = unsafe { GetClassNameW(hwnd(id), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn title_of(id: isize) -> String {
    let mut buf = [0u16; 512];
    // Safety: as above. A title longer than the buffer is cut, which is all a card needs.
    let n = unsafe { GetWindowTextW(hwnd(id), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// A program's whole path in small letters, and its Store name if it has one. Both empty when it won't say, as a
/// program run as administrator won't.
pub(crate) fn process(pid: u32) -> (String, String) {
    // Safety: opens the process only to ask its name, into buffers of the sizes given, and closes it again.
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return Default::default() };
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        let found = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n).is_ok();
        let exe = if found { String::from_utf16_lossy(&path[..n as usize]).to_lowercase() } else { String::new() };
        let mut id = [0u16; 200];
        let mut n = id.len() as u32;
        let packaged = GetApplicationUserModelId(p, &mut n, Some(PWSTR(id.as_mut_ptr()))) == ERROR_SUCCESS;
        let _ = CloseHandle(p);
        (exe, if packaged { String::from_utf16_lossy(&id[..n.saturating_sub(1) as usize]) } else { String::new() })
    }
}

/// The real desk.
pub struct Real;

impl Desk for Real {
    fn all(&self) -> Vec<isize> {
        unsafe extern "system" fn each(window: HWND, to: LPARAM) -> BOOL {
            // Safety: `to` is the list handed over below, which outlives the call.
            unsafe { (*(to.0 as *mut Vec<isize>)).push(window.0 as isize) };
            true.into()
        }
        let mut all: Vec<isize> = Vec::new();
        // Safety: lists the top-level windows, front first, into a list that lives until it returns.
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
        }
        all
    }

    fn facts(&self, id: isize) -> Option<Facts> {
        let window = hwnd(id);
        // Safety: plain questions about a window. Each fails harmlessly if it has gone.
        unsafe {
            // Both callers discard invisible windows. In particular, the
            // missed-event check sees every hidden helper on the desktop.
            // Don't ask DWM or read its style, owner, property and class.
            if !IsWindow(Some(window)).as_bool() || !IsWindowVisible(window).as_bool() {
                return None;
            }
            let mut cloaked = 0u32;
            let asked = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), size_of::<u32>() as u32);
            let ex = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
            Some(Facts {
                visible: true,
                cloaked: asked.is_ok() && cloaked != 0,
                owned: GetWindow(window, GW_OWNER).is_ok_and(|o| !o.is_invalid()),
                tool: ex & WS_EX_TOOLWINDOW.0 != 0,
                app_window: ex & WS_EX_APPWINDOW.0 != 0,
                no_activate: ex & WS_EX_NOACTIVATE.0 != 0,
                deleted: !GetPropW(window, w!("ITaskList_Deleted")).is_invalid(),
                class: class_of(id),
            })
        }
    }

    fn seen(&self, id: isize) -> Option<Seen> {
        let window = hwnd(id);
        // Safety: plain questions about a window and its program, each checked.
        unsafe {
            let mut pid = 0u32;
            if GetWindowThreadProcessId(window, Some(&mut pid)) == 0 {
                return None;
            }
            let (mut exe, mut packaged) = process(pid);
            // A Store app's frame belongs to a program of Windows'. The app itself owns the window inside it.
            if exe.ends_with("\\applicationframehost.exe")
                && let Ok(inside) = FindWindowExW(Some(window), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null())
            {
                let mut app = 0u32;
                GetWindowThreadProcessId(inside, Some(&mut app));
                let (app_exe, app_id) = process(app);
                if !app_exe.is_empty() {
                    (exe, packaged) = (app_exe, app_id);
                }
            }
            // What the window names for itself comes first: a browser gives each profile its own.
            let own = SHGetPropertyStoreForWindow::<IPropertyStore>(window).ok().and_then(|s| s.GetValue(&PKEY_APP_ID).ok()).map(|v| v.to_string()).unwrap_or_default();
            Some(Seen { id, title: title_of(id), app_id: if own.is_empty() { packaged } else { own }, exe })
        }
    }
}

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

/// An app's name as Windows shows it, by its ID, or else what its program calls itself. Empty when neither says.
/// Needs COM on this thread.
pub fn name_of(app_id: &str, exe: &str) -> String {
    // Safety: asks the shell for one item by name and reads one string of it, which `take` frees.
    unsafe {
        if !app_id.is_empty()
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(format!("{}{app_id}", crate::pins::APPS)), None)
            && let Some(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|n| crate::pins::take(n))
        {
            return name;
        }
        if !exe.is_empty()
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(exe), None)
            && let Some(name) = item.GetString(&PKEY_FILE_DESCRIPTION).ok().and_then(|n| crate::pins::take(n))
        {
            return name.trim().to_string();
        }
    }
    String::new()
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
