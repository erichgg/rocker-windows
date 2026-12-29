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

use crate::edge_bar;
use crate::helpers::{self, Helpers, LastMemory, memory_of};
use crate::single::{self, name};

#[path = "dock_session.rs"]
pub(crate) mod dock_session;
#[path = "dock_corner.rs"]
mod dock_corner;
#[cfg(feature = "jobs")]
#[path = "private-tray-t3.rs"]
mod waiting;
use dock_session::{Heard, Resume, Save, Saves, switch, Dock, DOCK_EXITED, DOCK_KEY, DOCK_STATUS, LISTENING, START_VISIBILITY, TOGGLE_DOCK, wire as dock_wire};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};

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
pub const CLIPS: u32 = WM_APP + 6;
pub const WIN_V_CHECK: u32 = WM_APP + 13;
/// The search has started on its own thread. As a timer too, for when the helpers were busy with something else.
pub const SEARCH_READY: u32 = WM_APP + 117;
pub const WIN_V_TIMER: usize = 4;
pub const WIN_START: u32 = WM_APP + 16;
pub const WIN_START_READY: u32 = WM_APP + 17;
/// Open the microphone panel.
const MIC: u32 = WM_APP + 7;
/// Open one tool, from its own shortcut in the Start menu. Which one comes with it.
const TOOL: u32 = WM_APP + 8;
const PRIORITY: u32 = WM_APP + 9;
/// The panel closed because something else was clicked.
const LEFT: u32 = WM_APP + 11;
/// A click on the icon, looked at again once everything that was already waiting has been heard.
const CLICKED: u32 = WM_APP + 19;
/// The window has closed and nothing else is open, so the tray may go too. Looked at once more when it's heard.
const LEAVE: u32 = WM_APP + 20;
/// The window is on the screen, so it can be brought up and asked for a page.
const SHOWN: u32 = WM_APP + 21;
/// He has closed the panel on the panel itself, with Esc or its X. `w` is its process.
const PUT_AWAY: u32 = WM_APP + 23;
/// Take the next keys he presses as the ones that switch the sound output.
const OUTPUT_KEYS: u32 = WM_APP + 40;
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
/// Whether the window that was brought up heard it.
const HEARD: usize = 13;
const START_AGAIN: usize = 11;
const READY_AGAIN: usize = 12;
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
    /// Only from the panel and the taskbar. It has no shortcut in the Start menu.
    Settings,
}

/// Internal route to the Jobs page within This PC.
pub const JOBS_TAB: i32 = 5;
/// Search is off, so the window shows its switch.
pub const SEARCH_TAB: i32 = 7;
/// The window with its settings open.
pub const SETTINGS_TAB: i32 = 8;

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
    /// An app hears him, or none does. Or the switch for that was pressed.
    Listening,
    Stop,
}

#[path = "tray_work.rs"]
mod work_queue;
use work_queue::{Work, IconUpdate, ICON_DONE, SETTINGS_DONE, NETWORK_DONE};

struct Tray {
    window: HWND,
    engine: Arc<Engine>,
    jobs: Sender<Job>,
    /// Counts what's been asked for, so putting back gives way to anything newer.
    asked: Arc<AtomicU64>,
    /// The window's process, once there's been one. There's never a second: one asked for meanwhile waits in `wanted`.
    open: RefCell<Option<Child>>,
    panel_child: RefCell<Option<Child>>,
    panel_start: Cell<Option<PanelStart>>,
    /// That process has had its window on the screen.
    shown: Cell<bool>,
    /// When this was turned off.
    quit: Cell<Option<i32>>,
    /// The last thing asked for while the window was opening or closing.
    wanted: Cell<Option<Wanted>>,
    /// The window was up when he asked for it, and it hasn't said yet that it heard. If it was closing, it never does.
    brought: RefCell<Option<(single::Asked, Wanted)>>,
    /// When a button last went down on the icon, until it comes up.
    down: Cell<Option<When>>,
    /// When the panel closed because something else was clicked, and how long after that the click that did it can come.
    left: Cell<Option<(When, Duration)>>,
    /// When a click last found the panel still up. If the panel closes now, that was the click that did it.
    heard: Cell<Option<When>>,
    /// A press on the icon that found the panel still up: when it was sent, and where the icon is.
    again: Cell<Option<(i32, i32, i32)>>,
    /// A click that found no panel: when the button went down, when it was sent, and where the icon is.
    click: Cell<Option<(Option<When>, i32, i32, i32)>>,
    /// Explorer says this to every program when it starts again, because it has lost all the icons.
    taskbar_created: u32,
    tries: Cell<u32>,
    icons: Work<IconUpdate, (NOTIFY_ICON_MESSAGE, bool)>,
    /// The settings, and whether he has given Rocker Win+V.
    reads: Work<(), (Option<desk_control::settings::Settings>, bool)>,
    refresh_all: Cell<bool>,
    networks: Work<u32, (u32, dock_session::Network)>,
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
    manual_dock: Cell<bool>,
    resume_dock: Cell<bool>,
    delayed_return: Cell<bool>,
    deferred_dock: Cell<bool>,
    recovering_dock: RefCell<Option<thread::Thread>>,
    returning_dock: Cell<Option<usize>>,
    retry_dock: Cell<u8>,
    saves: Saves,
    /// The answer that decides whether the dock opens. Anything he asks for since then replaces it.
    deciding: Cell<Option<u32>>,
    /// The dock's own menu asked for Windows' taskbar, and that isn't saved yet.
    menu_off: Cell<Option<u32>>,
    asked_saves: Cell<u32>,
    /// Signing out closes the tray too, and both together get one wait for the last save.
    saves_end: Cell<Option<Instant>>,
    /// Whether his saved choice is Rocker's taskbar. None until it's been read.
    wanted_dock: Cell<Option<bool>>,
    stable_dock: Cell<Option<Instant>>,
    dock_notice: Cell<usize>,
    retry_armed: Cell<bool>,
    retry_due: Cell<Option<Instant>>,
    /// When Windows last said that it has a new taskbar, until one try has been made for it.
    new_taskbar: Cell<Option<Instant>>,
    dock_presence: Cell<usize>,
    dock_key: Cell<bool>,
    switch: switch::Switch,
    fullscreen_mic: RefCell<Option<(String, usize)>>,
}

/// He asked for the window, and doesn't have it yet.
#[derive(Clone, Copy)]
struct Wanted {
    /// The page he asked for last, and when that was. It can be before `at`, and then he asked for just the window after it.
    page: Option<(i32, i32)>,
    at: i32,
}

impl Wanted {
    /// The starter has changed its mind about Running now. What he asked for after that stays.
    fn without_running_now(self) -> Option<Wanted> {
        match self.page {
            Some((1, at)) if at == self.at => None,
            Some((1, _)) => Some(Wanted { page: None, ..self }),
            _ => Some(self),
        }
    }
}

/// Who asked it to end, sent with WM_CLOSE and written in the log. Without it, "ok quit" didn't say whether he meant it.
const HE_CHOSE: usize = 1;
const QUIT_ASKED: usize = 2;
const WINDOW_SHUT: usize = 3;
const WINDOWS_ENDING: usize = 4;

thread_local! {
    static TRAY: OnceCell<Tray> = const { OnceCell::new() };
}

pub fn running() -> Option<HWND> {
    // SAFETY: the name ends in zero and outlives the call. Windows gives back a window or nothing.
    let w = unsafe { FindWindowW(name("tray").as_ptr(), null()) };
    (!w.is_null()).then_some(w)
}

/// The process a window belongs to.
pub(crate) fn owner(w: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: Windows writes the one number it's handed. For a window that has gone it writes nothing, and 0 comes back.
    unsafe { GetWindowThreadProcessId(w, &mut pid) };
    pid
}

/// The caller owns its request until a tray accepts it. Posting alone doesn't count:
/// an Exit already ahead of it can destroy the tray without reading another message.
fn claim(start: Start, at: i32) -> bool {
    // SAFETY: the name ends in zero. The owning thread holds this lock until process exit.
    let ask_lock = || unsafe { CreateMutexW(null(), 0, name("tray-lock").as_ptr()) };
    let mut lock = ask_lock();
    if lock.is_null() {
        Engine::new(None).log().line("FAILED to get the tray lock");
    }
    let (mut wait, mut alone) = (0, Instant::now());
    loop {
        if lock.is_null() {
            // A tray started as administrator can deny access to its mutex. Its name is free once that program has ended.
            // Until then it may still be starting or cleaning up, so another one only starts when none has shown for 3 seconds.
            if wait != 0 { sleep(Duration::from_millis(wait.into())); }
            lock = ask_lock();
            if running().is_some() {
                alone = Instant::now();
            } else if lock.is_null() && alone.elapsed() >= Duration::from_secs(3) {
                return !single::turned_off_since(at);
            }
        }
        if !lock.is_null() {
            // SAFETY: this process owns the handle. Windows releases the lock on thread exit.
            match unsafe { WaitForSingleObject(lock, wait) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => return !single::turned_off_since(at),
                WAIT_TIMEOUT => {}
                _ => return false,
            }
        }
        wait = 50;
        if single::turned_off_since(at) { return false; }
        let Some(other) = running() else { continue };
        // SAFETY: the name ends in zero. A window that has gone gives nothing.
        if !unsafe { GetPropW(other, name("ending").as_ptr()) }.is_null() { continue; }
        let (what, which) = match start {
            Start::Open => (OPEN, 0),
            Start::Tool(tool) => (TOOL, tool as usize),
            Start::Quietly | Start::SignIn => return false,
        };
        let pid = std::process::id();
        let request = (at as u32 as usize) << 32 | pid as usize;
        // SAFETY: the name ends in zero. This process asks only once at a time.
        let reply = unsafe { CreateEventW(null(), 1, 0, name(&format!("accepted-{pid}")).as_ptr()) };
        if reply.is_null() { return false; }
        let target = owner(other);
        let posted = post_open(other, what, which, request as LPARAM);
        let accepted = posted && {
            // A tray from before acknowledgements still understands OPEN and TOOL.
            // SAFETY: the name ends in zero, and the event stays open until the wait ends.
            let legacy = unsafe { GetPropW(other, name("answers").as_ptr()) }.is_null() && owner(other) == target;
            legacy || loop {
                // SAFETY: the caller holds the event until this loop ends.
                if unsafe { WaitForSingleObject(reply, 50) } == WAIT_OBJECT_0 { break true; }
                if owner(other) != target || running() != Some(other) {
                    // It could have answered and closed between the wait and the check.
                    // SAFETY: the same event, checked once more before it's closed.
                    let answered = unsafe { WaitForSingleObject(reply, 0) } == WAIT_OBJECT_0;
                    break answered;
                }
            }
        };
        // SAFETY: this call owns the only local handle.
        unsafe { CloseHandle(reply) };
        if accepted { return false; }
        if !posted && target != 0 && owner(other) == target && running() == Some(other) {
            // A full queue or a higher-privilege tray may never accept a post.
            // The window has its own lock. Leave the existing tray in charge.
            Engine::new(None).log().line("FAILED to post to the tray, opening the window directly");
            let page = match start {
                Start::Tool(Tool::Pc) => Some(1),
                Start::Tool(Tool::Disk) => Some(2),
                Start::Tool(Tool::Apps) => Some(3),
                Start::Tool(Tool::Jobs) => Some(JOBS_TAB),
                Start::Tool(Tool::Settings) => Some(SETTINGS_TAB),
                Start::Tool(Tool::Search) => Some(SEARCH_TAB),
                _ => None,
            };
            crate::window(None, page, Some(at), crate::clock_ms());
            return false;
        }
        if posted { wait = 0; }
    }
}

/// A second start carries the original time and its process ID. Direct requests
/// from the icon, panel and older versions carry zero and use the message time.
fn accept(tray: &Tray, message: u32, which: usize, request: LPARAM) {
    if tray.quit.get().is_some() { return; }
    let at = if request == 0 { single::asked_at() } else { (request >> 32) as i32 };
    if message == OPEN { tray.show_since(None, at); } else { tray.tool_since(which, at); }
    if request != 0 {
        let pid = request as u32;
        // SAFETY: the event is named by its caller and closed here after signalling.
        unsafe {
            let reply = OpenEventW(EVENT_MODIFY_STATE, 0, name(&format!("accepted-{pid}")).as_ptr());
            if !reply.is_null() {
                SetEvent(reply);
                CloseHandle(reply);
            }
        }
    }
}

/// Ask the running one to open something: its window, or clipboard history. It may come to the front because we're at the front now.
fn open(tray: HWND, what: u32, which: usize) {
    post_open(tray, what, which, 0);
}

fn post_open(tray: HWND, what: u32, which: usize, request: LPARAM) -> bool {
    // SAFETY: both calls take plain numbers. A window that has gone only makes the message fail.
    unsafe {
        AllowSetForegroundWindow(owner(tray));
        PostMessageW(tray, what, which, request) != 0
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

/// A setting changed from inside this program, on whichever thread.
pub fn settings_changed(window: isize) {
    // SAFETY: plain numbers go in. A window that has gone only makes the message fail.
    unsafe { PostMessageW(window as HWND, SETTINGS, 0, 0) };
}

/// What a button on the panel or in Settings asks for.
pub fn ask(what: &str) {
    let Some(tray) = running() else { return };
    let message = match what {
        "open" => return open(tray, OPEN, 0),
        "clips" => return open(tray, CLIPS, 0),
        "mic" => return open(tray, MIC, 0),
        "output-keys" => return open(tray, OUTPUT_KEYS, 0),
        "dock" if PRIVATE_BUILD => return open(tray, TOGGLE_DOCK, 0),
        "dock-on" | "dock-off" if PRIVATE_BUILD => {
            unsafe { PostMessageW(tray, switch::SET, (what == "dock-on") as usize, 0); }
            return;
        }
        "setup" => return open(tray, TOOL, Tool::Settings as usize),
        "search" | "pc" | "disk" | "apps" | "jobs" | "volume" => match Tool::named(what) {
            Some(tool) => return open(tray, TOOL, tool as usize),
            None => return,
        },
        "left" => LEFT,
        "shown" => SHOWN,
        "settings" => SETTINGS,
        "priority" => PRIORITY,
        "forget" => FORGET,
        "quit" => return open(tray, WM_CLOSE, HE_CHOSE),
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

/// Wi-Fi is on a network.
pub fn wifi_joined() -> bool {
    dock_session::links().is_some_and(|(_, wifi)| wifi)
}

pub fn dock_available() -> bool {
    dock_session::offered() && (dock_session::executable().is_some() || dock_row(false) == Some(switch::MISSING))
}

pub fn taskbar_upgrade_shown() {
    if let Some(tray) = running() {
        unsafe { PostMessageW(tray, switch::QUERY, 4, 0); }
    }
}

// Read the choice and its explanation together. A timeout means neither is known.
pub fn dock_row(quick: bool) -> Option<usize> {
    running().filter(|_| PRIVATE_BUILD).and_then(|tray| switch::current(tray, quick))
}

/// Run on a worker so Quick controls stays open and responsive.
pub fn set_dock(wanted: bool) -> Result<bool, &'static str> {
    let tray = running().filter(|_| PRIVATE_BUILD).ok_or("The Rocker tray isn’t running.")?;
    if wanted && dock_session::multiple(Engine::new(None).home()) {
        return Err(switch::notice(switch::MULTIPLE));
    }
    switch::request(tray, wanted)
}

/// Ask the running one to end, and wait for it. True when none is left.
pub fn quit() -> bool {
    let Some(w) = running() else { return true };
    // SAFETY: the handle is checked before it's waited on, and closed once. An empty one only makes the close fail.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, owner(w));
        PostMessageW(w, WM_CLOSE, QUIT_ASKED, 0);
        let ended = !process.is_null() && WaitForSingleObject(process, 20_000) == WAIT_OBJECT_0;
        CloseHandle(process);
        ended
    }
}

pub fn run(start: Start) {
    let at = single::began_at();
    if single::turned_off_since(at) { return; }
    let program_ms = desk_control::pc::check::age_ms();
    let engine = Engine::new(None);
    // Once. Another program can have the file to itself just after sign-in, and each reading waits up to 2 seconds for it. There
    // were two before anything else began.
    let asked_at = Instant::now();
    let settings = engine.settings();
    let waited = asked_at.elapsed().as_millis();
    if start == Start::SignIn && settings.as_ref().is_ok_and(|s| !s.sign_in) {
        return;
    }
    if !claim(start, at) {
        return;
    }
    if waited >= 100 {
        engine.log().line(&format!("start: another program had the settings file, and that took {waited} ms"));
    }
    rocker_theme::set(&settings.map(|s| s.theme).unwrap_or_default());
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
        let saves = Saves::new(window, engine.home());
        let tray = Tray {
            icons: Work::new(window, engine.clone(), ICON_DONE, "Shell_NotifyIconW", IconUpdate::send, IconUpdate::combine),
            reads: Work::new(window, engine.clone(), SETTINGS_DONE, "read settings", |(), _, engine| (engine.settings().ok(), helpers::win_v_chosen(engine)), |_, _| ()),
            networks: Work::new(window, engine.clone(), NETWORK_DONE, "network", |pid, _, _| (pid, dock_session::network()), |_, pid| pid),
            refresh_all: Cell::new(false),
            window, helpers, engine, jobs, asked, open: RefCell::new(None), panel_child: RefCell::new(None), panel_start: Cell::new(None), shown: Cell::new(false), quit: Cell::new(None), wanted: Cell::new(None), brought: RefCell::new(None), down: Cell::new(None), left: Cell::new(None), heard: Cell::new(None), again: Cell::new(None), click: Cell::new(None), taskbar_created, tries: Cell::new(0),
            light: Cell::new(false), dot: Cell::new(false), says: RefCell::new("Rocker".into()), wheel: Cell::new(None), turned: Cell::new(0),
            dock: RefCell::new(None), dock_message: dock_session::message(), last_dock_failure: Cell::new(None), manual_dock: Cell::new(false), resume_dock: Cell::new(false), delayed_return: Cell::new(false), deferred_dock: Cell::new(false), recovering_dock: RefCell::new(None), returning_dock: Cell::new(None), retry_dock: Cell::new(0), saves, deciding: Cell::new(None), menu_off: Cell::new(None), asked_saves: Cell::new(0), saves_end: Cell::new(None), wanted_dock: Cell::new(None), stable_dock: Cell::new(None), dock_notice: Cell::new(0), retry_armed: Cell::new(false), retry_due: Cell::new(None), new_taskbar: Cell::new(None),
            dock_presence: Cell::new(dock_wire::DOCK_VISIBLE), dock_key: Cell::new(false), switch: switch::Switch::default(), fullscreen_mic: RefCell::new(None),
        };
        // Launch the taskbar first. Its notices are posted to this thread's queue.
        // Keep the tray private until set_dock and begin have both let go of the
        // helpers. Windows can deliver sent messages inside either call.
        if PRIVATE_BUILD && (desk_control::fake::folder().is_none() || dock_session::fixture()) {
            tray.resume_dock.set(true);
            tray.restore_then_resume(true);
            edge_bar::rescue_soon(tray.engine.home());
            // Usually it's a millisecond or two. On a slow disk the answer comes later, by message.
            if tray.saves.waiting() && let Some(heard) = tray.saves.next(Duration::from_millis(100)) { tray.save_heard(heard); }
        }
        tray.helpers.borrow_mut().begin();
        TRAY.with(|t| drop(t.set(tray)));
        with(|t| {
            t.add();
            t.engine.log().line(&format!("ok started, {} ms after Windows began it, {program_ms} of them to load the program", desk_control::pc::check::age_ms()));
            crate::pickers::started();
            match start {
                Start::Open => t.show_since(None, at),
                Start::Tool(tool) => t.tool_since(tool as usize, at),
                Start::SignIn => t.send(Job::PutBack),
                Start::Quietly => {}
            }
        });
        #[cfg(feature = "jobs")]
        let watching = with_value(|t| waiting::watch(window as isize, t.engine.clone())).flatten();
        let mut m = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            // Exclude the idle wait. Dispatch can also call a timer procedure
            // or another window on this thread, outside on_message.
            CLAIMED.set(false);
            let turn = Instant::now();
            let cpu = thread_cpu();
            DispatchMessageW(&m);
            let elapsed = turn.elapsed();
            if elapsed > Duration::from_secs(1) && !CLAIMED.get() {
                report_slow("message loop", m.message, elapsed, cpu, Timing { work: "dispatch", cost: elapsed, ..Timing::default() });
            }
        }
        #[cfg(feature = "jobs")]
        drop(watching);
    }
    with(|t| t.helpers.borrow_mut().stop());
    // It has a thread that follows the sound for the taskbar. Left in `TRAY`, that was waited for after Windows had already
    // ended every other thread, and each quit with the taskbar on ended as a crash (20:08 and 20:11 on 28 December 2026).
    // Letting go of it here ends only that thread: the taskbar and its watcher are programs of their own, and put Windows' back.
    with(|t| drop(t.dock.borrow_mut().take()));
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
    // Rocker ended while they were red.
    let red = |heard| if let Err(e) = engine.listening(heard) { engine.log().line(&format!("FAILED red while an app is listening: {e}")) };
    if !starting {
        red(dock_session::heard());
    }
    for job in inbox {
        // It isn't counted, because nothing gives way to it: a colour still on its way comes first, and red goes over it.
        if !matches!(job, Job::Listening) {
            done += 1;
        }
        let result = match job {
            Job::PutBack => {
                let unlocking = std::mem::take(&mut starting) && engine.settings().is_ok_and(|s| s.locked);
                if unlocking && let Err(e) = engine.unlocked() {
                    engine.log().line(&format!("FAILED after a restart: {e}"));
                }
                engine.restore(&LightId::ALL, PATIENCE, &|| asked.load(Ordering::Relaxed) > done, unlocking);
                here = engine.lights_here();
                engine.listening(dock_session::heard())
            }
            // A light that's plugged back in starts in its own colours. An open window sees to that itself.
            Job::Devices => {
                let now = engine.lights_here();
                let back: Vec<_> = now.iter().copied().filter(|id| !here.contains(id)).collect();
                here = now;
                if !back.is_empty() && !single::window_open() {
                    engine.put_back(&back, PATIENCE, &|| asked.load(Ordering::Relaxed) > done);
                }
                if back.is_empty() { Ok(()) } else { engine.listening(dock_session::heard()) }
            }
            Job::Locked => engine.locked(),
            Job::Unlocked => engine.unlocked().and_then(|_| engine.listening(dock_session::heard())),
            Job::Listening => engine.listening(dock_session::heard()),
            Job::Stop => return red(false),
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
    let mut weekly = desk_tools::disk::keep::Weekly::new(engine.home());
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
        // For the Storage page: a scan a week, in a program of its own, once he's had a first one.
        if let Err(e) = weekly.minute() {
            engine.log().line(&format!("FAILED disk: the weekly scan: {e}"));
        }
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

/// Only once both taskbar windows have confirmed the handover. Beside Explorer's, the Windows key stays Windows'.
pub fn dock_in_charge() -> bool {
    if let Some(folder) = desk_control::fake::folder() && !dock_session::fixture() {
        return folder.join("taskbar.hidden").is_file();
    }
    with_value(|t| t.switch.active.get()).unwrap_or(false)
}

pub fn front_process() -> u32 {
    // SAFETY: ask for the owner of the foreground window, if it still exists.
    unsafe { owner(GetForegroundWindow()) }
}

/// Also catch borderless games that aren't in the list. A maximised window still has a taskbar or a frame.
pub fn full_screen() -> bool {
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    // SAFETY: the foreground handle can go away. Each call that uses it is checked.
    unsafe {
        let front = GetForegroundWindow();
        if front.is_null() || front == GetShellWindow() || front == GetDesktopWindow() { return false }
        let mut client = RECT::default();
        let mut origin = POINT::default();
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetClientRect(front, &mut client) == 0 || ClientToScreen(front, &mut origin) == 0
            || GetMonitorInfoW(MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST), &mut monitor) == 0 { return false }
        let screen = monitor.rcMonitor;
        origin.x <= screen.left && origin.y <= screen.top && origin.x + client.right >= screen.right && origin.y + client.bottom >= screen.bottom
    }
}

// A sent message can re-enter this window while another call is waiting.
// Give each dispatch its own slowest operation and restore its caller's.
#[derive(Clone, Copy, Default)]
struct Timing {
    work: &'static str,
    cost: Duration,
    covered: Duration,
}

impl Timing {
    fn include(&mut self, name: &'static str, cost: Duration) {
        if cost > self.cost { self.work = name; self.cost = cost; }
    }
}

thread_local! {
    static SLOWEST: Cell<Timing> = const { Cell::new(Timing { work: "", cost: Duration::ZERO, covered: Duration::ZERO }) };
    #[cfg(not(feature = "released"))]
    static HOLD: Cell<Option<&'static str>> = const { Cell::new(None) };
    static CLAIMED: Cell<bool> = const { Cell::new(false) };
    static REPORTED: RefCell<Vec<(&'static str, Instant)>> = const { RefCell::new(Vec::new()) };
}

// Compare only time spent outside nested calls. Otherwise the outer
// operation always wins, hiding the actual wait inside it.
pub(crate) fn timed<T>(work: &'static str, run: impl FnOnce() -> T) -> T {
    let mut parent = SLOWEST.take();
    let began = Instant::now();
    #[cfg(not(feature = "released"))]
    if HOLD.get() == Some(work) {
        HOLD.set(None);
        sleep(Duration::from_millis(1150));
    }
    let answer = run();
    let elapsed = began.elapsed();
    let nested = SLOWEST.take();
    parent.covered += elapsed;
    parent.include(nested.work, nested.cost);
    parent.include(work, elapsed.saturating_sub(nested.covered));
    SLOWEST.set(parent);
    answer
}

fn message_name(message: u32, w: usize) -> &'static str {
    match message {
        ICON => "icon input",
        WM_INPUT => "wheel",
        OPEN => "open",
        SETTINGS => "settings",
        #[cfg(feature = "jobs")]
        WAITING => "waiting icon",
        WIN_V_CHECK => "Windows shortcuts",
        SEARCH_READY => "Search is ready",
        WIN_START | WIN_START_READY => "Start",
        WM_TIMER if w == WIN_V_TIMER => "Windows shortcuts",
        WM_TIMER if w == LOOK_AGAIN => "devices",
        WM_TIMER if w == dock_wire::RETRY_TIMER => "taskbar retry",
        WM_TIMER if w == TRY_AGAIN => "add icon",
        WM_TIMER => "timer",
        WM_SETTINGCHANGE => "Windows settings",
        WM_DISPLAYCHANGE | WM_DPICHANGED => "display",
        WM_CLOSE | WM_ENDSESSION => "shutdown",
        WM_HOTKEY => "shortcut",
        switch::SET => "switch taskbars",
        switch::QUERY => "taskbar query",
        dock_wire::TAKEN => "take taskbar",
        dock_wire::WATCH_END | DOCK_EXITED => "taskbar exit",
        DOCK_STATUS => "taskbar status",
        #[cfg(not(feature = "released"))]
        0x806f => "fixture",
        _ => with_value(|t| {
            if message == t.taskbar_created { "Explorer restart" }
            else if message != t.dock_message { "window" }
            else { match w {
                dock_wire::FRAME => "dock frame",
                dock_wire::START => "dock Start",
                dock_wire::DOCK_VISIBLE | dock_wire::REFRESH_NETWORK => "network",
                dock_wire::ALWAYS_ON | dock_wire::ALWAYS_OFF => "save visibility",
                _ => "dock action",
            } }
        }).unwrap_or("window"),
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let parent = SLOWEST.take();
    let began = Instant::now();
    let cpu = thread_cpu();
    // SAFETY: unchanged arguments from Windows, on this window's thread.
    let answer = unsafe { dispatch(window, message, w, l) };
    let elapsed = began.elapsed();
    let mut detail = SLOWEST.replace(parent);
    if elapsed > Duration::from_secs(1) {
        CLAIMED.set(true);
        detail.include("dispatch", elapsed.saturating_sub(detail.covered));
        report_slow(message_name(message, w), message, elapsed, cpu, detail);
    }
    answer
}

fn thread_cpu() -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the pseudo-handle is for this thread and the four outputs are distinct.
    if unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) } == 0 { return None; }
    let ticks = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Some(ticks(kernel) + ticks(user))
}

fn report_slow(name: &'static str, message: u32, elapsed: Duration, cpu: Option<u64>, detail: Timing) {
    // Only static labels are keys. Never log window handles, parameters, or titles.
    let key = if detail.work == "dispatch" { name } else { detail.work };
    let report = REPORTED.with_borrow_mut(|last| {
        last.retain(|(_, at)| at.elapsed() < Duration::from_secs(60));
        if last.iter().any(|(label, _)| *label == key) { return false; }
        last.push((key, Instant::now()));
        true
    });
    if report {
        let cpu = cpu.zip(thread_cpu()).map(|(start, end)| end.saturating_sub(start) / 10_000);
        with(|t| {
            let engine = t.engine.clone();
            let _ = thread::Builder::new().name("tray timing".into()).spawn(move || {
                let cpu = cpu.map_or_else(|| "unavailable".into(), |ms| format!("{ms} ms"));
                engine.log().line(&format!("Slow tray message: {name} took {} ms ({message:#x}, {} {} ms), thread CPU {cpu}",
                    elapsed.as_millis(), detail.work, detail.cost.as_millis()));
            });
        });
    }
}

unsafe fn dispatch(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        ICON => with(|t| match l as u32 & 0xFFFF {
            // Decision (28 December 2026): either button opens the panel, as on the microphone's icon.
            // The panel has a separate button for the window.
            NIN_SELECT | KEY_SELECT | WM_CONTEXTMENU => t.clicked(w as i16 as i32, (w >> 16) as i16 as i32),
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => t.down.set(Some(When::now())),
            WM_MOUSEMOVE => t.wheel_on(),
            WM_MBUTTONUP => t.volume(QUIET),
            _ => {}
        }),
        WM_INPUT => {
            with(|t| t.wheel(l));
            // Windows asks for this, so it can let go of what it sent.
            return unsafe { DefWindowProcW(window, message, w, l) };
        }
        WM_NCCREATE => {
            // SAFETY: this is our own tray. Older versions don't set this property.
            unsafe {
                SetPropW(window, name("answers").as_ptr(), 1 as HANDLE);
                return DefWindowProcW(window, message, w, l);
            }
        }
        OPEN | TOOL => with(|t| accept(t, message, w, l)),
        WM_HOTKEY if w == DOCK_KEY && PRIVATE_BUILD => with(Tray::use_windows),
        switch::QUERY if PRIVATE_BUILD && w == 4 => with(|t| {
            if t.dock_notice.get() == switch::UPGRADE { t.save(Save::UpgradeShown); }
        }),
        switch::QUERY if PRIVATE_BUILD && matches!(w, 2 | 3) => return with_value(|t| t.taskbar_row(w == 3) as isize).unwrap_or(0),
        switch::QUERY if PRIVATE_BUILD && w == 1 => return with_value(|t| t.dock_notice.get() as isize).unwrap_or(0),
        switch::QUERY if PRIVATE_BUILD => return with_value(|t| t.switch.active.get() as isize).unwrap_or(0),
        switch::SET if PRIVATE_BUILD && w <= 1 => with(|t| t.request_dock(w == 1, l as u32)),
        WM_TIMER if w == switch::TIMEOUT && PRIVATE_BUILD => with(|t| {
            if !t.switch.active.get() && t.dock.borrow().is_some() { t.failed_dock(switch::TIME); }
        }),
        dock_wire::TAKEN => with(|t| {
            if t.returning_dock.get().is_some() { return; }
            let trial = t.dock.borrow().as_ref().filter(|d| d.confirmed(w as u32, l as HWND)).map(|d| (d.trial, d.pid()));
            if let Some((seconds, pid)) = trial {
                if seconds == 0 { t.save_taken(pid, t.manual_dock.replace(false)); }
                t.stable_dock.set(Some(Instant::now()));
                t.dock_notice.set(0);
                t.switch.finish(t.window, switch::ROCKER);
                if let Ok(mut h) = t.helpers.try_borrow_mut() { timed("check shortcuts", || h.check_win_v()); }
            }
        }),
        #[cfg(not(feature = "released"))]
        0x8070 if dock_session::fixture() => {
            // A stand-in for each nested wait. No Windows hooks, real
            // microphones or process snapshots on the practice desktop.
            let parts = ["full screen", "process list", "release hook", "probe Start", "read settings",
                "network", "sound", "microphone", "send to dock", "Shell_NotifyIconW"];
            if let Some(&part) = parts.get(w) {
                HOLD.set(Some(part));
            }
        }
        #[cfg(not(feature = "released"))]
        0x806f if dock_session::fixture() => sleep(Duration::from_secs(if w == 48 { 48 } else { 3 })),
        dock_wire::RESTORED if PRIVATE_BUILD => with(|t| {
            if t.recovering_dock.take().is_none() { return; }
            if t.engine.home().join(dock_wire::MARKER).exists() || dock_session::orphaned(t.engine.home()) {
                if t.dock.borrow().as_ref().is_none_or(|d| d.watcher_lost()) { t.recover_taskbar(); }
                return;
            }
            if t.dock.borrow().as_ref().is_some_and(|d| d.watcher_lost()) {
                t.failed_dock(t.returning_dock.get().unwrap_or(switch::WATCHER));
            } else if t.switch.take_on() {
                t.request_dock(true, 0);
            } else { t.restore_then_resume(false); }
        }),
        dock_session::SAVED if PRIVATE_BUILD => with(|t| {
            while let Some(heard) = t.saves.next(Duration::ZERO) { t.save_heard(heard); }
        }),
        WM_TIMER if w == dock_session::MENU_OFF && PRIVATE_BUILD => with(|t| {
            unsafe { KillTimer(t.window, dock_session::MENU_OFF); }
            if t.menu_off.get().is_some() { t.use_windows(); }
        }),
        dock_wire::RETURN_FAILED => with(|t| {
            if t.dock.borrow().as_ref().is_some_and(|d| d.confirmed(w as u32, l as HWND)) {
                if t.dock.borrow().as_ref().is_some_and(|d| d.stopped()) {
                    return t.failed_dock(t.returning_dock.get().unwrap_or(switch::WATCHER));
                }
                t.return_delayed();
            }
        }),
        WM_TIMER if w == dock_wire::RETRY_TIMER && PRIVATE_BUILD => with(|t| {
            // A cancelled timer or fallback may have already posted a message.
            // Windows timers can arrive a clock tick before Instant's
            // deadline. Ignoring that tick would double the entire delay.
            if t.retry_due.get().is_none_or(|at| at.saturating_duration_since(Instant::now()) > Duration::from_millis(50)) {
                return;
            }
            t.retry_due.set(None);
            unsafe { KillTimer(t.window, dock_wire::RETRY_TIMER); }
            if t.retry_armed.replace(false) && t.dock.borrow().is_none() {
                t.resume_dock.set(true);
                t.restore_then_resume(false);
            }
        }),
        dock_wire::TRAY_PING if PRIVATE_BUILD => with(|t| {
            if t.dock.borrow().as_ref().is_some_and(|d| d.confirmed(w as u32, l as HWND)) {
                unsafe { PostMessageW(l as HWND, dock_wire::TRAY_PONG, w, t.window as isize); }
            }
        }),
        dock_session::WATCH_LAUNCHED => with(|t| {
            let result = t.dock.borrow_mut().as_mut().map(|d| d.launched(window, w as u32));
            if let Some(Err(error)) = result {
                if error.kind() == std::io::ErrorKind::NotConnected {
                    t.engine.log().line("Start didn’t respond. Keeping Windows’ taskbar.");
                    return t.failed_dock(switch::START);
                }
                t.engine.log().line(&format!("Taskbar watcher unavailable: {error}"));
                t.failed_dock(switch::WATCHER);
            }
        }),
        dock_wire::WATCH_READY => {
            let mut ok = false;
            with(|t| ok = t.returning_dock.get().is_none() && t.dock.try_borrow_mut().ok().and_then(|mut d| d.as_mut().map(|d| d.accept(w as u32, l as HWND))).unwrap_or(false));
            return ok as isize;
        }
        dock_wire::WATCH_END => with(|t| t.dock_exited(w as u32, Some(l as u32))),
        dock_wire::TRIAL if PRIVATE_BUILD && (1..=300).contains(&w) => {
            let mut ok = false;
            with(|t| {
                if t.dock.borrow().is_none() && !t.retry_armed.get() && t.deciding.get().is_none() && t.recovering_dock.borrow().is_none()
                    && !t.engine.home().join(dock_wire::MARKER).exists() {
                    t.manual_dock.set(false);
                    t.open_dock();
                    if let Some(dock) = t.dock.borrow_mut().as_mut() { dock.trial = w as u64; ok = true; }
                }
            });
            return ok as isize;
        }
        crate::pickers::OPEN => with(|t| {
            if let Ok(helpers) = t.helpers.try_borrow() {
                crate::pickers::serve(helpers.page_sources(), w as u32, l as u32);
            }
        }),
        WM_HOTKEY => with(|t| t.helpers.borrow().pressed(w)),
        TOGGLE_DOCK => with(Tray::toggle_dock),
        DOCK_EXITED => with(|t| t.dock_exited(w as u32, None)),
        DOCK_STATUS => with(|t| t.dock_status(w)),
        LISTENING => with(Tray::listening),
        OUTPUT_KEYS => with(|t| t.helpers.borrow_mut().pick_output_keys()),
        START_VISIBILITY => with(|t| t.notify_dock(if w == 0 { dock_wire::START_CLOSED } else { dock_wire::START_OPENED })),
        WIN_START => with(|t| {
            if let Ok(helpers) = t.helpers.try_borrow() { helpers.start_menu(); }
            else {
                // Windows' own Start never saw this press, so it's tried again soon. Posting it straight back would go round
                // without a pause while something else holds the helpers, and nothing else would get a turn.
                // SAFETY: this tray's own window and timer.
                unsafe { SetTimer(window, START_AGAIN, 50, None); }
            }
        }),
        WIN_START_READY => with(|t| {
            if let Ok(mut helpers) = t.helpers.try_borrow_mut() { helpers.start_ready(); }
            else {
                // SAFETY: this tray's own window and timer.
                unsafe { SetTimer(window, READY_AGAIN, 50, None); }
            }
        }),
        // The stand-in dock's Quick controls button.
        #[cfg(not(feature = "released"))]
        m if m == WM_APP + 18 && w == 3 && desk_control::fake::on() => with(|t| {
            let (x, y) = desk_mic::screens::Handle::DOCK;
            t.clicked(x, y);
        }),
        #[cfg(not(feature = "released"))]
        m if m == WM_APP + 18 && desk_control::fake::on() => with(|t| {
            if let Ok(mut h) = t.helpers.try_borrow_mut() {
                h.set_dock(w != 0);
                if w == 2 { h.dock_drawn(); }
            }
        }),
        SEARCH_READY | WM_TIMER if message == SEARCH_READY || w == SEARCH_READY as usize => with(|t| {
            // SAFETY: this is the tray's own window and timer.
            unsafe { KillTimer(window, SEARCH_READY as usize); }
            if let Ok(mut helpers) = t.helpers.try_borrow_mut() {
                helpers.search_ready();
            } else {
                // SAFETY: the same.
                unsafe { SetTimer(window, SEARCH_READY as usize, 50, None); }
            }
        }),
        WIN_V_CHECK | WM_TIMER if message == WIN_V_CHECK || w == WIN_V_TIMER => with(|t| {
            if let Ok(mut helpers) = t.helpers.try_borrow_mut() {
                timed("check shortcuts", || helpers.check_win_v());
            } else if message == WIN_V_CHECK {
                // A first opt-in can arrive before there's a timer to try again.
                // SAFETY: this is the tray's own window and timer.
                unsafe { SetTimer(window, WIN_V_TIMER, 1000, None); }
            }
        }),
        #[cfg(not(feature = "released"))]
        m if m == WM_APP + 14 && desk_control::fake::on() => {
            return with_value(|t| t.helpers.borrow().try_chord(w, l)).unwrap_or(false) as LRESULT;
        }
        #[cfg(not(feature = "released"))]
        m if m == WM_APP + 15 && desk_control::fake::on() => {
            with(|t| t.helpers.borrow().try_history(w != 0));
        }
        CLIPS => with(|t| t.helpers.borrow().pressed(helpers::CLIPS)),
        MIC => with(|t| t.helpers.borrow().open_mic()),
        PRIORITY => PRIORITY_CHANGED.store(true, std::sync::atomic::Ordering::Relaxed),
        LEFT => with(|t| {
            let now = When::now();
            let heard = t.heard.take().is_some_and(|at| now.since(at) < SLOW_CLICK.as_millis() as i64);
            // Whatever was pressed meanwhile closed it, or can't be told from what did.
            t.again.set(None);
            t.left.set(Some((now, if !heard && t.pointer_was_on_icon() { SLOW_CLICK } else { SAME_CLICK })));
        }),
        SHOWN if w != 0 => with(|t| {
            PanelStart::shown(&t.panel_start, w as u32);
        }),
        SHOWN => with(Tray::window_shown),
        PUT_AWAY => with(|t| t.panel_put_away(w as u32)),
        CLICKED => with(Tray::open_if_shut),
        // The window waits for this one, so it's never kept waiting for something that's busy.
        SEARCH_KEYS => {
            let words = with_value(|t| t.helpers.try_borrow().ok().filter(|h| !h.search_starting()).map(|h| h.search_words())).flatten();
            return words.and_then(|words| helpers::SEARCH_WORDS.iter().position(|w| *w == words)).map_or(0, |n| n as LRESULT + 1);
        }
        #[cfg(feature = "jobs")]
        WAITING => with(|t| {
            let (dot, says) = waiting::shows(w);
            if t.dot.replace(dot) != dot || *t.says.borrow() != says {
                t.says.replace(says);
                t.tell(NIM_MODIFY);
            }
        }),
        ICON_DONE => with(Tray::icon_ready),
        SETTINGS => with(|t| t.read_settings(true)),
        SETTINGS_DONE => with(Tray::settings_ready),
        NETWORK_DONE => with(|t| {
            if let Some((pid, state)) = t.networks.latest()
                && let Some(dock) = t.dock.borrow().as_ref().filter(|d| d.pid() == pid) {
                dock.send_network(t.window, state);
            }
        }),
        FORGET => with(|t| t.helpers.borrow().forget()),
        // He can have it leave the clock when the window closes.
        CLOSED => with(|t| {
            edge_bar::rescue_soon(t.engine.home());
            if t.reopened() {
                return;
            }
            if t.may_leave() {
                // He may have asked for the window again already, and that's waiting behind this. So LEAVE is heard after it.
                // SAFETY: `window` is the one Windows called this function for.
                unsafe { PostMessageW(window, LEAVE, 0, 0) };
            }
        }),
        LEAVE if with_value(Tray::may_leave).unwrap_or(false) => {
            // SAFETY: the same window, and nothing of the tray is borrowed here.
            unsafe { SendMessageW(window, WM_CLOSE, WINDOW_SHUT, 0) };
        }
        WM_WTSSESSION_CHANGE if w as u32 == WTS_SESSION_LOCK => with(|t| t.send(Job::Locked)),
        WM_WTSSESSION_CHANGE if w as u32 == WTS_SESSION_UNLOCK => {
            desk_control::win_v::beat(); // the tray is here, so his first keys are Rocker's
            with(|t| {
                t.send(Job::Unlocked);
                t.notify_dock(dock_wire::UNLOCKED);
            })
        }
        WM_POWERBROADCAST if w as u32 == PBT_APMRESUMEAUTOMATIC => {
            desk_control::win_v::beat();
            with(|t| t.send(Job::PutBack))
        }
        // Windows says this many times for one plug, and a device needs a moment before it answers.
        // SAFETY: a timer on the window Windows called this function for, under a number of our own.
        WM_DEVICECHANGE => unsafe {
            SetTimer(window, LOOK_AGAIN, 1500, None);
            return 1;
        },
        WM_TIMER if w == HEARD => with(|t| {
            let heard = t.brought.borrow().as_ref().map(|(asked, wanted)| (asked.heard(), *wanted, asked.takes_long()));
            if let Some((None, _, long)) = heard {
                // It's looked at again, for as long as the window is busy.
                // SAFETY: the same timer, on the same window.
                if long { unsafe { SetTimer(window, HEARD, 250, None) }; }
                return;
            }
            // SAFETY: the same timer, on the same window.
            unsafe { KillTimer(window, HEARD) };
            t.brought.replace(None);
            if let Some((Some(false), wanted, _)) = heard {
                t.show_again(wanted);
            }
        }),
        WM_TIMER if w == LOOK_AGAIN => with(|t| {
            // SAFETY: the same timer, on the same window.
            unsafe { KillTimer(window, LOOK_AGAIN) };
            t.send(Job::Devices);
            timed("device refresh", || t.helpers.borrow().devices_changed());
        }),
        WM_DPICHANGED | WM_DISPLAYCHANGE => with(|t| {
            t.wheel_off();
            t.tell(NIM_MODIFY);
            t.one_screen_again();
        }),
        // Windows has gone light or dark, and with it the taskbar, or us, or both. It says this for a lot of other things too.
        WM_SETTINGCHANGE => with(|t| {
            if w == SPI_SETWORKAREA as usize {
                t.wheel_off();
                t.one_screen_again();
            }
            t.read_settings(false);
        }),
        WM_TIMER if w == START_AGAIN || w == READY_AGAIN => {
            // SAFETY: this tray's own timer, and a message with no pointers to this same tray.
            unsafe {
                KillTimer(window, w);
                PostMessageW(window, if w == START_AGAIN { WIN_START } else { WIN_START_READY }, 0, 0);
            }
        }
        WM_TIMER if w == TRY_AGAIN => with(Tray::add),
        WM_TIMER if w == KEYS_AGAIN => with(|t| t.helpers.borrow_mut().ask_for_shortcuts()),
        // Windows is shutting down, or he's signing out. It can end us as soon as this returns, so what's only in memory is
        // saved right here.
        WM_ENDSESSION => {
            if w != 0 {
                with(|t| {
                    t.cancel_retry();
                    let ending = t.dock.borrow_mut().take();
                    if let Some(dock) = ending {
                        if dock.trial == 0 { t.save_stop(false); }
                        dock.sign_out();
                        t.stop_dock();
                    }
                    t.helpers.borrow_mut().stop();
                    t.finish_saves();
                    t.engine.log().line("ok saved, because Windows is closing");
                });
                // SAFETY: `window` is the one Windows called this function for.
                unsafe { PostMessageW(window, WM_CLOSE, WINDOWS_ENDING, 0) };
            }
        }
        // SAFETY: `window` is the one Windows called this function for, and it's ended here, on the thread that made it.
        WM_CLOSE => unsafe {
            SetPropW(window, name("ending").as_ptr(), 1 as HANDLE);
            if w != WINDOW_SHUT {
                single::say_off(single::asked_at());
            }
            with(|t| {
                t.quit.set(t.quit.get().or_else(|| Some(single::asked_at())));
                t.engine.log().line(match w {
                    HE_CHOSE => "quitting: Turn Rocker off was chosen",
                    QUIT_ASKED => "quitting: an update or a command asked",
                    WINDOW_SHUT => "quitting: its window closed, and it isn't set to stay by the clock",
                    WINDOWS_ENDING => "quitting: Windows is closing",
                    _ => "quitting: another program closed it",
                });
                t.cancel_retry();
                if let Some(dock) = t.dock.borrow().as_ref() {
                    if let Some(words) = dock.undrawn() { t.engine.log().line(&words); }
                    if dock.trial == 0 { t.save_stop(false); }
                    // Both processes watch the tray's handle. Leave them
                    // alive to finish the return even if Explorer is busy.
                    dock.return_now(t.window);
                }
                if let Ok(mut helpers) = t.helpers.try_borrow_mut() { helpers.release_win_v(); }
                t.wheel_off();
                t.tell(NIM_DELETE);
                // Usually an immediate delete. Don't wait for a hung Explorer.
                t.icons.finish(Duration::from_millis(250));
                t.finish_saves();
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
                    match w as i32 {
                        // Only what the starter asked for. He may have asked for another page since.
                        single::NO_LONGER => {
                            t.wanted.set(t.wanted.get().and_then(Wanted::without_running_now));
                            let brought = t.brought.take().and_then(|(asked, wanted)| Some((asked, wanted.without_running_now()?)));
                            t.brought.replace(brought);
                        }
                        tab => t.show(Some(tab)),
                    }
                }
                if message != 0 && message == t.taskbar_created {
                    t.new_taskbar.set(Some(Instant::now()));
                    if PRIVATE_BUILD && t.dock.borrow().is_none() {
                        t.restore_then_resume(true);
                        t.retry_sooner();
                    }
                    else if PRIVATE_BUILD && t.switch.active.get() && t.dock.borrow().as_ref().is_some_and(|d| d.watcher_lost()) {
                        t.recover_taskbar();
                    }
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

/// How long after the panel has gone the click that closed it can still be heard.
const SAME_CLICK: Duration = Duration::from_millis(150);
/// The same with the pointer on the icon, where it was most likely the icon that was clicked. Explorer passes a click on late
/// when the PC is busy.
const SLOW_CLICK: Duration = Duration::from_secs(1);

/// When something reached the tray.
///
/// Decision (29 December 2026): these go by when each message was sent. By when they were read, a tray that was held up took a
/// click from seconds later for the one that had closed the panel, and he had to click again. Windows doesn't keep the time of
/// a message that another program sends straight in, as Explorer can, so against one of those it's still when each was read.
#[derive(Clone, Copy)]
struct When {
    sent: Option<i32>,
    read: Instant,
}

impl When {
    /// For the message the tray is on now.
    fn now() -> When {
        // SAFETY: it only reads.
        let straight_in = unsafe { InSendMessage() } != 0;
        When { sent: (!straight_in).then(single::asked_at), read: Instant::now() }
    }

    /// How many milliseconds this came after that. Less than 0 when it came before.
    fn since(self, that: When) -> i64 {
        match (self.sent, that.sent) {
            (Some(this), Some(that)) => this.wrapping_sub(that) as i64,
            _ if self.read >= that.read => (self.read - that.read).as_millis() as i64,
            _ => -((that.read - self.read).as_millis() as i64),
        }
    }
}

/// A slow launch should not make a second copy compete for the panel lock.
/// Only suppress a duplicate while this exact child is starting.
#[derive(Clone, Copy)]
struct PanelStart {
    pid: u32,
    at: Instant,
}

impl PanelStart {
    fn shown(pending: &Cell<Option<Self>>, pid: u32) {
        if pending.get().is_some_and(|p| p.pid == pid) { pending.set(None); }
    }

    fn waiting(self, now: Instant, alive: bool) -> bool {
        alive && now.duration_since(self.at) < Duration::from_secs(12)
    }
}

/// The window has been told to close, at this time. It's written on the tray's own window and not sent, so a tray that's held up
/// knows it before it gets to anything he asked for meanwhile.
pub fn window_closing(at: i32) {
    let Some(tray) = running() else { return };
    // SAFETY: the name ends in zero, and it's only a number. The bit above it tells the time 0 from nothing at all.
    unsafe { SetPropW(tray, name("closed").as_ptr(), (1usize << 32 | at as u32 as usize) as HANDLE) };
}

/// Whether he closed the window after he asked for it, by when each was sent. Windows' milliseconds start over after 49 days, so
/// a window he closed more than a minute later than that isn't about this.
fn closed_since(asked: i32, closed: i32) -> bool {
    (1..60_000).contains(&closed.wrapping_sub(asked))
}

pub fn panel_shown() {
    if let Some(tray) = running() {
        // SAFETY: our process ID distinguishes the panel from the main window.
        unsafe { PostMessageW(tray, SHOWN, std::process::id() as usize, 0); }
    }
}

/// He has closed the panel with Esc or its X, at this time. Only from the panel's own program. Which panel and when are written
/// on the tray's own window, as in `window_closing`.
pub fn panel_put_away(at: i32) {
    let Some(tray) = running() else { return };
    let (panel, at) = (std::process::id() as usize, at as u32 as usize);
    // SAFETY: the name ends in zero, and only numbers go in.
    unsafe {
        SetPropW(tray, name("panel-closed").as_ptr(), (panel << 32 | at) as HANDLE);
        PostMessageW(tray, PUT_AWAY, panel, 0);
    }
}

/// Whether the panel is on the screen now. One that's opening or closing isn't.
pub fn panel_shows() -> bool {
    // SAFETY: the name ends in zero, and Windows gives back a window or nothing. Nothing is asked of a window that isn't there.
    unsafe {
        let panel = FindWindowW(null(), wide("Rocker panel").as_ptr());
        !panel.is_null() && IsWindowVisible(panel) != 0
    }
}

/// Whether a press that found the panel still up came after he had closed it, by when each was sent. The panel can stay up for
/// hours after such a press, so `closed_since` and its minute won't do.
fn came_after(press: i32, closed: i32) -> bool {
    press.wrapping_sub(closed) >= 0
}

/// Whether this click on the icon is the one that closed the panel, by being a click on something else. `down` is when the
/// button went down, and `left` is when the panel closed, and how late that can be for one that closed it.
fn closed_it(down: Option<When>, left: Option<(When, Duration)>) -> bool {
    down.is_some_and(|down| left.is_some_and(|(left, late)| down.since(left) <= late.as_millis() as i64))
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

fn retry_seconds(attempts: u8) -> u32 {
    match attempts {
        0..=2 => 15,
        3 => 30,
        4 => 60,
        5 => 120,
        6 => 240,
        _ => 300,
    }
}

impl Tray {
    fn taskbar_row(&self, quick: bool) -> usize {
        let active = self.switch.active.get();
        let dock = self.dock.try_borrow().ok();
        let child = dock.as_deref().and_then(Option::as_ref);
        if self.returning_dock.get().is_some() || self.recovering_dock.borrow().is_some()
            || child.is_some_and(Dock::returning)
            || (child.is_none() && !active && self.engine.home().join(dock_wire::MARKER).exists())
        {
            if self.switch.queued() || self.retry_armed.get()
                || (self.resume_dock.get() && self.wanted_dock.get() != Some(false)) {
                return switch::RESUMING;
            }
            return if self.delayed_return.get() && active && child.is_some_and(|d| !d.stopped()) {
                switch::DELAYED
            } else { switch::RESTORE };
        }
        if active { return switch::ROCKER; }
        if self.deferred_dock.get() { return switch::WAITING; }
        if self.retry_armed.get() { return switch::RETRYING; }
        if child.is_some() || self.deciding.get().is_some() { return switch::STARTING; }
        let notice = self.dock_notice.get();
        if notice == switch::UPGRADE && !quick { return switch::WINDOWS; }
        if notice == switch::MULTIPLE && self.wanted_dock.get() == Some(true) { return switch::PAUSED; }
        notice
    }

    fn restore_then_resume(&self, retry_setting: bool) {
        if self.dock.borrow().is_some() { return; }
        let home = self.engine.home();
        // Repair comes first, so say now whether Rocker's comes back after it. Every other answer comes with a save.
        if self.wanted_dock.get().is_none() && home.join(dock_wire::MARKER).exists() { self.wanted_dock.set(dock_session::choice(home).ok()); }
        if home.join(dock_wire::MARKER).exists()
            || (retry_setting && (home.join(dock_session::OWED).exists() || dock_session::orphaned(home))) {
            return self.recover_taskbar();
        }
        if self.recovering_dock.borrow().is_some() || !self.resume_dock.replace(false) { return; }
        if !dock_session::offered() { return; }
        self.deciding.set(Some(self.save_number()));
        self.save(Save::Resume(self.asked_saves.get()));
    }

    fn save_number(&self) -> u32 {
        self.asked_saves.set(self.asked_saves.get().wrapping_add(1));
        self.asked_saves.get()
    }

    fn save(&self, save: Save) {
        self.switch.saving.set(true);
        self.saves.ask(save);
    }

    fn save_taken(&self, pid: u32, manual: bool) {
        let before = self.wanted_dock.get();
        if manual { self.wanted_dock.set(Some(true)); }
        self.save(Save::Taken { pid, manual, before });
    }

    /// An answer from the thread that saves. The dock opens or goes only on one that nothing newer has replaced.
    fn save_heard(&self, heard: Heard) {
        let unsaved = |error: &std::io::Error| self.engine.log().line(&format!("Couldn’t save Rocker’s taskbar setting: {error}"));
        match heard {
            Heard::Resume(id, answer) => {
                if self.deciding.get() != Some(id) { return; }
                self.deciding.set(None);
                if let Ok(answer) = &answer { self.wanted_dock.set(Some(matches!(answer, Resume::On | Resume::Crashed))); }
                match answer {
                    Ok(Resume::On) => {
                        if self.recovering_dock.borrow().is_some() || self.engine.home().join(dock_wire::MARKER).exists() {
                            // Windows' taskbar needs help first. Ask again after that, and don't let this one count as a crash.
                            self.save_stop(false);
                            self.resume_dock.set(true);
                            return self.restore_then_resume(false);
                        }
                        self.manual_dock.set(false);
                        self.open_dock();
                    }
                    Ok(Resume::Off) => (),
                    Ok(Resume::Upgraded) => self.dock_notice.set(switch::UPGRADE),
                    Ok(Resume::Crashed) => {
                        self.dock_notice.set(switch::CRASHED);
                        self.engine.log().line(switch::notice(switch::CRASHED));
                    }
                    Err(e) => {
                        self.engine.log().line(&format!("Couldn’t read Rocker’s taskbar choice: {e}"));
                        self.retry_later(switch::SAVE);
                    }
                }
            }
            Heard::Lost(id, answer) => {
                if self.deciding.get() != Some(id) { return; }
                self.deciding.set(None);
                self.dock_lost(answer);
            }
            Heard::Done(save, saved) => {
                if let Err(error) = &saved { unsaved(error); }
                match save {
                    Save::Taken { pid, manual, before } if saved.is_err() => {
                        if manual { self.wanted_dock.set(before); }
                        if self.returning_dock.get().is_none() && self.dock.borrow().as_ref().is_some_and(|d| d.pid() == pid) {
                            self.switch.reopen();
                            self.failed_dock(switch::SAVE);
                        }
                    }
                    // Only while Off is still the last thing he asked for.
                    Save::Ended { forget: true } if self.wanted_dock.get() == Some(false) => {
                        if saved.is_err() { self.dock_notice.set(switch::UNSAVED); }
                        else if self.dock_notice.get() == switch::UNSAVED { self.dock_notice.set(0); }
                    }
                    Save::UseWindows(id) if self.menu_off.get() == Some(id) => {
                        self.menu_off.set(None);
                        if saved.is_ok() { self.use_windows(); } else { self.notify_dock(dock_wire::SHOW_SAVE_ERROR); }
                    }
                    Save::Always(on) => self.notify_dock(match (saved.is_ok(), on) {
                        (true, true) => dock_wire::APPLY_ALWAYS_ON,
                        (true, false) => dock_wire::APPLY_ALWAYS_OFF,
                        _ => dock_wire::SHOW_VISIBILITY_ERROR,
                    }),
                    Save::UpgradeShown if saved.is_ok() && self.dock_notice.get() == switch::UPGRADE => self.dock_notice.set(0),
                    _ => (),
                }
                if !self.saves.waiting() { self.switch.saved(); }
            }
        }
    }

    /// Quitting and signing out wait for the last save, for 2 seconds at most. Windows ends a program that takes 5 to sign out,
    /// and a dead disk mustn't keep Rocker from closing. What isn't on the disk by then is lost, and the log says so.
    fn finish_saves(&self) {
        let first = self.saves_end.get();
        let end = first.unwrap_or_else(|| Instant::now() + Duration::from_secs(2));
        self.saves_end.set(Some(end));
        while self.saves.waiting() {
            match self.saves.next(end.saturating_duration_since(Instant::now())) {
                Some(Heard::Done(_, Err(error))) => self.engine.log().line(&format!("Couldn’t save Rocker’s taskbar setting: {error}")),
                Some(_) => (),
                None => {
                    if first.is_none() {
                        self.engine.log().line("Couldn’t save Rocker’s taskbar setting: the disk took over 2 seconds, and Rocker was closing");
                    }
                    break;
                }
            }
        }
        self.switch.saved();
    }

    fn recover_taskbar(&self) {
        let home = self.engine.home().to_owned();
        if !home.join(dock_wire::MARKER).exists() && !home.join(dock_session::OWED).exists() && !dock_session::orphaned(&home) { return; }
        if let Some(worker) = self.recovering_dock.borrow().as_ref() {
            worker.unpark();
            return;
        }
        let tray = self.window as isize;
        let worker = thread::spawn(move || {
            // A setting alone gets one attempt. Keep trying while the
            // marker or the hidden, clipped shell still needs attention.
            while !dock_session::restore(&home) && (home.join(dock_wire::MARKER).exists() || dock_session::orphaned(&home)) {
                thread::park_timeout(Duration::from_secs(5));
            }
            unsafe { PostMessageW(tray as HWND, dock_wire::RESTORED, 0, 0); }
        });
        *self.recovering_dock.borrow_mut() = Some(worker.thread().clone());
    }

    fn cancel_retry(&self) {
        self.resume_dock.set(false);
        // What it was about to come back as is noted as running. Nothing is, so the next start mustn't take that for a crash.
        if self.deciding.take().is_some() { self.save_stop(false); }
        self.retry_armed.set(false);
        self.retry_due.set(None);
        unsafe { KillTimer(self.window, dock_wire::RETRY_TIMER); }
    }

    /// Rocker's taskbar works with one screen, and a second one made it go. It's how he has it, so it comes back when that screen has
    /// gone. Windows says that a few times in a row, and its own bars take a moment, so this waits for that.
    fn one_screen_again(&self) {
        if !PRIVATE_BUILD || self.dock_notice.get() != switch::MULTIPLE || self.dock.borrow().is_some() || self.retry_armed.get()
            || self.returning_dock.get().is_some() || self.recovering_dock.borrow().is_some() || dock_session::multiple(self.engine.home()) { return; }
        // SAFETY: the tray's own window and timer.
        if unsafe { SetTimer(self.window, dock_wire::RETRY_TIMER, 3000, None) } == 0 { return; }
        self.dock_notice.set(0);
        self.retry_dock.set(0);
        self.retry_armed.set(true);
        self.retry_due.set(Some(Instant::now() + Duration::from_secs(3)));
        self.engine.log().line("One screen again. Rocker’s taskbar comes back in 3 seconds.");
    }

    /// Windows' taskbar is what the last try was waiting for, as at sign-in when Rocker is there before Explorer. So don't sit out
    /// the rest of the wait. Once for each time Windows says so, or an Explorer that keeps ending would use up the tries.
    fn retry_sooner(&self) {
        let Some(due) = self.retry_due.get() else { return };
        let sooner = Instant::now() + Duration::from_secs(1);
        if self.new_taskbar.take().is_none() || due <= sooner { return; }
        // SAFETY: the same timer, on the tray's own window. If it can't be set, the one that's running stays.
        if unsafe { SetTimer(self.window, dock_wire::RETRY_TIMER, 1000, None) } != 0 {
            self.retry_due.set(Some(sooner));
        }
    }

    fn retry_later(&self, code: usize) {
        let reason = match code {
            switch::START => "Start didn’t answer",
            switch::TIME => "Rocker’s taskbar took too long",
            switch::WATCHER => "Explorer or the recovery watcher wasn’t ready",
            switch::SAVE => "Taskbar choice unavailable",
            switch::MISSING | switch::SHORTCUT | switch::FAILED => "Taskbar startup unavailable",
            _ => return,
        };
        if self.retry_armed.get() || matches!(self.dock_notice.get(), switch::MULTIPLE | switch::RESHOWN | switch::CRASHED | switch::UNSAVED) {
            return;
        }
        // Only a previously confirmed choice can authorize a retry. A
        // temporarily inaccessible file is checked again before every take.
        if self.wanted_dock.get() == Some(false) { return; }
        let n = self.retry_dock.get();
        // Windows can also say it while the try that just failed was still going.
        let new = self.new_taskbar.take().is_some_and(|at| at.elapsed() < Duration::from_secs(15));
        let seconds = if new { 1 } else { retry_seconds(n) };
        let delay = Duration::from_secs(seconds.into());
        self.retry_due.set(Some(Instant::now() + delay));
        if unsafe { SetTimer(self.window, dock_wire::RETRY_TIMER, seconds * 1000, None) } == 0 {
            let tray = self.window as isize;
            if thread::Builder::new().name("retry taskbar".into()).spawn(move || {
                sleep(delay);
                unsafe { PostMessageW(tray as HWND, WM_TIMER, dock_wire::RETRY_TIMER, 0); }
            }).is_err() {
                self.retry_due.set(None);
                self.dock_notice.set(code);
                self.engine.log().line("Couldn’t schedule a taskbar retry. The saved choice is unchanged.");
                return;
            }
        }
        self.retry_dock.set(n.saturating_add(1));
        self.retry_armed.set(true);
        self.engine.log().line(&format!("{reason}. Retrying in {seconds} second{}.", if seconds == 1 { "" } else { "s" }));
    }

    fn open_dock(&self) {
        if self.dock.borrow().is_some() { return; }
        let fake = desk_control::fake::folder().is_some();
        if fake && !dock_session::fixture() {
            return self.failed_dock(switch::FAILED);
        }
        if dock_session::multiple(self.engine.home()) {
            self.dock_notice.set(switch::MULTIPLE);
            self.engine.log().line(switch::notice(switch::MULTIPLE));
            return self.failed_dock(switch::FAILED);
        }
        // The dock saves Windows' setting first, and it has to be his own.
        edge_bar::hand_over(self.engine.home());
        match timed("launch taskbar", || Dock::start(self.window, self.engine.home(), fake)) {
            Ok(dock) => {
                unsafe { SetTimer(self.window, switch::TIMEOUT, 15000, None); }
                *self.dock.borrow_mut() = Some(dock);
                self.helpers.borrow_mut().set_dock(true);
                if !fake && !self.dock_key.get() {
                    // Safety: a hotkey on the tray's own window. Windows retains it if another app owns it.
                    let registered = unsafe { RegisterHotKey(self.window, DOCK_KEY as i32, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, b'D' as u32) } != 0;
                    self.dock_key.set(registered);
                    if !registered {
                        self.engine.log().line("Ctrl+Alt+D unavailable. Keeping Windows’ taskbar.");
                        self.failed_dock(switch::SHORTCUT);
                    }
                }
            }
            Err(error) => {
                self.failed_dock(if error.kind() == std::io::ErrorKind::NotFound { switch::MISSING } else { switch::FAILED });
                self.engine.log().line(&format!("Couldn’t start Rocker’s taskbar: {error}"));
            }
        }
    }

    fn notify_dock(&self, operation: usize) {
        if let Some(dock) = self.dock.borrow().as_ref() {
            dock.notify(self.dock_message, operation, self.window);
        }
    }

    fn stop_dock(&self) {
        // First, because the rest waits for other programs, and until then the Windows key would open nothing.
        self.helpers.borrow_mut().set_dock(false);
        // Evaluate only when a session ends. No timer while stable.
        if self.stable_dock.take().is_some_and(|at| at.elapsed() >= Duration::from_secs(600)) {
            self.retry_dock.set(0);
        }
        self.deferred_dock.set(false);
        self.returning_dock.set(None);
        self.delayed_return.set(false);
        self.dock_presence.set(dock_wire::DOCK_VISIBLE);
        self.update_corner();
        let dock = self.dock.borrow_mut().take();
        let independent = dock.as_ref().is_some_and(|d| d.returning() && !d.watcher_lost());
        if let Some(mut dock) = dock {
            if let Some(words) = dock.undrawn() { self.engine.log().line(&words); }
            timed("stop taskbar", || dock.stop(self.dock_message, self.window));
        }
        let home = self.engine.home();
        if !independent && (home.join(dock_wire::MARKER).exists() || dock_session::orphaned(home)) { self.recover_taskbar(); }
        if self.dock_key.replace(false) { unsafe { UnregisterHotKey(self.window, DOCK_KEY as i32); } }
    }

    fn use_windows(&self) {
        self.request_dock(false, 0);
    }

    fn save_stop(&self, forget: bool) {
        if forget { self.wanted_dock.set(Some(false)); }
        self.save(Save::Ended { forget });
    }

    fn return_delayed(&self) {
        self.delayed_return.set(true);
        let usable = self.switch.active.get() && self.dock.borrow().as_ref().is_some_and(|d| !d.stopped());
        self.switch.finish(self.window, switch::RESTORE);
        self.switch.active.set(usable);
        if usable { self.notify_dock(dock_wire::SHOW_RETURN_ERROR); }
        else if let Ok(mut h) = self.helpers.try_borrow_mut() { timed("check shortcuts", || h.check_win_v()); }
    }

    fn failed_dock(&self, code: usize) {
        let marker = self.engine.home().join(dock_wire::MARKER);
        let trial = self.dock.borrow().as_ref().is_some_and(|d| d.trial != 0);
        if code == switch::WINDOWS && !trial { self.save_stop(true); }

        // Remember the requested outcome, not a latch. Every press can
        // wake recovery again. Keep a usable dock until Windows is back.
        // A missing record doesn't release an active watcher from its
        // handover. Let it confirm Windows before stopping the dock.
        if self.dock.borrow().as_ref().is_some_and(|d| !d.stopped()
            && (marker.exists() || (self.switch.active.get() && d.watching() && !d.watcher_lost()))) {
            unsafe { KillTimer(self.window, switch::TIMEOUT); }
            self.returning_dock.set(Some(code));
            if self.dock.borrow().as_ref().is_some_and(|d| d.return_now(self.window)) { return; }
            self.recover_taskbar();
            self.return_delayed();
            return;
        }
        if !trial && code != switch::WINDOWS {
            if !self.switch.waiting() && self.dock_notice.get() == 0 { self.dock_notice.set(code); }
            self.save_stop(false);
        }
        self.stop_dock();
        self.switch.finish(self.window, if marker.exists() { switch::RESTORE } else { code });
        if self.switch.queued() {
            if self.recovering_dock.borrow().is_none() && self.switch.take_on() { self.request_dock(true, 0); }
        } else if !trial { self.retry_later(code); }
    }

    fn toggle_dock(&self) {
        let wanted = self.dock.borrow().is_none();
        self.request_dock(wanted, 0);
    }

    fn request_dock(&self, wanted: bool, tid: u32) {
        if !PRIVATE_BUILD { return; }
        if wanted && !dock_session::offered() { return switch::reply(tid, switch::WINDOWS); }
        self.cancel_retry();
        self.dock_notice.set(0);
        let leaving = self.menu_off.take().is_some();
        if !wanted {
            self.switch.reopen();
            // A newer Off cancels a queued On. Its callers also get the
            // final Windows reply, regardless of which request came first.
            self.switch.take_on();
            self.switch.wait(tid);
            return self.failed_dock(switch::WINDOWS);
        }
        self.retry_dock.set(0);
        if self.returning_dock.get().is_some() || self.recovering_dock.borrow().is_some() {
            // Finish the current return before starting another handover.
            self.switch.queue_on(tid);
            return;
        }
        if self.switch.active.get() {
            // He changed his mind before "off" was on the disk, so "on" goes after it.
            let pid = self.dock.borrow().as_ref().map(Dock::pid);
            if leaving && let Some(pid) = pid { self.save_taken(pid, true); }
            return switch::reply(tid, switch::ROCKER);
        }
        if self.deferred_dock.get() { return switch::reply(tid, switch::WINDOWS); }
        self.switch.wait(tid);
        if self.dock.borrow().is_some() { return; }
        self.last_dock_failure.set(None);
        self.manual_dock.set(true);
        self.open_dock();
    }

    fn dock_exited(&self, pid: u32, watcher: Option<u32>) {
        let slot = self.dock.borrow();
        let Some(dock) = slot.as_ref().filter(|d| d.pid() == pid) else { return };
        if watcher.is_some() && !dock.watching() { return; }
        // The two process waits can deliver their notices in either
        // order. Preserve the watcher's crash decision in both cases.
        let watcher = watcher.or_else(|| dock.watcher_status());
        if watcher.is_none() && dock.watching() {
            if !dock.returning() { return; }
            drop(slot);
            return self.failed_dock(self.returning_dock.get().unwrap_or(switch::WATCHER));
        }
        let stop = dock.trial != 0 || watcher.is_some_and(|code| code != dock_wire::RETRY);
        drop(slot);
        if watcher == Some(dock_wire::TRAY_HUNG) {
            self.engine.log().line("The Rocker tray stopped answering. The watcher returned Windows’ taskbar.");
        }
        if watcher == Some(dock_wire::MULTIPLE) {
            self.dock_notice.set(switch::MULTIPLE);
            self.engine.log().line(switch::notice(switch::MULTIPLE));
            return self.failed_dock(switch::FAILED);
        }
        if watcher == Some(dock_wire::RESHOW_LIMIT) {
            self.dock_notice.set(switch::RESHOWN);
            self.engine.log().line("Explorer kept showing its taskbar. Rocker gave it back.");
            return self.failed_dock(switch::FAILED);
        }
        if let Some(code) = self.returning_dock.get() {
            return self.failed_dock(code);
        }
        if watcher.is_some() && self.engine.home().join(dock_wire::MARKER).exists() {
            return self.failed_dock(switch::WATCHER);
        }
        if watcher == Some(dock_wire::FULL_SCREEN) {
            self.switch.active.set(false);
            self.stop_dock();
            return self.open_dock();
        }
        if stop { return self.failed_dock(switch::WATCHER); }
        self.switch.active.set(false);
        self.stop_dock();
        let now = Instant::now();
        let repeated = self.last_dock_failure.replace(Some(now)).is_some_and(|at| now.duration_since(at) <= Duration::from_secs(600));
        if repeated { return self.dock_lost(Ok(true)); }
        self.deciding.set(Some(self.save_number()));
        self.save(Save::Lost(self.asked_saves.get()));
    }

    /// The dock crashed. Replace it, unless it's the second time in ten minutes.
    fn dock_lost(&self, loss: std::io::Result<bool>) {
        if !matches!(loss, Ok(false)) {
            self.dock_notice.set(if loss.is_ok() { switch::CRASHED } else { switch::SAVE });
            self.engine.log().line(switch::notice(self.dock_notice.get()));
            return self.failed_dock(switch::FAILED);
        }
        if self.recovering_dock.borrow().is_some() {
            // Explorer started again before the answer came, and Windows' taskbar is being repaired. Come back after that.
            self.save_stop(false);
            self.resume_dock.set(true);
            return;
        }
        self.open_dock();
    }

    fn dock_action(&self, operation: usize, source: HWND) {
        if !self.dock.borrow_mut().as_mut().is_some_and(|dock| dock.heard(operation, source)) { return; }
        match operation {
            dock_wire::START => {
                if !timed("wait for Start", dock_session::start_ready) { return self.failed_dock(switch::START); }
                self.helpers.borrow().start_menu();
            }
            dock_wire::STORAGE => self.tool(Tool::Disk as usize),
            // The sidebar preference only hides the shortcut. A direct
            // request can still visit the page, just like Startup does.
            dock_wire::INSTALLED_APPS => self.show(Some(3)),
            dock_wire::SETTINGS => self.tool(Tool::Settings as usize),
            dock_wire::RUNNING_NOW => self.tool(Tool::Pc as usize),
            dock_wire::MIC => self.tool(Tool::Mic as usize),
            dock_wire::VOLUME => {
                let (x, y) = desk_mic::screens::Handle::DOCK;
                self.clicked(x, y);
            }
            dock_wire::SOUND_DOWN => self.down.set(Some(When::now())),
            dock_wire::LOUDER => self.volume(UP),
            dock_wire::QUIETER => self.volume(DOWN),
            dock_wire::USE_WINDOWS => {
                // A menu press can report a write failure in place.
                // The emergency hotkey must work even on a full disk.
                if self.dock.borrow().as_ref().is_some_and(|d| d.trial == 0) {
                    self.menu_off.set(Some(self.save_number()));
                    // A disk that doesn't answer mustn't keep him here. If it's not saved by then, he gets Windows' taskbar anyway.
                    unsafe { SetTimer(self.window, dock_session::MENU_OFF, 900, None); }
                    return self.save(Save::UseWindows(self.asked_saves.get()));
                }
                self.use_windows();
            }
            dock_wire::ALWAYS_ON | dock_wire::ALWAYS_OFF => {
                self.save(Save::Always(operation == dock_wire::ALWAYS_ON));
            }
            dock_wire::DEFER => {
                // Wait for a foreground or app-bar change. A trial must
                // never take over later, after its operator has left.
                if self.dock.borrow().as_ref().is_some_and(|d| d.trial != 0) {
                    return self.failed_dock(switch::FAILED);
                }
                self.deferred_dock.set(true);
                self.switch.finish(self.window, switch::WINDOWS);
            }
            dock_wire::FRAME => {
                if self.deferred_dock.replace(false) {
                    unsafe { SetTimer(self.window, switch::TIMEOUT, 15000, None); }
                }
                if let Ok(mut h) = self.helpers.try_borrow_mut() { h.dock_drawn(); }
                self.notify_dock(dock_wire::THEME);
                for which in [1, 2] { self.dock_status(which); }
                if !self.helpers.borrow().can_search() {
                    self.engine.log().line("Start didn’t respond. Keeping Windows’ taskbar.");
                    return self.failed_dock(switch::START);
                }
                self.engine.log().line(&format!("ok Rocker's taskbar is drawn, {} ms after Windows began Rocker", desk_control::pc::check::age_ms()));
                let result = self.dock.borrow_mut().as_mut().map(|d| timed("launch watcher", || d.guard(self.window, self.engine.home())));
                if let Some(Err(error)) = result {
                    self.engine.log().line(&format!("Taskbar watcher unavailable: {error}"));
                    self.failed_dock(switch::WATCHER);
                }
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
            timed("audio", || dock.status(self.window, which, desk_control::fake::folder().is_some()));
            if which == 3 { self.networks.ask(dock.pid()); }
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

    fn listening(&self) {
        if PRIVATE_BUILD {
            let _ = self.jobs.send(Job::Listening);
        }
    }

    fn read_settings(&self, all: bool) {
        // Keep the strongest request until the latest read has arrived.
        if all { self.refresh_all.set(true); }
        self.reads.ask(());
    }

    fn settings_ready(&self) {
        let Some((settings, win_v)) = self.reads.latest() else { return };
        let all = self.refresh_all.replace(false);
        if let Some(settings) = &settings {
            if all || self.light.get() != rocker_theme::light_taskbar()
                || settings.theme.dark() != rocker_theme::now().colours.dark {
                rocker_theme::set(&settings.theme);
                self.tell(NIM_MODIFY);
                desk_search::stage::repaint();
            }
        }
        if all {
            timed("helper settings", || self.helpers.borrow_mut().settings_read(settings.as_ref(), win_v));
            self.listening();
            self.notify_dock(dock_wire::THEME);
            self.dock_status(1);
        }
    }

    fn tell(&self, what: NOTIFY_ICON_MESSAGE) {
        let light = rocker_theme::light_taskbar();
        self.light.set(light);
        self.icons.ask(IconUpdate {
            what, light, dot: self.dot.get(), says: self.says.borrow().clone(),
            look: rocker_theme::now(), size: icon_size() as u32,
        });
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

    /// Whether the pointer was on the icon when the message the tray is on now was sent. By now he may have moved it there.
    fn pointer_was_on_icon(&self) -> bool {
        // SAFETY: it only reads.
        let at = unsafe { GetMessagePos() };
        let at = POINT { x: at as i16 as i32, y: (at >> 16) as i16 as i32 };
        // SAFETY: Windows only reads the RECT.
        self.wheel.get().is_some_and(|place| unsafe { PtInRect(&place, at) != 0 })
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
        self.tell(NIM_ADD);
    }

    fn icon_ready(&self) {
        let Some((what, took)) = self.icons.latest() else { return };
        if what == NIM_DELETE { return; }
        if took {
            self.tries.set(0);
            // SAFETY: the retry timer belongs to this window.
            unsafe { KillTimer(self.window, TRY_AGAIN); }
            if what == NIM_ADD { self.engine.log().line("ok in the tray"); }
            return;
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
        self.tool_since(which, single::asked_at());
    }

    fn tool_since(&self, which: usize, at: i32) {
        let is = |tool: Tool| which == tool as usize;
        let helpers = self.helpers.borrow();
        if is(Tool::Pc) {
            self.show_since(Some(1), at);
        } else if is(Tool::Apps) && self.engine.settings().is_ok_and(|s| s.show_apps()) {
            self.show_since(Some(3), at);
        } else if PRIVATE_BUILD && is(Tool::Jobs) {
            self.show_since(Some(JOBS_TAB), at);
        } else if is(Tool::Disk) {
            self.show_since(Some(2), at);
        } else if is(Tool::Search) && helpers.can_search() {
            helpers.start_menu();
        } else if is(Tool::Search) {
            self.show_since(Some(SEARCH_TAB), at);
        } else if is(Tool::Clipboard) && helpers.has(helpers::CLIPS) {
            helpers.pressed(helpers::CLIPS);
        } else if is(Tool::Mic) && helpers.has_mic() {
            helpers.open_mic();
        } else if is(Tool::Settings) {
            self.show_since(Some(SETTINGS_TAB), at);
        } else if is(Tool::Volume) {
            // Where a click on the icon would have been: the corner of the screen by the clock.
            let mut screen = RECT::default();
            // SAFETY: Windows writes one RECT, and one is what it's handed.
            unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut screen as *mut RECT as *mut _, 0) };
            self.panel(screen.right - 1, screen.bottom - 1);
        } else {
            self.show_since(None, at);
        }
    }

    /// Whether the last window has closed and he doesn't want the icon to stay without one.
    fn may_leave(&self) -> bool {
        !self.window_runs() && self.engine.settings().is_ok_and(|s| !s.stay) && !single::window_open()
            && !(PRIVATE_BUILD && (self.dock.borrow().is_some() || self.switch.active.get()
                || self.resume_dock.get() || self.retry_armed.get() || self.deciding.get().is_some() || self.recovering_dock.borrow().is_some()
                || self.wanted_dock.get() == Some(true)))
    }

    /// The window's process is running, whether it's opening, open, or closing.
    fn window_runs(&self) -> bool {
        self.open.borrow_mut().as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// The window is up. What was asked for while it was opening is done now, and only the last of it.
    ///
    /// Decision (29 December 2026): it can be on the screen well before it says so on a busy PC. When he closed it in that time
    /// and asked again, it only said so on its way out, and his press went to a window that had gone. So that press waits for
    /// its answer too, and it keeps the time he asked, because one from before he closed it mustn't open it again.
    fn window_shown(&self) {
        self.shown.set(true);
        if let Some(wanted) = self.wanted.take() {
            self.show_again(wanted);
        }
    }

    /// Whether he has closed the window since he asked for it at this time.
    fn done_with(&self, at: i32) -> bool {
        // SAFETY: it's this tray's own window, and the name ends in zero.
        let closed = unsafe { GetPropW(self.window, name("closed").as_ptr()) } as usize;
        closed != 0 && closed_since(at, closed as u32 as i32)
    }

    /// The window has closed. True when it was asked for again while it was closing, and it's opening now. What was asked for
    /// before it was ever on the screen went with that opening, or a window that can't open would be started forever.
    fn reopened(&self) -> bool {
        if self.window_runs() {
            return true; // that was the one before it
        }
        let brought = self.brought.take().filter(|(asked, _)| asked.heard() == Some(false)).map(|(_, wanted)| wanted);
        let wanted = self.wanted.take().or(brought).filter(|wanted| self.shown.get() && !self.done_with(wanted.at));
        wanted.into_iter().for_each(|wanted| self.show_again(wanted));
        wanted.is_some()
    }

    fn show(&self, tab: Option<i32>) {
        self.show_since(tab, single::asked_at());
    }

    /// The same, for something he asked for at this time, in Windows' own milliseconds.
    fn show_since(&self, tab: Option<i32>, at: i32) {
        // The tray was held up, and he has closed the window since. One that's open now isn't the one he asked.
        if self.done_with(at) {
            return;
        }
        // A page he asked for just before, and hasn't had yet, is still the page he wants. The window may have come to it already, and
        // then it does nothing the second time.
        let brought = self.brought.take().filter(|(asked, _)| asked.heard() != Some(true)).map(|(_, wanted)| wanted);
        let pending = self.wanted.take().or(brought);
        let before = pending.and_then(|wanted| wanted.page).filter(|(_, at)| !self.done_with(*at));
        // Two shortcuts can reach the tray in reverse order while the first window is opening.
        let page = tab.map(|tab| (tab, at)).filter(|&new| crate::last_word::newest_page(before, new)).or(before);
        let at = pending.map(|w| w.at).filter(|old| old.wrapping_sub(at) > 0).unwrap_or(at);
        self.bring(Wanted { page, at });
    }

    /// Something he asked for before, when the window was opening or closing.
    fn show_again(&self, wanted: Wanted) {
        if self.done_with(wanted.at) {
            return;
        }
        let page = wanted.page.filter(|(_, at)| !self.done_with(*at));
        self.bring(Wanted { page, ..wanted });
    }

    /// Bring up the window that's open, on the page he wants. Without one, open it on that page.
    fn bring(&self, wanted: Wanted) {
        self.brought.replace(None);
        self.wanted.set(None);
        if let Some(asked) = single::bring_up_on(wanted.page, wanted.at) {
            self.brought.replace(Some((asked, wanted)));
            // SAFETY: a timer on the tray's own window, under a number of our own.
            unsafe { SetTimer(self.window, HEARD, 20, None) };
            return;
        }
        // It's opening or closing. SHOWN or CLOSED comes next, and the last thing he asked for is what he gets.
        if self.window_runs() {
            self.wanted.set(Some(wanted));
            return;
        }
        // It opens on that page. Only one that's asked for while it's opening has to wait. Another start may get there first, on a page
        // of its own, so this one says when he asked for its page.
        let (tab, at) = wanted.page.map_or((None, wanted.at), |(tab, at)| (Some(tab), at));
        let page = tab.map_or("last".to_string(), |tab| match tab { 1 => "pc".to_string(), JOBS_TAB => "jobs".to_string(), n => n.to_string() });
        self.shown.set(false);
        let requested = crate::clock_ms();
        match std::env::current_exe().and_then(|exe| Command::new(exe).args(["--window", &page, &at.to_string()]).spawn()) {
            Ok(child) => {
                self.engine.log().line(&format!("window requested={requested} pid={} page={}", child.id(), tab.map_or("last".to_string(), |tab| tab.to_string())));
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
                self.open.replace(Some(child));
            }
            Err(e) => self.engine.log().line(&format!("FAILED to open the window requested={requested}: {e}")),
        }
    }

    /// Either button came up on the icon, or it was chosen from the keyboard. Clicking the icon while the panel is open closes
    /// it, as clicking anything else does, and that click mustn't open it again, however long the button was held.
    fn clicked(&self, x: i32, y: i32) {
        let (down, at) = (self.down.take(), single::asked_at());
        if self.panel_up() {
            // He may have pressed Esc before this, and the panel hasn't got to it. Then this opens it again.
            self.again.set(Some((at, x, y)));
            // Dock buttons don't activate their window, so the panel
            // won't necessarily lose focus as it does on a tray click.
            if (x, y) == desk_mic::screens::Handle::DOCK {
                let panel = unsafe { FindWindowW(null(), wide("Rocker panel").as_ptr()) };
                if !panel.is_null() && self.panel_child.borrow().as_ref().is_some_and(|p| p.id() == owner(panel)) {
                    if unsafe { PostMessageW(panel, WM_CLOSE, 0, 0) } == 0 {
                        self.engine.log().line("FAILED Quick controls: the panel did not accept Close.");
                    }
                }
            }
            self.heard.set(down.map(|_| When::now()));
            return;
        }
        // The panel says LEFT and then hides, so once it's hidden, LEFT is heard or waiting. On a busy PC it can be waiting
        // behind this click, and a message sent now comes after it.
        self.click.set(Some((down, at, x, y)));
        // SAFETY: the window is this tray's own, and only a number is sent.
        unsafe { PostMessageW(self.window, CLICKED, 0, 0) };
    }

    fn open_if_shut(&self) {
        // Two quick clicks are one.
        let Some((down, at, x, y)) = self.click.take() else { return };
        // The tray may have been held up, and he pressed Esc after this.
        let done = self.panel_closed().is_some_and(|(_, closed)| closed_since(at, closed));
        if !closed_it(down, self.left.take()) && !done && !self.panel_up() {
            self.panel(x, y);
        }
    }

    /// The last panel he closed with Esc or its X, by its process, and when.
    fn panel_closed(&self) -> Option<(u32, i32)> {
        // SAFETY: it's this tray's own window, and the name ends in zero.
        let closed = unsafe { GetPropW(self.window, name("panel-closed").as_ptr()) } as usize;
        (closed != 0).then_some(((closed >> 32) as u32, closed as u32 as i32))
    }

    /// The panel is up, and he hasn't closed it with Esc or its X. It can still be seen for a moment after that.
    fn panel_up(&self) -> bool {
        // SAFETY: the name ends in zero, and Windows gives back a window or nothing.
        panel_shows() && self.panel_closed().is_none_or(|(gone, _)| owner(unsafe { FindWindowW(null(), wide("Rocker panel").as_ptr()) }) != gone)
    }

    /// He has closed this panel with Esc or its X.
    ///
    /// Decision (29 December 2026): a press on the icon while the panel is up closes it. On a busy PC the panel can still be seen
    /// after he pressed Esc, so a press sent after the Esc found it up and was dropped. That one opens it again. Only a panel
    /// closed on the panel itself says when. One that lost the keyboard doesn't, so a click that did that still only closes it.
    fn panel_put_away(&self, panel: u32) {
        PanelStart::shown(&self.panel_start, panel);
        let Some((_, closed)) = self.panel_closed().filter(|(gone, _)| *gone == panel) else { return };
        if let Some((_, x, y)) = self.again.take().filter(|&(press, ..)| came_after(press, closed)) {
            self.heard.set(None);
            self.panel(x, y);
        }
    }

    /// The small panel, over the icon. It's a process of its own like the window, so it costs nothing while it's shut.
    /// One that's still closing is waited for, and a second one gives up. See single.rs.
    fn panel(&self, x: i32, y: i32) {
        if let Some(start) = self.panel_start.get() {
            let alive = self.panel_child.borrow_mut().as_mut().is_some_and(|p| p.id() == start.pid && matches!(p.try_wait(), Ok(None)));
            if start.waiting(Instant::now(), alive) { return; }
            self.panel_start.set(None);
        }
        let search = self.helpers.borrow().search_words();
        match std::env::current_exe().and_then(|exe| Command::new(exe).args(["--panel", &x.to_string(), &y.to_string(), search]).spawn()) {
            Ok(child) => {
                // SAFETY: a plain number goes in.
                unsafe { AllowSetForegroundWindow(child.id()) };
                self.panel_start.set(Some(PanelStart { pid: child.id(), at: Instant::now() }));
                self.again.set(None);
                // Windows gives numbers out again, and this one's panel hasn't been closed.
                if self.panel_closed().is_some_and(|(gone, _)| gone == child.id()) {
                    // SAFETY: it's this tray's own window, and the name ends in zero.
                    unsafe { RemovePropW(self.window, name("panel-closed").as_ptr()) };
                }
                self.panel_child.replace(Some(child));
            }
            Err(e) => self.engine.log().line(&format!("FAILED to open the panel: {e}")),
        }
    }

    /// The icon is gone. Close the window too, and let what was asked for finish.
    fn finish(&self) {
        // One time for all of them, or the last one would close a Rocker he started again meanwhile.
        let at = self.quit.get().unwrap_or_else(single::asked_at);
        single::ask_to_close(at);
        if let Some(child) = &*self.open.borrow() {
            // It may only just be opening, so ask until it has ended.
            for _ in 0..100 {
                // SAFETY: the handle is the child's own, and the child is still held here.
                if unsafe { WaitForSingleObject(child.as_raw_handle(), 100) } != WAIT_TIMEOUT {
                    break;
                }
                single::ask_to_close(at);
            }
        }
        self.send(Job::Stop);
        self.engine.log().line("ok quit");
    }
}

#[cfg(test)]
mod wheel_tests {
    use super::*;

    #[test]
    fn retries_back_off_without_wrapping() {
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7, 255].map(retry_seconds), [15, 15, 15, 30, 60, 120, 240, 300, 300]);
    }

    #[test]
    fn nested_wait_keeps_the_slowest_part() {
        SLOWEST.take();
        timed("outer", || timed("inner", || sleep(Duration::from_millis(20))));
        assert_eq!(SLOWEST.take().work, "inner");
    }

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
    fn a_panel_start_ends_on_show_exit_or_timeout() {
        let at = Instant::now();
        let start = PanelStart { pid: 7, at };
        let next = at + Duration::from_millis(300);
        let pending = Cell::new(Some(start));
        assert!(start.waiting(next, true));
        PanelStart::shown(&pending, 6);
        assert!(pending.get().is_some(), "a previous panel cannot release this one");
        PanelStart::shown(&pending, 7);
        assert!(pending.get().is_none());
        assert!(!start.waiting(next, false));
        assert!(!start.waiting(at + Duration::from_secs(12), true));
    }

    #[test]
    fn only_a_close_after_the_press_ends_it() {
        assert!(closed_since(4000, 5000), "he closed it last");
        assert!(!closed_since(5000, 4000), "he asked last");
        assert!(!closed_since(4000, 4000), "Windows counts in steps of up to 16 ms");
        assert!(closed_since(i32::MAX - 5, i32::MIN + 5), "Windows starts over after 49 days");
        assert!(!closed_since(i32::MIN + 5, i32::MAX - 5));
        assert!(!closed_since(0, i32::MIN + 9), "closed weeks ago");
    }

    #[test]
    fn only_a_press_after_the_esc_opens_the_panel_again() {
        assert!(came_after(5000, 4000));
        assert!(came_after(4000, 4000), "Windows counts in steps of up to 16 ms");
        assert!(!came_after(3999, 4000), "he pressed Esc last");
        assert!(came_after(i32::MIN + 5, i32::MAX - 5), "Windows starts over after 49 days");
        assert!(!came_after(i32::MAX - 5, i32::MIN + 5));
    }

    #[test]
    fn only_the_click_that_closed_the_panel_leaves_it_closed() {
        let start = Instant::now();
        // Sent and read this many milliseconds from the start. One that was sent straight in only has when it was read.
        let sent = |ms: i32, read: u64| When { sent: Some((i32::MAX - 500).wrapping_add(ms)), read: start + Duration::from_millis(read) };
        let straight = |read: u64| When { sent: None, read: start + Duration::from_millis(read) };
        let at_once = |ms: i32| sent(ms, ms as u64);
        for at in [&at_once as &dyn Fn(i32) -> When, &|ms| straight(ms as u64)] {
            let (elsewhere, on_icon) = (Some((at_once(0), SAME_CLICK)), Some((at_once(0), SLOW_CLICK)));
            assert!(closed_it(Some(at(0)), Some((at_once(5), SAME_CLICK))), "the click closed it");
            assert!(closed_it(Some(at(5)), elsewhere), "and it was told first");
            assert!(!closed_it(Some(at(400)), elsewhere), "something else closed it, before");
            assert!(closed_it(Some(at(400)), on_icon), "Explorer was slow to pass it on");
            assert!(!closed_it(Some(at(1100)), on_icon), "a new click opens it");
            assert!(!closed_it(Some(at(0)), None), "Esc closed it, or nothing did");
            assert!(!closed_it(None, on_icon), "the keyboard always opens it");
        }
        // The tray was held up for 3 seconds, and reads all of it at once.
        for late in [SAME_CLICK, SLOW_CLICK] {
            assert!(!closed_it(Some(sent(2000, 3000)), Some((sent(0, 3000), late))), "he clicked the icon 2 seconds later");
            assert!(closed_it(Some(sent(0, 3000)), Some((sent(5, 3000), late))), "the click closed it, however long it was held");
            assert!(closed_it(Some(straight(3000)), Some((sent(0, 3001), late))), "nothing says when he did it, so it only closes it");
        }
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
