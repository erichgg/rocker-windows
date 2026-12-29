//! What changed on a drive since a moment, from the list Windows keeps of every change (NTFS calls it the change
//! journal). It only reads that list. An ordinary account may, through a drive's top folder.
//!
//! The way in is diskray's (MIT, Copyright (c) 2026 Kenshin9977, `src/usn.rs`): asking the top folder where the list has
//! got to, reading it without administrator rights (Windows 10 from 1709), taking the folder each change was in, and
//! turning a folder's number into its path. What's ours: only changes that can alter a size, a date, or a name count.
//! And more is told apart, which diskray's tree has no use for: folders that were made or moved, files that were given
//! another name or lost one, what was moved out of which folder, and folders whose lock changed.
//!
//! The list has a fixed size, and the oldest changes fall off the end. On a quiet PC it holds days. On one that builds
//! programs all day it can hold minutes. When the moment asked about has fallen off, the answer is `None`.

use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_PATH_NOT_FOUND, HANDLE};
use windows::Win32::Storage::FileSystem::{
    ExtendedFileIdType, FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_128, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType, GetFinalPathNameByHandleW, OpenFileById, VOLUME_NAME_NONE,
};
use windows::Win32::System::IO::DeviceIoControl;

use super::walk::{Folder, open};

/// "Where has the list got to", and "read it, as an ordinary account".
const ASK: u32 = 0x0009_00F4;
const READ: u32 = 0x0009_03AB;

// What Windows says was done, in one number for each change.
const WRITTEN: u32 = 0x1 | 0x2 | 0x4; // over, longer, or shorter
const MADE: u32 = 0x100;
const REMOVED: u32 = 0x200;
const LOCK: u32 = 0x800;
const OLD_NAME: u32 = 0x1000;
const NEW_NAME: u32 = 0x2000;
const FACTS: u32 = 0x8000; // its dates, or whether it's hidden, sparse, and so on
const LINKED: u32 = 0x1_0000;
const SQUEEZED: u32 = 0x2_0000;
const POINTED: u32 = 0x10_0000; // it became a link to somewhere else, or stopped being one
const MATTERS: u32 = WRITTEN | MADE | REMOVED | LOCK | OLD_NAME | NEW_NAME | FACTS | LINKED | SQUEEZED | POINTED;

const FOLDER: u32 = 0x10;

/// A place in one drive's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// Which list. Windows makes a new one, with a new number, when it's switched off and on.
    pub list: u64,
    pub next: i64,
}

/// What happened since a mark. Everything is a file number, because that's what Windows wrote down.
#[derive(Debug, Default)]
pub struct Changes {
    /// Folders with something in them that changed.
    pub inside: HashSet<u128>,
    /// Folders that were made or moved, so nothing known about them holds.
    pub new: HashSet<u128>,
    /// Those of them that weren't there before at all.
    pub made: HashSet<u128>,
    /// Every file that changed, for finding the ones with several names.
    pub files: HashSet<u128>,
    /// Files that were given another name, or lost one.
    pub linked: HashSet<u128>,
    /// What was moved or given another name, by the folder it was in.
    pub left: HashMap<u128, Vec<u128>>,
    /// Folders whose lock changed.
    pub locks: HashSet<u128>,
    /// The folders those were in, and the ones where a file was given another name. Windows won't open everything by its
    /// number for every account, and then the folder it's in still tells its name. This list doesn't: Windows leaves the
    /// names out for an ordinary account.
    pub within: HashMap<u128, HashSet<u128>>,
}

/// What a number leads to now.
pub enum Now {
    Here(Folder),
    Gone,
    /// It may be there, and Windows won't say.
    Refused,
}

/// Where NTFS keeps a file or folder that was deleted while a program still had it open, until that program lets go. It can
/// be opened by its number for as long, and this is the path Windows gives. No scan gets in there.
const DELETED: &str = r"\$Extend\$Deleted\";

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationFile(file: HANDLE, status: *mut [usize; 2], into: *mut core::ffi::c_void, len: u32, class: i32) -> i32;
}

/// The folder at the top of what's being looked at.
pub struct Drive {
    top: Folder,
    /// Where it is on its drive: "\" for the drive itself, or "\Samples\one".
    at: Vec<u16>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Gap { Lost, TooMuch, Stopped }

#[derive(Debug, PartialEq)]
pub(super) enum Lookup { Denied, Unknown }

/// Keep the original endpoint fixed. A writer can keep appending while we read.
fn collect(from: Mark, now: Mark, first: i64, most: usize, stop: &mut dyn FnMut() -> bool,
    mut fetch: impl FnMut(i64, &mut [u64]) -> Option<usize>) -> Result<Changes, Gap> {
    if now.list != from.list || from.next < first || from.next > now.next { return Err(Gap::Lost); }
    let mut changes = Changes::default();
    let mut block = vec![0u64; (64 << 10) / 8];
    let mut at = from.next;
    // Even one busy directory can fill all the sets. Limit bytes and reads as well as parents.
    let mut remaining = 16usize << 20;
    let mut blocks = 512usize;
    while at < now.next {
        if stop() { return Err(Gap::Stopped); }
        blocks = blocks.checked_sub(1).ok_or(Gap::TooMuch)?;
        let got = fetch(at, &mut block).filter(|&n| n <= block.len() * 8).ok_or(Gap::Lost)?;
        remaining = remaining.checked_sub(got).ok_or(Gap::TooMuch)?;
        // SAFETY: the block is initialized and got is within the buffer.
        let bytes = unsafe { std::slice::from_raw_parts(block.as_ptr().cast::<u8>(), got) };
        let next = read(bytes, &mut changes).ok_or(Gap::Lost)?;
        if changes.inside.len() > most { return Err(Gap::TooMuch); }
        if next <= at { return Err(Gap::Lost); }
        at = next;
    }
    Ok(changes)
}

impl Drive {
    /// `path` is a walk's own, so it's whole and long.
    pub fn open(path: &[u16]) -> Option<Drive> {
        let top = open(path, FILE_READ_ATTRIBUTES.0, FILE_FLAG_BACKUP_SEMANTICS).ok()?;
        let at = path_of(&top)?;
        let rest = path.get(path.len().checked_sub(at.len())?..)?;
        // Not so through a link or a mapped folder. Then nothing here could tell where a change was.
        let same = super::tree::wide_name(rest).to_lowercase() == super::tree::wide_name(&at).to_lowercase();
        same.then(|| Drive { top, at })
    }

    /// Where the list is now, and the oldest change that's still in it.
    fn now(&self) -> Option<(Mark, i64)> {
        // USN_JOURNAL_DATA_V0: the list's number, its first change, the next one, and four more we don't need.
        let (mut facts, mut got) = ([0u64; 7], 0);
        // SAFETY: the folder is open, and `facts` is 56 bytes of plain numbers that live through the call.
        unsafe { DeviceIoControl(self.top.0, ASK, None, 0, Some(facts.as_mut_ptr().cast()), 56, Some(&mut got), None) }.ok()?;
        (got >= 24).then_some((Mark { list: facts[0], next: facts[2] as i64 }, facts[1] as i64))
    }

    /// How much of the list the drive holds now, in bytes.
    pub fn held(&self) -> Option<u64> {
        self.now().and_then(|(mark, first)| u64::try_from(mark.next.checked_sub(first)?).ok())
    }

    /// None on a drive that keeps no list: a memory stick, a share, or one where it's switched off.
    pub fn mark(&self) -> Option<Mark> {
        self.now().map(|(mark, _)| mark)
    }

    /// Everything since `from`, or None when Windows no longer has all of it. `most` folders is where it gives up,
    /// because reading that many again costs more than a whole scan.
    #[cfg(test)]
    pub fn since(&self, from: Mark, most: usize) -> Option<Changes> {
        self.read_since(from, most, &mut || false, None).ok().map(|(changes, _)| changes)
    }

    pub(super) fn read_since(&self, from: Mark, most: usize, stop: &mut dyn FnMut() -> bool,
        #[cfg(test)] fixture: Option<HashSet<u128>>) -> Result<(Changes, Mark), Gap> {
        #[cfg(test)]
        if let Some(number) = match from.next { -2 => Some(WONT_SAY), -3 => Some(MIXED), -4 => Some(DENIED_OUTSIDE), _ => None } {
            // A made-up write whose parent lookup fails.
            let mut changes = Changes::default();
            changes.inside.insert(number);
            changes.files.insert(1);
            return Ok((changes, from));
        }
        let (now, first) = self.now().ok_or(Gap::Lost)?;
        let fetch = |at: i64, block: &mut [u64]| {
            // READ_USN_JOURNAL_DATA_V1: from where, what to tell of, not only when a file is closed, don't wait for more,
            // which list, and the oldest and newest shape of a change we know.
            let ask = [at as u64, u64::from(MATTERS), 0, 0, now.list, 2 | 3 << 16];
            let mut got = 0;
            // SAFETY: the folder is open, `ask` is 48 bytes laid out as Windows wants, and `block` is ours for its length.
            unsafe { DeviceIoControl(self.top.0, READ, Some(ask.as_ptr().cast()), 48, Some(block.as_mut_ptr().cast()), (block.len() * 8) as u32, Some(&mut got), None) }.ok()?;
            Some(got as usize)
        };
        #[cfg(test)]
        if let Some(ids) = fixture {
            return collect(from, now, first, most, stop, tests::scoped(ids, now.next, fetch)).map(|changes| (changes, now));
        }
        collect(from, now, first, most, stop, fetch).map(|changes| (changes, now))
    }

    /// Where a file or folder with this number is now, under the top folder: "" for the top itself, or "one\two". None
    /// when it's gone, is somewhere else, or may not be looked at.
    pub fn find(&self, number: u128) -> Option<Vec<u16>> {
        match self.ask(number) {
            Now::Here(there) => self.under(&path_of(&there)?),
            _ => None,
        }
    }

    /// Decision: even when both opens by number are denied, a walk may still list the folder
    /// by path. Only a proven match for Windows' deleted-files folder can be skipped by refresh.
    pub(super) fn changed_parent(&self, number: u128) -> Result<Option<Vec<u16>>, Lookup> {
        match self.parent(number) {
            Ok(folder) => self.place(&folder).ok_or(Lookup::Unknown),
            Err(e) if is_gone(&e) => Ok(None),
            Err(e) if is_refused(&e) => Err(Lookup::Denied),
            Err(_) => Err(Lookup::Unknown),
        }
    }

    fn parent(&self, number: u128) -> windows::core::Result<Folder> {
        self.by_number(number, FILE_READ_ATTRIBUTES.0).or_else(|why| {
            if is_refused(&why) { self.by_number(number, FILE_LIST_DIRECTORY.0) } else { Err(why) }
        })
    }

    /// Every name of a file that's open, each as its path on its drive. Not one that was deleted, nor one in a folder this
    /// account can't list, which no scan meets. None when Windows won't say.
    ///
    /// Asked of the file itself. `FindFirstFileNameW` gives up on a file with one name that's deleted and still open.
    pub fn names(&self, there: &Folder) -> Option<Vec<Vec<u16>>> {
        let mut names = vec![];
        Self::links(there, |folder, name| {
            if let Some(mut path) = self.folder(folder.into())? {
                if path.last() != Some(&(b'\\' as u16)) {
                    path.push(b'\\' as u16);
                }
                path.extend(name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
                if !is_deleted(&path) {
                    names.push(path);
                }
            }
            Some(())
        })?;
        Some(names)
    }

    /// Identify the folder where Windows keeps deleted files that are still open. Ask about a file of our
    /// own, in the pinned folder where we save scans. Never assume a particular directory number.
    pub(super) fn deleted_parent(&self, saved: &std::path::Path) -> Option<u128> {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            CREATE_NEW, CreateFileW, DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
            FILE_DISPOSITION_INFO_EX, FILE_DISPOSITION_INFO_EX_FLAGS, FILE_FLAG_DELETE_ON_CLOSE, FileDispositionInfoEx, ReOpenFile, SetFileInformationByHandle,
        };

        // Use the resolved volume name even for creation. The drive letter could change in the meantime.
        let folder = super::walk::open_itself(&saved.as_os_str().encode_wide().collect::<Vec<_>>()).ok()?;
        let here = on_volume(&folder)?;
        let root = on_volume(&self.top)?;
        let (volume, _) = root.strip_prefix(r"\\?\Volume{")?.split_once(r"}\")?;
        let volume = format!(r"\\?\Volume{{{volume}}}");
        if !here.starts_with(&volume) || super::walk::is_link(&folder)? { return None; }
        let name = std::path::Path::new(&here).join(format!(".rocker-{:016x}.tmp", super::saved::new_id()));
        // SAFETY: CREATE_NEW never replaces anything. Windows removes the file even if the process stops.
        let file = Folder(unsafe { CreateFileW(&windows::core::HSTRING::from(name.as_os_str()), FILE_READ_ATTRIBUTES.0 | DELETE.0,
            FILE_SHARE_DELETE, None, CREATE_NEW, FILE_FLAG_DELETE_ON_CLOSE, None) }.ok()?);
        // Unlink by handle. A different file at the same path must never be removed.
        // SAFETY: file stays open until after its second, independent handle is closed.
        let unlink = Folder(unsafe { ReOpenFile(file.0, DELETE.0, FILE_SHARE_DELETE, Default::default()) }.ok()?);
        let info = FILE_DISPOSITION_INFO_EX { Flags: FILE_DISPOSITION_INFO_EX_FLAGS(FILE_DISPOSITION_FLAG_DELETE.0 | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0) };
        // SAFETY: the handle is open for deletion and info matches the class and size.
        unsafe { SetFileInformationByHandle(unlink.0, FileDispositionInfoEx, (&raw const info).cast(), size_of::<FILE_DISPOSITION_INFO_EX>() as u32) }.ok()?;
        drop(unlink);
        let path = on_volume(&file)?;
        let leaf = path.strip_prefix(&volume)?.strip_prefix(DELETED)?;
        let mut parent = None;
        Self::links(&file, |folder, name| {
            if parent.is_some() || !leaf.encode_utf16().flat_map(u16::to_le_bytes).eq(name.iter().copied()) {
                return None;
            }
            parent = Some(u128::from(folder));
            Some(())
        })?;
        #[cfg(test)]
        LAST_CHECK.set(super::walk::number_of(&file));
        parent
    }

    fn links(there: &Folder, mut each: impl FnMut(u64, &[u8]) -> Option<()>) -> Option<()> {
        /// FileHardLinkInformation: the room it needs, how many there are, then for each where the next one starts, its
        /// folder, and its name.
        const NAMES: i32 = 46;
        const NO_ROOM: i32 = 0x8000_0005_u32 as i32;
        let mut block = vec![0u64; 512];
        loop {
            let (room, mut status) = (block.len() * 8, [0; 2]);
            // SAFETY: the file is open, `block` is ours for its length and lined up for what goes in it, and `status` lives
            // through the call.
            match unsafe { NtQueryInformationFile(HANDLE(there.0.0), &mut status, block.as_mut_ptr().cast(), room as u32, NAMES) } {
                0 => break,
                // NTFS allows 1,024 names, and this is room for that many of the longest.
                NO_ROOM if room < 1 << 20 => block = vec![0; block.len() * 16],
                _ => return None,
            }
        }
        // SAFETY: any bytes are good u8s, and the view covers `block` exactly.
        let bytes = unsafe { std::slice::from_raw_parts(block.as_ptr().cast::<u8>(), block.len() * 8) };
        let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let mut at = 8;
        for _ in 0..u32_at(4)? {
            let folder = u64::from_le_bytes(bytes.get(at + 8..at + 16)?.try_into().ok()?);
            let name = bytes.get(at + 20..)?.get(..u32_at(at + 16)? as usize * 2)?;
            each(folder, name)?;
            at += u32_at(at)? as usize;
        }
        Some(())
    }

    /// Where something that's open is under the top folder. The outer None is for when Windows won't say, and the inner one
    /// for when it's somewhere else.
    pub fn place(&self, there: &Folder) -> Option<Option<Vec<u16>>> {
        Some(self.under(&path_of(there)?))
    }

    /// What this number leads to. One that's deleted counts as gone, though a program may still have it open.
    pub fn ask(&self, number: u128) -> Now {
        match self.by_number(number, FILE_READ_ATTRIBUTES.0) {
            Ok(there) => {
                let mut facts = FILE_STANDARD_INFO::default();
                // SAFETY: the file is open and the buffer matches the information class.
                let asked = unsafe { GetFileInformationByHandleEx(there.0, FileStandardInfo, (&raw mut facts).cast(), size_of::<FILE_STANDARD_INFO>() as u32) };
                // Only when the last of its names is gone.
                if asked.is_ok() && facts.DeletePending { Now::Gone } else { Now::Here(there) }
            }
            Err(why) if is_gone(&why) => Now::Gone,
            Err(_) => Now::Refused,
        }
    }

    /// For enumerating hard links, omit a parent that's gone or denied by number.
    /// A changed parent needs stronger evidence (see changed_parent).
    pub fn folder(&self, number: u128) -> Option<Option<Vec<u16>>> {
        match self.parent(number) {
            Ok(folder) => path_of(&folder).map(Some),
            Err(why) => (is_refused(&why) || is_gone(&why)).then_some(None),
        }
    }

    fn by_number(&self, number: u128, access: u32) -> windows::core::Result<Folder> {
        #[cfg(test)]
        if let Some(why) = match number {
            WONT_SAY => Some(windows::Win32::Foundation::ERROR_GEN_FAILURE),
            DENIED_OUTSIDE => Some(ERROR_ACCESS_DENIED),
            MIXED if access == FILE_LIST_DIRECTORY.0 => Some(ERROR_ACCESS_DENIED),
            MIXED => Some(windows::Win32::Foundation::ERROR_GEN_FAILURE),
            _ => None,
        } {
            return Err(windows::core::Error::from_hresult(why.to_hresult()));
        }
        let short = number >> 64 == 0;
        let which = if short { FILE_ID_DESCRIPTOR_0 { FileId: number as i64 } } else { FILE_ID_DESCRIPTOR_0 { ExtendedFileId: FILE_ID_128 { Identifier: number.to_le_bytes() } } };
        let ask = FILE_ID_DESCRIPTOR { dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32, Type: if short { FileIdType } else { ExtendedFileIdType }, Anonymous: which };
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        // The thing itself, and never what it points at or what's kept online.
        let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL;
        // SAFETY: the top folder is open, and `ask` is whole and lives through the call.
        unsafe { OpenFileById(self.top.0, &ask, access, share, None, flags) }.map(Folder)
    }

    /// What's after the top folder in a path on its drive.
    pub fn under(&self, path: &[u16]) -> Option<Vec<u16>> {
        const SLASH: u16 = b'\\' as u16;
        let top = self.at.strip_suffix(&[SLASH]).unwrap_or(&self.at);
        let rest = path.strip_prefix(top)?;
        match rest {
            [] => Some(vec![]),
            [SLASH, rest @ ..] => Some(rest.to_vec()),
            _ => None,
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static LAST_CHECK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Made-up folder numbers for the tests: one always fails, the other would deny a second open.
#[cfg(test)]
const WONT_SAY: u128 = u128::MAX;
#[cfg(test)]
const MIXED: u128 = u128::MAX - 1;
#[cfg(test)]
const DENIED_OUTSIDE: u128 = u128::MAX - 2;

fn is_refused(why: &windows::core::Error) -> bool {
    why.code() == ERROR_ACCESS_DENIED.to_hresult()
}

fn is_gone(why: &windows::core::Error) -> bool {
    [ERROR_INVALID_PARAMETER, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].iter().any(|gone| gone.to_hresult() == why.code())
}

fn is_deleted(path: &[u16]) -> bool {
    DELETED.encode_utf16().eq(path.iter().copied().take(DELETED.len()))
}

/// Its path on its drive, without the drive: "\Samples\one".
fn path_of(of: &Folder) -> Option<Vec<u16>> {
    final_path(of, VOLUME_NAME_NONE)
}

fn on_volume(of: &Folder) -> Option<String> {
    String::from_utf16(&final_path(of, windows::Win32::Storage::FileSystem::VOLUME_NAME_GUID)?).ok()
}

fn final_path(of: &Folder, flags: windows::Win32::Storage::FileSystem::GETFINALPATHNAMEBYHANDLE_FLAGS) -> Option<Vec<u16>> {
    let mut path = vec![0u16; 512];
    loop {
        // SAFETY: the file is open, and Windows is told how much room there is.
        let len = unsafe { GetFinalPathNameByHandleW(HANDLE(of.0.0), &mut path, flags) } as usize;
        if len == 0 {
            return None;
        }
        if len < path.len() {
            path.truncate(len);
            return Some(path);
        }
        path.resize(len + 1, 0);
    }
}

/// One block of changes: where the next one starts, then the changes. None when a block makes no sense, because a
/// change that's missed would leave a wrong size on the page.
fn read(block: &[u8], changes: &mut Changes) -> Option<i64> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(block.get(at..at + 4)?.try_into().ok()?));
    let next = i64::from_le_bytes(block.get(..8)?.try_into().ok()?);
    let mut at = 8;
    while at < block.len() {
        let len = u32_at(at)? as usize;
        let one = block.get(at..at.checked_add(len)?)?;
        // The two shapes differ in how long a file number is.
        let number = |from: usize, len: usize| {
            let mut bytes = [0; 16];
            bytes[..len].copy_from_slice(one.get(from..from + len)?);
            Some(u128::from_le_bytes(bytes))
        };
        let (file, inside, why) = match u16::from_le_bytes(one.get(4..6)?.try_into().ok()?) {
            2 => (number(8, 8)?, number(16, 8)?, 40),
            3 => (number(8, 16)?, number(24, 16)?, 56),
            _ => return None,
        };
        let kind = u32::from_le_bytes(one.get(why + 12..why + 16)?.try_into().ok()?);
        let why = u32::from_le_bytes(one.get(why..why + 4)?.try_into().ok()?);
        if kind & FOLDER != 0 {
            // Who may open a folder says whether what's in it can be read. A file's lock changes nothing here.
            if why & LOCK != 0 {
                changes.locks.insert(file);
            }
            if why & (MADE | NEW_NAME | POINTED) != 0 {
                changes.new.insert(file);
            }
            if why & MADE != 0 {
                changes.made.insert(file);
            }
            // Its own date is asked of the folder itself, so it's read as well as the folder it's in.
            if why & FACTS != 0 {
                changes.inside.insert(file);
            }
        } else if why & (MATTERS & !LOCK) != 0 {
            changes.files.insert(file);
            if why & LINKED != 0 {
                changes.linked.insert(file);
            }
        }
        if why & (MATTERS & !LOCK) != 0 {
            changes.inside.insert(inside);
        }
        if (kind & FOLDER != 0 && why & LOCK != 0) || (kind & FOLDER == 0 && why & (LINKED | NEW_NAME) != 0) {
            changes.within.entry(file).or_default().insert(inside);
        }
        if why & OLD_NAME != 0 {
            changes.left.entry(inside).or_default().push(file);
        }
        at += len;
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::super::saved::tests::scratch;
    use super::*;
    use std::path::Path;

    /// Feed collect only the fixture's records. Repack them so a busy drive can't charge it for
    /// other directories, bytes, or blocks. Track a file after it leaves (including a deletion
    /// while open). The number in its old-name record identifies the new-name record too.
    pub(super) fn scoped(mut ids: HashSet<u128>, end: i64, mut fetch: impl FnMut(i64, &mut [u64]) -> Option<usize>)
        -> impl FnMut(i64, &mut [u64]) -> Option<usize> {
        let mut input = vec![0u64; 8192];
        let (mut pos, mut used) = (0, 0);
        move |from, out| {
            let mut next = from;
            let mut written = 1;
            loop {
                if pos == used {
                    if next >= end { break; }
                    let got = fetch(next, &mut input)?;
                    if got < 8 || got % 8 != 0 || got > input.len() * 8 || input[0] as i64 <= next { return None; }
                    (pos, used) = (1, got / 8);
                }
                while pos < used {
                    let header = input[pos];
                    let len = header as u32 as usize;
                    if len < 64 || len % 8 != 0 || pos + len / 8 > used { return None; }
                    let one = &input[pos..pos + len / 8];
                    let wide = |n| u128::from(one[n]) | (u128::from(one[n+1]) << 64);
                    let (file, parent) = match (header >> 32) as u16 {
                        2 => (one[1].into(), one[2].into()),
                        3 => (wide(1), wide(3)),
                        _ => return None,
                    };
                    if ids.contains(&parent) || ids.contains(&file) {
                        if written + one.len() > out.len() {
                            // The next call resumes in this input block, at this record's USN.
                            out[0] = one[if (header >> 32) as u16 == 2 { 3 } else { 5 }];
                            return Some(written * 8);
                        }
                        ids.insert(file);
                        out[written..written + one.len()].copy_from_slice(one);
                        written += one.len();
                    }
                    pos += one.len();
                }
                next = input[0] as i64;
            }
            out[0] = next as u64;
            Some(written * 8)
        }
    }

    /// One change the way Windows writes it, in either shape.
    fn change(shape: u16, file: u64, inside: u64, why: u32, kind: u32) -> Vec<u8> {
        let (len, wide) = if shape == 2 { (64, 8) } else { (80, 16) };
        let mut one = vec![0u8; len];
        one[..4].copy_from_slice(&(len as u32).to_le_bytes());
        one[4..6].copy_from_slice(&shape.to_le_bytes());
        one[8..16].copy_from_slice(&file.to_le_bytes());
        one[8 + wide..16 + wide].copy_from_slice(&inside.to_le_bytes());
        let at = 24 + 2 * wide;
        one[at..at + 4].copy_from_slice(&why.to_le_bytes());
        one[at + 12..at + 16].copy_from_slice(&kind.to_le_bytes());
        one
    }

    #[test]
    fn outside_records_count_towards_too_much_only_on_the_whole_drive() {
        let from = Mark { list: 1, next: 0 };
        let end = Mark { list: 1, next: 600 };
        let fetch = |at: i64, block: &mut [u64]| {
            block[0] = at as u64 + 1;
            let (file, parent, why) = match at {
                0 => (10, 1, OLD_NAME),
                599 => (10, 2, NEW_NAME),
                _ => (20, 3, NEW_NAME),
            };
            let record = change(if at % 2 == 0 { 2 } else { 3 }, file, parent, why, FOLDER);
            for (n, part) in record.chunks_exact(8).enumerate() {
                block[n+1] = u64::from_le_bytes(part.try_into().unwrap());
            }
            Some(record.len()+8)
        };
        assert_eq!(collect(from, end, 0, 1, &mut || false, fetch).err(), Some(Gap::TooMuch));
        let kept = collect(from, end, 0, 2, &mut || false, scoped(HashSet::from([1]), end.next, fetch)).unwrap();
        assert_eq!(kept.inside, HashSet::from([1, 2]));
        assert_eq!(kept.new, HashSet::from([10]));
    }

    #[test]
    fn changes_are_bounded_even_in_one_folder_and_can_stop() {
        let from = Mark { list: 1, next: 0 };
        let end = Mark { list: 1, next: 1000 };
        for (bytes, limit) in [(72, 512), (65536-56, 256)] {
            let record = change(2, 10, 1, WRITTEN, 0x20);
            let mut calls = 0;
            let result = collect(from, end, 0, 1, &mut || false, |at, block| {
                calls += 1;
                block[0] = at as u64 + 1;
                for (i, part) in record.chunks_exact(8).enumerate() {
                    block[1+i] = u64::from_le_bytes(part.try_into().unwrap());
                }
                // One large valid record, including padding.
                block[1] = (block[1] & !0xffff_ffff) | (bytes - 8) as u64;
                Some(bytes)
            });
            assert_eq!(result.err(), Some(Gap::TooMuch));
            assert!((limit..=limit+1).contains(&calls));
        }
        assert_eq!(collect(from, end, 0, 1, &mut || true, |_, _| unreachable!()).err(), Some(Gap::Stopped));
        for (id, first, next) in [(2,0,4), (1,1,4), (1,0,-1)] {
            assert_eq!(collect(from, Mark { list: id, next }, first, 1, &mut || false, |_, _| unreachable!()).err(), Some(Gap::Lost));
        }
        assert_eq!(collect(from, end, 0, 1, &mut || false, |_, _| Some(8)).err(), Some(Gap::Lost));
    }

    #[test]
    fn changes_are_read_in_both_shapes_and_nonsense_never_is() {
        for shape in [2, 3] {
            let mut block = 99i64.to_le_bytes().to_vec();
            block.extend(change(shape, 10, 1, 0x8000_0002, 0x20)); // a file grew, and was closed
            block.extend(change(shape, 11, 2, LOCK, 0x20)); // a file's lock
            block.extend(change(shape, 12, 3, LOCK, FOLDER)); // a folder's
            block.extend(change(shape, 13, 4, MADE, FOLDER));
            block.extend(change(shape, 14, 5, LINKED, 0x20));
            block.extend(change(shape, 15, 6, FACTS, 0x20)); // only its dates
            block.extend(change(shape, 16, 7, FACTS, FOLDER));
            block.extend(change(shape, 17, 8, OLD_NAME, 0x20));
            let mut c = Changes::default();
            assert_eq!(read(&block, &mut c), Some(99));
            let sorted = |set: &HashSet<u128>| { let mut all: Vec<u128> = set.iter().copied().collect(); all.sort(); all };
            assert_eq!((sorted(&c.inside), sorted(&c.new), sorted(&c.files), sorted(&c.linked)), (vec![1, 4, 5, 6, 7, 8, 16], vec![13], vec![10, 14, 15, 17], vec![14]));
            assert_eq!((c.locks.into_iter().collect::<Vec<_>>(), sorted(&c.made), c.left), (vec![12], vec![13], HashMap::from([(8, vec![17])])));
            assert_eq!(c.within, HashMap::from([(12, HashSet::from([3])), (14, HashSet::from([5]))]));
            // A length of nothing, one past the end, a shape nobody has seen, and a block cut in the middle.
            for (at, to) in [(8, 0u32), (8, 5000), (12, 9)] {
                let mut bad = block.clone();
                bad[at..at + 4].copy_from_slice(&to.to_le_bytes());
                assert_eq!(read(&bad, &mut Changes::default()), None);
            }
            assert_eq!(read(&block[..40], &mut Changes::default()), None);
        }
        assert_eq!(read(&[1, 2, 3], &mut Changes::default()), None);
        assert_eq!(read(&7i64.to_le_bytes(), &mut Changes::default()), Some(7));
    }

    pub fn wide(path: &Path) -> Vec<u16> {
        format!(r"\\?\{}", path.display()).encode_utf16().collect()
    }

    /// A program can have a file open while it's deleted. By its number it's still there, in a folder of Windows' own.
    #[test]
    fn a_deleted_file_that_is_still_open_is_gone_and_one_with_another_name_isnt() {
        let root = scratch("journal-open");
        let drive = Drive::open(&wide(&root)).unwrap();
        let from = drive.mark().expect("this drive keeps no list of changes");
        std::fs::create_dir(root.join("in")).unwrap();
        std::fs::write(root.join("a"), [1; 10]).unwrap();
        std::fs::hard_link(root.join("a"), root.join("in\\b")).unwrap();
        let file = *drive.since(from, 1_000_000).unwrap().linked.iter().find(|n| drive.find(**n).is_some()).unwrap();
        // Opened by the name that goes, so that's the name Windows gives first.
        let open = std::fs::File::open(root.join("a")).unwrap();
        std::fs::remove_file(root.join("a")).unwrap();
        let Now::Here(there) = drive.ask(file) else { panic!("it has another name") };
        assert!(is_deleted(&path_of(&there).unwrap()), "Windows does this another way now");
        let names = drive.names(&there).unwrap();
        assert_eq!(names.iter().map(|name| drive.under(name).map(|at| String::from_utf16_lossy(&at))).collect::<Vec<_>>(), [Some("in\\b".to_string())]);
        drop(there);
        std::fs::remove_file(root.join("in\\b")).unwrap();
        assert!(matches!(drive.ask(file), Now::Gone));
        drop((open, drive));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The real list, on folders of the test's own.
    #[test]
    fn windows_tells_which_folder_changed_and_which_file_has_a_new_name() {
        let root = scratch("journal");
        for folder in ["a\\b", "c", "moved"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::write(root.join("c\\old"), [1; 10]).unwrap();
        let drive = Drive::open(&wide(&root)).unwrap();
        let from = drive.mark().expect("this drive keeps no list of changes");
        let places = |numbers: &HashSet<u128>| {
            let mut all: Vec<String> = numbers.iter().filter_map(|n| drive.find(*n)).map(|p| String::from_utf16_lossy(&p)).collect();
            all.sort();
            all
        };
        let since = |from| drive.since(from, 1_000_000).unwrap();
        std::fs::write(root.join("a\\b\\new"), [1; 10]).unwrap();
        assert_eq!(places(&since(from).inside), ["a\\b"]);
        std::fs::hard_link(root.join("c\\old"), root.join("a\\other")).unwrap();
        std::fs::rename(root.join("moved"), root.join("c\\here")).unwrap();
        let c = since(from);
        assert_eq!(places(&c.inside), ["", "a", "a\\b", "c"]);
        assert_eq!(places(&c.new), ["c\\here"]);
        assert_eq!(places(&c.linked).len(), 1);
        // Losing a name says which folder it was lost from.
        let later = drive.mark().unwrap();
        std::fs::remove_file(root.join("a\\other")).unwrap();
        let c = since(later);
        assert_eq!((places(&c.inside), places(&c.linked)), (vec!["a".to_string()], vec!["c\\old".to_string()]));
        // A list that isn't this one, a place it hasn't got to, and more folders than are worth it.
        assert!(drive.since(Mark { list: from.list + 1, ..from }, 1_000_000).is_none());
        assert!(drive.since(Mark { next: i64::MAX, ..from }, 1_000_000).is_none());
        assert!(drive.since(Mark { next: 0, ..from }, 1_000_000).is_none());
        assert!(drive.since(from, 2).is_none());
        drop(drive);
        std::fs::remove_dir_all(root).unwrap();
    }
}
