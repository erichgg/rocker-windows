//! The dock as a running program: its windows, and the one loop that waits for Windows to say something changed.
//! Between messages it's asleep. The only thing it wakes for by itself is the minute turning over, while it shows.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint, MonitorFromRect, MonitorFromWindow};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent, WaitForSingleObject, INFINITE};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::cover::{self, Cover, Says};
use crate::draw::{self, Canvas, Glass};
use crate::hide::{self, Event, Hide, Order, Wait};
use crate::icons::Icons;
use crate::list::{self, List, News};
use crate::live::{self, Waiting};
use crate::look::{Look, Theme};
use crate::model::{CellId, Face, Mic, Net, Rect, Status, TextSize, View};
use crate::show::{self, Shown};
use crate::watch::{self, Real, Watch};
use crate::{apps, bar, group, made, names, pins, scene, times, wide};
use crate::{host, popup::Popup};

#[path = "input.rs"]
mod input;
use crate::actions::Press;

/// What the command line asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Show this many apps that don't exist, and never look at his real ones.
    pub made_up: Option<usize>,
    pub theme: Theme,
    /// None follows Windows' own light or dark.
    pub light: Option<bool>,
    pub text: TextSize,
    /// Write the dock's pictures into this folder and end, showing nothing.
    pub pictures: Option<PathBuf>,
    /// Where the dock keeps its own files: its pins, and its one setting. Whoever starts it says where.
    pub data: Option<PathBuf>,
    pub host: Option<host::Host>,
}

impl Default for Options {
    fn default() -> Options {
        Options { made_up: None, theme: Theme::DrumMachine, light: None, text: TextSize::Normal, pictures: None, data: None, host: None }
    }
}

// Every timer the dock has. Two come round again: the clock, once a minute and only while the dock shows, and the
// check of the open windows. Each of the others is one wait that something he or Windows did started.
const CLOCK: usize = 1;
/// Only for measuring: hide, wait a second, come back, and write down how long coming back took.
const COME_BACK: usize = 2;
/// Windows' news has gone quiet.
const QUIET: usize = 3;
const REST: usize = 4;
const LEAVE: usize = 5;
const ASIDE: usize = 6;
/// The frames of one slide, up or down.
const SLIDE: usize = 7;
/// A setting or the local time changed.
const LOOK: usize = 8;
/// The screen changed, or Explorer started again. As `LOOK`, and the bar is made again.
const SCREEN: usize = 9;
/// After a wake, ask about the network again: a connection can take a few seconds to come back.
const NETWORK: usize = 22;
/// The waits between those questions, so they're asked 2, 5, and 15 seconds after the wake. Then never again.
const NETWORK_WAITS: [u32; 3] = [2000, 3000, 10_000];
/// Compare the cells with the windows that are really open, so news that never arrived isn't lost for good.
const RECHECK: usize = 12;
const RECHECK_MS: u32 = 4000;
/// A button went down or up while the dock was in the middle of something. It's heard a moment later.
const AGAIN: usize = 21;
/// How far the pointer can slip in a click, in pixels at 100%.
const SLIP: f32 = 8.0;

/// A screen reader pressed a cell. wParam is the cell's number.
const WM_PRESS: u32 = WM_APP + 26;
#[cfg(not(feature = "released"))]
const WM_FIXTURE_FREEZE: u32 = WM_APP + 29;
/// An app he pressed didn't start.
pub(crate) const WM_NOT_STARTED: u32 = WM_APP + 31;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The left, right, and middle buttons, as a mouse message's wParam names them.
const BUTTONS: usize = 0x0001 | 0x0002 | 0x0010;

/// Match the tray's desk.log format. Append the entire line in one write
/// so messages from the tray and watcher cannot be interleaved.
pub(crate) fn failed(home: &Path, what: &str, reason: &str) {
    record(home, &format!("FAILED {what}: {reason}"));
}

pub(crate) fn record(home: &Path, message: &str) {
    use std::io::Write;
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let line = format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {message}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, std::process::id()
    );
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(home.join("desk.log")) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Write one line to the file named by ROCKER_DOCK_LOG, when a test or a bug hunt sets it. Without it this does
/// nothing and costs nothing at rest.
fn log(line: impl FnOnce() -> String) {
    thread_local! {
        static FILE: Option<PathBuf> = std::env::var_os("ROCKER_DOCK_LOG").map(PathBuf::from);
    }
    FILE.with(|file| {
        if let Some(file) = file {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
                let _ = writeln!(f, "{}", line());
            }
        }
    });
}

fn timer_of(wait: Wait) -> usize {
    match wait {
        Wait::Rest => REST,
        Wait::Leave => LEAVE,
        Wait::Aside => ASIDE,
    }
}

/// One slide: how far down the pieces are pushed goes from `a` to `b` over `ms`.
struct Slide {
    from: Instant,
    ms: u32,
    a: i32,
    b: i32,
}

/// What only the real dock has: his windows, his pins, and the rules for hiding.
struct Live {
    _watch: Watch,
    bar: Option<bar::Thread>,
    list: List,
    pins: Vec<group::Pin>,
    hide: Hide,
    says: Says,
    waiting: Waiting,
    /// His "Always show Rocker’s taskbar" setting.
    always: bool,
    /// Since when the bottom of the main screen has been kept for a bar. See `KEPT`.
    kept: Option<Instant>,
    /// The one clear row along the bottom that listens for the pointer while the dock is behind a window.
    edge: Option<Glass>,
    /// Names already looked up, by cell.
    names: HashMap<String, String>,
    began: Instant,
}

struct Dock {
    options: Options,
    shown: Shown,
    view: View,
    /// The whole main screen.
    monitor: Rect,
    /// The main screen down to where the dock stands: the top of Windows' taskbar while that shows.
    screen: Rect,
    icons: Icons,
    /// A window that's never shown. It owns the timers and hears Windows' news.
    heart: HWND,
    /// Where to write how long coming back took, and how many times it's been done. Only a bench asks for this.
    come_back: Option<(PathBuf, u32)>,
    /// None when the apps are made up.
    live: Option<Live>,
    slide: Option<Slide>,
    /// How far down the pieces are pushed now.
    down: i32,
    /// The window of ours that Windows will tell when the pointer leaves it.
    tracked: isize,
    pending: Option<input::focus::Pending>,
    /// What the left button went down on, and where. An app's place in the row can change before it comes up.
    held: Option<(String, (i32, i32))>,
    sound_listening: bool,
    sound_delta: i32,
    popup: Option<Popup>,
    sent_frame: bool,
    /// How many times the network was asked about again since the last wake.
    network_asks: usize,
    handed_over: bool,
    watcher: HWND,
    marker: Option<crate::taskbar::Marker>,
    #[cfg(not(feature = "released"))]
    fixture_edge: Option<Instant>,
    last_presence: usize,
}

thread_local! {
    static DOCK: RefCell<Option<Dock>> = const { RefCell::new(None) };
    // Broadcasts reach every surface, even during a mutable borrow of DOCK.
    // Let all copies replace one wait on the hidden owner window.
    static HEART: Cell<Option<HWND>> = const { Cell::new(None) };
    /// The PC woke, or he unlocked it. The next `SCREEN` wait takes this.
    static WOKE: Cell<bool> = const { Cell::new(false) };
    /// The numbers Windows gave for the shell's messages and for "Explorer started again". They aren't fixed.
    static NUMBERS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    static HOST_MESSAGE: Cell<u32> = const { Cell::new(0) };
    /// News came while the dock was in the middle of something, so it was never heard.
    static MISSED: Cell<bool> = const { Cell::new(false) };
    /// Buttons that went down or up meanwhile: the window, the place, and which.
    static BUTTONS_MISSED: RefCell<Vec<(isize, (i32, i32), u32)>> = const { RefCell::new(Vec::new()) };
}

/// Run something on the dock, unless it's already in the middle of something: Windows sometimes sends a message
/// while an earlier one is still being answered.
fn with<R>(job: impl FnOnce(&mut Dock) -> R) -> Option<R> {
    DOCK.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.as_mut().map(job)))
}

/// The same for Windows' news about other windows. Unheard news brings the next check forward.
fn news(window: HWND, job: impl FnOnce(&mut Dock)) {
    if with(job).is_none() {
        MISSED.set(true);
        // Safety: one wait on our own window. Setting it again replaces it.
        unsafe { SetTimer(Some(window), RECHECK, 100, None) };
    }
}

/// The same for his buttons, in the order he pressed them. A click is never thrown away.
fn buttons(window: HWND, new: Option<((i32, i32), u32)>) {
    let mut all = BUTTONS_MISSED.take();
    all.extend(new.map(|(at, message)| (window.0 as isize, at, message)));
    let mut left = all.into_iter();
    while let Some((on, at, message)) = left.next() {
        if with(|d| d.button(HWND(on as *mut c_void), at, message)).is_none() {
            BUTTONS_MISSED.with_borrow_mut(|b| {
                b.push((on, at, message));
                b.extend(left);
            });
            // Safety: one wait on our own window. Setting it again replaces it.
            unsafe { SetTimer(Some(window), AGAIN, 15, None) };
            return;
        }
    }
}

/// The name every dock window's class has. A test's copy gets names of its own, so it can run beside the real one.
pub fn class() -> String {
    format!("RockerDock{}", std::env::var("DESK_TEST_NAME").unwrap_or_default())
}

/// Whether Windows is set to light for apps. Dark if it can't be read.
pub fn windows_is_light() -> bool {
    let mut value = 0u32;
    let mut size = 4u32;
    // Safety: one number is read from this user's own settings into four bytes.
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut value as *mut u32 as *mut c_void), Some(&mut size)) };
    read.is_ok() && value != 0
}

/// The main screen's scaling now. What Windows gives for the whole system stays as it was when he signed in.
pub(crate) fn main_scale() -> f32 {
    let (mut dpi, mut same) = (96, 96);
    // Safety: writes to two numbers of ours. If it fails they stay at 96, which is no scaling.
    unsafe {
        let _ = GetDpiForMonitor(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    dpi as f32 / 96.0
}

/// How long the strip has been kept before a window over it counts as a game's. Windows moves the maximized windows up a moment
/// after it's asked for the strip.
const KEPT: Duration = Duration::from_secs(2);

/// How high the row at the bottom is that brings the bar up. With another screen right below, the pointer goes through and nothing
/// stops it on the last row, so there it's 4 high.
fn row_height(monitor: Rect, scale: f32) -> i32 {
    let below = RECT { left: monitor.x, top: monitor.bottom(), right: monitor.right(), bottom: monitor.bottom() + 1 };
    // Safety: asks which screen has a part of the desktop, if any does.
    let open = unsafe { MonitorFromRect(&below, MONITOR_DEFAULTTONULL) }.is_invalid();
    if open { 1 } else { (4. * scale).round() as i32 }
}

/// The main screen, edge to edge, in pixels.
pub fn main_screen() -> Rect {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // Safety: asks about the screen that holds the corner of the desktop, and fills a struct of the size given.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut info);
    }
    let r = info.rcMonitor;
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

impl Dock {
    fn host(&self, action: usize) -> bool {
        let Some(host) = self.options.host else { return false };
        let window = HWND(host.window as *mut _);
        let mut pid = 0;
        // Safety: verifies the tray process from which this dock was started before sending a numeric notice.
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut pid));
            pid == host.pid && HOST_MESSAGE.get() != 0
                && PostMessageW(Some(window), HOST_MESSAGE.get(), WPARAM(action), LPARAM(self.heart.0 as isize)).is_ok()
        }
    }

    fn style(&self) -> (Look, TextSize) {
        let chosen = if self.options.host.is_some() {
            self.options.data.as_ref().and_then(|folder| std::fs::read(folder.join("settings.json")).ok())
                .and_then(|text| serde_json::from_slice::<serde_json::Value>(&text).ok())
                .and_then(|data| serde_json::from_value::<rocker_theme::Chosen>(data.get("theme")?.clone()).ok())
        } else {
            None
        };
        if let Some(chosen) = chosen {
            let text = match chosen.text {
                rocker_theme::Text::Normal => TextSize::Normal,
                rocker_theme::Text::Large => TextSize::Large,
                rocker_theme::Text::Largest => TextSize::Largest,
            };
            return (Look::chosen(&chosen, !chosen.dark()), text);
        }
        (Look::of(self.options.theme, self.options.light.unwrap_or_else(windows_is_light)), self.options.text)
    }

    /// Read the facts again and build what to show.
    fn refresh(&mut self) {
        let scale = main_scale();
        let (look, text) = self.style();
        if scale != self.view.scale {
            // Icons are fetched at the size they're shown.
            self.icons.clear();
        }
        if let Some(count) = self.options.made_up {
            let solid = self.view.solid;
            let (pointer, pressed, start_open) = (self.view.pointer, self.view.pressed, self.view.start_open);
            let status = self.options.host.is_some().then(|| self.view.status.clone());
            self.view = made::view(count, &mut self.icons, look, scale, text);
            self.view.solid = solid;
            (self.view.pointer, self.view.pressed, self.view.start_open) = (pointer, pressed, start_open);
            if let Some(status) = status { self.view.status = status; }
        }
        (self.view.look, self.view.scale, self.view.text) = (look, scale, text);
        self.monitor = main_screen();
        self.screen = Rect::new(self.monitor.x, self.monitor.y, self.monitor.w, if self.options.host.is_some() || self.options.made_up.is_some() || std::env::var_os("ROCKER_DOCK_FRAME_EVENT").is_some() { self.monitor.h } else { watch::floor(self.monitor) - self.monitor.y });
        self.rebuild();
    }

    // Integration point for the other apps' icon host. On return, stop
    // it synchronously before acknowledging the watcher.
    fn handover(&mut self, active: bool) -> bool {
        if active && self.live.is_some() && self.cover() == Cover::Full { return false; }
        self.handed_over = active;
        if active {
            // A prepared frame or a usable one-pixel edge must still
            // exist when Windows gives us the bottom of the screen.
            let edge = self.live.as_ref().and_then(|l| l.edge);
            if !self.shown.ready() && edge.is_none() { return false; }
            if self.shown.ready() { self.draw(); }
            self.shown.reveal();
            if let Some(edge) = edge {
                edge.show();
                if !unsafe { IsWindowVisible(edge.hwnd()) }.as_bool() { return false; }
            } else if !self.shown.visible() { return false; }
            self.tell_presence();
            // The watcher owns the strip, so it can release it if this
            // process is killed. Keep these surfaces until read-back.
        }
        true
    }

    fn returned(&mut self) {
        self.handed_over = false;
        self.timer(CLOCK, None);
        self.edge(false);
        self.away();
        self.shown.prepared = true;
        if let Some(bar) = self.live.as_mut().and_then(|l| l.bar.take()) { bar.leave(); }
    }

    fn draw(&mut self) {
        let drawn = self.shown.draw(&self.view, self.screen);
        if drawn > 0 { log(|| format!("presented {drawn} solid {}", self.view.solid)); }
        if !self.sent_frame && self.shown.ready() {
            self.sent_frame = true;
            say_first_frame();
            self.host(host::FRAME);
            self.tell_presence();
        }
    }

    fn tell_presence(&mut self) {
        if !self.sent_frame || !self.handed_over { return; }
        let place = self.live.as_ref().map(|live| live.hide.place());
        let presence = match place {
            Some(hide::Place::Gone) => host::DOCK_FULLSCREEN,
            _ if self.shown.is_up() => host::DOCK_VISIBLE,
            _ => host::DOCK_HIDDEN,
        };
        if presence == host::DOCK_FULLSCREEN && presence != self.last_presence {
            self.ask_watcher(host::END_PEEK);
        } else if self.last_presence == host::DOCK_FULLSCREEN && presence != self.last_presence {
            self.ask_watcher(host::GAME_LEFT);
            // Don't leave a missed window for the slow check games get.
            if self.live.is_some() { self.timer(RECHECK, Some(100)); }
        }
        if presence != self.last_presence && self.host(presence) {
            self.last_presence = presence;
        }
    }

    fn ask_watcher(&self, message: u32) -> bool {
        self.handed_over && !self.watcher.is_invalid() && unsafe {
            PostMessageW(Some(self.watcher), message, WPARAM(0), LPARAM(self.heart.0 as isize)).is_ok()
        }
    }

    fn clock_words(&mut self) -> u32 {
        let now = times::now();
        if self.options.made_up.is_none() {
            (self.view.status.time, self.view.status.date, self.view.status.date_long) = (now.time, now.date, now.date_long);
        }
        now.until_next
    }

    // A slide can leave surfaces up briefly after auto-hide stopped the clock.
    fn clock_visible(&self) -> bool {
        self.shown.is_up() && self.live.as_ref().is_none_or(|live| {
            matches!(live.hide.place(), hide::Place::Out | hide::Place::Up)
        })
    }

    /// Set the clock's words and ask to be woken when the minute turns. One wake-up a minute, and only while shown.
    fn refresh_clock(&mut self) {
        log(|| "clock".into());
        // Hover text is a snapshot of the clock's accessible name. Keep an
        // already open tooltip in step without reopening any menu.
        let clock_tip = self.popup.as_ref().is_some_and(|p| !p.card.active &&
            self.shown.laid().and_then(|l| l.cell(CellId::Clock)).is_some_and(|c| c.name == p.card.title));
        let until_next = self.clock_words();
        self.timer(CLOCK, Some(until_next));
        self.draw();
        if clock_tip && let Some(anchor) = self.anchor(CellId::Clock)
            && let Some(clock) = self.shown.laid().and_then(|l| l.cell(CellId::Clock))
            && let Some(p) = self.popup.as_mut()
        {
            p.card.title.clone_from(&clock.name);
            p.card.anchor = anchor;
            self.draw_card();
        }
    }

    fn tick(&mut self) {
        self.refresh_clock();
        self.host(host::REFRESH_NETWORK);
    }

    /// Ask again after a wake, until the answer is a connection or the waits run out.
    fn ask_network_again(&mut self) {
        self.timer(NETWORK, None);
        let seen = self.clock_visible();
        // The first question here is always asked. What the dock shows can still be from before the sleep,
        // because the tray says nothing when its answer hasn't changed.
        if seen && self.network_asks > 0 && self.view.status.net != Net::None { return; }
        // The tray answers only for a dock that shows. While it's hidden the waits still run, in case it comes back.
        if seen { self.host(host::REFRESH_NETWORK); }
        self.network_asks += 1;
        if let Some(&ms) = NETWORK_WAITS.get(self.network_asks) { self.timer(NETWORK, Some(ms)); }
    }

    /// The tray's answer. A connection found by asking again ends the asking.
    fn network_is(&mut self, net: Net) {
        self.view.status.net = net;
        if net != Net::None && self.network_asks > 0 { self.timer(NETWORK, None); }
    }

    fn timer(&self, which: usize, ms: Option<u32>) {
        // Safety: starts or stops a timer on our own hidden window. Starting one again replaces it.
        unsafe {
            match ms {
                Some(ms) => {
                    SetTimer(Some(self.heart), which, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.heart), which);
                }
            }
        }
    }
}

/// What the real dock does with his windows.
impl Dock {
    /// The cells again, from the windows and the pins.
    fn rebuild(&mut self) {
        let Some(live) = self.live.as_mut() else { return };
        let groups = group::groups(&live.pins, &live.list);
        self.view.rocker_open = false;
        self.view.rocker_front = false;
        for w in live.list.windows().iter().filter(|w| group::rocker(&w.exe)) {
            let window = HWND(w.id as _);
            if input::main_window(window) || w.title == "Rocker" {
                self.view.rocker_open = true;
                self.view.rocker_front |= live.list.front() == Some(w.id);
            }
        }
        let px = (scene::ICON * self.view.scale).round() as u32;
        let (names, icons) = (&mut live.names, &mut self.icons);
        self.view.apps = live::apps(
            &live.pins,
            &groups,
            |g, pin| {
                if let Some(name) = pin.map(|p| p.name.clone()).filter(|n| !n.is_empty()) {
                    return name;
                }
                let first = g.windows.first();
                let (id, exe) = first.map_or(("", ""), |w| (w.app_id.as_str(), w.exe.as_str()));
                names
                    .entry(g.key.clone())
                    .or_insert_with(|| Some(watch::name_of(id, exe)).filter(|n| !n.is_empty()).or_else(|| Some(live::name_from_path(exe)).filter(|n| !n.is_empty())).unwrap_or_else(|| first.map_or("App".into(), |w| w.title.clone())))
                    .clone()
            },
            |g, pin| {
                let first = g.windows.first();
                let (id, exe) = pin.map(|p| (p.app_id.as_str(), p.exe.as_str())).or(first.map(|w| (w.app_id.as_str(), w.exe.as_str()))).unwrap_or_default();
                if let Some(mark) = live::ours(id, exe, pin.map_or("", |p| p.open.as_str())) {
                    return Face::Ours(mark);
                }
                live::icon_names(pin, first).iter().find_map(|name| icons.get(name, px)).map_or(Face::Blank, Face::Real)
            },
        );
    }

    /// Keep one piece of news, and act once Windows has been quiet for 50 ms.
    fn hear(&mut self, news: News) {
        let Some(live) = self.live.as_mut() else { return };
        log(|| format!("heard {news:?}"));
        let background = matches!(news, News::Made(_) | News::Changed(_) | News::Wants(_));
        if background && live.hide.place() == hide::Place::Gone {
            return live.waiting.defer(news);
        }
        let wait = live.waiting.add(news, live.began.elapsed().as_millis() as u64);
        self.timer(QUIET, Some(wait));
    }

    /// Hear about any window the news left out.
    fn recheck(&mut self) {
        // A game never pays for it more than twice a minute.
        let full = self.foreground_full();
        self.timer(RECHECK, Some(if full { 30_000 } else { RECHECK_MS }));
        if full { return; }
        let Some(live) = self.live.as_ref() else { return };
        let mut missed = live.list.missed(&Real);
        // The news that a game ended can be lost as well.
        let still_gone = live.hide.place() == hide::Place::Gone;
        if MISSED.take() || still_gone { missed.push(News::Sized); }
        for one in missed { self.hear(one); }
    }

    /// Windows has gone quiet: take in everything it said, once, and see what has the screen now.
    fn settle(&mut self) {
        self.timer(QUIET, None);
        // Recheck only the foreground on a possible exit. Don't
        // enumerate apps or decode icons while the game keeps focus.
        if self.foreground_full() {
            self.event(Event::Cover(Cover::Full));
            self.away();
            self.timer(CLOCK, None);
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        let (mut changed, mut front) = (false, false);
        for news in live.waiting.take() {
            front |= matches!(news, News::Front(_));
            changed |= live.list.hear(news, &Real);
        }
        if changed {
            self.rebuild();
        }
        self.check_focus(false);
        let was_solid = self.view.solid;
        let cover = self.cover();
        changed |= self.view.solid != was_solid;
        if cover == Cover::Full {
            // The edge may already be up while a previous slide is
            // finishing. A change from Away to Gone emits no Hide.
            self.event(Event::Cover(Cover::Full));
            self.away();
            self.timer(CLOCK, None);
        } else if cover == Cover::Window && !self.sent_frame && self.options.host.is_some() {
            // Gone -> Away only creates the edge. Prepare both pieces
            // off screen before handing over to that edge.
            self.come(false);
            self.away();
        }
        let Some(live) = self.live.as_mut() else { return };
        let mut orders = Vec::new();
        if front {
            orders.extend(live.hide.on(Event::Front));
        }
        orders.extend(live.hide.on(Event::Cover(cover)));
        log(|| format!("settled: {} windows, changed {changed}, cover {cover:?}, orders {orders:?}", live.list.windows().len()));
        self.carry(orders);
        if changed && self.shown.is_up() {
            self.draw();
        }
    }

    /// What has the screen now: nothing, a window that wants the dock's room, or a full-screen app.
    fn cover(&mut self) -> Cover {
        if self.foreground_full() { return Cover::Full; }
        let Some(live) = self.live.as_mut() else { return Cover::Clear };
        // Front first, with the desktop's own window among them: what's behind that can't be seen.
        let on: Vec<cover::On> = list::Desk::all(&Real).into_iter().filter(|id| live.list.has(*id) || watch::is_whole_desktop(*id, self.monitor)).filter_map(watch::on_main_screen).collect();
        live.says.state = watch::windows_says_full_screen();
        // Windows' word that a full-screen app opened can outlive the app. With nothing across the screen in front,
        // it's old news.
        if live.says.bar && !on.first().is_some_and(|w| cover::covers(w.at, self.monitor, &w.class)) {
            live.says.bar = false;
        }
        // Windows' word is about whatever is in front, on any screen. Between two windows nothing is in front for a
        // moment, and then it still counts, so the dock doesn't come up over a game.
        // Safety: plain reads of the window in front and which screen it's on.
        let here = unsafe {
            let front = GetForegroundWindow();
            front.is_invalid() || MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) == MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
        };
        let (whole, free) = watch::screens();
        live.kept = (free.bottom() < whole.bottom()).then(|| live.kept.unwrap_or_else(Instant::now));
        let kept = live.kept.is_some_and(|since| since.elapsed() >= KEPT);
        live.says = live.says.about(on.first(), kept, input::focus::fills_another_screen);
        self.view.solid = live.always && cover::solid(&on, bar::strip(self.monitor, self.view.scale));
        let pieces = if live.always { [Rect::default(); 2] } else {
            let laid = scene::lay_out(&self.view, self.screen, &self.shown.words);
            [laid.apps.at, laid.status.at]
        };
        cover::cover(&on, self.monitor, &pieces, live.always, live.says.game_here(here))
    }

    // A full-screen window can be absent from Alt+Tab or not yet on
    // the app list. Inspect the foreground before showing anything.
    fn foreground_full(&self) -> bool {
        let Some(live) = &self.live else { return false; };
        let front = unsafe { GetForegroundWindow() };
        if front.is_invalid() { return live.says.about(None, false, input::focus::fills_another_screen).bar; }
        let Some(on) = watch::on_main_screen(front.0 as isize) else { return false; };
        if !cover::covers(on.at, self.monitor, &on.class) { return false; }
        let says = cover::Says { state: watch::windows_says_full_screen(), ..live.says };
        let game = says.about(Some(&on), live.kept.is_some_and(|since| since.elapsed() >= KEPT), input::focus::fills_another_screen).game();
        cover::cover(&[on], self.monitor, &[], live.always, game) == Cover::Full
    }

    fn event(&mut self, event: Event) {
        let Some(live) = self.live.as_mut() else { return };
        let orders = live.hide.on(event);
        if !orders.is_empty() {
            log(|| format!("{event:?}: orders {orders:?}"));
        }
        self.carry(orders);
    }

    fn carry(&mut self, orders: Vec<Order>) {
        for order in orders {
            match order {
                Order::Show { slide } => self.come(slide),
                Order::Hide { slide } => self.go(slide),
                Order::Edge(on) => self.edge(on),
                Order::Start(wait, ms) => self.timer(timer_of(wait), Some(ms)),
                Order::Stop(wait) => self.timer(timer_of(wait), None),
                Order::Clock(true) if self.shown.is_up() => self.timer(CLOCK, Some(times::now().until_next)),
                Order::Clock(true) => self.timer(CLOCK, None),
                Order::Clock(false) => self.timer(CLOCK, None),
            }
        }
        self.tell_presence();
    }

    /// How far down the pieces go to be off the screen: their own height, the gap under them, and their shadow.
    fn far(&self) -> i32 {
        ((scene::HIGH + scene::GAP + scene::SHADOW_BLUR * 1.5) * self.view.scale).ceil() as i32
    }

    fn come(&mut self, slide: bool) {
        if self.foreground_full() {
            self.event(Event::Cover(Cover::Full));
            return;
        }
        self.clock_words();
        if slide && watch::animations_on() {
            // From where it is, if it was on its way down, and from under the screen otherwise.
            let from = if self.shown.is_up() { self.down } else { self.far() };
            self.shown.slide(from);
            self.down = from;
            self.draw();
            self.slide = Some(Slide { from: Instant::now(), ms: hide::UP_MS, a: from, b: 0 });
            self.timer(SLIDE, Some(10));
        } else {
            self.stop_slide();
            self.shown.slide(0);
            self.down = 0;
            self.draw();
            if slide { self.check_pointer(); }
        }
    }

    fn check_pointer(&mut self) {
        if self.live.as_ref().is_some_and(|l| l.hide.over()) && !watch::pointer_is_over(&class()) {
            self.event(Event::Over(false));
        }
    }

    fn go(&mut self, slide: bool) {
        if slide && self.shown.is_up() && watch::animations_on() {
            self.slide = Some(Slide { from: Instant::now(), ms: hide::DOWN_MS, a: self.down, b: self.far() });
            self.timer(SLIDE, Some(10));
        } else {
            self.away();
        }
    }

    /// Off the screen now: the dock's windows are destroyed, and nothing of it is left to draw.
    fn away(&mut self) {
        self.cancel_focus();
        self.stop_sound();
        self.stop_slide();
        self.close_card();
        self.timer(input::HOVER, None);
        self.shown.hide();
        self.tell_presence();
        self.down = 0;
        (self.view.pointer, self.view.pressed) = (None, None);
        if self.live.as_ref().is_none_or(|l| l.edge.is_none_or(|e| e.0 != self.tracked)) {
            self.tracked = 0;
        }
    }

    fn stop_slide(&mut self) {
        if self.slide.take().is_some() {
            self.timer(SLIDE, None);
        }
    }

    /// One frame of a slide. Windows only moves the pictures it already has, so nothing is drawn again.
    fn slide_step(&mut self) {
        let Some(slide) = &self.slide else { return self.timer(SLIDE, None) };
        let part = (slide.from.elapsed().as_secs_f32() * 1000.0 / slide.ms as f32).min(1.0);
        // Fast at first and slowing into place.
        let eased = 1.0 - (1.0 - part).powi(3);
        let (a, b) = (slide.a, slide.b);
        self.down = a + ((b - a) as f32 * eased).round() as i32;
        self.shown.slide(self.down);
        if part >= 1.0 {
            if b > 0 {
                self.away();
            } else {
                self.stop_slide();
                self.check_pointer();
            }
        }
    }

    /// Make or destroy the one clear row along the bottom. It's the only thing of the dock's on the screen while the
    /// dock is behind a window, and it's still until the pointer reaches it.
    fn edge(&mut self, on: bool) {
        let class = class();
        let high = row_height(self.monitor, self.view.scale);
        let (monitor, row) = (self.monitor, self.screen.bottom() - high);
        let Some(live) = self.live.as_mut() else { return };
        if let Some(edge) = live.edge.take() {
            if self.tracked == edge.0 {
                self.tracked = 0;
            }
            edge.destroy();
        }
        if on {
            let Some(edge) = Glass::make(&class, "Rocker dock: edge", false) else {
                // Losing the only way to reveal the bar is a failure,
                // never a user request to forget their choice.
                unsafe { PostQuitMessage(1); }
                return;
            };
            // As near to clear as Windows will still count as there, so the pointer lands on it and not under it.
            let mut row_of = Canvas::new(monitor.w, high);
            row_of.px.fill(0x0100_0000);
            if !edge.present(&row_of, monitor.x, row) {
                edge.destroy();
                unsafe { PostQuitMessage(1); }
                return;
            }
            if !self.shown.prepared { edge.show(); }
            live.edge = Some(edge);
        }
    }

    fn is_edge(&self, window: HWND) -> bool {
        self.live.as_ref().is_some_and(|l| l.edge.is_some_and(|e| e.0 == window.0 as isize))
    }

    /// The pointer moved on one of the dock's windows. `at` is where, on the screen.
    fn moved(&mut self, window: HWND, at: (i32, i32), buttons: bool) {
        if self.tracked != window.0 as isize {
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
            // Safety: asks Windows to say once when the pointer leaves this window of ours. It starts no timer.
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
            self.tracked = window.0 as isize;
        }
        if self.is_popup(window) {
            self.timer(input::CARD_LEAVE, None);
            if self.popup.as_mut().is_some_and(|p| p.hover(at)) {
                self.draw_card();
            }
        } else if self.is_edge(window) {
            self.event(Event::EdgeMove { button: buttons });
        } else {
            let cell = self.shown.laid().and_then(|l| l.cell_at(at.0, at.1)).map(|c| c.id);
            if self.handed_over && cell == Some(CellId::Quick) {
                self.listen_sound(true);
            } else {
                self.stop_sound();
            }
            if self.view.pointer != cell {
                self.view.pointer = cell;
                self.draw();
                if !buttons {
                    let delay = if self.popup.is_some() { 1 } else { input::mouse_delay() };
                    self.timer(input::HOVER, cell.map(|_| delay));
                }
            }
        }
        if self.live.as_ref().is_some_and(|l| !l.hide.over() && l.hide.place() != hide::Place::Away) {
            self.event(Event::Over(true));
        }
    }

    /// The pointer left one of the dock's windows.
    fn left(&mut self, window: HWND) {
        if self.tracked == window.0 as isize {
            self.stop_sound();
            self.tracked = 0;
        }
        if self.is_edge(window) {
            self.event(Event::EdgeLeave);
        } else if !self.is_popup(window) && (self.view.pointer.is_some() || self.view.pressed.is_some()) {
            (self.view.pointer, self.view.pressed) = (None, None);
            self.timer(input::HOVER, None);
            if self.shown.is_up() {
                self.draw();
            }
        }
        if self.live.as_ref().is_some_and(|l| l.hide.over()) && !watch::pointer_is_over(&class()) {
            self.event(Event::Over(false));
        }
        if self.popup.as_ref().is_some_and(|p| !p.card.active) {
            self.timer(input::CARD_LEAVE, Some(200));
        }
    }

    /// A mouse button went down or came up on one of the dock's windows.
    fn button(&mut self, window: HWND, at: (i32, i32), message: u32) {
        if self.is_popup(window) {
            if message == WM_LBUTTONUP
                && let Some(action) = self.popup.as_ref().and_then(|p| p.action(at))
            {
                self.act(action);
            }
            return;
        }
        if self.is_edge(window) {
            if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                self.event(Event::EdgePress);
            }
            return;
        }
        let cell = self.shown.laid().and_then(|l| l.cell_at(at.0, at.1)).map(|c| c.id);
        if message == WM_LBUTTONDOWN && self.pending.as_ref().is_some_and(|p| Some(p.cell) != cell) {
            self.cancel_focus();
        }
        match message {
            WM_LBUTTONDOWN => {
                if cell == Some(CellId::Quick) { self.host(host::SOUND_DOWN); }
                self.view.pressed = cell;
                self.held = cell.map(|c| (show::key_of(c, &self.view), at));
                self.draw();
            }
            WM_LBUTTONUP => {
                // A press counts for what it began on: when it ends there, and when it ends where it began but the row or the
                // whole bar has moved meanwhile.
                let held = self.held.take();
                self.view.pressed = None;
                let on = held.and_then(|(key, from)| {
                    let still = (at.0 - from.0).abs().max((at.1 - from.1).abs()) as f32 <= SLIP * self.view.scale;
                    if !still && cell.is_none_or(|c| show::key_of(c, &self.view) != key) { return None; }
                    self.shown.laid().and_then(|l| show::find(&key, l, &self.view))
                });
                self.draw();
                if let Some(cell) = on {
                    self.press(cell, Press::Left);
                }
            }
            WM_MBUTTONUP => {
                if let Some(cell) = cell {
                    self.press(cell, Press::Middle);
                }
            }
            WM_RBUTTONUP => self.press(cell.unwrap_or(CellId::Start), Press::Right),
            _ => {}
        }
    }

    /// One wait ran out.
    fn done(&mut self, wait: Wait) {
        self.timer(timer_of(wait), None);
        #[cfg(not(feature = "released"))]
        if wait == Wait::Rest && let Some(started) = self.fixture_edge.take() {
            self.event(Event::Done(wait, true));
            if self.shown.visible() { log(|| format!("edge to frame {:.2}", started.elapsed().as_secs_f64() * 1000.0)); }
            return;
        }
        let (x, y) = watch::pointer();
        let bottom = self.screen.bottom();
        let on_row = y >= bottom - row_height(self.monitor, self.view.scale) && y < bottom && x >= self.monitor.x && x < self.monitor.right();
        self.event(Event::Done(wait, on_row));
    }

    /// A setting or the screen changed: read the facts again, and see what has the screen.
    fn look_again(&mut self, screen_too: bool) {
        self.timer(if screen_too { SCREEN } else { LOOK }, None);
        if screen_too && WOKE.take() {
            self.network_asks = 0;
            self.timer(NETWORK, Some(NETWORK_WAITS[0]));
        }
        let layout = (self.screen, self.view.scale, self.view.text);
        let look = self.view.look;
        self.refresh();
        let strip = bar::strip(self.monitor, self.view.scale);
        if let Some(live) = self.live.as_mut() {
            if screen_too && let Some(bar) = &live.bar {
                // What Windows kept for the old screen is given back, and asked for again on the new one.
                bar.ask(bar::Ask::Again((live.always && self.options.host.is_none()).then_some(strip)));
            }
            if live.edge.is_some() {
                self.edge(true);
            }
        }
        // A card uses pixel coordinates from its opening layout. A broadcast
        // alone doesn't invalidate them (for example, a time-zone change).
        if layout != (self.screen, self.view.scale, self.view.text) {
            self.close_card();
        }
        if self.clock_visible() && self.cover() != Cover::Full {
            // Read local time before drawing and realign the existing minute timer.
            // Hidden docks already refresh on reveal through come and DOCK_VISIBLE.
            if screen_too { self.tick(); } else { self.refresh_clock(); }
            if look != self.view.look { self.draw_card(); }
        }
        self.hear(News::Sized);
    }

}

/// His one setting, from the dock's own file: `{"always": true}` in `dock.json`. On unless he turned it off.
pub(crate) fn always(data: Option<&Path>) -> bool {
    let text = data.and_then(|folder| std::fs::read_to_string(folder.join("dock.json")).ok());
    text.and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v.get("always")?.as_bool()).unwrap_or(true)
}

/// The status piece before anything has told the dock about the mic, the network, or the sound. The mic reads as
/// "can't tell", never as safe.
fn status() -> Status {
    Status { mic: Mic::Unknown, net: Net::Wired, net_words: "Network".into(), sound_words: "Sound".into(), sound_muted: false, time: String::new(), date: String::new(), date_long: String::new() }
}

impl Dock {
    /// One step of the bench's hide and come back: away if it's up, and back, timed, if it's away.
    fn come_back_step(&mut self) {
        let Some((file, rounds)) = self.come_back.clone() else { return };
        if self.shown.is_up() {
            self.shown.hide();
            return;
        }
        let from = std::time::Instant::now();
        self.draw();
        let took = from.elapsed().as_secs_f64() * 1000.0;
        let so_far = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::write(&file, format!("{so_far}{took:.2}\n"));
        self.come_back = Some((file, rounds + 1));
        if rounds + 1 >= 5 {
            // Safety: stops a timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.heart), COME_BACK);
            }
        }
    }
}

/// Where on the screen a mouse message says the pointer was. The dock's windows have no frame, so a place inside one
/// is that far from its corner.
fn place_of(window: HWND, lparam: LPARAM) -> (i32, i32) {
    let mut r = RECT::default();
    // Safety: asks where a window of ours is.
    unsafe {
        let _ = GetWindowRect(window, &mut r);
    }
    (r.left + (lparam.0 & 0xFFFF) as i16 as i32, r.top + ((lparam.0 >> 16) & 0xFFFF) as i16 as i32)
}

pub(crate) fn resumed(reason: usize) -> bool {
    matches!(reason as u32, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMRESUMECRITICAL | PBT_APMRESUMESTANDBY)
}

unsafe extern "system" fn proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        host::REHIDDEN => {
            // The tray icon host can outrank Explorer again here.
            return LRESULT(0);
        }
        host::PEEK_FAILED => {
            with(|d| {
                if window == d.heart && d.handed_over && d.watcher.0 as isize == lparam.0 {
                    d.peek_failed();
                }
            });
            return LRESULT(0);
        }
        host::PING | host::CHECK_BAR | host::ARMED | host::HANDOVER | host::RETURN => {
            let ok = with(|d| {
                if window != d.heart || !d.sent_frame || d.options.host.is_none()
                    || watch::class_of(lparam.0) != "Rocker.Taskbar.Watcher" { return false; }
                #[cfg(not(feature = "released"))]
                if matches!(message, host::CHECK_BAR | host::PING) && d.options.made_up.is_some() {
                    let count = unsafe { GetPropW(window, w!("Rocker.Fake.Probes")) }.0 as usize;
                    if count != 0 {
                        unsafe { let _ = SetPropW(window, w!("Rocker.Fake.Probes"), Some(HANDLE((count + 1) as _))); }
                    }
                    let delay = unsafe { GetPropW(window, w!("Rocker.Fake.SlowBar")) }.0 as u64;
                    if (150..=250).contains(&delay) {
                        std::thread::sleep(Duration::from_millis(delay));
                    }
                }
                match message {
                    // The thread must still answer while the bar is deliberately
                    // withdrawn. Full screen has no edge, and a press on the
                    // edge takes it away for two seconds. The made-up dock
                    // reports cover directly and has no live window tracker.
                    host::CHECK_BAR => d.handed_over && d.watcher.0 as isize == lparam.0
                        && (d.shown.visible() || match &d.live {
                            Some(live) => live.hide.withdrawn()
                                || live.edge.is_some_and(|edge| unsafe { IsWindowVisible(edge.hwnd()).as_bool() }),
                            None => matches!(d.last_presence, host::DOCK_FULLSCREEN | host::DOCK_HIDDEN),
                        }),
                    host::PING if wparam.0 == 0 => true,
                    host::PING => d.watcher.0 as isize == lparam.0 && unsafe {
                        PostMessageW(Some(d.watcher), host::DOCK_PONG, wparam, LPARAM(window.0 as isize)).is_ok()
                    },
                    host::ARMED if d.marker.is_none() => {
                        d.watcher = HWND(lparam.0 as _);
                        d.marker = d.options.data.as_ref()
                            .and_then(|home| crate::taskbar::Marker::read(&home.join(host::MARKER)));
                        d.marker.is_some()
                    }
                    host::ARMED => false,
                    host::HANDOVER => d.marker.is_some() && d.watcher.0 as isize == lparam.0 && d.handover(true),
                    _ if wparam.0 == 1 => d.handover(false),
                    _ => { d.returned(); true },
                }
            });
            return LRESULT(ok.unwrap_or(false) as isize);
        }
        WM_GETOBJECT => {
            if let Some(answer) = show::sheet_of(window.0 as isize).and_then(|sheet| names::answer(&sheet, wparam, lparam)) {
                return answer;
            }
        }
        // A press never makes a dock window the active one.
        WM_MOUSEACTIVATE => {
            let active = with(|d| d.popup.as_ref().is_some_and(|p| p.glass.hwnd() == window && p.card.active)).unwrap_or(false);
            return LRESULT(if active { MA_ACTIVATE } else { MA_NOACTIVATE } as isize);
        }
        WM_TIMER if wparam.0 == CLOCK => {
            // Ignore a queued tick after hiding. The initial draw also calls tick,
            // before the apps and status windows exist.
            with(|dock| {
                if dock.clock_visible() { dock.tick(); }
            });
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == AGAIN => {
            // Safety: stops a timer on our own window.
            let _ = unsafe { KillTimer(Some(window), AGAIN) };
            buttons(window, None);
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == COME_BACK => {
            with(Dock::come_back_step);
            return LRESULT(0);
        }
        WM_TIMER => {
            // look_again stops its own timer. If DOCK was borrowed, the wait retries.
            with(|d| match wparam.0 {
                QUIET => d.settle(),
                REST => d.done(Wait::Rest),
                LEAVE => d.done(Wait::Leave),
                ASIDE => d.done(Wait::Aside),
                SLIDE => d.slide_step(),
                LOOK => d.look_again(false),
                SCREEN => d.look_again(true),
                NETWORK => d.ask_network_again(),
                RECHECK => d.recheck(),
                input::focus::CHECK => d.check_focus(true),
                input::HOVER => d.hover_card(),
                input::CARD_LEAVE => {
                    d.timer(input::CARD_LEAVE, None);
                    if !watch::pointer_is_over(&class()) {
                        d.close_card();
                    }
                }
                _ => {}
            });
            return LRESULT(0);
        }
        // The shell's own news: a window was made, closed, came to the front, was renamed, or is flashing.
        m if m != 0 && m == NUMBERS.get().0 => {
            if let Some(said) = list::shell_news(wparam.0, lparam.0) {
                news(window, |d| {
                    if matches!(said, News::Front(_)) && d.foreground_full() {
                        d.event(Event::Cover(Cover::Full));
                        d.away();
                    }
                    d.hear(said);
                });
            }
            return LRESULT(0);
        }
        watch::WM_WINDOW => {
            let said = if lparam.0 == watch::CLOAK { News::Changed(wparam.0 as isize) } else { News::Sized };
            news(window, |d| d.hear(said));
            return LRESULT(0);
        }
        WM_NOT_STARTED => {
            with(|d| d.launch_failed(wparam.0));
            return LRESULT(0);
        }
        bar::WM_FULL => {
            news(window, |d| {
                #[cfg(not(feature = "released"))]
                if d.options.made_up.is_some() && std::env::var_os("ROCKER_FAKE_SHELL").is_some() {
                    if wparam.0 == 3 || wparam.0 == 4 {
                        d.view.solid = wparam.0 == 3;
                        if d.shown.is_up() { d.draw(); }
                    } else if wparam.0 == 0 {
                        d.tick();
                        d.tell_presence();
                    } else if d.handed_over {
                        d.timer(CLOCK, None);
                        d.away();
                        if wparam.0 == 1 {
                            d.ask_watcher(host::END_PEEK);
                            d.host(host::DOCK_FULLSCREEN);
                            d.last_presence = host::DOCK_FULLSCREEN;
                        }
                    }
                    return;
                }
                if let Some(live) = d.live.as_mut() {
                    live.says.bar = wparam.0 != 0;
                }
                if wparam.0 != 0 && d.foreground_full() {
                    d.event(Event::Cover(Cover::Full));
                    d.away();
                }
                d.hear(News::Sized);
            });
            return LRESULT(0);
        }
        // These come in bursts, and some arrive in the middle of other work. One short wait gathers them.
        WM_POWERBROADCAST if !resumed(wparam.0) => {}
        WM_TIMECHANGE | WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_POWERBROADCAST => {
            if message == WM_POWERBROADCAST { WOKE.set(true); }
            if let Some(heart) = HEART.get() {
                let which = if matches!(message, WM_SETTINGCHANGE | WM_TIMECHANGE) { LOOK } else { SCREEN };
                // Safety: one wait on our own window. Setting it again replaces it.
                unsafe { SetTimer(Some(heart), which, 100, None) };
            }
        }
        m if m != 0 && m == NUMBERS.get().1 => {
            // The watcher checks the Explorer PID and HWND before
            // asking a hosted dock to rebuild the reservation.
            with(|d| { if !d.handed_over { d.timer(SCREEN, Some(100)); } });
        }
        WM_MOUSEMOVE => {
            with(|d| d.moved(window, place_of(window, lparam), wparam.0 & BUTTONS != 0));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            with(|d| d.left(window));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
            buttons(window, Some((place_of(window, lparam), message)));
            return LRESULT(0);
        }
        WM_PRESS => {
            with(|d| {
                if window == d.heart && let Some(cell) = d.shown.cell_of(wparam.0 as i32, &d.view) {
                    d.press(cell, Press::Left);
                }
            });
            return LRESULT(0);
        }
        input::WM_CARD_PRESS => {
            with(|d| {
                if let Some(action) = d.popup.as_ref().filter(|p| p.glass.0 == lparam.0).and_then(|p| p.invoke(wparam.0 as i32)) {
                    d.act(action);
                }
            });
            return LRESULT(0);
        }
        #[cfg(not(feature = "released"))]
        m if m == WM_APP + 98 && std::env::var_os("ROCKER_DOCK_FRAME_EVENT").is_some() => {
            with(|dock| {
                if dock.is_edge(window) {
                    dock.fixture_edge = Some(Instant::now());
                    dock.event(Event::EdgeMove { button: false });
                }
            });
            return LRESULT(0);
        }
        #[cfg(not(feature = "released"))]
        WM_FIXTURE_FREEZE => {
            with(|d| {
                if d.options.made_up.is_some() && std::env::var_os("ROCKER_FAKE_SHELL").is_some() {
                    std::thread::sleep(Duration::from_secs(match wparam.0 { 65 => 65, 7 => 7, 3 => 3, _ => 5 }));
                }
            });
            return LRESULT(0);
        }
        WM_COPYDATA => {
            let updated = with(|dock| window == dock.heart && dock.status_message(wparam.0 as isize, lparam)).unwrap_or(false);
            return LRESULT(updated as isize);
        }
        WM_KEYDOWN => {
            with(|d| { if d.is_popup(window) { d.popup_key(wparam.0); } });
            return LRESULT(0);
        }
        WM_INPUT => {
            with(|d| d.sound_raw(lparam));
            // DefWindowProc releases the Windows input packet.
        }
        WM_MOUSEWHEEL => {
            with(|d| {
                let delta = (wparam.0 >> 16) as i16;
                // Without raw input (including the stand-in), use the
                // screen point Windows supplied. Never count both.
                if !d.sound_listening && d.over_sound(window, lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32) {
                    d.turn_sound(delta);
                }
                let slices = i32::from(delta) / 120;
                if d.is_popup(window) && d.popup.as_mut().is_some_and(|p| p.scroll(-slices * 3)) {
                    d.draw_card();
                }
            });
            return LRESULT(0);
        }
        WM_ACTIVATE if wparam.0 & 0xffff == WA_INACTIVE as usize => {
            with(|d| { if d.is_popup(window) { d.close_card(); } });
        }
        m if m != 0 && m == HOST_MESSAGE.get() => {
            with(|d| {
                if window == d.heart && d.options.host.is_some_and(|host| host.window == lparam.0) {
                    match wparam.0 {
                        host::QUICK_ICONS if d.handed_over => d.quick_icons(),
                        host::PINS_CHANGED => {
                            if let (Some(live), Some(home)) = (&mut d.live, &d.options.data)
                                && let Ok(text) = std::fs::read_to_string(home.join("dock-pins.json"))
                                && let Some(pins) = pins::from_text(&text)
                            {
                                live.pins = pins;
                                d.rebuild();
                                if d.shown.is_up() { d.draw(); }
                            }
                        }
                        host::START_OPENED => d.start_open(true),
                        host::START_CLOSED => d.start_open(false),
                        host::STOP => unsafe { PostQuitMessage(0) },
                        host::SHOW_RETURN_ERROR | host::SHOW_SAVE_ERROR | host::SHOW_VISIBILITY_ERROR => d.switch_error(wparam.0),
                        host::THEME => d.look_again(false),
                        host::UNLOCKED => { WOKE.set(true); d.timer(SCREEN, Some(100)); }
                        host::APPLY_ALWAYS_ON => d.apply_always(true),
                        host::APPLY_ALWAYS_OFF => d.apply_always(false),
                        _ => {}
                    }
                }
            });
            return LRESULT(0);
        }
        WM_DESTROY => {
            if with(|d| d.heart == window) == Some(true) {
                // Safety: ends this thread's loop.
                unsafe { PostQuitMessage(0) };
            }
        }
        WM_CLOSE => {
            if with(|d| d.heart == window) == Some(true) {
                unsafe { PostQuitMessage(0); }
                return LRESULT(0);
            }
        }
        _ => {}
    }
    // Safety: everything else is Windows' own to answer.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Tell whoever is timing us that the first picture is on the screen. Only a bench sets this name.
pub fn say_first_frame() {
    let Ok(name) = std::env::var("ROCKER_DOCK_FRAME_EVENT") else { return };
    let name = wide(&name);
    // Safety: opens an event somebody else made, sets it, and closes our handle to it.
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) {
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
    }
}

/// Write each window's picture as a .bmp, with a line saying where its corner goes. Shows nothing.
fn pictures(dock: &Dock, folder: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let mut places = format!("screen {} {} {} {}\n", dock.screen.x, dock.screen.y, dock.screen.w, dock.screen.h);
    for (name, picture, at) in dock.shown.pictures(&dock.view, dock.screen) {
        std::fs::write(folder.join(format!("{name}.bmp")), draw::bmp(&picture))?;
        places += &format!("{name} {} {} {} {}\n", at.0, at.1, picture.wide, picture.tall);
    }
    std::fs::write(folder.join("places.txt"), places)
}

fn watch_tray(host: host::Host, heart: HWND) -> bool {
    let window = HWND(host.window as *mut _);
    let mut pid = 0;
    // Safety: only asks about the declared tray window, then waits on a process handle verified against its PID.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)); }
    if pid != host.pid { return false; }
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else { return false };
    let (process, heart) = (process.0 as isize, heart.0 as isize);
    if std::thread::Builder::new().name("rocker-tray-exit".into()).spawn(move || {
        // Safety: this thread owns the handle and posts only to its own dock after the tray has exited.
        unsafe {
            let process = HANDLE(process as *mut _);
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
            let _ = PostMessageW(Some(HWND(heart as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }).is_err() {
        unsafe { let _ = CloseHandle(HANDLE(process as *mut _)); }
        return false;
    }
    true
}

pub(crate) fn game_in_front() -> bool {
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() { return false; }
    let Some(on) = watch::on_main_screen(front.0 as isize) else { return false };
    let says = Says { state: watch::windows_says_full_screen(), bar: false }.about(Some(&on), false, input::focus::fills_another_screen);
    cover::cover(&[on], main_screen(), &[], false, says.game()) == Cover::Full
}

/// Returns the program's exit code.
pub fn run(options: Options) -> i32 {
    // Safety: said once, before any window exists, so sizes are in real pixels.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let _com = apps::Com::new();
    let class = class();
    draw::register(&class, proc);
    let class_wide = wide(&class);
    let host_message = wide(host::MESSAGE);
    HOST_MESSAGE.set(unsafe { RegisterWindowMessageW(PCWSTR(host_message.as_ptr())) });
    // Safety: a window of our own class that's never shown.
    let Ok(heart) = (unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, PCWSTR(class_wide.as_ptr()), w!("Rocker dock"), WS_POPUP, 0, 0, 0, 0, None, None, None, None) }) else {
        return 1;
    };
    let mut shown = Shown::new(&class);
    // Prepare the actual layered windows at their final coordinates.
    // Reveal the prepared windows before the watcher hides Windows.
    shown.prepared = options.host.is_some();
    let to = heart.0 as isize;
    // A screen reader's press arrives in the middle of its own call, so it's posted and done in turn.
    shown.on_press(Rc::new(move |cell| {
        // Safety: posts one number to our own window.
        unsafe {
            let _ = PostMessageW(Some(HWND(to as *mut c_void)), WM_PRESS, WPARAM(cell as usize), LPARAM(0));
        }
    }));
    let mut view = made::view(0, &mut Icons::default(), Look::of(options.theme, options.light.unwrap_or(false)), 1.0, options.text);
    if options.made_up.is_none() { view.status = status(); }
    let real = options.made_up.is_none() && options.pictures.is_none();
    let mut dock = Dock {
        options,
        shown,
        view,
        monitor: Rect::default(),
        screen: Rect::default(),
        icons: Icons::default(),
        heart,
        come_back: std::env::var_os("ROCKER_DOCK_COME_BACK").map(|f| (PathBuf::from(f), 0)),
        live: None,
        slide: None,
        down: 0,
        tracked: 0,
        pending: None,
        held: None,
        sound_listening: false,
        sound_delta: 0,
        popup: None,
        sent_frame: false,
        handed_over: false,
        watcher: HWND::default(),
        marker: None,
        #[cfg(not(feature = "released"))]
        fixture_edge: None,
        last_presence: 0,
        network_asks: 0,
    };
    if dock.options.host.is_some_and(|host| !watch_tray(host, heart)) {
        return 1;
    }
    if real {
        // Listening starts before the first look, so nothing that happens in between is missed.
        let watch = watch::start(heart.0 as isize);
        // Safety: asks Windows for the number of a message it names.
        NUMBERS.set((watch.shell_message, unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }));
        log(|| format!("listening: the shell's message is {}, and hooks {:?}", watch.shell_message, watch.hooks_set()));
        let data = dock.options.data.clone();
        dock.live = Some(Live {
            _watch: watch,
            bar: bar::start(heart.0 as isize, &class),
            list: List::read(&Real),
            pins: pins::load(data.as_deref(), pins::from_windows),
            hide: Hide::default(),
            says: Says::default(),
            waiting: Waiting::default(),
            always: always(data.as_deref()),
            kept: None,
            edge: None,
            names: HashMap::new(),
            began: Instant::now(),
        });
    }
    dock.refresh();
    if dock.live.is_some() { dock.timer(RECHECK, Some(RECHECK_MS)); }
    if let Some(folder) = dock.options.pictures.clone() {
        return match pictures(&dock, &folder) {
            Ok(()) => 0,
            Err(_) => 1,
        };
    }
    let mut deferred = false;
    if real {
        let strip = bar::strip(dock.monitor, dock.view.scale);
        if let Some(live) = &dock.live
            && let Some(bar) = &live.bar
        {
            // In both modes Windows is told the dock is a bar, which is what makes it say when a full-screen app
            // opens. Only "Always show Rocker’s taskbar" keeps a strip of the screen.
            bar.ask(bar::Ask::Set((live.always && dock.options.host.is_none()).then_some(strip)));
        }
        let cover = dock.cover();
        if dock.options.host.is_some() {
            // A maximized app already has the screen. Draw both pieces
            // before hiding them and leave a working edge. Never draw
            // over a full-screen app to manufacture a readiness signal.
            if cover == Cover::Full { deferred = dock.host(host::DEFER); }
            if cover == Cover::Window { dock.come(false); }
        }
        let orders = dock.live.as_mut().map(|l| l.hide.on(Event::Cover(cover))).unwrap_or_default();
        // With nothing in the way the rules have nothing to order: the dock is simply out.
        dock.carry(if cover == Cover::Clear { vec![Order::Show { slide: false }, Order::Clock(true)] } else { orders });
    } else {
        #[cfg(not(feature = "released"))]
        if dock.options.made_up.is_some() && dock.options.data.as_ref().is_some_and(|p| p.join("fullscreen-fixture.txt").is_file()) {
            deferred = dock.host(host::DEFER);
        }
        if !deferred { dock.tick(); }
    }
    if dock.options.host.is_some() && !dock.sent_frame && !deferred { return 1; }
    if dock.come_back.is_some() {
        // Safety: a timer on our own window, only when a bench asked for it.
        unsafe { SetTimer(Some(heart), COME_BACK, 1000, None) };
    }
    HEART.set(Some(heart));
    DOCK.with(|d| *d.borrow_mut() = Some(dock));

    let mut message = MSG::default();
    let mut recovering = false;
    use std::sync::atomic::{AtomicU8, Ordering};
    const SHOWN: u8 = 1;
    const FINISHED: u8 = 2;
    let progress = std::sync::Arc::new(AtomicU8::new(0));
    loop {
        unsafe {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        let Some((home, marker)) = with(|d| d.options.data.clone().zip(d.marker)).flatten() else { break };
        if marker.superseded(&home.join(host::MARKER)) { break; }
        // Windows' taskbar is back. Step aside now, and let the worker
        // finish with the setting and the record.
        match progress.load(Ordering::Acquire) {
            FINISHED => break,
            SHOWN => { with(Dock::returned); }
            _ => {}
        }
        if recovering { continue; }
        // Both owners may have died. Keep pumping the usable bar while
        // a worker competes for the recovery lock, never for ownership.
        recovering = true;
        with(|d| { d.ask_watcher(host::SWITCH_OFF); });
        let progress = progress.clone();
        std::thread::spawn(move || {
            let heart = HWND(to as _);
            let up = || {
                if progress.swap(SHOWN, Ordering::AcqRel) == 0 {
                    unsafe { let _ = PostMessageW(Some(heart), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                }
            };
            while !crate::taskbar::rescue_for(&home, Some(marker), 2000, &up) {
                std::thread::sleep(Duration::from_secs(1));
            }
            progress.store(FINISHED, Ordering::Release);
            unsafe { let _ = PostMessageW(Some(heart), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        });
    }
    HEART.set(None);
    let ended = DOCK.with(|d| d.borrow_mut().take());
    if let Some(mut dock) = ended {
        dock.close_card();
        dock.shown.hide();
        if let Some(mut live) = dock.live.take() {
            if let Some(edge) = live.edge.take() {
                edge.destroy();
            }
            // Windows is told the bar is gone before the program is.
            if let Some(bar) = live.bar.take() {
                bar.leave();
            }
        }
    }
    message.wParam.0 as i32
}
