//! Version 1 of the Roadmap list, shared by local plans and external read-only input.

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What the person at this PC is called here, whatever the list calls them.
pub const YOU: &str = "You";
/// The newest format this can read.
const FORMAT: i64 = 1;
pub(super) const MOST: u64 = 64 << 20;

/// A supplied list is always read-only. Never fall back to a shared working directory.
pub fn external() -> bool { std::env::var_os("PC_MAP_ROADMAP").is_some() }

pub fn file() -> Option<PathBuf> {
    if let Some(input) = std::env::var_os("PC_MAP_ROADMAP") { return Some(input.into()) }
    let home = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("AppData/Local")))?;
    Some(home.join("Rocker Map").join("roadmap.json"))
}

/// The time, and what it is on this PC's clock. A made-up list has a clock of its own, in UTC.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Clock { pub now: i64, pub utc: bool }
impl Clock {
    pub fn get() -> Clock {
        // Never over the real list: only one that was named.
        let made = std::env::var_os("PC_MAP_ROADMAP").and(std::env::var("PC_MAP_ROADMAP_CLOCK").ok());
        match made.as_deref().and_then(moment) { Some(now) => Clock { now, utc: true }, None => Clock { now: crate::load::now(), utc: false } }
    }
    pub fn at(self, t: i64) -> NaiveDateTime {
        let u = DateTime::from_timestamp(t, 0).unwrap_or_default();
        if self.utc { u.naive_utc() } else { Local.from_utc_datetime(&u.naive_utc()).naive_local() }
    }
    pub fn local(self) -> NaiveDateTime { self.at(self.now) }
    pub fn today(self) -> NaiveDate { self.local().date() }
}

/// A moment in UTC, as the list writes it.
fn moment(s: &str) -> Option<i64> { DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp()) }

fn a_day<'d, D: serde::Deserializer<'d>>(d: D) -> Result<NaiveDate, D::Error> { String::deserialize(d)?.parse().map_err(serde::de::Error::custom) }
fn maybe_a_day<'d, D: serde::Deserializer<'d>>(d: D) -> Result<Option<NaiveDate>, D::Error> { Ok(Option::<String>::deserialize(d)?.and_then(|s| s.parse().ok())) }

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "RawWhen")]
pub struct When { pub day: NaiveDate, pub time: Option<NaiveTime>, pub why: Option<String> }
#[derive(Deserialize)]
struct RawWhen { #[serde(deserialize_with = "a_day")] day: NaiveDate, #[serde(default)] time: Option<String>, #[serde(default)] why: Option<String> }
impl From<RawWhen> for When {
    fn from(w: RawWhen) -> When { When { day: w.day, time: w.time.and_then(|t| NaiveTime::parse_from_str(&t, "%H:%M").ok()), why: w.why } }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State { Planned, Running, Waiting, NeedsDate, Missed, Failed, Parked, Off, Done }

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Chat { pub id: String, #[serde(default)] pub state: Option<String> }
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Repeat { pub text: String, #[serde(default)] pub minutes: Option<i64>, #[serde(default)] pub weekdays: Option<Vec<u32>>, #[serde(default)] pub time: Option<String> }
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Move { pub from: When, pub to: When, #[serde(default)] pub why: Option<String> }
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Waits { pub what: String, #[serde(default)] pub watcher: Option<String>, #[serde(default)] pub restart: Option<String> }
/// The last turn that went by without it.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Skip { #[serde(deserialize_with = "a_day")] pub day: NaiveDate, #[serde(default)] pub time: Option<String>, #[serde(default)] pub why: Option<String>, #[serde(default)] pub times: u32 }
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Outcome { pub result: String, #[serde(default)] pub on: Option<String>, #[serde(default)] pub words: Option<String> }

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub source: String,
    pub title: String,
    pub project: String,
    pub owner: String,
    #[serde(rename = "with")]
    pub has: String,
    #[serde(default)] pub for_you: bool,
    #[serde(default)] pub meeting: bool,
    #[serde(default)] pub duration_minutes: Option<u32>,
    #[serde(default)] pub chat: Option<Chat>,
    #[serde(default)] pub open_chat: Option<Chat>,
    pub starts: String,
    #[serde(default)] pub repeat: Option<Repeat>,
    pub state: State,
    #[serde(default)] pub due: Option<When>,
    #[serde(default)] pub also_due: Vec<When>,
    #[serde(default)] pub late_after: Option<String>,
    #[serde(default)] pub moves: u32,
    #[serde(default)] pub earlier: Vec<Move>,
    #[serde(default)] pub waits_for: Option<Waits>,
    #[serde(default)] pub question: Option<String>,
    #[serde(default)] pub next_step: Option<String>,
    #[serde(default)] pub why: Option<String>,
    #[serde(default)] pub outcome: Option<Outcome>,
    #[serde(default)] pub report: Option<String>,
    /// Its own word where the state isn't enough: Skipped, Stopped, or Not read yet.
    #[serde(default)] pub label: Option<String>,
    #[serde(default)] pub last_skip: Option<Skip>,
    /// When its source was first seen without it.
    #[serde(default)] pub gone: Option<String>,
    /// One that says nothing about it is kept private.
    #[serde(default = "yes")] pub private: bool,
    #[serde(default)] pub old: bool,
}
fn yes() -> bool { true }

impl Item {
    /// Its time has passed, and nobody has looked since. That isn't missed: it can have run fine after the last read.
    pub fn unchecked(&self, now: i64) -> bool {
        matches!(self.state, State::Planned | State::Waiting) && self.late_after.as_deref().and_then(moment).is_some_and(|t| t <= now)
    }
    pub fn gone_since(&self) -> Option<i64> { self.gone.as_deref().and_then(moment) }
    pub fn mine(&self) -> bool { self.has == YOU }
    pub fn itself(&self) -> bool { self.starts == "itself" }
    /// When it last went wrong or right, if that's known to the minute or the day.
    pub fn outcome_on(&self, c: Clock) -> Option<(NaiveDate, Option<NaiveTime>)> {
        let on = self.outcome.as_ref()?.on.as_deref()?;
        moment(on).map(|t| { let t = c.at(t); (t.date(), Some(t.time())) }).or_else(|| Some((on.parse().ok()?, None)))
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Source {
    pub name: String,
    pub read: bool,
    #[serde(default)] pub last_read: Option<String>,
    #[serde(default)] pub why: Option<String>,
    #[serde(default)] pub items: u32,
    #[serde(default)] pub left_out: BTreeMap<String, u32>,
    #[serde(default)] pub parts_not_read: BTreeMap<String, String>,
    #[serde(default)] pub old_after_hours: Option<f64>,
}
impl Source { pub fn last(&self) -> Option<i64> { self.last_read.as_deref().and_then(moment) } }

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Project { pub name: String, #[serde(default, deserialize_with = "maybe_a_day")] pub parked_on: Option<NaiveDate>, #[serde(default)] pub why: Option<String> }

#[derive(Clone, Debug, PartialEq, Default)]
pub struct List {
    pub sample: bool,
    pub old_after_hours: Option<f64>,
    pub sources: BTreeMap<String, Source>,
    pub not_covered: Vec<String>,
    pub projects: Vec<Project>,
    pub items: Vec<Item>,
    /// Items this couldn't make sense of. They're counted, and never left out in silence.
    pub unread: usize,
}
impl List {
    /// The oldest of the times its sources were read. Finds are looked at every six hours, so they have a time of their own.
    pub fn last_read(&self) -> Option<i64> { self.sources.iter().filter(|s| s.0 != "finds").filter_map(|s| s.1.last()).min() }
    /// A source that hasn't been read for longer than it's allowed. Each has its own time.
    pub fn old(&self, s: &Source, now: i64) -> bool { s.old_after_hours.or(self.old_after_hours).zip(s.last()).is_some_and(|(h, t)| (now - t) as f64 > h * 3600.) }
    pub fn out_of_date(&self, now: i64) -> bool { self.sources.values().any(|s| self.old(s, now)) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble { Missing, Unreadable, TooNew }
impl Trouble {
    pub fn why(self) -> &'static str {
        match self {
            Trouble::Missing => "The list isn’t there right now",
            Trouble::Unreadable => "The list couldn’t be read",
            Trouble::TooNew => "This Map is too old for the list",
        }
    }
}

/// Makes sense of the file's words. One item it can't read doesn't lose the others.
pub fn parse(b: &[u8]) -> Result<List, Trouble> { parse_for(b, &std::env::var("USERNAME").unwrap_or_default()) }
/// The list's `you` says which of its names is the person at this PC. Without it, that's the name they're signed in with.
fn parse_for(b: &[u8], signed_in: &str) -> Result<List, Trouble> {
    #[derive(Deserialize)]
    struct Head { format: i64 }
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default)] sample: bool,
        #[serde(default)] you: Option<String>,
        #[serde(default)] old_after_hours: Option<f64>,
        sources: BTreeMap<String, Source>,
        #[serde(default)] not_covered: Vec<String>,
        #[serde(default)] projects: Vec<Project>,
        items: Vec<serde_json::Value>,
    }
    let b = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b);
    // Before anything else in it, since a later format can have changed all of that.
    let head: Head = serde_json::from_slice(b).map_err(|_| Trouble::Unreadable)?;
    if head.format > FORMAT { return Err(Trouble::TooNew) }
    let r: Raw = serde_json::from_slice(b).map_err(|_| Trouble::Unreadable)?;
    let all = r.items.len();
    let mut items: Vec<Item> = r.items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
    let me = r.you.as_deref().unwrap_or(signed_in).trim().to_lowercase();
    for i in &mut items {
        for who in [&mut i.owner, &mut i.has].into_iter().chain(i.waits_for.as_mut().and_then(|w| w.watcher.as_mut())) {
            if !me.is_empty() && who.trim().to_lowercase() == me { *who = YOU.into() }
        }
    }
    Ok(List { sample: r.sample, old_after_hours: r.old_after_hours, sources: r.sources, not_covered: r.not_covered, projects: r.projects, unread: all - items.len(), items })
}

/// Which file it was: a new one has another time or length.
pub type Stamp = Option<(std::time::SystemTime, u64)>;
pub fn stamp(p: &Path) -> Stamp { let m = std::fs::metadata(p).ok()?; Some((m.modified().ok()?, m.len())) }

pub fn read(p: &Path) -> Result<List, Trouble> {
    match stamp(p) { None => return Err(Trouble::Missing), Some((_, n)) if n > MOST => return Err(Trouble::Unreadable), _ => {} }
    parse(&std::fs::read(p).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { Trouble::Missing } else { Trouble::Unreadable })?)
}

/// What's on the screen: the last list that could be read, when that was, and what's wrong with the file since.
#[derive(Default)]
pub struct Kept { pub list: Option<std::sync::Arc<List>>, pub at: i64, pub trouble: Option<Trouble>, pub asked: bool }
impl Kept {
    /// True if there's something new to show.
    pub fn take(&mut self, got: Result<List, Trouble>, now: i64) -> bool {
        let first = !std::mem::replace(&mut self.asked, true);
        match got {
            Ok(l) => {
                self.at = now;
                let same = self.trouble.is_none() && self.list.as_deref() == Some(&l);
                self.trouble = None;
                if !same { self.list = Some(l.into()) }
                !same
            }
            Err(t) => { let was = self.trouble.replace(t); first || was != Some(t) }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A made-up list in the shape of the sample, with one of everything.
    pub fn sample() -> List { parse(include_bytes!("sample.json")).unwrap() }
    pub fn clock(s: &str) -> Clock { Clock { now: moment(s).unwrap(), utc: true } }
    pub const NOW: &str = "2027-01-05T11:36:00Z";
    fn item<'a>(l: &'a List, id: &str) -> &'a Item { l.items.iter().find(|i| i.id == id).unwrap() }

    #[test]
    fn the_sample_reads_whole() {
        let l = sample();
        assert_eq!((l.items.len(), l.unread, l.sample), (39, 0, true));
        for s in [State::Planned, State::Running, State::Waiting, State::NeedsDate, State::Missed, State::Failed, State::Parked, State::Off, State::Done] {
            assert!(l.items.iter().any(|i| i.state == s), "{s:?}");
        }
        assert!(item(&l, "finds:private-one").private);
        assert_eq!(item(&l, "finds:tool-inventory").earlier.len(), 3);
        assert_eq!(item(&l, "finds:slow-disk").also_due.len(), 1);
        assert_eq!(item(&l, "schedules:dock-check").label.as_deref(), Some("Stopped"));
        assert_eq!(item(&l, "reservations:reservation-gone").gone_since(), Some(clock("2027-01-05T01:35:00Z").now));
    }

    #[test]
    fn one_whose_time_has_passed_is_not_checked_rather_than_missed() {
        let l = sample();
        let at = |id: &str, t: &str| item(&l, id).unchecked(clock(t).now);
        assert!(!at("reservations:reservation-1", NOW));
        // From the moment itself, not a second after.
        assert!(!at("reservations:reservation-1", "2027-01-05T13:59:59Z") && at("reservations:reservation-1", "2027-01-05T14:00:00Z"));
        for i in &l.items {
            let could = matches!(i.state, State::Planned | State::Waiting) && i.late_after.is_some();
            assert_eq!(i.unchecked(clock("2030-01-01T00:00:00Z").now), could, "{}", i.id);
        }
    }

    #[test]
    fn a_source_that_was_not_read_keeps_its_items_and_says_why() {
        let l = sample();
        let s = &l.sources["windows"];
        assert!(!s.read && s.why.is_some() && s.last().is_some());
        assert_eq!(l.items.iter().filter(|i| i.source == "windows" && i.old).count(), 4);
        assert_eq!(l.last_read(), s.last(), "the oldest read is the one it says");
        let mut l = l;
        l.sources.get_mut("finds").unwrap().last_read = Some("2027-01-04T10:00:00Z".into());
        assert_eq!(l.last_read(), l.sources["windows"].last(), "finds have a time of their own");
        assert!(l.out_of_date(clock(NOW).now), "17:20 the day before is more than two hours");
        // Finds are looked at every six hours, so the same time isn't old for them.
        l.sources.retain(|k, _| k == "finds");
        l.sources.get_mut("finds").unwrap().last_read = Some("2027-01-05T03:00:00Z".into());
        assert!(!l.out_of_date(clock(NOW).now));
        l.sources.get_mut("finds").unwrap().old_after_hours = Some(2.);
        assert!(l.out_of_date(clock(NOW).now));
    }

    #[test]
    fn a_later_field_or_value_does_not_lose_the_list() {
        let mut v: serde_json::Value = serde_json::from_slice(include_bytes!("sample.json")).unwrap();
        v["a_new_field"] = 1.into();
        v["items"][0]["another"] = true.into();
        v["items"][1]["state"] = "a state from later".into();
        let l = parse(v.to_string().as_bytes()).unwrap();
        assert_eq!((l.items.len(), l.unread), (38, 1));
        v["format"] = 2.into();
        v["items"] = "something else entirely".into();
        assert_eq!(parse(v.to_string().as_bytes()), Err(Trouble::TooNew));
    }

    #[test]
    fn the_list_says_who_you_are() {
        let mut v: serde_json::Value = serde_json::from_slice(include_bytes!("sample.json")).unwrap();
        let mine = |v: &serde_json::Value, signed_in: &str| parse_for(v.to_string().as_bytes(), signed_in).unwrap().items.iter().filter(|i| i.mine()).count();
        let all = mine(&v, "somebody else");
        assert!(all > 0);
        v["you"] = "Nobody in it".into();
        assert_eq!(mine(&v, "Planner"), 0, "what the list says comes first");
        v.as_object_mut().unwrap().remove("you");
        assert_eq!((mine(&v, "planner"), mine(&v, "Visitor"), mine(&v, "")), (all, 0, 0));
    }

    #[test]
    fn one_that_does_not_say_is_private() {
        let mut v: serde_json::Value = serde_json::from_slice(include_bytes!("sample.json")).unwrap();
        v["items"][0].as_object_mut().unwrap().remove("private");
        assert!(parse(v.to_string().as_bytes()).unwrap().items[0].private);
    }

    #[test]
    fn a_missing_or_half_written_file_keeps_the_last_good_list() {
        let dir = std::env::temp_dir().join(format!("roadmap-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("roadmap.json");
        let whole = include_bytes!("sample.json");
        let mut k = Kept::default();
        assert!(k.take(read(&p), 5), "the first answer always shows");
        assert!(k.list.is_none() && k.trouble == Some(Trouble::Missing));
        std::fs::write(&p, whole).unwrap();
        assert!(k.take(read(&p), 10));
        assert!(!k.take(read(&p), 20), "the same list again draws nothing");
        assert_eq!(k.at, 20);
        for part in [&whole[..whole.len() / 2], b""] {
            std::fs::write(&p, part).unwrap();
            k.take(read(&p), 30);
            assert_eq!((k.trouble, k.at, k.list.as_ref().unwrap().items.len()), (Some(Trouble::Unreadable), 20, 39));
        }
        std::fs::remove_file(&p).unwrap();
        assert!(k.take(read(&p), 40));
        assert!(!k.take(read(&p), 50), "still missing draws nothing");
        assert_eq!((k.trouble, k.at), (Some(Trouble::Missing), 20));
        std::fs::write(&p, whole).unwrap();
        assert!(k.take(read(&p), 60), "back again, so the warning goes");
        assert_eq!((k.trouble, k.at), (None, 60));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Reading must not hold on to the file, or the program that replaces it can't.
    #[test]
    fn the_file_can_be_replaced_while_it_is_read() {
        let dir = std::env::temp_dir().join(format!("roadmap-swap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (p, next) = (dir.join("roadmap.json"), dir.join("next.json"));
        std::fs::write(&p, include_bytes!("sample.json")).unwrap();
        let q = p.clone();
        let reader = std::thread::spawn(move || (0..200).filter(|_| matches!(read(&q), Ok(l) if l.items.len() == 39)).count());
        let mut swapped = 0;
        for _ in 0..200 { std::fs::write(&next, include_bytes!("sample.json")).unwrap(); swapped += std::fs::rename(&next, &p).is_ok() as u32; }
        let good = reader.join().unwrap();
        assert!(good > 100 && swapped > 100, "{good} good reads, {swapped} swaps");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
