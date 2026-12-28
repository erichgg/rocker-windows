//! One window only. A second start brings up the one that's already open, then ends.

use std::ptr::null;
use std::thread::sleep;
use std::time::Duration;

pub use desk_control::takeover::{name, open_window as marked, show_tab, NO_LONGER};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

/// Held for as long as this program runs. Windows lets go of it when the program ends.
pub struct Only(#[allow(dead_code)] HANDLE);

/// Some when this is the only one of its kind, "window" or "panel". None when there's another, and if that's
/// the window, it has been brought up.
pub fn claim(what: &str) -> Option<Only> {
    let lock = unsafe { CreateMutexW(null(), 0, name(&format!("{what}-lock")).as_ptr()) };
    if lock.is_null() {
        return Some(Only(lock)); // two windows are better than none
    }
    // The other one may still be opening, or closing. A closing one is waited for, because it writes down its last changes
    // first, and that has taken almost 3 seconds on a busy PC. One panel is enough, so a second one gives up: at once when the
    // first comes up while this waits, and soon when it was up already, because it may be about to close.
    let mut up = 0;
    for turn in 0..200 {
        if matches!(unsafe { WaitForSingleObject(lock, 0) }, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            // He may have quit Rocker while this waited.
            if what == "panel" && turn > 0 && crate::tray::running().is_none() {
                return None;
            }
            return Some(Only(lock));
        }
        if what == "window" && bring_up() {
            unsafe { CloseHandle(lock) };
            return None;
        }
        if what == "panel" && crate::tray::panel_shows() {
            up += 1;
            if up == 20 || up == 1 && turn > 0 {
                break;
            }
        }
        sleep(Duration::from_millis(50));
    }
    None
}

/// Have the open window show this tab. Nothing happens when there isn't one.
pub fn ask_for_tab(tab: i32) {
    if let Some(w) = marked() {
        unsafe { PostMessageW(w, show_tab(), tab as usize, 0) };
    }
}

pub fn window_open() -> bool {
    marked().is_some()
}

/// Bring the open window to the front. False when there isn't one.
pub fn bring_up() -> bool {
    let Some(w) = marked() else { return false };
    unsafe {
        if IsIconic(w) != 0 {
            ShowWindow(w, SW_RESTORE);
        }
        SetForegroundWindow(w);
    }
    true
}

/// Ask the open window to close, the way its own X does.
pub fn ask_to_close() {
    if let Some(w) = marked() {
        unsafe { PostMessageW(w, WM_CLOSE, 0, 0) };
    }
}

unsafe extern "system" fn find_ours(window: HWND, found: LPARAM) -> BOOL {
    let mut title = [0u16; 32];
    let n = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    if !String::from_utf16_lossy(&title[..n as usize]).starts_with("Rocker") {
        return 1; // the toolkit has a hidden helper window too
    }
    unsafe { *(found as *mut HWND) = window };
    0
}

/// Our window, once there is one. Only from the window's own thread.
pub fn ours() -> Option<HWND> {
    let mut found: HWND = std::ptr::null_mut();
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(find_ours), &mut found as *mut HWND as LPARAM) };
    (!found.is_null()).then_some(found)
}

/// Whether our window is the one he's using. Only from the window's own thread.
pub fn in_front() -> bool {
    ours().is_some_and(|w| w == unsafe { GetForegroundWindow() })
}

/// Call from the window's own thread until it returns true, which is once the window is on screen.
pub fn mark() -> bool {
    ours().is_some_and(|w| unsafe { SetPropW(w, name("window").as_ptr(), 1 as HANDLE) } != 0)
}
