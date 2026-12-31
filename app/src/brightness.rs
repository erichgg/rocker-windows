//! How bright each screen is, by the monitor's own setting and over its own cable. It's what the monitor's buttons change.
//!
//! A monitor takes about 60 ms to answer, and one that's asleep can take seconds or never answer. So every screen has a thread of
//! its own, a stuck one holds up nothing else, and nothing here waits for one. While a slider is dragged, only the newest level is
//! sent, because some monitors save every level they're given.
//!
//! Nothing here sets a level that nobody chose: not at the start, not after sleep, and not to put one back.

pub mod cable;

use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::Duration;

/// A screen Windows has on now. The monitor itself hasn't been asked anything yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Windows' path for it, which stays with the monitor and its port. Two of the same monitor have the same name, but not this.
    pub id: String,
    pub name: String,
    pub main: bool,
    /// Where it is on the desktop: left, top, right, and bottom.
    pub at: [i32; 4],
}

/// The way to the monitors. Every call can be slow.
pub trait Cable: Send + Sync {
    /// None when Windows can't say just now.
    fn list(&self) -> Option<Vec<Found>>;
    /// The level and the highest it goes, or None when it doesn't answer.
    fn read(&self, id: &str) -> Option<(u32, u32)>;
    /// False when the screen is gone or refused.
    fn write(&self, id: &str, level: u32) -> bool;
}

/// How long things wait. A test makes them short.
#[derive(Clone, Copy)]
pub struct Waits {
    /// Between two levels to the same screen. The standard asks for 50 ms.
    pub sends: Duration,
    /// Between tries at a reading. One in a few gets lost on the way.
    pub tries: Duration,
    /// After the last level, before it's read back.
    pub settle: Duration,
    /// Before asking again a screen that didn't answer, because one that just woke needs a moment. After these it's left alone.
    pub again: [Duration; 3],
}

impl Default for Waits {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Waits { sends: ms(50), tries: ms(100), settle: ms(250), again: [ms(1000), ms(3000), ms(6000)] }
    }
}

/// One slider. A screen that hasn't answered has none.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub main: bool,
    pub at: [i32; 4],
    /// 0 to 1. While he drags, and until it's been read back, it's the level he chose.
    pub level: f32,
    /// Why it isn't at the level he chose, or nothing.
    pub note: &'static str,
}

pub const REFUSED: &str = "This screen didn’t change";
pub const SILENT: &str = "This screen stopped answering";

struct Screen {
    found: Found,
    /// What it said last, and the highest it goes. None until it answers.
    real: Option<(u32, u32)>,
    /// The level he chose, until it's been read back.
    chosen: Option<u32>,
    /// The newest level that hasn't been sent.
    send: Option<u32>,
    /// What it was at before he touched it.
    before: u32,
    /// He let go, so it has to be read back.
    check: bool,
    /// Somebody asked to see it.
    look: bool,
    /// Goes up with every hold, so a reading that began before one never lands on it.
    turn: u32,
    note: &'static str,
    /// Unplugged. Its thread ends, and whatever it had left to send is dropped.
    gone: bool,
}

#[derive(Default)]
struct State {
    screens: Vec<Arc<One>>,
    held: Option<Arc<One>>,
    /// The list is being read, and it has to be read once more after that.
    listing: bool,
    list_again: bool,
    over: bool,
}

struct One {
    now: Mutex<Screen>,
    news: Condvar,
}

struct Inner {
    cable: Arc<dyn Cable>,
    waits: Waits,
    state: Mutex<State>,
    tell: Box<dyn Fn() + Send + Sync>,
}

/// All the screens. Dropping it ends its threads without waiting for them.
pub struct Brightness(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Brightness {
    /// `tell` is called on other threads when `rows` may have changed. It mustn't wait for anything.
    pub fn new(cable: Arc<dyn Cable>, waits: Waits, tell: impl Fn() + Send + Sync + 'static) -> Self {
        Brightness(Arc::new(Inner { cable, waits, state: Mutex::default(), tell: Box::new(tell) }))
    }

    /// See which screens there are and how bright each one is. For when the page opens, a screen comes or goes, and after sleep.
    /// It returns at once.
    pub fn look(&self) {
        let mut state = lock(&self.0.state);
        state.list_again = true;
        if state.listing { return; }
        state.listing = true;
        let inner = Arc::downgrade(&self.0);
        if thread::Builder::new().name("screens".into()).spawn(move || list(&inner)).is_err() { state.listing = false; }
    }

    /// Quick can blank a desktop even while its brightness reader is stuck or unavailable.
    pub fn displays(&self) -> Vec<Found> {
        let state = lock(&self.0.state);
        let mut active: Vec<_> = state.screens.iter().map(|one| lock(&one.now).found.clone()).collect();
        active.sort_by_key(|f| (!f.main, f.at[0], f.at[1]));
        active
    }

    /// The main screen first, and then from left to right.
    pub fn rows(&self) -> Vec<Row> {
        let screens = lock(&self.0.state).screens.clone();
        let mut rows: Vec<Row> = screens.iter().filter_map(|one| lock(&one.now).row()).collect();
        rows.sort_by_key(|r| (!r.main, r.at[0], r.at[1]));
        // Two of the same monitor get a number, in that order.
        let names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
        for (i, row) in rows.iter_mut().enumerate() {
            if names.iter().filter(|n| **n == row.name).count() > 1 {
                let which = names[..=i].iter().filter(|n| **n == names[i]).count();
                row.name = format!("{} {which}", row.name);
            }
        }
        rows
    }

    /// He took hold of this screen's slider.
    pub fn hold(&self, id: &str) {
        self.let_go();
        let mut state = lock(&self.0.state);
        let one = state.screens.iter().find(|one| {
            let now = lock(&one.now);
            now.found.id == id && now.real.is_some()
        }).cloned();
        if let Some(one) = &one {
            let mut now = lock(&one.now);
            // Taken again before it was read back: what it was before the first time is still the last thing it said.
            now.before = now.real.map_or(0, |r| r.0);
            now.turn = now.turn.wrapping_add(1);
            now.check = false;
            now.note = "";
        }
        state.held = one;
    }

    /// The level under his finger, 0 to 1. It goes to the screen he took hold of, and if that's gone it goes nowhere.
    pub fn drag(&self, level: f32) {
        let Some(one) = lock(&self.0.state).held.clone() else { return };
        let mut now = lock(&one.now);
        let Some((_, most)) = now.real.filter(|_| !now.gone && level.is_finite()) else { return };
        let to = (level.clamp(0.0, 1.0) * most as f32).round() as u32;
        if now.chosen.unwrap_or(now.before) == to { return; }
        now.chosen = Some(to);
        now.send = Some(to);
        one.news.notify_one();
    }

    pub fn let_go(&self) {
        let Some(one) = lock(&self.0.state).held.take() else { return };
        let mut now = lock(&one.now);
        // Only taken hold of and never moved: nothing was sent, so there's nothing to read back.
        now.check = now.chosen.is_some();
        one.news.notify_one();
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        state.over = true;
        for one in state.screens.drain(..) { one.end(); }
    }
}

impl Screen {
    fn row(&self) -> Option<Row> {
        let (real, most) = self.real.filter(|_| !self.gone)?;
        let Found { id, name, main, at } = self.found.clone();
        Some(Row { id, name, main, at, level: self.chosen.unwrap_or(real) as f32 / most as f32, note: self.note })
    }
}

impl One {
    fn end(&self) {
        let mut now = lock(&self.now);
        now.gone = true;
        now.send = None;
        self.news.notify_all();
    }

    /// Sleeps, but wakes early for something new to send or the end. True when the time ran out with neither.
    fn quiet_for(&self, time: Duration, turn: u32) -> bool {
        let busy = |s: &mut Screen| !(s.gone || s.send.is_some() || s.turn != turn);
        let (now, _) = self.news.wait_timeout_while(lock(&self.now), time, busy).unwrap_or_else(|e| e.into_inner());
        !(now.gone || now.send.is_some() || now.turn != turn)
    }
}

/// Reads the list, starts a thread for each new screen, and ends the ones that are gone.
fn list(inner: &Weak<Inner>) {
    loop {
        let Some(all) = inner.upgrade() else { return };
        lock(&all.state).list_again = false;
        let cable = all.cable.clone();
        // Not held while Windows is asked, so the end never waits for this.
        drop(all);
        let found = cable.list();
        let Some(all) = inner.upgrade() else { return };
        let mut state = lock(&all.state);
        if let Some(found) = found { state.now_has(found, &all, inner); }
        if !state.list_again {
            state.listing = false;
            drop(state);
            (all.tell)();
            return;
        }
    }
}

impl State {
    fn now_has(&mut self, found: Vec<Found>, all: &Inner, inner: &Weak<Inner>) {
        if self.over { return; }
        self.screens.retain(|one| {
            let id = lock(&one.now).found.id.clone();
            let stays = found.iter().any(|f| f.id == id);
            if !stays { one.end(); }
            stays
        });
        // The drag ends with its screen.
        if self.held.as_ref().is_some_and(|held| lock(&held.now).gone) { self.held = None; }
        for f in found {
            let had = self.screens.iter().find(|one| lock(&one.now).found.id == f.id);
            if let Some(one) = had {
                let mut now = lock(&one.now);
                now.found = f;
                now.look = true;
                one.news.notify_one();
                continue;
            }
            let now = Screen { found: f, real: None, chosen: None, send: None, before: 0, check: false, look: true, turn: 0, note: "", gone: false };
            let one = Arc::new(One { now: Mutex::new(now), news: Condvar::new() });
            let (work, cable, waits, inner) = (one.clone(), all.cable.clone(), all.waits, inner.clone());
            let tell = move || if let Some(all) = inner.upgrade() { (all.tell)() };
            if thread::Builder::new().name("screen".into()).spawn(move || serve(&work, &*cable, waits, &tell)).is_ok() {
                self.screens.push(one);
            }
        }
    }
}

enum Next { Send(u32), Check, Look }

/// One screen's thread. It sleeps until there's something to do, and never holds the lock while the monitor is asked.
fn serve(one: &One, cable: &dyn Cable, waits: Waits, tell: &dyn Fn()) {
    let mut sent_well = true;
    loop {
        let (id, next, turn) = {
            let idle = |s: &mut Screen| !(s.gone || s.send.is_some() || s.check || (s.look && s.chosen.is_none()));
            let mut now = one.news.wait_while(lock(&one.now), idle).unwrap_or_else(|e| e.into_inner());
            if now.gone { return; }
            let next = if let Some(to) = now.send.take() { Next::Send(to) } else if now.check { Next::Check } else { Next::Look };
            if matches!(next, Next::Look) { now.look = false; }
            (now.found.id.clone(), next, now.turn)
        };
        match next {
            Next::Send(to) => {
                sent_well = cable.write(&id, to);
                thread::sleep(waits.sends);
            }
            Next::Check => {
                // Some keep saying the old level for a moment.
                let mut real = None;
                for _ in 0..4 {
                    if !one.quiet_for(waits.settle, turn) { break; }
                    real = cable.read(&id).filter(|r| r.1 > 0).or(real);
                    let chosen = lock(&one.now).chosen;
                    if real.map(|r| r.0) == chosen { break; }
                }
                let mut now = lock(&one.now);
                // He took hold again, or it was unplugged. This answer is about the time before.
                if now.turn != turn || now.gone { continue; }
                let chosen = now.chosen.take();
                now.check = false;
                now.note = match real {
                    None => SILENT,
                    // Some only have steps, so close to what he chose is fine, and staying where it was isn't.
                    Some(r) if Some(r.0) != chosen && (r.0 == now.before || !sent_well) => REFUSED,
                    Some(_) => "",
                };
                if real.is_some() { now.real = real; }
                drop(now);
                tell();
            }
            Next::Look => {
                let mut real = None;
                for again in std::iter::once(None).chain(waits.again.iter().map(Some)) {
                    if again.is_some_and(|w| !one.quiet_for(*w, turn)) { break; }
                    for n in 0..3 {
                        if n > 0 && !one.quiet_for(waits.tries, turn) { break; }
                        real = cable.read(&id).filter(|r| r.1 > 0);
                        if real.is_some() { break; }
                    }
                    if real.is_some() { break; }
                }
                let mut now = lock(&one.now);
                if now.gone { return; }
                // He took hold of it meanwhile, so this may be from before. It's read again when he's done.
                if now.turn != turn || now.chosen.is_some() {
                    now.look = true;
                    continue;
                }
                if now.real != real || now.note != "" {
                    now.real = real;
                    now.note = "";
                    drop(now);
                    tell();
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "brightness/tests.rs"]
mod tests;
