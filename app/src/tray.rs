//! The icon by the clock, and the only part of Desk Control that stays running. Between clicks its threads are asleep.
//! One of them wakes once a minute, for a few milliseconds, to write down what each app is using. The search and
//! clipboard history live here too, in helpers.rs, and only they load the window's toolkit, the first time one opens.

use std::cell::{Cell, OnceCell, RefCell};
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use desk_control::PRIVATE_BUILD;
use desk_control::engine::Engine;
use desk_control::look::LightId;
use desk_control::pc::Reader;
use desk_control::pc::history::{self, Keeper};
use desk_control::takeover::Takeover;
use rocker_theme::Tool as ThemeIcon;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{HID_USAGE_GENERIC_MOUSE, HID_USAGE_PAGE_GENERIC};
use windows_sys::Win32::Graphics::Gdi::PtInRect;
use windows_sys::Win32::System::RemoteDesktop::NOTIFY_FOR_THIS_SESSION;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::helpers::{self, Helpers, LastMemory, memory_of};
use crate::single::{self, name};

#[path = "dock_session.rs"]
pub(crate) mod dock_session;
#[path = "dock_corner.rs"]
mod dock_corner;
#[cfg(feature = "jobs")]
#[path = "private-tray-t3.rs"]
mod waiting;
use dock_session::{Dock, DOCK_EXITED, DOCK_KEY, DOCK_STATUS, START_VISIBILITY, TOGGLE_DOCK, wire as dock_wire};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey};

/// What the icon sends us, and what a second start sends the first.
const ICON: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
/// The window has closed.
const CLOSED: u32 = WM_APP + 3;
/// A setting the tray goes by has changed.
const SETTINGS: u32 = WM_APP + 4;
/// Forget what he's opened from the search.
const FORGET: u32 = WM_APP + 5;
/// Open clipboard history.
const CLIPS: u32 = WM_APP + 6;
/// Open the microphone panel.
const MIC: u32 = WM_APP + 7;
/// Open one tool, from its own shortcut in the Start menu. Which one comes with it.
const TOOL: u32 = WM_APP + 8;
const PRIORITY: u32 = WM_APP + 9;
/// The panel closed because something else was clicked.
const LEFT: u32 = WM_APP + 11;
/// Which shortcut opens the search now. The answer is a place in helpers::SEARCH_WORDS, and one more than that.
const SEARCH_KEYS: u32 = WM_APP + 12;
/// How many are waiting for him, or NOT_KNOWN. The icon gets a dot when there are any.
#[cfg(feature = "jobs")]
const WAITING: u32 = WM_APP + 10;
static PRIORITY_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Enter or Space with the icon chosen from the keyboard.
const KEY_SELECT: u32 = NIN_SELECT + 1;
/// Windows remembers where he put the icon by the program and this number, so it never changes.
const ICON_ID: u32 = 1;
const TRY_AGAIN: usize = 1;
const LOOK_AGAIN: usize = 2;
/// Another program has one of our shortcuts, so ask for it again.
pub const KEYS_AGAIN: usize = 3;

/// Windows' own numbers for the three volume keys, from its page on WM_APPCOMMAND.
const QUIET: u32 = 8;
const DOWN: u32 = 9;
const UP: u32 = 10;

/// How long a device can take to turn up after sign-in or sleep.
const PATIENCE: Duration = Duration::from_secs(60);

/// The tools that have a shortcut of their own in the Start menu, which install.ps1 writes.
#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Pc = 1,
    Disk,
    Search,
    Clipboard,
    Volume,
    Mic,
    Jobs,
    Apps,
}

/// Internal route to the Jobs page within This PC.
pub const JOBS_TAB: i32 = 5;

impl Tool {
    pub fn named(word: &str) -> Option<Tool> {
        Some(match word {
            "pc" => Tool::Pc,
            "disk" => Tool::Disk,
            "search" => Tool::Search,
            "clipboard" => Tool::Clipboard,
            "volume" => Tool::Volume,
            "mic" => Tool::Mic,
            "jobs" if PRIVATE_BUILD => Tool::Jobs,
            "apps" => Tool::Apps,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Start {
    /// He opened it, so show the window.
    Open,
    /// He opened one tool by its own shortcut.
    Tool(Tool),
    /// Only the icon.
    Quietly,
    /// Windows started, so put the lights back.
    SignIn,
}

enum Job {
    PutBack,
    /// Something was plugged in or out.
    Devices,
    Locked,
    Unlocked,
    Stop,
}

struct Tray {
    window: HWND,
    engine: Arc<Engine>,
    jobs: Sender<Job>,
    /// Counts what's been asked for, so putting back gives way to anything newer.
    asked: Arc<AtomicU64>,
    /// The window's process, and when it was started.
    open: RefCell<Option<(Child, Instant)>>,
    /// When a button last went down on the icon, until it comes up.
    down: Cell<Option<Instant>>,
    /// When the panel last closed because something else was clicked.
    left: Cell<Option<Instant>>,
    /// Explorer says this to every program when it starts again, because it has lost all the icons.
    taskbar_created: u32,
    tries: Cell<u32>,
    /// Which icon it has: the one for a light taskbar, or for a dark one.
    light: Cell<bool>,
    /// The icon has its dot.
    dot: Cell<bool>,
    /// What it says when the pointer is on it.
    says: RefCell<String>,
    /// Where the icon is on the screen, while the pointer is on it and the wheel is listened for.
    wheel: Cell<Option<RECT>>,
    /// Part of a notch, from a wheel that turns in small steps.
    turned: Cell<i32>,
    helpers: RefCell<Helpers>,
    dock: RefCell<Option<Dock>>,
    dock_message: u32,
    last_dock_failure: Cell<Option<Instant>>,
    dock_presence: Cell<usize>,
    dock_key: Cell<bool>,
    fullscreen_mic: RefCell<Option<(String, usize)>>,
}

thread_local! {
    static TRAY: OnceCell<Tray> = const { OnceCell::new() };
}

fn running() -> Option<HWND> {
    // SAFETY: the name ends in zero and outlives the call. Windows gives back a window or nothing.
    let w = unsafe { FindWindowW(name("tray").as_ptr(), null()) };
    (!w.is_null()).then_some(w)
}

/// The process a window belongs to.
fn owner(w: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: Windows writes the one number it's handed. For a window that has gone it writes nothing, and 0 comes back.
    unsafe { GetWindowThreadProcessId(w, &mut pid) };
    pid
}

/// True when this is the only one. Otherwise the first one has been asked to open its window.
fn claim(start: Start) -> bool {
    // SAFETY: the name ends in zero. The lock that comes back is checked before it's used, and Windows lets go of it when this program ends.
    let lock = unsafe { CreateMutexW(null(), 0, name("tray-lock").as_ptr()) };
    // The other one may still be starting or ending, so give it a moment either way.
    for _ in 0..200 {
        // SAFETY: `lock` came from Windows just above, and nothing closes it while this runs.
        if lock.is_null() || matches!(unsafe { WaitForSingleObject(lock, 0) }, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            return true; // Windows lets go of the lock when this program ends
        }
        if let Some(other) = running() {
            match start {
                Start::Open => open(other, OPEN, 0),
                Start::Tool(tool) => open(other, TOOL, tool as usize),
                _ => {}
            }
            return false;
        }
        sleep(Duration::from_millis(50));
    }
    false
}

/// Ask the running one to open something: its window, or clipboard history. It may come to the front because we're at the front now.
fn open(tray: HWND, what: u32, which: usize) {
    // SAFETY: both calls take plain numbers. A window that has gone only makes the message fail.
    unsafe {
        AllowSetForegroundWindow(owner(tray));
        PostMessageW(tray, what, which, 0);
    }
}

/// The shortcut that opens the search now, which isn't always the one he'd expect: another program may have it. None when the
/// tray isn't running, or is busy.
pub fn search_words() -> Option<&'static str> {
    let mut answer = 0;
    // SAFETY: plain numbers go in, and the answer is a number of ours.
    let heard = unsafe { SendMessageTimeoutW(running()?, SEARCH_KEYS, 0, 0, SMTO_ABORTIFHUNG, 200, &mut answer) };
    if heard == 0 { None } else { helpers::SEARCH_WORDS.get(answer.checked_sub(1)?).copied() }
}

/// What a button on the panel or in Settings asks for.
pub fn ask(what: &str) {
    let Some(tray) = running() else { return };
    let message = match what {
        "open" => return open(tray, OPEN, 0),
        "clips" => return open(tray, CLIPS, 0),
        "mic" => return open(tray, MIC, 0),
        "dock" if PRIVATE_BUILD => return open(tray, TOGGLE_DOCK, 0),
        "search" | "pc" | "disk" | "apps" | "jobs" | "volume" => match Tool::named(what) {
            Some(tool) => return open(tray, TOOL, tool as usize),
            None => return,
        },
        "left" => LEFT,
        "settings" => SETTINGS,
        "priority" => PRIORITY,
        "forget" => FORGET,
        "quit" => WM_CLOSE,
        _ => return,
    };
    // SAFETY: plain numbers go in. A window that has gone only makes the message fail.
    unsafe { PostMessageW(tray, message, 0, 0) };
}

pub fn start_visibility(shown: bool) {
    if let Some(tray) = running() {
        // Safety: conveys a boolean to Rocker's tray window; the search UI stays on its own thread.
        unsafe { PostMessageW(tray, START_VISIBILITY, shown as usize, 0); }
    }
}

pub fn dock_available() -> bool { dock_session::executable().is_some() }
pub fn dock_enabled(home: &std::path::Path) -> bool { PRIVATE_BUILD && dock_session::enabled(home) }

/// Ask the running one to end, and wait for it. True when none is left.
pub fn quit() -> bool {
    let Some(w) = running() else { return true };
    // SAFETY: the handle is checked before it's waited on, and closed once. An empty one only makes the close fail.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, owner(w));
        PostMessageW(w, WM_CLOSE, 0, 0);
        let ended = !process.is_null() && WaitForSingleObject(process, 20_000) == WAIT_OBJECT_0;
        CloseHandle(process);
        ended
    }
}

pub fn run(start: Start) {
    let engine = Engine::new(None);
    if start == Start::SignIn && engine.settings().is_ok_and(|s| !s.sign_in) {
        return;
    }
    if !claim(start) {
        return;
    }
    rocker_theme::set(&engine.settings().map(|s| s.theme).unwrap_or_default());
    let engine = Arc::new(engine);
    let (jobs, inbox) = channel();
    let asked = Arc::new(AtomicU64::new(0));
    // No device worker in the public tray, including at sign-in, resume, unlock and hotplug.
    let worker = PRIVATE_BUILD.then(|| {
        let (engine, asked) = (engine.clone(), asked.clone());
        thread::spawn(move || work(&engine, inbox, &asked, start))
    });
    if PRIVATE_BUILD { thread::spawn(|| Takeover::default().warm_up()); }
    let (stop, stopped) = channel::<()>();
    let memory = LastMemory::default();
    let dock_fixture = PRIVATE_BUILD && dock_session::fixture();
    let history = if dock_fixture {
        if let Ok(mut last) = memory.lock() {
            *last = Some(desk_search::Memory {
                apps: vec![("Sketchbook".into(), 1850), ("Notebook".into(), 640), ("Recorder".into(), 240)],
                in_use: "8.4 of 16.0 GB".into(),
            });
        }
        None
    } else {
        let (engine, memory) = (engine.clone(), memory.clone());
        Some(thread::spawn(move || keep_history(&engine, &memory, &stopped)))
    };
    // SAFETY: every name handed to Windows ends in zero and lives to the end of this block. The window is made, used, and ended on this one thread, and `on_message` has the shape Windows calls.
    unsafe {
        // Before any window, so the icon is drawn at the taskbar's real size and never stretched.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = name("tray");
        let program = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: program,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        });
        // A real window that's never shown. One made only for messages wouldn't hear about sleep or Explorer.
        let title = wide("Desk Control tray");
        let window =
            CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), program, null());
        if window.is_null() {
            return engine.log().line(&format!("FAILED tray: Windows error {}", GetLastError()));
        }
        // Asked for by name and not linked to: see place::from_windows for why.
        if PRIVATE_BUILD && let Some(register) = desk_control::place::from_windows("wtsapi32.dll", c"WTSRegisterSessionNotification") {
            // SAFETY: this is the shape Windows documents for WTSRegisterSessionNotification, and the window is ours.
            let register: unsafe extern "system" fn(HWND, u32) -> i32 = std::mem::transmute(register);
            register(window, NOTIFY_FOR_THIS_SESSION);
        }
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let helpers = RefCell::new(Helpers::start(window, engine.clone(), memory));
        let tray = Tray {
            window, helpers, engine, jobs, asked, open: RefCell::new(None), down: Cell::new(None), left: Cell::new(None), taskbar_created, tries: Cell::new(0),
            light: Cell::new(false), dot: Cell::new(false), says: RefCell::new("Rocker".into()), wheel: Cell::new(None), turned: Cell::new(0),
            dock: RefCell::new(None), dock_message: dock_session::message(), last_dock_failure: Cell::new(None),
            dock_presence: Cell::new(dock_wire::DOCK_VISIBLE), dock_key: Cell::new(false), fullscreen_mic: RefCell::new(None),
        };
        TRAY.with(|t| drop(t.set(tray)));
        with(|t| {
            t.add();
            if dock_enabled(t.engine.home()) { t.open_dock(); }
            match start {
                Start::Open => t.show(None),
                Start::Tool(tool) => t.tool(tool as usize),
                Start::SignIn => t.send(Job::PutBack),
                Start::Quietly => {}
            }
        });
        #[cfg(feature = "jobs")]
        let watching = with_value(|t| waiting::watch(window as isize, t.engine.clone())).flatten();
        let mut m = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&m);
        }
        #[cfg(feature = "jobs")]
        drop(watching);
    }
    with(|t| t.helpers.borrow_mut().stop());
    with(Tray::finish);
    drop(stop);
    let _ = (history.map(thread::JoinHandle::join), worker.map(thread::JoinHandle::join));
}

fn with(job: impl FnOnce(&Tray)) {
    TRAY.with(|t| t.get().map(job));
}

fn with_value<T>(job: impl FnOnce(&Tray) -> T) -> Option<T> {
    TRAY.with(|t| t.get().map(job))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn work(engine: &Engine, inbox: Receiver<Job>, asked: &AtomicU64, start: Start) {
    let mut done = 0;
    // Windows has just started, so nothing is locked any more.
    let mut starting = start == Start::SignIn;
    let mut here = engine.lights_here();
    for job in inbox {
        done += 1;
        let result = match job {
            Job::PutBack => {
                if std::mem::take(&mut starting)
                    && let Err(e) = engine.unlocked()
                {
                    engine.log().line(&format!("FAILED after a restart: {e}"));
                }
                engine.put_back(&LightId::ALL, PATIENCE, &|| asked.load(Ordering::Relaxed) > done);
                here = engine.lights_here();
                Ok(())
            }
            // A light that's plugged back in starts in its own colours. An open window sees to that itself.
            Job::Devices => {
                let now = engine.lights_here();
                let back: Vec<_> = now.iter().copied().filter(|id| !here.contains(id)).collect();
                here = now;
                if !back.is_empty() && !single::window_open() {
                    engine.put_back(&back, PATIENCE, &|| asked.load(Ordering::Relaxed) > done);
                }
                Ok(())
            }
            Job::Locked => engine.locked(),
            Job::Unlocked => engine.unlocked(),
            Job::Stop => return,
        };
        if let Err(e) = result {
            engine.log().line(&format!("FAILED from the tray: {e}"));
        }
    }
}

/// Once a minute, write down what each app is using, for the This PC page. Asleep in between.
fn keep_history(engine: &Engine, memory: &LastMemory, stopped: &Receiver<()>) {
    let (mut reader, mut keeper) = (Reader::new(false), None);
    let mut launchers = crate::launchers::Launchers::default();
    let mut priority = None;
    let mut told = String::new();
    let (mut noting, mut noted) = (desk_tools::apps::Noting::new(engine.home().join(crate::OPENED)), true);
    loop {
        if PRIORITY_CHANGED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            priority = match crate::priority_process::Follow::start(engine.home()) {
                Ok(follow) => follow,
                Err(why) => {
                    engine.log().line(&format!("FAILED background rules: {why}"));
                    None
                }
            };
        }
        let sampled = priority.as_ref().map(|_| crate::priority_process::stamp());
        // Decision (26 Dec 2026): not what's on the graphics card. Its driver's library took the tray from 2 to 26 MB,
        // and closing it gave nothing back.
        let result = reader.read().and_then(|s| {
            if let Ok(mut last) = memory.lock() {
                *last = Some(memory_of(&s));
            }
            if keeper.is_none() {
                keeper = Some(Keeper::open(engine.home())?);
            }
            keeper.as_mut().map_or(Ok(()), |k| k.add(history::now(), &s))
        });
        if let (Some(follow), Some(sampled)) = (&mut priority, sampled)
            && !PRIORITY_CHANGED.load(std::sync::atomic::Ordering::Relaxed)
        {
            follow.observed(reader.last_processes(), sampled, engine.log());
        }
        // A full disk would say the same thing every minute.
        let text = result.err().map(|e| e.to_string()).unwrap_or_default();
        if text != told && !text.is_empty() {
            engine.log().line(&format!("FAILED history: {text}"));
        }
        told = text;
        // For the Apps tab. A full drive would say the same thing every minute here too.
        let went = noting.minute();
        if let (true, Err(e)) = (noted, &went) {
            engine.log().line(&format!("FAILED apps: what's running can't be noted: {e}"));
        }
        noted = went.is_ok();
        if PRIVATE_BUILD {
            launchers.minute(engine);
            engine.send_waiting();
        }
        let into = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64 % 60_000;
        if stopped.recv_timeout(Duration::from_millis(60_500 - into)) != Err(RecvTimeoutError::Timeout) {
            return;
        }
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        ICON => with(|t| match l as u32 & 0xFFFF {
            // Decision (28 December 2026): either button opens the panel, as on the microphone's icon. "It's kinda hard to use
            // when like right click is one thing, left click is another." The window is a line on the panel.
            NIN_SELECT | KEY_SELECT | WM_CONTEXTMENU => t.clicked(w as i16 as i32, (w >> 16) as i16 as i32),
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => t.down.set(Some(Instant::now())),
            WM_MOUSEMOVE => t.wheel_on(),
            WM_MBUTTONUP => t.volume(QUIET),
            _ => {}
        }),
        WM_INPUT => {
            with(|t| t.wheel(l));
            // Windows asks for this, so it can let go of what it sent.
            return unsafe { DefWindowProcW(window, message, w, l) };
        }
        OPEN => with(|t| t.show(None)),
        WM_HOTKEY if w == DOCK_KEY => with(Tray::toggle_dock),
        WM_HOTKEY => with(|t| t.helpers.borrow().pressed(w)),
        TOGGLE_DOCK => with(Tray::toggle_dock),
        DOCK_EXITED => with(|t| t.dock_exited(w as u32)),
        DOCK_STATUS => with(|t| t.dock_status(w)),
        START_VISIBILITY => with(|t| t.notify_dock(if w == 0 { dock_wire::START_CLOSED } else { dock_wire::START_OPENED })),
        CLIPS => with(|t| t.helpers.borrow().pressed(helpers::CLIPS)),
        MIC => with(|t| t.helpers.borrow().open_mic()),
        PRIORITY => PRIORITY_CHANGED.store(true, std::sync::atomic::Ordering::Relaxed),
        TOOL => with(|t| t.tool(w)),
        LEFT => with(|t| t.left.set(Some(Instant::now()))),
        // The window waits for this one, so it's never kept waiting for something that's busy.
        SEARCH_KEYS => {
            let words = with_value(|t| t.helpers.try_borrow().ok().map(|h| h.search_words())).flatten();
            return words.and_then(|words| helpers::SEARCH_WORDS.iter().position(|w| *w == words)).map_or(0, |n| n as LRESULT + 1);
        }
        #[cfg(feature = "jobs")]
        WAITING => with(|t| {
            let (dot, says) = waiting::shows(w);
            if t.dot.replace(dot) != dot || *t.says.borrow() != says {
                t.says.replace(says);
                let took = t.tell(NIM_MODIFY);
                // A test's taskbar can't show a picture, so what it took is written down.
                if desk_control::fake::folder().is_none() && !took {
                    t.says.replace(String::new()); // so the next one tries again
                }
                if let Some(folder) = desk_control::fake::folder() {
                    let icon = if dot { "dot" } else { "plain" };
                    desk_control::fake::note(&folder, &format!("icon {}{icon} {}", if took { "" } else { "not taken: " }, t.says.borrow()));
                }
            }
        }),
        SETTINGS => with(|t| {
            t.wear_theme();
            t.helpers.borrow_mut().settings_changed();
            t.notify_dock(dock_wire::THEME);
            t.dock_status(1);
        }),
        FORGET => with(|t| t.helpers.borrow().forget()),
        // He can have it leave the clock when the window closes.
        CLOSED => with(|t| {
            if t.engine.settings().is_ok_and(|s| !s.stay) && !single::bring_up() {
                // SAFETY: `window` is the one Windows called this function for.
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            }
        }),
        WM_WTSSESSION_CHANGE if w as u32 == WTS_SESSION_LOCK => with(|t| t.send(Job::Locked)),
        WM_WTSSESSION_CHANGE if w as u32 == WTS_SESSION_UNLOCK => with(|t| t.send(Job::Unlocked)),
        WM_POWERBROADCAST if w as u32 == PBT_APMRESUMEAUTOMATIC => with(|t| t.send(Job::PutBack)),
        // Windows says this many times for one plug, and a device needs a moment before it answers.
        // SAFETY: a timer on the window Windows called this function for, under a number of our own.
        WM_DEVICECHANGE => unsafe {
            SetTimer(window, LOOK_AGAIN, 1500, None);
            return 1;
        },
        WM_TIMER if w == LOOK_AGAIN => with(|t| {
            // SAFETY: the same timer, on the same window.
            unsafe { KillTimer(window, LOOK_AGAIN) };
            t.send(Job::Devices);
            t.helpers.borrow().devices_changed();
        }),
        WM_DPICHANGED | WM_DISPLAYCHANGE => with(|t| {
            t.wheel_off();
            t.tell(NIM_MODIFY);
        }),
        // Windows has gone light or dark, and with it the taskbar, or us, or both. It says this for a lot of other things too.
        WM_SETTINGCHANGE => with(|t| {
            if w == SPI_SETWORKAREA as usize { t.wheel_off(); }
            if t.light.get() != rocker_theme::light_taskbar() || t.engine.settings().is_ok_and(|s| s.theme.dark() != rocker_theme::now().colours.dark) {
                t.wear_theme();
            }
        }),
        WM_TIMER if w == TRY_AGAIN => with(Tray::add),
        WM_TIMER if w == KEYS_AGAIN => with(|t| t.helpers.borrow_mut().ask_for_shortcuts()),
        // Windows is shutting down, or he's signing out. It can end us as soon as this returns, so what's only in memory is
        // saved right here.
        WM_ENDSESSION => {
            if w != 0 {
                with(|t| {
                    t.helpers.borrow_mut().stop();
                    t.engine.log().line("ok saved, because Windows is closing");
                });
                // SAFETY: `window` is the one Windows called this function for.
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            }
        }
        // SAFETY: `window` is the one Windows called this function for, and it's ended here, on the thread that made it.
        WM_CLOSE => unsafe {
            with(|t| {
                t.stop_dock();
                t.wheel_off();
                t.tell(NIM_DELETE);
            });
            DestroyWindow(window);
        },
        // SAFETY: it takes a number, and ends this thread's own loop.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ if message != 0 && TRAY.with(|t| t.get().is_some_and(|t| t.dock_message == message)) => {
            with(|t| t.dock_action(w, l as HWND));
        }
        _ => {
            with(|t| {
                if message == single::show_tab() {
                    t.show(Some(w as i32)); // from the starter
                }
                if message != 0 && message == t.taskbar_created {
                    t.wheel_off();
                    t.tries.set(0);
                    t.add();
                }
            });
            // SAFETY: Windows gets back exactly what it handed over.
            return unsafe { DefWindowProcW(window, message, w, l) };
        }
    }
    0
}

/// Whether the panel is on the screen now. One that's opening or closing isn't.
fn panel_shows() -> bool {
    // SAFETY: the name ends in zero, and Windows gives back a window or nothing. Nothing is asked of a window that isn't there.
    unsafe {
        let panel = FindWindowW(null(), wide("Rocker panel").as_ptr());
        !panel.is_null() && IsWindowVisible(panel) != 0
    }
}

/// Whether this click on the icon is the one that closed the panel, by being a click on something else. `down` is when the
/// button went down, and `left` is when the panel last closed that way. One can be told a moment before the other.
fn closed_it(down: Option<Instant>, left: Option<Instant>) -> bool {
    down.is_some_and(|down| left.is_some_and(|left| left + Duration::from_millis(150) >= down))
}

// A partial notch belongs to the icon at the old position.
fn clear_wheel(place: &Cell<Option<RECT>>, turned: &Cell<i32>) -> bool {
    turned.set(0);
    place.take().is_some()
}

/// Start or stop hearing the mouse directly, wherever the keyboard is.
fn listen(window: HWND, on: bool) -> bool {
    let mouse = RAWINPUTDEVICE { usUsagePage: HID_USAGE_PAGE_GENERIC, usUsage: HID_USAGE_GENERIC_MOUSE, dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE }, hwndTarget: window };
    unsafe { RegisterRawInputDevices(&mouse, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

/// The size this taskbar draws icons at.
fn icon_size() -> i32 {
    // SAFETY: these only read. A taskbar that isn't there is checked for.
    unsafe {
        let bar = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
        let dpi = if bar.is_null() { GetDpiForSystem() } else { GetDpiForWindow(bar) };
        GetSystemMetricsForDpi(SM_CXSMICON, dpi)
    }
}

impl Tray {
    fn open_dock(&self) {
        if self.dock.borrow().is_some() { return; }
        let fake = desk_control::fake::folder().is_some();
        if fake && !dock_session::fixture() {
            return;
        }
        match Dock::start(self.window, self.engine.home(), fake) {
            Ok(dock) => {
                *self.dock.borrow_mut() = Some(dock);
                self.helpers.borrow_mut().set_dock(true);
                if !fake && !self.dock_key.get() {
                    // Safety: a hotkey on the tray's own window. Windows retains it if another app owns it.
                    let registered = unsafe { RegisterHotKey(self.window, DOCK_KEY as i32, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, b'D' as u32) } != 0;
                    self.dock_key.set(registered);
                    if !registered {
                        self.engine.log().line("Dock: Ctrl+Alt+D unavailable. Use the Rocker tray menu.");
                    }
                }
            }
            Err(error) => {
                self.helpers.borrow_mut().set_dock(false);
                self.engine.log().line(&format!("Couldn’t start the dock: {error}"));
            }
        }
    }

    fn notify_dock(&self, operation: usize) {
        if let Some(dock) = self.dock.borrow().as_ref() {
            dock.notify(self.dock_message, operation, self.window);
        }
    }

    fn stop_dock(&self) {
        self.dock_presence.set(dock_wire::DOCK_VISIBLE);
        self.update_corner();
        let dock = self.dock.borrow_mut().take();
        if let Some(mut dock) = dock {
            dock.stop(self.dock_message, self.window);
        }
        self.helpers.borrow_mut().set_dock(false);
    }

    fn use_windows(&self) {
        if let Err(error) = dock_session::set_enabled(self.engine.home(), false) {
            self.engine.log().line(&format!("Couldn’t save the dock preference: {error}"));
        }
        self.stop_dock();
    }

    fn toggle_dock(&self) {
        if !PRIVATE_BUILD { return; }
        if self.dock.borrow().is_some() {
            return self.use_windows();
        }
        match dock_session::set_enabled(self.engine.home(), true) {
            Ok(()) => {
                self.last_dock_failure.set(None);
                self.open_dock();
            }
            Err(error) => self.engine.log().line(&format!("Couldn’t save the dock preference: {error}")),
        }
    }

    fn dock_exited(&self, pid: u32) {
        let mut slot = self.dock.borrow_mut();
        if slot.as_ref().is_none_or(|dock| dock.pid() != pid) { return; }
        *slot = None;
        drop(slot);
        self.dock_presence.set(dock_wire::DOCK_VISIBLE);
        self.update_corner();
        let now = Instant::now();
        let repeated = self.last_dock_failure.replace(Some(now)).is_some_and(|at| now.duration_since(at) <= Duration::from_secs(600));
        if repeated {
            return self.use_windows();
        }
        self.open_dock();
    }

    fn dock_action(&self, operation: usize, source: HWND) {
        if !self.dock.borrow_mut().as_mut().is_some_and(|dock| dock.heard(operation, source)) { return; }
        match operation {
            dock_wire::START => self.helpers.borrow().start_menu(),
            dock_wire::MIC => self.tool(Tool::Mic as usize),
            dock_wire::VOLUME => self.tool(Tool::Volume as usize),
            dock_wire::USE_WINDOWS => self.use_windows(),
            dock_wire::ALWAYS_ON | dock_wire::ALWAYS_OFF => {
                let always = operation == dock_wire::ALWAYS_ON;
                match dock_session::set_always(self.engine.home(), always) {
                    Ok(()) => self.notify_dock(if always { dock_wire::APPLY_ALWAYS_ON } else { dock_wire::APPLY_ALWAYS_OFF }),
                    Err(error) => self.engine.log().line(&format!("Couldn’t save Always show the dock: {error}")),
                }
            }
            dock_wire::FRAME => {
                self.notify_dock(dock_wire::THEME);
                for which in [1, 2] { self.dock_status(which); }
            }
            dock_wire::DOCK_VISIBLE | dock_wire::DOCK_HIDDEN | dock_wire::DOCK_FULLSCREEN => {
                if self.dock_presence.replace(operation) != operation { self.update_corner(); }
                if operation == dock_wire::DOCK_VISIBLE { self.dock_status(3); }
            }
            dock_wire::REFRESH_NETWORK if self.dock_presence.get() == dock_wire::DOCK_VISIBLE => self.dock_status(3),
            _ => {}
        }
    }

    fn dock_status(&self, which: usize) {
        if let Some(dock) = self.dock.borrow().as_ref() {
            dock.status(self.window, which, desk_control::fake::folder().is_some());
        }
        if which == 1 { self.update_corner(); }
    }

    fn update_corner(&self) {
        let fake = desk_control::fake::folder().is_some();
        let mic = if fake { dock_session::MicState { mode: "live", app: "Recorder".into(), ..Default::default() } } else { dock_session::mic() };
        let presence = self.dock_presence.get();
        if presence == dock_wire::DOCK_FULLSCREEN && mic.mode == "live" {
            let current = (mic.app.clone(), mic.more);
            let previous = self.fullscreen_mic.replace(Some(current.clone()));
            if !fake && previous.is_none_or(|old| old != current) {
                use desk_mic::extras::sounds::{Sound, play};
                let _ = play(Sound::On);
            }
        } else {
            self.fullscreen_mic.replace(None);
        }
        let alarm = presence == dock_wire::DOCK_HIDDEN && matches!(mic.mode, "live" | "unknown");
        dock_corner::update(alarm.then_some(mic));
    }

    fn send(&self, job: Job) {
        if !PRIVATE_BUILD { return; }
        self.asked.fetch_add(1, Ordering::Relaxed);
        let _ = self.jobs.send(job);
    }

    /// Every window in this program, and the icon.
    fn wear_theme(&self) {
        // A file that can't be read for a moment changes nothing.
        let Ok(settings) = self.engine.settings() else { return };
        rocker_theme::set(&settings.theme);
        self.tell(NIM_MODIFY);
        desk_search::stage::repaint();
    }

    fn tell(&self, what: NOTIFY_ICON_MESSAGE) -> bool {
        let light = rocker_theme::light_taskbar();
        self.light.set(light);
        let draw = if self.dot.get() { rocker_theme::icon_with_dot } else { rocker_theme::icon };
        let picture = draw(ThemeIcon::Rocker, &rocker_theme::now(), !light, icon_size() as u32).handle();
        let picture = picture.inspect_err(|e| self.engine.log().line(&format!("FAILED drawing the icon: {e}"))).map_or(null_mut(), |i| i.0);
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: ICON,
            hIcon: picture,
            ..Default::default()
        };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // The last place stays empty, because that's how Windows knows where the words end.
        self.says.borrow().encode_utf16().take(data.szTip.len() - 1).enumerate().for_each(|(i, c)| data.szTip[i] = c);
        // SAFETY: `data` is sized as Windows asks. The taskbar keeps its own copy of the icon.
        unsafe {
            let took = Shell_NotifyIconW(what, &data) != 0;
            DestroyIcon(picture); // the taskbar keeps a copy
            took
        }
    }

    /// The pointer is on the icon. Windows only sends a wheel to the window that has the keyboard, and the icon never
    /// does, so from now until the pointer leaves the mouse is listened to directly, which Windows calls raw input
    /// (learn.microsoft.com/windows/win32/inputdev/raw-input). Nothing is listened to while the pointer is anywhere
    /// else, and nothing is ever hooked.
    fn wheel_on(&self) {
        if self.wheel.get().is_some() {
            return;
        }
        let which = NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: self.window, uID: ICON_ID, ..Default::default() };
        let mut place = RECT::default();
        // Without knowing where the icon is there'd be no telling when the pointer has left it.
        if unsafe { Shell_NotifyIconGetRect(&which, &mut place) } == 0 && listen(self.window, true) {
            self.wheel.set(Some(place));
        }
    }

    fn wheel_off(&self) {
        if clear_wheel(&self.wheel, &self.turned) {
            listen(null_mut(), false);
        }
    }

    /// The mouse did something while the pointer was on the icon. Anything it does once the pointer has left ends the
    /// listening, so this can't stay on by mistake.
    fn wheel(&self, input: LPARAM) {
        let Some(place) = self.wheel.get() else { return };
        let mut at = POINT::default();
        if unsafe { GetCursorPos(&mut at) == 0 || PtInRect(&place, at) == 0 } {
            return self.wheel_off();
        }
        let mut raw = RAWINPUT::default();
        let (mut size, head) = (size_of::<RAWINPUT>() as u32, size_of::<RAWINPUTHEADER>() as u32);
        let read = unsafe { GetRawInputData(input as HRAWINPUT, RID_INPUT, (&raw mut raw).cast(), &mut size, head) };
        if read == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE {
            return;
        }
        let buttons = unsafe { raw.data.mouse.Anonymous.Anonymous };
        if buttons.usButtonFlags as u32 & RI_MOUSE_WHEEL == 0 {
            return;
        }
        let (turned, notch) = (self.turned.get() + buttons.usButtonData as i16 as i32, WHEEL_DELTA as i32);
        self.turned.set(turned % notch);
        for _ in 0..(turned / notch).abs().min(10) {
            self.volume(if turned > 0 { UP } else { DOWN });
        }
    }

    /// Louder, quieter, or mute, done by Windows itself as if he'd pressed that key on the keyboard: a window that
    /// leaves WM_APPCOMMAND alone hands it to the taskbar, which changes the volume by 2 and shows its own display.
    /// So no sound code is loaded here, and nothing is sent to any other program.
    fn volume(&self, key: u32) {
        // In a test it's only written down, so his own volume is never touched.
        if let Some(folder) = desk_control::fake::folder() {
            return desk_control::fake::note(&folder, ["volume mute", "volume down", "volume up"][(key - QUIET) as usize]);
        }
        unsafe { DefWindowProcW(self.window, WM_APPCOMMAND, self.window as WPARAM, (key << 16) as LPARAM) };
    }

    /// At sign-in this can come before the taskbar does. Explorer says when it's there, but it can also be
    /// there and too busy to answer, so a few more tries cover that.
    fn add(&self) {
        // SAFETY: a timer on our own window, under a number of our own. Ending one that isn't running only fails.
        unsafe { KillTimer(self.window, TRY_AGAIN) };
        if self.tell(NIM_ADD) {
            self.tell(NIM_SETVERSION);
            return self.engine.log().line("ok in the tray");
        }
        self.tries.set(self.tries.get() + 1);
        if self.tries.get() <= 12 {
            // SAFETY: a timer on our own window, under a number of our own.
            unsafe { SetTimer(self.window, TRY_AGAIN, 5000, None) };
        } else {
            self.engine.log().line("FAILED tray icon: the taskbar isn't taking it. It's tried again when Explorer restarts");
        }
    }

    /// Bring up the window, or start it. With a tab when it was asked for one.
    /// One tool, from its own shortcut. A tool that's switched off opens the window instead, where its switch is.
    fn tool(&self, which: usize) {
        let is = |tool: Tool| which == tool as usize;
        let helpers = self.helpers.borrow();
        if is(Tool::Pc) {
            self.show(Some(1));
        } else if is(Tool::Apps) && self.engine.settings().is_ok_and(|s| s.show_apps()) {
            self.show(Some(3));
        } else if PRIVATE_BUILD && is(Tool::Jobs) {
            self.show(Some(JOBS_TAB));
        } else if is(Tool::Disk) {
            self.show(Some(2));
        } else if is(Tool::Search) && helpers.can_search() {
            helpers.start_menu();
        } else if is(Tool::Clipboard) && helpers.has(helpers::CLIPS) {
            helpers.pressed(helpers::CLIPS);
        } else if is(Tool::Mic) && helpers.has_mic() {
            helpers.open_mic();
        } else if is(Tool::Volume) {
            // Where a click on the icon would have been: the corner of the screen by the clock.
            let mut screen = RECT::default();
            // SAFETY: Windows writes one RECT, and one is what it's handed.
            unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut screen as *mut RECT as *mut _, 0) };
            self.panel(screen.right - 1, screen.bottom - 1);
        } else {
            self.show(None);
        }
    }

    /// Have the window show this tab as soon as there is one.
    fn show_tab_when_open(tab: i32) {
        thread::spawn(move || {
            for _ in 0..100 {
                if single::window_open() {
                    return single::ask_for_tab(tab);
                }
                sleep(Duration::from_millis(50));
            }
        });
    }

    fn show(&self, tab: Option<i32>) {
        if single::bring_up() {
            tab.into_iter().for_each(single::ask_for_tab);
            return;
        }
        let mut open = self.open.borrow_mut();
        // A double click asks twice, before the first has had time to open anything.
        if let Some((child, since)) = &mut *open
            && since.elapsed() < Duration::from_secs(3)
            && matches!(child.try_wait(), Ok(None))
        {
            // Ctrl+Shift+Esc in that moment still means This PC, so tell the window as soon as there is one.
            tab.into_iter().for_each(Self::show_tab_when_open);
            return;
        }
        // This PC and Jobs can be picked before the first picture.
        let page = match tab { Some(1) => Some("pc"), Some(JOBS_TAB) => Some("jobs"), _ => None };
        if page.is_none() {
            tab.into_iter().for_each(Self::show_tab_when_open);
        }
        match std::env::current_exe().and_then(|exe| Command::new(exe).arg("--window").args(page).spawn()) {
            Ok(child) => {
                // SAFETY: a plain number goes in.
                unsafe { AllowSetForegroundWindow(child.id()) };
                // Asleep until the window's program ends, however that happens.
                // SAFETY: a plain number goes in. The handle that comes back is closed by the thread below, and an empty one makes its wait end at once.
                let (process, tray) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, child.id()) } as isize, self.window as isize);
                // SAFETY: the handle and the window go to the thread as numbers, because it needs them whole. The handle is that thread's alone to wait on and close, and a window that has gone only makes the message fail.
                thread::spawn(move || unsafe {
                    WaitForSingleObject(process as HANDLE, INFINITE);
                    CloseHandle(process as HANDLE);
                    PostMessageW(tray as HWND, CLOSED, 0, 0);
                });
                *open = Some((child, Instant::now()));
            }
            Err(e) => self.engine.log().line(&format!("FAILED to open the window: {e}")),
        }
    }

    /// Either button came up on the icon, or it was chosen from the keyboard. Clicking the icon while the panel is open closes
    /// it, as clicking anything else does, and that click mustn't open it again, however long the button was held.
    fn clicked(&self, x: i32, y: i32) {
        if !closed_it(self.down.take(), self.left.take()) && !panel_shows() {
            self.panel(x, y);
        }
    }

    /// The small panel, over the icon. It's a process of its own like the window, so it costs nothing while it's shut.
    /// One that's still closing is waited for, and a second one gives up. See single.rs.
    fn panel(&self, x: i32, y: i32) {
        let search = self.helpers.borrow().search_words();
        match std::env::current_exe().and_then(|exe| Command::new(exe).args(["--panel", &x.to_string(), &y.to_string(), search]).spawn()) {
            Ok(child) => {
                // SAFETY: a plain number goes in.
                unsafe { AllowSetForegroundWindow(child.id()) };
            }
            Err(e) => self.engine.log().line(&format!("FAILED to open the panel: {e}")),
        }
    }

    /// The icon is gone. Close the window too, and let what was asked for finish.
    fn finish(&self) {
        if let Some((child, _)) = &mut *self.open.borrow_mut() {
            // It may only just be opening, so ask until it has ended.
            for _ in 0..100 {
                single::ask_to_close();
                // SAFETY: the handle is the child's own, and the child is still held here.
                if unsafe { WaitForSingleObject(child.as_raw_handle(), 100) } != WAIT_TIMEOUT {
                    break;
                }
            }
        } else {
            single::ask_to_close();
        }
        self.send(Job::Stop);
        self.engine.log().line("ok quit");
    }
}

#[cfg(test)]
mod wheel_tests {
    use super::*;

    #[cfg(not(feature = "jobs"))]
    #[test]
    fn public_shortcuts_open_only_the_shipped_tools() {
        for name in ["pc", "search", "clipboard", "mic", "volume", "disk", "apps"] {
            assert!(Tool::named(name).is_some(), "{name}");
        }
        for name in ["desk", "jobs", "dock"] {
            assert!(Tool::named(name).is_none(), "{name}");
        }
    }

    #[test]
    fn only_the_click_that_closed_the_panel_leaves_it_closed() {
        let (then, after) = (Instant::now(), |t: Instant, ms| t + Duration::from_millis(ms));
        assert!(closed_it(Some(then), Some(after(then, 5))), "the click closed it");
        assert!(closed_it(Some(after(then, 5)), Some(then)), "and it was told first");
        assert!(!closed_it(Some(after(then, 400)), Some(then)), "something else closed it, before");
        assert!(!closed_it(Some(then), None), "Esc closed it, or nothing did");
        assert!(!closed_it(None, Some(then)), "the keyboard always opens it");
    }

    #[test]
    fn moving_the_tray_icon_drops_bounds_and_partial_turn_once() {
        let place = Cell::new(Some(RECT { left: 1, top: 2, right: 17, bottom: 18 }));
        let turned = Cell::new(-60);
        assert!(clear_wheel(&place, &turned));
        assert!(place.get().is_none());
        assert_eq!(turned.get(), 0);
        assert!(!clear_wheel(&place, &turned));
    }
}
