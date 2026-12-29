//! A tree made small enough to keep on disk, with the compressor that's part of Windows (`cabinet.dll`), so no
//! library is added.
//!
//! The packing is diskray's (MIT, Copyright (c) 2026 Kenshin9977, `src/tree/pack.rs` and `src/squeeze.rs`): each field
//! is a column, each column is written a byte at a time (every lowest byte, then every next one), and record numbers
//! are written as the distance to their neighbour. Values that sit side by side are then alike, which a compressor
//! likes far more than one record after another. Reading checks every number, so a damaged one gives nothing, never a
//! tree that doesn't add up.
//!
//! What's ours: it's packed and unpacked 4 MB at a time, so the whole tree is never in memory a second time.

use windows::Win32::Storage::Compression::{COMPRESS_ALGORITHM_XPRESS_HUFF, COMPRESSOR_HANDLE, CloseCompressor, CloseDecompressor, Compress, CreateCompressor, CreateDecompressor, DECOMPRESSOR_HANDLE, Decompress};

use super::tree::{DENIED, FILE, LINK, NAMES, NAMES_BITS, NONE, Node, Store, Tree, UNREAD};

const MARK: &[u8; 4] = b"RKT1";
/// How much is squeezed at a time.
const PIECE: usize = 4 << 20;
/// More records than any drive has. A damaged count is caught here, before memory is asked for.
const MOST: usize = 1 << 27;

/// Packs into `to`, a piece at a time.
struct Out<'a> {
    to: &'a mut Vec<u8>,
    piece: Vec<u8>,
    squeezer: COMPRESSOR_HANDLE,
    ok: bool,
}

impl Out<'_> {
    fn put(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(PIECE) {
            if self.piece.len() + part.len() > PIECE {
                self.flush();
            }
            self.piece.extend_from_slice(part);
        }
    }

    fn byte(&mut self, byte: u8) {
        if self.piece.len() == PIECE {
            self.flush();
        }
        self.piece.push(byte);
    }

    /// A column, a byte at a time: every record's lowest byte, then every record's next one.
    fn column<const W: usize>(&mut self, count: u32, of: impl Fn(u32) -> [u8; W]) {
        for byte in 0..W {
            (0..count).for_each(|i| self.byte(of(i)[byte]));
        }
    }

    fn flush(&mut self) {
        if self.piece.is_empty() || !self.ok {
            self.piece.clear();
            return;
        }
        let from = self.to.len();
        // Room for a piece that won't shrink at all, and the tables the compressor adds to it.
        self.to.resize(from + 8 + self.piece.len() + self.piece.len() / 8 + 4096, 0);
        let mut made = 0;
        // SAFETY: the handle is open, `piece` is read for its length, and the room after `from + 8` is ours to write.
        let done = unsafe { Compress(self.squeezer, Some(self.piece.as_ptr().cast()), self.piece.len(), Some(self.to[from + 8..].as_mut_ptr().cast()), self.to.len() - from - 8, &mut made) };
        self.ok = done.is_ok();
        self.to[from..from + 4].copy_from_slice(&(self.piece.len() as u32).to_le_bytes());
        self.to[from + 4..from + 8].copy_from_slice(&(made as u32).to_le_bytes());
        self.to.truncate(from + 8 + made);
        self.piece.clear();
    }
}

/// Adds the packed tree to `to`. False if Windows wouldn't compress it, and then `to` is as it was.
pub fn pack(tree: &Tree, to: &mut Vec<u8>) -> bool {
    let start = to.len();
    let mut squeezer = COMPRESSOR_HANDLE::default();
    // SAFETY: `squeezer` is where Windows writes the handle, and no memory routines are given.
    if unsafe { CreateCompressor(COMPRESS_ALGORITHM_XPRESS_HUFF, None, &mut squeezer) }.is_err() {
        return false;
    }
    let mut out = Out { to: &mut *to, piece: Vec::with_capacity(PIECE), squeezer, ok: true };
    let (store, count) = (&tree.store, tree.len() as u32);
    out.put(MARK);
    out.put(&count.to_le_bytes());
    out.put(&tree.linked.to_le_bytes());
    out.put(&(store.names.len() as u32).to_le_bytes());
    for block in &store.names {
        out.put(&(block.len() as u32).to_le_bytes());
        out.put(block.as_bytes());
    }
    out.column(count, |i| store.get(i).bytes.to_le_bytes());
    out.column(count, |i| i.wrapping_sub(store.get(i).parent).to_le_bytes());
    out.column(count, |i| store.get(i).first.wrapping_sub(i).to_le_bytes());
    out.column(count, |i| store.get(i).count.to_le_bytes());
    out.column(count, |i| store.get(i).name_at.wrapping_sub(if i == 0 { 0 } else { store.get(i - 1).name_at }).to_le_bytes());
    out.column(count, |i| store.get(i).files.to_le_bytes());
    out.column(count, |i| store.get(i).made.to_le_bytes());
    out.column(count, |i| store.get(i).touched.to_le_bytes());
    out.column(count, |i| store.get(i).name_len.to_le_bytes());
    out.column(count, |i| [store.get(i).flags]);
    out.flush();
    let ok = out.ok;
    // SAFETY: the handle came from CreateCompressor and isn't used again.
    let _ = unsafe { CloseCompressor(squeezer) };
    if !ok {
        to.truncate(start);
    }
    ok
}

/// Unpacks from `from`, a piece at a time. Every read is checked against what's there.
struct In<'a> {
    from: &'a [u8],
    piece: Vec<u8>,
    at: usize,
    unsqueezer: DECOMPRESSOR_HANDLE,
}

impl In<'_> {
    fn next_piece(&mut self) -> Option<()> {
        let (whole, packed) = (u32::from_le_bytes(self.from.get(..4)?.try_into().ok()?) as usize, u32::from_le_bytes(self.from.get(4..8)?.try_into().ok()?) as usize);
        let data = self.from.get(8..8 + packed)?;
        if whole == 0 || whole > PIECE {
            return None;
        }
        self.piece.resize(whole, 0);
        let mut made = 0;
        // SAFETY: the handle is open, `data` is read for its length, and `piece` is `whole` bytes of ours to write.
        unsafe { Decompress(self.unsqueezer, Some(data.as_ptr().cast()), data.len(), Some(self.piece.as_mut_ptr().cast()), whole, Some(&mut made)) }.ok()?;
        (self.from, self.at) = (&self.from[8 + packed..], 0);
        (made == whole).then_some(())
    }

    fn fill(&mut self, into: &mut [u8]) -> Option<()> {
        let mut done = 0;
        while done < into.len() {
            if self.at == self.piece.len() {
                self.next_piece()?;
            }
            let take = (into.len() - done).min(self.piece.len() - self.at);
            into[done..done + take].copy_from_slice(&self.piece[self.at..self.at + take]);
            (done, self.at) = (done + take, self.at + take);
        }
        Some(())
    }

    fn u32(&mut self) -> Option<u32> {
        let mut bytes = [0; 4];
        self.fill(&mut bytes)?;
        Some(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Option<u64> {
        let mut bytes = [0; 8];
        self.fill(&mut bytes)?;
        Some(u64::from_le_bytes(bytes))
    }

    /// A column written by `Out::column`, given back one record at a time.
    fn column<const W: usize>(&mut self, count: usize, mut each: impl FnMut(usize, [u8; W])) -> Option<()> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(count * W).ok()?;
        bytes.resize(count * W, 0);
        self.fill(&mut bytes)?;
        (0..count).for_each(|i| each(i, std::array::from_fn(|byte| bytes[byte * count + i])));
        Some(())
    }
}

/// The tree that `pack` wrote. None if anything about it is wrong.
pub fn unpack(from: &[u8]) -> Option<Tree> {
    let mut unsqueezer = DECOMPRESSOR_HANDLE::default();
    // SAFETY: `unsqueezer` is where Windows writes the handle, and no memory routines are given.
    unsafe { CreateDecompressor(COMPRESS_ALGORITHM_XPRESS_HUFF, None, &mut unsqueezer) }.ok()?;
    let mut read = In { from, piece: vec![], at: 0, unsqueezer };
    let tree = unpack_from(&mut read);
    // SAFETY: the handle came from CreateDecompressor and isn't used again.
    let _ = unsafe { CloseDecompressor(unsqueezer) };
    tree
}

fn unpack_from(read: &mut In) -> Option<Tree> {
    let mut mark = [0; 4];
    read.fill(&mut mark)?;
    let count = read.u32()? as usize;
    if &mark != MARK || count == 0 || count > MOST {
        return None;
    }
    let linked = read.u64()?;
    let mut store = Store::default();
    for _ in 0..read.u32()? {
        let len = read.u32()? as usize;
        if len > NAMES || store.names.len() >= 1 << (32 - NAMES_BITS) {
            return None;
        }
        let mut block = vec![0; len];
        read.fill(&mut block)?;
        store.names.push(String::from_utf8(block).ok()?);
    }
    for _ in 0..count {
        store.push(Node { bytes: 0, parent: 0, first: 0, count: 0, name_at: 0, files: 0, made: 0, touched: 0, name_len: 0, flags: 0, spare: 0 });
    }
    read.column(count, |i, v| store.get_mut(i as u32).bytes = u64::from_le_bytes(v))?;
    read.column(count, |i, v| store.get_mut(i as u32).parent = (i as u32).wrapping_sub(u32::from_le_bytes(v)))?;
    read.column(count, |i, v| store.get_mut(i as u32).first = u32::from_le_bytes(v).wrapping_add(i as u32))?;
    read.column(count, |i, v| store.get_mut(i as u32).count = u32::from_le_bytes(v))?;
    let mut before = 0u32;
    read.column(count, |i, v| {
        before = u32::from_le_bytes(v).wrapping_add(before);
        store.get_mut(i as u32).name_at = before;
    })?;
    read.column(count, |i, v| store.get_mut(i as u32).files = u32::from_le_bytes(v))?;
    read.column(count, |i, v| store.get_mut(i as u32).made = u32::from_le_bytes(v))?;
    read.column(count, |i, v| store.get_mut(i as u32).touched = u32::from_le_bytes(v))?;
    read.column(count, |i, v| store.get_mut(i as u32).name_len = u16::from_le_bytes(v))?;
    read.column(count, |i, [v]| store.get_mut(i as u32).flags = v)?;
    // Nothing may be left over, in this piece or after it.
    if read.at != read.piece.len() || !read.from.is_empty() {
        return None;
    }
    let (mut folders, mut unread, mut denied) = (0, 0, 0);
    for i in 0..count as u32 {
        let node = *store.get(i);
        // The root has no parent, and every other one comes after its own. Children and names are inside what's there.
        let parent = if i == 0 { node.parent == NONE } else { node.parent < i };
        let children = (node.first as usize).checked_add(node.count as usize).is_some_and(|end| end <= count) && (node.count == 0 || node.first > i);
        let at = node.name_at as usize & (NAMES - 1);
        let name = store.names.get((node.name_at >> NAMES_BITS) as usize).is_some_and(|block| block.get(at..at + node.name_len as usize).is_some());
        let file = node.flags & FILE != 0;
        let flags = node.flags <= (FILE | UNREAD | LINK | DENIED) && (file || node.flags & LINK == 0) && !(file && (node.count != 0 || node.flags & UNREAD != 0)) && (node.flags & DENIED == 0 || node.flags & UNREAD != 0);
        if !(parent && children && name && flags) {
            return None;
        }
        folders += !file as u64;
        unread += (node.flags & UNREAD != 0) as u64;
        denied += (node.flags & DENIED != 0) as u64;
    }
    Some(Tree { store, folders, unread, denied, linked })
}

#[cfg(test)]
mod tests {
    use super::super::tree::{Builder, none};
    use super::*;

    fn made(folders: u32) -> Tree {
        let mut tree = Builder::new("C:\\somewhere");
        let names: Vec<Vec<u16>> = (0..folders).map(|i| format!("folder \u{e9}{i}").encode_utf16().collect()).collect();
        let big: Vec<u16> = "big.iso".encode_utf16().collect();
        let at = tree.fill(0, names.iter().map(|n| (&n[..], 7, 9)), [(&big[..], 1 << 30, 11)].into_iter(), 5, 1);
        for i in at.clone() {
            tree.fill(i, none(), none(), i as u64 * 4096, i);
        }
        tree.unread(at.start);
        tree.refused(at.start + 1);
        tree.finish(|_| NONE)
    }

    fn same(a: &Tree, b: &Tree) {
        assert_eq!((a.len(), a.folders, a.unread, a.denied, a.linked), (b.len(), b.folders, b.unread, b.denied, b.linked));
        assert!(a.unread_folders().eq(b.unread_folders()));
        for i in 0..a.len() as u32 {
            assert_eq!((a.path(i), a.bytes(i), a.files(i), a.dates(i), a.is_file(i), a.is_unread(i)), (b.path(i), b.bytes(i), b.files(i), b.dates(i), b.is_file(i), b.is_unread(i)));
            assert_eq!(a.folders_in(i).collect::<Vec<_>>(), b.folders_in(i).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_tree_comes_back_the_same_and_a_damaged_one_never_does() {
        let tree = made(3);
        let mut packed = b"before".to_vec();
        assert!(pack(&tree, &mut packed));
        let packed = &packed[6..];
        same(&unpack(packed).unwrap(), &tree);
        // Cut short anywhere, it's nothing. A changed byte is what the saved file's checksum is for.
        for end in 0..packed.len() {
            assert!(unpack(&packed[..end]).is_none(), "cut at {end}");
        }
        let mut longer = packed.to_vec();
        longer.push(0);
        assert!(unpack(&longer).is_none());
    }

    #[test]
    fn a_big_tree_takes_more_than_one_piece_and_packs_small() {
        // 200,000 folders is 8 MB of records and 3 MB of names.
        let tree = made(200_000);
        let mut packed = vec![];
        assert!(pack(&tree, &mut packed));
        assert!(packed.len() < tree.memory() / 4, "{} packed from {}", packed.len(), tree.memory());
        same(&unpack(&packed).unwrap(), &tree);
    }
}
