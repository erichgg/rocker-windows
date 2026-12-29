//! Brings a saved scan up to date by reading only the folders that changed since, which the drive's own list of changes
//! names (`journal`). Everything else is copied from the saved tree. What comes out is what a whole scan would find:
//! `the_same_as_a_whole_scan` makes hundreds of changes to made-up folders and checks that.
//!
//! It runs on one thread. It's for a few thousand folders, and a whole scan is quicker than this for most of a drive.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;

use windows::Win32::Foundation::ERROR_ACCESS_DENIED;

use super::big::{self, Biggest};
use super::journal::{Changes, Drive, Mark, Now};
use super::names::Names;
use super::tree::{Builder, DENIED, FILE, LINK, NONE, Tree, UNREAD};
use super::walk::{BIG, Entry, Fail, Looked, NUMBERED, Place, READ, Sub, cluster, is_link, joined, look, number_of, one_name, open_folder, open_itself, place_in_table, shown};

/// What's known from last time.
pub struct Before {
    pub tree: Tree,
    pub big: Biggest,
    /// Every file that had several names, in order.
    pub several: Vec<u32>,
    pub mark: Mark,
}

/// What a whole scan would have found, and how little had to be read for it.
pub struct After {
    pub tree: Tree,
    pub big: Biggest,
    pub several: Vec<u32>,
    pub read: u64,
    /// Journal endpoint from before any of these folders were read.
    pub mark: Mark,
}

/// Why it can't be done this way. A whole scan always can. Whenever this isn't sure of coming out the same as one, it
/// says so and doesn't try.
#[derive(Debug, PartialEq)]
pub enum Whole {
    /// The list of changes doesn't go back that far, or there isn't one.
    Lost,
    /// So much changed that a whole scan is quicker.
    TooMuch,
    /// Enough of the biggest files went that what comes after them isn't known.
    NoNext,
    /// A folder that could be listed can't be now, or the other way round.
    Access,
    /// Windows wouldn't say something that has to be known.
    Unsure,
    /// What was kept from last time is damaged.
    Damaged,
    /// It's of another drive, which had this letter before.
    OtherDrive,
    /// It says it's from the future, so the clock was changed and its dates can't be gone by.
    Clock,
    /// The whole drive hasn't been read for a while.
    Old,
    /// The top folder can't be read now.
    Top(Fail),
    Stopped,
}

/// A folder to do something about, and the ones inside it on the way to others. The first is the top folder.
#[derive(Default)]
struct Want {
    inside: HashMap<String, usize>,
    /// Its path from the top folder, when it has to be read again.
    read: Option<Vec<u16>>,
    /// The biggest files that were directly in it.
    big: Vec<big::File>,
}

struct Wants(Vec<Want>);

impl Wants {
    /// The place for a folder, made if it isn't there. Windows gives both sides the names as they're stored, so they
    /// match letter for letter.
    fn at(&mut self, path: &str) -> usize {
        path.split('\\').filter(|part| !part.is_empty()).fold(0, |at, part| {
            if let Some(next) = self.0[at].inside.get(part) {
                return *next;
            }
            self.0.push(Want::default());
            let next = self.0.len() - 1;
            self.0[at].inside.insert(part.into(), next);
            next
        })
    }

    fn read(&mut self, path: Vec<u16>) {
        let at = self.at(&super::tree::wide_name(&path));
        self.0[at].read = Some(path);
    }
}

/// One folder on its way into the new tree.
struct Next {
    node: u32,
    /// Where it was in the old tree. None for one that's new, and then all of it is read.
    old: Option<u32>,
    want: Option<usize>,
    /// Its path from the top folder. Only for a new one: the others don't need it, or have it in `want`.
    path: Option<Vec<u16>>,
}

struct Reading<'a> {
    names: Names,
    several: HashSet<u32>,
    linked: &'a HashSet<u128>,
    floor: u64,
    called: String,
    /// The biggest files found in what was read.
    big: Vec<big::File>,
    big_size: u64,
    /// There's a file that may have several names, and Windows won't say which.
    unsure: bool,
}

/// What a folder's own files come to.
#[derive(Default)]
struct Files {
    bytes: u64,
    count: u32,
    /// Those with a place of their own: name, size, date, and whether they're counted somewhere else.
    big: Vec<(Vec<u16>, u64, u32, bool)>,
}

impl Reading<'_> {
    fn file(&mut self, folder: &[u16], entry: &Entry, into: &mut Files) {
        let mut bytes = entry.bytes;
        let (mut elsewhere, mut touched) = (false, entry.touched);
        if let Some(number) = place_in_table(entry.id)
            && (self.several.contains(&number) || self.linked.contains(&u128::from(entry.id)))
        {
            let at = joined_from_top(folder, entry.name);
            // If it went while it was being asked about, the list of changes will say so next time.
            let path = self.names.path(&at);
            if let Some(counted) = self.names.counted(&path, entry.id, entry.kind) {
                (bytes, touched) = counted.now.unwrap_or((bytes, touched));
                elsewhere = counted.at != at;
                if counted.several { self.several.insert(number) } else { self.several.remove(&number) };
            } else {
                self.unsure |= self.names.still(&path, entry.id);
            }
        }
        if bytes >= self.big_size {
            into.big.push((entry.name.to_vec(), bytes, touched, elsewhere));
        } else if !elsewhere {
            into.bytes += bytes;
            into.count += 1;
        }
        if !elsewhere && bytes >= self.floor.max(1) {
            if self.big.len() >= 2 * big::KEPT {
                let mut top = Biggest { files: std::mem::take(&mut self.big), floor: self.floor, when: 0 };
                top.tidy();
                self.floor = top.floor;
                self.big = top.files;
            }
            self.big.push(big::File { path: shown(&self.called, &joined_from_top(folder, entry.name)), bytes, touched });
        }
    }
}

fn joined_from_top(folder: &[u16], name: &[u16]) -> Vec<u16> {
    if folder.is_empty() { name.to_vec() } else { joined(folder, name) }
}

/// Where the drive's list of changes is now. Ask before a scan starts, so what changes while it runs is read next time.
pub fn mark(place: &Place) -> Option<Mark> {
    Drive::open(&place.path)?.mark()
}

pub struct Ask<'a> {
    #[cfg(test)]
    pub fixture: bool,
    pub place: &'a Place,
    /// Where the scan will be saved. Only used to identify a refused parent.
    pub saved: Option<&'a std::path::Path>,
    /// What the top folder is called in the tree.
    pub called: &'a str,
    pub big: u64,
    /// More folders than this, and a whole scan is quicker.
    pub most: usize,
}

impl<'a> Ask<'a> {
    pub fn new(place: &'a Place, called: &'a str, tree: &Tree) -> Ask<'a> {
        // Measured on C: a folder read here takes one thread about as long as it does in a whole scan, and that has 12.
        Ask { #[cfg(test)] fixture: false, place, saved: None, called, big: BIG, most: (tree.folders as usize / 10).max(2000) }
    }

    /// The same limit the scan had for keeping a file by itself.
    pub fn with_big(self, big: u64) -> Ask<'a> {
        Ask { big, ..self }
    }
}

/// `stop` is asked now and then, and ends it early.
pub fn refresh(ask: &Ask, before: Before, stop: &mut dyn FnMut() -> bool) -> Result<After, Whole> {
    let Place { path: top, known, .. } = ask.place;
    use super::journal::{Gap, Lookup};
    let mut drive = Drive::open(top).ok_or(Whole::Top(Fail::NotThere))?;
    let Before { tree: old, big, several, .. } = before;
    let mut deleted = None;
    let (mut changes, mark, mut names, mut wants) = 'journal: loop {
        let (changes, mark) = drive.read_since(before.mark, ask.most, stop,
            #[cfg(test)] ask.fixture.then(|| tests::fixture_ids(ask.place))).map_err(|gap| match gap {
            Gap::Lost => Whole::Lost,
            Gap::TooMuch => Whole::TooMuch,
            Gap::Stopped => Whole::Stopped,
        })?;
        let mut names = Names::new(drive, ask.place, ask.big);
        if access_changed(&changes, &mut names, &old) {
            return Err(Whole::Access);
        }
        let mut wants = Wants(vec![Want::default()]);
        for (i, folder) in changes.inside.iter().enumerate() {
            // One that's gone needs nothing: the folder it was in changed too.
            let path = match names.drive.changed_parent(*folder) {
                Ok(path) => path,
                Err(Lookup::Denied) if deleted == Some(*folder) => None,
                Err(Lookup::Denied) if deleted.is_none() => {
                    if stop() { return Err(Whole::Stopped); }
                    deleted = ask.saved.and_then(|saved| names.drive.deleted_parent(saved));
                    if deleted != Some(*folder) { return Err(Whole::Unsure); }
                    // The check itself changes the journal. Read from the original mark once more
                    // so we include concurrent changes and don't trigger this check again ourselves.
                    drive = names.drive;
                    continue 'journal;
                }
                Err(_) => return Err(Whole::Unsure),
            };
            if let Some(path) = path {
                // A pre-escape snapshot may spell this path with replacement characters.
                if path.iter().any(|c| (0xd800..=0xdfff).contains(c)) && String::from_utf16(&path).is_err()
                    && folder_at(&old, &String::from_utf16_lossy(&path)).is_some() {
                    return Err(Whole::Unsure);
                }
                wants.read(path);
            }
            if i % 1000 == 0 && stop() {
                return Err(Whole::Stopped);
            }
        }
        break (changes, mark, names, wants);
    };
    let mut several: HashSet<u32> = several.into_iter().collect();
    let mut block = vec![0u64; READ / 8];
    let cluster = cluster(top);
    from_out_of_sight(ask, &mut changes, &mut names, &mut block, cluster, stop)?;

    // A file is counted under the name whose folder comes first, so moving a folder can change that for any file in it
    // that has another name somewhere else. The folder with that other name didn't change, and has to be read too.
    let mut moved: Vec<Vec<u16>> = vec![];
    for folder in changes.new.iter().filter(|_| !several.is_empty()) {
        // A move can hide the name we counted last time without changing the file.
        // If we can't check the moved tree, we don't know which other names to recount.
        let there = match names.drive.ask(*folder) {
            Now::Here(there) => there,
            Now::Refused if !changes.made.contains(folder) => return Err(Whole::Unsure),
            _ => continue,
        };
        if let Some(path) = names.drive.place(&there).ok_or(Whole::Unsure)?
            // What a new junction or mounted drive leads to isn't in here. A whole scan passes it by too.
            && !is_link(&there).ok_or(Whole::Unsure)?
        {
            moved.push(path);
        }
    }
    let mut seen: HashSet<Vec<u16>> = moved.iter().cloned().collect();
    while let Some(folder) = moved.pop() {
        if seen.len() > ask.most {
            return Err(Whole::TooMuch);
        }
        if seen.len() % 256 == 0 && stop() {
            return Err(Whole::Stopped);
        }
        let whole = names.path(&folder);
        let mut shared = vec![];
        let Looked { subs, done, .. } = look(&whole, &NUMBERED, &mut block, known, cluster, &AtomicU64::new(0), stop, &mut |entry| {
            if place_in_table(entry.id).is_some_and(|number| several.contains(&number)) {
                shared.push(joined(&whole, entry.name));
            }
        });
        if done == Err(995) { return Err(Whole::Stopped); }
        if done.is_err() { return Err(Whole::Unsure); }
        for file in shared {
            // One that went meanwhile is among the changes next time.
            let folders = open_itself(&file).ok().and_then(|there| names.folders(&there));
            folders.unwrap_or_default().into_iter().for_each(|folder| wants.read(folder));
        }
        moved.extend(subs.iter().map(|sub| joined_from_top(&folder, &sub.name)).filter(|sub| seen.insert(sub.clone())));
    }
    let mut gone = vec![];
    for (i, file) in with_several(&changes, &several).enumerate() {
        // Which name it's counted under can change with any of them, so every folder with one is read.
        // It can be moved or deleted between being found and being asked, and then it's asked again.
        let mut tries = 3;
        loop {
            match find(&changes, &mut names, file) {
                Now::Here(there) => match names.folders(&there) {
                    Some(folders) => folders.into_iter().for_each(|folder| wants.read(folder)),
                    None if tries > 0 => {
                        tries -= 1;
                        continue;
                    }
                    None => return Err(Whole::Unsure),
                },
                Now::Gone => gone.extend(u64::try_from(file).ok().and_then(place_in_table)),
                // One the last scan met at most one name of, that no scan meets by a new name either, counts as it did. If
                // that one name went, the folder it was in is read again anyway.
                Now::Refused => {
                    let had_several = u64::try_from(file).ok().and_then(place_in_table).is_none_or(|number| several.contains(&number));
                    if had_several || met_at(&changes, &mut names, file) != Some(None) {
                        return Err(Whole::Unsure);
                    }
                }
            }
            break;
        }
        if i % 1000 == 0 && stop() {
            return Err(Whole::Stopped);
        }
    }
    // Another file can have its number now. If that one has several names, it's among the changes too.
    for number in gone {
        several.remove(&number);
    }
    // Windows doesn't say when one it won't list has changed.
    for folder in known.keys() {
        let whole = String::from_utf16_lossy(top).to_lowercase();
        if let Some(rest) = folder.strip_prefix(whole.trim_end_matches('\\')) {
            let path: Option<Vec<u16>> = as_stored(&old, rest).map(|p| p.encode_utf16().collect());
            path.into_iter().for_each(|p| wants.read(p));
        }
    }
    if wants.0.iter().filter(|w| w.read.is_some()).count() > ask.most {
        return Err(Whole::TooMuch);
    }
    for file in big.files {
        let folder = file.path.rsplit_once('\\').map_or("", |(folder, _)| folder);
        let under = folder.get(ask.called.trim_end_matches('\\').len()..).unwrap_or_default();
        let at = wants.at(under);
        wants.0[at].big.push(file);
    }

    let mut reading = Reading { names, several, linked: &changes.linked, floor: big.floor, called: ask.called.into(), big: vec![], big_size: ask.big, unsure: false };
    let mut new = Builder::new(ask.called);
    let mut line = vec![Next { node: 0, old: Some(0), want: Some(0), path: None }];
    let mut read = 0u64;
    let mut visited = 0usize;
    while let Some(next) = line.pop() {
        visited += 1;
        if visited % 1024 == 0 && stop() { return Err(Whole::Stopped); }
        let again = next.path.or_else(|| next.want.and_then(|w| wants.0[w].read.take()));
        let Some(path) = again else {
            // Nothing changed in it, so it's as it was.
            let old_node = next.old.expect("one that's new is always read");
            if let Some(want) = next.want {
                reading.big.append(&mut wants.0[want].big);
            }
            let first = copy(&old, old_node, &mut new, next.node);
            for (i, folder) in old.folders_in(old_node).enumerate() {
                let want = next.want.and_then(|w| wants.0[w].inside.get(old.name(folder)).copied());
                line.push(Next { node: first + i as u32, old: Some(folder), want, path: None });
            }
            continue;
        };
        read += 1;
        if read % 256 == 0 && stop() {
            return Err(Whole::Stopped);
        }
        let mut files = Files::default();
        let whole = reading.names.path(&path);
        let Looked { subs, own, touched, done } = look(&whole, &NUMBERED, &mut block, known, cluster, &AtomicU64::new(0), stop, &mut |entry| reading.file(&path, &entry, &mut files));
        if done == Err(995) { return Err(Whole::Stopped); }
        if reading.unsure {
            return Err(Whole::Unsure);
        }
        match done {
            Err(code) if next.node == 0 && subs.is_empty() => return Err(Whole::Top(Fail::Unreadable(code))),
            Err(code) if code == ERROR_ACCESS_DENIED.0 => new.refused(next.node),
            Err(_) => new.unread(next.node),
            Ok(()) => {}
        }
        touched.into_iter().for_each(|when| new.changed(next.node, when));
        let at = new.fill(next.node, subs.iter().map(|s| (&s.name[..], s.made, s.touched)), files.big.iter().map(|(name, bytes, touched, _)| (&name[..], *bytes, *touched)), files.bytes + own, files.count);
        for (node, (.., elsewhere)) in (at.end..).zip(&files.big) {
            if *elsewhere {
                new.link(node);
            }
        }
        let was: HashMap<&str, u32> = next.old.map(|o| old.folders_in(o).map(|f| (old.name(f), f)).collect()).unwrap_or_default();
        for (node, Sub { id, name, .. }) in at.zip(subs) {
            let text = super::tree::wide_name(&name);
            // One with the same name isn't the same folder if this one was made or moved here since.
            let old = was.get(&text[..]).copied().filter(|_| !changes.new.contains(&u128::from(id)));
            let want = old.and(next.want).and_then(|w| wants.0[w].inside.get(&text).copied());
            line.push(Next { node, old, want, path: old.is_none().then(|| joined_from_top(&path, &name)) });
        }
    }
    let Reading { several, big: found, floor, .. } = reading;
    let mut big = Biggest { files: found, floor, when: 0 };
    big.tidy();
    if !big.enough() {
        return Err(Whole::NoNext);
    }
    let mut tree = new.finish(|_| NONE);
    // Only a whole scan meets every name, so this is how many there were at the last one.
    tree.linked = old.linked;
    let mut several: Vec<u32> = several.into_iter().collect();
    several.sort_unstable();
    Ok(After { tree, big, several, read, mark })
}

/// Whether there's a folder that can be listed now and couldn't be at the last scan, or the other way round. Files in it
/// that have another name somewhere else can then start or stop being counted there, and nothing says which. When only
/// who may open it changed, and not whether this account can list it, no size depends on that. Whatever can't be told
/// counts as changed.
fn access_changed(changes: &Changes, names: &mut Names, old: &Tree) -> bool {
    let locks: Vec<u128> = changes.locks.difference(&changes.made).copied().collect();
    let mut ways = HashMap::new();
    locks.into_iter().any(|folder| match find(changes, names, folder) {
        Now::Gone => false,
        // It's shut. That's nothing new when it was at the last scan too, or when a scan never gets this far anyway.
        Now::Refused => match met_at(changes, names, folder) {
            None => true,
            Some(None) => false,
            Some(Some(path)) => {
                let was = folder_at(old, &super::tree::wide_name(&path));
                changes.new.contains(&folder) || was_moved(changes, names, &mut ways, above(&path)) || was.is_none_or(|was| old.store.get(was).flags & DENIED == 0)
            }
        },
        Now::Here(there) => {
            let path = match names.drive.place(&there) {
                None => return true,
                Some(None) => return false,
                Some(Some(path)) => path,
            };
            // What a link leads to is never read through it.
            match is_link(&there) {
                None => return true,
                Some(true) => return false,
                Some(false) => {}
            }
            let gets_there = names.met_on_the_way(&path);
            was_moved(changes, names, &mut ways, &path) || match folder_at(old, &super::tree::wide_name(&path)) {
                // No scan got to it, then or now.
                None => gets_there,
                Some(was) => !gets_there || match open_folder(&names.path(&path)) {
                    Ok(_) => old.is_unread(was),
                    Err(code) => code != ERROR_ACCESS_DENIED.0 || old.store.get(was).flags & DENIED == 0,
                },
            }
        }
    })
}

/// Whether a folder, or one that it's in, was moved since, so it isn't where the last scan had it. One that Windows won't
/// say it of counts as moved.
fn was_moved(changes: &Changes, names: &Names, ways: &mut HashMap<Vec<u16>, bool>, path: &[u16]) -> bool {
    if path.is_empty() {
        return false;
    }
    if let Some(known) = ways.get(path) {
        return *known;
    }
    let itself = open_itself(&names.path(path)).ok().and_then(|there| number_of(&there)).is_none_or(|number| {
        let number = u128::from(number);
        changes.new.contains(&number) && !changes.made.contains(&number)
    });
    let moved = itself || was_moved(changes, names, ways, above(path));
    ways.insert(path.to_vec(), moved);
    moved
}

/// The folder something is in, from the top folder.
fn above(path: &[u16]) -> &[u16] {
    &path[..path.iter().rposition(|c| *c == u16::from(b'\\')).unwrap_or(0)]
}

/// What a number leads to, asked for by its path too when Windows won't open it by its number. It can also go while it's
/// being asked about, and the next answer says so.
fn find(changes: &Changes, names: &mut Names, number: u128) -> Now {
    for _ in 0..3 {
        match names.drive.ask(number) {
            Now::Refused => {}
            known => return known,
        }
    }
    let id = u64::try_from(number).unwrap_or(0);
    for inside in changes.within.get(&number).into_iter().flatten() {
        if let Some(folder) = names.drive.find(*inside)
            && let Some(Some(name)) = names.called(&folder, id)
            && let Ok(there) = open_itself(&names.path(&joined_from_top(&folder, &name)))
            && number_of(&there) == Some(id)
        {
            return Now::Here(there);
        }
    }
    Now::Refused
}

/// Where a scan meets something Windows won't open, of the places the list of changes has for it. The outer None is for when
/// it can't be told, and the inner one for when no scan meets it in any.
fn met_at(changes: &Changes, names: &mut Names, number: u128) -> Option<Option<Vec<u16>>> {
    let id = u64::try_from(number).ok()?;
    for inside in changes.within.get(&number)? {
        if let Some(folder) = names.drive.folder(*inside)?
            && let Some(folder) = names.drive.under(&folder)
            && names.listed(&folder)
            && let Some(name) = names.called(&folder, id)?
        {
            return Some(Some(joined_from_top(&folder, &name)));
        }
    }
    Some(None)
}

/// The folder at this path in the last scan, letter for letter.
fn folder_at(tree: &Tree, path: &str) -> Option<u32> {
    path.split('\\').filter(|part| !part.is_empty()).try_fold(0, |at, part| tree.folders_in(at).find(|f| tree.name(*f) == part))
}

/// More files than this to ask about one at a time, and a whole scan is quicker.
const ASKED: usize = 100_000;

/// What was moved here from a folder no scan could list, or from one that's gone, which can't be asked. Any file in it can
/// have another name somewhere else that's counted already, and nothing said so when it was moved. So each is asked, and
/// the ones with several names join those that were given one.
fn from_out_of_sight(ask: &Ask, changes: &mut Changes, names: &mut Names, block: &mut [u64], cluster: u64, stop: &mut dyn FnMut() -> bool) -> Result<(), Whole> {
    let mut left = std::mem::take(&mut changes.left);
    // What was in a folder made since then was made or moved since then too, and is met as that.
    let mut from: Vec<u128> = left.keys().filter(|from| !changes.made.contains(from) && !names.drive.find(**from).is_some_and(|at| names.listed(&at))).copied().collect();
    let (mut looked, mut asked) = (0, 0);
    while let Some(one) = from.pop() {
        for moved in left.remove(&one).unwrap_or_default() {
            if changes.files.contains(&moved) {
                // A single file can be asked for all of its names.
                changes.linked.insert(moved);
                continue;
            }
            // What was moved on out of this one came from out of sight too.
            from.push(moved);
            let Now::Here(there) = names.drive.ask(moved) else { continue };
            let Some(at) = names.drive.place(&there).ok_or(Whole::Unsure)? else { continue };
            if is_link(&there).ok_or(Whole::Unsure)? || !names.listed(&at) {
                continue;
            }
            let mut folders = vec![(moved, names.path(&at))];
            while let Some((number, folder)) = folders.pop() {
                looked += 1;
                if looked > ask.most || asked > ASKED {
                    return Err(Whole::TooMuch);
                }
                if looked % 64 == 0 && stop() {
                    return Err(Whole::Stopped);
                }
                let Looked { subs, done, .. } = look(&folder, &NUMBERED, block, &ask.place.known, cluster, &AtomicU64::new(0), stop, &mut |entry| {
                    asked += 1;
                    // One Windows won't say it of is asked again by its number, and then it has to.
                    if asked <= ASKED && one_name(&joined(&folder, entry.name)) != Some(true) {
                        changes.files.insert(entry.id.into());
                        changes.linked.insert(entry.id.into());
                        changes.within.entry(entry.id.into()).or_default().insert(number);
                    }
                });
                if done == Err(995) { return Err(Whole::Stopped); }
                for sub in subs {
                    from.push(sub.id.into());
                    folders.push((sub.id.into(), joined(&folder, &sub.name)));
                }
            }
        }
    }
    Ok(())
}

/// The changed files that have, had, or were just given several names.
fn with_several<'a>(changes: &'a Changes, several: &'a HashSet<u32>) -> impl Iterator<Item = u128> + 'a {
    let known = |file: &&u128| u64::try_from(**file).ok().and_then(place_in_table).is_some_and(|n| several.contains(&n));
    changes.files.iter().filter(move |file| changes.linked.contains(file) || known(file)).copied()
}

/// A path in small letters, the way the tree has it.
fn as_stored(tree: &Tree, small: &str) -> Option<String> {
    let (mut at, mut path) = (0, String::new());
    for part in small.split('\\').filter(|p| !p.is_empty()) {
        at = tree.folders_in(at).find(|f| tree.name(*f).to_lowercase() == part)?;
        if !path.is_empty() {
            path.push('\\');
        }
        path.push_str(tree.name(at));
    }
    Some(path)
}

/// Copies what's directly in a folder that hasn't changed. Gives back where its first folder went.
fn copy(old: &Tree, from: u32, new: &mut Builder, to: u32) -> u32 {
    let node = *old.store.get(from);
    let children = || node.first..node.first + node.count;
    let folders = children().filter(|c| !old.is_file(*c)).map(|c| (old.name(c), old.store.get(c).made, old.store.get(c).touched));
    let files = || children().filter(|c| old.is_file(*c));
    let (in_them, counted) = children().fold((0, 0), |(bytes, files), c| (bytes + old.bytes(c), files + old.files(c)));
    let own = (node.bytes.saturating_sub(in_them), (node.files as u64).saturating_sub(counted) as u32);
    let at = new.fill(to, folders, files().map(|c| (old.name(c), old.store.get(c).bytes, old.store.get(c).touched)), own.0, own.1);
    for (place, c) in (at.end..).zip(files()) {
        debug_assert!(old.store.get(c).flags & FILE != 0);
        if old.store.get(c).flags & LINK != 0 {
            new.link(place);
        }
    }
    if node.flags & DENIED != 0 {
        new.refused(to);
    } else if node.flags & UNREAD != 0 {
        new.unread(to);
    }
    new.changed(to, node.touched);
    at.start
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::saved::tests::scratch;
    use super::super::walk::{How, Progress, Walked, walk};
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    const LIMIT: u64 = 128 << 10;

    fn whole(root: &Path) -> Walked {
        let how = How { threads: Some(3), big: LIMIT, called: Some("C:\\".into()), ..How::default() };
        walk(root.to_str().unwrap(), &how, &Progress::default(), &mut || {}).unwrap()
    }

    fn mark(root: &Path) -> Option<Mark> {
        super::mark(&Place::of(root.to_str().unwrap(), &[]).unwrap())
    }

    fn before(w: Walked, mark: Mark) -> Before {
        Before { tree: w.tree, big: w.big, several: w.several, mark }
    }

    /// Include files with another name and unlistable children known by their parents' listings.
    pub(super) fn fixture_ids(place: &Place) -> HashSet<u128> {
        let mut ids = HashSet::from([u128::from(number_of(&open_itself(&place.path).unwrap()).unwrap())]);
        let mut folders = vec![place.path.clone()];
        let mut block = vec![0; READ / 8];
        while let Some(path) = folders.pop() {
            let listing = look(&path, &NUMBERED, &mut block, &place.known, 1, &AtomicU64::new(0), &mut || false, &mut |entry| { ids.insert(entry.id.into()); });
            for sub in listing.subs {
                if ids.insert(u128::from(sub.id)) { folders.push(joined(&path, &sub.name)); }
            }
        }
        ids
    }

    #[test]
    fn a_denied_parent_outside_the_test_drive_still_needs_proof() {
        let root = scratch("refresh-denied-outside");
        let old = before(whole(&root), Mark { list: 0, next: -4 });
        let place = Place::of(root.to_str().unwrap(), &[]).unwrap();
        let ask = Ask::new(&place, root.to_str().unwrap(), &old.tree);
        assert_eq!(refresh(&ask, old, &mut || false).err(), Some(Whole::Unsure));
        fs::remove_dir_all(root).unwrap();
    }

    fn again(root: &Path, before: Before) -> Result<After, Whole> {
        // The rest of the PC is busy too, so the test never gives up because of that.
        let ask = Ask { fixture: true, saved: root.parent(), place: &Place::of(root.to_str().unwrap(), &[]).unwrap(), called: "C:\\", big: LIMIT, most: 10_000_000 };
        refresh(&ask, before, &mut || false)
    }

    /// Everything the tree says: each folder and each big file with what it comes to, how many files, its dates, and
    /// whether it couldn't be read, why, or is another name for a file. Nobody can ask an unread folder when it changed.
    fn all_of(tree: &Tree) -> BTreeMap<String, (u64, u64, u32, Option<u32>, u8)> {
        let one = |i: u32| {
            let (made, touched) = tree.dates(i);
            let asked = !tree.is_file(i) && !tree.is_unread(i);
            (tree.path(i), (tree.bytes(i), tree.files(i), made, asked.then_some(touched), tree.store.get(i).flags))
        };
        (0..tree.len() as u32).map(one).collect()
    }

    /// Fails with the first thing that differs, which says more than two whole trees would.
    pub fn same(round: &str, now: (&Tree, &[big::File], &[u32]), scan: (&Tree, &[big::File], &[u32])) {
        let (a, b) = (all_of(now.0), all_of(scan.0));
        for path in a.keys().chain(b.keys()) {
            assert_eq!(a.get(path), b.get(path), "{round}: {path}");
        }
        let counts = |tree: &Tree| (tree.folders, tree.unread, tree.denied);
        assert_eq!(counts(now.0), counts(scan.0), "{round}");
        assert_eq!(now.1, scan.1, "{round}: the biggest files");
        assert_eq!(now.2, scan.2, "{round}: the files with several names");
    }

    fn same_as(round: &str, now: &After, scan: &Walked) {
        same(round, (&now.tree, &now.big.files, &now.several), (&scan.tree, &scan.big.files, &scan.several));
    }

    struct Chance(u64);

    impl Chance {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n
        }
        fn of<'a>(&mut self, all: &'a [PathBuf]) -> Option<&'a PathBuf> {
            if all.is_empty() { None } else { Some(&all[self.below(all.len())]) }
        }
    }

    fn all_in(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (mut folders, mut files, mut at) = (vec![root.to_path_buf()], vec![], 0);
        while at < folders.len() {
            for one in fs::read_dir(&folders[at]).unwrap().flatten() {
                if one.file_type().unwrap().is_dir() { folders.push(one.path()) } else { files.push(one.path()) }
            }
            at += 1;
        }
        (folders, files)
    }

    // Four different runs of chance, beside each other. One order of changes says little about the next.
    #[test]
    fn the_same_as_a_whole_scan() {
        std::thread::scope(|all| {
            for seed in [0x2026_1228, 7, 0xBEEF, 0x5EED_0004] {
                all.spawn(move || by_chance(seed));
            }
        });
    }

    fn by_chance(seed: u64) {
        let root = scratch(&format!("refresh-{seed:x}"));
        for i in 0..12 {
            let folder = root.join(format!("folder {i}")).join("inside");
            fs::create_dir_all(&folder).unwrap();
            (0..4).for_each(|k| fs::write(folder.join(format!("file {k}")), vec![1; 9000 * (i * 4 + k + 1)]).unwrap());
        }
        let mut from = mark(&root).expect("this drive keeps no list of changes");
        let mut last = before(whole(&root), from);
        let mut chance = Chance(seed);
        let mut made = 0;
        for round in 0..60 {
            let mut done = vec![];
            for _ in 0..chance.below(12) {
                made += 1;
                let (folders, files) = all_in(&root);
                let (Some(folder), new) = (chance.of(&folders).cloned(), format!("made {made}")) else { break };
                let file = chance.of(&files).cloned();
                let size = [0, 300, 5000, 70_000, 131_072, 400_000][chance.below(6)];
                let what = chance.below(10);
                // What Windows refuses, such as a folder moved into itself, just doesn't happen.
                let went = match (what, &file) {
                    (0, _) | (_, None) => fs::write(folder.join(&new), vec![1; size]),
                    (1 | 2, Some(file)) => fs::write(file, vec![2; size]),
                    (3, Some(file)) => fs::remove_file(file),
                    (4, Some(file)) => fs::rename(file, folder.join(&new)),
                    (5, Some(file)) => fs::hard_link(file, folder.join(&new)),
                    (6, _) => fs::create_dir_all(folder.join(&new).join("deeper")),
                    (7, _) if folder != root => fs::rename(&folder, chance.of(&folders).unwrap().join(&new)),
                    (8, _) if folder != root && chance.below(3) == 0 => fs::remove_dir_all(&folder),
                    (9, _) if folder != root => date(&folder, 1_600_000_000 + made),
                    _ => Ok(()),
                };
                done.push(format!("{what} {went:?} {folder:?} {file:?} {size}"));
            }
            let next = mark(&root).unwrap();
            let now = again(&root, last).unwrap();
            same_as(&format!("run {seed:x}, round {round}\n{}\n", done.join("\n")), &now, &whole(&root));
            // On from what this one said, so a mistake would stay and be found.
            last = Before { tree: now.tree, big: now.big, several: now.several, mark: next };
            from = next;
        }
        assert!(made > 200, "{made} changes");
        // Nothing changed, so nothing is read. The rest of the PC's changes aren't in here.
        let quiet = again(&root, Before { mark: from, ..last }).unwrap();
        assert_eq!(quiet.read, 0);
        fs::remove_dir_all(root).unwrap();
    }

    /// Gives a file or folder another date, the way a program that unpacks or copies things does.
    pub fn date(of: &Path, seconds: u64) -> std::io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES};
        let there = fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(of)?;
        there.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
    }

    /// Takes away this account's right to read a folder with "/deny", and gives it back with "/remove:d". "/grant" gives it
    /// a right it has already, so the lock changes and what it can read doesn't.
    pub fn shut(folder: &Path, how: &str) {
        lock(folder, how, "(RX)");
    }

    /// Takes away only the right to list it, so a file can still be given a name in there.
    pub fn unlisted(folder: &Path) {
        lock(folder, "/deny", "(RD)");
    }

    pub fn lock(folder: &Path, how: &str, right: &str) {
        let user = std::env::var("USERNAME").unwrap();
        let rule = if how != "/remove:d" { format!("{user}:{right}") } else { user };
        assert!(std::process::Command::new("icacls").arg(folder).args([how, &rule]).output().unwrap().status.success());
    }

    #[test]
    fn whenever_it_cant_be_sure_it_says_why_and_doesnt_try() {
        let root = scratch("refresh-unsure");
        fs::create_dir_all(root.join("a\\b")).unwrap();
        fs::write(root.join("a\\b\\one"), vec![1; 300_000]).unwrap();
        let known = |root: &Path| {
            let from = mark(root).unwrap();
            before(whole(root), from)
        };
        // Shut, and then opened. What's in there may be counted somewhere else, or not be any more.
        let first = known(&root);
        shut(&root.join("a\\b"), "/deny");
        let now = again(&root, first).err();
        let next = known(&root);
        // Opened first, so a check that fails leaves nothing behind that can't be cleared away.
        shut(&root.join("a\\b"), "/remove:d");
        assert_eq!((now, next.tree.denied, next.big.files.len()), (Some(Whole::Access), 1, 0));
        assert_eq!(again(&root, next).err(), Some(Whole::Access));
        // A folder that's only just been made has a lock of its own from the start, and that's no reason.
        let next = known(&root);
        fs::create_dir(root.join("new")).unwrap();
        shut(&root.join("new"), "/deny");
        let now = again(&root, next);
        let scan = whole(&root);
        shut(&root.join("new"), "/remove:d");
        same_as("made and shut", &now.unwrap(), &scan);

        // The lock on "a" changes, and it can still be read, so only what changed is.
        let next = known(&root);
        shut(&root.join("a"), "/grant");
        fs::write(root.join("a\\two"), vec![1; 200_000]).unwrap();
        let now = again(&root, next).unwrap();
        assert!(now.read < now.tree.folders, "{} of {}", now.read, now.tree.folders);
        same_as("another lock", &now, &whole(&root));
        // Nothing about "a" changes for this account, and the folder in it can't be read any more. Then the same with the
        // lock on "a" left alone.
        for outer in [true, false] {
            let next = known(&root);
            if outer {
                shut(&root.join("a"), "/grant");
            }
            shut(&root.join("a\\b"), "/deny");
            let now = again(&root, next).err();
            shut(&root.join("a\\b"), "/remove:d");
            assert_eq!(now, Some(Whole::Access), "outer: {outer}");
        }
        // One that was moved too isn't where it was, so there's nothing to hold it against.
        let next = known(&root);
        fs::rename(root.join("a"), root.join("c")).unwrap();
        shut(&root.join("c\\b"), "/grant");
        assert_eq!(again(&root, next).err(), Some(Whole::Access));
        fs::rename(root.join("c"), root.join("a")).unwrap();

        // A junction to a folder outside. It isn't followed, and it's no reason to read everything.
        let next = known(&root);
        let outside = scratch("refresh-outside");
        fs::write(outside.join("not here"), vec![1; 900_000]).unwrap();
        fs::hard_link(root.join("a\\two"), outside.join("two")).unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).args([root.join("way out"), outside.clone()]).output().unwrap().status.success());
        let now = again(&root, next).unwrap();
        assert!(!now.big.files.iter().any(|f| f.path.contains("way out")));
        same_as("a junction", &now, &whole(&root));
        fs::remove_dir(root.join("way out")).unwrap();
        fs::remove_dir_all(outside).unwrap();

        let mut lost = known(&root);
        lost.mark.list ^= 1;
        assert_eq!(again(&root, lost).err(), Some(Whole::Lost));
        // The list is only known down to its floor, and most of it went.
        let mut short = known(&root);
        short.big.floor = 1000;
        assert_eq!(again(&root, short).err(), Some(Whole::NoNext));
        let (here, place) = (known(&root), Place::of(root.to_str().unwrap(), &[]).unwrap());
        fs::remove_dir_all(&root).unwrap();
        let ask = Ask { fixture: true, saved: root.parent(), place: &place, called: "C:\\", big: LIMIT, most: 10_000_000 };
        assert!(matches!(refresh(&ask, here, &mut || false).err(), Some(Whole::Top(_))));
    }

    /// Everyday things that once made every update read the whole drive.
    #[test]
    fn what_is_deleted_while_its_open_or_moved_out_of_a_folder_thats_gone_is_no_reason() {
        let root = scratch("refresh-everyday");
        let at = |path: &str| root.join(path);
        for folder in ["a", "b", "old\\app\\deep", "older\\kept", "shut\\inside"] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        for (i, file) in ["b\\two", "old\\app\\deep\\shared", "old\\app\\small", "older\\kept\\x", "shut\\inside\\hidden"].iter().enumerate() {
            fs::write(at(file), vec![1; 200_000 + 9000 * i]).unwrap();
        }
        fs::hard_link(at("b\\two"), at("a\\one")).unwrap();
        fs::hard_link(at("old\\app\\deep\\shared"), at("b\\shared")).unwrap();
        // Counted here, because no scan can see its other name. That one comes first, once it can be seen.
        fs::hard_link(at("shut\\inside\\hidden"), at("z hidden")).unwrap();
        fs::write(at("shut\\inside\\stays"), vec![1; 170_000]).unwrap();
        fs::hard_link(at("shut\\inside\\stays"), at("z stays")).unwrap();
        // A file nobody meets, in a folder that only can't be listed. It gets another name in there later.
        fs::create_dir(at("unlisted")).unwrap();
        fs::write(at("unlisted\\one"), vec![1; 150_000]).unwrap();
        fs::write(at("y"), vec![1; 160_000]).unwrap();
        lock(&at("unlisted\\one"), "/deny", "(RA)");
        unlisted(&at("unlisted"));
        shut(&at("shut"), "/deny");
        let known = || {
            let from = mark(&root).unwrap();
            before(whole(&root), from)
        };
        let check = |what: &str, change: &dyn Fn()| {
            let last = known();
            change();
            let now = again(&root, last);
            let scan = whole(&root);
            (what.to_string(), now, scan)
        };
        // The name it's counted under goes, and then the other, while a program has it open.
        let open = fs::File::open(at("a\\one")).unwrap();
        let mut all = vec![check("one name of two, still open", &|| fs::remove_file(at("a\\one")).unwrap())];
        all.push(check("the last name, still open", &|| fs::remove_file(at("b\\two")).unwrap()));
        drop(open);
        all.push(check("out of a folder that's gone", &|| {
            fs::rename(at("old\\app"), at("a\\app")).unwrap();
            fs::remove_dir(at("old")).unwrap();
        }));
        all.push(check("on out of that one", &|| {
            fs::rename(at("a\\app"), at("older\\app")).unwrap();
            fs::rename(at("older\\app"), at("b\\app")).unwrap();
            fs::rename(at("b\\app\\deep"), at("a\\deep")).unwrap();
            fs::rename(at("older\\kept"), at("b\\kept")).unwrap();
            fs::remove_dir(at("older")).unwrap();
        }));
        let (_, refused, _) = check("out of one nobody can list, and on", &|| {
            fs::rename(at("shut\\inside"), at("b\\inside")).unwrap();
            fs::rename(at("b\\inside\\hidden"), at("a\\hidden")).unwrap();
        });
        all.push(check("another lock on one that was shut", &|| lock(&at("shut"), "/deny", "(W)")));
        // Windows won't open these by their numbers. The first it does by its path, and no scan meets the other.
        all.push(check("a file that says nothing", &|| {
            fs::hard_link(at("y"), at("a\\y")).unwrap();
            lock(&at("y"), "/deny", "(RA)");
        }));
        all.push(check("one nobody meets", &|| fs::hard_link(at("unlisted\\one"), at("unlisted\\two")).unwrap()));
        ["shut", "y", "unlisted", "unlisted\\one"].iter().for_each(|it| shut(&at(it), "/remove:d"));
        assert_eq!(refused.err(), Some(Whole::Unsure));
        for (what, now, scan) in all {
            same_as(&what, &now.unwrap_or_else(|why| panic!("{what}: {why:?}")), &scan);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn it_stops_when_its_told_to() {
        let root = scratch("refresh-stop");
        let from = mark(&root).unwrap();
        let first = before(whole(&root), from);
        fs::write(root.join("one"), [1; 9]).unwrap();
        let ask = Ask { fixture: true, saved: root.parent(), place: &Place::of(root.to_str().unwrap(), &[]).unwrap(), called: "C:\\", big: LIMIT, most: 10_000_000 };
        assert_eq!(refresh(&ask, first, &mut || true).err(), Some(Whole::Stopped));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn review_different_wide_names_cannot_share_a_request() {
    let mut wants = Wants(vec![Want::default()]);
    wants.read(vec![0xd800]);
    wants.read(vec![0xd801]);
    assert_eq!(wants.0.iter().filter(|w| w.read.is_some()).count(), 2);
}
