//! What a scan found, kept small: one 40-byte record for each folder and each big file. Smaller files aren't kept one
//! by one. They're a total in their folder.
//!
//! The layout is diskray's (MIT, Copyright (c) 2026 Kenshin9977, `src/tree.rs`): flat records, a folder's children side
//! by side, names in big blocks of text, and blocks of a fixed size so nothing is copied as the tree grows. Its record
//! is 48 bytes. Ours leaves out the file's length, the newest change inside, and the file types, which no page shows,
//! and adds the day a folder was made. Counting a hard-linked file once (`settle`) is ours.

use std::ops::Range;

/// Keep lone UTF-16 surrogates distinct. Question marks aren't legal Win32 name characters.
/// Escaping them too keeps the mapping reversible for names written by other systems.
fn append_wide(out: &mut String, name: &[u16]) {
    use std::fmt::Write;
    for ch in char::decode_utf16(name.iter().copied()) {
        match ch {
            Ok('?') => out.push_str("??"),
            Ok(c) => out.push(c),
            Err(e) => { let _ = write!(out, "?u{:04X}", e.unpaired_surrogate()); }
        }
    }
}

pub(super) fn wide_name(name: &[u16]) -> String {
    let mut text = String::with_capacity(name.len());
    append_wide(&mut text, name);
    text
}

pub const NONE: u32 = u32::MAX;

/// 65,536 records to a block, which is 2.6 MB.
const RECORDS_BITS: u32 = 16;
const RECORDS: usize = 1 << RECORDS_BITS;
/// 4 MB of names to a block.
pub(super) const NAMES_BITS: u32 = 22;
pub(super) const NAMES: usize = 1 << NAMES_BITS;

/// A big file, kept by itself. Anything else is a folder.
pub(super) const FILE: u8 = 1;
/// A folder Windows wouldn't let us read. What's inside it isn't counted.
pub(super) const UNREAD: u8 = 2;
/// A big file that's another name for a file counted somewhere else, so it adds nothing here.
pub(super) const LINK: u8 = 4;
/// An unread folder that this account isn't let into, and not one that failed some other way.
pub(super) const DENIED: u8 = 8;

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct Node {
    /// On disk. A folder's holds everything inside it once the tree is finished.
    pub bytes: u64,
    pub parent: u32,
    pub first: u32,
    pub count: u32,
    pub name_at: u32,
    /// Files inside, each counted once.
    pub files: u32,
    /// When it was made and last changed, in seconds since 1970. 0 when Windows didn't say.
    pub made: u32,
    pub touched: u32,
    pub name_len: u16,
    pub flags: u8,
    pub spare: u8,
}

const _: () = assert!(size_of::<Node>() == 40);

/// Records and names, in blocks that never move.
#[derive(Default)]
pub struct Store {
    pub(super) nodes: Vec<Vec<Node>>,
    pub(super) names: Vec<String>,
}

impl Store {
    pub fn len(&self) -> usize {
        self.nodes.len().saturating_sub(1) * RECORDS + self.nodes.last().map_or(0, Vec::len)
    }

    pub(super) fn push(&mut self, node: Node) {
        match self.nodes.last_mut() {
            Some(block) if block.len() < RECORDS => block.push(node),
            _ => {
                let mut block = Vec::with_capacity(RECORDS);
                block.push(node);
                self.nodes.push(block);
            }
        }
    }

    pub(super) fn get(&self, i: u32) -> &Node {
        &self.nodes[(i >> RECORDS_BITS) as usize][i as usize & (RECORDS - 1)]
    }

    pub(super) fn get_mut(&mut self, i: u32) -> &mut Node {
        &mut self.nodes[(i >> RECORDS_BITS) as usize][i as usize & (RECORDS - 1)]
    }

    /// Room for `most` more bytes of name, in one block.
    fn room(&mut self, most: usize) -> &mut String {
        if self.names.last().is_none_or(|block| block.len() + most > NAMES) {
            self.names.push(String::with_capacity(NAMES.max(most)));
        }
        self.names.last_mut().expect("a block was just made")
    }

    pub fn name_text(&mut self, name: &str) -> (u32, u16) {
        let mut len = name.len().min(u16::MAX as usize);
        while !name.is_char_boundary(len) {
            len -= 1;
        }
        let block = self.room(len);
        let at = block.len();
        block.push_str(&name[..len]);
        ((((self.names.len() - 1) as u32) << NAMES_BITS) | at as u32, len as u16)
    }

    /// A name as Windows gives it, turned to text straight into its block.
    fn name_wide(&mut self, name: &[u16]) -> (u32, u16) {
        // One escaped code unit takes at most six bytes.
        let name = &name[..name.len().min(u16::MAX as usize / 6)];
        let block = self.room(name.len() * 6);
        let at = block.len();
        append_wide(block, name);
        let len = block.len() - at;
        ((((self.names.len() - 1) as u32) << NAMES_BITS) | at as u32, len as u16)
    }

    pub fn name(&self, i: u32) -> &str {
        let node = self.get(i);
        let at = node.name_at as usize & (NAMES - 1);
        &self.names[(node.name_at >> NAMES_BITS) as usize][at..at + node.name_len as usize]
    }

    pub fn path(&self, i: u32) -> String {
        let mut parts = vec![];
        let mut at = i;
        while at != 0 {
            parts.push(self.name(at));
            at = self.get(at).parent;
        }
        let mut path = self.name(0).trim_end_matches('\\').to_string();
        if parts.is_empty() {
            return self.name(0).to_string();
        }
        for part in parts.iter().rev() {
            path.push('\\');
            path.push_str(part);
        }
        path
    }

    fn shrink(&mut self) {
        if let Some(block) = self.nodes.last_mut() {
            block.shrink_to_fit();
        }
        if let Some(block) = self.names.last_mut() {
            block.shrink_to_fit();
        }
    }
}

/// A name, as Windows gives it or as the tree has it.
pub trait Name {
    fn put(self, store: &mut Store) -> (u32, u16);
}

impl Name for &[u16] {
    fn put(self, store: &mut Store) -> (u32, u16) {
        store.name_wide(self)
    }
}

impl Name for &str {
    fn put(self, store: &mut Store) -> (u32, u16) {
        store.name_text(self)
    }
}

/// Nothing, for a folder with no folders or no big files in it.
#[cfg(test)]
pub fn none<B>() -> std::iter::Empty<(&'static [u16], B, u32)> {
    std::iter::empty()
}

/// One more name for a file that was counted already: which file, where this name is, and its size on disk. `node` is
/// the folder for a small file, and the file's own record for a big one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Again {
    pub file: u32,
    pub node: u32,
    pub bytes: u64,
}

/// The tree while a scan fills it: the root first, then each folder's children all at once. So a child's number is
/// always higher than its parent's.
pub struct Builder {
    store: Store,
    again: Vec<Again>,
}

impl Builder {
    pub fn new(root: &str) -> Builder {
        let mut store = Store::default();
        let (name_at, name_len) = store.name_text(root);
        store.push(Node { bytes: 0, parent: NONE, first: 0, count: 0, name_at, files: 0, made: 0, touched: 0, name_len, flags: 0, spare: 0 });
        Builder { store, again: vec![] }
    }

    /// What one folder holds, given once: its folders as (name, made, touched), its big files as (name, bytes on disk,
    /// touched), and the total of its smaller files. Gives back where the folders went, in the order given. The big
    /// files come straight after them.
    pub fn fill<N: Name, M: Name>(&mut self, folder: u32, folders: impl Iterator<Item = (N, u32, u32)>, big: impl Iterator<Item = (M, u64, u32)>, bytes: u64, files: u32) -> Range<u32> {
        let first = self.store.len() as u32;
        for (name, made, touched) in folders {
            let (name_at, name_len) = name.put(&mut self.store);
            self.store.push(Node { bytes: 0, parent: folder, first: 0, count: 0, name_at, files: 0, made, touched, name_len, flags: 0, spare: 0 });
        }
        let end = self.store.len() as u32;
        for (name, bytes, touched) in big {
            let (name_at, name_len) = name.put(&mut self.store);
            self.store.push(Node { bytes, parent: folder, first: 0, count: 0, name_at, files: 1, made: 0, touched, name_len, flags: FILE, spare: 0 });
        }
        let count = self.store.len() as u32 - first;
        let me = self.store.get_mut(folder);
        (me.first, me.count, me.bytes, me.files) = (first, count, bytes, files);
        first..end
    }

    /// An explicit file record keeps its allocation even if this name isn't counted.
    pub fn file_bytes(&self, node: u32) -> u64 {
        self.store.get(node).bytes
    }

    pub fn unread(&mut self, folder: u32) {
        self.store.get_mut(folder).flags |= UNREAD;
    }

    /// Unread, because this account isn't let in.
    pub fn refused(&mut self, folder: u32) {
        self.store.get_mut(folder).flags |= UNREAD | DENIED;
    }

    /// When a folder was last changed, by its own word. The list it's in can be a while behind.
    pub fn changed(&mut self, folder: u32, touched: u32) {
        self.store.get_mut(folder).touched = touched;
    }

    /// This big file is another name for one that's counted already.
    pub fn link(&mut self, file: u32) {
        self.store.get_mut(file).flags |= LINK;
    }

    pub fn again(&mut self, more: &mut Vec<Again>) {
        self.again.append(more);
    }

    /// A file with several names is counted once, under the name whose folder comes first in A to Z order. While the
    /// scan ran it was counted where it was met first, which changes from run to run. `first_met` says where that was.
    ///
    /// Windows keeps each name's size up to date only for the name the file was last changed through, so two names can
    /// show different sizes. Attribute the file to the winning name but prefer its verified allocation.
    /// If the metadata check failed, keep the winning entry's size as before.
    fn settle(&mut self, first_met: impl Fn(u32) -> (u32, Option<u64>, Option<u64>)) -> (u64, Vec<u32>) {
        let mut again = std::mem::take(&mut self.again);
        again.sort_unstable_by_key(|a| (a.file, a.node));
        // Where a name is, as text to put in order. A big file's is its own path, so two in one folder still have an order.
        let place = |store: &Store, node: u32| store.path(node);
        for names in again.chunk_by(|a, b| a.file == b.file) {
            let (first, first_bytes, verified) = first_met(names[0].file);
            if first == NONE {
                continue;
            }
            let mut best = (place(&self.store, first), first, names[0].bytes);
            for name in names {
                let at = place(&self.store, name.node);
                if at < best.0 {
                    best = (at, name.node, name.bytes);
                }
            }
            let (_, winner, bytes) = best;
            if winner == first && verified.is_none() {
                continue;
            }
            let bytes = verified.unwrap_or(bytes);
            let was = self.store.get_mut(first);
            if was.flags & FILE != 0 {
                was.flags |= LINK;
            } else {
                (was.bytes, was.files) = (was.bytes.saturating_sub(first_bytes.unwrap_or(bytes)), was.files.saturating_sub(1));
            }
            let now = self.store.get_mut(winner);
            if now.flags & FILE != 0 {
                now.flags &= !LINK;
                if let Some(size) = verified {
                    now.bytes = size;
                }
            } else {
                (now.bytes, now.files) = (now.bytes + bytes, now.files + 1);
            }
        }
        let linked = again.len() as u64;
        let mut several: Vec<u32> = again.into_iter().map(|a| a.file).collect();
        several.dedup();
        (linked, several)
    }

    /// Add every folder up from the bottom. One pass backwards does it, because children come after their parent.
    pub fn finish(self, first_met: impl Fn(u32) -> u32) -> Tree {
        self.finish_with_sizes(|file| (first_met(file), None, None)).0
    }

    /// Keep the first name's allocation separately from a possibly stale winning name.
    /// Also gives back every file that has several names, in order.
    pub fn finish_with_sizes(mut self, first_met: impl Fn(u32) -> (u32, Option<u64>, Option<u64>)) -> (Tree, Vec<u32>) {
        let (linked, several) = self.settle(first_met);
        let mut store = self.store;
        let (mut folders, mut unread, mut denied) = (0, 0, 0);
        for i in (0..store.len() as u32).rev() {
            let node = *store.get(i);
            if node.flags & FILE == 0 {
                folders += 1;
                unread += (node.flags & UNREAD != 0) as u64;
                denied += (node.flags & DENIED != 0) as u64;
            }
            if i > 0 && node.flags & LINK == 0 {
                let parent = store.get_mut(node.parent);
                (parent.bytes, parent.files) = (parent.bytes + node.bytes, parent.files.saturating_add(node.files));
            }
        }
        store.shrink();
        (Tree { store, folders, unread, denied, linked }, several)
    }
}

pub struct Tree {
    pub(super) store: Store,
    pub folders: u64,
    /// Folders that couldn't be read, or not all of them, and how many of those this account isn't let into.
    pub unread: u64,
    pub denied: u64,
    /// Names that weren't counted, because their file was counted under another name.
    pub linked: u64,
}

impl Tree {
    /// Folders and big files together. The root is 0.
    pub fn len(&self) -> usize {
        self.store.len()
    }

    /// On disk, with everything inside it. A name that isn't counted here is 0.
    pub fn bytes(&self, i: u32) -> u64 {
        let node = self.store.get(i);
        if node.flags & LINK != 0 { 0 } else { node.bytes }
    }

    pub fn files(&self, i: u32) -> u64 {
        let node = self.store.get(i);
        if node.flags & LINK != 0 { 0 } else { node.files as u64 }
    }

    pub fn name(&self, i: u32) -> &str {
        self.store.name(i)
    }

    pub fn path(&self, i: u32) -> String {
        self.store.path(i)
    }

    pub fn is_file(&self, i: u32) -> bool {
        self.store.get(i).flags & FILE != 0
    }

    pub fn is_unread(&self, i: u32) -> bool {
        self.store.get(i).flags & UNREAD != 0
    }

    /// When it was made and last changed, in seconds since 1970.
    pub fn dates(&self, i: u32) -> (u32, u32) {
        let node = self.store.get(i);
        (node.made, node.touched)
    }

    /// The folders directly inside a folder.
    pub fn folders_in(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        let node = self.store.get(i);
        (node.first..node.first + node.count).filter(|c| !self.is_file(*c))
    }

    /// The files directly inside a folder, big and small, on disk.
    pub fn loose(&self, i: u32) -> u64 {
        self.bytes(i) - self.folders_in(i).map(|c| self.bytes(c)).sum::<u64>()
    }

    /// Every folder that couldn't be read, and whether that's because this account isn't let in.
    pub fn unread_folders(&self) -> impl Iterator<Item = (String, bool)> + '_ {
        (0..self.len() as u32).filter(|i| self.is_unread(*i)).map(|i| (self.path(i), self.store.get(i).flags & DENIED != 0))
    }

    /// The same, by name only.
    pub fn unread_paths(&self) -> Vec<String> {
        self.unread_folders().map(|(path, _)| path).collect()
    }

    /// What the records and names take in memory.
    pub fn memory(&self) -> usize {
        self.store.nodes.iter().map(|b| b.capacity() * size_of::<Node>()).sum::<usize>() + self.store.names.iter().map(String::capacity).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// C:\ holding a and b. `a` has a big file and 100 bytes of small ones, and `b` has 7 bytes.
    fn small() -> Builder {
        let mut tree = Builder::new("C:\\");
        let (a, b, big) = (wide("a"), wide("b\u{e9}"), wide("big.bin"));
        let at = tree.fill(0, [(&a[..], 10, 20), (&b[..], 30, 40)].into_iter(), none(), 5, 1);
        assert_eq!(at, 1..3);
        tree.fill(1, none(), [(&big[..], 1000, 50)].into_iter(), 100, 3);
        tree.fill(2, none(), none(), 7, 1);
        tree
    }

    #[test]
    fn folders_add_up_from_the_bottom() {
        let mut tree = small();
        tree.unread(2);
        let tree = tree.finish(|_| NONE);
        assert_eq!((tree.len(), tree.folders, tree.unread, tree.linked), (4, 3, 1, 0));
        assert_eq!([0, 1, 2, 3].map(|i| (tree.bytes(i), tree.files(i))), [(1112, 6), (1100, 4), (7, 1), (1000, 1)]);
        assert_eq!([0, 1, 2, 3].map(|i| tree.path(i)), ["C:\\", "C:\\a", "C:\\b\u{e9}", "C:\\a\\big.bin"]);
        assert_eq!((tree.loose(0), tree.loose(1), tree.folders_in(0).collect::<Vec<_>>()), (5, 1100, vec![1, 2]));
        assert_eq!((tree.dates(1), tree.is_file(3), tree.unread_paths()), ((10, 20), true, vec!["C:\\b\u{e9}".to_string()]));
    }

    #[test]
    fn a_file_with_two_names_is_counted_under_the_first_in_order() {
        // File 9 is a small file met first in b, with another name in a. It ends up in a, whichever was met first.
        for first in [1, 2] {
            let mut tree = small();
            let other = if first == 1 { 2 } else { 1 };
            tree.again(&mut vec![Again { file: 9, node: other, bytes: 7 }]);
            let tree = tree.finish(|file| if file == 9 { first } else { NONE });
            let moved = if first == 2 { 7 } else { 0 };
            assert_eq!((tree.bytes(1), tree.bytes(2), tree.linked), (1100 + moved, 7 - moved, 1), "met first in {first}");
            assert_eq!(tree.bytes(0), 1112);
        }
        // A big file's other name is a record of its own that adds nothing, and the two swap if the other comes first.
        let mut tree = Builder::new("C:\\");
        let (a, b, big) = (wide("a"), wide("b"), wide("big.bin"));
        tree.fill(0, [(&a[..], 0, 0), (&b[..], 0, 0)].into_iter(), none(), 0, 0);
        tree.fill(1, none(), [(&big[..], 1000, 0)].into_iter(), 0, 0);
        tree.fill(2, none(), [(&big[..], 1000, 0)].into_iter(), 0, 0);
        // Met first in b (record 4), so a's (record 3) was marked as the other name.
        tree.link(3);
        tree.again(&mut vec![Again { file: 5, node: 3, bytes: 1000 }]);
        let tree = tree.finish(|_| 4);
        assert_eq!([0, 1, 2, 3, 4].map(|i| tree.bytes(i)), [1000, 1000, 0, 1000, 0]);
        assert_eq!((tree.files(0), tree.files(2)), (1, 0));
    }
}

#[cfg(test)]
mod stale_link_regression {
    use super::*;
    #[test]
    fn relocating_a_stale_link_must_not_leave_phantom_bytes() {
        for (original, winner) in [(100, 40), (40, 100), (100, 100)] {
            let mut tree = Builder::new("C:\\");
            let a: Vec<u16> = "a".encode_utf16().collect();
            let b: Vec<u16> = "b".encode_utf16().collect();
            tree.fill(0, [(&a[..], 0, 0), (&b[..], 0, 0)].into_iter(), none(), 0, 0);
            // File 9 was first counted in b; a may report a stale allocation.
            // The separate 20-byte file in b must remain intact in either stale direction.
            tree.fill(1, none(), none(), 0, 0);
            tree.fill(2, none(), none(), original + 20, 2);
            tree.again(&mut vec![Again { file: 9, node: 1, bytes: winner }]);
            let tree = tree.finish_with_sizes(|_| (2, Some(original), None)).0;
            assert_eq!((tree.bytes(1), tree.bytes(2), tree.bytes(0)), (winner, 20, winner + 20));
        }
    }
}
