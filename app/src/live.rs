//! A thread for each light, so a slow one never holds up the others. Each has one slot for what it should
//! show. A newer colour replaces the one waiting, so an old colour is never sent after a newer one.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::error::Result;
use crate::hid;
use crate::look::{Effect, Light, LightId};
use crate::session::{Parts, Session};
use crate::settings::Setup;

/// Nothing new for this long means he's let go, so it's time for the one check.
const SETTLE: Duration = Duration::from_millis(150);
const LOOK_EVERY: Duration = Duration::from_secs(3);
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
            threads.push(thread::spawn(move || Worker { id, tell: &*tell, session: None, light: last }.run(&slot)));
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
    Look(Setup, Option<Light>),
    Stop,
}

struct Worker<'a> {
    id: LightId,
    tell: &'a dyn Fn(Event),
    session: Option<Session>,
    /// What it was last told to show, as picked.
    light: Option<Light>,
}

impl Worker<'_> {
    fn next(&self, (slot, wake): &(Mutex<Slot>, Condvar), changing: bool) -> Next {
        let mut s = slot.lock().unwrap();
        let until = Instant::now() + if changing { SETTLE } else { LOOK_EVERY };
        loop {
            // A new setup needs the effect sent even when only brightness was queued.
            let parts = Parts { effect: s.effect.is_some() || s.resend, brightness: s.brightness.is_some() };
            if parts.effect || parts.brightness {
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
                return Next::Look(s.setup.clone(), s.told.take());
            }
            let left = until.saturating_duration_since(Instant::now());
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
        loop {
            match self.next(slot, changing) {
                Next::Send { effect, brightness, parts, setup, asked } => {
                    let Some(effect) = effect.or(self.light.as_ref().map(|l| l.effect.clone())) else {
                        // Brightness or a setup change arrived before we knew the current effect.
                        self.read_then_send(brightness, parts, &setup);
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
                    failed = self.send(&light, parts, &setup).err();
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
                    delays.sort();
                    let result = result.map(|_| Done {
                        sends: delays.len() as u32,
                        typical: delays[delays.len() / 2],
                        worst: delays[delays.len() - 1],
                        checked,
                    });
                    delays.clear();
                    (self.tell)(Event::Settled { id: self.id, light, result });
                }
                Next::Look(setup, told) => {
                    if let (Some(_), Some(s)) = (&told, &self.session) {
                        s.forget();
                    }
                    self.light = told.or(self.light.take());
                    let state = self.look(&setup);
                    if let Ok(Shown { light: Some(l), .. }) = &state {
                        self.light = Some(l.clone());
                    }
                    (self.tell)(Event::State { id: self.id, state });
                }
                Next::Stop => return,
            }
        }
    }

    /// Use the open session, or open one. A session that fails is dropped, so a device that was unplugged
    /// is found again.
    fn with<T>(&mut self, job: impl Fn(&mut Session) -> Result<T>) -> Result<T> {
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
            Ok(_) => "its colour isn't known yet, so there's nothing to dim. Set a colour first".to_string(),
            Err(e) => e.to_string(),
        };
        (self.tell)(Event::Skipped { id: self.id, why });
    }

    /// Read it back. If something else changed it in between, send once more before calling it a failure.
    fn check(&mut self, light: &Light, setup: &Setup) -> Result<()> {
        if self.with(|s| s.mismatch(light, setup))?.is_none() {
            return Ok(());
        }
        self.send(light, Parts::BOTH, setup)?;
        match self.with(|s| s.mismatch(light, setup))? {
            None => Ok(()),
            Some(why) => Err(crate::error::Error::Refused(format!("{why}. Another program may be setting it too"))),
        }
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
        let worker = Worker { id: LightId::Keyboard, tell: &|_| panic!(), session: None, light: None };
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
