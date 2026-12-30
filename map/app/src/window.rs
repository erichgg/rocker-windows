//! The window: one at a time, back where he left it, and fed by the live reader on threads of its own.

use crate::app::{App, frame, show, stage};
use crate::find::Finder;
use crate::gpu::{Card, Gpu};
use crate::load::{self, Trust};
use crate::load::Grown;
use crate::tree::{Says, Tree};
use crate::{Main, pc, save};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use crate::ready::{self, Host, Request};
use std::cell::Cell;

pub struct News { pub tree: Tree, pub finder: Finder, pub trust: Trust, pub read_at: Instant }

/// A missing file means there are no local records to wait for.
pub(crate) fn check_store(trust: &mut Trust, records: &std::path::Path) {
    if trust.keep_saved && !records.is_file() { trust.keep_saved = false }
}

/// Start one timer on the first failure. A slow collector mustn't extend the wait.
pub(crate) fn receive(ui: &Main, app: &Rc<RefCell<App>>, n: News, limit: Duration) {
    let mut a = app.borrow_mut();
    let first = a.saved == Some(0);
    let pending = a.pending_read.is_some();
    a.arrive(n.tree, n.finder, n.trust);
    if a.saved.is_none() { HEALTH.received(n.read_at, read_when(n.read_at)) }
    if first { let c = a.whole(); a.hand = crate::hand::Hand::new(c) }
    if !pending && a.pending_read.is_some() {
        let (u, weak) = (ui.as_weak(), Rc::downgrade(app));
        slint::Timer::single_shot(limit.saturating_sub(n.read_at.elapsed()), move || {
            let (Some(ui), Some(app)) = (u.upgrade(), weak.upgrade()) else { return };
            let mut a = app.borrow_mut();
            let Some((tree, finder)) = a.pending_read.take() else { return };
            let mut trust = a.trust.clone();
            trust.keep_saved = false;
            a.arrive(tree, finder, trust);
            HEALTH.received(n.read_at, read_when(n.read_at));
            drop(a);
            show(&ui, &app.borrow());
            ui.window().request_redraw();
        });
    }
}

/// A crash while a lock is held breaks it for everyone after. What these hold stays good, or is put right by who takes it.
fn held<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| { m.clear_poison(); e.into_inner() })
}

// A rejected map stays on the collector's desk. Only a map accepted by
// the window ends a run of failures. The privacy monitor runs independently.
use std::sync::atomic::AtomicI64;
#[derive(Default)]
struct Freshness {
    checked: AtomicI64,
    failed: std::sync::Mutex<Option<Instant>>,
}
static HEALTH: Freshness = Freshness {
    checked: AtomicI64::new(0), failed: std::sync::Mutex::new(None),
};

impl Freshness {
    fn received(&self, read_at: Instant, now: i64) {
        let mut failed = held(&self.failed);
        // An older callback may still be in the queue when a later read fails.
        self.checked.fetch_max(now, Relaxed);
        if failed.is_some_and(|at| at > read_at) { return }
        *failed = None;
    }
    /// The map was called out of date before this read, and nothing read since has reached the window.
    fn waits_for(&self, read_at: Instant) -> bool { held(&self.failed).is_some_and(|at| at <= read_at) }
    fn stale_at(&self) -> Option<i64> {
        held(&self.failed).map(|_| self.checked.load(Relaxed)).filter(|&at| at > 0)
    }
}

/// A map can wait for the window to come back, and is as old as when it was read.
fn read_when(at: Instant) -> i64 { load::now() - at.elapsed().as_secs() as i64 }
pub(crate) fn stale_at() -> Option<i64> { HEALTH.stale_at() }

thread_local! {
    static REPEATED: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn repeated_failure() -> bool { REPEATED.try_with(Cell::get).unwrap_or(false) }

fn guarded<T>(previous: u32, f: impl FnOnce() -> T) -> std::thread::Result<T> {
    let was = REPEATED.replace(previous != 0);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    REPEATED.set(was);
    result
}

#[derive(Default, Clone)]
struct Recovery { failures: u32 }

impl Recovery {
    fn failed(&mut self, health: &Freshness, note: impl Fn(&str), reason: Option<&std::io::Error>) {
        self.failures = self.failures.saturating_add(1);
        if self.failures == 1 {
            if let Some(e) = reason { note(&format!("the reader stopped: {e}")) }
            else { note("the reader stopped. Retrying the latest map.") }
        }
        if self.failures >= 2 { *held(&health.failed) = Some(Instant::now()) }
        if self.failures.is_power_of_two() && self.failures > 1 {
            note(&format!("the reader has failed {} times in a row", self.failures));
        }
    }

    fn publish(&mut self, health: &Freshness, note: impl Fn(&str),
               show: impl FnOnce() -> bool) -> std::io::Result<()> {
        match guarded(self.failures, show) {
            Ok(true) if self.failures != 0 => {
                note(&format!("the map is updating again after {} failures", self.failures));
                self.failures = 0;
            }
            Err(_) => {
                self.failed(health, note, None);
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    /// Wherever it crashes, the window still hears about the new settings, and the old save still loses its names.
    #[test]
    fn a_crash_in_the_settings_monitor_does_not_lose_a_change() {
        for at in ["read", "tell", "forget"] {
            let slot = Arc::new(Pending::default());
            slot.lock().unwrap().under = 7;
            let (target, open) = (Arc::downgrade(&slot), RefCell::new(Some(slot)));
            let (crashed, reads, told, forgot) = (Cell::new(false), Cell::new(0), Cell::new(0), Cell::new(0));
            let crash = |here| if here == at && !crashed.replace(true) { panic!("made to crash here") };
            let log = RefCell::new(vec![]);
            let mut due = false;
            start_again(Duration::ZERO, &|s| log.borrow_mut().push(s.to_owned()), || watch_settings(&target, &mut due, Duration::ZERO, &|| {
                crash("read");
                reads.set(reads.get() + 1);
                // The window closes.
                if reads.get() == 20 { open.take(); }
                9
            }, &|s| {
                crash("tell");
                assert_eq!(s.lock().unwrap().under, 9);
                told.set(told.get() + 1);
                true
            }, &|| { crash("forget"); forgot.set(forgot.get() + 1) }));
            assert!(told.get() >= 1, "crashed in {at}, and the window never heard");
            assert_eq!(forgot.get(), 1, "crashed in {at}");
            assert_eq!((reads.get(), log.borrow().len()), (20, 1), "crashed in {at}");
        }
    }

    /// A map is thrown away before the window took it. Nobody sends that one again, so its hidden names go another way.
    #[test]
    fn a_waiting_map_lost_in_a_crash_takes_the_names_with_it() {
        for waits in [false, true] {
            let slot = Pending::default();
            let tree = Tree::default();
            { let mut s = slot.lock().unwrap(); s.whole = true; s.news = waits.then(|| News { finder: Finder::new(&tree), tree, trust: Trust::default(), read_at: Instant::now() }) }
            std::thread::scope(|s| assert!(s.spawn(|| { let _held = slot.lock().unwrap(); panic!("made up") }).join().is_err()));
            let s = super::slot(&slot);
            assert_eq!((s.off, s.whole, s.news.is_some()), (waits, false, false));
            drop(s);
            assert!(!slot.is_poisoned());
        }
    }

    #[test]
    fn one_failed_map_logs_then_the_next_map_gets_through() {
        let mut r = Recovery::default();
        let log = RefCell::new(Vec::new());
        let note = |s: &str| log.borrow_mut().push(s.to_owned());
        let health = Freshness::default();
        health.received(Instant::now(), 100);
        let mut shown = vec![];
        let err = r.publish(&health, note, || panic!("one failed map")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
        r.publish(&health, note, || { shown.push(2); true }).unwrap();
        assert_eq!(shown, [2]);
        assert_eq!(r.failures, 0);
        assert!(log.borrow()[0].contains("the reader stopped"));
        assert!(log.borrow()[1].contains("updating again"));
    }

    #[test]
    fn repeated_failures_mark_the_map_old_until_the_window_accepts_a_map() {
        let mut r = Recovery::default();
        let health = Freshness::default();
        health.received(Instant::now(), 100);
        let lines = Cell::new(0);
        let note = |_: &str| lines.set(lines.get() + 1);
        let full = Cell::new(0);
        for n in 1..=16 {
            assert!(r.publish(&health, note, || {
                if !repeated_failure() { full.set(full.get() + 1) }
                panic!("failed map");
            }).is_err());
            assert_eq!(health.stale_at().is_some(), n >= 2);
            assert!(!repeated_failure());
        }
        assert_eq!((full.get(), lines.get()), (1, 5));
        r.publish(&health, note, || false).unwrap();
        assert!(health.stale_at().is_some());
        r.publish(&health, note, || {
            // The UI can run before the sender returns from tell().
            health.received(Instant::now(), 105);
            assert_eq!(health.stale_at(), None);
            true
        }).unwrap();
        assert_eq!(health.stale_at(), None);
        assert_eq!(lines.get(), 6);
    }

    #[test]
    fn an_identical_read_updates_the_age_and_a_late_callback_cannot_clear_a_failure() {
        let health = Freshness::default();
        let mut r = Recovery::default();
        let queued = Instant::now();
        health.received(queued, 100);
        health.checked.store(3700, Relaxed);
        let lines = RefCell::new(Vec::new());
        for _ in 0..2 {
            r.failed(&health, |s| lines.borrow_mut().push(s.to_owned()), Some(&std::io::Error::other("busy")));
        }
        health.received(queued, 101);
        assert_eq!(health.stale_at(), Some(3700));
        assert_eq!(lines.borrow()[0], "the reader stopped: busy");
    }

    #[test]
    fn a_failure_before_the_first_callback_still_marks_that_map_old() {
        let health = Freshness::default();
        let read_at = Instant::now() - Duration::from_secs(1);
        *health.failed.lock().unwrap() = Some(Instant::now());
        health.received(read_at, 100);
        assert_eq!(health.stale_at(), Some(100));
    }

    #[test]
    fn a_collector_panic_returns_control_to_the_reader_loop() {
        assert!(guarded(0, || panic!("provider failed")).is_err());
        assert!(!repeated_failure());
        assert_eq!(guarded(1, || 42).unwrap(), 42);
    }
}

/// Who the reader tells. `all` gets a whole tree, and `some` only the cards that say something else, when it can take them.
pub trait Tell: Send + Sync + 'static {
    fn all(&self, n: News) -> bool;
    fn some(&self, _cards: &[Says], _trust: &Trust) -> bool { false }
    /// A map that hides a name the window still shows didn't get there. Chats are only called what they are until one does.
    fn names_off(&self) {}
}
impl<F: Fn(News) -> bool + Send + Sync + 'static> Tell for F { fn all(&self, n: News) -> bool { self(n) } }

/// The map he came back to is made on a thread of its own, from the newest one the reader had.
static MISSED: AtomicBool = AtomicBool::new(false);
static BACK: (std::sync::Mutex<bool>, std::sync::Condvar) = (std::sync::Mutex::new(false), std::sync::Condvar::new());
/// The window is about to be drawn. If maps were left aside while it couldn't be seen, the newest is made now.
fn seen_again() {
    if MISSED.swap(false, SeqCst) { *held(&BACK.0) = true; BACK.1.notify_one() }
}

/// What the reader's maps go through on their way to the window.
struct Follower { before: load::Before, keeper: save::Keeper, policy: crate::early::Under, records: std::path::PathBuf, away: fn() -> bool, recovery: Recovery, mark: Option<u64>, built: Option<Instant>, latest: Option<(collect::Map, Instant)>, doubt: Option<collect::Things>, times: bool, spent: (u32, f32, u32, u32, u32, Instant, f64) }
impl Follower {
    fn new(before: load::Before) -> Follower {
        // PC_MAP_TIMING=1 writes what this costs to the log.
        Follower { before, keeper: save::Keeper::new(), policy: crate::early::Under::new(), records: std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".t3/userdata/statev2.sqlite"), away: pc::away, recovery: Recovery::default(), mark: None, built: None, latest: None, doubt: None, times: std::env::var_os("PC_MAP_TIMING").is_some(), spent: (0, 0., 0, 0, 0, Instant::now(), pc::spent()) }
    }
    /// One map, and whatever goes wrong with it. It never gets further than this, so the lock this is behind stays good.
    /// After a failure the next map goes to the window whole, whether it's minimized or not.
    fn publish(&mut self, map: &collect::Map, tell: &impl Tell, read_at: Instant) -> std::io::Result<()> {
        // A copy, so a crash that gets past this doesn't lose the count.
        let mut recovery = self.recovery.clone();
        self.doubt = Some(map.things.clone());
        let result = recovery.publish(&HEALTH, save::note, || {
            // At every read, minimized or not: a name that has just been hidden can be in the opening picture, and in an
            // older saved map that couldn't be deleted.
            self.policy.look();
            save::tidy();
            self.take(map, tell, read_at)
        });
        self.recovery = recovery;
        if result.is_err() { self.before.failed(); self.forget() }
        self.settle(tell);
        result
    }
    /// If the last map didn't get to the window and hides a name that's still on it, all the chats' names go now. Nobody
    /// knows when the next one gets through.
    fn settle(&mut self, tell: &impl Tell) {
        let Some(things) = &self.doubt else { return };
        let off = self.before.still_named(things);
        if off { tell.names_off() }
        // The names can be off the window already, and a chat that's hidden since still be in the saved map.
        self.keeper.hide(things, off);
        if off {
            *held(&HEALTH.failed) = Some(Instant::now());
            save::note("a map that hides a name didn't reach the window, so chats aren't named until one does");
            self.before.unnamed();
            self.forget();
            // One from before can have the name.
            self.latest = None;
        }
        self.doubt = None;
    }
    /// The next map goes to the window whole, even if nothing's new in it.
    fn forget(&mut self) { self.mark = None; self.before.refused() }

    /// True if the window took something new.
    fn take(&mut self, map: &collect::Map, tell: &impl Tell, read_at: Instant) -> bool {
        let t0 = Instant::now();
        self.latest = None;
        let mut trust = load::trust(map);
        check_store(&mut trust, &self.records);
        let Some(under) = save::checked(map) else { return false };
        trust.under = under;
        let (revision, tasks) = crate::schedule::latest();
        trust.schedule = tasks.as_deref().map(|r| matches!(r, crate::schedule::Report::Ready(_)));
        let mut mark = under ^ REVISION.load(Relaxed) ^ revision.rotate_left(27);
        mark ^= crate::tree::key(&format!("{}:{}:{}:{}:{}:{:?}", trust.live, trust.no_privacy, trust.no_records, trust.keep_saved, trust.why, (trust.outside_held, &trust.old)));
        if !trust.live && !trust.local_only { mark ^= trust.heard as u64 / 5 }
        // Only a whole tree that gets there says the map is up to date again, so one is sent though nothing's new in it.
        let last = self.mark.filter(|_| !HEALTH.waits_for(read_at));
        // Nobody sees the map while the window is minimized. A name that has to go still goes at once, and the map is
        // made once a minute, so the saved one is as new as ever. One that couldn't be saved is tried again at every read.
        if (self.away)() && last == Some(mark) && self.built.is_some_and(|b| b.elapsed() < Duration::from_secs(60)) && !self.keeper.owes && !self.before.hides(map) {
            self.latest = Some((map.clone(), read_at));
            MISSED.store(true, SeqCst);
            // He may have come back just before that was said.
            if (self.away)() { self.doubt = None; self.count(t0, 0); return false }
            MISSED.store(false, SeqCst);
            self.latest = None;
        }
        let got = load::grow_new(map, &mut self.before, last != Some(mark));
        let Some(tree) = self.before.shown() else { return false };
        // The rules can change while it's grown.
        if save::checked(map) != Some(under) { self.before.refused(); return false }
        self.built = Some(Instant::now());
        // Names can be verified on the next read even when no visible card changed.
        if trust.no_records { self.keeper.unavailable() }
        else { self.keeper.see(tree, map.time, map.sources.get("t3").is_some_and(|s| s.status == "ok"), under) }
        // Append after the reader has finished, so its card deltas still address the same indices.
        // The opening cache never gets the names of scheduled jobs.
        let whole = |mut tree: Tree| {
            if let Some(report) = &tasks { report.attach(&mut tree) }
            News { finder: Finder::new(&tree), tree, trust: trust.clone(), read_at }
        };
        let held = trust.keep_saved;
        let (how, taken) = match got {
            Grown::Same => (0, true),
            Grown::Cards(cards) => {
                if tell.some(&cards, &trust) { (1, true) } else { (2, tell.all(whole(tree.clone()))) }
            }
            Grown::Whole(tree) => (2, tell.all(whole(tree))),
        };
        // A transient settings lock can reject a tree during indexing.
        // Only suppress repeats once the window actually accepted it.
        if taken {
            self.mark = Some(mark);
            self.doubt = None;
            self.before.told(&map.things, held);
        } else { self.before.refused() }
        // What's on the screen, or is about to be, is as new as this map. A whole tree says so itself when it gets there.
        if taken && how < 2 { HEALTH.checked.fetch_max(read_when(read_at), Relaxed); }
        self.count(t0, how);
        taken && how > 0
    }
    fn count(&mut self, t: Instant, how: u8) {
        if !self.times { return }
        let s = &mut self.spent;
        (s.0, s.1) = (s.0 + 1, s.1 + t.elapsed().as_secs_f32());
        match how { 0 => s.2 += 1, 1 => s.3 += 1, _ => s.4 += 1 }
        if s.5.elapsed() < Duration::from_secs(20) { return }
        save::note(&format!("in {:.0} s: {} maps, {:.2} s on them, {} with nothing to show, {} with some cards, {} whole, {:.2} s of processor", s.5.elapsed().as_secs_f32(), s.0, s.1, s.2, s.3, s.4, pc::spent() - s.6));
        *s = (0, 0., 0, 0, 0, Instant::now(), pc::spent());
    }
}

/// Reads this PC for as long as the program runs. `tell` gets each map that differs from the last. `before` is the
/// tree from last time, so cards keep their places from one run to the next.
pub fn follow(before: load::Before, tell: impl Tell) {
    let (follower, tell) = (Arc::new(std::sync::Mutex::new(Follower::new(before))), Arc::new(tell));
    let (f, t) = (follower.clone(), tell.clone());
    std::thread::Builder::new().name("shown again".into()).stack_size(16 << 20).spawn(move || loop {
        let mut back = held(&BACK.0);
        while !*back { back = BACK.1.wait(back).unwrap_or_else(|e| e.into_inner()) }
        *back = false;
        drop(back);
        // This thread has to be there the next time he comes back.
        if guarded(0, || catch_up(&f, &*t)).is_err() { collect::check_now() }
    }).expect("a thread");
    std::thread::Builder::new().name("reader".into()).stack_size(16 << 20).spawn(move || {
        pc::rank(false);
        let f = || reader(&follower, &*tell);
        loop {
            // Whatever goes wrong in here, this thread goes on.
            let ended = guarded(0, || {
                let failures = f().recovery.failures;
                let got = guarded(failures, || collect::Collector::local().and_then(|mut c| c.watch_timed(Duration::from_secs(86_400), |map, read_at| pass(&follower, &*tell, map, read_at))));
                match got {
                    Ok(Ok(_)) => return true,
                    Ok(Err(e)) => f().recovery.failed(&HEALTH, save::note, Some(&e)),
                    Err(_) => f().recovery.failed(&HEALTH, save::note, None),
                }
                false
            });
            if ended.is_ok_and(|by_itself| by_itself) { continue }
            // The feed itself has stopped. Show the age during the restart.
            *held(&HEALTH.failed) = Some(Instant::now());
            f().forget();
            std::thread::sleep(Duration::from_secs(5));
        }
    }).expect("a thread");
}

/// One map from the reader.
fn pass(f: &std::sync::Mutex<Follower>, tell: &impl Tell, map: &collect::Map, read_at: Instant) -> std::io::Result<()> {
    reader(f, tell).publish(map, tell, read_at)
}
/// The reader's lock. A crash that got past `publish` left the last map halfway: the next one goes to the window whole, and
/// a name the last one hid goes now.
fn reader<'a>(f: &'a std::sync::Mutex<Follower>, tell: &impl Tell) -> std::sync::MutexGuard<'a, Follower> {
    f.lock().unwrap_or_else(|e| {
        f.clear_poison();
        let mut f = e.into_inner();
        f.before.failed();
        f.forget();
        if guarded(0, || f.settle(tell)).is_err() { f.doubt = None }
        f
    })
}

/// The newest map that was left aside while the window couldn't be seen.
fn catch_up(f: &std::sync::Mutex<Follower>, tell: &impl Tell) {
    let mut f = reader(f, tell);
    let Some((map, read_at)) = f.latest.take() else { return };
    // The reader brings a new one, and tries again for as long as it has to.
    if f.publish(&map, tell, read_at).is_err() { collect::check_now() }
}

/// One number for everything a tree shows. The same number means there's nothing new to draw.
#[cfg(test)]
pub(crate) fn same(t: &Tree) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    for n in &t.nodes { (n.key, n.hidden, &n.name, &n.say, &n.when, n.state as u8, n.par, n.usual, n.kids.len()).hash(&mut h) }
    h.finish()
}

/// The saved tree if there is one, and otherwise one card that says it's reading.
pub fn first() -> (Tree, Option<i64>) {
    if let Some((t, at)) = save::last() { return (t, Some(at)) }
    let mut t = Tree::default();
    t.add(crate::tree::NONE, "pc", crate::tree::What::Pc, crate::tree::Kind::Pc, "This PC".into(), 250.);
    t.nodes[0].say = "Reading what's here".into();
    (t, Some(0))
}

/// Whether a window put here could be seen and dragged: the screen it was on may be gone.
pub fn there(x: i32, y: i32, w: u32) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
    // SAFETY: asks Windows which screen a point is on.
    [w as i32 / 2, 80, w as i32 - 80].into_iter().any(|dx| unsafe { !MonitorFromPoint(POINT { x: x + dx, y: y + 16 }, MONITOR_DEFAULTTONULL).is_invalid() })
}

thread_local! {
    static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
    static FRAME: Cell<bool> = const { Cell::new(false) };
    static FIRST: Cell<bool> = const { Cell::new(true) };
    static NEWS: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    static MAP: RefCell<Option<slint::Weak<Main>>> = const { RefCell::new(None) };
    /// The window still holds a frame with names that have just been hidden. Only a frame drawn since clears it.
    static STALE: Cell<bool> = const { Cell::new(false) };
    /// What a timing run does once the map is up.
    static THEN: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
}

/// Before each frame: the window's real size and scale. The first frame is the first to know them, so only then can the
/// view be put back.
pub fn fit(ui: &Main, a: &mut App, (w, h): (u32, u32), put_back: &RefCell<Option<Option<save::Left>>>) {
    let scale = ui.window().scale_factor();
    let w = w.saturating_sub((ui.get_side() * scale).round() as u32);
    a.set_scale(scale);
    a.tick();
    if w > 0 && h > 0 && (w as f32, h as f32) != a.size {
        a.resize(w, h);
        if a.steer.happening { a.show_activity(ui) }
        if let Ok(i) = slint::Image::try_from(a.gpu.canvas.clone()) { ui.set_canvas(i) }
    }
    if let Some(left) = put_back.borrow_mut().take() {
        match left {
            Some(l) if a.saved != Some(0) => a.restore(l.place(), false),
            other => {
                if let Some(l) = other {
                    let p = l.place();
                    a.steer.moving = p.moving;
                    a.steer.laptop = p.laptop;
                    a.steer.happening = p.happening;
                    a.steer.current = p.current;
                    a.reproject();
                }
                a.hand = crate::hand::Hand::new(a.whole());
            }
        }
        show(ui, a);
    }
}

// The monitor reads only the settings, independently of long provider calls.
// The UI compares numbers in memory. A changed policy also invalidates the
// reader's duplicate check, even if the next valid tree looks like the old one.
static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
use std::sync::atomic::{AtomicBool, Ordering::{Relaxed, SeqCst}};

#[derive(Default)]
struct Slot {
    news: Option<News>,
    under: u64,
    /// Cards that say something else than in the last whole tree, and how far that can be trusted.
    cards: HashMap<u32, Says>,
    trust: Trust,
    /// No chat may be named until a newer map comes.
    off: bool,
    /// The window has the last whole tree the reader sent, or is about to get it. Only then can single cards go onto it.
    whole: bool,
}
type Pending = std::sync::Mutex<Slot>;
/// After a crash in here, what's waiting can be halfway through a change, so it goes, and the next map comes whole. What
/// went may have hidden a name the window shows, and nobody would send that again: the reader counts it as taken.
fn slot(p: &Pending) -> std::sync::MutexGuard<'_, Slot> {
    p.lock().unwrap_or_else(|e| {
        p.clear_poison();
        let mut s = e.into_inner();
        s.off |= s.news.is_some();
        REVISION.fetch_add(1, Relaxed);
        (s.news, s.cards, s.whole) = (None, HashMap::new(), false);
        s
    })
}

fn monitor(ui: slint::Weak<Main>, target: std::sync::Weak<Pending>) {
    std::thread::Builder::new().name("map privacy".into()).spawn(move || {
        let mut due = false;
        start_again(Duration::from_secs(1), &save::note, || {
            watch_settings(&target, &mut due, Duration::from_secs(1), &save::privacy, &|pending| {
                ui.upgrade_in_event_loop(move |ui| { show_pending(&ui, &pending); }).is_ok()
            }, &|| save::Keeper::new().unavailable())
        });
    }).expect("privacy monitor");
}

/// Runs this until it ends by itself. After a crash it says so and starts it again, so new settings are never missed for good.
fn start_again(rest: Duration, note: &dyn Fn(&str), mut f: impl FnMut()) {
    let mut crashes = 0u32;
    while std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut f)).is_err() {
        crashes = crashes.saturating_add(1);
        if crashes.is_power_of_two() { note(&format!("Watching the privacy settings crashed ({crashes} so far). It starts again.")) }
        std::thread::sleep(rest);
    }
}

/// `due` is a change that hasn't been passed on yet. It outlives a crash, or a change found just before one would be lost.
fn watch_settings(target: &std::sync::Weak<Pending>, due: &mut bool, rest: Duration, read: &dyn Fn() -> u64, tell: &dyn Fn(Arc<Pending>) -> bool, forget: &dyn Fn()) {
    while let Some(slot) = target.upgrade() {
        let held = || self::slot(&slot);
        let before = held().under;
        let mut now = read();
        if now == 0 && before != 0 {
            // A writer can briefly lock or truncate the file.
            std::thread::sleep(rest);
            now = read();
        }
        if now != before {
            let mut s = held();
            // A more recent verified delivery can win the race.
            if s.under != before { continue }
            *due = true;
            s.under = now;
            (s.whole, s.cards) = (false, HashMap::new());
            REVISION.fetch_add(1, Relaxed);
        }
        if *due {
            if !tell(slot.clone()) { break }
            // The source reader may be stalled. Remove names from an old
            // save only for a confirmed new policy, never for a read error.
            if now != 0 { forget() }
            *due = false;
        }
        drop(slot);
        std::thread::sleep(rest);
    }
}

/// A rule can hide a parent, any of its helpers and their files. The window
/// doesn't know every parent, so withhold all of those until a checked read.
pub(crate) fn withhold(a: &mut App, under: u64) {
    let mut tree = a.tree.clone();
    for i in 0..tree.nodes.len() {
        let parent = tree.nodes[i].par;
        let held = parent != crate::tree::NONE && tree.nodes[parent as usize].hidden;
        let n = &mut tree.nodes[i];
        if held || save::from_chat(n.what) {
            n.name = n.what.private().into();
            n.say.clear();
            n.path = None;
            n.logo = None;
            n.hidden = true;
            n.state = crate::tree::State::Quiet;
        }
    }
    tree.heat();
    let finder = Finder::new(&tree);
    a.arrive(tree, finder, Trust { under, no_privacy: under == 0, no_records: true, ..Default::default() });
}

fn show_pending(ui: &Main, pending: &Pending) -> bool {
    let (next, under, cards, trust, off) = {
        let mut slot = slot(pending);
        (slot.news.take(), slot.under, std::mem::take(&mut slot.cards), slot.trust.clone(), std::mem::take(&mut slot.off))
    };
    let Some(app) = APP.with_borrow(|a| a.clone()) else { return false };
    let had = next.is_some();
    let off = off && app.borrow().saved != Some(0);
    if off {
        let mut a = app.borrow_mut();
        // It says how old the map is, and the saved one is as old as when it was kept.
        if let Some(at) = a.saved { HEALTH.checked.fetch_max(at, Relaxed); }
        withhold(&mut a, under);
    }
    if let Some(next) = next.filter(|n| n.trust.under == under) {
        receive(ui, &app, next, Duration::from_secs(120));
    } else if !off {
        let mut a = app.borrow_mut();
        if !had && !cards.is_empty() && trust.under == under && a.trust.under == under {
            let seen = a.say(cards.into_values(), trust);
            drop(a);
            show(ui, &app.borrow());
            crate::library::heard(ui);
            if seen { ui.window().request_redraw() }
            return true
        }
        if a.trust.under == under || a.saved == Some(0) { return false }
        withhold(&mut a, under);
    }
    show(ui, &app.borrow());
    crate::library::heard(ui);
    ui.window().request_redraw();
    true
}

/// Brings the window a map the way the reader does, or with none takes the names away.
#[cfg(test)]
pub(crate) fn bring(ui: &Main, app: &Rc<RefCell<App>>, tree: Option<Tree>) {
    let trust = Trust { live: true, heard: load::now(), under: 7, ..Default::default() };
    app.borrow_mut().trust.under = 7;
    APP.set(Some(app.clone()));
    let off = tree.is_none();
    let news = tree.map(|tree| News { finder: Finder::new(&tree), tree, trust: trust.clone(), read_at: Instant::now() });
    assert!(show_pending(ui, &Pending::new(Slot { news, under: 7, cards: HashMap::new(), trust, off, whole: !off })));
    APP.take();
}

/// Takes what the reader found to the window.
pub(crate) struct Post { slot: Arc<Pending>, ui: slint::Weak<Main>, watching: bool }
impl Post {
    fn wake(&self) {
        let slot = self.slot.clone();
        let _ = self.ui.upgrade_in_event_loop(move |ui| { show_pending(&ui, &slot); });
    }
}
impl Tell for Post {
    fn names_off(&self) {
        let mut s = slot(&self.slot);
        // What's waiting there can have the name too.
        (s.news, s.cards, s.whole, s.off) = (None, HashMap::new(), false, true);
        drop(s);
        self.wake();
    }
    fn all(&self, news: News) -> bool {
        // Called by the reader, after indexing. A result based on a previous
        // policy must not displace a newer tree already waiting for the UI.
        if self.watching && save::privacy() != news.trust.under { return false }
        let mut s = slot(&self.slot);
        if news.trust.under == 0 && s.under != 0 { return false }
        s.under = news.trust.under;
        let waiting = s.news.is_some() || !s.cards.is_empty();
        // A part of T3's list can be kept for later, and then it isn't the tree on the screen.
        (s.whole, s.cards) = (!news.trust.keep_saved, HashMap::new());
        s.news = Some(news);
        drop(s);
        if !waiting { self.wake() }
        true
    }
    fn some(&self, cards: &[Says], trust: &Trust) -> bool {
        if self.watching && save::privacy() != trust.under { return false }
        let mut s = slot(&self.slot);
        if !s.whole || s.under != trust.under { return false }
        if let Some(n) = &mut s.news {
            // The tree they belong to hasn't been taken yet.
            for c in cards { let i = c.i; c.clone().put(&mut n.tree.nodes[i as usize]); n.finder.hear(&n.tree, i) }
            n.trust = trust.clone();
            return true
        }
        let waiting = !s.cards.is_empty();
        s.cards.extend(cards.iter().map(|c| (c.i, c.clone())));
        s.trust = trust.clone();
        drop(s);
        if !waiting { self.wake() }
        true
    }
}

#[cfg(test)]
pub(crate) fn deliveries(ui: slint::Weak<Main>, app: Rc<RefCell<App>>) -> (impl Fn(News) -> bool + Send + Sync, slint::Timer) {
    let (post, age) = posts(ui, app);
    (move |n| post.all(n), age)
}

/// A stalled event loop must not retain a whole tree and search index per change.
/// An occupied slot means the one callback that will take it is already on its way.
pub(crate) fn posts(ui: slint::Weak<Main>, app: Rc<RefCell<App>>) -> (Post, slint::Timer) {
    APP.set(Some(app.clone()));
    let pending = Arc::new(Pending::default());
    let watching = app.borrow().saved.is_some();
    if watching {
        let initial = save::verified();
        app.borrow_mut().trust.under = initial;
        slot(&pending).under = initial;
        monitor(ui.clone(), Arc::downgrade(&pending));
    }
    let (slot, u) = (pending.clone(), ui.clone());
    let age = slint::Timer::default();
    age.start(slint::TimerMode::Repeated, Duration::from_secs(5), move || {
        let Some(ui) = u.upgrade() else { return };
        // Recover even the last change if a posted wake-up never arrived.
        // A late callback will find the slot empty.
        if show_pending(&ui, &slot) { return }
        let a = app.borrow();
        if (a.steer.happening || a.steer.compact) && !a.steer.laptop { crate::day::request(); }
        if (!a.trust.live && !a.trust.local_only) || a.saved.is_some() || stale_at().is_some() { show(&ui, &a) }
        else if a.steer.laptop { ui.set_copy_age(crate::laptop::age(&a.tree, load::now()).into()); }
    });
    (Post { slot: pending, ui, watching }, age)
}

pub fn receive_day(day: Option<Arc<crate::day::Day>>) {
    APP.with_borrow(|a| MAP.with_borrow(|weak| {
        let (Some(app), Some(ui))=(a,weak.as_ref().and_then(|w| w.upgrade())) else { return };
        let mut a=app.borrow_mut();
        a.steer.day=day;
        if a.update_hours() && !ui.get_library() && !a.steer.happening && !a.steer.laptop { ui.window().request_redraw() }
        if a.steer.happening { a.show_activity(&ui) }
    }));
}

pub fn run() {
    // One opening waited 3.9 s before `start` below, and nothing said if that was Windows or this program.
    pc::step("in our code");
    let Some(host) = Host::start() else { return };
    pc::step("the only map");
    crate::early::start(&host);
    pc::step("picture asked for");
    let rows = std::env::args().nth(1).as_deref() == Some("time-rows");
    FRAME.set(host.test && !rows);
    crate::press::lands_where_it_is();
    pc::rank(true);
    // Last time's map is big, so it's read while the graphics card starts.
    let reading = std::thread::Builder::new().name("saved map".into()).stack_size(16 << 20).spawn(|| {
        pc::rank(true);
        let (tree, saved) = first();
        pc::step("tree");
        let (finder, before) = (Finder::new(&tree), load::Before::of(&tree));
        (tree, saved, finder, before, pc::age())
    }).expect("a thread");
    let start = pc::age();
    let start_mem = pc::memory().1;
    let card = Card::open();
    let card_mem = pc::memory().1;
    let carded = pc::age();
    let backend = card.adapter.get_info().backend;
    slint::BackendSelector::new().require_wgpu_30(slint::wgpu_30::WGPUConfiguration::Manual { instance: card.instance.clone(), adapter: card.adapter.clone(), device: card.device.clone(), queue: card.queue.clone() }).select().expect("Slint's window");
    let to: Arc<OnceLock<slint::Weak<Main>>> = Default::default();
    let t = to.clone();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || if let Some(u) = t.get() { let _ = u.upgrade_in_event_loop(|u| u.window().request_redraw()); });
    let left = save::left();
    let windowed = pc::age();
    let (tree, saved, finder, before, read) = reading.join().expect("last time's map");
    let data_mem = pc::memory().1;
    let gpu = Gpu::new(&card.device, &card.queue, (1600, 1000));
    let gpu_mem = pc::memory().1;
    let mut app = App::new(gpu, tree, finder, HashMap::new(), wake);
    if host.test { save::note(&format!("private MiB start {start_mem:.1}, device and concurrent read {card_mem:.1}, data {data_mem:.1}, GPU {gpu_mem:.1}, app {:.1}", pc::memory().1)) }
    app.light = left.as_ref().is_some_and(|l| l.light);
    app.saved = saved;
    let (ui, app) = stage(app);
    let staged = pc::age();
    let _ = to.set(ui.as_weak());
    let win = ui.window();
    let mut full = true;
    // A size of its own first: without one, Slint gives the full window its usual size a moment later.
    win.set_size(slint::PhysicalSize::new(1600, 1000));
    if let Some((x, y, w, h, m)) = left.as_ref().and_then(|l| l.window) {
        full = m;
        if w > 300 && h > 200 { win.set_size(slint::PhysicalSize::new(w, h)); if there(x, y, w) { win.set_position(slint::PhysicalPosition::new(x, y)) } }
    }
    if full { win.set_maximized(true) }

    let put_back = Rc::new(RefCell::new(Some(left)));
    let (a, u) = (app.clone(), ui.as_weak());
    let mut opened = false;
    // A picture of the map has been up since soon after the start, or it never will be.
    let early = crate::early::decide();
    if early { crate::early::unseen() }
    let mut frames = 0;
    let prepared = pc::age();
    let (mut setup, mut start_frame, mut sized, mut drawn) = (0., 0., 0., 0.);
    win.set_rendering_notifier(move |s, _| {
        let Some(ui) = u.upgrade() else { return };
        match s {
            slint::RenderingState::RenderingSetup => { setup = pc::age(); if early { crate::early::behind() } }
            slint::RenderingState::BeforeRendering => {
                crate::library::sized(&ui);
                crate::roadmap::sized(&ui);
                seen_again();
                if !opened { start_frame = pc::age() }
                let size = ui.window().size();
                let mut a = a.borrow_mut();
                if !opened && !checked(&mut a) { show(&ui, &a) }
                fit(&ui, &mut a, (size.width, size.height), &put_back);
                if a.hear() { show(&ui, &a) }
                if !opened { sized = pc::age() }
                // Behind the Library the map isn't drawn, except the first time, which puts him back where he was.
                if ui.get_library() && opened { return }
                a.draw();
                if !opened { drawn = pc::age() }
                frame(&ui, &a);
            }
            slint::RenderingState::AfterRendering => {
                let a = a.borrow();
                let _ = a.gpu.device.poll(crate::wgpu::PollType::Poll);
                if !std::mem::replace(&mut opened, true) {
                    save::note(&format!("open after {:.0} ms: started {start:.0}, card {carded:.0}, window {windowed:.0}, last map {read:.0}, staged {staged:.0}, prepared {prepared:.0}, setup {setup:.0}, before {start_frame:.0}, sized {sized:.0}, drawn {drawn:.0}, built {:.1}, sent {:.1}, {backend:?}; {}", pc::age(), a.last.build_us / 1000., a.last.send_us / 1000., pc::steps()));
                }
                if host.test && FRAME.replace(false) {
                    // AfterRendering is before present in FemtoVG. Post back to
                    // the loop, finish the GPU queue, then wait for composition.
                    let click_ui = ui.as_weak();
                    let _ = slint::invoke_from_event_loop(move || {
                        APP.with_borrow(|a| a.as_ref().unwrap().borrow().gpu.finish());
                        ready::presented();
                        let (rss, private) = pc::memory();
                        save::note(&format!("composed at {:.1} ms, entry {:.1} ms, open working set {rss:.1} MiB private {private:.1} MiB", pc::age(), host.entry));
                        if host.cold { if !early { let _ = slint::quit_event_loop(); } return }
                        if host.practice {
                            let ui = click_ui.unwrap();
                            let active = ui.get_library();
                            if ui.get_roadmap() {
                                save::note(if ui.global::<crate::Road>().get_calendar() { "practice page --calendar" } else { "practice page --roadmap" });
                            }
                            save::note(&format!("practice pid {} library {active}, foreground {}", std::process::id(), ready::is_front()));
                            host.ack();
                            return
                        }
                        let ui = click_ui.unwrap();
                        // The map isn't there to click behind the Library.
                        if ui.get_library() { FIRST.set(false); host.ack(); return }
                        let (i, pos) = APP.with_borrow(|a| ready::click(&ui, &a.as_ref().unwrap().borrow()));
                        slint::Timer::single_shot(Duration::from_millis(90), move || {
                            let picked = APP.with_borrow(|a| a.as_ref().unwrap().borrow().picked);
                            save::note(&format!("no-motion click expected {i}, picked {picked:?}, pass {}", picked == Some(i)));
                            ready::post_click(pos);
                            slint::Timer::single_shot(Duration::from_millis(230), move || {
                                let activated = APP.with_borrow(|a| {
                                    let a = a.as_ref().unwrap().borrow();
                                    a.picked == Some(i) && a.steer.said.as_ref().is_some_and(|(s, _)| s.contains("External actions are off"))
                                });
                                save::note(&format!("double activation {activated}"));
                                if !FIRST.replace(false) { host.ack() }
                            });
                        });
                    });
                }
                // What's said about a frame goes on the next, so the second one is the same as the picture.
                frames += 1;
                if early && frames == 1 { ui.window().request_redraw() }
                if early && frames == 2 { crate::early::stood(&ui, &a) }
                if early && (frames == 2 || STALE.take()) { let _ = slint::invoke_from_event_loop(swap); }
                if a.active() && !ui.get_library() { ui.window().request_redraw() }
            }
            _ => {}
        }
    }).expect("drawing");

    MAP.set(Some(ui.as_weak()));
    let (tell, age) = posts(ui.as_weak(), app.clone());
    let _tasks = if host.test { None } else { crate::schedule::start() };
    let news = move || follow(before, tell);
    // Everything stays where the picture has it until what he did on the picture is done.
    if early && host.cold { THEN.set(Some(Box::new(|| {
        let said = APP.with_borrow(|a| { let a = a.as_ref().unwrap().borrow(); format!("picked {:?}, looking for {:?}, zoom {:.3} going to {:.3}, all {}, chats named {}, said {:?}", a.picked.map(|i| a.tree.nodes[i as usize].id.to_string()), a.steer.finding.then_some(&a.steer.typed), a.hand.cam.zoom(), a.hand.to.zoom(), a.steer.all, a.tree.nodes.iter().filter(|n| n.what == crate::tree::What::Chat && n.name != n.what.word()).count(), a.steer.said) });
        save::note(&format!("swapped after {:.1} ms: {said}; {}", pc::age(), pc::steps()));
        // Long enough to be filmed.
        slint::Timer::single_shot(Duration::from_millis(400), || { let _ = slint::quit_event_loop(); });
    }))) }
    if host.test {} else if early { NEWS.set(Some(Box::new(news))) } else { news() }
    // In case the second frame never comes, such as when the map opens minimized.
    if early { slint::Timer::single_shot(Duration::from_secs(3), swap) }

    show(&ui, &app.borrow());
    // Where he left it, saved now and then in case the PC goes off, and again on closing.
    let (a, u) = (app.clone(), ui.as_weak());
    let store = move |closing: bool| {
        let Some(u) = u.upgrade() else { return };
        let w = u.window();
        // Hiding can discard the native window. Read its bounds first, then
        // get it off screen before any disk write or graphics driver shutdown.
        let (p, s) = (w.position(), w.size());
        let bounds = (!w.is_minimized() && s.width > 0).then(|| (p.x, p.y, s.width, s.height, w.is_maximized()));
        if closing { let _ = u.hide(); }
        if host.test && !host.practice { return }
        if bounds.is_some() { save::leave(&a.borrow().place(), bounds) }
    };
    let s = store.clone();
    let mut was = 0;
    let a = app.clone();
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(20), move || { let n = a.borrow().frame(); if n != was { was = n; s(false) } });
    let u = ui.as_weak();
    let listener = host.listen(move |request| {
        let _ = u.upgrade_in_event_loop(move |ui| match request {
            Request::Open(page) => {
                crate::early::wanted();
                switch(&ui, page);
                FRAME.set(host.test);
                ready::front();
                ui.window().request_redraw();
                if !host.test { host.ack() }
            }
            Request::Minimize => {
                ui.window().set_minimized(true);
                host.ack();
            }
            Request::Quit => { let _ = slint::quit_event_loop(); }
        });
    });
    let listener = Rc::new(Cell::new(Some(listener)));
    let finish = move |closing| {
        if let Some(listener) = listener.take() {
            // A racing launch reads left.json once, as soon as it owns the
            // window. Publish our final view before handing it the mutex.
            store(closing);
            save::over();
            host.close(listener);
            // In here, since the program may end right after this.
            if !host.test || host.practice { crate::early::later(host.prefix()) }
            return true
        }
        false
    };
    let close = finish.clone();
    win.on_close_requested(move || {
        if !close(true) { return slint::CloseRequestResponse::KeepWindowShown }
        // A hidden window can keep dispatching reader updates indefinitely.
        // Don't depend on the event loop ending after the last window hides.
        std::process::exit(0)
    });
    switch(&ui, host.page);
    if rows { ready::rows(ui.as_weak()) }
    if let Err(e) = ui.run() { save::note(&format!("couldn't open the window: {e}")) }
    finish(false);
    APP.take();
    MAP.take();
    drop((timer, age, finish, ui, app));
    // The reader's threads have nothing to finish.
    std::process::exit(0)
}

/// The saved map's names were checked when it was read. If the privacy settings have changed since, it's read again, and
/// chats are only called what they are until T3's own list comes. False if that happened.
fn checked(a: &mut App) -> bool {
    if a.saved.is_none_or(|t| t == 0) || save::names_held() != 0 || save::still_verified() { return true }
    let (tree, saved) = first();
    let finder = Finder::new(&tree);
    a.arrive(tree, finder, Trust::default());
    a.saved = saved;
    save::note("the privacy settings changed during the start, so the saved names are held back");
    false
}

/// The map takes the picture's place, once.
fn swap() {
    let Some(app) = APP.with_borrow(|a| a.clone()) else { return };
    let Some(ui) = MAP.with_borrow(|u| u.as_ref().and_then(|u| u.upgrade())) else { return };
    if !checked(&mut app.borrow_mut()) { show(&ui, &app.borrow()); crate::library::heard(&ui); STALE.set(true) }
    if STALE.get() {
        // It stays out of sight until it's drawn without those names. The timer only asks again: it proves nothing.
        ui.window().request_redraw();
        slint::Timer::single_shot(Duration::from_secs(1), swap);
        return
    }
    crate::early::finish(&ui, &app);
    show(&ui, &app.borrow());
    ui.window().request_redraw();
    if let Some(news) = NEWS.take() { news() }
    if let Some(then) = THEN.take() { then() }
}

// Which of the two views a launch asked for.
pub(crate) fn switch(ui: &Main, page: ready::Page) {
    match page {
        ready::Page::Map | ready::Page::Library => crate::library::switch(ui, page == ready::Page::Library),
        ready::Page::Roadmap | ready::Page::Calendar => crate::roadmap::launch(page == ready::Page::Calendar),
    }
}

/// What the reader does with each map: nothing when nothing's new, some cards when none moved, a whole tree otherwise.
/// While the window's away it waits, but a name that has to go still goes at once.
#[test]
fn a_map_goes_to_the_window_only_when_it_has_to() {
    use std::os::windows::process::CommandExt;
    use std::sync::Mutex;
    const FIXTURE: &str = "PC_MAP_FOLLOW_FIXTURE";
    let Some(home) = std::env::var_os(FIXTURE) else {
        let home = std::env::temp_dir().join(format!("pc-map-follow-{}", std::process::id()));
        std::fs::create_dir(&home).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "window::a_map_goes_to_the_window_only_when_it_has_to", "--nocapture"]).creation_flags(0x08000000).env(FIXTURE, &home).env("USERPROFILE", &home).env("LOCALAPPDATA", &home).status();
        std::fs::remove_dir_all(home).unwrap();
        assert!(result.unwrap().success());
        return
    };
    assert_eq!(std::env::var_os("USERPROFILE"), Some(home));
    #[derive(Default)]
    struct Heard { all: Vec<Tree>, some: Vec<Vec<Says>>, deaf: bool, crash: u32 }
    struct Ear(Mutex<Heard>);
    impl Ear { fn crash(&self) { let now = { let mut h = self.0.lock().unwrap(); let c = h.crash > 0; h.crash -= c as u32; c }; if now { panic!("made up") } } }
    impl Tell for Ear {
        fn all(&self, n: News) -> bool { self.crash(); let mut h = self.0.lock().unwrap(); if h.deaf { return false } h.all.push(n.tree); true }
        fn some(&self, cards: &[Says], _: &Trust) -> bool { self.crash(); let mut h = self.0.lock().unwrap(); if h.deaf { return false } h.some.push(cards.to_vec()); true }
    }
    let ear = Ear(Default::default());
    // How many whole trees, and how many times some cards, since the last look.
    let heard = || { let mut h = ear.0.lock().unwrap(); (std::mem::take(&mut h.all), std::mem::take(&mut h.some)) };
    let counts = || { let (a, s) = heard(); (a.len(), s.len()) };
    static AWAY: AtomicBool = AtomicBool::new(false);
    let mut f = Follower { away: || AWAY.load(SeqCst), ..Follower::new(load::Before::default()) };
    let mut map = crate::app::steady::cost::made_up_map(load::now());
    let at = map.things.iter().position(|t| t.id == "chat:demo:c5").unwrap();
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert_eq!(counts(), (1, 0));
    // None of these files are there. That's found out on another thread, and is news of its own.
    loop {
        load::disk_done();
        let told = load::disk_news();
        f.publish(&map, &ear, Instant::now()).unwrap();
        load::disk_done();
        if load::disk_news() == told { break }
    }
    counts();
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert_eq!(counts(), (0, 0), "nothing new");
    map.things[at].state = "waiting on him";
    f.publish(&map, &ear, Instant::now()).unwrap();
    let (all, some) = heard();
    assert_eq!((all.len(), some.len()), (0, 1), "only what cards say");
    assert!(some[0].len() < 30 && some[0].iter().any(|c| c.words.id.as_ref() == "chat:demo:c5"));
    // The window can't take them. The next map brings everything, though nothing's new in it.
    ear.0.lock().unwrap().deaf = true;
    map.things[at].state = "running";
    f.publish(&map, &ear, Instant::now()).unwrap();
    ear.0.lock().unwrap().deaf = false;
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert_eq!(counts(), (1, 0), "a refused tree is told again");

    AWAY.store(true, SeqCst);
    map.things[at].state = "waiting on him";
    // An older saved map that couldn't be deleted can hold a name that's hidden now, so it goes even now.
    let (kept, older) = (save::folder().join("last.map"), save::folder().join("last.json"));
    std::fs::write(&older, "made up").unwrap();
    std::fs::File::options().write(true).open(&older).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(60)).unwrap();
    std::fs::write(&kept, save::a_small_one()).unwrap();
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert!(!older.exists() && kept.exists());
    std::fs::remove_file(kept).unwrap();
    assert_eq!(counts(), (0, 0), "nobody's looking");
    assert!(MISSED.load(SeqCst) && f.latest.is_some());
    map.things[at].name = "Private chat".into();
    f.publish(&map, &ear, Instant::now()).unwrap();
    let (all, _) = heard();
    assert_eq!(all.len(), 1, "a hidden name goes at once");
    assert!(all[0].nodes.iter().any(|n| n.id.as_ref() == "chat:demo:c5" && n.hidden && !n.name.contains("garden")));
    map.things[at + 1].state = "waiting on him";
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert_eq!(counts(), (0, 0));
    // He comes back.
    AWAY.store(false, SeqCst);
    let f = Mutex::new(f);
    catch_up(&f, &ear);
    let mut f = f.into_inner().unwrap();
    assert_eq!(counts(), (0, 1));
    assert!(f.latest.is_none());
    AWAY.store(true, SeqCst);
    map.things[at + 2].state = "waiting on him";
    f.built = Instant::now().checked_sub(Duration::from_secs(61));
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert_eq!(counts(), (0, 1), "once a minute, for the saved map");
    // A save that couldn't be written may still name something that's hidden now, so it doesn't wait for the minute.
    f.keeper.owes = true;
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert!(f.latest.is_none() && counts() == (0, 0));
    f.keeper.owes = false;
    f.publish(&map, &ear, Instant::now()).unwrap();
    assert!(f.latest.is_some() && counts() == (0, 0));

    // It crashes while he's away, more than once. The map isn't called live again until the window has a whole new one,
    // and that comes though he's still away and nothing's new in it.
    let order = f.before.shown().unwrap().nodes.iter().map(|n| n.key).collect::<Vec<_>>();
    let again = |f: &mut Follower, map: &collect::Map| f.publish(map, &ear, Instant::now());
    HEALTH.received(Instant::now(), load::now());
    ear.0.lock().unwrap().crash = 2;
    for n in 1..=2 {
        map.things[at + 3].state = if n == 1 { "waiting on him" } else { "failed" };
        // A name that's hidden is what makes it go to the window at all while he's away.
        map.things[at + 10 + n].name = "Private chat".into();
        assert_eq!(again(&mut f, &map).unwrap_err().kind(), std::io::ErrorKind::Interrupted);
        assert!(HEALTH.stale_at().is_some(), "failure {n}: a name had to go, so it isn't called live");
    }
    again(&mut f, &map).unwrap();
    let (all, _) = heard();
    assert_eq!((all.len(), f.recovery.failures), (1, 0));
    let still: Vec<u64> = all[0].nodes.iter().map(|n| n.key).collect();
    let at_first: HashMap<u64, usize> = order.iter().enumerate().map(|(i, k)| (*k, i)).collect();
    let places: Vec<usize> = still.iter().filter_map(|k| at_first.get(k).copied()).collect();
    let moved = places.windows(2).filter(|w| w[0] > w[1]).count();
    assert!(moved < 5, "{moved} cards changed places after a crash");
    HEALTH.received(Instant::now(), load::now());
    assert_eq!(HEALTH.stale_at(), None);

    // It crashes on the way back to the window. The reader isn't held up by that, and the next map gets through.
    map.things[at + 4].state = "waiting on him";
    again(&mut f, &map).unwrap();
    assert!(f.latest.is_some() && counts() == (0, 0));
    ear.0.lock().unwrap().crash = 1;
    AWAY.store(false, SeqCst);
    let f = Mutex::new(f);
    catch_up(&f, &ear);
    assert_eq!((ear.0.lock().unwrap().crash, f.lock().unwrap().recovery.failures), (0, 1));
    again(&mut f.lock().expect("the lock is still good"), &map).unwrap();
    assert_eq!(counts(), (1, 0));

    // The reader stops while he's away with a map left aside. He comes back to that map, and it isn't called live.
    let mut f = f.into_inner().unwrap();
    AWAY.store(true, SeqCst);
    map.things[at + 5].state = "waiting on him";
    let read_at = Instant::now();
    f.publish(&map, &ear, read_at).unwrap();
    assert!(f.latest.is_some());
    std::thread::sleep(Duration::from_millis(5));
    *HEALTH.failed.lock().unwrap() = Some(Instant::now());
    f.forget();
    AWAY.store(false, SeqCst);
    let f = Mutex::new(f);
    catch_up(&f, &ear);
    assert_eq!(counts(), (1, 0));
    HEALTH.received(read_at, load::now());
    assert!(HEALTH.stale_at().is_some());

    // The first map read after that has nothing new in it. It still goes whole, because only a whole one that has reached
    // the window ends "out of date". Until it's there, the map from before the failure still can't end it.
    let mut f = f.into_inner().unwrap();
    for away in [false, true] {
        AWAY.store(away, SeqCst);
        let fresh = Instant::now();
        f.publish(&map, &ear, fresh).unwrap();
        assert_eq!(counts(), (1, 0), "nothing new, read after the failure, away {away}");
        HEALTH.received(read_at, load::now());
        assert!(HEALTH.stale_at().is_some());
        HEALTH.received(fresh, load::now());
        assert_eq!(HEALTH.stale_at(), None);
        // After that there's nothing to say again.
        f.publish(&map, &ear, Instant::now()).unwrap();
        assert_eq!(counts(), (0, 0));
        std::thread::sleep(Duration::from_millis(5));
        *HEALTH.failed.lock().unwrap() = Some(Instant::now());
    }
}

/// What one change costs between the reader and the window, by part, in processor time of this thread. LOCALAPPDATA and
/// USERPROFILE have to be a folder of the test's own, because it saves the map.
#[test]
#[ignore = "a measurement, not a check"]
fn cost_of_one_change() {
    assert!(std::env::var("LOCALAPPDATA").unwrap().contains("made-up"));
    struct Ear;
    impl Tell for Ear { fn all(&self, _: News) -> bool { true } fn some(&self, _: &[Says], _: &Trust) -> bool { true } }
    fn used() -> f64 {
        use windows::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentThread, GetThreadTimes}};
        let [mut a, mut b, mut k, mut u] = [FILETIME::default(); 4];
        // SAFETY: four plain structs for this thread.
        unsafe { GetThreadTimes(GetCurrentThread(), &mut a, &mut b, &mut k, &mut u) }.unwrap();
        [k, u].iter().map(|t| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 1e4).sum()
    }
    // Windows counts a thread's time in steps of about 16 ms, so each part runs many times.
    fn part(what: &str, n: u32, mut f: impl FnMut(u32)) {
        let (at, was) = (Instant::now(), used());
        for i in 0..n { f(i) }
        println!("{what:<46} {:>8.3} ms of processor, {:>8.3} ms by the clock", (used() - was) / n as f64, at.elapsed().as_secs_f64() * 1e3 / n as f64);
    }
    let mut f = Follower { away: || false, ..Follower::new(load::Before::default()) };
    let mut map = crate::app::steady::cost::made_up_map(load::now());
    let at = map.things.iter().position(|t| t.id == "chat:demo:c5").unwrap();
    for _ in 0..3 { f.publish(&map, &Ear, Instant::now()).unwrap(); load::disk_done(); }
    println!("{} things, {} cards", map.things.len(), f.before.shown().unwrap().nodes.len());
    part("a map with one new state", 200, |i| { map.things[at].state = if i % 2 == 0 { "waiting on him" } else { "running" }; f.publish(&map, &Ear, Instant::now()).unwrap() });
    part("a map with nothing new", 200, |_| f.publish(&map, &Ear, Instant::now()).unwrap());
    part("  the rules checked once", 200, |_| { save::checked(&map); });
    part("  growing it, one new state", 200, |i| { map.things[at].state = if i % 2 == 0 { "waiting on him" } else { "running" }; load::grow_new(&map, &mut f.before, false); });
    let tree = f.before.shown().unwrap();
    let mut saved = vec![];
    part("the save, once a minute: put together", 20, |_| saved = save::packed(tree, map.time, 1).unwrap());
    part("  and written", 20, |_| std::fs::write(save::folder().join("cost.json"), &saved).unwrap());
    println!("  {:.1} MB", saved.len() as f64 / 1e6);
    part("whether a hidden name was saved, at every map", 200, |_| { std::hint::black_box(tree.nodes.iter().any(|n| n.hidden && n.key == 1)); });
    part("a whole copy of the tree, let go again", 20, |_| drop(std::hint::black_box(tree.clone())));
    part("the finder for a whole tree", 10, |_| drop(std::hint::black_box(Finder::new(tree))));
    part("copying the map with one row changed", 50, |_| { let mut m = map.clone(); m.things[at].state = "running"; });
}

/// Runs a test again in a program of its own, with a made-up home. In there it gives that home.
#[cfg(test)]
fn away_from_home(test: &str) -> Option<std::path::PathBuf> {
    use std::os::windows::process::CommandExt;
    const FIXTURE: &str = "PC_MAP_NAMES_FIXTURE";
    if let Some(home) = std::env::var_os(FIXTURE) {
        assert!(std::env::var_os("USERPROFILE").as_ref() == Some(&home) && std::env::var_os("LOCALAPPDATA").as_ref() == Some(&home));
        return Some(home.into())
    }
    let home = std::env::temp_dir().join(format!("pc-map-{test}-{}", std::process::id()));
    std::fs::create_dir(&home).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", &format!("window::{test}"), "--nocapture"]).creation_flags(0x08000000).env(FIXTURE, &home).env("USERPROFILE", &home).env("LOCALAPPDATA", &home).status();
    std::fs::remove_dir_all(home).unwrap();
    assert!(result.unwrap().success());
    None
}

/// Two made-up chats in a project, read under these settings.
#[cfg(test)]
const NO_RULES: &str = r#"{"prefixes":[],"keep":[]}"#;
#[cfg(test)]
fn two_chats(first: &str) -> collect::Map {
    use collect::{Map, Source, Thing};
    let now = load::now();
    let row = |id: &str, parent: Option<&str>, kind, name: &str, state| Thing { id: id.into(), name: name.into(), parent: parent.map(Into::into), kind, state, proof: "sample", source: "t3".into(), time: now, facts: vec![] };
    let things = vec![row("pc", None, "pc", "This PC", "snapshot"), row("projects", Some("pc"), "area", "Projects", "area"), row("project:garden", Some("projects"), "project", "Garden", "unknown"),
        row("chat:demo:1", Some("project:garden"), "chat", first, "idle"), row("chat:demo:2", Some("project:garden"), "chat", "Marigold", "idle")];
    let ok = Source { record: "made up".into(), time: now, checked: now, ttl: 30, status: "ok", reason: None };
    Map { version: 2, time: now, sources: ["shell", "t3"].map(|k| (k.to_string(), ok.clone())).into(), things: things.into(), links: Default::default(), counts: Default::default(), homes: Default::default(), paths: Default::default(),
        // The checksum of NO_RULES.
        privacy_digest: Some("fd6aba5f156520626863377bf5672c241aa2c49343ceaf5d6f237a6ddfc92e70".into()) }
}

/// A chat becomes private, and the map that says so never gets to the window. Its name has to go all the same, from the
/// window and from the saved map, though no other map comes.
#[test]
fn a_name_goes_though_the_map_that_hides_it_fails() {
    use crate::quiet::{Jobs, NoScreen, NoWindow};
    let Some(home) = away_from_home("a_name_goes_though_the_map_that_hides_it_fails") else { return };
    let settings = home.join("Projects/pc-map/.cache/privacy.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, NO_RULES).unwrap();
    static HOW: std::sync::Mutex<&str> = std::sync::Mutex::new("");
    let is = |how: &str| *HOW.lock().unwrap() == how;
    struct Through(Post);
    impl Tell for Through {
        fn all(&self, n: News) -> bool {
            let how = *HOW.lock().unwrap();
            if how == "the window crashes" { panic!("made up") }
            how != "the window refuses" && self.0.all(n)
        }
        fn some(&self, cards: &[Says], trust: &Trust) -> bool { self.0.some(cards, trust) }
        fn names_off(&self) { self.0.names_off() }
    }
    let card = Card::software();
    let renderer = slint::platform::femtovg_renderer::FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).unwrap();
    let jobs = Jobs::default();
    slint::platform::set_platform(Box::new(NoScreen(NoWindow::new(renderer), jobs.clone()))).unwrap();
    // Before the tree is made, after it, and both ways a second time, when what's kept already has the name hidden.
    for how in ["the tree crashes", "the window crashes", "the window refuses", "the rules can't be read"] {
        for from_disk in [true, false] {
            let what = format!("{how}, from the saved map: {from_disk}");
            *HOW.lock().unwrap() = "";
            std::fs::write(&settings, NO_RULES).unwrap();
            let mut map = two_chats("Juniper");
            // What an earlier run left.
            let _ = std::fs::remove_file(save::folder().join("last.map"));
            let tree = load::grow(&map, &mut Default::default());
            save::Keeper::new().see(&tree, map.time - 60, true, save::privacy());
            let (saved, time) = save::last().unwrap();
            let (before, finder) = (load::Before::of(&saved), Finder::new(&saved));
            let mut a = App::new(Gpu::new(&card.device, &card.queue, (1040, 800)), saved, finder, HashMap::new(), Arc::new(|| {}));
            a.saved = Some(time);
            let (ui, app) = stage(a);
            let (post, _age) = posts(ui.as_weak(), app.clone());
            let tell = Through(post);
            let away = || if *HOW.lock().unwrap() == "the tree crashes" { panic!("made up") } else { false };
            let mut f = Follower { away, records: home.join("none"), ..Follower::new(before) };
            let pump = || { slint::platform::update_timers_and_animations(); for f in std::mem::take(&mut *jobs.lock().unwrap()) { f() } };
            let shows = |name: &str| app.borrow().tree.nodes.iter().any(|n| n.name.contains(name)) || !app.borrow().finder.find(name).is_empty();
            let kept = |name: &str| String::from_utf8_lossy(&std::fs::read(save::folder().join("last.map")).unwrap()).contains(name);
            if !from_disk { f.publish(&map, &tell, Instant::now()).unwrap(); pump() }
            assert!(shows("Juniper") && shows("Marigold") && kept("Juniper"), "{what}");

            // A map that hides nothing fails as well. It takes no name away.
            *HOW.lock().unwrap() = how;
            if is("the rules can't be read") { std::fs::write(&settings, "{").unwrap() }
            map.time += 1;
            f.forget();
            let _ = f.publish(&map, &tell, Instant::now());
            pump();
            assert!(shows("Juniper") && kept("Juniper"), "{what}: nothing was hidden");
            // Now the chat is private.
            let rows: Vec<_> = two_chats("Private chat").things.iter().cloned().collect();
            map.things = collect::Things::since(rows, &map.things);
            let _ = f.publish(&map, &tell, Instant::now());
            pump();
            assert!(!shows("Juniper"), "{what}: the name is still on the map");
            assert!(!kept("Juniper"), "{what}: the name is still in the saved map");
            assert!(!standing(&ui).contains("Live") && !standing(&ui).contains("unavailable"), "{what}: {}", standing(&ui));
            // It keeps failing, and then a map gets through.
            let _ = f.publish(&map, &tell, Instant::now());
            pump();
            assert!(!shows("Juniper"), "{what}");
            *HOW.lock().unwrap() = "";
            std::fs::write(&settings, NO_RULES).unwrap();
            f.publish(&map, &tell, Instant::now()).unwrap();
            pump();
            assert!(!shows("Juniper") && shows("Marigold") && shows("Private chat") && standing(&ui) == "Live", "{what}: {}", standing(&ui));
            assert!(!kept("Juniper") && kept("Marigold"), "{what}");
            APP.take();
        }
    }
}
#[cfg(test)]
fn standing(ui: &Main) -> String { ui.get_standing().to_string() }

/// A crash gets past everything in `publish` while the reader's lock is held. The next map still reaches the window, whole,
/// whichever of the two threads takes the lock first, and a name the last one hid goes though the crash came first.
#[test]
fn a_crash_that_leaves_the_lock_broken_does_not_stop_the_map() {
    use std::sync::{Mutex, atomic::AtomicUsize};
    let Some(_) = away_from_home("a_crash_that_leaves_the_lock_broken_does_not_stop_the_map") else { return };
    #[derive(Default)]
    struct Ear { deaf: AtomicBool, whole: AtomicUsize, off: AtomicUsize }
    impl Tell for Ear {
        fn all(&self, _: News) -> bool { let heard = !self.deaf.load(SeqCst); self.whole.fetch_add(heard as usize, SeqCst); heard }
        fn names_off(&self) { if self.off.fetch_add(1, SeqCst) == 0 { panic!("made up") } }
    }
    for how in ["the reader comes next", "he comes back next", "while a name goes"] {
        let ear = Ear::default();
        let mut map = two_chats("Juniper");
        map.privacy_digest = None;
        let f = Mutex::new(Follower::new(load::Before::default()));
        for _ in 0..2 { pass(&f, &ear, &map, Instant::now()).unwrap() }
        assert_eq!(ear.whole.load(SeqCst), 1);
        if how == "while a name goes" {
            ear.deaf.store(true, SeqCst);
            map.things = collect::Things::since(two_chats("Private chat").things.iter().cloned().collect(), &map.things);
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pass(&f, &ear, &map, Instant::now())));
            ear.deaf.store(false, SeqCst);
        } else {
            std::thread::scope(|s| assert!(s.spawn(|| { let _held = f.lock().unwrap(); panic!("made up") }).join().is_err()));
        }
        assert!(f.is_poisoned(), "{how}");
        let read_at = Instant::now();
        if how == "he comes back next" { f.lock().unwrap_or_else(|e| e.into_inner()).latest = Some((map.clone(), read_at)); catch_up(&f, &ear) }
        else { pass(&f, &ear, &map, read_at).unwrap() }
        assert_eq!(ear.whole.load(SeqCst), 2, "{how}: the next map goes whole");
        assert_eq!(ear.off.load(SeqCst), if how == "while a name goes" { 2 } else { 0 }, "{how}");
        assert!(!f.is_poisoned(), "{how}");
    }
}

/// Random maps, failures, crashes, broken locks, and minimizing: after each step a hidden name is gone from the window and
/// from the saved map, and a map that gets through brings the others back.
#[test]
fn no_run_of_failures_leaves_a_hidden_name_or_loses_the_others() {
    use crate::quiet::{Jobs, NoScreen, NoWindow};
    use std::os::windows::fs::OpenOptionsExt;
    let Some(home) = away_from_home("no_run_of_failures_leaves_a_hidden_name_or_loses_the_others") else { return };
    let settings = home.join("Projects/pc-map/.cache/privacy.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, NO_RULES).unwrap();
    std::fs::write(home.join("records"), "made up").unwrap();
    static HOW: std::sync::Mutex<&str> = std::sync::Mutex::new("");
    static AWAY: AtomicBool = AtomicBool::new(false);
    fn how() -> &'static str { *held(&HOW) }
    let set = |s: &'static str| *held(&HOW) = s;
    fn trouble() -> bool { if how() == "the window crashes" { panic!("late") } matches!(how(), "refuses" | "names_off crashes") }
    struct Through(Post);
    impl Tell for Through {
        fn all(&self, n: News) -> bool { !trouble() && self.0.all(n) }
        fn some(&self, cards: &[Says], trust: &Trust) -> bool { !trouble() && self.0.some(cards, trust) }
        fn names_off(&self) { if how() == "names_off crashes" { *held(&HOW) = "refuses"; panic!("off") } self.0.names_off() }
    }
    // The crashes made on purpose aren't worth thousands of lines.
    std::panic::set_hook(Box::new(|p| if !p.payload_as_str().is_some_and(|s| ["late", "off", "early", "made up"].contains(&s)) { eprintln!("{p}") }));
    let card = Card::software();
    let renderer = slint::platform::femtovg_renderer::FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).unwrap();
    let jobs = Jobs::default();
    slint::platform::set_platform(Box::new(NoScreen(NoWindow::new(renderer), jobs.clone()))).unwrap();
    let pump = || { slint::platform::update_timers_and_animations(); for f in std::mem::take(&mut *jobs.lock().unwrap()) { f() } };
    let file = save::folder().join("last.map");
    // A map with both names on it, just opened from the saved one.
    let open = |map: &collect::Map| {
        set(""); AWAY.store(false, SeqCst);
        let _ = std::fs::remove_file(&file);
        save::Keeper::new().see(&load::grow(map, &mut Default::default()), map.time - 60, true, save::privacy());
        let (saved, time) = save::last().unwrap();
        let (before, finder) = (load::Before::of(&saved), Finder::new(&saved));
        let mut a = App::new(Gpu::new(&card.device, &card.queue, (1040, 800)), saved, finder, HashMap::new(), Arc::new(|| {}));
        a.saved = Some(time);
        let (ui, app) = stage(a);
        let (post, age) = posts(ui.as_weak(), app.clone());
        let away = || { if how() == "the tree crashes" { panic!("early") } AWAY.load(SeqCst) };
        (std::sync::Mutex::new(Follower { away, records: home.join("records"), ..Follower::new(before) }), Through(post), app, ui, age)
    };
    let next = |map: &mut collect::Map, private: [bool; 2]| {
        let mut rows: Vec<_> = two_chats(if private[0] { "Private chat" } else { "Juniper" }).things.iter().cloned().collect();
        if private[1] { rows.iter_mut().find(|t| t.id == "chat:demo:2").unwrap().name = "Private chat".into() }
        map.time += 1;
        map.things = collect::Things::since(rows, &map.things);
    };
    let shows = |app: &Rc<RefCell<App>>, name: &str| app.borrow().tree.nodes.iter().any(|n| n.name.contains(name)) || !app.borrow().finder.find(name).is_empty();
    let kept = |name: &str| String::from_utf8_lossy(&std::fs::read(&file).unwrap()).contains(name);
    let crash = |f: &mut (dyn FnMut() + Send)| std::thread::scope(|s| assert!(s.spawn(f).join().is_err()));
    let mut wrong = vec![];

    // Another program holds the saved map while the name goes. It's tried again once the file is free.
    let mut map = two_chats("Juniper");
    let (f, tell, app, ui, _age) = open(&map);
    pass(&f, &tell, &map, Instant::now()).unwrap(); pump();
    assert!(shows(&app, "Juniper") && kept("Juniper"));
    // The window has to be there, or nothing gets to it and nothing is checked.
    assert_eq!(standing(&ui), "Live");
    next(&mut map, [true, false]);
    set("the tree crashes");
    let holds = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    let _ = pass(&f, &tell, &map, Instant::now()); pump();
    drop(holds);
    let _ = pass(&f, &tell, &map, Instant::now()); pump();
    if shows(&app, "Juniper") || kept("Juniper") { wrong.push("a file that was held keeps the name".to_string()) }

    // The window refuses the map that hides one name, so it names nobody, but that map was saved. Then the other is hidden.
    let mut map = two_chats("Juniper");
    let (f, tell, app, ui, _age) = open(&map);
    pass(&f, &tell, &map, Instant::now()).unwrap(); pump();
    assert_eq!(standing(&ui), "Live");
    next(&mut map, [true, false]);
    set("refuses");
    let _ = pass(&f, &tell, &map, Instant::now()); pump();
    assert!(!shows(&app, "Marigold") && kept("Marigold"), "the map wasn't saved");
    next(&mut map, [true, true]);
    set("the tree crashes");
    let _ = pass(&f, &tell, &map, Instant::now()); pump();
    if kept("Marigold") { wrong.push("the second name stays in the saved map".to_string()) }

    // A map from before the name was hidden is still left aside when he opens the window again.
    let mut map = two_chats("Juniper");
    let (f, tell, app, ui, _age) = open(&map);
    pass(&f, &tell, &map, Instant::now()).unwrap(); pump();
    // The window has to be there, or nothing gets to it and nothing is checked.
    assert_eq!(standing(&ui), "Live");
    AWAY.store(true, SeqCst);
    for _ in 0..2 { pass(&f, &tell, &map, Instant::now()).unwrap() }
    assert!(held(&f).latest.is_some(), "nothing was left aside");
    next(&mut map, [true, false]);
    crash(&mut || { let mut f = f.lock().unwrap(); f.doubt = Some(map.things.clone()); panic!("made up") });
    drop(reader(&f, &tell)); pump();
    assert!(!shows(&app, "Juniper"));
    AWAY.store(false, SeqCst);
    catch_up(&f, &tell); pump();
    if shows(&app, "Juniper") || kept("Juniper") { wrong.push("an older map brings the name back".to_string()) }

    for seed in 1..=40u64 {
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut roll = |n: u64| { s ^= s << 13; s ^= s >> 7; s ^= s << 17; (s >> 20) % n };
        let mut map = two_chats("Juniper");
        let (f, tell, app, ui, _age) = open(&map);
        let (mut private, mut did) = ([false; 2], vec![]);
        for step in 0..60 {
            let fail = ["", "", "", "refuses", "the tree crashes", "the window crashes", "names_off crashes", "before the tree"][roll(8) as usize];
            match roll(10) { 0 => AWAY.store(true, SeqCst), 1 | 2 => { AWAY.store(false, SeqCst); set(""); catch_up(&f, &tell); did.push("back".to_string()) } _ => {} }
            if roll(3) == 0 { let i = roll(2) as usize; private[i] = !private[i] }
            next(&mut map, private);
            if fail == "before the tree" {
                set("");
                crash(&mut || { let mut f = reader(&f, &tell); f.doubt = Some(map.things.clone()); panic!("made up") });
            } else {
                set(fail);
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pass(&f, &tell, &map, Instant::now())));
            }
            if roll(6) == 0 { crash(&mut || { let _waiting = slot(&tell.0.slot); panic!("made up") }); did.push("slot".into()) }
            drop(reader(&f, &tell));
            did.push(format!("{fail} away {} private {private:?}", AWAY.load(SeqCst)));
            if roll(4) == 0 { continue }
            pump();
            let mut check = |ok: bool, what: String| if !ok { wrong.push(format!("seed {seed} step {step}, {what}: {}", did[did.len().saturating_sub(5)..].join(" > "))) };
            for (i, name) in ["Juniper", "Marigold"].into_iter().enumerate().filter(|(i, _)| private[*i]) {
                check(!shows(&app, name), format!("{name} is in the window, {i}"));
                check(!kept(name), format!("{name} is in the saved map"));
            }
            if roll(4) > 0 { continue }
            AWAY.store(false, SeqCst); set("");
            map.time += 1;
            pass(&f, &tell, &map, Instant::now()).unwrap(); pump();
            check(standing(&ui) == "Live", format!("it says {} after a map got through", standing(&ui)));
            for (i, name) in ["Juniper", "Marigold"].into_iter().enumerate() { check(shows(&app, name) != private[i], format!("{name} after a map got through")) }
        }
        APP.take();
    }
    assert!(wrong.is_empty(), "{} wrong: {:#?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}
