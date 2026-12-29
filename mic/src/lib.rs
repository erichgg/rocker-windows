//! Which programs have a microphone open, and one switch that mutes every microphone, for Desk Control.
//!
//! One thread does all of it. It sleeps until Windows says that something changed, so nothing is asked over and over.
//! It never opens a microphone, so it can't hear anything, and it never shows up as a listener itself.
//!
//! What "muted" guarantees, and what nobody can know, is in ../WHAT-MUTED-MEANS.md.

mod device;
pub mod discord;
pub mod extras;
mod keep;
#[doc(hidden)]
pub mod made;
mod record;
pub mod screens;
mod who;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;

pub use device::{check, listening, raw};
#[doc(hidden)]
pub use keep::Use;
use record::Record;
pub use who::Who;

/// Where a failure is written down. Desk Control passes its own log. A line never names an app.
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// One line of the self-check: what was looked at, and how it went. The same shape as the other tools'.
pub type Line = (&'static str, Result<String, String>);

fn fixture_mode() -> bool {
    #[cfg(not(feature = "released"))]
    { std::env::var_os("DESK_CONTROL_FAKE").is_some() }
    #[cfg(feature = "released")]
    { false }
}

fn fixture() -> Option<made::Made> {
    fixture_mode().then(|| made::Made::new(made::World::usual()))
}

/// What a microphone is plugged in with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// The sockets on the PC itself.
    BuiltIn,
    Usb,
    Bluetooth,
    /// Made by a program, such as Soundpad or NVIDIA Broadcast. The real microphone behind it is another one.
    Program,
    Other,
}

/// One capture device that's plugged in and switched on. Line in and Stereo Mix are in here too, because Windows treats them alike.
#[derive(Debug, Clone, PartialEq)]
pub struct Mic {
    pub id: String,
    /// "Microphone".
    pub name: String,
    /// What it's part of: "Realtek(R) Audio".
    pub by: String,
    pub link: Link,
    /// None when Windows can't say.
    pub muted: Option<bool>,
    /// Whether the device does the muting itself. Then it holds for everyone who goes through Windows. Some(false) is
    /// Windows muting in software, which doesn't reach a program that takes the microphone for itself alone.
    pub mutes_itself: Option<bool>,
    /// When something else last unmuted it while "mute all" was on. Windows never says what did.
    pub undone: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// Sound is running from a microphone to this app. It may still not pass it on: Discord on mute looks the same.
    Listening,
    /// It has a microphone ready, and nothing is running.
    Open,
    /// It's running, it has used a microphone before, and it has none open now.
    Closed,
}

/// One app, however many programs it's made of.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub key: String,
    pub name: String,
    /// The program file, for its picture. None when Windows won't say.
    pub program: Option<String>,
    pub state: State,
    /// When it started listening. None when it isn't, or when it already was before anyone was watching.
    pub since: Option<SystemTime>,
    /// The microphones it's listening on, or has open when it's listening on none.
    pub on: Vec<String>,
    /// Several programs share this one, and Windows only names the first.
    pub shared: bool,
}

impl App {
    /// Match the desktop app itself. A browser tab or a different program named Discord isn't enough.
    pub fn discord(&self) -> bool {
        discord::is_discord(self.program.as_deref().unwrap_or(&self.key))
    }
}

/// Whether an app gets his voice from this PC's microphones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hears {
    /// It gets his voice. Whether it passes it on is up to the app.
    Yes,
    /// It's listening, and gets silence.
    Silence,
    /// It's listening and should get silence, but the mute is only in software. See Mic::mutes_itself.
    ProbablySilence,
    /// It has the microphone open, and he's muted in Discord itself.
    MutedInDiscord,
    /// It has the microphone open, and its Mute button can't be read right now. See discord.rs.
    DiscordUnknown,
    /// It isn't listening.
    No,
}

/// Everything a screen needs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Now {
    pub mics: Vec<Mic>,
    /// Listening first, then open, then closed, each by name.
    pub apps: Vec<App>,
    /// "Mute all" is on: new microphones start muted, and an unmute by something else is noticed.
    pub mute_all: bool,
    /// Microphones that are there and couldn't be read. While this isn't 0, nothing can be promised.
    pub unread: usize,
    /// Something that didn't work, in plain words.
    pub wrong: Option<String>,
    /// Whether he's muted in Discord, while it's listening. None when its button can't be read.
    pub discord: Option<bool>,
    /// The last sure answer since it started listening, for when its window is out of sight. It can have changed since.
    pub discord_was: Option<bool>,
}

impl Now {
    /// Every microphone was found, read, and is muted. Never true on a guess.
    pub fn all_muted(&self) -> bool {
        self.unread == 0 && self.wrong.is_none() && self.mics.iter().all(|m| m.muted == Some(true))
    }

    /// The one Discord that's listening. With two of them, either could be the one he's muted in.
    pub(crate) fn discord_listening(&self) -> Option<&App> {
        let mut all = self.apps.iter().filter(|a| a.discord() && a.state == State::Listening);
        all.next().filter(|_| all.next().is_none())
    }

    /// What's known about his mute there, when Discord is the only one that could hear him. None when it isn't.
    pub fn about_discord(&self) -> Option<&'static str> {
        let hears = |what| self.apps.iter().any(|a| self.hears(a) == what);
        if hears(Hears::Yes) {
            None
        } else if hears(Hears::DiscordUnknown) {
            Some(match self.discord_was {
                Some(true) => "You were muted in Discord",
                Some(false) => "You weren't muted in Discord",
                None => "Discord has the mic open",
            })
        } else {
            hears(Hears::MutedInDiscord).then_some("You're muted in Discord")
        }
    }

    pub fn hears(&self, app: &App) -> Hears {
        if app.state != State::Listening {
            return Hears::No;
        }
        let on: Vec<&Mic> = self.mics.iter().filter(|m| app.on.contains(&m.id)).collect();
        // One that isn't in the list can't be vouched for, so it counts as live.
        if on.len() < app.on.len() || on.iter().any(|m| m.muted != Some(true)) {
            match self.discord {
                _ if !app.discord() => Hears::Yes,
                Some(false) => Hears::Yes,
                Some(true) => Hears::MutedInDiscord,
                None => Hears::DiscordUnknown,
            }
        } else if on.iter().all(|m| m.mutes_itself == Some(true)) {
            Hears::Silence
        } else {
            Hears::ProbablySilence
        }
    }
}

/// What wakes the thread.
pub(crate) enum Msg {
    /// A microphone's mute changed.
    Mute { mic: String, on: bool, ours: bool },
    /// A program opened one. Windows hands over its session, so it can't be missed.
    Opened { mic: String, session: device::Given },
    /// A program started or stopped listening.
    State,
    /// Something came or went, or a screen wants a fresh look.
    Look,
    MuteAll(bool),
    /// Discord's own Mute button changed.
    Discord(Option<bool>),
    Stop,
}

/// While this is alive, every change is passed on. Dropping it ends the thread. The microphones stay as they are:
/// a mute never ends because Desk Control closed.
pub struct Mics {
    tell: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl Mics {
    /// `record` is the small file with the apps that have had a microphone open. With no path, nothing's kept. With `mute_all`, everything is muted
    /// first. Without it, nothing is changed, not even a microphone that's already muted. `changed` is called on another
    /// thread, first with what there is, and then after every change. It mustn't wait for the thread that drops this.
    pub fn start(log: Log, record: PathBuf, mute_all: bool, changed: impl FnMut(Now) + Send + 'static) -> Mics {
        if let Some(made) = fixture() {
            return Self::start_made(made, log, mute_all, changed);
        }
        let (tell, inbox) = channel();
        let sender = tell.clone();
        let changed = discord::watched(tell.clone(), changed);
        let thread = thread::spawn(move || device::with_com(|| keep::run(device::Real::new(sender), inbox, log, Record::at(record), mute_all, changed)));
        Mics { tell, thread: Some(thread) }
    }

    /// The same, on made-up microphones, and with nothing kept. For tests.
    #[doc(hidden)]
    pub fn start_made(made: made::Made, log: Log, mute_all: bool, changed: impl FnMut(Now) + Send + 'static) -> Mics {
        let (tell, inbox) = channel();
        let known = Record::of(&made.get().running);
        let thread = thread::spawn(move || keep::run(made, inbox, log, Ok(known), mute_all, changed));
        Mics { tell, thread: Some(thread) }
    }

    /// Mute every microphone, or unmute every one, and keep it that way for the ones plugged in later. The answer comes
    /// through `changed`, once each has been read back.
    pub fn mute_all(&self, on: bool) {
        let _ = self.tell.send(Msg::MuteAll(on));
    }

    /// Read everything again. For when a screen opens, and when the PC wakes. Only this and a change can notice that an
    /// app with its microphone closed has started or quit.
    pub fn look(&self) {
        let _ = self.tell.send(Msg::Look);
    }
}

impl Drop for Mics {
    fn drop(&mut self) {
        let _ = self.tell.send(Msg::Stop);
        let _ = self.thread.take().map(|t| t.join());
    }
}
