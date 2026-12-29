//! The window: what's in it, which row is chosen, and what each key does. Its look is in ui/search.slint.
//!
//! It's made when the shortcut is pressed and dropped when it closes, so nothing of it stays in memory.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Image, LogicalSize, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::apps::{Com, Picture};
use crate::core::{Core, How};
use crate::find::{Does, Found, Icon, Kind, Results};
use crate::preview::{self, Preview};
use crate::stage::{self, HEADER, LINE, Screen, Shape};
use crate::start::{Pins, Power};
use crate::{icons, score};
use rocker_theme::{Basic, Rgb};

mod made {
    slint::include_modules!();
}
pub use made::{Kid, PeekWindow, RecentFile, SearchRow as Row, SearchWindow, T, Use};

/// Two presses closer together than this are one press that bounced, not open and close.
const BOUNCE: Duration = Duration::from_millis(300);

/// The last times, in microseconds, for measuring: from the shortcut to the window being drawn, and from a key to
/// its results being drawn.
pub static OPENED: AtomicU64 = AtomicU64::new(0);
pub static TYPED: AtomicU64 = AtomicU64::new(0);
/// Three stops on the way to OPENED, from the same press: its contents were made, Windows had been asked to show it,
/// and Windows had made the window and asked for its first drawing. What's left after the third is that drawing.
pub static MADE: AtomicU64 = AtomicU64::new(0);
pub static SHOWN: AtomicU64 = AtomicU64::new(0);
pub static ASKED: AtomicU64 = AtomicU64::new(0);

/// Slower work, done away from the window.
enum Fetch {
    Icon(String, u32),
    Preview(u64, PathBuf, [u32; 2]),
    Recent(u64, String),
}

enum Detail {
    Icon(String, u32),
    Preview(u64, Preview),
    Recent(u64, Vec<PathBuf>),
}

// A page lives on a pipe worker. Only that worker may touch its Slint
// models. A notification requests another frame without redoing the query.
struct PageWork {
    selection: Arc<AtomicU64>,
    ready: Receiver<Detail>,
    // Whether to see which programs are open once this reply has gone, and when that was last done.
    look: bool,
    looked: Option<Instant>,
}

fn page_fetchers(core: &Arc<Core>, notify: fn()) -> ([Sender<Fetch>; 2], PageWork) {
    let (send, ready) = channel();
    let selection = Arc::new(AtomicU64::new(0));
    let workers = std::array::from_fn(|_| {
        let (tx, rx) = channel();
        let (core, send, current) = (core.clone(), send.clone(), Arc::downgrade(&selection));
        let _ = std::thread::Builder::new().name("search page details".into()).spawn(move || {
            let _com = Com::new();
            // An icon still being fetched when the page closes must also
            // be released when this worker exits.
            let _images = core.page_images();
            let selected = |n| current.upgrade().is_some_and(|s| s.load(Relaxed) == n);
            while let Ok(mut ask) = rx.recv() {
                if current.strong_count() == 0 { break; }
                if !matches!(ask, Fetch::Icon(..)) {
                    // Wait for key repeat to settle, keeping just the last row.
                    loop {
                        match rx.recv_timeout(Duration::from_millis(90)) {
                            Ok(next) => ask = next,
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                }
                let detail = match ask {
                    Fetch::Icon(app, px) => {
                        if core.icon(&app, px).or_else(|| core.fetch_icon(&app, px)).is_none() { continue; }
                        Detail::Icon(app, px)
                    }
                    Fetch::Preview(n, path, [w, h]) if selected(n) => {
                        let p = preview::of(&path, w.min(1280), h.min(1280));
                        if !selected(n) { continue; }
                        Detail::Preview(n, p)
                    }
                    Fetch::Recent(n, app) if selected(n) => {
                        let files = core.doer.recent_files(&app);
                        if !selected(n) { continue; }
                        Detail::Recent(n, files)
                    }
                    _ => continue,
                };
                if send.send(detail).is_err() { break; }
                notify();
            }
        });
        tx
    });
    (workers, PageWork { selection, ready, look: false, looked: None })
}

crate::picker_view! {
    SearchWindow,
    typed: SharedString, set_typed, get_typed;
    reading: bool, set_reading;
    rows: ModelRc<Row>, set_rows;
    pinned: ModelRc<Row>, set_pinned;
    home: bool, set_home, get_home;
    all_apps: bool, set_all_apps;
    power_open: bool, set_power_open;
    confirm_power: SharedString, set_confirm_power;
    power_choice: i32, set_power_choice;
    key_target: i32, set_key_target, get_key_target;
    app_detail: bool, set_app_detail, get_app_detail;
    app_pin: SharedString, set_app_pin;
    can_admin: bool, set_can_admin, get_can_admin;
    can_locate: bool, set_can_locate, get_can_locate;
    app_icon: Image, set_app_icon;
    app_state: SharedString, set_app_state;
    app_files: ModelRc<RecentFile>, set_app_files;
    memory: ModelRc<Use>, set_memory;
    memory_total: SharedString, set_memory_total;
    from: i32, set_from, get_from;
    chosen: i32, set_chosen;
    count: i32, set_count;
    left: i32, set_left;
    note: SharedString, set_note;
    trouble: SharedString, set_trouble;
    two: bool, set_two;
    name: SharedString, set_name;
    verb: SharedString, set_verb;
    place: SharedString, set_place;
    changed: SharedString, set_changed;
    in_use: SharedString, set_in_use;
    is_file: bool, set_is_file;
    text: SharedString, set_text;
    picture: Image, set_picture;
    kids: ModelRc<Kid>, set_kids;
    more_kids: i32, set_more_kids;
    uses: ModelRc<Use>, set_uses;
}

type PageJob = Box<dyn FnOnce(&Core) -> Result<(), String> + Send>;

pub struct Ui<W = SearchWindow> {
    pub win: W,
    core: Arc<Core>,
    page: Option<PageWork>,
    after_reply: Option<PageJob>,
    result: Option<Receiver<Result<(), String>>>,
    shape: Shape,
    results: Results,
    rows: Rc<VecModel<Row>>,
    pins: Pins,
    pin_count: usize,
    pinned_rows: Rc<VecModel<Row>>,
    all_apps: bool,
    power: Option<usize>,
    confirm: Option<(Power, Instant)>,
    power_moved: Option<Instant>,
    /// When a refresh last put something else under the buttons.
    swapped: Option<Instant>,
    /// The first row in sight at his last click. It stays, so a double-click lands on one row.
    held: Option<usize>,
    recent_files: Vec<PathBuf>,
    chosen: usize,
    /// Which row the preview is for, by what it does, and a number that goes up with each one asked for.
    shown: Option<String>,
    asked: u64,
    trouble: String,
    /// Something is being opened, so another Enter does nothing.
    busy: bool,
    /// What was asked for worked, so there's nothing more to do here.
    pub finished: bool,
    fetch: Option<[Sender<Fetch>; 2]>,
    waiting: Vec<(String, u32)>,
    /// Looks again while names are still being read.
    again: Timer,
    pressed: Instant,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    /// When the shortcut was last pressed.
    static PRESSED: Cell<Option<Instant>> = const { Cell::new(None) };
    /// When the key was pressed that's being answered now, and which clock it's for.
    static CLOCK: Cell<Option<(Instant, &'static AtomicU64)>> = const { Cell::new(None) };
    static BASIC_ICONS: RefCell<HashMap<(Basic, [Rgb; 2], u32), Image>> = RefCell::default();
}

/// Make this the open one.
pub fn put(ui: Ui) {
    UI.with(|u| *u.borrow_mut() = Some(ui));
}

/// Do this to the open window, if there is one.
pub fn with(job: impl FnOnce(&mut Ui)) {
    // The toolkit can call back in the middle of a change, and then there's nothing to do.
    UI.with(|ui| {
        if let Ok(mut ui) = ui.try_borrow_mut()
            && let Some(ui) = &mut *ui
        {
            job(ui);
        }
    });
}

pub(crate) fn repaint() {
    BASIC_ICONS.with(|icons| icons.borrow_mut().clear());
    with(|ui| { ui.shown = None; ui.update(); });
}

/// Open it, or close it when it's open.
pub fn toggle(core: &Arc<Core>) {
    let (theirs, now) = (core.clone(), Instant::now());
    let went = stage::run(move || {
        if PRESSED.replace(Some(now)).is_some_and(|was| now.duration_since(was) < BOUNCE) {
            return;
        }
        if UI.with(|ui| ui.borrow().is_some()) { close() } else { open(theirs, now) }
    });
    if let Err(e) = went {
        core.host.log(&format!("search: FAILED to open the window: {e}"));
    }
}

/// Close it and wait until it's gone. For when the whole program ends.
pub fn close_and_wait() {
    let (done, wait) = channel();
    if stage::run(move || {
        close();
        let _ = done.send(());
    })
    .is_ok()
    {
        let _ = wait.recv_timeout(Duration::from_secs(3));
    }
}

fn open(core: Arc<Core>, pressed: Instant) {
    core.watch.shared.busy.store(true, Relaxed);
    let shape = Shape::new(Screen::here(), 66.0, 40.0);
    let results = core.recent();
    let mut ui = match Ui::new(core.clone(), shape, results, || stage::place_next(shape.place(), shape.pixels(24.0 * shape.rem))) {
        Ok(ui) => ui,
        Err(e) => {
            core.closed();
            return core.host.log(&format!("search: FAILED to make the window: {e}"));
        }
    };
    ui.pressed = pressed;
    ui.fetch = Some([fetcher(core.clone()), fetcher(core.clone())]);
    ui.update();
    // Only this one: the last thing a closed window hears is that it lost the keyboard, and the next may be open by then.
    let lost = move || {
        let mut mine = false;
        with(|ui| mine = ui.pressed == pressed);
        if mine {
            close();
        }
    };
    let foreground = core.doer.uses_foreground();
    stage::listen(ui.win.window(), move || { if foreground { lost(); } }, drawn);
    CLOCK.set(Some((pressed, &OPENED)));
    MADE.store(pressed.elapsed().as_micros() as u64, Relaxed);
    let shown = ui.win.show();
    SHOWN.store(pressed.elapsed().as_micros() as u64, Relaxed);
    let weak = ui.win.as_weak();
    ui.watch_reading();
    put(ui);
    if let Err(e) = shown {
        core.host.log(&format!("search: FAILED to show the window: {e}"));
        return close();
    }
    core.host.start_visibility(true);
    if let Some(w) = weak.upgrade() {
        w.invoke_start();
        if foreground {
            let core = core.clone();
            stage::keyboard_to(&w, move |why| {
                core.host.log(&format!("search: FAILED to take the keyboard, so he has to click the window first: {why}"));
            });
        }
    }
    // What's open and what's installed may have changed since the last time.
    core.refresh(|| {
        let _ = stage::run(|| with(Ui::look_again));
    });
}

/// It's about to be drawn, so stop the clock just after.
fn drawn() {
    if let Some((since, clock)) = CLOCK.take() {
        ASKED.store(since.elapsed().as_micros() as u64, Relaxed);
        Timer::single_shot(Duration::ZERO, move || clock.store(since.elapsed().as_micros() as u64, Relaxed));
    }
}

pub fn close() {
    let Some(ui) = UI.with(|ui| ui.try_borrow_mut().ok().and_then(|mut ui| ui.take())) else { return };
    *ui.core.watch.shared.changed.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = ui.win.hide();
    ui.core.host.start_visibility(false);
    ui.core.closed();
    // This may be one of its own callbacks, so it's only dropped once that's over.
    Timer::single_shot(Duration::ZERO, move || {
        drop(ui);
        stage::give_back();
    });
}

/// Fetches pictures and previews until the window closes.
fn fetcher(core: Arc<Core>) -> Sender<Fetch> {
    let (asks, inbox) = channel();
    let work = move || {
        let _com = Com::new();
        while let Ok(first) = inbox.recv() {
            answer(&core, latest(first, &inbox));
        }
    };
    let _ = std::thread::Builder::new().name("search-fetch".into()).spawn(work);
    asks
}

/// Only the last preview matters when he's arrowing through quickly.
fn latest(first: Fetch, inbox: &Receiver<Fetch>) -> Fetch {
    if matches!(first, Fetch::Preview(..) | Fetch::Recent(..)) { inbox.try_iter().last().unwrap_or(first) } else { first }
}

fn answer(core: &Core, ask: Fetch) {
    match ask {
        Fetch::Icon(app, px) => {
            if core.icon(&app, px).is_none() && core.fetch_icon(&app, px).is_some() {
                let _ = slint::invoke_from_event_loop(move || with(|ui| ui.draw_icon(&app, px)));
            }
        }
        Fetch::Preview(number, path, [w, h]) => {
            let p = preview::of(&path, w, h);
            let _ = slint::invoke_from_event_loop(move || with(|ui| ui.show_preview(number, p)));
        }
        Fetch::Recent(number, app) => {
            let recent = core.doer.recent_files(&app);
            let _ = slint::invoke_from_event_loop(move || with(|ui| ui.show_recent(number, recent)));
        }
    }
}

impl Ui {
    /// `before` is called just before the window is made.
    pub fn new(core: Arc<Core>, shape: Shape, results: Results, before: impl FnOnce()) -> Result<Ui, slint::PlatformError> {
        before();
        let win = SearchWindow::new()?;
        rocker_theme::wear!(win, T);
        crate::stage::follow_theme(&win);
        win.global::<T>().set_rem(shape.rem);
        win.on_edited(|| {
            CLOCK.set(Some((Instant::now(), &TYPED)));
            with(Ui::edited);
        });
        win.on_move(|by, pages| with(|ui| ui.move_from_field(by, pages)));
        win.on_pick(|i| with(|ui| ui.pick(i as usize)));
        win.on_escape(|| {
            let mut empty = false;
            with(|ui| empty = !ui.back());
            if empty {
                close();
            }
        });
        win.on_apps(|| with(Ui::toggle_apps));
        win.on_power(|| with(Ui::toggle_power));
        win.on_power_action(|i| with(|ui| {
            if ui.power.is_some() { ui.choose_power(i as usize); }
        }));
        win.on_app_action(|action| with(|ui| ui.app_action(action.as_str())));
        win.on_recent_action(|i| with(|ui| ui.open_recent(i as usize)));
        win.on_do(|what| with(|ui| ui.act(match what.as_str() {
            "show" => How::ShowInFolder,
            "path" => How::CopyPath,
            _ => How::Enter,
        })));
        win.on_key(|what| with(|ui| ui.command(what.as_str())));
        Ok(Self::build(win, core, shape, results))
    }
}

impl<W: View> Ui<W> {
    fn build(win: W, core: Arc<Core>, shape: Shape, results: Results) -> Self {
        let rows = Rc::new(VecModel::default());
        win.set_rows(ModelRc::from(rows.clone()));
        let pinned_rows = Rc::new(VecModel::default());
        win.set_pinned(ModelRc::from(pinned_rows.clone()));
        let pins = Pins::read(&core.config.folder);
        let mut ui = Ui {
            win,
            core,
            page: None,
            after_reply: None,
            result: None,
            shape,
            results,
            rows,
            pins,
            pin_count: 0,
            pinned_rows,
            all_apps: false,
            power: None,
            confirm: None,
            power_moved: None,
            swapped: None,
            held: None,
            recent_files: Vec::new(),
            chosen: 0,
            shown: None,
            asked: 0,
            trouble: String::new(),
            busy: false,
            finished: false,
            fetch: None,
            waiting: Vec::new(),
            again: Timer::default(),
            pressed: Instant::now(),
        };
        ui.add_pins();
        ui
    }

    pub fn typed(&self) -> String {
        self.win.get_typed().into()
    }

    /// Type this, as if he had. For tests.
    pub fn type_in(&mut self, text: &str) {
        self.win.set_typed(text.into());
        self.edited();
    }

    fn edited(&mut self) {
        self.held = None;
        self.dismiss_power();
        self.power_moved = None;
        self.trouble.clear();
        self.win.set_key_target(0);
        self.chosen = 0;
        self.search();
        self.update();
    }

    /// Escape leaves a nested surface first, or closes the search.
    fn back(&mut self) -> bool {
        if self.power.is_some() {
            self.dismiss_power();
            return true;
        }
        if self.all_apps {
            self.toggle_apps();
            return true;
        }
        false
    }

    fn search(&mut self) {
        let typed = self.typed();
        if typed.trim().is_empty() && self.all_apps {
            self.pin_count = 0;
            self.results = self.core.all_apps();
            return;
        }
        self.results = if typed.trim().is_empty() { self.core.recent() } else { self.core.find(&typed) };
        self.pin_count = 0;
        if typed.trim().is_empty() {
            self.add_pins();
        } else {
            self.results.rows.push(self.core.web(&typed));
            self.results.count += 1;
        }
    }

    fn add_pins(&mut self) {
        let apps = self.core.all_apps();
        let keys = self.pins.keys(&apps.rows);
        let mut pinned: Vec<_> = keys.iter().filter_map(|key| apps.rows.iter().find(|row| &row.key == key).cloned()).collect();
        self.results.rows.retain(|row| !keys.contains(&row.key));
        self.pin_count = pinned.len();
        pinned.append(&mut self.results.rows);
        self.results = Results { count: pinned.len(), rows: pinned };
    }

    fn toggle_apps(&mut self) {
        self.all_apps = !self.all_apps;
        self.win.set_typed("".into());
        self.edited();
        self.win.invoke_start();
    }

    fn toggle_power(&mut self) {
        self.power = self.power.is_none().then_some(0);
        self.confirm = None;
        self.win.set_key_target(2);
        self.show_power();
    }

    fn dismiss_power(&mut self) {
        if self.power.take().is_some() {
            self.confirm = None;
            self.show_power();
        }
    }

    fn show_power(&self) {
        self.win.set_power_open(self.power.is_some());
        self.win.set_confirm_power(self.confirm.map_or("", |(action, _)| action.name()).into());
        self.win.set_power_choice(self.power.map_or(-1, |choice| choice as i32));
    }

    fn choose_power(&mut self, i: usize) {
        let Some(action) = Power::ALL.get(i).copied() else { return };
        if self.busy { return; }
        let from_search = self.power.is_none();
        if let Some((armed, since)) = self.confirm {
            if action != armed || since.elapsed() < stage::SECOND_PRESS { return; }
        } else if matches!(action, Power::Restart | Power::ShutDown) || (from_search && action == Power::Sleep) {
            self.confirm = Some((action, Instant::now()));
            self.power = Some(i);
            self.show_power();
            return;
        }
        self.dismiss_power();
        self.run_action(move |core| core.doer.power(action));
    }

    fn app_action(&mut self, action: &str) {
        if self.swapped.is_some_and(|t| t.elapsed() < stage::SECOND_PRESS) { return; }
        let Some(found) = self.current().filter(|r| r.kind == Kind::App).cloned() else { return };
        self.dismiss_power();
        if action == "admin" && self.win.get_can_admin() {
            self.act(How::Admin);
        } else if action == "location" {
            let Some(path) = self.core.app_path(&found.key) else { return };
            self.run_action(move |core| core.doer.run(&crate::act::Deed::ShowInFolder(path)));
        } else if action == "pin" {
            let apps = self.core.all_apps();
            if let Err(e) = self.pins.flip(&self.core.config.folder, &apps.rows, &found.key) {
                self.say(e);
                return;
            }
            self.shown = None;
            self.look_again();
        } else if action == "new" {
            let deed = match found.does {
                Does::Switch(_, id) => crate::act::Deed::App(id),
                Does::Deed(deed) => deed,
                _ => return,
            };
            self.run_action(move |core| core.doer.run(&deed));
        }
    }

    fn command(&mut self, command: &str) {
        match command {
            "tab" | "backtab" => {
                let by = if command == "tab" { 1 } else { -1 };
                if self.power.is_some() {
                    self.step(by, false);
                } else {
                    let count = if self.win.get_app_detail() { 7 + self.recent_files.len() as i32 } else { 3 };
                    let mut next = (self.win.get_key_target() + by).rem_euclid(count);
                    while (next == 5 && !self.win.get_can_admin()) || (next == 6 && !self.win.get_can_locate()) {
                        next = (next + by).rem_euclid(count);
                    }
                    self.win.set_key_target(next);
                }
            }
            "left" | "right" if self.chosen < self.pin_count && self.power.is_none() => {
                self.step(if command == "left" { -1 } else { 1 }, false);
            }
            "left" | "right" => {}
            "admin" => self.act(How::Admin),
            "show" => self.act(How::ShowInFolder),
            "path" => self.act(How::CopyPath),
            "run" if self.power.is_none() => match self.win.get_key_target() {
                1 => self.toggle_apps(),
                2 => self.toggle_power(),
                3 if self.win.get_app_detail() => self.app_action("new"),
                4 if self.win.get_app_detail() => self.app_action("pin"),
                5 if self.win.get_app_detail() => self.app_action("admin"),
                6 if self.win.get_app_detail() => self.app_action("location"),
                target if target >= 7 && self.win.get_app_detail() => self.open_recent((target - 7) as usize),
                _ => self.act(How::Enter),
            },
            "run" => {
                if let Some(choice) = self.power { self.choose_power(choice); }
            }
            _ => {}
        }
    }

    fn open_recent(&mut self, i: usize) {
        self.dismiss_power();
        if let Some(path) = self.recent_files.get(i).cloned() {
            self.run_action(move |core| core.open_recent(path));
        }
    }

    fn move_from_field(&mut self, by: i32, pages: bool) {
        self.held = None;
        if self.power.is_none() && self.chosen < self.pin_count && !pages {
            let target = self.chosen.saturating_add_signed((by * 4) as isize);
            self.choose(if target >= self.pin_count && self.results.rows.len() > self.pin_count { self.pin_count } else { target.min(self.pin_count - 1) });
        } else if by < 0 && self.power.is_none() && self.chosen == self.pin_count && self.pin_count > 0 && !pages {
            self.choose(self.pin_count.saturating_sub(4));
        } else {
            self.step(by, pages);
        }
    }

    /// Where a click on a power result would land, counting from the first visible row.
    fn power_slot(&self) -> Option<usize> {
        self.results.rows.iter().skip(self.win.get_from() as usize).take(self.rows.row_count())
            .position(|r| matches!(r.does, Does::Power(_)))
    }

    /// A refresh mustn't move an app button to another app or put a power command under Enter.
    pub fn look_again(&mut self) {
        let was = self.current().map(what);
        let had = self.current().map(what);
        let slot = self.power_slot();
        self.search();
        let rows = &self.results.rows;
        let at = self.chosen.min(rows.len().saturating_sub(1));
        let power = rows.get(at).is_some_and(|r| matches!(r.does, Does::Power(_)));
        if self.chosen > 0 || self.win.get_key_target() >= 3 || power {
            if let Some(same) = was.and_then(|w| rows.iter().position(|r| what(r) == w)) {
                self.chosen = same;
            } else {
                self.win.set_key_target(0);
                self.chosen = match (power, at) {
                    (true, 0) => 1, // At least the web row follows a power result.
                    (true, _) => at - 1,
                    _ => at,
                };
            }
        }
        if self.current().map(what) != had { self.swapped = Some(Instant::now()); }
        self.update();
        // The mouse may already be on its way to what used to be here.
        if self.power_slot().is_some_and(|now| Some(now) != slot) {
            self.power_moved = Some(Instant::now());
        }
    }

    /// While names are being read the list keeps growing, so look again now and then, and once more at the end.
    fn watch_reading(&mut self) {
        let tell = || {
            let _ = slint::invoke_from_event_loop(|| {
                with(|ui| {
                    ui.look_again();
                    ui.watch_reading();
                })
            });
        };
        let shared = &self.core.watch.shared;
        *shared.changed.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(tell));
        if shared.reading() {
            self.again.start(TimerMode::Repeated, Duration::from_millis(500), || with(Ui::look_again));
        } else {
            self.again.stop();
        }
    }

    pub fn current(&self) -> Option<&Found> {
        self.results.rows.get(self.chosen)
    }

    pub fn step(&mut self, by: i32, pages: bool) {
        if let Some(i) = self.power {
            if self.confirm.is_none() {
                self.power = Some(i.saturating_add_signed(by as isize).min(Power::ALL.len() - 1));
                self.show_power();
            }
            return;
        }
        self.held = None;
        let by = if pages { by * self.shape.fits(self.trouble_tall()) as i32 } else { by };
        self.choose((self.chosen as i32 + by).max(0) as usize);
    }

    fn pick(&mut self, i: usize) {
        self.held = Some(self.win.get_from() as usize);
        self.choose(i);
    }

    fn choose(&mut self, i: usize) {
        self.dismiss_power();
        self.chosen = i.min(self.results.rows.len().saturating_sub(1));
        self.win.set_key_target(0);
        self.update();
    }

    fn trouble_tall(&self) -> f32 {
        if self.trouble.is_empty() { 0.0 }
        // A page is drawn in the other program, so this one can't measure the line. Two lines is the most it takes.
        else if W::EMBEDDED { 3.9 * self.shape.rem }
        else { self.win.get_trouble_tall() }
    }

    /// Say what went wrong. For tests too.
    pub fn say(&mut self, trouble: String) {
        self.trouble = trouble;
        self.busy = false;
        self.look_again();
    }

    /// Put everything on the window. The height comes from the results, not from which row is chosen, so nothing
    /// jumps as he arrows through.
    pub fn update(&mut self) {
        let (win, rem) = (&self.win, self.shape.rem);
        win.set_trouble(self.trouble.as_str().into());
        win.set_reading(self.core.watch.shared.reading());
        let taken = self.trouble_tall();
        let rows = &self.results.rows;
        let typed = self.typed();
        let home = typed.trim().is_empty() && !self.all_apps;
        win.set_home(home);
        win.set_all_apps(self.all_apps);
        let pin_height = if home { if self.pin_count > 4 { 9.5 } else { 6.1 } } else { 0.0 };
        let header_extra = if home { 1.4 } else { 0.0 };
        let fits = self.shape.fits(taken + rem * (pin_height + header_extra + 3.2));
        let from = self.held.filter(|h| (*h..*h + fits).contains(&self.chosen)).unwrap_or((self.chosen + 1).saturating_sub(fits));
        let from = self.pin_count.max(from.min(rows.len().saturating_sub(fits)));
        let showing = &rows[from..rows.len().min(from + fits)];
        let left = self.results.count.saturating_sub(showing.len() + self.pin_count);
        let web = rows.first().is_some_and(|r| r.kind == Kind::Web);
        let note = if web {
            let reading = if self.core.watch.shared.reading() { " It's still reading file names, so there may be more in a moment." } else { "" };
            format!("No app, setting, or file has that name. It looks in {}, and it doesn't look inside files.{reading}", self.core.looked_in())
        } else if home && rows.len() == self.pin_count {
            "Nothing recent yet".into()
        } else {
            String::new()
        };
        win.set_note(note.as_str().into());
        win.set_from(from as i32);
        win.set_chosen(self.chosen as i32);
        win.set_count(rows.len() as i32);
        win.set_left(left as i32);

        let px = (1.6 * rem * self.shape.scale()).round() as u32;
        let mut wanted = Vec::new();
        let pinned: Vec<_> = rows.iter().take(self.pin_count).map(|f| row(f, "", px, |app| {
            let picture = self.core.icon(app, px);
            if picture.is_none() { wanted.push((app.to_owned(), px)); }
            picture
        })).collect();
        if home {
            refill(&self.pinned_rows, pinned);
            let memory = self.core.host.memory().unwrap_or_default();
            win.set_memory_total(memory.in_use.into());
            win.set_memory(memory_rows(&memory.apps));
        }
        let shown: Vec<_> = showing.iter().map(|f| row(f, &typed, px, |app| {
            let picture = self.core.icon(app, px);
            if picture.is_none() { wanted.push((app.to_owned(), px)); }
            picture
        })).collect();
        refill(&self.rows, shown);

        let mut tall = HEADER + 4.6 + showing.len() as f32 * LINE + if left > 0 { 1.8 } else { 0.0 } + if web { 5.0 } else { 0.0 };
        if home || self.all_apps {
            tall = self.shape.most / rem;
        }
        if rows.iter().any(|r| r.kind == Kind::App) {
            tall = tall.max(29.0);
        } else if rows.iter().any(Found::seen) {
            tall = tall.max(25.0);
        }
        let tall = (tall * rem).min(self.shape.most) + taken;
        let tall = tall.min(self.shape.room).ceil();
        win.resize(LogicalSize::new(self.shape.wide, tall));

        self.describe(tall);
        for w in wanted {
            self.want_icon(w);
        }
    }

    fn want_icon(&mut self, w: (String, u32)) {
        if self.waiting.contains(&w) {
            return;
        }
        self.waiting.push(w.clone());
        if let Some([icons, _]) = &self.fetch {
            let _ = icons.send(Fetch::Icon(w.0, w.1));
        } else if self.core.fetch_icon(&w.0, w.1).is_some() {
            self.draw_icon(&w.0, w.1);
        }
    }

    fn draw_icon(&mut self, app: &str, px: u32) {
        let Some(picture) = self.core.icon(app, px) else { return };
        let from = self.win.get_from() as usize;
        for i in 0..self.pin_count {
            if self.results.rows.get(i).and_then(|f| f.icon.cache_key()) == Some(app)
                && let Some(mut row) = self.pinned_rows.row_data(i)
            {
                row.picture = image(&picture);
                row.has_picture = true;
                self.pinned_rows.set_row_data(i, row);
            }
        }
        for i in 0..self.rows.row_count() {
            let found = self.results.rows.get(from + i);
            if found.and_then(|f| f.icon.cache_key()) == Some(app)
                && let Some(mut row) = self.rows.row_data(i)
            {
                row.picture = image(&picture);
                row.has_picture = true;
                self.rows.set_row_data(i, row);
            }
        }
        if self.win.get_app_detail() && self.current().is_some_and(|f| matches!(&f.icon, Icon::App(a) if a == app)) {
            self.win.set_app_icon(image(&picture));
        }
    }

    /// What's beside the list. The facts are known already; the rest comes a moment later.
    fn describe(&mut self, tall: f32) {
        let current = self.current().filter(|c| !self.win.get_home() && (c.seen() || c.kind == Kind::App)).cloned();
        let win = &self.win;
        win.set_two(current.is_some());
        win.set_app_detail(current.as_ref().is_some_and(|c| c.kind == Kind::App));
        let key = current.as_ref().map(what);
        if key == self.shown {
            // It can have been pinned, opened, or closed from somewhere else since.
            if let Some(c) = current.filter(|c| c.kind == Kind::App) { self.app_facts(&c.key); }
            return;
        }
        self.shown = key;
        self.asked += 1;
        if let Some(page) = &self.page { page.selection.store(self.asked, Relaxed); }
        self.recent_files.clear();
        win.set_app_files(ModelRc::default());
        win.set_text(SharedString::new());
        win.set_picture(Image::default());
        win.set_kids(ModelRc::default());
        win.set_more_kids(0);
        win.set_uses(ModelRc::default());
        win.set_in_use(SharedString::new());
        let Some(c) = current else { return };
        if c.kind == Kind::App {
            let path = self.core.app_path(&c.key);
            // Packaged entries have a package!app id and may not support elevation.
            win.set_can_admin(!c.key.contains('!') && path.as_deref().is_some_and(crate::core::executable));
            win.set_can_locate(path.is_some());
            win.set_name(said(&c.name));
            self.app_facts(&c.key);
            let px = (self.shape.rem * self.shape.scale() * 3.6).round() as u32;
            let picture = if let Icon::Basic(basic) = c.icon { basic_icon(basic, px) } else {
                self.rows.row_data(self.chosen.saturating_sub(win.get_from() as usize)).map(|r| r.picture).unwrap_or_default()
            };
            win.set_app_icon(picture);
            if let Some(id) = c.key.strip_prefix("app:").filter(|id| *id != "recycle-bin") {
                if let Some([_, previews]) = &self.fetch {
                    let _ = previews.send(Fetch::Recent(self.asked, id.into()));
                } else {
                    self.show_recent(self.asked, self.core.doer.recent_files(id));
                }
            }
            return;
        }
        win.set_is_file(!c.memory);
        win.set_name(said(&c.name));
        win.set_verb(c.verb.as_str().into());
        win.set_place(c.place.as_str().into());
        win.set_changed(if c.memory { String::new() } else { day(c.when) }.into());
        if c.memory {
            let m = self.core.host.memory().unwrap_or_default();
            win.set_uses(memory_rows(&m.apps));
            win.set_in_use(m.in_use.into());
            return;
        }
        let Some(path) = c.path().map(PathBuf::from) else { return };
        let size = [self.shape.wide / 2.4, tall - HEADER * self.shape.rem].map(|v| (v * self.shape.scale()) as u32);
        if let Some([_, previews]) = &self.fetch {
            let _ = previews.send(Fetch::Preview(self.asked, path, size));
        } else {
            let [w, h] = size;
            self.show_preview(self.asked, preview::of(&path, w, h));
        }
    }

    /// What can change about an app while it stays chosen.
    fn app_facts(&self, key: &str) {
        let pinned = self.pins.keys(&self.core.all_apps().rows).iter().any(|k| k == key);
        self.win.set_app_pin(if pinned { "Unpin from Start" } else { "Pin to Start" }.into());
        let state = match self.core.window_count(key) {
            0 => "Closed".into(),
            1 => "Open, 1 window".into(),
            n => format!("Open, {n} windows"),
        };
        self.win.set_app_state(state.into());
    }

    fn show_recent(&mut self, number: u64, files: Vec<PathBuf>) {
        if number != self.asked { return; }
        let rows: Vec<_> = files.iter().map(|path| RecentFile {
            name: said(&path.file_name().unwrap_or_default().to_string_lossy()),
            when: day(self.core.last_used(path).min(u32::MAX as u64) as u32).into(),
        }).collect();
        self.recent_files = files;
        self.win.set_app_files(ModelRc::new(VecModel::from(rows)));
    }

    fn show_preview(&mut self, number: u64, p: Preview) {
        if number != self.asked {
            return; // he has moved on
        }
        let win = &self.win;
        if p.gone {
            return win.set_changed("It isn't there any more".into());
        }
        win.set_changed(day(p.when).into());
        win.set_text(p.text.as_str().into());
        if let Some(picture) = &p.picture {
            win.set_picture(image(picture));
        }
        win.set_more_kids(p.more as i32);
        let kids: Vec<Kid> = p.inside.iter().map(|(name, dir)| Kid { name: said(name), dir: *dir }).collect();
        win.set_kids(ModelRc::new(VecModel::from(kids)));
    }

    /// Do it away from the window's thread, because starting an app can take a while. It closes when that worked.
    pub fn act(&mut self, how: How) {
        // Only the confirmation button or a fresh Enter can confirm, never a second click on the result.
        if self.power.is_some() { return; }
        let Some(row) = self.current().cloned() else { return };
        if self.busy || (matches!(how, How::ShowInFolder | How::CopyPath) && row.path().is_none()) {
            return;
        }
        if (row.kind == Kind::Web || matches!(row.does, Does::Power(_)))
            && self.power_moved.is_some_and(|t| t.elapsed() < stage::SECOND_PRESS)
        {
            return;
        }
        if let Does::Power(action) = row.does {
            if how == How::Enter && let Some(i) = Power::ALL.iter().position(|&p| p == action) {
                self.choose_power(i);
            }
            return;
        }
        let typed = self.typed();
        self.run_action(move |core| core.pick(&typed, &row, how));
    }

    fn run_action(&mut self, job: impl FnOnce(&Core) -> Result<(), String> + Send + 'static) {
        if self.busy { return; }
        // A shell action can wait on a Windows question for as long as it
        // takes to answer it. Let the page draw before asking Windows.
        if self.page.is_some() {
            self.busy = true;
            self.after_reply = Some(Box::new(job));
            return;
        }
        // Without the helpers there's no window to keep quick, only a test.
        if self.fetch.is_none() {
            match job(&self.core) {
                Ok(()) => self.finished = true,
                Err(e) => self.say(e),
            }
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let pressed = self.pressed;
        let work = move || {
            let result = job(&core);
            let _ = slint::invoke_from_event_loop(move || {
                // It may have been closed, and even opened again, in the meantime.
                let mut worked = false;
                with(|ui| {
                    if ui.pressed == pressed {
                        match result {
                            Ok(()) => worked = true,
                            Err(e) => ui.say(e),
                        }
                    }
                });
                if worked {
                    close();
                }
            });
        };
        if let Err(e) = std::thread::Builder::new().name("search-do".into()).spawn(work) {
            self.say(format!("That didn't work: {e}."));
        }
    }
}

/// The commands behind the visible rows, including pins above the scrolled list.
#[derive(Default)]
pub struct Targets {
    rows: HashMap<usize, Does>,
    selected: Option<Does>,
    recent: Vec<PathBuf>,
    pin: SharedString,
}

/// A page owns its selection and the exact results that were drawn. Work
/// happens on its own thread. There is no popup to close after a command.
impl Ui<Page> {
    pub fn move_rows(&mut self, by: i32, pages: bool) {
        if self.pin_count == 0 || pages || self.power.is_some() {
            return self.move_from_field(by, pages);
        }
        // Cross the grid in four-column jumps, then move one row per key.
        let mut at = self.chosen;
        for _ in 0..by.unsigned_abs() {
            let next = if at < self.pin_count {
                at.saturating_add_signed(4 * by.signum() as isize).min(self.pin_count)
            } else if at == self.pin_count && by < 0 {
                at.saturating_sub(4)
            } else {
                at.saturating_add_signed(by.signum() as isize)
            };
            if at == next { break; }
            at = next;
        }
        self.held = None;
        self.choose(at);
    }

    pub fn targets(&self) -> Targets {
        let from = self.win.get_from() as usize;
        let slots = (0..self.pin_count).chain(from..from + self.rows.row_count());
        Targets {
            rows: slots.map(|i| (i, self.results.rows[i].does.clone())).collect(),
            selected: self.current().map(|f| f.does.clone()),
            recent: self.recent_files.clone(),
            pin: self.win.app_pin.borrow().clone(),
        }
    }

    pub fn page_input(&mut self, seen: &mut Targets, action: &str, arg: &str, mut n: usize) {
        // Keyboard commands follow edits and arrows in order, just as in
        // the shortcut window. Pointer commands refer to the painted rows.
        if matches!(action, "pick" | "do" | "app-action" | "recent-action") {
            if action == "pick" {
                // UI Automation selects and opens in the same event.
                seen.selected = seen.rows.get(&n).cloned();
            }
            let gone = "The list changed. Choose the item again.";
            let Some(target) = &seen.selected else { return self.say(gone.into()) };
            let Some(at) = self.results.rows.iter().position(|r| r.does == *target)
                .or_else(|| self.results.rows.iter().position(|r| same_app(r, target))) else { return self.say(gone.into()) };
            if action == "pick" { n = at; }
            else if self.chosen != at { self.pick(at); }
            if action == "recent-action" {
                let Some(at) = seen.recent.get(n).and_then(|file| self.recent_files.iter().position(|p| p == file))
                    else { return self.say(gone.into()) };
                n = at;
            }
            if action == "app-action" && arg == "pin" && *self.win.app_pin.borrow() != seen.pin {
                return self.say(gone.into());
            }
        }
        self.input(action, arg, n);
    }

    pub fn embedded(core: Arc<Core>, shape: Shape, notify: fn()) -> Self {
        let results = core.recent();
        let mut ui = Self::build(Page::default(), core, shape, results);
        let (fetch, page) = page_fetchers(&ui.core, notify);
        ui.fetch = Some(fetch);
        ui.page = Some(page);
        ui.update();
        ui
    }

    pub fn layout(&mut self, shape: Shape) {
        if shape != self.shape {
            self.shape = shape;
            // The existing preview scales with the pane. Don't restart a
            // thumbnail handler on every pixel of a window resize.
            self.update();
        }
    }

    pub fn after_reply(&mut self, refresh: fn()) {
        // Nothing says when a program opens or closes a window. Look again when the page is refreshed, away from the
        // reply, and ask for another one only when something changed.
        if let Some(page) = &mut self.page
            && std::mem::take(&mut page.look)
        {
            page.looked = Some(Instant::now());
            let core = self.core.clone();
            let _ = std::thread::Builder::new().name("page windows".into()).spawn(move || {
                let _com = Com::new();
                let was = core.items().open_counts.clone();
                core.look_at_windows();
                if core.items().open_counts != was { refresh(); }
            });
        }
        let Some(job) = self.after_reply.take() else { return };
        let (tx, rx) = channel();
        self.result = Some(rx);
        let core = self.core.clone();
        let launch = move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _com = Com::new();
                job(&core)
            })).unwrap_or_else(|_| Err("That action couldn't finish. Try again.".into()));
            if tx.send(result).is_ok() { refresh(); }
        };
        if let Err(e) = std::thread::Builder::new().name("page action".into()).spawn(launch) {
            self.result = None;
            self.say(format!("That didn't work: {e}."));
            refresh();
        }
    }

    pub fn input(&mut self, action: &str, arg: &str, n: usize) {
        while let Some(detail) = self.page.as_ref().and_then(|page| page.ready.try_recv().ok()) {
            match detail {
                Detail::Icon(app, px) if px == (1.6 * self.shape.rem * self.shape.scale()).round() as u32 => self.draw_icon(&app, px),
                Detail::Icon(..) => {}
                Detail::Recent(n, files) => self.show_recent(n, files),
                Detail::Preview(n, preview) => self.show_preview(n, preview),
            }
        }
        if let Some(rx) = &self.result && let Ok(result) = rx.try_recv() {
            self.result = None;
            self.busy = false;
            self.trouble = result.err().unwrap_or_default();
        }
        self.finished = false;
        match action {
            "edit" => self.type_in(arg),
            "refresh" => {
                self.pins = Pins::read(&self.core.config.folder);
                if let Some(page) = &mut self.page {
                    page.look = page.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
                }
                self.look_again();
            }
            "up" | "down" => self.move_from_field(if action == "up" { -1 } else { 1 }, n != 0),
            "pick" if n < self.results.rows.len() => self.pick(n),
            "escape" => { if !self.back() { self.type_in(""); } }
            "apps" => self.toggle_apps(),
            "power" => self.toggle_power(),
            "power-action" if self.power.is_some() => self.choose_power(n),
            "app-action" => self.app_action(arg),
            "recent-action" => self.open_recent(n),
            "key" => self.command(arg),
            "do" => match arg {
                "show" => self.act(How::ShowInFolder),
                "path" => self.act(How::CopyPath),
                "run" => self.act(How::Enter),
                _ => {}
            },
            _ => {}
        }
    }
}

/// New rows in the same list. `set_vec` makes every button again, so one that was being pressed as an icon came in lost the
/// click.
fn refill<T: Clone + 'static>(list: &VecModel<T>, rows: Vec<T>) {
    while list.row_count() > rows.len() {
        list.remove(list.row_count() - 1);
    }
    for (i, row) in rows.into_iter().enumerate() {
        if i < list.row_count() { list.set_row_data(i, row) } else { list.push(row) }
    }
}

fn memory_rows(apps: &[(String, u32)]) -> ModelRc<Use> {
    let most = apps.first().map_or(1, |a| a.1).max(1) as f32;
    let rows: Vec<_> = apps.iter().take(8).map(|(n, mb)| Use { name: n.into(), amount: amount(*mb).into(), share: *mb as f32 / most }).collect();
    ModelRc::new(VecModel::from(rows))
}

/// An app's row changes from Open to Switch to, and back, as the app opens and closes. It's still the row he chose.
fn same_app(row: &Found, target: &Does) -> bool {
    let id = |does: &Does| match does {
        Does::Switch(_, id) | Does::Deed(crate::act::Deed::App(id)) => Some(id.clone()),
        _ => None,
    };
    row.kind == Kind::App && id(target).is_some_and(|target| id(&row.does) == Some(target))
}

/// Something that stays the same for a row when the list is made again.
fn what(f: &Found) -> String {
    if let Does::Deed(crate::act::Deed::SwitchTo(id)) = f.does {
        return format!("window:{id}");
    }
    if f.key.is_empty() { format!("{:?}:{}", f.kind, f.name) } else { f.key.clone() }
}

/// The same for the page, which matches two presses by it. An app's word changes by itself, from Open to Switch to. For
/// anything else, a new word means a press would do something new, so it's a new row.
fn row_id(f: &Found) -> i32 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    what(f).hash(&mut h);
    if f.kind != Kind::App { f.verb.hash(&mut h); }
    h.finish() as i32
}

fn row(f: &Found, typed: &str, px: u32, icon: impl FnOnce(&str) -> Option<Arc<Picture>>) -> Row {
    let rtl = right_to_left(&f.name);
    // A name that runs right to left can't be cut in three without the parts changing places.
    let mark = if matches!(f.kind, Kind::Sum | Kind::Web) || rtl { None } else { score::mark(&f.name, typed) };
    let (before, hit, after) = match mark {
        Some(m) => (&f.name[..m.start], &f.name[m.clone()], &f.name[m.end..]),
        None => (&f.name[..], "", ""),
    };
    let (shape, colour, picture) = match &f.icon {
        Icon::Shape(s, c) => (*s, *c, None),
        Icon::App(a) => (icons::shape("app-window"), None, icon(a).as_deref().map(image)),
        Icon::Basic(basic) => ("", None, Some(basic_icon(*basic, px))),
        Icon::FileType(key, basic) => ("", None, Some(icon(key).as_deref().map(image).unwrap_or_else(|| basic_icon(*basic, px)))),
    };
    let colour = colour.map_or_else(|| rocker_theme::now().colours.ink, |[r, g, b]| rocker_theme::Rgb(r, g, b));
    let colour = slint::Color::from_rgb_u8(colour.0, colour.1, colour.2);
    Row {
        before: if rtl { said(&f.name) } else { before.into() },
        hit: hit.into(),
        after: after.into(),
        name: said(&f.name),
        near: f.near.as_str().into(),
        verb: f.verb.as_str().into(),
        shape: shape.into(),
        colour,
        has_picture: picture.is_some(),
        picture: picture.unwrap_or_default(),
        seen: f.seen(),
        when: if f.when == 0 { SharedString::new() } else { day(f.when).into() },
        id: row_id(f),
    }
}

fn basic_icon(basic: Basic, px: u32) -> Image {
    let look = rocker_theme::now();
    BASIC_ICONS.with(|icons| {
        let mut icons = icons.borrow_mut();
        icons.entry((basic, Basic::colours(&look), px)).or_insert_with(|| {
            let icon = basic.icon(&look, px);
            Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&icon.rgba, px, px))
        }).clone()
    })
}

/// A name with letters that run right to left, laid out the way File Explorer does it, with its ending on the right.
/// Otherwise the ending lands in the middle, and something else can pass for it.
pub(crate) fn said(name: &str) -> SharedString {
    if right_to_left(name) { format!("\u{200E}{name}").into() } else { name.into() }
}

/// Hebrew, Arabic, and the others written that way.
fn right_to_left(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x590..=0x8FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF))
}

pub fn image(p: &Picture) -> Image {
    Image::from_rgba8_premultiplied(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&p.pixels, p.wide, p.tall))
}

fn amount(mb: u32) -> String {
    if mb >= 1000 { format!("{:.1} GB", mb as f32 / 1024.0) } else { format!("{mb} MB") }
}

/// "26 Dec, 01:47", and the year when it isn't this one.
pub fn day(when: u32) -> String {
    if when == 0 {
        return String::new();
    }
    let ticks = (when as u64 + 11_644_473_600) * 10_000_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let now = unsafe {
        if FileTimeToSystemTime(&file, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).is_err() {
            return String::new();
        }
        GetLocalTime()
    };
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(here.wMonth.clamp(1, 12) - 1) as usize];
    let year = if here.wYear == now.wYear { String::new() } else { format!(" {}", here.wYear) };
    format!("{} {month}{year}, {:02}:{:02}", here.wDay, here.wHour, here.wMinute)
}
