//! One line a minute of what each app was using, for the last day. The tray writes it, and the page reads it.
//!
//! The file is a run of records, each with its length first and a check at the end, so a record cut off by a power loss
//! is dropped and nothing after it is lost. Memory is in MB, processor in tenths of a percent, and the rest in tenths of
//! a MB a second. An app's name is written once, the first time it appears.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::apps::Kind;
use super::{SHARED, Snapshot};
use crate::error::{Error, Result};

const FILE: &str = "history.bin";
const HEADER: &[u8; 4] = b"DCH1";
/// Minutes in a day, which is how far back the page looks.
pub const DAY: u32 = 1440;
/// Older minutes are cleared out this often, so the file is only written whole once in a while.
const TIDY: u32 = 120;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point {
    /// MB
    pub memory: u32,
    /// The most any one process of the app had, in MB.
    pub largest: u32,
    pub processor: f32,
    /// MB
    pub graphics: u32,
    /// MB a second
    pub files: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Moment {
    /// Minutes since 1970.
    pub minute: u32,
    pub used: u32,
    pub promised: u32,
    pub promise_limit: u32,
    pub processor: f32,
    /// MB a second
    pub down: f32,
    pub up: f32,
    /// The app's place in `History::apps`, and what it was using.
    pub apps: Vec<(u32, Point)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct History {
    pub apps: Vec<(String, Kind)>,
    /// Oldest first. A minute is missing when the PC was off or asleep.
    pub moments: Vec<Moment>,
}

/// The file keeps the first name this had, so an older Rocker still reads what a newer one wrote.
const SHARED_IN_THE_FILE: &str = "Shared and drivers";

/// Minutes since 1970.
pub fn now() -> u32 {
    seconds() / 60
}

/// Seconds since 1970, which fits until 2106.
pub fn seconds() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as u32
}

impl History {
    /// What there is. A missing or damaged file is a shorter history, never a failure.
    pub fn load(home: &Path) -> History {
        let mut bytes = Vec::new();
        let _ = File::open(home.join(FILE)).and_then(|mut f| f.read_to_end(&mut bytes));
        History::decode(&bytes).0
    }

    /// The history, and whether the whole file made sense.
    fn decode(bytes: &[u8]) -> (History, bool) {
        let mut h = History::default();
        let Some(mut rest) = bytes.strip_prefix(HEADER) else { return (h, bytes.is_empty()) };
        while !rest.is_empty() {
            let mut r = Bytes(rest);
            let body = r.number().and_then(|n| r.take(n as usize));
            let good = body.zip(r.take(2)).filter(|(body, check)| !body.is_empty() && check_of(body).to_le_bytes() == **check);
            let Some((body, _)) = good else { return (h, false) };
            if h.record(body).is_none() {
                return (h, false);
            }
            rest = r.0;
        }
        (h, true)
    }

    fn record(&mut self, body: &[u8]) -> Option<()> {
        let mut r = Bytes(body);
        let mut m = Moment { minute: r.number()?, used: r.number()?, promised: r.number()?, promise_limit: r.number()?, ..Moment::default() };
        (m.processor, m.down, m.up) = (r.tenths()?, r.tenths()?, r.tenths()?);
        while !r.0.is_empty() {
            let id = r.number()?;
            if id as usize == self.apps.len() {
                let kind = kind_of(r.take(1)?[0])?;
                let length = r.number()? as usize;
                let name = String::from_utf8(r.take(length)?.to_vec()).ok()?;
                self.apps.push((if name == SHARED_IN_THE_FILE { SHARED.into() } else { name }, kind));
            }
            self.apps.get(id as usize)?;
            m.apps.push((id, Point { memory: r.number()?, largest: r.number()?, processor: r.tenths()?, graphics: r.number()?, files: r.tenths()? }));
        }
        // A clock set back would put the line on the page in knots.
        if self.moments.last().is_none_or(|l| l.minute < m.minute) {
            self.moments.push(m);
        }
        Some(())
    }

    /// Count one app's past as another's, for one that has a row of its own no longer.
    pub fn join(&mut self, old: &str, new: &str) {
        let place = |apps: &[(String, Kind)], name: &str| apps.iter().position(|a| a.0 == name).map(|i| i as u32);
        let (Some(old), Some(new)) = (place(&self.apps, old), place(&self.apps, new)) else { return };
        for m in &mut self.moments {
            let Some(at) = m.apps.iter().position(|a| a.0 == old) else { continue };
            let (_, was) = m.apps.remove(at);
            match m.apps.iter_mut().find(|a| a.0 == new) {
                Some((_, p)) => {
                    p.memory += was.memory;
                    p.largest = p.largest.max(was.largest);
                    p.processor += was.processor;
                    p.graphics += was.graphics;
                    p.files += was.files;
                }
                None => m.apps.push((new, was)),
            }
        }
    }

    /// What one app was using, minute by minute.
    pub fn of(&self, app: &str) -> Vec<(u32, Point)> {
        let Some(id) = self.apps.iter().position(|(n, _)| n == app).map(|i| i as u32) else { return Vec::new() };
        self.moments.iter().filter_map(|m| Some((m.minute, m.apps.iter().find(|a| a.0 == id)?.1))).collect()
    }

    /// Add what's going on now. For a page that's open, between the minutes the tray writes.
    pub fn push(&mut self, minute: u32, s: &Snapshot) {
        let mb = |b: u64| (b >> 20) as u32;
        let per_second = |b: u64| b as f32 / 1048576.0;
        let apps = s.apps.iter().map(|a| {
            let id = self.apps.iter().position(|(n, _)| *n == a.name).unwrap_or_else(|| {
                self.apps.push((a.name.clone(), a.kind));
                self.apps.len() - 1
            });
            let u = &a.using;
            let point = Point {
                memory: mb(u.memory),
                largest: mb(a.largest),
                processor: tenth(u.processor),
                graphics: mb(u.graphics),
                files: tenth(per_second(u.files)),
            };
            (id as u32, point)
        });
        let apps = apps.collect();
        let t = &s.totals;
        self.moments.retain(|m| m.minute < minute);
        self.moments.push(Moment {
            minute,
            used: mb(t.memory_used),
            promised: mb(t.promised),
            promise_limit: mb(t.promise_limit),
            processor: tenth(t.processor),
            down: tenth(per_second(t.down)),
            up: tenth(per_second(t.up)),
            apps,
        });
    }

    /// One record. Names the file already has are left out, and the new ones join `known`.
    fn encode(&self, m: &Moment, known: &mut HashMap<String, u32>, out: &mut Vec<u8>) {
        let mut body = Vec::with_capacity(400);
        [m.minute, m.used, m.promised, m.promise_limit].iter().for_each(|n| number(&mut body, *n));
        [m.processor, m.down, m.up].iter().for_each(|n| tenths(&mut body, *n));
        for (id, p) in &m.apps {
            let (name, kind) = &self.apps[*id as usize];
            let next = known.len() as u32;
            match known.get(name) {
                Some(id) => number(&mut body, *id),
                None => {
                    known.insert(name.clone(), next);
                    number(&mut body, next);
                    body.push(KINDS.iter().position(|k| k == kind).unwrap_or(0) as u8);
                    let name = if name == SHARED { SHARED_IN_THE_FILE } else { name };
                    number(&mut body, name.len() as u32);
                    body.extend(name.as_bytes());
                }
            }
            number(&mut body, p.memory);
            number(&mut body, p.largest);
            tenths(&mut body, p.processor);
            number(&mut body, p.graphics);
            tenths(&mut body, p.files);
        }
        number(out, body.len() as u32);
        out.extend(&body);
        out.extend(check_of(&body).to_le_bytes());
    }
}

/// Adds a minute at a time to the file. Only the tray has one.
pub struct Keeper {
    path: PathBuf,
    known: HashMap<String, u32>,
    first: u32,
    last: u32,
}

impl Keeper {
    pub fn open(home: &Path) -> Result<Keeper> {
        let mut keeper = Keeper { path: home.join(FILE), known: HashMap::new(), first: 0, last: 0 };
        keeper.tidy(now())?;
        Ok(keeper)
    }

    pub fn add(&mut self, minute: u32, s: &Snapshot) -> Result<()> {
        // The clock was set back a long way, so what's there is in the future.
        if minute + 5 < self.last || minute.saturating_sub(self.first) > DAY + TIDY {
            self.tidy(minute)?;
        }
        if minute <= self.last {
            return Ok(());
        }
        let (mut one, mut out) = (History::default(), Vec::new());
        one.push(minute, s);
        one.encode(&one.moments[0], &mut self.known, &mut out);
        OpenOptions::new().append(true).open(&self.path).and_then(|mut f| f.write_all(&out)).map_err(|e| self.failed(e))?;
        (self.first, self.last) = (self.first.min(minute), minute);
        Ok(())
    }

    /// Write the file again with only the last day in it, and nothing damaged.
    fn tidy(&mut self, minute: u32) -> Result<()> {
        let bytes = fs::read(&self.path).unwrap_or_default();
        let mut h = History::decode(&bytes).0;
        drop(bytes);
        h.moments.retain(|m| m.minute + DAY >= minute && m.minute <= minute);
        self.known.clear();
        let mut out = HEADER.to_vec();
        h.moments.iter().for_each(|m| h.encode(m, &mut self.known, &mut out));
        let temp = self.path.with_extension("bin.tmp");
        fs::write(&temp, &out).and_then(|()| fs::rename(&temp, &self.path)).map_err(|e| self.failed(e))?;
        self.first = h.moments.first().map_or(minute, |m| m.minute);
        self.last = h.moments.last().map_or(0, |m| m.minute);
        Ok(())
    }

    fn failed(&self, e: std::io::Error) -> Error {
        Error::Settings(format!("can't write {}: {e}", self.path.display()))
    }
}

const KINDS: [Kind; 6] = [Kind::App, Kind::Agents, Kind::Own, Kind::Left, Kind::Windows, Kind::Shared];

fn kind_of(n: u8) -> Option<Kind> {
    KINDS.get(n as usize).copied()
}

fn tenth(n: f32) -> f32 {
    (n * 10.0).round() / 10.0
}

fn tenths(out: &mut Vec<u8>, n: f32) {
    number(out, (n.max(0.0) * 10.0).round() as u32);
}

/// Seven bits to a byte, so a small number takes one.
fn number(out: &mut Vec<u8>, mut n: u32) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn check_of(body: &[u8]) -> u16 {
    let sum = body.iter().fold(0x811C9DC5u32, |h, b| (h ^ *b as u32).wrapping_mul(0x01000193));
    (sum ^ sum >> 16) as u16
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn number(&mut self) -> Option<u32> {
        let mut n = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.take(1)?[0];
            n |= ((b & 0x7F) as u32).checked_shl(shift)?;
            if b & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }

    fn tenths(&mut self) -> Option<f32> {
        Some(self.number()? as f32 / 10.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("desk-control-history-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Thirty apps with names and sizes like the real ones.
    fn snapshot(n: u64) -> Snapshot {
        let app = |i: u64| super::super::App {
            id: i.to_string(),
            name: format!("Some app number {i}"),
            kind: Kind::App,
            using: super::super::Use { processes: 3, memory: (i * 137 + n) << 20, processor: 0.5, graphics: i << 24, files: n << 18 },
            largest: (i * 90) << 20,
            program: None,
            parts: Vec::new(),
        };
        Snapshot { totals: super::super::Totals { memory_used: 9 << 30, ..Default::default() }, jobs: Vec::new(), apps: (1..=30).map(app).collect() }
    }

    #[test]
    fn a_day_comes_back_as_it_went_in_and_older_goes() {
        let home = folder("day");
        let start = now() - DAY - 300;
        let mut keeper = Keeper::open(&home).unwrap();
        for i in 0..=DAY + 300 {
            keeper.add(start + i, &snapshot(i as u64)).unwrap();
        }
        let h = History::load(&home);
        let size = fs::metadata(home.join(FILE)).unwrap().len();
        println!("a day with 30 apps is {} KB", size / 1024);
        assert!(size < 700 << 10);
        assert!((DAY..=DAY + TIDY + 1).contains(&(h.moments.len() as u32)), "{}", h.moments.len());
        assert_eq!(h.moments.last().unwrap().minute, start + DAY + 300);
        let last = h.of("Some app number 7").pop().unwrap().1;
        assert_eq!((last.memory, last.largest, last.processor, last.graphics), (7 * 137 + DAY + 300, 630, 0.5, 112));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_file_keeps_the_first_name_of_what_is_shared() {
        let home = folder("shared");
        let mut s = snapshot(1);
        s.apps[0].name = SHARED.into();
        let mut keeper = Keeper::open(&home).unwrap();
        (0..3).for_each(|i| keeper.add(now() - 9 + i, &s).unwrap());
        // Opened again, as it is after an update. It's still one app and not a second one.
        let mut keeper = Keeper::open(&home).unwrap();
        keeper.add(now(), &s).unwrap();
        let text = String::from_utf8_lossy(&fs::read(home.join(FILE)).unwrap()).into_owned();
        assert!(text.contains(SHARED_IN_THE_FILE) && !text.contains(SHARED));
        let h = History::load(&home);
        assert_eq!((h.of(SHARED).len(), h.of(SHARED_IN_THE_FILE).len(), h.apps.len()), (4, 0, 30));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn an_app_that_moved_in_with_another_brings_its_past() {
        let mut h = History::default();
        let mut s = snapshot(0);
        h.push(1, &s);
        s.apps.remove(1);
        h.push(2, &s);
        h.join("Some app number 2", "Some app number 1");
        let (one, two) = (h.of("Some app number 1"), h.of("Some app number 2"));
        assert!(two.is_empty() && one.len() == 2);
        assert_eq!((one[0].1.memory, one[0].1.largest, one[0].1.processor), (3 * 137, 180, 1.0));
        assert_eq!(one[1].1.memory, 137);
        let before = h.clone();
        h.join("Some app number 2", "Some app number 1");
        h.join("Never there", "Some app number 1");
        assert_eq!(h, before);
    }

    #[test]
    fn a_record_cut_off_by_a_power_loss_costs_one_minute() {
        let home = folder("cut");
        let path = home.join(FILE);
        let mut keeper = Keeper::open(&home).unwrap();
        (0..10).for_each(|i| keeper.add(now() - 20 + i, &snapshot(1)).unwrap());
        let whole = fs::read(&path).unwrap();
        for damage in [whole[..whole.len() - 7].to_vec(), [&whole[..whole.len() - 90], &[0; 90]].concat()] {
            fs::write(&path, damage).unwrap();
            assert_eq!(History::load(&home).moments.len(), 9);
            let mut keeper = Keeper::open(&home).unwrap();
            keeper.add(now(), &snapshot(2)).unwrap();
            assert_eq!(History::load(&home).moments.len(), 10);
        }
        fs::write(&path, b"something else").unwrap();
        assert_eq!(History::load(&home), History::default());
        Keeper::open(&home).unwrap().add(now(), &snapshot(2)).unwrap();
        assert_eq!(History::load(&home).moments.len(), 1);
        fs::remove_dir_all(home).unwrap();
    }
}
