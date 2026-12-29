//! A whole scan kept on disk: the packed tree, what it's a scan of, and a checksum. One file for each drive or
//! folder, and only its user can open it. A file that's damaged, cut short, or of something else is ignored.
//!
//! The file's shape is diskray's (MIT, Copyright (c) 2026 Kenshin9977, `src/saved.rs`): a mark, a checksum of the
//! rest, then the rest, written beside the old one and swapped in so it's never half written. Like diskray, a scan made
//! with administrator rights isn't saved: it could hold names its user can't read. What's ours: the file is made with
//! its own lock, where diskray trusts the folder's.

use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_NONE, FlushFileBuffers, MOVE_FILE_FLAGS, MoveFileExW, WriteFile,
};
use windows::core::{HSTRING, w};

use super::pack::{pack, unpack};
use super::scan::key;
use super::tree::Tree;

const MARK: &[u8; 4] = b"RKS1";
/// What the end of a name is while its file is being written. Before it is a number nothing else has.
const WRITING: &str = ".writing";
/// A bigger file than this isn't one of ours. All of C: is a few MB.
const MOST: u64 = 1 << 30;

pub struct Saved {
    pub tree: Tree,
    /// When the scan ended, in seconds since 1970, and how long it took.
    pub when: u64,
    pub took_ms: u64,
}

/// FNV-1a, 64 bits. It catches a file that's cut short or damaged. It doesn't stop someone changing one on purpose,
/// which is what the lock on the file is for.
pub(super) fn sum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, byte| (sum ^ *byte as u64).wrapping_mul(0x100_0000_01b3))
}

/// Where the scan of `root` is kept in `folder`: `tree-c.rks` for a drive, and a number for a folder.
pub fn file_for(folder: &Path, root: &str) -> PathBuf {
    let key = key(root);
    match key.as_bytes() {
        [letter, b':'] if letter.is_ascii_alphabetic() => folder.join(format!("tree-{}.rks", *letter as char)),
        _ => folder.join(format!("tree-{:016x}.rks", sum(key.as_bytes()))),
    }
}

/// A number no other scan and no other file has.
pub(super) fn new_id() -> u64 {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    sum(&[&now.to_le_bytes()[..], &std::process::id().to_le_bytes(), &COUNT.fetch_add(1, Relaxed).to_le_bytes()].concat())
}

/// Open each directory itself and keep it from being renamed until the operation ends.
/// A redirected parent must be rejected before even creating its missing child.
pub(super) fn pin(folder: &Path, create: bool) -> std::io::Result<Vec<std::fs::File>> {
    let absolute = std::path::absolute(folder)?;
    let mut held = vec![];
    let mut path = PathBuf::new();
    for part in absolute.components() {
        path.push(part);
        if !matches!(part, std::path::Component::Normal(_)) { continue; }
        let open = || std::fs::OpenOptions::new().access_mode(0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(&path);
        let file = match open() {
            Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::create_dir(&path) {
                    Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
                    _ => open()?,
                }
            }
            result => result?,
        };
        let info = file.metadata()?;
        if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(std::io::Error::other("The folder for scans must be a plain directory."));
        }
        held.push(file);
    }
    Ok(held)
}

fn snapshot(name: &str) -> Option<(String, super::day::Day)> {
    let body = name.strip_prefix("snapshot-")?;
    let letter = match body.as_bytes() {
        [c,b'-',..] if c.is_ascii_lowercase() => c.to_ascii_uppercase(),
        _ => b'C',
    };
    let root = format!("{}:\\", letter as char);
    Some((root.clone(), super::scan::day_in(name, &root)?))
}

fn latest_letter(name: &str) -> Option<char> {
    let [letter] = name.strip_prefix("latest-")?.strip_suffix(".rkl")?.as_bytes() else { return None };
    letter.is_ascii_lowercase().then(|| letter.to_ascii_uppercase() as char)
}

/// Match the format to the filename. Keep ambiguous collisions, including another version.
/// The installer follows the same header rules for the two formats in private storage.
pub(super) fn ours(file: &Path) -> std::io::Result<bool> {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if let Some((root, day)) = snapshot(name) {
        let Some(text) = super::scan::bounded_text(file, super::scan::MAX_TEXT)? else { return Ok(false) };
        let done = text.lines().last().and_then(|line| line.strip_prefix("DONE ")).unwrap_or("");
        return Ok(text.starts_with(&format!("== {root}  (scanned in "))
            && done.split_once(' ').is_none_or(|(date, _)| date == day.dashed())
            && super::scan::read(day, &text).is_ok_and(|s| s.root() == key(&root) && s.unread.is_some() && s.sections[s.root()].small.is_some()));
    }
    if let Some(letter) = latest_letter(name) {
        return super::latest::owned(file, letter, false);
    }
    let mut head = vec![];
    std::fs::File::open(file)?.take(65536).read_to_end(&mut head)?;
    if name.starts_with("tree-") && name.ends_with(".rks") && head.starts_with(MARK) && head.len() >= 16 {
        let len = u32::from_le_bytes(head[12..16].try_into().unwrap()) as usize;
        let root = head.get(16..16 + len).and_then(|b| std::str::from_utf8(b).ok());
        return Ok(root.is_some_and(|r| file_for(Path::new(""), r).as_os_str() == name && read(file, r).is_some()));
    }
    if name.starts_with("biggest-") && name.ends_with(".txt") {
        let Some(root) = head.split(|b| *b == b'\n').nth(1).and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.strip_prefix("of ")) else { return Ok(false) };
        let folder = file.parent().unwrap_or(Path::new(""));
        return Ok(super::big::file_for(folder, root) == file && super::big::load(folder, root).is_some());
    }
    Ok(false)
}

/// Moves a file that isn't Rocker's to a name beside it that's free. Nothing is lost, and nothing is written over.
fn set_aside(file: &Path) -> std::io::Result<()> {
    let part = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, ending) = (part(file.file_stem()), part(file.extension()));
    for n in 1..1000 {
        let to = file.with_file_name(format!("{stem} (kept {n}).{ending}"));
        // SAFETY: both names end in a zero and live through the call. Without a flag it never takes another file's place.
        match unsafe { MoveFileExW(&HSTRING::from(file.as_os_str()), &HSTRING::from(to.as_os_str()), MOVE_FILE_FLAGS(0)) } {
            Err(e) if [ERROR_ALREADY_EXISTS.to_hresult(), ERROR_FILE_EXISTS.to_hresult()].contains(&e.code()) => {}
            went => return Ok(went?),
        }
    }
    Err(std::io::Error::other("a file Rocker didn't make is in the way"))
}

/// Takes away what a scan that was cut off left half written. Only when nothing else is writing in the folder.
pub(super) fn sweep(folder: &Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let Some((base, id)) = name.strip_suffix(WRITING).and_then(|n| n.rsplit_once('.')) else { continue };
        if id.len() != 16 || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) { continue; }
        let Ok(info) = file.metadata() else { continue };
        if !info.is_file() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 { continue; }
        let matches = if let Some(letter) = latest_letter(base) {
            info.len() == 0 || super::latest::owned(&file.path(), letter, true).unwrap_or(false)
        } else if let Some((root, _)) = snapshot(base) {
            let mut head = vec![];
            info.len() == 0 || std::fs::File::open(file.path()).and_then(|f| f.take(128).read_to_end(&mut head)).is_ok()
                && head.starts_with(format!("== {root}  (scanned in ").as_bytes())
                && String::from_utf8_lossy(&head).contains(" folders unread, ")
        } else { false };
        if matches {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Makes a file that wasn't there before, and that only the person who makes it can open.
fn new_private(file: &Path) -> windows::core::Result<HANDLE> {
    let mut lock = PSECURITY_DESCRIPTOR::default();
    // The whole rule: full access for the file's owner, nobody else, and nothing passed down from the folder.
    // SAFETY: the rule is fixed text, and `lock` is where Windows writes what it made.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;;FA;;;OW)"), SDDL_REVISION_1, &mut lock, None) }?;
    let security = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: lock.0, bInheritHandle: false.into() };
    // SAFETY: the name ends in a zero, and `security` and the lock it points at live until after the call.
    let made = unsafe { CreateFileW(&HSTRING::from(file.as_os_str()), FILE_GENERIC_WRITE.0, FILE_SHARE_NONE, Some(&security), CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None) };
    // SAFETY: Windows made `lock` with its own memory, and this is how it's given back.
    unsafe { LocalFree(Some(HLOCAL(lock.0))) };
    made
}

/// Writes a file that only the person who made it can open, beside `to`, then swaps it in. It takes the place of one
/// that Rocker wrote. Any other file with that name is kept, under another one.
pub fn write_private(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let _held = pin(to.parent().unwrap_or(Path::new(".")), false)?;
    let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let beside = to.with_file_name(format!("{name}.{:016x}{WRITING}", new_id()));
    let file = new_private(&beside)?;
    let mut wrote = Ok(());
    // One call takes 4 GB at most.
    for part in bytes.chunks(1 << 30) {
        let mut done = 0;
        // SAFETY: the file is open for writing, and `part` and `done` live through the call.
        wrote = unsafe { WriteFile(file, Some(part), Some(&mut done), None) };
        if wrote.is_ok() && done as usize != part.len() {
            wrote = Err(windows::core::Error::from(std::io::Error::other("the disk took only part of it")));
        }
        if wrote.is_err() {
            break;
        }
    }
    // On the drive before it takes the old one's place, so losing power leaves one of the two and never half of one.
    // SAFETY: the file is open for writing.
    wrote = wrote.and_then(|()| unsafe { FlushFileBuffers(file) });
    // SAFETY: the file was opened above and isn't used after this.
    let _ = unsafe { CloseHandle(file) };
    let swapped = wrote.map_err(std::io::Error::from).and_then(|()| make_way(to)).and_then(|()| swap(&beside, to));
    if swapped.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    swapped
}

/// Puts one file in the place of another, also while the page is reading the old one. `MoveFileExW` can't do that. A virus
/// scanner can hold a new file for a moment and let nobody move it, so that's tried for a second.
fn swap(from: &Path, to: &Path) -> std::io::Result<()> {
    const DENIED: i32 = 5;
    const IN_USE: i32 = 32;
    let mut tries = 20;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if tries > 0 && matches!(e.raw_os_error(), Some(DENIED | IN_USE)) => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// Leaves `to` free, or with a file of Rocker's own that may go.
fn make_way(to: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(to) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(there) if !there.is_file() || there.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => Err(std::io::Error::other("something that isn't a file has the name it needs")),
        Ok(_) if ours(to)? => Ok(()),
        Ok(_) => set_aside(to),
    }
}

/// Keeps the scan of `root` in `folder`, in place of the one before.
pub fn save(folder: &Path, root: &str, tree: &Tree, when: u64, took_ms: u64) -> std::io::Result<PathBuf> {
    let key = key(root);
    let mut file = MARK.to_vec();
    file.extend([0; 8]);
    file.extend((key.len() as u32).to_le_bytes());
    file.extend(key.as_bytes());
    file.extend(when.to_le_bytes());
    file.extend(took_ms.to_le_bytes());
    if !pack(tree, &mut file) {
        return Err(std::io::Error::other("Windows wouldn't compress the scan"));
    }
    let checked = sum(&file[12..]);
    file[4..12].copy_from_slice(&checked.to_le_bytes());
    let to = file_for(folder, root);
    write_private(&to, &file)?;
    Ok(to)
}

/// The saved scan of `root`, if there's a whole one.
pub fn load(folder: &Path, root: &str) -> Option<Saved> {
    read(&file_for(folder, root), root)
}

fn read(file: &Path, root: &str) -> Option<Saved> {
    if std::fs::metadata(file).ok()?.len() > MOST {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    let (head, rest) = bytes.split_at_checked(12)?;
    if &head[..4] != MARK || u64::from_le_bytes(head[4..].try_into().ok()?) != sum(rest) {
        return None;
    }
    let (len, rest) = rest.split_at_checked(4)?;
    let (of, rest) = rest.split_at_checked(u32::from_le_bytes(len.try_into().ok()?) as usize)?;
    if of != key(root).as_bytes() {
        return None;
    }
    let (when, rest) = rest.split_at_checked(8)?;
    let (took, rest) = rest.split_at_checked(8)?;
    Some(Saved { tree: unpack(rest)?, when: u64::from_le_bytes(when.try_into().ok()?), took_ms: u64::from_le_bytes(took.try_into().ok()?) })
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tree::{Builder, NONE, none};
    use super::*;
    use windows::Win32::Security::Authorization::{ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::DACL_SECURITY_INFORMATION;
    use windows::core::PWSTR;

    /// A folder of this test's own, inside the checkout's `target`. Nothing is ever written anywhere else.
    pub fn scratch(name: &str) -> PathBuf {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("disk-tests").join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Who may open a file, in Windows' own short form.
    fn lock_on(file: &Path) -> String {
        let (mut lock, mut text) = (PSECURITY_DESCRIPTOR::default(), PWSTR::null());
        // SAFETY: the name ends in a zero, and `lock` is where Windows writes what it found.
        let found = unsafe { GetNamedSecurityInfoW(&HSTRING::from(file.as_os_str()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, None, None, &mut lock) };
        assert!(found.is_ok());
        // SAFETY: `lock` was just filled in, and `text` is where Windows writes the words.
        unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(lock, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut text, None) }.unwrap();
        // SAFETY: Windows wrote text ending in a zero there.
        let words = unsafe { text.to_string() }.unwrap();
        // SAFETY: Windows made both with its own memory, and this is how they're given back.
        unsafe { (LocalFree(Some(HLOCAL(lock.0))), LocalFree(Some(HLOCAL(text.0.cast())))) };
        words
    }

    #[test]
    fn a_scan_is_kept_for_its_user_only_and_a_damaged_one_is_ignored() {
        let folder = scratch("saved");
        let mut tree = Builder::new("C:\\");
        let name: Vec<u16> = "a".encode_utf16().collect();
        tree.fill(0, [(&name[..], 1, 2)].into_iter(), none(), 10, 1);
        let tree = tree.finish(|_| NONE);
        let file = save(&folder, "C:\\", &tree, 1_800_000_000, 1500).unwrap();
        assert_eq!(file, folder.join("tree-c.rks"));
        assert_ne!(file_for(&folder, r"C:\Samples\Alpha"), file_for(&folder, r"C:\Samples\Beta"));
        // The owner, in full, and nobody else. P is "nothing passed down from the folder".
        assert_eq!(lock_on(&file), "D:P(A;;FA;;;OW)");
        let back = load(&folder, "c:").unwrap();
        assert_eq!((back.tree.path(1), back.tree.bytes(0), back.when, back.took_ms), ("C:\\a".to_string(), 10, 1_800_000_000, 1500));
        // It's a scan of C:, so it isn't given for another drive.
        std::fs::copy(&file, folder.join("tree-d.rks")).unwrap();
        assert!(load(&folder, "D:\\").is_none());
        // Saving again takes the old one's place, and leaves nothing beside it.
        save(&folder, "C:\\", &tree, 1_800_000_001, 1).unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        // One byte changed anywhere, or cut short anywhere, and it's ignored.
        let whole = std::fs::read(&file).unwrap();
        for at in 0..whole.len() {
            let mut bad = whole.clone();
            bad[at] ^= 1;
            std::fs::write(&file, &bad).unwrap();
            assert!(load(&folder, "C:\\").is_none(), "byte {at} changed");
            std::fs::write(&file, &whole[..at]).unwrap();
            assert!(load(&folder, "C:\\").is_none(), "cut at {at}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_rocker_didnt_write_is_never_lost_whatever_its_name() {
        let folder = scratch("saved-strangers");
        let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
        let all = || {
            let mut all: Vec<(String, String)> = std::fs::read_dir(&folder).unwrap().flatten().map(|f| (f.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(f.path()).unwrap())).collect();
            all.sort();
            all
        };
        let to = folder.join("snapshot-2026-12-28.txt");
        let scan = |n: u32| format!("== C:\\  (scanned in 1 s, {n} folders unread, smaller folders 0.0 GB, loose files 1.0 GB)\nDONE 02:47\n");
        // A name an older Rocker wrote through, and somebody's own file with the name a scan needs.
        write("snapshot-2026-12-28.writing", "his own");
        write("snapshot-2026-12-28.txt", "his notes");
        write_private(&to, scan(1).as_bytes()).unwrap();
        // The next one takes the place of Rocker's, and not of his.
        // The page can be reading it at the time.
        let reading = std::fs::File::open(&to).unwrap();
        write_private(&to, scan(2).as_bytes()).unwrap();
        drop(reading);
        let kept = |name: &str, text: &str| (name.to_string(), text.to_string());
        assert_eq!(all(), [kept("snapshot-2026-12-28 (kept 1).txt", "his notes"), kept("snapshot-2026-12-28.txt", &scan(2)), kept("snapshot-2026-12-28.writing", "his own")]);
        // The old weekly script's snapshot from the same day isn't Rocker's either.
        write("snapshot-2026-12-28.txt", "== C:\\  (scanned in 1 s, loose files 1.0 GB)\nDONE 02:47\n");
        write_private(&to, scan(3).as_bytes()).unwrap();
        assert!(folder.join("snapshot-2026-12-28 (kept 2).txt").exists());
        // What was cut off half written goes, and what only looks a little like it stays.
        write("latest-c.rkl.0123456789abcdef.writing", "");
        write("snapshot-2026-12-28.txt.0123456789abcdef.writing", &scan(4)[..60]);
        write("letter.0123456789abcdef.writing", "Dear all,");
        write("letter.writing", "");
        sweep(&folder);
        let names: Vec<String> = all().into_iter().map(|(name, _)| name).filter(|n| n.ends_with(".writing")).collect();
        assert_eq!(names, ["letter.0123456789abcdef.writing", "letter.writing", "snapshot-2026-12-28.writing"]);
        // A folder in the way is said, and left.
        std::fs::remove_file(&to).unwrap();
        std::fs::create_dir(&to).unwrap();
        assert!(write_private(&to, scan(5).as_bytes()).is_err());
        assert!(to.is_dir() && std::fs::read_dir(&folder).unwrap().count() == 6);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
