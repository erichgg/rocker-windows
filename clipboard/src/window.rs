//! The window: what's in it, which row is chosen, and what each key does. Its look is in ui/clipboard.slint, and the
//! thread it's on and where it goes are the search window's.
//!
//! It's made when the shortcut is pressed and dropped when it closes, and so is everything read from the disk for it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use desk_search::stage::{self, HEADER, LINE, Screen, Shape};
use slint::{Color, ComponentHandle, Image, LogicalSize, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, VecModel};

use crate::Core;
use crate::find::{self, Item, Look};
use crate::keep::Said;
use crate::picture::{self, Picture};
use crate::store::{Kind, Part, State};

mod made {
    slint::include_modules!();
}
pub use made::{ClipWindow, ClipRow as Row, T};

/// Two presses closer together than this are one press that bounced, not open and close.
const BOUNCE: Duration = Duration::from_millis(300);
/// The mockup's size, in text sizes, and the line along the bottom.
pub const WIDE: f32 = 62.0;
pub const TALL: f32 = 29.0;
const FOOT: f32 = 2.7;

/// The last times, in microseconds, for measuring: from the shortcut to the window being drawn, and from a key to
/// its results being drawn.
pub static OPENED: AtomicU64 = AtomicU64::new(0);
pub static TYPED: AtomicU64 = AtomicU64::new(0);

type Fetch = (u64, Box<dyn FnOnce() -> Option<Vec<u8>> + Send>);

desk_search::picker_view! {
    ClipWindow,
    typed: SharedString, set_typed, get_typed;
    rows: ModelRc<Row>, set_rows;
    from: i32, set_from, get_from;
    chosen: i32, set_chosen;
    count: i32, set_count;
    found: SharedString, set_found;
    note: SharedString, set_note;
    trouble: SharedString, set_trouble;
    foot: SharedString, set_foot;
    copied: i32, set_copied, get_copied;
    offer: bool, set_offer;
    on: bool, set_on;
    retry_off: bool, set_retry_off;
    manage: bool, set_manage;
    any: bool, set_any;
    text: SharedString, set_text;
    is_colour: bool, set_is_colour;
    colour: Color, set_colour;
    picture: Image, set_picture;
    picture_wide: f32, set_picture_wide;
    about: SharedString, set_about;
    pinned: bool, set_pinned;
    keep: i32, set_keep;
    all: i32, set_all;
    loose: i32, set_loose;
}

pub struct Ui<W = ClipWindow> {
    pub win: W,
    core: Arc<Core>,
    shape: Shape,
    // With no search, only the page in sight has been unlocked.
    index: Vec<(u64, State)>,
    offset: usize,
    items: Vec<Item>,
    /// Which of the items are in the list, in order.
    found: Vec<usize>,
    rows: Rc<VecModel<Row>>,
    chosen: usize,
    /// What's beside the list, and a number that goes up with each picture asked for.
    shown: Option<u64>,
    asked: u64,
    trouble: String,
    firefox: u32,
    said: Said,
    /// The window he was in.
    pub back_to: isize,
    /// When the shortcut that opened it was pressed.
    pressed: Option<Instant>,
    turned_on: Option<Instant>,
    /// The first copy in sight at his last click. It stays, so a double-click lands on one copy.
    held: Option<usize>,
    busy: bool,
    fetch: Option<Sender<Fetch>>,
    /// It's done, and closes as soon as it can.
    pub finished: bool,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static PRESSED: Cell<Option<Instant>> = const { Cell::new(None) };
    static CLOCK: Cell<Option<(Instant, &'static AtomicU64)>> = const { Cell::new(None) };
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

/// Open it, or close it when it's open. `back_to` is the window he's in now.
pub fn toggle(core: &Arc<Core>, back_to: isize) {
    let (theirs, now) = (core.clone(), Instant::now());
    let went = stage::run(move || {
        if PRESSED.replace(Some(now)).is_some_and(|was| now.duration_since(was) < BOUNCE) {
            return;
        }
        if UI.with(|ui| ui.borrow().is_some()) { close() } else { open(theirs, now, back_to) }
    });
    if let Err(e) = went {
        core.host.log(&format!("clipboard: FAILED to open the window: {e}"));
    }
}

/// Close it and wait until it's gone. For when the whole program ends.
pub fn close_and_wait() {
    let (done, wait) = channel();
    let job = move || {
        close();
        let _ = done.send(());
    };
    if stage::run(job).is_ok() {
        let _ = wait.recv_timeout(Duration::from_secs(3));
    }
}

fn open(core: Arc<Core>, pressed: Instant, back_to: isize) {
    let shape = Shape::new(Screen::here(), WIDE, TALL);
    let mut ui = match Ui::new(core.clone(), shape, || stage::place_next(shape.place(), shape.pixels(tall(&shape, 0.0)))) {
        Ok(ui) => ui,
        Err(e) => return core.host.log(&format!("clipboard: FAILED to make the window: {e}")),
    };
    (ui.back_to, ui.pressed) = (back_to, Some(pressed));
    ui.fetch = Some(fetcher());
    ui.update();
    // Only this one: the last thing a closed window hears is that it lost the keyboard, and the next may be open by then.
    let lost = move || {
        let mut mine = false;
        with(|ui| mine = ui.pressed == Some(pressed));
        if mine {
            close();
        }
    };
    stage::listen(ui.win.window(), lost, drawn);
    CLOCK.set(Some((pressed, &OPENED)));
    let shown = ui.win.show();
    let weak = ui.win.as_weak();
    put(ui);
    if let Err(e) = shown {
        core.host.log(&format!("clipboard: FAILED to show the window: {e}"));
        return close();
    }
    if let Some(w) = weak.upgrade() {
        w.invoke_start();
        let host = core.host.clone();
        stage::keyboard_to(&w, move |why| host.log(&format!("clipboard: FAILED to take the keyboard, so he has to click the window first: {why}")));
    }
}

/// It's about to be drawn, so stop the clock just after.
fn drawn() {
    if let Some((since, clock)) = CLOCK.take() {
        Timer::single_shot(Duration::ZERO, move || clock.store(since.elapsed().as_micros() as u64, Relaxed));
    }
}

// Don't start a window thread just to deliver this. If the selected row
// disappeared, close rather than putting a different copy under Enter.
pub(crate) fn erased() {
    let _ = slint::invoke_from_event_loop(|| {
        let mut lost = false;
        with(|ui| {
            let selected = ui.current().map(|i| i.id);
            ui.look_again(selected);
            lost = selected.is_some() && selected != ui.current().map(|i| i.id);
        });
        if lost { close(); }
    });
}

pub fn close() {
    let Some(ui) = UI.with(|ui| ui.try_borrow_mut().ok().and_then(|mut ui| ui.take())) else { return };
    let _ = ui.win.hide();
    // This may be one of its own callbacks, so it's only dropped once that's over.
    Timer::single_shot(Duration::ZERO, move || {
        drop(ui);
        stage::give_back();
    });
}

/// Reads small pictures until the window closes. Only the last one matters when he's arrowing through quickly.
fn fetcher() -> Sender<Fetch> {
    let (asks, inbox) = channel::<Fetch>();
    let work = move || {
        while let Ok(first) = inbox.recv() {
            let (number, read) = inbox.try_iter().last().unwrap_or(first);
            let picture = read().and_then(|b| picture::from_png(&b));
            let _ = slint::invoke_from_event_loop(move || with(|ui| ui.show_picture(number, picture)));
        }
    };
    let _ = std::thread::Builder::new().name("clipboard-fetch".into()).spawn(work);
    asks
}

/// The whole height: the mockup's, or whatever this screen has room for.
fn tall(shape: &Shape, trouble: f32) -> f32 {
    ((TALL * shape.rem).min(shape.most) + trouble).min(shape.room).floor()
}

impl Ui {
    /// `before` is called just before the window is made.
    pub fn new(core: Arc<Core>, shape: Shape, before: impl FnOnce()) -> Result<Ui, slint::PlatformError> {
        before();
        let win = ClipWindow::new()?;
        rocker_theme::wear!(win, T);
        desk_search::stage::follow_theme(&win);
        win.global::<T>().set_rem(shape.rem);
        win.on_edited(|| {
            CLOCK.set(Some((Instant::now(), &TYPED)));
            with(Ui::edited);
        });
        win.on_move(|by, pages| with(|ui| ui.step(by, pages)));
        win.on_pick(|i| with(|ui| ui.pick(i as usize)));
        win.on_do(|what| match what.as_str() {
            "paste" => with(Ui::paste),
            "plain" => with(|ui| ui.paste_as(true)),
            "pin" => with(Ui::pin),
            "forget" => with(Ui::forget),
            _ => {}
        });
        win.on_keep_firefox(|| with(Ui::keep_firefox));
        win.on_turn(|on| with(|ui| ui.turn(on)));
        win.on_keep_for(|days| with(|ui| ui.keep_for(days as u32)));
        win.on_clear(|all| with(|ui| ui.clear(all)));
        win.on_escape(|| {
            let mut empty = false;
            with(|ui| empty = !ui.back_out());
            if empty {
                with(|ui| ui.finished = true);
                close();
            }
        });
        Ok(Self::build(win, core, shape))
    }
}

impl<W: View> Ui<W> {
    fn build(win: W, core: Arc<Core>, shape: Shape) -> Self {
        let (index, mut trouble) = match core.keeper.index() {
            Ok(all) => (all, String::new()),
            Err(e) => (Vec::new(), format!("Rocker can't open what it kept: {e}")),
        };
        let said = core.keeper.said();
        if trouble.is_empty() {
            trouble = core.keeper.news();
        }
        let rows = Rc::new(VecModel::default());
        win.set_rows(ModelRc::from(rows.clone()));
        let mut ui = Ui {
            firefox: core.keeper.firefox(),
            win,
            core,
            shape,
            index,
            offset: 0,
            items: Vec::new(),
            found: Vec::new(),
            rows,
            chosen: 0,
            shown: None,
            asked: 0,
            trouble,
            said,
            back_to: 0,
            pressed: None,
            turned_on: None,
            held: None,
            busy: false,
            fetch: None,
            finished: false,
        };
        ui.search();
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
        self.trouble.clear();
        self.chosen = 0;
        self.search();
        self.update();
    }

    /// Escape clears what he typed first. False when there was nothing to clear.
    fn back_out(&mut self) -> bool {
        if self.typed().is_empty() && self.trouble.is_empty() {
            return false;
        }
        self.type_in("");
        true
    }

    fn search(&mut self) {
        let typed = self.typed();
        self.offset = 0;
        if typed.trim().is_empty() {
            self.index.sort_unstable_by_key(|&(id, s)| std::cmp::Reverse((s.pinned, s.when, id)));
            self.items.clear();
            self.found = (0..self.index.len()).collect();
        } else {
            // Searching needs every row. Read the list in one pass, once per search.
            if self.items.len() != self.index.len() {
                match self.core.keeper.read() {
                    Ok(all) => {
                        self.index = all.iter().map(|(id, state, _)| (*id, *state)).collect();
                        self.items = all.into_iter().map(Item::new).collect();
                    }
                    Err(e) => {
                        self.items.clear();
                        self.trouble = format!("Rocker can't open what it kept: {e}");
                    }
                }
            }
            self.found = find::find(&self.items, &typed);
        }
        self.chosen = self.chosen.min(self.found.len().saturating_sub(1));
    }

    pub fn current(&self) -> Option<&Item> {
        self.found.get(self.chosen).and_then(|i| self.items.get(i.checked_sub(self.offset)?))
    }

    /// For measuring how many rows are unlocked while the window is open.
    pub fn unlocked(&self) -> usize {
        self.items.len()
    }

    pub fn count(&self) -> usize {
        self.found.len()
    }

    pub fn step(&mut self, by: i32, pages: bool) {
        self.held = None;
        let by = if pages { by * self.fits() as i32 } else { by };
        self.choose((self.chosen as i32 + by).max(0) as usize);
    }

    fn pick(&mut self, i: usize) {
        self.held = Some(self.win.get_from() as usize);
        self.choose(i);
    }

    fn choose(&mut self, i: usize) {
        self.chosen = i.min(self.found.len().saturating_sub(1));
        self.update();
    }

    fn trouble_tall(&self) -> f32 {
        if self.trouble.is_empty() { 0.0 }
        // A page is drawn in the other program, so this one can't measure the line. Two lines is the most it takes.
        else if W::EMBEDDED { 3.9 * self.shape.rem }
        else { self.win.get_trouble_tall() }
    }

    /// How many lines there's room for.
    fn fits(&self) -> usize {
        let taken = self.trouble_tall();
        let height = if W::EMBEDDED { self.shape.room } else { tall(&self.shape, taken) };
        let body = (height - taken) / self.shape.rem - HEADER - FOOT - 1.4;
        ((body / LINE + 0.01).floor() as usize).max(1)
    }

    /// Say what went wrong. For tests too.
    pub fn say(&mut self, trouble: String) {
        self.trouble = trouble;
        self.busy = false;
        self.update();
    }

    /// Carry overlapping rows along when moving by one. A search already has the whole list.
    fn page(&mut self, from: usize, fits: usize) {
        if from == self.offset && self.items.len() == fits.min(self.index.len().saturating_sub(from)) {
            return;
        }
        let mut previous = std::mem::take(&mut self.items);
        self.offset = from;
        let loaded = self.core.keeper.with(|store| {
            let mut page = Vec::new();
            let mut at = from;
            while at < self.index.len() && page.len() < fits {
                let (id, state) = self.index[at];
                if let Some(i) = previous.iter().position(|i| i.id == id) {
                    page.push(previous.swap_remove(i));
                } else if let Some(head) = store.one(id) {
                    page.push(Item::new((id, state, head)));
                } else {
                    self.index.remove(at);
                    continue;
                }
                at += 1;
            }
            Ok(page)
        });
        match loaded {
            Ok(page) => self.items = page,
            Err(e) => {
                self.index.clear();
                self.trouble = format!("Rocker can't open what it kept: {e}");
            }
        }
        self.found.truncate(self.index.len());
        self.chosen = self.chosen.min(self.found.len().saturating_sub(1));
    }

    /// Put everything on the window.
    pub fn update(&mut self) {
        let win = &self.win;
        win.set_trouble(self.trouble.as_str().into());
        let taken = self.trouble_tall();
        win.resize(LogicalSize::new(self.shape.wide, tall(&self.shape, taken)));

        let now = self.core.keeper.now();
        let fits = self.fits();
        let last = self.found.len().saturating_sub(fits);
        let mut from = self.held.filter(|h| *h <= last && (*h..*h + fits).contains(&self.chosen)).unwrap_or((self.chosen + 1).saturating_sub(fits));
        let typed = self.typed();
        if typed.trim().is_empty() {
            self.page(from, fits);
            // A damaged or expired last row may have disappeared.
            if from > self.chosen {
                from = self.chosen.saturating_sub(fits - 1);
                self.page(from, fits);
            }
        }
        let win = &self.win;
        let showing: Vec<&Item> = self.found.iter().skip(from).take(fits).map(|i| &self.items[*i - self.offset]).collect();
        for (i, item) in showing.iter().enumerate() {
            let row = row(item, now);
            if i < self.rows.row_count() { self.rows.set_row_data(i, row) } else { self.rows.push(row) }
        }
        while self.rows.row_count() > showing.len() {
            self.rows.remove(self.rows.row_count() - 1);
        }
        win.set_from(from as i32);
        win.set_chosen(self.chosen as i32);
        win.set_count(self.found.len() as i32);
        let (typed, all) = (typed.trim(), self.index.len());
        win.set_found(match self.found.len() {
            0 => String::new(),
            n if !typed.is_empty() => format!("{} found", commas(n)),
            // Nothing more to say when they're all in sight.
            n if n <= fits => String::new(),
            n => format!("{} kept", commas(n)),
        }.into());
        win.set_note(self.note(typed).into());
        win.set_offer(self.firefox != 0 && self.said.on);
        win.set_foot(foot(&self.said).into());
        win.set_on(self.said.on);
        win.set_retry_off(self.said.unsaved && !self.said.on);
        win.set_manage(manage(&self.said, all));
        win.set_keep(self.said.keep as i32);
        win.set_all(all as i32);
        win.set_loose(self.index.iter().filter(|(_, s)| !s.pinned).count() as i32);
        self.describe(now);
    }

    fn note(&self, typed: &str) -> String {
        if !self.found.is_empty() {
            return String::new();
        }
        if !typed.is_empty() {
            let long = self.items.iter().any(|i| i.head.cut);
            let more = if long { " Rocker searches only the first 64 KB of long copies." } else { "" };
            return format!("Nothing you've copied says \"{typed}\".{more}");
        }
        if self.said.unsaved && !self.said.on {
            return "History is off for now. Choose Change, then Retry turning off to save this choice.".into();
        }
        if self.said.on {
            "Nothing here yet. What you copy from now on shows up in this list.".into()
        } else {
            let days = days(self.said.keep);
            format!("Clipboard history is off. Press Enter to turn it on. It then keeps what you copy for {days}, on this PC only.")
        }
    }

    /// What's beside the list. A picture comes a moment later.
    fn describe(&mut self, now: u64) {
        let win = &self.win;
        let Some(item) = self.found.get(self.chosen).and_then(|i| self.items.get(i.checked_sub(self.offset)?)) else {
            self.shown = None;
            win.set_picture(Image::default());
            win.set_text(SharedString::new());
            win.set_about(SharedString::new());
            return win.set_any(false);
        };
        win.set_any(true);
        win.set_pinned(item.state.pinned);
        let when = find::ago(item.state.when, now);
        let when = if when == "Yesterday" { "yesterday".into() } else { when };
        win.set_about(match (item.head.from.as_str(), when.as_str()) {
            ("", when) => format!("Copied {}", when.to_lowercase()),
            (from, when) => format!("From {from}, {}", when.to_lowercase()),
        }.into());
        if self.shown == Some(item.id) {
            return;
        }
        self.shown = Some(item.id);
        self.asked += 1;
        win.set_picture(Image::default());
        win.set_is_colour(false);
        win.set_text(SharedString::new());
        match item.look() {
            Look::Colour(c) => {
                win.set_is_colour(true);
                win.set_colour(paint(c));
            }
            Look::Picture => {
                let id = item.id;
                win.set_picture_wide(item.head.size[0] as f32 / self.shape.scale());
                let Ok(read) = self.core.keeper.with(|s| Ok(s.part_later(id, Part::Small))) else { return };
                if let Some(fetch) = &self.fetch {
                    let _ = fetch.send((self.asked, Box::new(read)));
                } else {
                    let picture = read().and_then(|b| picture::from_png(&b));
                    self.show_picture(self.asked, picture);
                }
            }
            // More than fits at any size, and little enough to lay out at once.
            _ => win.set_text(find::dashes(&find::shown(&item.head.text, 3000)).into()),
        }
    }

    fn show_picture(&mut self, number: u64, picture: Option<Picture>) {
        if number != self.asked {
            return; // he has moved on
        }
        match picture {
            Some(p) => self.win.set_picture(Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&p.dots, p.wide, p.tall))),
            None => self.win.set_text("This picture was damaged on the disk, so it can't be shown.".into()),
        }
    }

    /// Everything after a change to what's kept, staying on the same thing when it's still there.
    fn look_again(&mut self, id: Option<u64>) {
        self.items.clear();
        self.index = self.core.keeper.index().unwrap_or_else(|e| {
            self.trouble = format!("Rocker can't open what it kept: {e}");
            Vec::new()
        });
        self.search();
        if let Some(at) = id.and_then(|id| self.found.iter().position(|i| self.index[*i].0 == id)) {
            self.chosen = at;
        }
        self.said = self.core.keeper.said();
        self.update();
    }

    fn pin(&mut self) {
        let Some((id, pinned)) = self.current().map(|i| (i.id, !i.state.pinned)) else { return };
        let now = self.core.keeper.now();
        match self.core.keeper.with(|s| {
            let keep = self.core.keeper.settings().keep as u64 * crate::keep::DAY;
            if !s.state(id).is_some_and(|state| state.pinned != pinned && (state.pinned || state.since.saturating_add(keep) > now)) {
                return Err(std::io::Error::other("That copy changed or expired."));
            }
            s.pin(id, pinned, now)
        }) {
            Ok(()) => {
                // What's due may have changed.
                self.core.keeper.look();
                if self.fetch.is_some() { self.core.host.rows_changed(); }
                self.trouble.clear();
                self.look_again(Some(id));
            }
            Err(e) => self.say(format!("Couldn’t update the pin. {e}")),
        }
    }

    fn forget(&mut self) {
        let Some((id, pinned)) = self.current().map(|i| (i.id, i.state.pinned)) else { return };
        match self.core.keeper.with(|s| {
            if !pinned && s.state(id).is_some_and(|state| state.pinned) {
                return Err(std::io::Error::other("it was just pinned."));
            }
            s.forget(id)
        }) {
            Ok(()) => {
                if W::EMBEDDED { erased(); }
                if self.fetch.is_some() { self.core.host.rows_changed(); }
                self.trouble.clear();
                self.look_again(None);
            }
            Err(e) => self.say(format!("It couldn't be cleared, so it's still here: {e}")),
        }
    }

    fn clear(&mut self, all: bool) {
        self.clear_shown(all, None);
    }

    fn clear_shown(&mut self, all: bool, shown: Option<&[(u64, bool)]>) {
        self.firefox = 0;
        let went = if let Some(shown) = shown { self.core.keeper.clear_shown(all, shown) }
            else if all { self.core.keeper.wipe() } else { self.core.keeper.clear_unpinned() };
        match went {
            Ok(()) => {
                self.chosen = 0;
                self.look_again(None);
            }
            Err(e) => {
                self.look_again(None);
                self.say(format!("Not everything could be cleared. Try again: {e}"));
            }
        }
    }

    fn keep_firefox(&mut self) {
        if self.busy || self.firefox == 0 { return }
        self.busy = true;
        let (core, sequence, pressed) = (self.core.clone(), self.firefox, self.pressed);
        std::thread::spawn(move || {
            let result = core.doer.keep_firefox(sequence);
            if result.is_ok() { core.keeper.finish(); }
            let _ = slint::invoke_from_event_loop(move || with(|ui| {
                if ui.pressed != pressed { return }
                ui.busy = false;
                if core.keeper.firefox() != sequence { ui.firefox = 0; }
                match result {
                    Ok(()) => {
                        ui.trouble.clear();
                        ui.look_again(None);
                    }
                    Err(e) => ui.say(e),
                }
            }));
        });
    }

    fn turn(&mut self, on: bool) {
        self.firefox = 0;
        self.core.turn(on);
        self.look_again(None);
        self.turned_on = on.then(Instant::now);
    }

    fn keep_for(&mut self, days: u32) {
        let id = self.current().map(|i| i.id);
        self.core.keeper.keep_for(days);
        if self.fetch.is_some() { self.core.host.rows_changed(); }
        self.look_again(id);
    }

    /// Put it on the clipboard and press Ctrl+V in the window he came from, away from the window's thread. This
    /// window closes by itself when the other one gets the keyboard.
    pub fn paste(&mut self) {
        self.paste_as(false);
    }

    fn paste_as(&mut self, plain: bool) {
        // A double Enter on Turn on mustn't paste the first old copy.
        if self.turned_on.is_some_and(|t| t.elapsed() < stage::SECOND_PRESS) { return; }
        let Some(item) = self.current() else {
            if !plain && !self.said.on && !self.said.unsaved && self.typed().is_empty() {
                self.turn(true);
            }
            return;
        };
        if self.busy || (plain && item.head.kind != Kind::Text) {
            return;
        }
        let (id, head, core, to) = (item.id, item.head.clone(), self.core.clone(), self.back_to);
        self.busy = true;
        let paste = move || core.keeper.restore(id, &head, plain).and_then(|b| core.doer.put(b)).and_then(|_| core.doer.paste(to));
        // Drawn off screen there's no thread to come back to.
        if self.fetch.is_none() {
            match paste() {
                Ok(()) => self.finished = true,
                Err(e) => self.say(e),
            }
            return;
        }
        let core = self.core.clone();
        let work = move || {
            let went = paste();
            let host = core.host.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let open = UI.with(|ui| ui.try_borrow().is_ok_and(|ui| ui.is_some()));
                match went {
                    Ok(()) => close(),
                    Err(e) if open => with(|ui| ui.say(e)),
                    Err(e) => host.log(&format!("clipboard: FAILED to paste: {e}")),
                }
            });
        };
        if let Err(e) = std::thread::Builder::new().name("clipboard-paste".into()).spawn(work) {
            self.say(format!("Couldn’t paste. {e}"));
        }
    }
}

#[derive(Default)]
pub struct Targets {
    from: usize,
    rows: Vec<(u64, bool)>,
    selected: Option<(u64, bool)>,
    /// What Delete and Ctrl+P act on. It follows the arrows before they're drawn.
    key: Option<(u64, bool)>,
    order: Vec<(u64, bool)>,
    firefox: u32,
    all: Vec<(u64, bool)>,
}

impl Ui<Page> {
    pub fn targets(&self) -> Targets {
        let from = self.win.get_from() as usize;
        let all: Vec<_> = self.index.iter().map(|(id, state)| (*id, state.pinned)).collect();
        let selected = self.current().map(|i| (i.id, i.state.pinned));
        Targets {
            from,
            rows: self.found.iter().skip(from).take(self.rows.row_count()).map(|i| all[*i]).collect(),
            selected,
            key: selected,
            order: self.order().collect(),
            firefox: self.firefox,
            all,
        }
    }

    fn order(&self) -> impl Iterator<Item = (u64, bool)> + '_ {
        self.found.iter().map(|&i| (self.index[i].0, self.index[i].1.pinned))
    }

    /// An arrow counted from the rows he can see. If the list has changed since, it may have landed on one he can't.
    pub fn page_step(&mut self, seen: &mut Targets, by: i32, pages: bool) {
        self.step(by, pages);
        seen.key = self.current().map(|i| (i.id, i.state.pinned)).filter(|_| self.order().eq(seen.order.iter().copied()));
    }

    pub fn page_input(&mut self, seen: &mut Targets, action: &str, arg: &str, n: usize) {
        let gone = "The list changed. Choose the item again.";
        match (action, arg) {
            ("do", "enter" | "enter-plain") => {
                self.input("do", if arg == "enter" { "copy" } else { "plain" }, 0);
                return;
            }
            ("do", "key-pin" | "key-forget") => {
                let now = self.current().map(|i| (i.id, i.state.pinned));
                // Pinned meanwhile, somewhere else, counts as changed too.
                if now.is_none() || seen.key != now { return self.say(gone.into()); }
                return self.input("do", &arg[4..], 0);
            }
            ("keep-firefox", _) if seen.firefox == 0 || seen.firefox != self.firefox || seen.firefox != self.core.keeper.firefox() => {
                return self.say("That copy is gone.".into());
            }
            ("clear", _) => {
                self.clear_shown(n != 0, Some(&seen.all));
                self.win.set_copied(0);
                return;
            }
            ("pick" | "do", _) => {
                if action == "pick" {
                    seen.selected = n.checked_sub(seen.from).and_then(|i| seen.rows.get(i)).copied();
                    seen.key = seen.selected;
                }
                let Some((id, pinned)) = seen.selected else { return self.say(gone.into()) };
                let Some(at) = self.found.iter().position(|&i| self.index[i].0 == id) else { return self.say(gone.into()) };
                if action == "pick" { return self.input("pick", "", at); }
                if self.chosen != at { self.input("pick", "", at); }
                // Unlocking a damaged or removed row can itself move the selection.
                if !self.current().is_some_and(|i| i.id == id && (!matches!(arg, "pin" | "forget") || pinned == i.state.pinned)) {
                    return self.say(gone.into());
                }
            }
            _ => {}
        }
        self.input(action, arg, n);
    }

    pub fn embedded(core: Arc<Core>, shape: Shape) -> Self {
        let mut ui = Self::build(Page::default(), core, shape);
        ui.update();
        ui
    }

    pub fn layout(&mut self, shape: Shape) {
        if shape != self.shape {
            self.shape = shape;
            self.shown = None;
            self.update();
        }
    }

    /// The page never has a paste target. Put the selected copy back, leaving
    /// the page open. Preserve the normal and plain text formats of the picker.
    fn copy(&mut self, plain: bool) {
        if self.turned_on.is_some_and(|t| t.elapsed() < stage::SECOND_PRESS) { return; }
        let Some(item) = self.current() else {
            if !plain && !self.said.on && !self.said.unsaved && self.typed().is_empty() {
                self.turn(true);
            }
            return;
        };
        if plain && item.head.kind != Kind::Text { return; }
        match self.core.keeper.restore(item.id, &item.head, plain).and_then(|back| self.core.doer.put(back)) {
            Ok(()) => {
                self.trouble.clear();
                self.update();
                self.win.set_copied(self.win.get_copied().wrapping_add(1).max(1));
            }
            Err(e) => {
                self.look_again(None);
                self.say(format!("Couldn’t copy. {e}"));
            }
        }
    }

    pub fn input(&mut self, action: &str, arg: &str, n: usize) {
        // Preserve the acknowledgement across a refresh of that same copy.
        // A new selection or a failed copy must never inherit it.
        let before = self.current().map(|item| item.id);
        let copying = action == "do" && matches!(arg, "copy" | "plain");
        let previous = self.win.get_copied();
        match action {
            "edit" => self.type_in(arg),
            "up" | "down" => self.step(if action == "up" { -1 } else { 1 }, n != 0),
            "pick" if n < self.count() => self.pick(n),
            "escape" => { self.back_out(); }
            "turn" => self.turn(n != 0),
            "keep-for" if matches!(n, 1 | 7 | 30) => self.keep_for(n as u32),
            "clear" => self.clear(n != 0),
            "do" => match arg {
                "copy" => self.copy(false),
                "plain" => self.copy(true),
                "pin" => self.pin(),
                "forget" => self.forget(),
                _ => {}
            },
            "keep-firefox" if self.firefox != 0 => {
                match self.core.doer.keep_firefox(self.firefox) {
                    Ok(()) => {
                        self.core.keeper.finish();
                        self.firefox = 0;
                        self.look_again(None);
                    }
                    Err(e) => {
                        if self.core.keeper.firefox() != self.firefox { self.firefox = 0; }
                        self.say(e);
                    }
                }
            }
            "refresh" => {
                self.firefox = self.core.keeper.firefox();
                self.look_again(self.current().map(|item| item.id));
            }
            _ => {}
        }
        if (copying && previous == self.win.get_copied()) || before != self.current().map(|item| item.id) {
            self.win.set_copied(0);
        }
    }
}

fn row(item: &Item, now: u64) -> Row {
    let (kind, colour) = match item.look() {
        Look::Text => ("text", [0; 4]),
        Look::Link => ("link", [0; 4]),
        Look::Colour(c) => ("colour", c),
        Look::File => ("file", [0; 4]),
        Look::Folder => ("folder", [0; 4]),
        Look::Picture => ("picture", [0; 4]),
    };
    let from = item.head.from.as_str().into();
    Row { name: find::dashes(&item.name()).into(), from, when: find::ago(item.state.when, now).into(), kind: kind.into(), colour: paint(colour), pinned: item.state.pinned, id: item.id as i32 }
}

fn paint([r, g, b, a]: [u8; 4]) -> Color {
    Color::from_argb_u8(a, r, g, b)
}

fn days(n: u32) -> String {
    format!("{n} day{}", if n == 1 { "" } else { "s" })
}

/// "5,000"
fn commas(n: usize) -> String {
    let s = n.to_string();
    s.char_indices().flat_map(|(i, c)| [(i > 0 && (s.len() - i) % 3 == 0).then_some(','), Some(c)]).flatten().collect()
}

// Keep both clear commands reachable without opting back in.
fn manage(s: &Said, items: usize) -> bool {
    s.on || items != 0 || s.unsaved || s.broken || s.health.locked_out || s.waiting != 0
}

/// The line along the bottom. What he most needs to know comes first.
fn foot(s: &Said) -> String {
    if s.unsaved {
        return if s.on {
            "History is on. Settings couldn't be saved.".into()
        } else {
            "Off for now. Saving failed. History may restart. Choose Change to retry.".into()
        };
    }
    if s.waiting > 0 {
        let some = if s.waiting == 1 { "1 copy is".into() } else { format!("{} copies are", s.waiting) };
        return format!("The disk is full, so {some} only in memory until there's room.");
    }
    if !s.on {
        return "Clipboard history is off, so nothing new is kept.".into();
    }
    let days = days(s.keep);
    let first = if s.full { format!("Kept on this PC for {days}. Pictures are near 5 GB, so the oldest go sooner.") } else { format!("Kept on this PC for {days}.") };
    match s.skipped {
        0 => first,
        1 => format!("{first} 1 private copy skipped today."),
        n => format!("{first} {} private copies skipped today.", commas(n as usize)),
    }
}

/// Whether anything in the list is a picture. For tests.
pub fn has_picture(ui: &Ui) -> bool {
    ui.current().is_some_and(|i| i.head.kind == Kind::Picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_history_and_failed_opt_out_allow_management_while_off() {
        let mut s = Said::default();
        assert!(!manage(&s, 0));
        assert!(manage(&s, 1));
        s.unsaved = true;
        assert!(manage(&s, 0));
        assert!(foot(&s).contains("may restart"));
        s.on = true;
        assert!(foot(&s).contains("couldn't be saved"));
    }

    #[test]
    fn the_line_along_the_bottom() {
        let s = Said { on: true, keep: 7, skipped: 2, ..Said::default() };
        assert_eq!(foot(&s), "Kept on this PC for 7 days. 2 private copies skipped today.");
        assert_eq!(foot(&Said { keep: 1, skipped: 0, ..s.clone() }), "Kept on this PC for 1 day.");
        assert!(foot(&Said { on: false, ..s.clone() }).contains("off"));
        assert!(foot(&Said { on: false, waiting: 3, ..s }).contains("3 copies are only in memory"));
        assert_eq!([commas(7), commas(5000), commas(1_234_567)], ["7", "5,000", "1,234,567"]);
    }
}
