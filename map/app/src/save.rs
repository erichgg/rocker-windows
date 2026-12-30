//! What's kept between runs, in this user's own app data and nowhere else: the last tree, so there's something to look
//! at in the first second, and where he left it.

use crate::steer::Place;
use crate::tree::{Kind, State, Tree, What};
use crate::{Camera, Point};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub fn folder() -> PathBuf {
    let p = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Rocker Map");
    let _ = std::fs::create_dir_all(&p);
    p
}

/// The last tree, and the file it was kept in until 29 December 2026.
const MAP: &str = "last.map";
const OLDER: &str = "last.json";

static CLOSED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// Wait only for a write already in progress, never for the reader or its
/// serialization. A reader reaching the write later must not start one.
pub fn over() {
    *CLOSED.lock().unwrap_or_else(|e| e.into_inner()) = true;
}

/// Written beside it first, so a crash never leaves half a file. `valid` is asked last, just before it counts.
fn replace_save(name: &str, bytes: &[u8], valid: impl FnOnce() -> bool) -> bool {
    let closed = CLOSED.lock().unwrap_or_else(|e| e.into_inner());
    if *closed { return false }
    let (p, part) = (folder().join(name), folder().join(format!("{name}.part")));
    if std::fs::write(&part, bytes).is_ok() && valid() && std::fs::rename(&part, p).is_ok() {
        // The older file goes once there's a newer one, or a name hidden since would stay in it.
        if name == MAP { drop_older() }
        return true
    }
    // Only our staging file. A failed promotion leaves the old save intact.
    let _ = std::fs::remove_file(&part);
    false
}

/// Another program can hold the older file open, and then it can't be deleted. It isn't used, but it may name something
/// that's been hidden since, so `tidy` tries again at every read until it's gone.
fn drop_older() {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    match std::fs::remove_file(folder().join(OLDER)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => if !SAID.swap(true, Relaxed) { note(&format!("the older saved map couldn't be deleted, so it's tried again at every read: {e}")) },
        _ => if SAID.swap(false, Relaxed) { note("the older saved map is deleted now") },
    }
}
/// Does this only while this map is open, and closing waits for it. Afterwards the files here belong to the next map.
pub(crate) fn while_open<R>(f: impl FnOnce() -> R) -> Option<R> {
    let closed = CLOSED.lock().unwrap_or_else(|e| e.into_inner());
    (!*closed).then(f)
}

/// Half-written copies, left behind when a program was ended while it wrote. They can hold a name that's been hidden since.
/// Ours are looked for at every read, and `map.json`'s, in a folder that has to be walked, only when `all` says so.
/// `false` if one of those has to be looked for again.
pub(crate) fn leftovers(all: bool) -> bool {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // None of ours is being written meanwhile.
    let Some(mut stuck) = while_open(|| [MAP, OLDER, "left.json", crate::early::FILE].iter().filter_map(|f| {
        let f = format!("{f}.part");
        std::fs::remove_file(folder().join(&f)).err().filter(|e| e.kind() != std::io::ErrorKind::NotFound).map(|e| format!("{f}, {e}"))
    }).collect::<Vec<_>>()) else { return true };
    let mut done = true;
    if all && let Err(e) = collect::leftovers() {
        done = false;
        // One that's being written now isn't left behind.
        if e.kind() != std::io::ErrorKind::WouldBlock { stuck.push(format!("map.json's, {e}")) }
    }
    if stuck.is_empty() { if done { SAID.store(false, Relaxed) } }
    else if !SAID.swap(true, Relaxed) { note(&format!("a half-written file couldn't be deleted, so it's tried again at every read: {}", stuck.join("; "))) }
    done
}

pub(crate) fn tidy() { if folder().join(OLDER).exists() && !outdated() && usable() { drop_older() } }
/// Until `last.map` can be read, the older file may be the only one that knows where everything was.
fn usable() -> bool { std::fs::read(folder().join(MAP)).is_ok_and(|b| unpacked(&b, 0).is_some()) }

pub fn note(s: &str) {
    use std::io::Write;
    let p = folder().join("log.txt");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 1_000_000) { let _ = std::fs::rename(&p, folder().join("log-before.txt")); }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) { let _ = writeln!(f, "{} {s}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S")); }
}

/// Text in the file is pointed at, not copied, until it goes in the tree.
#[derive(Serialize, Deserialize)]
struct Row<S> { i: S, w: What, k: u8, n: S, s: S, t: i64, a: State, c: i64, p: Option<S>, l: Option<S>, h: bool, u: f32, r: u32, o: bool, #[serde(default)] g: bool }
#[derive(Serialize, Deserialize)]
struct Kept<S> { version: u32, time: i64, rows: Vec<Row<S>>, #[serde(default)] privacy: u64 }
/// The rules the names were kept under. Names from a lower number aren't trusted: version 1 could stamp an old laptop
/// title with new settings, and version 2 could hold an outside chat that a rule hides now.
/// `last.map` has no field names in it, only places. So a change to `Row`, or to the order of `What`, `State`, or
/// `KINDS`, needs a new number too, and a `last.map` with another number isn't used at all. Version 3 of `last.map` was
/// only ever written by test builds.
const VERSION: u32 = 4;
/// The last number `last.json` can have: 3 from the build of 29 December 2026 (1ef92e7), and 4 if that one is patched.
const OLDER_VERSION: u32 = 4;
const KINDS: [Kind; 8] = [Kind::Pc, Kind::Area, Kind::Project, Kind::Folder, Kind::Chat, Kind::File, Kind::More, Kind::Mini];

/// What the rest of the file adds up to. JSON shows most damage by itself, but here a changed byte could pass as
/// another name or place, so a file that doesn't add up isn't used.
pub fn sum(b: &[u8]) -> u64 {
    let (all, rest) = b.as_chunks::<8>();
    let mut last = [0; 8];
    last[..rest.len()].copy_from_slice(rest);
    all.iter().chain([&last]).fold(b.len() as u64, |h, c| (h ^ u64::from_le_bytes(*c)).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29))
}
fn sealed<S: Serialize>(k: &Kept<S>) -> Option<Vec<u8>> {
    let mut b = postcard::to_extend(k, vec![0; 8]).ok()?;
    let s = sum(&b[8..]);
    b[..8].copy_from_slice(&s.to_le_bytes());
    Some(b)
}
fn opened(b: &[u8]) -> Option<Kept<&str>> {
    let (s, b) = b.split_first_chunk()?;
    if u64::from_le_bytes(*s) != sum(b) { return None }
    postcard::from_bytes(b).ok().filter(|k: &Kept<&str>| k.version == VERSION)
}

/// Which privacy settings are in force, and which rules they're read by, as one number, or 0 when they can't be read. The
/// saved map and the opening picture are both kept under it. Until 29 December 2026 it was the settings alone, so every
/// save from before then is one made by other rules.
pub fn privacy() -> u64 { stamp(collect::privacy()) }
fn stamp(text: Option<String>) -> u64 { text.map_or(0, |s| stamped(collect::RULES, &s)) }
pub(crate) fn stamped(rules: u32, text: &str) -> u64 { crate::tree::key(&format!("{rules}\n{text}")).max(1) }
pub fn verified() -> u64 { VERIFIED.load(Relaxed) }

/// Check the rules used to build the source map again after growing the tree.
pub fn checked(map: &collect::Map) -> Option<u64> {
    let text = collect::privacy();
    map.matches_rules(text.as_deref()).then(|| stamp(text))
}

/// When to keep the map: once a minute, and at once when something it was kept with by name has been hidden since, or
/// when the privacy settings are other than the ones it was kept under.
/// `owes` is a save that couldn't be written: a name hidden since may still be in the old one, so it's tried at every read.
/// `seen` is the settings at the last look, and `read` the ones T3's list was last read under.
pub struct Keeper { checked_save: Option<u64>, at: Option<Instant>, named: HashSet<u64>, under: u64, seen: u64, read: u64, pub(crate) owes: bool }
impl Keeper {
    pub fn new() -> Keeper { Keeper { checked_save: None, at: None, named: HashSet::new(), under: 0, seen: privacy(), read: 0, owes: false } }
    /// If the database stays locked we can't replace the map with a fresh
    /// one. Strip obsolete names from the old layout under a known policy.
    /// Missing settings alone mustn't destroy a still-usable verified save.
    pub fn unavailable(&mut self) {
        tidy();
        let current = privacy();
        if current != 0 && self.checked_save != Some(current) { self.strip(current, false) }
    }
    /// This map didn't get through, so no newer save takes a name it hides out of the last one. If one is in there, every
    /// chat's name goes from it. `off` is whether one went from the window: before the first save here, only that tells.
    /// A save that couldn't be read or written is tried again with the next.
    pub fn hide(&mut self, things: &collect::Things, off: bool) {
        let had = |t: &collect::Thing| t.name.starts_with("Private ") && self.named.contains(&crate::tree::key(&t.id));
        if self.owes || off && self.at.is_none() || !self.named.is_empty() && things.iter().any(had) { self.strip(privacy(), true) }
    }
    fn strip(&mut self, current: u64, all: bool) {
        let Some(old) = counts() else {
            // Another program can hold it, and it may have the name.
            if all { self.owes = [MAP, OLDER].iter().any(|f| folder().join(f).exists()) }
            return
        };
        let Some((tree, time, verified)) = kept(&old, current).or_else(spare) else { return };
        if all || !verified {
            let Some(blank) = packed(&tree, time, 0) else { return };
            // Never scrub over a newer save. A partial map can only remove
            // names from the exact old layout it inspected.
            self.owes = !replace_save(MAP, &blank, || privacy() == current && counts().is_some_and(|now| now == old));
            if self.owes { return }
            VERIFIED.store(0, Relaxed);
            self.at = None;
            self.named = HashSet::new();
        }
        self.checked_save = Some(current);
    }
    /// `sure` is whether T3's own list was read this time, and so with the settings that are there now.
    pub fn see(&mut self, t: &Tree, time: i64, sure: bool, under: u64) {
        tidy();
        if under == 0 || privacy() != under { return }
        if let Some(b) = self.due(t, time, sure, under, Instant::now()) {
            self.checked_save = None;
            self.owes = !replace_save(MAP, &b, || privacy() == under);
            if self.owes { self.at = None }
        }
    }
    fn due(&mut self, t: &Tree, time: i64, sure: bool, privacy: u64, now: Instant) -> Option<Vec<u8>> {
        if privacy == 0 { return None }
        // Settings that changed since the last look may have changed after the names were read.
        let same = std::mem::replace(&mut self.seen, privacy) == privacy;
        if sure { self.read = if same { privacy } else { 0 } }
        let under = if self.read == privacy { privacy } else { 0 };
        let minute = self.at.is_none_or(|a| now - a > Duration::from_secs(60));
        if !minute && under == self.under && !t.nodes.iter().any(|n| n.hidden && self.named.contains(&n.key)) { return None }
        let bytes = packed(t, time, under)?;
        let named = t.nodes.iter().filter(|n| !n.hidden).map(|n| n.key).collect();
        (self.at, self.under, self.named) = (Some(now), under, named);
        Some(bytes)
    }
}

pub(crate) fn packed(t: &Tree, time: i64, privacy: u64) -> Option<Vec<u8>> {
    let mut veiled = Vec::with_capacity(t.nodes.len());
    let rows = t.nodes.iter().map(|n| {
        let mut r = Row { i: &*n.id, w: n.what, k: KINDS.iter().position(|k| *k == n.full).unwrap() as u8, n: n.name.as_str(), s: n.say.as_str(), t: n.time, a: n.state, c: n.since, p: n.path.as_deref(), l: n.logo.as_deref(), h: n.hidden, u: n.hue, r: n.par, o: n.usual, g: n.gone };
        let hide = r.h || privacy == 0 && from_chat(r.w) || veiled.get(r.r as usize) == Some(&true);
        veiled.push(hide);
        if hide { r.conceal() }
        r
    }).collect();
    sealed(&Kept { version: VERSION, time, rows, privacy })
}

fn saved_text(what: What, state: State, text: String) -> String {
    match what {
        What::Pc => "Saved map".into(),
        What::Chat | What::Helper | What::Far | What::Session | What::Job
            if matches!(state, State::Waiting | State::Asked | State::Working) => "Last known activity".into(),
        _ => text,
    }
}

#[test]
fn installed_window_keeps_its_camera_and_defaults_to_everything() {
    let l: Left = serde_json::from_str(r#"{"cam":[10,15,0.5],"near":null,"over":{},"picked":7,"window":null,"all":false}"#).unwrap();
    let p = l.place();
    assert!(!p.moving && !p.light && !p.laptop && !p.happening);
    assert_eq!((p.cam.zoom(), p.picked), (0.5, Some(7)));
    assert_eq!(p.panel, None);
    let b = serde_json::to_vec(&Left { panel: Some(3), moving: true, laptop: true, happening: true, light: true, ..l }).unwrap();
    let p = serde_json::from_slice::<Left>(&b).unwrap().place();
    assert!(p.moving && p.laptop && p.happening && p.light);
    assert_eq!(p.panel, Some(3));
}

#[test]
fn saved_map_has_no_pending_request_or_running_count() {
    assert_eq!(saved_text(What::Pc, State::Quiet, "1 waiting on you, 1 working".into()), "Saved map");
    assert_eq!(saved_text(What::Chat, State::Waiting, "Wants to run a command, since 10:00".into()), "Last known activity");
    assert_eq!(saved_text(What::Page, State::Quiet, "Report".into()), "Report");
}

/// The last tree and when it was read. States are left out: what was running then may not be now.
pub fn last() -> Option<(Tree, i64)> {
    let now = privacy();
    let (t, at, sure) = counts().and_then(|c| kept(&c, now)).or_else(spare)?;
    VERIFIED.store(if sure { now } else { 0 }, Relaxed);
    NAMES.store(match (sure, now) { (true, _) => 0, (_, 0) => 2, _ => 1 }, Relaxed);
    Some((t, at))
}

/// Whichever file counts, and whether it's the older one.
fn counts() -> Option<(bool, Vec<u8>)> {
    let old = outdated();
    let b = std::fs::read(folder().join(if old { OLDER } else { MAP })).ok()?;
    crate::pc::step("map file");
    Some((old, b))
}
fn kept((old, b): &(bool, Vec<u8>), privacy: u64) -> Option<(Tree, i64, bool)> { if *old { older(b) } else { unpacked(b, privacy) } }

/// When the file that counts can't be used, the other one still knows where everything was. What it calls the chats may
/// have been hidden since, whatever it was kept under, so none of them are named.
fn spare() -> Option<(Tree, i64, bool)> {
    let old = !outdated();
    kept(&(old, std::fs::read(folder().join(if old { OLDER } else { MAP })).ok()?), 0)
}

/// Whether an earlier version of the map, which keeps `last.json`, ran after `last.map` was kept. Then `last.map` may
/// name something that's been hidden since, so it isn't used, and neither is a picture made from it. With the same time
/// on both, or one that can't be read, nobody can say which came last, so that counts as well.
pub fn outdated() -> bool {
    let when = |name| std::fs::metadata(folder().join(name)).and_then(|m| m.modified());
    came_last(when(OLDER), when(MAP))
}
fn came_last(older: std::io::Result<std::time::SystemTime>, map: std::io::Result<std::time::SystemTime>) -> bool {
    match older { Ok(o) => !map.is_ok_and(|m| o < m), Err(e) => e.kind() != std::io::ErrorKind::NotFound }
}

#[test]
fn an_older_file_nobody_can_date_counts() {
    use std::io::ErrorKind::{NotFound, PermissionDenied};
    let (was, is) = (std::time::UNIX_EPOCH, std::time::SystemTime::now());
    assert!(!came_last(Ok(was), Ok(is)) && came_last(Ok(is), Ok(is)) && came_last(Ok(is), Ok(was)));
    assert!(!came_last(Err(NotFound.into()), Ok(is)) && !came_last(Err(NotFound.into()), Err(NotFound.into())));
    assert!(came_last(Err(PermissionDenied.into()), Ok(is)) && came_last(Ok(was), Err(PermissionDenied.into())) && came_last(Ok(was), Err(NotFound.into())));
}

/// A saved map with nothing but this PC on it.
#[cfg(test)]
pub(crate) fn a_small_one() -> Vec<u8> {
    let mut t = Tree::default();
    t.add(crate::tree::NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
    packed(&t, 1, 0).unwrap()
}

/// What the saved map's chats are called: 0 for their names, and otherwise only what they are, 1 until the first live
/// read, or 2 for as long as the privacy settings can't be read.
static NAMES: AtomicU8 = AtomicU8::new(0);
static VERIFIED: AtomicU64 = AtomicU64::new(0);

/// While waiting for T3, an earlier picture is safe only under its original settings.
pub fn still_verified() -> bool {
    let verified = VERIFIED.load(Relaxed);
    verified != 0 && privacy() == verified
}

pub fn names_held() -> u8 { NAMES.load(Relaxed) }

/// Under other privacy settings than the ones it was kept with, nobody can say which chats are private now, or what
/// they opened. So chats and what came from them are only called what they are, until the first live read names them.
fn unpacked(b: &[u8], privacy: u64) -> Option<(Tree, i64, bool)> {
    placed(opened(b)?, privacy)
}
/// `last.json`, which the map kept until 29 December 2026. It's only used for where everything was, and never for a chat's
/// name: it was kept by other rules, and it can count only because nobody can say which file is newer.
fn older(b: &[u8]) -> Option<(Tree, i64, bool)> {
    placed(serde_json::from_slice::<Kept<String>>(b).ok().filter(|k| (1..=OLDER_VERSION).contains(&k.version))?, 0)
}
fn placed<S: Into<String> + AsRef<str>>(k: Kept<S>, privacy: u64) -> Option<(Tree, i64, bool)> {
    crate::pc::step("parsed");
    let (sure, at) = (privacy != 0 && k.privacy == privacy, k.time);
    Some((grown(k, sure)?, at, sure))
}

/// Files and pictures are only ever on the map because a chat changed or made them.
pub fn from_chat(w: What) -> bool { matches!(w, What::Chat | What::Helper | What::Session | What::Far | What::Job | What::File | What::Picture) }

/// Places and sizes don't depend on names, so nothing moves when they come.
fn grown<S: Into<String> + AsRef<str>>(k: Kept<S>, named: bool) -> Option<Tree> {
    if k.rows.is_empty() { return None }
    let mut veiled: Vec<bool> = Vec::with_capacity(k.rows.len());
    let mut held = Vec::new();
    let mut t = Tree::default();
    let now = crate::load::now();
    for mut r in k.rows {
        if r.r != crate::tree::NONE && r.r as usize >= t.nodes.len() { return None }
        let veil = r.h || !named && from_chat(r.w) || veiled.get(r.r as usize) == Some(&true);
        veiled.push(veil);
        // A changed policy temporarily withholds every chat. Keep only the
        // space occupied by the saved rows. Already-private rows stay out.
        if !named { held.push((veil && !r.h).then_some(r.p.is_some())) }
        // A list is only called by how many it holds.
        let plain = veil && r.w != What::List;
        let (name, say) = if plain { (r.w.private().into(), String::new()) } else { (r.n.into(), r.s.into()) };
        if plain { (r.p, r.l, r.h) = (None, None, true) }
        let i = t.add(r.r, r.i.as_ref(), r.w, *KINDS.get(r.k as usize)?, name, r.u);
        let n = &mut t.nodes[i as usize];
        (n.say, n.time, n.hidden, n.usual) = (saved_text(r.w, r.a, say), r.t, r.h, r.o);
        n.gone = r.g;
        if let (true, Some(p)) = (r.g, &r.p) { crate::load::was_gone(p.as_ref()) }
        (n.path, n.logo) = (r.p.map(|p| p.as_ref().into()), r.l.map(|p| p.as_ref().into()));
        n.when = crate::load::ago(r.t, now);
    }
    crate::project_links::local(&mut t);
    crate::project_links::laptop(&mut t);
    if !named { t.reserved = crate::depth::reserve(&t, &held) }
    t.heat();
    Some(t)
}

impl Row<&str> {
    fn conceal(&mut self) {
        (self.n, self.s, self.p, self.l, self.h) = (self.w.private(), "", None, None, true);
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct Left { #[serde(default)] borrowed: Option<bool>, #[serde(default)] panel: Option<i32>, #[serde(default)] sidebar: crate::sidebar::Sidebar, #[serde(default)] compact: bool, #[serde(default)] pair: Option<u64>, #[serde(default)] pub light: bool, #[serde(default)] laptop: bool, #[serde(default)] happening: bool, #[serde(default)] current: Option<u64>, #[serde(default)] moving: bool, cam: (f32, f32, f32), near: Option<(u64, f32, f32)>, over: HashMap<u64, bool>, picked: Option<u64>, pub window: Option<(i32, i32, u32, u32, bool)>,
    #[serde(default)] finding: bool, #[serde(default)] typed: String, #[serde(default)] hit: Option<u64>, #[serde(default)] lent: Vec<u64>, #[serde(default)] peek: Option<u64>, #[serde(default)] all: bool }

pub fn leave(p: &Place, window: Option<(i32, i32, u32, u32, bool)>) {
    let l = Left { borrowed: Some(p.borrowed), panel: p.panel, sidebar: p.sidebar.clone(), compact: p.compact, pair: p.pair, light: p.light, laptop: p.laptop, happening: p.happening, current: p.current, moving: p.moving, cam: (p.cam.origin.x, p.cam.origin.y, p.cam.zoom()), near: p.near.map(|(k, p)| (k, p.x, p.y)), over: (*p.over).clone(), picked: p.picked, window, finding: p.finding, typed: p.typed.clone(), hit: p.hit, lent: p.lent.clone(), peek: p.peek, all: p.all };
    if let Ok(b) = serde_json::to_vec(&l) { let _ = replace_save("left.json", &b, || true); }
}
pub fn left() -> Option<Left> { serde_json::from_slice(&std::fs::read(folder().join("left.json")).ok()?).ok() }
impl Left {
    /// He was only looking: not searching, and nothing was open over the map.
    pub fn plain(&self) -> bool { self.panel.is_none() && !self.finding && self.typed.is_empty() && self.peek.is_none() }
    pub fn place(&self) -> Place {
        let z = if self.cam.2.is_finite() && self.cam.2 > 0. { self.cam.2 } else { 1. };
        Place { borrowed: self.borrowed.unwrap_or(self.picked.is_some() && !self.moving && self.panel.is_none()), panel: self.panel.filter(|&v| matches!(v, 2 | 3)), sidebar: self.sidebar.clone(), compact: self.compact, pair: self.pair, light: self.light, laptop: self.laptop, happening: self.happening, current: self.current, moving: self.moving, cam: Camera::unsnapped(Point::new(self.cam.0, self.cam.1), z), near: self.near.map(|(k, x, y)| (k, Point::new(x, y))), over: Rc::new(self.over.clone()), picked: self.picked, finding: self.finding, typed: self.typed.clone(), hit: self.hit, lent: self.lent.clone(), peek: self.peek, way: self.picked.into_iter().chain(self.pair).collect(), all: self.all }
    }
}

#[test]
fn the_saved_map_comes_back_the_same_from_both_files() {
    use crate::tree::NONE;
    let row = |i: &str, w, r, a, p: Option<&str>, g| Row { i: i.to_string(), w, k: 4, n: format!("name \"{i}\" é"), s: "says\nthis".into(), t: 1_766_000_000, a, c: 5, p: p.map(str::to_owned), l: None, h: false, u: 40., r, o: true, g };
    let k = Kept { version: VERSION, time: 7, privacy: 3, rows: vec![row("pc", What::Pc, NONE, State::Quiet, None, false), row("a", What::Chat, 0, State::Working, Some(r"C:\made\up.md"), false), row("b", What::File, 1, State::Quiet, Some(r"C:\made\gone.md"), true)] };
    let b = sealed(&k).unwrap();
    let j = serde_json::to_vec(&Kept { version: OLDER_VERSION, ..opened(&b).unwrap() }).unwrap();
    let (x, at, _) = unpacked(&b, 0).unwrap();
    let (y, _, _) = older(&j).unwrap();
    let all = |t: &Tree| t.nodes.iter().map(|n| format!("{} {} {} {} {} {:?} {:?} {} {} {} {}", n.id, n.key, n.name, n.say, n.time, n.path, n.logo, n.gone, n.usual, n.par, n.when)).collect::<Vec<_>>();
    assert_eq!((all(&x), at), (all(&y), 7));
    assert_eq!(unpacked(&b, 3).unwrap().0.nodes[1].path.as_deref(), Some(r"C:\made\up.md"));
    // Part of a file, a file with any one bit changed, or one from another version is never shown as a map.
    for n in 0..b.len() { assert!(unpacked(&b[..n], 3).is_none(), "cut at {n}") }
    for i in 0..b.len() * 8 { let mut c = b.clone(); c[i / 8] ^= 1 << (i % 8); assert!(unpacked(&c, 3).is_none(), "bit {i}") }
    assert!(unpacked(&sealed(&Kept { version: VERSION + 1, ..k }).unwrap(), 3).is_none());
}

/// A chat about a private topic is hidden within a minute of the last time the map was kept, and the map is closed and
/// opened again. Its name, and the file it changed, must not be in the file, on the map, or in search.
#[test]
fn a_hidden_chat_does_not_come_back_by_name() {
    let made_up = |hidden: bool| {
        let mut t = Tree::default();
        let pc = t.add(crate::tree::NONE, "pc", What::Pc, Kind::Pc, "This PC".into(), 250.);
        let p = t.add(pc, "garden", What::Project, Kind::Project, "Garden".into(), 40.);
        let c = t.add(p, "chat:demo:a", What::Chat, Kind::Chat, if hidden { "Private chat" } else { "Rose diary" }.into(), 40.);
        t.nodes[c as usize].hidden = hidden;
        if !hidden {
            let f = t.add(c, "change:1", What::File, Kind::File, "rose-notes.md".into(), 40.);
            (t.nodes[f as usize].path, t.nodes[f as usize].say) = (Some(r"C:\made\up\rose-notes.md".into()), "Changed for the rose diary".into());
        }
        t.add(p, "chat:demo:b", What::Chat, Kind::Chat, "Mend the fence".into(), 40.);
        t
    };
    // Everything the cards, the side, the path line, the closer look, the menu, and search have to go on.
    let said = |t: &Tree| t.nodes.iter().map(|n| format!("{}|{}|{:?}|{:?}|{:?}", n.name, n.say, n.path, n.logo, crate::open::acts(n).iter().map(|a| a.label(n).to_string()).collect::<Vec<_>>())).collect::<Vec<_>>().join("\n").to_lowercase();
    let found = |t: &Tree, s: &str| crate::find::Finder::new(t).find(s).len();
    let places = |mut t: Tree| { for n in &mut t.nodes { n.open = true } t.layout(); t.nodes.iter().map(|n| format!("{} {:?} {:?}", n.key, n.r, n.kind)).collect::<Vec<_>>() };
    let (start, second) = (Instant::now(), Duration::from_secs(1));
    let mut k = Keeper { checked_save: None, at: None, named: HashSet::new(), under: 0, seen: 7, read: 0, owes: false };
    let first = k.due(&made_up(false), 5, true, 7, start).expect("the first map is kept");
    // Only the flag changes. Neither a delayed rename nor a copy of the
    // child's old path should be needed to tell the two maps apart.
    let mut flags = made_up(false);
    let mut changed = Keeper { checked_save: None, at: None, named: HashSet::new(), under: 0, seen: 7, read: 0, owes: false };
    changed.due(&flags, 5, true, 7, start).unwrap();
    let old_print = crate::window::same(&flags);
    flags.nodes[2].hidden = true;
    assert_ne!(crate::window::same(&flags), old_print);
    let now = changed.due(&flags, 6, true, 7, start + second).expect("privacy alone makes a save due");
    assert!(!String::from_utf8_lossy(&now).to_lowercase().contains("rose"));
    assert_eq!(found(&unpacked(&now, 7).unwrap().0, "rose"), 0);
    assert!(k.due(&made_up(false), 6, true, 7, start + second).is_none(), "nothing new to hide, so it can wait");
    // An ordinary opening has the names.
    let (t, _, sure) = unpacked(&first, 7).unwrap();
    assert!(sure && said(&t).contains("rose diary") && said(&t).contains(r"up\\rose-notes") && found(&t, "rose") == 2);
    let was = places(t);

    // Hidden while the map was open, then closed a moment later.
    let b = k.due(&made_up(true), 7, true, 7, start + second * 2).expect("hiding a chat keeps the map at once");
    assert!(!String::from_utf8_lossy(&b).to_lowercase().contains("rose"));
    let (t, _, sure) = unpacked(&b, 7).unwrap();
    assert!(sure && !said(&t).contains("rose") && said(&t).contains("mend the fence"));
    assert!(t.nodes[2].hidden && t.nodes[2].name == "Private chat", "it's called what it was called before the restart");

    // The settings changed while it was closed or just as it crashed, can't be read, or weren't kept with the map.
    let old = sealed(&Kept { privacy: 0, ..opened(&first).unwrap() }).unwrap();
    for (b, now) in [(&first, 8), (&first, 0), (&old, 7)] {
        let (t, _, sure) = unpacked(b, now).unwrap();
        assert!(!sure && !said(&t).contains("rose") && !said(&t).contains("fence") && found(&t, "rose") == 0, "{}", said(&t));
        assert!(said(&t).contains("garden"), "the rest of the map is still there");
        assert!(t.nodes[2].hidden && t.nodes[2].name == "Private chat" && t.nodes[3].name == "File");
        let summaries = crate::depth::summaries(&t);
        assert!(summaries[2].is_none());
        assert!(summaries[1].as_ref().unwrap().first().is_none());
        assert_eq!(places(t), was, "names coming in must not move anything");
    }

    // New settings while it's open: names read before the change aren't vouched for, and the next read is kept at once.
    let b = k.due(&made_up(true), 8, true, 9, start + second * 3).expect("other settings keep the map at once");
    assert!(!unpacked(&b, 9).unwrap().2);
    let b = k.due(&made_up(true), 9, true, 9, start + second * 4).expect("and so does the first read under them");
    assert!(unpacked(&b, 9).unwrap().2);
    // T3's list couldn't be read. It's still the one from under these settings, but not from under the next ones.
    assert!(k.due(&made_up(true), 10, false, 9, start + second * 5).is_none());
    let b = k.due(&made_up(true), 11, false, 9, start + second * 90).expect("a minute later it's kept");
    let (t, _, sure) = unpacked(&b, 9).unwrap();
    assert!(sure && said(&t).contains("mend the fence"), "with T3 off, the names that were vouched for still show at once");
    let b = k.due(&made_up(false), 12, false, 10, start + second * 91).unwrap();
    assert!(!said(&unpacked(&b, 10).unwrap().0).contains("rose"));
    assert!(!String::from_utf8_lossy(&b).contains("Rose diary"), "unverified names must stay off disk");
    for version in [1, 2, 3, 4] {
        let (old, _, sure) = older(&serde_json::to_vec(&Kept { version, ..opened(&first).unwrap() }).unwrap()).unwrap();
        assert!(!sure && !said(&old).contains("rose diary") && places(old) == was, "unverified v{version} names");
    }
    let three = Kept { version: 3, ..opened(&first).unwrap() };
    assert!(unpacked(&sealed(&three).unwrap(), 7).is_none(), "a test build's save is never used");
}

/// Run in a separate process so the real settings and the other tests' environment never change.
#[test]
fn changed_policy_hides_laptop_on_refresh_and_restart() {
    use std::fs;
    use std::process::Command;
    use std::os::windows::process::CommandExt;
    const HERE: &str = "PC_MAP_LAPTOP_FIXTURE";
    let Some(home) = std::env::var_os(HERE) else {
        let home = std::env::temp_dir().join(format!("pc-map-laptop-test-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "save::changed_policy_hides_laptop_on_refresh_and_restart", "--nocapture"])
            .creation_flags(0x08000000).env(HERE, &home).env("USERPROFILE", &home).env("LOCALAPPDATA", &home).status();
        fs::remove_dir_all(home).unwrap();
        assert!(result.unwrap().success());
        return
    };
    assert_eq!(std::env::var_os("USERPROFILE").as_ref(), Some(&home));
    assert_eq!(std::env::var_os("LOCALAPPDATA").as_ref(), Some(&home));
    let settings = PathBuf::from(home).join("Projects/pc-map/.cache/privacy.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, r#"{"prefixes":[],"keep":[]}"#).unwrap();
    fs::write(folder().join("laptop.json"), r#"{
      "environment":"sample","time":1798502164,"projects":[{"id":"p","title":"Harbor"}],
      "threads":[
        {"threadId":"1","projectId":"p","title":"Laptop plain one","updatedAt":"2026-12-28T10:00:00Z","archived":false},
        {"threadId":"2","projectId":"p","parentThreadId":"1","title":"Cedar helper","updatedAt":"2026-12-28T10:00:00Z","archived":true},
        {"threadId":"3","projectId":"p","title":"Orchard","updatedAt":"2026-12-28T10:00:00Z","archived":false}
      ]}"#).unwrap();
    let read = || {
        let mut t = Tree::default();
        let pc = t.add(crate::tree::NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
        t.add(pc, "laptop", What::Area, Kind::Area, "Laptop".into(), 0.);
        crate::laptop::attach(&mut t, 1798502164);
        t
    };
    let finds = |t: &Tree, s| !crate::find::Finder::new(t).find(s).is_empty();
    let mut keeper = Keeper::new();
    let first = read();
    assert!(finds(&first, "plain") && finds(&first, "cedar"));
    keeper.see(&first, 1, true, privacy());
    fs::write(&settings, r#"{"prefixes":["Laptop"],"keep":[]}"#).unwrap();
    let changed = read();
    keeper.see(&changed, 2, true, privacy());
    keeper.see(&read(), 3, true, privacy());
    // Another program has the file open, so it can't be replaced. It's owed until it is, and then the names are gone.
    fs::write(&settings, r#"{"prefixes":[],"keep":[]}"#).unwrap();
    for time in [4, 5] { keeper.see(&first, time, true, privacy()) }
    fs::write(&settings, r#"{"prefixes":["Laptop"],"keep":[]}"#).unwrap();
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _held = fs::OpenOptions::new().read(true).share_mode(1).open(folder().join(MAP)).unwrap();
        for time in [6, 7] { keeper.see(&changed, time, true, privacy()); assert!(keeper.owes) }
        assert!(String::from_utf8_lossy(&fs::read(folder().join(MAP)).unwrap()).contains("Cedar helper"));
    }
    for time in [8, 9] { keeper.see(&changed, time, true, privacy()); assert!(!keeper.owes) }
    let saved = String::from_utf8_lossy(&fs::read(folder().join("last.map")).unwrap()).into_owned();
    let reopened = last().unwrap().0;
    assert!(!finds(&changed, "plain") && !finds(&changed, "cedar"), "visible after refresh");
    assert!(!saved.contains("Laptop plain one") && !saved.contains("Cedar helper"));
    assert!(!finds(&reopened, "plain") && !finds(&reopened, "cedar"));
    assert!(finds(&reopened, "orchard") && still_verified());
    // The first map he sees, under settings that haven't changed. Kept by other rules, by the ones before they had a number,
    // or by none that's known, everything has its place, and the chats wait for a read. Kept by the same ones, they're named.
    let (b, text) = (fs::read(folder().join("last.map")).unwrap(), fs::read_to_string(&settings).unwrap());
    let keys = |t: &Tree| t.nodes.iter().map(|n| (n.key, n.par, n.what)).collect::<Vec<_>>();
    let json = folder().join("last.json");
    for kept_by in [stamped(collect::RULES + 1, &text), stamped(collect::RULES - 1, &text), crate::tree::key(&text).max(1), 0] {
        for older in [false, true] {
            let made = Kept { privacy: kept_by, ..opened(&b).unwrap() };
            // The older file is the one that counts, with a newer one there too, as after going back a version and on again.
            if older { fs::write(&json, serde_json::to_vec(&Kept { version: OLDER_VERSION, ..made }).unwrap()).unwrap() } else { fs::write(folder().join(MAP), sealed(&made).unwrap()).unwrap() }
            if older { fs::File::options().write(true).open(&json).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap() }
            let first = crate::window::first().0;
            assert!(outdated() == older && !finds(&first, "orchard") && names_held() == 1 && !still_verified());
            assert_eq!(keys(&first), keys(&reopened));
            // T3 can't be read. The names go from the disk as well, and stay away at the next start.
            Keeper::new().unavailable();
            let kept = fs::read(folder().join(MAP)).unwrap();
            assert!(!json.exists() && !String::from_utf8_lossy(&kept).contains("Orchard"));
            assert!(!finds(&crate::window::first().0, "orchard") && names_held() == 1);
            // It's read. The names it says may be shown are there, and from then on at every start.
            let mut k = Keeper::new();
            for time in [5, 6] { k.see(&changed, time, true, privacy()) }
            assert!(finds(&crate::window::first().0, "orchard") && names_held() == 0 && still_verified());
        }
    }
    fs::write(folder().join(MAP), &b).unwrap();
    assert!(finds(&last().unwrap().0, "orchard"));
    // An earlier version of the map ran since and kept its own file. That one is used, without its names.
    assert!(!outdated() && !json.exists());
    fs::write(&json, serde_json::to_vec(&Kept { version: 2, ..opened(&b).unwrap() }).unwrap()).unwrap();
    fs::File::options().write(true).open(&json).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
    assert!(outdated() && !finds(&last().unwrap().0, "orchard") && !still_verified());
    fs::remove_file(json).unwrap();
    assert!(finds(&last().unwrap().0, "orchard") && still_verified());
    fs::write(&settings, r#"{"prefixes":["Orchard"],"keep":[]}"#).unwrap();
    assert!(!still_verified());
    fs::write(&settings, "{").unwrap();
    assert!(!still_verified());
    assert!(!finds(&read(), "orchard"));
    assert!(!finds(&last().unwrap().0, "orchard"));
    keeper.unavailable();
    keeper.see(&changed, 4, true, privacy()); // Settings vanished between collection and save.
    let path = folder().join(MAP);
    let text = || String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
    assert_eq!(text(), saved, "damaged policy alone must not wipe the save");
    fs::write(&settings, r#"{"prefixes":["Laptop"],"keep":[]}"#).unwrap();
    keeper.unavailable();
    assert_eq!(text(), saved, "same settings during a lock");
    fs::write(&settings, r#"{"prefixes":["Orchard"],"keep":[]}"#).unwrap();
    keeper.unavailable();
    let stripped = fs::read(&path).unwrap();
    assert_eq!(opened(&stripped).unwrap().privacy, 0);
    assert!(!text().contains("Orchard"));
    assert!(!folder().join("last.map.part").exists());
    // An unchecked older file that counts is taken over without its names, and goes.
    let older = folder().join(OLDER);
    fs::write(&older, serde_json::to_vec(&Kept { version: 2, privacy: privacy(), ..opened(&b).unwrap() }).unwrap()).unwrap();
    fs::File::options().write(true).open(&older).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
    assert!(outdated() && fs::read_to_string(&older).unwrap().contains("Orchard"));
    Keeper::new().unavailable();
    assert!(!older.exists() && !text().contains("Orchard"));
    assert!(last().is_some() && !still_verified());
    // Another program holds the older file open without letting anyone delete it. The new map counts all the same, and
    // the file goes at the first read after it's let go, though nothing is saved then.
    use std::os::windows::fs::OpenOptionsExt;
    let dated = |p: &PathBuf, t| fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    let named = serde_json::to_vec(&Kept { version: 2, privacy: privacy(), ..opened(&b).unwrap() }).unwrap();
    let fresh = read();
    for offline in [false, true] {
        fs::write(&older, &named).unwrap();
        dated(&older, std::time::SystemTime::now() - Duration::from_secs(5));
        let held = fs::File::options().read(true).share_mode(3).open(&older).unwrap();
        let mut keeper = Keeper::new();
        let look = |k: &mut Keeper, at| if offline { k.unavailable() } else { k.see(&fresh, at, true, privacy()) };
        look(&mut keeper, 5);
        assert!(older.exists() && !outdated() && !text().contains("Orchard"));
        let was = fs::read(&path).unwrap();
        drop(held);
        look(&mut keeper, 6);
        assert!(!older.exists() && fs::read(&path).unwrap() == was);
    }
    // The newer file is damaged. Everything keeps its place from the older one, without a name, whatever that was kept
    // under. It goes once there's a map that can be read, and not before.
    let vouched = serde_json::to_vec(&Kept { version: OLDER_VERSION, privacy: privacy(), ..opened(&b).unwrap() }).unwrap();
    let held = |t: Option<(Tree, i64)>| { let t = t.unwrap().0; keys(&t) == keys(&reopened) && !finds(&t, "orchard") && !still_verified() && names_held() == 1 };
    // One that adds up, but has a card that hangs from itself.
    let adrift = { let mut k = opened(&b).unwrap(); let n = k.rows.len() - 1; k.rows[n].r = n as u32; sealed(&k).unwrap() };
    for offline in [false, true] {
        for damaged in [&b[..b.len() / 2], b"", &adrift] {
            fs::write(&older, &vouched).unwrap();
            dated(&older, std::time::SystemTime::now() - Duration::from_secs(5));
            fs::write(&path, damaged).unwrap();
            tidy();
            assert!(older.exists() && !outdated() && held(last()));
            let mut keeper = Keeper::new();
            if offline { keeper.unavailable(); assert!(held(last())) } else { keeper.see(&fresh, 7, true, privacy()) }
            assert!(!older.exists() && usable() && !text().contains("Orchard"));
        }
    }
    // Nobody can say which came last, and the older one was kept under what's in force now. It may still name what was hidden since.
    fs::write(&path, &b).unwrap();
    fs::write(&older, &vouched).unwrap();
    let same = std::time::SystemTime::now();
    dated(&older, same);
    dated(&path, same);
    assert!(outdated() && held(last()));
    // The other way round too: the earlier version ran last, and left half a file.
    fs::write(&older, &vouched[..vouched.len() / 2]).unwrap();
    fs::write(&path, &b).unwrap();
    dated(&older, std::time::SystemTime::now() + Duration::from_secs(5));
    assert!(outdated() && held(last()));
    // The same time on both: the older file counts, and what it names is checked again.
    fs::write(&older, &named).unwrap();
    let at = std::time::SystemTime::now();
    dated(&older, at);
    dated(&path, at);
    assert!(outdated() && !finds(&last().unwrap().0, "orchard") && !still_verified());
    fs::remove_file(&path).unwrap();
    assert!(outdated());
    fs::remove_file(&older).unwrap();
    assert!(!outdated() && last().is_none());
}
