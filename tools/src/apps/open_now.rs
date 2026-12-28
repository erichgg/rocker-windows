//! Which programs he has open: the ones with a window he could switch to. A program with no window doesn't count, whoever it
//! belongs to. Launchers, crash handlers, and sync helpers run all day, and so does Edge's own program, so counting those
//! gave a date of today to apps he hadn't opened (26 Dec 2026). An app that's only an icon by the clock doesn't count either.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

use crate::program;

/// In lower case, each once. Reads only.
pub fn programs() -> Vec<String> {
    let mut ids: Vec<u32> = unsafe { every(None) }.into_iter().filter(|w| unsafe { can_switch_to(*w) }).map(|w| unsafe { whose(w) }).collect();
    ids.sort();
    ids.dedup();
    let mut all: Vec<String> = ids.into_iter().filter_map(program::app_of).map(|p| p.to_lowercase()).collect();
    all.sort();
    all.dedup();
    all
}

/// A blank title, a minimized window or an incomplete walk never proves that a program is idle.
pub fn any_window(ids: &[u32]) -> bool {
    unsafe extern "system" fn check(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows invokes this synchronously while the slice reference is live.
        unsafe {
            if !IsWindowVisible(window).as_bool() {
                return true.into();
            }
            let ids = &*(data.0 as *const &[u32]);
            let owner = whose(window);
            (owner != 0 && !ids.contains(&owner)).into()
        }
    }
    // A matching or unknown owner stops enumeration. Windows also returns failure on an incomplete walk.
    ids.is_empty() || unsafe { EnumWindows(Some(check), LPARAM(&raw const ids as isize)) }.is_err()
}

/// Every window on this desktop, or every one inside another.
unsafe fn every(inside: Option<HWND>) -> Vec<HWND> {
    unsafe extern "system" fn each(w: HWND, to: LPARAM) -> BOOL {
        unsafe { &mut *(to.0 as *mut Vec<HWND>) }.push(w);
        true.into()
    }
    let mut all: Vec<HWND> = vec![];
    let to = LPARAM(&raw mut all as isize);
    unsafe {
        match inside {
            None => drop(EnumWindows(Some(each), to)),
            Some(w) => drop(EnumChildWindows(Some(w), Some(each), to)),
        }
    }
    all
}

/// The same rule the search goes by (`open_now` in ../../../search/src/apps.rs).
unsafe fn can_switch_to(w: HWND) -> bool {
    unsafe {
        let style = WINDOW_EX_STYLE(GetWindowLongW(w, GWL_EXSTYLE) as u32);
        let says_so = style.contains(WS_EX_APPWINDOW);
        let helper = style.contains(WS_EX_TOOLWINDOW) || GetWindow(w, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !IsWindowVisible(w).as_bool() || GetWindowTextLengthW(w) == 0 || helper && !says_so {
            return false;
        }
        // A Store app that Windows keeps ready has a window that's there and visible, but never drawn.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, &raw mut cloaked as *mut c_void, 4);
        cloaked == 0
    }
}

/// The program a window is for. Windows draws the frame around a Store app, and the app is inside it.
unsafe fn whose(w: HWND) -> u32 {
    let id = |w: HWND| {
        let mut id = 0;
        unsafe { GetWindowThreadProcessId(w, Some(&mut id)) };
        id
    };
    let mut class = [0u16; 32];
    let n = unsafe { GetClassNameW(w, &mut class) } as usize;
    let frame = id(w);
    if String::from_utf16_lossy(&class[..n]) != "ApplicationFrameWindow" {
        return frame;
    }
    unsafe { every(Some(w)) }.into_iter().map(id).find(|i| *i != frame).unwrap_or(frame)
}

#[cfg(test)]
mod tests {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::System::StationsAndDesktops::*;
    use windows::core::{HSTRING, w};

    use super::*;

    #[test]
    fn a_helper_running_alone_isnt_the_app_being_open() {
        // A real program, running, with no window: what Spotify's launcher and Acrobat's sync helper are.
        let folder = std::env::temp_dir().join(format!("desk-tools-helper-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let helper = folder.join("helper.exe");
        std::fs::copy("C:\\Windows\\System32\\ping.exe", &helper).unwrap();
        const NO_WINDOW: u32 = 0x0800_0000;
        let mut child = Command::new(&helper).args(["-n", "60", "127.0.0.1"]).creation_flags(NO_WINDOW).stdout(Stdio::null()).spawn().unwrap();
        let runs = program::path_of(child.id()).map(|p| p.to_lowercase());
        let open = programs();
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let runs = runs.expect("the helper was running");
        assert!(runs.ends_with("\\helper.exe"));
        assert!(!open.contains(&runs), "it has no window, so it isn't open: {open:?}");
    }

    /// What it says on a real PC: cargo test -p desk-tools --lib what_is_open -- --ignored --nocapture
    #[test]
    #[ignore]
    fn what_is_open() {
        programs().iter().for_each(|p| println!("open {p}"));
    }

    /// On a desktop of its own that's never shown.
    #[test]
    fn only_a_window_he_could_switch_to_counts() {
        std::thread::spawn(|| unsafe {
            let desk = CreateDesktopW(&HSTRING::from(format!("desk-tools-open-{}", std::process::id())), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap();
            SetThreadDesktop(desk).unwrap();
            let me = program::path_of(std::process::id()).unwrap().to_lowercase();
            assert_eq!(programs(), Vec::<String>::new());
            let shown = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            for (what, title, style, more, counts) in [
                ("an ordinary window", w!("Songs"), shown, WINDOW_EX_STYLE(0), true),
                ("one that's minimised", w!("Songs"), shown | WS_MINIMIZE, WINDOW_EX_STYLE(0), true),
                ("one that's never shown", w!("Songs"), WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0), false),
                ("one with no title", w!(""), shown, WINDOW_EX_STYLE(0), false),
                ("a tool window", w!("Songs"), shown, WS_EX_TOOLWINDOW, false),
            ] {
                let w = CreateWindowExW(more, w!("STATIC"), title, style, 0, 0, 200, 100, None, None, None, None).unwrap();
                let open = programs();
                assert_eq!(any_window(&[std::process::id()]), style.contains(WS_VISIBLE), "{what}");
                assert!(!any_window(&[u32::MAX]), "an unrelated window must not block a known process");
                DestroyWindow(w).unwrap();
                assert_eq!(open.contains(&me), counts, "{what}: {open:?}");
            }
        })
        .join()
        .unwrap();
    }
}
