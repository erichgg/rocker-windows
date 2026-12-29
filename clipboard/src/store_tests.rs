use super::*;

const T0: u64 = 1_800_000_000;
const WEEK: u64 = 7 * 86400;

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let f = std::env::temp_dir().join(format!("desk-clips-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&f);
        Folder(f)
    }
    fn open(&self) -> Store {
        Store::open(&self.0, T0).unwrap()
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    /// Whether these bytes are anywhere in the folder.
    fn has(&self, what: &[u8]) -> bool {
        fs::read_dir(&self.0).unwrap().flatten().any(|f| fs::read(f.path()).unwrap().windows(what.len()).any(|w| w == what))
    }
    fn sides(&self) -> usize {
        fs::read_dir(&self.0).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "clip")).count()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn head(n: u64) -> Head {
    Head { kind: Kind::Text, first: T0, mark: n, from: "Firefox".into(), text: format!("made-up copy number {n}"), size: [9, 0], cut: false, folder: false }
}
fn texts(s: &mut Store) -> Vec<String> {
    s.read().unwrap().into_iter().map(|(_, _, h)| h.text).collect()
}
fn some(s: &mut Store, n: std::ops::Range<u64>) -> Vec<u64> {
    let ids = n.map(|i| s.add(head(i), Side::new(), T0 + i).unwrap()).collect();
    s.settle().unwrap();
    ids
}

#[test]
fn expiry_flushes_the_erasure_in_both_lists_immediately() {
    let f = Folder::new("expire-flush");
    let mut s = f.open();
    some(&mut s, 0..1);
    let before = s.flushes;
    assert_eq!(s.expire(T0 + WEEK, WEEK).unwrap(), 1);
    assert!(!s.check_aside);
    let after = before.map(|n| n + 1);
    assert_eq!(s.flushes, after);
    s.settle().unwrap();
    assert_eq!(s.flushes, after, "no more writes");
    drop(s);
    assert!(f.open().is_empty());
}

#[test]
fn failed_second_flush_retries_the_pair_until_both_succeed() {
    let f = Folder::new("retry-flush");
    let mut s = f.open();
    s.add(head(1), Side::new(), T0).unwrap();
    let before = s.flushes;
    // Windows requires write access for FlushFileBuffers.
    let reader = File::open(f.file(LISTS[1])).unwrap();
    let writer = std::mem::replace(&mut s.lists[1], reader);
    assert!(s.settle().is_err());
    assert_eq!(s.flushes, [before[0] + 1, before[1]]);
    s.lists[1] = writer;
    s.settle().unwrap();
    let after = [before[0] + 2, before[1] + 1];
    assert_eq!(s.flushes, after);
    s.settle().unwrap();
    assert_eq!(s.flushes, after);
}

#[test]
fn it_is_all_there_after_a_restart_and_unreadable_on_the_disk() {
    let f = Folder::new("restart");
    let mut s = f.open();
    let ids = some(&mut s, 0..20);
    let pictured = Head { kind: Kind::Picture, text: String::new(), size: [4, 3], ..head(99) };
    let id = s.add(pictured.clone(), vec![(Part::Small, b"a small made-up picture".to_vec()), (Part::Picture, b"a whole made-up picture".to_vec())], T0 + 50).unwrap();
    s.pin(ids[3], true, T0 + 60).unwrap();
    // The same thing again only moves to the top.
    assert_eq!(s.add(head(5), Side::new(), T0 + 70).unwrap(), ids[5]);
    s.settle().unwrap();
    let before = s.read().unwrap();
    drop(s);
    assert!(!f.has(b"made-up") && !f.has(b"Firefox"), "it's readable on the disk");
    let mut s = f.open();
    assert_eq!(s.health, Health::default());
    assert_eq!(s.read().unwrap(), before);
    assert_eq!(before.len(), 21);
    let state = |i: u64| before.iter().find(|b| b.0 == i).unwrap().1;
    assert!(state(ids[3]).pinned && !state(ids[4]).pinned);
    assert_eq!(state(ids[5]).when, T0 + 70);
    assert_eq!(s.part(id, Part::Picture).unwrap(), b"a whole made-up picture");
    assert_eq!(s.part(id, Part::Small).unwrap(), b"a small made-up picture");
    assert!(s.part(id, Part::Html).is_none() && s.part(ids[0], Part::Small).is_none());
}

#[test]
fn forgotten_things_are_gone_from_every_file() {
    let f = Folder::new("forget");
    let mut s = f.open();
    let ids = some(&mut s, 0..5);
    let sealed: Vec<Vec<u8>> = {
        let b = fs::read(f.file(LISTS[0])).unwrap();
        ids.iter().map(|i| b[s.all[i].at[0] as usize + BODY..][..s.all[i].len as usize].to_vec()).collect()
    };
    assert!(f.has(&sealed[2]));
    let id = s.add(head(9), vec![(Part::Picture, vec![7; 100_000])], T0).unwrap();
    let picture = fs::read(f.file(&format!("{id}.clip"))).unwrap()[50_000..50_032].to_vec();
    assert!(f.has(&picture));
    s.forget(ids[2]).unwrap();
    s.forget(id).unwrap();
    assert!(!f.has(&sealed[2]), "still in a list");
    assert!(!f.has(&picture) && f.sides() == 0, "the picture is still there");
    assert!(f.has(&sealed[1]) && f.has(&sealed[3]));
    drop(s);
    let mut s = f.open();
    assert_eq!((s.len(), s.health.clone()), (4, Health::default()));
    // It can be copied again after that.
    s.add(head(2), Side::new(), T0).unwrap();
    assert_eq!(s.len(), 5);
}

#[test]
fn on_time_and_not_before() {
    let f = Folder::new("time");
    let mut s = f.open();
    let ids = some(&mut s, 0..3);
    s.pin(ids[0], true, T0).unwrap();
    assert_eq!(s.next_due(WEEK), Some(T0 + 1 + WEEK));
    assert_eq!(s.expire(T0 + WEEK, WEEK).unwrap(), 0);
    assert_eq!(s.expire(T0 + 1 + WEEK, WEEK).unwrap(), 1);
    assert_eq!(s.expire(T0 + 99 * WEEK, WEEK).unwrap(), 1);
    assert_eq!(s.len(), 1);
    // An old one gets the whole time again when it's unpinned.
    let late = T0 + 99 * WEEK;
    s.pin(ids[0], false, late).unwrap();
    assert_eq!(s.expire(late + WEEK - 1, WEEK).unwrap(), 0);
    assert_eq!(s.read().unwrap()[0].1.when, T0, "it still says when it was copied");
    assert_eq!(s.expire(late + WEEK, WEEK).unwrap(), 1);
    assert!(s.is_empty() && s.next_due(WEEK).is_none());
}

#[test]
fn one_row_uses_the_other_list_if_damaged() {
    let f = Folder::new("single-row");
    let mut s = f.open();
    let id = some(&mut s, 0..40)[27];
    let at = s.all[&id].at;
    for which in 0..2 {
        put(&mut s.lists[which], at[which] + BODY as u64, &[0; 16]).unwrap();
        assert_eq!(s.one(id), (which == 0).then(|| head(27)));
    }
}

#[test]
fn damage_to_one_list_loses_nothing() {
    let f = Folder::new("damage");
    let mut s = f.open();
    let ids = some(&mut s, 0..12);
    s.pin(ids[4], true, T0).unwrap();
    s.forget(ids[7]).unwrap();
    let whole = s.read().unwrap();
    drop(s);
    let good = LISTS.map(|l| fs::read(f.file(l)).unwrap());
    let size = good[0].len();
    let ruin: Vec<(&str, Box<dyn Fn(&mut Vec<u8>)>)> = vec![
        ("empty", Box::new(|b| b.clear())),
        ("all zeros", Box::new(|b| b.fill(0))),
        ("no key", Box::new(|b| b[..TOP].fill(9))),
        ("half of it", Box::new(move |b| b.truncate(size / 2))),
        ("noise in the middle", Box::new(move |b| b[TOP + 50..TOP + 400].iter_mut().enumerate().for_each(|(i, b)| *b ^= i as u8 | 1))),
        ("noise after the end", Box::new(|b| b.extend((0..5000u32).map(|i| (i * 31) as u8)))),
    ];
    for (name, how) in &ruin {
        for which in 0..2 {
            LISTS.iter().zip(&good).for_each(|(l, b)| fs::write(f.file(l), b).unwrap());
            let mut b = good[which].clone();
            how(&mut b);
            fs::write(f.file(LISTS[which]), &b).unwrap();
            let mut s = f.open();
            assert_eq!(s.read().unwrap(), whole, "{name}, list {which}");
            assert_eq!(s.health.lost, 0, "{name}, list {which}");
            drop(s);
            // And now the other one can go.
            fs::write(f.file(LISTS[1 - which]), b"").unwrap();
            assert_eq!(f.open().read().unwrap(), whole, "{name}, list {which}, wasn't mended");
        }
    }
}

#[test]
fn damage_to_any_byte_never_shows_something_wrong() {
    let f = Folder::new("bytes");
    let mut s = f.open();
    let ids = some(&mut s, 0..2);
    s.forget(ids[0]).unwrap();
    some(&mut s, 2..4);
    let whole = s.read().unwrap();
    drop(s);
    let good = LISTS.map(|l| fs::read(f.file(l)).unwrap());
    // The same byte in both lists, which is as bad as it gets.
    for i in (TOP..good[0].len()).step_by(3) {
        for (l, b) in LISTS.iter().zip(&good) {
            let mut b = b.clone();
            b[i] ^= 0x41;
            fs::write(f.file(l), &b).unwrap();
        }
        let mut s = f.open();
        let now = s.read().unwrap();
        assert!(now.len() >= whole.len() - 1, "byte {i} lost {}", whole.len() - now.len());
        for one in &now {
            let was = whole.iter().find(|w| w.0 == one.0).unwrap_or_else(|| panic!("byte {i} brought {} back", one.0));
            assert_eq!(one.2, was.2, "byte {i}");
        }
    }
}

#[test]
fn cut_off_at_any_moment() {
    let f = Folder::new("cut");
    let mut s = f.open();
    some(&mut s, 0..3);
    let before = fs::read(f.file(LISTS[0])).unwrap();
    some(&mut s, 3..4);
    drop(s);
    let after = fs::read(f.file(LISTS[0])).unwrap();
    // The power goes while the first list is being written, before the second.
    for cut in before.len()..=after.len() {
        fs::write(f.file(LISTS[0]), &after[..cut]).unwrap();
        fs::write(f.file(LISTS[1]), &before).unwrap();
        let mut s = f.open();
        assert_eq!(s.len(), if cut == after.len() { 4 } else { 3 }, "at {cut}");
        // It carries on from there.
        some(&mut s, 7..8);
        let n = s.len();
        drop(s);
        assert_eq!(f.open().len(), n, "after {cut}");
    }
}

#[test]
fn forgetting_is_finished_when_it_was_cut_off() {
    let f = Folder::new("half");
    let mut s = f.open();
    let ids = some(&mut s, 0..3);
    s.add(head(50), vec![(Part::Picture, vec![1; 999])], T0).unwrap();
    let old = LISTS.map(|l| fs::read(f.file(l)).unwrap());
    let (at, len) = (s.all[&ids[1]].at[0] as usize, s.all[&ids[1]].len as usize);
    let sealed = old[0][at + BODY..at + BODY + len].to_vec();
    s.forget(ids[1]).unwrap();
    drop(s);
    let new = fs::read(f.file(LISTS[0])).unwrap();
    // Only the first byte of the state and its check had been written, and nothing in the second list.
    let mut half = old[0].clone();
    half[at + STATE..at + BODY].copy_from_slice(&new[at + STATE..at + BODY]);
    fs::write(f.file(LISTS[0]), &half).unwrap();
    fs::write(f.file(LISTS[1]), &old[1]).unwrap();
    assert!(f.has(&sealed));
    // And a picture whose copy never got into a list.
    let id = *s_ids(&f).last().unwrap();
    fs::copy(f.file(&format!("{id}.clip")), f.file("777.clip")).unwrap();
    let s = f.open();
    assert_eq!(s.len(), 3);
    assert!(!f.has(&sealed), "it wasn't cleared");
    assert_eq!(f.sides(), 1);
}

/// The numbers of the files beside the list, in order.
fn s_ids(f: &Folder) -> Vec<u64> {
    let mut ids: Vec<u64> = fs::read_dir(&f.0).unwrap().flatten().filter_map(|f| number(&f.path())).collect();
    ids.sort();
    ids
}

#[test]
fn what_we_wrote_always_goes_and_what_somebody_else_did_never_does() {
    let f = Folder::new("strangers");
    let mut s = f.open();
    let big = |n| (head(n), vec![(Part::Html, vec![7; 9000])]);
    let (one, side) = big(1);
    let id = s.add(one, side, T0).unwrap();
    drop(s);
    let whole = fs::read(f.file(&format!("{id}.clip"))).unwrap();
    // Not in any list, however much of it got onto the disk, or was cleared before the power went.
    for (n, len) in [(900, whole.len()), (901, 4096), (902, 40), (903, 5), (904, 3), (905, 1), (906, 0)] {
        fs::write(f.file(&format!("{n}.clip")), &whole[..len]).unwrap();
    }
    let mut cleared = whole.clone();
    cleared[..5000].fill(0);
    fs::write(f.file("907.clip"), cleared).unwrap();
    let his = [("3.clip", "his own"), ("1000.clip", "\u{89}PNG"), ("notes.clip", "his"), ("5-notes.locked", "his"), ("letter.locked", "his")];
    let there = || his.iter().all(|(name, text)| fs::read_to_string(f.file(name)).is_ok_and(|t| t == *text));
    his.iter().for_each(|(name, text)| fs::write(f.file(name), text).unwrap());
    let mut s = f.open();
    assert_eq!(s_ids(&f), [id, 3, 1000]);
    // A new one never takes the number, and so the place, of a file of his.
    let (two, side) = big(2);
    assert_eq!(s.add(two, side, T0).unwrap(), 1001);
    s.expire(T0 + WEEK, WEEK).unwrap();
    assert!(there() && s.is_empty());
    let (three, side) = big(3);
    s.add(three, side, T0).unwrap();
    s.wipe().unwrap();
    assert!(there());
    assert_eq!(s_ids(&f), [3, 1000]);
}

#[test]
fn a_full_disk_keeps_what_it_had_and_can_still_forget() {
    let f = Folder::new("full");
    let mut s = f.open();
    let ids = some(&mut s, 0..5);
    for room in [0, 1, 30, 60, 150] {
        ROOM_LEFT.set(Some(room));
        assert!(s.add(head(100), Side::new(), T0).is_err() || room == 150, "room for {room}");
        assert!(s.add(head(101), vec![(Part::Picture, vec![1; 5000])], T0).is_err());
        assert_eq!(f.sides(), 0, "half a picture was left");
        ROOM_LEFT.set(None);
        if room == 150 {
            break;
        }
        assert_eq!(s.len(), 5);
        assert_eq!(texts(&mut s).len(), 5);
        assert_eq!(f.open_again(&mut s), 5);
    }
    ROOM_LEFT.set(Some(0));
    s.pin(ids[0], true, T0).unwrap();
    s.forget(ids[1]).unwrap();
    s.expire(T0 + 99 * WEEK, WEEK).unwrap();
    assert_eq!(texts(&mut s), ["made-up copy number 0"]);
    ROOM_LEFT.set(None);
    // Room again.
    some(&mut s, 100..101);
    drop(s);
    assert_eq!(f.open().len(), 2);
}

impl Folder {
    /// Close it and open it again in the same place.
    fn open_again(&self, s: &mut Store) -> usize {
        let other = Folder::new("full-other");
        let spare = Store::open(&other.0, T0).unwrap();
        drop(std::mem::replace(s, spare));
        *s = self.open();
        s.len()
    }
}

#[test]
fn the_lists_get_smaller_again() {
    let f = Folder::new("shrink");
    let mut s = f.open();
    let big = |n: u64| Head { text: format!("{n} ").repeat(12_000), ..head(n) };
    for n in 0..100 {
        s.add(big(n), Side::new(), T0 + n).unwrap();
    }
    s.pin(5, true, T0).unwrap();
    let size = || fs::metadata(f.file(LISTS[0])).unwrap().len();
    let was = size();
    s.expire(T0 + WEEK + 89, WEEK).unwrap();
    assert!(size() < was / 5, "{was} is {} now", size());
    let left = s.read().unwrap();
    assert_eq!(left.len(), 11);
    some(&mut s, 200..203);
    drop(s);
    let mut s = f.open();
    assert_eq!((s.len(), s.health.clone()), (14, Health::default()));
    assert_eq!(s.read().unwrap()[..11], left);
    assert!(!f.file("a.new").exists());
}

#[test]
fn wiping_leaves_nothing_and_changes_the_key() {
    let f = Folder::new("wipe");
    let mut s = f.open();
    let ids = some(&mut s, 0..4);
    s.pin(ids[0], true, T0).unwrap();
    s.add(head(8), vec![(Part::Picture, vec![3; 9000])], T0).unwrap();
    fs::write(f.file("5-a.clips.locked"), b"old").unwrap();
    let key = s.wrapped.clone();
    s.wipe().unwrap();
    assert!(s.is_empty() && !f.has(&key));
    assert_eq!(f.sides(), 0);
    assert!(!f.file("5-a.clips.locked").exists());
    some(&mut s, 0..2);
    drop(s);
    assert_eq!(f.open().len(), 2);
}

#[test]
fn a_list_windows_cannot_unlock_is_set_aside_and_then_goes() {
    let f = Folder::new("locked");
    let mut s = f.open();
    some(&mut s, 0..4);
    drop(s);
    for l in LISTS {
        let mut b = fs::read(f.file(l)).unwrap();
        for half in [0, TOP / 2] {
            b[half + 60] ^= 1; // inside the wrapped key
            let len = u32_at(&b, half + 8).unwrap() as usize;
            let sum = check(&b[half + 12..half + 12 + len], 0);
            b[half + 12 + len..half + 16 + len].copy_from_slice(&sum.to_le_bytes());
        }
        fs::write(f.file(l), b).unwrap();
    }
    let mut s = f.open();
    assert!(s.health.locked_out && s.is_empty());
    let aside = || fs::read_dir(&f.0).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "locked")).count();
    assert_eq!(aside(), 2);
    some(&mut s, 0..1);
    s.expire(T0 + WEEK - 1, WEEK).unwrap();
    assert_eq!(aside(), 2);
    assert!(s.check_aside);
    s.expire(T0 + WEEK, WEEK).unwrap();
    assert_eq!(aside(), 0);
    assert!(!s.check_aside);
}
