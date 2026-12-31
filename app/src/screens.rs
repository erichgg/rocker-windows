//! Connects the brightness sliders on the pages to the monitors. brightness.rs does the talking, on threads of its own, and
//! nothing here waits for it or sets a level that he didn't.

use std::cell::{Cell, RefCell};

use slint::ComponentHandle;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};

use crate::brightness::{Brightness, Found, Waits, cable};
use crate::tools::steady;
use crate::{DeskWindow, ScreenRow, Screens, single};

thread_local! {
    // Only the thread that draws has these. Letting go of the first one ends its threads.
    static ALL: RefCell<Option<Brightness>> = const { RefCell::new(None) };
    /// Which screen the window was on when the rows were last filled in.
    static ON: Cell<isize> = const { Cell::new(0) };
}

fn with(run: impl FnOnce(&Brightness)) {
    ALL.with(|all| if let Some(all) = &*all.borrow() { run(all) });
}

pub fn connect(ui: &DeskWindow) {
    let weak = ui.as_weak();
    let tell = move || { let _ = steady::show(&weak, |ui| put(&ui)); };
    ALL.with(|all| *all.borrow_mut() = Some(Brightness::new(cable::pick(), Waits::default(), tell)));
    let screens = ui.global::<Screens>();
    screens.on_look(|| with(Brightness::look));
    let weak = ui.as_weak();
    screens.on_blank(move |target| {
        // Finish dispatching the button release before activating a native window.
        let weak = weak.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            let Some(ui) = weak.upgrade() else { return };
            let screens = ui.global::<Screens>();
            let restoring = screens.get_blanked() == target;
            if !screens.get_blanked().is_empty() {
                cover::close();
                screens.set_blanked(Default::default());
            }
            if restoring {
                if let Some(folder) = desk_control::fake::folder() {
                    desk_control::fake::note(&folder, "restore screen");
                }
            } else if blank(&ui, &target) {
                screens.set_blanked(target);
            } else {
                crate::message(&ui, "Couldn’t blank this screen. Check the display layout.", true);
            }
        });
    });
    screens.on_held(|id| with(|all| all.hold(&id)));
    let weak = ui.as_weak();
    screens.on_moved(move |_, level| {
        with(|all| all.drag(level));
        // The number he's at is already the row's own, so nothing jumps when he lets go.
        if let Some(ui) = weak.upgrade() { put(&ui); }
    });
    screens.on_let_go(|| with(Brightness::let_go));
}

/// The rows as they are now. The same rows stay where they are, because a new list would end the hold he's in.
fn put(ui: &DeskWindow) {
    let here = single::ours().and_then(place);
    let screens = ui.global::<Screens>();
    with(|all| {
        let levels = all.rows();
        let active = all.displays();
        let mut quick: Vec<_> = active.iter().enumerate().map(|(i, f)| {
            let level = levels.iter().find(|r| r.id == f.id);
            let spot = position(&active, i, here);
            let name = level.map_or(&f.name, |r| &r.name);
            ScreenRow {
                here: Some(f.at) == here,
                main: f.main,
                id: f.id.clone().into(),
                name: name.as_str().into(),
                spot: spot.into(),
                aspect: aspect(f.at),
                target: if separate(&active, f) { key(f).into() } else { Default::default() },
                adjustable: level.is_some(),
                level: level.map_or(1.0, |r| r.level),
                note: level.map_or("", |r| r.note).into(),
            }
        }).collect();
        // Lights still gets only monitors with a working brightness control.
        let rows = quick.iter().filter(|r| r.adjustable).cloned().collect();
        // The tray flyout closes its UI process on focus loss. Only the main Quick page
        // can own the cover for as long as the user wants to leave it up.
        let panel = ui.global::<crate::Desk>().get_panel_only();
        screens.set_can_blank(!panel);
        if panel {
            quick.retain(|r| r.adjustable);
            for row in &mut quick { row.spot = row.name.clone(); }
        }
        steady::fill(screens.get_rows(), rows, |rows| screens.set_rows(rows));
        steady::fill(screens.get_displays(), quick, |rows| screens.set_displays(rows));
    });
}

/// A screen came or went, or the PC woke up. Only asked again when a page has already asked.
pub fn look(ui: &DeskWindow) {
    use slint::Model;
    cover::close();
    ui.global::<Screens>().set_blanked(Default::default());
    if ui.global::<Screens>().get_displays().row_count() > 0 { with(Brightness::look); }
}

/// The window may be on another screen now.
pub fn moved(ui: &DeskWindow, window: HWND) {
    // SAFETY: it only asks which screen the window is on.
    let on = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) } as isize;
    if ON.with(|was| was.replace(on)) != on { put(ui); }
}

/// Where the window's screen is on the desktop.
fn place(window: HWND) -> Option<[i32; 4]> {
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: a record of our own, with its size in it.
    let known = unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen) } != 0;
    known.then_some([screen.rcMonitor.left, screen.rcMonitor.top, screen.rcMonitor.right, screen.rcMonitor.bottom])
}

/// Use separation, not different top edges: a tall screen beside a short one isn't above it.
fn position(active: &[Found], i: usize, here: Option<[i32; 4]>) -> String {
    let f = &active[i];
    let [l, t, r, b] = f.at;
    let mut above = false;
    let mut below = false;
    let mut left = false;
    let mut right = false;
    for other in active {
        let [x, y, end, bottom] = other.at;
        if x < r && end > l {
            above |= bottom <= t;
            below |= y >= b;
        }
        if y < b && bottom > t {
            left |= end <= l;
            right |= x >= r;
        }
    }
    let mut words = Vec::new();
    if above != below { words.push(if above { "Bottom" } else { "Top" }); }
    if left != right { words.push(if left { "Right" } else { "Left" }); }
    let mut label = words.join(" ");
    if label.is_empty() && active.len() > 1 { label = format!("Screen {}", i + 1); }
    if f.main || here == Some(f.at) {
        if !label.is_empty() { label.push_str(" · "); }
        label.push_str(if f.main { "Main" } else { "Here" });
    }
    if label.is_empty() { label.push_str("Screen"); }
    label
}

/// The button remembers both the path and rectangle it was drawn for.
fn key(f: &Found) -> String { format!("{:?}|{}", f.at, f.id) }

fn separate(active: &[Found], f: &Found) -> bool {
    let [l, t, r, b] = f.at;
    !f.id.is_empty() && r > l && b > t && r.checked_sub(l).is_some() && b.checked_sub(t).is_some()
        && active.iter().filter(|g| {
            let [x, y, end, bottom] = g.at;
            g.id == f.id || (x < r && end > l && y < b && bottom > t)
        }).count() == 1
}

fn resolve(active: &[Found], target: &str) -> Option<[i32; 4]> {
    let f = active.iter().find(|f| key(f) == target)?;
    separate(active, f).then_some(f.at)
}

fn aspect([l, t, r, b]: [i32; 4]) -> f32 {
    r.saturating_sub(l) as f32 / b.saturating_sub(t).max(1) as f32
}

fn blank(ui: &DeskWindow, target: &str) -> bool {
    let Some(at) = cable::active().and_then(|now| resolve(&now, target)) else { return false };
    if let Some(folder) = desk_control::fake::folder() {
        desk_control::fake::note(&folder, &format!("blank screen {at:?}"));
        return true;
    }
    cover::show(ui, at)
}

/// A normal top-level popup on Rocker's existing UI thread. Its only paint is the black class brush.
/// Windows destroys the popup with the thread. No power request, saved state, timer or input hook.
mod cover {
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, UpdateWindow};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use windows_sys::core::w;

    use super::{DeskWindow, Screens};
    use slint::ComponentHandle;
    use std::cell::{Cell, RefCell};

    thread_local! {
        static WINDOW: Cell<HWND> = const { Cell::new(null_mut()) };
        static UI: RefCell<Option<slint::Weak<DeskWindow>>> = const { RefCell::new(None) };
        static DOWN: Cell<Option<u32>> = const { Cell::new(None) };
    }

    pub(super) fn close() {
        let window = WINDOW.get();
        if !window.is_null() {
            // SAFETY: only the owning thread has this handle, cleared at WM_NCDESTROY.
            unsafe { DestroyWindow(window); }
        }
    }

    /// Some(false) consumes the event, Some(true) also restores. Only an entire new
    /// gesture counts. Never pass part of a touch sequence to mouse promotion.
    pub(super) fn input(down: &mut Option<u32>, message: u32, w: WPARAM) -> Option<bool> {
        let pointer = (w & 0xffff) as u32;
        match message {
            WM_POINTERDOWN => *down = Some(pointer),
            WM_POINTERENTER | WM_POINTERUPDATE | WM_POINTERLEAVE => {}
            WM_POINTERCAPTURECHANGED | WM_CANCELMODE => *down = None,
            WM_POINTERUP => return Some(*down == Some(pointer)),
            WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN => *down = Some(message + 0x10000),
            WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => return Some(*down == Some(message - 1 + 0x10000)),
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_DEVICECHANGE | WM_POWERBROADCAST | WM_CLOSE => return Some(true),
            WM_KEYDOWN if w == VK_ESCAPE as usize => return Some(true),
            _ => return None,
        }
        Some(false)
    }

    unsafe extern "system" fn event(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: only this class on the owning UI thread receives this callback.
        unsafe {
            if message == WM_SETCURSOR {
                SetCursor(null_mut());
                return 1;
            }
            if message == WM_NCDESTROY && WINDOW.get() == window {
                WINDOW.set(null_mut());
                DOWN.set(None);
                if let Some(ui) = UI.take().and_then(|weak| weak.upgrade()) {
                    ui.global::<Screens>().set_blanked(Default::default());
                }
            }
            let mut down = DOWN.get();
            if let Some(restore) = input(&mut down, message, w) {
                DOWN.set(down);
                if restore { DestroyWindow(window); }
                return 0;
            }
            DefWindowProcW(window, message, w, l)
        }
    }

    pub(super) fn show(ui: &DeskWindow, [l, t, r, b]: [i32; 4]) -> bool {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let class = w!("Rocker.Blank");
        // SAFETY: the module, class name and stock brush live for this process. Coordinates are
        // checked by resolve. The popup has no border, title, owner, taskbar button or child windows.
        unsafe {
            let module = GetModuleHandleW(null());
            if !*REGISTERED.get_or_init(|| RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(event),
                hInstance: module,
                lpszClassName: class,
                hbrBackground: GetStockObject(BLACK_BRUSH),
                ..Default::default()
            }) != 0) { return false; }
            let window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, class, null(), WS_POPUP,
                l, t, r - l, b - t, null_mut(), null_mut(), module, null());
            if window.is_null() { return false; }
            let mut actual = RECT::default();
            if GetWindowRect(window, &mut actual) == 0
                || [actual.left, actual.top, actual.right, actual.bottom] != [l, t, r, b] {
                DestroyWindow(window);
                return false;
            }
            DOWN.set(None);
            UI.set(Some(ui.as_weak()));
            WINDOW.set(window);
            ShowWindow(window, SW_SHOW);
            if WINDOW.get() != window { return false; }
            UpdateWindow(window);
            // Also hide a stationary pointer, but never one on a neighbouring screen.
            let mut pointer = POINT::default();
            if GetCursorPos(&mut pointer) != 0 && WindowFromPoint(pointer) == window {
                SetCursor(null_mut());
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

    fn display(id: &str, at: [i32; 4]) -> Found {
        Found { id: id.into(), name: "Same".into(), at, main: id == "upper" }
    }

    #[test]
    fn blank_uses_the_lower_rectangle_even_with_identical_names_and_negative_origins() {
        let bottom = display("lower", [-100, 0, 2460, 720]);
        let upper = display("upper", [0, -1440, 2560, 0]);
        let active = [bottom.clone(), upper];
        assert_eq!(position(&active, 0, Some(bottom.at)), "Bottom · Here");
        assert_eq!(position(&active, 1, Some(bottom.at)), "Top · Main");
        assert_eq!(resolve(&active, &key(&bottom)), Some(bottom.at));
        assert!(aspect(bottom.at) >= 3.0);
        assert!((1.0..3.0).contains(&aspect(active[1].at)));
        assert!(aspect([0, 0, 1080, 1920]) < 1.0);
    }

    #[test]
    fn blank_refuses_a_stale_click_mirror_or_invalid_area() {
        let one = display("one", [0, 0, 100, 100]);
        let other = display("other", one.at);
        let target = key(&one);
        assert_eq!(resolve(&[], &target), None);
        assert_eq!(resolve(std::slice::from_ref(&other), &target), None);
        assert_eq!(resolve(&[display("one", [1, 1, 101, 101])], &target), None);
        assert_eq!(resolve(&[one, other], &target), None);
        let empty = display("empty", [0, 0, 0, 720]);
        assert_eq!(resolve(std::slice::from_ref(&empty), &key(&empty)), None);
    }

    #[test]
    fn blank_consumes_a_fresh_tap_through_release_without_promoting_it() {
        let mut down = None;
        for (event, id, restores) in [
            (WM_POINTERUP, 1, false), (WM_LBUTTONUP, 0, false), (WM_POINTERENTER, 7, false),
            (WM_POINTERDOWN, 7, false), (WM_POINTERUPDATE, 7, false),
            (WM_POINTERUP, 8, false), (WM_POINTERUP, 7, true),
        ] {
            assert_eq!(cover::input(&mut down, event, id), Some(restores));
        }
    }

    #[test]
    fn blank_mouse_cancel_escape_and_layout_changes() {
        let mut down = None;
        assert_eq!(cover::input(&mut down, WM_LBUTTONDOWN, 0), Some(false));
        assert_eq!(cover::input(&mut down, WM_CANCELMODE, 0), Some(false));
        assert_eq!(cover::input(&mut down, WM_LBUTTONUP, 0), Some(false));
        assert_eq!(cover::input(&mut down, WM_LBUTTONDOWN, 0), Some(false));
        assert_eq!(cover::input(&mut down, WM_LBUTTONUP, 0), Some(true));
        assert_eq!(cover::input(&mut down, WM_KEYDOWN, VK_ESCAPE as usize), Some(true));
        assert_eq!(cover::input(&mut down, WM_KEYDOWN, 32), None);
        for event in [WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DEVICECHANGE, WM_CLOSE] {
            assert_eq!(cover::input(&mut down, event, 0), Some(true));
        }
    }
}
