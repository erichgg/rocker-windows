//! Adds up a drive or a folder by walking it on many threads. It needs no administrator rights, reads no file contents,
//! and changes nothing.
//!
//! The way of walking is diskray's (MIT, Copyright (c) 2026 Kenshin9977, `src/scan.rs` and `is_hdd` in `src/sys.rs`):
//! - A folder is read 64 KB of entries at a time, which is hundreds of files for each call to Windows. Each entry
//!   comes with the file's size on disk. Only conflicting hard links need a metadata handle.
//! - Folders are opened in the order of their file numbers, so a hard disk's head sweeps across instead of jumping. It
//!   does nothing for a solid-state drive, and costs it nothing.
//! - 24 threads on a hard disk, which puts waiting reads in order by itself. Half the processor's threads, between 4
//!   and 16, on a solid-state drive, where more only get in each other's way.
//! - Links to other folders aren't followed. What they point at is counted where it really is.
//! - The tree is built as the walk goes, and only the names of folders still to read are kept.
//!
//! What's ours: the threads (diskray uses a library for them), and counting a file with several names once. Windows
//! gives each entry's file number, so the walk notes which numbers it has met. diskray's own walk counts every name.
//! Also ours: Store apps. Windows lets nobody but an administrator list the folder they're all in, yet lets each account
//! read its own apps there. So the walk is told their folders by name (`store_apps`) and reads them all the same.

use std::collections::{HashMap, HashSet};
use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAGS_AND_ATTRIBUTES, FILE_FULL_DIR_INFO, FILE_ID_EXTD_DIR_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileFullDirectoryInfo,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_STANDARD_INFO, FileAttributeTagInfo, FileIdInfo, FileStandardInfo,
    FileBasicInfo, FileFullDirectoryRestartInfo, FileIdExtdDirectoryInfo, FileIdExtdDirectoryRestartInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, OPEN_EXISTING, VOLUME_NAME_GUID,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_BELOW_NORMAL};
use windows::core::PCWSTR;

use super::big::{self, Top};
use super::journal::Drive;
use super::names::Names;
use super::saved::sum;
use super::scan::Own;
use super::tree::{Again, Builder, Tree};
use crate::apps::reg::{Hive, one};

/// A file this big on disk is kept by itself. Smaller ones are a total in their folder.
pub const BIG: u64 = 256 << 20;
/// How much of a folder is read at a time. diskray measured a bigger one as no faster.
pub(super) const READ: usize = 64 << 10;
/// How often the caller hears how far it is.
const TELL: Duration = Duration::from_millis(250);

const FOLDER: u32 = 0x10;
const REPARSE: u32 = 0x400;
/// In a link's tag: it stands for something somewhere else. A junction or a symbolic link, and not a cloud folder.
const ELSEWHERE: u32 = 0x2000_0000;

/// How far a walk is. Setting `stop` ends it early.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub folders: AtomicU64,
    pub bytes: AtomicU64,
    pub stop: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fail {
    NotThere,
    /// Windows wouldn't open it, with Windows' own number for why.
    Unreadable(u32),
    Stopped,
}

pub struct How {
    /// None lets the drive decide.
    pub threads: Option<usize>,
    pub big: u64,
    /// Behind whatever else is running.
    pub quiet: bool,
    /// Behind even that, and for the drive too: what it reads waits for everyone else's reading.
    pub spare: bool,
    /// What the top folder is called in the tree, when that isn't where it is.
    pub called: Option<String>,
    /// Folders that are there though the folder they're in can't be listed, by their whole path. `store_apps` gives
    /// the ones Windows keeps that way. A name that isn't there is left out, and nothing here is read twice.
    pub known: Vec<String>,
}

impl Default for How {
    fn default() -> How {
        How { threads: None, big: BIG, quiet: false, spare: false, called: None, known: vec![] }
    }
}

/// Where each Store app this account has is kept, from Windows' own list of them for this account. Reading that list
/// needs no rights, and it's the only way to their folders without an administrator.
pub fn store_apps(him: &Hive) -> Vec<String> {
    let Some(list) = him.open(r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages") else { return vec![] };
    let folder = |app: String| Some(one(&list.inside(&app)?.values(), "PackageRootFolder")?.text());
    list.keys().into_iter().filter_map(folder).filter(|folder| !folder.is_empty()).collect()
}

pub struct Walked {
    pub tree: Tree,
    pub threads: usize,
    /// None when Windows won't say what kind of drive it is.
    pub hard_disk: Option<bool>,
    /// A file with several names was counted once. Only a drive that gives file numbers can do that.
    pub links_once: bool,
    /// Unique files whose names disagreed about their allocation, and how many we couldn't verify.
    pub link_conflicts: usize,
    pub link_unverified: usize,
    pub skipped_reparse: u64,
    /// How much of the total is the folders' own lists of names, and not a file.
    pub lists: u64,
    /// The biggest files, each once, and every file that was met under more than one name.
    pub big: big::Biggest,
    pub several: Vec<u32>,
    /// Only for a whole local drive. The walk used this same Windows volume path.
    pub(super) volume: Option<String>,
}

/// An open folder, closed when it's let go.
pub(super) struct Folder(pub HANDLE);

impl Drop for Folder {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateFileW and isn't used after this.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Windows' own number for what went wrong.
fn code(error: windows::core::Error) -> u32 {
    (error.code().0 & 0xFFFF) as u32
}

pub(super) fn open(path: &[u16], access: u32, flags: FILE_FLAGS_AND_ATTRIBUTES) -> Result<Folder, u32> {
    let mut name = Vec::with_capacity(path.len() + 1);
    name.extend_from_slice(path);
    name.push(0);
    // SAFETY: `name` ends in a zero and lives through the call.
    unsafe { CreateFileW(PCWSTR(name.as_ptr()), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, flags, None) }.map(Folder).map_err(code)
}

pub(super) fn open_folder(path: &[u16]) -> Result<Folder, u32> {
    // Check the same handle that will be listed. A queued name can have become a junction.
    let folder = open(path, FILE_LIST_DIRECTORY.0, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)?;
    if is_link(&folder) != Some(false) { return Err(267); }
    Ok(folder)
}

/// Whether an entry stands for something somewhere else: a junction, a mounted drive, or a symbolic link. A cloud folder
/// is a link of another kind, and is what it says it is.
fn leads_away(kind: u32, tag: u32) -> bool {
    kind & REPARSE != 0 && (tag & ELSEWHERE != 0 || tag == 0)
}

/// The same, asked of the thing itself. It has to have been opened without following it. None when Windows won't say.
pub(super) fn is_link(there: &Folder) -> Option<bool> {
    let mut facts = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: the folder is open and the buffer matches the information class.
    let asked = unsafe { GetFileInformationByHandleEx(there.0, FileAttributeTagInfo, (&raw mut facts).cast(), size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32) };
    asked.is_ok().then(|| leads_away(facts.FileAttributes, facts.ReparseTag))
}

/// No directory entry told us whether this name redirects elsewhere. Inspect the name itself.
fn known_folder(path: &[u16]) -> Option<(Folder, FILE_BASIC_INFO)> {
    let there = open(path, FILE_LIST_DIRECTORY.0, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).ok()?;
    let mut facts = FILE_BASIC_INFO::default();
    // SAFETY: the folder is open and the buffer matches the information class.
    unsafe { GetFileInformationByHandleEx(there.0, FileBasicInfo, (&raw mut facts).cast(), size_of::<FILE_BASIC_INFO>() as u32) }.ok()?;
    (facts.FileAttributes & FOLDER != 0).then_some((there, facts))
}

/// Where the parts of one entry are, for the two shapes Windows gives them in.
pub(super) struct Shape {
    made: usize,
    touched: usize,
    len: usize,
    bytes: usize,
    kind: usize,
    name_len: usize,
    tag: usize,
    id: Option<usize>,
    name: usize,
}

/// With each file's number. NTFS gives this.
pub(super) const NUMBERED: Shape = Shape {
    made: offset_of!(FILE_ID_EXTD_DIR_INFO, CreationTime),
    touched: offset_of!(FILE_ID_EXTD_DIR_INFO, LastWriteTime),
    len: offset_of!(FILE_ID_EXTD_DIR_INFO, EndOfFile),
    bytes: offset_of!(FILE_ID_EXTD_DIR_INFO, AllocationSize),
    kind: offset_of!(FILE_ID_EXTD_DIR_INFO, FileAttributes),
    name_len: offset_of!(FILE_ID_EXTD_DIR_INFO, FileNameLength),
    tag: offset_of!(FILE_ID_EXTD_DIR_INFO, ReparsePointTag),
    id: Some(offset_of!(FILE_ID_EXTD_DIR_INFO, FileId)),
    name: offset_of!(FILE_ID_EXTD_DIR_INFO, FileName),
};

/// Without. A memory stick's FAT gives only this. A link's tag is where the size of its extra facts would be.
const PLAIN: Shape = Shape {
    made: offset_of!(FILE_FULL_DIR_INFO, CreationTime),
    touched: offset_of!(FILE_FULL_DIR_INFO, LastWriteTime),
    len: offset_of!(FILE_FULL_DIR_INFO, EndOfFile),
    bytes: offset_of!(FILE_FULL_DIR_INFO, AllocationSize),
    kind: offset_of!(FILE_FULL_DIR_INFO, FileAttributes),
    name_len: offset_of!(FILE_FULL_DIR_INFO, FileNameLength),
    tag: offset_of!(FILE_FULL_DIR_INFO, EaSize),
    id: None,
    name: offset_of!(FILE_FULL_DIR_INFO, FileName),
};

pub(super) struct Entry<'a> {
    pub name: &'a [u16],
    pub kind: u32,
    /// How long it says it is.
    len: u64,
    /// On disk.
    pub bytes: u64,
    tag: u32,
    /// The file's number on its drive. The same for every name of one file.
    pub id: u64,
    made: u32,
    pub touched: u32,
}

/// On NTFS the low 48 bits are the file's place in the file table, and NTFS holds under 2^32 files.
pub(super) fn place_in_table(id: u64) -> Option<u32> {
    u32::try_from(id & 0xFFFF_FFFF_FFFF).ok()
}

/// Windows' time, in 100 ns since 1601, as seconds since 1970.
fn seconds(time: u64) -> u32 {
    (time as i64 / 10_000_000 - 11_644_473_600).clamp(0, u32::MAX as i64) as u32
}

/// Every entry in a block Windows filled, but not "." and "..". Each read is checked against the block's size, so a
/// block that makes no sense ends the reading and is never read past.
fn entries(block: &[u64], shape: &Shape, each: &mut dyn FnMut(Entry)) {
    // SAFETY: any bytes are good u8s and u16s, both need less lining up than a u64, and both views cover `block` exactly.
    let (bytes, words) = unsafe { (std::slice::from_raw_parts(block.as_ptr().cast::<u8>(), block.len() * 8), std::slice::from_raw_parts(block.as_ptr().cast::<u16>(), block.len() * 4)) };
    let u32_at = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let u64_at = |at: usize| u64::from_le_bytes(std::array::from_fn(|i| bytes[at + i]));
    let mut at = 0usize;
    // Entries start on a multiple of 8, so a name starts on an even byte.
    while at.is_multiple_of(8) && at + shape.name <= bytes.len() {
        let from = at + shape.name;
        let Some(name) = words.get(from / 2..(from + u32_at(at + shape.name_len) as usize) / 2) else { break };
        if name != [b'.' as u16] && name != [b'.' as u16; 2] {
            each(Entry {
                name,
                kind: u32_at(at + shape.kind),
                len: u64_at(at + shape.len),
                bytes: (u64_at(at + shape.bytes) as i64).max(0) as u64,
                tag: u32_at(at + shape.tag),
                id: shape.id.map_or(0, |id| u64_at(at + id)),
                made: seconds(u64_at(at + shape.made)),
                touched: seconds(u64_at(at + shape.touched)),
            });
        }
        match u32_at(at) as usize {
            0 => break,
            next => at += next,
        }
    }
}

fn list_block(folder: &Folder, class: FILE_INFO_BY_HANDLE_CLASS, block: &mut [u64]) -> Result<(), u32> {
    // SAFETY: the folder is open, and `block` is ours for its whole length and lined up on 8 bytes.
    unsafe { GetFileInformationByHandleEx(folder.0, class, block.as_mut_ptr().cast(), (block.len() * 8) as u32) }.map_err(code)
}

/// Reads a whole folder, a block at a time.
fn list(folder: &Folder, shape: &Shape, block: &mut [u64], stop: &mut dyn FnMut() -> bool, each: &mut dyn FnMut(Entry)) -> Result<(), u32> {
    let (first, then) = if shape.id.is_some() { (FileIdExtdDirectoryRestartInfo, FileIdExtdDirectoryInfo) } else { (FileFullDirectoryRestartInfo, FileFullDirectoryInfo) };
    let mut class = first;
    loop {
        if stop() { return Err(995); }
        if let Err(error) = list_block(folder, class, block) {
            return match error {
                why if why == ERROR_NO_MORE_FILES.0 => Ok(()),
                // An empty drive, which has not even a "." in it.
                2 if class == first => Ok(()),
                why => Err(why),
            };
        }
        class = then;
        entries(block, shape, each);
    }
}

/// Puts the work this thread does behind everything else. With `spare`, what it reads and writes waits for everyone
/// else's too.
pub(super) fn behind(spare: bool) {
    // SAFETY: it only changes this thread's own priority.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), if spare { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_PRIORITY_BELOW_NORMAL }) };
}

/// Which files have been met, by file number, and where each was counted. One number for each file the drive could
/// hold, in blocks made only when a number in them turns up.
struct Met {
    blocks: Box<[OnceLock<Box<[AtomicU64]>>]>,
}

/// 131,072 files per 1 MiB block. The upper half keeps the node and the lower half its small-file allocation.
const MET_BITS: u32 = 17;

impl Met {
    fn new() -> Met {
        Met { blocks: (0..1usize << (32 - MET_BITS)).map(|_| OnceLock::new()).collect() }
    }

    fn at(&self, file: u32) -> &AtomicU64 {
        let block = self.blocks[(file >> MET_BITS) as usize].get_or_init(|| (0..1usize << MET_BITS).map(|_| AtomicU64::new(0)).collect());
        &block[file as usize & ((1 << MET_BITS) - 1)]
    }

    /// Says this file is counted at `node`. If it was met before, gives back where, and changes nothing.
    fn claim(&self, file: u32, node: u32, bytes: u32) -> Option<u32> {
        let held = (u64::from(node + 1) << 32) | u64::from(bytes);
        self.at(file).compare_exchange(0, held, Relaxed, Relaxed).err().map(|held| ((held >> 32) as u32) - 1)
    }

    fn first_bytes(&self, file: u32) -> u64 {
        self.at(file).load(Relaxed) & u64::from(u32::MAX)
    }

    fn first_met(&self, file: u32) -> u32 {
        (self.at(file).load(Relaxed) >> 32).wrapping_sub(1) as u32
    }
}

/// A folder still to read: its place in the tree, the folder it's in, and its own name. The folder it's in is shared
/// by all its neighbours, so a wide folder doesn't keep its path once for each child.
struct Job {
    node: u32,
    under: Arc<[u16]>,
    name: Box<[u16]>,
}

#[derive(Default)]
struct Line {
    jobs: Vec<Job>,
    /// Folders being read right now.
    busy: usize,
}

struct Shared<'a> {
    line: Mutex<Line>,
    wake: Condvar,
    tree: Mutex<Builder>,
    root_failure: OnceLock<u32>,
    met: Option<Met>,
    conflicts: Mutex<HashMap<u32, Option<u64>>>,
    skipped_reparse: AtomicU64,
    /// What the folders' own lists take, and the smallest piece of this drive a file can take.
    lists: AtomicU64,
    cluster: u64,
    shape: &'static Shape,
    progress: &'a Progress,
    how: &'a How,
    /// `how.known`, as the names to look for in each folder that can't be listed. The folder is in small letters.
    known: &'a Known,
    top: Top,
}

/// Folders to read though the one they're in can't be listed, by that one's path in small letters.
pub(super) type Known = HashMap<String, Vec<Vec<u16>>>;

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One folder is being read. If the thread reading it dies, the others must still be able to finish.
struct Busy<'a, 'b>(&'a Shared<'b>, Vec<Job>);

impl Drop for Busy<'_, '_> {
    fn drop(&mut self) {
        let mut line = lock(&self.0.line);
        let more = self.1.len();
        line.jobs.append(&mut self.1);
        line.busy -= 1;
        let over = line.jobs.is_empty() && line.busy == 0;
        drop(line);
        match more {
            0 if !over => {}
            1 => self.0.wake.notify_one(),
            _ => self.0.wake.notify_all(),
        }
    }
}

fn work(shared: &Shared) {
    if shared.how.quiet {
        behind(shared.how.spare);
    }
    // u64s, because Windows wants the block lined up on 8 bytes.
    let mut block = vec![0u64; READ / 8];
    loop {
        let job = {
            let mut line = lock(&shared.line);
            loop {
                if let Some(job) = line.jobs.pop() {
                    line.busy += 1;
                    break job;
                }
                if line.busy == 0 {
                    return;
                }
                line = shared.wake.wait(line).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let mut busy = Busy(shared, vec![]);
        if !shared.progress.stop.load(Relaxed) {
            busy.1 = read(shared, job, &mut block);
        }
    }
}

pub(super) struct Sub {
    pub id: u64,
    pub name: Vec<u16>,
    pub made: u32,
    pub touched: u32,
}

struct BigFile {
    name: Vec<u16>,
    bytes: u64,
    file: Option<u32>,
    id: u64,
    kind: u32,
    touched: u32,
}

/// A folder's path with the name of something in it added.
pub(super) fn joined(folder: &[u16], name: &[u16]) -> Vec<u16> {
    let slash = (folder.last() != Some(&(b'\\' as u16))).then_some(b'\\' as u16);
    folder.iter().copied().chain(slash).chain(name.iter().copied()).collect()
}

/// A hard link can retain yesterday's size in its directory entry. Ask only for metadata, never
/// recall offline content, and discard the answer if the name now points at another file.
fn current_allocation(path: &[u16], id: u64, kind: u32, cluster: u64) -> Option<u64> {
    current(path, id, kind, cluster).map(|(bytes, _)| bytes)
}

/// The same, with when the file was last changed. One that's kept inside the file table takes nothing of its own.
pub(super) fn current(path: &[u16], id: u64, kind: u32, cluster: u64) -> Option<(u64, u32)> {
    if kind & (REPARSE | FILE_ATTRIBUTE_OFFLINE.0) != 0 {
        return None;
    }
    let handle = open(path, 0, FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).ok()?;
    let mut identity = FILE_ID_INFO::default();
    let mut facts = FILE_STANDARD_INFO::default();
    let mut dates = FILE_BASIC_INFO::default();
    // SAFETY: the handle stays open and each output buffer matches its information class and size.
    unsafe {
        GetFileInformationByHandleEx(handle.0, FileIdInfo, (&raw mut identity).cast(), size_of::<FILE_ID_INFO>() as u32).ok()?;
        if u128::from_le_bytes(identity.FileId.Identifier) != u128::from(id) {
            return None;
        }
        GetFileInformationByHandleEx(handle.0, FileStandardInfo, (&raw mut facts).cast(), size_of::<FILE_STANDARD_INFO>() as u32).ok()?;
        GetFileInformationByHandleEx(handle.0, FileBasicInfo, (&raw mut dates).cast(), size_of::<FILE_BASIC_INFO>() as u32).ok()?;
    }
    let bytes = u64::try_from(facts.AllocationSize).ok()?;
    Some((if bytes < cluster { 0 } else { bytes }, seconds(dates.LastWriteTime as u64)))
}

/// What a file really takes, where its folder's list doesn't say so. The list is wrong in two ways:
/// - A file of a few hundred bytes is kept inside the file table and takes no space of its own, yet it's listed with
///   some. The file table is counted by itself, so that would be twice.
/// - A file Windows has squeezed its own way (`compact /exe`) is listed as taking nothing. Only such a file, or an empty
///   sparse one, has a length and no space, so few are asked about.
fn really(path: &[u16], entry: &Entry, cluster: u64) -> u64 {
    const SPARSE: u32 = 0x200;
    /// Kept somewhere else, and fetched when it's read or opened.
    const ELSEWHERE: u32 = 0x40_0000 | 0x4_0000;
    match entry.bytes {
        0 if entry.len > 0 && entry.kind & (SPARSE | ELSEWHERE) == 0 => current_allocation(&joined(path, entry.name), entry.id, entry.kind, cluster).unwrap_or(0),
        n if n < cluster => 0,
        n => n,
    }
}

/// How much space a folder's own list of names takes, which no file in it accounts for. A short one is kept in the file
/// table and takes none. And when the folder last changed, which the list it's in can be a while behind with.
fn of_itself(folder: &Folder) -> (u64, Option<u32>) {
    let (mut facts, mut dates) = (FILE_STANDARD_INFO::default(), FILE_BASIC_INFO::default());
    // SAFETY: the folder is open and each buffer matches its information class.
    unsafe {
        let size = GetFileInformationByHandleEx(folder.0, FileStandardInfo, (&raw mut facts).cast(), size_of::<FILE_STANDARD_INFO>() as u32);
        let when = GetFileInformationByHandleEx(folder.0, FileBasicInfo, (&raw mut dates).cast(), size_of::<FILE_BASIC_INFO>() as u32);
        (size.map_or(0, |()| u64::try_from(facts.AllocationSize).unwrap_or(0)), when.ok().map(|()| seconds(dates.LastWriteTime as u64)))
    }
}

/// What listing one folder gave.
pub(super) struct Looked {
    /// The folders in it.
    pub subs: Vec<Sub>,
    /// The space its own list takes.
    pub own: u64,
    /// When it last changed, by its own word.
    pub touched: Option<u32>,
    /// Whether that was all of it, or Windows' own number for why not.
    pub done: Result<(), u32>,
}

/// Lists one folder. `file` gets each file as it comes, with what it really takes. A link to somewhere else isn't followed
/// or counted, only added to `skipped`. When Windows won't list it, the folders in it that are known another way are
/// given all the same, with the error, because nothing says those are all of it.
pub(super) fn look(path: &[u16], shape: &Shape, block: &mut [u64], known: &Known, cluster: u64, skipped: &AtomicU64, stop: &mut dyn FnMut() -> bool, file: &mut dyn FnMut(Entry)) -> Looked {
    let (mut subs, mut own, mut touched): (Vec<Sub>, u64, Option<u32>) = (vec![], 0, None);
    let done = open_folder(path).and_then(|folder| {
        (own, touched) = of_itself(&folder);
        list(&folder, shape, block, stop, &mut |mut entry| {
            if leads_away(entry.kind, entry.tag) {
                skipped.fetch_add(1, Relaxed);
            } else if entry.kind & FOLDER != 0 {
                subs.push(Sub { id: entry.id, name: entry.name.to_vec(), made: entry.made, touched: entry.touched });
            } else {
                entry.bytes = really(path, &entry, cluster);
                file(entry);
            }
        })
    });
    if done.is_err()
        && subs.is_empty()
        && let Some(names) = known.get(&String::from_utf16_lossy(path).to_lowercase())
    {
        for name in names {
            let Some((there, facts)) = known_folder(&joined(path, name)) else { continue };
            if facts.FileAttributes & REPARSE != 0 {
                skipped.fetch_add(1, Relaxed);
                continue;
            }
            subs.push(Sub { id: number_of(&there).unwrap_or(0), name: name.clone(), made: seconds(facts.CreationTime as u64), touched: seconds(facts.LastWriteTime as u64) });
        }
    }
    Looked { subs, own, touched, done }
}

/// The name of everything in a folder, by its number. None when it can't be listed.
pub(super) fn numbers(path: &[u16]) -> Option<HashMap<u64, Vec<u16>>> {
    let mut names = HashMap::new();
    list(&open_folder(path).ok()?, &NUMBERED, &mut vec![0; READ / 8], &mut || false, &mut |entry| drop(names.insert(entry.id, entry.name.to_vec()))).ok()?;
    Some(names)
}

fn identity_of(there: &Folder) -> Option<FILE_ID_INFO> {
    let mut identity = FILE_ID_INFO::default();
    // SAFETY: the folder is open and the buffer matches the information class.
    unsafe { GetFileInformationByHandleEx(there.0, FileIdInfo, (&raw mut identity).cast(), size_of::<FILE_ID_INFO>() as u32) }.ok()?;
    Some(identity)
}

/// To ask about it, whatever it is. Never what it points at or what's kept online.
pub(super) fn open_itself(path: &[u16]) -> Result<Folder, u32> {
    open(path, 0, FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_BACKUP_SEMANTICS)
}

/// Whether the file at `path` is there and is the one with this number. One Windows won't open counts as there.
pub(super) fn is_it(path: &[u16], id: u64) -> bool {
    match open_itself(path) {
        Ok(there) => number_of(&there).is_none_or(|now| now == id),
        Err(why) => !matches!(why, 2 | 3),
    }
}

/// Whether the file at `path` has no other name. None when Windows won't say.
pub(super) fn one_name(path: &[u16]) -> Option<bool> {
    let there = open_itself(path).ok()?;
    let mut facts = FILE_STANDARD_INFO::default();
    // SAFETY: the file is open and the buffer matches the information class.
    unsafe { GetFileInformationByHandleEx(there.0, FileStandardInfo, (&raw mut facts).cast(), size_of::<FILE_STANDARD_INFO>() as u32) }.ok()?;
    Some(facts.NumberOfLinks < 2)
}

pub(super) fn number_of(there: &Folder) -> Option<u64> {
    u64::try_from(u128::from_le_bytes(identity_of(there)?.FileId.Identifier)).ok()
}

/// Reads one folder into the tree, and gives back the folders inside it, still to read.
fn read(shared: &Shared, job: Job, block: &mut [u64]) -> Vec<Job> {
    let mut path = job.under.to_vec();
    if !job.name.is_empty() {
        if path.last() != Some(&(b'\\' as u16)) {
            path.push(b'\\' as u16);
        }
        path.extend_from_slice(&job.name);
    }
    let (mut big, mut again): (Vec<BigFile>, Vec<Again>) = (vec![], vec![]);
    let (mut bytes, mut files) = (0u64, 0u32);
    let (mut conflicts, mut top) = (Vec::new(), Vec::new());
    let Looked { mut subs, own, touched, done } = look(&path, shared.shape, block, shared.known, shared.cluster, &shared.skipped_reparse, &mut || shared.progress.stop.load(Relaxed), &mut |entry| {
        if shared.top.fits(entry.bytes) {
            if top.len() == 64 { shared.top.add(std::mem::take(&mut top)); }
            top.push(big::Met { path: joined(&path, entry.name), bytes: entry.bytes, touched: entry.touched, id: shared.met.as_ref().map(|_| entry.id), kind: entry.kind });
        }
        let file = shared.met.as_ref().and_then(|_| place_in_table(entry.id));
        // Keep allocations which cannot fit in the small-file bookkeeping as explicit records.
        if entry.bytes >= shared.how.big.min(u64::from(u32::MAX)) {
            return big.push(BigFile { name: entry.name.to_vec(), bytes: entry.bytes, file, id: entry.id, kind: entry.kind, touched: entry.touched });
        }
        match (&shared.met, file) {
            (Some(met), Some(file)) if met.claim(file, job.node, entry.bytes as u32).is_some() => {
                if met.first_bytes(file) != entry.bytes {
                    conflicts.push((file, entry.id, entry.kind, entry.name.to_vec()));
                }
                again.push(Again { file, node: job.node, bytes: entry.bytes });
            }
            _ => (bytes, files) = (bytes + entry.bytes, files + 1),
        }
    });
    if job.node == 0 && let Err(code) = done && (subs.is_empty() || code != ERROR_ACCESS_DENIED.0) {
        let _ = shared.root_failure.set(code);
        return vec![];
    }
    shared.top.add(top);
    bytes += own;
    shared.lists.fetch_add(own, Relaxed);
    subs.sort_unstable_by_key(|sub| sub.id);
    shared.progress.files.fetch_add(files as u64 + big.len() as u64, Relaxed);
    shared.progress.bytes.fetch_add(bytes + big.iter().map(|b| b.bytes).sum::<u64>(), Relaxed);
    shared.progress.folders.fetch_add(1, Relaxed);
    let at = {
        let mut tree = lock(&shared.tree);
        match done {
            Err(why) if why == ERROR_ACCESS_DENIED.0 => tree.refused(job.node),
            Err(_) => tree.unread(job.node),
            Ok(()) => {}
        }
        let at = tree.fill(job.node, subs.iter().map(|s| (&s.name[..], s.made, s.touched)), big.iter().map(|b| (&b.name[..], b.bytes, b.touched)), bytes, files);
        touched.into_iter().for_each(|when| tree.changed(job.node, when));
        // A big file has a record of its own, so that's where it's counted. Its number is known only now.
        for (node, one) in (at.end..).zip(&big) {
            if let (Some(met), Some(file)) = (&shared.met, one.file)
                && let Some(first) = met.claim(file, node, u32::MAX)
            {
                // MAX marks a separate record. Its full allocation is in the tree, even above 4 GiB.
                let bytes = met.first_bytes(file);
                let original = if bytes == u64::from(u32::MAX) { tree.file_bytes(first) } else { bytes };
                if original != one.bytes {
                    conflicts.push((file, one.id, one.kind, one.name.clone()));
                }
                tree.link(node);
                again.push(Again { file, node, bytes: one.bytes });
            }
        }
        tree.again(&mut again);
        at
    };
    // Never hold the tree lock over a Windows call. Keep a successful read if another alias is inaccessible.
    for (file, id, kind, name) in conflicts {
        let bytes = current_allocation(&joined(&path, &name), id, kind, shared.cluster);
        let mut found = lock(&shared.conflicts);
        let known = found.entry(file).or_default();
        if known.is_none() {
            *known = bytes;
        }
    }
    if subs.is_empty() {
        return vec![];
    }
    let under: Arc<[u16]> = path.into();
    // The last one put on is the first one taken, so the lowest file number goes on last.
    at.zip(subs).rev().map(|(node, sub)| Job { node, under: under.clone(), name: sub.name.into() }).collect()
}

/// The drive's letter, if the path is on a lettered drive.
fn letter(root: &str) -> Option<char> {
    let root = root.strip_prefix(r"\\?\").unwrap_or(root);
    let mut letters = root.chars();
    letters.next().filter(|l| l.is_ascii_alphabetic() && letters.next() == Some(':')).map(|l| l.to_ascii_uppercase())
}

/// Is it a hard disk, where moving to another place on it takes time? None when Windows won't say.
pub fn hard_disk(root: &str) -> Option<bool> {
    // Asking what kind of drive it is needs no rights to it at all.
    let drive: Vec<u16> = format!(r"\\.\{}:", letter(root)?).encode_utf16().collect();
    let drive = open(&drive, 0, FILE_FLAGS_AND_ATTRIBUTES(0)).ok()?;
    // "Does moving cost time", asked the standard way. Then the answer's version, its size, and yes or no in one byte.
    let (ask, mut answer) = ([7u32, 0, 0], [0u32; 3]);
    let mut got = 0;
    // SAFETY: the drive is open, and both are 12 bytes of plain numbers that live through the call.
    unsafe { DeviceIoControl(drive.0, 0x002D_1400, Some(ask.as_ptr().cast()), 12, Some(answer.as_mut_ptr().cast()), 12, Some(&mut got), None) }.ok()?;
    (got >= 9).then_some(answer[2] & 0xFF != 0)
}

/// The valid data length of the NTFS file table. It doesn't give its size on disk.
/// None on a drive that isn't NTFS.
pub fn file_table(root: &str) -> Option<u64> {
    // Asked of the drive's top folder, which anyone may open. Asked of the drive itself, it needs an administrator.
    let path = if is_volume_root(root) { long(root)? } else { long(&format!("{}:", letter(root)?))? };
    let (facts, got) = volume_facts(&path)?;
    mft_valid_bytes(&facts, got)
}

/// NTFS_VOLUME_DATA_BUFFER, as numbers, and how much of it came. The sixth holds the size of a sector and of a cluster,
/// and the eighth is MftValidDataLength.
fn volume_facts(path: &[u16]) -> Option<([u64; 12], u32)> {
    let there = open_folder(path).ok()?;
    let (mut facts, mut got) = ([0u64; 12], 0);
    // SAFETY: the folder is open, and `facts` is 96 bytes of plain numbers that live through the call.
    unsafe { DeviceIoControl(there.0, 0x0009_0064, None, 0, Some(facts.as_mut_ptr().cast()), 96, Some(&mut got), None) }.ok()?;
    Some((facts, got))
}

/// The smallest piece of this drive a file can take. 1 where Windows won't say, or it isn't NTFS, and then nothing is
/// taken to be inside the file table.
pub(super) fn cluster(path: &[u16]) -> u64 {
    volume_facts(path).filter(|(_, got)| *got == 96).map_or(1, |(facts, _)| (facts[5] >> 32).max(1))
}

/// About how much Windows keeps for the whole drive, as far as an ordinary account may ask (`Own` says why "about").
pub(super) fn windows_own(volume: &str) -> Own {
    Own { table: file_table(volume).unwrap_or(0), journal: long(volume).and_then(|path| Drive::open(&path)?.held()).unwrap_or(0) }
}

fn mft_valid_bytes(facts: &[u64; 12], got: u32) -> Option<u64> {
    (got == 96 && (facts[7] as i64) >= 0).then_some(facts[7])
}

/// The path the way Windows takes one longer than 260 letters.
fn long(root: &str) -> Option<Vec<u16>> {
    if root.starts_with(r"\\?\") {
        return Some(root.encode_utf16().collect());
    }
    let bare = root.trim_end_matches('\\');
    // `\\?\C:` would be the drive itself, so a drive keeps its slash.
    if bare.len() == 2 && letter(bare).is_some() {
        return Some(format!(r"\\?\{bare}\").encode_utf16().collect());
    }
    let whole = std::path::absolute(bare).ok()?;
    let whole = whole.to_str()?.trim_end_matches('\\');
    let text = match whole.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}"),
        None => format!(r"\\?\{whole}"),
    };
    Some(text.encode_utf16().collect())
}

/// A drive letter can point to a subfolder (SUBST) or a network share. Only a resolved
/// volume GUID with nothing beneath it identifies a whole local volume.
fn is_volume_root(path: &str) -> bool {
    path.strip_prefix(r"\\?\Volume{").and_then(|p| p.strip_suffix(r"}\")).is_some_and(|id| id.len() == 36 && !id.contains('\\'))
}

pub(super) fn drive_root(root: &str) -> bool {
    matches!(root.trim_end_matches('\\').as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

pub(super) fn volume_root(path: &[u16]) -> Option<String> {
    let folder = open_folder(path).ok()?;
    let mut name = [0u16; 50];
    // SAFETY: the folder is open and Windows receives the size of the writable name buffer.
    let count = unsafe { GetFinalPathNameByHandleW(folder.0, &mut name, VOLUME_NAME_GUID) } as usize;
    let root = String::from_utf16_lossy(name.get(..count)?);
    is_volume_root(&root).then_some(root)
}

/// The folders known by name, by the folder each is in, written the way the walk writes a path.
fn known_under(root: &str, path: &[u16], volume: Option<&str>, folders: &[String]) -> Known {
    let (mut known, mut seen) = (Known::new(), HashSet::new());
    for folder in folders {
        let Some(mut wide) = long(folder) else { continue };
        if let Some(volume) = volume {
            if letter(folder) != letter(root) || wide.get(path.len() - 1) != Some(&(b'\\' as u16)) {
                continue;
            }
            wide = volume.encode_utf16().chain(wide[path.len()..].iter().copied()).collect();
        }
        let whole = String::from_utf16_lossy(&wide);
        if let Some((inside, name)) = whole.rsplit_once('\\')
            && !matches!(name, "" | "." | "..")
            && seen.insert(whole.to_lowercase())
        {
            known.entry(inside.to_lowercase()).or_default().push(name.encode_utf16().collect());
        }
    }
    known
}

/// What's being read, found once and kept to, whatever happens to its letter in the meantime.
pub struct Place {
    /// The path it's read by.
    pub(super) path: Vec<u16>,
    /// The drive's own name, when it's a whole one.
    pub(super) volume: Option<String>,
    /// The folders known by name.
    pub(super) known: Known,
    /// Which drive and folder it is. Another drive with the same letter has another number. 0 when Windows won't say.
    pub id: u64,
}

impl Place {
    pub fn of(root: &str, known: &[String]) -> Option<Place> {
        let path = long(root)?;
        // A folder selected from an old snapshot may now be below a junction.
        // Inspect only the starting path here. Walked descendants are checked at open.
        if !drive_root(root) {
            let folder = std::path::Path::new(root);
            for ancestor in folder.ancestors().filter(|p| p.file_name().is_some()) {
                let Some(wide) = ancestor.to_str().and_then(long) else { return None };
                if let Ok(handle) = open_itself(&wide) && is_link(&handle) != Some(false) { return None; }
            }
        }
        let volume = if !cfg!(test) && !crate::only_looking() && drive_root(root) { volume_root(&path) } else { None };
        let known = known_under(root, &path, volume.as_deref(), known);
        // Pin directory reads and the later space query to this volume even if the letter changes.
        let path: Vec<u16> = volume.as_ref().map_or(path, |v| v.encode_utf16().collect());
        let there = open(&path, FILE_READ_ATTRIBUTES.0, FILE_FLAG_BACKUP_SEMANTICS).ok().and_then(|top| identity_of(&top));
        let id = there.map_or(0, |is| sum(&[&is.VolumeSerialNumber.to_le_bytes()[..], &is.FileId.Identifier, volume.as_deref().unwrap_or_default().as_bytes()].concat()));
        Some(Place { path, volume, known, id })
    }

    /// Whether `root` still leads to it.
    pub fn is_still(&self, root: &str) -> bool {
        Place::of(root, &[]).is_some_and(|now| now.id == self.id)
    }
}

/// Adds up everything under `root`. `tick` is called a few times a second while it runs, on this thread.
pub fn walk(root: &str, how: &How, progress: &Progress, tick: &mut dyn FnMut()) -> Result<Walked, Fail> {
    walk_at(&Place::of(root, &how.known).ok_or(Fail::NotThere)?, root, how, progress, tick)
}

/// The same, for a place that was found before. `root` is only what it's called. `tick` is called once before anything is
/// read, and can stop it there.
pub fn walk_at(place: &Place, root: &str, how: &How, progress: &Progress, tick: &mut dyn FnMut()) -> Result<Walked, Fail> {
    let Place { path, volume, known, .. } = place;
    let live = !cfg!(test) && !crate::only_looking();
    let folder = open_folder(path)
        // One that can't be listed is still walked when folders in it are known by name. Windows may not let it be
        // opened at all, so the first of those stands in for it, to ask what kind of drive this is.
        .or_else(|code| {
            let inside = known.get(&String::from_utf16_lossy(path).to_lowercase()).filter(|_| code == 5).ok_or(code)?;
            inside.iter().find_map(|name| {
                let (folder, facts) = known_folder(&joined(path, name))?;
                (facts.FileAttributes & REPARSE == 0).then_some(folder)
            }).ok_or(code)
        })
        .map_err(|code| if matches!(code, 2 | 3 | 15 | 21 | 53 | 67 | 123 | 267) { Fail::NotThere } else { Fail::Unreadable(code) })?;
    let mut kind = [0u16; 16];
    // SAFETY: the folder is open, and `kind` is ours for Windows to write the drive's kind in.
    let ntfs = unsafe { GetVolumeInformationByHandleW(folder.0, None, None, None, None, Some(&mut kind)) }.is_ok() && String::from_utf16_lossy(&kind).trim_end_matches('\0') == "NTFS";
    // One reply tells us if the information class is supported. Leave the rest of the directory to the walk's own handle.
    let mut block = vec![0u64; READ / 8];
    let numbered = !matches!(list_block(&folder, FileIdExtdDirectoryRestartInfo, &mut block), Err(1 | 50 | 87 | 124));
    drop((folder, block));
    let hard_disk = if !live { None } else if volume.is_some() { hard_disk(root) } else { hard_disk(&String::from_utf16_lossy(path)) };
    let threads = how.threads.unwrap_or(match hard_disk {
        Some(true) => 24,
        _ => (std::thread::available_parallelism().map_or(8, |n| n.get()) / 2).clamp(4, 16),
    });
    let called = how.called.as_deref().unwrap_or(root);
    let shared = Shared {
        line: Mutex::new(Line { jobs: vec![Job { node: 0, under: path[..].into(), name: Box::new([]) }], busy: 0 }),
        wake: Condvar::new(),
        tree: Mutex::new(Builder::new(called)),
        root_failure: OnceLock::new(),
        met: (ntfs && numbered).then(Met::new),
        conflicts: Mutex::new(HashMap::new()),
        skipped_reparse: AtomicU64::new(0),
        lists: AtomicU64::new(0),
        cluster: cluster(path),
        shape: if numbered { &NUMBERED } else { &PLAIN },
        progress,
        how,
        known,
        top: Top::default(),
    };
    tick();
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| work(&shared));
        }
        loop {
            let line = lock(&shared.line);
            let (line, _) = shared.wake.wait_timeout_while(line, TELL, |line| !(line.jobs.is_empty() && line.busy == 0)).unwrap_or_else(PoisonError::into_inner);
            if line.jobs.is_empty() && line.busy == 0 {
                break;
            }
            drop(line);
            tick();
        }
        // Any that are still waiting for more go home.
        shared.wake.notify_all();
    });
    if progress.stop.load(Relaxed) {
        return Err(Fail::Stopped);
    }
    if let Some(code) = shared.root_failure.get() { return Err(Fail::Unreadable(*code)); }
    let skipped_reparse = shared.skipped_reparse.into_inner();
    let lists = shared.lists.into_inner();
    let Shared { tree, met, conflicts, top, .. } = shared;
    let conflicts = conflicts.into_inner().unwrap_or_else(PoisonError::into_inner);
    let link_conflicts = conflicts.len();
    let link_unverified = conflicts.values().filter(|size| size.is_none()).count();
    let (tree, several) = tree.into_inner().unwrap_or_else(PoisonError::into_inner).finish_with_sizes(|file| {
        let verified = conflicts.get(&file).copied().flatten();
        met.as_ref().map_or((u32::MAX, None, None), |met| (met.first_met(file), Some(met.first_bytes(file)), verified))
    });
    let big = biggest(top, called, place, how.big, &several);
    Ok(Walked { tree, threads, hard_disk, links_once: met.is_some(), link_conflicts, link_unverified, skipped_reparse, lists, big, several, volume: volume.clone() })
}

/// The biggest files, by the names they're counted under.
fn biggest(top: Top, called: &str, place: &Place, big: u64, several: &[u32]) -> big::Biggest {
    let (met, floor) = top.done();
    let path = &place.path[..];
    let mut names = Drive::open(path).map(|drive| Names::new(drive, place, big));
    let files = met.into_iter().filter_map(|mut one| {
        // Only a file met under several names is asked about, which is one call to Windows for each of a few.
        if one.id.and_then(place_in_table).is_some_and(|file| several.binary_search(&file).is_ok())
            && let Some(names) = &mut names
            && let Some(counted) = names.counted(&one.path, one.id.unwrap_or(0), one.kind)
        {
            one.path = joined(path, &counted.at);
            (one.bytes, one.touched) = counted.now.unwrap_or((one.bytes, one.touched));
        }
        let at = one.path.strip_prefix(path)?;
        Some(big::File { path: shown(called, at), bytes: one.bytes, touched: one.touched })
    });
    let mut list = big::Biggest { files: files.collect(), floor, when: 0 };
    list.tidy();
    list
}

/// A path under the top folder, the way the tree writes it.
pub(super) fn shown(called: &str, at: &[u16]) -> String {
    format!("{}\\{}", called.trim_end_matches('\\'), super::tree::wide_name(at).trim_start_matches('\\'))
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::saved::tests::scratch;
    use super::*;
    use std::path::{Path, PathBuf};
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW};
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::CreateDirectoryW;
    use windows::core::{HSTRING, w};

    type Seen = Vec<(String, u32, u64, u32, u64, u32, u32)>;

    /// Writes one entry the way Windows would, and gives back where the next one goes.
    fn put(block: &mut [u64], shape: &Shape, at: usize, name: &str, id: u64, last: bool) -> usize {
        let mut bytes: Vec<u8> = block.iter().flat_map(|w| w.to_le_bytes()).collect();
        let name: Vec<u16> = name.encode_utf16().collect();
        let next = if last { 0 } else { (shape.name + name.len() * 2).div_ceil(8) * 8 };
        let mut write = |to: usize, what: &[u8]| bytes[at + to..at + to + what.len()].copy_from_slice(what);
        write(0, &(next as u32).to_le_bytes());
        // 10 and 20 seconds into 1970.
        write(shape.made, &(116_444_736_000_000_000u64 + 100_000_000).to_le_bytes());
        write(shape.touched, &(116_444_736_000_000_000u64 + 200_000_000).to_le_bytes());
        write(shape.len, &4000u64.to_le_bytes());
        write(shape.bytes, &4096u64.to_le_bytes());
        write(shape.kind, &0x20u32.to_le_bytes());
        write(shape.name_len, &((name.len() * 2) as u32).to_le_bytes());
        write(shape.tag, &7u32.to_le_bytes());
        if let Some(to) = shape.id {
            write(to, &id.to_le_bytes());
        }
        for (i, letter) in name.iter().enumerate() {
            write(shape.name + i * 2, &letter.to_le_bytes());
        }
        for (i, eight) in bytes.chunks(8).enumerate() {
            block[i] = u64::from_le_bytes(eight.try_into().unwrap());
        }
        at + next
    }

    fn seen(block: &[u64], shape: &Shape) -> Seen {
        let mut seen = Seen::new();
        entries(block, shape, &mut |e| seen.push((String::from_utf16_lossy(e.name), e.kind, e.bytes, e.tag, e.id, e.made, e.touched)));
        seen
    }

    #[test]
    fn entries_are_read_in_both_shapes_and_never_past_the_block() {
        for shape in [&NUMBERED, &PLAIN] {
            let mut block = vec![0u64; 64];
            let at = put(&mut block, shape, 0, ".", 1, false);
            let at = put(&mut block, shape, at, "..", 2, false);
            let at = put(&mut block, shape, at, "\u{e9}t\u{e9}.txt", 0xABCD_0000_0000_0042, false);
            put(&mut block, shape, at, "b", 7, true);
            let id = |id: u64| if shape.id.is_some() { id } else { 0 };
            assert_eq!(seen(&block, shape), [("\u{e9}t\u{e9}.txt".to_string(), 0x20, 4096, 7, id(0xABCD_0000_0000_0042), 10, 20), ("b".to_string(), 0x20, 4096, 7, id(7), 10, 20)]);
        }
        let change = |block: &mut Vec<u64>, at: usize, to: u32| {
            let mut bytes: Vec<u8> = block.iter().flat_map(|w| w.to_le_bytes()).collect();
            bytes[at..at + 4].copy_from_slice(&to.to_le_bytes());
            *block = bytes.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
        };
        // A name longer than the block.
        let mut block = vec![0u64; 16];
        put(&mut block, &PLAIN, 0, "x", 0, true);
        change(&mut block, PLAIN.name_len, u32::MAX);
        assert!(seen(&block, &PLAIN).is_empty());
        // The next entry outside the block, then not lined up.
        for next in [10_000, 12] {
            let mut block = vec![0u64; 16];
            put(&mut block, &PLAIN, 0, "x", 0, true);
            change(&mut block, 0, next);
            assert_eq!(seen(&block, &PLAIN).len(), 1);
        }
        // A block too small for even one.
        assert!(seen(&[0u64; 2], &NUMBERED).is_empty());
        assert_eq!([0, 116_444_736_000_000_000, u64::MAX / 2].map(seconds), [0, 0, u32::MAX]);
    }

    #[test]
    fn files_are_marked_once_and_paths_are_made_long() {
        let met = Met::new();
        assert_eq!([met.claim(5, 0, 100), met.claim(5, 9, 40), met.claim(4_000_000_000, 3, 0), met.claim(4_000_000_000, 3, 0)], [None, Some(0), None, Some(3)]);
        assert_eq!((met.first_met(5), met.first_met(6)), (0, u32::MAX));
        assert_eq!(met.first_bytes(5), 100);
        let text = |root: &str| String::from_utf16_lossy(&long(root).unwrap());
        assert_eq!([r"C:\", "c:", r"C:\Samples\Project\", r"\\server\share\x", r"\\?\D:\y"].map(text), [r"\\?\C:\", r"\\?\c:\", r"\\?\C:\Samples\Project", r"\\?\UNC\server\share\x", r"\\?\D:\y"]);
        assert_eq!([r"C:\x", r"\\?\d:\", r"\\server\share", "x"].map(letter), [Some('C'), Some('D'), None, None]);
    }

    #[test]
    fn mft_reports_valid_length_only_from_a_complete_reply() {
        let mut facts = [0; 12];
        facts[7] = 12_345;
        facts[8] = 67_890;
        assert_eq!(mft_valid_bytes(&facts, 96), Some(12_345));
        assert_eq!(mft_valid_bytes(&facts, 64), None);
        facts[7] = u64::MAX;
        assert_eq!(mft_valid_bytes(&facts, 96), None);
    }

    /// Makes a folder nobody is let into. Its owner can still remove it.
    fn locked(folder: &Path) {
        // "D:P" is a list of who's let in with nobody on it, and nothing passed down from the folder above.
        made_with(folder, "D:P");
    }

    /// Makes a folder with its own list of who's let in, written the way Windows writes one.
    fn made_with(folder: &Path, rule: &str) {
        let mut lock = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the rule ends in a zero, and `lock` is where Windows writes what it made.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(rule), SDDL_REVISION_1, &mut lock, None) }.unwrap();
        let security = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: lock.0, bInheritHandle: false.into() };
        // SAFETY: the name ends in a zero, and `security` and the lock it points at live through the call.
        unsafe { CreateDirectoryW(&HSTRING::from(folder.as_os_str()), Some(&security)) }.unwrap();
        // SAFETY: Windows made `lock` with its own memory, and this is how it's given back.
        let _ = unsafe { LocalFree(Some(HLOCAL(lock.0))) };
    }

    /// Lets everyone into a folder again, and into everything in it. Windows passes the new list down by itself.
    fn let_in(folder: &Path) {
        let mut rule = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the rule is fixed text, and `rule` is where Windows writes what it made.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;OICI;FA;;;WD)"), SDDL_REVISION_1, &mut rule, None) }.is_err() {
            return;
        }
        let (mut there, mut list, mut usual) = (false.into(), std::ptr::null_mut(), false.into());
        // SAFETY: `rule` was just made, and the three are ours for Windows to write. `list` points into `rule`.
        let _ = unsafe { GetSecurityDescriptorDacl(rule, &mut there, &mut list, &mut usual) };
        // SAFETY: the name ends in a zero, and `list` lives until `rule` is given back on the next line.
        let _ = unsafe { SetNamedSecurityInfoW(&HSTRING::from(folder.as_os_str()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, None, None, Some(list), None) };
        // SAFETY: Windows made `rule` with its own memory, and this is how it's given back.
        let _ = unsafe { LocalFree(Some(HLOCAL(rule.0))) };
    }

    /// A file that says it's `len` long and takes almost nothing on disk.
    fn sparse(file: &Path, len: u64) {
        use std::os::windows::io::AsRawHandle;
        let made = std::fs::File::create(file).unwrap();
        let mut got = 0;
        // SAFETY: the file is open, and "make it sparse" takes nothing in and gives nothing back.
        unsafe { DeviceIoControl(HANDLE(made.as_raw_handle()), 0x0009_00C4, None, 0, None, 0, Some(&mut got), None) }.unwrap();
        made.set_len(len).unwrap();
    }

    pub struct Made {
        pub root: PathBuf,
        pub locked: PathBuf,
    }

    impl Made {
        /// A folder like the one Windows keeps Store apps in: nobody may list it, and anyone may read what's in it.
        /// In it: `app` with 12,288 bytes in two files, and `other` with one file.
        pub fn store(&self) -> PathBuf {
            let store = self.root.join("store");
            // Listing it (1) and waiting on it (0x100000), which every plain opening asks for, are refused to everyone
            // on this folder alone. Everything else is allowed, here and below.
            made_with(&store, "D:P(D;;0x100001;;;WD)(A;OICI;FA;;;WD)");
            std::fs::create_dir_all(store.join("app\\sub")).unwrap();
            std::fs::create_dir_all(store.join("other")).unwrap();
            std::fs::write(store.join("app\\f"), vec![1; 8192]).unwrap();
            std::fs::write(store.join("app\\sub\\g"), vec![1; 4096]).unwrap();
            std::fs::write(store.join("other\\h"), vec![1; 4096]).unwrap();
            store
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            // The locked ones are let into again first, or nothing could look inside them to remove them. Their owner
            // may always change who's let in.
            for locked in [&self.locked, &self.root.join("store")] {
                let_in(locked);
            }
            let _ = std::fs::remove_dir_all(PathBuf::from(format!(r"\\?\{}", self.root.display())));
            // A test that leaves anything behind fails.
            if !std::thread::panicking() {
                assert!(!self.root.exists(), "{} is still there", self.root.display());
            }
        }
    }

    /// A small tree with one of everything that goes wrong: a file with three names, a file that's nearly empty on
    /// disk, a folder nobody may read, a path too long for old programs, and a link to another folder.
    pub fn made(name: &str) -> Made {
        let root = scratch(name);
        let at = |path: &str| root.join(path);
        for folder in ["a\\deep", "links\\one", "links\\two", "empty"] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        std::fs::write(at("a\\deep\\x"), vec![1; 8192]).unwrap();
        std::fs::write(at("a\\mid"), vec![1; 65536]).unwrap();
        std::fs::write(at("top"), vec![1; 4096]).unwrap();
        // One file, three names: two in one folder, one in another.
        std::fs::write(at("links\\two\\f"), vec![1; 16384]).unwrap();
        std::fs::hard_link(at("links\\two\\f"), at("links\\two\\g")).unwrap();
        std::fs::hard_link(at("links\\two\\f"), at("links\\one\\f")).unwrap();
        // A big one with two names.
        std::fs::write(at("links\\two\\large"), vec![1; 131072]).unwrap();
        std::fs::hard_link(at("links\\two\\large"), at("links\\one\\large")).unwrap();
        sparse(&at("a\\sparse"), 64 << 20);
        // 300 letters of path, with the root's own on top.
        let far = PathBuf::from(format!(r"\\?\{}", root.display())).join("long").join("x".repeat(100)).join("y".repeat(100)).join("z".repeat(100));
        std::fs::create_dir_all(&far).unwrap();
        std::fs::write(far.join("end"), vec![1; 12288]).unwrap();
        locked(&at("locked"));
        // A link to another folder. Making one needs no rights. What it points at must not be counted twice.
        let _ = std::process::Command::new("cmd").args(["/c", "mklink", "/j"]).arg(at("elsewhere")).arg(at("a")).output();
        assert!(at("elsewhere\\deep\\x").exists(), "the link wasn't made");
        Made { locked: at("locked"), root }
    }

    /// Every folder's size and file count, by its path under the root.
    fn sizes(root: &Path, threads: usize) -> (Vec<(String, u64, u64)>, Walked) {
        let how = How { threads: Some(threads), big: 100_000, quiet: threads == 1, ..How::default() };
        let walked = walk(root.to_str().unwrap(), &how, &Progress::default(), &mut || {}).unwrap();
        let tree = &walked.tree;
        let cut = root.to_str().unwrap().len();
        let mut all: Vec<_> = (0..tree.len() as u32).map(|i| (tree.path(i)[cut..].to_string(), tree.bytes(i), tree.files(i))).collect();
        all.sort();
        (all, walked)
    }

    #[test]
    fn stale_hard_link_sizes_follow_the_file_even_when_the_first_name_wins() {
        let root = scratch("walk-stale");
        let mut results = Vec::new();
        for (before, after) in [(4096, 65536), (65536, 4096), (4096, 4096)] {
            for big in [BIG, 1, 32768] {
                for same_folder in [false, true] {
                    let folder = root.join(results.len().to_string());
                    let first = folder.join("a");
                    let last = if same_folder { first.clone() } else { folder.join("z") };
                    std::fs::create_dir_all(&first).unwrap();
                    std::fs::create_dir_all(&last).unwrap();
                    std::fs::write(first.join("a"), vec![1; before]).unwrap();
                    std::fs::hard_link(first.join("a"), last.join("z")).unwrap();
                    std::fs::write(last.join("z"), vec![2; after]).unwrap();
                    std::fs::write(first.join("other"), vec![3; 8192]).unwrap();
                    let how = How { threads: Some(if same_folder { 1 } else { 4 }), big, ..How::default() };
                    let walked = walk(folder.to_str().unwrap(), &how, &Progress::default(), &mut || {}).unwrap();
                    let tree = walked.tree;
                    results.push((before, after, big, same_folder, tree.bytes(0), tree.files(0), tree.linked, walked.link_conflicts, walked.link_unverified));
                }
            }
        }
        std::fs::remove_dir_all(root).unwrap();
        for (before, after, big, same_folder, bytes, files, links, conflicts, unverified) in results {
            assert_eq!(unverified, 0);
            assert!(conflicts <= usize::from(before != after));
            assert_eq!((bytes, files, links), (after as u64 + 8192, 2, 1), "{before} to {after}, big={big}, same folder={same_folder}");
        }
    }

    #[test]
    fn stale_link_metadata_ignores_a_replaced_name() {
        let root = scratch("walk-replaced");
        let file = root.join("replacement");
        std::fs::write(&file, vec![1; 4096]).unwrap();
        let size = current_allocation(&long(file.to_str().unwrap()).unwrap(), 0, 0, 4096);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(size, None);
    }

    #[test]
    fn a_made_up_tree_adds_up_the_same_on_any_number_of_threads() {
        let made = made("walk");
        let (all, walked) = sizes(&made.root, 4);
        let of = |path: &str| all.iter().find(|(p, ..)| p == path).map(|(_, bytes, files)| (*bytes, *files)).unwrap_or_else(|| panic!("{path} isn't in {all:?}"));
        assert!(walked.links_once && walked.threads == 4);
        // On disk, a file takes whole clusters, and a sparse one takes almost none of its 64 MB.
        assert_eq!(of("\\a\\deep"), (8192, 1));
        let sparse = of("\\a").0 - 8192 - 65536;
        assert!(sparse < 1 << 20, "the sparse file took {sparse}");
        assert_eq!(of("\\a").1, 3);
        // Three names, counted once, in the folder that comes first. The big one is a record of its own in each
        // folder, and only the first adds anything.
        assert_eq!((of("\\links\\one"), of("\\links\\two"), of("\\links")), ((16384 + 131072, 2), (0, 0), (16384 + 131072, 2)));
        assert_eq!((of("\\links\\one\\large"), of("\\links\\two\\large")), ((131072, 1), (0, 0)));
        assert_eq!(walked.tree.linked, 3);
        // The long path is read to its end.
        // A name of 100 letters doesn't fit in the file table, so its folder's own list takes space too.
        let lists = |part: &str| sizes(&made.root.join(part), 1).1.lists;
        let (long, top) = (lists("long"), walked.lists - lists("a") - lists("links") - lists("long"));
        assert!(long >= 4096, "{long}");
        assert_eq!(of("\\long"), (12288 + long, 1));
        // The locked folder is in the tree, empty, and counted as unread.
        assert_eq!((of("\\locked"), walked.tree.unread), ((0, 0), 1));
        assert_eq!(walked.tree.unread_paths(), [made.locked.to_str().unwrap()]);
        // The link to `a` isn't followed, so `a` is counted once.
        assert!(!all.iter().any(|(path, ..)| path.starts_with("\\elsewhere")));
        assert_eq!(of(""), (of("\\a").0 + of("\\links").0 + 12288 + long + 4096 + top, 3 + 2 + 1 + 1));
        // Whichever thread gets where first, every folder comes out the same.
        for threads in [1, 2, 16, 24] {
            assert_eq!(sizes(&made.root, threads).0, all, "on {threads} threads");
        }
    }

    /// What a folder's list, a tiny file, and a squeezed one take. Each is counted once, in one place.
    #[test]
    fn space_no_file_shows_is_counted_and_nothing_twice() {
        let root = scratch("walk-own");
        let (list, tiny) = (root.join("list"), root.join("tiny"));
        for folder in [&list, &tiny] {
            std::fs::create_dir_all(folder).unwrap();
        }
        (0..500).for_each(|i| std::fs::write(list.join(format!("an empty file with a long name, number {i:04}")), "").unwrap());
        std::fs::write(tiny.join("a"), vec![1; 300]).unwrap();
        std::fs::write(tiny.join("b"), vec![1; 5000]).unwrap();
        // 500 names of 45 letters are 45 KB, before anything Windows keeps beside each.
        let (sizes_now, walked) = sizes(&root, 2);
        let of = |sizes: &[(String, u64, u64)], path: &str| sizes.iter().find(|(p, ..)| p == path).unwrap().1;
        assert!(of(&sizes_now, "\\list") > 45_000 && walked.lists >= of(&sizes_now, "\\list"), "{sizes_now:?}");
        // The first is kept inside the file table, which is counted by itself.
        assert_eq!(of(&sizes_now, "\\tiny"), 8192);
        // Windows' own way to squeeze a program. A folder lists such a file as taking nothing.
        let squeezed = tiny.join("c");
        std::fs::write(&squeezed, vec![7; 4 << 20]).unwrap();
        let done = std::process::Command::new("compact").args(["/c", "/exe:lzx"]).arg(&squeezed).output().unwrap();
        assert!(done.status.success());
        let (sizes_now, _) = sizes(&root, 2);
        assert!((8192 + 4096..8192 + (1 << 20)).contains(&of(&sizes_now, "\\tiny")), "{sizes_now:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folders_known_by_name_are_read_where_the_one_above_cant_be_listed() {
        let made = made("walk-known");
        let store = made.store();
        let told = |known: &[&str]| How { threads: Some(3), known: known.iter().map(|k| store.join(k).to_str().unwrap().to_string()).collect(), ..How::default() };
        let walk_of = |root: &Path, how: &How| walk(root.to_str().unwrap(), how, &Progress::default(), &mut || {});
        // Told nothing, it's one more folder that can't be read.
        let plain = walk_of(&made.root, &told(&[])).unwrap().tree;
        // Told of one twice, the second time in other capitals, and of one that isn't there.
        let how = told(&["app", "APP", "gone"]);
        let tree = walk_of(&made.root, &how).unwrap().tree;
        assert_eq!((tree.bytes(0) - plain.bytes(0), tree.files(0) - plain.files(0)), (12288, 2));
        // It still counts as unread, because nothing says `app` is all of it. And `other` is in it, unseen.
        assert_eq!((plain.unread, tree.unread, tree.folders - plain.folders), (2, 2, 2));
        let app = (0..tree.len() as u32).find(|i| tree.path(*i).ends_with("\\store\\app")).unwrap();
        assert_eq!((tree.bytes(app), tree.files(app)), (12288, 2));
        // Its dates are asked of the folder itself, since no list gave them.
        assert!(tree.dates(app).0 > 1_700_000_000);
        // Asked to add up the folder itself, it reads what it was told of, and says the rest couldn't be read.
        let alone = walk_of(&store, &how).unwrap().tree;
        assert_eq!((alone.bytes(0), alone.files(0), alone.unread), (12288, 2, 1));
        assert_eq!(walk_of(&store, &told(&[])).err(), Some(Fail::Unreadable(5)));
        // Use a fixture branch without an app list to check the empty result.
        assert!(store_apps(&Hive { root: windows::Win32::System::Registry::HKEY_CURRENT_USER, under: "Software\\No such branch, for a test\\".into() }).is_empty());
    }

    #[test]
    fn volume_root_excludes_mapped_subfolders_and_shares() {
        let root = r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\";
        assert!(is_volume_root(root));
        assert!(!is_volume_root(&format!("{root}folder\\")));
        assert!(!is_volume_root(r"\\?\UNC\server\share\"));
        assert!(!is_volume_root(r"Z:\"));
    }

    #[test]
    fn known_subfolders_cannot_redirect_a_scan_through_a_junction() {
        let made = made("walk-redirect");
        let store = made.store();
        let link = store.join("redirect");
        let result = std::process::Command::new("cmd").args(["/c", "mklink", "/j"]).arg(&link).arg(made.root.join("a")).output().unwrap();
        assert!(result.status.success(), "{result:?}");
        let known = [store.join("app"), link].map(|p| p.to_str().unwrap().to_owned()).into();
        let how = How { threads: Some(1), known, ..How::default() };
        let scan = walk(store.to_str().unwrap(), &how, &Progress::default(), &mut || {}).unwrap();
        assert_eq!((scan.tree.bytes(0), scan.tree.files(0), scan.tree.unread), (12288, 2, 1));
        assert_eq!((scan.tree.denied, scan.skipped_reparse), (1, 1));
    }

    #[test]
    fn a_folder_that_isnt_there_says_so_and_a_walk_can_be_stopped() {
        let made = made("walk-stop");
        let gone = made.root.join("no such folder");
        assert_eq!(walk(gone.to_str().unwrap(), &How::default(), &Progress::default(), &mut || {}).err(), Some(Fail::NotThere));
        assert_eq!(walk(made.locked.to_str().unwrap(), &How::default(), &Progress::default(), &mut || {}).err(), Some(Fail::Unreadable(5)));
        let progress = Progress::default();
        progress.stop.store(true, Relaxed);
        assert_eq!(walk(made.root.to_str().unwrap(), &How::default(), &progress, &mut || {}).err(), Some(Fail::Stopped));
    }
}
