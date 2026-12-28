//! A whole scan kept on disk: the packed tree, what it's a scan of, and a checksum. One file for each drive or
//! folder, and only its user can open it. A file that's damaged, cut short, or of something else is ignored.
//!
//! The file's shape is diskray's (MIT, Copyright (c) 2026 Kenshin9977, `src/saved.rs`): a mark, a checksum of the
//! rest, then the rest, written beside the old one and swapped in so it's never half written. Like diskray, a scan made
//! with administrator rights isn't saved: it could hold names its user can't read. What's ours: the file is made with
//! its own lock, where diskray trusts the folder's.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_NONE, MOVEFILE_REPLACE_EXISTING, MoveFileExW, WriteFile};
use windows::core::{HSTRING, w};

use super::pack::{pack, unpack};
use super::scan::key;
use super::tree::Tree;

const MARK: &[u8; 4] = b"RKS1";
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
fn sum(bytes: &[u8]) -> u64 {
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

/// Writes a file that only the person who made it can open, beside `to`, then swaps it in.
pub fn write_private(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let beside = to.with_extension("writing");
    let mut lock = PSECURITY_DESCRIPTOR::default();
    // The whole rule: full access for the file's owner, nobody else, and nothing passed down from the folder.
    // SAFETY: the rule is fixed text, and `lock` is where Windows writes what it made.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;;FA;;;OW)"), SDDL_REVISION_1, &mut lock, None) }?;
    let security = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: lock.0, bInheritHandle: false.into() };
    // SAFETY: the name ends in a zero, and `security` and the lock it points at live until after the call.
    let made = unsafe { CreateFileW(&HSTRING::from(beside.as_os_str()), FILE_GENERIC_WRITE.0, FILE_SHARE_NONE, Some(&security), CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, None) };
    // SAFETY: Windows made `lock` with its own memory, and this is how it's given back.
    unsafe { LocalFree(Some(HLOCAL(lock.0))) };
    let file = made?;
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
    // SAFETY: the file was opened above and isn't used after this.
    let _ = unsafe { CloseHandle(file) };
    // SAFETY: both names end in a zero and live through the call.
    let swapped = wrote.and_then(|()| unsafe { MoveFileExW(&HSTRING::from(beside.as_os_str()), &HSTRING::from(to.as_os_str()), MOVEFILE_REPLACE_EXISTING) });
    if swapped.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    Ok(swapped?)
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
    use super::super::tree::{Builder, NONE};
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
        tree.fill(0, [(&name[..], 1, 2)].into_iter(), [].into_iter(), 10, 1);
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
}
