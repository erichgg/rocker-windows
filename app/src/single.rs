//! One window only. A second start brings up the one that's already open, then ends.

use std::cell::{Cell, RefCell};
use std::ptr::null;
use std::thread::sleep;
use std::time::Duration;

pub use desk_control::takeover::{name, open_window as marked, show_tab, NO_LONGER};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, GetCurrentThreadId, OpenEventW, SetEvent, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

/// Held for as long as this program runs. Windows lets go of it when the program ends.
pub struct Only(#[allow(dead_code)] HANDLE);

/// How long the open window has to say it heard. A busy one can take seconds, and it may have been told to close before it got
/// busy. Waiting costs nothing he can see: a second start has no window, and the tray only looks now and then.
const ANSWERS: Duration = Duration::from_secs(10);
/// In place of a page: only say that this was heard.
pub const SAME_PAGE: i32 = -2;

/// Some when this is the only one of its kind, "window" or "panel". None when there's another, and if that's
/// the window, it has been brought up, on the page `tab` when there is one.
///
/// Decision (29 December 2026): the window that's up has to say it heard before this gives up its own. One that had just been
/// told to close can still be seen, so this ended, the other one ended too, and he had to open Rocker twice.
pub fn claim(what: &str, tab: Option<i32>) -> Option<Only> {
    let lock = unsafe { CreateMutexW(null(), 0, name(&format!("{what}-lock")).as_ptr()) };
    if lock.is_null() {
        return Some(Only(lock)); // two windows are better than none
    }
    // The other one may still be opening, or closing. A closing one is waited for, because it writes down its last changes
    // first, and that has taken almost 3 seconds on a busy PC. One panel is enough, so a second one gives up: at once when the
    // first comes up while this waits, and soon when it was up already, because it may be about to close.
    let began = std::time::Instant::now();
    // Turned off after this was asked for, so the window isn't wanted any more. Turned off before it, it is.
    let off = quitting();
    let turned_off = || what == "window" && !off && quitting();
    let mut warned = false;
    let mut up = 0;
    for turn in 0..200 {
        if what == "window" && !warned && began.elapsed() >= Duration::from_secs(1) {
            warned = true;
            desk_control::engine::Engine::new(None).log().line("Window waited over a second for the previous window lock");
        }
        if matches!(unsafe { WaitForSingleObject(lock, 0) }, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            // He may have quit Rocker while this waited.
            if what == "panel" && turn > 0 && crate::tray::running().is_none() || turned_off() {
                return None;
            }
            return Some(Only(lock));
        }
        if what == "window" && let Some(asked) = bring_up_on(tab) {
            loop {
                match asked.heard() {
                    Some(true) => {
                        unsafe { CloseHandle(lock) };
                        return None;
                    }
                    Some(false) => break, // it was closing
                    None if turned_off() => {
                        unsafe { CloseHandle(lock) };
                        return None;
                    }
                    None => sleep(Duration::from_millis(5)),
                }
            }
            continue;
        }
        if what == "panel" && crate::tray::panel_shows() {
            up += 1;
            if up == 20 || up == 1 && turn > 0 {
                break;
            }
        }
        sleep(Duration::from_millis(50));
    }
    // SAFETY: the unclaimed handle is owned only by this call.
    unsafe { CloseHandle(lock) };
    if what == "window" {
        desk_control::engine::Engine::new(None).log().line(&format!("FAILED window lock after {} ms", began.elapsed().as_millis()));
    }
    None
}

/// The window that was open when he asked for it, until it says it heard. One that was told to close before he asked never
/// says so, and one he closes afterwards does (`hear`, `unmark`). The answer is kept here and not
/// on the window, so it's still there when the window has gone.
pub struct Asked {
    window: HWND,
    answer: HANDLE,
    at: std::time::Instant,
}

impl Asked {
    /// Whether it heard. None while it can't be told yet, and false when it closed without hearing.
    pub fn heard(&self) -> Option<bool> {
        let gone = marked() != Some(self.window); // looked at first, because it can answer and close in between
        // SAFETY: the handle is this one's own until it's dropped.
        if self.answer.is_null() || unsafe { WaitForSingleObject(self.answer, 0) } == WAIT_OBJECT_0 {
            return Some(true);
        }
        if gone {
            return Some(false);
        }
        (self.at.elapsed() > ANSWERS).then_some(true)
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        // SAFETY: nothing else has this handle, and Windows only refuses an empty one.
        unsafe { CloseHandle(self.answer) };
    }
}

/// What a request's answer is called. No two requests share one, also not from two programs at once.
fn answer(number: isize) -> Vec<u16> {
    name(&format!("heard-{number}"))
}

/// Bring up the window that's open, on this page when there is one. None when no window is open.
pub fn bring_up_on(tab: Option<i32>) -> Option<Asked> {
    static NUMBER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let window = marked()?;
    let number = (std::process::id() as isize) << 24 | (NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xFF_FFFF) as isize;
    // SAFETY: the name ends in zero. The event stays set once it's been set.
    let answer = unsafe { CreateEventW(null(), 1, 0, answer(number).as_ptr()) };
    let asked = Asked { window, answer, at: std::time::Instant::now() };
    // Bringing a busy window to the front can wait long enough for him to close it. Queue the request first so
    // unmark sees the time he asked, before that close.
    // SAFETY: only numbers are sent, and a window that has gone only makes the message fail.
    unsafe { PostMessageW(window, show_tab(), tab.unwrap_or(SAME_PAGE) as usize, number) };
    bring_up();
    Some(asked)
}

thread_local! {
    /// What the window has been asked and hasn't answered yet, and when each was sent, in Windows' own milliseconds.
    static UNANSWERED: RefCell<Vec<(isize, i32)>> = const { RefCell::new(Vec::new()) };
    /// When he told the window to close, while it still has to get to it.
    static CLOSE_SENT: Cell<Option<i32>> = const { Cell::new(None) };
}

/// The window has come to a request in its messages. Only from the window's own thread, for the message it's on now.
///
/// Decision (29 December 2026): it answers once nothing else is waiting. Alt+F4 and the X first put a second message in the
/// line, so on a busy window a request between the two was answered by a window that was about to close, and he got nothing.
pub fn hear(window: HWND, number: isize) {
    // SAFETY: the name ends in zero, and the timer is the window's own.
    unsafe {
        if number == 0 || GetPropW(window, name("window").as_ptr()).is_null() {
            return;
        }
        UNANSWERED.with_borrow_mut(|all| all.push((number, GetMessageTime())));
        // Windows only hands out a timer when there's nothing else for the window, not even a key or a click.
        SetTimer(window, ANSWER, 0, Some(answer_all));
    }
}

/// A number no other timer of the window has. The toolkit's own have no window.
const ANSWER: usize = 0x4F70_656E;

/// How long a close can take to get from Windows to the toolkit. It's put aside when it comes in the middle of something else.
const CLOSING: i32 = 3000;

unsafe extern "system" fn answer_all(window: HWND, _: u32, id: usize, now: u32) {
    // He has closed it, and the toolkit hasn't got to that yet. `unmark` answers when it does.
    if CLOSE_SENT.get().is_some_and(|sent| (now as i32).wrapping_sub(sent) < CLOSING) {
        // SAFETY: the same timer, on the same window.
        unsafe { SetTimer(window, id, 100, Some(answer_all)) };
        return;
    }
    // SAFETY: it's the window's own timer.
    unsafe { KillTimer(window, id) };
    CLOSE_SENT.set(None);
    UNANSWERED.take().into_iter().for_each(|(number, _)| say_heard(number));
}

fn say_heard(number: isize) {
    // SAFETY: the name ends in zero, and the handle is closed here, where it was opened.
    unsafe {
        let answer = OpenEventW(EVENT_MODIFY_STATE, 0, answer(number).as_ptr());
        if !answer.is_null() {
            SetEvent(answer);
            CloseHandle(answer);
        }
    }
}

/// When the message this thread is on now was sent, in Windows' own milliseconds. Windows only keeps that for one that waited
/// in the line. One that another program sends straight in, as Explorer can with a click on the icon, is from this moment.
pub fn asked_at() -> i32 {
    // SAFETY: they only read.
    unsafe { if InSendMessage() != 0 { GetTickCount() as i32 } else { GetMessageTime() } }
}

/// The message the window is on now is him closing it. The first one counts, because it can lead to more of them.
pub fn told_to_close() {
    CLOSE_SENT.set(CLOSE_SENT.get().or_else(|| Some(asked_at())));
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

/// Whether nothing of our window can be seen, because others are in front of all of it or it's on another desktop. When it
/// can't tell, it says no. Only from the window's own thread.
///
/// Decision (28 December 2026): Running now read everything once a second for as long as its window wasn't minimised, also when
/// it was behind a full-screen browser. Skip that work while the window is covered.
pub fn covered() -> bool {
    let Some(ours) = ours().filter(|w| *w != unsafe { GetForegroundWindow() }) else { return false };
    if cloaked(ours) {
        return true;
    }
    let Some(whole) = shape(ours) else { return false };
    let mut above = Above { ours, seen: false, rects: Vec::new() };
    // SAFETY: Windows calls `add` before this returns, front to back, and only with this `above`.
    unsafe { EnumWindows(Some(add), &mut above as *mut Above as LPARAM) };
    above.seen && hidden(whole, &above.rects)
}

struct Above {
    ours: HWND,
    seen: bool,
    rects: Vec<RECT>,
}

unsafe extern "system" fn add(window: HWND, above: LPARAM) -> BOOL {
    // SAFETY: `covered` passes its own.
    let above = unsafe { &mut *(above as *mut Above) };
    if window == above.ours {
        above.seen = true;
        return 0;
    }
    // One that can be seen through hides nothing. Discord is a layered window with nothing see-through about it.
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    let solid = || {
        let (mut alpha, mut how) = (0u8, 0u32);
        (unsafe { GetLayeredWindowAttributes(window, std::ptr::null_mut(), &mut alpha, &mut how) }) != 0
            && how & LWA_COLORKEY == 0 && (how & LWA_ALPHA == 0 || alpha == 255)
    };
    let through = style & WS_EX_TRANSPARENT != 0 || style & WS_EX_LAYERED != 0 && !solid();
    if !through && unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 } && !cloaked(window)
        && let Some(r) = shape(window) {
        above.rects.push(r);
    }
    1
}

fn cloaked(window: HWND) -> bool {
    let mut is = 0u32;
    unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, &mut is as *mut u32 as *mut _, 4) == 0 && is != 0 }
}

/// Where the window is, without the invisible edge Windows keeps around it for resizing.
fn shape(window: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    let ok = unsafe { DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut RECT as *mut _, size_of::<RECT>() as u32) } == 0;
    (ok && r.right > r.left && r.bottom > r.top).then_some(r)
}

/// Whether the ones above hide all of it: each takes its part away, and nothing may be left.
fn hidden(whole: RECT, above: &[RECT]) -> bool {
    let mut left = vec![whole];
    for a in above {
        left = left.into_iter().flat_map(|r| {
            let (l, t, e, b) = (a.left.clamp(r.left, r.right), a.top.clamp(r.top, r.bottom), a.right.clamp(r.left, r.right), a.bottom.clamp(r.top, r.bottom));
            if l == e || t == b {
                return vec![r];
            }
            let part = |left, top, right, bottom| RECT { left, top, right, bottom };
            [part(r.left, r.top, r.right, t), part(r.left, b, r.right, r.bottom), part(r.left, t, l, b), part(e, t, r.right, b)]
                .into_iter().filter(|p| p.left < p.right && p.top < p.bottom).collect()
        }).collect();
    }
    left.is_empty()
}

#[cfg(test)]
#[test]
fn a_window_is_covered_only_when_nothing_of_it_is_left() {
    let r = |left, top, right, bottom| RECT { left, top, right, bottom };
    let ours = r(100, 100, 500, 400);
    assert!(!hidden(ours, &[]));
    assert!(hidden(ours, &[r(0, 0, 2560, 1392)]), "a full screen");
    assert!(hidden(ours, &[ours]));
    assert!(hidden(ours, &[r(0, 0, 300, 900), r(300, 0, 900, 900)]), "two side by side");
    assert!(!hidden(ours, &[r(0, 0, 299, 900), r(300, 0, 900, 900)]), "one column of it still shows");
    assert!(!hidden(ours, &[r(0, 0, 499, 900)]));
    assert!(!hidden(ours, &[r(150, 150, 450, 350)]), "one in the middle");
    assert!(hidden(ours, &[r(150, 150, 450, 350), r(0, 0, 900, 150), r(0, 350, 900, 900), r(0, 0, 150, 900), r(450, 0, 900, 900)]));
    assert!(!hidden(ours, &[r(500, 100, 900, 400), r(0, 0, 100, 900)]), "ones that only touch it");
}

/// Whether our window has come up. Only from the window's own thread.
pub fn on_screen() -> bool {
    ours().is_some_and(|w| unsafe { IsWindowVisible(w) } != 0)
}

/// Rocker has been turned off. It says so for as long as the tray's program runs, which is until the window has gone too.
pub fn say_quitting() {
    // SAFETY: the name ends in zero. Windows closes the handle when this program ends.
    unsafe { CreateEventW(null(), 1, 1, name("quitting").as_ptr()) };
}

fn quitting() -> bool {
    // SAFETY: the name ends in zero, and the handle is closed where it was opened.
    unsafe {
        let said = OpenEventW(EVENT_MODIFY_STATE, 0, name("quitting").as_ptr());
        !said.is_null() && CloseHandle(said) != 0
    }
}

/// It's closing, so it's not one to bring up any more. Only from the window's own thread. If he asked for it and then closed
/// it, he's done with it, and that's answered. If he closed it first, it isn't, and it opens again.
pub fn unmark() {
    let closed = CLOSE_SENT.take().unwrap_or_else(asked_at);
    crate::tray::window_closing(closed);
    for (number, asked) in UNANSWERED.take() {
        if asked.wrapping_sub(closed) < 0 {
            say_heard(number);
        }
    }
    if let Some(w) = ours() {
        // SAFETY: it's this thread's own window, and the name ends in zero.
        unsafe { RemovePropW(w, name("window").as_ptr()) };
    }
}

/// Call from the window's own thread until it returns true, which is once there's a window.
pub fn mark() -> bool {
    ours().is_some_and(|w| unsafe { SetPropW(w, name("window").as_ptr(), 1 as HANDLE) } != 0)
}
