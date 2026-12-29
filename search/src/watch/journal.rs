//! As in Storage's disk/journal.rs, ask through a directory as an ordinary user. The unprivileged records
//! have numbers, not names. Match them only against the folders in our saved list, without opening other paths.
//! Based on diskray's src/usn.rs (MIT, Copyright (c) 2026 Kenshin9977).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;

use crate::names::Names;

// Volume serial, root file number, journal identifier, first record not yet covered.
type Mark = [u64; 4];

fn folder(path: &Path) -> Option<(File, u64, u64)> {
    let file = File::options().access_mode(FILE_READ_ATTRIBUTES.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(path).ok()?;
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the handle stays open and the buffer has the requested type and size.
    unsafe { GetFileInformationByHandleEx(HANDLE(file.as_raw_handle()), FileIdInfo,
        (&mut info as *mut FILE_ID_INFO).cast(), size_of::<FILE_ID_INFO>() as u32) }.ok()?;
    let number = u64::try_from(u128::from_le_bytes(info.FileId.Identifier)).ok()?;
    (number != 0).then_some((file, info.VolumeSerialNumber, number))
}

pub(super) fn identity(path: &Path) -> Option<(u64, u64)> {
    folder(path).map(|(_, serial, number)| (serial, number))
}

fn now(file: &File, serial: u64, root: u64) -> Option<(Mark, u64)> {
    let (mut data, mut got) = ([0u64; 7], 0);
    // SAFETY: FSCTL_QUERY_USN_JOURNAL returns USN_JOURNAL_DATA_V0 in this 56-byte buffer.
    unsafe { DeviceIoControl(HANDLE(file.as_raw_handle()), 0x900f4, None, 0,
        Some(data.as_mut_ptr().cast()), 56, Some(&mut got), None) }.ok()?;
    (got >= 32 && data[2] <= i64::MAX as u64).then_some(([serial, root, data[0], data[2]], data[1].max(data[3])))
}

#[derive(Default)]
pub(super) struct Changes {
    /// Read these directories one level deep. A new child needs its whole tree.
    pub parents: HashSet<u32>,
    /// A moved or replaced directory can have the same name and entirely different children.
    pub replace: HashSet<u32>,
}

fn continuous(from: Mark, until: Mark, first: u64) -> bool {
    from[..3] == until[..3] && (first..=until[3]).contains(&from[3])
}

/// Keep three quarters of the retained history in reserve. A large drive can keep more
/// than we can read in 512 blocks, so don't leave more than 12 MiB on purpose.
fn due(from: Mark, until: Mark, first: u64) -> bool {
    !continuous(from, until, first)
        || until[3] - from[3] >= ((until[3] - first) / 4).clamp(64 * 1024, 12 * 1024 * 1024)
}

impl Changes {
    fn block(&mut self, mut bytes: &[u8], ids: &HashMap<u64, u32>) -> Option<u64> {
        let next = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
        bytes = &bytes[8..];
        while !bytes.is_empty() {
            let size = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
            let row = bytes.get(..size)?;
            let width = match u16::from_le_bytes(row.get(4..6)?.try_into().ok()?) {
                2 => 8,
                3 => 16,
                _ => return None,
            };
            let number = |start| {
                let mut n = [0; 16];
                n[..width].copy_from_slice(row.get(start..start + width)?);
                u64::try_from(u128::from_le_bytes(n)).ok()
            };
            let (file, parent) = (number(8)?, number(8 + width)?);
            let why = 24 + width * 2;
            let reason = u32::from_le_bytes(row.get(why..why + 4)?.try_into().ok()?);
            let flags = u32::from_le_bytes(row.get(why + 12..why + 16)?.try_into().ok()?);
            if let Some(&id) = ids.get(&parent) {
                self.parents.insert(id);
            }
            // Creation, deletion, permissions, either end of a rename or a reparse point.
            if flags & FILE_ATTRIBUTE_DIRECTORY.0 != 0 && reason & (0x100 | 0x200 | 0x800 | 0x3000 | 0x100000) != 0
                && let Some(&id) = ids.get(&file) {
                self.replace.insert(id);
            }
            bytes = &bytes[size..];
        }
        Some(next)
    }

    fn read(file: &File, from: Mark, until: Mark, first: u64, ids: &HashMap<u64, u32>) -> Option<Self> {
        if !continuous(from, until, first) { return None; }
        let mut changes = Self::default();
        let mut at = from[3];
        let mut block = vec![0u64; 8192];
        // A fixed end and a bound on work even if a writer keeps going.
        for _ in 0..512 {
            if at >= until[3] { return Some(changes); }
            let ask = [at, u32::MAX as u64, 0, 0, until[2], 2 | 3 << 16];
            let mut got = 0;
            // SAFETY: FSCTL_READ_UNPRIVILEGED_USN_JOURNAL takes READ_USN_JOURNAL_DATA_V1 and a writable block.
            unsafe { DeviceIoControl(HANDLE(file.as_raw_handle()), 0x903ab, Some(ask.as_ptr().cast()), 48,
                Some(block.as_mut_ptr().cast()), 65536, Some(&mut got), None) }.ok()?;
            if got > 65536 { return None; }
            // SAFETY: only the returned bytes of the initialized buffer are borrowed.
            let bytes = unsafe { std::slice::from_raw_parts(block.as_ptr().cast(), got as usize) };
            let next = changes.block(bytes, ids)?;
            if next <= at { return None; }
            at = next;
        }
        None
    }
}

/// Both files must belong together. A torn write, an older program saving names, or a flipped byte costs a full read.
fn checksum(mut hash: DefaultHasher, other: &[u8]) -> u64 {
    crate::names::SKIP.hash(&mut hash);
    hash.write(other);
    hash.finish()
}

#[derive(Default)]
pub(super) struct Book {
    marks: Vec<Mark>,
    ids: HashMap<u32, u64>,
}

impl Book {
    pub fn load(path: &Path, names: &Names) -> Option<Self> {
        let bytes = fs::read(path.with_extension("usn")).ok()?;
        let (sum, data) = bytes.split_at_checked(8)?;
        if sum != checksum(names.saved_hash(), data).to_le_bytes() { return None; }
        let (marks, numbers): (Vec<Mark>, Vec<u64>) = serde_json::from_slice(data).ok()?;
        if marks.len() != names.roots().len() { return None; }
        let mut numbers = numbers.into_iter();
        let mut ids = HashMap::new();
        for id in (0..names.end()).filter(|&id| names.is_dir(id)) {
            ids.insert(id, numbers.next()?);
        }
        numbers.next().is_none().then_some(Self { marks, ids })
    }

    /// A drive with no usable journal already needs a full read next time. Don't keep
    /// reading the whole tree during the session just because it has no journal.
    pub fn due(&self, i: usize, root: &Path) -> bool {
        let from = self.marks[i];
        from != [0; 4] && folder(root).and_then(|(f, s, n)| now(&f, s, n))
            .is_some_and(|(mark, first)| due(from, mark, first))
    }

    /// Take the new marks after listening starts and before any reads. Never move them to save time, since there
    /// may be a notification waiting, or a folder that was only partly read at shutdown.
    pub fn begin(&mut self, names: &Names, whole: &mut HashSet<usize>) -> Changes {
        let mut plan = Changes::default();
        let mut invalid = HashSet::new();
        let mut by_root = vec![HashMap::new(); names.roots().len()];
        self.ids.retain(|&id, _| names.get(id).is_some());
        for (&id, &number) in &self.ids {
            let root = names.root_of(id);
            if !whole.contains(&root) { continue; }
            if number == 0 || by_root[root].insert(number, id).is_some() { invalid.insert(root); }
        }
        self.marks.resize(names.roots().len(), [0; 4]);
        whole.retain(|&i| {
            let from = std::mem::take(&mut self.marks[i]);
            let Some((handle, serial, top)) = folder(&names.roots()[i]) else { return true };
            let Some((mark, first)) = now(&handle, serial, top) else { return true };
            self.marks[i] = mark;
            if invalid.contains(&i) || self.ids.get(&(i as u32)) != Some(&top) { return true; }
            let Some(changes) = Changes::read(&handle, from, mark, first, &by_root[i]) else { return true };
            if changes.replace.contains(&(i as u32)) { return true; }
            plan.parents.extend(changes.parents);
            plan.replace.extend(changes.replace);
            false
        });
        // Reading the parent also updates the date on the folder whose contents changed.
        plan.parents.extend(plan.replace.iter().filter_map(|&id| names.parent(id)));
        let dates: Vec<_> = plan.parents.iter().filter_map(|&id| names.parent(id)).collect();
        plan.parents.extend(dates);
        self.ids.retain(|&id, _| !whole.contains(&names.root_of(id)));
        plan
    }

    pub fn remember(&mut self, names: &Names, id: u32, number: Option<(u64, u64)>) {
        let mark = &mut self.marks[names.root_of(id)];
        if let Some((serial, n)) = number && serial == mark[0] {
            self.ids.insert(id, n);
        } else {
            *mark = [0; 4];
        }
    }

    pub fn save(&mut self, path: &Path, names: &Names, order: impl Iterator<Item = u32>, hash: DefaultHasher, reload: bool) -> io::Result<()> {
        let mut numbers = Vec::new();
        let mut remapped = HashMap::new();
        for (new, id) in order.enumerate().filter(|&(_, id)| names.is_dir(id)) {
            let root = names.root_of(id);
            let mark = &mut self.marks[root];
            let number = if *mark == [0; 4] { 0 } else if let Some(&known) = self.ids.get(&id) {
                known
            } else if let Some((serial, n)) = identity(&names.path(id)) && serial == mark[0] {
                n
            } else {
                *mark = [0; 4];
                0
            };
            numbers.push(number);
            if reload { remapped.insert(new as u32, number); }
        }
        if reload { self.ids = remapped; }
        let data = serde_json::to_vec(&(&self.marks, numbers))?;
        let mut bytes = checksum(hash, &data).to_le_bytes().to_vec();
        bytes.extend(data);
        let part = path.with_extension("usn.part");
        fs::write(&part, bytes)?;
        fs::rename(part, path.with_extension("usn"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Watch, read_now, tests::made};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn gaps_and_partial_records_mean_read_everything() {
        let mut changes = Changes::default();
        for size in [0, 1, 4, 8, 48, 60] {
            let mut block = [0u8; 64];
            block[8] = size;
            block[12] = 2;
            assert!(changes.block(&block, &HashMap::new()).is_none());
        }
        let (mut old, now) = ([1, 2, 3, 4], [1, 2, 3, 4]);
        for field in 0..4 {
            old[field] += 1;
            assert!(!continuous(old, now, 1));
            old = now;
        }
        assert!(!continuous([1, 2, 3, 1], now, 2));
        assert!(continuous([1, 2, 3, 2], now, 2));
    }

    #[test]
    fn the_mark_can_wait_for_a_quarter_but_never_for_a_gap() {
        let end = [1, 2, 3, 100 << 20];
        let behind = |bytes| [1, 2, 3, end[3] - bytes];
        let first = end[3] - (39 << 20);
        let quarter = (end[3] - first) / 4;
        assert!(!due(behind(quarter - 1), end, first));
        assert!(due(behind(quarter), end, first));
        assert!(due(behind(12 << 20), end, 0));
        assert!(due(behind(1), end, end[3]));
        assert!(due([1, 2, 4, end[3]], end, first));
        assert!(!due(end, end, end[3]));
    }

    #[test]
    fn an_expired_root_waits_its_turn_and_an_unread_one_loses_its_mark() {
        use super::super::{Ear, read_all, renew};

        let (shared, home, _) = made("renew");
        let roots = shared.names().roots().to_vec();
        for root in &roots { fs::create_dir(root).unwrap(); }
        let dir = roots[0].join("held");
        fs::create_dir(&dir).unwrap();
        let mut ears = [Some(Ear::new(&roots[0]).unwrap()), None];
        let mut book = Book::default();
        book.begin(&shared.names(), &mut HashSet::from([0, 1]));
        let other = book.marks[1];
        // A position beyond the current end is just as unusable as one too old.
        book.marks[0][3] = u64::MAX;
        *shared.book.lock().unwrap() = Some(book);
        let now = Instant::now();
        let mut full = HashSet::new();
        ears[0].as_mut().unwrap().burst.rest_until = Some(now + Duration::from_secs(1));
        assert!(renew(&shared, &mut ears, &mut full, now).is_none());
        assert!(full.is_empty());
        if folder(&roots[0]).and_then(|(f, s, n)| super::now(&f, s, n)).is_some() {
            assert!(renew(&shared, &mut ears, &mut full, now + Duration::from_secs(1)).is_some());
            assert_eq!(full, HashSet::from([0]));
            let held = File::options().read(true).share_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(&dir).unwrap();
            read_all(&shared, vec![roots[0].clone()], 1, false);
            drop(held);
            assert!(shared.denied() > 0);
            let book = shared.book.lock().unwrap();
            assert_eq!(book.as_ref().unwrap().marks, [[0; 4], other]);
        }
        drop(ears);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_different_skip_list_needs_a_whole_read() {
        let mut expected = DefaultHasher::new();
        std::hash::Hash::hash(&crate::names::SKIP, &mut expected);
        expected.write(b"data");
        assert_eq!(checksum(DefaultHasher::new(), b"data"), expected.finish());
    }

    #[test]
    fn a_changed_directory_gets_its_own_date_back() {
        let (_, home, _) = made("dates");
        let roots = [home.join("a")];
        let dir = roots[0].join("dir");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("old");
        fs::write(&file, "").unwrap();
        let start = || {
            let w = Watch::start(&roots, home.join("names.bin"), Arc::new(|_| {}));
            w.settled();
            w
        };
        drop(start());
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        File::options().access_mode(FILE_WRITE_ATTRIBUTES.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&dir).unwrap().set_modified(old).unwrap();
        drop(start());
        fs::remove_file(file).unwrap();
        for _ in 0..2 {
            let w = start();
            let n = w.shared.names();
            assert_eq!(n.when(n.find(&dir).unwrap()), crate::names::seconds(fs::metadata(&dir).unwrap().modified()));
        }
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn an_older_list_answers_while_the_first_journal_is_built() {
        let (_, home, _) = made("upgrade");
        let roots = [home.join("a")];
        let save = home.join("names.bin");
        fs::create_dir(&roots[0]).unwrap();
        let old = roots[0].join("old");
        fs::write(&old, "").unwrap();
        read_now(&roots).save(&save).unwrap();
        fs::remove_file(&old).unwrap();
        let new = roots[0].join("new");
        fs::write(&new, "").unwrap();
        let shared = Arc::new(super::super::Shared::new(&roots, save.clone(), Arc::new(|_| {})));
        let (send, receive) = std::sync::mpsc::channel();
        let weak = Arc::downgrade(&shared);
        *shared.changed.lock().unwrap() = Some(Box::new(move || {
            let s = weak.upgrade().unwrap();
            send.send((s.reading(), s.names().find(&old).is_some())).unwrap();
        }));
        let (asks, inbox) = std::sync::mpsc::channel();
        let bell = super::super::Bell(unsafe { windows::Win32::System::Threading::CreateEventW(None, false, false, None).unwrap() });
        let (s, a) = (shared.clone(), asks.clone());
        let thread = std::thread::spawn(move || super::super::run(&s, &inbox, &a, bell));
        let next = || receive.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(next(), (true, true));
        assert_eq!(next(), (false, false));
        asks.send(super::super::Ask::Stop).unwrap();
        bell.ring();
        thread.join().unwrap();
        unsafe { windows::Win32::Foundation::CloseHandle(bell.0).unwrap(); }
        assert!(Names::load(&save, &roots).unwrap().find(&new).is_some());
        assert!(save.with_extension("usn").is_file());
        drop(shared);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_restart_finds_offline_moves_and_replacements() {
        let (_, home, said) = made("restart");
        let roots = [home.join("a"), home.join("b")];
        let save = home.join("names.bin");
        let start = || {
            let log = said.clone();
            let watch = Watch::start(&roots, save.clone(), Arc::new(move |s| log.lock().unwrap().push(s.to_owned())));
            let at = Instant::now();
            while watch.shared.reading() {
                assert!(at.elapsed() < Duration::from_secs(15));
                std::thread::sleep(Duration::from_millis(5));
            }
            watch
        };
        let list = |n: &Names| {
            let mut rows: Vec<_> = (0..n.end()).filter_map(|i| n.get(i).map(|r| (n.path(i), r.dir, r.when))).collect();
            rows.sort();
            rows
        };
        for dir in ["a/one/child", "a/two", "b/more", "incoming/child"] {
            fs::create_dir_all(home.join(dir)).unwrap();
        }
        for file in ["a/one/child/old", "a/two/remove", "b/more/test", "incoming/child/new"] {
            fs::write(home.join(file), "").unwrap();
        }
        drop(start());
        let available = folder(&roots[0]).and_then(|(f, s, n)| now(&f, s, n)).is_some();
        if available {
            let before = fs::read(save.with_extension("usn")).unwrap();
            fs::write(home.join("outside-the-list"), "").unwrap();
            drop(start());
            assert_ne!(before, fs::read(save.with_extension("usn")).unwrap(), "advance even on an unchanged start");
            said.lock().unwrap().clear();
        }
        fs::rename(home.join("a/one"), home.join("gone")).unwrap();
        fs::rename(home.join("incoming"), home.join("a/one")).unwrap();
        fs::rename(home.join("b/more"), home.join("a/moved")).unwrap();
        fs::remove_file(home.join("a/two/remove")).unwrap();
        fs::write(home.join("b/added"), "").unwrap();
        let w = start();
        assert_eq!(list(&w.shared.names()), list(&read_now(&roots)));
        if available { assert!(said.lock().unwrap().iter().any(|s| s.contains("0 roots to read in full"))); }
        drop(w);
        fs::write(home.join("a/one/child/again"), "").unwrap();
        fs::write(home.join("outside"), "").unwrap();
        fs::hard_link(home.join("outside"), home.join("b/another")).unwrap();
        let w = start();
        assert_eq!(list(&w.shared.names()), list(&read_now(&roots)));
        drop(w);
        fs::remove_file(home.join("b/another")).unwrap();
        let w = start();
        assert_eq!(list(&w.shared.names()), list(&read_now(&roots)));
        drop(w);
        if !available { assert!(said.lock().unwrap().iter().any(|s| s.contains("2 roots to read in full"))); }
        let mut bytes = fs::read(&save).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&save, bytes).unwrap();
        let w = start();
        assert_eq!(list(&w.shared.names()), list(&read_now(&roots)));
        drop(w);
        fs::remove_dir_all(home).unwrap();
    }
}
