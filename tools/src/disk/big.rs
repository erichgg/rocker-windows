//! The biggest files on the drive: found while the scan walks past them, and kept with the latest scan (`latest`), or in
//! a small file of their own when a scan is saved on request. The page shows the first 50. A few more are kept, so the
//! list is still right after some of them go and only the folders that changed are read again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::saved::{sum, write_private};
use super::scan::key;

/// How many the page shows.
pub const SHOWN: usize = 50;
/// How many are kept.
pub(super) const KEPT: usize = 200;
/// A bigger file than this isn't one of ours. 200 paths of the longest kind there is are under it.
const MOST: u64 = 32 << 20;
pub(super) const MARK: &str = "ROCKER BIGGEST 1 ";

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub path: String,
    /// What it takes on the drive.
    pub bytes: u64,
    /// When it last changed, in seconds since 1970. 0 when Windows didn't say.
    pub touched: u32,
}

/// Every file bigger than `floor`, the biggest first, and maybe some of exactly that size.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Biggest {
    pub files: Vec<File>,
    /// 0 when every file there is fits in the list.
    pub floor: u64,
    /// When it was true, in seconds since 1970.
    pub when: u64,
}

/// Text with a checksum in front, so a file that's cut short or damaged is told from a whole one.
fn sealed(mark: &str, text: &str) -> Vec<u8> {
    format!("{mark}{:016x}\n{text}", sum(text.as_bytes())).into_bytes()
}

/// The text again. None if it's missing, damaged, or not one of these.
fn unsealed(mark: &str, file: &Path) -> Option<String> {
    if std::fs::metadata(file).ok()?.len() > MOST {
        return None;
    }
    let text = super::scan::bounded_text(file, 32 << 20).ok()??;
    let (head, rest) = text.split_once('\n')?;
    (u64::from_str_radix(head.strip_prefix(mark)?, 16).ok()? == sum(rest.as_bytes())).then(|| rest.to_string())
}

impl Biggest {
    /// Puts them in order and keeps as many as are kept. The list stays whole down to its floor.
    pub fn tidy(&mut self) {
        self.files.retain(|f| f.bytes >= self.floor.max(1));
        self.files.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
        if self.files.len() > KEPT {
            self.floor = self.files[KEPT].bytes;
            self.files.truncate(KEPT);
        }
    }

    /// Whether the first 50 can be told from it. After enough of them went, only a whole scan knows what's next.
    pub fn enough(&self) -> bool {
        self.floor == 0 || self.files.len() >= SHOWN
    }

    /// The first 50. `gone` says which have gone since, so the next ones move up.
    pub fn there(self, gone: impl Fn(&str) -> bool) -> Vec<File> {
        self.files.into_iter().filter(|f| !gone(&f.path)).take(SHOWN).collect()
    }

    pub(super) fn text(&self, root: &str) -> String {
        let mut text = format!("of {}\nwhen {}\nfloor {}\n", key(root), self.when, self.floor);
        for f in &self.files {
            // Windows allows neither in a name. One made by another system could have them, and isn't worth the page.
            if !f.path.contains(['\n', '\r', '\t']) {
                text += &format!("{}\t{}\t{}\n", f.bytes, f.touched, f.path);
            }
        }
        text
    }

    pub(super) fn read(text: &str, root: &str) -> Option<Biggest> {
        let mut lines = text.lines();
        if lines.next()?.strip_prefix("of ")? != key(root) {
            return None;
        }
        let when = lines.next()?.strip_prefix("when ")?.parse().ok()?;
        let floor = lines.next()?.strip_prefix("floor ")?.parse().ok()?;
        let files = lines.map(|line| {
            let mut parts = line.splitn(3, '\t');
            Some(File { bytes: parts.next()?.parse().ok()?, touched: parts.next()?.parse().ok()?, path: parts.next()?.to_string() })
        });
        Some(Biggest { files: files.collect::<Option<_>>()?, floor, when })
    }

    pub fn save(&self, folder: &Path, root: &str) -> std::io::Result<PathBuf> {
        let to = file_for(folder, root);
        write_private(&to, &sealed(MARK, &self.text(root)))?;
        Ok(to)
    }
}

pub(super) fn file_for(folder: &Path, root: &str) -> PathBuf {
    let tree = super::saved::file_for(folder, root);
    let name = tree.file_stem().unwrap_or_default().to_string_lossy().replacen("tree-", "biggest-", 1);
    folder.join(name + ".txt")
}

/// The saved list. None if it's missing, damaged, cut short, or of something else, and then the page says it has none.
pub fn load(folder: &Path, root: &str) -> Option<Biggest> {
    Biggest::read(&unsealed(MARK, &file_for(folder, root))?, root)
}

/// A file that was big enough when it was met. `path` is the walk's own, letter for letter as Windows gave it.
pub(super) struct Met {
    pub path: Vec<u16>,
    pub bytes: u64,
    pub touched: u32,
    /// The file's number, so another name for it isn't a second file. None on a drive that has no numbers.
    pub id: Option<u64>,
    pub kind: u32,
}

/// The biggest met so far, from every thread. A file that isn't bigger than the last of them costs one look at a number.
#[derive(Default)]
pub(super) struct Top {
    floor: AtomicU64,
    met: Mutex<Ranked>,
}

#[derive(Default)]
struct Ranked {
    entries: Vec<Met>,
    ids: HashSet<u64>,
}

impl Ranked {
    #[cfg(test)]
    fn capacity(&self) -> usize { self.entries.capacity() }

    fn insert(&mut self, mut one: Met) -> Option<u64> {
        let order = |a: &Met, b: &Met| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path));
        if let Some(id) = one.id && self.ids.contains(&id) {
            let at = self.entries.iter().position(|m| m.id == Some(id)).unwrap();
            let old = &self.entries[at];
            if !order(&one, old).is_lt() { return None; }
            one.bytes = one.bytes.max(old.bytes);
            self.entries.remove(at);
        }
        // Ties are common. In a large flat directory most entries lose in a single comparison.
        if self.entries.len() == KEPT && !order(&one, self.entries.last().unwrap()).is_lt() {
            return Some(one.bytes);
        }
        let lost = if self.entries.len() == KEPT {
            let gone = self.entries.pop().unwrap();
            if let Some(id) = gone.id { self.ids.remove(&id); }
            Some(gone.bytes)
        } else { None };
        let at = self.entries.partition_point(|f| order(f, &one).is_lt());
        if let Some(id) = one.id { self.ids.insert(id); }
        self.entries.insert(at, one);
        lost
    }
}

impl Top {
    pub fn fits(&self, bytes: u64) -> bool {
        bytes >= self.floor.load(Relaxed).max(1)
    }

    pub fn add(&self, more: Vec<Met>) {
        if more.is_empty() { return; }
        let mut met = super::walk::lock(&self.met);
        for one in more {
            if self.fits(one.bytes) && let Some(lost) = met.insert(one) {
                self.floor.fetch_max(lost, Relaxed);
            }
        }
    }

    pub fn done(self) -> (Vec<Met>, u64) {
        let floor = self.floor.load(Relaxed);
        (self.met.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner).entries, floor)
    }
}

#[cfg(test)]
mod tests {
    use super::super::saved::tests::scratch;
    use super::*;

    fn file(path: &str, bytes: u64) -> File {
        File { path: path.into(), bytes, touched: 7 }
    }

    #[test]
    fn a_list_comes_back_the_same_and_a_damaged_one_never_does() {
        let folder = scratch("biggest");
        let list = Biggest { files: vec![file("C:\\Films\\caf\u{e9} 1.mov", 9 << 30), file("C:\\b", 5)], floor: 3, when: 1_798_300_000 };
        let to = list.save(&folder, "C:\\").unwrap();
        assert_eq!(to, folder.join("biggest-c.txt"));
        assert_eq!(load(&folder, "c:"), Some(list.clone()));
        std::fs::copy(&to, folder.join("biggest-d.txt")).unwrap();
        assert_eq!(load(&folder, "D:\\"), None, "it's a list of C:");
        let whole = std::fs::read(&to).unwrap();
        for at in 0..whole.len() {
            let mut bad = whole.clone();
            bad[at] ^= 1;
            std::fs::write(&to, &bad).unwrap();
            assert_eq!(load(&folder, "C:\\"), None, "byte {at} changed");
            std::fs::write(&to, &whole[..at]).unwrap();
            assert_eq!(load(&folder, "C:\\"), None, "cut at {at}");
        }
        std::fs::remove_file(&to).unwrap();
        assert_eq!(load(&folder, "C:\\"), None);
        // A name with a line break in it can't make a line of its own.
        let odd = Biggest { files: vec![file("C:\\a\n9\t9\tC:\\b", 9), file("C:\\c", 8)], ..Default::default() };
        odd.save(&folder, "C:\\").unwrap();
        assert_eq!(load(&folder, "C:\\").unwrap().files, [file("C:\\c", 8)]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_biggest_are_kept_in_any_order_and_one_file_is_one_row() {
        let met = |n: u64, id: Option<u64>| Met { path: vec![n as u16], bytes: n, touched: 0, id, kind: 0 };
        for step in [1u64, 7, 999] {
            let top = Top::default();
            for i in 0..1000u64 {
                top.add(vec![met((i * step) % 1000 + 1, Some(i))]);
            }
            // 300 more names for the biggest one push nothing out.
            let biggest = (0..1000u64).find(|i| (i * step) % 1000 == 999).unwrap();
            (0..300).for_each(|_| top.add(vec![met(1000, Some(biggest))]));
            let (mut found, floor) = top.done();
            found.sort_by_key(|m| std::cmp::Reverse(m.bytes));
            assert_eq!((found.len(), found[0].bytes, found[KEPT - 1].bytes, floor), (KEPT, 1000, 801, 800));
        }
        // With no numbers to go by, every name is a file.
        let top = Top::default();
        top.add(vec![met(5, None), met(5, None), met(0, None)]);
        assert_eq!(top.done().0.len(), 2);
        // A program that splits its files makes hundreds of one size. They're still files, and the list is still full.
        let top = Top::default();
        (0..500).for_each(|i| top.add(vec![met(7, Some(i))]));
        assert_eq!(top.done().0.len(), KEPT);
    }

    #[test]
    fn a_list_knows_when_it_cant_say_what_comes_next() {
        let mut list = Biggest { files: (0..300).map(|i| file(&format!("C:\\{i}"), i + 1)).collect(), ..Default::default() };
        list.tidy();
        assert_eq!((list.files.len(), list.floor, list.files[0].bytes, list.clone().there(|_| false).len()), (KEPT, 100, 300, SHOWN));
        list.files.drain(..150);
        assert!(list.enough());
        list.files.pop();
        assert!(!list.enough());
        assert!(Biggest { files: vec![file("C:\\a", 1)], ..Default::default() }.enough(), "a drive with one file has one");
        // Two of one size at the edge: one is kept, and the floor says there may be more like it.
        let mut same = Biggest { files: (0..KEPT + 1).map(|i| file(&format!("C:\\{i:03}"), if i < 199 { 900 - i as u64 } else { 5 })).collect(), ..Default::default() };
        same.tidy();
        assert_eq!((same.files.len(), same.floor), (KEPT, 5));
    }
}

#[test]
fn review_flat_directory_does_not_retain_the_whole_batch() {
    let top = Top::default();
    top.add((0..2048).rev().map(|n| Met { path: vec![n as u16], bytes: 4096, touched: 0, id: Some(n), kind: 0 }).collect());
    assert!(top.met.lock().unwrap().capacity() <= KEPT * 2);
    let (mut files, floor) = top.done();
    files.sort_by_key(|f| f.path[0]);
    assert_eq!((files.len(), floor, files.last().unwrap().path[0]), (KEPT,4096,199));
}
