//! What filled C:, by comparing the saved scans. Opening the page reads a few small files and asks Windows how much is
//! free. Looking inside a folder on request can walk the disk.
//!
//! The scan itself is `run`, in a program of its own that ends when it's done: `walk` adds the drive up into a `tree`,
//! `scan` writes the small snapshot the page reads, and `saved` keeps the whole tree, packed by `pack`.

pub mod day;
pub mod inside;
pub mod pack;
pub mod run;
pub mod saved;
pub mod scan;
pub mod tree;
pub mod walk;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::{DISK_SPACE_INFORMATION, GetDiskSpaceInformationW, GetVolumePathNameW};
use windows::Win32::UI::Shell::StrFormatByteSizeW;
use windows::core::HSTRING;

use day::Day;
use scan::{Scan, key};

pub const GB: f64 = 1_073_741_824.0;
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
    /// What the drive holds and has free now, from Windows. None if it won't say.
    pub space: Option<(u64, u64)>,
    pub scans: Vec<Scan>,
    pub damaged: Vec<Day>,
    pub parts: Vec<Part>,
    pub columns: Vec<Column>,
    pub today: Day,
    /// The person's own folder, which the page calls Home.
    pub home: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Then {
    Size(f64),
    /// Made since that scan.
    New,
    /// It was there, or could have been, and too small to list.
    Small,
    /// There's no scan to compare with, or that one didn't look where this folder is.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum After {
    Size(f64),
    Small,
    Gone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub path: String,
    /// The files directly in `path`, and not in any folder inside it.
    pub loose: bool,
    pub name: String,
    /// The folder it's in, showing the user's profile folder as Home.
    pub place: String,
    pub then: Then,
    pub now: After,
    pub change: f64,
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

/// What the drive holds and has free, in bytes, the way Windows counts it.
pub fn space() -> Option<(u64, u64)> {
    Usage::read(&HSTRING::from(r"C:\")).map(|usage| usage.space())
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

/// Read the saved scans in this folder.
pub fn open(folder: &Path, home: &str) -> std::io::Result<Page> {
    let (scans, damaged) = scan::read_all(folder)?;
    Ok(Page::new(scans, damaged, space(), Day::today(), home))
}

/// Use the latest snapshot's recorded capacity when opening sample data.
pub fn open_sample(folder: &Path, home: &str) -> std::io::Result<Page> {
    let (scans, damaged) = scan::read_all(folder)?;
    let space = scans.last().and_then(|scan| scan.space)
        .map(|(all, free)| ((all * GB).round() as u64, (free * GB).round() as u64));
    Ok(Page::new(scans, damaged, space, Day::today(), home))
}

impl Page {
    pub fn new(scans: Vec<Scan>, damaged: Vec<Day>, space: Option<(u64, u64)>, today: Day, home: &str) -> Page {
        let parts = scans.last().map(parts).unwrap_or_default();
        let columns = scans.iter().map(|s| column(s, &parts)).collect::<Vec<_>>();
        let mut page = Page { space, scans, damaged, parts, columns, today, home: key(home) };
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

    pub fn latest(&self) -> Option<&Scan> {
        self.scans.last()
    }

    /// The scan to compare with when the page opens: the one before the latest.
    pub fn before(&self) -> Option<usize> {
        self.scans.len().checked_sub(2)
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
        let mut rows = vec![];
        for section in &both {
            let folders = [is, was].map(|s| s.section(section).map(|s| s.folders.as_slice()).unwrap_or_default());
            let mut seen = std::collections::HashSet::new();
            for f in folders.into_iter().flatten() {
                let key = key(&f.path);
                if opened(&key) || !seen.insert(key.clone()) {
                    continue;
                }
                let (before, after) = (was.size(&key), is.size(&key));
                let change = after.unwrap_or(0.0) - before.unwrap_or(0.0);
                if change.abs() < CHANGED {
                    continue;
                }
                rows.push(Row {
                    name: f.path.rsplit('\\').next().unwrap_or(&f.path).to_string(),
                    place: self.place(&f.path),
                    path: f.path.clone(),
                    loose: false,
                    then: match before {
                        Some(gb) => Then::Size(gb),
                        None if f.made.is_some_and(|d| d > was.day) => Then::New,
                        None => Then::Small,
                    },
                    now: match after {
                        Some(gb) => After::Size(gb),
                        None if Path::new(&f.path).exists() => After::Small,
                        None => After::Gone,
                    },
                    change,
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
                rows.push(Row { name: name.into(), place: self.place(&format!("{}\\x", path.trim_end_matches('\\'))), path, loose: true, then: Then::Size(then), now: After::Size(now), change: now - then });
            }
        }
        rows.sort_by(|a, b| b.change.abs().total_cmp(&a.change.abs()).then_with(|| (&a.path, a.loose).cmp(&(&b.path, b.loose))));
        rows
    }

    /// Every folder the latest scan lists that fits what he typed, whether it changed or not, and what `changes` found that
    /// isn't in it any more. A name that fits comes before a folder that's only inside one, and then the biggest is first.
    pub fn find(&self, typed: &str, from: Option<usize>, changes: &[Row]) -> Vec<Row> {
        let typed = typed.trim().to_lowercase();
        let Some(is) = self.latest().filter(|_| !typed.is_empty()) else { return vec![] };
        let was = from.filter(|f| !self.different_measurement(*f)).and_then(|f| self.scans.get(f));
        let mut rows: Vec<Row> = changes.iter().filter(|r| r.loose || !matches!(r.now, After::Size(_))).cloned().collect();
        let mut seen = HashSet::new();
        for f in is.sections.values().flat_map(|s| &s.folders) {
            let key = key(&f.path);
            let then = match was {
                Some(was) => match was.size(&key) {
                    Some(gb) => Then::Size(gb),
                    None if f.made.is_some_and(|d| d > was.day) => Then::New,
                    None if was.section(scan::parent(&key)).is_some() => Then::Small,
                    None => Then::Unknown,
                },
                None => Then::Unknown,
            };
            if seen.insert(key) {
                rows.push(Row {
                    name: f.path.rsplit('\\').next().unwrap_or(&f.path).to_string(),
                    place: self.place(&f.path),
                    path: f.path.clone(),
                    loose: false,
                    then,
                    now: After::Size(f.gb),
                    change: match then {
                        Then::Size(gb) => f.gb - gb,
                        Then::New | Then::Small => f.gb,
                        Then::Unknown => 0.0,
                    },
                });
            }
        }
        // The picture has names of its own for some of them, such as "Your files and app data".
        let drawn = |r: &Row| !r.loose && self.parts.iter().any(|p| !p.key.is_empty() && p.key == key(&r.path) && p.name.to_lowercase().contains(&typed));
        let named = |r: &Row| r.name.to_lowercase().contains(&typed) || drawn(r);
        let size = |r: &Row| if let After::Size(gb) = r.now { gb } else { 0.0 };
        rows.retain(|r| named(r) || r.path.to_lowercase().contains(&typed));
        rows.sort_by(|a, b| named(b).cmp(&named(a)).then_with(|| size(b).total_cmp(&size(a))).then_with(|| (&a.path, a.loose).cmp(&(&b.path, b.loose))));
        rows
    }

    /// The folder this one is in, as the page shows it.
    pub fn place(&self, path: &str) -> String {
        let place = path.rsplit_once('\\').map_or("", |(place, _)| place);
        match place.get(..self.home.len()) {
            Some(home) if !self.home.is_empty() && home.to_lowercase() == self.home && place[home.len()..].starts_with(['\\']) => format!("Home{}", &place[home.len()..]),
            Some(home) if !self.home.is_empty() && home.to_lowercase() == self.home && place.len() == home.len() => "Home".into(),
            _ if place.len() == 2 => format!("{place}\\"),
            _ => place.to_string(),
        }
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
        let mut inside: Vec<(String, f64, Option<f64>)> = now
            .folders
            .iter()
            .map(|f| {
                let name = f.path.rsplit('\\').next().unwrap_or(&f.path).to_string();
                (name, f.gb, was.map(|w| f.gb - w.folders.iter().find(|o| scan::key(&o.path) == scan::key(&f.path)).map_or(0.0, |o| o.gb)))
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

    pub fn sample_sentence(&self, from: Option<usize>, grew: bool, rows: &[Row]) -> String {
        let free = self.space.map_or_else(|| "No free space recorded in the sample.".into(),
            |(_, free)| format!("{} free in the sample scan.", as_windows_says(free)));
        self.describe(free, from, grew, rows)
    }

    fn describe(&self, free: String, from: Option<usize>, grew: bool, rows: &[Row]) -> String {
        let Some(latest) = self.latest() else { return free };
        let free = match latest.unread {
            Some(1) => format!("{free} 1 folder unread."),
            Some(n) if n > 1 => format!("{free} {n} folders unread."),
            _ => free,
        };
        let Some(was) = from.and_then(|f| self.scans.get(f)) else { return free };
        // The old weekly script counted file lengths. Rocker counts allocated storage
        // and deduplicates links. Retain the rows but don't call that difference growth.
        if from.is_some_and(|f| self.different_measurement(f)) {
            return format!("{free} These scans count space differently. Pick scans from the same version to compare.");
        }
        let since = was.day.text(self.today);
        match rows.iter().find(|r| (r.change > 0.0) == grew) {
            Some(r) => format!("{free} {} {} the most since {since}, {} {:.1} GB.", brief(&r.name), if grew { "grew" } else { "shrank" }, if grew { "up" } else { "down" }, r.change.abs()),
            None => format!("{free} Nothing {} by half a GB since {since}.", if grew { "grew" } else { "shrank" }),
        }
    }

    /// The recorded date and time of the last completed scan.
    pub fn when(&self) -> String {
        let Some(last) = self.latest() else { return "Not scanned yet".into() };
        format!("Scanned {} at {}", last.day.text(self.today), last.at)
    }
}

/// The parts of the picture, from the latest scan: the usual four, the two biggest others, and the rest.
/// A name short enough to leave room for the figure after it.
fn brief(name: &str) -> String {
    if name.chars().count() <= 48 { name.into() } else { name.chars().take(46).collect::<String>().trim_end().to_string() + "\u{2026}" }
}

fn parts(latest: &Scan) -> Vec<Part> {
    let usual = [("c:\\users", "Your files and app data", Tint::Blue), ("c:\\program files", "Program Files", Tint::Green), ("c:\\program files (x86)", "Program Files (x86)", Tint::Pink)];
    let size = |key: &str| latest.size(key).unwrap_or(0.0);
    let mut parts: Vec<Part> = usual.map(|(k, name, tint)| Part { key: k.into(), name: name.into(), tint }).into();
    let mut others: Vec<&scan::Folder> = latest.sections["c:"].folders.iter().filter(|f| !["c:\\windows", "c:\\programdata"].contains(&key(&f.path).as_str()) && !parts.iter().any(|p| p.key == key(&f.path))).collect();
    others.sort_by(|a, b| b.gb.total_cmp(&a.gb));
    parts.extend(others.iter().zip([Tint::Violet, Tint::Teal]).map(|(f, tint)| Part { key: key(&f.path), name: f.path[3..].to_string(), tint }));
    parts.sort_by(|a, b| size(&b.key).total_cmp(&size(&a.key)));
    parts.push(Part { key: "c:\\windows".into(), name: "Windows".into(), tint: Tint::Windows });
    parts.push(Part { key: String::new(), name: "Everything else".into(), tint: Tint::Rest });
    parts.push(Part { key: String::new(), name: "Unaccounted space".into(), tint: Tint::Missing });
    parts
}

fn column(scan: &Scan, parts: &[Part]) -> Column {
    let found = scan.total();
    let named = |p: &&Part| !p.key.is_empty();
    let known: f64 = parts.iter().filter(named).filter_map(|p| scan.size(&p.key)).sum();
    let sizes = parts.iter().map(|p| match p.tint {
        Tint::Rest => (found - known).max(0.0),
        Tint::Missing => match &scan.coverage {
            Some(c) => c.used.map_or(0.0, |used| used.saturating_sub(c.counted) as f64 / GB),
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

/// For the self-check. Reads only.
pub fn check(folder: &Path) -> Vec<crate::Line> {
    let scans = match scan::read_all(folder) {
        Err(e) => Err(format!("the scans can't be read: {e}")),
        Ok((_, bad)) if !bad.is_empty() => Err(format!("{} damaged", bad.len())),
        Ok((all, _)) => match all.last() {
            None if folder.as_os_str().is_empty() => Err("No scan folder is configured. Set disk_scans in settings.json.".into()),
            None => Err("No complete saved scans. Check the scan folder and schedule.".into()),
            Some(s) if s.day.plus(EVERY + 2) < Day::today() => Err(format!("the last whole scan is from {}", s.day.short())),
            Some(s) => Ok(format!("{} whole, the last from {}", all.len(), s.day.short())),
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
        Page::new(scans, vec![], Some((2000 << 30, 591 << 30)), Day::read("2026-12-27").unwrap(), "C:\\Users\\Public")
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
        assert!(page.sentence(Some(0), false, &[]).contains("2 folders unread. These scans count space differently"));
        assert_eq!(page.sentence(Some(1), true, &[]), "591 GB free. 2 folders unread. Nothing grew by half a GB since 19 Dec.");
        assert_eq!(page.sentence(None, true, &[]), "591 GB free. 2 folders unread.");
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
        assert_eq!(rows.iter().map(|r| (r.name.as_str(), r.place.as_str(), r.then)).collect::<Vec<_>>(), [("Renders", "Home", Then::New), ("Music", "Home", Then::Size(40.0))]);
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
        let one = Page::new(vec![page.scans[1].clone()], vec![], None, page.today, "C:\\Users\\Public");
        assert_eq!(one.find("kit", None, &[]).iter().map(|r| (r.name.as_str(), r.then)).collect::<Vec<_>>(), [("Media kit", Then::Unknown)]);
    }

    #[test]
    fn one_scan_or_none_still_opens() {
        let one = page(vec![scan("2026-12-01", &[("C:\\", &[("C:\\Users", 90.0, "2024-01-01")])], None)]);
        assert_eq!((one.before(), one.changes(0).len()), (None, 0));
        assert_eq!(one.when(), "Scanned 1 Dec at 03:04");
        let none = page(vec![]);
        assert_eq!((none.when().as_str(), none.sentence(None, true, &[]).as_str()), ("Not scanned yet", "591 GB free."));
        assert_eq!([r"C:\Users\Public\a\b", r"C:\SampleFolder", r"C:\Samples\OtherUser\b"].map(|path| none.place(path)), [r"Home\a", "C:\\", r"C:\Samples\OtherUser"]);
    }
}
