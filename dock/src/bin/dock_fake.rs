//! `dock-fake`: windows that stand in for apps, for testing the dock on a hidden desktop. It opens, maximizes,
//! renames, and closes windows of its own in the order it's told, so no test ever touches a real one.
//!
//! It's only ever started by `dock-bench`, on the desktop nobody sees.
//!
//! Windows sends the shell's news (a window was made, closed, came to the front) only on the desktop he's looking
//! at. That was measured: on a hidden one the dock registered and heard nothing in nine steps. So after each step
//! this posts the dock the same message Windows would have. Everything the dock does from there on is its real code
//! reading these real windows. What that leaves untested is Windows' own delivery, and the receipt says so.

#![windows_subsystem = "windows"]

use std::collections::HashMap;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, PCWSTR, w};

const HELP: &str = "\
dock-fake: made-up app windows, for testing the dock where nobody sees them.

  dock-fake STEP [STEP]...

Each step is one argument:
  \"open ID TITLE\"          make a window. ID is any word, used by later steps
  \"open ID TITLE as APPID\"  the same, saying it belongs to the app with that ID
  \"max ID\"  \"min ID\"  \"restore ID\"  \"front ID\"  \"flash ID\"  \"close ID\"
  \"full ID\"                no frame, and exactly the size of the screen, as a game is
  \"title ID TEXT\"          rename it
  \"wait MS\"                do nothing for that long
  \"end\"                    close everything and end. Without it, the windows stay until the program is stopped

After each step it posts the dock the message Windows' shell would send, because Windows sends none on a hidden
desktop.

Exit codes: 0 fine, 2 a step wasn't understood.
";

/// The shell's message numbers: made, closed, in front, sized, changed, and the bit for "flashing" or "full screen".
const MADE: usize = 1;
const GONE: usize = 2;
const FRONT: usize = 4;
const SIZED: usize = 5;
const CHANGED: usize = 6;
const HIGH: usize = 0x8000;

/// Post the dock what Windows' shell would say about this window.
fn tell(code: usize, window: HWND) {
    // Safety: finds the dock's own hidden window by its class and title, and posts it two numbers.
    unsafe {
        let class = wide(&rocker_dock::run::class());
        if let Ok(dock) = FindWindowW(PCWSTR(class.as_ptr()), w!("Rocker dock")) {
            let _ = PostMessageW(Some(dock), RegisterWindowMessageW(w!("SHELLHOOK")), WPARAM(code), LPARAM(window.0 as isize));
        }
    }
}

const PKEY_APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Safety: every message is Windows' own to answer.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Answer Windows for this long, so the windows behave as an app's do.
fn pump(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    let mut message = MSG::default();
    loop {
        // Safety: takes this thread's own messages and hands each to its window.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        if Instant::now() >= until {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn main() -> ExitCode {
    let steps: Vec<String> = std::env::args().skip(1).collect();
    if steps.is_empty() || steps.iter().any(|s| s == "--help" || s == "-h") {
        // A program with no console prints only where its output was sent, which is how a test reads it.
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if steps.iter().any(|s| s == "--version" || s == "-V") {
        println!("dock-fake {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let class = w!("RockerFakeApp");
    let mut windows: HashMap<String, HWND> = HashMap::new();
    // Safety: one window class of our own, and windows of it on this thread. Every step acts on those alone.
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&wc);
        for step in &steps {
            let mut words = step.splitn(3, ' ');
            let (verb, id, rest) = (words.next().unwrap_or_default(), words.next().unwrap_or_default(), words.next().unwrap_or_default());
            let window = windows.get(id).copied();
            match (verb, window) {
                ("wait", _) => pump(id.parse().unwrap_or(0)),
                ("edge", _) if std::env::var_os("ROCKER_DOCK_FRAME_EVENT").is_some() => {
                    let class = wide(&rocker_dock::run::class());
                    if let Ok(edge) = FindWindowW(PCWSTR(class.as_ptr()), w!("Rocker dock: edge")) {
                        let _ = PostMessageW(Some(edge), WM_APP + 98, WPARAM(0), LPARAM(0));
                    }
                }
                ("end", _) => {
                    for w in windows.values() {
                        let _ = DestroyWindow(*w);
                    }
                    pump(100);
                    return ExitCode::SUCCESS;
                }
                ("open", None) => {
                    let (title, app) = rest.split_once(" as ").unwrap_or((rest, ""));
                    let n = windows.len() as i32;
                    let title = wide(title);
                    let Ok(made) = CreateWindowExW(WINDOW_EX_STYLE(0), class, PCWSTR(title.as_ptr()), WS_OVERLAPPEDWINDOW, 200 + 60 * n, 120 + 40 * n, 900, 600, None, None, Some(module.into()), None) else {
                        return ExitCode::from(2);
                    };
                    if !app.is_empty()
                        && let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(made)
                    {
                        let _ = store.SetValue(&PKEY_APP_ID, &PROPVARIANT::from(app));
                    }
                    let _ = ShowWindow(made, SW_SHOW);
                    windows.insert(id.to_string(), made);
                    tell(MADE, made);
                    tell(FRONT, made);
                }
                ("max", Some(w)) => {
                    let _ = ShowWindow(w, SW_MAXIMIZE);
                    tell(SIZED, w);
                }
                ("min", Some(w)) => {
                    let _ = ShowWindow(w, SW_MINIMIZE);
                    tell(SIZED, w);
                    // Windows puts the next window in front, or none.
                    tell(FRONT, GetForegroundWindow());
                }
                ("restore", Some(w)) => {
                    let _ = ShowWindow(w, SW_RESTORE);
                    tell(SIZED, w);
                    tell(FRONT, w);
                }
                ("front", Some(w)) => {
                    let _ = SetForegroundWindow(w);
                    tell(FRONT, w);
                }
                ("flash", Some(w)) => {
                    let _ = FlashWindow(w, true);
                    tell(CHANGED | HIGH, w);
                }
                ("title", Some(w)) => {
                    let title = wide(rest);
                    let _ = SetWindowTextW(w, PCWSTR(title.as_ptr()));
                    tell(CHANGED, w);
                }
                ("full", Some(w)) => {
                    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut info);
                    let r = info.rcMonitor;
                    SetWindowLongW(w, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as i32);
                    let _ = SetWindowPos(w, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
                    tell(FRONT | HIGH, w);
                }
                ("close", Some(w)) => {
                    let _ = DestroyWindow(w);
                    windows.remove(id);
                    tell(GONE, w);
                }
                _ => return ExitCode::from(2),
            }
            pump(0);
        }
    }
    // Stay until stopped, answering Windows.
    loop {
        pump(1000);
    }
}
