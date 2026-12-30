//! The apps on Quick in the wide layout: what's open, what's pinned, and an app's windows once he picks it.
//!
//! Rocker's taskbar already knows all of this, so these are the taskbar's own files, shared and not copied: which windows
//! count, which of them are one app, his pins, their names, and their icons. The two can't disagree about any of it.
//!
//! One thread reads the windows, and only while Quick is on the screen in the wide layout. It looks once a second, and four
//! times a second for a moment after a touch. While the page is hidden it waits for a message and does nothing at all. The
//! thread that draws only gets what changed.
//!
//! A window's title goes to the page only after its app is touched, and goes away again with that list. The screen it's on
//! faces the room.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};

use crate::tools::steady;
use crate::{AppTile, DeskWindow, OpenApps, WindowRow};

use desk_search::apps;

#[allow(dead_code)]
#[path = "../../dock/src/called.rs"]
mod called;
#[allow(dead_code)]
#[path = "../../dock/src/count.rs"]
mod count;
#[allow(dead_code)]
#[path = "../../dock/src/draw/picture.rs"]
mod draw;
#[allow(dead_code)]
#[path = "../../dock/src/group.rs"]
mod group;
#[allow(dead_code)]
#[path = "../../dock/src/icons.rs"]
mod icons;
#[allow(dead_code)]
#[path = "../../dock/src/list.rs"]
mod list;
#[allow(dead_code)]
#[path = "../../dock/src/pins.rs"]
mod pins;
#[allow(dead_code)]
#[path = "../../dock/src/real.rs"]
mod real;

#[allow(dead_code)]
#[path = "../../dock/src/overflow.rs"]
mod overflow;
#[path = "../../dock/src/panel.rs"]
mod panel;
#[path = "../../dock/src/times.rs"]
mod times;

use draw::Picture;
use group::{Group, Pin};
use list::{Desk, List, News, Seen};

/// How often it looks while the page shows, and right after a touch, when something is about to change.
const LOOK: Duration = Duration::from_secs(1);
const SOON: Duration = Duration::from_millis(250);
const HURRY: Duration = Duration::from_secs(3);
/// A title or an app's own ID can change without a word, so every window is read again this often, in looks.
const AGAIN: u32 = 5;
/// The drive's free space hardly moves.
const DRIVE: Duration = Duration::from_secs(30);
/// A second touch on an app that's still starting doesn't start it twice.
const TWICE: Duration = Duration::from_secs(3);
/// It stops looking like it's starting, whatever became of it.
const STARTING: Duration = Duration::from_secs(12);

/// The icons' sizes on the page, before the screen's scaling: a tile's, a pin's, and a window's.
const TILE: f32 = 84.0;
const PINNED: f32 = 72.0;
const ROW: f32 = 64.0;

enum Ask {
    /// The page shows, at this scaling.
    Shows(f32),
    Hides,
    System(String),
    Menu(String),
    Action(String, String),
    Recent(String, usize),
    App(String),
    Pin(String),
    Window(isize),
    Close(isize),
    Back,
}

/// What went wrong, in words for the page.
type Say = Arc<dyn Fn(String) + Send + Sync>;

/// The windows and everything that's done to one, so a test never touches a real program.
trait World: Desk {
    /// The one he's working in. Rocker's own don't count: a touch on Quick brings Rocker to the front.
    fn front(&self, list: &List, order: &[isize]) -> Option<isize>;
    /// His pins, when they've changed since they were last asked for.
    fn pins(&mut self) -> Option<Vec<Pin>>;
    fn name(&self, app_id: &str, exe: &str) -> String;
    /// The first of these the shell has a picture for.
    fn icon(&mut self, names: &[String], px: u32) -> Option<Arc<Picture>>;
    fn bring(&self, id: isize) -> Result<(), String>;
    fn close(&self, id: isize) -> Result<(), String>;
    /// Opens a pin. It can take a while, so what goes wrong is said later.
    fn start(&self, name: &str, open: &str, say: Say);
    /// What C: holds and has free.
    fn drive(&self) -> Option<(u64, u64)>;
    fn clock(&self) -> (String, String) { ("23:52".into(), "Tuesday, 29 December".into()) }
    fn wants(&self, _id: isize) -> bool { false }
    fn recent(&self, _pin: &Pin) -> Vec<PathBuf> { Vec::new() }
    fn system(&self, what: &str) -> bool;
    fn save(&self, before: &[Pin], next: &[Pin]) -> bool;
    fn admin(&self, name: &str, open: &str, say: Say);
    fn note(&self, _what: &str) {}
}

/// When the pins' file was last written, and how long it is. None when there isn't one.
type Stamp = Option<(Option<SystemTime>, u64)>;

/// Read Windows’ original pins until the taskbar or an explicit pin change creates Rocker’s file.
fn read_pins(folder: &Path, last: &mut Option<Stamp>, windows: impl FnOnce() -> Vec<Pin>) -> Option<Vec<Pin>> {
    let now = std::fs::metadata(folder.join("dock-pins.json")).ok().map(|m| (m.modified().ok(), m.len()));
    if last.as_ref() == Some(&now) {
        return None;
    }
    *last = Some(now);
    Some(pins::load(now.is_some().then_some(folder), windows))
}

// Shell flashes are events, not a property that can be read from a window afterwards.
// Keep the handles only, including while the page is away. Never subscribe on a stand-in desktop.
static FLASHES: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

fn listen() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::{Shell::*, WindowsAndMessaging::*};
    unsafe extern "system" fn shell(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, hook: usize) -> LRESULT {
        if message as usize == hook && let Ok(mut ids) = FLASHES.lock() {
            match list::shell_news(w, l) {
                Some(News::Wants(id)) if !ids.contains(&id) => ids.push(id),
                Some(News::Gone(id) | News::Made(id) | News::Front(Some(id))) => ids.retain(|v| *v != id),
                _ => {}
            }
        }
        // SAFETY: the subclass belongs to this window and passes all messages through.
        unsafe {
            if message == WM_NCDESTROY {
                DeregisterShellHookWindow(hwnd);
                RemoveWindowSubclass(hwnd, Some(shell), 1);
            }
            DefSubclassProc(hwnd, message, w, l)
        }
    }
    if desk_control::fake::on() { return; }
    if let Some(window) = crate::single::ours() {
        // SAFETY: only our own top-level window, on its UI thread.
        unsafe {
            let hook = RegisterWindowMessageW(windows_sys::core::w!("SHELLHOOK"));
            if hook != 0 && SetWindowSubclass(window, Some(shell), 1, hook as usize) != 0 {
                RegisterShellHookWindow(window);
            }
        }
    }
}

fn launch(name: &str, open: &str, admin: bool, say: Say) {
    use desk_search::act::{Deed, run};
    let deed = if admin { Deed::Admin(open.into()) } else { Deed::Link(open.into()) };
    let name = name.to_owned();
    let failed = say.clone();
    if thread::Builder::new().name("start-app".into()).spawn(move || {
        if let Err(e) = run(&deed) && !e.is_empty() {
            say(format!("Couldn’t open {name}. Windows said: {e}."));
        }
    }).is_err() { failed("Couldn’t start the app.".into()); }
}

/// His own windows.
struct His {
    home: PathBuf,
    pins: Option<Stamp>,
    icons: icons::Icons,
    /// The shell is asked for names and icons on this thread.
    _com: apps::Com,
}

impl Desk for His {
    fn all(&self) -> Vec<isize> {
        real::Real.all()
    }
    fn facts(&self, id: isize) -> Option<count::Facts> {
        real::Real.facts(id)
    }
    fn seen(&self, id: isize) -> Option<Seen> {
        real::Real.seen(id)
    }
}

impl World for His {
    fn front(&self, list: &List, order: &[isize]) -> Option<isize> {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic};
        let one_of_his = |id: isize| {
            // SAFETY: a plain question about a window. One that has gone is only not minimized.
            let small = unsafe { IsIconic(real::hwnd(id)).as_bool() };
            !small && list.windows().iter().any(|w| w.id == id && !group::rocker(&w.exe))
        };
        // SAFETY: asks which window is in front, and changes nothing.
        let now = real::root(unsafe { GetForegroundWindow() }).0 as isize;
        [now].into_iter().chain(list.front()).chain(order.iter().copied()).find(|id| one_of_his(*id))
    }

    fn pins(&mut self) -> Option<Vec<Pin>> {
        read_pins(&self.home, &mut self.pins, pins::from_windows)
    }

    fn name(&self, app_id: &str, exe: &str) -> String {
        real::name_of(app_id, exe)
    }

    fn icon(&mut self, names: &[String], px: u32) -> Option<Arc<Picture>> {
        names.iter().find_map(|name| self.icons.large(name, px))
    }

    fn bring(&self, id: isize) -> Result<(), String> {
        // A window that's asking something can't be used until it's answered, so the question is what comes forward.
        let on_top = real::dialog(real::hwnd(id)).0 as isize;
        desk_search::act::run(&desk_search::act::Deed::SwitchTo(on_top))
    }

    fn close(&self, id: isize) -> Result<(), String> {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        // SAFETY: asks one window to close, the way its own X does. It can still say no, or ask him to save.
        unsafe { PostMessageW(Some(real::hwnd(id)), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(|e| e.message())
    }

    fn start(&self, name: &str, open: &str, say: Say) {
        launch(name, open, false, say);
    }

    fn admin(&self, name: &str, open: &str, say: Say) {
        launch(name, open, true, say);
    }

    fn system(&self, what: &str) -> bool {
        match what {
            "start" => crate::tray::quick_start(),
            "windows" => panel::windows_panel(0x09).0 == 4, // Win+Tab
            "desktop" => panel::windows_panel(b'D').0 == 4,
            "notifications" | "clock" => panel::windows_panel(b'N').0 == 4,
            "icons" => {
                use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
                if crate::tray::dock_row(true) == Some(crate::switch::ROCKER) {
                    return crate::tray::quick_dock(true);
                }
                // SAFETY: only look up Explorer's existing taskbar. Its own chevron handles the request.
                let Ok(bar) = (unsafe { FindWindowW(windows::core::w!("Shell_TrayWnd"), None) }) else { return false };
                let pid = overflow::owner(bar);
                pid != 0 && overflow::press(bar, pid).is_ok()
            }
            _ => false,
        }
    }

    fn clock(&self) -> (String, String) {
        let now = times::now();
        (now.time, now.date_long)
    }

    fn wants(&self, id: isize) -> bool { FLASHES.lock().is_ok_and(|ids| ids.contains(&id)) }

    fn recent(&self, pin: &Pin) -> Vec<PathBuf> {
        let id = if !pin.app_id.is_empty() { &pin.app_id }
            else if pin.exe.ends_with(r"\explorer.exe") { pins::EXPLORER_ID }
            else { return Vec::new() };
        apps::recent_files(id).unwrap_or_default()
    }

    fn save(&self, before: &[Pin], next: &[Pin]) -> bool {
        if pins::save(&self.home, before, next).is_err() { return false; }
        crate::tray::quick_dock(false);
        true
    }

    fn drive(&self) -> Option<(u64, u64)> {
        desk_tools::disk::space()
    }
}

/// Stand-ins keep pin changes in their own folder. All requests to Windows only go to the log.
///
/// quick-windows.json is a list with the front one first: `id`, `title`, `exe`, `app` (its own ID), `name`, `icon` (a small
/// program of Windows' own whose picture it borrows), wants for attention, recent for files, and `stays` for one that doesn't close when it's asked to. The pins are in
/// dock-pins.json, and quick-icons.json says which picture each of those borrows, by its program.
#[cfg(not(feature = "released"))]
struct MadeUp {
    folder: PathBuf,
    pins: Option<Stamp>,
    icons: icons::Icons,
    windows: RefCell<Vec<serde_json::Value>>,
    closed: RefCell<Vec<isize>>,
    front: Cell<Option<isize>>,
    _com: apps::Com,
}

#[cfg(not(feature = "released"))]
impl MadeUp {
    fn word(v: &serde_json::Value, name: &str) -> String {
        v[name].as_str().unwrap_or_default().into()
    }

    fn one<T>(&self, id: isize, what: impl FnOnce(&serde_json::Value) -> T) -> Option<T> {
        self.windows.borrow().iter().find(|v| v["id"].as_i64() == Some(id as i64)).map(what)
    }
}

#[cfg(not(feature = "released"))]
impl Desk for MadeUp {
    fn all(&self) -> Vec<isize> {
        // One that's being written right now is read the next time.
        if let Some(all) = std::fs::read(self.folder.join("quick-windows.json")).ok().and_then(|text| serde_json::from_slice::<Vec<serde_json::Value>>(&text).ok()) {
            *self.windows.borrow_mut() = all;
        }
        let closed = self.closed.borrow();
        self.windows.borrow().iter().filter_map(|v| v["id"].as_i64()).map(|id| id as isize).filter(|id| !closed.contains(id)).collect()
    }
    fn facts(&self, id: isize) -> Option<count::Facts> {
        let here = self.one(id, |_| ()).is_some() && !self.closed.borrow().contains(&id);
        here.then(|| count::Facts { visible: true, class: "MadeUp".into(), ..Default::default() })
    }
    fn seen(&self, id: isize) -> Option<Seen> {
        self.one(id, |v| Seen { id, title: Self::word(v, "title"), app_id: Self::word(v, "app"), exe: Self::word(v, "exe").to_lowercase() })
    }
}

#[cfg(not(feature = "released"))]
impl World for MadeUp {
    fn front(&self, list: &List, order: &[isize]) -> Option<isize> {
        self.front.get().filter(|id| list.has(*id)).or_else(|| order.first().copied())
    }

    fn pins(&mut self) -> Option<Vec<Pin>> {
        // Never Windows' own: those are his.
        read_pins(&self.folder, &mut self.pins, Vec::new)
    }

    fn name(&self, app_id: &str, exe: &str) -> String {
        let is = |v: &&serde_json::Value| Self::word(v, "app") == app_id && Self::word(v, "exe").eq_ignore_ascii_case(exe);
        self.windows.borrow().iter().find(is).map(|v| Self::word(v, "name")).unwrap_or_default()
    }

    fn icon(&mut self, names: &[String], px: u32) -> Option<Arc<Picture>> {
        let read = std::fs::read(self.folder.join("quick-icons.json")).ok();
        let kept: serde_json::Value = read.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
        let named = |v: &serde_json::Value| {
            let own = (Self::word(v, "exe").to_lowercase(), format!("{}{}", pins::APPS, Self::word(v, "app")));
            names.iter().any(|n| n.to_lowercase() == own.0 || *n == own.1)
        };
        let from_windows = || self.windows.borrow().iter().find(|v| named(v)).map(|v| Self::word(v, "icon"));
        let file = names.iter().find_map(|n| kept[n].as_str().map(String::from)).or_else(from_windows).filter(|f| !f.is_empty())?;
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        self.icons.large(&format!(r"{system}\System32\{file}"), px)
    }

    fn bring(&self, id: isize) -> Result<(), String> {
        self.note(&format!("quick brings window {id} forward"));
        self.front.set(Some(id));
        Ok(())
    }

    fn close(&self, id: isize) -> Result<(), String> {
        self.note(&format!("quick closes window {id}"));
        if self.one(id, |v| v["stays"].as_bool() != Some(true)) == Some(true) {
            self.closed.borrow_mut().push(id);
        }
        Ok(())
    }

    fn start(&self, name: &str, open: &str, say: Say) {
        self.note(&format!("quick starts {open}"));
        if open.contains("missing") {
            say(format!("Couldn’t open {name}. Windows said: The system cannot find the file specified."));
        }
    }

    fn wants(&self, id: isize) -> bool {
        self.front.get() != Some(id) && self.one(id, |v| v["wants"] == true).unwrap_or(false)
    }

    fn recent(&self, pin: &Pin) -> Vec<PathBuf> {
        self.windows.borrow().iter().find(|v| Self::word(v, "exe").eq_ignore_ascii_case(&pin.exe))
            .and_then(|v| serde_json::from_value(v["recent"].clone()).ok()).unwrap_or_default()
    }

    fn system(&self, what: &str) -> bool {
        self.note(&format!("quick system {what}"));
        true
    }

    fn admin(&self, _: &str, open: &str, _: Say) { self.note(&format!("quick admin {open}")); }

    fn save(&self, before: &[Pin], next: &[Pin]) -> bool {
        self.note(&format!("quick pins {}", next.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")));
        pins::save(&self.folder, before, next).is_ok()
    }

    fn drive(&self) -> Option<(u64, u64)> {
        Some((930 << 30, 412 << 30))
    }

    fn note(&self, what: &str) {
        desk_control::fake::note(&self.folder, what);
    }
}

/// An icon that's been drawn. The same number is always the same picture.
#[derive(Clone, Debug)]
struct Icon {
    number: u32,
    picture: Arc<Picture>,
}

impl PartialEq for Icon {
    fn eq(&self, other: &Icon) -> bool {
        self.number == other.number
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Tile {
    key: String,
    name: String,
    icon: Option<Icon>,
    windows: usize,
    front: bool,
    starting: bool,
    wants: bool,
    pinned: bool,
    launchable: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    id: isize,
    title: String,
    front: bool,
}

/// All that the page gets.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    apps: Vec<Tile>,
    pins: Vec<Tile>,
    /// The app whose windows show, and those.
    picked: Option<Tile>,
    rows: Vec<Row>,
    recent: Vec<String>,
    clock: (String, String),
    left: bool,
    right: bool,
    drive: Option<(u64, u64)>,
}

struct Work<W: World> {
    world: W,
    list: List,
    pins: Vec<Pin>,
    names: HashMap<String, String>,
    /// By what the shell was asked for, and the size. None for one the shell has no picture of.
    icons: HashMap<(Vec<String>, u32), Option<Icon>>,
    /// Icons that show and haven't been fetched. Each takes the shell a moment, so they come after the names.
    wanted: Vec<(Vec<String>, u32)>,
    picked: Option<String>,
    recent: Vec<PathBuf>,
    clock: (String, String),
    starting: HashMap<String, Instant>,
    drive: Option<(u64, u64)>,
    drive_at: Option<Instant>,
    looks: u32,
    scale: f32,
    last: Option<Shown>,
    say: Say,
}

impl<W: World> Work<W> {
    fn new(world: W, say: Say) -> Work<W> {
        Work {
            world,
            list: List::default(),
            pins: Vec::new(),
            names: HashMap::new(),
            icons: HashMap::new(),
            wanted: Vec::new(),
            picked: None,
            recent: Vec::new(),
            clock: Default::default(),
            starting: HashMap::new(),
            drive: None,
            drive_at: None,
            looks: 0,
            scale: 1.0,
            last: None,
            say,
        }
    }

    fn look(&mut self) {
        self.clock = self.world.clock();
        if let Some(pins) = self.world.pins() {
            self.pins = pins;
        }
        let all = self.looks.is_multiple_of(AGAIN);
        let shown: HashSet<_> = if all { HashSet::new() } else {
            self.group(self.picked.as_deref()).into_iter().flat_map(|g| g.windows).map(|w| w.id).collect()
        };
        self.list.poll(&self.world, |id| all || shown.contains(&id), |list, order| self.world.front(list, order));
        self.looks = self.looks.wrapping_add(1);
        if self.drive_at.is_none_or(|at| at.elapsed() >= DRIVE) {
            self.drive = self.world.drive();
            self.drive_at = Some(Instant::now());
        }
    }

    fn groups(&self) -> Vec<Group> {
        group::groups(&self.pins, &self.list)
    }

    fn group(&self, key: Option<&str>) -> Option<Group> {
        let key = key?;
        self.groups().into_iter().find(|g| g.key == key)
    }

    /// The pin's own name, else what Windows calls it, else its file's. Never a window's title.
    fn name(&mut self, g: &Group) -> String {
        if let Some(pin) = g.pin.and_then(|i| self.pins.get(i)).filter(|p| !p.name.is_empty()) {
            return pin.name.clone();
        }
        if let Some(name) = self.names.get(&g.key) {
            return name.clone();
        }
        let (app_id, exe) = g.windows.first().map(|w| (w.app_id.as_str(), w.exe.as_str())).unwrap_or_default();
        let name = [self.world.name(app_id, exe), called::name_from_path(exe)].into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| "App".into());
        self.names.insert(g.key.clone(), name.clone());
        name
    }

    fn tile(&mut self, g: &Group, size: f32) -> Tile {
        let names = called::icon_names(g.pin.and_then(|i| self.pins.get(i)), g.windows.first());
        let asked = (names, (size * self.scale).round() as u32);
        let icon = self.icons.get(&asked).cloned().unwrap_or_else(|| {
            if !self.wanted.contains(&asked) {
                self.wanted.push(asked);
            }
            None
        });
        let starting = self.starting.contains_key(&g.key);
        let wants = g.windows.iter().any(|w| self.world.wants(w.id));
        let launchable = g.pin.is_some() || g.windows.first().is_some_and(|w| !w.exe.is_empty() || !w.app_id.is_empty());
        Tile { key: g.key.clone(), name: self.name(g), icon, windows: g.windows.len(), front: g.front, starting, wants, pinned: g.pin.is_some(), launchable }
    }

    fn fetch(&mut self) {
        if self.wanted.is_empty() {
            return;
        }
        // In the order they show.
        let asked = self.wanted.remove(0);
        let number = self.icons.len() as u32 + 1;
        let icon = self.world.icon(&asked.0, asked.1).map(|picture| Icon { number, picture });
        self.icons.insert(asked, icon);
    }

    /// What the page should show now, or None when it already does.
    fn shown(&mut self) -> Option<Shown> {
        let groups = self.groups();
        self.starting.retain(|key, at| at.elapsed() < STARTING && !groups.iter().any(|g| g.key == *key && !g.windows.is_empty()));
        self.wanted.clear();
        let mut now = Shown { drive: self.drive, clock: self.clock.clone(), ..Default::default() };
        let picked = groups.iter().find(|g| Some(&g.key) == self.picked.as_ref());
        if picked.is_none() { self.dismiss(); }
        now.apps = groups.iter().filter(|g| !g.windows.is_empty()).map(|g| self.tile(g, TILE)).collect();
        now.pins = groups.iter().filter(|g| g.pin.is_some()).map(|g| self.tile(g, PINNED)).collect();
        if let Some(g) = picked {
            let tile = self.tile(g, ROW);
            let title = |w: &Seen| if w.title.trim().is_empty() { tile.name.clone() } else { w.title.clone() };
            now.rows = g.windows.iter().map(|w| Row { id: w.id, title: title(w), front: self.list.front() == Some(w.id) }).collect();
            if let Some(i) = now.pins.iter().position(|p| p.key == tile.key) {
                now.left = i > 0;
                now.right = i + 1 < now.pins.len();
            }
            now.recent = self.recent.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
            now.picked = Some(tile);
        }
        if self.last.as_ref() == Some(&now) {
            return None;
        }
        self.last = Some(now.clone());
        Some(now)
    }

    /// The window he touched, if it's still the same program's. Windows gives a closed window's number to a new one.
    fn still(&self, id: isize) -> Option<&Seen> {
        let known = self.list.windows().iter().find(|w| w.id == id)?;
        let now = self.world.seen(id)?;
        ((known.exe.as_str(), known.app_id.as_str()) == (now.exe.as_str(), now.app_id.as_str())).then_some(known)
    }

    fn bring(&mut self, id: isize, name: &str) {
        if self.still(id).is_some() && self.world.bring(id).is_err() {
            (self.say)(format!("Windows wouldn’t bring {name} to the front. Touch it again."));
        }
    }

    fn target(&mut self, g: &Group) -> Option<Pin> {
        if let Some(i) = g.pin { return self.pins.get(i).cloned(); }
        pins::for_window(&self.name(g), g.windows.first()?)
    }

    fn dismiss(&mut self) {
        self.picked = None;
        self.recent.clear();
    }

    fn menu(&mut self, g: &Group) {
        self.picked = Some(g.key.clone());
        self.recent = self.target(g).map(|p| self.world.recent(&p)).unwrap_or_default();
        self.recent.truncate(3);
    }

    fn action(&mut self, key: &str, what: &str) {
        if self.picked.as_deref() != Some(key) { return; }
        let Some(g) = self.group(Some(key)) else { return };
        if what == "close" {
            // A new window that appeared under the finger was never part of this request.
            let mut failed = false;
            for w in &g.windows {
                if self.last.as_ref().is_some_and(|s| s.rows.iter().any(|r| r.id == w.id))
                    && self.still(w.id).is_some() && self.world.close(w.id).is_err() { failed = true; }
            }
            if failed { (self.say)("Windows wouldn’t close every window.".into()); }
            return;
        }
        let Some(pin) = self.target(&g) else { return };
        let mut next = self.pins.clone();
        match (what, g.pin) {
            ("new" | "admin", _) => {
                if what == "admin" {
                    self.world.admin(&pin.name, &pin.open, self.say.clone());
                } else {
                    self.world.start(&pin.name, &pin.open, self.say.clone());
                }
                if g.windows.is_empty() { self.starting.insert(key.into(), Instant::now()); }
                return self.dismiss();
            }
            ("pin", None) => next.push(pin),
            ("unpin", Some(i)) => { next.remove(i); }
            ("left" | "right", Some(i)) => {
                // Skip legacy Rocker entries that the dock keeps on disk but never displays.
                let visible: Vec<_> = self.groups().iter().filter_map(|g| g.pin).collect();
                let Some(at) = visible.iter().position(|v| *v == i) else { return };
                let Some(to) = at.checked_add_signed(if what == "left" { -1 } else { 1 }).and_then(|n| visible.get(n)) else { return };
                next.swap(i, *to);
            }
            _ => return,
        }
        if !self.world.save(&self.pins, &next) {
            (self.say)("Couldn’t save the taskbar pins. Check the list and try again.".into());
            return;
        }
        self.pins = next;
        self.dismiss();
    }

    fn act(&mut self, ask: Ask) {
        match ask {
            Ask::Shows(_) | Ask::Hides => {}
            Ask::System(what) => {
                if !self.world.system(&what) {
                    (self.say)(match what.as_str() {
                        "icons" => "Couldn’t open hidden icons. Check the taskbar.",
                        "start" => "Couldn’t open Start.",
                        _ => "Windows didn’t accept the shortcut.",
                    }.into());
                }
            }
            Ask::Menu(key) => {
                if let Some(g) = self.group(Some(&key)) { self.menu(&g); }
            }
            Ask::Action(key, what) => self.action(&key, &what),
            Ask::Recent(key, index) => {
                if self.picked.as_ref() == Some(&key) && let Some(path) = self.recent.get(index) {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    self.world.start(&name, &path.to_string_lossy(), self.say.clone());
                    self.dismiss();
                }
            }
            Ask::Back => self.dismiss(),
            Ask::App(key) => self.open(&key, false),
            Ask::Pin(key) => self.open(&key, true),
            Ask::Window(id) => {
                let Some(name) = self.picked_window(id) else { return };
                self.bring(id, &name);
                self.dismiss();
            }
            Ask::Close(id) => {
                let Some(name) = self.picked_window(id) else { return };
                if self.still(id).is_some() && self.world.close(id).is_err() {
                    (self.say)(format!("Windows wouldn’t close that {name} window."));
                }
            }
        }
    }

    fn picked_window(&mut self, id: isize) -> Option<String> {
        let group = self.group(self.picked.as_deref())?;
        group.windows.iter().any(|w| w.id == id).then(|| self.name(&group))
    }

    /// One window comes forward, several are shown, and a pin with none is started.
    fn open(&mut self, key: &str, pin: bool) {
        let Some(g) = self.group(Some(key)) else { return };
        let name = self.name(&g);
        match (g.windows.as_slice(), g.pin.and_then(|i| self.pins.get(i))) {
            ([one], _) => {
                self.bring(one.id, &name);
                self.dismiss();
            }
            ([], Some(it)) if pin && self.starting.get(key).is_none_or(|at| at.elapsed() >= TWICE) => {
                self.world.start(&name, &it.open, self.say.clone());
                self.starting.insert(key.into(), Instant::now());
            }
            ([], _) => {}
            _ => self.menu(&g),
        }
    }

    fn run(mut self, asks: Receiver<Ask>, show: impl Fn(Shown)) {
        let mut on = false;
        let mut next = Instant::now();
        let mut hurry = next;
        loop {
            let ask = if on {
                let wait = if self.wanted.is_empty() { next.saturating_duration_since(Instant::now()) } else { Duration::ZERO };
                match asks.recv_timeout(wait) {
                    Ok(ask) => Some(ask),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match asks.recv() {
                    Ok(ask) => Some(ask),
                    Err(_) => return,
                }
            };
            match ask {
                Some(Ask::Hides) => {
                    on = false;
                    self.dismiss();
                    self.world.note("quick stops looking");
                }
                Some(ask) => {
                    if let Ask::Shows(scale) = ask {
                        if !on { self.world.note("quick looks"); }
                        on = true;
                        self.scale = scale;
                    } else if !on {
                        continue;
                    } else {
                        hurry = Instant::now() + HURRY;
                    }
                    // What he touched is acted on as it is now, and not as it was a second ago.
                    self.look();
                    self.act(ask);
                }
                None if Instant::now() >= next => self.look(),
                None => self.fetch(),
            }
            let now = Instant::now();
            if next <= now || now < hurry {
                next = now + if now < hurry { SOON } else { LOOK };
            }
            if let Some(what) = self.shown() {
                show(what);
            }
        }
    }
}

thread_local! {
    /// The icons as the toolkit has them, by their number.
    static IMAGES: RefCell<HashMap<u32, Image>> = RefCell::new(HashMap::new());
}

fn image(icon: &Option<Icon>) -> Image {
    let Some(icon) = icon else { return Image::default() };
    IMAGES.with(|all| {
        let make = || Image::from_rgba8_premultiplied(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&icon.picture.pixels, icon.picture.wide, icon.picture.tall));
        all.borrow_mut().entry(icon.number).or_insert_with(make).clone()
    })
}

fn tile(t: &Tile) -> AppTile {
    AppTile { key: t.key.as_str().into(), name: t.name.as_str().into(), icon: image(&t.icon), has_icon: t.icon.is_some(), windows: t.windows as i32, front: t.front,
        starting: t.starting, wants: t.wants, pinned: t.pinned, launchable: t.launchable }
}

fn put(ui: &DeskWindow, now: Shown) {
    let page = ui.global::<OpenApps>();
    steady::fill(page.get_apps(), now.apps.iter().map(tile).collect(), |m| page.set_apps(m));
    steady::fill(page.get_pins(), now.pins.iter().map(tile).collect(), |m| page.set_pins(m));
    let row = |r: &Row| WindowRow { id: r.id.to_string().into(), title: r.title.as_str().into(), front: r.front };
    steady::fill(page.get_windows(), now.rows.iter().map(row).collect(), |m| page.set_windows(m));
    steady::fill(page.get_recent(), now.recent.into_iter().map(Into::into).collect(), |m| page.set_recent(m));
    page.set_clock(now.clock.0.into());
    page.set_date(now.clock.1.into());
    page.set_can_left(now.left);
    page.set_can_right(now.right);
    page.set_picking(now.picked.is_some());
    page.set_picked(now.picked.as_ref().map(tile).unwrap_or_default());
    page.set_drive_free(now.drive.map(|(_, free)| desk_tools::disk::as_windows_says(free)).unwrap_or_default().into());
    page.set_drive_full(now.drive.map_or(0.0, |(all, free)| 1.0 - free as f32 / all.max(1) as f32));
    page.set_ready(true);
}

pub struct Page {
    ui: Weak<DeskWindow>,
    home: PathBuf,
    asks: RefCell<Option<Sender<Ask>>>,
    on: Cell<Option<f32>>,
}

impl Page {
    pub fn connect(ui: &DeskWindow, home: &Path) -> Rc<Page> {
        let page = Rc::new(Page { ui: ui.as_weak(), home: home.into(), asks: RefCell::default(), on: Cell::new(None) });
        let g = ui.global::<OpenApps>();
        let (p, q, r, s, t) = (page.clone(), page.clone(), page.clone(), page.clone(), page.clone());
        let a = page.clone();
        g.on_system(move |what| a.ask(Ask::System(what.into())));
        let a = page.clone();
        g.on_menu(move |key| a.ask(Ask::Menu(key.into())));
        let a = page.clone();
        g.on_action(move |key, what| a.ask(Ask::Action(key.into(), what.into())));
        let a = page.clone();
        g.on_recent_touched(move |key, i| a.ask(Ask::Recent(key.into(), i as usize)));
        g.on_app_touched(move |key| p.ask(Ask::App(key.into())));
        g.on_pin_touched(move |key| q.ask(Ask::Pin(key.into())));
        g.on_window_touched(move |id| if let Ok(id) = id.parse() { r.ask(Ask::Window(id)) });
        g.on_window_close(move |id| if let Ok(id) = id.parse() { s.ask(Ask::Close(id)) });
        g.on_back(move || t.ask(Ask::Back));
        page
    }

    fn ask(&self, ask: Ask) {
        if let Some(to) = &*self.asks.borrow() {
            let _ = to.send(ask);
        }
    }

    /// Whether Quick is on the screen in the wide layout. The thread begins the first time it is.
    pub fn seen(&self, shows: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let now = shows.then(|| ui.window().scale_factor());
        if self.on.replace(now) == now {
            return;
        }
        let Some(scale) = now else {
            // The titles don't wait for the thread.
            let page = ui.global::<OpenApps>();
            page.set_picking(false);
            page.set_windows(Default::default());
            page.set_recent(Default::default());
            page.set_picked(Default::default());
            return self.ask(Ask::Hides);
        };
        if self.asks.borrow().is_none() {
            listen();
            let (to, asks) = channel();
            let (home, show, tell) = (self.home.clone(), self.ui.clone(), self.ui.clone());
            let say: Say = Arc::new(move |words| _ = steady::show(&tell, move |ui| crate::message(&ui, &words, true)));
            let begun = thread::Builder::new().name("open-apps".into()).spawn(move || {
                let show = move |now| _ = steady::show(&show, move |ui| put(&ui, now));
                #[cfg(not(feature = "released"))]
                if let Some(folder) = desk_control::fake::folder() {
                    let world = MadeUp { folder, pins: None, icons: Default::default(), windows: Default::default(), closed: Default::default(), front: Cell::new(None), _com: apps::Com::new() };
                    return Work::new(world, say).run(asks, show);
                }
                Work::new(His { home, pins: None, icons: Default::default(), _com: apps::Com::new() }, say).run(asks, show);
            });
            if begun.is_ok() {
                *self.asks.borrow_mut() = Some(to);
            }
        }
        self.ask(Ask::Shows(scale));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use list::tests::Made;

    /// Made-up windows, and what was asked of them.
    #[derive(Default)]
    struct Desktop {
        made: Made,
        enumerations: Cell<usize>,
        facts: Cell<usize>,
        identities: Cell<usize>,
        pins: RefCell<Option<Vec<Pin>>>,
        did: RefCell<Vec<String>>,
        front: Cell<Option<isize>>,
    }

    impl Desk for &Desktop {
        fn all(&self) -> Vec<isize> {
            self.enumerations.set(self.enumerations.get() + 1);
            self.made.all()
        }
        fn facts(&self, id: isize) -> Option<count::Facts> {
            self.facts.set(self.facts.get() + 1);
            self.made.facts(id)
        }
        fn seen(&self, id: isize) -> Option<Seen> {
            self.identities.set(self.identities.get() + 1);
            self.made.seen(id)
        }
    }

    impl World for &Desktop {
        fn front(&self, _: &List, _: &[isize]) -> Option<isize> { self.front.get() }
        fn pins(&mut self) -> Option<Vec<Pin>> { self.pins.borrow_mut().take() }
        fn name(&self, _: &str, _: &str) -> String { String::new() }
        fn icon(&mut self, _: &[String], px: u32) -> Option<Arc<Picture>> { Some(Arc::new(Picture { wide: px, tall: px, pixels: vec![0; (px * px * 4) as usize] })) }
        fn bring(&self, id: isize) -> Result<(), String> { self.did.borrow_mut().push(format!("front {id}")); Ok(()) }
        fn close(&self, id: isize) -> Result<(), String> { self.did.borrow_mut().push(format!("close {id}")); Ok(()) }
        fn start(&self, _: &str, open: &str, _: Say) { self.did.borrow_mut().push(format!("start {open}")); }
        fn drive(&self) -> Option<(u64, u64)> { None }
        fn recent(&self, _: &Pin) -> Vec<PathBuf> { vec![PathBuf::from(r"C:\Private\Folder")] }
        fn wants(&self, id: isize) -> bool { id == 9 && self.front.get() != Some(9) }
        fn system(&self, what: &str) -> bool { self.did.borrow_mut().push(what.into()); true }
        fn admin(&self, _: &str, open: &str, _: Say) { self.did.borrow_mut().push(format!("admin {open}")); }
        fn save(&self, _: &[Pin], next: &[Pin]) -> bool { *self.pins.borrow_mut() = Some(next.to_vec()); true }
    }

    fn pin(name: &str) -> Pin {
        let exe = format!("c:\\made\\{}.exe", name.to_lowercase());
        Pin { name: name.into(), app_id: String::new(), exe: exe.clone(), open: exe }
    }

    fn work(desk: &Desktop) -> Work<&Desktop> {
        Work::new(desk, Arc::new(|_| {}))
    }

    fn names(tiles: &[Tile]) -> Vec<(&str, usize)> {
        tiles.iter().map(|t| (t.name.as_str(), t.windows)).collect()
    }

    #[test]
    fn each_poll_reads_a_window_at_most_once() {
        let desk = Desktop::default();
        let reads = || (desk.enumerations.take(), desk.facts.take(), desk.identities.take());
        let notes = pin("Notes").exe;
        for id in 1..=64 { desk.made.open(id, &notes, "Note"); }
        desk.front.set(Some(64));
        let mut w = work(&desk);
        w.look();
        assert_eq!(reads(), (1, 64, 64), "first look includes the front window");
        w.look();
        assert_eq!(reads(), (1, 64, 0), "nothing changed");
        desk.front.set(Some(1));
        w.look();
        assert_eq!(reads(), (1, 64, 1), "only the new front window");
        w.act(Ask::Menu(notes));
        desk.front.set(Some(2));
        desk.made.change(2, |_, w| w.title = "Changed".into());
        desk.made.close(3);
        desk.made.open(65, &pin("Paint").exe, "Paint");
        w.look();
        assert_eq!(reads(), (1, 64, 64), "63 open titles and a new app");
        let now = w.shown().unwrap();
        assert_eq!(now.rows.len(), 63);
        assert!(now.rows.iter().any(|r| r.front && r.title == "Changed"));
        assert_eq!(names(&now.apps), [("Notes", 63), ("Paint", 1)]);
        w.act(Ask::Back);
        w.looks = AGAIN;
        w.look();
        assert_eq!(reads(), (1, 64, 64), "periodic refresh");
    }

    #[test]
    fn the_page_has_the_taskbars_apps_in_the_taskbars_order_and_no_titles() {
        let desk = Desktop::default();
        *desk.pins.borrow_mut() = Some(vec![pin("Mail"), pin("Notes")]);
        desk.made.open(1, "c:\\made\\paint.exe", "Private drawing");
        desk.made.open(2, "c:\\made\\notes.exe", "Private note");
        desk.made.open(3, "c:\\made\\notes.exe", "Second note");
        desk.made.open(4, "c:\\one\\rocker.exe", "Rocker");
        desk.front.set(Some(3));
        let mut w = work(&desk);
        w.look();
        let now = w.shown().unwrap();
        assert_eq!(names(&now.apps), [("Notes", 2), ("Paint", 1)], "pins first, and never Rocker itself");
        assert_eq!(names(&now.pins), [("Mail", 0), ("Notes", 2)]);
        assert!(now.apps[0].front && !now.apps[1].front);
        assert!(now.rows.is_empty() && now.picked.is_none());
        assert!(!format!("{now:?}").contains("Private"), "no window's title is on the first view");
        w.look();
        assert_eq!(w.shown(), None, "nothing changed, so the page isn't told");
    }

    #[test]
    fn one_window_comes_forward_and_several_are_shown_first() {
        let desk = Desktop::default();
        desk.made.open(1, "c:\\made\\paint.exe", "Paint");
        desk.made.open(2, "c:\\made\\notes.exe", "One");
        desk.made.open(3, "c:\\made\\notes.exe", "Two");
        let mut w = work(&desk);
        w.look();
        w.act(Ask::App("c:\\made\\paint.exe".into()));
        assert_eq!(*desk.did.borrow(), ["front 1"]);
        w.act(Ask::App("c:\\made\\notes.exe".into()));
        let now = w.shown().unwrap();
        assert_eq!(now.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        w.act(Ask::Window(3));
        assert_eq!(*desk.did.borrow(), ["front 1", "front 3"]);
        assert!(w.shown().unwrap().rows.is_empty(), "the titles go away once he has picked");
    }

    #[test]
    fn the_list_of_windows_goes_when_the_app_does() {
        let desk = Desktop::default();
        desk.made.open(2, "c:\\made\\notes.exe", "One");
        desk.made.open(3, "c:\\made\\notes.exe", "Two");
        let mut w = work(&desk);
        w.look();
        w.act(Ask::App("c:\\made\\notes.exe".into()));
        w.act(Ask::Close(2));
        assert_eq!(*desk.did.borrow(), ["close 2"]);
        desk.made.close(2);
        w.look();
        let now = w.shown().unwrap();
        assert_eq!((now.rows.len(), now.picked.unwrap().windows), (1, 1), "the last one stays until he's done");
        desk.made.close(3);
        w.look();
        let now = w.shown().unwrap();
        assert!(now.rows.is_empty() && now.picked.is_none() && now.apps.is_empty());
        w.act(Ask::Close(3));
        w.act(Ask::Window(3));
        assert_eq!(desk.did.borrow().len(), 1, "nothing is sent to a window that's gone");
    }

    #[test]
    fn a_number_that_went_to_another_program_is_left_alone() {
        let desk = Desktop::default();
        desk.made.open(2, "c:\\made\\notes.exe", "One");
        let mut w = work(&desk);
        w.look();
        w.act(Ask::Menu(pin("Notes").exe));
        desk.made.close(2);
        desk.made.open(2, "c:\\made\\paint.exe", "Paint");
        w.look();
        w.act(Ask::Close(2));
        w.act(Ask::App("c:\\made\\notes.exe".into()));
        assert!(desk.did.borrow().is_empty());
    }

    #[test]
    fn a_pin_starts_once_and_comes_forward_when_its_open() {
        let desk = Desktop::default();
        *desk.pins.borrow_mut() = Some(vec![pin("Mail")]);
        let mut w = work(&desk);
        w.look();
        let mail = "c:\\made\\mail.exe".to_string();
        w.act(Ask::App(mail.clone()));
        assert!(desk.did.borrow().is_empty(), "a tile whose window has just closed doesn't start it again");
        w.act(Ask::Pin(mail.clone()));
        w.act(Ask::Pin(mail.clone()));
        assert_eq!(*desk.did.borrow(), ["start c:\\made\\mail.exe"], "a double touch starts one");
        assert!(w.shown().unwrap().pins[0].starting);
        desk.made.open(7, "c:\\made\\mail.exe", "Inbox");
        w.look();
        assert!(!w.shown().unwrap().pins[0].starting);
        w.act(Ask::Pin(mail));
        assert_eq!(desk.did.borrow()[1], "front 7");
    }

    #[test]
    fn the_menu_follows_one_app_and_never_closes_a_new_or_reused_window() {
        let desk = Desktop::default();
        let notes = pin("Notes").exe;
        desk.made.open(9, &notes, "One");
        desk.made.open(10, &notes, "Two");
        let mut w = work(&desk);
        w.look();
        let first = w.shown().unwrap();
        assert!(first.apps[0].wants && first.recent.is_empty());
        w.act(Ask::Menu(notes.clone()));
        assert_eq!(w.shown().unwrap().recent, ["Folder"]);
        desk.made.close(9);
        desk.made.open(9, &pin("Paint").exe, "Other");
        desk.made.open(11, &notes, "New");
        w.look();
        w.act(Ask::Action(notes.clone(), "close".into()));
        assert_eq!(*desk.did.borrow(), ["close 10"]);
        w.act(Ask::Recent(notes.clone(), 0));
        assert_eq!(desk.did.borrow()[1], r"start C:\Private\Folder");
        assert!(w.shown().unwrap().recent.is_empty());
        w.act(Ask::Action(notes, "admin".into()));
        assert_eq!(desk.did.borrow().len(), 2, "a dismissed menu owns no actions");
    }

    #[test]
    fn a_closed_pin_can_move_past_an_old_rocker_entry_and_an_open_app_can_be_pinned() {
        let desk = Desktop::default();
        let (mail, notes, rocker, paint) = (pin("Mail"), pin("Notes"), pin("Rocker"), pin("Paint"));
        *desk.pins.borrow_mut() = Some(vec![mail.clone(), rocker.clone(), notes.clone()]);
        desk.made.open(1, &paint.exe, "One");
        let mut w = work(&desk);
        w.look();
        w.act(Ask::Menu(notes.exe.clone()));
        let menu = w.shown().unwrap();
        assert!(menu.left && !menu.right && menu.rows.is_empty());
        w.act(Ask::Action(notes.exe.clone(), "left".into()));
        assert_eq!(w.pins, [notes.clone(), rocker, mail]);
        w.act(Ask::Menu(notes.exe.clone()));
        w.act(Ask::Action(notes.exe, "unpin".into()));
        w.act(Ask::Menu(paint.exe.clone()));
        w.act(Ask::Action(paint.exe.clone(), "pin".into()));
        assert_eq!(names(&w.shown().unwrap().pins), [("Mail", 0), ("Paint", 1)]);
        for what in ["new", "admin"] {
            w.act(Ask::Menu(paint.exe.clone()));
            w.act(Ask::Action(paint.exe.clone(), what.into()));
        }
        assert_eq!(*desk.did.borrow(), [r"start c:\made\paint.exe", r"admin c:\made\paint.exe"]);
    }

    #[test]
    fn icons_come_after_the_names_and_only_once() {
        let desk = Desktop::default();
        desk.made.open(1, "c:\\made\\paint.exe", "Paint");
        let mut w = work(&desk);
        w.scale = 1.5;
        w.look();
        assert!(w.shown().unwrap().apps[0].icon.is_none());
        w.fetch();
        let icon = w.shown().unwrap().apps[0].icon.clone().unwrap();
        assert_eq!(icon.picture.wide, 126, "as big as it's shown, so nothing resizes it");
        assert!(w.wanted.is_empty());
    }

    #[test]
    fn hiding_the_page_takes_the_titles_and_stops_the_looking() {
        let desk = Desktop::default();
        desk.made.open(2, "c:\\made\\notes.exe", "One");
        desk.made.open(3, "c:\\made\\notes.exe", "Two");
        let (to, asks) = channel();
        for ask in [Ask::App("early".into()), Ask::Shows(1.0), Ask::App("c:\\made\\notes.exe".into()), Ask::Hides, Ask::Close(2)] {
            to.send(ask).unwrap();
        }
        drop(to);
        let shown = RefCell::new(Vec::new());
        work(&desk).run(asks, |now| shown.borrow_mut().push(now));
        let shown = shown.into_inner();
        assert!(shown.iter().any(|s| s.rows.len() == 2));
        assert!(shown.last().unwrap().rows.is_empty());
        assert!(desk.did.borrow().is_empty(), "a touch that arrives after the page has gone does nothing");
    }

    #[test]
    fn reading_pins_never_writes_them_and_a_stale_save_cannot_overwrite_a_change() {
        let folder = std::env::temp_dir().join(format!("rocker-quick-pins-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let mut last = None;
        assert_eq!(read_pins(&folder, &mut last, || vec![pin("Paint")]), Some(vec![pin("Paint")]));
        assert!(!folder.join("dock-pins.json").exists(), "that file is the taskbar's to begin");
        assert_eq!(read_pins(&folder, &mut last, || panic!("asked twice")), None);
        std::fs::write(folder.join("dock-pins.json"), pins::to_text(&[pin("Mail"), pin("Notes")])).unwrap();
        assert_eq!(read_pins(&folder, &mut last, || panic!("the file is there")).unwrap().len(), 2);
        assert_eq!(read_pins(&folder, &mut last, || panic!("the file is there")), None);
        let old = [pin("Mail"), pin("Notes")];
        let new = [pin("Notes"), pin("Mail")];
        pins::save(&folder, &old, &new).unwrap();
        assert!(pins::save(&folder, &old, &[]).is_err(), "a stale dock cannot undo Quick’s change");
        assert_eq!(pins::load(Some(&folder), || panic!("saved pins")), new);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
