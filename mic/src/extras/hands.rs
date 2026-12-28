//! The thread that hears the shortcut and the talk key, and does what the brain says. It sleeps until one of them, the
//! microphones, or a clock it asked for wakes it.
//!
//! There's no keyboard hook. The shortcut is one that Windows hands over. The talk key is looked at 60 times a second,
//! only while push to talk is on. In a full-screen game the shortcut is looked at too, because a game can switch off the
//! ones Windows hands over. That, and one press never counting twice, are after MicMute (MIT, see ../../THIRD-PARTY.md).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::brain::{Brain, Do, Sign};
use super::settings::Settings;
use super::shortcut::{Shortcut, key_name};
use super::sign;
use super::sounds::{self, Sound};
use crate::{Log, Now};

const LOOK: Duration = Duration::from_millis(15);
/// While another program has the shortcut, it's asked for again this often, as the app does for its others.
const AGAIN: Duration = Duration::from_secs(3);
/// How often it's checked whether a game has come to the front. Only that, and only while there's a shortcut to look for.
const GAME: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum Msg {
    Now(Box<Now>),
    Settings(Settings),
    Stop,
}

/// What the screen is being used for, as far as a sign goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Front {
    Desktop,
    /// Something fills the screen, and a sign can still be drawn over it.
    Full,
    /// A game has the screen to itself. A window over it can throw it back to the desktop.
    Owned,
}

/// Windows, or a made-up one.
pub trait World {
    /// False when another program has it.
    fn take(&mut self, shortcut: &Shortcut) -> bool;
    fn let_go(&mut self);
    fn down(&self, key: u16) -> bool;
    fn front(&self) -> Front;
    fn sign(&mut self, sign: &Sign, front: Front);
    fn sound(&mut self, which: Sound);
}

pub struct Hands<W: World> {
    pub world: W,
    pub brain: Brain,
    settings: Settings,
    log: Log,
    mute_all: Box<dyn Fn(bool) + Send>,
    ours: bool,
    ask_again: Option<Instant>,
    talk_down: bool,
    look_front: Instant,
    /// A full-screen game is in front, so the shortcut is looked at.
    game: bool,
    seen: Seen,
}

/// One press, seen in two ways.
#[derive(Default)]
struct Seen {
    down: bool,
    /// Somebody has acted on this press.
    claimed: bool,
    handed: bool,
}

impl<W: World> Hands<W> {
    pub fn new(world: W, settings: Settings, log: Log, mute_all: Box<dyn Fn(bool) + Send>, at: Instant) -> Hands<W> {
        let mut h = Hands { world, brain: Brain::default(), settings: Settings { shortcut_on: false, talk: false, ..settings }, log, mute_all, ours: false, ask_again: None, talk_down: false, look_front: at, game: false, seen: Seen::default() };
        h.set(settings, at);
        h
    }

    fn does(&mut self, all: Vec<Do>) {
        for one in all {
            match one {
                Do::MuteAll(on) => (self.mute_all)(on),
                Do::Sign(sign) => {
                    // Bad news shows even when the signs are off.
                    let front = self.world.front();
                    if front != Front::Owned && (self.settings.sign || sign.alarm) {
                        self.world.sign(&sign, front);
                    }
                }
                Do::Sound(which) => {
                    // In a game that owns the screen, a warning has no other way to reach him.
                    if self.settings.sound || which == Sound::Wrong && self.world.front() == Front::Owned {
                        self.world.sound(which);
                    }
                }
            }
        }
    }

    pub fn set(&mut self, new: Settings, at: Instant) {
        let was = std::mem::replace(&mut self.settings, new);
        if new.shortcut_on != was.shortcut_on || new.shortcut != was.shortcut {
            if self.ours {
                self.world.let_go();
            }
            (self.ours, self.ask_again, self.brain.keys) = (false, None, String::new());
            if new.shortcut_on {
                self.take(at, true);
            }
        }
        self.brain.talk_key = key_name(new.talk_key).unwrap_or_default();
        // A settings message can arrive after release but before tick. Keep that edge
        // unless we're starting to watch a different key or enabling push to talk.
        if new.talk && (!was.talk || new.talk_key != was.talk_key) {
            self.talk_down = self.world.down(new.talk_key);
            if was.talk && self.brain.watches_key() {
                // End the old hold. Re-enabling below sends the same mute once.
                let _ = self.brain.set_talk(false);
            }
        }
        let all = self.brain.set_talk(new.talk);
        self.does(all);
    }

    fn take(&mut self, at: Instant, first: bool) {
        let s = self.settings.shortcut;
        self.ours = self.world.take(&s);
        self.ask_again = (!self.ours).then_some(at + AGAIN);
        if self.ours {
            self.brain.keys = s.on_button();
            self.look_front = at;
            (self.log)(&format!("ok the shortcut {s} is ours"));
        } else if first {
            (self.log)(&format!("skipped the shortcut {s} for now: another program has it"));
        }
    }

    pub fn now(&mut self, now: &Now) {
        let all = self.brain.changed(now);
        self.does(all);
    }

    /// Windows handed the shortcut over.
    pub fn handed(&mut self, at: Instant) {
        if !self.ours {
            return;
        }
        // One of these comes for each press. So a second is a new press, even if the look in between missed the key coming up.
        let done = self.game && self.seen.claimed && !self.seen.handed;
        (self.seen.claimed, self.seen.handed) = (true, true);
        if !done {
            self.press(at);
        }
    }

    fn press(&mut self, at: Instant) {
        let all = self.brain.pressed(at);
        self.does(all);
    }

    fn shortcut_held(&self) -> bool {
        let (s, down) = (self.settings.shortcut, |k: VIRTUAL_KEY| self.world.down(k.0));
        s.ctrl == down(VK_CONTROL) && s.alt == down(VK_MENU) && s.shift == down(VK_SHIFT) && !down(VK_LWIN) && !down(VK_RWIN)
    }

    /// Anything that's due.
    pub fn tick(&mut self, at: Instant) {
        if self.ask_again.is_some_and(|t| at >= t) {
            self.take(at, false);
        }
        if self.ours && at >= self.look_front {
            self.look_front = at + GAME;
            let game = self.world.front() != Front::Desktop;
            if game && !self.game {
                // One that's already held isn't a new press.
                let down = self.world.down(self.settings.shortcut.key);
                self.seen = Seen { down, claimed: down, handed: down };
            }
            self.game = game;
        }
        if self.ours && self.game {
            let was = std::mem::replace(&mut self.seen.down, self.world.down(self.settings.shortcut.key));
            if !self.seen.down {
                (self.seen.claimed, self.seen.handed) = (false, false);
            } else if !was && !self.seen.claimed && self.shortcut_held() {
                self.seen.claimed = true;
                self.press(at);
            }
        }
        if self.brain.watches_key() {
            let down = self.world.down(self.settings.talk_key);
            if std::mem::replace(&mut self.talk_down, down) != down {
                let all = self.brain.key(down, at);
                self.does(all);
            }
        }
        let all = self.brain.tick(at);
        self.does(all);
    }

    /// How long it can sleep. None is until something happens.
    pub fn sleep(&self, at: Instant) -> Option<Duration> {
        let look = (self.brain.watches_key() || self.ours && self.game).then_some(at + LOOK);
        let front = self.ours.then_some(self.look_front);
        [self.ask_again, look, front, self.brain.next()].into_iter().flatten().min().map(|t| t.saturating_duration_since(at))
    }

    pub fn end(&mut self) {
        let all = self.brain.end();
        self.does(all);
        if self.ours {
            self.world.let_go();
        }
    }
}

/// Wakes the thread from another one.
pub const WAKE: u32 = WM_APP;
const ID: i32 = 1;

pub struct Real {
    log: Log,
    /// In the app's own tests, which set DESK_CONTROL_FAKE: nothing is taken, shown, or played, and no key is looked at.
    /// It's written down instead, as the app does for its other shortcuts.
    quiet: bool,
}

impl Real {
    fn would(&self, what: String) -> bool {
        if self.quiet {
            (self.log)(&format!("would {what}"));
        }
        self.quiet
    }
}

impl World for Real {
    fn take(&mut self, s: &Shortcut) -> bool {
        if self.would(format!("take the shortcut {s}")) {
            return true;
        }
        let with = [(s.ctrl, MOD_CONTROL), (s.alt, MOD_ALT), (s.shift, MOD_SHIFT)].iter().filter(|(on, _)| *on).fold(MOD_NOREPEAT, |all, (_, m)| all | *m);
        unsafe { RegisterHotKey(None, ID, with, s.key as u32) }.is_ok()
    }

    fn let_go(&mut self) {
        if !self.quiet {
            let _ = unsafe { UnregisterHotKey(None, ID) };
        }
    }

    fn down(&self, key: u16) -> bool {
        // Windows says no for everything while the lock screen or an administrator's program is in front, so the talk key closes.
        !self.quiet && (unsafe { GetAsyncKeyState(key as i32) }) < 0
    }

    fn front(&self) -> Front {
        if self.quiet {
            return Front::Desktop;
        }
        match unsafe { SHQueryUserNotificationState() } {
            Ok(QUNS_RUNNING_D3D_FULL_SCREEN) => Front::Owned,
            Ok(QUNS_BUSY | QUNS_PRESENTATION_MODE) => Front::Full,
            _ => Front::Desktop,
        }
    }

    fn sign(&mut self, sign: &Sign, _: Front) {
        if self.would(format!("show the sign {}", sign.head)) {
            return;
        }
        let log = self.log.clone();
        sign::show(sign.clone(), move |l| log(l));
    }

    fn sound(&mut self, which: Sound) {
        if self.would(format!("play the sound {which:?}")) {
            return;
        }
        if let Err(e) = sounds::play(which) {
            (self.log)(&format!("FAILED the microphone's sound: {e}"));
        }
    }
}

/// The thread itself. `ready` is told its number once it can be woken.
pub(super) fn run(inbox: Receiver<Msg>, settings: Settings, log: Log, mute_all: Box<dyn Fn(bool) + Send>, ours: Arc<AtomicBool>, fixture: bool, ready: impl FnOnce(u32)) {
    let mut msg = MSG::default();
    unsafe {
        // Windows only gives a thread a queue once it has asked for one.
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
        ready(windows::Win32::System::Threading::GetCurrentThreadId());
    }
    let mut hands = Hands::new(Real { log: log.clone(), quiet: fixture }, settings, log, mute_all, Instant::now());
    loop {
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_HOTKEY {
                hands.handed(Instant::now());
            }
        }
        for one in inbox.try_iter() {
            match one {
                Msg::Now(now) => hands.now(&now),
                Msg::Settings(s) => hands.set(s, Instant::now()),
                Msg::Stop => return hands.end(),
            }
        }
        let at = Instant::now();
        hands.tick(at);
        ours.store(hands.ours, Relaxed);
        // Rounded up, so it never spins through the last part of a millisecond.
        let ms = hands.sleep(Instant::now()).map_or(u32::MAX, |d| d.as_micros().div_ceil(1000) as u32);
        unsafe { MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    }
}

/// Whether a shortcut could be ours. Only right while ours is let go.
pub fn is_free(s: &Shortcut) -> bool {
    let mut real = Real { log: Arc::new(|_| {}), quiet: crate::fixture_mode() };
    let free = real.take(s);
    if free {
        real.let_go();
    }
    free
}

pub fn press_made(thread: u32) {
    let _ = unsafe { PostThreadMessageW(thread, WM_HOTKEY, WPARAM(ID as usize), LPARAM(0)) };
}

pub fn wake(thread: u32) {
    let _ = unsafe { PostThreadMessageW(thread, WAKE, WPARAM(0), LPARAM(0)) };
}

#[cfg(test)]
mod tests;
