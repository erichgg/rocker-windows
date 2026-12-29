//! Every file and folder name under the folders he keeps things in. It holds names, dates, and what's inside what,
//! and never looks inside a file.
//!
//! Most of it is one block of text and one block of 16-byte rows, sorted by the folder they're in, so a folder's
//! contents are found without an index of their own. That part is never copied into the program: it's read straight
//! from its file, so Windows holds those pages and can drop them whenever it wants the room. What changed since then
//! sits in a small second pair. Saving writes everything back in order, and loading that is how the second pair gets
//! folded in. A saved name is there once, however many files have it, because two in five are index.html, README.md,
//! and the like.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, BufWriter, Write};
use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile};
use windows::core::PCWSTR;

/// Folders that are never read, at any depth. This is the only place they're listed.
pub const SKIP: [&str; 13] = [
    "node_modules", ".git", "target", "__pycache__", ".venv", "venv", "dist", "build", ".next", ".cache", "site-packages",
    ".pnpm", ".turbo",
];

pub fn skipped(folder: &str) -> bool {
    SKIP.iter().any(|s| s.eq_ignore_ascii_case(folder))
}

/// One bit for each letter from a to z that's in it, and five for the digits. A word can't fit a name that doesn't
/// have its letters, and this finds that out without looking at the name, which rules out nearly all of them.
pub fn letters(text: &[u8]) -> u32 {
    let of = |text: &[u8]| {
        text.iter().fold(0, |all, b| match b.to_ascii_lowercase() {
            c @ b'a'..=b'z' => all | 1 << (c - b'a'),
            c @ b'0'..=b'9' => all | 1 << (26 + (c - b'0') % 5),
            _ => all,
        })
    };
    if text.is_ascii() {
        return of(text);
    }
    // A few letters from elsewhere turn into plain ones when they're made small.
    of(text) | of(crate::score::folded(&String::from_utf8_lossy(text)).as_bytes())
}

const NONE: u32 = u32::MAX;
const MAGIC: &[u8; 8] = b"DESKNAM3";
/// The magic and three lengths: his folders' paths, how many rows, and the text.
const HEAD: usize = 20;

const DIR: u16 = 1;
const GONE: u16 = 2;
/// Has letters outside plain English, so it needs the slower comparison.
const WIDE: u16 = 4;

/// Laid out in memory as it is in the file, so the file's rows are used where they are.
#[derive(Clone, Copy)]
#[repr(C)]
struct Row {
    name: u32,
    parent: u32,
    /// When it last changed, in seconds since 1970.
    when: u32,
    len: u16,
    flags: u16,
}

const ROW: usize = 16;
const _: () = assert!(size_of::<Row>() == ROW && align_of::<Row>() == 4 && cfg!(target_endian = "little"));

impl Row {
    fn bytes(&self) -> [u8; ROW] {
        let mut b = [0; ROW];
        b[0..4].copy_from_slice(&self.name.to_le_bytes());
        b[4..8].copy_from_slice(&self.parent.to_le_bytes());
        b[8..12].copy_from_slice(&self.when.to_le_bytes());
        b[12..14].copy_from_slice(&self.len.to_le_bytes());
        b[14..16].copy_from_slice(&self.flags.to_le_bytes());
        b
    }
}

/// One thing found in a folder.
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub when: u32,
}

/// What a row says, for scoring.
#[derive(Clone, Copy)]
pub struct Name<'a> {
    pub text: &'a [u8],
    pub parent: Option<u32>,
    pub when: u32,
    pub dir: bool,
    pub wide: bool,
}

/// The saved copy, where it is in its file. The file stays open, without letting anyone write to it, for as long as
/// this lives: a row that changed under us could point outside the text.
struct Saved {
    _file: Option<File>,
    view: *const u8,
    rows: *const Row,
    letters: *const u32,
    // Only an older index whose masks missed accents needs a private copy.
    repaired: Vec<u32>,
    text: *const u8,
    count: usize,
    text_len: usize,
}

// It's only ever read.
unsafe impl Send for Saved {}
unsafe impl Sync for Saved {}

impl Saved {
    fn none() -> Saved {
        let nothing = std::ptr::NonNull::<Row>::dangling().as_ptr();
        Saved { _file: None, view: std::ptr::null(), rows: nothing, letters: nothing.cast(), repaired: Vec::new(), text: nothing.cast(), count: 0, text_len: 0 }
    }

    /// The whole file, and how long it is. Nothing is read until it's looked at.
    fn open(from: &Path) -> io::Result<(Saved, usize)> {
        // Sharing "delete" is what lets `save` move this one aside for the next.
        let file = fs::OpenOptions::new().read(true).share_mode(1 | 4).open(from)?;
        let len = file.metadata()?.len() as usize;
        if len < HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the saved list of names is cut short"));
        }
        unsafe {
            let map = CreateFileMappingW(HANDLE(file.as_raw_handle()), None, PAGE_READONLY, 0, 0, PCWSTR::null())?;
            let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, 0).Value as *const u8;
            let failed = io::Error::last_os_error();
            let _ = CloseHandle(map);
            if view.is_null() {
                return Err(failed);
            }
            Ok((Saved { _file: Some(file), view, repaired: Vec::new(), ..Saved::none() }, len))
        }
    }

    fn hash(&self, size: usize) -> DefaultHasher {
        let mut hash = DefaultHasher::new();
        // SAFETY: the caller gives the exact length of this read-only mapping.
        hash.write(unsafe { std::slice::from_raw_parts(self.view, size) });
        hash
    }

    fn rows(&self) -> &[Row] {
        unsafe { std::slice::from_raw_parts(self.rows, self.count) }
    }

    fn letters(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.letters, self.count) }
    }

    fn text(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.text, self.text_len) }
    }
}

impl Drop for Saved {
    fn drop(&mut self) {
        if !self.view.is_null() {
            let _ = unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view as *mut _ }) };
        }
    }
}

pub struct Names {
    roots: Vec<PathBuf>,
    /// False for a folder that can't be reached just now, such as one on a drive that's unplugged.
    here: Vec<bool>,
    saved: Saved,
    /// Saved rows that aren't as the file has them any more: another date, other capitals, or gone.
    changed: HashMap<u32, Row>,
    /// A bit for each saved row that's in `changed`, so looking at the others costs nothing.
    marks: Vec<u64>,
    new_text: Vec<u8>,
    new_rows: Vec<Row>,
    /// Which letters each new name has. The saved ones' are in the file.
    new_letters: Vec<u32>,
    /// The new rows in each folder that has any.
    new_in: HashMap<u32, Vec<u32>>,
    /// His folders themselves, when they're among the new rows because nothing is saved yet.
    fresh: usize,
    gone: usize,
}

impl Names {
    /// Only the folders themselves, before anything has been read.
    pub fn new(roots: &[PathBuf]) -> Names {
        let mut n = Names::over(Saved::none(), roots);
        n.fresh = roots.len();
        for root in roots {
            let name = root.file_name().map_or_else(|| root.to_string_lossy(), |n| n.to_string_lossy()).into_owned();
            n.new_text.extend_from_slice(name.as_bytes());
            let at = n.new_text.len() - name.len();
            let flags = DIR | if name.is_ascii() { 0 } else { WIDE };
            n.new_letters.push(letters(name.as_bytes()));
            n.new_rows.push(Row { name: at as u32, parent: NONE, when: 0, len: name.len() as u16, flags });
        }
        n
    }

    /// A saved copy with nothing changed since.
    fn over(saved: Saved, roots: &[PathBuf]) -> Names {
        Names {
            roots: roots.to_vec(),
            here: vec![true; roots.len()],
            saved,
            changed: HashMap::new(),
            marks: Vec::new(),
            new_text: Vec::new(),
            new_rows: Vec::new(),
            new_letters: Vec::new(),
            new_in: HashMap::new(),
            fresh: 0,
            gone: 0,
        }
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn set_here(&mut self, root: usize, here: bool) {
        self.here[root] = here;
    }

    pub fn is_here(&self, root: usize) -> bool {
        self.here[root]
    }

    /// Every number a name can have. Some of them may be gone.
    pub fn end(&self) -> u32 {
        (self.saved.count + self.new_rows.len()) as u32
    }

    /// How many files and folders there are.
    pub fn len(&self) -> usize {
        self.end() as usize - self.gone
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= self.roots.len()
    }

    /// Changes that aren't in the saved copy yet.
    pub fn loose(&self) -> usize {
        self.new_rows.len() - self.fresh + self.changed.len() + self.gone
    }

    fn row(&self, id: u32) -> &Row {
        let (at, old) = (id as usize, self.saved.rows());
        match old.get(at) {
            Some(_) if self.marks.get(at / 64).is_some_and(|m| m >> (at % 64) & 1 == 1) => &self.changed[&id],
            Some(r) => r,
            None => &self.new_rows[at - old.len()],
        }
    }

    /// Change a row. A saved one is copied out first, because the file is only ever read.
    fn edit(&mut self, id: u32, how: impl FnOnce(&mut Row)) {
        let (at, old) = (id as usize, self.saved.rows());
        match old.get(at) {
            Some(r) => {
                if self.marks.is_empty() {
                    self.marks = vec![0; old.len().div_ceil(64)];
                }
                self.marks[at / 64] |= 1 << (at % 64);
                how(self.changed.entry(id).or_insert(*r));
            }
            None => how(&mut self.new_rows[at - old.len()]),
        }
    }

    fn text_of(&self, row: &Row) -> &[u8] {
        let (from, old) = (row.name as usize, self.saved.text());
        if from < old.len() { &old[from..from + row.len as usize] } else { &self.new_text[from - old.len()..from - old.len() + row.len as usize] }
    }

    /// Which letters it has, see [`letters`].
    pub fn letters(&self, id: u32) -> u32 {
        let (at, old) = (id as usize, self.saved.letters());
        if at < old.len() { old[at] } else { self.new_letters[at - old.len()] }
    }

    pub fn parent(&self, id: u32) -> Option<u32> {
        let p = self.row(id).parent;
        (p != NONE).then_some(p)
    }

    /// None of his folders is missing.
    pub fn all_here(&self) -> bool {
        self.here.iter().all(|h| *h)
    }

    /// None when it's gone.
    pub fn get(&self, id: u32) -> Option<Name<'_>> {
        let r = self.row(id);
        (r.flags & GONE == 0).then(|| Name {
            text: self.text_of(r),
            parent: (r.parent != NONE).then_some(r.parent),
            when: r.when,
            dir: r.flags & DIR != 0,
            wide: r.flags & WIDE != 0,
        })
    }

    pub fn name(&self, id: u32) -> &str {
        // Only whole names from Rust strings ever go in, and a damaged file is refused when it's loaded.
        std::str::from_utf8(self.text_of(self.row(id))).unwrap_or("")
    }

    pub fn is_dir(&self, id: u32) -> bool {
        self.row(id).flags & DIR != 0
    }

    pub fn when(&self, id: u32) -> u32 {
        self.row(id).when
    }

    /// Windows can give the parent an old date until the folder itself has been opened.
    pub(crate) fn folder_date(&mut self, id: u32, when: Option<u32>) {
        if let Some(when) = when && self.parent(id).is_some() && self.when(id) != when {
            self.edit(id, |r| r.when = when);
        }
    }

    /// Which of his folders it's in.
    pub fn root_of(&self, mut id: u32) -> usize {
        while self.row(id).parent != NONE {
            id = self.row(id).parent;
        }
        id as usize
    }

    pub fn path(&self, id: u32) -> PathBuf {
        let mut parts = Vec::new();
        let mut at = id;
        while self.row(at).parent != NONE {
            parts.push(self.name(at));
            at = self.row(at).parent;
        }
        let mut path = self.roots[at as usize].clone();
        path.extend(parts.iter().rev());
        path
    }

    /// The number for a full path, if it's in the list.
    pub fn find(&self, path: &Path) -> Option<u32> {
        let (root, rest) = self.split(path)?;
        rest.iter().try_fold(root, |folder, name| self.child(folder, &name.to_string_lossy()))
    }

    fn split<'a>(&self, path: &'a Path) -> Option<(u32, &'a Path)> {
        self.roots.iter().enumerate().find_map(|(i, r)| Some((i as u32, path.strip_prefix(r).ok()?)))
    }

    fn sorted_children(&self, folder: u32) -> std::ops::Range<usize> {
        let all = self.saved.rows();
        let old = &all[self.roots.len().min(all.len())..];
        let base = all.len() - old.len();
        let from = old.partition_point(|r| r.parent < folder);
        let to = from + old[from..].partition_point(|r| r.parent == folder);
        base + from..base + to
    }

    /// What's directly in a folder.
    pub fn children(&self, folder: u32) -> impl Iterator<Item = u32> + '_ {
        let new = self.new_in.get(&folder).map_or(&[][..], |v| v);
        self.sorted_children(folder).map(|i| i as u32).chain(new.iter().copied()).filter(|&i| self.row(i).flags & GONE == 0)
    }

    fn child(&self, folder: u32, name: &str) -> Option<u32> {
        let same = |i: &u32| self.text_of(self.row(*i)) == name.as_bytes();
        // Windows treats Notes.txt and notes.txt as one file.
        self.children(folder).find(same).or_else(|| self.children(folder).find(|&i| self.name(i).eq_ignore_ascii_case(name)))
    }

    fn add_text(&mut self, name: &str) -> u32 {
        let at = self.saved.text_len + self.new_text.len();
        self.new_text.extend_from_slice(name.as_bytes());
        at as u32
    }

    fn add(&mut self, folder: u32, e: &Entry) -> u32 {
        let id = self.end();
        let name = self.add_text(&e.name);
        let flags = if e.dir { DIR } else { 0 } | if e.name.is_ascii() { 0 } else { WIDE };
        self.new_rows.push(Row { name, parent: folder, when: e.when, len: e.name.len() as u16, flags });
        self.new_letters.push(letters(e.name.as_bytes()));
        self.new_in.entry(folder).or_default().push(id);
        id
    }

    /// Add it, or bring what's known about it up to date. True when it's a folder that wasn't known before, so
    /// what's in it has to be read.
    pub fn put(&mut self, folder: u32, e: &Entry) -> (u32, bool) {
        let known = self.child(folder, &e.name);
        self.put_known(folder, known, e)
    }

    fn put_known(&mut self, folder: u32, known: Option<u32>, e: &Entry) -> (u32, bool) {
        match known {
            // Other capitals have the same letters, so what the file says about those still holds.
            Some(id) if self.is_dir(id) == e.dir && self.letters(id) == letters(e.name.as_bytes()) => {
                if self.name(id) != e.name {
                    let (name, wide) = (self.add_text(&e.name), if e.name.is_ascii() { 0 } else { WIDE });
                    self.edit(id, |r| (r.name, r.len, r.flags) = (name, e.name.len() as u16, r.flags & !WIDE | wide));
                }
                // Nearly every date is the one it had, and a row that's written to stops being the file's.
                if self.row(id).when != e.when {
                    self.edit(id, |r| r.when = e.when);
                }
                (id, false)
            }
            // A file where a folder was, or the other way round.
            Some(id) => {
                self.remove(id);
                (self.add(folder, e), e.dir)
            }
            None => (self.add(folder, e), e.dir),
        }
    }

    /// Take it off the list, with everything in it.
    pub fn remove(&mut self, id: u32) {
        let mut left = vec![id];
        while let Some(id) = left.pop() {
            if self.row(id).flags & GONE == 0 && self.row(id).parent != NONE {
                left.extend(self.children(id));
                self.edit(id, |r| r.flags |= GONE);
                self.gone += 1;
            }
        }
    }

    /// Make a folder match what's really in it. Gives back the folders inside it.
    pub fn sync(&mut self, folder: u32, found: &[Entry]) -> Vec<u32> {
        if self.row(folder).flags & GONE != 0 {
            return Vec::new();
        }
        let mut left: HashSet<u32> = self.children(folder).collect();
        let mut known: HashMap<String, u32> = left.iter().map(|&i| (self.name(i).to_owned(), i)).collect();
        // Each one is only taken once, and the ones written just as they were go first. A folder can hold both notes and NOTES.
        let mut was: Vec<Option<u32>> = found.iter().map(|e| known.remove(&e.name)).collect();
        // Then the ones that only changed their capitals, from one table of small letters. Looking through the whole folder for
        // each new name took 89 seconds when 40,000 were swapped for 40,000 others, and a search waited (28 Dec 2026).
        if !known.is_empty() && was.contains(&None) {
            let mut small: HashMap<String, u32> = known.into_iter().map(|(n, i)| (n.to_ascii_lowercase(), i)).collect();
            for (e, was) in found.iter().zip(&mut was).filter(|(_, was)| was.is_none()) {
                *was = small.remove(&e.name.to_ascii_lowercase());
            }
        }
        let mut inside = Vec::new();
        for (e, was) in found.iter().zip(was) {
            if let Some(id) = was {
                left.remove(&id);
            }
            let (id, _) = self.put_known(folder, was, e);
            if e.dir {
                inside.push(id);
            }
        }
        for id in left {
            self.remove(id);
        }
        inside
    }

    /// Write it all in order. The old copy is only replaced once the new one is whole.
    pub fn save(&self, to: &Path) -> io::Result<()> {
        self.save_ordered(to).map(drop)
    }

    /// The journal stores folder numbers in the same order as the saved rows.
    pub(crate) fn save_ordered(&self, to: &Path) -> io::Result<(Vec<u32>, DefaultHasher)> {
        let mut order: Vec<u32> = (0..self.roots.len() as u32).collect();
        let mut parents: Vec<u32> = vec![NONE; order.len()];
        let mut at = 0;
        while at < order.len() {
            if self.is_dir(order[at]) {
                order.extend(self.children(order[at]));
                parents.resize(order.len(), at as u32);
            }
            at += 1;
        }
        let part = to.with_extension("part");
        let mut out = BufWriter::with_capacity(1 << 16, File::create(&part)?);
        let roots: Vec<String> = self.roots.iter().map(|r| r.to_string_lossy().into_owned()).collect();
        let roots = roots.join("\n");
        let text_at = |at: u32| self.text_of(self.row(order[at as usize]));
        // For each one, the first that has the same name. After that, where the name goes.
        let mut places: Vec<u32> = (0..order.len() as u32).collect();
        {
            let mut same: Vec<u32> = places.clone();
            same.sort_unstable_by(|&a, &b| text_at(a).cmp(text_at(b)).then(a.cmp(&b)));
            for run in same.chunk_by(|&a, &b| text_at(a) == text_at(b)) {
                run.iter().for_each(|&i| places[i as usize] = run[0]);
            }
        }
        let firsts: Vec<bool> = places.iter().enumerate().map(|(i, &p)| p == i as u32).collect();
        let mut text = 0;
        for i in 0..order.len() {
            places[i] = if firsts[i] { text } else { places[places[i] as usize] };
            if firsts[i] {
                text += self.row(order[i]).len as u32;
            }
        }
        out.write_all(MAGIC)?;
        for n in [roots.len(), order.len(), text as usize] {
            out.write_all(&(n as u32).to_le_bytes())?;
        }
        out.write_all(roots.as_bytes())?;
        // The rows are used where they are in the file, so they start where a row may start in memory.
        out.write_all(&[0; ROW][..rows_at(roots.len()) - HEAD - roots.len()])?;
        for ((&id, &parent), &name) in order.iter().zip(&parents).zip(&places) {
            out.write_all(&Row { name, parent, ..*self.row(id) }.bytes())?;
        }
        for &id in &order {
            out.write_all(&self.letters(id).to_le_bytes())?;
        }
        for (&id, _) in order.iter().zip(&firsts).filter(|(_, first)| **first) {
            out.write_all(self.text_of(self.row(id)))?;
        }
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        // Hash our own file before publishing it. A concurrent save must never receive our journal position.
        let (saved, size) = Saved::open(&part)?;
        let hash = saved.hash(size);
        drop(saved);
        put_in_place(&part, to)?;
        Ok((order, hash))
    }

    /// Check the actual mapping, even if another process has since replaced the file.
    pub(crate) fn saved_hash(&self) -> DefaultHasher {
        if self.saved.view.is_null() { return DefaultHasher::new(); }
        let size = self.saved.text as usize - self.saved.view as usize + self.saved.text_len;
        self.saved.hash(size)
    }

    /// Use a saved copy, from where it is. An error means it's damaged, from another version, or for other folders, so
    /// start again.
    pub fn load(from: &Path, roots: &[PathBuf]) -> io::Result<Names> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "the saved list of names doesn't fit");
        // One that was moved aside while it was in use, by an older Windows that couldn't delete it then.
        let _ = fs::remove_file(from.with_extension("old"));
        let (mut saved, size) = Saved::open(from)?;
        let head = unsafe { std::slice::from_raw_parts(saved.view, HEAD) };
        let number = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
        let (roots_len, count, text_len) = (number(8), number(12), number(16));
        let rows_at = rows_at(roots_len);
        if &head[..8] != MAGIC || size as u64 != rows_at as u64 + count as u64 * (ROW as u64 + 4) + text_len as u64 || count < roots.len() {
            return Err(bad());
        }
        let theirs = unsafe { std::slice::from_raw_parts(saved.view.add(HEAD), roots_len) };
        let theirs = std::str::from_utf8(theirs).map_err(|_| bad())?;
        if !theirs.split('\n').map(Path::new).eq(roots.iter().map(PathBuf::as_path)) {
            return Err(bad());
        }
        // Windows maps a file where any row could start, and `rows_at` keeps that true inside it.
        unsafe {
            saved.rows = saved.view.add(rows_at).cast();
            saved.letters = saved.view.add(rows_at + count * ROW).cast();
            saved.text = saved.view.add(rows_at + count * (ROW + 4));
        }
        (saved.count, saved.text_len) = (count, text_len);
        let (rows, text) = (saved.rows(), saved.text());
        let mut text_so_far = 0;
        for (i, r) in rows.iter().enumerate() {
            let parent_ok = if i < roots.len() { r.parent == NONE } else { (r.parent as usize) < i };
            // Its name is the next one, or one that's been there already.
            let new = r.name == text_so_far;
            if !(new || r.name as u64 + r.len as u64 <= text_so_far as u64) || !parent_ok || r.flags & GONE != 0 {
                return Err(bad());
            }
            if new {
                text_so_far += r.len as u32;
            }
        }
        let sorted = rows[roots.len()..].is_sorted_by_key(|r| r.parent);
        let whole = std::str::from_utf8(text).is_ok_and(|t| rows.iter().all(|r| t.get(r.name as usize..r.name as usize + r.len as usize).is_some()));
        if text_so_far as usize != text_len || !sorted || !whole {
            return Err(bad());
        }
        let mut repaired = Vec::new();
        for (i, r) in rows.iter().enumerate().filter(|(_, row)| row.flags & WIDE != 0) {
            let at = r.name as usize;
            let mask = letters(&text[at..at + r.len as usize]);
            if mask != saved.letters()[i] {
                if repaired.is_empty() {
                    repaired = saved.letters().to_vec();
                }
                repaired[i] = mask;
            }
        }
        if !repaired.is_empty() {
            saved.letters = repaired.as_ptr();
            saved.repaired = repaired;
        }
        Ok(Names::over(saved, roots))
    }

    /// For measuring: how many bytes of the program's own memory the list takes. The saved copy isn't in it.
    pub fn bytes(&self) -> usize {
        let changed = self.saved.repaired.capacity() * 4 + self.changed.capacity() * (4 + ROW) + self.marks.capacity() * 8;
        // Each folder with new rows has a list of them.
        let inside = self.new_in.capacity() * (4 + size_of::<Vec<u32>>()) + if self.new_in.is_empty() { 0 } else { self.new_rows.capacity() * 4 };
        changed + inside + self.new_text.capacity() + self.new_rows.capacity() * ROW + self.new_letters.capacity() * 4
    }

    /// For measuring: how many bytes of the list are in its file, and not in the program.
    pub fn in_file(&self) -> usize {
        self.saved.count * (ROW + 4) + self.saved.text_len
    }
}

/// Where the rows start in a saved copy, after the paths of his folders.
fn rows_at(roots_len: usize) -> usize {
    (HEAD + roots_len).next_multiple_of(ROW)
}

/// Give the finished copy its name. The one in use can't be written over, and Windows may refuse to replace it, but it
/// can always be moved aside. Whoever has it open keeps reading it until they let go, and then it's deleted.
fn put_in_place(part: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(part, to).is_ok() {
        return Ok(());
    }
    let old = to.with_extension("old");
    let _ = fs::remove_file(&old);
    fs::rename(to, &old)?;
    if let Err(e) = fs::rename(part, to) {
        let _ = fs::rename(&old, to);
        return Err(e);
    }
    let _ = fs::remove_file(&old);
    Ok(())
}

pub fn seconds(t: io::Result<std::time::SystemTime>) -> u32 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as u32)
}

/// What's in a folder on disk, leaving out the skipped ones. Links to other folders are listed but never followed.
pub fn read_folder(path: &Path) -> io::Result<Vec<Entry>> {
    let mut found = Vec::new();
    for e in fs::read_dir(path)? {
        let e = e?;
        let (kind, name) = (e.file_type()?, e.file_name().to_string_lossy().into_owned());
        if ((kind.is_dir() || kind.is_symlink_dir()) && skipped(&name)) || name.len() > u16::MAX as usize {
            continue;
        }
        // Windows gives the date along with the name, so this doesn't touch the disk again.
        let when = seconds(e.metadata().and_then(|m| m.modified()));
        found.push(Entry { name, dir: kind.is_dir(), when });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> Entry {
        Entry { name: name.into(), dir: false, when: 5 }
    }

    fn folder(name: &str) -> Entry {
        Entry { name: name.into(), dir: true, when: 5 }
    }

    fn sample() -> Names {
        let mut n = Names::new(&[r"C:\Made\Up".into(), r"C:\Made\Other".into()]);
        let inside = n.sync(0, &[folder("garden"), file("todo.txt"), folder("kitchen")]);
        n.sync(inside[0], &[file("roses.txt"), file("Tulips.txt")]);
        n.sync(1, &[file("todo.txt")]);
        n
    }

    #[test]
    fn two_names_that_only_differ_in_capitals_can_share_a_folder() {
        let mut n = Names::new(&[r"C:\Made\Up".into()]);
        let names = |n: &Names| {
            let mut all: Vec<_> = n.children(0).map(|i| (n.name(i).to_owned(), n.is_dir(i))).collect();
            all.sort();
            all
        };
        let is = |all: &[(&str, bool)]| all.iter().map(|&(name, dir)| (name.to_owned(), dir)).collect::<Vec<_>>();
        n.sync(0, &[file("foo")]);
        let foo = n.children(0).next().unwrap();
        // The new one is listed first, and must not take the other's place.
        n.sync(0, &[file("FOO"), file("foo")]);
        assert_eq!(names(&n), is(&[("FOO", false), ("foo", false)]));
        assert_eq!(n.name(foo), "foo");
        // One goes and a folder takes its name, in other capitals.
        n.sync(0, &[folder("Foo"), file("foo")]);
        assert_eq!(names(&n), is(&[("Foo", true), ("foo", false)]));
        n.sync(0, &[file("fOO")]);
        assert_eq!(names(&n), is(&[("fOO", false)]));
        assert_eq!(n.len(), 2, "the folder it's in, and the one that's left");
    }

    #[test]
    fn a_big_folder_swapped_for_another_is_quick_and_other_capitals_are_the_same_file() {
        let mut n = Names::new(&[r"C:\Made\Up".into()]);
        let many = |what: &str| (0..40_000).map(|i| file(&format!("{what} {i}.txt"))).collect::<Vec<_>>();
        n.sync(0, &many("old"));
        let was = n.find(Path::new(r"C:\Made\Up\old 7.txt")).unwrap();
        let mut next = many("new");
        next.push(file("OLD 7.txt"));
        let from = std::time::Instant::now();
        n.sync(0, &next);
        assert!(from.elapsed().as_secs() < 3, "{:?}", from.elapsed());
        assert_eq!((n.len(), n.name(was), n.find(Path::new(r"C:\Made\Up\old 8.txt"))), (40_002, "OLD 7.txt", None));
    }

    fn all(n: &Names) -> Vec<String> {
        let mut v: Vec<_> = (0..n.end()).filter(|&i| n.get(i).is_some()).map(|i| n.path(i).to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn finds_by_path_whatever_the_capitals() {
        let n = sample();
        assert_eq!(n.len(), 8);
        let id = n.find(Path::new(r"C:\Made\Up\garden\tulips.TXT")).expect("it's there");
        assert_eq!(n.path(id), Path::new(r"C:\Made\Up\garden\Tulips.txt"));
        assert_eq!(n.find(Path::new(r"C:\Made\Up\garden\daisies.txt")), None);
        assert_eq!(n.find(Path::new(r"D:\Elsewhere\todo.txt")), None);
    }

    #[test]
    fn an_old_letter_filter_still_finds_cafe() {
        let path = std::env::temp_dir().join(format!("desk-search-accents-{}.bin", std::process::id()));
        let mut names = sample();
        let (id, _) = names.put(0, &file("café"));
        names.new_letters[id as usize] = letters(b"caf");
        names.save(&path).unwrap();
        let back = Names::load(&path, names.roots()).unwrap();
        let id = (0..back.end()).find(|&i| back.name(i) == "café").unwrap();
        assert_eq!(back.letters(id), letters(b"cafe"));
        drop(back);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_saved_copy_is_the_same_list() {
        let at = std::env::temp_dir().join(format!("desk-search-names-{}.bin", std::process::id()));
        let mut n = sample();
        n.remove(n.find(Path::new(r"C:\Made\Up\kitchen")).unwrap());
        n.save(&at).unwrap();
        let mut back = Names::load(&at, n.roots()).unwrap();
        assert_eq!(all(&back), all(&n));
        assert_eq!(back.loose(), 0);
        assert_eq!(String::from_utf8_lossy(back.saved.text()).matches("todo.txt").count(), 1, "two files have that name");
        assert_eq!(back.bytes(), 0, "a saved copy is used from its file");
        // And it can still be changed after.
        let garden = back.find(Path::new(r"C:\Made\Up\garden")).unwrap();
        back.put(garden, &file("ivy.txt"));
        back.save(&at).unwrap();
        assert_eq!(all(&Names::load(&at, n.roots()).unwrap()), all(&back));
        assert!(Names::load(&at, &[r"C:\Made\Up".into()]).is_err(), "other folders");
        let whole = fs::read(&at).unwrap();
        fs::write(&at, &whole[..whole.len() - 3]).unwrap();
        assert!(Names::load(&at, n.roots()).is_err(), "cut short");
        fs::remove_file(&at).unwrap();
    }

    #[test]
    fn a_saved_row_is_only_copied_out_when_it_changes() {
        let at = std::env::temp_dir().join(format!("desk-search-names-changed-{}.bin", std::process::id()));
        sample().save(&at).unwrap();
        let roots = sample().roots;
        let mut n = Names::load(&at, &roots).unwrap();
        let garden = n.find(Path::new(r"C:\Made\Up\garden")).unwrap();
        // Reading a folder that's as it was leaves every row in the file.
        n.sync(garden, &[file("roses.txt"), file("Tulips.txt")]);
        assert_eq!((n.changed.len(), n.loose(), n.bytes()), (0, 0, 0));
        // Other capitals and a new date for one, and the other gone.
        let roses = n.find(Path::new(r"C:\Made\Up\garden\roses.txt")).unwrap();
        let had = n.letters(roses);
        n.sync(garden, &[Entry { name: "ROSES.txt".into(), dir: false, when: 9 }]);
        assert_eq!((n.changed.len(), n.name(roses), n.when(roses), n.letters(roses)), (2, "ROSES.txt", 9, had));
        assert_eq!(n.find(Path::new(r"C:\Made\Up\garden\tulips.txt")), None);
        assert_eq!(n.len(), 7);
        assert!(n.loose() > 0, "so it gets saved");
        // Saved while its own file is in use, and the saved copy says the same.
        n.save(&at).unwrap();
        let again = Names::load(&at, &roots).unwrap();
        assert_eq!(all(&again), all(&n));
        let roses = again.find(Path::new(r"C:\Made\Up\garden\roses.txt")).unwrap();
        assert_eq!((again.name(roses), again.when(roses), again.loose()), ("ROSES.txt", 9, 0));
        assert!(!at.with_extension("old").exists() && !at.with_extension("part").exists(), "nothing is left beside it");
        drop((n, again));
        fs::remove_file(&at).unwrap();
    }

    #[test]
    fn a_list_saved_by_an_older_version_is_turned_down() {
        let at = std::env::temp_dir().join(format!("desk-search-names-older-{}.bin", std::process::id()));
        sample().save(&at).unwrap();
        let roots = sample().roots;
        assert!(Names::load(&at, &roots).is_ok());
        // The same file with the mark the version before wrote at its start. Its rows were laid out differently.
        let mut bytes = fs::read(&at).unwrap();
        bytes[..8].copy_from_slice(b"DESKNAM2");
        fs::write(&at, &bytes).unwrap();
        assert!(Names::load(&at, &roots).is_err(), "so every folder is read again, and the file written anew");
        fs::remove_file(&at).unwrap();
    }

    #[test]
    fn a_folder_that_changed_ends_up_right() {
        let mut n = sample();
        let garden = n.find(Path::new(r"C:\Made\Up\garden")).unwrap();
        // One gone, one new, one with other capitals.
        n.sync(garden, &[file("tulips.txt"), file("ivy.txt")]);
        let names: Vec<_> = n.children(garden).map(|i| n.name(i).to_owned()).collect();
        assert_eq!(names, ["tulips.txt", "ivy.txt"]);
        // A folder takes everything in it along.
        n.remove(garden);
        assert_eq!(n.len(), 5);
        assert_eq!(n.find(Path::new(r"C:\Made\Up\garden\ivy.txt")), None);
        // A file where a folder was.
        let (_, read) = n.put(0, &file("kitchen"));
        assert!(!read && !n.is_dir(n.find(Path::new(r"C:\Made\Up\kitchen")).unwrap()));
    }
}
