//! Search and clipboard history inside the editor. The tray still owns the
//! index, history and settings. A visit has one worker at each end and its
//! own selection. Neither window waits for a worker or for the other window.

mod frame;
mod pipe;
#[cfg(all(test, not(feature = "released")))]
mod tests;
mod visit;
pub use pipe::OPEN;
pub use visit::{connect, drawn};

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    mpsc::{self, Sender},
};
use std::time::Duration;

use desk_clipboard::window as clip;
use desk_search::stage::{Screen, Shape};
use desk_search::window as search;
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Weak};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::tools::steady;
use crate::{DeskWindow, FIND, Finder, HISTORY, History, single};

pub const CHANGED: u32 = WM_APP + 73;
static READING: AtomicU64 = AtomicU64::new(0);

/// No clipboard data and no request to bring the main window forward.
pub fn changed() {
    if READING.load(Ordering::Acquire) != 0 {
        notify(HISTORY);
    }
}

pub fn search_changed() {
    notify(FIND);
}

fn search_details() {
    if let Some(window) = single::marked() {
        // A picture becoming available doesn't replace any rows.
        unsafe { PostMessageW(window, CHANGED, FIND as usize, 1); }
    }
}

/// A main window can outlive a tray crash. Let its current page reconnect
/// even if the user hasn't pressed another key.
pub fn started() { notify(0); }

fn notify(tab: i32) {
    if let Some(window) = single::marked() {
        // SAFETY: a notification without any pointers.
        unsafe {
            PostMessageW(window, CHANGED, tab as usize, 0);
        }
    }
}

struct Watching(u64);
impl Drop for Watching {
    fn drop(&mut self) {
        let _ = READING.compare_exchange(self.0, 0, Ordering::AcqRel, Ordering::Relaxed);
    }
}

#[derive(Deserialize, Serialize)]
struct Ask {
    tab: i32,
    size: [f32; 4],
    action: String,
    arg: String,
    n: usize,
    steps: u32,
    // Which reply was visible when the command was issued.
    shown: u64,
    serial: u64,
    // Clipboard history shows a card for each copy.
    #[serde(default)]
    cards: bool,
    // The time Windows put the input in the queue, and the last painted reply.
    #[serde(default)]
    sent: Option<i32>,
    #[serde(default)]
    frame: Option<(u64, i32)>,
}

impl Ask {
    fn shape(&self) -> Shape {
        let [w, h, rem, scale] = self.size.map(|v| if v.is_finite() { v } else { 0.0 });
        let (wide, room, scale) = (w.clamp(160., 4096.), h.clamp(120., 4096.), scale.clamp(0.5, 4.));
        let screen = Screen { at: [0, 0], size: [wide as i32, room as i32], work_bottom: room as i32, scale };
        let mut shape = Shape::new(screen, 1., 1.);
        shape.rem = rem.clamp(9., 48.);
        shape.wide = wide;
        shape.room = room;
        shape.most = room;
        shape
    }

    fn coalesces(&self) -> bool {
        matches!(self.action.as_str(), "edit" | "size" | "refresh" | "details" | "pick" | "up" | "down")
    }

    /// The action and the steps for a move, which `movement` puts together again on the other side.
    fn way(by: i32) -> (&'static str, u32) {
        (if by < 0 { "up" } else { "down" }, by.unsigned_abs())
    }

    fn movement(&self) -> Option<i32> {
        let by = self.steps.clamp(1, 65535) as i32;
        match self.action.as_str() { "up" => Some(-by), "down" => Some(by), _ => None }
    }
}

pub struct Sources {
    pub search: Option<Arc<desk_search::core::Core>>,
    pub clips: Option<Arc<desk_clipboard::Core>>,
}

enum Picker {
    Search(search::Ui<search::Page>, search::Targets),
    Clips(clip::Ui<clip::Page>, clip::Targets),
}

impl Picker {
    fn open(sources: Sources, ask: &Ask) -> Option<Self> {
        let shape = ask.shape();
        match ask.tab {
            FIND => {
                let core = sources.search?;
                core.refresh(search_changed);
                Some(Self::Search(search::Ui::embedded(core, shape, search_details), Default::default()))
            }
            HISTORY => {
                let ui = clip::Ui::embedded(sources.clips?, shape);
                let seen = ui.opened();
                Some(Self::Clips(ui, seen))
            }
            _ => None,
        }
    }

    fn answer(&mut self, ask: &Ask, previous: u64) -> io::Result<Vec<u8>> {
        // Only the latest reply can paint, and the window serializes paint
        // with input. If it skipped the last reply, keep the last acknowledged
        // targets. No row keys or clipboard data need a trip back up the pipe.
        let painted = previous != 0 && ask.shown == previous;
        let shape = ask.shape();
        let arg = &ask.arg;
        let n = ask.n;
        let action = &ask.action;
        match self {
            Self::Search(ui, seen) if ask.tab == FIND => {
                ui.page_press(ask.serial, ask.sent, ask.frame);
                if painted { *seen = ui.targets(); }
                ui.layout(shape);
                if let Some(by) = ask.movement() { ui.move_rows(by, n != 0); }
                else { ui.page_input(seen, action, arg, n); }
                Ok(frame::search(&ui.win))
            }
            Self::Clips(ui, seen) if ask.tab == HISTORY => {
                if painted { *seen = ui.targets(); }
                ui.lay_out(shape, ask.cards);
                if let Some(by) = ask.movement() { ui.page_step(seen, by, n != 0); }
                else { ui.page_input(seen, action, arg, n); }
                Ok(frame::clips(&ui.win))
            }
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

pub fn serve(sources: Sources, pid: u32, number: u32) {
    let _ = std::thread::Builder::new().name("page in tray".into()).spawn(move || {
        let Ok(mut file) = pipe::tray_end(pid, number) else { return };
        let Ok(first) = pipe::request(&mut file) else { return };
        let Ok(mut ask) = serde_json::from_slice::<Ask>(&first) else { return };
        let _com = desk_search::apps::Com::new();
        let _watch = (ask.tab == HISTORY).then(|| {
            let visit = Watching((u64::from(pid) << 32) | u64::from(number));
            READING.store(visit.0, Ordering::Release);
            visit
        });
        // The watcher holds a weak reference. Closing this pipe ends the subscription.
        let _names = sources.search.as_ref().filter(|_| ask.tab == FIND).map(|core| {
            let notify: Arc<fn()> = Arc::new(search_changed);
            core.watch.shared.notify_page(&notify);
            notify
        });
        let Some(mut picker) = Picker::open(sources, &ask) else {
            let _ = pipe::reply(&mut file, &[0]);
            return;
        };
        let mut previous = 0;
        loop {
            let Ok(data) = picker.answer(&ask, previous) else { return };
            if pipe::reply(&mut file, &data).is_err() {
                return;
            }
            if let Picker::Search(ui, _) = &mut picker { ui.after_reply(search_changed); }
            previous = ask.serial;
            let Ok(bytes) = pipe::request(&mut file) else { return };
            let Ok(next) = serde_json::from_slice(&bytes) else { return };
            ask = next;
        }
    });
}

// The main window has one picker on screen. Keep its visit with each stamp
// so a serial from the last visit cannot arm the next one's controls.
thread_local! {
    static NEXT_FRAME: std::cell::Cell<Option<(Arc<AtomicU64>, u64)>> = const { std::cell::Cell::new(None) };
    static PAINTED: RefCell<Option<(Arc<AtomicU64>, u64, i32)>> = const { RefCell::new(None) };
}

pub fn drawing() {
    if let Some((visit, serial)) = NEXT_FRAME.take() {
        slint::Timer::single_shot(Duration::ZERO, move || {
            PAINTED.replace(Some((visit, serial, desk_search::stage::now_ms())));
        });
    }
}

struct Visit {
    tx: Sender<Ask>,
    closed: Arc<AtomicBool>,
    latest: Arc<AtomicU64>,
    shown: Arc<AtomicU64>,
    size: [f32; 4],
    tab: i32,
    owner: Arc<AtomicU32>,
}

impl Drop for Visit {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

type Active = Rc<RefCell<Option<Visit>>>;

fn fail(ui: &DeskWindow, tab: i32, unavailable: bool) {
    let text = if unavailable && tab == HISTORY {
        "Clipboard history isn't available in this copy of Rocker."
    } else if tab == HISTORY {
        "Rocker isn't answering. Press Clipboard history again."
    } else {
        "Rocker isn't answering. Press Search again."
    };
    if tab == HISTORY {
        frame::clear_clips(ui);
        ui.global::<History>().set_reading_history(false);
        ui.global::<History>().set_trouble(text.into());
    } else {
        frame::clear_search(ui);
        ui.global::<Finder>().set_connecting(Default::default());
        ui.global::<Finder>().set_trouble(text.into());
    }
}

fn showing() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
    // SAFETY: only query the window's state. A destroyed handle is not visible.
    single::marked().is_some_and(|w| unsafe { IsWindowVisible(w) != 0 && IsIconic(w) == 0 })
}

fn relay(
    ui: Weak<DeskWindow>,
    rx: mpsc::Receiver<Ask>,
    closed: Arc<AtomicBool>,
    latest: Arc<AtomicU64>,
    shown: Arc<AtomicU64>,
    owner: Arc<AtomicU32>,
) -> io::Result<()> {
    let Ok(first) = rx.recv() else { return Ok(()) };
    let mut file = pipe::window_end(&closed, first.tab == FIND, &owner)?;
    let mut pending = Some(first);
    loop {
        let mut ask = match pending.take() {
            Some(ask) => ask,
            None => match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(ask) => ask,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                // Restore, a new tray and the next key all send a request.
                Err(_) if !showing() => match rx.recv() {
                    Ok(ask) => ask,
                    Err(_) => return Ok(()),
                },
                Err(_) if pipe::connected(&file) => continue,
                Err(_) => return Err(io::ErrorKind::BrokenPipe.into()),
            },
        };
        while ask.coalesces()
            && let Ok(next) = rx.try_recv()
        {
            if next.action != ask.action || (ask.movement().is_some() && next.n != ask.n) {
                pending = Some(next);
                break;
            }
            let steps = ask.steps.saturating_add(next.steps);
            ask = next;
            ask.steps = steps;
        }
        #[cfg(not(feature = "released"))]
        if std::env::var_os("DESK_TEST_WAITS").is_some() && let Some(folder) = desk_control::fake::folder() {
            let marker = folder.join("delay-page");
            for _ in 0..1500 {
                if !marker.exists() || closed.load(Ordering::Acquire) { break; }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let data = pipe::exchange(&mut file, &serde_json::to_vec(&ask)?, &closed)?;
        if data == [0] {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if latest.load(Ordering::Acquire) != ask.serial {
            continue;
        }
        let (closed, latest, shown) = (closed.clone(), latest.clone(), shown.clone());
        let _ = steady::show(&ui, move |ui| {
            if closed.load(Ordering::Acquire) || latest.load(Ordering::Acquire) != ask.serial {
                return;
            }
            if ask.tab == FIND && !ui.global::<Finder>().get_asking_clear() { desk_search::stage::clear_frame(false); }
            let ok = if ask.tab == FIND { frame::paint_search(&ui, &data) } else { frame::paint_clips(&ui, &data) };
            if ok.is_none() {
                fail(&ui, ask.tab, false);
                return;
            }
            if ask.tab == FIND { ui.global::<Finder>().set_connecting(Default::default()); }
            if ask.tab == HISTORY { ui.global::<History>().set_reading_history(false); }
            shown.store(ask.serial, Ordering::Release);
            NEXT_FRAME.set(Some((shown, ask.serial)));
            // A refresh can replace an app by another with identical words and icon.
            // That change needs a frame even when Slint has no dirty pixels.
            if ask.action == "refresh" { ui.window().request_redraw(); }
            if ask.tab == FIND && ui.global::<Finder>().get_reading() {
                let weak = ui.as_weak();
                slint::Timer::single_shot(Duration::from_millis(600), move || {
                    if !closed.load(Ordering::Acquire)
                        && latest.load(Ordering::Acquire) == ask.serial
                        && let Some(ui) = weak.upgrade()
                    {
                        ui.global::<Finder>().invoke_refresh();
                    }
                });
            }
        });
    }
}
