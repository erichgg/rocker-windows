//! Windows' side: hearing that something was copied, reading it, putting something back, and pasting it.
//!
//! One thread owns a window nobody sees, and it sleeps until Windows says the clipboard changed. Everything that
//! touches the clipboard happens there.

use std::cell::{Cell, RefCell};
use std::ffi::{OsString, c_void};
use std::mem::size_of_val;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::board::{self, Board, Copied, Raw, Source, Taken, Why};
use crate::keep::{Keeper, lock};

mod consent;
use consent::Consent;

pub(crate) fn uptime() -> u64 {
    // SAFETY: This reads the monotonic system clock and takes no arguments.
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// This moment on the clock on the wall, counted the same way.
pub fn wall(when: u64) -> u64 {
    let ticks = (when + 11_644_473_600) * 10_000_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut here, mut out) = (SYSTEMTIME::default(), SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        let went = FileTimeToSystemTime(&file, &mut utc).and_then(|_| SystemTimeToTzSpecificLocalTime(None, &utc, &mut here)).and_then(|_| SystemTimeToFileTime(&here, &mut out));
        if went.is_err() {
            return when;
        }
    }
    (((out.dwHighDateTime as u64) << 32 | out.dwLowDateTime as u64) / 10_000_000).saturating_sub(11_644_473_600)
}

/// Which day it is here, as a number.
pub fn today(when: u64) -> u64 {
    wall(when) / 86400
}

// ---------- reading

/// The clipboard, open. Nobody else can change it until this is dropped, so that's always soon.
struct Open;

impl Open {
    fn new(window: HWND) -> Option<Open> {
        // Whoever just copied may still have it open.
        let end = Instant::now() + Duration::from_millis(500);
        loop {
            if unsafe { OpenClipboard(Some(window)) }.is_ok() {
                return Some(Open);
            }
            if Instant::now() > end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// What's under this number, as it is.
    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        unsafe {
            let h = HGLOBAL(GetClipboardData(format).ok()?.0);
            // One byte past the most, so it's seen to be too big without copying it all.
            let size = GlobalSize(h).min(board::MOST + 1);
            let from = GlobalLock(h);
            if from.is_null() {
                return None;
            }
            let out = std::slice::from_raw_parts(from.cast::<u8>(), size).to_vec();
            let _ = GlobalUnlock(h);
            Some(out)
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Windows gives the same number for the same name every time.
fn number_of(name: &str) -> u32 {
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

fn there(format: u32) -> bool {
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

struct Real<'a> {
    open: RefCell<Option<Open>>,
    window: HWND,
    released: Cell<Option<u32>>,
    allowed: &'a dyn Fn() -> bool,
}

impl<'a> Real<'a> {
    fn new(window: HWND, open: Open, allowed: &'a dyn Fn() -> bool) -> Self {
        Self { open: RefCell::new(Some(open)), window, released: Cell::new(None), allowed }
    }

    fn sequence(&self) -> u32 {
        // Delayed rendering may advance this number. Sample it while still open.
        self.released.get().unwrap_or_else(|| unsafe { GetClipboardSequenceNumber() })
    }

    fn release(&self) {
        self.released.set(Some(self.sequence()));
        self.open.borrow_mut().take();
    }

    // After text conversion, only a picture or optional rich format can still be needed.
    // Never wait behind another application or combine data from two different copies.
    fn resume(&self) -> Option<()> {
        let Some(sequence) = self.released.get() else { return Some(()) };
        if sequence == 0 || !(self.allowed)() { return None }
        unsafe { OpenClipboard(Some(self.window)) }.ok()?;
        let open = Open;
        if unsafe { GetClipboardSequenceNumber() } != sequence { return None }
        self.open.replace(Some(open));
        self.released.set(None);
        Some(())
    }
}

impl Board for Real<'_> {
    fn has(&self, name: &str) -> bool {
        there(number_of(name))
    }

    fn number(&self, name: &str) -> Option<u32> {
        let b = self.open.borrow().as_ref()?.bytes(number_of(name))?;
        Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?))
    }

    fn source(&self) -> Source {
        #[cfg(test)]
        if self.has("Rocker test Firefox") && away().is_ok() {
            return Source { owner: None, front: Some("firefox.exe".into()), title: String::new() };
        }
        unsafe {
            let front = GetForegroundWindow();
            let mut title = [0; 512];
            let n = if front.is_invalid() { 0 } else { GetWindowTextW(front, &mut title) } as usize;
            Source { owner: GetClipboardOwner().ok().and_then(program_of), front: program_of(front), title: String::from_utf16_lossy(&title[..n]) }
        }
    }

    fn page(&self) -> Option<String> {
        if !self.has(board::PAGE) {
            return None;
        }
        let b = self.open.borrow().as_ref()?.bytes(number_of(board::PAGE))?;
        Some(String::from_utf8_lossy(&b).trim_end_matches('\0').into())
    }

    fn files(&self) -> Option<Vec<PathBuf>> {
        if !there(CF_HDROP.0 as u32) {
            return None;
        }
        unsafe {
            let drop = HDROP(GetClipboardData(CF_HDROP.0 as u32).ok()?.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            let one = |i| {
                let mut name = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                PathBuf::from(OsString::from_wide(&name[..n]))
            };
            Some((0..count).map(one).collect())
        }
    }

    fn text(&self) -> Option<String> {
        if !there(CF_UNICODETEXT.0 as u32) {
            return None;
        }
        let b = self.open.borrow().as_ref()?.bytes(CF_UNICODETEXT.0 as u32)?;
        // UTF-16 conversion, secret checks and scanning large strings can take much
        // longer than the copy itself. Other programs can copy and paste throughout.
        self.release();
        let wide: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        Some(String::from_utf16_lossy(&wide))
    }

    fn picture(&self) -> Option<Raw> {
        self.resume()?;
        let guard = self.open.borrow();
        let open = guard.as_ref()?;
        let png = number_of("PNG");
        if there(png)
            && let Some(b) = open.bytes(png)
            && crate::picture::size_of_png(&b).is_some()
        {
            return Some(Raw::Png(b));
        }
        // Windows makes up whichever of the two wasn't copied, and it lists the real one first.
        let mut f = 0;
        loop {
            f = unsafe { EnumClipboardFormats(f) };
            if f == 0 || !(self.allowed)() {
                return None;
            }
            if f == CF_DIB.0 as u32 || f == CF_DIBV5.0 as u32 {
                return open.bytes(f).map(Raw::Dib);
            }
        }
    }

    fn rich(&self) -> [Option<Vec<u8>>; 2] {
        // Pasting still works without it, so past this it isn't worth the room.
        const MOST: usize = 4 << 20;
        let rich = [HTML, RTF].map(|name| {
            if !self.has(name) || !(self.allowed)() { return None }
            self.resume()?;
            self.open.borrow().as_ref()?.bytes(number_of(name)).filter(|b| b.len() <= MOST)
        });
        self.release();
        rich
    }
}

const HTML: &str = "HTML Format";
const RTF: &str = "Rich Text Format";

/// The program a window belongs to.
pub fn program_of(window: HWND) -> Option<PathBuf> {
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        if id == 0 {
            return None;
        }
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?);
        let (mut path, mut n) = ([0u16; 1024], 1024);
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut n).ok()?;
        Some(PathBuf::from(OsString::from_wide(&path[..n as usize])))
    }
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What people call a program: "Firefox" for firefox.exe. Its own description says so.
pub fn name_of(path: &Path) -> String {
    match board::program(path).as_str() {
        // These describe themselves as something nobody calls them.
        "explorer.exe" => return "File Explorer".into(),
        "windowsterminal.exe" => return "Terminal".into(),
        _ => {}
    }
    let name = described(path).filter(|d| !d.is_empty() && d.chars().count() <= 40);
    name.unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned())
}

fn described(path: &Path) -> Option<String> {
    unsafe {
        let name = HSTRING::from(path);
        let size = GetFileVersionInfoSizeW(&name, None);
        let mut info = vec![0u8; size as usize];
        if size == 0 {
            return None;
        }
        GetFileVersionInfoW(&name, None, size, info.as_mut_ptr().cast()).ok()?;
        let (mut at, mut n) = (std::ptr::null_mut::<c_void>(), 0);
        VerQueryValueW(info.as_ptr().cast(), w!(r"\VarFileInfo\Translation"), &mut at, &mut n).ok().ok()?;
        if n < 4 {
            return None;
        }
        let [language, page] = at.cast::<[u16; 2]>().read_unaligned();
        let key = HSTRING::from(format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription"));
        VerQueryValueW(info.as_ptr().cast(), &key, &mut at, &mut n).ok().ok()?;
        let text = std::slice::from_raw_parts(at.cast::<u16>(), n as usize);
        Some(String::from_utf16_lossy(text).trim_matches(['\0', ' ']).to_owned())
    }
}

// ---------- putting something back

/// What goes back on the clipboard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Back {
    pub text: Option<String>,
    pub html: Option<Vec<u8>>,
    pub rtf: Option<Vec<u8>>,
    pub files: Vec<PathBuf>,
    /// As PNG, and as Windows' own kind.
    pub png: Option<Vec<u8>>,
    pub dib: Option<Vec<u8>>,
}

fn place(format: u32, bytes: &[u8]) -> windows::core::Result<()> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let to = GlobalLock(h);
        if to.is_null() {
            let e = windows::core::Error::from_thread();
            let _ = GlobalFree(Some(h));
            return Err(e);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
        let _ = GlobalUnlock(h);
        // It's Windows' own from here, unless this fails.
        if let Err(e) = SetClipboardData(format, Some(HANDLE(h.0))) {
            let _ = GlobalFree(Some(h));
            return Err(e);
        }
        Ok(())
    }
}

/// Text the way Windows keeps it.
pub fn as_text(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// A list of files the way Windows keeps it.
pub fn as_files(files: &[PathBuf]) -> Vec<u8> {
    let head = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    let mut b = unsafe { std::slice::from_raw_parts(std::ptr::from_ref(&head).cast::<u8>(), size_of_val(&head)) }.to_vec();
    files.iter().for_each(|f| b.extend(as_text(&f.to_string_lossy())));
    b.extend([0, 0]);
    b
}

fn put(window: HWND, request: &Restore) -> Result<(), String> {
    // Windows treats local history and cross-device sync as independent opt-outs.
    // Resolve both before clearing any existing content.
    let privacy = board::ZERO.map(number_of);
    if privacy.contains(&0) {
        return Err("Windows couldn’t set up privacy protection for this copy.".into());
    }
    let _open = Open::new(window).ok_or("Another program is using the clipboard. Try again in a moment.")?;
    // Opening can block. Claim the copy only once Windows is ready to write.
    let back = request.claim()?;
    let all = || {
        unsafe { EmptyClipboard()? };
        // First, so it's there whatever happens to the rest.
        place(number_of(board::OURS), &[1])?;
        for format in privacy {
            place(format, &0u32.to_le_bytes())?;
        }
        if !back.files.is_empty() {
            place(CF_HDROP.0 as u32, &as_files(&back.files))?;
        }
        for (name, bytes) in [(HTML, &back.html), (RTF, &back.rtf), ("PNG", &back.png)] {
            if let Some(b) = bytes {
                place(number_of(name), b)?;
            }
        }
        if let Some(b) = &back.dib {
            place(CF_DIBV5.0 as u32, b)?;
        }
        if let Some(t) = &back.text {
            place(CF_UNICODETEXT.0 as u32, &as_text(t))?;
        }
        Ok(())
    };
    all().map_err(|e: windows::core::Error| format!("Windows wouldn't take it: {}", e.message()))
}

// ---------- the thread

const TURN: u32 = WM_APP + 1;
const PUT: u32 = WM_APP + 2;
const END: u32 = WM_APP + 3;
const KEEP_FIREFOX: u32 = WM_APP + 4;
const GONE: &str = "That copy is gone.";
type KeepRequest = (u32, Sender<Result<(), String>>);

const RESTORE_TIMEOUT: &str = "Windows didn't answer. Try again.";
struct Restore {
    back: Mutex<Option<Back>>,
    deadline: Instant,
}

impl Restore {
    fn claim(&self) -> Result<Back, String> {
        let mut back = lock(&self.back);
        if Instant::now() >= self.deadline {
            return Err(RESTORE_TIMEOUT.into());
        }
        back.take().ok_or_else(|| RESTORE_TIMEOUT.into())
    }
}

type Wanted = (Arc<Restore>, Sender<Result<(), String>>);

fn restore(wanted: &Mutex<Vec<Wanted>>, back: Back, timeout: Duration, post: impl FnOnce() -> bool) -> Result<(), String> {
    let (say, hear) = channel();
    let request = Arc::new(Restore { back: Mutex::new(Some(back)), deadline: Instant::now() + timeout });
    {
        // Don't let a previous PUT pick this up if posting its own message fails.
        let mut queue = lock(wanted);
        queue.push((request.clone(), say));
        if !post() {
            queue.pop();
            return Err("Windows couldn't queue the copy. Try again.".into());
        }
    }
    match hear.recv_timeout(request.deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(())) if Instant::now() >= request.deadline =>
            Err("The copy took too long. It’s on the clipboard. Press Ctrl+V to paste it.".into()),
        Ok(result) => result,
        Err(_) => cancel_restore(wanted, &request),
    }
}

fn cancel_restore(wanted: &Mutex<Vec<Wanted>>, request: &Arc<Restore>) -> Result<(), String> {
    // Even a request already removed from the queue can still be waiting to open.
    if lock(&request.back).take().is_some() {
        lock(wanted).retain(|(other, _)| !Arc::ptr_eq(other, request));
        return Err(RESTORE_TIMEOUT.into());
    }
    // A Windows write already in progress cannot be rolled back. Never send
    // Ctrl+V late or block a subsequent opt-out waiting for that call.
    Err("Windows started the copy but hasn't confirmed it. Check the clipboard before pasting.".into())
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    fn sample() -> Back {
        Back { text: Some("field notes".into()), ..Back::default() }
    }

    #[test]
    fn normal_restore_reports_the_single_write_result() {
        let queue: Mutex<Vec<Wanted>> = Mutex::default();
        std::thread::scope(|scope| {
            let (posted, ready) = channel();
            let wanted = &queue;
            scope.spawn(move || {
                ready.recv().unwrap();
                let (request, say) = lock(wanted).pop().unwrap();
                assert_eq!(request.claim().unwrap(), sample());
                say.send(Ok(())).unwrap();
            });
            assert_eq!(restore(wanted, sample(), Duration::from_secs(5), || posted.send(()).is_ok()), Ok(()));
        });
        assert!(lock(&queue).is_empty());
    }

    #[test]
    fn post_failure_and_timeout_leave_no_late_copy() {
        let wanted = Mutex::new(Vec::new());
        for posted in [false, true] {
            assert!(restore(&wanted, sample(), Duration::ZERO, || posted).is_err());
            assert!(lock(&wanted).is_empty());
        }
    }

    #[test]
    fn cancellation_while_opening_prevents_the_write_and_keeps_other_requests() {
        let pending = || Arc::new(Restore { back: Mutex::new(Some(sample())), deadline: Instant::now() + Duration::from_secs(60) });
        let opening = pending();
        let later = pending();
        let wanted = Mutex::new(vec![(later.clone(), channel().0)]);
        assert_eq!(cancel_restore(&wanted, &opening), Err(RESTORE_TIMEOUT.into()));
        assert!(opening.claim().is_err());
        assert_eq!(lock(&wanted).len(), 1);
        assert_eq!(later.claim().unwrap(), sample());
        assert!(later.claim().is_err());
        assert!(cancel_restore(&wanted, &later).unwrap_err().contains("hasn't confirmed"));
    }

    #[test]
    fn expired_restore_cannot_start_even_before_the_waiter_cancels() {
        let expired = Restore { back: Mutex::new(Some(sample())), deadline: Instant::now() };
        assert!(expired.claim().is_err());
    }
}

pub trait Hears: Send + Sync {
    /// True only after Windows has accepted the subscription.
    fn listening(&self, _ready: bool) {}
    /// Production history needs both source names and the permission from before the read.
    fn keeper(&self) -> Option<&Keeper> {
        None
    }
    fn copied(&self, c: Copied);
    fn skipped(&self, why: Why);
    fn log(&self, line: &str);
    /// His own list of programs whose copies are never kept.
    fn ignore(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Hears that something was copied. Dropping it ends its thread.
pub struct Listener {
    window: isize,
    consent: Arc<Consent>,
    wanted: Arc<Mutex<Vec<Wanted>>>,
    keep: Arc<Mutex<Option<KeepRequest>>>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    /// `inside` is another clipboard than his, for the tests and the self-check.
    pub fn start(to: Arc<dyn Hears>, inside: Option<Station>) -> Result<Listener, String> {
        let (say, hear) = channel();
        let wanted: Arc<Mutex<Vec<Wanted>>> = Arc::default();
        let mine = wanted.clone();
        let keep = Arc::new(Mutex::new(None));
        let request = keep.clone();
        let consent = Arc::new(Consent::default());
        let permission = consent.clone();
        let work = move || {
            let made = inside.map_or(Ok(()), |s| s.enter()).and_then(|_| make().map_err(|e| e.message()));
            match made {
                Ok(window) => {
                    let _ = say.send(Ok(window.0 as isize));
                    run(window, &*to, &mine, &permission, &request);
                }
                Err(e) => {
                    let _ = say.send(Err(e));
                }
            }
        };
        let thread = std::thread::Builder::new().name("clipboard-listen".into()).spawn(work).map_err(|e| e.to_string())?;
        let window = hear.recv().map_err(|_| "its thread ended".to_owned())??;
        Ok(Listener { window, consent, wanted, keep, thread: Some(thread) })
    }

    fn post(&self, what: u32, with: usize) -> bool {
        // SAFETY: Only numeric messages go to this listener's window.
        unsafe { PostMessageW(Some(HWND(self.window as *mut c_void)), what, WPARAM(with), LPARAM(0)) }.is_ok()
    }

    /// Revoke locally even if posting TURN or removing the subscription fails.
    pub fn turn(&self, on: bool) {
        let ticket = self.consent.turn(on);
        self.post(TURN, ticket);
    }

    pub fn keep_firefox(&self, sequence: u32) -> Result<(), String> {
        let (say, hear) = channel();
        {
            let mut pending = lock(&self.keep);
            if pending.is_some() { return Err("A copy is already being checked.".into()) }
            *pending = Some((sequence, say));
            if !self.post(KEEP_FIREFOX, 0) {
                pending.take();
                return Err("Windows couldn't check that copy.".into());
            }
        }
        let done = hear.recv_timeout(Duration::from_secs(3));
        if done.is_err() { lock(&self.keep).take(); }
        done.map_err(|_| "Windows didn't confirm that copy.".to_string())?
    }

    pub fn put(&self, back: Back) -> Result<(), String> {
        restore(&self.wanted, back, Duration::from_secs(5), || self.post(PUT, 0))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.consent.turn(false);
        self.post(END, 0);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn make() -> windows::core::Result<HWND> {
    // A kind of window Windows already has. It's never shown, isn't in any list, and only gets messages.
    unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Desk Control clipboard"), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(GetModuleHandleW(None)?.into()), None) }
}

// A click carries only the sequence shown by that window. Recheck inside OpenClipboard and keep
// every privacy rule except the Firefox guess. A newer copy never inherits an earlier click.
fn recover(window: HWND, to: &dyn Hears, consent: &Consent, ticket: usize, sequence: u32) -> Result<(), String> {
    let k = to.keeper().ok_or(GONE)?;
    let stamp = k.begin().ok_or(GONE)?;
    if sequence == 0 || k.firefox() != sequence || !consent.allows(ticket) { return Err(GONE.into()) }
    let open = Open::new(window).ok_or("The clipboard is busy. Try again.")?;
    // SAFETY: the listener owns the open clipboard and only checks its sequence.
    let same = || unsafe { GetClipboardSequenceNumber() == sequence };
    if !same() { return Err(GONE.into()) }
    let apps = std::cell::OnceCell::new();
    let allowed = || same() && consent.allows(ticket) && k.firefox() == sequence && apps.get().is_some_and(|a| k.allows(stamp, a));
    let board = Real::new(window, open, &allowed);
    let Taken::Keep(copy) = board::read_copy(&board, now(), &to.ignore(), &apps, &allowed, true) else {
        return Err("That copy is gone or marked private.".into());
    };
    if !allowed() { return Err(GONE.into()) }
    drop(board);
    k.offer(stamp, 0);
    k.enqueue(copy, stamp, apps.into_inner().unwrap_or_default());
    Ok(())
}

fn run(window: HWND, to: &dyn Hears, wanted: &Mutex<Vec<Wanted>>, consent: &Consent, keep: &Mutex<Option<KeepRequest>>) {
    let (mut registered, mut ticket, mut last) = (false, 0, 0);
    let mut m = MSG::default();
    while unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {
        match m.message {
            WM_CLIPBOARDUPDATE if registered && consent.allows(ticket) => {
                // Several copies can be one change by the time it's looked at.
                let n = unsafe { GetClipboardSequenceNumber() };
                if n == last && n != 0 {
                    continue;
                }
                // Clear also cancels a read waiting for another program to let go.
                let keeper = to.keeper();
                let Some(stamp) = keeper.map_or(Some(Default::default()), |k| k.begin_update(Some(m.time))) else { continue };
                if let Some(k) = keeper { k.offer(stamp, 0); }
                let Some(open) = Open::new(window) else {
                    to.log("clipboard: FAILED to open it for half a second, so one copy was missed");
                    continue;
                };
                let apps = std::cell::OnceCell::new();
                let allowed = || consent.allows(ticket) && keeper.is_none_or(|k| apps.get().is_some_and(|a| k.allows(stamp, a)));
                let board = Real::new(window, open, &allowed);
                let Some(copy) = consent.read(ticket, || board::take_checked(&board, now(), &to.ignore(), &apps, &allowed)) else {
                    continue;
                };
                last = board.sequence();
                drop(board);
                match copy {
                    Taken::Keep(c) => match (keeper, apps.into_inner()) {
                        (Some(k), Some(apps)) => k.enqueue(c, stamp, apps),
                        (None, _) => to.copied(c),
                        _ => {}
                    },
                    Taken::Skip(Why::Firefox) => {
                        if let Some(k) = keeper { k.offer(stamp, last); }
                        else { to.skipped(Why::Firefox); }
                    }
                    Taken::Skip(why) => to.skipped(why),
                    Taken::Nothing => {}
                }
            }
            KEEP_FIREFOX => {
                let pending = lock(keep).take();
                if let Some((sequence, reply)) = pending {
                    let result = recover(window, to, consent, ticket, sequence);
                    let _ = reply.send(result);
                }
            }
            TURN => {
                ticket = m.wParam.0;
                let want = consent.allows(ticket);
                if want != registered {
                    let went = unsafe { if want { AddClipboardFormatListener(window) } else { RemoveClipboardFormatListener(window) } };
                    match went {
                        Ok(()) => registered = want,
                        Err(e) => to.log(&format!("clipboard: FAILED to turn {}: {}", if want { "on" } else { "off" }, e.message())),
                    }
                }
                to.listening(registered && want);
            }
            PUT => {
                let requests = std::mem::take(&mut *lock(wanted));
                for (request, say) in requests {
                    let _ = say.send(put(window, &request));
                }
            }
            END => {
                let _ = unsafe { DestroyWindow(window) };
                break;
            }
            _ => {
                unsafe { DispatchMessageW(&m) };
            }
        }
    }
}

// ---------- pasting

/// The window he was in, to go back to.
pub fn in_front() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

/// Go back to the window he came from and press Ctrl+V there. Only ever because he pressed Enter on something.
pub fn paste_into(window: isize) -> Result<(), String> {
    let window = HWND(window as *mut c_void);
    unsafe {
        if window.is_invalid() || !IsWindow(Some(window)).as_bool() {
            return Err("The original window closed. Your copy is on the clipboard. Press Ctrl+V where you want to paste it.".into());
        }
        if above_us(window) {
            return Err("Windows won’t let Rocker paste into an app running as administrator. Your copy is on the clipboard. Press Ctrl+V there.".into());
        }
        let _ = SetForegroundWindow(window);
        let end = Instant::now() + Duration::from_millis(500);
        while GetForegroundWindow() != window {
            if Instant::now() > end {
                return Err("Windows couldn’t return to the original window. Your copy is on the clipboard. Switch back and press Ctrl+V.".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // Never lift a physical key. Give the shortcut that opened history time to end.
        let end = Instant::now() + Duration::from_millis(500);
        let keys = loop {
            let next = paste_keys(|k| GetAsyncKeyState(k.0 as i32) < 0);
            if GetForegroundWindow() != window {
                return Err("The window changed. Press Ctrl+V where you want to paste.".into());
            }
            if let Some(keys) = next { break keys }
            if Instant::now() >= end {
                return Err("Release the shortcut keys, then press Ctrl+V to paste.".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        if SendInput(&keys, size_of::<INPUT>() as i32) as usize != keys.len() {
            return Err("Rocker couldn’t paste. Your copy is on the clipboard. Press Ctrl+V to paste it.".into());
        }
    }
    Ok(())
}

fn paste_keys(held: impl Fn(VIRTUAL_KEY) -> bool) -> Option<Vec<INPUT>> {
    if [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_V].into_iter().any(&held) { return None }
    let ctrl = held(VK_CONTROL);
    let mut keys = Vec::with_capacity(4);
    if !ctrl { keys.push(key(VK_CONTROL, false)) }
    keys.extend([key(VK_V, false), key(VK_V, true)]);
    if !ctrl { keys.push(key(VK_CONTROL, true)) }
    Some(keys)
}

fn key(k: VIRTUAL_KEY, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(k.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let ki = KEYBDINPUT { wVk: k, wScan: scan, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

/// Whether a window's program runs as administrator and we don't. Windows drops the keys then, and doesn't say so.
fn above_us(window: HWND) -> bool {
    let raised = |process: HANDLE| unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let token = Handle(token);
        let (mut up, mut n) = (TOKEN_ELEVATION::default(), 0);
        GetTokenInformation(token.0, TokenElevation, Some(std::ptr::from_mut(&mut up).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut n).ok()?;
        Some(up.TokenIsElevated != 0)
    };
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let theirs = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok().map(Handle).and_then(|p| raised(p.0));
        // Not being allowed to ask is the usual answer for one.
        theirs.unwrap_or(true) && !raised(GetCurrentProcess()).unwrap_or(false)
    }
}

// ---------- another clipboard

/// A window station of our own, which Windows gives its own clipboard. The tests and the self-check use the real
/// calls in here, and his clipboard is out of reach.
#[derive(Clone, Copy)]
pub struct Station(isize);

impl Station {
    /// Moves this whole program into it, so it's only for programs that do nothing else. There's no way back. It waits for
    /// its turn, and keeps it until the program ends.
    pub fn new() -> Result<Station, String> {
        only_one()?;
        Station::beside()
    }

    /// The same without a turn, for a stand-in tray, which only listens. Its window waits for this, and it can run for minutes.
    pub fn beside() -> Result<Station, String> {
        let say = |e: windows::core::Error| e.message();
        unsafe {
            let made = CreateWindowStationW(PCWSTR::null(), 0, WINSTA_ALL_ACCESS as u32, None).map_err(say)?;
            SetProcessWindowStation(made).map_err(say)?;
            away()?;
            let desk = CreateDesktopW(w!("Clips"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).map_err(say)?;
            let s = Station(desk.0 as isize);
            s.enter()?;
            Ok(s)
        }
    }

    fn enter(&self) -> Result<(), String> {
        away()?;
        unsafe { SetThreadDesktop(HDESK(self.0 as *mut c_void)) }.map_err(|e| e.message())
    }

    /// Copy something here, as another program would. Names go to what's under them.
    pub fn copy(&self, all: &[(&str, &[u8])]) -> Result<(), String> {
        self.opened(|_| {
            unsafe { EmptyClipboard() }.map_err(|e| e.message())?;
            all.iter().try_for_each(|(name, bytes)| place(format_of(name), bytes)).map_err(|e| e.message())
        })?
    }

    /// What's under this name now.
    pub fn look(&self, name: &str) -> Option<Vec<u8>> {
        let format = format_of(name);
        self.opened(|open| if there(format) { open.bytes(format) } else { None }).ok()?
    }

    fn opened<T>(&self, job: impl FnOnce(&Open) -> T) -> Result<T, String> {
        away()?;
        let window = make().map_err(|e| e.message())?;
        let done = Open::new(window).map(|open| job(&open)).ok_or_else(|| "it's in use".to_owned());
        let _ = unsafe { DestroyWindow(window) };
        done
    }
}

fn format_of(name: &str) -> u32 {
    match name {
        "text" => CF_UNICODETEXT.0 as u32,
        "files" => CF_HDROP.0 as u32,
        "picture" => CF_DIB.0 as u32,
        name => number_of(name),
    }
}

/// Windows names a station without a name after the sign-in, so every program that asks for one gets the same one, and the
/// same clipboard. Two at once hear each other's copies. So wait until this program is the only one with a turn, which ends
/// when the program does.
fn only_one() -> Result<(), String> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        // SAFETY: a constant name, and nothing is owned. The handle is kept on purpose, as the station's is.
        let turn = unsafe { CreateMutexW(None, false, w!("Local\\Rocker private clipboard")) }.map_err(|e| e.message())?;
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        // SAFETY: the handle made just above, which nothing else has.
        let _ = unsafe { CloseHandle(turn) };
        if Instant::now() > end {
            return Err("another check is still using the private clipboard".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Fails unless this is somewhere his clipboard isn't.
fn away() -> Result<(), String> {
    let (mut name, mut n) = ([0u16; 128], 0);
    unsafe {
        let here = GetProcessWindowStation().map_err(|e| e.message())?;
        GetUserObjectInformationW(HANDLE(here.0), UOI_NAME, Some(name.as_mut_ptr().cast()), 256, Some(&mut n)).map_err(|e| e.message())?;
    }
    let name = String::from_utf16_lossy(&name[..(n as usize / 2).saturating_sub(1)]);
    if name.is_empty() || name.eq_ignore_ascii_case("WinSta0") { Err(format!("this is still his own clipboard ({name})")) } else { Ok(()) }
}

#[cfg(test)]
mod firefox_tests {
    use super::*;
    use crate::{Clipboard, Host};

    #[test]
    fn paste_only_releases_keys_it_pressed() {
        for ctrl in [false, true] {
            let held = |key| ctrl && key == VK_CONTROL;
            for key in [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_V] {
                assert!(paste_keys(|k| k == key || held(k)).is_none());
            }
            let keys = paste_keys(held).unwrap();
            let events: Vec<_> = keys.iter().map(|e| {
                // SAFETY: key() constructs only keyboard events. Nothing is sent.
                let data = unsafe { e.Anonymous.ki };
                (data.wVk.0, data.dwFlags.contains(KEYEVENTF_KEYUP))
            }).collect();
            let expected = [(VK_CONTROL.0, false), (VK_V.0, false), (VK_V.0, true), (VK_CONTROL.0, true)];
            assert_eq!(events, if ctrl { &expected[1..3] } else { &expected[..] });
        }
    }

    #[derive(Default)]
    struct Quiet(Mutex<Vec<String>>);
    impl Host for Quiet {
        fn log(&self, line: &str) { lock(&self.0).push(line.into()); }
    }

    #[test]
    fn private_station() {
        // Changing the window station is process-wide. Never do that in the test runner.
        if std::env::var_os("ROCKER_TEST_FIREFOX_CHILD").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "win::firefox_tests::private_station", "--nocapture"])
                .env("ROCKER_TEST_FIREFOX_CHILD", "1").status().unwrap();
            assert!(status.success());
            return;
        }
        let station = Station::new().unwrap();
        // A second copy during text processing must succeed immediately. Its HTML
        // must never be attached to the earlier text, nor marked as already read.
        station.copy(&[("text", &as_text("first"))]).unwrap();
        let window = make().unwrap();
        let board = Real::new(window, Open::new(window).unwrap(), &|| true);
        assert_eq!(board.text().as_deref(), Some("first"));
        let before = board.sequence();
        assert_ne!(before, 0);
        assert!(unsafe { GetOpenClipboardWindow() }.is_err());
        station.copy(&[("text", &as_text("second")), (HTML, b"<p>second</p>")]).unwrap();
        assert_eq!(board.rich(), [None, None]);
        assert_eq!(board.sequence(), before);
        assert_ne!(unsafe { GetClipboardSequenceNumber() }, before);
        drop(board);
        unsafe { DestroyWindow(window) }.unwrap();
        let home = std::env::temp_dir().join(format!("rocker-firefox-{}", std::process::id()));
        std::fs::create_dir(&home).unwrap();
        let host = Arc::new(Quiet::default());
        let clips = Clipboard::start_in(&home, host.clone(), Some(station));
        clips.turn(true);
        let core = clips.core();
        let k = &core.keeper;
        let until = |test: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(3);
            while !test() {
                assert!(Instant::now() < end, "listener timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        until(&|| clips.ready());
        let write = |text: &str, html: bool| {
            let bytes = as_text(text);
            let mut all = vec![("text", bytes.as_slice()), ("Rocker test Firefox", &[1][..])];
            if html { all.push(("HTML Format", b"<p>three ordinary words</p>")); }
            station.copy(&all).unwrap();
            core.doer.keep_firefox(0).unwrap_err(); // let earlier messages finish
            k.finish();
        };
        // The six original misses, then six additional synthetic examples.
        let passwords = ["Summer2026!", "hunter2", "MyDog2019", "fluffybunny", "correct horse battery staple",
            "correct-horse-battery-staple", "SunsetOak", "orchid19", "river9 boat2 pine6", "Harbour72", "bigBlueSky", "maple-soup"];
        for word in passwords { write(word, false); }
        assert!(k.read().unwrap().is_empty());
        assert!(lock(&host.0).is_empty());
        write("three ordinary words", false);
        until(&|| k.firefox() != 0);
        let stale = k.firefox();
        write("second", false);
        until(&|| k.firefox() != 0 && k.firefox() != stale);
        assert_eq!(core.doer.keep_firefox(stale).unwrap_err(), GONE);
        assert!(k.read().unwrap().is_empty());
        let current = k.firefox();
        core.doer.keep_firefox(current).unwrap();
        k.finish();
        assert_eq!(k.read().unwrap()[0].2.text, "second");
        assert!(core.doer.keep_firefox(current).is_err());
        write("three ordinary words", true);
        for text in ["https://example.org", "person@example.org", r"C:\Apps\Notes.exe", "first\nsecond", "cargo build --release"] {
            write(text, false);
        }
        until(&|| k.read().unwrap().len() == 7);
        write("oneword", false);
        until(&|| k.firefox() != 0);
        let before_clear = k.firefox();
        k.wipe().unwrap();
        assert!(core.doer.keep_firefox(before_clear).is_err());
        core.doer.stop();
        k.stop();
        std::fs::remove_dir_all(&home).unwrap();
        println!("12 fabricated passwords skipped, 7 ordinary copies kept, stale and repeated clicks rejected");
    }
}
