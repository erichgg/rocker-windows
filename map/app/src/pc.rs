//! What Windows says about this program: its place in line, its memory, and its age.

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::*;

/// The thread that draws goes ahead of ordinary work, and the ones that prepare letters and pictures stay behind it.
pub fn rank(first: bool) {
    // SAFETY: it only changes this thread's own place in line.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), if first { THREAD_PRIORITY_HIGHEST } else { THREAD_PRIORITY_BELOW_NORMAL }) };
}

/// Memory in use now, and memory of its own, in MB.
pub fn memory() -> (f64, f64) {
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: a plain struct with its size set, for this process.
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut _, c.cb) };
    (c.WorkingSetSize as f64 / 1048576., c.PrivateUsage as f64 / 1048576.)
}

/// How long ago this program was started, in ms.
pub fn age() -> f64 {
    let [mut a, mut b, mut k, mut u] = [FILETIME::default(); 4];
    // SAFETY: four plain structs for this process.
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) };
    let started = ((a.dwHighDateTime as u64) << 32 | a.dwLowDateTime as u64) as f64 / 1e4;
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() * 1e3 + 11_644_473_600_000. - started
}

static STEPS: std::sync::Mutex<Vec<(&str, f64)>> = std::sync::Mutex::new(vec![]);
/// Where opening has got to. The log's line about it says when each step ended.
pub fn step(what: &'static str) { STEPS.lock().unwrap().push((what, age())) }
pub fn steps() -> String { STEPS.lock().unwrap().iter().map(|(n, t)| format!("{n} {t:.0}")).collect::<Vec<_>>().join(", ") }

/// Processor time used so far, in seconds.
pub fn spent() -> f64 {
    let [mut a, mut b, mut k, mut u] = [FILETIME::default(); 4];
    // SAFETY: four plain structs for this process.
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) };
    [k, u].iter().map(|t| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 1e7).sum()
}

/// Whether nobody can see the map because its window is minimized or hidden. If Windows can't say, somebody can.
pub fn away() -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible};
    static WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    let kept = HWND(WINDOW.load(std::sync::atomic::Ordering::Relaxed) as _);
    let mine = |h: HWND| { let mut pid = 0; unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) }; pid == std::process::id() };
    // SAFETY: these only ask Windows about a window, and a window that's gone just gives no.
    unsafe {
        let h = if IsWindow(Some(kept)).as_bool() && mine(kept) { kept } else {
            // The opening picture and the window it belongs to have the same name, and that one is never visible.
            let Some(h) = crate::ready::map_window() else { return false };
            WINDOW.store(h.0 as isize, std::sync::atomic::Ordering::Relaxed);
            h
        };
        IsIconic(h).as_bool() || !IsWindowVisible(h).as_bool()
    }
}

/// The opening picture's window and its owner have the map's title too, and the owner is never visible. These are on a
/// desktop of their own, so nothing of it is ever on the screen.
#[test]
fn the_opening_picture_is_not_taken_for_the_map() {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::StationsAndDesktops::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, PCWSTR, w};
    // SAFETY: passes on what it was given.
    unsafe extern "system" fn plain(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT { unsafe { DefWindowProcW(h, m, a, b) } }
    // SAFETY: windows of this thread's own, on its own desktop, gone before the test ends.
    std::thread::spawn(|| unsafe {
        let d = CreateDesktopW(w!("PcMapAway"), None, None, DESKTOP_CONTROL_FLAGS(0), 0x01ff, None).unwrap();
        SetThreadDesktop(d).unwrap();
        let title = HSTRING::from(crate::NAME);
        for class in [w!("Window Class"), w!("Map picture")] {
            assert_ne!(RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(plain), lpszClassName: class, ..Default::default() }), 0);
        }
        let new = |class: PCWSTR, how| CreateWindowExW(WINDOW_EX_STYLE(0), class, &title, how, 0, 0, 200, 200, None, None, None, None).unwrap();
        let map = new(w!("Window Class"), WS_OVERLAPPEDWINDOW | WS_VISIBLE);
        let owner = new(w!("Map picture"), WS_POPUP);
        assert!(!away(), "the map can be seen");
        // A new one, out of sight.
        DestroyWindow(map).unwrap();
        let map = new(w!("Window Class"), WS_OVERLAPPEDWINDOW);
        assert!(away(), "the map is out of sight");
        for h in [owner, map] { DestroyWindow(h).unwrap() }
    }).join().unwrap();
}
