//! The microphone's icon by the clock, the panel it opens, and the line for Desk Control's own panel.
//!
//! With DESK_CONTROL_FAKE set, which every test of the app does, all of it runs on made-up microphones. So no test, and
//! nothing that's clicked in one, can reach a real one.

pub mod draw;
mod icon;
pub mod panel;
mod saved;
pub mod words;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::made::Made;
#[cfg(test)]
use crate::made::World;
use crate::{Log, Mics, Now};
pub use icon::{Ask, Handle};
use saved::Saved;
use words::Words;

/// The apps that have had a microphone open.
const APPS: &str = "mic-apps.txt";

/// Set for good once anything in this program runs on made-up microphones, so `ask` can't reach the real icon.
static MADE_UP: AtomicBool = AtomicBool::new(false);

/// One on and off switch on the page behind the "?".
#[derive(Debug, Clone, PartialEq)]
pub struct Switch {
    pub id: String,
    pub text: String,
    pub on: bool,
}

/// What goes with the icon: the shortcut, the sign, the sounds, and push to talk. All of it's called on the icon's thread,
/// so none of it may wait for long.
pub trait Extras: Send {
    /// Called once. Keep the handle: it works from any thread.
    fn start(&mut self, mic: Handle);
    /// "Ctrl+Alt+M", for the button. Empty when there's no shortcut.
    fn keys(&self) -> String;
    /// Something changed. What was so, and what is. The first time, both are what there is.
    fn changed(&mut self, was: &Now, now: &Now);
    fn switches(&self) -> Vec<Switch>;
    /// One of them was pressed.
    fn flip(&mut self, id: &str);
}

/// The icon and everything behind it, on a thread of its own. Drop it to take the icon away. The microphones stay as they
/// are, muted or not.
pub struct Screens {
    handle: Handle,
    thread: Option<JoinHandle<()>>,
}

impl Screens {
    /// `home` is the folder its two small files go in.
    pub fn start(log: Log, home: &Path, extras: Option<Box<dyn Extras>>) -> Screens {
        Screens::begin(crate::fixture(), log, home, extras)
    }

    /// On these made-up microphones, and the icon isn't put by the clock: what it would show goes in `World::said`.
    #[doc(hidden)]
    pub fn start_made(made: Made, log: Log, home: &Path, extras: Option<Box<dyn Extras>>) -> Screens {
        Screens::begin(Some(made), log, home, extras)
    }

    fn begin(made: Option<Made>, log: Log, home: &Path, extras: Option<Box<dyn Extras>>) -> Screens {
        if made.is_some() {
            MADE_UP.store(true, Ordering::Relaxed);
        }
        let (say, hear) = channel();
        let home = home.to_path_buf();
        let thread = thread::Builder::new().name("microphone".into()).spawn(move || icon::run(made, log, home, extras, say)).ok();
        Screens { handle: hear.recv().unwrap_or(Handle::NONE), thread }
    }

    pub fn handle(&self) -> Handle {
        self.handle
    }
}

impl Drop for Screens {
    fn drop(&mut self) {
        self.handle.stop();
        let _ = self.thread.take().map(|t| t.join());
    }
}

/// Ask the running icon for something, from any program.
pub fn ask(what: Ask) {
    Handle::find(MADE_UP.load(Ordering::Relaxed) || crate::fixture_mode()).ask(what);
}

/// A quick control can report a missing icon instead of appearing to do nothing.
pub fn try_ask(what: Ask) -> bool {
    Handle::find(MADE_UP.load(Ordering::Relaxed) || crate::fixture_mode()).try_ask(what)
}

/// What the line on Desk Control's own panel says, for as long as this is alive. It only reads, and never mutes anything.
pub struct Row {
    mics: Option<Mics>,
    thread: Option<JoinHandle<()>>,
}

impl Row {
    /// `changed` is called on another thread: first with what there is, and then after every change.
    pub fn start(log: Log, home: &Path, changed: impl FnMut(Words) + Send + 'static) -> Row {
        Row::begin(crate::fixture(), log, home, changed)
    }

    #[doc(hidden)]
    pub fn start_made(made: Made, log: Log, home: &Path, changed: impl FnMut(Words) + Send + 'static) -> Row {
        Row::begin(Some(made), log, home, changed)
    }

    fn begin(made: Option<Made>, log: Log, home: &Path, mut changed: impl FnMut(Words) + Send + 'static) -> Row {
        let (tell, hear) = channel::<Now>();
        let say = move |now| drop(tell.send(now));
        let mics = match &made {
            Some(made) => {
                MADE_UP.store(true, Ordering::Relaxed);
                Mics::start_made(made.clone(), log, false, say)
            }
            None => Mics::start(log, home.join(APPS), false, say),
        };
        let home = home.to_path_buf();
        let thread = thread::spawn(move || {
            let mut first = true;
            loop {
                // A made-up microphone lives in one program, so in a test this one follows what the icon's program did.
                let next = match &made {
                    None => hear.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    Some(_) => hear.recv_timeout(Duration::from_millis(100)),
                };
                let mut now = match (next, &made) {
                    (Ok(now), _) => now,
                    (Err(RecvTimeoutError::Timeout), Some(made)) => {
                        let mut now = made.now();
                        let muted = Saved::read(&home).muted;
                        if now.mics.iter().all(|m| m.muted == Some(muted)) {
                            continue;
                        }
                        made.get().mics.iter_mut().for_each(|m| m.muted = Some(muted));
                        now.mics.iter_mut().for_each(|m| m.muted = Some(muted));
                        now
                    }
                    _ => return,
                };
                // Muting three microphones comes as three changes, and halfway through isn't worth showing.
                while !first && let Ok(newer) = hear.recv_timeout(Duration::from_millis(60)) {
                    now = newer;
                }
                first = false;
                now.mute_all = Saved::read(&home).muted;
                if now.mute_all {
                    now.mics.iter_mut().filter(|m| m.muted == Some(false)).for_each(|m| m.undone = Some(SystemTime::now()));
                }
                changed(words::words(&now, SystemTime::now(), &clock));
            }
        });
        Row { mics: Some(mics), thread: Some(thread) }
    }
}

impl Drop for Row {
    fn drop(&mut self) {
        // This ends the other one too, because nothing can talk to it any more.
        self.mics = None;
        let _ = self.thread.take().map(|t| t.join());
    }
}

/// Whether "mute all" is on, from the file. It touches no microphone.
pub fn left_muted(home: &Path) -> bool {
    Saved::read(home).muted
}

/// For when Desk Control is taken away, or goes back to a version without the icon: unmute what we muted, wait until each
/// one has been read back, and clear the file. Nothing happens if "mute all" isn't on. Only once the icon's program has ended.
pub fn let_go(home: &Path, log: Log) -> Result<(), String> {
    let_go_of(home, |say| Mics::start(log, PathBuf::new(), false, say))
}

fn let_go_of(home: &Path, start: impl FnOnce(Box<dyn FnMut(Now) + Send>) -> Mics) -> Result<(), String> {
    let saved = Saved::read(home);
    if !saved.muted {
        return Ok(());
    }
    let (tell, hear) = channel();
    let mics = start(Box::new(move |now| drop(tell.send(now))));
    let until = Instant::now() + Duration::from_secs(5);
    let mut asked = false;
    loop {
        let now: Now = hear.recv_timeout(until.saturating_duration_since(Instant::now())).map_err(|_| "a microphone is still muted. Windows' Sound settings can unmute it".to_string())?;
        if now.unread == 0 && now.wrong.is_none() && now.mics.iter().all(|m| m.muted == Some(false)) {
            break;
        }
        if !std::mem::replace(&mut asked, true) {
            mics.mute_all(false);
        }
    }
    Saved { muted: false, ..saved }.write(home).map_err(|e| format!("they're unmuted, but that can't be written down: {e}"))
}

/// "14:02", on this PC's clock.
fn clock(when: SystemTime) -> String {
    // Windows counts tenths of a microsecond since 1601.
    let ticks = when.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 }, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut here);
    }
    format!("{}:{:02}", here.wHour, here.wMinute)
}

#[cfg(test)]
mod tests;
