//! The second press of a double-click never lands on a page the first one brought.
//!
//! Windows calls two presses a double-click when they're close in time and place, by its own settings. When the first of
//! them changed what's showing, the second was meant for what was there before, so it's dropped before any page sees it.
//! That covers everything a click can change: shelves, lists, finds, links, the tabs, Back, and the way to the map.
//! A press somewhere else, or a later one, is a new click and works at once.
//!
//! The lines at the side can move when one is clicked. Two quick clicks on two lines go to the second one he saw, not to
//! what has since moved there. So the lines are remembered as they were, each by what it is.
use super::{Here, READ, library, with};
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::*;

/// What's showing. Which row is picked in a list isn't part of it, because the second click on a row is what opens it.
#[derive(Clone, PartialEq, Default)]
pub struct Showing { library: bool, here: Here, desk: usize }

struct Press { window: isize, time: u32, at: (i32, i32), showing: Showing }

thread_local! {
    static LAST: RefCell<Option<Press>> = const { RefCell::new(None) };
    /// The side as it was when the last click landed on one of its lines.
    static SIDE: RefCell<Vec<Line>> = const { RefCell::new(vec![]) };
    /// The press was dropped, so the button coming up again is too.
    static DROPPED: Cell<bool> = const { Cell::new(false) };
}

/// One line at the side, in the window's own pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Line { pub top: f32, pub foot: f32, pub right: f32, pub what: i32, pub id: i32 }

/// Remembers the side before a click on `this` line changes it. `y` is how far down that line is, and `seen` is the part of the
/// side that isn't scrolled away.
pub fn beside(all: impl Iterator<Item = (i32, i32)>, this: (i32, i32), y: f32, seen: (f32, f32), row: f32, right: f32, scale: f32) {
    let mut down = 0.;
    let all: Vec<_> = all.map(|p| { let top = down; down += if p.0 == 0 || p.0 == super::FOLD { 33. } else { row }; (p, top) }).collect();
    let Some(from) = all.iter().find(|l| l.0 == this).map(|l| y - l.1) else { return };
    let foot = |t: f32, what: i32| t + if what == 0 || what == super::FOLD { 33. } else { row };
    SIDE.set(all.into_iter().filter(|l| l.0.0 > 0).map(|((what, id), t)| Line { top: (from + t).max(seen.0) * scale, foot: foot(from + t, what).min(seen.1) * scale, right: right * scale, what, id }).filter(|l| l.foot > l.top).collect());
}
pub fn lines() -> Vec<Line> { SIDE.with_borrow(Clone::clone) }
fn line_at(all: &[Line], at: (i32, i32)) -> Option<Line> { let (x, y) = (at.0 as f32, at.1 as f32); all.iter().copied().find(|l| y >= l.top && y < l.foot && x >= 8. && x < l.right) }

pub fn showing() -> Option<Showing> {
    let l = library()?;
    let l = l.try_borrow().ok()?;
    let mut here = l.here.clone();
    if here.page != READ { here.picked = None }
    Some(Showing { library: l.ui.upgrade()?.get_library(), here, desk: std::rc::Rc::as_ptr(&l.desk) as usize })
}

/// For a button that's meant to be pressed again and again, such as Next. The press after it counts as a new one.
pub fn again() { LAST.take(); }

/// Whether two presses are one double-click: `time` apart in milliseconds, and `by` apart in pixels.
fn double(time: u32, by: (i32, i32), within: u32, room: (i32, i32)) -> bool { time <= within && by.0.abs() * 2 <= room.0 && by.1.abs() * 2 <= room.1 }

/// Whether this press is dropped. One that's kept is what the next one is held against.
fn drops(window: isize, time: u32, at: (i32, i32)) -> bool {
    let Some(showing) = showing() else { return false };
    LAST.with_borrow_mut(|last| {
        // SAFETY: both only ask Windows for his own settings.
        let (within, room) = unsafe { (GetDoubleClickTime(), (GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK))) };
        let turned = last.as_ref().filter(|l| l.window == window && l.showing != showing && time.wrapping_sub(l.time) <= within);
        if turned.is_some_and(|l| double(time.wrapping_sub(l.time), (at.0 - l.at.0, at.1 - l.at.1), within, room)) { return true }
        let meant = turned.and_then(|_| line_at(&lines(), at));
        SIDE.take();
        *last = Some(Press { window, time, at, showing });
        // The press itself is dropped, and the line he saw there is what's picked.
        if let Some(l) = meant { let _ = slint::invoke_from_event_loop(move || with(&|b| b.place(l.what, l.id))); }
        meant.is_some()
    })
}

pub fn watch() {
    thread_local!(static ON: Cell<bool> = const { Cell::new(false) });
    if !ON.get() {
        // SAFETY: only this thread's own messages, and Windows takes it away when the thread ends.
        ON.set(unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(before), None, GetCurrentThreadId()) }.is_ok());
    }
}

unsafe extern "system" fn before(code: i32, taken: WPARAM, message: LPARAM) -> LRESULT {
    // SAFETY: Windows hands over one MSG for as long as this call lasts, and lets a hook like this one change it.
    unsafe {
        if code == HC_ACTION as i32 && taken.0 as u32 == PM_REMOVE.0 {
            let m = &mut *(message.0 as *mut MSG);
            let drop = match m.message {
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => { let v = m.lParam.0; DROPPED.set(drops(m.hwnd.0 as isize, m.time, (v as i16 as i32, (v >> 16) as i16 as i32))); DROPPED.get() }
                WM_LBUTTONUP => DROPPED.take(),
                _ => false,
            };
            if drop { m.message = WM_NULL }
        }
        CallNextHookEx(None, code, taken, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_click_on_another_line_is_on_the_one_he_saw() {
        // A heading, three lines, another heading, and a line that's scrolled out of sight below 150.
        beside([(0, 0), (1, 7), (1, 8), (1, 9), (0, 0), (2, 7)].into_iter(), (1, 8), 100., (60., 150.), 27., 264., 2.);
        let at = |x, y| line_at(&lines(), (x, y)).map(|l| (l.what, l.id));
        assert_eq!([at(50, 148), at(50, 202), at(50, 256), at(50, 298)], [Some((1, 7)), Some((1, 8)), Some((1, 9)), Some((1, 9))]);
        assert_eq!([at(50, 120), at(50, 330), at(540, 202), at(4, 202)], [None; 4], "a heading, out of sight, or beside the side");
        for (row,right) in [(30.,264.), (39.,324.)] {
            beside([(super::super::FOLD,0),(1,7),(1,8),(1,9)].into_iter(),(1,8),100.,(50.,160.),row,right,2.);
            assert_eq!(at((right*2.) as i32-1, ((100.+row)*2.) as i32), Some((1,9)));
            assert_eq!(at((right*2.) as i32,201),None);
        }
        SIDE.take();
    }

    #[test]
    fn a_double_click_is_what_windows_says_it_is() {
        let is = |time, by| double(time, by, 500, (4, 4));
        assert!(is(0, (0, 0)) && is(60, (2, -2)) && is(500, (0, 0)));
        assert!(!is(501, (0, 0)), "a later one is a new click");
        assert!(!is(60, (3, 0)) && !is(60, (0, -3)), "one somewhere else is a new click");
    }
}
