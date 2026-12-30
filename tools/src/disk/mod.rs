//! What filled a drive, by comparing its saved scans, and the biggest folders and files on it. Opening the page reads a few small files and
//! asks Windows how much is free. Looking inside a folder on request can walk the disk.
//!
//! The scan itself is `run`, in a program of its own that ends when it's done: `walk` adds the drive up into a `tree`,
//! `scan` writes the small snapshot the page reads, and `pack` packs the whole tree. `latest` keeps the last one in one file.
//! `keep` brings all of it up to date, by reading only what changed (`refresh`) when Windows can say what that is (`journal`).

pub mod big;
pub mod day;
pub mod inside;
mod journal;
mod load;
pub mod keep;
pub mod latest;
mod names;
pub mod pack;
pub mod refresh;
pub mod run;
pub mod saved;
pub mod scan;
pub mod tree;
pub mod walk;

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::{
    DISK_SPACE_INFORMATION, GetDiskSpaceInformationW, GetDriveTypeW, GetLogicalDrives, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName, StrFormatByteSizeW};
use windows::core::HSTRING;

use day::Day;
use scan::{Scan, Unread, key};

pub const GB: f64 = 1_073_741_824.0;
/// The drive the page opens on.
pub const C: &str = r"C:\";
/// A change smaller than this isn't worth a row. A folder under the scan's own limit isn't listed at all, so a smaller
/// one couldn't be told from a rounding.
const CHANGED: f64 = 0.5;
/// How often the scan runs.
const EVERY: i64 = 7;
/// What a row is called when it's a folder's own files, and when the folders too small to list are added to them.
pub const LOOSE: &str = "Loose files";
pub const LOOSE_AND_SMALL: &str = "Files and small folders";

/// The colours a block can have, as numbers for the screen to turn into colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Blue,
    Violet,
    Green,
    Pink,
    Teal,
    Windows,
    Rest,
    Missing,
}

/// One part of the drive in the picture. The same parts, in the same order, for every scan.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// The folder, as a key. Empty for the last two, which aren't folders.
    pub key: String,
    pub name: String,
    pub tint: Tint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub day: Day,
    /// How big each part was, in GB, in the order of `Page::parts`.
    pub sizes: Vec<f64>,
}

/// Everything the page needs, worked out once when it opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The drive it's about: `C:\`.
    pub root: String,
    /// What the drive holds and has free now, from Windows. None if it won't say.
    pub space: Option<(u64, u64)>,
    pub scans: Vec<Scan>,
    pub damaged: Vec<Day>,
    pub parts: Vec<Part>,
    pub columns: Vec<Column>,
    pub today: Day,
    /// The biggest files, the biggest first. None when no scan has noted them yet.
    pub big: Option<Vec<big::File>>,
    /// Which drive the paths are on, for asking whether something is still there and looking inside.
    pub drive: Drive,
    /// Previously listed folders confirmed gone by the history worker.
    pub gone: HashSet<String>,
    /// One of the two folders of scans couldn't be read, though the other could: in words, and with Windows' own reason
    /// for the log.
    pub trouble: Option<(&'static str, String)>,
}

/// What a drive's letter stands for on a page.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Drive {
    /// This PC's own.
    This,
    /// A made-up folder. A test never asks about a real file, however real its path looks.
    StandIn(PathBuf),
    /// Nothing. The page is a sample, and says only what its scans say.
    #[default]
    None,
}

impl Drive {
    /// This PC's, or what stands in for it in a test (`keep::Scanner`).
    pub fn here() -> Drive {
        #[cfg(not(feature = "released"))]
        if let Some(fake) = std::env::var_os("DESK_CONTROL_FAKE") {
            return Drive::StandIn(Path::new(&fake).join("drive"));
        }
        Drive::This
    }

    /// The same, for the drive with this root. In a test each has a folder of its own beside the others: `drive` for C:,
    /// and `drive-d` for D:.
    pub fn of(&self, root: &str) -> Drive {
        match (self, key(root).strip_suffix(':')) {
            (Drive::StandIn(folder), Some(letter)) if letter != "c" => Drive::StandIn(folder.with_file_name(format!("drive-{letter}"))),
            _ => self.clone(),
        }
    }

    /// The drives there can be a page about, as `C:\`: the fixed ones with a letter. `self` is C:'s.
    pub fn roots(&self) -> Vec<String> {
        let letters = (b'A'..=b'Z').map(|letter| format!("{}:\\", letter as char));
        match self {
            Drive::This => fixed(letters),
            Drive::StandIn(_) => letters.filter(|root| matches!(self.of(root), Drive::StandIn(folder) if folder.is_dir())).collect(),
            Drive::None => vec![C.into()],
        }
    }

    /// Where something the page calls `path` really is.
    pub fn real(&self, path: &str) -> Option<PathBuf> {
        match self {
            Drive::This => Some(path.into()),
            // Nothing in the name may lead out of the folder.
            Drive::StandIn(root) => path.get(3..).filter(|rest| !rest.split(['\\', '/']).any(|part| part == ".." || part.contains(':'))).map(|rest| root.join(rest)),
            Drive::None => None,
        }
    }

    /// Whether it isn't there any more. One that may not be looked at counts as there.
    pub fn gone(&self, path: &str) -> bool {
        self.real(path).is_some_and(|real| std::fs::symlink_metadata(real).is_err_and(|e| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)))
    }
}

/// The ones that are drives of this PC's own. Network, removable, and disc drives aren't, and neither is a letter that
/// only stands for a folder. Nothing on any of them is read.
fn fixed(letters: impl Iterator<Item = String>) -> Vec<String> {
    // Windows' own number for it.
    const FIXED: u32 = 3;
    // SAFETY: a plain question with no arguments. The answer has a bit for each letter, from A.
    let there = unsafe { GetLogicalDrives() };
    let own = |root: &String| {
        let (root, mut volume) = (HSTRING::from(root.as_str()), [0u16; 50]);
        // SAFETY: the name ends in a zero and lives through both calls, and Windows is told how long `volume` is.
        unsafe { GetDriveTypeW(&root) == FIXED && GetVolumeNameForVolumeMountPointW(&root, &mut volume).is_ok() }
    };
    letters.enumerate().filter(|(n, _)| (there >> n) & 1 == 1).map(|(_, root)| root).filter(own).collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Then {
    Size(f64),
    /// Made since that scan.
    New,
    /// It was there, or could have been, and too small to list.
    Small,
    /// That scan couldn't read it.
    Unread,
    /// There's no scan to compare with, or that one didn't look where this folder is.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum After {
    Size(f64),
    Small,
    Gone,
    /// The latest scan couldn't read it.
    Unread,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub path: String,
    /// The files directly in `path`, and not in any folder inside it.
    pub loose: bool,
    pub name: String,
    /// The folder it's in, whole.
    pub place: String,
    pub then: Then,
    pub now: After,
    pub change: f64,
    /// Only one of the two scans could read all of it, so the difference isn't something that grew or shrank. It's in no
    /// total and no sentence.
    pub unsure: bool,
}

/// Decision: GetDiskFreeSpaceEx can pair a quota-limited capacity with volume-wide free space.
/// Ask Windows for actual units in a single reply. Reserved space needn't be allocated to files.
struct Usage {
    total: u64,
    free: u64,
    used: u64,
}

impl Usage {
    fn read(root: &HSTRING) -> Option<Self> {
        let mut info = DISK_SPACE_INFORMATION::default();
        // SAFETY: callers supply a terminated volume root. Windows fills the matching structure.
        unsafe { GetDiskSpaceInformationW(root, &mut info) }.ok()?;
        Self::from_units(&info)
    }

    fn from_units(info: &DISK_SPACE_INFORMATION) -> Option<Self> {
        let unit = u64::from(info.BytesPerSector) * u64::from(info.SectorsPerAllocationUnit);
        let total = info.ActualTotalAllocationUnits.checked_mul(unit)?;
        let free = info.ActualAvailableAllocationUnits.checked_mul(unit)?;
        let used = info.UsedAllocationUnits.checked_mul(unit)?;
        (total > 0 && used.checked_add(free)? <= total).then_some(Self { total, free, used })
    }

    fn space(&self) -> (u64, u64) {
        (self.total, self.free)
    }
}

/// What C: holds and has free, in bytes, the way Windows counts it.
pub fn space() -> Option<(u64, u64)> {
    space_on(C)
}

/// The same, for any drive.
pub fn space_on(root: &str) -> Option<(u64, u64)> {
    Usage::read(&HSTRING::from(root)).map(|usage| usage.space())
}

/// The same, for the drive a folder is on.
pub fn space_of(folder: &str) -> Option<(u64, u64)> {
    let mut root = vec![0u16; 32768];
    // SAFETY: the folder name is terminated and Windows receives the length of the output buffer.
    unsafe { GetVolumePathNameW(&HSTRING::from(folder), &mut root) }.ok()?;
    let len = root.iter().position(|c| *c == 0)?;
    Usage::read(&HSTRING::from_wide(&root[..len])).map(|usage| usage.space())
}

/// The same words File Explorer uses: "551 GB".
pub fn as_windows_says(bytes: u64) -> String {
    if bytes == 1 { return "1 byte".into(); }
    let mut text = [0u16; 32];
    // SAFETY: `text` is ours for Windows to write the words in, and it's told how long it is.
    unsafe { StrFormatByteSizeW(bytes as i64, &mut text) };
    String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap_or(0)])
}

/// Where the page's scans are: the folder Rocker keeps its own in (`keep`), and one with older ones, which is only read.
#[derive(Debug, Clone, Default)]
pub struct Kept {
    pub own: PathBuf,
    pub history: PathBuf,
    /// What C: is, and so what the others are (`Drive::of`).
    pub drive: Drive,
}

/// The page for C:.
pub fn open(kept: &Kept) -> std::io::Result<Page> {
    open_on(kept, C)
}

/// Repeated tab or drive switches can queue only the newest read behind the one in progress.
/// The window checks the request number again when a result reaches the event loop.
#[derive(Default)]
pub struct HistoryReads(std::sync::Arc<std::sync::Mutex<Pending>>);

#[derive(Default)]
struct Pending {
    running: bool,
    latest: Option<Box<dyn FnOnce() + Send>>,
}

impl HistoryReads {
    pub fn replace(&self, read: impl FnOnce() + Send + 'static) {
        let mut state = walk::lock(&self.0);
        state.latest = Some(Box::new(read));
        if state.running { return; }
        state.running = true;
        drop(state);
        let pending = self.0.clone();
        std::thread::spawn(move || loop {
            let mut state = walk::lock(&pending);
            let Some(next) = state.latest.take() else {
                state.running = false;
                return;
            };
            drop(state);
            next();
        });
    }

    pub fn cancel(&self) {
        walk::lock(&self.0).latest = None;
    }
}

/// Read a drive's saved scans in both folders. One that can't be read doesn't hide the other. On this PC's own drive, Windows is
/// asked how full it is now. Otherwise the page is what the latest scan says.
pub fn open_on(kept: &Kept, root: &str) -> std::io::Result<Page> {
    let today = Day::today();
    let now = if kept.own.as_os_str().is_empty() { None } else { latest::front(&kept.own, root) };
    let now = now.and_then(|front| Some((scan::read_latest(&front.text)?, front.big))).filter(|(scan, _)| scan.day <= today);
    let mut trouble = None;
    let mut read = |folder: &Path, words: &'static str| match scan::read_all(folder, root) {
        Ok(found) => found,
        Err(e) => {
            trouble.get_or_insert((words, e));
            (vec![], vec![])
        }
    };
    let (mut own, mut damaged) = read(&kept.own, "Rocker's saved scans can't be read.");
    let (mut history, bad) = read(&kept.history, "The folder with older scans can't be read.");
    damaged.extend(bad);
    // One from the future is from when the clock was wrong, and would always be the latest.
    own.retain(|s| s.day <= today);
    history.retain(|s| s.day <= today);
    let (now, big) = now.unzip();
    let day = now.as_ref().map(|s| s.day);
    let scans = together(history, own, now);
    if scans.is_empty() && let Some((_, e)) = trouble {
        return Err(e);
    }
    // One that's damaged in one folder may be whole in the other.
    damaged.retain(|day| *day <= today && !scans.iter().any(|s| s.day == *day));
    let (drive, space) = (kept.drive.of(root), if kept.drive == Drive::This { space_on(root) } else { recorded(&scans) });
    let mut page = Page::new(scans, damaged, space, today);
    page.root = root.into();
    // Only what the scan on the page found, and never another one's.
    let last = page.latest().map(|s| s.day);
    let older = || big::load(&kept.history, root).filter(|b| last.is_some() && Day::of_seconds(b.when as u32) == last);
    let big = big.filter(|_| day == last).or_else(|| if kept.history.as_os_str().is_empty() { None } else { older() });
    page.big = big.map(|b| b.there(|path| drive.gone(path)));
    if drive == Drive::This && let Some(latest) = page.latest() {
        let older = page.scans.iter().rev().skip(1).flat_map(|s| s.sections.values()).flat_map(|s| &s.folders);
        let mut seen = HashSet::new();
        page.gone = older.filter(|f| seen.insert(&f.path)).filter_map(|f| {
            let name = key(&f.path);
            (latest.section(scan::parent(&name)).is_some() && latest.size(&name).is_none() && drive.gone(&f.path)).then_some(name)
        }).collect();
    }
    page.drive = drive;
    page.trouble = trouble.map(|(words, e)| (words, e.to_string()));
    Ok(page)
}

/// One line of scans, oldest first. Rocker's own stand in for others from the same day, and the latest for its own day.
/// Once Rocker has scanned, later ones by the old weekly script are left out: they count space another way, so nothing
/// could be compared with them.
fn together(history: Vec<Scan>, own: Vec<Scan>, now: Option<Scan>) -> Vec<Scan> {
    let first = own.iter().chain(&now).map(|s| s.day).min();
    let mut all: Vec<Scan> = history.into_iter().filter(|s| s.unread.is_some() || first.is_none_or(|first| s.day < first)).collect();
    for scan in own.into_iter().chain(now) {
        all.retain(|s| s.day != scan.day);
        all.push(scan);
    }
    all.sort_by_key(|s| s.day);
    all
}

/// What the latest scan wrote down about the drive.
fn recorded(scans: &[Scan]) -> Option<(u64, u64)> {
    scans.last().and_then(|scan| scan.space).map(|(all, free)| ((all * GB).round() as u64, (free * GB).round() as u64))
}

/// Use the latest snapshot's recorded capacity when opening sample data.
pub fn open_sample(folder: &Path) -> std::io::Result<Page> {
    let (scans, damaged) = scan::read_all(folder, C)?;
    let mut page = Page::new(scans, damaged, None, Day::today());
    page.space = recorded(&page.scans);
    page.big = big::load(folder, C).map(|b| b.there(|_| false));
    Ok(page)
}

impl Page {
    pub fn new(scans: Vec<Scan>, damaged: Vec<Day>, space: Option<(u64, u64)>, today: Day) -> Page {
        let parts = scans.last().map(parts).unwrap_or_default();
        let columns = scans.iter().map(|s| column(s, &parts)).collect::<Vec<_>>();
        let mut page = Page { root: C.into(), space, scans, damaged, parts, columns, today, big: None, drive: Drive::None, gone: HashSet::new(), trouble: None };
        // One that was never there has nothing to show.
        for i in (0..page.parts.len()).rev() {
            // Even a tiny discrepancy or an unavailable comparison needs its legend and details.
            if page.parts[i].tint == Tint::Missing && page.latest().is_some_and(|s| s.coverage.is_some()) {
                continue;
            }
            if page.columns.iter().all(|c| c.sizes[i] < 0.05) {
                page.parts.remove(i);
                for c in &mut page.columns {
                    c.sizes.remove(i);
                }
            }
        }
        page
    }

    /// The drive the way it's said in a sentence: "C:".
    pub fn letter(&self) -> &str {
        self.root.trim_end_matches('\\')
    }

    pub fn latest(&self) -> Option<&Scan> {
        self.scans.last()
    }

    /// Each folder the latest scan couldn't read. Empty when it read them all or didn't say.
    pub fn unread(&self) -> &[Unread] {
        self.latest().and_then(|s| s.unread_folders.as_deref()).unwrap_or_default()
    }

    /// The folders only one of the two scans could read: the ones that are unread now, and the ones that were then. Both
    /// are empty when one of the scans didn't write down which they were.
    fn access(&self, from: usize) -> [Vec<String>; 2] {
        let folders = |scan: Option<&Scan>| Some(scan?.unread_folders.as_ref()?.iter().map(|u| key(&u.path)).collect::<HashSet<_>>());
        let (Some(was), Some(is)) = (folders(self.scans.get(from)), folders(self.latest())) else { return Default::default() };
        [is.difference(&was).cloned().collect(), was.difference(&is).cloned().collect()]
    }

    /// The scan to compare with when the page opens: the one before the latest, or the last one before it that counted
    /// space the same way.
    pub fn before(&self) -> Option<usize> {
        let last = self.scans.len().checked_sub(2)?;
        Some((0..=last).rev().find(|i| !self.different_measurement(*i)).unwrap_or(last))
    }

    /// Old snapshots count logical lengths and count every hard-link name. New snapshots count space on disk.
    pub fn different_measurement(&self, from: usize) -> bool {
        self.scans.get(from).zip(self.latest()).is_some_and(|(was, now)| was.unread.is_some() != now.unread.is_some())
    }

    /// Every folder that changed since that scan, with the biggest change first, whichever way it went.
    ///
    /// Two scans don't always open up the same folders. Only folders both looked inside are compared, so a folder is
    /// never called gone because this week's scan stopped one level sooner.
    pub fn changes(&self, from: usize) -> Vec<Row> {
        if self.different_measurement(from) { return vec![]; }
        let (Some(was), Some(is)) = (self.scans.get(from), self.latest()) else { return vec![] };
        let both: Vec<&String> = was.sections.keys().filter(|k| is.sections.contains_key(*k)).collect();
        // One that was opened up in both, or holds one that was, is compared by what's inside it.
        let mut over: HashSet<&str> = HashSet::new();
        for section in &both {
            let mut at = section.as_str();
            while !at.is_empty() && over.insert(at) {
                at = scan::parent(at);
            }
        }
        let opened = |k: &str| over.contains(k);
        let [shut, opened_up] = self.access(from);
        // Less because it can't be read now, or more because it can: that isn't something that went or came.
        let reason = |change: f64| if change < 0.0 { &shut } else { &opened_up };
        let mut rows = vec![];
        let mut regrouped = HashSet::new();
        for section in &both {
            let folders = [is, was].map(|s| s.section(section).map(|s| s.folders.as_slice()).unwrap_or_default());
            let mut seen = std::collections::HashSet::new();
            for f in folders.into_iter().flatten() {
                let key = key(&f.path);
                if opened(&key) || !seen.insert(key.clone()) {
                    continue;
                }
                let (before, after) = (was.size(&key), is.size(&key));
                let new = f.made.is_some_and(|d| d > was.day);
                let gone = after.is_none() && match &self.drive {
                    Drive::This => self.gone.contains(&key),
                    Drive::StandIn(_) => self.drive.gone(&f.path),
                    Drive::None => true, // A sample has no drive to probe.
                };
                // A previous unlisted size belongs to the small-folder bucket, not necessarily zero.
                let cutoff = (before.is_none() && !new) || (after.is_none() && !gone);
                if cutoff { regrouped.insert(section.as_str()); }
                let change = after.unwrap_or(0.0) - before.unwrap_or(0.0);
                if change.abs() < CHANGED {
                    continue;
                }
                let unsure = reason(change).iter().any(|u| within(u, &key) || within(&key, u));
                rows.push(Row {
                    name: f.path.rsplit('\\').next().unwrap_or(&f.path).to_string(),
                    place: place(&f.path),
                    path: f.path.clone(),
                    loose: false,
                    then: match before {
                        Some(gb) => Then::Size(gb),
                        None if unsure => Then::Unread,
                        None if new => Then::New,
                        None => Then::Small,
                    },
                    now: match after {
                        Some(gb) => After::Size(gb),
                        None if unsure => After::Unread,
                        // Without a drive to ask, all that's known is that the scan didn't list it.
                        None if !gone => After::Small,
                        None => After::Gone,
                    },
                    change,
                    unsure: unsure || cutoff,
                });
            }
        }
        // A big file dropped straight into one of these fills the drive just the same. So do the folders too small to
        // list, when both scans added them up. The weekly script's didn't.
        for section in &both {
            let [now, then] = [is, was].map(|s| s.section(section));
            let small = [now, then].iter().all(|s| s.is_some_and(|s| s.small.is_some()));
            let [now, then] = [now, then].map(|s| s.map_or(0.0, |s| s.loose + if small { s.small.unwrap_or(0.0) } else { 0.0 }));
            if (now - then).abs() >= CHANGED {
                let path = if section.ends_with(':') { format!("{}\\", section.to_uppercase()) } else { is.names.get(*section).cloned().unwrap_or_default() };
                let name = if small { LOOSE_AND_SMALL } else { LOOSE };
                // A folder too small to list is in here, so one that can't be read is too.
                let listed = |u: &str| [is, was].iter().filter_map(|s| s.section(section)).flat_map(|s| &s.folders).any(|f| within(u, &key(&f.path)));
                let unsure = (small && regrouped.contains(section.as_str())) || reason(now - then).iter().any(|u| within(section, u) || small && within(u, section) && !listed(u));
                rows.push(Row { name: name.into(), place: place(&format!("{}\\x", path.trim_end_matches('\\'))), path, loose: true, then: Then::Size(then), now: After::Size(now), change: now - then, unsure });
            }
        }
        rows.sort_by(|a, b| b.change.abs().total_cmp(&a.change.abs()).then_with(|| (&a.path, a.loose).cmp(&(&b.path, b.loose))));
        rows
    }

    /// Every folder the latest scan lists, and how it compares with that scan, if there's one it can be compared with.
    fn listed(&self, from: Option<usize>) -> Vec<Row> {
        let Some(is) = self.latest() else { return vec![] };
        let was = from.filter(|f| !self.different_measurement(*f)).and_then(|f| self.scans.get(f));
        let [shut, opened_up] = was.and(from).map(|from| self.access(from)).unwrap_or_default();
        let mut rows = vec![];
        let mut seen = HashSet::new();
        for f in is.sections.values().flat_map(|s| &s.folders) {
            let key = key(&f.path);
            let before = was.and_then(|was| was.size(&key));
            // The same as in `changes`: one that couldn't all be read in one of the scans didn't shrink or grow.
            let reason = if f.gb < before.unwrap_or(0.0) { &shut } else { &opened_up };
            let unsure = reason.iter().any(|u| within(u, &key) || within(&key, u));
            let then = match was {
                Some(was) => match before {
                    Some(gb) => Then::Size(gb),
                    None if unsure => Then::Unread,
                    None if f.made.is_some_and(|d| d > was.day) => Then::New,
                    None if was.section(scan::parent(&key)).is_some() => Then::Small,
                    None => Then::Unknown,
                },
                None => Then::Unknown,
            };
            if seen.insert(key) {
                rows.push(Row {
                    name: f.path.rsplit('\\').next().unwrap_or(&f.path).to_string(),
                    place: place(&f.path),
                    path: f.path.clone(),
                    loose: false,
                    then,
                    now: After::Size(f.gb),
                    change: match then {
                        Then::Size(gb) => f.gb - gb,
                        Then::New | Then::Small | Then::Unread => f.gb,
                        Then::Unknown => 0.0,
                    },
                    unsure: unsure || then == Then::Small,
                });
            }
        }
        rows
    }

    /// The folders that take the most, the biggest first. The first scan is enough for it.
    ///
    /// Decision: none of them is inside another, so nothing is in the list twice. A folder gives its place to the folders
    /// listed in it when they hold more than half of it, because then it's only the way to them. C:\Users does that, and
    /// so does the one folder in it with everything in it. Any other folder is a find of its own: most of it is files right
    /// in it, or folders too small to list. What's left in a folder that gave up its place is in no row here. Its big files
    /// are under Biggest files, and a search still finds the folder.
    pub fn biggest(&self, from: Option<usize>) -> Vec<Row> {
        let Some(is) = self.latest() else { return vec![] };
        let folders = is.sections.values().flat_map(|s| &s.folders);
        let sizes: HashMap<String, f64> = folders.map(|f| (key(&f.path), f.gb)).filter(|(k, _)| within(k, is.root())).collect();
        // Which are listed right under which. The weekly script could open up a folder and leave out the one it's in, so
        // it's the nearest one above that's listed. The top ones are under "".
        let mut inside: HashMap<&str, Vec<&str>> = HashMap::new();
        for folder in sizes.keys() {
            let mut above = scan::parent(folder);
            while !above.is_empty() && !sizes.contains_key(above) {
                above = scan::parent(above);
            }
            inside.entry(above).or_default().push(folder);
        }
        let (mut open, mut finds) = (inside.remove("").unwrap_or_default(), HashSet::new());
        while let Some(folder) = open.pop() {
            let under = inside.remove(folder).unwrap_or_default();
            if under.iter().map(|f| sizes[*f]).sum::<f64>() * 2.0 > sizes[folder] {
                open.extend(under);
            } else {
                finds.insert(folder);
            }
        }
        let size = |r: &Row| if let After::Size(gb) = r.now { gb } else { 0.0 };
        let mut rows = self.listed(from);
        rows.retain(|r| finds.contains(key(&r.path).as_str()));
        rows.sort_by(|a, b| size(b).total_cmp(&size(a)).then_with(|| a.path.cmp(&b.path)));
        rows.truncate(big::SHOWN);
        rows
    }

    /// Every folder the latest scan lists that fits what he typed, whether it changed or not, and what `changes` found that
    /// isn't in it any more. A name that fits comes before a folder that's only inside one, and then the biggest is first.
    pub fn find(&self, typed: &str, from: Option<usize>, changes: &[Row]) -> Vec<Row> {
        let typed = typed.trim().to_lowercase();
        if typed.is_empty() || self.latest().is_none() {
            return vec![];
        }
        let mut rows: Vec<Row> = changes.iter().filter(|r| r.loose || !matches!(r.now, After::Size(_))).cloned().collect();
        rows.extend(self.listed(from));
        // The picture has names of its own for some of them, such as "Your files and app data".
        let drawn = |r: &Row| !r.loose && self.parts.iter().any(|p| !p.key.is_empty() && p.key == key(&r.path) && p.name.to_lowercase().contains(&typed));
        let named = |r: &Row| r.name.to_lowercase().contains(&typed) || drawn(r);
        let size = |r: &Row| if let After::Size(gb) = r.now { gb } else { 0.0 };
        rows.retain(|r| named(r) || r.path.to_lowercase().contains(&typed));
        rows.sort_by(|a, b| named(b).cmp(&named(a)).then_with(|| size(b).total_cmp(&size(a))).then_with(|| (&a.path, a.loose).cmp(&(&b.path, b.loose))));
        rows
    }

    /// Which part of the picture a folder is in.
    pub fn part_of(&self, path: &str) -> Option<usize> {
        let key = key(path);
        let named = self.parts.iter().position(|p| !p.key.is_empty() && (key == p.key || key.starts_with(&format!("{}\\", p.key))));
        named.or_else(|| self.parts.iter().position(|p| p.tint == Tint::Rest))
    }

    /// What the scans saw directly inside a folder: name, size now, and the change since that scan if it looked too.
    pub fn saved_inside(&self, path: &str, from: usize) -> Option<Vec<(String, f64, Option<f64>)>> {
        let key = key(path);
        let now = self.latest()?.section(&key)?;
        let was = self.scans.get(from).filter(|_| !self.different_measurement(from)).and_then(|s| s.section(&key));
        let access = self.access(from);
        // What only one of the scans could read has no change to show.
        let sure = |path: &str, change: &f64| !access[usize::from(*change > 0.0)].iter().any(|u| within(u, path) || within(path, u));
        let mut inside: Vec<(String, f64, Option<f64>)> = now
            .folders
            .iter()
            .map(|f| {
                let name = f.path.rsplit('\\').next().unwrap_or(&f.path).to_string();
                let at = scan::key(&f.path);
                (name, f.gb, was.and_then(|w| w.folders.iter().find(|o| scan::key(&o.path) == at).map(|o| f.gb - o.gb).or_else(|| f.made.filter(|d| *d > self.scans[from].day).map(|_| f.gb))).filter(|change| sure(&at, change)))
            })
            .collect();
        inside.sort_by(|a, b| b.1.total_cmp(&a.1));
        Some(inside)
    }

    /// The line at the top: what's free, and what changed the most.
    pub fn sentence(&self, from: Option<usize>, grew: bool, rows: &[Row]) -> String {
        let free = self.space.map_or("Windows won't say how much is free.".into(), |(_, free)| format!("{} free.", as_windows_says(free)));
        self.describe(free, from, grew, rows)
    }

    pub fn chart_metrics(&self, sample: bool) -> String {
        let space = self.space.map_or_else(|| "Unavailable".into(), |(_, bytes)| as_windows_says(bytes));
        let mut values = vec![format!("{}Free  {space}", if sample { "Sample  ·  " } else { "" })];
        if let Some(scan) = self.latest() {
            match scan.unread {
                Some(0) => (),
                Some(n) => {
                    values.push(format!("Unread folders  {n}"));
                    if self.unread().is_empty() { values.push("Rescan for names".into()); }
                }
                None => values.push("Unread folders  Unknown".into()),
            }
        }
        values.join("   ·   ")
    }

    pub fn sample_sentence(&self, from: Option<usize>, grew: bool, rows: &[Row]) -> String {
        let free = self.space.map_or_else(|| "No free space recorded in the sample.".into(),
            |(_, free)| format!("{} free in the sample scan.", as_windows_says(free)));
        self.describe(free, from, grew, rows)
    }

    /// The same line for the biggest files.
    pub fn files_sentence(&self, sample: bool) -> String {
        let free = if sample { self.sample_sentence(None, true, &[]) } else { self.sentence(None, true, &[]) };
        let take: u64 = self.big.iter().flatten().map(|f| f.bytes).sum();
        match self.big.as_ref().map_or(0, Vec::len) {
            0 => free,
            1 => format!("{free} The biggest file takes {}.", in_gb(take)),
            n => format!("{free} The {n} biggest files take {}.", in_gb(take)),
        }
    }

    /// The same line for the biggest folders. None of them is in another, so they can be added up.
    pub fn folders_sentence(&self, sample: bool, rows: &[Row]) -> String {
        let free = if sample { self.sample_sentence(None, true, &[]) } else { self.sentence(None, true, &[]) };
        let take: f64 = rows.iter().map(|r| if let After::Size(gb) = r.now { gb } else { 0.0 }).sum();
        match rows.len() {
            0 => free,
            1 => format!("{free} The biggest folder takes {}.", in_gbs(take)),
            n => format!("{free} The {n} biggest folders take {}.", in_gbs(take)),
        }
    }

    /// How much of what's on the drive a file is: "4% of what's on C:".
    pub fn share(&self, bytes: u64) -> Option<String> {
        let used = self.space.map(|(all, free)| all.saturating_sub(free)).filter(|used| *used >= bytes && *used > 0)?;
        let part = bytes as f64 / used as f64 * 100.0;
        let part = if part < 1.0 { "under 1%".into() } else { format!("{part:.0}%") };
        Some(format!("{part} of what's on {}", self.letter()))
    }

    fn describe(&self, free: String, from: Option<usize>, grew: bool, rows: &[Row]) -> String {
        let Some(latest) = self.latest() else { return free };
        let free = match latest.unread {
            Some(1) => format!("{free} 1 folder unread."),
            Some(n) if n > 1 => format!("{free} {n} folders unread."),
            _ => free,
        };
        let free = if latest.unread.is_some_and(|n| n > 0) && self.unread().is_empty() {
            format!("{free} Scan now to see which.")
        } else { free };
        let Some(was) = from.and_then(|f| self.scans.get(f)) else { return free };
        // The old weekly script counted file lengths. Rocker counts allocated storage
        // and deduplicates links. Retain the rows but don't call that difference growth.
        if from.is_some_and(|f| self.different_measurement(f)) {
            return format!("{free} These scans count space differently. Pick scans from the same version to compare.");
        }
        let since = was.day.text(self.today);
        let this_way = || rows.iter().filter(|r| (r.change > 0.0) == grew);
        match this_way().find(|r| !r.unsure) {
            Some(r) => format!("{free} {} {} the most since {since}, {} {:.1} GB.", brief(&r.name), if grew { "grew" } else { "shrank" }, if grew { "up" } else { "down" }, r.change.abs()),
            None if this_way().any(|r| r.then == Then::Small || r.now == After::Small || r.loose && r.unsure) =>
                format!("{free} Some sizes weren't recorded separately, so the change is unknown."),
            None if this_way().next().is_some() => format!("{free} Which folders can be read changed since {since}, so those aren't compared."),
            None => format!("{free} Nothing {} by half a GB since {since}.", if grew { "grew" } else { "shrank" }),
        }
    }

    /// The recorded date and time of the last completed scan.
    pub fn when(&self) -> String {
        let Some(last) = self.latest() else { return "Not scanned yet".into() };
        let day = if last.day == self.today { "today".into() } else { last.day.text(self.today) };
        format!("Scanned {day} at {}", last.at)
    }
}

/// The folder this one is in, whole, the way File Explorer shows it.
pub fn place(path: &str) -> String {
    let place = path.rsplit_once('\\').map_or("", |(place, _)| place);
    if place.len() == 2 { format!("{place}\\") } else { place.to_string() }
}

/// "38.6 GB", and Windows' own words for what's too small to say that way.
pub fn in_gb(bytes: u64) -> String {
    let gb = bytes as f64 / GB;
    // From where it rounds to 0.1.
    if gb < 0.0999 { as_windows_says(bytes) } else { in_gbs(gb) }
}

/// "1,234.5 GB"
pub fn in_gbs(gb: f64) -> String {
    let tenths = (gb.abs() * 10.0).round() as u64;
    let (mut whole, mut groups) = (tenths / 10, vec![]);
    while whole >= 1000 {
        groups.push(format!("{:03}", whole % 1000));
        whole /= 1000;
    }
    groups.push(whole.to_string());
    groups.reverse();
    format!("{}.{} GB", groups.join(","), tenths % 10)
}

/// A name short enough to leave room for the figure after it.
fn brief(name: &str) -> String {
    if name.chars().count() <= 48 { name.into() } else { name.chars().take(46).collect::<String>().trim_end().to_string() + "\u{2026}" }
}

/// Whether one folder is the other or somewhere in it. Both are keys.
fn within(inner: &str, outer: &str) -> bool {
    inner.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// The parts of the picture, from the latest scan. On C: they're the usual four, the two biggest others, and the rest. On
/// another drive no folder is usual, so they're the five biggest and the rest.
fn parts(latest: &Scan) -> Vec<Part> {
    let c = latest.root() == "c:";
    let usual = [("c:\\users", "Your files and app data", Tint::Blue), ("c:\\program files", "Program Files", Tint::Green), ("c:\\program files (x86)", "Program Files (x86)", Tint::Pink)];
    let size = |key: &str| latest.size(key).unwrap_or(0.0);
    let mut parts: Vec<Part> = usual.into_iter().filter(|_| c).map(|(k, name, tint)| Part { key: k.into(), name: name.into(), tint }).collect();
    let mut others: Vec<&scan::Folder> = latest.section(latest.root()).into_iter().flat_map(|s| &s.folders).filter(|f| !["c:\\windows", "c:\\programdata"].contains(&key(&f.path).as_str()) && !parts.iter().any(|p| p.key == key(&f.path))).collect();
    others.sort_by(|a, b| b.gb.total_cmp(&a.gb));
    let tints = [Tint::Violet, Tint::Teal, Tint::Blue, Tint::Green, Tint::Pink];
    parts.extend(others.iter().zip(&tints[..if c { 2 } else { 5 }]).map(|(f, tint)| Part { key: key(&f.path), name: f.path[3..].to_string(), tint: *tint }));
    parts.sort_by(|a, b| size(&b.key).total_cmp(&size(&a.key)));
    if c {
        parts.push(Part { key: "c:\\windows".into(), name: "Windows".into(), tint: Tint::Windows });
    }
    parts.push(Part { key: String::new(), name: "Everything else".into(), tint: Tint::Rest });
    parts.push(Part { key: String::new(), name: "Unaccounted space".into(), tint: Tint::Missing });
    parts
}

fn column(scan: &Scan, parts: &[Part]) -> Column {
    let found = scan.total();
    let named = |p: &&Part| !p.key.is_empty();
    let known: f64 = parts.iter().filter(named).filter_map(|p| scan.size(&p.key)).sum();
    let sizes = parts.iter().map(|p| match p.tint {
        // Only what was counted. The estimates of what Windows keeps for itself are in no part of the picture.
        Tint::Rest => (found - known).max(0.0),
        Tint::Missing => match &scan.coverage {
            Some(c) => c.missing().map_or(0.0, |missing| missing as f64 / GB),
            None => scan.space.map_or(0.0, |(all, free)| (all - free - found).max(0.0)),
        },
        _ => scan.size(&p.key).unwrap_or(0.0),
    });
    Column { day: scan.day, sizes: sizes.collect() }
}

/// Show the folder in File Explorer. The error can be shown to the user.
pub fn show(path: &str) -> Result<(), String> {
    if !Path::new(path).is_dir() {
        return Err("That folder isn't there any more.".into());
    }
    // A program of Windows' own, by its full name, so nothing else called explorer.exe can answer.
    let explorer = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("explorer.exe");
    std::process::Command::new(explorer).arg(path).spawn().map(|_| ()).map_err(|_| "File Explorer didn't open.".into())
}

/// Show a file in File Explorer, with it picked. This is Windows' own way to ask for that: the file is named to it, and
/// no command line is made from the name. `done` is called on another thread, with words to show if it went wrong.
pub fn select(path: &str, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    let path = path.to_string();
    // File Explorer can take a second to answer when it isn't running yet, so the window doesn't wait for it.
    std::thread::spawn(move || done(select_now(&path)));
}

fn select_now(path: &str) -> Result<(), String> {
    if std::fs::symlink_metadata(path).is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)) {
        return Err("That file isn't there any more.".into());
    }
    if crate::only_looking() {
        return Err("File Explorer isn't opened in a test.".into());
    }
    // SAFETY: this thread is only for this, and is let go of at the end. The name ends in a zero and lives through the
    // call, and what Windows made for it is given back once.
    let asked = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok().and_then(|()| {
            let mut item = std::ptr::null_mut();
            let went = SHParseDisplayName(&HSTRING::from(path), None, &mut item, 0, None).and_then(|()| SHOpenFolderAndSelectItems(item, None, 0));
            CoTaskMemFree(Some(item.cast()));
            CoUninitialize();
            went
        })
    };
    asked.map_err(|_| "File Explorer didn't open.".into())
}

/// Whether anything was ever scanned, or set up to be. A new PC has neither, and that's no fault.
pub fn set_up(kept: &Kept) -> bool {
    !kept.history.as_os_str().is_empty() || !kept.own.as_os_str().is_empty() && latest::file_for(&kept.own, C).exists()
}

/// For the self-check. Reads only.
pub fn check(kept: &Kept) -> Vec<crate::Line> {
    // Only the scans are asked about here, and not the files they name.
    let scans = match open(&Kept { drive: Drive::None, ..kept.clone() }) {
        Err(e) => Err(format!("the scans can't be read: {e}")),
        Ok(Page { trouble: Some((words, why)), .. }) => Err(format!("{words} {why}")),
        Ok(page) if !page.damaged.is_empty() => Err(format!("{} damaged", page.damaged.len())),
        Ok(page) => match page.scans.last() {
            None => Err("No complete saved scans. Open Storage and it starts by itself.".into()),
            Some(s) if s.day.plus(EVERY + 2) < Day::today() => Err(format!("the last whole scan is from {}", s.day.short())),
            Some(s) => Ok(format!("{} whole, the last from {}", page.scans.len(), s.day.short())),
        },
    };
    vec![("The saved scans", scans), ("Free space", space().map(|(all, free)| format!("{} of {} GB", free >> 30, all >> 30)).ok_or("Windows won't say".into()))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(day: &str, sections: &[(&str, &[(&str, f64, &str)])], space: Option<(f64, f64)>) -> Scan {
        let mut text = String::new();
        for (root, folders) in sections {
            text += &format!("== {root}  (scanned in 1 s, loose files 1.0 GB)\n");
            folders.iter().for_each(|(path, gb, made)| text += &format!("{gb:8.1} GB {:9} files  made {made}  touched {day}  {path}\n", 7));
        }
        if let Some((all, free)) = space {
            text += &format!("SPACE {all:.1} GB in all, {free:.1} GB free\n");
        }
        scan::read(Day::read(day).unwrap(), &(text + "DONE 2026-01-01 03:04:05\n")).unwrap()
    }

    fn page(scans: Vec<Scan>) -> Page {
        Page::new(scans, vec![], Some((2000 << 30, 591 << 30)), Day::read("2026-12-27").unwrap())
    }

    #[test]
    fn exact_snapshot_gap_is_independent_of_display_rounding_and_live_capacity() {
        let day = Day::read("2026-12-26").unwrap();
        let sample = |usage: &str| {
            let text = format!("== C:\\  (scanned in 1 s, 2 folders unread, coverage {usage}, smaller folders 0.0 GB, loose files 1.0 GB)\nSPACE 4.0 GB in all, 2.0 GB free\nDONE 02:47\n");
            page(vec![scan::read(day, &text).unwrap()])
        };
        let exact = sample("1100000000/2100000000/1/1");
        let gap = |p: &Page| p.parts.iter().position(|p| p.tint == Tint::Missing)
            .map(|i| (p.columns[0].sizes[i] * GB).round() as u64);
        assert_eq!(gap(&exact), Some(1_000_000_000));
        // An estimate of what Windows keeps for itself never makes the measured difference smaller.
        let own = sample("1100000000/2100000000/1/1, own 600000000/50000000");
        assert_eq!(gap(&own), Some(1_000_000_000));
        let coverage = own.latest().unwrap().coverage.clone().unwrap();
        assert_eq!((coverage.missing(), coverage.unexplained()), (Some(1_000_000_000), Some(350_000_000)));
        let whole = |p: &Page| (p.columns[0].sizes.iter().sum::<f64>() * GB).round() as u64;
        assert_eq!((whole(&own), whole(&exact)), (2_100_000_000, 2_100_000_000));
        // Neither missing Windows data nor an overcount is spare space to add to the chart.
        assert_eq!(gap(&sample("1100000000/-/1/1")), Some(0));
        assert_eq!(gap(&sample("1100000000/1099999999/1/1")), Some(0));
    }

    #[test]
    fn first_rocker_scan_explains_the_change_in_accounting() {
        let old = scan("2026-12-12", &[("C:\\", &[])], None);
        let mut first = scan("2026-12-19", &[("C:\\", &[])], None);
        let mut latest = scan("2026-12-26", &[("C:\\", &[])], None);
        first.unread = Some(0);
        latest.unread = Some(2);
        let page = page(vec![old, first, latest]);
        assert!(page.sentence(Some(0), false, &[]).contains("2 folders unread. Scan now to see which. These scans count space differently"));
        assert_eq!(page.sentence(Some(1), true, &[]), "591 GB free. 2 folders unread. Scan now to see which. Nothing grew by half a GB since 19 Dec.");
        assert_eq!(page.sentence(None, true, &[]), "591 GB free. 2 folders unread. Scan now to see which.");
        assert_eq!(page.chart_metrics(false), "Free  591 GB   ·   Unread folders  2   ·   Rescan for names");
    }

    #[test]
    fn a_new_big_folder_is_the_first_row() {
        let was = scan("2026-12-19", &[("C:\\", &[("C:\\Users", 90.0, "2024-01-01")]), ("C:\\Users\\Public", &[("C:\\Users\\Public\\Music", 40.0, "2024-01-01"), ("C:\\Users\\Public\\Videos", 50.0, "2024-01-01")])], None);
        let is = scan(
            "2026-12-26",
            &[("C:\\", &[("C:\\Users", 103.0, "2024-01-01")]), ("C:\\Users\\Public", &[("C:\\Users\\Public\\Renders", 10.0, "2026-12-24"), ("C:\\Users\\Public\\Music", 43.0, "2024-01-01"), ("C:\\Users\\Public\\Videos", 50.1, "2024-01-01")])],
            Some((200.0, 60.0)),
        );
        let page = page(vec![was, is]);
        let rows = page.changes(0);
        assert_eq!(rows.iter().map(|r| (r.name.as_str(), r.place.as_str(), r.then)).collect::<Vec<_>>(), [("Renders", r"C:\Users\Public", Then::New), ("Music", r"C:\Users\Public", Then::Size(40.0))]);
        assert_eq!(page.sentence(Some(0), true, &rows), "591 GB free. Renders grew the most since 19 Dec, up 10.0 GB.");
        assert_eq!(page.sentence(Some(0), false, &rows), "591 GB free. Nothing shrank by half a GB since 19 Dec.");
        assert_eq!(page.when(), "Scanned 26 Dec at 03:04");
        // 200 less 60 free is 140 used, and the scan found 104.
        assert_eq!((page.parts.last().unwrap().name.as_str(), *page.columns[1].sizes.last().unwrap()), ("Unaccounted space", 36.0));
        assert_eq!(page.columns[1].sizes.iter().sum::<f64>(), 140.0);
        assert_eq!(*page.columns[0].sizes.last().unwrap(), 0.0, "a scan that didn't note the space has no such part");
    }

    #[test]
    fn scans_that_stop_at_different_levels_compare_right() {
        let shallow = ("C:\\", &[("C:\\Data", 30.0, "2024-01-01"), ("C:\\Old", 9.0, "2024-01-01")] as &[_]);
        let deeper = ("C:\\Data", &[("C:\\Data\\a", 25.0, "2024-01-01")] as &[_]);
        let grown = ("C:\\", &[("C:\\Data", 45.0, "2024-01-01")] as &[_]);
        // Only the new one looked inside Data, so Data itself is compared.
        let one = page(vec![scan("2026-12-19", &[shallow], None), scan("2026-12-26", &[grown, deeper], None)]);
        assert_eq!(one.changes(0).iter().map(|r| (r.path.as_str(), r.change, r.now)).collect::<Vec<_>>(), [("C:\\Data", 15.0, After::Size(45.0)), ("C:\\Old", -9.0, After::Gone)]);
        assert_eq!(one.saved_inside("C:\\Data", 0).unwrap(), [("a".to_string(), 25.0, None)]);
        // The other way round, nothing inside it is called gone.
        let other = page(vec![scan("2026-12-19", &[shallow, deeper], None), scan("2026-12-26", &[grown], None)]);
        assert_eq!(other.changes(0).len(), 2);
        assert_eq!(other.saved_inside("C:\\Data", 0), None);
        // Both looked inside, so only what's inside counts, and once.
        let both = page(vec![scan("2026-12-19", &[shallow, deeper], None), scan("2026-12-26", &[grown, ("C:\\Data", &[("C:\\Data\\a", 40.0, "2024-01-01")])], None)]);
        assert_eq!(both.changes(0).iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["C:\\Data\\a", "C:\\Old"]);
    }

    #[test]
    fn a_big_file_in_no_folder_shows_too() {
        let was = "== C:\\  (scanned in 1 s, loose files 5.0 GB)\nDONE 2026-12-19 01:02:03\n";
        let is = "== C:\\  (scanned in 1 s, loose files 17.5 GB)\nDONE 2026-12-26 01:02:03\n";
        let page = page([("2026-12-19", was), ("2026-12-26", is)].map(|(d, t)| scan::read(Day::read(d).unwrap(), t).unwrap()).into());
        let rows = page.changes(0);
        assert_eq!((rows[0].name.as_str(), rows[0].place.as_str(), rows[0].path.as_str(), rows[0].change, rows[0].loose), ("Loose files", "C:\\", "C:\\", 12.5, true));
    }

    #[test]
    fn small_folders_that_grew_together_show_when_both_scans_added_them_up() {
        let text = |small: &str, loose: f64, day: &str| format!("== C:\\  (scanned in 1 s, {small}loose files {loose:.1} GB)\n    9.0 GB   7 files  made 2024-01-01  touched {day}  C:\\Data\nDONE {day} 01:02:03\n");
        let scan = |small: &str, loose: f64, day: &str| scan::read(Day::read(day).unwrap(), &text(small, loose, day)).unwrap();
        // Ours on both days: 3 GB more in folders too small to list, and 0.2 GB more in files.
        let ours = page(vec![scan("smaller folders 1.0 GB, ", 5.0, "2026-12-19"), scan("smaller folders 4.0 GB, ", 5.2, "2026-12-26")]);
        let rows = ours.changes(0);
        assert_eq!((rows.len(), rows[0].name.as_str(), rows[0].then, rows[0].now, rows[0].loose), (1, LOOSE_AND_SMALL, Then::Size(6.0), After::Size(9.2), true));
        assert_eq!(ours.latest().unwrap().total(), 18.2);
        // The weekly script's first, then ours: it never counted them, so they can't be said to have grown.
        let mixed = page(vec![scan("", 5.0, "2026-12-19"), scan("smaller folders 4.0 GB, ", 5.2, "2026-12-26")]);
        assert_eq!(mixed.changes(0).len(), 0);
        let mixed = page(vec![scan("", 5.0, "2026-12-19"), scan("smaller folders 4.0 GB, ", 5.6, "2026-12-26")]);
        let rows = mixed.changes(0);
        assert!(rows.len() == 1 && rows[0].name == LOOSE && (rows[0].change - 0.6).abs() < 1e-9);
    }

    #[test]
    fn rockers_own_scans_go_on_from_the_older_ones() {
        let old = |day| scan(day, &[("C:\\", &[])], None);
        let new = |day| Scan { unread: Some(0), ..old(day) };
        let days = |all: Vec<Scan>| all.iter().map(|s| (s.day.day, s.unread.is_some())).collect::<Vec<_>>();
        // The weekly script goes on after Rocker's first one. What it counts can't be compared, so it isn't shown.
        let all = together(vec![old("2026-12-12"), old("2026-12-19"), old("2026-12-26")], vec![new("2026-12-20")], Some(new("2026-12-28")));
        assert_eq!(days(all.clone()), [(12, false), (19, false), (20, true), (28, true)]);
        // The one to compare with counted the same way, and with none like that it's the last one.
        assert_eq!(page(all).before(), Some(2));
        let first = together(vec![old("2026-12-12"), old("2026-12-19")], vec![new("2026-12-28")], Some(new("2026-12-28")));
        assert_eq!((days(first.clone()), page(first).before()), (vec![(12, false), (19, false), (28, true)], Some(1)));
        assert_eq!(days(together(vec![old("2026-12-12")], vec![], None)), [(12, false)]);
    }

    #[test]
    fn the_biggest_files_are_said_in_words() {
        let file = |gb: f64| big::File { path: "C:\\a".into(), bytes: (gb * GB) as u64, touched: 0 };
        let mut page = page(vec![scan("2026-12-26", &[("C:\\", &[])], None)]);
        assert_eq!(page.files_sentence(false), "591 GB free.");
        page.big = Some(vec![file(1200.0)]);
        assert_eq!(page.files_sentence(false), "591 GB free. The biggest file takes 1,200.0 GB.");
        page.big = Some(vec![file(40.0), file(2.5)]);
        assert_eq!(page.files_sentence(false), "591 GB free. The 2 biggest files take 42.5 GB.");
        // 2,000 GB less 591 free.
        assert_eq!([40.0, 2.5, 1500.0].map(|gb| page.share((gb * GB) as u64)), [Some("3% of what's on C:".into()), Some("under 1% of what's on C:".into()), None]);
        assert_eq!([0.04, 0.1, 999.96, 1234.56].map(|gb| in_gb((gb * GB) as u64)), [as_windows_says((0.04 * GB) as u64), "0.1 GB".into(), "1,000.0 GB".into(), "1,234.6 GB".into()]);
    }

    #[test]
    fn a_missing_file_is_said_and_a_test_opens_nothing() {
        let (tell, told) = std::sync::mpsc::channel();
        select(r"C:\no such folder\nothing.bin", move |went| tell.send(went).unwrap());
        assert_eq!(told.recv().unwrap(), Err("That file isn't there any more.".into()));
        assert!(!set_up(&Kept::default()));
        assert!(set_up(&Kept { history: "x".into(), ..Kept::default() }));
    }

    #[test]
    fn a_folder_only_one_scan_could_read_didnt_shrink_or_grow() {
        let text = |day: &str, unread: &str, folders: &str| format!("== C:\\  (scanned in 1 s, {unread}, smaller folders 0.0 GB, loose files 1.0 GB)\n{folders}DONE {day} 01:02:03\n");
        let folder = |gb: f64, path: &str| format!("{gb:8.1} GB   7 files  made 2024-01-01  touched 2026-12-12  {path}\n");
        let scan = |day: &str, unread: &str, folders: &[(f64, &str)]| scan::read(Day::read(day).unwrap(), &text(day, unread, &folders.iter().map(|(gb, path)| folder(*gb, path)).collect::<String>())).unwrap();
        let all = [(90.0, "C:\\Films"), (50.0, "C:\\Data"), (9.0, "C:\\Old")];
        // One folder is shut now, one has a shut one inside it, and one is really gone.
        let shut = || scan("2026-12-26", "2 folders unread, names dC:\\Films|oC:\\Data\\in%20it", &[(30.0, "C:\\Data")]);
        let read = |day| scan(day, "0 folders unread", &all);
        let rows = |page: &Page| page.changes(0).iter().map(|r| (r.name.clone(), r.then, r.now, r.unsure)).collect::<Vec<_>>();
        let less = page(vec![read("2026-12-19"), shut()]);
        assert_eq!(rows(&less), [("Films".into(), Then::Size(90.0), After::Unread, true), ("Data".into(), Then::Size(50.0), After::Size(30.0), true), ("Old".into(), Then::Size(9.0), After::Gone, false)]);
        assert_eq!(less.sentence(Some(0), false, &less.changes(0)), "591 GB free. 2 folders unread. Old shrank the most since 19 Dec, down 9.0 GB.");
        assert_eq!(less.unread().iter().map(|u| (u.path.as_str(), u.denied)).collect::<Vec<_>>(), [("C:\\Films", true), ("C:\\Data\\in it", false)]);
        // The other way round, they didn't grow.
        let more = page(vec![Scan { day: Day::read("2026-12-19").unwrap(), ..shut() }, scan("2026-12-26", "0 folders unread", &all[..2])]);
        assert_eq!(rows(&more), [("Films".into(), Then::Unread, After::Size(90.0), true), ("Data".into(), Then::Size(30.0), After::Size(50.0), true)]);
        assert_eq!(more.sentence(Some(0), true, &more.changes(0)), "591 GB free. Which folders can be read changed since 19 Dec, so those aren't compared.");
        // A search says the same.
        let found = |page: &Page| page.find("data", Some(0), &page.changes(0)).iter().map(|r| (r.name.clone(), r.then, r.now, r.unsure)).collect::<Vec<_>>();
        assert_eq!(found(&less), [("Data".into(), Then::Size(50.0), After::Size(30.0), true)]);
        assert_eq!(found(&more), [("Data".into(), Then::Size(30.0), After::Size(50.0), true)]);
        assert_eq!(more.find("films", Some(0), &more.changes(0)).iter().map(|r| (r.then, r.now, r.unsure)).collect::<Vec<_>>(), [(Then::Unread, After::Size(90.0), true)]);
        // Unread both times is nothing new.
        let same = page(vec![Scan { day: Day::read("2026-12-19").unwrap(), ..shut() }, scan("2026-12-26", "2 folders unread, names dC:\\Films|oC:\\Data\\in%20it", &[(20.0, "C:\\Data")])]);
        assert_eq!(rows(&same), [("Data".into(), Then::Size(30.0), After::Size(20.0), false)]);
    }

    #[test]
    fn one_folder_of_scans_that_cant_be_read_doesnt_hide_the_other() {
        let root = saved::tests::scratch("open");
        let (own, history) = (root.join("own"), root.join("history"));
        std::fs::create_dir(&own).unwrap();
        // Not a folder, so Windows can't list it.
        std::fs::write(&history, "").unwrap();
        let kept = Kept { own: own.clone(), history, drive: Drive::None };
        assert!(open(&kept).is_err(), "there's nothing to show");
        let text = |day: &str| format!("== C:\\  (scanned in 1 s, 0 folders unread, smaller folders 0.0 GB, loose files 1.0 GB)\nDONE {day} 01:02:03\n");
        std::fs::write(own.join("snapshot-2026-12-20.txt"), text("2026-12-20")).unwrap();
        // From when the clock was wrong. It would always be the latest.
        std::fs::write(own.join("snapshot-2099-12-20.txt"), text("2099-12-20")).unwrap();
        let page = open(&kept).unwrap();
        assert_eq!((page.scans.len(), page.when().contains("20 Dec"), page.trouble.unwrap().0), (1, true, "The folder with older scans can't be read."));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_made_up_drive_is_never_the_real_one() {
        let made = Drive::StandIn(r"D:\made up".into());
        assert_eq!(made.real(r"C:\Films\one.mov"), Some(r"D:\made up\Films\one.mov".into()));
        assert_eq!([r"C:\..\..\Windows", r"C:\D:\else", "C:"].map(|path| made.real(path)), [None, None, None]);
        assert_eq!((Drive::None.real(r"C:\Windows"), Drive::None.gone(r"C:\no such folder")), (None, false));
        assert_eq!(Drive::This.real(r"C:\Windows"), Some(r"C:\Windows".into()));
    }

    #[test]
    fn each_made_up_drive_has_a_folder_of_its_own() {
        let root = saved::tests::scratch("drives");
        for folder in ["drive", "drive-d", "drive-x"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::write(root.join("drive-e"), "a file is no drive").unwrap();
        let made = Drive::StandIn(root.join("drive"));
        assert_eq!(made.roots(), ["C:\\", "D:\\", "X:\\"]);
        assert_eq!((made.of(C), made.of("d:")), (made.clone(), Drive::StandIn(root.join("drive-d"))));
        assert_eq!(made.of("D:\\").real(r"D:\Films"), Some(root.join("drive-d").join("Films")));
        assert_eq!((Drive::None.roots(), Drive::None.of("D:\\"), Drive::This.of("D:\\")), (vec![C.to_string()], Drive::None, Drive::This));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn each_drive_has_its_own_scans_and_history() {
        let root = saved::tests::scratch("two-drives");
        let text = |drive: &str, gb: f64| format!("== {drive}\\  (scanned in 1 s, 0 folders unread, smaller folders 0.0 GB, loose files 1.0 GB)\n{gb:8.1} GB 7 files  made 2024-01-01  touched 2026-12-19  {drive}\\Films\nSPACE 100.0 GB in all, 20.0 GB free\nDONE 02:47\n");
        for (name, drive, gb) in [("snapshot-2026-12-12.txt", "C:", 5.0), ("snapshot-2026-12-19.txt", "C:", 9.0), ("snapshot-d-2026-12-19.txt", "D:", 30.0), ("snapshot-e-2026-12-19.txt", "D:", 30.0)] {
            std::fs::write(root.join(name), text(drive, gb)).unwrap();
        }
        let kept = Kept { own: root.clone(), ..Default::default() };
        let films = |page: &Page, key: &str| page.scans.iter().map(|s| s.size(key)).collect::<Vec<_>>();
        // The names C:'s always had still open.
        let c = open(&kept).unwrap();
        assert_eq!((films(&c, "c:\\films"), c.letter()), (vec![Some(5.0), Some(9.0)], "C:"));
        let d = open_on(&kept, "D:\\").unwrap();
        assert_eq!((films(&d, "d:\\films"), d.letter(), d.damaged.len()), (vec![Some(30.0)], "D:", 0));
        assert_eq!((d.scans[0].total(), place(r"D:\Films"), d.share(8 << 30).unwrap()), (31.0, "D:\\".to_string(), "10% of what's on D:".to_string()));
        // Nothing on it is usual, so the picture has its own folders and the rest.
        assert_eq!(d.parts.iter().map(|p| (p.name.as_str(), p.tint)).collect::<Vec<_>>(), [("Films", Tint::Violet), ("Everything else", Tint::Rest), ("Unaccounted space", Tint::Missing)]);
        // One with the wrong drive in it is no scan of this one.
        let e = open_on(&kept, "E:\\").unwrap();
        assert_eq!((e.scans.len(), e.damaged.len()), (0, 1));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_biggest_folders_are_never_inside_each_other() {
        let old = "2024-01-01";
        let folders: &[(&str, &[(&str, f64, &str)])] = &[
            ("C:\\", &[("C:\\Samples", 400.0, old), ("C:\\Games", 100.0, old), ("C:\\Windows", 40.0, old), ("C:\\Half", 30.0, old)]),
            ("C:\\Samples", &[("C:\\Samples\\studio", 398.0, old)]),
            ("C:\\Samples\\studio", &[("C:\\Samples\\studio\\AppData", 120.0, old), ("C:\\Samples\\studio\\Videos", 200.0, old), ("C:\\Samples\\studio\\Work", 60.0, old)]),
            // The one it's in was never opened up, as the weekly script could do.
            ("C:\\Samples\\studio\\AppData\\Local", &[("C:\\Samples\\studio\\AppData\\Local\\Cache", 50.0, old), ("C:\\Samples\\studio\\AppData\\Local\\Maps", 30.0, old)]),
            ("C:\\Samples\\studio\\Work", &[("C:\\Samples\\studio\\Work\\one", 10.0, old), ("C:\\Samples\\studio\\Work\\two", 8.0, old)]),
            ("C:\\Half", &[("C:\\Half\\exactly", 15.0, old)]),
        ];
        let is = scan("2026-12-26", folders, None);
        let one = page(vec![is.clone()]);
        let rows = one.biggest(None);
        let named = |rows: &[Row]| rows.iter().map(|r| r.path.trim_start_matches("C:\\").to_string()).collect::<Vec<_>>();
        // Samples is only the way to studio, and studio to the three in it. Work holds most of what it has itself, and so does a
        // folder with exactly half of it in another.
        assert_eq!(named(&rows), ["Samples\\studio\\Videos", "Games", "Samples\\studio\\Work", "Samples\\studio\\AppData\\Local\\Cache", "Windows", "Half", "Samples\\studio\\AppData\\Local\\Maps"]);
        assert!(rows.iter().all(|a| rows.iter().all(|b| a.path == b.path || !within(&key(&a.path), &key(&b.path)))));
        assert_eq!((rows[0].then, rows[0].now, rows[0].change, rows[0].place.as_str()), (Then::Unknown, After::Size(200.0), 0.0, "C:\\Samples\\studio"));
        assert_eq!(one.folders_sentence(false, &rows), "591 GB free. The 7 biggest folders take 510.0 GB.");
        // A second scan says how each compares. It changes nothing about which they are.
        let was = scan("2026-12-19", &[("C:\\", &[("C:\\Samples", 300.0, old), ("C:\\Games", 70.0, old)])], None);
        let two = page(vec![was, is]);
        assert_eq!(named(&two.biggest(Some(0))), named(&rows));
        let games = |r: &&Row| r.name == "Games";
        assert_eq!(two.biggest(Some(0)).iter().find(games).map(|r| (r.then, r.change)), Some((Then::Size(70.0), 30.0)));
        // A drive with a great many folders shows the first 50 of them.
        let many: Vec<(String, f64)> = (0..80).map(|i| (format!("C:\\folder {i:02}"), 1.0 + i as f64)).collect();
        let many: Vec<(&str, f64, &str)> = many.iter().map(|(path, gb)| (path.as_str(), *gb, old)).collect();
        let many = page(vec![scan("2026-12-26", &[("C:\\", &many[..])], None)]).biggest(None);
        assert_eq!((many.len(), many[0].name.as_str(), many[49].name.as_str()), (50, "folder 79", "folder 30"));
        assert!(page(vec![]).biggest(None).is_empty());
    }

    #[test]
    fn finding_a_folder_covers_the_whole_scan() {
        let was = scan("2026-12-19", &[("C:\\", &[("C:\\Sample media", 44.0, "2024-01-01"), ("C:\\Users", 90.0, "2024-01-01"), ("C:\\Old media", 9.0, "2024-01-01")])], None);
        let is = scan(
            "2026-12-26",
            &[
                ("C:\\", &[("C:\\Sample media", 43.0, "2024-01-01"), ("C:\\Users", 90.0, "2024-01-01"), ("C:\\Media kit", 2.0, "2026-12-24")]),
                ("C:\\Sample media", &[("C:\\Sample media\\Clips", 30.0, "2024-01-01")]),
            ],
            None,
        );
        let page = page(vec![was, is]);
        let changes = page.changes(0);
        let find = |typed: &str| page.find(typed, Some(0), &changes).into_iter().map(|r| (r.name, r.then, r.now, r.change)).collect::<Vec<_>>();
        // One that shrank, a new one, and one that's gone, and then what's only inside one of them.
        assert_eq!(find(" MEDIA "), [
            ("Sample media".to_string(), Then::Size(44.0), After::Size(43.0), -1.0),
            ("Media kit".to_string(), Then::New, After::Size(2.0), 2.0),
            ("Old media".to_string(), Then::Size(9.0), After::Gone, -9.0),
            ("Clips".to_string(), Then::Unknown, After::Size(30.0), 0.0),
        ]);
        // One that didn't change, by its own name and by the picture's name for it.
        for typed in ["users", "your files"] {
            assert_eq!(find(typed), [("Users".to_string(), Then::Size(90.0), After::Size(90.0), 0.0)], "{typed}");
        }
        assert!(find("nothing like this").is_empty() && find("  ").is_empty());
        // One scan is enough to find a folder in.
        let one = Page::new(vec![page.scans[1].clone()], vec![], None, page.today);
        assert_eq!(one.find("kit", None, &[]).iter().map(|r| (r.name.as_str(), r.then)).collect::<Vec<_>>(), [("Media kit", Then::Unknown)]);
    }

    #[test]
    fn one_scan_or_none_still_opens() {
        let one = page(vec![scan("2026-12-01", &[("C:\\", &[("C:\\Users", 90.0, "2024-01-01")])], None)]);
        assert_eq!((one.before(), one.changes(0).len()), (None, 0));
        assert_eq!(one.when(), "Scanned 1 Dec at 03:04");
        let none = page(vec![]);
        assert_eq!((none.when().as_str(), none.sentence(None, true, &[]).as_str()), ("Not scanned yet", "591 GB free."));
        assert_eq!([r"C:\Users\Public\a\b", r"C:\SampleFolder", r"C:\Samples\OtherUser\b"].map(place), [r"C:\Users\Public\a", "C:\\", r"C:\Samples\OtherUser"]);
    }
}

#[cfg(test)]
mod regressions;
