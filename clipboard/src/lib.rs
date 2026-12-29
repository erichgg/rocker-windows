//! Clipboard history for Desk Control: search what was copied, pin it, paste it, or forget it. It stays on this PC,
//! locked with his Windows sign-in, and there's no network code. It's off until he turns it on.
//!
//! Desk Control's tray starts one [`Clipboard`] and calls [`Clipboard::open`] on the shortcut. In between, its two
//! threads are asleep.

pub mod board;
pub mod check;
pub mod find;
pub mod keep;
pub mod lock;
pub mod picture;
pub mod shape;
pub mod store;
pub mod win;
pub mod window;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::board::{Copied, Why};
use crate::keep::{Keeper, lock};
use crate::win::{Back, Hears, Listener, Station};

/// What it asks of the program it's in. Called from more than one thread.
pub trait Host: Send + Sync {
    /// One line in Desk Control's log. It's never anything he copied.
    fn log(&self, line: &str);
    /// The tray may have a shortcut that depends on clipboard history being on.
    fn history_changed(&self) {}
    /// A visible page may need a new list. No contents leave the keeper here.
    fn rows_changed(&self) {}
}

/// What Enter does. The tests have a stand-in.
pub trait Doer: Send + Sync {
    /// A stand-in may delay a thumbnail without holding up the list.
    fn before_preview(&self) -> bool { true }
    fn put(&self, back: Back) -> Result<(), String>;
    fn paste(&self, window: isize) -> Result<(), String>;
    fn keep_firefox(&self, _sequence: u32) -> Result<(), String> { Err("That copy is gone.".into()) }
    fn turn(&self, on: bool);
    fn stop(&self) {}
}

pub struct Core {
    pub keeper: Arc<Keeper>,
    pub host: Arc<dyn Host>,
    pub doer: Arc<dyn Doer>,
}

impl Core {
    /// Start keeping what he copies, or stop. What's already kept stays until its time is up.
    pub fn turn(&self, on: bool) {
        if !on {
            self.doer.turn(false);
        }
        self.keeper.change(|s| s.on = on);
        if on {
            self.doer.turn(true);
        }
        self.host.history_changed();
    }
}

/// Windows itself.
struct Real {
    listener: Mutex<Option<Listener>>,
}

struct Ear {
    ready: Arc<AtomicBool>,
    keeper: Arc<Keeper>,
    host: Arc<dyn Host>,
}

impl Drop for Ear {
    fn drop(&mut self) {
        self.listening(false);
    }
}

impl Hears for Ear {
    fn listening(&self, ready: bool) {
        if self.ready.swap(ready, Ordering::AcqRel) != ready {
            self.host.history_changed();
        }
    }
    fn copied(&self, c: Copied) {
        self.keeper.copied(c);
    }
    fn skipped(&self, why: Why) {
        self.keeper.skipped(why);
    }
    fn log(&self, line: &str) {
        self.host.log(line);
    }
    fn keeper(&self) -> Option<&Keeper> {
        Some(&self.keeper)
    }
}

impl Doer for Real {
    fn keep_firefox(&self, sequence: u32) -> Result<(), String> {
        lock(&self.listener).as_ref().ok_or("That copy is gone.")?.keep_firefox(sequence)
    }
    fn put(&self, back: Back) -> Result<(), String> {
        lock(&self.listener).as_ref().ok_or("Clipboard history didn't start. Rocker's log says why.")?.put(back)
    }
    fn paste(&self, window: isize) -> Result<(), String> {
        win::paste_into(window)
    }
    fn turn(&self, on: bool) {
        if let Some(l) = &*lock(&self.listener) {
            l.turn(on);
        }
    }
    fn stop(&self) {
        lock(&self.listener).take();
    }
}

/// Clipboard history, running. Call [`Clipboard::stop`] before the program ends.
pub struct Clipboard {
    core: Arc<Core>,
    ready: Arc<AtomicBool>,
}

impl Clipboard {
    /// Run the ordinary history and window with a supplied clipboard backend.
    /// No Windows clipboard listener is created on this path.
    pub fn with_doer(folder: &Path, host: Arc<dyn Host>, doer: Arc<dyn Doer>) -> Clipboard {
        let keeper = Keeper::start(folder, win::now, host.clone());
        let ready = Arc::new(AtomicBool::new(true));
        Clipboard { core: Arc::new(Core { keeper, host, doer }), ready }
    }

    /// Returns at once. `folder` is its own, and nothing else goes in it.
    pub fn start(folder: &Path, host: Arc<dyn Host>) -> Clipboard {
        Clipboard::start_in(folder, host, None)
    }

    /// The same on another clipboard than his, for the self-check and measuring.
    pub fn start_in(folder: &Path, host: Arc<dyn Host>, inside: Option<Station>) -> Clipboard {
        let keeper = Keeper::start(folder, win::now, host.clone());
        let ready = Arc::new(AtomicBool::new(false));
        let ear = Arc::new(Ear { ready: ready.clone(), keeper: keeper.clone(), host: host.clone() });
        let listener = Listener::start(ear, inside).inspect_err(|e| host.log(&format!("clipboard: FAILED to start listening: {e}"))).ok();
        let doer = Arc::new(Real { listener: Mutex::new(listener) });
        doer.turn(keeper.settings().on);
        Clipboard { core: Arc::new(Core { keeper, host, doer }), ready }
    }

    /// The shortcut was pressed: open the window, or close it when it's open. Call it as soon as the shortcut comes,
    /// because Windows only lets a program take the keyboard right after one.
    pub fn open(&self) {
        window::toggle(&self.core, win::in_front());
    }

    pub fn ready(&self) -> bool { self.ready.load(Ordering::Acquire) }

    pub fn is_on(&self) -> bool {
        self.core.keeper.is_on()
    }

    /// Start or stop keeping what he copies. It's remembered.
    pub fn turn(&self, on: bool) {
        self.core.turn(on);
    }

    /// Delete everything, pinned things and pictures too, and the key with it.
    pub fn wipe(&self) -> std::io::Result<()> {
        self.core.keeper.wipe()
    }

    /// Save what's on its way and end the threads.
    pub fn stop(&self) {
        window::close_and_wait();
        self.core.doer.stop();
        self.core.keeper.stop();
    }

    /// For tests and measuring.
    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }
}
