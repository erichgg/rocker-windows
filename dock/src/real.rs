//! Reading the real windows: which there are, what each one is, and whose it is. Nothing here changes one.
//!
//! The app's Quick page shares this file and doesn't copy it (`app/src/open_apps.rs`), so the two always agree. That's
//! why it names the files beside it with `super`, and why nothing in it is about the dock's own window.
//!
//! How a window is read is PixelPerch's (`facts` and `process_of` in `src/taskbar/winwatch.rs`, at commit 0137615, MIT,
//! Copyright (c) 2026 Rover1218). The notice is in dock/COPIED.md.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, PROPERTYKEY};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{IShellItem, IShellItem2, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, GUID, HSTRING, PCWSTR, PWSTR, w};

use super::count::Facts;
use super::list::{Desk, Seen};

const PKEY_APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };
/// What a program calls itself in its own file: "Notepad" for notepad.exe.
const PKEY_FILE_DESCRIPTION: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x0cef7d53_fa64_11d1_a203_0000f81fedee), pid: 3 };

pub(crate) fn hwnd(id: isize) -> HWND {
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

/// An app's name as Windows shows it, by its ID, or else what its program calls itself. Empty when neither says.
/// Needs COM on this thread.
pub fn name_of(app_id: &str, exe: &str) -> String {
    // Safety: asks the shell for one item by name and reads one string of it, which `take` frees.
    unsafe {
        if !app_id.is_empty()
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(format!("{}{app_id}", super::pins::APPS)), None)
            && let Some(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|n| super::pins::take(n))
        {
            return name;
        }
        if !exe.is_empty()
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(exe), None)
            && let Some(name) = item.GetString(&PKEY_FILE_DESCRIPTION).ok().and_then(|n| super::pins::take(n))
        {
            return name.trim().to_string();
        }
    }
    String::new()
}

/// The window a dialog, or a dialog's dialog, belongs to.
pub(crate) fn root(window: HWND) -> HWND {
    if window.is_invalid() { return window; }
    // Safety: a plain question about a window.
    let r = unsafe { GetAncestor(window, GA_ROOTOWNER) };
    if r.is_invalid() { window } else { r }
}

/// The dialog a window is waiting on, or the window itself.
pub(crate) fn dialog(window: HWND) -> HWND {
    // Safety: plain questions about a window and the last dialog it showed.
    let popup = unsafe { GetLastActivePopup(window) };
    if !popup.is_invalid() && root(popup) == root(window) && unsafe { IsWindowVisible(popup).as_bool() } {
        popup
    } else { window }
}
