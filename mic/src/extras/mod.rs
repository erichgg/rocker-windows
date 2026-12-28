//! What goes with the microphone's icon and panel: one shortcut that mutes everywhere, a sign, sounds, and push to talk.
//! Which ideas came from where, and what was left out, is in ../../BEST-OF.md.
//!
//! The app makes one [`Extras`], tells it each time the microphones change, and passes on what it asks for.

pub mod brain;
pub mod hands;
mod join;
pub mod pick;
pub mod settings;
pub mod shortcut;
pub mod sign;
pub mod sounds;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crate::{Log, Now};
use hands::Msg;
pub use join::Joined;
use pick::{Pressed, What};
pub use settings::Settings;
use shortcut::may_talk;

/// While this is alive, the shortcut is ours. Dropping it lets go of it, and closes a microphone that push to talk has open.
pub struct Extras {
    inner: Arc<Inner>,
    thread: Option<JoinHandle<()>>,
}

struct Inner {
    tell: Sender<Msg>,
    /// Windows' number for the thread, to wake it.
    number: u32,
    settings: Mutex<Settings>,
    file: PathBuf,
    log: Log,
    fixture: bool,
    /// Another program can have the shortcut, and then the button mustn't promise it.
    ours: Arc<AtomicBool>,
}

/// One on and off switch for the settings page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub id: &'static str,
    pub text: String,
    pub on: bool,
}

impl Inner {
    fn send(&self, msg: Msg) {
        let _ = self.tell.send(msg);
        hands::wake(self.number);
    }

    fn settings(&self) -> Settings {
        *self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, new: Settings) -> Result<(), String> {
        new.shortcut.may_be_ours()?;
        may_talk(new.talk_key)?;
        new.save(&self.file).map_err(|e| {
            (self.log)(&format!("FAILED mic: the shortcut and sound settings can't be saved: {e}"));
            "That couldn't be saved".to_string()
        })?;
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = new;
        self.send(Msg::Settings(new));
        Ok(())
    }
}

impl Extras {
    /// Its settings go in `mic-extras.txt` in `home`. `mute_all` is called on another thread, and should come straight
    /// back: `Mics::mute_all` does.
    pub fn start(log: Log, home: &Path, mute_all: impl Fn(bool) + Send + 'static) -> Result<Extras, String> {
        Self::start_in(log, home, crate::fixture_mode(), mute_all)
    }

    fn start_in(log: Log, home: &Path, fixture: bool, mute_all: impl Fn(bool) + Send + 'static) -> Result<Extras, String> {
        let file = home.join("mic-extras.txt");
        let settings = Settings::read(&file).unwrap_or_else(|e| {
            log(&format!("FAILED mic: the shortcut and sound settings can't be read, so they're as they came: {e}"));
            Settings::default()
        });
        let ((tell, inbox), (say, hear)) = (channel(), channel());
        let ours = Arc::new(AtomicBool::new(false));
        let (to, is_ours) = (log.clone(), ours.clone());
        let job = move || hands::run(inbox, settings, to, Box::new(mute_all), is_ours, fixture, move |number| say.send(number).unwrap_or(()));
        let thread = thread::Builder::new().name("mic-keys".into()).spawn(job).map_err(|e| e.to_string())?;
        let number = hear.recv().map_err(|_| "the thread for the shortcut didn't start")?;
        Ok(Extras { inner: Arc::new(Inner { tell, number, settings: Mutex::new(settings), file, log, ours, fixture }), thread: Some(thread) })
    }

    /// The microphones changed, or this is the first look at them. Call it with every `Now` that `Mics` gives.
    pub fn changed(&self, now: &Now) {
        self.inner.send(Msg::Now(Box::new(now.clone())));
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings()
    }

    /// Change them, now and for next time. Err is why not, in words for the screen, and then nothing changed.
    pub fn set(&self, new: Settings) -> Result<(), String> {
        self.inner.set(new)
    }

    /// "Ctrl+Alt+M", for the panel's button. Empty while the shortcut is switched off, or another program has it.
    pub fn keys(&self) -> String {
        if self.inner.ours.load(Relaxed) { self.settings().shortcut.on_button() } else { String::new() }
    }

    /// For the page behind the "?".
    pub fn switches(&self) -> Vec<Switch> {
        let s = self.settings();
        let key = shortcut::key_name(s.talk_key).unwrap_or_default();
        vec![
            Switch { id: "shortcut", text: if s.talk { format!("{} turns push to talk on or off", s.shortcut.on_button()) } else { format!("{} mutes and unmutes", s.shortcut.on_button()) }, on: s.shortcut_on },
            Switch { id: "sign", text: "Show mute changes on screen".into(), on: s.sign },
            Switch { id: "sound", text: "Play a quiet sound when mute changes".into(), on: s.sound },
            Switch { id: "talk", text: if s.talk { format!("Muted unless you hold {key}") } else { "Push to talk".into() }, on: s.talk },
        ]
    }

    /// One of them was pressed. Turning on the shortcut or push to talk asks which key, and Enter keeps the one it had.
    pub fn flip(&self, id: &str) {
        let s = self.settings();
        let done = match id {
            "shortcut" if !s.shortcut_on => self.pick(What::Shortcut),
            "talk" if !s.talk => self.pick(What::TalkKey),
            "shortcut" => self.set(Settings { shortcut_on: false, ..s }),
            "talk" => self.set(Settings { talk: false, ..s }),
            "sign" => self.set(Settings { sign: !s.sign, ..s }),
            "sound" => self.set(Settings { sound: !s.sound, ..s }),
            _ => return,
        };
        if let Err(e) = done {
            (self.inner.log)(&format!("FAILED mic: the switch {id}: {e}"));
        }
    }

    /// Open the window that takes the next key he presses.
    pub fn pick(&self, what: What) -> Result<(), String> {
        let s = self.settings();
        let has = match what {
            What::Shortcut => s.shortcut.on_button(),
            What::TalkKey => shortcut::key_name(s.talk_key).unwrap_or_default(),
            What::Output => return Err("the sound output's shortcut isn't the microphone's".into()),
        };
        // Pressing the one he has would mute, and never reach the window. Nothing is saved until he chooses.
        self.inner.send(Msg::Settings(Settings { shortcut_on: false, talk: false, ..s }));
        let (inner, after) = (self.inner.clone(), self.inner.clone());
        let try_it = move |p: Option<Pressed>| {
            let s = inner.settings();
            let new = match (what, p) {
                (What::Shortcut, Some(Pressed::Shortcut(shortcut))) => Settings { shortcut, shortcut_on: true, ..s },
                (What::Shortcut, _) => Settings { shortcut_on: true, ..s },
                (What::TalkKey, Some(Pressed::TalkKey(talk_key))) => Settings { talk_key, talk: true, ..s },
                (What::TalkKey, _) => Settings { talk: true, ..s },
                (What::Output, _) => s,
            };
            if what == What::Shortcut && !inner.fixture && !hands::is_free(&new.shortcut) {
                return Err(format!("Another program has {}. Try another one", new.shortcut.on_button()));
            }
            inner.set(new)
        };
        let closed = move |chose: bool| {
            if !chose {
                after.send(Msg::Settings(after.settings()));
            }
        };
        let opened = pick::open(what, has, try_it, closed);
        if opened.is_err() {
            self.inner.send(Msg::Settings(self.settings()));
        }
        opened
    }

    /// Only for tests: as if Windows had handed the shortcut over.
    #[doc(hidden)]
    pub fn press_made(&self) {
        hands::press_made(self.inner.number);
    }
}

impl Drop for Extras {
    fn drop(&mut self) {
        self.inner.send(Msg::Stop);
        let _ = self.thread.take().map(|t| t.join());
    }
}

#[cfg(test)]
mod tests;
