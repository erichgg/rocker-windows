//! Win+V belongs to the running tray alone. Explorer keeps its binding, including during sign-in and after a crash.
//! The preference lives in Rocker's folder. The undo record lives with the Windows user, independent of that folder.

use std::cell::{Cell, OnceCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::error::{Error, Result};
use crate::fake;
use crate::pc::read::wide;

const HISTORY: (&str, &str) = (r"Software\Microsoft\Clipboard", "EnableClipboardHistory");
const BEFORE: (&str, &str) = (r"Software\Rocker", "WinVBefore");
const SWITCH: &str = "win-v.on";

enum Values {
    Registry(String),
    File(PathBuf),
}

pub struct WinV {
    values: Values,
    switch: PathBuf,
}

impl WinV {
    pub fn new(home: &Path) -> Self {
        let values = match fake::folder() {
            Some(folder) => Values::File(folder.join("win-v-values.json")),
            None => Values::Registry(String::new()),
        };
        Self { values, switch: home.join(SWITCH) }
    }

    pub fn on(&self) -> bool {
        self.switch.is_file()
    }

    pub fn choose(&self, on: bool) -> Result<()> {
        let done = if on { fs::write(&self.switch, []) } else { fs::remove_file(&self.switch) };
        match done {
            Err(e) if !on && e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::Settings(format!("couldn't save the Win+V setting: {e}"))),
            Ok(()) => Ok(()),
        }
    }

    // Only the tray calls this, after both the listener and the shortcut have started.
    // Before = 0 means absent. An existing 0 needs no change and no undo record.
    pub fn pause_windows(&self) -> Result<()> {
        let history = self.get(HISTORY)?;
        if history == Some(0) { return Ok(()) }
        if !matches!(history, None | Some(1)) {
            return Err(Error::Refused("unrecognised Windows clipboard history setting".into()));
        }
        match self.get(BEFORE)? {
            None => self.set(BEFORE, Some(history.unwrap_or(0)))?,
            Some(0 | 1) => {}
            _ => return Err(Error::Refused("unrecognised Win+V backup".into())),
        }
        self.set(HISTORY, Some(0))
    }

    // Remove the record last. An interrupted restore can be repeated, even without the switch file.
    pub fn restore(&self) -> Result<()> {
        let Some(before) = self.get(BEFORE)? else { return Ok(()) };
        if before > 1 { return Err(Error::Refused("unrecognised Win+V backup".into())) }
        if self.get(HISTORY)? == Some(0) {
            self.set(HISTORY, (before == 1).then_some(1))?;
        }
        self.set(BEFORE, None)
    }

    fn get(&self, (key, name): (&str, &str)) -> Result<Option<u32>> {
        match &self.values {
            Values::File(file) => Ok(made(file)?.get(name).copied()),
            Values::Registry(root) => {
                let (key, name) = (wide(&format!("{root}{key}")), wide(name));
                let (mut value, mut size) = (0u32, 4u32);
                // SAFETY: the names end in zero. Both buffers live through this call.
                let code = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, null_mut(), (&raw mut value).cast(), &mut size) };
                match code {
                    0 => Ok(Some(value)),
                    ERROR_FILE_NOT_FOUND => Ok(None),
                    code => Err(Error::Windows { what: "reading the clipboard history setting", code }),
                }
            }
        }
    }

    fn set(&self, pair: (&str, &str), to: Option<u32>) -> Result<()> {
        let (key, name) = pair;
        match &self.values {
            Values::File(file) => {
                let mut all = made(file)?;
                if let Some(n) = to { all.insert(name.into(), n); } else { all.remove(name); }
                fs::write(file, serde_json::to_string(&all).expect("plain values")).map_err(|e| Error::Settings(e.to_string()))?;
            }
            Values::Registry(root) => {
                let (key, name) = (wide(&format!("{root}{key}")), wide(name));
                // SAFETY: the names end in zero and the data is one live DWORD.
                let code = unsafe {
                    match to {
                        Some(n) => RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_DWORD, (&raw const n).cast(), 4),
                        None => RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()),
                    }
                };
                if code != 0 && !(code == ERROR_FILE_NOT_FOUND && to.is_none()) {
                    return Err(Error::Windows { what: "changing the clipboard history setting", code });
                }
            }
        }
        if self.get(pair)? != to { return Err(Error::Refused("Windows didn't keep the clipboard history setting".into())) }
        Ok(())
    }
}

fn made(file: &Path) -> Result<std::collections::BTreeMap<String, u32>> {
    match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| Error::Settings(e.to_string())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(Error::Settings(e.to_string())),
    }
}

pub const CLIPS: u8 = 1;
pub const START: u8 = 2;

/// Compare only the shortcuts. Never read typed text, keep typed keys or log them.
/// The one bit pairs the swallowed V with its repeats and release, even if Win comes up first.
#[derive(Default)]
pub struct Chord {
    v: Cell<bool>,
    /// When V last went down or came up, on Windows' clock for keys.
    v_at: Cell<u32>,
    // Zero after any other key. A repeat must never turn a chord back into a tap.
    tap: Cell<u16>,
}

/// No keyboard repeats a held key slower than this. Two seconds is the longest that Windows allows, with Filter Keys.
const REPEAT_MS: u32 = 2_100;

impl Chord {
    /// Call this with every key, before `route`. V's release can go missing: Windows keeps it to itself when it locks, or asks for
    /// a yes, while V is held. So V going down this long after the last one is a new press and not a repeat.
    #[inline]
    pub fn at(&self, vk: u32, flags: u32, time: u32) {
        if vk != VK_V as u32 || flags & LLKHF_INJECTED != 0 { return }
        if time.wrapping_sub(self.v_at.replace(time)) > REPEAT_MS && flags & LLKHF_UP == 0 { self.v.set(false); }
    }

    #[inline]
    pub fn route(&self, enabled: u8, vk: u32, flags: u32, held: impl Fn(u16) -> bool, open: impl FnOnce(u16) -> bool) -> bool {
        let key = vk as u16;
        if flags & LLKHF_INJECTED != 0 {
            self.tap.set(0);
            return false;
        }
        if matches!(key, VK_LWIN | VK_RWIN) && enabled & START != 0 {
            if flags & LLKHF_UP != 0 {
                return self.tap.replace(0) == key && open(key);
            }
            if held(key) { return false }
            let other = if key == VK_LWIN { VK_RWIN } else { VK_LWIN };
            let alone = flags & LLKHF_ALTDOWN == 0 && ![other, VK_CONTROL, VK_MENU, VK_SHIFT].into_iter().any(held);
            self.tap.set(if alone { key } else { 0 });
            return false;
        }
        self.tap.set(0);
        (enabled & CLIPS != 0 || self.v.get()) && self.handle(vk, flags, held, || open(VK_V))
    }

    #[inline]
    fn handle(&self, vk: u32, flags: u32, held: impl Fn(u16) -> bool, open: impl FnOnce() -> bool) -> bool {
        if vk != VK_V as u32 || flags & LLKHF_INJECTED != 0 { return false }
        // A missing Win+V release must never turn the next Ctrl+V into a repeat.
        // Hand both halves back, including when the shortcut was disabled mid-press.
        if held(VK_CONTROL) {
            self.v.set(false);
            return false
        }
        if flags & LLKHF_UP != 0 { return self.v.replace(false) }
        if self.v.get() { return true }
        if flags & LLKHF_ALTDOWN != 0 || !(held(VK_LWIN) || held(VK_RWIN))
            || held(VK_SHIFT) || held(VK_MENU) || held(VK_V) || !open() {
            return false;
        }
        self.v.set(true);
        true
    }
}

/// When the tray last said it was working. The hook has a thread of its own, so it would go on taking the keys from a tray that
/// had stopped answering, and they'd do nothing at all.
static BEAT: AtomicU64 = AtomicU64::new(0);
static START_BEAT: AtomicU64 = AtomicU64::new(0);
const SILENT_MS: u64 = 3000;

/// Milliseconds since Windows started, without the time the PC slept. With that time in it, every tray had been silent for hours
/// when the PC woke, and the first Windows key or Win+V went to Windows' own.
#[inline]
fn awake_ms() -> u64 {
    let mut time = 0;
    // SAFETY: it only writes the one number.
    unsafe { QueryUnbiasedInterruptTime(&mut time) };
    time / 10_000
}

/// The tray says this from its own message loop, once a second while it has either shortcut.
pub fn beat() {
    BEAT.store(awake_ms(), Ordering::Release);
}

/// Called only on Start's window thread, never by the tray or the hook.
pub fn start_beat() {
    START_BEAT.store(awake_ms(), Ordering::Release);
}

fn answering(last: u64, now: u64) -> bool {
    last != 0 && now.saturating_sub(last) < SILENT_MS
}

#[inline]
fn available(flags: u8, tray: u64, start: u64, now: u64) -> u8 {
    if !answering(tray, now) { return 0; }
    if answering(start, now) { flags } else { flags & !START }
}

/// No work is sent to either window from the hook to check readiness.
#[inline]
pub fn live_shortcuts(flags: u8) -> u8 {
    available(flags, BEAT.load(Ordering::Acquire), START_BEAT.load(Ordering::Acquire), awake_ms())
}

thread_local! {
    static TRAY: Cell<(HWND, u32, u32)> = const { Cell::new((null_mut(), 0, 0)) };
    static ENABLED: OnceCell<Arc<AtomicU8>> = const { OnceCell::new() };
    static CHORD: Chord = const { Chord { v: Cell::new(false), v_at: Cell::new(0), tap: Cell::new(0) } };
}

// Like PowerToys Keyboard Manager, mask a lone Win tap with an unassigned key pair.
// If Windows rejects the mask, pass the original event along, including the physical release.
#[cfg(test)]
fn show(_: u16) -> bool { false }

fn start_mask() -> [INPUT; 2] {
    [0, KEYEVENTF_KEYUP].map(|dw| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0xff, dwFlags: dw, ..Default::default() } },
    })
}

// A bare tap is only known at release. Queue the mask and the matching release together before
// consuming the original. For Win+V the real Windows key press and release both pass unmodified.
fn tap_release(key: u16) -> [INPUT; 3] {
    let [down, up] = start_mask();
    let release = KEYBDINPUT { wVk: key, dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP, ..Default::default() };
    [down, up, INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: release } }]
}

#[cfg(not(test))]
fn show(key: u16) -> bool {
    let (window, clips, start) = TRAY.get();
    let send = |keys: &[INPUT]| {
        // SAFETY: the entire array is live until SendInput returns.
        unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) == keys.len() as u32 }
    };
    let message = if key == VK_V {
        if !send(&start_mask()) { return false }
        clips
    } else {
        if !send(&tap_release(key)) { return false }
        start
    };
    // SAFETY: a message with no pointers, to the tray which started this thread.
    unsafe { PostMessageW(window, message, 0, 0) != 0 }
}

unsafe extern "system" fn shortcut(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION the system supplies this structure for the duration of the callback.
        let key = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        // SAFETY: only ask about keys already down before this event. No text translation.
        let held = |vk| unsafe { GetAsyncKeyState(i32::from(vk)) < 0 };
        let flags = ENABLED.with(|f| f.get().map_or(0, |f| f.load(Ordering::Acquire)));
        let enabled = live_shortcuts(flags);
        let ours = CHORD.with(|c| {
            c.at(key.vkCode, key.flags, key.time);
            c.route(enabled, key.vkCode, key.flags, held, show)
        });
        if ours { return 1 }
    }
    // SAFETY: pass the original arguments along unchanged.
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

fn install_hook() -> HHOOK {
    // SAFETY: this module and callback live for the whole process and the hook belongs to the calling thread.
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(shortcut), GetModuleHandleW(null()), 0) }
}

/// A dedicated message loop. It does no tray work and never waits on the tray.
pub struct Hook {
    enabled: Arc<AtomicU8>,
    id: u32,
    worker: Option<thread::JoinHandle<()>>,
}

impl Hook {
    pub fn start(window: HWND, clips: u32, start: u32, flags: u8) -> Result<Self> {
        beat();
        let enabled = Arc::new(AtomicU8::new(flags));
        let live = enabled.clone();
        let window = window as isize;
        let (send, recv) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("Win+V".into()).spawn(move || {
            TRAY.set((window as HWND, clips, start));
            ENABLED.with(|f| drop(f.set(live)));
            // SAFETY: this thread owns the queue, timer and hooks. All are released on thread exit.
            unsafe {
                let mut msg = MSG::default();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                let timer = SetTimer(null_mut(), 0, 15_000, None);
                if timer == 0 { return }
                let mut hook = install_hook();
                if hook.is_null() {
                    let _ = send.send(Err(Error::Windows { what: "taking Win+V", code: GetLastError() }));
                    return;
                }
                if send.send(Ok(GetCurrentThreadId())).is_ok() {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        // Windows can silently remove a timed-out hook. Renew it even without a notification.
                        if msg.message == WM_TIMER && msg.wParam == timer {
                            if (1..=254).any(|key| GetAsyncKeyState(key) < 0) { continue }
                            let next = install_hook();
                            if next.is_null() { break }
                            if UnhookWindowsHookEx(hook) == 0 {
                                // The old hook may have missed V up when Windows removed it.
                                CHORD.with(|c| { c.v.set(false); c.tap.set(0); });
                            }
                            hook = next;
                        }
                    }
                }
                UnhookWindowsHookEx(hook);
                KillTimer(null_mut(), timer);
            }
        }).map_err(|e| Error::Settings(e.to_string()))?;
        let id = recv.recv_timeout(Duration::from_secs(2)).map_err(|_| Error::Refused("Win+V didn't start".into()))??;
        Ok(Self { enabled, id, worker: Some(worker) })
    }

    pub fn enable(&self, flags: u8) {
        self.enabled.store(flags, Ordering::Release);
    }

    pub fn alive(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.enable(0);
        // SAFETY: the thread has created its queue before sending its ID. No data pointers cross threads.
        if self.alive() && unsafe { PostThreadMessageW(self.id, WM_QUIT, 0, 0) } != 0
            && let Some(worker) = self.worker.take() {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
            // SAFETY: the worker owns this handle through the wait. If it
            // can't finish promptly its flags are already disabled.
            if unsafe { WaitForSingleObject(worker.as_raw_handle(), 250) } == WAIT_OBJECT_0 {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::StationsAndDesktops::*;

    #[test]
    fn restore_after_a_crash_with_or_without_the_preference() {
        let id = format!(r"Software\Rocker test {} WinV", std::process::id());
        let choice = WinV {
            values: Values::Registry(format!("{id}\\")),
            switch: std::env::temp_dir().join(format!("rocker-win-v-{}.on", std::process::id())),
        };
        for value in [Some(1), None, Some(0)] {
            choice.set(HISTORY, value).unwrap();
            choice.choose(true).unwrap();
            assert_eq!(choice.get(HISTORY).unwrap(), value);
            choice.pause_windows().unwrap();
            choice.pause_windows().unwrap();
            assert_eq!(choice.get(HISTORY).unwrap(), Some(0));
            choice.choose(false).unwrap();
            choice.restore().unwrap();
            choice.restore().unwrap();
            assert_eq!(choice.get(HISTORY).unwrap(), value);
            assert_eq!(choice.get(BEFORE).unwrap(), None);
        }
        choice.set(BEFORE, Some(1)).unwrap();
        choice.set(HISTORY, Some(1)).unwrap();
        choice.restore().unwrap(); // interrupted immediately after making the note
        assert_eq!(choice.get(HISTORY).unwrap(), Some(1));
        choice.set(BEFORE, Some(9)).unwrap();
        assert!(choice.pause_windows().is_err() && choice.restore().is_err());
        assert_eq!(choice.get(HISTORY).unwrap(), Some(1));
        // SAFETY: only the test's own subtree, never the real clipboard key.
        assert_eq!(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&id).as_ptr()) }, 0);
    }

    #[test]
    fn only_plain_win_v_once_until_release() {
        for (event, flags) in start_mask().into_iter().zip([0, KEYEVENTF_KEYUP]) {
            assert_eq!(event.r#type, INPUT_KEYBOARD);
            // SAFETY: start_mask always fills the keyboard member.
            let key = unsafe { event.Anonymous.ki };
            assert_eq!((key.wVk, key.dwFlags), (0xff, flags));
        }
        for win in [VK_LWIN, VK_RWIN] {
            let c = Chord::default();
            let held = |k| k == win;
            for other in [VK_SHIFT, VK_CONTROL, VK_MENU, VK_V] {
                assert!(!c.handle(86, 0, |k| held(k) || k == other, || panic!()));
            }
            for vk in (0..256).filter(|k| *k != 86) {
                assert!(!c.handle(vk, 0, held, || panic!()));
            }
            assert!(!c.handle(86, LLKHF_INJECTED, held, || panic!()));
            assert!(!c.handle(86, 0, held, || false));
            assert!(c.handle(86, 0, held, || true));
            assert!(c.handle(86, 0, held, || panic!()));
            assert!(!c.handle(win as u32, LLKHF_UP, held, || panic!()));
            assert!(c.handle(86, LLKHF_UP, |_| false, || panic!()));
            assert!(!c.handle(86, 0, |_| false, || panic!()));
            assert!(!c.handle(86, LLKHF_UP, |_| false, || panic!()));
        }
    }

    #[test]
    fn a_tray_that_stopped_answering_gives_the_keys_back() {
        assert!(answering(5000, 5000) && answering(5000, 5000 + SILENT_MS - 1));
        assert!(!answering(5000, 5000 + SILENT_MS) && !answering(0, 5000));
        // Two beats can be read in the other order. That isn't silence.
        assert!(answering(5001, 5000));
        let c = Chord::default();
        let win = |k| k == VK_LWIN;
        assert!(c.route(CLIPS, VK_V as u32, 0, win, |_| true));
        // It went quiet while V was down: the repeat and the release go with the press, and the next press is Windows'.
        assert!(c.route(0, VK_V as u32, 0, win, |_| panic!()));
        assert!(c.route(0, VK_V as u32, LLKHF_UP, win, |_| panic!()));
        assert!(!c.route(0, VK_V as u32, 0, win, |_| panic!()));
        assert!(!c.route(0, VK_LWIN as u32, 0, |_| false, |_| panic!()));
        assert!(!c.route(0, VK_LWIN as u32, LLKHF_UP, win, |_| panic!()));
    }

    #[test]
    fn ordinary_copy_and_paste_survive_a_missing_win_v_release() {
        for enabled in [0, START, CLIPS, START | CLIPS] {
            for win in [VK_LWIN, VK_RWIN] {
                let c = Chord::default();
                c.at(VK_V as u32, 0, 100);
                assert!(c.route(CLIPS, VK_V as u32, 0, |k| k == win, |_| true));
                for key in [VK_C, VK_V, VK_V] {
                    for flags in [0, LLKHF_UP] {
                        c.at(key as u32, flags, 125);
                        assert!(!c.route(enabled, key as u32, flags, |k| k == VK_CONTROL, |_| panic!()));
                    }
                }
                assert!(!c.route(enabled, VK_V as u32, 0, |_| false, |_| panic!()));
                assert!(c.route(CLIPS, VK_V as u32, 0, |k| k == win, |_| true));
                assert!(c.route(CLIPS, VK_V as u32, LLKHF_UP, |_| false, |_| panic!()));
            }
        }
    }

    #[test]
    fn v_works_again_after_a_lock_took_its_release() {
        let press = |c: &Chord, up: u32, at: u32, opened: &Cell<u32>| {
            c.at(VK_V as u32, up, at);
            c.route(CLIPS, VK_V as u32, up, |k| k == VK_LWIN, |_| { opened.set(opened.get() + 1); true })
        };
        // The second start is close to where Windows' clock for keys begins again.
        for start in [5_000, u32::MAX - 700] {
            let (c, opened) = (Chord::default(), Cell::new(0));
            let at = |ms: u32| start.wrapping_add(ms);
            // Held for four seconds, with the longest wait there is before the first repeat. It opens once.
            for ms in [0, 2_000, 2_500, 3_000, 3_500, 4_000] {
                assert!(press(&c, 0, at(ms), &opened));
            }
            assert_eq!(opened.get(), 1);
            // Windows locks and keeps the release. He signs in and presses it again.
            assert!(press(&c, 0, at(9_000), &opened));
            assert_eq!(opened.get(), 2, "the first press after the lock was swallowed");
            assert!(press(&c, LLKHF_UP, at(9_080), &opened));
            // And a plain V is just a letter, even when it's the first after a lock.
            assert!(press(&c, 0, at(9_500), &opened));
            c.at(VK_V as u32, 0, at(20_000));
            assert!(!c.route(CLIPS, VK_V as u32, 0, |_| false, |_| panic!()));
        }
    }

    #[test]
    fn the_clock_for_beats_goes_on_while_the_pc_is_awake() {
        let before = awake_ms();
        thread::sleep(Duration::from_millis(60));
        let gone = awake_ms() - before;
        assert!(before > 0 && (40..10_000).contains(&gone), "{gone} ms");
    }

    #[test]
    fn stale_start_passes_win_through_but_still_opens_the_clipboard() {
        let both = CLIPS | START;
        assert_eq!(available(both, 1000, 1000, 3999), both);
        assert_eq!(available(both, 1000, 4000, 4000), 0);
        assert_eq!(available(both, 1000, 0, 1001), CLIPS);
        let stale = available(both, 4000, 1000, 4000);
        assert_eq!(stale, CLIPS);
        let c = Chord::default();
        let win = |key| key == VK_LWIN;
        // Start can stop answering between the press and release.
        assert!(!c.route(both, VK_LWIN as u32, 0, |_| false, |_| panic!()));
        assert!(!c.route(stale, VK_LWIN as u32, LLKHF_UP, win, |_| panic!()));
        assert!(!c.route(stale, VK_LWIN as u32, 0, |_| false, |_| panic!()));
        assert!(c.route(stale, VK_V as u32, 0, win, |key| key == VK_V));
        assert!(c.route(stale, VK_V as u32, LLKHF_UP, win, |_| panic!()));
        assert!(!c.route(stale, VK_LWIN as u32, LLKHF_UP, win, |_| panic!()));
    }

    #[test]
    fn bare_win_only_when_start_is_ready_and_no_chord_was_used() {
        for win in [VK_LWIN, VK_RWIN] {
            let c = Chord::default();
            let down = |flags| c.route(flags, win as u32, 0, |_| false, |_| panic!());
            let up = |flags| c.route(flags, win as u32, LLKHF_UP, |k| k == win, |k| k == win);
            assert!(!down(CLIPS) && !up(CLIPS));
            assert!(!down(START) && up(START));
            assert!(!down(START) && !up(CLIPS));
            assert!(!down(START) && !c.route(START, win as u32, LLKHF_UP, |_| true, |_| false));
            for other in [VK_SHIFT, VK_CONTROL, VK_MENU] {
                assert!(!c.route(START, win as u32, 0, |k| k == other, |_| panic!()));
                assert!(!up(START));
            }
            for vk in (1..255).filter(|&k| k != win as u32) {
                assert!(!down(START));
                assert!(!c.route(START, vk, 0, |k| k == win, |_| panic!()));
                assert!(!c.route(START, win as u32, 0, |k| k == win, |_| panic!()));
                assert!(!up(START));
            }
            assert!(!down(START | CLIPS));
            assert!(c.route(START | CLIPS, VK_V as u32, 0, |k| k == win, |k| k == VK_V));
            assert!(!up(START | CLIPS));
            // SAFETY: tap_release fills the keyboard member of all three inputs.
            let release = unsafe { tap_release(win)[2].Anonymous.ki };
            assert_eq!((release.wVk, release.dwFlags), (win, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP));
        }
    }

    #[test]
    fn stand_in_keys_and_renewal_on_a_hidden_desktop() {
        use std::hint::black_box;
        use std::time::Instant;
        thread::spawn(|| {
            let name = wide(&format!("Rocker-WinV-test-{}", std::process::id()));
            // SAFETY: never switch the input desktop. Install only after this thread has joined the test desktop.
            unsafe {
                let original = GetThreadDesktop(GetCurrentThreadId());
                let desk = CreateDesktopW(name.as_ptr(), null(), null(), 0, 0x10000000, null());
                assert!(!desk.is_null() && desk != original && SetThreadDesktop(desk) != 0);
                ENABLED.with(|f| f.set(Arc::new(AtomicU8::new(START | CLIPS))).unwrap());
                beat();
                let mut hook = install_hook();
                assert!(!hook.is_null(), "{}", GetLastError());
                let start = Instant::now();
                for i in 0..1_000_000 {
                    CHORD.with(|c| black_box(c.route(START | CLIPS, black_box(65 + i % 26), 0, |k| black_box(k) == 0, |_| false)));
                }
                let per_key = start.elapsed().as_nanos() as f64 / 1e6;
                // Call the real callback with stand-ins. No injection and no dependence on his keyboard.
                let event = KBDLLHOOKSTRUCT { vkCode: VK_A as u32, ..Default::default() };
                let start = Instant::now();
                for _ in 0..100_000 {
                    black_box(shortcut(HC_ACTION as i32, WM_KEYDOWN as usize, black_box(&event) as *const _ as LPARAM));
                }
                let callback = start.elapsed().as_nanos() as f64 / 1e5;
                let start = Instant::now();
                for _ in 0..100 {
                    let next = install_hook();
                    assert!(!next.is_null());
                    assert_ne!(UnhookWindowsHookEx(hook), 0);
                    hook = next;
                }
                let per_renewal = start.elapsed().as_nanos() as f64 / 1e5;
                assert_ne!(UnhookWindowsHookEx(hook), 0);
                let start = Instant::now();
                for _ in 0..10 { drop(black_box(desk_ram::games::running())); }
                let scan = start.elapsed().as_micros() as f64 / 10.0;
                assert_ne!(SetThreadDesktop(original), 0);
                assert_ne!(CloseDesktop(desk), 0);
                println!("game check {scan:.1} us/scan");
                println!("stand-in filter {per_key:.2} ns/key, callback {callback:.2} ns/key, hook replacement {per_renewal:.2} us");
            }
        }).join().unwrap();
    }
}
