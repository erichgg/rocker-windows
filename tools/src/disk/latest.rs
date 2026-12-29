//! The latest scan, all of it in one file: what the page shows, and what the next refresh goes on from. A new one takes
//! the old one's place in a single step, so whatever is read was all found by the same scan. Until then the old one is
//! whole.
//!
//! The file starts with a short head: a mark, a checksum of the head, and the scan's own number, which no other scan has.
//! Then comes the front, which is small and is all the page reads, and then the back, with the whole tree. Each has its
//! own checksum in the head.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::big::Biggest;
use super::journal::Mark;
use super::pack::{pack, unpack};
use super::saved::{self, sum, write_private};
use super::tree::Tree;

pub(super) const MARK: &[u8; 4] = b"RKL1";
/// The mark, the checksum, and seven numbers.
const HEAD: usize = 4 + 8 + 7 * 8;
/// A bigger file than this isn't one of ours. All of C: is a few MB.
const MOST: u64 = 1 << 30;

/// What the page shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Front {
    /// This scan's own number.
    pub id: u64,
    /// When it ended, in seconds since 1970.
    pub when: u64,
    /// Which drive it was, whatever its letter is now (`walk::Place`).
    pub drive: u64,
    /// The scan in the shape of a snapshot (`scan`).
    pub text: String,
    pub big: Biggest,
}

/// What a refresh needs besides that.
pub struct Back {
    pub tree: Tree,
    /// When the whole drive was last read.
    pub whole: u64,
    /// Where the drive's list of changes was when the reading began.
    pub mark: Option<Mark>,
    pub skipped: u64,
    pub unverified: u64,
    /// Every file with several names, in order.
    pub several: Vec<u32>,
}

/// `latest-c.rkl`, beside where the whole tree would be kept by itself.
pub fn file_for(folder: &Path, root: &str) -> PathBuf {
    let tree = saved::file_for(folder, root);
    let name = tree.file_stem().unwrap_or_default().to_string_lossy().replacen("tree-", "latest-", 1);
    folder.join(name + ".rkl")
}

struct Head {
    id: u64,
    when: u64,
    drive: u64,
    front: (usize, u64),
    back: (usize, u64),
}

impl Head {
    fn bytes(&self) -> Vec<u8> {
        let rest: Vec<u8> = [self.id, self.when, self.drive, self.front.0 as u64, self.front.1, self.back.0 as u64, self.back.1].iter().flat_map(|n| n.to_le_bytes()).collect();
        [&MARK[..], &sum(&rest).to_le_bytes(), &rest].concat()
    }

    fn read(from: &mut impl Read) -> Option<Head> {
        let mut bytes = [0; HEAD];
        from.read_exact(&mut bytes).ok()?;
        let n = |i: usize| u64::from_le_bytes(std::array::from_fn(|k| bytes[4 + i * 8 + k]));
        if &bytes[..4] != MARK || n(0) != sum(&bytes[12..]) || n(4).checked_add(n(6))? > MOST {
            return None;
        }
        Some(Head { id: n(1), when: n(2), drive: n(3), front: (n(4) as usize, n(5)), back: (n(6) as usize, n(7)) })
    }
}

/// The installer checks this same header, length and drive before removing a file.
pub(super) fn owned(path: &Path, letter: char, writing: bool) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let Some(head) = Head::read(&mut file) else { return Ok(false) };
    let actual = file.metadata()?.len();
    let expected = (HEAD + head.front.0 + head.back.0) as u64;
    if actual > expected || (!writing && actual != expected) { return Ok(false); }
    let mut len = [0; 8];
    let start = format!("== {letter}:\\  (scanned in ");
    let mut text = vec![0; start.len()];
    Ok(file.read_exact(&mut len).is_ok() && u64::from_le_bytes(len) >= start.len() as u64
        && u64::from_le_bytes(len) <= head.front.0.saturating_sub(8) as u64
        && file.read_exact(&mut text).is_ok() && text == start.as_bytes())
}

fn part(from: &mut impl Read, (len, right): (usize, u64)) -> Option<Vec<u8>> {
    let mut bytes = vec![];
    from.take(len as u64).read_to_end(&mut bytes).ok()?;
    (bytes.len() == len && sum(&bytes) == right).then_some(bytes)
}

/// Which scan is there now. Only the head is read.
pub fn id(folder: &Path, root: &str) -> Option<u64> {
    Some(Head::read(&mut File::open(file_for(folder, root)).ok()?)?.id)
}

fn front_from(file: &mut File, root: &str) -> Option<(Front, Head)> {
    let head = Head::read(file)?;
    if head.front.0 as u64 > super::scan::MAX_TEXT + (32 << 20) { return None; }
    let bytes = part(file, head.front)?;
    let (len, rest) = bytes.split_at_checked(8)?;
    let (text, big) = rest.split_at_checked(usize::try_from(u64::from_le_bytes(len.try_into().ok()?)).ok()?)?;
    let big = Biggest::read(std::str::from_utf8(big).ok()?, root)?;
    Some((Front { id: head.id, when: head.when, drive: head.drive, text: String::from_utf8(text.to_vec()).ok()?, big }, head))
}

/// What the page shows. None when there's no whole one, or it's of something else.
pub fn front(folder: &Path, root: &str) -> Option<Front> {
    front_from(&mut File::open(file_for(folder, root)).ok()?, root).map(|(front, _)| front)
}

/// All of it. None unless every part is whole.
pub fn load(folder: &Path, root: &str) -> Option<(Front, Back)> {
    let mut file = File::open(file_for(folder, root)).ok()?;
    let (front, head) = front_from(&mut file, root)?;
    let bytes = part(&mut file, head.back)?;
    let n = |i: usize| Some(u64::from_le_bytes(bytes.get(i * 8..i * 8 + 8)?.try_into().ok()?));
    let mark = Mark { list: n(1)?, next: n(2)? as i64 };
    let (several, tree) = bytes.get(48..)?.split_at_checked(usize::try_from(n(5)?).ok()?.checked_mul(4)?)?;
    let several = several.as_chunks::<4>().0.iter().map(|n| u32::from_le_bytes(*n)).collect();
    let back = Back { tree: unpack(tree)?, whole: n(0)?, mark: (mark.next >= 0).then_some(mark), skipped: n(3)?, unverified: n(4)?, several };
    Some((front, back))
}

/// Puts this scan in the place of the one before.
pub fn save(folder: &Path, root: &str, front: &Front, back: &Back) -> std::io::Result<()> {
    let mut file = vec![0; HEAD];
    file.extend((front.text.len() as u64).to_le_bytes());
    file.extend(front.text.as_bytes());
    file.extend(front.big.text(root).as_bytes());
    let middle = file.len();
    let mark = back.mark.unwrap_or(Mark { list: 0, next: -1 });
    for n in [back.whole, mark.list, mark.next as u64, back.skipped, back.unverified, back.several.len() as u64] {
        file.extend(n.to_le_bytes());
    }
    back.several.iter().for_each(|n| file.extend(n.to_le_bytes()));
    if !pack(&back.tree, &mut file) {
        return Err(std::io::Error::other("Windows wouldn't compress the scan"));
    }
    let of = |bytes: &[u8]| (bytes.len(), sum(bytes));
    let head = Head { id: front.id, when: front.when, drive: front.drive, front: of(&file[HEAD..middle]), back: of(&file[middle..]) };
    file[..HEAD].copy_from_slice(&head.bytes());
    write_private(&file_for(folder, root), &file)
}

#[cfg(test)]
mod tests {
    use super::super::big;
    use super::super::saved::tests::scratch;
    use super::super::tree::{Builder, NONE, none};
    use super::*;

    fn made(id: u64) -> (Front, Back) {
        let mut tree = Builder::new("C:\\");
        let name: Vec<u16> = "a".encode_utf16().collect();
        tree.fill(0, [(&name[..], 1, 2)].into_iter(), none(), 10, 1);
        tree.refused(1);
        let big = Biggest { files: vec![big::File { path: "C:\\caf\u{e9}.mov".into(), bytes: 9 << 30, touched: 7 }], floor: 3, when: 1_800_000_000 };
        let front = Front { id, when: 1_800_000_000, drive: 42, text: "== C:\\ and more\nDONE 02:47\n".into(), big };
        (front, Back { tree: tree.finish(|_| NONE), whole: 1_799_999_999, mark: Some(Mark { list: 5, next: 6 }), skipped: 2, unverified: 1, several: vec![3, 9] })
    }

    #[test]
    fn a_set_comes_back_whole_or_not_at_all() {
        let folder = scratch("latest");
        assert_eq!((front(&folder, "C:\\"), id(&folder, "C:\\")), (None, None));
        let (one, back) = made(new_id());
        save(&folder, "C:\\", &one, &back).unwrap();
        let file = file_for(&folder, "c:");
        assert_eq!(file, folder.join("latest-c.rkl"));
        assert_eq!((front(&folder, "c:"), id(&folder, "c:")), (Some(one.clone()), Some(one.id)));
        let (again, all) = load(&folder, "C:\\").unwrap();
        assert_eq!((again, all.whole, all.mark, all.skipped, all.unverified, all.several), (one.clone(), back.whole, back.mark, 2, 1, vec![3, 9]));
        assert_eq!((all.tree.path(1), all.tree.bytes(0), all.tree.unread, all.tree.denied), ("C:\\a".into(), 10, 1, 1));
        std::fs::copy(&file, folder.join("latest-d.rkl")).unwrap();
        assert_eq!(front(&folder, "D:\\"), None, "it's a scan of C:");
        let whole = std::fs::read(&file).unwrap();
        let middle = HEAD + Head::read(&mut &whole[..]).unwrap().front.0;
        for at in 0..whole.len() {
            let mut bad = whole.clone();
            bad[at] ^= 1;
            for bad in [&bad[..], &whole[..at]] {
                std::fs::write(&file, bad).unwrap();
                assert!(load(&folder, "C:\\").is_none(), "byte {at}");
                // The page has what it needs as long as that part is whole.
                assert_eq!(front(&folder, "C:\\").is_some(), at >= middle, "byte {at}");
            }
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn new_id() -> u64 {
        let (a, b) = (saved::new_id(), saved::new_id());
        assert_ne!(a, b);
        a
    }
}
