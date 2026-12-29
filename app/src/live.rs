//! A thread for each light, so a slow one never holds up the others. Each has one slot for what it should
//! show. A newer colour replaces the one waiting, so an old colour is never sent after a newer one.

use std::cell::Cell;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::hid;
use crate::look::{Effect, Light, LightId};
use crate::session::{self, Lock, Parts, Session, is_offered, memory_waits, no_helper, only_looking};
use crate::settings::{self, Proof, Setup, Went};

/// Nothing new for this long means he's let go, so it's time for the one check.
const SETTLE: Duration = Duration::from_millis(150);
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// How often an open Lights page asks whether the tray has sent the memory something. It reads one number in shared memory, never
/// the sticks, their helper, or a file.
const HEAR_EVERY: Duration = Duration::from_millis(250);
/// How often the sticks are read while his page is open and on the screen, so a colour from another program shows. Each read is about
/// 140 messages on the wires that also carry the memory's own details, and it never touches a colour.
const READ_EVERY: Duration = Duration::from_secs(30);
/// A read that failed is tried once more this soon, so another program that was busy with the sticks for a moment doesn't show.
const READ_AGAIN: Duration = Duration::from_secs(5);
/// What a helper from before `Look` answers. It opens nothing for it.
const CANT_LOOK: &str = "that isn't something this can be asked";
const DIM_FIRST: &str = "Set a colour before dimming the lights";
/// After this long the board may have restarted (sleep, or another program), so it's armed again.
const ARM_AGAIN: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub enum Event {
    /// What it's showing, read while nothing was changing.
    State { id: LightId, state: Result<Shown> },
    /// He let go: the last colour was checked.
    Settled { id: LightId, light: Light, result: Result<Done> },
    /// There was nothing to change, and why.
    Skipped { id: LightId, why: String },
    /// He opened the page, and the memory couldn't be read. It's for the log.
    Unread { why: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub light: Option<Light>,
    pub note: Option<String>,
    pub headers: u8,
}

/// How a run of changes went. Delays run from the moment the colour was asked for to the last byte sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub sends: u32,
    pub typical: Duration,
    pub worst: Duration,
    pub checked: bool,
}

#[derive(Default)]
struct Slot {
    effect: Option<Effect>,
    brightness: Option<u8>,
    asked: Option<Instant>,
    setup: Setup,
    /// What something else, such as the tray menu, has just given it.
    told: Option<Light>,
    resend: bool,
    look_now: bool,
    /// He opened the Lights page or pressed Check again, and the memory hasn't been read since.
    read: bool,
    open: bool,
    opening: u64,
    paused: bool,
    stop: bool,
}

pub struct Live {
    slots: Vec<(LightId, Arc<(Mutex<Slot>, Condvar)>)>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Live {
    /// Public windows still share the settings editor, but never start device threads.
    /// Direct stand-in tests can exercise the worker separately through `start`.
    pub fn for_window(setups: [(Option<Light>, Setup); 4], tell: impl Fn(Event) + Send + Sync + 'static) -> Live {
        if crate::PRIVATE_BUILD {
            Self::start(setups, tell)
        } else {
            Live { slots: Vec::new(), threads: Mutex::default() }
        }
    }

    /// `last` is the colour each light was last given, and `tell` is called from the lights' threads.
    pub fn start(setups: [(Option<Light>, Setup); 4], tell: impl Fn(Event) + Send + Sync + 'static) -> Live {
        let tell = Arc::new(tell);
        let (mut slots, mut threads) = (Vec::new(), Vec::new());
        for (id, (last, setup)) in LightId::ALL.into_iter().zip(setups) {
            let slot = Arc::new((Mutex::new(Slot { setup, look_now: true, ..Slot::default() }), Condvar::new()));
            slots.push((id, slot.clone()));
            let tell = tell.clone();
            threads.push(thread::spawn(move || Worker::new(id, &*tell, last).run(&slot)));
        }
        Live { slots, threads: Mutex::new(threads) }
    }

    fn change(&self, id: LightId, edit: impl FnOnce(&mut Slot)) {
        if self.slots.is_empty() { return; }
        let (slot, wake) = &*self.slots.iter().find(|(i, _)| *i == id).expect("every light has a slot").1;
        edit(&mut slot.lock().unwrap());
        wake.notify_one();
    }

    /// Show this from now on. Never waits for a device. False when it can't do this effect by itself, and
    /// then it's left as it was.
    pub fn set(&self, id: LightId, light: &Light) -> bool {
        let able = id.effects().contains(&light.effect.name());
        if !able {
            return false;
        }
        self.change(id, |s| {
            s.effect = Some(light.effect.clone());
            s.brightness = light.brightness.or(s.brightness);
            s.told = None;
            s.asked = Some(Instant::now());
        });
        true
    }

    pub fn set_brightness(&self, id: LightId, percent: u8) {
        self.change(id, |s| {
            s.brightness = Some(percent);
            s.asked = Some(Instant::now());
        });
    }

    /// New correction or strip settings. The same colour goes out again with them.
    pub fn set_setup(&self, id: LightId, setup: Setup) {
        self.change(id, |s| {
            s.setup = setup;
            s.resend = true;
            s.asked = Some(Instant::now());
        });
    }

    /// The tray menu or the command line gave this light something, so don't send it, only know it. The
    /// board can't be asked.
    pub fn told(&self, id: LightId, light: Light) {
        self.change(id, |s| {
            s.told = Some(light);
            s.look_now = true;
        });
    }

    /// Look at the devices now, such as after something was plugged in.
    pub fn look_now(&self) {
        LightId::ALL.into_iter().for_each(|id| self.change(id, |s| s.look_now = true));
    }

    /// Openings, Check again and recovery each request a single look. Never read the memory by
    /// the clock: every read is about 50 writes to say which byte comes next, and it starts a helper with an administrator's rights.
    pub fn lights_page(&self, open: bool) {
        self.change(LightId::Ram, |s| {
            s.opening = s.opening.wrapping_add(1);
            s.open = open;
            s.read = open;
            s.look_now |= open;
        });
    }

    /// While nobody can see the window there's no reason to ask the devices anything.
    pub fn pause(&self, paused: bool) {
        LightId::ALL.into_iter().for_each(|id| {
            self.change(id, |s| {
                s.look_now |= s.paused && !paused;
                s.paused = paused;
            })
        });
    }

    /// Send and check whatever is still waiting, then end.
    pub fn finish(&self) {
        LightId::ALL.into_iter().for_each(|id| self.change(id, |s| s.stop = true));
        self.threads.lock().unwrap().drain(..).for_each(|t| drop(t.join()));
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.finish();
    }
}

enum Next {
    Send { effect: Option<Effect>, brightness: Option<u8>, parts: Parts, setup: Setup, asked: Instant },
    Settle(Setup),
    Look { setup: Setup, told: Option<Light>, read: bool, steady: bool, opening: u64 },
    Stop,
}

struct Worker<'a> {
    id: LightId,
    tell: &'a dyn Fn(Event),
    session: Option<Session>,
    /// What it was last told to show, as picked.
    light: Option<Light>,
    // The rest is only for the memory. These are kept apart on purpose: whether his last colour still has to be sent or only saved,
    // whether the sticks took it, and what was seen on them.
    /// What the window may say about it: what it was given last, what the one read said, or why the last colour failed.
    memory: Result<Shown>,
    owed: Owed,
    /// His last colour went out and wasn't seen to work, and `memory` says why.
    refused: bool,
    /// The last colour that was seen to work.
    known: Option<Light>,
    /// The last colour the file's news was taken in for.
    filed: Option<Light>,
    /// The last delivery that was taken in, from any program.
    heard: u64,
    /// The last delivery an open page looked for by itself, so each one gets a single look.
    noticed: Cell<u64>,
    /// When an open page may read the sticks by itself again. Counted from the last read, or the last colour, which is checked too.
    read_after: Option<Instant>,
    /// The last read of the sticks failed.
    unread: bool,
    home: std::path::PathBuf,
}

/// What's still to be done with his last colour for the memory. The tray does it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Owed { Nothing, Save, Send }

pub const LAST_FAILED: &str = "the last colour may not have reached the sticks";

fn not_taken() -> Error {
    Error::Refused(LAST_FAILED.into())
}

fn still_waiting() -> Error {
    Error::RamBusy("the last colour is still waiting to be sent".into())
}

/// A colour for the memory that was given, and not seen to be wrong.
fn given(light: Option<Light>) -> Shown {
    Shown { light, note: None, headers: 0 }
}

impl<'a> Worker<'a> {
    fn new(id: LightId, tell: &'a dyn Fn(Event), light: Option<Light>) -> Worker<'a> {
        let proof = light.as_ref().filter(|_| id == LightId::Ram).map(|l| Proof::of(settings::proof(&settings::find_home()), l));
        let refused = proof == Some(Proof::Refused);
        Worker {
            id, tell, session: None,
            memory: match proof {
                Some(Proof::Refused) => Err(not_taken()),
                Some(Proof::Another) => Err(still_waiting()),
                _ => Ok(given(light.clone())),
            },
            owed: Owed::Nothing, refused,
            known: light.clone().filter(|_| proof == Some(Proof::Worked)),
            filed: None, heard: 0, noticed: Cell::new(0), read_after: None, unread: false, home: settings::find_home(),
            light,
        }
    }

    fn next(&self, (slot, wake): &(Mutex<Slot>, Condvar), changing: bool) -> Next {
        let mut s = slot.lock().unwrap();
        let until = Instant::now() + if changing { SETTLE } else { LOOK_EVERY };
        loop {
            // A new setup needs the effect sent even when only brightness was queued.
            let parts = Parts { effect: s.effect.is_some() || s.resend, brightness: s.brightness.is_some() };
            if parts.effect || parts.brightness {
                // This pick has its own check. An older busy look mustn't hide its result.
                if self.id == LightId::Ram && (s.effect.is_some() || self.light.is_some()) { s.read = false; }
                s.resend = false;
                let asked = s.asked.take().unwrap_or_else(Instant::now);
                return Next::Send { effect: s.effect.take(), brightness: s.brightness.take(), parts, setup: s.setup.clone(), asked };
            }
            if changing && (s.stop || Instant::now() >= until) {
                return Next::Settle(s.setup.clone());
            }
            if s.stop {
                return Next::Stop;
            }
            if !changing && !s.paused && (std::mem::take(&mut s.look_now) || Instant::now() >= until) {
                // Not while his colour is still to be sent: until then the page says so, and there's nothing of his to compare.
                let steady = self.id == LightId::Ram && s.open && self.owed == Owed::Nothing
                    && self.read_after.is_some_and(|t| Instant::now() >= t);
                return Next::Look { setup: s.setup.clone(), told: s.told.take(), read: s.read, steady, opening: s.opening };
            }
            // The tray gives the sticks his colour again after a sleep or a lock, and that can fail. Without this the page would show
            // the colour from before for up to three seconds.
            let hears = !changing && !s.paused && s.open && self.id == LightId::Ram;
            if hears {
                let proof = settings::proof(&self.home);
                // While something is still being sent, its number says "refused". The lock is free once the answer is in.
                if proof != self.heard && proof != self.noticed.get() && Lock::take_for("ram-delivery", 0).is_ok() {
                    self.noticed.set(proof);
                    s.look_now = true;
                    continue;
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            let left = if hears { left.min(HEAR_EVERY) } else { left };
            s = if s.paused && !changing {
                wake.wait(s).unwrap()
            } else {
                wake.wait_timeout(s, left).unwrap().0
            };
        }
    }

    fn run(mut self, slot: &(Mutex<Slot>, Condvar)) {
        let mut delays: Vec<Duration> = Vec::new();
        let mut failed = None;
        let mut changing = false;
        let mut last_sent = Instant::now();
        let mut delivery = None;
        let home = settings::find_home();
        loop {
            match self.next(slot, changing) {
                Next::Send { effect, brightness, parts, setup, asked } => {
                    let Some(effect) = effect.or(self.light.as_ref().map(|l| l.effect.clone())) else {
                        // Brightness or a setup change arrived before we knew the current effect.
                        if self.id != LightId::Ram {
                            self.read_then_send(brightness, parts, &setup);
                        } else if brightness.is_some() {
                            (self.tell)(Event::Skipped { id: self.id, why: DIM_FIRST.into() });
                        }
                        continue;
                    };
                    let brightness = brightness.or(self.light.as_ref().and_then(|l| l.brightness)).or(self.id.start_brightness());
                    let light = Light { effect, brightness };
                    self.light = Some(light.clone());
                    if last_sent.elapsed() > ARM_AGAIN
                        && let Some(s) = &mut self.session
                    {
                        s.arm_again();
                    }
                    failed = (|| {
                        if self.id == LightId::Ram {
                            delivery = Some(settings::Delivery::start(&home, &light, false)?.0);
                        }
                        self.send(&light, parts, &setup)
                    })().err();
                    last_sent = Instant::now();
                    delays.push(asked.elapsed());
                    changing = true;
                }
                Next::Settle(setup) => {
                    changing = false;
                    let light = self.light.clone().expect("something was sent");
                    let checked = self.id != LightId::Board;
                    let result = match failed.take() {
                        Some(e) => Err(e),
                        None => self.check(&light, &setup),
                    };
                    let result = if self.id == LightId::Ram {
                        self.read_after = Some(Instant::now() + READ_EVERY);
                        // Without a delivery it never got as far as the sticks.
                        let went = if delivery.is_some() { Went::of(&result) } else { Went::NotYet };
                        let saved = delivery.take().map_or(Ok(()), |d| {
                            self.heard = d.leaves(&light, went);
                            d.finish(&home, &light, went)
                        });
                        self.owed = if went == Went::NotYet { Owed::Send } else if saved.is_err() { Owed::Save } else { Owed::Nothing };
                        self.refused = went == Went::Wrong;
                        match went {
                            Went::Through => self.known = Some(light.clone()),
                            Went::Wrong => self.known = None,
                            Went::NotYet => {}
                        }
                        self.filed = Some(light.clone());
                        // A colour that failed keeps its own error. The tray still finishes the save.
                        if self.refused { result } else { saved.and(result) }
                    } else { result };
                    delays.sort();
                    let result = result.map(|_| Done {
                        sends: delays.len() as u32,
                        typical: delays[delays.len() / 2],
                        worst: delays[delays.len() - 1],
                        checked,
                    });
                    delays.clear();
                    self.memory = result.as_ref().map(|_| given(Some(light.clone()))).map_err(Clone::clone);
                    (self.tell)(Event::Settled { id: self.id, light, result });
                }
                Next::Look { setup, told, read, steady, opening } if self.id == LightId::Ram => {
                    let state = self.memory_now(&slot.0, &setup, told.is_some(), read, steady, opening);
                    (self.tell)(Event::State { id: self.id, state });
                }
                Next::Look { setup, told, .. } => {
                    self.light = told.or(self.light.take());
                    let state = only_looking(|| self.look(&setup));
                    if let Ok(Shown { light: Some(l), .. }) = &state {
                        self.light = Some(l.clone());
                    }
                    (self.tell)(Event::State { id: self.id, state });
                }
                Next::Stop => return,
            }
        }
    }

    /// What the window may say about the memory now. It never sends a colour, whatever it finds, and it only reads the sticks for an
    /// opening, once for a wait that's over, when something that was in the way has gone, and every `READ_EVERY` while the page is
    /// open and on the screen. A colour the sticks didn't take keeps its error until he picks again, or until a read says what's
    /// really there.
    ///
    /// Superseded (29 December 2026): "the clock alone never asks the sticks". The page then kept his colour after another program
    /// had changed it.
    fn memory_now(&mut self, slot: &Mutex<Slot>, setup: &Setup, told: bool, read: bool, steady: bool, opening: u64) -> Result<Shown> {
        let home = settings::find_home();
        if told && let Err(e) = self.catch_up(&home) {
            slot.lock().unwrap().told.get_or_insert(Light { effect: Effect::Off, brightness: None }); // only that there's news
            return if self.refused { self.memory.clone() } else { Err(e) };
        }
        // It's in the way now. He's told, and what he asked for is still to be done, if the page stays open.
        let asked = read || !self.refused;
        let blocked = |e| {
            let mut s = slot.lock().unwrap();
            if asked && s.open && s.opening == opening { s.read = true; }
            Err(e)
        };
        if !is_offered(self.id) {
            self.session = None;
            return blocked(no_helper());
        }
        if (read || steady || self.memory.is_ok() || self.memory.as_ref().is_err_and(Error::never_went))
            && let Some(why) = memory_waits()
        {
            self.session = None;
            return blocked(Error::Waiting(why));
        }
        if !slot.lock().unwrap().open { return self.memory.clone(); }
        let in_the_way = matches!(self.memory, Err(Error::Waiting(_) | Error::NotFound(_)));
        let over = match self.catch_up(&home) {
            Ok(over) => over,
            Err(_) if self.refused => return self.memory.clone(),
            Err(e) => return Err(e),
        };
        // News of another colour may have come in just now, and that one can be waiting to be sent.
        let steady = steady && self.owed == Owed::Nothing;
        if !(read || steady || (over || in_the_way) && !self.refused) { return self.memory.clone(); }

        // Another program may be in the middle of sending. Wait for it, and then see what came of it.
        let _delivery = only_looking(|| Lock::take("ram-delivery"))?;
        self.catch_up(&home)?;
        if self.refused && !(read || steady) { return self.memory.clone(); }
        let s = slot.lock().unwrap();
        if !s.open || s.paused || s.stop || s.opening != opening { return self.memory.clone(); }
        drop(s);
        let mut seen = only_looking(|| self.look(setup));
        let cant_look = matches!(&seen, Err(Error::Refused(why)) if why == CANT_LOOK);
        if cant_look { seen = only_looking(|| self.find(setup)); }
        let first = seen.is_err() && !std::mem::replace(&mut self.unread, seen.is_err());
        self.read_after = Some(Instant::now() + if first { READ_AGAIN } else { READ_EVERY });
        // He changed something in the meantime. It's for what the page showed him, and it gets a check of its own.
        if slot.lock().unwrap().asked.is_some() { return self.memory.clone(); }
        match seen {
            Ok(shown) => {
                if self.owed == Owed::Nothing { self.light = shown.light.clone().or(self.light.take()); }
                self.known = shown.light.clone();
                self.refused = false;
                self.memory = Ok(shown);
            }
            Err(_) if session::closed() => return self.memory.clone(),
            // It said why it can't be read now. The next read is soon enough, whatever the reason was.
            Err(e) if cant_look => {
                if read { (self.tell)(Event::Unread { why: e.to_string() }); }
                // An error keeps him from picking, so after an opening it's a note. Otherwise nobody knows what they show now, unless
                // it's only the first try, or his colour is still waiting, which the page says already.
                if !self.refused { if (read || !first) && self.owed == Owed::Nothing { self.memory = Ok(given(None)); } }
                else if read { self.memory = Ok(Shown { light: None, note: Some(LAST_FAILED.into()), headers: 0 }); }
            }
            // Not now. It's still to be read, if the page stays open.
            Err(e @ (Error::Waiting(_) | Error::NotFound(_) | Error::RamBusy(_))) => return blocked(e),
            Err(e) => {
                (self.tell)(Event::Unread { why: e.to_string() });
                match &e {
                    // The sticks can't be asked, so nothing new is known. What was seen to work still stands, and so does an error.
                    Error::Refused(why) if why == "the memory lights can't be read until they've been given a colour" => {
                        // An error keeps him from picking, and here a new look can't ever take it away. So it becomes a note.
                        self.memory = if self.refused { Ok(Shown { light: None, note: Some(LAST_FAILED.into()), headers: 0 }) }
                            else { Ok(given(self.known.clone())) };
                    }
                    _ => self.memory = Err(e),
                }
            }
        }
        let mut s = slot.lock().unwrap();
        if s.opening == opening { s.read = false; }
        self.memory.clone()
    }

    /// What the settings file and the last delivery say about his last colour, from whichever program picked or sent it. Only news
    /// counts: the same answer again changes nothing, so a look he asked for since then stands. True when a wait is over, and the
    /// sticks may be showing something new.
    fn catch_up(&mut self, home: &std::path::Path) -> Result<bool> {
        let heard = settings::proof(home);
        let file = settings::load(home)?;
        // A colour that's still to be saved isn't in the file yet, so the file has an older one. And if one was sent while the file was
        // read, the two may not belong together. The next look sees both.
        if settings::pending(home)?.load(std::sync::atomic::Ordering::SeqCst) != 0 || settings::proof(home) != heard { return Ok(false); }
        let Some(light) = file.last.ram else { return Ok(false) };
        // The tray gives them the same colour again after a sleep, and that can be refused too.
        // The file has a brightness written out, and what he picked may not.
        let same = |f: &Light| f.effect == light.effect && (f.brightness.is_none() || f.brightness == light.brightness);
        let newer = !self.filed.as_ref().is_some_and(same) || self.heard != heard;
        if file.ram_waits {
            if newer {
                self.memory = Err(still_waiting());
                self.refused = false;
            }
            self.owed = Owed::Send;
            (self.light, self.filed, self.heard) = (Some(light.clone()), Some(light), heard);
            return Ok(false);
        }
        let was = std::mem::replace(&mut self.owed, Owed::Nothing);
        if !newer && was == Owed::Nothing { return Ok(false); }
        // Only the save was left, and what the sticks said is known here already.
        if !newer && was == Owed::Save { return Ok(!self.refused && self.memory.is_err()); }
        match Proof::of(heard, &light) {
            Proof::Refused => {
                self.memory = Err(not_taken());
                (self.refused, self.known) = (true, None);
            }
            proof => {
                // Without having been seen to work, it's only his choice, and not what they show.
                self.known = (proof == Proof::Worked).then(|| light.clone());
                self.memory = Ok(given(self.known.clone()));
                self.refused = false;
            }
        }
        (self.light, self.filed, self.heard) = (Some(light.clone()), Some(light), heard);
        Ok(true)
    }

    /// Use the open session, or open one. A session that fails is dropped, so a device that was unplugged
    /// is found again.
    fn with<T>(&mut self, job: impl Fn(&mut Session) -> Result<T>) -> Result<T> {
        if self.id == LightId::Ram {
            return self.with_sticks(job);
        }
        if let Some(s) = &mut self.session {
            if let Ok(done) = job(s) {
                return Ok(done);
            }
            self.session = None;
        }
        let mut s = Session::open(self.id, &hid::enumerate())?;
        let done = job(&mut s)?;
        self.session = Some(s);
        Ok(done)
    }

    /// The memory sticks. Only a busy helper is asked again, because then nothing reached them. After any other failure nobody
    /// knows how far it got, and the wires carry the memory's own details too, so the next try is his. The session is kept,
    /// because it also keeps the time between two colours.
    fn with_sticks<T>(&mut self, job: impl Fn(&mut Session) -> Result<T>) -> Result<T> {
        if !is_offered(self.id) {
            self.session = None;
            return Err(no_helper());
        }
        if self.session.is_none() {
            self.session = Some(Session::open(self.id, &hid::enumerate())?);
        }
        let s = self.session.as_mut().expect("it's open");
        let mut done = job(s);
        if matches!(done, Err(Error::RamBusy(_))) {
            done = job(s);
        }
        if done.is_err() && !is_offered(self.id) { self.session = None; }
        done
    }

    fn send(&mut self, light: &Light, parts: Parts, setup: &Setup) -> Result<()> {
        // A device that was just plugged back in needs all of it, not only what changed.
        let parts = if self.session.is_some() { parts } else { Parts::BOTH };
        self.with(|s| s.send(light, parts, setup))
    }

    fn read_then_send(&mut self, brightness: Option<u8>, parts: Parts, setup: &Setup) {
        let why = match self.look(setup) {
            Ok(Shown { light: Some(now), .. }) => {
                let light = Light { brightness: brightness.or(now.brightness), ..now };
                let result = self.send(&light, parts, setup);
                self.light = Some(light.clone());
                let result = result.and_then(|_| self.check(&light, setup)).map(|_| Done {
                    sends: 1,
                    typical: Duration::ZERO,
                    worst: Duration::ZERO,
                    checked: self.id != LightId::Board,
                });
                return (self.tell)(Event::Settled { id: self.id, light, result });
            }
            Ok(_) => DIM_FIRST.to_string(),
            Err(e) => e.to_string(),
        };
        (self.tell)(Event::Skipped { id: self.id, why });
    }

    /// Read it back. If something else changed it in between, send once more before calling it a failure. The memory sticks don't
    /// get that second send: he's told, and the next colour is his.
    fn check(&mut self, light: &Light, setup: &Setup) -> Result<()> {
        // The helper can go away in the middle. The colour has gone out by then, so it isn't one that never went.
        let ram = self.id == LightId::Ram;
        let sent = |e: Error| if ram && e.never_went() { Error::Refused(e.to_string()) } else { e };
        let mut wrong = self.with(|s| s.mismatch(light, setup)).map_err(sent)?;
        if wrong.is_some() && !ram {
            self.send(light, Parts::BOTH, setup)?;
            wrong = self.with(|s| s.mismatch(light, setup))?;
        }
        match wrong {
            None => Ok(()),
            Some(why) => Err(Error::Refused(format!("{why}. Another program may be setting it too"))),
        }
    }

    /// Asked once. When the helper is busy, the next read is soon enough.
    fn find(&mut self, setup: &Setup) -> Result<Shown> {
        let picked: Vec<Light> = self.filed.iter().chain(&self.light).cloned().collect();
        let s = self.session.as_mut().ok_or_else(no_helper)?;
        let (light, note) = s.find(&picked, setup)?;
        Ok(Shown { light, note, headers: s.headers() })
    }

    fn look(&mut self, setup: &Setup) -> Result<Shown> {
        let last = self.light.clone();
        self.with(|s| {
            let (light, note) = s.read(last.as_ref(), setup)?;
            Ok(Shown { light, note, headers: s.headers() })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "jobs"))]
    #[test]
    fn public_settings_refresh_starts_no_device_workers() {
        let live = Live::for_window(LightId::ALL.map(|_| (None, Setup::default())), |_| panic!("unexpected device event"));
        live.look_now();
        live.set_brightness(LightId::Keyboard, 75);
        assert!(live.threads.lock().unwrap().is_empty());
        live.finish();
    }

    #[test]
    fn setup_and_pending_light_changes_share_one_send() {
        let worker = Worker::new(LightId::Keyboard, &|_| panic!(), None);
        for (effect, brightness, resend) in [
            (Some(Effect::Off), None, true),
            (Some(Effect::Off), Some(42), true),
            (None, Some(42), true),
            (None, None, true),
            (None, Some(42), false),
            (Some(Effect::Off), None, false),
        ] {
            let slot = Slot { effect: effect.clone(), brightness, resend, stop: true, ..Slot::default() };
            let queue = (Mutex::new(slot), Condvar::new());
            let Next::Send { effect: sent, brightness: level, parts, .. } = worker.next(&queue, false) else { panic!("missing send") };
            assert_eq!(parts, Parts { effect: resend || effect.is_some(), brightness: brightness.is_some() });
            assert_eq!((sent, level), (effect, brightness));
            assert!(matches!(worker.next(&queue, true), Next::Settle(_)), "sent the setup twice");
        }
    }
}
