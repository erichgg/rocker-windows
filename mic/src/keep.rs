//! What's true now, and what to do when something changes. It knows nothing about Windows, so tests can give it made-up
//! microphones and never touch a real one.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

use crate::device::Given;
use crate::record::Record;
use crate::who::Who;
use crate::{App, Log, Mic, Msg, Now, State};

/// While something can't be read, retry after this long, then twice as long, and so on.
const AGAIN: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_secs(60);
/// A lost callback mustn't leave a crossed-out microphone indefinitely.
const VERIFY_MUTED: Duration = Duration::from_secs(2);

/// One program's hold on one microphone.
#[derive(Debug, Clone)]
pub struct Use {
    pub who: Who,
    pub mic: String,
    pub listening: bool,
    pub shared: bool,
}

/// The sound system, or a made-up one.
pub trait Devices {
    /// Find the microphones that are plugged in. Gives how many are there and can't be read.
    fn find_mics(&mut self) -> Result<usize, String>;
    /// Find who has them open.
    fn find_uses(&mut self) -> Result<(), String>;
    /// A program just opened one.
    fn opened(&mut self, mic: &str, session: Given) -> Result<(), String>;
    /// Each microphone, read now. `undone` is left empty.
    fn mics(&self) -> Vec<Mic>;
    fn uses(&self) -> Vec<Use>;
    /// Ok only when it was read back and it's so.
    fn set_mute(&mut self, mic: &str, on: bool) -> Result<(), String>;
    /// The running apps that the record knows.
    fn running(&self, record: &Record) -> Vec<Who>;
}

pub struct Keeper<D: Devices> {
    pub dev: D,
    log: Log,
    record: Record,
    mute_all: bool,
    /// The microphones that were there at the last look. One that isn't in here is new.
    seen: HashSet<String>,
    /// Asked to change, and didn't.
    refused: HashSet<String>,
    undone: HashMap<String, SystemTime>,
    unread: usize,
    wrong: Option<String>,
    running: Vec<Who>,
    /// The apps that are listening, and since when.
    since: HashMap<String, Option<SystemTime>>,
    /// The first look is over, so whoever starts now is seen starting.
    watching: bool,
}

pub fn run<D: Devices>(dev: D, inbox: Receiver<Msg>, log: Log, record: io::Result<Record>, mute_all: bool, mut changed: impl FnMut(Now)) {
    let record = record.unwrap_or_else(|e| {
        log(&format!("FAILED mic: the list of apps that have used one can't be read: {e}"));
        Record::nowhere()
    });
    let mut keeper = Keeper::new(dev, log, record, mute_all);
    let mut discord = crate::discord::Heard::default();
    let mut last = keeper.now();
    changed(last.clone());
    let mut wait = AGAIN;
    loop {
        let retry = keeper.trouble() || last.unread > 0;
        let first = if retry {
            inbox.recv_timeout(wait)
        } else if last.mute_all || (!last.mics.is_empty() && last.all_muted()) {
            inbox.recv_timeout(VERIFY_MUTED)
        } else if last.discord.is_some() {
            inbox.recv_timeout(crate::discord::STALE)
        } else {
            inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let first = match first {
            Ok(msg) => {
                wait = AGAIN;
                msg
            }
            Err(RecvTimeoutError::Timeout) if !retry => {
                // Recheck endpoints without walking the running programs or opening any audio stream.
                keeper.check_endpoints();
                Msg::State
            }
            Err(RecvTimeoutError::Timeout) => {
                wait = (wait * 2).min(LONGEST);
                Msg::Look
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Everything that's waiting is answered at once. Plugging one thing in sends a handful.
        let mut look = false;
        let mut news = false;
        for msg in std::iter::once(first).chain(inbox.try_iter()) {
            match msg {
                Msg::Stop => return,
                Msg::Look => (look, news) = (true, true),
                Msg::Discord(muted) => discord.hear(muted, Instant::now()),
                msg => {
                    news = true;
                    keeper.hear(msg);
                }
            }
        }
        if look {
            keeper.look();
        }
        // It says the same every few seconds, and that's nothing new.
        if !news && discord.says(Instant::now()) == last.discord {
            continue;
        }
        let mut now = keeper.now();
        discord.put(&mut now, Instant::now());
        if now != last {
            last = now.clone();
            changed(now);
        }
    }
}

impl<D: Devices> Keeper<D> {
    pub fn new(dev: D, log: Log, record: Record, mute_all: bool) -> Keeper<D> {
        let mut new = Keeper { dev, log, record, mute_all, seen: HashSet::new(), refused: HashSet::new(), undone: HashMap::new(), unread: 0, wrong: None, running: vec![], since: HashMap::new(), watching: false };
        new.look();
        new
    }

    /// Something can't be read or changed, so it's worth trying again.
    fn trouble(&self) -> bool {
        self.unread > 0 || self.wrong.is_some() || !self.refused.is_empty()
    }

    pub fn hear(&mut self, msg: Msg) {
        match msg {
            Msg::MuteAll(on) => self.set_all(on),
            Msg::Mute { mic, on: false, ours: false } if self.mute_all => self.was_undone(mic),
            Msg::Opened { mic, session } => {
                if let Err(e) = self.dev.opened(&mic, session) {
                    (self.log)(&format!("FAILED mic: a program opened a microphone and can't be read: {e}"));
                    // The whole list is made again instead, and that says so if it fails too.
                    self.look();
                }
            }
            Msg::Look => self.look(),
            Msg::Mute { .. } | Msg::State | Msg::Discord(_) | Msg::Stop => {}
        }
    }

    fn was_undone(&mut self, mic: String) {
        (self.log)("mic: something else unmuted a microphone while they were all muted. Windows doesn't say what");
        self.undone.insert(mic, SystemTime::now());
    }

    fn set_all(&mut self, on: bool) {
        self.mute_all = on;
        self.undone.clear();
        self.refused.clear();
        self.find_mics();
        for mic in self.dev.mics() {
            self.set(&mic.id, on);
        }
    }

    fn set(&mut self, mic: &str, on: bool) {
        match self.dev.set_mute(mic, on) {
            Ok(()) => {
                self.refused.remove(mic);
            }
            Err(e) => {
                if self.refused.insert(mic.to_string()) {
                    (self.log)(&format!("FAILED mic: {} a microphone: {e}", if on { "muting" } else { "unmuting" }));
                }
            }
        }
    }

    fn find_mics(&mut self) {
        match self.dev.find_mics() {
            Ok(unread) => {
                if unread > 0 && self.unread == 0 {
                    (self.log)(&format!("FAILED mic: {unread} plugged in and can't be read"));
                }
                (self.unread, self.wrong) = (unread, None);
            }
            Err(e) => self.fail("Windows' sound service isn't answering.", &e),
        }
    }

    fn fail(&mut self, plain: &str, why: &str) {
        if self.wrong.as_deref() != Some(plain) {
            (self.log)(&format!("FAILED mic: {why}"));
        }
        self.wrong = Some(plain.into());
    }

    fn check_endpoints(&mut self) {
        self.find_mics();
        let there: Vec<Mic> = self.dev.mics();
        if self.mute_all {
            // First of all, so a new microphone is live for as short a time as it can be. One that something else unmuted
            // isn't new: it stays as it is, and shows.
            let new = there.iter().filter(|m| m.muted != Some(true) && (!self.seen.contains(&m.id) || self.refused.contains(&m.id)));
            for id in new.map(|m| m.id.clone()).collect::<Vec<_>>() {
                self.set(&id, true);
            }
        }
        self.seen = there.into_iter().map(|m| m.id).collect();
        self.refused.retain(|id| self.seen.contains(id));
        self.undone.retain(|id, _| self.seen.contains(id));
    }

    pub fn look(&mut self) {
        self.check_endpoints();
        if self.wrong.is_none()
            && let Err(e) = self.dev.find_uses()
        {
            self.fail("Windows won't say which apps are using the microphone.", &e);
        }
        self.running = self.dev.running(&self.record);
    }

    pub fn now(&mut self) -> Now {
        let mut mics = self.dev.mics();
        if self.mute_all {
            // The news of it can be lost. The state can't.
            for mic in mics.iter().filter(|m| m.muted == Some(false)).map(|m| m.id.clone()).collect::<Vec<_>>() {
                if !self.refused.contains(&mic) && !self.undone.contains_key(&mic) {
                    self.was_undone(mic);
                }
            }
        }
        for mic in &mut mics {
            mic.undone = self.undone.get(&mic.id).copied();
        }
        let blind = mics.iter().filter(|m| m.muted.is_none()).count();
        let mut apps = apps(self.dev.uses());
        for app in &apps {
            // Windows' own parts are always running, so "mic closed" beside them would say nothing.
            let file = app.program.as_deref().filter(|p| !crate::who::in_windows(p)).map(desk_tools::program::file_name);
            if let Some(Err(e)) = file.map(|file| self.record.add(file, &app.name)) {
                (self.log)(&format!("FAILED mic: the list of apps that have used one can't be saved: {e}"));
            }
            // It has one open now, so it's running, and it stays in the list when it closes it.
            if app.program.is_some() && !self.running.iter().any(|w| w.key == app.key) {
                self.running.push(Who { key: app.key.clone(), name: app.name.clone(), program: app.program.clone() });
            }
        }
        for who in &self.running {
            if !apps.iter().any(|a| a.key == who.key) && who.program.as_deref().is_some_and(|p| self.record.fits(desk_tools::program::file_name(p), &who.name)) {
                apps.push(App { key: who.key.clone(), name: who.name.clone(), program: who.program.clone(), state: State::Closed, since: None, on: vec![], shared: false });
            }
        }
        let was = std::mem::take(&mut self.since);
        for app in apps.iter_mut().filter(|a| a.state == State::Listening) {
            app.since = was.get(&app.key).copied().unwrap_or_else(|| self.watching.then(SystemTime::now));
            self.since.insert(app.key.clone(), app.since);
        }
        self.watching = true;
        for app in &mut apps {
            if app.name.trim().is_empty() {
                app.name = "A program Windows won't name".into();
            }
        }
        apps.sort_by_key(|a| (a.state, a.name.to_lowercase(), a.key.clone()));
        let wrong = self.wrong.clone().or_else(|| (!self.refused.is_empty()).then(|| if self.mute_all { "A microphone didn't mute.".into() } else { "A microphone didn't unmute.".into() }));
        Now { mics, apps, mute_all: self.mute_all, unread: self.unread + blind, wrong, discord: None, discord_was: None }
    }
}

/// One line for each app, from every program and every microphone.
fn apps(uses: Vec<Use>) -> Vec<App> {
    let mut found: Vec<App> = vec![];
    for one in uses {
        let state = if one.listening { State::Listening } else { State::Open };
        match found.iter_mut().find(|a| a.key == one.who.key) {
            None => found.push(App { key: one.who.key, name: one.who.name, program: one.who.program, state, since: None, on: vec![one.mic], shared: one.shared }),
            Some(app) => {
                app.shared |= one.shared;
                // Where it's listening says more than where it only could be.
                if state < app.state {
                    (app.state, app.on) = (state, vec![one.mic]);
                } else if state == app.state && !app.on.contains(&one.mic) {
                    app.on.push(one.mic);
                    app.on.sort();
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
