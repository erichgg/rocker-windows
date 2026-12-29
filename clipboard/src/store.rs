//! What's kept, on disk. Everything he copied is locked with the key in `lock.rs`. Only times, sizes, and what's
//! pinned are readable without it.
//!
//! There are two copies of the list, `a.clips` and `b.clips`, so damage to one loses nothing. Pictures, long text,
//! and fonts are beside them, in one file for each copy that has any.
//!
//! Forgetting writes zeros over the thing in both lists and in its own file, right where it is. That needs no free
//! space, and it's safe to be cut off halfway: the first byte written says it's gone, and the rest is finished at
//! the next start.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::lock::{EXTRA, Key};

/// The most text kept in the list itself, which is also how far a search looks.
pub const HEAD: usize = 64 << 10;
/// Files beside the list stop at this much altogether. Past it, the oldest that isn't pinned goes first.
pub const ROOM: u64 = 5 << 30;

const LISTS: [&str; 2] = ["a.clips", "b.clips"];
const NAME: &[u8; 8] = b"DCCLIPS1";
/// The wrapped key is here twice, one half after the other.
const TOP: usize = 4096;
const BEGIN: [u8; 4] = [0xD5, b'C', b'L', 0x9A];
/// Where a thing's state is, and where the locked part begins.
const STATE: usize = 20;
const BODY: usize = STATE + 21;
const KEPT: u8 = b'K';
const PINNED: u8 = b'P';
const GONE: u8 = b'X';
/// Not in this list, because of damage or a full disk.
const NOWHERE: u64 = u64::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Text = 1,
    Files = 2,
    Picture = 3,
}

/// The parts of the file beside the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Part {
    /// The picture, as PNG.
    Picture = 1,
    /// The small one that's shown.
    Small = 2,
    Html = 3,
    Rtf = 4,
    /// All of a text that's too long for the list.
    Text = 5,
}

/// One thing he copied, read and unlocked.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub kind: Kind,
    /// When it was copied the first time.
    pub first: u64,
    /// The same for the same thing copied twice.
    pub mark: u64,
    /// The program it came from: "Firefox"
    pub from: String,
    /// The text, or the files with one on each line. Empty for a picture.
    pub text: String,
    /// How many letters, files, or for a picture its width and height.
    pub size: [u32; 2],
    /// The text goes on in [`Part::Text`].
    pub cut: bool,
    /// The first file is a folder.
    pub folder: bool,
}

impl Head {
    fn pack(&self) -> Vec<u8> {
        let mut b = vec![1, self.kind as u8, self.cut as u8 | (self.folder as u8) << 1];
        b.extend(self.first.to_le_bytes());
        b.extend(self.mark.to_le_bytes());
        self.size.iter().for_each(|s| b.extend(s.to_le_bytes()));
        let from = &self.from[..self.from.floor_char_boundary(200)];
        b.push(from.len() as u8);
        b.extend(from.as_bytes());
        b.extend(self.text.as_bytes());
        b
    }

    fn unpack(b: &[u8]) -> Option<Head> {
        let kind = match (b.first()?, b.get(1)?) {
            (1, 1) => Kind::Text,
            (1, 2) => Kind::Files,
            (1, 3) => Kind::Picture,
            _ => return None,
        };
        let flags = *b.get(2)?;
        let from = 28 + *b.get(27)? as usize;
        Some(Head {
            kind,
            first: u64_at(b, 3)?,
            mark: u64_at(b, 11)?,
            size: [u32_at(b, 19)?, u32_at(b, 23)?],
            from: std::str::from_utf8(b.get(28..from)?).ok()?.into(),
            text: std::str::from_utf8(&b[from..]).ok()?.into(),
            cut: flags & 1 != 0,
            folder: flags & 2 != 0,
        })
    }
}

/// What's readable without the key, and where it is.
#[derive(Clone, Copy, Debug)]
struct Entry {
    state: State,
    at: [u64; 2],
    len: u32,
    mark: u64,
    /// How big the file beside the list is.
    side: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub pinned: bool,
    /// When it was last copied.
    pub when: u64,
    /// What "7 days" is counted from: the last copy, or when it was unpinned.
    pub since: u64,
}

impl State {
    fn pack(self, id: u64) -> [u8; 21] {
        seal_state(if self.pinned { PINNED } else { KEPT }, self.when, self.since, id)
    }
}

fn seal_state(state: u8, when: u64, since: u64, id: u64) -> [u8; 21] {
    let mut b = [0; 21];
    b[0] = state;
    b[1..9].copy_from_slice(&when.to_le_bytes());
    b[9..17].copy_from_slice(&since.to_le_bytes());
    let sum = check(&b[..17], id);
    b[17..].copy_from_slice(&sum.to_le_bytes());
    b
}

/// Shows damage, nothing more. What's locked has its own seal.
fn check(bytes: &[u8], id: u64) -> u32 {
    let mut h = 0x811C_9DC5u32;
    for b in bytes.iter().chain(&id.to_le_bytes()) {
        h = (h ^ *b as u32).wrapping_mul(0x0100_0193);
    }
    h
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// How the last start went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// Damaged in one list and put right from the other.
    pub mended: usize,
    /// Damaged in both.
    pub lost: usize,
    /// Windows couldn't unlock what was here, so it was set aside and a new list was started.
    pub locked_out: bool,
}

pub struct Store {
    folder: PathBuf,
    key: Arc<Key>,
    wrapped: Vec<u8>,
    lists: [File; 2],
    // Mark before a write, even one that could stop part way through.
    // Only a successful flush of both copies clears this.
    dirty: bool,
    // Only open() sets files aside. Once an expiry pass has found
    // none, another folder listing under the store lock buys nothing.
    check_aside: bool,
    #[cfg(test)]
    pub(crate) flushes: [usize; 2],
    ends: [u64; 2],
    all: BTreeMap<u64, Entry>,
    marks: HashMap<u64, u64>,
    next: u64,
    /// Zeros that could be given back to the disk.
    waste: u64,
    pub health: Health,
}

/// The rest of what a copy has, beyond what's in the list.
pub type Side = Vec<(Part, Vec<u8>)>;

/// Where one thing was found in one list.
struct Found {
    id: u64,
    at: u64,
    len: u32,
    state: Option<(u8, u64, u64)>,
    head: Option<Head>,
    /// It's gone, but not all of it was cleared.
    unfinished: bool,
}

/// Another program can hold a file for a moment: a virus scan or a backup. It only counts once it has lasted.
fn patiently<T>(attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_for(Duration::from_secs(2), attempt)
}

pub(crate) fn retry_for<T>(wait: Duration, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let end = Instant::now() + wait;
    loop {
        match attempt() {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) && Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            done => return done,
        }
    }
}

fn open(path: &Path) -> io::Result<File> {
    // Others may read it, and nobody else may write to it.
    patiently(|| OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(1).open(path))
}

#[cfg(test)]
thread_local! {
    /// How much room the pretend disk has left.
    pub static ROOM_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Every write that needs new space goes through here, so the tests can run out of it halfway.
fn grow(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if let Some(left) = ROOM_LEFT.get() {
        let fits = bytes.len().min(left);
        ROOM_LEFT.set(Some(left - fits));
        file.write_all(&bytes[..fits])?;
        return if fits < bytes.len() { Err(io::Error::from_raw_os_error(112)) } else { Ok(()) };
    }
    file.write_all(bytes)
}

fn put(file: &mut File, at: u64, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.write_all(bytes)
}

fn zero(file: &mut File, at: u64, mut len: u64) -> io::Result<()> {
    let none = vec![0u8; len.min(1 << 20) as usize];
    file.seek(SeekFrom::Start(at))?;
    while len > 0 {
        let n = len.min(none.len() as u64);
        file.write_all(&none[..n as usize])?;
        len -= n;
    }
    Ok(())
}

fn top(wrapped: &[u8]) -> Vec<u8> {
    let mut half = NAME.to_vec();
    half.extend((wrapped.len() as u32).to_le_bytes());
    half.extend(wrapped);
    half.extend(check(wrapped, 0).to_le_bytes());
    half.resize(TOP / 2, 0);
    [half.clone(), half].concat()
}

/// The wrapped keys in this list that aren't damaged.
fn keys_in(b: &[u8]) -> Vec<Vec<u8>> {
    let half = |i: usize| {
        let b = b.get(i..)?.strip_prefix(NAME)?;
        let len = u32_at(b, 0)? as usize;
        let wrapped = b.get(4..4 + len.min(TOP))?;
        (u32_at(b, 4 + len)? == check(wrapped, 0)).then(|| wrapped.to_vec())
    };
    [half(0), half(TOP / 2)].into_iter().flatten().collect()
}

/// Everything in one list, and where the last whole thing ends. Damage is stepped over to the next beginning.
fn read_list(b: &[u8], key: &Key) -> (Vec<Found>, u64) {
    let (mut found, mut i, mut end) = (Vec::new(), TOP, TOP);
    while i + BODY <= b.len() {
        let whole = (|| {
            let h = b.get(i..i + BODY)?;
            (h[..4] == BEGIN && u32_at(h, 16)? == check(&h[..16], 0)).then_some(())?;
            let (id, len) = (u64_at(h, 4)?, u32_at(h, 12)?);
            let sealed = b.get(i + BODY..i + BODY + len as usize)?;
            let s = &h[STATE..];
            let state = (u32_at(s, 17)? == check(&s[..17], id)).then_some((s[0], u64_at(s, 1)?, u64_at(s, 9)?));
            let gone = state.is_some_and(|s| s.0 == GONE);
            let head = if gone { None } else { key.open(&id.to_le_bytes(), sealed).and_then(|p| Head::unpack(&p)) };
            Some(Found { id, at: i as u64, len, state, head, unfinished: gone && sealed.iter().any(|b| *b != 0) })
        })();
        match whole {
            Some(f) => {
                i += BODY + f.len as usize;
                end = i;
                found.push(f);
            }
            None => i += b[i + 1..].windows(4).position(|w| w == BEGIN).map_or(b.len(), |n| n + 1),
        }
    }
    (found, end as u64)
}

impl Store {
    pub fn open(folder: &Path, now: u64) -> io::Result<Store> {
        fs::create_dir_all(folder)?;
        // A list being made smaller when the power went. The one it was made from is still there.
        for name in LISTS {
            let _ = fs::remove_file(folder.join(name).with_extension("new"));
        }
        let mut lists = [open(&folder.join(LISTS[0]))?, open(&folder.join(LISTS[1]))?];
        let mut raw = [Vec::new(), Vec::new()];
        for (file, into) in lists.iter_mut().zip(&mut raw) {
            patiently(|| {
                into.clear();
                file.seek(SeekFrom::Start(0))?;
                file.read_to_end(into)
            })?;
        }
        let wraps: Vec<_> = raw.iter().flat_map(|b| keys_in(b)).collect();
        let opened = wraps.iter().find_map(|w| Some((Key::unwrap(w).ok()?, w.clone())));
        let mut health = Health::default();
        let (key, wrapped) = match opened {
            Some(k) => k,
            None => {
                if raw.iter().any(|b| b.len() > TOP) {
                    health.locked_out = true;
                    drop(lists);
                    set_aside(folder, now)?;
                    lists = [open(&folder.join(LISTS[0]))?, open(&folder.join(LISTS[1]))?];
                    raw = [Vec::new(), Vec::new()];
                }
                Key::new()?
            }
        };
        let mut store = Store {
            folder: folder.into(),
            key: Arc::new(key),
            wrapped,
            lists,
            dirty: false,
            check_aside: true,
            #[cfg(test)]
            flushes: [0; 2],
            ends: [TOP as u64; 2],
            all: BTreeMap::new(),
            marks: HashMap::new(),
            next: 1,
            waste: 0,
            health,
        };
        store.gather(raw)?;
        store.tidy();
        Ok(store)
    }

    /// Put the two lists together, and make them the same again where they weren't.
    fn gather(&mut self, raw: [Vec<u8>; 2]) -> io::Result<()> {
        struct Both {
            at: [u64; 2],
            len: u32,
            state: [Option<(u8, u64, u64)>; 2],
            head: Option<Head>,
            bad: [bool; 2],
            unfinished: bool,
        }
        let mut all: BTreeMap<u64, Both> = BTreeMap::new();
        for (which, b) in raw.iter().enumerate() {
            let (found, end) = read_list(b, &self.key);
            self.ends[which] = end;
            for f in found {
                let both = all.entry(f.id).or_insert(Both { at: [NOWHERE; 2], len: f.len, state: [None; 2], head: None, bad: [false; 2], unfinished: false });
                both.at[which] = f.at;
                both.state[which] = f.state;
                both.unfinished |= f.unfinished;
                both.bad[which] = f.state.is_none() || (f.head.is_none() && f.state.is_some_and(|s| s.0 != GONE));
                if both.head.is_none() {
                    both.head = f.head;
                }
            }
        }
        for which in 0..2 {
            let whole = top(&self.wrapped);
            if raw[which].get(..TOP) != Some(&whole[..]) {
                self.dirty = true;
                put(&mut self.lists[which], 0, &whole)?;
            }
            // Half a thing at the end, from when the power went. Nothing after it was ever finished.
            if raw[which].len() as u64 > self.ends[which] {
                self.dirty = true;
                self.lists[which].set_len(self.ends[which])?;
            }
        }
        for (id, mut both) in all {
            self.next = self.next.max(id + 1);
            // Forgotten in either list means forgotten.
            if both.state.iter().flatten().any(|s| s.0 == GONE) {
                self.waste += BODY as u64 + both.len as u64;
                let done = both.state.iter().zip(both.at).all(|(s, at)| at == NOWHERE || s.is_some_and(|s| s.0 == GONE));
                if both.unfinished || !done {
                    self.erase(id, both.at, both.len)?;
                }
                continue;
            }
            let Some(head) = both.head.take() else {
                // Neither list can read it any more, so there's nothing left to keep.
                self.health.lost += 1;
                self.erase(id, both.at, both.len)?;
                continue;
            };
            let (state, when, since) = both.state.iter().flatten().next().copied().unwrap_or((KEPT, head.first, head.first));
            let state = State { pinned: state == PINNED, when, since };
            let entry = Entry { state, at: both.at, len: both.len, mark: head.mark, side: fs::metadata(self.side(id)).map_or(0, |m| m.len()) };
            self.marks.insert(head.mark, id);
            self.all.insert(id, entry);
            let same = both.state[0] == both.state[1];
            if both.bad != [false; 2] || both.at.contains(&NOWHERE) || !same {
                self.health.mended += 1;
                self.mend(id, &head, both.bad)?;
            }
        }
        self.settle()
    }

    /// Write it again where it's damaged or missing. On a full disk it stays in the one list that has it.
    fn mend(&mut self, id: u64, head: &Head, bad: [bool; 2]) -> io::Result<()> {
        let sealed = self.key.seal(&id.to_le_bytes(), &head.pack())?;
        for which in 0..2 {
            let e = self.all[&id];
            let at = e.at[which];
            if at == NOWHERE {
                if let Ok(at) = self.append(which, id, e.state, &sealed) {
                    self.all.get_mut(&id).expect("just read").at[which] = at;
                }
            } else {
                self.dirty = true;
                put(&mut self.lists[which], at + STATE as u64, &e.state.pack(id))?;
                if bad[which] && sealed.len() == e.len as usize {
                    put(&mut self.lists[which], at + BODY as u64, &sealed)?;
                }
            }
        }
        Ok(())
    }

    fn side(&self, id: u64) -> PathBuf {
        self.folder.join(format!("{id}.clip"))
    }

    /// Files nothing points to: a copy the power cut short, or one another program was holding when it was forgotten.
    fn tidy(&mut self) {
        for f in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let path = f.path();
            let Some(id) = number(&path).filter(|id| !self.all.contains_key(id)) else { continue };
            if ours(&path).unwrap_or(false) {
                let _ = shred(&path);
            } else if id < u64::MAX / 2 {
                // Somebody else's file has this number, so nothing of ours is ever written over it.
                self.next = self.next.max(id + 1);
            }
        }
    }

    fn append(&mut self, which: usize, id: u64, state: State, sealed: &[u8]) -> io::Result<u64> {
        let mut b = BEGIN.to_vec();
        b.extend(id.to_le_bytes());
        b.extend((sealed.len() as u32).to_le_bytes());
        b.extend(check(&b[..16], 0).to_le_bytes());
        b.extend(state.pack(id));
        b.extend(sealed);
        let (file, end) = (&mut self.lists[which], self.ends[which]);
        file.seek(SeekFrom::Start(end))?;
        self.dirty = true;
        if let Err(e) = grow(file, &b) {
            let _ = file.set_len(end);
            return Err(e);
        }
        self.ends[which] += b.len() as u64;
        Ok(end)
    }

    /// Keep it, or move it to the top when it's here already. Call [`Store::settle`] after the last of several.
    pub fn add(&mut self, head: Head, side: Side, now: u64) -> io::Result<u64> {
        if let Some(id) = self.marks.get(&head.mark).copied() {
            let pinned = self.all[&id].state.pinned;
            self.set(id, State { pinned, when: now, since: now })?;
            return Ok(id);
        }
        let id = self.next;
        let mut size = 0;
        if !side.is_empty() {
            size = self.write_side(id, &side).inspect_err(|_| {
                let _ = shred(&self.side(id));
            })?;
        }
        let state = State { pinned: false, when: now, since: now };
        let sealed = self.key.seal(&id.to_le_bytes(), &head.pack())?;
        let mut at = [NOWHERE; 2];
        for (which, at) in at.iter_mut().enumerate() {
            match self.append(which, id, state, &sealed) {
                Ok(there) => *at = there,
                // One list is enough to keep it. The other is mended at the next start.
                Err(_) if which == 1 => {}
                Err(e) => {
                    let _ = shred(&self.side(id));
                    return Err(e);
                }
            }
        }
        self.next += 1;
        self.marks.insert(head.mark, id);
        self.all.insert(id, Entry { state, at, len: sealed.len() as u32, mark: head.mark, side: size });
        Ok(id)
    }

    /// Make sure it's on the disk and not only on its way there.
    pub fn settle(&mut self) -> io::Result<()> {
        if !self.dirty { return Ok(()); }
        let result = self.lists.iter_mut().enumerate().try_for_each(|(_which, f)| {
            f.sync_data()?;
            #[cfg(test)]
            { self.flushes[_which] += 1; }
            Ok(())
        });
        if result.is_ok() { self.dirty = false; }
        result
    }

    fn write_side(&self, id: u64, side: &Side) -> io::Result<u64> {
        let mut file = File::create(self.side(id))?;
        let mut size = 0;
        for (part, bytes) in side {
            let sealed = self.key.seal(&about(id, *part), bytes)?;
            grow(&mut file, &[&[*part as u8][..], &(sealed.len() as u32).to_le_bytes()].concat())?;
            grow(&mut file, &sealed)?;
            size += 5 + sealed.len() as u64;
        }
        file.sync_data()?;
        Ok(size)
    }

    /// One part of what's beside the list. Nothing when there isn't one or it's damaged.
    pub fn part(&self, id: u64, want: Part) -> Option<Vec<u8>> {
        read_part(&self.side(id), &self.key, id, want)
    }

    /// The same, for reading a picture without holding up everything else.
    pub fn part_later(&self, id: u64, want: Part) -> impl FnOnce() -> Option<Vec<u8>> + Send + use<> {
        let (path, key) = (self.side(id), self.key.clone());
        move || read_part(&path, &key, id, want)
    }

    fn set(&mut self, id: u64, state: State) -> io::Result<()> {
        let Some(e) = self.all.get_mut(&id) else { return Ok(()) };
        e.state = state;
        let at = e.at;
        self.dirty = true;
        for (file, at) in self.lists.iter_mut().zip(at) {
            if at != NOWHERE {
                put(file, at + STATE as u64, &state.pack(id))?;
            }
        }
        Ok(())
    }

    /// Unpinning starts the clock again, so an old one doesn't go the moment it's unpinned.
    pub fn pin(&mut self, id: u64, pinned: bool, now: u64) -> io::Result<()> {
        let Some(e) = self.all.get(&id) else { return Ok(()) };
        let since = if pinned { e.state.since } else { now };
        self.set(id, State { pinned, when: e.state.when, since })?;
        self.settle()
    }

    /// Clear it from both lists, and its own file with it.
    pub fn forget(&mut self, id: u64) -> io::Result<()> {
        self.forget_all(&[id])
    }

    fn forget_all(&mut self, ids: &[u64]) -> io::Result<()> {
        let mut went = Ok(());
        for id in ids {
            let Some(e) = self.all.get(id).copied() else { continue };
            // It stays on the list when it couldn't be cleared, so it can be tried again.
            match self.erase(*id, e.at, e.len) {
                Ok(()) => {
                    self.all.remove(id);
                    if self.marks.get(&e.mark) == Some(id) {
                        self.marks.remove(&e.mark);
                    }
                    self.waste += BODY as u64 + e.len as u64;
                }
                Err(e) => went = Err(e),
            }
        }
        if !ids.is_empty() {
            self.settle()?;
            self.shrink();
        }
        went
    }

    fn erase(&mut self, id: u64, at: [u64; 2], len: u32) -> io::Result<()> {
        let path = self.side(id);
        self.dirty = true;
        for (file, at) in self.lists.iter_mut().zip(at) {
            if at != NOWHERE {
                put(file, at + STATE as u64, &seal_state(GONE, 0, 0, id))?;
                zero(file, at + BODY as u64, len as u64)?;
            }
        }
        shred(&path)
    }

    /// Everything, or everything that isn't pinned.
    pub fn clear(&mut self, pinned_too: bool) -> io::Result<()> {
        let ids: Vec<u64> = self.all.iter().filter(|(_, e)| pinned_too || !e.state.pinned).map(|(id, _)| *id).collect();
        self.forget_all(&ids)
    }

    /// Forget what's older than this, and the oldest pictures when there are too many. Says how many went.
    pub fn expire(&mut self, now: u64, keep: u64) -> io::Result<usize> {
        let mut ids: Vec<u64> = self.all.iter().filter(|(_, e)| !e.state.pinned && e.state.since + keep <= now).map(|(id, _)| *id).collect();
        let mut beside: u64 = self.all.values().map(|e| e.side).sum();
        if beside > ROOM {
            let mut big: Vec<_> = self.all.iter().filter(|(_, e)| !e.state.pinned && e.side > 0).map(|(id, e)| (e.state.since, *id, e.side)).collect();
            big.sort();
            for (_, id, side) in big {
                if beside <= ROOM {
                    break;
                }
                beside -= side;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        self.forget_all(&ids)?;
        // Nobody can open what was set aside. It only waits this long in case Windows can again.
        if self.check_aside {
            let mut more = false;
            for file in fs::read_dir(&self.folder)? {
                let Ok(file) = file else { more = true; continue };
                let path = file.path();
                if let Some(since) = aside(&path) {
                    if since.saturating_add(keep) <= now { shred(&path)?; }
                    else { more = true; }
                }
            }
            self.check_aside = more;
        }
        Ok(ids.len())
    }

    /// When the next one is due to go.
    pub fn next_due(&self, keep: u64) -> Option<u64> {
        self.all.values().filter(|e| !e.state.pinned).map(|e| e.state.since + keep).min()
    }

    /// Whether files beside the list are at their limit, so the oldest go sooner than he asked.
    pub fn full(&self) -> bool {
        self.all.values().map(|e| e.side).sum::<u64>() > ROOM / 10 * 9
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Give the disk back what was cleared, once it's most of the list. A list is only replaced by a finished one.
    fn shrink(&mut self) {
        let size = self.ends[0].max(self.ends[1]);
        if self.waste < 1 << 20 || self.waste * 2 < size {
            return;
        }
        // It only saves space, so when it doesn't work the lists stay as they are.
        if (0..2).try_for_each(|which| self.rewrite(which)).is_ok() {
            self.waste = 0;
        }
    }

    fn rewrite(&mut self, which: usize) -> io::Result<()> {
        let path = self.folder.join(LISTS[which]);
        let new = path.with_extension("new");
        let (mut out, mut places) = (top(&self.wrapped), Vec::new());
        for (id, e) in &self.all {
            if e.at[which] == NOWHERE {
                continue;
            }
            let mut b = vec![0; BODY + e.len as usize];
            self.lists[which].seek(SeekFrom::Start(e.at[which]))?;
            self.lists[which].read_exact(&mut b)?;
            places.push((*id, out.len() as u64));
            out.extend(b);
        }
        let made = (|| {
            let mut file = File::create(&new)?;
            grow(&mut file, &out)?;
            file.sync_data()
        })();
        if made.is_err() {
            let _ = fs::remove_file(&new);
            return made;
        }
        // Windows won't replace a file that's open, so this one is let go of first.
        self.lists[which] = File::open(&new)?;
        let swapped = patiently(|| fs::rename(&new, &path));
        if swapped.is_ok() {
            self.ends[which] = out.len() as u64;
            for (id, at) in places {
                self.all.get_mut(&id).expect("it was just read").at[which] = at;
            }
        }
        self.lists[which] = open(&path)?;
        swapped?;
        Ok(())
    }

    pub(crate) fn index(&self) -> Vec<(u64, State)> {
        self.all.iter().map(|(&id, e)| (id, e.state)).collect()
    }

    pub(crate) fn state(&self, id: u64) -> Option<State> {
        self.all.get(&id).map(|entry| entry.state)
    }

    /// Read just one row, trying the second list if the first is damaged.
    pub(crate) fn one(&mut self, id: u64) -> Option<Head> {
        let entry = self.all.get(&id)?;
        let mut bytes = vec![0; entry.len as usize];
        self.lists.iter_mut().zip(entry.at).find_map(|(file, at)| {
            if at == NOWHERE { return None; }
            file.seek(SeekFrom::Start(at + BODY as u64)).ok()?;
            file.read_exact(&mut bytes).ok()?;
            Head::unpack(&self.key.open(&id.to_le_bytes(), &bytes)?)
        })
    }

    /// Read and unlock all of it. What's damaged in one list comes from the other.
    pub fn read(&mut self) -> io::Result<Vec<(u64, State, Head)>> {
        let mut raw = [None, None];
        let mut out = Vec::with_capacity(self.all.len());
        for (id, e) in &self.all {
            let head = (0..2).find_map(|which| {
                if e.at[which] == NOWHERE {
                    return None;
                }
                let b: &Vec<u8> = raw[which].get_or_insert_with(|| {
                    let mut b = Vec::new();
                    let file = &mut self.lists[which];
                    let _ = file.seek(SeekFrom::Start(0)).and_then(|_| file.read_to_end(&mut b));
                    b
                });
                let at = e.at[which] as usize + BODY;
                Head::unpack(&self.key.open(&id.to_le_bytes(), b.get(at..at + e.len as usize)?)?)
            });
            out.extend(head.map(|h| (*id, e.state, h)));
        }
        Ok(out)
    }

    /// Delete every file there is and start again with a new key, so nothing that was here can ever be read.
    pub fn wipe(&mut self) -> io::Result<()> {
        let listed: Vec<u64> = self.all.keys().copied().collect();
        // What this can't clear is tried again below, and said if it still can't be.
        let _ = self.clear(true);
        self.all.clear();
        self.marks.clear();
        self.dirty = true;
        for file in &mut self.lists {
            // The old key goes first.
            zero(file, 0, TOP as u64)?;
            file.sync_data()?;
            file.set_len(0)?;
        }
        let mut went = Ok(());
        for f in fs::read_dir(&self.folder)?.flatten() {
            let path = f.path();
            // settings.new belongs to a concurrent preference save.
            if (number(&path).is_some_and(|id| listed.contains(&id) || ours(&path).unwrap_or(true)) || aside(&path).is_some()
                || LISTS.iter().any(|name| path == self.folder.join(name).with_extension("new")))
                && let Err(e) = shred(&path)
            {
                went = Err(e);
            }
        }
        let (key, wrapped) = Key::new()?;
        (self.key, self.wrapped) = (Arc::new(key), wrapped);
        (self.ends, self.waste) = ([TOP as u64; 2], 0);
        self.gather([Vec::new(), Vec::new()])?;
        went
    }
}

fn about(id: u64, part: Part) -> [u8; 9] {
    let mut b = [part as u8; 9];
    b[..8].copy_from_slice(&id.to_le_bytes());
    b
}

fn read_part(path: &Path, key: &Key, id: u64, want: Part) -> Option<Vec<u8>> {
    let mut file = patiently(|| File::open(path)).ok()?;
    let size = file.metadata().ok()?.len();
    loop {
        let mut head = [0; 5];
        file.read_exact(&mut head).ok()?;
        let len = u32_at(&head, 1)? as u64;
        if len > size {
            return None;
        }
        if head[0] == want as u8 {
            let mut b = vec![0; len as usize];
            file.read_exact(&mut b).ok()?;
            return key.open(&about(id, want), &b);
        }
        file.seek_relative(len as i64).ok()?;
    }
}

/// The number in the name of a file beside the list: "12.clip".
fn number(path: &Path) -> Option<u64> {
    path.file_name()?.to_str()?.strip_suffix(".clip")?.parse().ok()
}

/// When a file was set aside, by the name `set_aside` gives it: "1800000000-a.clips.locked".
fn aside(path: &Path) -> Option<u64> {
    let (since, name) = path.file_name()?.to_str()?.strip_suffix(".locked")?.split_once('-')?;
    (LISTS.contains(&name) || number(Path::new(name)).is_some()).then(|| since.parse().ok())?
}

/// Whether we wrote this file beside the list, by how it starts: which part comes first, and how long that is. One that was
/// cut off or partly cleared counts too, so nothing that was ever copied stays behind. app\install.ps1 goes by the same.
fn ours(path: &Path) -> io::Result<bool> {
    if path.is_dir() {
        return Ok(false);
    }
    let mut head = Vec::new();
    patiently(|| File::open(path))?.take(4096).read_to_end(&mut head)?;
    Ok(head.iter().all(|b| *b == 0) || matches!(head[0], 1..=5) && u32_at(&head, 1).is_none_or(|len| len as usize >= EXTRA))
}

/// Zeros over all of it, and then it's deleted.
fn shred(path: &Path) -> io::Result<()> {
    let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    match patiently(|| OpenOptions::new().write(true).open(path)) {
        Ok(mut file) => {
            let len = file.metadata()?.len();
            zero(&mut file, 0, len)?;
            file.sync_data()?;
        }
        Err(e) if gone(&e) => return Ok(()),
        Err(e) => return Err(e),
    }
    match patiently(|| fs::remove_file(path)) {
        Err(e) if !gone(&e) => Err(e),
        _ => Ok(()),
    }
}

/// Lists Windows can't unlock, such as after another person reset the password. They go when everything else that old does.
fn set_aside(folder: &Path, now: u64) -> io::Result<()> {
    for f in fs::read_dir(folder)?.flatten() {
        let path = f.path();
        if LISTS.iter().any(|l| path.ends_with(l)) || number(&path).is_some() && ours(&path)? {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            patiently(|| fs::rename(&path, folder.join(format!("{now}-{name}.locked"))))?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
