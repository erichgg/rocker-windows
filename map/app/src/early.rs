//! Something right on the screen while the map starts. Starting the graphics card takes most of a second, so once the
//! map has closed, a short run of its own draws what the next opening will draw first and keeps that as a picture. The
//! next opening shows the picture in the map's own place, and takes it down when the map itself is there.
//!
//! The picture says it's reading and leaves out how long ago things were. It's shown only if everything it was made
//! from is still the same: the saved map, where he left it, the privacy settings, this program, and the screen's scale.
//! Otherwise the map opens without it. It stays beside the saved map, is used once, and is deleted then. While the map
//! is open there's no picture.
//!
//! What he presses, turns, or types on the picture is kept, and done on the map before any news comes in, so it lands
//! on what he saw. If the map no longer stands the way the picture showed it, nothing is done.

use crate::app::{App, show};
use crate::ready::{self, Host};
use crate::steer::Place;
use crate::{Main, NAME, pc, save};
use slint::ComponentHandle;
use slint::platform::{Key, PointerEventButton as Button, WindowEvent as W};
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering::SeqCst};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::StationsAndDesktops::{GetThreadDesktop, HDESK, SetThreadDesktop};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, w};

pub(crate) const FILE: &str = "first.picture";
/// Counted up when the file's form, or what the first frame looks like for the same map, changes without a new program.
const FORM: u64 = 3;

/// What the picture was made from, and in `stands` how the map stood on it. Its dots follow, four bytes each: blue, green, red, and one that isn't used.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Head { form: u64, program: u64, map: u64, left: u64, privacy: u64, sum: u64, stands: u64, x: i32, y: i32, w: u32, h: u32, full: u32, dpi: u32, scale: f32, spare: u32 }

/// A file's size and when it was written, as one number.
fn stamp(p: &std::path::Path) -> Option<u64> {
    let m = std::fs::metadata(p).ok()?;
    let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(crate::tree::key(&format!("{} {}", m.len(), at.as_nanos())))
}

/// The saved map also by how it begins, which is what the rest of it adds up to. Its size and time alone could be another's.
fn saved_map() -> Option<u64> {
    let p = save::folder().join("last.map");
    let mut b = [0u8; 16];
    std::fs::File::open(&p).ok()?.read_exact(&mut b).ok()?;
    Some(crate::tree::key(&format!("{} {b:?} {}", stamp(&p)?, crate::project_links::stamp())))
}

/// What a picture made now would be made from, or why there can't be one: the next opening's first frame can't be known, or shows
/// something he was in the middle of, such as a search.
fn now() -> Result<Head, String> {
    let left = std::fs::read(save::folder().join("left.json")).map_err(|e| format!("where he left it can't be read, {e}"))?;
    let l: save::Left = serde_json::from_slice(&left).map_err(|e| format!("where he left it can't be read, {e}"))?;
    let (x, y, w, h, full) = l.window.ok_or("the window's place wasn't kept")?;
    let privacy = save::privacy();
    if !l.plain() { return Err("he was in the middle of something".into()) }
    if privacy == 0 { return Err("the privacy settings can't be read".into()) }
    if save::outdated() { return Err("an earlier version of the map has run since".into()) }
    if !(300..=16384).contains(&w) || !(200..=16384).contains(&h) || !crate::window::there(x, y, w) { return Err(format!("no screen has the window's place, {x} {y} {w} {h}")) }
    let (mut dpi, mut same) = (0, 0);
    // SAFETY: asks Windows about the screen at a point.
    unsafe { GetDpiForMonitor(MonitorFromPoint(POINT { x: x + w as i32 / 2, y: y + h as i32 / 2 }, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut dpi, &mut same) }.map_err(|e| format!("the screen's scale, {e}"))?;
    let known = |p: Option<u64>| p.ok_or("a file it's made from isn't there");
    Ok(Head { form: FORM, program: known(std::env::current_exe().ok().and_then(|p| stamp(&p)))?, map: known(saved_map())?, left: save::sum(&left), privacy, sum: 0, stands: 0, x, y, w, h, full: full as u32, dpi, scale: scale(dpi), spare: 0 })
}

/// How large the map draws: as the screen says, unless Slint has been told otherwise.
fn scale(dpi: u32) -> f32 {
    std::env::var("SLINT_SCALE_FACTOR").ok().and_then(|s| s.parse().ok()).filter(|s| *s > 0.).unwrap_or(dpi as f32 / 96.)
}

fn aware() {
    // SAFETY: the same setting winit asks for a moment later. Asked first here, because the picture's window comes before.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn stopper(prefix: &str) -> HSTRING { HSTRING::from(format!("Local\\RockerPublicMap {prefix} picture")) }

/// After the map has closed: a run of its own makes the picture, so closing isn't held up.
pub fn later(prefix: &str) {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = std::process::Command::new(exe).args(["--picture", prefix]).creation_flags(CREATE_NO_WINDOW.0).spawn();
}

/// `Rocker Map.exe --picture`: makes the picture for the next opening. It stays behind everything else on this PC, and stops
/// at once if the map opens.
pub fn make(prefix: &str) {
    aware();
    let file = save::folder().join(FILE);
    forget();
    // SAFETY: names of this program's own, and this process's own place in line.
    let stop = unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
        let stop = match turn(prefix, std::time::Duration::from_secs(20)) { Ok(s) => s, Err(why) => { save::note(&format!("no picture for the next opening: {why}")); return } };
        // He may be opening it again right away, and the closed one may still be letting go of the graphics card.
        if WaitForSingleObject(stop, 1500) == WAIT_OBJECT_0 { save::note("no picture for the next opening: the map opened again"); return }
        let stop = stop.0 as usize;
        std::thread::spawn(move || {
            WaitForSingleObject(HANDLE(stop as _), INFINITE);
            save::note("no picture for the next opening: the map opened while it was being made");
            let _ = TerminateProcess(GetCurrentProcess(), 0);
        });
        stop
    };
    let made = (|| {
        let head = now()?;
        let (px, stands) = crate::quiet::first_picture((head.w, head.h), head.scale)?;
        if px.len() != head.w as usize * head.h as usize * 4 { return Err("it came out the wrong size".into()) }
        let full = Head { sum: save::sum(&px), stands, ..head };
        clear()?;
        keep(&file, &[bytemuck::bytes_of(&full), &px], || {
            // SAFETY: this process's own signal, open until it ends. It can be given a moment before this program is stopped.
            if unsafe { WaitForSingleObject(HANDLE(stop as _), 0) } == WAIT_OBJECT_0 { return Err("the map opened while it was being made".into()) }
            if now()? == head { Ok(()) } else { Err("something changed while it was made".into()) }
        })
    })();
    if let Err(why) = made { save::note(&format!("no picture for the next opening: {why}")) }
    end()
}

/// The file is marked to go from the moment it's there, before anything's in it. The mark comes off once it's whole, and still
/// right. So a program that's ended before that leaves nothing behind, and nobody can read one that isn't finished.
fn keep(file: &std::path::Path, parts: &[&[u8]], right: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    use std::io::Write;
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::Storage::FileSystem::*;
    let fail = |e: &dyn std::fmt::Display| format!("couldn't keep it, {e}");
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).access_mode(GENERIC_WRITE.0 | DELETE.0).share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0).open(file).map_err(|e| fail(&e))?;
    let h = HANDLE(f.as_raw_handle());
    let goes = |yes: bool| {
        let mark = FILE_DISPOSITION_INFO { DeleteFile: yes };
        // SAFETY: this file's own open handle, and a value of the size it's given.
        unsafe { SetFileInformationByHandle(h, FileDispositionInfo, &raw const mark as _, size_of_val(&mark) as u32) }.map_err(|e| fail(&e))
    };
    goes(true)?;
    for p in parts { f.write_all(p).map_err(|e| fail(&e))? }
    right()?;
    goes(false)
}

/// Ends the program at once, with its work done and its files written. The graphics driver can take seconds to end politely.
pub fn end() -> ! {
    // SAFETY: this process only.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    std::process::exit(0)
}

/// Waits until no other picture is being made, and gives the signal that stops this one. One that was told to stop can take
/// seconds to let go of the graphics card, and until then its signal is still there.
fn turn(prefix: &str, most: std::time::Duration) -> Result<HANDLE, String> {
    let end = std::time::Instant::now() + most;
    loop {
        // SAFETY: a name of this program's own, let go of again if it was somebody else's first.
        let first = unsafe {
            let stop = CreateEventW(None, true, false, &stopper(prefix)).map_err(|e| format!("no signal to stop it with, {e}"))?;
            if GetLastError() == ERROR_ALREADY_EXISTS { let _ = CloseHandle(stop); None } else { Some(stop) }
        };
        if open(prefix) {
            // SAFETY: the one made just now.
            if let Some(stop) = first { let _ = unsafe { CloseHandle(stop) }; }
            return Err("the map is open again".into())
        }
        if let Some(stop) = first { return Ok(stop) }
        if std::time::Instant::now() >= end { return Err("the one before it still hadn't ended".into()) }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Closing twice in a row: the second picture waits for the first to end, and isn't given up.
#[test]
fn a_picture_waits_for_the_one_before_it() {
    use std::time::{Duration, Instant};
    let name = format!("Turn {}", std::process::id());
    // SAFETY: names of this test's own.
    let make = |n: &str| unsafe { CreateEventW(None, true, true, &stopper(n)).unwrap() };
    let (before, began) = (make(&name).0 as usize, Instant::now());
    let gone = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(600)); unsafe { CloseHandle(HANDLE(before as _)).unwrap() } });
    let stop = turn(&name, Duration::from_secs(10)).expect("its turn comes");
    assert!(began.elapsed() >= Duration::from_millis(600), "it didn't wait");
    gone.join().unwrap();
    // The one before was told to stop. This one wasn't.
    assert_eq!(unsafe { WaitForSingleObject(stop, 0) }, WAIT_TIMEOUT);
    assert_eq!(turn(&name, Duration::from_millis(200)).unwrap_err(), "the one before it still hadn't ended");
    unsafe { CloseHandle(stop).unwrap() }
}

/// Whether the map is open: its window's thread holds this for as long as it can answer.
fn open(prefix: &str) -> bool {
    // SAFETY: a name of this program's own. Let go of again at once if nobody has it.
    unsafe {
        let Ok(m) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE, false, &HSTRING::from(format!("Local\\RockerPublicMap {prefix} owner"))) else { return false };
        let held = WaitForSingleObject(m, 0) == WAIT_TIMEOUT;
        if !held { let _ = ReleaseMutex(m); }
        let _ = CloseHandle(m);
        held
    }
}

/// The kept picture goes. It's fine if there isn't one.
fn clear() -> Result<(), String> {
    match std::fs::remove_file(save::folder().join(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("the kept one couldn't be deleted, {e}")),
        _ => Ok(()),
    }
}
/// The same, where nothing waits for the answer. One that can't be deleted is never shown either: `take` sees to that.
fn forget() { if let Err(why) = clear() { save::note(&format!("opening picture: {why}")) } }

/// While the map is open there's no picture. The one for this opening was read, or isn't wanted any more, and the next one is made
/// after the map has closed. One that's here was finished late, and nobody would take out a name that's hidden from now on. So it
/// goes at every look, and so do half-written copies of anything with names in it.
pub struct Under { settings: u64, stuck: bool, owes: bool, start: Option<std::thread::JoinHandle<bool>> }
impl Under {
    /// The first sweep is on a thread of its own, so nothing waits for it: this can be called before the map is on screen. The
    /// program that made the last picture was told to stop, but it can still be ending, so the first look sweeps again.
    pub fn new() -> Under { Under { settings: save::privacy(), stuck: false, owes: true, start: Some(std::thread::spawn(|| save::leftovers(true))) } }
    pub fn look(&mut self) {
        if let Some(t) = self.start.take() { let _ = t.join(); }
        let p = save::privacy();
        self.owes |= std::mem::replace(&mut self.settings, p) != p;
        // One that's locked, or still being finished, is there again at the next look. It's written down once.
        let gone = save::while_open(clear).unwrap_or(Ok(()));
        if let Err(why) = &gone && !self.stuck { save::note(&format!("opening picture: {why}")) }
        self.stuck = gone.is_err();
        self.owes = !save::leftovers(self.owes);
    }
}

/// The picture, if it's right for this opening. Whether it is or not, it's deleted first, and one that can't be deleted isn't shown.
fn take() -> Result<(Head, Vec<u8>), String> {
    let file = save::folder().join(FILE);
    let got = (|| {
        let mut f = std::fs::File::open(&file).map_err(|e| format!("couldn't open it, {e}"))?;
        let mut b = [0u8; size_of::<Head>()];
        f.read_exact(&mut b).map_err(|_| "it's cut short")?;
        let head: Head = bytemuck::pod_read_unaligned(&b);
        let now = now()?;
        if (Head { sum: 0, stands: 0, ..head }) != now {
            let what = [("its form", head.form != now.form), ("the program", head.program != now.program), ("the saved map", head.map != now.map), ("where he left it", head.left != now.left), ("the privacy settings", head.privacy != now.privacy), ("the scale", (head.dpi, head.scale) != (now.dpi, now.scale))];
            return Err(format!("changed since: {}", what.iter().filter(|w| w.1).map(|w| w.0).collect::<Vec<_>>().join(", ")))
        }
        let size = head.w as usize * head.h as usize * 4;
        if f.metadata().map_or(0, |m| m.len()) != (b.len() + size) as u64 { return Err("it's the wrong length".into()) }
        let mut px = vec![0; size];
        f.read_exact(&mut px).map_err(|e| format!("couldn't read it, {e}"))?;
        if save::sum(&px) != head.sum { return Err("it's damaged".into()) }
        Ok((head, px))
    })();
    match (clear(), got) { (Ok(()), got) => got, (Err(e), Ok(_)) => Err(e), (Err(e), Err(why)) => Err(format!("{why}, and {e}")) }
}

const NONE: u8 = 0;
const TRYING: u8 = 1;
const SHOWN: u8 = 2;
const OVER: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(NONE);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// He put it down while it was only a picture.
static DOWN: AtomicBool = AtomicBool::new(false);
/// He started the map again while it was only a picture.
static WANTED: AtomicBool = AtomicBool::new(false);
/// The picture went before the map was there, so nothing done on it counts.
static GONE: AtomicBool = AtomicBool::new(false);
/// Whose window this is, if closing it should make the next picture.
static NEXT: Mutex<Option<&'static str>> = Mutex::new(None);
/// How long there may be only a picture. Starts take about a second, and the slowest seen, on a very busy PC, took 8.4.
/// Past this something's wrong, and a picture that never answers is worse than no window.
const LONGEST: std::time::Duration = std::time::Duration::from_secs(20);

enum Did { Move, Down(Button), Up(Button), Wheel(f32), Key { text: slint::SharedString, ctrl: bool, alt: bool, shift: bool } }
/// What he did, when, and where in the window.
static KEPT: Mutex<Vec<(u32, i32, i32, Did)>> = Mutex::new(vec![]);

/// The first thing an opening does. The picture has a thread of its own, since this one is about to be busy.
pub fn start(host: &Host) {
    aware();
    // SAFETY: tells a picture still being made to stop.
    unsafe { if let Ok(e) = OpenEventW(EVENT_MODIFY_STATE, false, &stopper(host.prefix())) { let _ = SetEvent(e); let _ = CloseHandle(e); } }
    if host.page != crate::ready::Page::Map || host.test && !host.cold && !host.practice { forget(); return }
    if !host.test || host.practice { *NEXT.lock().unwrap() = Some(host.prefix()) }
    STATE.store(TRYING, SeqCst);
    // A new thread starts on his own desktop, whatever this one is on. It has to come along, or a test would show.
    // SAFETY: the desktop stays open for as long as this thread.
    let desk = unsafe { GetThreadDesktop(GetCurrentThreadId()) }.map_or(0, |d| d.0 as usize);
    let up = std::thread::Builder::new().name("picture".into()).spawn(move || {
        pc::rank(true);
        // It may have stopped before it got to the kept picture, which goes either way.
        if let Err(why) = put_up(desk) { save::note(&format!("no picture first: {why}")); forget() }
        let _ = STATE.compare_exchange(TRYING, OVER, SeqCst, SeqCst);
    });
    if up.is_err() { STATE.store(OVER, SeqCst); forget() }
}

/// Whether the picture is up. If it isn't by the time this is asked, it won't be.
pub fn decide() -> bool {
    let _ = STATE.compare_exchange(TRYING, OVER, SeqCst, SeqCst);
    STATE.load(SeqCst) == SHOWN
}
/// He started it again: it comes up, even if he'd put the picture down.
pub fn wanted() { if STATE.load(SeqCst) == SHOWN { DOWN.store(false, SeqCst); WANTED.store(true, SeqCst) } }

/// Goes to the desktop the map is on. Without that there must be no window at all.
fn join(desk: usize) -> bool {
    // SAFETY: this thread has no window yet, and a bad handle only fails.
    desk != 0 && unsafe {
        SetThreadDesktop(HDESK(desk as _)).is_ok() && GetThreadDesktop(GetCurrentThreadId()).is_ok_and(|d| d.0 as usize == desk)
    }
}

fn attribute(h: HWND, which: DWMWINDOWATTRIBUTE, on: bool) {
    let v = BOOL::from(on);
    // SAFETY: a window of this process, and a value that lasts for the call.
    let _ = unsafe { DwmSetWindowAttribute(h, which, &v as *const _ as _, size_of::<BOOL>() as u32) };
}

/// Windows' own setting for apps, which the map's title bar follows too.
fn dark() -> bool {
    let (mut v, mut n) = (1u32, 4u32);
    // SAFETY: reads one number into a place of its size.
    let _ = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as _), Some(&mut n)) };
    v == 0
}

thread_local! {
    /// Only on the picture's thread.
    static UP: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    static HALF: Cell<u16> = const { Cell::new(0) };
    static PICTURE: RefCell<Option<(i32, i32, Vec<u8>)>> = const { RefCell::new(None) };
}
/// The picture that's up.
static MADE: Mutex<Option<Head>> = Mutex::new(None);

/// The picture goes before the map is there, and what he did on it goes too.
fn gone(h: HWND, why: &str) {
    if STATE.load(SeqCst) != SHOWN || GONE.swap(true, SeqCst) { return }
    attribute(h, DWMWA_CLOAK, true);
    save::note(&format!("the picture went early: {why}"));
}

/// Shows the picture and stays until it's taken down.
fn put_up(desk: usize) -> Result<(), String> {
    if !join(desk) { return Err("its thread can't go where the map is".into()) }
    let (head, px) = take()?;
    pc::step("picture read");
    // SAFETY: a window of this thread's own, used only here. Every pointer lasts for its call.
    unsafe {
        let me: HINSTANCE = GetModuleHandleW(None).map_err(|e| e.to_string())?.into();
        let class = w!("Map picture");
        let icon = |big: bool| LoadImageW(Some(me), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetricsForDpi(if big { SM_CXICON } else { SM_CXSMICON }, head.dpi), GetSystemMetricsForDpi(if big { SM_CYICON } else { SM_CYSMICON }, head.dpi), LR_DEFAULTCOLOR).map_or(HICON::default(), |h| HICON(h.0));
        RegisterClassExW(&WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(hear), hInstance: me, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), hIcon: icon(true), hIconSm: icon(false), lpszClassName: class, ..Default::default() });
        let title = HSTRING::from(NAME);
        // Owned by a window that's never seen, so the taskbar gets no second button.
        let owner = CreateWindowExW(WS_EX_TOOLWINDOW, class, &title, WS_POPUP, 0, 0, 0, 0, None, None, Some(me), None).map_err(|e| format!("no window, {e}"))?;
        let mut r = RECT { left: 0, top: 0, right: head.w as i32, bottom: head.h as i32 };
        let fits = AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WS_EX_WINDOWEDGE, head.dpi).is_ok();
        let made = CreateWindowExW(WS_EX_WINDOWEDGE, class, &title, WS_OVERLAPPEDWINDOW, head.x, head.y, r.right - r.left, r.bottom - r.top, Some(owner), None, Some(me), None);
        let h = match made { Ok(h) => h, Err(e) => { let _ = DestroyWindow(owner); return Err(format!("no window, {e}")) } };
        PICTURE.set(Some((head.w as i32, head.h as i32, px)));
        // Out of sight until it's drawn and known to be the right size.
        attribute(h, DWMWA_CLOAK, true);
        attribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, true);
        attribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, dark());
        let _ = ShowWindow(h, if head.full != 0 { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        pc::step("picture window");
        let dc = GetDC(Some(h));
        paint(dc);
        ReleaseDC(Some(h), dc);
        let _ = ValidateRect(Some(h), None);
        let right = fits && right_size(h) && GetDpiForWindow(h) == head.dpi;
        WINDOW.store(h.0 as isize, SeqCst);
        if !right {
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let e = format!("the window came out {} by {} at {} dots an inch, not {} by {} at {}", r.right, r.bottom, GetDpiForWindow(h), head.w, head.h, head.dpi);
            let _ = DestroyWindow(owner);
            return Err(e)
        }
        // The settings may have changed since it was read.
        if save::privacy() != head.privacy { let _ = DestroyWindow(owner); return Err("the privacy settings changed just now".into()) }
        *MADE.lock().unwrap() = Some(head);
        if STATE.compare_exchange(TRYING, SHOWN, SeqCst, SeqCst).is_err() { let _ = DestroyWindow(owner); return Err(format!("it was too late, at {:.0} ms", pc::age())) }
        attribute(h, DWMWA_CLOAK, false);
        pc::step("picture painted");
        let _ = DwmFlush();
        pc::step("picture shown");
        UP.set(Some(std::time::Instant::now()));
        SetTimer(Some(h), 1, 100, None);
        if std::env::args().nth(1).as_deref() == Some("time-window") { hands(h.0 as usize) }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let _ = DestroyWindow(owner);
        PICTURE.take();
    }
    Ok(())
}

/// For a timing run on the hidden desktop: does what the command line says to the picture, as window messages, such as
/// `time-window press 700 420 key 36 wheel 1 wait 500 close`. The mouse and the keyboard aren't used.
fn hands(h: usize) {
    let steps: Vec<String> = std::env::args().skip(2).collect();
    if steps.is_empty() { return }
    std::thread::spawn(move || {
        let mut s = steps.iter();
        let send = |m: u32, a: usize, b: isize| { let _ = unsafe { PostMessageW(Some(HWND(h as _)), m, WPARAM(a), LPARAM(b)) }; };
        while let Some(what) = s.next() {
            let mut n = || s.next().and_then(|n| n.parse::<isize>().ok()).unwrap_or(0);
            match what.as_str() {
                "press" => { let at = n() & 0xffff | n() << 16; send(WM_LBUTTONDOWN, 1, at); send(WM_LBUTTONUP, 0, at) }
                "down" => { let at = n() & 0xffff | n() << 16; send(WM_LBUTTONDOWN, 1, at) }
                "move" => { let at = n() & 0xffff | n() << 16; send(WM_MOUSEMOVE, 1, at) }
                "up" => { let at = n() & 0xffff | n() << 16; send(WM_LBUTTONUP, 0, at) }
                "key" => send(WM_KEYDOWN, n() as usize, 0),
                "type" => send(WM_CHAR, n() as usize, 0),
                "wheel" => { let d = n() * 120; send(WM_MOUSEWHEEL, ((d as i16 as u16 as usize) << 16) as usize, 600 << 16 | 900) }
                "minimize" => send(WM_SYSCOMMAND, SC_MINIMIZE as usize, 0),
                "close" => send(WM_CLOSE, 0, 0),
                "wait" => std::thread::sleep(std::time::Duration::from_millis(n() as u64)),
                _ => return,
            }
        }
    });
}

fn right_size(h: HWND) -> bool {
    let mut r = RECT::default();
    // SAFETY: asks about this thread's window.
    let _ = unsafe { GetClientRect(h, &mut r) };
    PICTURE.with_borrow(|p| p.as_ref().is_some_and(|p| (p.0, p.1) == (r.right, r.bottom)))
}

fn paint(dc: HDC) {
    PICTURE.with_borrow(|p| {
        let Some((w, h, px)) = p else { return };
        let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: *w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
        // SAFETY: the dots are as many as the size says, which was checked when they were read.
        unsafe { SetDIBitsToDevice(dc, 0, 0, *w as u32, *h as u32, 0, 0, 0, *h as u32, px.as_ptr() as _, &info, DIB_RGB_COLORS); }
    });
}

/// The keys that have no letter.
fn named(k: VIRTUAL_KEY) -> Option<Key> {
    Some(match k {
        VK_LEFT => Key::LeftArrow, VK_RIGHT => Key::RightArrow, VK_UP => Key::UpArrow, VK_DOWN => Key::DownArrow,
        VK_HOME => Key::Home, VK_END => Key::End, VK_PRIOR => Key::PageUp, VK_NEXT => Key::PageDown,
        VK_RETURN => Key::Return, VK_ESCAPE => Key::Escape, VK_BACK => Key::Backspace, VK_TAB => Key::Tab, VK_DELETE => Key::Delete,
        VK_F3 => Key::F3, VK_F5 => Key::F5, VK_APPS => Key::Menu,
        _ => return None,
    })
}

const DONE: u32 = WM_APP + 1;

unsafe extern "system" fn hear(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    let place = || ((b.0 & 0xffff) as i16 as i32, (b.0 >> 16 & 0xffff) as i16 as i32);
    // SAFETY: called by Windows for this thread's own window.
    unsafe {
        let keep = |(x, y): (i32, i32), d: Did| if !GONE.load(SeqCst) { KEPT.lock().unwrap().push((GetMessageTime() as u32, x, y, d)) };
        let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
        let key = |text: slint::SharedString, ctrl: bool| keep((0, 0), Did::Key { text, ctrl, alt: down(VK_MENU) && !(ctrl && down(VK_MENU)), shift: down(VK_SHIFT) });
        match m {
            WM_PAINT => { let mut p = PAINTSTRUCT::default(); let dc = BeginPaint(h, &mut p); paint(dc); let _ = EndPaint(h, &p); }
            WM_ERASEBKGND => return LRESULT(1),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => { SetCapture(h); keep(place(), Did::Down(Button::Left)) }
            WM_LBUTTONUP => { let _ = ReleaseCapture(); keep(place(), Did::Up(Button::Left)) }
            WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => keep(place(), Did::Down(Button::Right)),
            WM_RBUTTONUP => keep(place(), Did::Up(Button::Right)),
            WM_XBUTTONDOWN | WM_XBUTTONDBLCLK | WM_XBUTTONUP => {
                let b = if a.0 >> 16 & 1 != 0 { Button::Back } else { Button::Forward };
                keep(place(), if m == WM_XBUTTONUP { Did::Up(b) } else { Did::Down(b) });
                return LRESULT(1)
            }
            WM_MOUSEMOVE if a.0 & 1 != 0 => keep(place(), Did::Move),
            WM_MOUSEWHEEL => {
                let (x, y) = place();
                let mut p = POINT { x, y };
                let _ = ScreenToClient(h, &mut p);
                keep((p.x, p.y), Did::Wheel((a.0 >> 16 & 0xffff) as i16 as f32 / 120. * 60.))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let k = VIRTUAL_KEY(a.0 as u16);
                let ctrl = down(VK_CONTROL);
                if let Some(k) = named(k) { key(k.into(), ctrl) }
                // Held with Ctrl, a letter's own message isn't the letter.
                else if ctrl && !down(VK_MENU) && (0x41..=0x5a).contains(&k.0) { key(((k.0 as u8).to_ascii_lowercase() as char).into(), true) }
                if m == WM_SYSKEYDOWN { return DefWindowProcW(h, m, a, b) }
            }
            // A smile, and any other letter past the first 65,536, comes as two messages.
            WM_CHAR => match a.0 as u16 {
                first @ 0xd800..=0xdbff => HALF.set(first),
                last => {
                    let both = [HALF.take(), last];
                    let all = if (0xdc00..=0xdfff).contains(&last) { &both[..] } else { &both[1..] };
                    if let Some(Ok(c)) = char::decode_utf16(all.iter().copied()).next().filter(|c| c.as_ref().is_ok_and(|c| !c.is_control())) { key(c.into(), false) }
                }
            },
            // It can't be moved or resized in the moment it's there, or the map would open somewhere else.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if !matches!(a.0 as u32, HTCLOSE | HTMINBUTTON) => {}
            WM_NCRBUTTONDOWN | WM_NCRBUTTONUP => {}
            WM_SYSCOMMAND if !matches!(a.0 as u32 & 0xfff0, SC_CLOSE | SC_MINIMIZE) && !IsIconic(h).as_bool() => {}
            // The program ends here and now. Nothing has changed that needs keeping. If it went on without a window, it
            // would answer when he starts the map again, and then go.
            WM_CLOSE => {
                let _ = ShowWindow(h, SW_HIDE);
                if let Some(prefix) = NEXT.lock().unwrap().take() { later(prefix) }
                let _ = TerminateProcess(GetCurrentProcess(), 0);
            }
            WM_SIZE => if a.0 as u32 == SIZE_MINIMIZED { DOWN.store(true, SeqCst) } else {
                DOWN.store(false, SeqCst);
                if !right_size(h) { gone(h, "its size changed") }
            },
            // Another screen or scale: what's on the picture is the wrong size now.
            WM_DPICHANGED | WM_DISPLAYCHANGE => gone(h, "the screen changed"),
            WM_TIMER => {
                if MADE.lock().unwrap().is_some_and(|m| m.privacy != save::privacy()) { gone(h, "the privacy settings changed") }
                if UP.get().is_some_and(|t| t.elapsed() > LONGEST) { gone(h, "the map took too long") }
            }
            DONE => { let _ = DestroyWindow(h); PostQuitMessage(0) }
            _ => return DefWindowProcW(h, m, a, b),
        }
    }
    LRESULT(0)
}

/// The map's own window: this thread's, of winit's kind.
fn live() -> Option<HWND> {
    unsafe extern "system" fn each(h: HWND, to: LPARAM) -> BOOL {
        let mut name = [0u16; 32];
        // SAFETY: the pointer is the one given below, and lasts for the call.
        unsafe {
            let n = GetClassNameW(h, &mut name) as usize;
            if String::from_utf16_lossy(&name[..n]) == "Window Class" { *(to.0 as *mut HWND) = h; return false.into() }
        }
        true.into()
    }
    let mut h = HWND::default();
    // SAFETY: only this thread's windows, while this waits.
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(&mut h as *mut _ as isize)) };
    (!h.is_invalid()).then_some(h)
}

thread_local! {
    static HOOK: Cell<HHOOK> = const { Cell::new(HHOOK(std::ptr::null_mut())) };
}

/// To maximize a window that isn't shown yet, winit shows it, maximizes it, and hides it again, which puts it over the
/// picture for a few milliseconds. So it's put out of sight just before. This hears only about this thread's own windows,
/// and stops once the map has its window.
pub fn unseen() {
    unsafe extern "system" fn hear(code: i32, h: WPARAM, how: LPARAM) -> LRESULT {
        if code == HCBT_MINMAX as i32 { attribute(HWND(h.0 as _), DWMWA_CLOAK, true) }
        // SAFETY: passes on what it was given.
        unsafe { CallNextHookEx(None, code, h, how) }
    }
    // SAFETY: a function of this program's own, for this thread only.
    if let Ok(k) = unsafe { SetWindowsHookExW(WH_CBT, Some(hear), None, GetCurrentThreadId()) } { HOOK.set(k) }
}

/// Before the map's window is seen for the first time: it stays out of sight, and comes without Windows' fade.
pub fn behind() {
    let k = HOOK.replace(HHOOK::default());
    // SAFETY: the one set above, once.
    if !k.is_invalid() { let _ = unsafe { UnhookWindowsHookEx(k) }; }
    let Some(h) = live() else { return };
    attribute(h, DWMWA_CLOAK, true);
    attribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, true);
}

/// The map has drawn the same as the picture. It takes the picture's place, and gets what he did meanwhile.
pub fn finish(ui: &Main, app: &Rc<RefCell<App>>) {
    if STATE.compare_exchange(SHOWN, OVER, SeqCst, SeqCst).is_err() { return }
    let picture = HWND(WINDOW.load(SeqCst) as _);
    // Put down while it was a picture: the map goes down before it can be seen.
    let down = DOWN.load(SeqCst);
    if down { ui.window().set_minimized(true) }
    // SAFETY: two windows of this process.
    unsafe {
        let live = live();
        if let Some(h) = live {
            attribute(h, DWMWA_CLOAK, false);
            let _ = DwmFlush();
            let _ = DwmFlush();
            if !down && GetForegroundWindow() == picture { let _ = SetForegroundWindow(h); }
        }
        SendMessageW(picture, DONE, None, None);
        if let Some(h) = live { attribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, false) }
    }
    pc::step("map shown");
    // Or in the middle of all that.
    if DOWN.load(SeqCst) { if !down { ui.window().set_minimized(true) } } else if WANTED.load(SeqCst) { ready::front() }
    let kept = std::mem::take(&mut *KEPT.lock().unwrap());
    if kept.is_empty() { return }
    // Is this still what he saw?
    let made = MADE.lock().unwrap().take();
    let (size, scale) = (ui.window().size(), ui.window().scale_factor());
    let same = made.is_some_and(|m| (size.width, size.height, scale) == (m.w, m.h, m.scale) && save::privacy() == m.privacy);
    if GONE.load(SeqCst) || !same || ui.get_library() || STOOD.with_borrow(|s| s.is_none()) { save::note("what he did on the picture was left out, since the map isn't the same now"); return }
    // No card's button may come up under a press, because the picture had none.
    { let mut a = app.borrow_mut(); a.steer.again = true; a.over_card = None }
    show(ui, &app.borrow());
    again(ui, app, kept);
    app.borrow_mut().steer.again = false;
}

/// Everything that decides where things are and what's over them. What's picked is apart: it moves nothing but the way
/// to it, along the top.
#[derive(PartialEq)]
struct Stands { place: Place, cam: crate::Camera, menu: bool, library: bool }
thread_local! {
    static STOOD: RefCell<Option<(Stands, Option<u64>)>> = const { RefCell::new(None) };
}
fn stands(ui: &Main, a: &App) -> (Stands, Option<u64>) {
    let mut place = a.place();
    let picked = place.picked.take();
    // Any press ends "looking at everything", but by itself that moves nothing.
    place.all = false;
    (Stands { place, cam: a.hand.cam, menu: a.steer.menu.is_some(), library: ui.get_library() }, picked)
}
/// How the map stands, as one number that's the same in every run of this program: the view, and every card's name and
/// place. The ages aren't in it, since the picture has none.
pub fn print(ui: &Main, a: &App) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let (p, mut h) = (a.place(), DefaultHasher::new());
    format!("{:?}", (p.cam, p.near, p.picked, p.finding, p.typed, p.hit, p.peek, p.all, a.hand.cam, a.size, ui.get_side(), ui.get_library())).hash(&mut h);
    (p.moving, p.happening, p.current, p.laptop, p.light).hash(&mut h);
    for i in &a.tree.shown { let n = &a.tree.nodes[*i as usize]; (n.key, &n.name, n.hidden, [n.r.x, n.r.y, n.r.w, n.r.h].map(f32::to_bits)).hash(&mut h) }
    h.finish()
}
/// The map has drawn its first frame. If it stands the way the picture shows, that's what he's looking at.
pub fn stood(ui: &Main, a: &App) {
    let same = MADE.lock().unwrap().is_some_and(|m| m.stands == print(ui, a));
    if !same { save::note("the map came out different from its picture") }
    STOOD.set(same.then(|| stands(ui, a)));
}

/// Whether what was at a place on the picture is still there. `y` is in the map's own dots, from the top.
fn still(ui: &Main, app: &Rc<RefCell<App>>, x: f32, y: f32) -> bool {
    let (now, picked) = stands(ui, &app.borrow());
    STOOD.with_borrow(|s| s.as_ref().is_some_and(|(was, had)| *was == now && (*had == picked || x < ui.get_side() || y > 52.)))
}

/// Does what he did, in order. A press whose place shows something else by now isn't done, and neither is anything after
/// it: what came next was meant to follow it.
fn again(ui: &Main, app: &Rc<RefCell<App>>, kept: Vec<(u32, i32, i32, Did)>) {
    let win = ui.window();
    let scale = win.scale_factor();
    let (mut let_go, held) = (None::<u32>, Cell::new(None));
    // Two presses further apart than this are two, however quickly they're done again here. The same as in `steer`.
    // SAFETY: reads a setting.
    let two = unsafe { GetDoubleClickTime() };
    // The side list can be turned or dragged, and only Slint knows how far. So any turn or drag counts as moving things.
    let (mut turned, mut from) = (false, (0, 0));
    for (at, x, y, did) in kept {
        let position = slint::LogicalPosition::new(x as f32 / scale, y as f32 / scale);
        match did {
            Did::Move => {
                turned |= (x - from.0).abs().max((y - from.1).abs()) > 3;
                win.dispatch_event(W::PointerMoved { position })
            }
            Did::Down(button) => {
                if matches!(button, Button::Left | Button::Right) && (turned || !still(ui, app, position.x, position.y)) { save::note("a press on the picture was left out: something else is there now"); break }
                from = (x, y);
                if button == Button::Left && let_go.is_some_and(|t| at.wrapping_sub(t) > two) { app.borrow_mut().steer.apart() }
                win.dispatch_event(W::PointerMoved { position });
                win.dispatch_event(W::PointerPressed { position, button });
                held.set(Some((position, button)));
            }
            Did::Up(button) => {
                if button == Button::Left && let_go.replace(at).is_some_and(|t| at.wrapping_sub(t) > two) { app.borrow_mut().steer.apart() }
                win.dispatch_event(W::PointerMoved { position });
                win.dispatch_event(W::PointerReleased { position, button });
                held.set(None);
            }
            Did::Wheel(delta_y) => { turned = true; win.dispatch_event(W::PointerScrolled { position, delta_x: 0., delta_y }) }
            Did::Key { text, ctrl, alt, shift } => {
                let with: Vec<slint::SharedString> = [(ctrl, Key::Control), (alt, Key::Alt), (shift, Key::Shift)].into_iter().filter(|k| k.0).map(|k| k.1.into()).collect();
                for text in &with { win.dispatch_event(W::KeyPressed { text: text.clone() }) }
                win.dispatch_event(W::KeyPressed { text: text.clone() });
                win.dispatch_event(W::KeyReleased { text });
                for text in with { win.dispatch_event(W::KeyReleased { text }) }
            }
        }
    }
    // Let go of in the moment between the two windows, when neither heard it.
    // SAFETY: asks whether a button is down.
    if let Some((position, button)) = held.take() && unsafe { GetAsyncKeyState(if button == Button::Left { VK_LBUTTON } else { VK_RBUTTON }.0 as i32) } >= 0 {
        win.dispatch_event(W::PointerReleased { position, button });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test's picture must never come up on his own desktop. If its thread can't go where the map is, there's no window.
    #[test]
    fn no_window_when_the_desktop_cannot_be_joined() {
        std::thread::spawn(|| {
            for bad in [0, 0xdead_beef] {
                assert!(!join(bad));
                assert!(put_up(bad).is_err());
            }
            unsafe extern "system" fn any(_: HWND, to: LPARAM) -> BOOL { unsafe { *(to.0 as *mut u32) += 1 } true.into() }
            let mut n = 0u32;
            let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(any), LPARAM(&mut n as *mut _ as isize)) };
            assert_eq!((n, WINDOW.load(SeqCst)), (0, 0));
        }).join().unwrap();
    }

    /// Runs in a process of its own, because where the picture is kept comes from the environment.
    #[test]
    fn a_kept_picture_goes_when_the_privacy_settings_change() {
        const CHILD: &str = "PC_MAP_PICTURE_TEST";
        let Some(home) = std::env::var_os(CHILD).map(std::path::PathBuf::from) else {
            let dir = std::env::temp_dir().join(format!("pc-map-picture-{}", std::process::id()));
            std::fs::create_dir_all(dir.join("Projects/pc-map/.cache")).unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "early::tests::a_kept_picture_goes_when_the_privacy_settings_change", "--nocapture"]).env(CHILD, &dir).env("LOCALAPPDATA", &dir).env("USERPROFILE", &dir).output().unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && said.contains("1 passed"), "{said}\n{}", String::from_utf8_lossy(&out.stderr));
            return
        };
        use std::os::windows::fs::OpenOptionsExt;
        let settings = home.join("Projects/pc-map/.cache/privacy.json");
        let file = save::folder().join(FILE);
        assert!(file.starts_with(&home));
        let log = || std::fs::read_to_string(save::folder().join("log.txt")).unwrap_or_default();
        std::fs::write(&settings, r#"{"prefixes":["Rose"],"keep":[]}"#).unwrap();
        // Half-written copies, left by a program that was ended while it wrote. They can hold a name that's hidden since.
        let cache = settings.parent().unwrap();
        let parts: Vec<_> = ["first.picture.part", "last.map.part", "left.json.part", "last.json.part"].iter().map(|f| save::folder().join(f)).chain([cache.join("map.json.41.part"), cache.join("map.json.7.part")]).collect();
        let plant = || for p in &parts { std::fs::write(p, b"made up").unwrap() };
        let left = || parts.iter().filter(|p| p.exists()).map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let whole = cache.join("map.json");
        std::fs::write(&whole, b"{}").unwrap();
        plant();
        let mut under = Under::new();
        under.start.take().unwrap().join().unwrap();
        assert_eq!(left(), [""; 0], "at the start");
        // The one before can still be ending, so the first look sweeps once more, and then it's quiet.
        plant(); under.look();
        assert_eq!(left(), [""; 0], "at the first look");
        std::fs::write(&settings, r#"{"prefixes":["Rose","Iris"],"keep":[]}"#).unwrap();
        plant(); under.look();
        assert_eq!(left(), [""; 0], "after a change of the settings");
        // One that's held is tried again at the next look.
        plant();
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&parts[1]).unwrap();
        std::fs::write(&settings, r#"{"prefixes":["Rose"],"keep":[]}"#).unwrap(); under.look();
        assert_eq!(left(), ["last.map.part"]);
        assert!(log().contains("last.map.part"), "{}", log());
        drop(held); under.look();
        assert_eq!(left(), [""; 0], "once it's let go");
        // A map from before this one can finish late, long after the first look.
        for _ in 0..3 { under.look() }
        for p in &parts[..4] { std::fs::write(p, b"made up").unwrap() }
        under.look();
        assert_eq!(left(), [""; 0], "one that comes late");
        assert_eq!(std::fs::read(&whole).unwrap(), b"{}");
        std::fs::remove_file(save::folder().join("log.txt")).unwrap();
        let keep = || std::fs::write(&file, b"made up").unwrap();
        keep(); under.look();
        assert!(!file.exists(), "one that's finished late, under the same settings");
        keep();
        std::fs::write(&settings, r#"{"prefixes":["Rose","Lily"],"keep":[]}"#).unwrap(); under.look();
        assert!(!file.exists(), "one more hidden");
        keep();
        std::fs::remove_file(&settings).unwrap(); under.look();
        assert!(!file.exists(), "settings gone");
        assert_eq!(log(), "");
        // Held by something else, so it can be read but not deleted: that's written down, and it isn't shown.
        keep();
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        std::fs::write(&settings, r#"{"prefixes":[],"keep":[]}"#).unwrap(); under.look();
        assert!(file.exists() && log().contains("couldn't be deleted"), "{}", log());
        assert!(take().is_err_and(|e| e.contains("couldn't be deleted")));
        for _ in 0..3 { under.look() }
        assert_eq!(log().matches("opening picture: ").count(), 1, "said once: {}", log());
        drop(held);
        under.look();
        assert!(!file.exists(), "once it's let go");
        // The settings change after the last check of one that's being finished.
        super::keep(&file, &[b"made up"], || { std::fs::write(&settings, r#"{"prefixes":["Rose"],"keep":[]}"#).unwrap(); under.look(); Ok(()) }).unwrap();
        assert!(file.exists());
        under.look();
        assert!(!file.exists(), "finished under settings that had just changed");
        // Made under the same settings by other rules, or by the ones before they had a number.
        std::fs::write(save::folder().join("left.json"), r#"{"cam":[0,0,1],"near":null,"over":{},"picked":null,"window":[0,0,400,300,false]}"#).unwrap();
        std::fs::write(save::folder().join("last.map"), [7; 32]).unwrap();
        let text = std::fs::read_to_string(&settings).unwrap();
        let px = vec![0u8; 400 * 300 * 4];
        for (privacy, right) in [(save::privacy(), true), (save::stamped(collect::RULES + 1, &text), false), (crate::tree::key(&text).max(1), false)] {
            let head = Head { privacy, sum: save::sum(&px), ..now().unwrap() };
            std::fs::write(&file, [bytemuck::bytes_of(&head), &px].concat()).unwrap();
            match take() { Ok(_) => assert!(right), Err(e) => assert!(!right && e.ends_with("changed since: the privacy settings"), "{e}") }
            assert!(!file.exists());
        }
        // Once this map has closed, a file like these belongs to the next one.
        save::over();
        plant(); keep();
        std::fs::write(&settings, r#"{"prefixes":["Rose","Iris"],"keep":[]}"#).unwrap();
        save::leftovers(true); under.look();
        assert_eq!((left().len(), file.exists()), (parts.len(), true), "after it has closed");
    }

    /// Whatever ends it, a picture that isn't whole and right is never there.
    #[test]
    fn a_picture_that_is_never_finished_leaves_nothing() {
        use std::os::windows::process::CommandExt;
        const DIES: &str = "PC_MAP_PICTURE_DIES";
        if let Some(file) = std::env::var_os(DIES) {
            let _ = keep(std::path::Path::new(&file), &[&[7; 5000]], || { println!("written"); end() });
            unreachable!()
        }
        let dir = std::env::temp_dir().join(format!("pc-map-half-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, there) = (dir.join(FILE), || std::fs::read_dir(&dir).unwrap().count());
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "early::tests::a_picture_that_is_never_finished_leaves_nothing", "--nocapture"]).env(DIES, &file).creation_flags(CREATE_NO_WINDOW.0).output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("written"));
        assert_eq!(there(), 0, "ended while it was being made");
        // The settings change after it's written. Nobody can read it before that's known.
        assert!(keep(&file, &[&[7; 5000]], || { assert!(there() == 1 && std::fs::read(&file).is_err()); Err("changed".into()) }).is_err_and(|e| e == "changed"));
        assert_eq!(there(), 0, "not right any more");
        keep(&file, &[&[7; 5000], &[8; 9]], || Ok(())).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), [vec![7; 5000], vec![8; 9]].concat());
        // It never writes over one that's there.
        assert!(keep(&file, &[&[9]], || Ok(())).is_err());
        assert_eq!(std::fs::read(&file).unwrap().len(), 5009);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
