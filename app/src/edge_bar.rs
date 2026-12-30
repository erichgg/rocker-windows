//! While the wide layout fills a second screen, Windows' own bar slides away on every screen, and a touch at the bottom of that
//! screen reaches Rocker. The bar still comes up at the bottom of the main screen and with the Windows key. His own setting goes
//! back when the wide layout leaves that screen, when that screen is unplugged, and when Rocker closes. If Rocker was ended before
//! it could, the tray puts it back.
//!
//! Rocker's taskbar can be on the main screen at the same time. It has turned auto-hide on already, for every screen, so there's
//! nothing to do then. When it gives the bar back, this takes it again.
//!
//! Decision (29 December 2026): this uses Windows' own auto-hide, and never hides a window that isn't ours. So nothing Rocker does
//! or fails to do can leave him without a bar.

use std::cell::{Cell, RefCell};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect, IsIconic, IsWindowVisible, SM_CMONITORS, GetSystemMetrics};

use crate::tray::dock_session::{OWED, wire};

/// Auto-hide was off before Rocker turned it on. It holds Windows' setting from then, and who turned it on. It's only there while
/// something is still to be put back.
pub const MARKER: &str = "edge-bar-before.txt";

/// Windows' setting for its bar.
pub trait Bar {
    fn state(&self) -> Option<u32>;
    fn set(&self, state: u32);
}

struct Windows;

impl Windows {
    fn ask(what: u32, state: u32) -> Option<u32> {
        let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        // SAFETY: a class name that ends in zero, and a record of our own with its size in it.
        unsafe {
            let window = FindWindowW(class.as_ptr(), std::ptr::null());
            if window.is_null() { return None; }
            let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: window, lParam: state as LPARAM, ..std::mem::zeroed() };
            Some(SHAppBarMessage(what, &mut data) as u32)
        }
    }
}

impl Bar for Windows {
    fn state(&self) -> Option<u32> { Windows::ask(ABM_GETSTATE, 0) }
    fn set(&self, state: u32) { Windows::ask(ABM_SETSTATE, state); }
}

/// A made-up bar, for tests. "bar-state.txt" is its setting, and every change is noted.
struct Made(PathBuf);

impl Bar for Made {
    fn state(&self) -> Option<u32> {
        if self.0.join("bar-gone.txt").exists() { return None; }
        Some(fs::read_to_string(self.0.join("bar-state.txt")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0))
    }
    fn set(&self, state: u32) {
        desk_control::fake::note(&self.0, &format!("bar set {state}"));
        if !self.0.join("bar-stuck.txt").exists() { let _ = fs::write(self.0.join("bar-state.txt"), state.to_string()); }
    }
}

fn pick() -> Box<dyn Bar> {
    match desk_control::fake::folder() {
        Some(folder) => Box::new(Made(folder)),
        None => Box::new(Windows),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Went {
    Done,
    /// Something was in the way, such as the dock giving the bar back. Try again in a moment.
    Again,
}

/// When this program began, so another one that gets its number later isn't taken for it.
fn began(pid: u32) -> Option<u64> {
    // SAFETY: the handle is checked, only read, and closed once.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() { return None; }
        let (mut made, mut ended, mut a, mut b) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let known = GetProcessTimes(process, &mut made, &mut ended, &mut a, &mut b) != 0 && WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        CloseHandle(process);
        known.then_some((made.dwHighDateTime as u64) << 32 | made.dwLowDateTime as u64)
    }
}

struct Before {
    state: u32,
    pid: u32,
    began: u64,
}

impl Before {
    fn read(home: &Path) -> Option<Before> {
        let text = fs::read_to_string(home.join(MARKER)).ok()?;
        let mut n = text.split_whitespace();
        // The file is only made when auto-hide was off. So one that can't be read still says that much.
        Some(Before {
            state: n.next().and_then(|n| n.parse().ok()).unwrap_or(0) & !ABS_AUTOHIDE,
            pid: n.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            began: n.next().and_then(|n| n.parse().ok()).unwrap_or(0),
        })
    }

    fn write(home: &Path, state: u32) -> bool {
        let pid = std::process::id();
        let new = home.join(format!("edge-bar-{pid}.new"));
        let saved = fs::File::create(&new)
            .and_then(|mut f| f.write_all(format!("{state} {pid} {}\n", began(pid).unwrap_or(0)).as_bytes()).and_then(|_| f.sync_all()))
            .and_then(|_| fs::rename(&new, home.join(MARKER)));
        if saved.is_err() { let _ = fs::remove_file(&new); }
        saved.is_ok()
    }

    fn still_there(&self) -> bool { self.pid != 0 && began(self.pid) == Some(self.began) }
}

/// Windows takes a moment to say what it was just told.
fn becomes(bar: &dyn Bar, hidden: bool) -> bool {
    let end = Instant::now() + Duration::from_millis(1000);
    loop {
        if bar.state().is_some_and(|s| (s & ABS_AUTOHIDE != 0) == hidden) { return true; }
        if Instant::now() >= end { return false; }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Let the bar slide away. What it was is on the disk before anything changes.
fn take(bar: &dyn Bar, home: &Path) -> Went {
    // The dock is still giving the bar back, and its own setting isn't his.
    if home.join(wire::MARKER).exists() { return Went::Again; }
    let Some(now) = bar.state() else { return Went::Again };
    let hidden = now & ABS_AUTOHIDE != 0;
    let before = match Before::read(home) {
        // A Rocker that was ended left it on, so what it was is what that one wrote down.
        Some(b) => b.state,
        None if !hidden => now,
        // The dock turned it on, and hasn't seen it go back. It wrote down what it was.
        None => match fs::read_to_string(home.join(OWED)).ok().and_then(|t| t.lines().next()?.trim().parse::<u32>().ok()) {
            Some(owed) if owed & ABS_AUTOHIDE == 0 => owed,
            // It's how he has it himself.
            _ => return Went::Done,
        },
    };
    if !Before::write(home, before) { return Went::Again; }
    if !hidden { bar.set(now | ABS_AUTOHIDE); }
    if becomes(bar, true) { Went::Done } else { Went::Again }
}

/// Give him his own setting back. `any` is for when no Rocker can still be on a second screen.
fn put_back(bar: &dyn Bar, home: &Path, any: bool) -> Went {
    let Some(before) = Before::read(home) else { return Went::Done };
    if !any && before.pid != std::process::id() && before.still_there() { return Went::Done; }
    // The dock has the bar now, and puts back what it found.
    if home.join(wire::MARKER).exists() { return Went::Again; }
    let Some(now) = bar.state() else { return Went::Again };
    // When it's off already, he turned it off himself.
    if now & ABS_AUTOHIDE != 0 {
        bar.set(before.state);
        if !becomes(bar, false) { return Went::Again; }
    }
    match fs::remove_file(home.join(MARKER)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Went::Again,
        _ => Went::Done,
    }
}

/// For the tray: when it starts, when the window's program has ended, and before the dock takes the bar. True when nothing is left to
/// put back. It can wait for Windows, so never on the thread that has the tray.
pub fn rescue(home: &Path) -> bool {
    if !home.join(MARKER).exists() { return true; }
    // SAFETY: it only asks for a number.
    let one = desk_control::fake::folder().is_none() && unsafe { GetSystemMetrics(SM_CMONITORS) } == 1;
    let bar = pick();
    for _ in 0..5 {
        if put_back(&*bar, home, one) == Went::Done { return !home.join(MARKER).exists(); }
        std::thread::sleep(Duration::from_millis(400));
    }
    false
}

/// The same, on a thread of its own, and only when there is something to put back.
pub fn rescue_soon(home: &Path) {
    if !home.join(MARKER).exists() { return; }
    let home = home.to_owned();
    let _ = std::thread::Builder::new().name("put the bar back".into()).spawn(move || rescue(&home));
}

/// The dock is about to take the bar. What's still to be put back becomes the dock's to put back, so
/// there's never more than one note of how he had it.
pub fn hand_over(home: &Path) {
    let Some(before) = Before::read(home) else { return };
    let (owed, new) = (home.join(OWED), home.join("edge-bar-owed.new"));
    if !owed.exists() && (fs::write(&new, format!("{}\n", before.state)).is_err() || fs::rename(&new, &owed).is_err()) { return; }
    let _ = fs::remove_file(home.join(MARKER));
}

enum Ask {
    Want(bool),
    /// The window is closing. Answer when it's done.
    Leave(Sender<()>),
}

/// Does what was asked last, on a thread that only exists once the wide layout has filled a second screen.
fn work(bar: &dyn Bar, home: &Path, asks: &Receiver<Ask>, settle: Duration, again: Duration, tell: &dyn Fn(&str)) {
    let (mut want, mut left, mut wait) = (false, 0u32, None::<Duration>);
    // Whether the dock had the bar at the last look. Only while this wants it too, so it costs one look at a file now and then.
    let mut docked = false;
    // Its own note was there. The dock takes that note over, so without it a dock came, even one that has gone again since.
    let mut noted = false;
    loop {
        let ask = match wait {
            Some(time) => asks.recv_timeout(time),
            None => asks.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match ask {
            // A window being moved between screens, or a screen coming on, changes its mind a few times. Every change makes Windows lay
            // out each window on every screen again. So giving the bar back waits longer: on 29 December 2026 it went back and away
            // again within a second, three times in sixteen minutes.
            Ok(Ask::Want(now)) => {
                if now && !want && left == 30 && noted && home.join(MARKER).exists() {
                    // It was never given back, so there's nothing to take.
                    (want, left, wait) = (true, 0, Some(again * 3));
                    continue;
                }
                (want, left, wait) = (now, 30, Some(if now { settle } else { settle * 5 }));
            }
            Ok(Ask::Leave(done)) => {
                if put_back(bar, home, false) == Went::Again { tell("Windows’ taskbar setting isn’t back yet. The tray will try again."); }
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Disconnected) => {
                put_back(bar, home, false);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                let dock = home.join(wire::MARKER).exists();
                if want && dock {
                    if !docked { tell("ok Rocker’s taskbar has Windows’ sliding away already"); }
                    (docked, left, wait) = (true, 30, Some(again * 3));
                    continue;
                }
                // Nothing changed. Only a dock that came and went is news.
                if want && !docked && left == 0 && !(noted && !home.join(MARKER).exists()) {
                    wait = Some(again * 3);
                    continue;
                }
                docked = false;
                let went = if want { take(bar, home) } else { put_back(bar, home, false) };
                left = left.saturating_sub(1);
                wait = (went == Went::Again && left > 0).then_some(again).or_else(|| want.then_some(again * 3));
                if went == Went::Done { left = 0; }
                noted = home.join(MARKER).exists();
                match (went, want) {
                    (Went::Done, true) => tell("ok Windows’ taskbar slides away while Rocker fills the second screen"),
                    (Went::Done, false) => tell("ok Windows’ taskbar setting is back as it was"),
                    (Went::Again, _) if left == 0 => tell("FAILED to change Windows’ taskbar setting"),
                    _ => {}
                }
            }
        }
    }
}

thread_local! {
    // Only the thread that has the window asks.
    static ASKS: RefCell<Option<Sender<Ask>>> = const { RefCell::new(None) };
    static WANTED: Cell<bool> = const { Cell::new(false) };
}

/// Whether the window fills a screen that isn't the main one. The bar can still be taking its strip of that screen.
fn fills(window: [i32; 4], work: [i32; 4], main: bool) -> bool {
    !main && window[0] <= work[0] && window[1] <= work[1] && window[2] >= work[2] && window[3] >= work[3]
}

/// The layout, the window, or the screens may have changed. It costs next to nothing when nothing did.
pub fn look(window: HWND, wide: bool) {
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let mut at = RECT::default();
    // SAFETY: records of our own, and a window that may have gone, which only makes these say no.
    let want = wide && unsafe {
        IsWindowVisible(window) != 0 && IsIconic(window) == 0 && GetWindowRect(window, &mut at) != 0
            && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen) != 0
    } && fills([at.left, at.top, at.right, at.bottom], [screen.rcWork.left, screen.rcWork.top, screen.rcWork.right, screen.rcWork.bottom], screen.dwFlags & 1 != 0);
    if WANTED.with(|was| was.replace(want)) == want { return; }
    full(window, want);
    ASKS.with(|asks| {
        let mut asks = asks.borrow_mut();
        if !want && asks.is_none() { return; }
        let asks = asks.get_or_insert_with(|| {
            let (tx, rx) = channel();
            let _ = std::thread::Builder::new().name("second screen's bar".into()).spawn(move || {
                let engine = desk_control::engine::Engine::new(None);
                work(&*pick(), engine.home(), &rx, Duration::from_millis(400), Duration::from_secs(1), &|line| engine.log().line(line));
            });
            tx
        });
        let _ = asks.send(Ask::Want(want));
    });
}

/// Explorer started again. The new one hasn't been told about the window.
pub fn explorer_is_new(window: HWND) {
    if WANTED.with(Cell::get) { full(window, true); }
}

/// Windows keeps its bar, and the strip that calls it up, under a window it has been told is full screen. Hiding the window ends that
/// by itself, so it's said again each time.
fn full(window: HWND, on: bool) {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{ITaskbarList2, TaskbarList};
    if let Some(folder) = desk_control::fake::folder() { return desk_control::fake::note(&folder, &format!("bar under the window {on}")); }
    // SAFETY: the window's own thread has COM already, and without it this only fails.
    unsafe {
        let Ok(list) = CoCreateInstance::<_, ITaskbarList2>(&TaskbarList, None, CLSCTX_INPROC_SERVER) else { return };
        if list.HrInit().is_ok() { let _ = list.MarkFullscreenWindow(windows::Win32::Foundation::HWND(window), on); }
    }
}

/// The window is closing. Waits for his setting to be back, and never long.
pub fn leave() {
    let Some(asks) = ASKS.with(|asks| asks.borrow_mut().take()) else { return };
    let (done, wait) = channel();
    if asks.send(Ask::Leave(done)).is_ok() { let _ = wait.recv_timeout(Duration::from_millis(1500)); }
}

#[cfg(test)]
#[path = "edge_bar_tests.rs"]
mod tests;
