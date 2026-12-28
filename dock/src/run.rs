//! The dock as a running program: its windows, and the one loop that waits for Windows to say something changed.
//! Between messages it's asleep. The only thing it wakes for by itself is the minute turning over, while it shows.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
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

// Every timer the dock has. The clock is the only one that comes round again, once a minute and only while the dock
// shows. Each of the others is one wait that something he or Windows did started.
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
/// A setting of Windows' changed: light or dark, text, or where its taskbar is.
const LOOK: usize = 8;
/// The screen changed, or Explorer started again. As `LOOK`, and the bar is made again.
const SCREEN: usize = 9;

/// A screen reader pressed a cell. wParam is the cell's number.
const WM_PRESS: u32 = WM_APP + 26;
const WM_FIXTURE_FREEZE: u32 = WM_APP + 29;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The left, right, and middle buttons, as a mouse message's wParam names them.
const BUTTONS: usize = 0x0001 | 0x0002 | 0x0010;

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
    /// His "Always show the dock" setting.
    always: bool,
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
    popup: Option<Popup>,
    sent_frame: bool,
    last_presence: usize,
}

thread_local! {
    static DOCK: RefCell<Option<Dock>> = const { RefCell::new(None) };
    /// The numbers Windows gave for the shell's messages and for "Explorer started again". They aren't fixed.
    static NUMBERS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    static HOST_MESSAGE: Cell<u32> = const { Cell::new(0) };
}

/// Run something on the dock, unless it's already in the middle of something: Windows sometimes sends a message
/// while an earlier one is still being answered.
fn with<R>(job: impl FnOnce(&mut Dock) -> R) -> Option<R> {
    DOCK.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.as_mut().map(job)))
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
fn main_scale() -> f32 {
    let (mut dpi, mut same) = (96, 96);
    // Safety: writes to two numbers of ours. If it fails they stay at 96, which is no scaling.
    unsafe {
        let _ = GetDpiForMonitor(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    dpi as f32 / 96.0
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
            let (pointer, pressed, start_open) = (self.view.pointer, self.view.pressed, self.view.start_open);
            let status = self.options.host.is_some().then(|| self.view.status.clone());
            self.view = made::view(count, &mut self.icons, look, scale, text);
            (self.view.pointer, self.view.pressed, self.view.start_open) = (pointer, pressed, start_open);
            if let Some(status) = status { self.view.status = status; }
        }
        (self.view.look, self.view.scale, self.view.text) = (look, scale, text);
        self.monitor = main_screen();
        self.screen = Rect::new(self.monitor.x, self.monitor.y, self.monitor.w, watch::floor(self.monitor) - self.monitor.y);
        self.rebuild();
    }

    fn draw(&mut self) {
        self.shown.draw(&self.view, self.screen);
        if !self.sent_frame && self.shown.ready() {
            self.sent_frame = true;
            say_first_frame();
            self.host(host::FRAME);
            self.tell_presence();
        }
    }

    fn tell_presence(&mut self) {
        if !self.sent_frame { return; }
        let place = self.live.as_ref().map(|live| live.hide.place());
        let presence = match place {
            Some(hide::Place::Gone) => host::DOCK_FULLSCREEN,
            _ if self.shown.is_up() => host::DOCK_VISIBLE,
            _ => host::DOCK_HIDDEN,
        };
        if presence != self.last_presence && self.host(presence) {
            self.last_presence = presence;
        }
    }

    fn clock_words(&mut self) -> u32 {
        let now = times::now();
        if self.options.made_up.is_none() {
            (self.view.status.time, self.view.status.date, self.view.status.date_long) = (now.time, now.date, now.date_long);
        }
        now.until_next
    }

    /// Set the clock's words and ask to be woken when the minute turns. One wake-up a minute, and only while shown.
    fn tick(&mut self) {
        let until_next = self.clock_words();
        // Safety: a timer on our own hidden window. Setting it again replaces the old one.
        unsafe { SetTimer(Some(self.heart), CLOCK, until_next, None) };
        self.draw();
        self.host(host::REFRESH_NETWORK);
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
        let px = (40.0 * self.view.scale).round() as u32;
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
        let wait = live.waiting.add(news, live.began.elapsed().as_millis() as u64);
        self.timer(QUIET, Some(wait));
    }

    /// Windows has gone quiet: take in everything it said, once, and see what has the screen now.
    fn settle(&mut self) {
        self.timer(QUIET, None);
        let Some(live) = self.live.as_mut() else { return };
        let (mut changed, mut front) = (false, false);
        for news in live.waiting.take() {
            front |= matches!(news, News::Front(_));
            changed |= live.list.hear(news, &Real);
        }
        if changed {
            self.rebuild();
        }
        let cover = self.cover();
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
        let laid = scene::lay_out(&self.view, self.screen, &self.shown.words);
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
        cover::cover(&on, self.monitor, &[laid.apps.at, laid.status.at], live.always, live.says.game_here(here))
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
                Order::Clock(true) => self.timer(CLOCK, Some(times::now().until_next)),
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
            }
        }
    }

    /// Make or destroy the one clear row along the bottom. It's the only thing of the dock's on the screen while the
    /// dock is behind a window, and it's still until the pointer reaches it.
    fn edge(&mut self, on: bool) {
        let class = class();
        let (monitor, row) = (self.monitor, self.screen.bottom() - 1);
        let Some(live) = self.live.as_mut() else { return };
        if let Some(edge) = live.edge.take() {
            if self.tracked == edge.0 {
                self.tracked = 0;
            }
            edge.destroy();
        }
        if on && let Some(edge) = Glass::make(&class, "Rocker dock: edge", false) {
            // As near to clear as Windows will still count as there, so the pointer lands on it and not under it.
            let mut row_of = Canvas::new(monitor.w, 1);
            row_of.px.fill(0x0100_0000);
            edge.present(&row_of, monitor.x, row);
            edge.show();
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
        match message {
            WM_LBUTTONDOWN => {
                self.view.pressed = cell;
                self.draw();
            }
            WM_LBUTTONUP => {
                // A press counts when it ends on the cell it began on.
                let began = self.view.pressed.take();
                self.draw();
                if let Some(cell) = cell.filter(|c| began == Some(*c)) {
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
        let (x, y) = watch::pointer();
        let on_row = y == self.screen.bottom() - 1 && x >= self.monitor.x && x < self.monitor.right();
        self.event(Event::Done(wait, on_row));
    }

    /// A setting or the screen changed: read the facts again, and see what has the screen.
    fn look_again(&mut self, screen_too: bool) {
        self.timer(if screen_too { SCREEN } else { LOOK }, None);
        self.refresh();
        let strip = bar::strip(self.monitor, self.view.scale);
        if let Some(live) = self.live.as_mut() {
            if screen_too && let Some(bar) = &live.bar {
                // What Windows kept for the old screen is given back, and asked for again on the new one.
                bar.ask(bar::Ask::Again(live.always.then_some(strip)));
            }
            if live.edge.is_some() {
                self.edge(true);
            }
        }
        self.close_card();
        if self.shown.is_up() { self.draw(); }
        self.hear(News::Sized);
    }

}

/// His one setting, from the dock's own file: `{"always": true}` in `dock.json`. Off when there's no file.
fn always(data: Option<&Path>) -> bool {
    let text = data.and_then(|folder| std::fs::read_to_string(folder.join("dock.json")).ok());
    text.and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v.get("always")?.as_bool()).unwrap_or(false)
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

unsafe extern "system" fn proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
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
                if dock.shown.is_up() { dock.tick(); }
            });
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == COME_BACK => {
            with(Dock::come_back_step);
            return LRESULT(0);
        }
        WM_TIMER => {
            let took = with(|d| match wparam.0 {
                QUIET => d.settle(),
                REST => d.done(Wait::Rest),
                LEAVE => d.done(Wait::Leave),
                ASIDE => d.done(Wait::Aside),
                SLIDE => d.slide_step(),
                LOOK => d.look_again(false),
                SCREEN => d.look_again(true),
                input::HOVER => d.hover_card(),
                input::CARD_LEAVE => {
                    d.timer(input::CARD_LEAVE, None);
                    if !watch::pointer_is_over(&class()) {
                        d.close_card();
                    }
                }
                _ => {}
            });
            // These two run on whichever of our windows Windows told, and all of them hear about a setting. One that isn't
            // stopped there goes off ten times a second for good. If the dock was in the middle of something, it's tried again.
            if took.is_some() && matches!(wparam.0, LOOK | SCREEN) {
                // Safety: stops a timer on our own window.
                let _ = unsafe { KillTimer(Some(window), wparam.0) };
            }
            return LRESULT(0);
        }
        // The shell's own news: a window was made, closed, came to the front, was renamed, or is flashing.
        m if m != 0 && m == NUMBERS.get().0 => {
            if let Some(news) = list::shell_news(wparam.0, lparam.0) {
                with(|d| d.hear(news));
            }
            return LRESULT(0);
        }
        watch::WM_WINDOW => {
            let news = if lparam.0 == watch::CLOAK { News::Changed(wparam.0 as isize) } else { News::Sized };
            with(|d| d.hear(news));
            return LRESULT(0);
        }
        bar::WM_FULL => {
            with(|d| {
                if let Some(live) = d.live.as_mut() {
                    live.says.bar = wparam.0 != 0;
                }
                d.hear(News::Sized);
            });
            return LRESULT(0);
        }
        // These come in bursts, and some arrive in the middle of other work. One short wait gathers them.
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            // Safety: one wait on our own window. Setting it again replaces it.
            unsafe { SetTimer(Some(window), if message == WM_SETTINGCHANGE { LOOK } else { SCREEN }, 100, None) };
        }
        m if m != 0 && m == NUMBERS.get().1 => {
            // Safety: as above.
            unsafe { SetTimer(Some(window), SCREEN, 100, None) };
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
            with(|d| d.button(window, place_of(window, lparam), message));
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
        WM_FIXTURE_FREEZE => {
            with(|d| {
                if d.options.made_up.is_some() && std::env::var("DESK_TEST_NAME").as_deref() == Ok("soldock") {
                    std::thread::sleep(Duration::from_secs(5));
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
        WM_MOUSEWHEEL => {
            with(|d| {
                let slices = (wparam.0 >> 16) as i16 as i32 / 120;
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
                        host::START_OPENED => d.start_open(true),
                        host::START_CLOSED => d.start_open(false),
                        host::STOP => unsafe { PostQuitMessage(0) },
                        host::THEME => d.look_again(false),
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
        popup: None,
        sent_frame: false,
        last_presence: 0,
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
            edge: None,
            names: HashMap::new(),
            began: Instant::now(),
        });
    }
    dock.refresh();
    if let Some(folder) = dock.options.pictures.clone() {
        return match pictures(&dock, &folder) {
            Ok(()) => 0,
            Err(_) => 1,
        };
    }
    if real {
        let strip = bar::strip(dock.monitor, dock.view.scale);
        if let Some(live) = &dock.live
            && let Some(bar) = &live.bar
        {
            // In both modes Windows is told the dock is a bar, which is what makes it say when a full-screen app
            // opens. Only "Always show the dock" keeps a strip of the screen.
            bar.ask(bar::Ask::Set(live.always.then_some(strip)));
        }
        let cover = dock.cover();
        let orders = dock.live.as_mut().map(|l| l.hide.on(Event::Cover(cover))).unwrap_or_default();
        // With nothing in the way the rules have nothing to order: the dock is simply out.
        dock.carry(if cover == Cover::Clear { vec![Order::Show { slide: false }, Order::Clock(true)] } else { orders });
    } else {
        dock.tick();
    }
    if dock.come_back.is_some() {
        // Safety: a timer on our own window, only when a bench asked for it.
        unsafe { SetTimer(Some(heart), COME_BACK, 1000, None) };
    }
    DOCK.with(|d| *d.borrow_mut() = Some(dock));

    let mut message = MSG::default();
    // Safety: the usual loop. It sleeps inside GetMessageW until Windows has something for one of our windows.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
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
