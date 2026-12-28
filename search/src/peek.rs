//! Space on a file in File Explorer or on the desktop: a small window with the search's own preview. Space or Escape
//! closes it, and it follows whatever is chosen in Explorer, so the arrow keys step through a folder.
//!
//! It can't take a key away from him, because it's never in a key's way. There's no keyboard hook. Windows tells it when
//! another window comes to the front, and only while that's File Explorer or the desktop does it ask to be told about keys
//! too (raw input, which can only listen). Explorer gets every key as always, Space included, and keeps the keyboard while
//! the preview is open, so a key that was meant for a name or a box always arrives there. All that's left to get right is
//! when *not* to open, which is `list_has_keyboard` in explorer.rs and `PAUSE` below.
//!
//! What's remembered about his keys: whether Space is down, and when the last other key was. Never which one.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Image, ModelRc, Timer, VecModel};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::apps::Com;
use crate::explorer;
use crate::find::{icon_for, said as folder_said};
use crate::icons;
use crate::preview::{self, Preview};
use crate::stage::{self, Screen, Shape};
use crate::window::{Kid, PeekWindow, T, day, image, said};

/// Typing the start of a name jumps to it in Explorer, and a Space within this long of another key is part of the name.
/// Explorer itself forgets the start of a name after a second (`try-search space pause` measures it), so this is on the safe side.
pub const PAUSE: Duration = Duration::from_millis(1300);
/// A slow file shows its name first after this long. Sooner, everything comes at once, so quick ones don't flicker.
const SOON: Duration = Duration::from_millis(90);
/// Explorer says several things for each file he steps to.
const GATHER: Duration = Duration::from_millis(15);
/// While he steps to another folder there's a moment with nothing chosen.
const NOTHING: Duration = Duration::from_millis(250);

/// From the Space to the window being drawn, in microseconds, for measuring.
pub static OPENED: AtomicU64 = AtomicU64::new(0);

type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// Everything it asks Windows and Explorer, so a test can stand in for them. Windows are numbers.
pub trait Sees: Send + Sync {
    fn front(&self) -> isize {
        unsafe { GetForegroundWindow() }.0 as isize
    }
    fn is_explorer(&self, window: isize) -> bool {
        explorer::is_explorer(hwnd(window))
    }
    fn list_has_keyboard(&self, window: isize) -> bool {
        explorer::list_has_keyboard(hwnd(window))
    }
    /// Ctrl, Shift, Alt, or a Windows key.
    fn modifier_down(&self) -> bool {
        [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
    }
    /// Not from the windows' thread, because it waits for Explorer.
    fn chosen(&self, window: isize) -> Option<PathBuf> {
        explorer::chosen(hwnd(window))
    }
    fn powertoys(&self) -> bool {
        explorer::powertoys_is_running()
    }
    /// Start telling this window about keys, or stop with None.
    fn listen(&self, to: Option<isize>) -> Result<(), String> {
        let keyboard = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 6,
            dwFlags: if to.is_some() { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
            hwndTarget: hwnd(to.unwrap_or(0)),
        };
        unsafe { RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32) }.map_err(|e| e.message())
    }
}

/// The real ones.
pub struct Real;
impl Sees for Real {}

fn hwnd(window: isize) -> HWND {
    HWND(window as *mut _)
}

/// Space in File Explorer, switched on. It has no thread of its own while it's closed.
pub struct Peek(Mutex<Option<JoinHandle<()>>>);

impl Peek {
    /// Returns at once. `log` gets a line for each thing that goes wrong.
    pub fn start(log: impl Fn(&str) + Send + Sync + 'static) -> Peek {
        Peek::start_with(Arc::new(Real), Arc::new(log))
    }

    pub fn start_with(sees: Arc<dyn Sees>, log: Log) -> Peek {
        // Starting the windows' thread takes a moment the first time, and the tray shouldn't wait for it.
        let work = move || {
            let told = log.clone();
            if let Err(e) = stage::run(move || begin(sees, log)) {
                told(&format!("space preview: FAILED to start: {e}"));
            }
        };
        Peek(Mutex::new(std::thread::Builder::new().name("peek-start".into()).spawn(work).ok()))
    }

    /// Close it, stop listening, and wait until that's done.
    pub fn stop(&self) {
        // It may still be starting.
        if let Some(starting) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = starting.join();
        }
        let (done, wait) = channel();
        let end = move || {
            drop(WATCH.with(|w| w.borrow_mut().take()));
            let _ = done.send(());
        };
        if stage::run(end).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(3));
        }
    }
}

struct Ask {
    number: u64,
    front: isize,
    /// He pressed Space, so it isn't open yet.
    opening: bool,
    have: Option<PathBuf>,
    px: [u32; 2],
}

/// What's known before looking inside.
struct Facts {
    path: PathBuf,
    name: String,
    kind: String,
    place: String,
}

enum Answer {
    /// Nothing's chosen, or it's not for us.
    Nothing,
    /// It's the one that's showing.
    Same,
    Facts(Facts),
    Inside(Box<Preview>),
}

pub struct Watch {
    sees: Arc<dyn Sees>,
    log: Log,
    /// Hears about keys. Nobody ever sees it.
    ear: HWND,
    front_hook: HWINEVENTHOOK,
    /// What's chosen in Explorer, only while the preview is open.
    chosen_hook: Option<HWINEVENTHOOK>,
    listening: bool,
    space_down: bool,
    other_key: Option<Instant>,
    asks: Option<Sender<Ask>>,
    /// Goes up with each thing asked, so an old answer is known for one.
    number: u64,
    /// The Explorer window it's open for, or about to be.
    over: Option<isize>,
    pressed: Instant,
    /// Something changed in Explorer, and it's about to be asked what.
    soon: bool,
    empty: bool,
    coming: Option<Facts>,
    ui: Option<Ui>,
}

struct Ui {
    win: PeekWindow,
    path: PathBuf,
}

thread_local! {
    /// When the Space was pressed that's opening the window now.
    static PRESSED: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

/// Later, on the windows' thread, and never in the middle of something else.
fn later(job: impl FnOnce(&mut Watch) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(job));
}

pub fn with(job: impl FnOnce(&mut Watch)) {
    WATCH.with(|w| {
        if let Ok(mut w) = w.try_borrow_mut()
            && let Some(w) = &mut *w
        {
            job(w);
        }
    });
}

fn begin(sees: Arc<dyn Sees>, log: Log) {
    let ear = match ear() {
        Ok(e) => e,
        Err(e) => return log(&format!("space preview: FAILED to start: {}", e.message())),
    };
    let from_elsewhere = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let front_hook = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(front_event), 0, 0, from_elsewhere) };
    if front_hook.is_invalid() {
        let _ = unsafe { DestroyWindow(ear) };
        return log("space preview: FAILED to start: Windows won't say which window is in front");
    }
    let mut w = Watch {
        sees,
        log,
        ear,
        front_hook,
        chosen_hook: None,
        listening: false,
        space_down: false,
        other_key: None,
        asks: None,
        number: 0,
        over: None,
        pressed: Instant::now(),
        soon: false,
        empty: false,
        coming: None,
        ui: None,
    };
    w.front_is(w.sees.front());
    WATCH.with(|all| *all.borrow_mut() = Some(w));
}

fn ear() -> windows::core::Result<HWND> {
    let name = w!("DeskControlSpace");
    unsafe {
        // The second time it's already there, which is as good.
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(hear), lpszClassName: name, ..Default::default() });
        CreateWindowExW(WINDOW_EX_STYLE(0), name, None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
    }
}

unsafe extern "system" fn hear(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_INPUT {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let to = &mut raw as *mut RAWINPUT as *mut _;
        let got = unsafe { GetRawInputData(HRAWINPUT(l.0 as *mut _), RID_INPUT, Some(to), &mut size, size_of::<RAWINPUTHEADER>() as u32) };
        if got != u32::MAX && raw.header.dwType == RIM_TYPEKEYBOARD.0 {
            let key = unsafe { raw.data.keyboard };
            let (code, down, now) = (key.VKey, key.Flags as u32 & RI_KEY_BREAK == 0, Instant::now());
            later(move |w| w.key(code, down, now));
        }
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

unsafe extern "system" fn front_event(_: HWINEVENTHOOK, _: u32, window: HWND, _: i32, _: i32, _: u32, _: u32) {
    let window = window.0 as isize;
    later(move |w| w.front_is(window));
}

unsafe extern "system" fn chosen_event(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    later(|w| w.look_soon(GATHER));
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.close();
        if self.listening {
            let _ = self.sees.listen(None);
        }
        unsafe {
            let _ = UnhookWinEvent(self.front_hook);
            let _ = DestroyWindow(self.ear);
        }
    }
}

impl Watch {
    /// Another window came to the front.
    pub fn front_is(&mut self, window: isize) {
        let explorer = self.sees.is_explorer(window);
        if explorer != self.listening {
            self.listen(explorer);
        }
        // What he typed somewhere else isn't the start of a name here.
        (self.space_down, self.other_key) = (false, None);
        if self.over.is_some_and(|o| o != window) {
            self.close();
        }
    }

    fn listen(&mut self, on: bool) {
        match self.sees.listen(on.then_some(self.ear.0 as isize)) {
            Ok(()) => self.listening = on,
            Err(e) => (self.log)(&format!("space preview: FAILED to {} listening for Space: {e}", if on { "start" } else { "stop" })),
        }
    }

    pub fn is_listening(&self) -> bool {
        self.listening
    }

    /// He pressed a key, or let go of one.
    pub fn key(&mut self, code: u16, down: bool, at: Instant) {
        let code = VIRTUAL_KEY(code);
        if !down {
            self.space_down &= code != VK_SPACE;
            return;
        }
        // Windows can be a moment late in saying another window is in front.
        let front = self.sees.front();
        if !self.sees.is_explorer(front) {
            return self.front_is(front);
        }
        match code {
            // Held down, it comes again and again.
            VK_SPACE if std::mem::replace(&mut self.space_down, true) => {}
            VK_SPACE if self.sees.modifier_down() => {}
            VK_SPACE => {
                let in_a_name = self.other_key.is_some_and(|k| at.saturating_duration_since(k) < PAUSE);
                if in_a_name || !self.sees.list_has_keyboard(front) {
                    self.other_key = Some(at);
                } else if self.over.is_some() {
                    self.close();
                } else {
                    (self.pressed, self.over) = (at, Some(front));
                    self.ask(true);
                }
            }
            VK_ESCAPE => self.close(),
            VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN | VK_CAPITAL => {}
            VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_PRIOR | VK_NEXT => {
                // Explorer says when something else is chosen. This is in case it didn't.
                self.look_soon(GATHER * 4);
            }
            _ => self.other_key = Some(at),
        }
    }

    /// Something else may be chosen by now.
    fn look_soon(&mut self, wait: Duration) {
        if self.over.is_none() || std::mem::replace(&mut self.soon, true) {
            return;
        }
        Timer::single_shot(wait, || {
            with(|w| {
                w.soon = false;
                w.ask(false);
            })
        });
    }

    fn ask(&mut self, opening: bool) {
        let Some(front) = self.over else { return };
        self.number += 1;
        let shape = shape(front);
        // Everything but the facts under it.
        let px = shape.pixels(shape.most).map(|v| v.saturating_sub((2.4 * shape.rem * shape.scale()) as u32));
        let ask = Ask { number: self.number, front, opening, have: self.ui.as_ref().map(|u| u.path.clone()), px };
        let asks = self.asks.get_or_insert_with(|| fetcher(self.sees.clone()));
        if asks.send(ask).is_err() {
            (self.log)("space preview: FAILED to look at the file: its helper has stopped");
            self.close();
        }
    }

    fn answer(&mut self, number: u64, answer: Answer) {
        if number != self.number || self.over.is_none() {
            return; // he has moved on
        }
        match answer {
            Answer::Same => self.empty = false,
            Answer::Nothing if self.ui.is_none() || self.empty => self.close(),
            Answer::Nothing => {
                self.empty = true;
                self.look_soon(NOTHING);
            }
            Answer::Facts(f) => {
                self.empty = false;
                self.coming = Some(f);
                Timer::single_shot(SOON, move || {
                    with(|w| {
                        if number == w.number
                            && let Some(f) = w.coming.take()
                        {
                            w.show(f, None);
                        }
                    })
                });
            }
            Answer::Inside(p) => match self.coming.take() {
                Some(f) => self.show(f, Some(&p)),
                None => self.fill(&p),
            },
        }
    }

    /// Show this file, in the window that's open or in a new one.
    fn show(&mut self, f: Facts, inside: Option<&Preview>) {
        let Some(front) = self.over else { return };
        if self.ui.is_none() {
            // He may have started typing, or gone somewhere else, while the file was being looked at.
            if self.sees.front() != front || !self.sees.list_has_keyboard(front) {
                return self.close();
            }
            let shape = shape(front);
            let size = shape.pixels(shape.most);
            let win = make(shape, || stage::place_next_quietly(shape.middle(shape.most), size));
            if let Ok(win) = &win {
                PRESSED.set(Some(self.pressed));
                stage::listen(win.window(), || {}, drawn);
            }
            match win.and_then(|win| win.show().map(|_| win)) {
                Ok(win) => {
                    stage::never_in_front(&win);
                    self.ui = Some(Ui { win, path: PathBuf::new() });
                    self.watch_chosen(front);
                }
                Err(e) => {
                    (self.log)(&format!("space preview: FAILED to make the window: {e}"));
                    return self.close();
                }
            }
        }
        let Some(ui) = &mut self.ui else { return };
        facts(&ui.win, &f);
        ui.path = f.path;
        match inside {
            Some(p) => self.fill(p),
            None => clear(&ui.win),
        }
    }

    fn fill(&self, p: &Preview) {
        if let Some(ui) = &self.ui {
            clear(&ui.win);
            fill(&ui.win, p);
        }
    }

    fn watch_chosen(&mut self, front: isize) {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(hwnd(front), Some(&mut process)) };
        let hook = unsafe { SetWinEventHook(EVENT_OBJECT_FOCUS, EVENT_OBJECT_SELECTIONWITHIN, None, Some(chosen_event), process, 0, WINEVENT_OUTOFCONTEXT) };
        self.chosen_hook = (!hook.is_invalid()).then_some(hook);
    }

    pub fn close(&mut self) {
        if let Some(h) = self.chosen_hook.take() {
            let _ = unsafe { UnhookWinEvent(h) };
        }
        (self.over, self.asks, self.coming, self.empty) = (None, None, None, false);
        if let Some(ui) = self.ui.take() {
            let _ = ui.win.hide();
            Timer::single_shot(Duration::ZERO, move || {
                drop(ui);
                stage::give_back();
            });
        }
    }

    /// The window that hears the keys, for tests.
    pub fn ear(&self) -> isize {
        self.ear.0 as isize
    }

    /// The open window, for tests.
    pub fn window(&self) -> Option<PeekWindow> {
        self.ui.as_ref().map(|u| u.win.clone_strong())
    }
}

/// It's about to be drawn, so stop the clock just after.
fn drawn() {
    if let Some(since) = PRESSED.take() {
        Timer::single_shot(Duration::ZERO, move || OPENED.store(since.elapsed().as_micros() as u64, Relaxed));
    }
}

/// In the middle of the screen Explorer is on, and the same size for every file, so nothing jumps as he steps along.
fn shape(front: isize) -> Shape {
    Shape::new(Screen::of(hwnd(front)), 44.0, 36.0)
}

/// Asks Explorer and looks at files until the preview closes. Either can take a while.
fn fetcher(sees: Arc<dyn Sees>) -> Sender<Ask> {
    let (asks, inbox) = channel();
    let work = move || {
        let _com = Com::new();
        while let Ok(first) = inbox.recv() {
            let ask = last(first, &inbox);
            let number = ask.number;
            let say = |a: Answer| later(move |w| w.answer(number, a));
            // While PowerToys is running, Space is its own.
            let chosen = if ask.opening && sees.powertoys() { None } else { sees.chosen(ask.front) };
            match chosen {
                None => say(Answer::Nothing),
                Some(p) if Some(&p) == ask.have.as_ref() => say(Answer::Same),
                Some(p) => {
                    say(Answer::Facts(facts_of(&p)));
                    say(Answer::Inside(Box::new(preview::of(&p, ask.px[0], ask.px[1]))));
                }
            }
        }
    };
    let _ = std::thread::Builder::new().name("peek-fetch".into()).spawn(work);
    asks
}

/// Only the last file matters when he's going through a folder quickly.
fn last(first: Ask, inbox: &Receiver<Ask>) -> Ask {
    inbox.try_iter().last().unwrap_or(first)
}

fn facts_of(path: &Path) -> Facts {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    Facts {
        kind: explorer::kind_of(&name, path.is_dir()),
        place: path.parent().map(|p| folder_said(p, &home)).unwrap_or_default(),
        name,
        path: path.into(),
    }
}

/// The window, before anything's in it.
pub fn make(shape: Shape, before: impl FnOnce()) -> Result<PeekWindow, slint::PlatformError> {
    before();
    let win = PeekWindow::new()?;
    rocker_theme::wear!(win, T);
    crate::stage::follow_theme(&win);
    win.global::<T>().set_rem(shape.rem);
    Ok(win)
}

fn facts(win: &PeekWindow, f: &Facts) {
    win.set_name(said(&f.name));
    win.set_kind(f.kind.as_str().into());
    win.set_place(f.place.as_str().into());
    win.set_shape(icons::shape(icon_for(&f.name)).into());
}

fn clear(win: &PeekWindow) {
    win.set_text(Default::default());
    win.set_picture(Image::default());
    win.set_kids(ModelRc::default());
    win.set_more_kids(0);
    win.set_nothing(Default::default());
    win.set_changed(Default::default());
}

fn fill(win: &PeekWindow, p: &Preview) {
    win.set_changed(day(p.when).into());
    win.set_text(p.text.as_str().into());
    if let Some(picture) = &p.picture {
        win.set_picture(image(picture));
    }
    let kids: Vec<Kid> = p.inside.iter().map(|(name, dir)| Kid { name: said(name), dir: *dir }).collect();
    win.set_kids(ModelRc::new(VecModel::from(kids)));
    win.set_more_kids(p.more as i32);
    if p.dir {
        win.set_shape(icons::shape("folder").into());
    } else if !p.gone {
        win.set_kind(format!("{}, {}", win.get_kind(), size(p.size)).into());
    }
    if p.text.is_empty() && p.picture.is_none() && p.inside.is_empty() {
        win.set_nothing(why(p).into());
    }
}

fn why(p: &Preview) -> &'static str {
    match p {
        Preview { gone: true, .. } => "It isn't there any more",
        Preview { shut: true, .. } => "Windows won't let you look at this one",
        Preview { away: true, .. } => "It's only online, and looking at it would download it",
        Preview { dir: true, .. } => "This folder is empty",
        Preview { size: 0, .. } => "This file is empty",
        _ => "There's no preview for this kind of file",
    }
}

/// The way File Explorer says it.
fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["bytes", "KB", "MB", "GB"] {
        if n < 1024.0 {
            return if unit == "bytes" || n >= 100.0 { format!("{n:.0} {unit}") } else { format!("{n:.1} {unit}") };
        }
        n /= 1024.0;
    }
    format!("{n:.1} TB")
}

/// Put a file in a window, all at once. For pictures of it.
pub fn show_in(win: &PeekWindow, path: &Path, px: [u32; 2]) {
    facts(win, &facts_of(path));
    clear(win);
    fill(win, &preview::of(path, px[0], px[1]));
}
