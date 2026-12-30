//! Turns the reader's map into the tree he sees: what's happening now stands as cards, and the rest folds into lists
//! that say how many they hold. Nothing is left out: every thing in the map is a card or in a list.

use crate::tree::{Kind, NONE, State, Tree, What, key};
use collect::{Map, Thing};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

const HOUR: i64 = 3600;
/// A helper that ended stays a card this long, so nothing vanishes the moment it's done.
const STAYS: i64 = HOUR / 4;
/// A failure is news for this long. After that it's history, in the list with the rest.
const NEWS: i64 = 2 * HOUR;
/// A chat that nothing has happened in for this long folds away, unless he pinned it or it needs him.
const DAY: i64 = 24 * HOUR;
/// A working chat has at least this many cards under it, so the newest finished ones show beside the ones at work.
const FEW: usize = 3;
/// This many of a chat's newest pictures stand under it as cards. The rest are in its list.
const PICTURES: usize = 2;
/// An area shows this many folders. The rest are in its list.
const FOLDERS: usize = 3;

/// What the last tree looked like, so the next one keeps its order: a card never moves because it did something.
/// Once a tree has been grown, all of it is kept, so the next one only grows the chats that did something.
#[derive(Default)]
pub struct Before {
    place: HashMap<u64, u32>, kept: Option<crate::regrow::Kept>, shown: Option<Shown>,
    /// What the window was last told, which `kept` can be ahead of after a failure.
    told: Option<collect::Things>,
    /// The chats the saved map names, for as long as the window may still show that one.
    saved: HashSet<u64>,
}
impl Before {
    pub fn of(t: &Tree) -> Before { Before {
        place: t.nodes.iter().enumerate().map(|(i, n)| (n.key, i as u32)).collect(),
        saved: t.nodes.iter().filter(|n| !n.hidden && crate::save::from_chat(n.what)).map(|n| n.key).collect(),
        ..Before::default()
    } }
    /// The window took this map. With `held`, it can go on showing the saved one for a while.
    pub fn told(&mut self, things: &collect::Things, held: bool) {
        self.told = Some(things.clone());
        if !held { self.saved = HashSet::new() }
    }
    /// Whether the window still shows a name that's hidden in this map, whatever became of the maps since it was told.
    pub fn still_named(&self, things: &collect::Things) -> bool {
        self.told.as_ref().is_some_and(|t| crate::regrow::hidden_since(t, things))
            || !self.saved.is_empty() && things.iter().any(|t| t.name.starts_with("Private ") && self.saved.contains(&key(&t.id)))
    }
    /// The window shows no chat's name now.
    pub fn unnamed(&mut self) { (self.told, self.saved) = (None, HashSet::new()) }
    /// Whether the last tree still shows a name that's hidden in this map.
    pub fn hides(&self, map: &Map) -> bool { self.kept.as_ref().is_none_or(|k| k.hides(map)) }
    /// The last tree, as the window has it.
    pub fn shown(&self) -> Option<&Tree> { self.shown.as_ref().map(|s| &s.tree) }
    /// The window didn't take what came of the last map, so the next one goes to it whole.
    pub fn refused(&mut self) { self.shown = None }
    /// Something went wrong halfway through a map. Everything's made again, in the order the cards had.
    pub fn failed(&mut self) {
        if let Some(k) = self.kept.take() { self.place = k.order() }
        self.shown = None;
    }
    #[cfg(test)]
    pub(crate) fn kept(&self) -> &crate::regrow::Kept { self.kept.as_ref().unwrap() }
}
/// The last tree with everything counted, which is what the window was told.
struct Shown {
    tree: Tree,
    /// What it was made under: how often cards had moved, whether T3 was heard, the privacy settings, and the last look at the clock.
    under: (u64, bool, Option<String>, i64),
    sums: Sums,
    /// Cards that only did something at another time than the window knows. It hears that with the next news.
    quietly: HashSet<u32>,
}
/// How many are at work and how many wait on him, and the cards that say what the laptop's list says.
#[derive(Default)]
struct Sums { working: usize, waiting: usize, laptop: HashSet<u32> }
/// What came of a map.
pub enum Grown {
    /// It looks the same as the last.
    Same,
    /// No card came, went, or moved, and these say something else.
    Cards(Vec<crate::tree::Says>),
    Whole(Tree),
}

/// How well the map can be trusted right now.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Trust {
    #[serde(skip)]
    pub schedule: Option<bool>,
    /// Settings verified by the reader for this tree. Zero never authorizes names.
    #[serde(skip)]
    pub under: u64,
    pub live: bool,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub no_records: bool,
    #[serde(default)]
    pub outside_held: bool,
    #[serde(skip)]
    pub keep_saved: bool,
    /// That's because the settings that say which chats are private can't be read.
    #[serde(default)]
    pub no_privacy: bool,
    pub why: String,
    /// When T3 was last heard, and what else couldn't be read.
    pub heard: i64,
    pub old: Vec<String>,
}

pub fn now() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64 }

/// A time here, as his clock shows it. Asking Windows is slow for 80,000 cards, so how far ahead the clock is gets
/// remembered for each quarter of an hour, which is as often as it can change.
fn local(t: i64) -> Option<chrono::NaiveDateTime> {
    use chrono::{Local, Offset, TimeZone};
    thread_local! { static AHEAD: std::cell::RefCell<HashMap<i64, i64>> = Default::default() }
    let ahead = AHEAD.with_borrow_mut(|a| match a.get(&t.div_euclid(900)) {
        Some(s) => Some(*s),
        None => { let s = Local.timestamp_opt(t, 0).single()?.offset().fix().local_minus_utc() as i64; a.insert(t.div_euclid(900), s); Some(s) }
    })?;
    Some(chrono::DateTime::from_timestamp(t + ahead, 0)?.naive_utc())
}

/// "now", "14 min", "3 h", "yesterday", "Fri", "2 wk", or a date.
pub fn ago(t: i64, now: i64) -> String {
    use chrono::Datelike;
    if t <= 0 { return String::new() }
    let d = (now - t).max(0);
    if d < 60 { return "now".into() }
    if d < HOUR { return format!("{} min", d / 60) }
    let (Some(a), Some(b)) = (local(t), local(now)) else { return String::new() };
    let days = b.num_days_from_ce() - a.num_days_from_ce();
    match days {
        0 => format!("{} h", d / HOUR),
        1 => "yesterday".into(),
        2..=6 => a.format("%a").to_string(),
        _ if a.year() == b.year() => a.format("%-d %b").to_string(),
        _ => a.format("%-d %b %Y").to_string(),
    }
}

pub fn clock(t: i64) -> String {
    local(t).map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

pub(crate) fn state(t: &Thing, now: i64) -> State {
    match t.state {
        "waiting on him" => State::Waiting,
        "failed" if now - last(t) < NEWS => State::Failed,
        "running" if t.kind == "job" && small(t) => State::Quiet,
        "running" => State::Working,
        // T3 says "waiting" for a chat whose own helpers or background work aren't done. It's still at it.
        "waiting" if t.kind != "job" => State::Working,
        _ if t.fact("asked_you").is_some_and(|f| f.value == true) => State::Asked,
        _ => State::Quiet,
    }
}

/// A chat, a helper, or a job: what can be at work.
pub(crate) fn is_work(t: &Thing) -> bool { matches!(t.kind, "chat" | "helper" | "job" | "archived_chat" | "remote_chat") }

/// Whether it's worth a card of its own right now, whatever is under it.
pub(crate) fn stands(t: &Thing, now: i64) -> bool {
    let quiet = state(t, now) == State::Quiet;
    let t3 = t.id.starts_with("chat:");
    !quiet
        || t.kind == "job" && !small(t)
        || t.kind == "chat" && t3 && (yes(t, "pinned") || t.fact("settled").is_some_and(|f| f.value == false) && now - last(t) < DAY)
        || matches!(t.kind, "helper" | "chat") && now - last(t) < STAYS
}

/// A script that sits there using next to nothing: a watcher, a timer. It isn't work anybody needs to see.
fn small(t: &Thing) -> bool { t.fact("why").is_none() && t.fact("ram_gb").and_then(|f| f.value.as_f64()).unwrap_or(0.) < 0.25 && !matches!(t.state, "waiting" | "paused") && t.name != "Private job" }
pub(crate) fn last(t: &Thing) -> i64 { t.fact("updated").and_then(|f| f.value.as_i64()).unwrap_or(t.time) }
fn yes(t: &Thing, k: &str) -> bool { t.fact(k).is_some_and(|f| f.value == true) }
pub(crate) fn text<'a>(t: &'a Thing, k: &str) -> Option<&'a str> { t.fact(k).and_then(|f| f.value.as_str()) }

pub(crate) fn what(t: &Thing) -> What {
    match t.kind {
        "pc" => What::Pc,
        "area" | "group" => What::Area,
        "project" | "catalog_project" => What::Project,
        "folder" => What::Folder,
        "job" => What::Job,
        "remote_chat" => What::Far,
        "chat" | "helper" | "archived_chat" if !t.id.starts_with("chat:") => What::Session,
        "chat" | "archived_chat" => What::Chat,
        "helper" => What::Helper,
        "change" => What::File,
        "picture" => What::Picture,
        "report" => What::Page,
        "find" => What::Find,
        "tool" | "knowledge" => What::Tool,
        "program" => What::App,
        _ => What::Other,
    }
}

/// What T3 calls the request, in words.
fn asks(t: &Thing) -> &'static str {
    match text(t, "request_kind").unwrap_or("") {
        "command" => "Wants to run a command",
        "file-change" | "file_change" => "Wants to change a file",
        "file-read" | "file_read" => "Wants to read a file",
        "user_input" => "Has a question for you",
        _ => "Needs your answer",
    }
}

pub(crate) fn say(t: &Thing, w: What, now: i64, t3_read: bool) -> String {
    let s = match w {
        What::Chat | What::Helper | What::Session | What::Far => match t.state {
            "waiting on him" => match t.fact("waiting_since").and_then(|f| f.value.as_i64()).filter(|s| *s > 0) {
                Some(s) => format!("{}, since {}", asks(t), clock(s)),
                None => format!("{}. Start time unknown", asks(t)),
            },
            _ if yes(t, "asked_you") => "Asked you something, then carried on".into(),
            "running" => "Working".into(),
            "waiting" if yes(t, "awaits_own_job") => "Waiting for a job it started".into(),
            "waiting" => "Waiting for its helpers".into(),
            "failed" => "Failed".into(),
            "cancelled" => "Stopped early".into(),
            "interrupted" => "Interrupted".into(),
            "finished" if t.kind == "chat" => "Idle".into(),
            "finished" => "Done".into(),
            "archived" => "Archived".into(),
            "idle" => "Idle".into(),
            _ if t.kind == "remote_chat" => "On the laptop".into(),
            _ if w == What::Session && t3_read => "Ran outside T3".into(),
            _ => "".into(),
        },
        What::Job => {
            let head = match t.state { "waiting" => "In line", "paused" => "Paused", _ => "Running" };
            let gb = t.fact("ram_gb").or(t.fact("asked_gb")).and_then(|f| f.value.as_f64()).map(|g| format!(", {g:.1} GB")).unwrap_or_default();
            if text(t, "why").is_some() { format!("{head}{gb}, {}", t.name) } else { format!("{head}{gb}") }
        }
        What::Project if t.fact("head").is_some_and(|f| f.value.is_null() && f.source.starts_with("git:") && f.reason.as_deref().is_some_and(|r| r.contains("timeout") || r.contains("timed out"))) => "Checking the latest commit".into(),
        What::Project => text(t, "description").map(str::to_owned).unwrap_or_else(|| match t.state { "paused" => "Paused".into(), _ => String::new() }),
        What::Find => match text(t, "home").unwrap_or("") { "" => "Not sorted yet".into(), h => { let mut h = h.to_owned(); h[..1].make_ascii_uppercase(); h } },
        What::File | What::Picture => match t.state { "added" => "Added", "deleted" => "Deleted", "shown" => "Picture", _ => "Changed" }.into(),
        What::Page => if t.state == "name only" { "Private".into() } else { "Page".into() },
        What::Tool => String::new(),
        What::App => String::new(),
        _ => String::new(),
    };
    let _ = now;
    plain(&s)
}

/// Letters the map can draw. Anything else would come out as a hole.
pub fn plain(s: &str) -> String {
    s.chars().filter_map(|c| match c {
        '\t' | '\n' | '\r' | '\u{a0}' => Some(' '),
        '\u{2014}' | '\u{2212}' => Some('–'),
        '\u{2026}' => Some('…'),
        c if crate::text::has(c) => Some(c),
        c if c.is_control() || !c.is_alphanumeric() => None,
        _ => Some('?'),
    }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "projects 2026-10-28 19:05" as "28 Oct, 19:05".
fn started(name: &str, now: i64) -> Option<String> {
    use chrono::Datelike;
    let at = name.len().checked_sub(16)?;
    let t = chrono::NaiveDateTime::parse_from_str(name.get(at..)?, "%Y-%m-%d %H:%M").ok()?;
    let year = chrono::DateTime::from_timestamp(now, 0)?.year();
    Some(t.format(if t.year() == year { "%-d %b, %H:%M" } else { "%-d %b %Y, %H:%M" }).to_string())
}

/// `was` is where each card was in the last tree. `keep` is that tree and what did something since: the branch of any other
/// chat is copied from it.
pub(crate) struct Grow<'a> { pub tree: Tree, pub map: &'a Map, pub kids: HashMap<&'a str, Vec<&'a Thing>>, pub now: i64, pub was: &'a HashMap<u64, u32>, pub front: HashSet<&'a str>, pub open: HashSet<u32>, pub keep: Option<(&'a Tree, &'a HashSet<u64>)> }

/// Which files are gone from the disk. Looked up on a thread of its own, and again after ten minutes, so a map never waits.
#[derive(Default)]
struct Disk { known: HashMap<u64, (bool, i64)>, ask: HashMap<u64, String>, busy: bool, news: u64, after: i64 }
static DISK: std::sync::LazyLock<std::sync::Mutex<Disk>> = std::sync::LazyLock::new(Default::default);

fn gone(path: &str, now: i64) -> bool {
    let k = key(path);
    let mut d = DISK.lock().unwrap();
    let was = d.known.get(&k).copied();
    if was.is_none_or(|w| now - w.1 > 600) { d.ask.insert(k, path.into()); }
    was.is_some_and(|w| w.0)
}

/// The disk worker can change an answer between comparisons. Freeze each
/// key once and keep the original time order within each group.
fn available_first<T>(items: &mut [T], missing: impl FnMut(&T) -> bool) {
    items.sort_by_cached_key(missing);
}

/// A file that was gone the last time the map was open. It counts as gone until it's looked for again.
pub fn was_gone(path: &str) { DISK.lock().unwrap().known.insert(key(path), (true, 0)); }

/// How many times the disk said something else than the tree was told.
pub(crate) fn disk_news() -> u64 { DISK.lock().unwrap().news }

/// Waits until every file that was asked about has been looked for. How long that takes depends on what else the PC does.
#[cfg(test)]
pub(crate) fn disk_done() {
    let start = std::time::Instant::now();
    while { let d = DISK.lock().unwrap(); d.busy || !d.ask.is_empty() } {
        assert!(start.elapsed().as_secs() < 60, "still looking for files after a minute");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Whether a picture that may get a card is really there. It's looked for at once, and then remembered like the rest.
fn there(path: &str, now: i64) -> bool {
    let k = key(path);
    let was = DISK.lock().unwrap().known.get(&k).copied();
    if let Some(w) = was { if now - w.1 < 600 { return !w.0 } }
    let gone = !path.lines().any(|p| std::path::Path::new(p).is_file());
    let mut d = DISK.lock().unwrap();
    d.news += (was.is_some_and(|w| w.0) != gone) as u64;
    d.known.insert(k, (gone, now));
    !gone
}

/// The names in the folder that was looked at last.
#[derive(Default)]
struct Listed { folder: std::path::PathBuf, names: HashSet<String> }
impl Listed {
    /// Whether a file is there. One that isn't in its folder's list is asked about by itself, so a name that's written in
    /// some other way is never called gone.
    fn has(&mut self, p: &std::path::Path) -> bool {
        let (Some(folder), Some(name)) = (p.parent(), p.file_name()) else { return p.exists() };
        if self.folder != folder {
            self.folder = folder.into();
            // A link can lead nowhere, so it isn't taken from the list.
            self.names = std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|f| f.file_type().is_ok_and(|t| !t.is_symlink())).map(|f| f.file_name().to_string_lossy().to_lowercase()).collect();
        }
        self.names.contains(&name.to_string_lossy().to_lowercase()) || p.exists()
    }
}

/// One look for missing files. When it ends, the next one can start: also when it crashed, or its thread never began.
struct Looking;
impl Drop for Looking {
    fn drop(&mut self) {
        let mut d = DISK.lock().unwrap_or_else(|e| e.into_inner());
        d.busy = false;
        // The log has the crash. The files are asked about again, but a bad one can't crash it at every map.
        if std::thread::panicking() { d.after = now() + 60 }
    }
}

/// Looks for the files that were asked about since the last time.
pub fn look_for_gone() {
    { let mut d = DISK.lock().unwrap(); if d.busy || d.ask.is_empty() || now() < d.after { return } d.busy = true }
    let looking = Looking;
    let _ = std::thread::Builder::new().name("disk".into()).spawn(move || {
        let _looking = looking;
        crate::pc::rank(false);
        let ask = std::mem::take(&mut DISK.lock().unwrap().ask);
        // A few thousand at a time, so the first ones are known while the rest are looked for.
        // Files in one folder are asked about together: 60,000 one by one took seconds of processor time.
        let mut ask: Vec<_> = ask.into_iter().collect();
        ask.sort_by(|a, b| a.1.cmp(&b.1));
        let mut seen = Listed::default();
        for some in ask.chunks(4000) {
            #[cfg(test)]
            if some.iter().any(|a| a.1.ends_with("made to crash here")) { panic!("made to crash here") }
            let found: Vec<_> = some.iter().map(|(k, p)| (*k, (!p.lines().any(|p| seen.has(std::path::Path::new(p))), now()))).collect();
            let mut d = DISK.lock().unwrap();
            for (k, new) in found { let was = d.known.insert(k, new); d.news += (was.is_some_and(|w| w.0) != new.0) as u64; }
        }
    });
}

/// Apply the same privacy rules to file previews and collected paths.
pub fn private(path: &str) -> bool { collect::private_path(path) }

/// "323 finished", or "320 finished, 3 stopped" when some didn't make it.
fn ended(n: usize, stopped: usize) -> String { match stopped { 0 => format!("{n} finished"), s if s == n => format!("{n} stopped"), s => format!("{} finished, {s} stopped", n - s) } }

fn many(n: usize, one: &str, more: &str) -> String { if n == 1 { format!("1 {one}") } else { format!("{n} {more}") } }

impl<'a> Grow<'a> {
    fn put(&mut self, par: u32, t: &'a Thing, kind: Kind, hue: f32) -> u32 {
        let w = what(t);
        // Codex calls a helper by its place, such as /root/floor.
        let mut name = plain(if t.name.starts_with("/root/") { t.name.rsplit('/').next().unwrap_or("") } else { &t.name });
        // A job is named by what it's for. Its short name goes in the line under it.
        if let (What::Job, Some(why)) = (w, text(t, "why")) { let y = plain(why); if !y.is_empty() { name = y.trim_end_matches('.').into() } }
        // A chat with no name of its own is called by its folder and its start. The folder is the same for hundreds.
        if w == What::Session { if let Some(d) = started(&name, now()) { name = d } }
        if w == What::Far { name = name.replace("Helper on another machine", "Laptop helper").replace("Chat on another machine", "Laptop chat") }
        // A folder he keeps on top with a line in front is called by the rest of its name.
        if w == What::Project { name = name.trim_start_matches('_').to_owned() }
        if matches!(w, What::Job | What::Project | What::Helper | What::Far) && (w != What::Project || t.name.starts_with('_')) { if let Some(c) = name.chars().next() { name = c.to_uppercase().chain(name.chars().skip(1)).collect() } }
        let i = self.tree.add(par, &t.id, w, kind, if name.is_empty() { "No name".into() } else { name }, hue);
        let t3_read = w == What::Session && self.map.sources.get("t3").is_some_and(|s| s.status == "ok");
        let (now, say) = (self.now, say(t, w, self.now, t3_read));
        // A project that's only in his list of projects has its place on its folder.
        let path: Option<Arc<str>> = self.map.paths.get(&t.id).or_else(|| self.map.paths.get(text(t, "folder")?)).map(|p| Arc::from(p.as_str()));
        let lost = matches!(w, What::File | What::Picture | What::Page) && t.state != "deleted" && path.as_deref().is_some_and(|p| gone(p, now));
        let n = &mut self.tree.nodes[i as usize];
        n.say = say;
        if lost { n.say = "Gone".into(); n.gone = true }
        n.stopped = matches!(t.state, "failed" | "cancelled" | "interrupted");
        n.hidden = t.name == "Private chat" || t.state == "name only" || path.as_deref().is_some_and(private);
        n.path = path;
        n.state = state(t, now);
        n.since = t.fact("waiting_since").and_then(|f| f.value.as_i64()).unwrap_or(0);
        n.time = if matches!(w, What::Pc | What::Area | What::Folder | What::Page | What::Tool | What::App | What::Find | What::Other) { 0 } else { last(t) };
        n.when = ago(n.time, now);
        i
    }

    fn list(&mut self, par: u32, tag: &str, name: String, hue: f32) -> u32 {
        let id = format!("list:{tag}:{}", self.tree.nodes[par as usize].id);
        self.tree.add(par, &id, What::List, Kind::More, name, hue)
    }

    /// The order they had, then the new ones, newest first.
    fn sort(&self, v: &mut [&'a Thing]) {
        v.sort_by_cached_key(|t| (self.was.get(&key(&t.id)).copied().unwrap_or(u32::MAX), !yes(t, "pinned"), -last(t), t.id.as_str()));
    }

    /// Whether it, or anything under it, is worth a card of its own right now.
    fn stands(&self, t: &Thing) -> bool { stands(t, self.now) }

    /// Marks everything that stands, and all it hangs from.
    fn mark(&mut self) {
        let by: HashMap<&str, &'a Thing> = self.map.things.iter().map(|t| (t.id.as_str(), t)).collect();
        for t in &self.map.things {
            if !is_work(t) || !self.stands(t) { continue }
            let mut at = Some(t);
            while let Some(t) = at {
                if !self.front.insert(&t.id) { break }
                at = t.parent.as_deref().and_then(|p| by.get(p).copied());
            }
        }
    }

    /// Chats: the ones that stand, as cards, and one list with the rest.
    pub(crate) fn chats(&mut self, par: u32, mut v: Vec<&'a Thing>, hue: f32, helpers: bool) {
        if v.is_empty() { return }
        self.sort(&mut v);
        let (mut front, mut rest): (Vec<_>, Vec<_>) = v.into_iter().partition(|t| self.front.contains(t.id.as_str()));
        // A chat at work shows its newest finished helpers too, the ones with pictures first.
        let more = FEW.saturating_sub(front.len()).min(rest.len());
        if helpers && more > 0 && self.open.contains(&par) {
            let pics = |t: &Thing| self.kids.get(t.id.as_str()).is_some_and(|k| k.iter().any(|k| k.kind == "picture"));
            let mut new: Vec<&'a Thing> = rest.iter().copied().filter(|t| t.kind != "remote_chat").collect();
            new.sort_by_cached_key(|t| (!pics(t), -last(t), t.id.as_str()));
            new.truncate(more);
            rest.retain(|t| !new.iter().any(|n| n.id == t.id));
            front.extend(new);
        }
        for t in front {
            let busy = self.kids.get(t.id.as_str()).is_some_and(|k| k.iter().any(|k| k.kind == "picture" || k.kind != "change" && self.front.contains(k.id.as_str())));
            let usual = t.kind != "helper" || busy;
            if let Some(i) = self.copied(par, t) { self.tree.nodes[i as usize].usual = usual; continue }
            let i = self.put(par, t, Kind::Chat, hue);
            self.tree.nodes[i as usize].usual = usual;
            // Only a chat that's really up now gets its finished helpers shown, or old ones would open old ones for ever.
            if self.front.contains(t.id.as_str()) && (t.kind != "helper" || busy) { self.open.insert(i); }
            self.under(i, t, hue);
        }
        if rest.is_empty() { return }
        let n = rest.len();
        let l = self.list(par, if helpers { "helpers" } else { "chats" }, if helpers { ended(n, rest.iter().filter(|t| matches!(t.state, "failed" | "cancelled" | "interrupted")).count()) } else { many(n, "older chat", "older chats") }, hue);
        for t in rest {
            if let Some(i) = self.copied(l, t) { self.tree.nodes[i as usize].usual = false; continue }
            let i = self.put(l, t, Kind::Chat, hue);
            self.under(i, t, hue);
        }
    }

    /// The branch of a chat that did nothing, as it was.
    fn copied(&mut self, par: u32, t: &Thing) -> Option<u32> {
        let (from, news) = self.keep?;
        let k = key(&t.id);
        if news.contains(&k) { return None }
        Some(self.tree.graft(par, from, from.find(k)?))
    }

    /// Everything under one chat.
    fn under(&mut self, i: u32, t: &'a Thing, hue: f32) {
        let Some(all) = self.kids.remove(t.id.as_str()) else { return };
        let (pics, all): (Vec<_>, Vec<_>) = all.into_iter().partition(|k| k.kind == "picture");
        let (files, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|k| k.kind == "change");
        let (jobs, chats): (Vec<_>, Vec<_>) = rest.into_iter().partition(|k| k.kind == "job");
        self.jobs(i, jobs, hue);
        self.chats(i, chats, hue, true);
        self.pictures(i, pics, hue);
        self.files(i, files, hue);
    }

    pub(crate) fn jobs(&mut self, par: u32, mut v: Vec<&'a Thing>, hue: f32) {
        self.sort(&mut v);
        let (little, v): (Vec<_>, Vec<_>) = v.into_iter().partition(|t| small(t));
        for t in v { self.put(par, t, Kind::Chat, hue); }
        if little.is_empty() { return }
        let l = self.list(par, "small", many(little.len(), "script", "scripts"), hue);
        for t in little { self.put(l, t, Kind::Chat, hue); }
    }

    /// He likes pictures: a chat's newest ones stand under it, and the rest are a wall of small ones in its list.
    fn pictures(&mut self, par: u32, mut v: Vec<&'a Thing>, hue: f32) {
        if v.is_empty() { return }
        v.sort_by_key(|t| (std::cmp::Reverse(t.time), t.id.as_str()));
        // The same picture is often saved twice, once by the chat and once where it belongs.
        let mut names = HashSet::new();
        let there = |t: &&Thing| self.map.paths.get(&t.id).is_some_and(|p| there(p, self.now));
        // One that's gone from the disk doesn't take a card from one that's there. Only the newest are looked for.
        let few: Vec<&'a Thing> = v.iter().copied().take(24).filter(|t| names.insert(t.name.as_str()) && there(t)).take(PICTURES).collect();
        v.retain(|t| !few.iter().any(|f| f.id == t.id));
        for t in few { self.put(par, t, Kind::File, hue); }
        if v.is_empty() { return }
        let l = self.list(par, "pictures", self.left(&v, "more picture", "more pictures"), hue);
        for t in v { self.put(l, t, Kind::File, hue); }
    }

    /// "26 more pictures", or "20 more pictures, 6 gone".
    fn left(&self, v: &[&'a Thing], one: &str, more: &str) -> String {
        let lost = v.iter().filter(|t| t.state != "deleted" && self.map.paths.get(&t.id).is_some_and(|p| gone(p, self.now))).count();
        match (v.len() - lost, lost) { (n, 0) => many(n, one, more), (0, g) => format!("{} gone", many(g, one, more).replace(" more ", " ")), (n, g) => format!("{}, {g} gone", many(n, one, more)) }
    }

    fn files(&mut self, par: u32, mut v: Vec<&'a Thing>, hue: f32) {
        if v.is_empty() { return }
        v.sort_by_key(|t| (std::cmp::Reverse(t.time), t.id.as_str()));
        // Pictures say more than code, so files stand only where there's nothing else to show.
        let few = if self.tree.nodes[par as usize].kids.is_empty() { v.len().min(PICTURES) } else { 0 };
        for t in v.drain(..few) { self.put(par, t, Kind::File, hue); }
        if v.is_empty() { return }
        let l = self.list(par, "files", if few > 0 { self.left(&v, "more file", "more files") } else { self.left(&v, "file", "files") }, hue);
        available_first(&mut v, |t| self.map.paths.get(&t.id).is_some_and(|p| gone(p, self.now)));
        for t in v { self.put(l, t, Kind::File, hue); }
    }

    fn plain_list(&mut self, par: u32, tag: &str, one: &str, more: &str, mut v: Vec<&'a Thing>, hue: f32) {
        if v.is_empty() { return }
        v.sort_by_cached_key(|t| (t.name.to_lowercase(), t.id.as_str()));
        let l = self.list(par, tag, many(v.len(), one, more), hue);
        for t in v { self.put(l, t, Kind::File, hue); }
    }

    /// Pages in the folders they're in. A folder with only one folder in it is joined to it.
    fn pages(&mut self, par: u32, base: &str, v: Vec<&'a Thing>, hue: f32) {
        if v.is_empty() { return }
        let mut loose = vec![];
        let mut deep: BTreeMap<String, Vec<&'a Thing>> = BTreeMap::new();
        let n = base.len();
        for t in v {
            let place = self.map.paths.get(&t.id).map(|p| p.lines().next().unwrap_or("").replace('\\', "/"));
            let inner = place.as_deref().filter(|p| n > 0 && p.len() > n && p.is_char_boundary(n) && p[..n].eq_ignore_ascii_case(base)).map(|p| p[n..].trim_start_matches('/'));
            match inner.and_then(|p| p.split_once('/')) { Some((d, _)) => deep.entry(d.to_owned()).or_default().push(t), None => loose.push(t) }
        }
        for (d, v) in deep {
            let mut place = format!("{base}/{d}");
            let mut name = d;
            // Down through folders that hold nothing but one more.
            while let Some(next) = self.only(&place, &v) { place = format!("{place}/{next}"); name = format!("{name}/{next}") }
            let id = format!("folder:{}", place.to_lowercase());
            let n = &self.tree.nodes;
            // An area's extra folders are in its list.
            let more = if n[par as usize].what == What::Area { n[par as usize].kids.iter().copied().find(|k| n[*k as usize].id.starts_with("list:folders:")) } else { None };
            let here = |i: u32| n[i as usize].kids.iter().copied().find(|k| n[*k as usize].path.as_deref().is_some_and(|p| p.replace('\\', "/").eq_ignore_ascii_case(&place)));
            let seen = here(par).or_else(|| here(more?));
            let full = n[par as usize].what == What::Area && n[par as usize].kids.iter().filter(|k| n[**k as usize].what == What::Folder).count() >= FOLDERS;
            let i = seen.unwrap_or_else(|| {
                let par = if full { more.unwrap_or_else(|| self.list(par, "folders", String::new(), hue)) } else { par };
                let i = self.tree.add(par, &id, What::Folder, Kind::Folder, plain(&name), hue);
                self.tree.nodes[i as usize].path = Some(place.replace('/', "\\").into());
                i
            });
            self.pages(i, &place, v, hue);
        }
        if self.tree.nodes[par as usize].what == What::Area {
            if let Some(l) = self.tree.nodes[par as usize].kids.iter().copied().find(|k| self.tree.nodes[*k as usize].id.starts_with("list:folders:")) {
                let count = self.tree.nodes[l as usize].kids.len();
                self.tree.nodes[l as usize].name = if count == 1 { "1 more folder".into() } else { format!("{count} more folders") };
            }
        }
        self.plain_list(par, "pages", "page", "pages", loose, hue);
    }

    fn only(&self, base: &str, v: &[&Thing]) -> Option<String> {
        let mut one: Option<String> = None;
        for t in v {
            let p = self.map.paths.get(&t.id)?.lines().next()?.replace('\\', "/");
            let (d, _) = p.get(base.len() + 1..)?.split_once('/')?;
            match &one { None => one = Some(d.to_owned()), Some(o) if o == d => {} _ => return None }
        }
        one
    }

    /// Everything else that can hang from a project, a folder, or an area.
    fn rest(&mut self, i: u32, v: Vec<&'a Thing>, hue: f32) {
        let mut by: BTreeMap<&str, Vec<&'a Thing>> = BTreeMap::new();
        for t in v {
            let g = match t.kind { "chat" | "archived_chat" | "remote_chat" | "helper" => "chat", "project" | "catalog_project" => "folder", k => k };
            by.entry(g).or_default().push(t);
        }
        let mut take = |k: &str| by.remove(k).unwrap_or_default();
        let (jobs, chats, folders, pages, finds, tools, know, apps) = (take("job"), take("chat"), take("folder"), take("report"), take("find"), take("tool"), take("knowledge"), take("program"));
        let mut others: Vec<&'a Thing> = by.into_values().flatten().filter(|t| t.kind != "booking").collect();
        others.sort_by_key(|t| t.id.as_str());
        self.chats(i, chats, hue, false);
        self.jobs(i, jobs, hue);
        // Folders and pages share one card on a project, so its chats come first.
        let base = self.tree.nodes[i as usize].path.as_deref().map(|p| p.lines().next().unwrap_or("").replace('\\', "/").trim_end_matches('/').to_owned()).unwrap_or_default();
        let home = if self.tree.nodes[i as usize].what == What::Project && !(folders.is_empty() && pages.is_empty()) {
            let f = self.tree.add(i, &format!("files:{}", self.tree.nodes[i as usize].id), What::Folder, Kind::Folder, "Files".into(), hue);
            self.tree.nodes[f as usize].path = self.tree.nodes[i as usize].path.clone();
            f
        } else { i };
        let area = self.tree.nodes[home as usize].what == What::Area;
        let mut folders = folders;
        if area {
            // The newest month first, and names with a number before the ones without, the way he names them.
            folders.sort_by_cached_key(|t| { let n = t.name.to_lowercase(); let d = n.starts_with(|c: char| c.is_ascii_digit()); (!d, if d && n.len() == 7 { n.bytes().map(|b| 255 - b).collect() } else { n.into_bytes() }) });
        }
        let few = if !area || folders.len() <= FOLDERS + 1 { folders.len() } else if self.tree.nodes[home as usize].id.as_ref() == "projects" { 0 } else { FOLDERS };
        for t in folders.drain(..few) { self.folder(home, t, hue) }
        if !folders.is_empty() {
            let l = self.list(home, "folders", if few == 0 { many(folders.len(), "folder", "folders") } else { format!("{} more folders", folders.len()) }, hue);
            for t in folders { self.folder(l, t, hue) }
        }
        self.pages(home, &base, pages, hue);
        self.plain_list(i, "finds", "find", "finds", finds, hue);
        self.plain_list(i, "tools", "tool", "tools", tools, hue);
        self.plain_list(i, "guides", "guide", "guides", know, hue);
        self.plain_list(i, "apps", "app", "apps", apps, hue);
        self.plain_list(i, "other", "backup check", "backup checks", others, hue);
    }

    fn folder(&mut self, par: u32, t: &'a Thing, hue: f32) {
        let i = self.put(par, t, Kind::Folder, hue);
        if let Some(v) = self.kids.remove(t.id.as_str()) { self.rest(i, v, hue) }
    }
}

/// For a project without a logo. Its place in here picks the color. None is close to amber, blue, or red, which mean waiting on
/// him, working, and failed.
const HUES: [f32; 9] = [140., 330., 125., 185., 300., 315., 165., 110., 205.];

#[test]
fn no_default_project_color_looks_like_a_status() {
    use crate::look::{FAIL, WAIT, WORK, apart, colour, lch};
    // Every shade the map and the Library give a project.
    for (light, l, c) in [(false, 0.76, 0.14), (false, 0.8, 0.1), (false, 0.78, 0.125), (false, 0.74, 0.12), (true, 0.43, 0.1), (true, 0.54, 0.12), (true, 0.49, 0.12), (true, 0.45, 0.125)] {
        let of = |h: f32| { let [r, g, b] = lch(l, c, h); (r as u32) << 16 | (g as u32) << 8 | b as u32 };
        for (i, h) in HUES.into_iter().enumerate() {
            for s in [WAIT, WORK, FAIL] { let s = colour(light, s); assert!(apart(of(h), s) > 0.095, "{h} is {:.3} from {s:06x}", apart(of(h), s)) }
            for other in &HUES[..i] { assert!(apart(of(h), of(*other)) > 0.024, "{h} and {other} look alike") }
        }
    }
}

pub fn grow(map: &Map, was: &mut Before) -> Tree {
    was.refused();
    match grow_new(map, was, true) { Grown::Whole(t) => t, _ => unreachable!("all of it was asked for") }
}

/// The tree, or as little of it as is new. With `all` it's always the tree.
pub fn grow_new(map: &Map, was: &mut Before, all: bool) -> Grown {
    let began = std::time::Instant::now();
    let now = map.time.max(now());
    let had = was.kept.as_ref().map(|k| (k.news, k.moves));
    let mut why = "the first";
    // What was kept stays where it is until there's something better, so a crash halfway doesn't lose the order of the cards.
    let next = was.kept.as_mut().map(|k| k.next(map, now));
    if !matches!(next, Some(Ok(()))) {
        if let Some(Err(e)) = next { why = e }
        // A file that goes while this is made is news for the next map.
        let disk = disk_news();
        let raw = whole(map, now, was.kept.as_ref().map_or(&was.place, |k| &k.tree().at));
        if raw.nodes.is_empty() { was.failed(); return Grown::Whole(raw) }
        let mut k = crate::regrow::Kept::new(raw, map, now);
        k.disk = disk;
        if let Some(o) = &was.kept { (k.news, k.moves) = (o.news + 1, o.moves + 1) }
        was.kept = Some(k);
    }
    let kept = was.kept.as_mut().unwrap();
    let what = match had { Some(_) if why != "the first" => why, Some(h) if h == (kept.news, kept.moves) => "nothing new to draw", Some((_, m)) if kept.moves == m => "only what cards say", Some(_) => "cards came, went, or moved", None => why };
    let touched = std::mem::take(&mut kept.touched);
    // Now and then all of it is counted again without news: a project is dated by the clock, and the laptop's list can be a newer one.
    let under = (kept.moves, shell_ok(map), map.privacy_digest.clone(), kept.looked);
    let got = match was.shown.as_mut().filter(|s| !all && s.under == under).map(|s| s.again(map, kept, &touched)) {
        Some(Some(g)) => g,
        _ => {
            let (tree, sums) = dressed(kept.tree().clone(), map, kept);
            match was.shown.take().filter(|_| !all).and_then(|s| Some((tree.news(&s.tree)?, s.quietly))) {
                Some(((mut cards, drawn), quietly)) => {
                    let mut quietly: HashSet<u32> = if drawn { cards.extend(quietly); HashSet::new() } else { quietly.into_iter().chain(cards.iter().copied()).collect() };
                    quietly.shrink_to_fit();
                    cards.sort_unstable();
                    cards.dedup();
                    let says = if drawn { Grown::Cards(cards.iter().map(|i| crate::tree::Says::of(*i, &tree.nodes[*i as usize])).collect()) } else { Grown::Same };
                    was.shown = Some(Shown { tree, under, sums, quietly });
                    says
                }
                None => { was.shown = Some(Shown { tree: tree.clone(), under, sums, quietly: HashSet::new() }); Grown::Whole(tree) }
            }
        }
    };
    look_for_gone();
    tally(what, began.elapsed());
    got
}

impl Shown {
    /// Counts again only for the cards that did something and the ones above them. None if that isn't sure to be right.
    fn again(&mut self, map: &Map, kept: &crate::regrow::Kept, touched: &[u32]) -> Option<Grown> {
        if touched.is_empty() { return Some(Grown::Same) }
        if !self.under.1 { return None }
        let (raw, t) = (kept.tree(), &mut self.tree);
        let mut all = std::collections::BTreeSet::new();
        for i in touched { let mut i = *i; while i != NONE && all.insert(i) { i = t.nodes.get(i as usize)?.par } }
        // Nothing is changed until all of it is known to fit.
        for i in &all {
            let (n, r) = (&t.nodes[*i as usize], raw.nodes.get(*i as usize)?);
            let kids = n.kids.iter().filter(|k| (**k as usize) < raw.nodes.len()).count();
            if self.sums.laptop.contains(i) || kids != r.kids.len() || (n.key, n.par, n.what, n.full, n.usual, n.hidden) != (r.key, r.par, r.what, r.full, r.usual, r.hidden) || n.hidden && n.name != r.name { return None }
        }
        let was: Vec<_> = all.iter().map(|i| crate::tree::Says::of(*i, &t.nodes[*i as usize])).collect();
        for i in &all {
            let (n, r) = (&mut t.nodes[*i as usize], &raw.nodes[*i as usize]);
            for (state, by) in [(n.state, -1), (r.state, 1)] { self.sums.count(state, r.what, by) }
            (n.words, n.time, n.state, n.since, n.stopped, n.gone) = (r.words.clone(), r.time, r.state, r.since, r.stopped, r.gone);
        }
        for i in all.iter().rev() { t.heat_one(*i as usize) }
        for i in &all { chat_says(t, *i as usize) }
        for i in &all {
            let i = *i as usize;
            let latest = if t.nodes[i].what == What::Project { latest(t, i).max(committed(kept, t.nodes[i].key)) } else { 0 };
            place_says(&mut t.nodes[i], map, latest, &self.sums);
        }
        let (mut cards, mut drawn) = (vec![], false);
        for w in was { let (any, looks) = w.news(&t.nodes[w.i as usize]); drawn |= looks; if any { cards.push(w.i) } }
        if !drawn { self.quietly.extend(cards); return Some(Grown::Same) }
        cards.extend(self.quietly.drain());
        cards.sort_unstable();
        cards.dedup();
        Some(Grown::Cards(cards.iter().map(|i| crate::tree::Says::of(*i, &t.nodes[*i as usize])).collect()))
    }
}
impl Sums {
    fn count(&mut self, s: State, w: What, by: isize) {
        if !w.works() { return }
        match s { State::Working => self.working = self.working.wrapping_add_signed(by), State::Waiting => self.waiting = self.waiting.wrapping_add_signed(by), _ => {} }
    }
}

/// With PC_MAP_TIMING, the log says every 20 s what the new maps were about and what they cost. Counts only, no names.
fn tally(what: &'static str, took: std::time::Duration) {
    type Tally = (Option<std::time::Instant>, BTreeMap<&'static str, (u32, f32)>);
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("PC_MAP_TIMING").is_some());
    thread_local! { static SO_FAR: std::cell::RefCell<Tally> = Default::default() }
    if !*ON { return }
    SO_FAR.with_borrow_mut(|(since, all)| {
        let t = all.entry(what).or_default();
        *t = (t.0 + 1, t.1 + took.as_secs_f32() * 1e3);
        if since.get_or_insert_with(std::time::Instant::now).elapsed().as_secs() < 20 { return }
        crate::save::note(&format!("maps: {}", all.iter().map(|(k, (n, ms))| format!("{k} {n} times, {ms:.0} ms")).collect::<Vec<_>>().join("; ")));
        (*since, *all) = (None, BTreeMap::new());
    })
}

/// The whole tree from the start, before anything is counted.
pub(crate) fn whole(map: &Map, now: i64, was: &HashMap<u64, u32>) -> Tree {
    let mut kids: HashMap<&str, Vec<&Thing>> = HashMap::new();
    for t in &map.things { if let Some(p) = &t.parent { kids.entry(p).or_default().push(t) } }
    let mut g = Grow { tree: Tree::default(), map, kids, now, was, front: HashSet::new(), open: HashSet::new(), keep: None };
    g.mark();
    let Some(pc) = map.things.iter().find(|t| t.kind == "pc") else { return g.tree };
    let top = g.put(NONE, pc, Kind::Pc, 250.);
    g.tree.nodes[0].usual = true;
    // The names on the approved drawing.
    for (id, name, hue) in [("projects", "Building", 215.), ("tools", "For every chat", 310.), ("life", "Life", 65.), ("notes", "Notes", 200.), ("archives", "Finished", 120.), ("programs", "Apps", 330.), ("laptop", "Laptop", 180.), ("unlinked", "Not linked yet", 20.)] {
        let Some(t) = map.things.iter().find(|t| t.id == id) else { continue };
        if id != "projects" && id != "unlinked" && g.kids.get(id).is_none_or(|items| items.is_empty())
            && !(id == "laptop" && crate::save::folder().join("laptop.json").is_file()) { continue }
        let a = g.put(top, t, Kind::Area, hue);
        g.tree.nodes[a as usize].name = name.into();
        g.tree.nodes[a as usize].usual = id != "unlinked";
        let all = g.kids.remove(id).unwrap_or_default();
        let (mut homes, mut rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|t| matches!(t.kind, "project" | "catalog_project"));
        // A matching title alone cannot absorb a separately identified source folder.
        let named: HashMap<String, &Thing> = homes.iter().filter(|t| t.kind == "project").map(|&t| (t.name.to_lowercase(), t)).collect();
        homes.retain(|t| {
            if t.kind == "project" { return true }
            if let Some(p) = named.get(&t.name.to_lowercase()) {
                if let Some(root) = text(t, "folder")
                    && let (Some(source), Some(other)) = (map.paths.get(root), map.paths.get(&p.id))
                    && !source.eq_ignore_ascii_case(other) { return true }
                g.kids.entry(&p.id).or_default().push(t);
                return false
            }
            if t.name.starts_with('_') { rest.push(t); return false }
            true
        });
        g.sort(&mut homes);
        // A folder that belongs to a project is that project's, not a second card.
        let owned: HashSet<&str> = homes.iter().filter_map(|t| text(t, "folder")).collect();
        // The ones with something going on stand. The rest are in one list, and by name at the side.
        let live = |g: &Grow, t: &Thing| {
            let own = text(t, "folder").filter(|f| f.starts_with("root:"));
            [Some(t.id.as_str()), own].into_iter().flatten().any(|k| g.kids.get(k).is_some_and(|v| v.iter().any(|t| g.front.contains(t.id.as_str()))))
        };
        let (up, quiet): (Vec<_>, Vec<_>) = homes.into_iter().partition(|t| id != "projects" || live(&g, t));
        let shelf = if quiet.is_empty() { a } else { NONE };
        let mut l = shelf;
        let mut taken = HashSet::new();
        let mut logos: Vec<f32> = vec![];
        for (t, up) in up.into_iter().map(|t| (t, true)).chain(quiet.iter().map(|t| (*t, false))) {
            if !up && l == NONE { l = g.list(a, "quiet", many(quiet.len(), "quiet project", "quiet projects"), hue) }
            let logo = map.paths.get(&format!("logo:{}", t.id));
            // Its logo's own colour. Without one, a colour no other project at work has. Never blue: that means working.
            let own = logo.and_then(|p| crate::pictures::hue(p)).map(|h| {
                // Two logos of nearly the same colour are moved apart, so their branches can be told from each other.
                let mut h = h;
                while up && logos.iter().any(|o: &f32| (h - o).abs() < 18.) { h += 18. }
                if up { logos.push(h) }
                h
            });
            let hue = own.unwrap_or_else(|| {
                let at = key(&t.name.to_lowercase()) as usize;
                let n = (0..HUES.len()).map(|n| (at + n) % HUES.len()).find(|n| !taken.contains(n)).unwrap_or(at % HUES.len());
                if up { taken.insert(n); }
                HUES[n]
            });
            let p = g.put(if up { a } else { l }, t, Kind::Project, hue);
            g.tree.nodes[p as usize].logo = logo.map(|p| Arc::from(p.as_str()));
            let mut v = g.kids.remove(t.id.as_str()).unwrap_or_default();
            let own = text(t, "folder").filter(|f| f.starts_with("root:"));
            if let Some(f) = own { v.extend(g.kids.remove(f).unwrap_or_default()) }
            let front = v.iter().any(|t| g.front.contains(t.id.as_str()));
            // Life's own work stays folded: its names don't show from here anyway.
            g.tree.nodes[p as usize].usual = front && id != "life";
            g.rest(p, v, hue);
        }
        let rest = rest.into_iter().filter(|t| !(t.kind == "folder" && owned.contains(t.id.as_str()))).collect();
        g.rest(a, rest, hue);
    }
    // Whatever hangs from something that isn't on the map is still shown.
    let lost: Vec<&Thing> = g.kids.iter().filter(|(p, _)| **p != "pc").flat_map(|(_, v)| v.iter().copied()).filter(|t| t.kind != "booking").collect();
    if !lost.is_empty() {
        let at = g.tree.find(key("unlinked")).unwrap_or(0);
        let mut lost = lost;
        lost.retain(|t| g.tree.find(key(&t.id)).is_none());
        g.plain_list(at, "lost", "thing with no home", "things with no home", lost, 20.);
    }
    crate::project_links::local(&mut g.tree);
    g.tree
}

/// What's laid over the tree each time: the laptop's part, what's counted, and whether T3 is there.
fn shell_ok(map: &Map) -> bool { map.sources.get("shell").is_some_and(|s| s.status == "ok") }

#[cfg(test)]
pub(crate) fn dress(t: Tree, map: &Map, kept: &crate::regrow::Kept) -> Tree { dressed(t, map, kept).0 }

fn dressed(mut t: Tree, map: &Map, kept: &crate::regrow::Kept) -> (Tree, Sums) {
    // A disconnected feed can still carry its last pending request. Never
    // present a historic request as a current call for help.
    if !shell_ok(map) {
        for n in &mut t.nodes {
            if matches!(n.what, What::Chat | What::Helper | What::Far) && matches!(n.state, State::Waiting | State::Asked | State::Working) {
                n.state = State::Quiet;
                n.say = "Last known activity".into();
                n.since = 0;
            }
        }
    }
    let mut sums = Sums { laptop: crate::laptop::attach(&mut t, map.time), ..Sums::default() };
    crate::project_links::laptop(&mut t);
    t.heat();
    // What the cards near the top say, once everything under them is counted.
    let mut latest: Vec<i64> = t.nodes.iter().map(dates).collect();
    for i in (1..t.nodes.len()).rev() { let p = t.nodes[i].par as usize; latest[p] = latest[p].max(latest[i]) }
    for n in &t.nodes { sums.count(n.state, n.what, 1) }
    for i in 0..t.nodes.len() { chat_says(&mut t, i) }
    for (n, l) in t.nodes.iter_mut().zip(latest) {
        let l = if n.what == What::Project { l.max(committed(kept, n.key)) } else { 0 };
        place_says(n, map, l, &sums);
    }
    (t, sums)
}

/// When it did something, if that dates the project it's in.
fn dates(n: &crate::tree::Node) -> i64 { if matches!(n.what, What::Chat | What::Helper | What::Session | What::Job) { n.time } else { 0 } }
fn latest(t: &Tree, i: usize) -> i64 {
    let (mut at, mut row) = (0, vec![i as u32]);
    while let Some(i) = row.pop() { let n = &t.nodes[i as usize]; at = at.max(dates(n)); row.extend(&n.kids) }
    at
}
/// Work with no chat in the map still leaves a commit behind.
fn committed(kept: &crate::regrow::Kept, k: u64) -> i64 { kept.project(k).and_then(|t| t.fact("head")?.value.get("at")?.as_i64()).unwrap_or(0) }

/// What a chat has going on under it.
fn chat_says(t: &mut Tree, i: usize) {
    if !matches!(t.nodes[i].what, What::Chat | What::Helper | What::Session) || t.nodes[i].kids.is_empty() || t.nodes[i].state == State::Waiting { return }
    let (mut at_work, mut done, mut stopped, mut jobs, mut files, mut pics, mut row) = (0, 0, 0, 0, 0, 0, t.nodes[i].kids.clone());
    while let Some(k) = row.pop() {
        let n = &t.nodes[k as usize];
        match n.what { What::List => row.extend(&n.kids), What::Helper | What::Far if n.state == State::Working => at_work += 1, What::Helper | What::Far if n.stopped => stopped += 1, What::Helper | What::Far => done += 1, What::Job if n.state == State::Working => jobs += 1, What::File if !n.gone => files += 1, What::Picture if !n.gone => pics += 1, _ => {} }
    }
    let mut more = vec![];
    if jobs > 0 { more.push(format!("{} running", many(jobs, "job", "jobs"))) }
    if at_work > 0 { more.push(format!("{} at work", many(at_work, "helper", "helpers"))) }
    if done > 0 { more.push(if at_work > 0 { format!("{done} done") } else { format!("{} done", many(done, "helper", "helpers")) }) }
    if stopped > 0 { more.push(format!("{stopped} stopped early")) }
    if more.is_empty() {
        if pics > 0 { more.push(many(pics, "picture", "pictures")) }
        if files > 0 { more.push(many(files, "file", "files")) }
    }
    if more.is_empty() { return }
    let more = more.join(", ");
    let n = &mut t.nodes[i];
    n.say = if n.say.is_empty() || n.say == "Waiting for its helpers" && at_work > 0 { more } else { format!("{}. {more}", n.say) };
}

fn place_says(n: &mut crate::tree::Node, map: &Map, latest: i64, sums: &Sums) {
    let kids = n.kids.len();
    match n.what {
        What::Pc if !shell_ok(map) => n.say = "Live chat status unavailable".into(),
        What::Pc => n.say = match (sums.waiting, sums.working) { (0, 0) => "Nothing is running".into(), (0, w) => format!("{w} working"), (q, w) => format!("{q} waiting on you, {w} working") },
        What::Area => n.say = if n.id.as_ref() == "laptop" { if n.say.is_empty() { "No laptop snapshot yet".into() } else { n.say.clone() } } else if kids == 0 { "Nothing here".into() } else { match n.chats { 0 if n.id.as_ref() == "programs" => many(n.inside as usize, "app", "apps"), 0 => many(n.inside as usize, "file", "files"), c => many(c as usize, "chat", "chats") } },
        What::Project => (n.time, n.when) = (latest, ago(latest, map.time)),
        What::Folder if n.say.is_empty() => n.say = if kids == 0 { String::new() } else { many(n.inside as usize, "file", "files") },
        _ => {}
    }
}

pub fn trust(map: &Map) -> Trust {
    let s = |k: &str| map.sources.get(k);
    let shell = s("shell");
    let live = shell.is_some_and(|s| s.status == "ok");
    let label = |k: &str| match k { "library" => "the search index", "jobs" => "the job queue", "finds" => "finds", "codex" => "Codex chats", "claude" => "Claude Code chats", "folders" => "folders", _ => "" };
    let mut old: Vec<String> = map.sources.iter().filter(|(k, s)| s.status == "unknown" || s.status == "stale" && matches!(k.as_str(), "jobs" | "codex" | "claude")).map(|(k, _)| label(k.split(':').next().unwrap_or(k)).to_owned()).filter(|l| !l.is_empty()).collect();
    old.sort();
    old.dedup();
    let no_records = s("t3").is_none_or(|r| r.status == "unknown");
    let no_privacy = s("t3").and_then(|r| r.reason.as_deref()).is_some_and(|r| r.starts_with("Private topic settings"));
    let keep_saved = no_records && !no_privacy && crate::save::still_verified();
    let outside_held = no_records && s("native").is_some_and(|r| r.status == "unknown");
    let local_only = s("t3").is_some_and(|r| r.status == "absent") && !live;
    Trust { local_only, schedule: None, under: 0, live, no_privacy, no_records, outside_held, keep_saved, why: shell.and_then(|s| s.reason.clone()).unwrap_or_default(), heard: shell.map_or(map.time, |s| if live { s.checked } else { s.time }), old }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The thread that looks for missing files crashes. A file that goes missing later is still found.
    #[test]
    fn a_crash_while_looking_for_missing_files_does_not_end_it() {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let until = |what: &str, done: &dyn Fn() -> bool| while !done() {
            assert!(std::time::Instant::now() < end, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        gone("C:/no such folder/made to crash here", now());
        until("it never crashed", &|| { look_for_gone(); DISK.lock().unwrap().after > 0 });
        assert!(DISK.lock().unwrap().after > now() + 50, "it doesn't wait");
        DISK.lock().unwrap().after = 0;
        until("it never looked again", &|| { let is = gone("C:/no such folder/letter.md", now()); look_for_gone(); is });
    }
    #[test]
    fn changing_file_answers_never_change_a_comparison() {
        let mut files: Vec<usize> = (0..4096).collect();
        let mut calls = vec![0; files.len()];
        available_first(&mut files, |&i| {
            // Each answer flips immediately after it has been read.
            calls[i] += 1;
            (i + calls[i]) % 2 == 0
        });
        assert!(calls.iter().all(|&n| n == 1));
        assert!(files.into_iter().eq((0..4096).step_by(2).chain((1..4096).step_by(2))));
    }

    #[test]
    fn a_folder_s_list_says_what_the_disk_says() {
        let d = std::env::temp_dir().join(format!("pc-map-listed-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Inner")).unwrap();
        for f in ["One.txt", "Größe.md", "Inner/two.rs"] { std::fs::write(d.join(f), "x").unwrap() }
        let mut seen = Listed::default();
        for f in ["One.txt", "one.TXT", "größe.md", "Inner", "Inner/two.rs", "Inner/three.rs", "gone.txt", "No such folder/a.txt", "Inner/../One.txt"] { assert_eq!(seen.has(&d.join(f)), d.join(f).exists(), "{f}") }
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn times_are_the_same_as_windows_says() {
        use chrono::TimeZone;
        // Every 5 hours and a bit for two years, over four clock changes.
        for t in (1_735_000_000..1_798_493_000).step_by(18_433) { assert_eq!(local(t), chrono::Local.timestamp_opt(t, 0).single().map(|d| d.naive_local())) }
    }
    #[test]
    fn a_chat_with_no_name_is_called_by_when_it_started() {
        let now = 1_798_493_000; // 28 December 2026
        assert_eq!(started("projects 2026-10-28 19:05", now).unwrap(), "28 Oct, 19:05");
        assert_eq!(started("Codex 2025-02-03 08:00", now).unwrap(), "3 Feb 2025, 08:00");
        assert_eq!(started("Fix the feed", now), None);
        assert_eq!(started("é2026", now), None);
    }
    #[test]
    fn anything_in_life_is_private_however_it_is_written() {
        let home = std::env::var("USERPROFILE").unwrap();
        for p in ["\\Life\\a.md", "/life/x/b.md", "\\LIFE"] { assert!(private(&format!("{home}{p}")), "{p}") }
        assert!(private(&format!("C:\\elsewhere\\a.md\n{home}\\Life\\a.md")));
        assert!(private(&format!("\\\\?\\{home}\\Life\\a.md")));
        for p in ["\\Lifetime\\a.md", "\\Projects\\Life\\a.md"] { assert!(!private(&format!("{home}{p}")), "{p}") }
    }
    #[test]
    fn stopped_helpers_are_not_called_finished() {
        assert_eq!((ended(3, 0), ended(3, 1), ended(2, 2)), ("3 finished".into(), "2 finished, 1 stopped".into(), "2 stopped".into()));
    }
}
