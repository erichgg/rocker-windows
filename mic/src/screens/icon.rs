//! The icon's own thread: it holds the microphones, draws the icon, opens the panel, and remembers "mute all". It sleeps
//! until a message comes.
//!
//! Everything is done in the loop, and never while Windows is calling us. Whatever arrives that way is posted and waits its
//! turn, so nothing here can be interrupted halfway by itself.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::panel::{self, View};
use super::saved::{self, Saved};
use super::words::{self, Dot, Face, Words};
use super::{APPS, Extras, Switch, clock, draw};
use crate::made::Made;
use crate::{Log, Mics, Now};

/// Desk Control's own icon is number 1. Windows remembers where he put each one by the program and this number.
const ICON_ID: u32 = 2;

const CLICK: u32 = WM_APP + 1;
/// The microphones have news.
const NOW: u32 = WM_APP + 2;
const PRESS: u32 = WM_APP + 3;
const MUTE: u32 = WM_APP + 4;
const LOOK: u32 = WM_APP + 5;
const OPEN: u32 = WM_APP + 6;
/// The open panel's own clock.
const REFRESH: u32 = WM_APP + 7;
const FLIP: u32 = WM_APP + 8;
/// The taskbar, its colour, or its size may have changed.
const REDRAW: u32 = WM_APP + 9;
/// Explorer has started again and lost every icon.
const ADD: u32 = WM_APP + 10;
const STOP: u32 = WM_APP + 11;

const TRY_AGAIN: usize = 1;
/// Enter or Space with the icon chosen from the keyboard.
const KEY_SELECT: u32 = NIN_SELECT + 1;
const KEEP: &str = "keep";

/// What another program can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// The button: mute everywhere, or unmute.
    Press,
    /// Open the microphone panel.
    Open,
    /// Open directly to the mic settings.
    Settings(i32, i32),
}

/// The running icon. It can be copied and used from any thread, and does nothing once the icon has gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handle {
    window: isize,
    fixture: bool,
}

impl Handle {
    pub(super) const NONE: Handle = Handle { window: 0, fixture: false };

    pub(super) fn find(made: bool) -> Handle {
        unsafe { FindWindowW(class(made), None) }.map_or(Handle::NONE, |w| Handle { window: w.0 as isize, fixture: made })
    }

    pub(crate) fn is_fixture(self) -> bool {
        self.fixture
    }

    fn post(self, message: u32, w: usize) {
        // Posting to no window at all would post to this thread instead.
        if self != Handle::NONE {
            let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut _)), message, WPARAM(w), LPARAM(0)) };
        }
    }

    pub fn ask(self, what: Ask) {
        let _ = self.try_ask(what);
    }

    pub(super) fn try_ask(self, what: Ask) -> bool {
        if self == Handle::NONE { return false; }
        let (message, mode, point) = match what {
            Ask::Press => (PRESS, 0, 0),
            Ask::Open => (OPEN, 0, 0),
            Ask::Settings(x, y) => (OPEN, 2, (x as u16 as isize) | ((y as u16 as isize) << 16)),
        };
        // SAFETY: the same signed screen coordinates as a tray event. `owner` is written during the call and lives here.
        // The panel belongs to the tray, and Windows only lets it take the keyboard if whoever was just clicked allows it.
        // Without the keyboard, Escape and a click elsewhere wouldn't close it.
        unsafe {
            let mut owner = 0;
            GetWindowThreadProcessId(HWND(self.window as *mut _), Some(&mut owner));
            let _ = AllowSetForegroundWindow(owner);
            PostMessageW(Some(HWND(self.window as *mut _)), message, WPARAM(mode), LPARAM(point)).is_ok()
        }
    }

    /// Mute everywhere, or unmute when it's muted everywhere already.
    pub fn toggle(self) {
        self.post(PRESS, 0);
    }

    pub fn mute_all(self, on: bool) {
        self.post(MUTE, on as usize);
    }

    /// Read everything again.
    pub fn look(self) {
        self.post(LOOK, 0);
    }

    pub fn open_panel(self) {
        self.post(OPEN, 0);
    }

    /// This position is outside the range of a Windows icon click.
    /// Rocker's volume panel and the microphone use the same anchor.
    pub const DOCK: (i32, i32) = (i32::MIN, i32::MIN);

    pub fn open_from_dock(self) {
        self.post(OPEN, 1);
    }

    /// The top of Rocker's taskbar where it is now: it's lower when it's one strip along the bottom than when it floats.
    /// While it's out of sight, where it comes back to.
    pub fn dock_top([left, _, right, bottom]: [i32; 4], scale: f32) -> i32 {
        let floats = bottom - (61.0 * scale).round() as i32;
        let mut at = RECT::default();
        // SAFETY: the title ends in zero. The window is only asked where it is, and one that has gone gives an error.
        unsafe {
            let Ok(bar) = FindWindowW(PCWSTR::null(), w!("Rocker dock: status")) else { return floats };
            if !IsWindowVisible(bar).as_bool() || GetWindowRect(bar, &mut at).is_err() { return floats; }
        }
        let here = at.left < right && at.right > left && at.top < bottom && at.top > bottom - (120.0 * scale) as i32;
        if here { at.top } else { floats }
    }

    /// Eight above the taskbar, whose top this is, and 14 from the right.
    pub fn above_dock([left, top, right, _]: [i32; 4], scale: f32, [w, h]: [i32; 2], bar: i32) -> (i32, i32) {
        let [edge, gap] = [14.0, 8.0].map(|v: f32| (v * scale).round() as i32);
        ((right - w - edge).max(left), (bar - gap - h).max(top))
    }

    pub(super) fn refresh(self) {
        self.post(REFRESH, 0);
    }

    /// The switch at this place in the list was pressed.
    pub(super) fn flip(self, place: usize) {
        self.post(FLIP, place);
    }

    pub(super) fn stop(self) {
        self.post(STOP, 0);
    }
}

fn class(made: bool) -> PCWSTR {
    if made { w!("DeskControlMicrophone-made") } else { w!("DeskControlMicrophone") }
}

/// Explorer says this to every program when it starts again.
fn taskbar_created() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let post = |message, w, l| {
        let _ = unsafe { PostMessageW(Some(window), message, w, l) };
        LRESULT(0)
    };
    match message {
        CLICK..=STOP => post(message, w, l),
        WM_CLOSE => post(STOP, w, l),
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => post(REDRAW, WPARAM(0), LPARAM(0)),
        WM_POWERBROADCAST if w.0 as u32 == PBT_APMRESUMEAUTOMATIC => {
            post(LOOK, WPARAM(0), LPARAM(0));
            LRESULT(1)
        }
        _ if message == taskbar_created() => post(ADD, WPARAM(0), LPARAM(0)),
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

struct Icon {
    window: HWND,
    handle: Handle,
    log: Log,
    home: PathBuf,
    saved: Saved,
    extras: Option<Box<dyn Extras>>,
    made: Option<Made>,
    mics: Mics,
    news: Receiver<Now>,
    now: Option<Now>,
    /// What's by the clock: which drawing, for a light taskbar or a dark one, how big, and the words over it.
    shown: Option<(Face, bool, i32, String)>,
    tries: u32,
}

pub fn run(made: Option<Made>, log: Log, home: PathBuf, extras: Option<Box<dyn Extras>>, ready: Sender<Handle>) {
    // A real window that's never shown. One made only for messages wouldn't hear about sleep or Explorer.
    let window = unsafe {
        let program = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: program, lpszClassName: class(made.is_some()), ..Default::default() });
        CreateWindowExW(WS_EX_TOOLWINDOW, class(made.is_some()), w!("Desk Control microphone icon"), WS_POPUP, 0, 0, 0, 0, None, None, Some(program), None)
    };
    let window = match window {
        Ok(w) => w,
        Err(e) => return log(&format!("FAILED mic: no icon, because its window can't be made: {e}")),
    };
    let handle = Handle { window: window.0 as isize, fixture: made.is_some() };
    let _ = ready.send(handle);
    let saved = Saved::read(&home);
    let muted = saved.muted_now(saved::started());
    let (tell, news) = channel();
    let changed = move |now| {
        let _ = tell.send(now);
        handle.post(NOW, 0);
    };
    let mics = match &made {
        Some(made) => Mics::start_made(made.clone(), log.clone(), muted, changed),
        None => Mics::start(log.clone(), home.join(APPS), muted, changed),
    };
    if saved.muted && !muted {
        // Windows restarted, and he doesn't want it kept. But Windows itself keeps every mute.
        mics.mute_all(false);
    }
    let mut icon = Icon { window, handle, log, home, saved, extras, made, mics, news, now: None, shown: None, tries: 0 };
    if let Some(e) = &mut icon.extras {
        e.start(handle);
    }
    let mut m = MSG::default();
    while unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {
        match m.message {
            STOP => break,
            CLICK..STOP | WM_TIMER if m.hwnd == window => icon.hear(m.message, m.wParam.0, m.lParam.0),
            _ => {
                unsafe { DispatchMessageW(&m) };
            }
        }
    }
    // Join the shortcut thread while it can still post its final push-to-talk mute.
    // The message loop has ended. Never open a mic on the way out.
    drop(icon.extras.take());
    // SAFETY: this thread still owns the window and m is writable for the call.
    while unsafe { PeekMessageW(&mut m, Some(window), MUTE, MUTE, PM_REMOVE) }.as_bool() {
        if m.message == MUTE && m.wParam.0 != 0 {
            icon.mute(true);
            break;
        }
    }
    panel::close_and_wait();
    icon.tell(NIM_DELETE);
    let _ = unsafe { DestroyWindow(window) };
}

impl Icon {
    fn hear(&mut self, message: u32, w: usize, l: isize) {
        match message {
            CLICK if matches!(l as u32 & 0xFFFF, NIN_SELECT | KEY_SELECT | WM_CONTEXTMENU) => self.open(Some((w as i16 as i32, (w >> 16) as i16 as i32))),
            NOW => self.news(),
            PRESS => self.mute(!self.now.as_ref().is_some_and(words::muted)),
            MUTE => self.mute(w != 0),
            LOOK => self.mics.look(),
            OPEN if w == 2 => {
                self.mics.look();
                let at = (l as i16 as i32, (l >> 16) as i16 as i32);
                panel::toggle(self.handle, self.view(), at, self.made.clone(), self.log.clone(), panel::Source::Settings);
            }
            OPEN => self.open((w == 1).then_some(Handle::DOCK)),
            REFRESH => {
                self.mics.look();
                self.fill();
            }
            FLIP => self.flip(w),
            REDRAW if self.shown.as_ref().is_some_and(|s| (s.1, s.2) != look(self.handle.is_fixture())) => self.draw(),
            ADD if self.now.is_some() => {
                self.tries = 0;
                self.add();
            }
            WM_TIMER if w == TRY_AGAIN => self.add(),
            _ => {}
        }
    }

    fn mute(&mut self, on: bool) {
        // Written down first, so that the line on Desk Control's own panel never takes our unmute for somebody else's.
        self.save(Saved { muted: on, ..self.saved });
        self.mics.mute_all(on);
    }

    fn save(&mut self, new: Saved) {
        if new != self.saved
            && let Err(e) = new.write(&self.home)
        {
            (self.log)(&format!("FAILED mic: \"mute everywhere\" can't be written down, so it won't be known after a restart: {e}"));
        }
        self.saved = new;
    }

    fn news(&mut self) {
        while let Ok(now) = self.news.try_recv() {
            let first = self.now.is_none();
            let was = self.now.replace(now.clone()).unwrap_or_else(|| now.clone());
            if let Some(e) = &mut self.extras {
                e.changed(&was, &now);
            }
            if first {
                self.add();
            }
        }
        self.draw();
        self.fill();
    }

    fn words(&self) -> Words {
        words::words(self.now.as_ref().unwrap_or(&Now::default()), SystemTime::now(), &clock)
    }

    fn switches(&self) -> Vec<Switch> {
        let mut all = self.extras.as_ref().map(|e| e.switches()).unwrap_or_default();
        all.push(Switch { id: KEEP.into(), text: "Stay muted after a restart".into(), on: self.saved.keep });
        all
    }

    fn flip(&mut self, place: usize) {
        match self.switches().get(place) {
            Some(s) if s.id == KEEP => self.save(Saved { keep: !self.saved.keep, ..self.saved }),
            Some(s) => {
                if let Some(e) = &mut self.extras {
                    e.flip(&s.id);
                }
            }
            None => {}
        }
        self.fill();
    }

    fn view(&self) -> View {
        View { words: self.words(), keys: self.extras.as_ref().map(|e| e.keys()).unwrap_or_default(), switches: self.switches() }
    }

    /// Keep an open panel true.
    fn fill(&self) {
        if panel::is_open() {
            panel::fill(self.view());
        }
    }

    fn open(&mut self, at: Option<(i32, i32)>) {
        self.mics.look();
        let source = match at {
            Some(Handle::DOCK) => panel::Source::Dock,
            Some(_) => panel::Source::Icon,
            None => panel::Source::Shortcut,
        };
        let at = at.or_else(|| self.place()).unwrap_or_else(|| unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) });
        panel::toggle(self.handle, self.view(), at, self.made.clone(), self.log.clone(), source);
    }

    /// Where the taskbar has put the icon: the middle of its top edge.
    fn place(&self) -> Option<(i32, i32)> {
        if self.handle.is_fixture() {
            return None;
        }
        let who = NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: self.window, uID: ICON_ID, ..Default::default() };
        let r = unsafe { Shell_NotifyIconGetRect(&who) }.ok()?;
        Some(((r.left + r.right) / 2, r.top))
    }

    /// Only when it would look or read differently.
    fn draw(&mut self) {
        let words = self.words();
        let (light, size) = look(self.handle.is_fixture());
        let new = (words.face, light, size, tip(&words));
        if self.shown.as_ref() != Some(&new) {
            self.shown = Some(new);
            self.tell(NIM_MODIFY);
        }
    }

    /// At sign-in this can come before the taskbar does, or while it's too busy to answer. So a few more tries.
    fn add(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), TRY_AGAIN) };
        let words = self.words();
        let (light, size) = look(self.handle.is_fixture());
        self.shown = Some((words.face, light, size, tip(&words)));
        if self.tell(NIM_ADD) {
            self.tell(NIM_SETVERSION);
            return (self.log)("ok mic: its icon is by the clock");
        }
        self.tries += 1;
        if self.tries <= 12 {
            unsafe { SetTimer(Some(self.window), TRY_AGAIN, 5000, None) };
        } else {
            (self.log)("FAILED mic: the taskbar isn't taking its icon. It's tried again when Explorer restarts");
        }
    }

    fn tell(&self, what: NOTIFY_ICON_MESSAGE) -> bool {
        let Some((face, light, size, tip)) = &self.shown else { return false };
        if let Some(made) = &self.made {
            if what == NIM_ADD || what == NIM_MODIFY {
                made.get().said.push(format!("{face:?} {tip}"));
            }
            return true;
        }
        let picture = match draw::icon(*face, *light, *size) {
            Ok(p) => p,
            Err(e) => {
                (self.log)(&format!("FAILED mic: its icon can't be drawn: {e}"));
                return false;
            }
        };
        let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.window, uID: ICON_ID, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP, uCallbackMessage: CLICK, hIcon: picture, ..Default::default() };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        tip.encode_utf16().take(data.szTip.len() - 1).enumerate().for_each(|(i, c)| data.szTip[i] = c);
        unsafe {
            let took = Shell_NotifyIconW(what, &data).as_bool();
            let _ = DestroyIcon(picture); // the taskbar keeps a copy
            took
        }
    }
}

/// What shows when the pointer rests on it.
fn tip(words: &Words) -> String {
    let who: Vec<&str> = words.lines.iter().filter(|l| l.dot == Dot::Listening).map(|l| l.name.as_str()).collect();
    let all = if who.is_empty() { format!("{}\n{}", words.head, words.sub) } else { format!("{}\n{}", words.head, who.join(", ")) };
    if all.chars().count() <= 120 { all } else { all.chars().take(117).chain("...".chars()).collect() }
}

/// Whether the taskbar is light, and the size it draws icons at.
fn look(fixture: bool) -> (bool, i32) {
    if fixture {
        return (false, 16);
    }
    let (mut light, mut size) = (0u32, 4u32);
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("SystemUsesLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut light as *mut _ as *mut _), Some(&mut size));
        let dpi = FindWindowW(w!("Shell_TrayWnd"), None).map_or_else(|_| GetDpiForSystem(), |bar| GetDpiForWindow(bar));
        (light == 1, GetSystemMetricsForDpi(SM_CXSMICON, dpi))
    }
}
