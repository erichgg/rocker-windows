//! A file can have several names, in different folders, and it's counted under one of them only. A whole scan learns
//! which by meeting them all. When only a few folders are read again, Windows is asked instead: it gives every name of
//! a file for any one of them. Only files known to have more than one are asked about.

use std::collections::HashMap;

use super::journal::Drive;
use super::walk::{Folder, Known, Place, cluster, current, is_it, joined, number_of, numbers, open_folder, open_itself};

pub struct Counted {
    /// The name it's counted under, from the top folder.
    pub at: Vec<u16>,
    /// What it takes on the drive, and when it was last changed, if Windows would say. A folder's list can be behind
    /// for every name but the one it was changed through.
    pub now: Option<(u64, u32)>,
    pub several: bool,
}

pub struct Names {
    pub drive: Drive,
    top: Vec<u16>,
    /// A file this big has a place of its own in the tree, so its order is by its own path. A smaller one's is by its
    /// folder's. It's the order a whole scan has (`Builder::settle`).
    big: u64,
    cluster: u64,
    known: Known,
    /// Whether a scan gets to each folder asked about, and whether it can list it. It never meets a name in one it can't
    /// list, nor in any folder under that one, unless that one is known another way.
    seen: HashMap<Vec<u16>, (bool, bool)>,
    /// What the folders that were asked about have in them.
    inside: HashMap<Vec<u16>, Option<HashMap<u64, Vec<u16>>>>,
}

/// A path as the folder it's in and its own name.
fn split(at: &[u16]) -> (&[u16], &[u16]) {
    match at.iter().rposition(|c| *c == b'\\' as u16) {
        Some(slash) => (&at[..slash], &at[slash + 1..]),
        None => (&[], at),
    }
}

impl Names {
    pub fn new(drive: Drive, place: &Place, big: u64) -> Names {
        Names { drive, top: place.path.clone(), big, cluster: cluster(&place.path), known: place.known.clone(), seen: HashMap::new(), inside: HashMap::new() }
    }

    /// Whether a scan gets to this folder, and whether it can list it.
    fn reach(&mut self, folder: &[u16]) -> (bool, bool) {
        if let Some(known) = self.seen.get(folder) {
            return *known;
        }
        let gets_there = folder.is_empty() || {
            let (above, name) = split(folder);
            let (there, listed) = self.reach(above);
            // The same way the walk goes on from one that can't be listed (`walk::look`).
            there && (listed || self.known.get(&String::from_utf16_lossy(&self.path(above)).to_lowercase()).is_some_and(|names| {
                let text = |name: &[u16]| super::tree::wide_name(name).to_lowercase();
                names.iter().any(|known| text(known) == text(name))
            }))
        };
        let can = (gets_there, gets_there && open_folder(&self.path(folder)).is_ok());
        self.seen.insert(folder.to_vec(), can);
        can
    }

    /// Whether a scan gets to this folder at all.
    pub fn met_on_the_way(&mut self, folder: &[u16]) -> bool {
        self.reach(folder).0
    }

    /// Whether a scan meets what's in this folder.
    pub fn listed(&mut self, folder: &[u16]) -> bool {
        self.reach(folder).1
    }

    /// What the thing with this number is called in this folder. The inner None is for when it isn't in there, and the outer
    /// one for when the folder can't be listed.
    pub fn called(&mut self, folder: &[u16], id: u64) -> Option<Option<Vec<u16>>> {
        let path = self.path(folder);
        self.inside.entry(folder.to_vec()).or_insert_with(|| numbers(&path)).as_ref().map(|names| names.get(&id).cloned())
    }

    /// Whether the file with this number is still there, though Windows won't say what else it's called.
    pub fn still(&self, path: &[u16], id: u64) -> bool {
        is_it(path, id)
    }

    /// Its names under the top folder that a scan would meet, from the top folder.
    fn met(&mut self, there: &Folder) -> Option<Vec<Vec<u16>>> {
        let mut names: Vec<Vec<u16>> = self.drive.names(there)?.iter().filter_map(|name| self.drive.under(name)).collect();
        names.retain(|name| self.listed(split(name).0));
        Some(names)
    }

    /// Which of its names the file at `path` is counted under. None when Windows won't say, or it isn't that file now.
    pub fn counted(&mut self, path: &[u16], id: u64, kind: u32) -> Option<Counted> {
        let now = current(path, id, kind, self.cluster);
        let there = open_itself(path).ok().filter(|there| number_of(there).is_none_or(|now| now == id))?;
        let names = self.met(&there)?;
        let own_place = now.is_some_and(|(bytes, _)| bytes >= self.big);
        let text = super::tree::wide_name;
        let order = |at: &Vec<u16>| if own_place { (text(at), String::new()) } else { let (folder, name) = split(at); (text(folder), text(name)) };
        let several = names.len() > 1;
        names.into_iter().min_by_key(order).map(|at| Counted { at, now, several })
    }

    /// The folders all of its names are in, from the top folder. A change made through one name shows in all of them.
    /// None when Windows won't say.
    pub fn folders(&mut self, there: &Folder) -> Option<Vec<Vec<u16>>> {
        Some(self.met(there)?.iter().map(|name| split(name).0.to_vec()).collect())
    }

    /// The walk's own path for something under the top folder.
    pub fn path(&self, at: &[u16]) -> Vec<u16> {
        if at.is_empty() { self.top.clone() } else { joined(&self.top, at) }
    }
}
