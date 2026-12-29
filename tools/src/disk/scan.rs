//! Reads and writes the snapshots, one small text file for each day. They're what the page opens, so it never has to
//! unpack a whole scan. Nothing here walks the disk.
//!
//! A snapshot has a section for each folder that was opened up, with a line for everything inside it over 0.45 GB, and
//! ends with DONE. One that's unfinished or damaged is left out whole, because a wrong size is worse than none.
//!
//! The weekly script wrote these first, and its files still read. Ours say more, all of it inside the brackets of a
//! section's first line, where the older readers skip it: the folders too small to list, added together, and in the
//! drive's own line which folders couldn't be read, the bytes that were counted, and what Windows said was used.

use std::collections::HashMap;
use std::fmt::Write;
use std::io::ErrorKind;
use std::path::Path;

use super::GB;
use super::day::Day;
use super::tree::Tree;

/// The least a folder must hold to be listed.
pub const LISTED: f64 = 0.45;
/// A folder this big is opened up on any drive, so what's in it, and what grew, shows by name.
const OPENED: f64 = 20.0;

/// How big a folder must be to be opened up on a drive that holds this much. On a small drive 20 GB is most of what's
/// there, and the list would stop at Users. So it's a fiftieth of what's there, from 1 GB up to 20.
fn opened_from(all: f64) -> f64 {
    (all / 50.0).clamp(1.0, OPENED)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub path: String,
    /// In GB of 1,073,741,824 bytes, the same as Windows shows.
    pub gb: f64,
    pub made: Option<Day>,
}

/// What one folder that was opened up had directly inside it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Section {
    pub folders: Vec<Folder>,
    /// Files that are in no folder inside it.
    pub loose: f64,
    /// The folders inside it that are too small to list, added together. None in the weekly script's snapshots, which
    /// left them out.
    pub small: Option<f64>,
}

/// What was measured: the space that was added up, and what Windows says is used. `own` is only an estimate, and is never
/// added to either.
#[derive(Debug, Clone, PartialEq)]
pub struct Coverage {
    pub counted: u64,
    pub used: Option<u64>,
    pub denied: u64,
    pub unverified: u64,
    pub own: Own,
}

/// About how much Windows keeps for the whole drive, which is in no folder: the file table, and its list of changes. An
/// ordinary account may ask how long they are, and not what they take on the drive, so these are estimates. 0 is for one
/// Windows didn't tell. A scan from before this has neither.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Own {
    pub table: u64,
    pub journal: u64,
}

impl Own {
    pub fn all(&self) -> u64 {
        self.table.saturating_add(self.journal)
    }
}

impl Coverage {
    /// What's used and wasn't counted. Both sides of it were measured.
    pub fn missing(&self) -> Option<u64> {
        self.used.map(|used| used.saturating_sub(self.counted))
    }

    /// About how much of that is still without a reason, after the estimates.
    pub fn unexplained(&self) -> Option<u64> {
        self.missing().map(|missing| missing.saturating_sub(self.own.all()))
    }
}

/// A folder that couldn't be read, or not all of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Unread {
    pub path: String,
    /// This account isn't let in. Otherwise something else went wrong.
    pub denied: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    pub day: Day,
    /// When it finished, as "02:47".
    pub at: String,
    /// By the folder's path, in lower case and without a slash at the end.
    pub sections: HashMap<String, Section>,
    /// Each opened folder's path as it's written, by the same key.
    pub names: HashMap<String, String>,
    /// What Windows said the drive holds and has free, in GB, when the scan ended. Older scans didn't write it down.
    pub space: Option<(f64, f64)>,
    /// How many folders Windows wouldn't let the scan read. None in the weekly script's snapshots, which didn't count.
    pub unread: Option<u64>,
    /// Each of them by name. None when the scan didn't write the names down.
    pub unread_folders: Option<Vec<Unread>>,
    /// Same-scan bytes and counts. Never inferred from rounded GB or today's drive state.
    pub coverage: Option<Coverage>,
}

pub fn key(path: &str) -> String {
    path.to_lowercase().trim_end_matches('\\').to_string()
}

pub fn parent(key: &str) -> &str {
    key.rsplit_once('\\').map_or("", |(parent, _)| parent)
}

/// Whether a key is a whole drive's.
fn is_drive(key: &str) -> bool {
    matches!(key.as_bytes(), [_, b':'])
}

/// How the names of a drive's snapshots start. C: is the only one there was, so its own say no letter, and the older
/// versions of Rocker leave the others alone.
fn start(root: &str) -> String {
    match key(root).strip_suffix(':') {
        Some("c") | None => "snapshot-".into(),
        Some(letter) => format!("snapshot-{letter}-"),
    }
}

/// What a drive's snapshot from one day is called: `snapshot-2026-12-28.txt` for C:, and `snapshot-d-2026-12-28.txt`.
pub fn name_for(root: &str, day: Day) -> String {
    format!("{}{}.txt", start(root), day.dashed())
}

/// The day in a file's name, if it's a snapshot of that drive.
pub fn day_in(name: &str, root: &str) -> Option<Day> {
    Day::read(name.strip_prefix(&start(root))?.strip_suffix(".txt")?)
}

impl Scan {
    pub fn section(&self, key: &str) -> Option<&Section> {
        self.sections.get(key)
    }

    /// A folder's size, if the folder it's in was opened up and it was big enough to list.
    pub fn size(&self, key: &str) -> Option<f64> {
        self.sections.get(parent(key))?.folders.iter().find(|f| self::key(&f.path) == key).map(|f| f.gb)
    }

    /// The drive it's a scan of, as a key: "c:". The weekly script's could have a part of another drive in it too.
    pub fn root(&self) -> &str {
        if self.sections.contains_key("c:") { "c:" } else { self.sections.keys().find(|k| is_drive(k)).map_or("", String::as_str) }
    }

    /// Everything the scan found on the drive.
    pub fn total(&self) -> f64 {
        if let Some(c) = &self.coverage {
            return c.counted as f64 / GB;
        }
        self.sections.get(self.root()).map_or(0.0, |s| s.loose + s.small.unwrap_or(0.0) + s.folders.iter().map(|f| f.gb).sum::<f64>())
    }
}

/// Keep the amount a damaged file can make the window load independent of its advertised size.
pub(super) const MAX_TEXT: u64 = 16 << 20;
pub(super) fn bounded_text(path: &Path, limit: u64) -> std::io::Result<Option<String>> {
    use std::io::Read;
    let f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    if len > limit { return Ok(None); }
    let mut bytes = Vec::with_capacity(len as usize);
    f.take(limit + 1).read_to_end(&mut bytes)?;
    Ok(if bytes.len() as u64 > limit { None } else { String::from_utf8(bytes).ok() })
}

/// Every whole scan of a drive in the folder, oldest first, and the days of those that are damaged. One that's still being written
/// says so in its first line. That's no damage, so it's only left out. A missing or unconfigured folder has no history.
pub fn read_all(folder: &Path, root: &str) -> std::io::Result<(Vec<Scan>, Vec<Day>)> {
    if folder.as_os_str().is_empty() {
        return Ok((vec![], vec![]));
    }
    let files = match std::fs::read_dir(folder) {
        Ok(files) => files,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok((vec![], vec![])),
        Err(e) => return Err(e),
    };
    let (mut whole, mut bad) = (vec![], vec![]);
    let mut remaining = 64 << 20;
    for file in files {
        let file = file?;
        let name = file.file_name().to_string_lossy().into_owned();
        let Some(day) = day_in(&name, root) else { continue };
        // Not text at all is damage too.
        let text = file.file_type().ok().filter(|t| t.is_file()).and_then(|_| bounded_text(&file.path(), MAX_TEXT.min(remaining)).ok().flatten());
        remaining -= text.as_ref().map_or(0, |s| s.len() as u64);
        match text.as_deref().map(|t| read(day, t)) {
            Some(Ok(scan)) if scan.root() == key(root) => whole.push(scan),
            Some(Err(Why::Unfinished)) => {}
            _ => bad.push(day),
        }
    }
    whole.sort_by_key(|s| s.day);
    bad.sort();
    Ok((whole, bad))
}

#[derive(Debug, PartialEq)]
pub enum Why {
    Unfinished,
    Damaged,
}

/// The latest scan, which isn't named by its day. The day is in its last line.
pub fn read_latest(text: &str) -> Option<Scan> {
    let day = text.lines().rev().find_map(|l| l.strip_prefix("DONE ")).and_then(|d| Day::read(d.split(' ').next()?));
    read(day?, text).ok()
}

/// A folder's path in letters that mean nothing else in a section's first line, for this reader and the older ones.
fn plain(path: &str) -> String {
    let mut text = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'\\' | b':' | b'.' | b'_' | b'-' => text.push(byte as char),
            _ => text += &format!("%{byte:02x}"),
        }
    }
    text
}

fn from_plain(text: &str) -> Option<String> {
    let (mut bytes, mut rest) = (vec![], text.as_bytes());
    while let Some((byte, after)) = rest.split_first() {
        rest = after;
        if *byte == b'%' {
            let (two, after) = rest.split_at_checked(2)?;
            bytes.push(u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()?);
            rest = after;
        } else {
            bytes.push(*byte);
        }
    }
    String::from_utf8(bytes).ok()
}

/// "d" for a folder this account isn't let into and "o" for another reason, then its path, with "|" between folders.
fn unread_from(text: &str) -> Option<Vec<Unread>> {
    text.split('|').map(|one| {
        let (denied, path) = one.strip_prefix('d').map(|p| (true, p)).or_else(|| Some((false, one.strip_prefix('o')?)))?;
        Some(Unread { path: from_plain(path)?, denied })
    }).collect()
}

pub fn read(day: Day, text: &str) -> Result<Scan, Why> {
    let mut scan = Scan { day, at: String::new(), sections: HashMap::new(), names: HashMap::new(), space: None, unread: None, unread_folders: None, coverage: None };
    let mut inside: Option<String> = None;
    let mut done = false;
    // The mark that can start a text file is in the middle of the oldest one too, where a part was added later.
    for line in text.lines().map(|l| l.trim_start_matches('\u{feff}').trim()).filter(|l| !l.is_empty()) {
        if line.starts_with("MISSING ") {
            return Err(Why::Unfinished);
        } else if let Some(head) = line.strip_prefix("== ") {
            let (path, rest) = head.rsplit_once("  (scanned in ").ok_or(Why::Damaged)?;
            let loose = rest.split_once("loose files ").and_then(|(_, n)| size(n.strip_suffix(" GB)")?)).ok_or(Why::Damaged)?;
            // Ours only, so they may be missing. Written wrong, they're damage like anything else.
            let small = rest.split_once("smaller folders ").map(|(_, n)| n.split_once(" GB").and_then(|(n, _)| size(n)).ok_or(Why::Damaged)).transpose()?;
            if let Some(unread) = rest.split(", ").find_map(|part| part.strip_suffix(" folders unread")) {
                scan.unread = Some(unread.parse().map_err(|_| Why::Damaged)?);
                scan.unread_folders = match rest.split(", ").find_map(|part| part.strip_prefix("names ")) {
                    Some(names) => Some(unread_from(names).ok_or(Why::Damaged)?),
                    None => (scan.unread == Some(0)).then(Vec::new),
                };
                if scan.unread_folders.as_ref().is_some_and(|all| Some(all.len() as u64) != scan.unread) {
                    return Err(Why::Damaged);
                }
            }
            let key = key(path);
            for record in rest.split(", ").filter_map(|s| s.strip_prefix("coverage ")) {
                if !is_drive(&key) || scan.coverage.is_some() {
                    return Err(Why::Damaged);
                }
                let mut fields = record.split('/');
                let mut next = || fields.next().ok_or(Why::Damaged);
                let number = |n: &str| n.parse::<u64>().map_err(|_| Why::Damaged);
                let counted = number(next()?)?;
                let used = match next()? { "-" => None, n => Some(number(n)?) };
                let denied = number(next()?)?;
                let unverified = number(next()?)?;
                if fields.next().is_some() || denied > scan.unread.ok_or(Why::Damaged)? {
                    return Err(Why::Damaged);
                }
                let own = match rest.split(", ").find_map(|s| s.strip_prefix("own ")) {
                    None => Own::default(),
                    Some(own) => {
                        let (table, journal) = own.split_once('/').ok_or(Why::Damaged)?;
                        Own { table: number(table)?, journal: number(journal)? }
                    }
                };
                scan.coverage = Some(Coverage { counted, used, denied, unverified, own });
            }
            scan.sections.insert(key.clone(), Section { folders: vec![], loose, small });
            scan.names.insert(key.clone(), path.to_string());
            inside = Some(key);
        } else if let Some(when) = line.strip_prefix("DONE ") {
            // "2026-12-26 02:47:53", or only the time in the oldest one.
            let time = when.rsplit(' ').next().unwrap_or_default();
            scan.at = time.get(..5).filter(|t| t.as_bytes()[2] == b':').ok_or(Why::Damaged)?.to_string();
            done = true;
        } else if let Some(space) = line.strip_prefix("SPACE ") {
            let (all, free) = space.split_once(" GB in all, ").ok_or(Why::Damaged)?;
            scan.space = Some((size(all).ok_or(Why::Damaged)?, free.strip_suffix(" GB free").and_then(size).ok_or(Why::Damaged)?));
        } else {
            let folder = folder(line).ok_or(Why::Damaged)?;
            let section = inside.as_ref().and_then(|k| scan.sections.get_mut(k)).ok_or(Why::Damaged)?;
            section.folders.push(folder);
        }
    }
    // Without its last line, or the drive itself, it was cut short.
    if done && !scan.root().is_empty() { Ok(scan) } else { Err(Why::Damaged) }
}

fn size(text: &str) -> Option<f64> {
    text.trim().replace(',', "").parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0)
}

/// `   596.5 GB   1631282 files  made 2024-04-01  touched 2026-12-12  C:\Users`
fn folder(line: &str) -> Option<Folder> {
    let (gb, rest) = line.split_once(" GB ")?;
    let (files, rest) = rest.split_once(" files  made ")?;
    files.trim().parse::<u64>().ok()?;
    let (made, rest) = rest.split_once("  touched ")?;
    let (_, path) = rest.split_once("  ")?;
    (path.get(1..3)? == ":\\").then_some(())?;
    Some(Folder { path: path.to_string(), gb: size(gb)?, made: Day::read(made) })
}

/// The snapshot of a scan of a whole drive. `at` is when it ended, as "2026-12-26 02:47:53", and `space` is what
/// Windows says the drive holds and has free, in bytes.
pub fn write(tree: &Tree, seconds: f64, space: Option<(u64, u64)>, at: &str) -> String {
    snapshot(tree, seconds, space, at, "")
}

/// Keep the extension inside the existing root header so older readers skip it.
pub fn write_with_usage(tree: &Tree, seconds: f64, space: Option<(u64, u64)>, at: &str, used: Option<u64>, own: Own, unverified: u64) -> String {
    let used = used.map_or_else(|| "-".into(), |n| n.to_string());
    let coverage = format!("coverage {}/{used}/{}/{unverified}, own {}/{}, ", tree.bytes(0), tree.denied, own.table, own.journal);
    snapshot(tree, seconds, space, at, &coverage)
}

fn snapshot(tree: &Tree, seconds: f64, space: Option<(u64, u64)>, at: &str, coverage: &str) -> String {
    let gb = |bytes: u64| bytes as f64 / GB;
    let day = |seconds: u32| Day::of_seconds(seconds).map_or("unknown".into(), Day::dashed);
    let enough = opened_from(gb(tree.bytes(0)));
    let (mut text, mut open) = (String::new(), vec![0]);
    while let Some(folder) = open.pop() {
        let (mut listed, mut small) = (vec![], 0);
        for inside in tree.folders_in(folder) {
            if gb(tree.bytes(inside)) >= LISTED { listed.push(inside) } else { small += tree.bytes(inside) }
        }
        listed.sort_by_key(|f| std::cmp::Reverse(tree.bytes(*f)));
        let unread = if folder > 0 {
            String::new()
        } else {
            let names: Vec<String> = tree.unread_folders().map(|(path, denied)| format!("{}{}", if denied { 'd' } else { 'o' }, plain(&path))).collect();
            let names = if names.is_empty() { String::new() } else { format!("names {}, ", names.join("|")) };
            format!("{} folders unread, {coverage}{names}", tree.unread)
        };
        let _ = writeln!(text, "== {}  (scanned in {seconds:.0} s, {unread}smaller folders {:.1} GB, loose files {:.1} GB)", tree.path(folder), gb(small), gb(tree.loose(folder)));
        for inside in listed {
            let (made, touched) = tree.dates(inside);
            let _ = writeln!(text, "{:8.1} GB {:9} files  made {}  touched {}  {}", gb(tree.bytes(inside)), tree.files(inside), day(made), day(touched), tree.path(inside));
            // Only where there's something to list inside it.
            if gb(tree.bytes(inside)) >= enough && tree.folders_in(inside).any(|f| gb(tree.bytes(f)) >= LISTED) {
                open.push(inside);
            }
        }
        text.push('\n');
    }
    if let Some((all, free)) = space {
        let _ = writeln!(text, "SPACE {:.1} GB in all, {:.1} GB free", gb(all), gb(free));
    }
    let _ = writeln!(text, "DONE {at}");
    text
}

#[cfg(test)]
mod tests {
    use super::super::tree::{Builder, NONE, none};
    use super::*;

    const GOOD: &str = "\u{feff}== C:\\  (scanned in 5 s, loose files 17.0 GB)\r\n 1,234.5 GB   16 files  made 2024-04-01  touched 2026-12-12  C:\\Examples\r\n\r\nSPACE 2100.0 GB in all, 733.2 GB free\r\nDONE 2026-12-26 02:47:53\r\n";

    #[test]
    fn a_whole_one_is_read_and_a_damaged_one_never_is() {
        let day = Day::read("2026-12-26").unwrap();
        let scan = read(day, GOOD).unwrap();
        assert_eq!((scan.size("c:\\examples"), scan.space, scan.at.as_str()), (Some(1234.5), Some((2100.0, 733.2)), "02:47"));
        assert_eq!(scan.total(), 1251.5);
        assert_eq!(read(day, &format!("MISSING 2 of 9 folder groups: C:\\A\n{GOOD}")), Err(Why::Unfinished));
        // Cut off anywhere, it's never taken for a whole one.
        for end in 0..GOOD.len() - 8 {
            if GOOD.is_char_boundary(end) {
                assert_eq!(read(day, &GOOD[..end]), Err(Why::Damaged), "cut at {end}");
            }
        }
        for (what, with) in [("1,234.5", "1x234.5"), ("16 files", "-1 files"), ("17.0 GB", "NaN GB"), ("  C:\\Examples", "  "), ("733.2", "lots")] {
            assert_eq!(read(day, &GOOD.replace(what, with)), Err(Why::Damaged), "{what} as {with}");
        }
        // The weekly script's snapshots say nothing of small folders or unread ones.
        assert_eq!((scan.sections["c:"].small, scan.unread, &scan.unread_folders), (None, None, &None));
        let ours = GOOD.replace("5 s, ", "5 s, 12 folders unread, smaller folders 0.5 GB, ");
        let scan = read(day, &ours).unwrap();
        assert_eq!((scan.sections["c:"].small, scan.unread, scan.total(), &scan.unread_folders), (Some(0.5), Some(12), 1252.0, &None));
        for (what, with) in [("12 folders", "a few folders"), ("0.5 GB", "some GB")] {
            assert_eq!(read(day, &ours.replace(what, with)), Err(Why::Damaged), "{what} as {with}");
        }
    }

    #[test]
    fn a_snapshot_says_whose_it_is_by_its_name_and_inside() {
        let day = Day::read("2026-12-28").unwrap();
        assert_eq!([r"C:\", "c:", r"D:\"].map(|root| name_for(root, day)), ["snapshot-2026-12-28.txt", "snapshot-2026-12-28.txt", "snapshot-d-2026-12-28.txt"]);
        let of = |name: &str| [r"C:\", r"D:\"].map(|root| day_in(name, root).is_some());
        assert_eq!(["snapshot-2026-12-28.txt", "snapshot-d-2026-12-28.txt", "snapshot-e-2026-12-28.txt", "snapshot-d-2026-12-28.old"].map(of), [[true, false], [false, true], [false; 2], [false; 2]]);
        let c = read(day, GOOD).unwrap();
        let d = read(day, &GOOD.replace("C:\\", "D:\\")).unwrap();
        assert_eq!((c.root(), d.root(), c.total()), ("c:", "d:", d.total()));
    }

    #[test]
    fn a_scan_is_written_the_way_snapshots_are_read() {
        // C:\ holds Big (30 GB, opened up), Mid (1 GB), Tiny (0.1 GB), and 2 GB of files. Big holds In (25 GB) and Bits.
        const G: u64 = 1 << 30;
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let (big, mid, tiny, inner, bits) = (wide("Big"), wide("Mid"), wide("Tiny"), wide("In"), wide("Bits"));
        let mut tree = Builder::new("C:\\");
        // Made on 26 December 2026 at noon, by the world's clock.
        let noon = 1_798_243_200 + 43_200;
        let top = tree.fill(0, [(&big[..], noon, noon), (&mid[..], 0, 0), (&tiny[..], 0, 0)].into_iter(), none(), 2 * G, 3);
        let inside = tree.fill(top.start, [(&inner[..], noon, noon), (&bits[..], 0, 0)].into_iter(), none(), G, 1);
        tree.fill(top.start + 1, none(), none(), G, 5);
        tree.fill(top.start + 2, none(), none(), G / 10, 1);
        tree.fill(inside.start, none(), none(), 25 * G, 7);
        tree.fill(inside.start + 1, none(), none(), 4 * G, 2);
        tree.refused(inside.start + 1);
        let tree = tree.finish(|_| NONE);
        let text = write(&tree, 21.4, Some((200 * G, 60 * G)), "2026-12-26 02:47:53");
        let stamp = Day::read("2026-12-26").unwrap();
        for used in [Some(tree.bytes(0) + 1), None] {
            let own = Own { table: 5 * G, journal: 7 };
            let saved = write_with_usage(&tree, 21.4, Some((200 * G, 60 * G)), "02:47", used, own, 2);
            let loaded = read(stamp, &saved).unwrap();
            assert_eq!(loaded.coverage, Some(Coverage { counted: tree.bytes(0), used, denied: 1, unverified: 2, own }));
            assert_eq!(loaded.unread_folders, Some(vec![Unread { path: "C:\\Big\\Bits".into(), denied: true }]));
            // What was measured stays apart from what's only known about.
            let coverage = loaded.coverage.unwrap();
            assert_eq!((coverage.missing(), coverage.unexplained()), (used.map(|_| 1), used.map(|_| 0)));
            // One from before Windows' own was written down is as good as it was.
            let before = saved.replace(&format!("own {}/7, ", 5 * G), "");
            assert_eq!(read(stamp, &before).unwrap().coverage.unwrap().own, Own::default());
            for bad in ["own 5, ", "own 5/x, ", "own 5/6/7, "] {
                assert_eq!(read(stamp, &saved.replace(&format!("own {}/7, ", 5 * G), bad)), Err(Why::Damaged), "{bad}");
            }
            assert_eq!(read(stamp, &saved.replace("coverage ", "coverage x")), Err(Why::Damaged));
            for (what, with) in [("1 folders unread", "0 folders unread"), ("1 folders unread", "2 folders unread"), ("names d", "names x"), ("names d", "names d%zz"), ("names d", "names dC:|")] {
                assert_eq!(read(stamp, &saved.replace(what, with)), Err(Why::Damaged), "{what} as {with}");
            }
        }
        let scan = read(Day::read("2026-12-26").unwrap(), &text).unwrap();
        // Everything is found again: 30 + 1 + 0.1 + 2.
        assert_eq!((scan.total(), scan.unread, scan.space, scan.at.as_str()), (33.1, Some(1), Some((200.0, 60.0)), "02:47"));
        assert_eq!((scan.size("c:\\big"), scan.size("c:\\mid"), scan.size("c:\\tiny")), (Some(30.0), Some(1.0), None));
        assert_eq!((scan.sections["c:"].loose, scan.sections["c:"].small), (2.0, Some(0.1)));
        // Big is opened up, and Mid, with nothing in it to list, isn't.
        assert_eq!((scan.size("c:\\big\\in"), scan.size("c:\\big\\bits"), scan.sections.len()), (Some(25.0), Some(4.0), 2));
        let made = scan.sections["c:"].folders[0].made.unwrap();
        assert!([-1, 0, 1].map(|d| Day::read("2026-12-26").unwrap().plus(d)).contains(&made));
        // The program that's installed today reads it too: it's the same lines, with more inside the brackets.
        assert!(text.starts_with("== C:\\  (scanned in 21 s, 1 folders unread, names dC:\\Big\\Bits, smaller folders 0.1 GB, loose files 2.0 GB)\n    30.0 GB        10 files  made 2026-12-2"));
    }

    #[test]
    fn a_small_drive_is_opened_up_as_far_as_a_big_one() {
        assert_eq!([0.0, 30.0, 100.0, 500.0, 1000.0, 1700.0].map(opened_from), [1.0, 1.0, 2.0, 10.0, 20.0, 20.0]);
        // Samples holds Studio, which has Videos and Music. The same folders are on a small drive and on a big one.
        const G: u64 = 1 << 30;
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let sections = |loose: u64| {
            let (samples, studio, videos, music) = (wide("Samples"), wide("Studio"), wide("Videos"), wide("Music"));
            let mut tree = Builder::new("C:\\");
            let top = tree.fill(0, [(&samples[..], 0, 0)].into_iter(), none(), loose * G, 1);
            let inside = tree.fill(top.start, [(&studio[..], 0, 0)].into_iter(), none(), 0, 0);
            let his = tree.fill(inside.start, [(&videos[..], 0, 0), (&music[..], 0, 0)].into_iter(), none(), 0, 0);
            tree.fill(his.start, none(), none(), 9 * G, 4);
            tree.fill(his.start + 1, none(), none(), 2 * G, 4);
            let text = write(&tree.finish(|_| NONE), 1.0, None, "2026-12-26 02:47:53");
            let scan = read(Day::read("2026-12-26").unwrap(), &text).unwrap();
            (scan.sections.len(), scan.size("c:\\samples\\studio\\videos"))
        };
        assert_eq!(sections(10), (3, Some(9.0)));
        assert_eq!(sections(1200), (1, None));
    }

    #[test]
    fn an_unread_folder_keeps_its_name_whatever_is_in_it() {
        let odd = "C:\\Data, all (smaller folders 9.0 GB, loose files 2.0 GB)  (scanned in \u{e9}|%41\n\u{1f3b5}";
        let wide: Vec<u16> = odd[3..].encode_utf16().collect();
        let mut tree = Builder::new("C:\\");
        tree.fill(0, [(&wide[..], 0, 0)].into_iter(), none(), 0, 0);
        tree.unread(1);
        let text = write(&tree.finish(|_| NONE), 1.0, None, "2026-12-26 02:47:53");
        let scan = read_latest(&text).unwrap();
        assert_eq!(scan.unread_folders, Some(vec![Unread { path: odd.into(), denied: false }]));
        assert_eq!((scan.day.dashed().as_str(), scan.sections["c:"].small, scan.sections["c:"].loose), ("2026-12-26", Some(0.0), 0.0));
        assert_eq!(read_latest(&text[..text.len() - 12]), None);
    }
}
