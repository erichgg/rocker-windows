//! One window only. A second start brings up the one that's already open, then ends.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ptr::null;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::thread::sleep;
use std::time::Duration;

pub use desk_control::takeover::{name, open_window as marked, show_tab, NO_LONGER};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, RECT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE};
use windows_sys::Win32::System::SystemInformation::{GetSystemTimeAdjustment, GetSystemTimePreciseAsFileTime, GetTickCount, GetTickCount64};
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, GetCurrentProcess, GetCurrentThreadId, GetProcessTimes, OpenEventW, SetEvent, WaitForSingleObject};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, VK_F4};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

use crate::last_word::{Ours, SAYS_WHEN, Waiting, When, newest_page, request, requested, settle};

/// Held until the panel has finished saving, or until the whole window's program ends.
pub struct Only(HANDLE);

impl Only {
    pub fn panel_finished(self) {
        if !self.0.is_null() {
            // SAFETY: the same thread that claimed the mutex, and this consumes its only handle.
            unsafe {
                windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }
}

/// How long an older window has to say it heard. A busy one can take seconds, and it may have been told to close before it got
/// busy. Waiting costs nothing he can see: a second start has no window, and the tray only looks now and then.
const ANSWERS: Duration = Duration::from_secs(10);
/// What the window's mark is when it always answers, or closes, once it isn't busy any more. An older one's is 1.
const ALWAYS_ANSWERS: usize = 2;
/// In place of a page: only say that this was heard.
pub const SAME_PAGE: i32 = -2;

/// Some when this is the only one of its kind, "window" or "panel". None when there's another, and if that's
/// the window, it has been brought up, on the page `tab` when there is one. `at` is when he asked for that.
///
/// Decision (29 December 2026): the window that's up has to say it heard before this gives up its own. One that had just been
/// told to close can still be seen, so this ended, the other one ended too, and he had to open Rocker twice.
///
/// Decision (29 December 2026): it waits for the window for as long as that takes, or until Rocker is turned off. It gave up after 10
/// seconds, and when a window he had closed was busy for longer than that, his request was lost and nothing came.
///
/// Decision (29 December 2026): Windows refuses the lock when a Rocker that runs as administrator has it. That one is asked and waited
/// for like any other. Once it can't be brought up, or no window has come for 3 seconds, he gets a second window rather than none.
pub fn claim(what: &str, tab: Option<i32>, at: i32) -> Option<Only> {
    // SAFETY: the name ends in zero. Windows gives back a handle or nothing.
    let open = || unsafe { CreateMutexW(null(), 0, name(&format!("{what}-lock")).as_ptr()) };
    let mut lock = open();
    let window = what == "window";
    let asked_at = since_start(at);
    let off = if window { last_off() } else { None };
    let turned_off = || off.is_some_and(|off| cancelled(off.load(Relaxed), asked_at));
    let closed = || window && saved_time("last-close").is_some_and(|(closed, _)| closed > asked_at);
    if lock.is_null() {
        desk_control::engine::Engine::new(None).log().line(&format!("FAILED to get the {what} lock"));
    }
    // The other one may still be opening, or closing. A closing one is waited for, because it writes down its last changes
    // first, and that has taken almost 3 seconds on a busy PC. One panel is enough, so a second one gives up: at once when the
    // first comes up while this waits, and soon when it was up already, because it may be about to close.
    let began = std::time::Instant::now();
    // By the clock and not by turns: on a full processor 60 short sleeps have taken more than 10 seconds.
    let mut alone = began;
    let mut warned = false;
    let mut up = 0;
    for turn in 0.. {
        if turn >= 200 && what != "window" || turned_off() {
            break;
        }
        if turn == 200 {
            desk_control::engine::Engine::new(None).log().line(&format!("FAILED to get the window lock in {} ms, and it still waits", began.elapsed().as_millis()));
        }
        if what == "window" && !warned && began.elapsed() >= Duration::from_secs(1) {
            warned = true;
            desk_control::engine::Engine::new(None).log().line("Window waited over a second for the previous window lock");
        }
        if lock.is_null() {
            // The name is free once the other program has ended, and then this one can have it.
            lock = open();
        }
        if !lock.is_null() && matches!(unsafe { WaitForSingleObject(lock, 0) }, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            // He may have quit Rocker while this waited.
            // A start can reach the lock after the whole closing window has gone.
            // Close only wins a tie if the queue itself saw our request first.
            if what == "panel" && turn > 0 && crate::tray::running().is_none() || turned_off() || closed() {
                return None;
            }
            return Some(Only(lock));
        }
        if what == "window" && let Some(asked) = bring_up_on(tab.map(|tab| (tab, at)), at) {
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
                    None if lock.is_null() && asked.out_of_reach() => return Some(Only(lock)),
                    None => sleep(Duration::from_millis(if asked.takes_long() { 100 } else { 5 })),
                }
            }
            alone = std::time::Instant::now();
            continue;
        }
        if lock.is_null() && alone.elapsed() >= Duration::from_secs(3) {
            return if turned_off() || closed() { None } else { Some(Only(lock)) };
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
    None
}

/// The window that was open when he asked for it, until it says it heard. One that was told to close before he asked never
/// says so, and one he closes afterwards does (`hear`, `unmark`). The answer is kept here and not
/// on the window, so it's still there when the window has gone.
pub struct Asked {
    window: HWND,
    answer: HANDLE,
    at: std::time::Instant,
    /// It answers however long it's busy, so there's no need to give up on it.
    always: bool,
    /// Windows wouldn't pass the request on, so it never answers. It can only go, and `last-close` says when he closed it.
    refused: bool,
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
        ((self.refused || !self.always) && self.takes_long()).then_some(true)
    }

    /// It couldn't be told, and a second later it's still minimised, so he sees nothing of it. Windows doesn't let a program put back
    /// the window of one that runs as administrator.
    fn out_of_reach(&self) -> bool {
        // SAFETY: it only reads.
        self.refused && self.at.elapsed() > Duration::from_secs(1) && unsafe { IsIconic(self.window) } != 0
    }

    /// It has been busy for so long that looking now and then is enough.
    pub fn takes_long(&self) -> bool {
        self.at.elapsed() > ANSWERS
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

fn file_time(t: FILETIME) -> u64 {
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}

fn now_100ns() -> u64 {
    let mut now = FILETIME::default();
    // SAFETY: Windows writes a single FILETIME.
    unsafe { GetSystemTimePreciseAsFileTime(&mut now) };
    file_time(now)
}

fn created_100ns() -> u64 {
    static CREATED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *CREATED.get_or_init(|| {
        let [mut born, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the current process and four distinct outputs. Failure leaves zero.
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut born, &mut end, &mut kernel, &mut user) };
        file_time(born)
    })
}

/// Process age is precise, but GetTickCount and message times are rounded down to a tick.
/// Subtracting age from an already rounded time backdated a start by up to one whole tick.
/// Subtract first, then round once, so the queue can settle ties in the same tick.
pub fn began_at() -> i32 {
    static START: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *START.get_or_init(|| {
        let (mut adjustment, mut step, mut disabled) = (0, 0, 0);
        // SAFETY: three distinct outputs. Both the increment and interrupt time count 100 ns units.
        unsafe { GetSystemTimeAdjustment(&mut adjustment, &mut step, &mut disabled) };
        if step != 0 && let Some(read) = desk_control::place::from_windows("kernelbase.dll", c"QueryInterruptTimePrecise") {
            let mut now = 0u64;
            // SAFETY: this Windows API writes one 64-bit count.
            let read: unsafe extern "system" fn(*mut u64) = unsafe { std::mem::transmute(read) };
            let created = created_100ns();
            let age = if created == 0 { 0 } else { now_100ns().saturating_sub(created) };
            // SAFETY: now is writable for the duration of the call.
            unsafe { read(&mut now) };
            let step = u64::from(step);
            let born = now.saturating_sub(age);
            return (born / step * step / 10_000) as i32;
        }
        // Older Windows without the precise clock.
        // SAFETY: it only reads.
        unsafe { GetTickCount() }.wrapping_sub(desk_control::pc::check::age_ms() as u32) as i32
    })
}

/// Bring up the window that's open, on this page when there is one. He asked at this time, and that stays the same when it's sent on
/// to the next window. None when no window is open.
pub fn bring_up_on(page: Option<(i32, i32)>, at: i32) -> Option<Asked> {
    static NUMBER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let window = marked()?;
    let number = (std::process::id() as isize) << 24 | (NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xFF_FFFF) as isize;
    // SAFETY: the name ends in zero. The event stays set once it's been set.
    let answer = unsafe { CreateEventW(null(), 1, 0, answer(number).as_ptr()) };
    // SAFETY: the name ends in zero. It only reads, and a window that has gone gives nothing.
    let always = unsafe { GetPropW(window, name("window").as_ptr()) } as usize >= ALWAYS_ANSWERS;
    let mut asked = Asked { window, answer, at: std::time::Instant::now(), always, refused: false };
    // Bringing a busy window to the front can wait long enough for him to close it. Queue the request first so
    // unmark sees the time he asked, before that close.
    let send = |page, at, number: isize| {
        // SAFETY: only numbers are sent, and a window that has gone only makes the message fail.
        let posted = unsafe { PostMessageW(window, show_tab(), request(page, at), number) } != 0;
        // The answer's name is there either way, so a test couldn't tell.
        if let Some(folder) = desk_control::fake::folder() {
            let what = if number != 0 { format!("window asked {number}") } else { "a page from before".into() };
            desk_control::fake::note(&folder, &format!("{what} target {} page {page} {}", window as isize, if posted { "posted" } else { "not posted" }));
        }
        posted
    };
    // A page from before goes by itself, with its own time and nothing to answer. With the time of this request it would win from one
    // he asked for in between, and with only its own time, a close in between would count as after this.
    let now = page.filter(|&(_, asked)| asked == at);
    if let Some((page, asked)) = page.filter(|_| now.is_none()) {
        send(page, asked, 0);
    }
    let posted = send(now.map_or(SAME_PAGE, |(page, _)| page), at, number);
    bring_up();
    if !posted && marked() == Some(window) {
        // It has been brought up, but it may be about to close.
        desk_control::engine::Engine::new(None).log().line("FAILED to post to the open window");
        asked.refused = true;
    }
    Some(asked)
}

thread_local! {
    /// What the window has been asked and hasn't answered yet, and when he asked.
    static UNANSWERED: RefCell<Vec<(isize, When)>> = const { RefCell::new(Vec::new()) };
    /// How many messages from the line it has read.
    static PLACE: Cell<u32> = const { Cell::new(0) };
    /// When he did what the window is handing to Windows now, which may refuse to close it.
    static TRYING: Cell<Option<When>> = const { Cell::new(None) };
    /// When he closed it, each time Windows has said it closes and the toolkit still has to get to that.
    static CLOSED: RefCell<Vec<When>> = const { RefCell::new(Vec::new()) };
    /// The toolkit has got to it. That's once, also when he closed it twice.
    static GONE: Cell<bool> = const { Cell::new(false) };
    /// What ended a press lately, and what turned the window off and on.
    static ASIDE: RefCell<VecDeque<Waiting>> = const { RefCell::new(VecDeque::new()) };
    /// When another program was about to turn the window off, and it was still on.
    static STILL_ON: Cell<Option<i32>> = const { Cell::new(None) };
    static LOOKING: Cell<Looking> = const { Cell::new(Looking::No) };
    /// The page this window went to last, of the ones that were asked for from outside it, and when he asked for it.
    static PAGE_AT: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

/// What [`still_waiting`] is at.
#[derive(Clone, Copy)]
enum Looking {
    No,
    /// It asks Windows for the next one. It did that before at the first moment, if it did, and the last one it got was from the second.
    Asking(Option<i32>, i32),
    /// It hands on one that was sent at this moment.
    HandingOn(i32),
}

/// Something has ended a press in the title bar, or a file box has turned the window off or on. Only from the window's own thread, for
/// the message it's on now. It isn't in the line with his clicks, so it's kept for when the window closes, with when it can have been.
///
/// Decision (29 December 2026): Windows doesn't say when another program sent something. It was after the last time this thread let
/// such things in, and before now. Without the first of the two, a cancel from while the window was busy came after all he did then.
pub fn aside(window: HWND, message: u32, w: WPARAM) {
    // SAFETY: they only read.
    let (now, sent, last, on) = unsafe { (GetTickCount() as i32, InSendMessage() != 0, GetMessageTime(), IsWindowEnabled(window) != 0) };
    let later = |a: i32, b: i32| if b.wrapping_sub(a) > 0 { b } else { a };
    let still_on = STILL_ON.take().filter(|_| message == WM_ENABLE && w == 0);
    let (from, to) = match LOOKING.get() {
        // Windows' own, in between two of his clicks.
        Looking::Asking(_, last) if !sent => (last.wrapping_add(1), now),
        Looking::Asking(Some(before), _) => (still_on.map_or(before, |on| later(before, on)), now),
        Looking::HandingOn(at) if !sent => (at, at),
        _ if sent => (still_on.map_or(last, |on| later(last, on)), now),
        // Part of what the window is doing now.
        _ => (last, last),
    };
    if sent && message == WM_CANCELMODE && on {
        STILL_ON.set(Some(now));
    }
    // An hour is far more than a window is ever busy, and a thread that has read nothing yet has no time to say.
    let long = if from == 0 { 3_600_000 } else { to.wrapping_sub(from).clamp(0, 3_600_000) };
    ASIDE.with_borrow_mut(|all| {
        if all.len() == 64 { all.pop_front(); }
        all.push_back(Waiting { message, w, l: long as isize, when: When { at: to, place: None } });
    });
}

/// This window opens on a page he asked for at this time.
pub fn opens_on_page(page: i32, at: i32) {
    PAGE_AT.set(Some((page, at)));
}

/// The next place in the line.
fn next_place() -> u32 {
    PLACE.replace(PLACE.get() + 1)
}

/// When the message this thread is on now was sent, and its place in the line when it waited there.
fn this_one() -> When {
    // SAFETY: it only reads.
    let waited = unsafe { InSendMessage() } == 0;
    When { at: asked_at(), place: waited.then(next_place) }
}

/// The window has come to a request in its messages, with its two numbers. Only from the window's own thread, for the message it's on
/// now. Gives back the page to go to, unless he has asked for another one since.
///
/// Decision (29 December 2026): it answers once nothing else is waiting. Alt+F4 and the X first put a second message in the
/// line, so on a busy window a request between the two was answered by a window that was about to close, and he got nothing.
pub fn hear(window: HWND, w: WPARAM, number: isize) -> Option<i32> {
    let (page, at) = requested(w);
    let here = this_one();
    let at = at.unwrap_or(here.at);
    // SAFETY: the name ends in zero, and the timer is the window's own.
    unsafe {
        if number != 0 && !GetPropW(window, name("window").as_ptr()).is_null() {
            UNANSWERED.with_borrow_mut(|all| all.push((number, When { at, ..here })));
            // Windows only hands out a timer when there's nothing else for the window, not even a key or a click.
            SetTimer(window, ANSWER, 0, Some(answer_all));
        }
    }
    let wins = page != SAME_PAGE && newest_page(PAGE_AT.get(), (page, at));
    if let Some(folder) = desk_control::fake::folder() {
        let last = PAGE_AT.get();
        desk_control::fake::note(&folder, &format!("page {page} from {at} reached {} as {number}, last {last:?}, {}", window as isize, if wins { "taken" } else { "left" }));
    }
    if wins {
        PAGE_AT.set(Some((page, at)));
    }
    wins.then_some(page)
}

/// A number no other timer of the window has. The toolkit's own have no window.
const ANSWER: usize = 0x4F70_656E;

unsafe extern "system" fn answer_all(window: HWND, _: u32, id: usize, _: u32) {
    // It's closing, and the toolkit puts that aside when it comes in the middle of something else. `unmark` answers.
    if CLOSED.with_borrow(|all| !all.is_empty()) {
        // SAFETY: the same timer, on the same window.
        unsafe { SetTimer(window, id, 100, Some(answer_all)) };
        return;
    }
    // SAFETY: it's the window's own timer.
    unsafe { KillTimer(window, id) };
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
/// Before the first one, it's when he started this program.
pub fn asked_at() -> i32 {
    // SAFETY: they only read.
    match unsafe { if InSendMessage() != 0 { GetTickCount() as i32 } else { GetMessageTime() } } {
        0 => began_at(),
        at => at,
    }
}

/// The X, or Alt+F4: tell the window he closed it, and when. It's put in the line, as Windows does with its own.
pub fn shut_soon(window: HWND) {
    // SAFETY: only numbers are sent, to this thread's own window.
    unsafe { PostMessageW(window, shut(), 0, asked_at() as LPARAM) };
}

/// The message for that.
pub fn shut() -> u32 {
    static NUMBER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: the name ends in zero.
    *NUMBER.get_or_init(|| unsafe { RegisterWindowMessageW(name("shut").as_ptr()) })
}

/// He closed it, at the time in `shut_soon`'s message or else that of the message the window is on now. `close` hands it to
/// Windows, which answers with WM_CLOSE before it's done, or refuses, as it does while a file box keeps the window off. Then
/// this close is forgotten, and nothing else is.
pub fn try_to_close(at: Option<i32>, close: impl FnOnce() -> LRESULT) -> LRESULT {
    let when = at.map_or_else(this_one, |at| When { at, place: None });
    let before = TRYING.replace(Some(when));
    let answer = close();
    TRYING.set(before);
    answer
}

/// WM_CLOSE, with its two numbers. It closes now.
pub fn closes(w: WPARAM, l: LPARAM) {
    let when = if w == SAYS_WHEN { When { at: l as i32, place: None } } else { TRYING.take().unwrap_or_else(this_one) };
    CLOSED.with_borrow_mut(|all| all.push(when));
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
        // He can't get hold of it. Its screen has gone, for one. It goes back on a screen each time it's restored (panel.rs).
        // Its thread may be busy. Let the tray carry on while that thread moves its own window.
        let lost = IsIconic(w) == 0 && !crate::panel::reachable(crate::panel::edges(w).0, GetDpiForWindow(w) as f32 / 96.0);
        if lost {
            ShowWindowAsync(w, SW_MINIMIZE);
        }
        if lost || IsIconic(w) != 0 {
            ShowWindowAsync(w, SW_RESTORE);
        }
        SetForegroundWindow(w);
    }
    true
}

/// Ask the open window to close, for something he did at this time, however often it's asked.
pub fn ask_to_close(at: i32) {
    if let Some(w) = marked() {
        // SAFETY: only numbers are sent.
        unsafe { PostMessageW(w, WM_CLOSE, SAYS_WHEN, at as LPARAM) };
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

/// A start can be held by Windows before it has even opened the shared map.
/// Leave the Exit time in the profile as well. Keep its boot time with it so
/// another Windows session can't inherit a shutdown from a longer uptime.
fn boot_ms() -> i64 {
    // SAFETY: only reads the current uptime.
    crate::clock_ms() as i64 - unsafe { GetTickCount64() } as i64
}

fn saved_time(what: &str) -> Option<(i64, u64)> {
    use std::io::Read;
    let mut bytes = [0; 24];
    std::fs::File::open(desk_control::settings::find_home().join(what)).ok()?.read_exact(&mut bytes).ok()?;
    let boot = i64::from_le_bytes(bytes[..8].try_into().ok()?);
    let at = i64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let recorded = u64::from_le_bytes(bytes[16..].try_into().ok()?);
    // The two clocks are sampled separately and the tick clock is coarse.
    // SAFETY: only reads uptime. Never let a future value prevent a start.
    (boot_ms().abs_diff(boot) < 1000 && at > 0 && at <= unsafe { GetTickCount64() } as i64).then_some((at, recorded))
}

/// Rocker has been turned off, at this time.
pub fn say_off(at: i32) {
    let at = since_start(at);
    if let Some(off) = last_off() {
        off.fetch_max(at, Relaxed);
    }
    save_time("last-exit", at);
}

fn save_time(what: &str, at: i64) {
    let file = desk_control::settings::find_home().join(what);
    let bytes = [boot_ms().to_le_bytes(), at.to_le_bytes(), now_100ns().to_le_bytes()].concat();
    if let Err(e) = std::fs::write(file, bytes) {
        desk_control::engine::Engine::new(None).log().line(&format!("FAILED to keep {what}: {e}"));
    }
}

/// Exit wins a tie unless Windows created this caller after the tray already
/// recorded Exit. That can happen even after the tray window has disappeared.
fn cancelled(off: i64, asked: i64) -> bool {
    if off == 0 || off != asked { return off != 0 && off > asked; }
    !saved_time("last-exit").is_some_and(|(at, recorded)| at == off && recorded != 0 && created_100ns() > recorded)
}

pub fn turned_off_since(at: i32) -> bool {
    last_off().is_some_and(|off| cancelled(off.load(Relaxed), since_start(at)))
}

/// Retain one mapping per process, including while a second start waits for settings.
fn last_off() -> Option<&'static AtomicI64> {
    static LAST: std::sync::OnceLock<Option<&'static AtomicI64>> = std::sync::OnceLock::new();
    *LAST.get_or_init(|| {
        // SAFETY: Windows gives eight aligned bytes, initially zero, shared by name.
        // The view stays mapped for the life of the process.
        let off = unsafe {
            let shared = CreateFileMappingW(INVALID_HANDLE_VALUE, null(), PAGE_READWRITE, 0, 8, name("last-off").as_ptr());
            if shared.is_null() { return None; }
            (MapViewOfFile(shared, FILE_MAP_WRITE, 0, 0, 8).Value as *const AtomicI64).as_ref()?
        };
        if off.load(Relaxed) == 0 && let Some((at, _)) = saved_time("last-exit") {
            off.fetch_max(at, Relaxed);
        }
        Some(off)
    })
}

/// One of Windows' times as milliseconds since it started. Those never start over.
fn since_start(at: i32) -> i64 {
    // SAFETY: it only reads.
    let now = unsafe { GetTickCount64() };
    now as i64 - i64::from((now as i32).wrapping_sub(at))
}

/// It's closing, so it's not one to bring up any more. Only from the window's own thread. If he asked for it and then closed
/// it, he's done with it, and that's answered. If he closed it first, it isn't, and it opens again.
///
/// Decision (29 December 2026): what still waits for the window is looked at too, because he may have closed it once more after he
/// asked. And it's done once. A second close of his got here after the first, and the time it left was when the window woke.
pub fn unmark() {
    if GONE.replace(true) {
        return;
    }
    if CLOSED.with_borrow(Vec::is_empty) {
        closes(0, 0);
    }
    let window = ours();
    // Both before the line is looked through. A click inside the window is handed on from there, and that ends a press. And a file box
    // that opens or goes meanwhile is noted by itself.
    let (button, since) = crate::frame::pressed();
    // SAFETY: it only reads.
    let on = window.is_some_and(|w| unsafe { IsWindowEnabled(w) } != 0);
    let waiting = window.map(still_waiting).unwrap_or_default();
    // Only now. Looking through the line lets in what another program sends straight to the window, and that can be a close too.
    // Nothing gets in after this until it's all said, because nothing below looks for messages.
    let (closed, asked) = (CLOSED.take(), UNANSWERED.take());
    // What was over before the button went down didn't end that press.
    let aside = ASIDE.take().into_iter().filter(|m| button == 0 || m.message == WM_ENABLE || m.when.at.wrapping_sub(since) >= 0);
    let waiting: Vec<Waiting> = aside.chain(waiting).collect();
    let (closed, done) = settle(closed, &asked, button, on, &waiting, Ours { ask: show_tab(), shut: shut() });
    crate::tray::window_closing(closed);
    done.into_iter().for_each(say_heard);
    if let Some(w) = window {
        // SAFETY: it's this thread's own window, and the name ends in zero.
        unsafe { RemovePropW(w, name("window").as_ptr()) };
    }
    // A stalled disk mustn't delay the reply or leave a closing window marked.
    // The window lock still protects this write until the process ends.
    save_time("last-close", since_start(closed));
}

/// Take what's in the line for the closing window, in the order it's in. Only what closes the window or asks for it is used up. The
/// rest goes on. Windows may run other messages in here, so nothing is borrowed.
///
/// Decision (29 December 2026): what's posted is taken all together. Taken one kind at a time, two of them with the same time lost
/// their order, and a request he had closed the window after opened it again.
fn still_waiting(window: HWND) -> Vec<Waiting> {
    let (ask, shut) = (show_tab(), shut());
    let (mut all, mut back, mut quit) = (Vec::new(), Vec::new(), None);
    let (last, mut before) = (Cell::new(asked_at()), None);
    // Letting in what another program sends straight to the window can end a look with nothing, although more waits. So it looks again
    // for as long as Windows says there's more. That can also be for another window, so not forever.
    let mut take = |first, end, which: u32| {
        for _ in 0..1000 {
            // SAFETY: Windows writes one MSG, and it's a plain one of numbers. The window is this thread's own.
            let (got, m) = unsafe {
                let now = GetTickCount() as i32;
                LOOKING.set(Looking::Asking(before, last.get()));
                let mut m: MSG = std::mem::zeroed();
                let got = PeekMessageW(&mut m, window, first, end, PM_REMOVE | which) != 0;
                LOOKING.set(Looking::No);
                before = Some(now);
                (got, m)
            };
            if got && m.message != WM_QUIT {
                last.set(m.time as i32);
                return Some(m);
            }
            if got {
                // It comes whatever is asked for, and what waits behind it still counts.
                quit = Some(m.wParam);
            // SAFETY: it only reads. What's still in the line is in the upper half.
            } else if unsafe { GetQueueStatus(which >> 16 & !QS_TIMER) } >> 16 == 0 {
                break;
            }
        }
        None
    };
    let mut each = |m: MSG, to: &mut Vec<Waiting>, place| {
        let (w, title) = (m.wParam, matches!(m.message, WM_NCLBUTTONDOWN..=WM_NCLBUTTONDBLCLK));
        // The key held down is still the same press, and Windows would make a close of its own of it.
        let closes = m.message == ask || m.message == shut || m.message == WM_CLOSE || m.message == WM_SYSCOMMAND && w as u32 & 0xFFF0 == SC_CLOSE
            || title && w == HTCLOSE as usize || m.message == WM_SYSKEYDOWN && w == VK_F4 as usize && m.lParam & 1 << 29 != 0;
        let ours = m.hwnd == window && closes;
        // Any other press in the window ends one on the X, so it counts too, and it goes on all the same.
        if ours || m.hwnd == window && (title || matches!(m.message, WM_LBUTTONDOWN..=WM_LBUTTONDBLCLK)) {
            to.push(Waiting { message: m.message, w, l: m.lParam, when: When { at: m.time as i32, place } });
        }
        if ours {
            return;
        }
        if title || matches!(m.message, WM_SYSCOMMAND | WM_SYSKEYDOWN) {
            // Windows can stay in one of these until he lets go, as when he moves the window or opens its menu. So the toolkit's own
            // loop gets it.
            back.push(m);
        } else {
            LOOKING.set(Looking::HandingOn(m.time as i32));
            // SAFETY: it's as Windows gave it.
            unsafe { DispatchMessageW(&m) };
            LOOKING.set(Looking::No);
        }
    };
    let mut whole = true;
    // The second time is for what came meanwhile.
    for again in [false, true] {
        // More than he could ever do, so a program that keeps sending can't keep it here.
        let mut left = 1000;
        while let Some(m) = take(WM_CLOSE, 0xFFFF, PM_QS_POSTMESSAGE) {
            each(m, &mut all, Some(next_place()));
            left -= 1;
            if left == 0 {
                whole = false;
                break;
            }
        }
        if again {
            break;
        }
        // His clicks and keys are in a line of their own.
        let mut his = Vec::new();
        for (first, end) in [(WM_NCLBUTTONDOWN, WM_NCLBUTTONDBLCLK), (WM_LBUTTONDOWN, WM_LBUTTONDBLCLK), (WM_SYSKEYDOWN, WM_SYSKEYDOWN)] {
            let mut left = 200;
            while let Some(m) = take(first, end, PM_QS_INPUT) {
                each(m, &mut his, None);
                left -= 1;
                if left == 0 {
                    whole = false;
                    break;
                }
            }
        }
        his.sort_by(|a, b| a.when.at.wrapping_sub(b.when.at).cmp(&0));
        all.append(&mut his);
    }
    if !whole {
        desk_control::engine::Engine::new(None).log().line("FAILED to read all of the closing window's line: there's too much in it");
        // One last look, past all the rest, for a close or a request. Each kind is by itself, so there's no order between them in one tick.
        for one in [ask, shut, WM_CLOSE, WM_SYSCOMMAND] {
            for _ in 0..200 {
                let Some(m) = take(one, one, PM_QS_POSTMESSAGE) else { break };
                each(m, &mut all, None);
            }
        }
    }
    for m in back {
        // SAFETY: it's as Windows gave it, for a window of this thread.
        unsafe { PostMessageW(m.hwnd, m.message, m.wParam, m.lParam) };
    }
    if let Some(code) = quit {
        // SAFETY: the toolkit's own loop has to have it.
        unsafe { PostQuitMessage(code as i32) };
    }
    all
}

/// Call from the window's own thread until it returns true, which is once there's a window.
pub fn mark() -> bool {
    ours().is_some_and(|w| unsafe { SetPropW(w, name("window").as_ptr(), ALWAYS_ANSWERS as HANDLE) } != 0)
}
