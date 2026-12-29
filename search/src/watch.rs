//! Keeps the list right. One thread sleeps until Windows says a name changed, and nothing polls.
//!
//! Listen before catching up from the saved list. When the drive can't account for every change since that
//! copy, or Windows drops notifications, read the affected root in full.

mod journal;

use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::*;
use windows::core::PCWSTR;

use crate::names::{Entry, Names, read_folder, skipped};
use crate::wide;

/// Changes are gathered for this long, so a file saved through a temporary one is looked at once.
const GATHER: Duration = Duration::from_millis(60);
/// Only check the drive when the watcher is already awake, even during a build.
const CHECK_AFTER: Duration = Duration::from_secs(15);
/// How much of the program's memory changes may take before they're folded into the saved copy. Folding writes the whole
/// list again, 20 MB for half a million names, so doing it early costs far more disk than it gives back in memory. It
/// was 20,000 changes and after every catching up, and that wrote 890 MB in 14 hours (28 Dec 2026).
const HOLD: usize = 4 * 1024 * 1024;
/// The same while the window is open, when the disk is better left to the search.
const HOLD_BUSY: usize = 16 * 1024 * 1024;
const BUFFER: usize = 64 * 1024;

type Log = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Shared {
    names: RwLock<Names>,
    saved: PathBuf,
    book: Mutex<Option<journal::Book>>,
    /// Folders being read. The list is whole when it's zero.
    reading: AtomicU32,
    denied: AtomicUsize,
    /// Set while the window is open, when tidying up can wait.
    pub busy: AtomicBool,
    /// After a save that failed, how much the changes have to take before it's tried again.
    retry: AtomicUsize,
    /// Set the moment it's told to end, so reading a big folder never holds that up.
    stop: AtomicBool,
    /// Called when reading starts or ends, or a requested path check completes.
    pub changed: Mutex<Option<Box<dyn Fn() + Send>>>,
    page: Mutex<std::sync::Weak<fn()>>,
    log: Log,
}

impl Shared {
    fn new(roots: &[PathBuf], saved: PathBuf, log: Log) -> Shared {
        Shared {
            names: RwLock::new(Names::new(roots)),
            saved,
            book: Mutex::default(),
            reading: AtomicU32::new(1),
            denied: AtomicUsize::new(0),
            busy: AtomicBool::new(false),
            retry: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            changed: Mutex::new(None),
            page: Default::default(),
            log,
        }
    }

    pub fn names(&self) -> RwLockReadGuard<'_, Names> {
        self.names.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, Names> {
        self.names.write().unwrap_or_else(|e| e.into_inner())
    }

    fn read_failed(&self) {
        self.reading.store(0, Relaxed);
        (self.log)("FAILED to finish reading file names");
        self.tell();
    }

    pub fn reading(&self) -> bool {
        self.reading.load(Relaxed) > 0
    }

    /// Folders Windows wouldn't let us read, the last time everything was read.
    pub fn denied(&self) -> usize {
        self.denied.load(Relaxed)
    }

    /// The sidebar is a separate visit, and can be open at the same time as the shortcut.
    pub fn notify_page(&self, notify: &Arc<fn()>) {
        *self.page.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(notify);
    }

    pub(crate) fn tell(&self) {
        let page = self.page.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
        if let Some(notify) = page { notify(); }
        if let Some(f) = &*self.changed.lock().unwrap_or_else(|e| e.into_inner()) {
            f();
        }
    }

    /// Look at one path again: it may be new, changed, renamed, or gone. Its real path when it's a folder, which has to be
    /// read even if one by that name was known: it can be another folder, moved to where the first one was.
    pub fn look_at(&self, path: &Path) -> Option<PathBuf> {
        let (parent, asked) = (path.parent()?, path.file_name()?.to_string_lossy().into_owned());
        let now = on_disk(path);
        let mut names = self.write();
        let Some(folder) = names.find(parent) else { return None };
        match now {
            Some(e) => {
                let real = path.with_file_name(&e.name);
                names.put(folder, &e);
                e.dir.then_some(real)
            }
            None => {
                if let Some(id) = names.find(&parent.join(asked)) {
                    names.remove(id);
                }
                None
            }
        }
    }

    fn persist(&self, names: &Names, reload: bool) -> std::io::Result<()> {
        let (order, hash) = names.save_ordered(&self.saved)?;
        self.checkpoint(names, order.into_iter(), hash, reload);
        Ok(())
    }

    fn checkpoint(&self, names: &Names, order: impl Iterator<Item = u32>, hash: std::hash::DefaultHasher, reload: bool) {
        let mut book = self.book.lock().unwrap();
        if self.denied() != 0 || !names.all_here() {
            *book = None;
        }
        if let Some(record) = book.as_mut() && let Err(e) = record.save(&self.saved, names, order, hash, reload) {
            (self.log)(&format!("FAILED to save the change record, so next time everything is read again: {e}"));
        }
    }

    fn save(&self) {
        let names = self.names();
        (self.log)(&match self.persist(&names, false) {
            Ok(()) => said(names.len(), names.bytes()),
            Err(e) => format!("FAILED to save the list of names: {e}"),
        });
    }

    /// Fold the changes in once they take enough memory to be worth writing the whole list for.
    fn tidy_if_full(&self) {
        let most = if self.busy.load(Relaxed) { HOLD_BUSY } else { HOLD };
        // When it's ending, the end decides what's saved: a reading that was cut short may have left half a list.
        if !self.stop.load(Relaxed) && self.names().bytes() >= most.max(self.retry.load(Relaxed)) {
            self.tidy();
        }
    }

    /// Save, and use the saved copy from its file, which gives back the room the changes took. Only the watching thread
    /// changes the list, and only while nothing is being read, so nothing gets in between.
    fn tidy(&self) {
        // Writing it can take seconds on a busy disk, and searching goes on meanwhile. So does checking the new copy, which
        // costs the program nothing until it's used.
        let (made, held, count, roots, here) = {
            let names = self.names();
            let here: Vec<bool> = (0..names.roots().len()).map(|r| names.is_here(r)).collect();
            (self.persist(&names, true), names.bytes(), names.len(), names.roots().to_vec(), here)
        };
        let made = made.map_err(|e| format!("FAILED to save the list of names: {e}")).and_then(|()| {
            Names::load(&self.saved, &roots).map_err(|e| format!("FAILED to use the saved list of names, so the one in memory stays: {e}"))
        });
        match made {
            Ok(mut new) => {
                here.iter().enumerate().for_each(|(r, &h)| new.set_here(r, h));
                let old = std::mem::replace(&mut *self.write(), new);
                drop(old); // Letting go of its file can be slow, and nobody waits for it here.
                self.retry.store(0, Relaxed);
                (self.log)(&said(count, held));
            }
            // Trying again after every change would write the whole list each time.
            Err(e) => {
                *self.book.lock().unwrap() = None;
                self.retry.store(held + HOLD, Relaxed);
                (self.log)(&e);
            }
        }
    }
}

/// For the log, so how often the whole list is written can be counted.
fn said(count: usize, held: usize) -> String {
    format!("saved the list of {count} names, with {} KB of changes", held / 1024)
}

/// What's at a path now, under its real name. None when nothing is.
fn on_disk(path: &Path) -> Option<Entry> {
    let mut data = WIN32_FIND_DATAW::default();
    let from = wide(&format!(r"\\?\{}", path.display()));
    unsafe {
        let find = FindFirstFileW(PCWSTR(from.as_ptr()), &mut data).ok()?;
        let _ = FindClose(find);
    }
    let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
    let flags = data.dwFileAttributes;
    let folder = flags & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let name = String::from_utf16_lossy(&data.cFileName[..len]);
    if folder && skipped(&name) {
        return None;
    }
    let ticks = (data.ftLastWriteTime.dwHighDateTime as u64) << 32 | data.ftLastWriteTime.dwLowDateTime as u64;
    let when = (ticks / 10_000_000).saturating_sub(11_644_473_600) as u32;
    // A link to a folder is listed, but what's in it belongs somewhere else. OneDrive's folders look like links too.
    let link = flags & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && matches!(data.dwReserved0, 0xA000_0003 | 0xA000_000C);
    Some(Entry { name, dir: folder && !link, when })
}

/// Read these folders and everything in them, a few at a time.
fn read_all(shared: &Shared, start: Vec<PathBuf>, threads: usize, gently: bool) {
    read_each(shared, start, threads, gently, &|_, _| {});
}

pub(crate) enum Read {
    Started,
    Finished(bool),
}

fn read_each(shared: &Shared, start: Vec<PathBuf>, threads: usize, gently: bool, progress: &(impl Fn(usize, Read) + Sync)) {
    struct Work {
        left: VecDeque<PathBuf>,
        busy: usize,
    }
    let work = (Mutex::new(Work { left: start.into(), busy: 0 }), Condvar::new());
    thread::scope(|s| {
        for worker in 0..threads {
            let work = &work;
            s.spawn(move || {
                // Catching up isn't worth slowing anything else down for. But a search waits for whoever is changing the
                // list, so that part is never left standing behind other programs.
                let hurry = |now: bool| {
                    if gently {
                        let how = if now { THREAD_PRIORITY_NORMAL } else { THREAD_PRIORITY_BELOW_NORMAL };
                        let _ = unsafe { SetThreadPriority(GetCurrentThread(), how) };
                    }
                };
                hurry(false);
                loop {
                    let folder = {
                        let mut w = work.0.lock().unwrap();
                        loop {
                            if shared.stop.load(Relaxed) {
                                w.left.clear();
                            }
                            if let Some(f) = w.left.pop_back() {
                                w.busy += 1;
                                progress(worker, Read::Started);
                                break f;
                            }
                            if w.busy == 0 {
                                return work.1.notify_all();
                            }
                            w = work.1.wait(w).unwrap();
                        }
                    };
                    // Get the folder number while its directory is hot and the other readers are working.
                    // The self-check never saves and needs no numbers.
                    let collect = shared.book.lock().unwrap().is_some();
                    let number = if collect { journal::identity(&folder) } else { None };
                    let found = read_folder(&folder);
                    let read = found.is_ok();
                    let when = found.as_ref().ok().and_then(|_| on_disk(&folder)).map(|e| e.when);
                    hurry(true);
                    let inside = match found {
                        // Told to end while this one was read.
                        _ if shared.stop.load(Relaxed) => Vec::new(),
                        Ok(found) => {
                            let mut names = shared.write();
                            match names.find(&folder) {
                                Some(id) => {
                                    if collect && let Some(book) = shared.book.lock().unwrap().as_mut() {
                                        book.remember(&names, id, number);
                                    }
                                    names.folder_date(id, when);
                                    let inside = names.sync(id, &found);
                                    inside.into_iter().map(|i| folder.join(names.name(i))).collect()
                                }
                                None => Vec::new(),
                            }
                        }
                        Err(e) => {
                            if e.kind() == std::io::ErrorKind::NotFound {
                                let mut names = shared.write();
                                if let Some(id) = names.find(&folder) {
                                    names.remove(id);
                                }
                            } else {
                                // A later read of a different root resets the count. This root still owes a full read.
                                let names = shared.names();
                                if let Some(id) = names.find(&folder) && let Some(book) = shared.book.lock().unwrap().as_mut() {
                                    book.remember(&names, id, None);
                                }
                                drop(names);
                                if shared.denied.fetch_add(1, Relaxed) == 0 {
                                    (shared.log)(&format!("FAILED to read {}: {e}. Anything else like it is only counted", folder.display()));
                                }
                            }
                            Vec::new()
                        }
                    };
                    hurry(false);
                    let mut w = work.0.lock().unwrap();
                    w.left.extend(inside);
                    w.busy -= 1;
                    progress(worker, Read::Finished(read));
                    work.1.notify_all();
                }
            });
        }
    });
}

/// Everything in these folders, read once and not kept anywhere. For the self-check.
pub fn read_now(roots: &[PathBuf]) -> Names {
    read_counted(roots, |_, _| {})
}

pub(crate) const READERS: usize = 4;

pub(crate) fn read_counted(roots: &[PathBuf], progress: impl Fn(usize, Read) + Sync) -> Names {
    let shared = Shared::new(roots, PathBuf::new(), Arc::new(|_: &str| {}));
    read_each(&shared, roots.to_vec(), READERS, true, &progress);
    shared.names.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// A long read must not use up its own pause. After an overflow leave a second for ordinary
/// changes, or as long as the read took, up to four seconds. More notices never move the deadline.
#[derive(Default)]
struct Burst {
    last: Option<Instant>,
    began: Option<Instant>,
    rest_until: Option<Instant>,
    due: Option<Instant>,
}

impl Burst {
    fn overflow(&mut self, now: Instant) -> bool {
        let first = self.last.replace(now).is_none_or(|last| now - last >= Duration::from_secs(2));
        let queued = self.due.is_some();
        self.due.get_or_insert(now);
        first && !queued
    }

    fn started(&mut self, now: Instant) {
        self.due = None;
        self.began = Some(now);
    }

    fn finished(&mut self, now: Instant) {
        if let Some(start) = self.began.take() {
            self.rest_until = Some(now + (now - start).clamp(Duration::from_secs(1), Duration::from_secs(4)));
        }
    }

    fn next(&self) -> Option<Instant> {
        self.due.map(|due| due.max(self.rest_until.unwrap_or(due)))
    }
}

/// Listens to one of his folders.
struct Ear {
    folder: PathBuf,
    burst: Burst,
    handle: HANDLE,
    event: HANDLE,
    waiting: Box<OVERLAPPED>,
    buffer: Vec<u32>,
}

impl Ear {
    fn new(folder: &Path) -> windows::core::Result<Ear> {
        let name = wide(&folder.to_string_lossy());
        unsafe {
            let handle = CreateFileW(
                PCWSTR(name.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )?;
            let event = match CreateEventW(None, false, false, None) {
                Ok(e) => e,
                Err(e) => {
                    let _ = CloseHandle(handle);
                    return Err(e);
                }
            };
            let mut ear = Ear { folder: folder.into(), burst: Burst::default(), handle, event, waiting: Box::default(), buffer: vec![0; BUFFER / 4] };
            ear.listen()?;
            Ok(ear)
        }
    }

    fn overflow(&mut self, shared: &Shared) {
        // Names may already be missing, including while the next read waits its turn.
        if shared.reading.swap(1, Relaxed) == 0 { shared.tell(); }
        if self.burst.overflow(Instant::now()) {
            (shared.log)("names changed faster than Windows could say, so that folder is read again");
        }
    }

    fn listen(&mut self) -> windows::core::Result<()> {
        *self.waiting = OVERLAPPED { hEvent: self.event, ..Default::default() };
        let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME;
        let to = self.buffer.as_mut_ptr() as *mut c_void;
        unsafe { ReadDirectoryChangesW(self.handle, to, BUFFER as u32, true, what, None, Some(&mut *self.waiting), None) }
    }

    /// The paths that changed. None when there were too many to say.
    fn heard(&mut self) -> windows::core::Result<Option<Vec<PathBuf>>> {
        let mut bytes = 0;
        unsafe { GetOverlappedResult(self.handle, &*self.waiting, &mut bytes, false)? };
        // A name with an odd number of letters ends halfway through one of these.
        let words = &self.buffer[..(bytes as usize).div_ceil(4)];
        let mut paths = Vec::new();
        let mut at = 0;
        while at + 3 <= words.len() {
            let (next, len) = (words[at] as usize / 4, words[at + 2] as usize / 2);
            let halves: Vec<u16> = words[at + 3..].iter().flat_map(|w| [*w as u16, (*w >> 16) as u16]).take(len).collect();
            let rest = String::from_utf16_lossy(&halves);
            // The last part can be a file called build, so only the folders above it count here.
            if !rest.rsplit('\\').skip(1).any(skipped) {
                paths.push(self.folder.join(rest));
            }
            if next == 0 {
                break;
            }
            at += next;
        }
        Ok((bytes > 0).then_some(paths))
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        unsafe {
            let mut bytes = 0;
            // Windows writes into the buffer until this says it has stopped.
            if CancelIoEx(self.handle, Some(&*self.waiting)).is_ok() {
                let _ = GetOverlappedResult(self.handle, &*self.waiting, &mut bytes, true);
            }
            let _ = CloseHandle(self.handle);
            let _ = CloseHandle(self.event);
        }
    }
}

enum Ask {
    /// Try the folders that couldn't be reached again.
    TryAgain,
    /// Look at these paths, because something said they're not right.
    LookAt(PathBuf),
    /// Only what `Watch::settled` waits for.
    Answer(Sender<()>),
    /// The window closed, which is a good time to tidy.
    Closed,
    /// Reading everything has ended.
    Read,
    Stop,
}

pub struct Watch {
    pub shared: Arc<Shared>,
    asks: Sender<Ask>,
    bell: Bell,
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Clone, Copy)]
struct Bell(HANDLE);
unsafe impl Send for Bell {}
unsafe impl Sync for Bell {}

impl Bell {
    fn ring(self) {
        unsafe { SetEvent(self.0).ok() };
    }
}

impl Watch {
    pub fn start(roots: &[PathBuf], saved: PathBuf, log: Log) -> Watch {
        Self::start_after(roots, saved, log, || {})
    }

    pub(crate) fn start_after(roots: &[PathBuf], saved: PathBuf, log: Log, before: impl FnOnce() + Send + 'static) -> Watch {
        let shared = Arc::new(Shared::new(roots, saved, log));
        let (asks, inbox) = channel();
        let bell = Bell(unsafe { CreateEventW(None, false, false, None).unwrap_or_default() });
        let (theirs, again) = (shared.clone(), asks.clone());
        let thread = thread::Builder::new().name("search-names".into()).spawn(move || { before(); run(&theirs, &inbox, &again, bell) }).ok();
        if thread.is_none() { shared.read_failed(); }
        Watch { shared, asks, bell, thread: Mutex::new(thread) }
    }

    fn ask(&self, what: Ask) {
        let _ = self.asks.send(what);
        self.bell.ring();
    }

    pub fn try_again(&self) {
        self.ask(Ask::TryAgain);
    }

    pub fn look_at(&self, path: PathBuf) {
        self.ask(Ask::LookAt(path));
    }

    pub fn closed(&self) {
        self.ask(Ask::Closed);
    }

    /// Wait until everything heard so far is in the list. For tests.
    pub fn settled(&self) {
        while self.shared.reading() {
            thread::sleep(Duration::from_millis(5));
        }
        let (done, wait) = channel();
        self.ask(Ask::Answer(done));
        let _ = wait.recv_timeout(Duration::from_secs(30));
    }

    /// Save, and end.
    pub fn end(&self) {
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(t) = thread {
            self.shared.stop.store(true, Relaxed);
            self.ask(Ask::Stop);
            let _ = t.join();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end();
        unsafe { CloseHandle(self.bell.0).ok() };
    }
}

/// Reconcile just the changed parents, oldest ancestor first. Removed or replaced trees must not
/// survive merely because a new folder happens to have the old one's spelling.
fn catch_up(shared: &Shared, changes: journal::Changes, folders: &mut Vec<PathBuf>) {
    let mut parents: Vec<_> = changes.parents.into_iter().collect();
    parents.sort_unstable(); // a saved row always follows its parent
    let old_end = shared.names().end();
    for id in parents {
        if shared.stop.load(Relaxed) { return; }
        let path = {
            let names = shared.names();
            if names.get(id).is_none() { continue; }
            names.path(id)
        };
        let Ok(found) = read_folder(&path) else {
            // A concurrent move, or a directory that can no longer be listed.
            let names = shared.names();
            let root = &names.roots()[names.root_of(id)];
            if !folders.contains(root) { folders.push(root.clone()); }
            continue;
        };
        let when = on_disk(&path).map(|e| e.when);
        let mut names = shared.write();
        names.folder_date(id, when);
        let gone: Vec<_> = names.children(id).filter(|i| changes.replace.contains(i)).collect();
        for child in gone { names.remove(child); }
        for child in names.sync(id, &found) {
            if child >= old_end { folders.push(names.path(child)); }
        }
    }
}

/// The listener stays armed. Take a mark before reading, just as on start. A gap in
/// the journal or a parent we can't list can turn this into a whole read, so allow
/// the same rest before and after it as for a lost batch of notifications.
fn renew(shared: &Shared, ears: &mut [Option<Ear>], whole: &mut HashSet<usize>, now: Instant) -> Option<journal::Changes> {
    let names = shared.names();
    let mut book = shared.book.lock().unwrap();
    let book = book.as_mut()?;
    for (i, ear) in ears.iter_mut().enumerate() {
        let Some(ear) = ear else { continue };
        if ear.burst.rest_until.is_some_and(|until| now < until) || !book.due(i, &ear.folder) {
            continue;
        }
        ear.burst.started(now);
        whole.insert(i);
    }
    (!whole.is_empty()).then(|| book.begin(&names, whole))
}

fn run(shared: &Arc<Shared>, inbox: &Receiver<Ask>, asks: &Sender<Ask>, bell: Bell) {
    let roots = shared.names().roots().to_vec();
    let mut book = journal::Book::default();
    let known = match Names::load(&shared.saved, &roots) {
        Ok(n) => {
            if let Some(saved) = journal::Book::load(&shared.saved, &n) {
                book = saved;
                *shared.write() = n;
                shared.tell();
                true
            } else if matches!(shared.saved.with_extension("usn").try_exists(), Ok(false)) {
                // Upgrading from a version with no journal positions. The list can answer while we check every root.
                *shared.write() = n;
                shared.tell();
                (shared.log)("the saved names have no change record yet, so everything is read again");
                true
            } else {
                (shared.log)("no matching change record for the saved list, so everything is read again");
                false
            }
        }
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                (shared.log)(&format!("the saved list of names can't be used, so everything is read again: {e}"));
            }
            false
        }
    };
    let mut reader: Option<JoinHandle<()>> = None;
    let mut ears: Vec<Option<Ear>> = roots.iter().map(|_| None).collect();
    let mut told: Vec<bool> = vec![false; roots.len()];
    // To read, and changes heard while reading, which are looked at again after, because the reading may have
    // seen that folder just before the change.
    let mut to_read: HashSet<usize> = HashSet::new();
    let mut later: HashSet<PathBuf> = HashSet::new();
    let mut heard: HashSet<PathBuf> = HashSet::new();
    let mut since: Option<Instant> = None;
    let mut refresh_requested = false;
    let open = |ears: &mut Vec<Option<Ear>>, to_read: &mut HashSet<usize>, told: &mut Vec<bool>| {
        for (i, root) in roots.iter().enumerate().filter(|(i, _)| ears[*i].is_none()).collect::<Vec<_>>() {
            match Ear::new(root) {
                Ok(e) => {
                    ears[i] = Some(e);
                    to_read.insert(i);
                    shared.write().set_here(i, true);
                    if std::mem::take(&mut told[i]) {
                        (shared.log)(&format!("ok reading names in {} again", root.display()));
                    }
                }
                Err(e) => {
                    shared.write().set_here(i, false);
                    if !std::mem::replace(&mut told[i], true) {
                        (shared.log)(&format!("FAILED to watch {}: {}", root.display(), e.message()));
                    }
                }
            }
        }
    };
    open(&mut ears, &mut to_read, &mut told);
    let mut changes = Some(book.begin(&shared.names(), &mut to_read));
    if known {
        (shared.log)(&format!("catching up on names in {} changed folders, {} roots to read in full",
            changes.as_ref().unwrap().parents.len(), to_read.len()));
    }
    *shared.book.lock().unwrap() = Some(book);
    let mut first = !known;
    // No save may use a new journal position until every read it depends on has finished.
    let mut checking = true;
    let mut check_after = Instant::now() + CHECK_AFTER;
    let mut waiting = Vec::new();
    loop {
        let mut wake = since.map(|s| s + GATHER);
        let mut folders = Vec::new();
        if !checking && reader.is_none() && to_read.is_empty() && Instant::now() >= check_after && !shared.stop.load(Relaxed) {
            let now = Instant::now();
            check_after = now + CHECK_AFTER;
            changes = renew(shared, &mut ears, &mut to_read, now);
            checking = changes.is_some();
        }
        if reader.is_none() && !to_read.is_empty() {
            let now = Instant::now();
            to_read.retain(|&i| {
                let Some(ear) = &mut ears[i] else { return false };
                if let Some(due) = ear.burst.next() {
                    if due > now {
                        wake = Some(wake.map_or(due, |at| at.min(due)));
                        return true;
                    }
                    ear.burst.started(now);
                }
                folders.push(roots[i].clone());
                false
            });
        }
        if !folders.is_empty() || changes.is_some() {
            shared.denied.store(0, Relaxed);
            if shared.reading.swap(1, Relaxed) == 0 {
                shared.tell();
            }
            let start = changes.take();
            let (reading, asks, gently) = (shared.clone(), asks.clone(), !first);
            reader = thread::Builder::new()
                .name("search-read".into())
                .spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if let Some(changes) = start { catch_up(&reading, changes, &mut folders); }
                        if !folders.is_empty() { read_all(&reading, folders, 4, gently); }
                    }));
                    let _ = asks.send(Ask::Read);
                    bell.ring();
                    if let Err(e) = result { std::panic::resume_unwind(e); }
                })
                .ok();
            if reader.is_none() { shared.read_failed(); }
        } else if reader.is_none() && to_read.is_empty() && shared.reading.swap(0, Relaxed) != 0 {
            shared.tell(); // none of the folders are there
        }
        let mut handles = vec![bell.0];
        let on: Vec<usize> = (0..ears.len()).filter(|&i| ears[i].is_some()).collect();
        handles.extend(on.iter().filter_map(|&i| ears[i].as_ref()).map(|e| e.event));
        let wait = wake.map_or(INFINITE, |at| at.saturating_duration_since(Instant::now()).as_millis() as u32 + 1);
        let which = unsafe { WaitForMultipleObjects(&handles, false, wait) };
        let which = which.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if which >= 1 && which < handles.len() {
            let i = on[which - 1];
            let ear = ears[i].as_mut().expect("only open ones are waited for");
            let result = ear.heard().and_then(|paths| ear.listen().map(|_| paths));
            match result {
                Ok(Some(paths)) => {
                    if !paths.is_empty() {
                        since.get_or_insert_with(Instant::now);
                    }
                    heard.extend(paths);
                }
                Ok(None) => {
                    ear.overflow(shared);
                    to_read.insert(i);
                }
                Err(e) => {
                    (shared.log)(&format!("FAILED {} can't be reached any more: {}", roots[i].display(), e.message()));
                    ears[i] = None;
                    to_read.remove(&i);
                    told[i] = true;
                    shared.write().set_here(i, false);
                    shared.tell();
                }
            }
        }
        let mut answers = Vec::new();
        for ask in inbox.try_iter() {
            match ask {
                Ask::TryAgain => open(&mut ears, &mut to_read, &mut told),
                Ask::LookAt(p) => {
                    heard.insert(p);
                    refresh_requested = true;
                }
                Ask::Answer(a) => answers.push(a),
                Ask::Read => {
                    if reader.take().is_some_and(|r| r.join().is_err()) {
                        shared.read_failed();
                        continue;
                    }
                    let ended = Instant::now();
                    for ear in ears.iter_mut().flatten() { ear.burst.finished(ended); }
                    // Told to end, so this reading was cut short. A first one isn't whole, and must not be saved as if it were.
                    if shared.stop.load(Relaxed) {
                        continue;
                    }
                    heard.extend(later.drain());
                    look(shared, &mut heard, true);
                    refresh_requested = false; // The read itself refreshes the results.
                    // Told to end while it looked, so a new folder may be on the list without what's in it.
                    if shared.stop.load(Relaxed) {
                        continue;
                    }
                    // What this found is already in the list, and it's written out with the next changes that are.
                    if first {
                        shared.tidy();
                    } else if checking && shared.names().loose() == 0 {
                        // Move past unrelated drive activity without rewriting an unchanged list.
                        let names = shared.names();
                        shared.checkpoint(&names, 0..names.end(), names.saved_hash(), false);
                    } else {
                        shared.tidy_if_full();
                    }
                    // Reading every folder leaves freed room scattered through the heap, and Windows gets it back here.
                    crate::stage::give_back();
                    first = false;
                    checking = false;
                    if to_read.is_empty() {
                        shared.reading.store(0, Relaxed);
                        shared.tell();
                    }
                }
                Ask::Closed => {
                    if reader.is_none() && !checking {
                        shared.tidy_if_full();
                    }
                }
                Ask::Stop => {
                    if let Some(r) = reader.take() {
                        let _ = r.join();
                    }
                    heard.extend(later.drain());
                    // A folder that turned up this moment is added without what's in it, so ending never waits for a big
                    // one. The saved mark precedes it, so the next start will see the change.
                    look(shared, &mut heard, true);
                    // Half a list isn't worth keeping over a whole one.
                    if !checking && shared.names().loose() > 0 {
                        shared.save();
                    }
                    return;
                }
            }
        }
        if !answers.is_empty() {
            // What Windows has already noticed but not said yet comes within a moment.
            let until = Instant::now() + Duration::from_millis(150);
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                let which = unsafe { WaitForMultipleObjects(&handles[1..], false, left.as_millis() as u32) };
                let Some(&i) = on.get(which.0.wrapping_sub(WAIT_OBJECT_0.0) as usize) else { break };
                let Some(ear) = ears[i].as_mut() else { break };
                match ear.heard() {
                    Ok(Some(p)) => heard.extend(p),
                    Ok(None) => {
                        ear.overflow(shared);
                        to_read.insert(i);
                    }
                    Err(_) => drop(to_read.insert(i)),
                }
                let _ = ear.listen();
            }
            since = Some(Instant::now() - GATHER);
        }
        if since.is_some_and(|s| s.elapsed() >= GATHER) || (since.is_none() && !heard.is_empty()) {
            since = None;
            if reader.is_some() {
                later.extend(heard.iter().cloned());
            }
            // While everything is being read, what's in a folder waits for `later`, so it isn't read twice.
            look(shared, &mut heard, reader.is_none());
            // The error can reach the window before this batch removes the missing row.
            if std::mem::take(&mut refresh_requested) {
                shared.tell();
            }
            // Changes are held in the program until they're saved, so a tray that's left alone for days while other
            // programs write files would grow without this.
            if reader.is_none() && !checking {
                shared.tidy_if_full();
            }
        }
        // A test asking whether the list is whole also waits for a deferred read.
        waiting.extend(answers);
        if reader.is_none() && to_read.is_empty() {
            for a in waiting.drain(..) {
                let _ = a.send(());
            }
        }
    }
}

/// Look at everything that changed. A folder that's new here may have come with things in it.
fn look(shared: &Shared, heard: &mut HashSet<PathBuf>, inside_too: bool) {
    let mut paths: Vec<PathBuf> = heard.drain().collect();
    paths.sort(); // a folder before what's in it
    let mut new: Vec<PathBuf> = paths.iter().filter_map(|p| shared.look_at(p)).collect();
    // Reading a folder reads the ones in it.
    new.dedup_by(|inside, folder| inside.starts_with(folder));
    if inside_too && !new.is_empty() {
        read_all(shared, new, 1, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_folder_rests_after_the_read_and_never_pushes_the_next_one_back() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut burst = Burst::default();
        assert!(burst.overflow(start));
        assert_eq!(burst.next(), Some(start));
        burst.started(start);
        for ms in (100..3500).step_by(100) { assert!(!burst.overflow(at(ms))); }
        burst.finished(at(3500));
        assert_eq!(burst.next(), Some(at(7000)));
        burst.started(at(7000));
        burst.finished(at(7010));
        for ms in (7050..8000).step_by(50) { burst.overflow(at(ms)); }
        assert_eq!(burst.next(), Some(at(8010)));
        burst.started(at(8010));
        burst.finished(at(8020));
        assert!(!burst.overflow(at(8670)));
        assert_eq!(burst.next(), Some(at(9020)));
        burst.started(at(9020));
        burst.finished(at(9030));
        assert!(burst.overflow(at(12000)));
        assert_eq!(burst.next(), Some(at(12000)));
    }

    #[test]
    fn a_queued_read_is_already_missing_names() {
        let (shared, home, _) = made("queued");
        let root = home.join("a");
        std::fs::create_dir(&root).unwrap();
        let mut ear = Ear::new(&root).unwrap();
        shared.reading.store(0, Relaxed);
        ear.overflow(&shared);
        assert!(shared.reading());
        drop(ear);
        std::fs::remove_dir_all(home).unwrap();
    }

    fn file(name: String) -> Entry {
        Entry { name, dir: false, when: 1 }
    }

    /// A list with two folders and nothing saved, in a folder of its own.
    pub(super) fn made(what: &str) -> (Shared, PathBuf, Arc<Mutex<Vec<String>>>) {
        let home = std::env::temp_dir().join(format!("rocker-watch-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let theirs = said.clone();
        let log: Log = Arc::new(move |l: &str| theirs.lock().unwrap().push(l.into()));
        (Shared::new(&[home.join("a"), home.join("b")], home.join("names.bin"), log), home, said)
    }

    fn fill(shared: &Shared, to: usize) {
        let mut names = shared.write();
        while names.bytes() < to {
            // A folder of its own for each hundred, because looking through one with thousands in it is slow.
            let name = format!("folder {}", names.end());
            let (folder, _) = names.put(0, &Entry { name, dir: true, when: 1 });
            for i in 0..100 {
                names.put(folder, &file(format!("{i}-{}", "x".repeat(150))));
            }
        }
    }

    #[test]
    fn a_few_changes_stay_in_memory_and_many_are_saved_once() {
        let (shared, home, said) = made("few");
        shared.write().put(0, &file("first".into()));
        shared.tidy_if_full();
        assert!(!shared.saved.exists());
        fill(&shared, HOLD);
        let all = shared.names().len();
        shared.tidy_if_full();
        shared.tidy_if_full();
        assert_eq!((shared.names().bytes(), shared.names().len()), (0, all));
        assert_eq!(said.lock().unwrap().iter().filter(|l| l.starts_with("saved")).count(), 1);
        drop(shared);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn an_open_window_puts_it_off_but_not_for_ever() {
        let (shared, home, _) = made("open");
        shared.busy.store(true, Relaxed);
        fill(&shared, HOLD);
        shared.tidy_if_full();
        assert!(!shared.saved.exists());
        // Other capitals add text and no row, and that counts as well.
        let mut names = shared.write();
        let cases = [file("a".repeat(60_000)), file("A".repeat(60_000))];
        names.put(1, &cases[0]);
        for i in 0.. {
            if names.bytes() >= HOLD_BUSY {
                break;
            }
            names.put(1, &cases[1 - i % 2]);
        }
        drop(names);
        shared.tidy_if_full();
        assert_eq!(shared.names().bytes(), 0);
        drop(shared);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_save_that_fails_is_not_tried_after_every_change() {
        let (shared, home, said) = made("fails");
        // A folder where the new copy goes, so it can't be written.
        let part = shared.saved.with_extension("part");
        std::fs::create_dir(&part).unwrap();
        fill(&shared, HOLD);
        for _ in 0..50 {
            shared.tidy_if_full();
        }
        assert_eq!(said.lock().unwrap().len(), 1);
        std::fs::remove_dir(&part).unwrap();
        let more = shared.names().bytes() + HOLD;
        fill(&shared, more);
        shared.tidy_if_full();
        assert_eq!((shared.names().bytes(), said.lock().unwrap().len()), (0, 2));
        drop(shared);
        std::fs::remove_dir_all(home).unwrap();
    }

    /// The real watcher, on real folders.
    fn watching(what: &str) -> (Watch, PathBuf, Arc<Mutex<Vec<String>>>) {
        let (_, home, said) = made(what);
        std::fs::create_dir_all(home.join(r"a\box")).unwrap();
        std::fs::write(home.join(r"a\box\old.txt"), "").unwrap();
        let theirs = said.clone();
        let watch = Watch::start(&[home.join("a")], home.join("names.bin"), Arc::new(move |l: &str| theirs.lock().unwrap().push(l.into())));
        watch.settled();
        (watch, home, said)
    }

    /// Hold the watcher still until the sender is used, so everything done meanwhile is heard at once.
    fn hold(watch: &Watch, home: &Path) -> Sender<()> {
        let (held, is_held) = std::sync::mpsc::sync_channel(0);
        let (go, wait) = channel::<()>();
        let once = std::sync::Once::new();
        *watch.shared.changed.lock().unwrap() = Some(Box::new(move || {
            once.call_once(|| {
                let _ = held.send(());
                let _ = wait.recv_timeout(Duration::from_secs(20));
            })
        }));
        watch.look_at(home.join(r"a\box\old.txt"));
        is_held.recv_timeout(Duration::from_secs(10)).unwrap();
        go
    }

    #[test]
    fn a_first_reading_cut_short_is_not_saved() {
        let (_, home, said) = made("cut");
        for i in 0..300 {
            std::fs::create_dir_all(home.join(format!(r"a\{i}\deep"))).unwrap();
        }
        // Told to end before it has begun, which is as early as it can come.
        let shared = Arc::new(Shared::new(&[home.join("a")], home.join("names.bin"), Arc::new(move |l: &str| said.lock().unwrap().push(l.into()))));
        shared.stop.store(true, Relaxed);
        let (asks, inbox) = channel();
        let bell = Bell(unsafe { CreateEventW(None, false, false, None).unwrap() });
        let (theirs, again) = (shared.clone(), asks.clone());
        let ran = thread::spawn(move || run(&theirs, &inbox, &again, bell));
        thread::sleep(Duration::from_millis(200)); // The reading ends, and says so, before the word to stop comes.
        fill(&shared, HOLD);
        shared.tidy_if_full();
        asks.send(Ask::Stop).unwrap();
        bell.ring();
        ran.join().unwrap();
        assert!(!home.join("names.bin").exists());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn another_roots_overflow_cannot_hide_an_unread_directory() {
        use std::fs;
        use std::os::windows::fs::OpenOptionsExt;

        let (_, home, said) = made("locked");
        let roots = [home.join("a"), home.join("b")];
        let dir = roots[0].join("t/one/deep");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(&roots[1]).unwrap();
        let start = || {
            let log = said.clone();
            let w = Watch::start(&roots, home.join("names.bin"), Arc::new(move |s| log.lock().unwrap().push(s.into())));
            w.settled();
            w
        };
        drop(start());
        drop(start());
        let missed = dir.join("new");
        fs::write(&missed, "").unwrap();
        fs::create_dir(dir.join("k")).unwrap();
        fs::write(dir.join("k/in"), "").unwrap();
        fs::write(roots[0].join("t/z"), "").unwrap();
        let held = fs::File::options().read(true).share_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(&dir).unwrap();
        let w = start();
        assert!(w.shared.denied() > 0);
        let resume = hold(&w, &home);
        for i in 0..400 { fs::write(roots[1].join(format!("{i}-{}", "x".repeat(110))), "").unwrap(); }
        resume.send(()).unwrap();
        w.settled();
        assert!(said.lock().unwrap().iter().any(|s| s.contains("changed faster")));
        assert_eq!(w.shared.denied(), 0, "{:?}", said.lock().unwrap());
        drop(held);
        drop(w);
        for _ in 0..2 {
            let next = start();
            assert!(next.shared.names().find(&missed).is_some(), "{:?}", said.lock().unwrap());
        }
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn another_folder_moved_to_where_one_was_is_read() {
        let (watch, home, _) = watching("swap");
        std::fs::create_dir_all(home.join(r"next\deep")).unwrap();
        std::fs::write(home.join(r"next\deep\new.txt"), "").unwrap();
        let has = |p: &str| watch.shared.names().find(&home.join(p)).is_some();
        assert!(has(r"a\box\old.txt"));
        let go = hold(&watch, &home);
        std::fs::rename(home.join(r"a\box"), home.join("gone")).unwrap();
        std::fs::rename(home.join("next"), home.join(r"a\box")).unwrap();
        go.send(()).unwrap();
        watch.settled();
        assert!(has(r"a\box\deep\new.txt") && !has(r"a\box\old.txt"));
        drop(watch);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn catching_up_finds_everything_without_a_save_and_the_end_saves_it() {
        let (watch, home, said) = watching("catch-up");
        let go = hold(&watch, &home);
        let path = |i: usize| home.join(format!(r"a\box\{i}-{}", "x".repeat(100)));
        (0..700).for_each(|i| std::fs::write(path(i), "").unwrap());
        go.send(()).unwrap();
        let from = Instant::now();
        while watch.shared.names().find(&path(699)).is_none() || watch.shared.reading() {
            assert!(from.elapsed() < Duration::from_secs(20), "{:?}", said.lock().unwrap());
            thread::sleep(Duration::from_millis(5));
        }
        watch.settled();
        let count = |what: &str| said.lock().unwrap().iter().filter(|l| l.contains(what)).count();
        assert!(count("changed faster") >= 1);
        assert_eq!(count("saved the list"), 1, "only the first read is saved");
        drop(watch);
        assert_eq!(count("saved the list"), 2);
        let back = Names::load(&home.join("names.bin"), &[home.join("a")]).unwrap();
        assert!((0..700).all(|i| back.find(&path(i)).is_some()));
        drop(back);
        std::fs::remove_dir_all(home).unwrap();
    }
}
