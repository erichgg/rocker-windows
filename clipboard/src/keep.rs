//! The one that keeps things: it takes copies from the clipboard's thread, saves them, and forgets them on time.
//! It's asleep unless something was copied or something is due to go.

use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::*;

use crate::board::{Apps, Copied, MOST, Raw, What, Why};
use crate::store::{HEAD, Head, Health, Kind, Part, Side, State, Store};
use crate::{Host, picture, win};
use crate::win::Back;

pub const DAY: u64 = 86400;
/// The choices for how long to keep things, in days.
pub const DAYS: [u32; 3] = [1, 7, 30];

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// His choices, and how many private copies were skipped today. Nothing about what they were.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub on: bool,
    pub keep: u32,
    /// Which day it is, and how many.
    pub skipped: (u64, u32),
    /// Programs whose copies are never kept, as he listed them: "notes.exe".
    pub ignore: Vec<String>,
}

impl Settings {
    /// Read the saved preference without starting a listener or opening the history.
    pub fn enabled_in(folder: &Path) -> bool {
        Self::load(&folder.join("settings.txt")).on
    }

    fn load(file: &Path) -> Settings {
        // When it's there but can't be read, nothing goes sooner than he may have asked for.
        Self::read(file).unwrap_or_else(|_| Settings { on: false, keep: 30, skipped: (0, 0), ignore: Vec::new() })
    }

    fn read(file: &Path) -> io::Result<Settings> {
        let text = match fs::read_to_string(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Settings { on: false, keep: 7, skipped: (0, 0), ignore: Vec::new() });
            }
            other => other?,
        };
        let value = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=')?.parse::<u64>().ok());
        let keep = value("keep").map(|k| k as u32).filter(|k| DAYS.contains(k)).unwrap_or(30);
        let ignore = text.lines().find_map(|l| l.strip_prefix("ignore=")).map(crate::board::programs).unwrap_or_default();
        // Only the single opt-in written by save counts. Never pick a winner among conflicting settings.
        let mut switches = text.lines().filter(|line| line.split_once('=').is_some_and(|(key, _)| key.trim() == "on"));
        let on = switches.next() == Some("on=1") && switches.next().is_none()
            && matches!(file.with_extension("off").try_exists(), Ok(false));
        Ok(Settings { on, keep, skipped: (value("day").unwrap_or(0), value("skipped").unwrap_or(0) as u32), ignore })
    }

    // The installer and the tray share both settings.txt and its staging files.
    // Windows releases the exclusive handle even if its owner exits mid-save.
    fn lock_file(file: &Path) -> io::Result<fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
        let path = file.with_extension("lock");
        crate::store::retry_for(std::time::Duration::from_millis(500), || {
            fs::File::options().write(true).create(true).truncate(false).share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0).open(&path)
        })
    }

    fn save(&self, file: &Path) -> io::Result<()> {
        let new = file.with_extension("new");
        let ignore = self.ignore.join(";");
        let text = format!("on={}\nkeep={}\nday={}\nskipped={}\nignore={ignore}\n", self.on as u8, self.keep, self.skipped.0, self.skipped.1);
        let off = file.with_extension("off");
        if let Err(error) = fs::write(&new, &text).and_then(|_| fs::rename(&new, file)) {
            if self.on {
                return Err(error);
            }
            // A blocked staging path must not restore an old opt-in. If replacement
            // is blocked too, leave this veto beside the old file for the next start.
            fs::write(&off, &text)?;
            return fs::rename(off, file);
        }
        match fs::remove_file(off) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Stamp {
    session: u64,
    removed: usize,
}

struct Policy {
    // Only a sequence number, never the skipped text or a fingerprint of it.
    firefox: u32,
    settings: Settings,
    unsaved: bool,
    pending_off: bool,
    cleared_at: Option<u64>,
    session: u64,
    // Removing an exclusion cannot revive an older copy. Only remember changes since opt-in.
    removed: Vec<String>,
}

impl Policy {
    fn allows(&self, stamp: Stamp, apps: &Apps) -> bool {
        self.settings.on && self.session == stamp.session
            && !apps.private(&self.settings.ignore) && !apps.private(&self.removed[stamp.removed..])
    }
}

struct Pending {
    copy: Copied,
    stamp: Stamp,
    apps: Apps,
}

enum Ask {
    New(Pending),
    Skipped(Why),
    /// Something is due to go, or there may be room again.
    Look,
    /// Everything before this is done.
    Done(Sender<()>),
    End,
}

pub struct Keeper {
    file: PathBuf,
    folder: PathBuf,
    clock: fn() -> u64,
    host: Arc<dyn Host>,
    policy: Mutex<Policy>,
    /// `policy.settings.on` again. That lock is held while a copy is written, and the tray asks this every second on the thread
    /// that answers his keys and clicks, so it must never wait for the disk.
    on: AtomicBool,
    /// Nothing when the files couldn't be opened. It's tried again each time something is copied.
    store: Mutex<Option<Store>>,
    /// Copies there wasn't room for on the disk, still in memory.
    waiting: Mutex<VecDeque<Pending>>,
    asks: Mutex<Sender<Ask>>,
    /// How much was copied and isn't saved yet. The clipboard's thread waits when it's too much.
    busy: (Mutex<usize>, Condvar),
    alarm: Alarm,
    /// He's been told how the last start went.
    told: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// What the window says along the bottom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Said {
    pub on: bool,
    pub keep: u32,
    pub skipped: u32,
    /// Copies that are only in memory, because the disk is full.
    pub waiting: usize,
    /// Pictures are at their limit.
    pub full: bool,
    pub broken: bool,
    pub unsaved: bool,
    pub health: Health,
}

impl Keeper {
    pub fn start(folder: &Path, clock: fn() -> u64, host: Arc<dyn Host>) -> Arc<Keeper> {
        let (asks, inbox) = channel();
        let file = folder.join("settings.txt");
        let settings = Settings::load(&file);
        let keeper = Arc::new(Keeper {
            on: AtomicBool::new(settings.on),
            policy: Mutex::new(Policy {
                firefox: 0,
                settings,
                unsaved: file.with_extension("off").exists(),
                pending_off: false,
                cleared_at: None,
                session: 0,
                removed: Vec::new(),
            }),
            file,
            folder: folder.into(),
            clock,
            host,
            store: Mutex::default(),
            waiting: Mutex::default(),
            alarm: Alarm::new(asks.clone()),
            asks: Mutex::new(asks),
            busy: Default::default(),
            told: AtomicBool::new(false),
            thread: Mutex::default(),
        });
        let mine = keeper.clone();
        let made = std::thread::Builder::new().name("clipboard-keep".into()).spawn(move || mine.run(inbox));
        match made {
            Ok(t) => *lock(&keeper.thread) = Some(t),
            Err(e) => keeper.host.log(&format!("clipboard: FAILED to start its thread: {e}")),
        }
        keeper.look();
        keeper
    }

    fn run(&self, inbox: Receiver<Ask>) {
        while let Ok(first) = inbox.recv() {
            // Everything that's waiting is saved together, so a hundred copies are one trip to the disk.
            let (mut end, mut skipped, mut done) = (false, 0, Vec::new());
            for ask in std::iter::once(first).chain(inbox.try_iter()) {
                match ask {
                    Ask::New(c) => {
                        let size = c.copy.size();
                        self.keep(c);
                        *lock(&self.busy.0) -= size;
                        self.busy.1.notify_all();
                    }
                    Ask::Skipped(Why::TooBig) => self.host.log("clipboard: a copy over 256 MB wasn't kept"),
                    Ask::Skipped(_) => skipped += 1,
                    Ask::Look => {}
                    Ask::Done(tell) => done.push(tell),
                    Ask::End => end = true,
                }
            }
            if skipped > 0 {
                let today = win::today((self.clock)());
                self.change(|s| s.skipped = (today, if s.skipped.0 == today { s.skipped.1 } else { 0 } + skipped));
                self.host.rows_changed();
            }
            self.catch_up();
            for tell in done {
                let _ = tell.send(());
            }
            if end {
                break;
            }
        }
    }

    pub fn copied(&self, c: Copied) {
        let Some(stamp) = self.begin() else { return };
        let apps = Apps::new(c.from.as_deref(), None);
        self.enqueue(c, stamp, apps);
    }

    pub(crate) fn begin(&self) -> Option<Stamp> {
        self.begin_update(None)
    }

    pub(crate) fn begin_update(&self, posted: Option<u32>) -> Option<Stamp> {
        let p = lock(&self.policy);
        if let (Some(sent), Some(cleared)) = (posted, p.cleared_at) {
            // MSG.time is the low 32 bits of the uptime in ms. A message
            // posted in the same clock tick as Clear is ambiguous, so skip it.
            let now = win::uptime();
            let age = (now as u32).wrapping_sub(sent);
            if now.saturating_sub(age as u64) <= cleared {
                return None;
            }
        }
        p.settings.on.then_some(Stamp { session: p.session, removed: p.removed.len() })
    }

    pub(crate) fn allows(&self, stamp: Stamp, apps: &Apps) -> bool {
        lock(&self.policy).allows(stamp, apps)
    }

    pub(crate) fn enqueue(&self, c: Copied, stamp: Stamp, apps: Apps) {
        let size = c.size();
        let (busy, freed) = &self.busy;
        let mut held = lock(busy);
        while *held > 0 && *held + size > MOST {
            held = freed.wait(held).unwrap_or_else(|e| e.into_inner());
        }
        if !self.allows(stamp, &apps) {
            return;
        }
        *held += size;
        drop(held);
        self.ask(Ask::New(Pending { copy: c, stamp, apps }));
    }

    pub(crate) fn offer(&self, stamp: Stamp, number: u32) {
        let mut p = lock(&self.policy);
        let new = p.settings.on && p.session == stamp.session && p.removed.len() == stamp.removed && p.firefox != number;
        if new { p.firefox = number; }
        drop(p);
        // A page that's open shows "Keep it", or takes it away.
        if new { self.host.rows_changed(); }
    }

    pub(crate) fn firefox(&self) -> u32 { lock(&self.policy).firefox }

    pub fn skipped(&self, why: Why) {
        self.ask(Ask::Skipped(why));
    }

    pub fn look(&self) {
        self.ask(Ask::Look);
    }

    fn ask(&self, a: Ask) {
        let _ = lock(&self.asks).send(a);
    }

    /// Work with the store, opening it first when it isn't.
    pub fn with<T>(&self, job: impl FnOnce(&mut Store) -> io::Result<T>) -> io::Result<T> {
        let mut store = lock(&self.store);
        if store.is_none() {
            let opened = Store::open(&self.folder, (self.clock)())?;
            if opened.health != Health::default() {
                let h = &opened.health;
                self.host.log(&format!("clipboard: {} mended, {} lost{}", h.mended, h.lost, if h.locked_out { ", and Windows couldn't unlock the old list" } else { "" }));
            }
            *store = Some(opened);
        }
        job(store.as_mut().expect("it was just opened"))
    }

    fn keep(&self, c: Pending) {
        // In the order they were copied.
        let mut waiting = lock(&self.waiting);
        if !self.allows(c.stamp, &c.apps) {
            return;
        }
        if waiting.is_empty() {
            match self.save(&c) {
                Ok(()) => return,
                Err(e) => self.host.log(&format!("clipboard: FAILED to save a copy: {e}")),
            }
        }
        waiting.push_back(c);
        // They're only in memory, so there's a limit. The oldest go first.
        while waiting.len() > 1 && waiting.iter().map(|c| c.copy.size()).sum::<usize>() > MOST / 4 {
            waiting.pop_front();
        }
    }

    fn save(&self, c: &Pending) -> io::Result<()> {
        // Something it can't read, such as a kind of picture nobody uses, is passed over and never tried again.
        let Some((head, side)) = pack(&c.copy) else { return Ok(()) };
        self.with(|s| {
            // Serialize the final add (including duplicate refreshes) with policy changes.
            // Never hold the settings lock during packing, opening the store, or waiting for it.
            let policy = lock(&self.policy);
            if policy.allows(c.stamp, &c.apps) {
                s.add(head, side, c.copy.when)?;
                return Ok(true);
            }
            Ok(false)
        }).map(|saved| { if saved { self.host.rows_changed(); } })
    }

    /// Save what was waiting for room, forget what's due, and set the alarm for the next one.
    fn catch_up(&self) {
        let now = (self.clock)();
        let keep = lock(&self.policy).settings.keep as u64 * DAY;
        match self.with(|s| s.expire(now, keep)) {
            Ok(0) => {}
            Ok(_) => {
                crate::window::erased();
                self.host.rows_changed();
            }
            Err(e) => self.host.log(&format!("clipboard: FAILED to forget what's due: {e}")),
        }
        let mut waiting = lock(&self.waiting);
        // A full disk can stall the first copy indefinitely. Revoke later copies too.
        waiting.retain(|c| self.allows(c.stamp, &c.apps));
        while let Some(c) = waiting.front() {
            if c.copy.when + keep > now && self.save(c).is_err() {
                break;
            }
            waiting.pop_front();
        }
        let stuck = (!waiting.is_empty()).then_some(now);
        drop(waiting);
        let due = self.with(|s| s.settle().map(|_| s.next_due(keep))).ok().flatten();
        // What couldn't be saved or cleared is tried again in a minute, and not sooner.
        self.alarm.set(due.into_iter().chain(stuck).min().map(|d| d.max(now + 60)));
    }

    /// Change a setting for this session. Return whether it was saved for the next one too.
    pub fn change(&self, how: impl FnOnce(&mut Settings)) -> bool {
        let mut p = lock(&self.policy);
        let before = p.settings.clone();
        let update = fs::create_dir_all(&self.folder)
            .and_then(|_| Settings::lock_file(&self.file))
            .map(|guard| (guard, match Settings::read(&self.file) {
                // What's in it isn't text, so it holds no choices to lose. Left alone it would block every later save.
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    let vetoed = !matches!(self.file.with_extension("off").try_exists(), Ok(false));
                    Ok(Settings { on: before.on && !vetoed, ..before.clone() })
                }
                other => other,
            }));
        if let Ok((_, Ok(fresh))) = &update {
            p.settings = fresh.clone();
            // A skipped-copy count mustn't turn history back on after a failed switch-off.
            if p.pending_off { p.settings.on = false; }
        }
        let was_off = !p.settings.on;
        how(&mut p.settings);
        self.on.store(p.settings.on, Relaxed);
        let ended = before.on && (was_off || !p.settings.on);
        let changed = ended || before.on != p.settings.on || before.ignore != p.settings.ignore;
        if changed { p.firefox = 0; }
        if ended {
            p.session += 1;
            p.removed.clear();
        } else if changed && before.on {
            for name in before.ignore {
                if !p.settings.ignore.contains(&name) {
                    p.removed.push(name);
                }
            }
        }
        let result = update.and_then(|(_guard, latest)| {
            if let Err(error) = latest {
                // Don't replace choices we couldn't read. An explicit off must still veto an old opt-in.
                if !p.settings.on { fs::write(self.file.with_extension("off"), "on=0\n")?; }
                return Err(error);
            }
            p.settings.save(&self.file)
        });
        p.unsaved = result.is_err();
        p.pending_off = p.unsaved && !p.settings.on && !self.file.with_extension("off").exists();
        drop(p);
        if changed {
            self.look();
        }
        if let Err(e) = result {
            self.host.log(&format!("clipboard: FAILED to save its settings: {e}"));
            return false;
        }
        true
    }

    /// Whether he has it on. It never waits.
    pub fn is_on(&self) -> bool {
        self.on.load(Relaxed)
    }

    pub fn settings(&self) -> Settings {
        lock(&self.policy).settings.clone()
    }

    /// How long to keep things. What's now too old goes at once.
    pub fn keep_for(&self, days: u32) {
        self.change(|s| s.keep = days);
        self.catch_up();
    }

    // Invalidate reads and queued messages as well as disk retries. Take the
    // locks in the same order as keep(), and don't block settings during I/O.
    fn clear(&self, shown: Option<&[(u64, bool)]>, erase: impl FnOnce(&mut Store) -> io::Result<()>) -> io::Result<()> {
        let mut waiting = lock(&self.waiting);
        let retained = self.retained();
        let mut cancel = || {
            let mut policy = lock(&self.policy);
            policy.firefox = 0;
            policy.session += 1;
            policy.cleared_at = Some(win::uptime());
            policy.removed.clear();
            waiting.clear();
        };
        let result = if let Some(rows) = shown {
            let mut opened = false;
            let result = self.with(|s| {
                opened = true;
                // Check and erase under one lock. A confirmation belongs to
                // this set of copies, not just its count. One that's due is
                // only waiting to go, and he isn't shown it.
                let shown: std::collections::HashMap<_, _> = rows.iter().copied().collect();
                if !rows.iter().all(|&(id, pin)| s.state(id).is_some_and(|state| state.pinned == pin))
                    || s.index().iter().any(|(id, state)| retained(state) && !shown.contains_key(id)) {
                    return Err(io::Error::other("The list changed. Check it before clearing."));
                }
                cancel();
                erase(s)
            });
            // He did ask for these to go. Only a question that isn't true any more leaves what's waiting alone.
            if !opened { cancel(); }
            result
        } else {
            cancel(); // Even a failed store open must revoke pending copies.
            self.with(erase)
        };
        drop(waiting);
        crate::window::erased();
        self.host.rows_changed();
        result
    }

    pub fn wipe(&self) -> io::Result<()> {
        self.clear(None, Store::wipe)
    }

    pub fn clear_unpinned(&self) -> io::Result<()> {
        self.clear(None, |s| s.clear(false))
    }

    pub(crate) fn clear_shown(&self, all: bool, shown: &[(u64, bool)]) -> io::Result<()> {
        self.clear(Some(shown), |s| if all { s.wipe() } else { s.clear(false) })
    }

    fn retained(&self) -> impl Fn(&State) -> bool + use<> {
        let (now, keep) = ((self.clock)(), lock(&self.policy).settings.keep as u64 * DAY);
        move |s| s.pinned || s.since.saturating_add(keep) > now
    }

    /// Keep the guard through the first page read. Otherwise checking expiry
    /// can take the store lock between listing the copies and reading them.
    pub(crate) fn index(&self) -> (impl Drop + use<>, io::Result<Vec<(u64, State)>>, Said) {
        struct Check(Sender<Ask>);
        impl Drop for Check {
            fn drop(&mut self) {
                let _ = self.0.send(Ask::Look);
            }
        }
        let check = Check(lock(&self.asks).clone());
        let retained = self.retained();
        let (mut all, status) = match self.with(|s| Ok((s.index(), (s.full(), s.health.clone())))) {
            Ok((rows, status)) => (Ok(rows), Some(status)),
            Err(e) => (Err(e), None),
        };
        if let Ok(rows) = &mut all { rows.retain(|(_, s)| retained(s)); }
        (check, all, self.status(status))
    }

    /// Everything that isn't due to go. Forgetting is the other thread's work, so this never waits for it.
    pub fn read(&self) -> io::Result<Vec<(u64, State, Head)>> {
        let retained = self.retained();
        let mut all = self.with(Store::read)?;
        all.retain(|(_, s, _)| retained(s));
        self.look();
        Ok(all)
    }

    pub fn said(&self) -> Said {
        self.status(self.with(|s| Ok((s.full(), s.health.clone()))).ok())
    }

    fn status(&self, status: Option<(bool, Health)>) -> Said {
        let (s, unsaved) = {
            let p = lock(&self.policy);
            (p.settings.clone(), p.unsaved)
        };
        let today = win::today((self.clock)());
        let broken = status.is_none();
        let (full, health) = status.unwrap_or_default();
        Said {
            on: s.on,
            keep: s.keep,
            skipped: if s.skipped.0 == today { s.skipped.1 } else { 0 },
            waiting: lock(&self.waiting).len(),
            full,
            broken,
            unsaved,
            health,
        }
    }

    /// What went wrong with the files since last time, said once. Nothing when all is well.
    pub fn news(&self) -> String {
        self.news_for(&self.said().health)
    }

    pub(crate) fn news_for(&self, health: &Health) -> String {
        let news = match health.lost {
            _ if health.locked_out => "Windows couldn't unlock what was kept before, so this is a new list.".into(),
            0 => return String::new(),
            1 => "1 thing you copied was damaged on the disk, and it's gone.".into(),
            n => format!("{n} things you copied were damaged on the disk, and they're gone."),
        };
        if self.told.swap(true, Relaxed) { String::new() } else { news }
    }

    /// Everything needed to put it back the way it was copied.
    pub fn back(&self, id: u64, head: &Head) -> Result<Back, String> {
        self.restore(id, head, false)
    }

    pub(crate) fn restore(&self, id: u64, head: &Head, plain: bool) -> Result<Back, String> {
        // Both windows cache short text. Neither cache proves that the
        // copy still exists or that its retention time hasn't elapsed.
        self.with(|s| {
            if s.one(id).as_ref() != Some(head) || !s.state(id).as_ref().is_some_and(self.retained()) {
                return Ok(Err("That copy is gone.".into()));
            }
            Ok(Self::read_back(s, id, head, plain))
        }).map_err(|e| e.to_string())?
    }

    fn read_back(store: &Store, id: u64, head: &Head, plain: bool) -> Result<Back, String> {
        let part = |p| store.part(id, p);
        let whole = || if head.cut { part(Part::Text).and_then(|b| String::from_utf8(b).ok()) } else { Some(head.text.clone()) };
        let gone = |what: &str| format!("The rest of this {what} was damaged on the disk, so it can't be pasted.");
        Ok(match head.kind {
            Kind::Text if plain => Back { text: Some(whole().ok_or_else(|| gone("text"))?), ..Back::default() },
            Kind::Text => Back { text: Some(whole().ok_or_else(|| gone("text"))?), html: part(Part::Html), rtf: part(Part::Rtf), ..Back::default() },
            Kind::Files => {
                let files = whole().ok_or_else(|| gone("list"))?;
                Back { files: files.lines().map(PathBuf::from).collect(), ..Back::default() }
            }
            Kind::Picture => {
                let png = part(Part::Picture).ok_or_else(|| gone("picture"))?;
                let dib = picture::from_png(&png).map(|p| picture::to_dib(&p));
                Back { png: Some(png), dib, ..Back::default() }
            }
        })
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Save what's waiting, end the thread, and close the files.
    pub fn stop(&self) {
        self.ask(Ask::End);
        if let Some(t) = lock(&self.thread).take() {
            let _ = t.join();
        }
        self.alarm.set(None);
        // Lets go of the files, so another one can start in the same place.
        lock(&self.store).take();
    }

    /// Wait until everything asked for so far is done. For tests.
    pub fn finish(&self) {
        let (tell, hear) = channel();
        self.ask(Ask::Done(tell));
        let _ = hear.recv();
    }
}

/// What goes in the list, and what goes beside it.
fn pack(c: &Copied) -> Option<(Head, Side)> {
    let from = c.from.as_deref().map(win::name_of).unwrap_or_default();
    let mut head = Head { kind: Kind::Text, first: c.when, mark: c.mark(), from, text: String::new(), size: [0; 2], cut: false, folder: false };
    let mut side = Side::new();
    match &c.what {
        What::Text { text, rich } => {
            head.size[0] = text.chars().count().min(u32::MAX as usize) as u32;
            head.cut = text.len() > HEAD;
            head.text = text[..text.floor_char_boundary(HEAD)].into();
            if head.cut {
                side.push((Part::Text, text.as_bytes().to_vec()));
            }
            for (part, bytes) in [Part::Html, Part::Rtf].into_iter().zip(rich) {
                side.extend(bytes.as_ref().map(|b| (part, b.clone())));
            }
        }
        What::Files(files) => {
            head.kind = Kind::Files;
            head.size[0] = files.len() as u32;
            let all = files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join("\n");
            head.cut = all.len() > HEAD;
            head.text = all[..all.floor_char_boundary(HEAD)].into();
            if head.cut {
                side.push((Part::Text, all.into_bytes()));
            }
            // Only on this PC's own disks. Asking another PC can take half a minute.
            head.folder = files.first().is_some_and(|f| !f.to_string_lossy().starts_with(r"\\") && f.is_dir());
        }
        What::Picture(raw) => {
            head.kind = Kind::Picture;
            let (picture, png) = match raw {
                Raw::Png(b) => (picture::from_png(b)?, b.clone()),
                Raw::Dib(b) => {
                    let p = picture::from_dib(b)?;
                    let png = picture::to_png(&p)?;
                    (p, png)
                }
            };
            head.size = [picture.wide, picture.tall];
            side.push((Part::Small, picture::to_png(&picture::small(&picture))?));
            side.push((Part::Picture, png));
        }
    }
    Some((head, side))
}

/// Wakes the keeper once, at a time of day, and does nothing until then. Windows counts it even while the PC sleeps.
struct Alarm(PTP_TIMER, *mut Sender<Ask>);

unsafe impl Send for Alarm {}
unsafe impl Sync for Alarm {}

impl Alarm {
    fn new(to: Sender<Ask>) -> Alarm {
        unsafe extern "system" fn ring(_: PTP_CALLBACK_INSTANCE, to: *mut core::ffi::c_void, _: PTP_TIMER) {
            let _ = unsafe { &*to.cast::<Sender<Ask>>() }.send(Ask::Look);
        }
        let to = Box::into_raw(Box::new(to));
        // Without it, what's due goes at the next copy instead.
        Alarm(unsafe { CreateThreadpoolTimer(Some(ring), Some(to.cast()), None) }.unwrap_or_default(), to)
    }

    fn set(&self, at: Option<u64>) {
        if self.0.is_invalid() {
            return;
        }
        let due = at.map(|s| {
            let ticks = (s + 11_644_473_600) * 10_000_000;
            FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 }
        });
        // A minute's leeway lets Windows do it together with something else.
        unsafe { SetThreadpoolTimer(self.0, due.as_ref().map(std::ptr::from_ref), 0, Some(60_000)) };
    }
}

impl Drop for Alarm {
    fn drop(&mut self) {
        self.set(None);
        if !self.0.is_invalid() {
            unsafe {
                WaitForThreadpoolTimerCallbacks(self.0, true);
                CloseThreadpoolTimer(self.0);
            }
        }
        drop(unsafe { Box::from_raw(self.1) });
    }
}

#[cfg(test)]
mod privacy_tests;
