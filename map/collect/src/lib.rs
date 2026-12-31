//! Local metadata sources for Rocker Map. No polling or worker survives a call.
mod folders;
pub use folders::{add_folder, folders, path_filter, private_path, remove_folder};
mod live;
mod records;
mod system;
mod t3;
mod tree;
pub use system::usage;
mod channel;
mod feed;
mod opened;
mod outside;
mod remembered;
mod rocker;
pub use channel::sign_in_once;
pub use feed::{WatchStats, check_now};
#[cfg(test)]
mod tests;

use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Read<T> = Result<T, String>;
const DAY: i64 = 86400;
const HOMES: [&str; 6] = [
    "built in",
    "rule",
    "pipeline",
    "reference",
    "turned down",
    "",
];
const INVALID: &str = "record incomplete or format changed";
const AREAS: [(&str, &str); 7] = [
    ("projects", "Projects"),
    ("life", "Private"),
    ("archives", "Archives"),
    ("tools", "Agent tools"),
    ("notes", "Notes"),
    ("programs", "Programs"),
    ("laptop", "Laptop"),
];

#[derive(Clone, Debug, Serialize)]
pub struct Fact {
    pub key: String,
    pub value: Value,
    pub source: String,
    pub time: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub kind: &'static str,
    pub proof: &'static str,
    pub source: String,
    pub time: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Thing {
    pub proof: &'static str,
    pub id: String,
    pub parent: Option<String>,
    pub kind: &'static str,
    pub name: String,
    pub state: &'static str,
    pub source: String,
    pub time: i64,
    pub facts: Vec<Fact>,
}

impl Thing {
    fn add(&mut self, key: &str, value: impl Into<Value>) {
        self.facts.push(Fact {
            key: key.into(),
            value: value.into(),
            source: self.source.clone(),
            time: self.time,
            reason: None,
        });
    }
    fn unknown(&mut self, key: &str, reason: &str) {
        self.add(key, Value::Null);
        self.facts.last_mut().unwrap().reason = Some(reason.into());
    }
    pub fn fact(&self, key: &str) -> Option<&Fact> {
        self.facts.iter().find(|f| f.key == key)
    }
}

/// How many rows are shared together.
const BLOCK: usize = 128;
type Block = Arc<Vec<Arc<Thing>>>;
/// The rows of a map, in shared blocks. A copy of a map shares them all, and changing a row copies that row and the list
/// of its block. So a copy costs next to nothing, and finding what changed between two maps is comparing addresses.
#[derive(Clone, Debug, Default)]
pub struct Things {
    blocks: Arc<Vec<Block>>,
    len: usize,
}
impl Things {
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Thing> + Clone {
        self.blocks.iter().flat_map(|b| b.iter()).map(|t| &**t)
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn push(&mut self, t: Thing) {
        self.extend([t])
    }
    pub fn remove(&mut self, i: usize) {
        let mut all: Vec<_> = self.blocks.iter().flat_map(|b| b.iter().cloned()).collect();
        all.remove(i);
        *self = Self::from_shared(all);
    }
    pub fn extend(&mut self, more: impl IntoIterator<Item = impl Into<Arc<Thing>>>) {
        let mut all: Vec<_> = self.blocks.iter().flat_map(|b| b.iter().cloned()).collect();
        all.extend(more.into_iter().map(Into::into));
        *self = Self::from_shared(all);
    }
    fn from_shared(all: Vec<Arc<Thing>>) -> Self {
        let len = all.len();
        let mut all = all.into_iter();
        let blocks = (0..len.div_ceil(BLOCK)).map(|_| Arc::new(all.by_ref().take(BLOCK).collect())).collect();
        Self { blocks: Arc::new(blocks), len }
    }
    fn get(&self, i: usize) -> Option<&Thing> {
        (i < self.len).then(|| &self[i])
    }
    fn shared(&self, i: usize) -> &Arc<Thing> {
        &self.blocks[i / BLOCK][i % BLOCK]
    }
    /// More rows at the end. The blocks before them stay as they are.
    fn append(&mut self, rows: Vec<Arc<Thing>>) {
        self.len += rows.len();
        let blocks = Arc::make_mut(&mut self.blocks);
        for t in rows {
            match blocks.last_mut().filter(|b| b.len() < BLOCK) {
                Some(b) => Arc::make_mut(b).push(t),
                None => blocks.push(Arc::new(vec![t])),
            }
        }
    }
    /// Say what a row is now, without copying the one it replaces.
    fn put(&mut self, i: usize, t: Thing) {
        let block = &mut Arc::make_mut(&mut self.blocks)[i / BLOCK];
        Arc::make_mut(block)[i % BLOCK] = Arc::new(t);
    }
    /// Take one row as another map has it.
    fn share(&mut self, i: usize, from: &Self) {
        let row = &from.blocks[i / BLOCK][i % BLOCK];
        if !Arc::ptr_eq(row, &self.blocks[i / BLOCK][i % BLOCK]) {
            Arc::make_mut(&mut Arc::make_mut(&mut self.blocks)[i / BLOCK])[i % BLOCK] = row.clone();
        }
    }
    /// The same rows as `new`, sharing every one that says what it said in `old`. Such a row keeps its old times.
    pub fn since(new: Vec<Thing>, old: &Self) -> Self {
        Self::since_shared(new.into_iter().map(Arc::new).collect(), old)
    }
    fn since_shared(new: Vec<Arc<Thing>>, old: &Self) -> Self {
        let mut places: Option<HashMap<&str, usize>> = None;
        let mut next = 0;
        let all = new.into_iter().map(|t| {
            if next < old.len && Arc::ptr_eq(old.shared(next), &t) {
                next += 1;
                return t;
            }
            // Most rows are where they were, or as far along as the one before.
            let at = if next < old.len && old[next].id == t.id { Some(next) } else {
                places.get_or_insert_with(|| old.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect()).get(t.id.as_str()).copied()
            };
            if let Some(i) = at {
                next = i + 1;
                let was = &old.blocks[i / BLOCK][i % BLOCK];
                if says_the_same(&t, was) && !undated(&t) { return was.clone() }
            }
            t
        }).collect();
        let mut now = Self::from_shared(all);
        if now.len == old.len {
            for (a, b) in Arc::make_mut(&mut now.blocks).iter_mut().zip(old.blocks.iter()) {
                if a.iter().zip(b.iter()).all(|(a, b)| Arc::ptr_eq(a, b)) { *a = b.clone() }
            }
        }
        now
    }
    /// The rows that aren't one and the same in `old`, by place. Rows past its end are among them.
    fn changed(&self, old: &Self) -> Vec<usize> {
        if Arc::ptr_eq(&self.blocks, &old.blocks) {
            return vec![];
        }
        let mut found = vec![];
        for (n, b) in self.blocks.iter().enumerate() {
            let was = old.blocks.get(n);
            if !was.is_some_and(|a| Arc::ptr_eq(a, b)) {
                found.extend((0..b.len()).filter(|i| !was.and_then(|a| a.get(*i)).is_some_and(|a| Arc::ptr_eq(a, &b[*i]))).map(|i| n * BLOCK + i));
            }
        }
        found
    }
}
/// One row as it was and as it is. A new one has no old side, and one that's gone has no new side.
pub type Change = (Option<Arc<Thing>>, Option<Arc<Thing>>);
impl Things {
    /// Every row, to be kept without copying it.
    pub fn shares(&self) -> impl Iterator<Item = &Arc<Thing>> {
        self.blocks.iter().flat_map(|b| b.iter())
    }
    /// What's different since `old`, by ID. Rows that only moved aren't in it.
    pub fn since_then(&self, old: &Self) -> Vec<Change> {
        let (mut was, mut is): (Vec<&Arc<Thing>>, Vec<&Arc<Thing>>) = (vec![], vec![]);
        if Arc::ptr_eq(&self.blocks, &old.blocks) {
            return vec![];
        }
        if self.len == old.len {
            for (a, b) in old.blocks.iter().zip(self.blocks.iter()).filter(|(a, b)| !Arc::ptr_eq(a, b)) {
                for (a, b) in a.iter().zip(b.iter()).filter(|(a, b)| !Arc::ptr_eq(a, b)) {
                    was.push(a);
                    is.push(b);
                }
            }
        } else {
            let (a, b): (Vec<_>, Vec<_>) = (old.shares().collect(), self.shares().collect());
            let first = a.iter().zip(&b).take_while(|(a, b)| Arc::ptr_eq(a, b)).count();
            let last = a[first..].iter().rev().zip(b[first..].iter().rev()).take_while(|(a, b)| Arc::ptr_eq(a, b)).count();
            was.extend(&a[first..a.len() - last]);
            is.extend(&b[first..b.len() - last]);
        }
        let same: HashSet<_> = was.iter().map(|t| Arc::as_ptr(t)).collect();
        let same: HashSet<_> = is.iter().map(|t| Arc::as_ptr(t)).filter(|p| same.contains(p)).collect();
        let mut was: HashMap<&str, &Arc<Thing>> = was.into_iter().filter(|t| !same.contains(&Arc::as_ptr(t))).map(|t| (t.id.as_str(), t)).collect();
        let mut found: Vec<Change> = is.into_iter().filter(|t| !same.contains(&Arc::as_ptr(t))).map(|t| (was.remove(t.id.as_str()).cloned(), Some(t.clone()))).collect();
        found.extend(was.into_values().map(|t| (Some(t.clone()), None)));
        found
    }
}
impl From<Vec<Thing>> for Things {
    fn from(v: Vec<Thing>) -> Self {
        Self::from_shared(v.into_iter().map(Arc::new).collect())
    }
}
impl From<Vec<Arc<Thing>>> for Things {
    fn from(v: Vec<Arc<Thing>>) -> Self {
        Self::from_shared(v)
    }
}
impl std::ops::Index<usize> for Things {
    type Output = Thing;
    fn index(&self, i: usize) -> &Thing {
        &self.blocks[i / BLOCK][i % BLOCK]
    }
}
impl std::ops::IndexMut<usize> for Things {
    fn index_mut(&mut self, i: usize) -> &mut Thing {
        let block = &mut Arc::make_mut(&mut self.blocks)[i / BLOCK];
        Arc::make_mut(&mut Arc::make_mut(block)[i % BLOCK])
    }
}
type Row = fn(&Arc<Thing>) -> &Thing;
type Rows<'a> = std::iter::Map<std::iter::FlatMap<std::slice::Iter<'a, Block>, std::slice::Iter<'a, Arc<Thing>>, fn(&'a Block) -> std::slice::Iter<'a, Arc<Thing>>>, Row>;
impl<'a> IntoIterator for &'a Things {
    type Item = &'a Thing;
    type IntoIter = Rows<'a>;
    fn into_iter(self) -> Rows<'a> {
        let rows: fn(&'a Block) -> std::slice::Iter<'a, Arc<Thing>> = |b| b.iter();
        let row: Row = |t| t;
        self.blocks.iter().flat_map(rows).map(row)
    }
}
impl Serialize for Things {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter())
    }
}

/// Where things are on this PC, a layer for each record that says so. A later layer says it over an earlier one. A record
/// that wasn't read again keeps its layer, so nothing is copied and what changed is found by address.
#[derive(Clone, Debug, Default)]
pub struct Paths(Vec<Arc<HashMap<String, String>>>);
impl Paths {
    pub fn get(&self, id: &str) -> Option<&String> {
        self.0.iter().rev().find_map(|p| p.get(id))
    }
    pub fn contains_key(&self, id: &str) -> bool {
        self.get(id).is_some()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter().flat_map(|p| p.iter())
    }
    /// Only the layers that `other` doesn't have.
    pub fn without(&self, other: &Self) -> Self {
        Self(self.0.iter().filter(|p| !other.0.iter().any(|o| Arc::ptr_eq(o, p))).cloned().collect())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl From<HashMap<String, String>> for Paths {
    fn from(all: HashMap<String, String>) -> Self {
        Self(vec![all.into()])
    }
}

/// A changed file is dated by its row's own time. Everywhere else a row's time is only when it was read.
fn dated(t: &Thing) -> i64 {
    if matches!(t.kind, "change" | "picture") { t.time } else { 0 }
}
/// Work whose record doesn't say when it last did something. It counts as up to date for as long as it's read.
fn undated(t: &Thing) -> bool {
    matches!(t.kind, "job" | "booking" | "chat" | "helper" | "archived_chat" | "remote_chat") && t.fact("updated").is_none()
}
/// Whether two rows say the same, whenever each was read.
pub fn says_the_same(a: &Thing, b: &Thing) -> bool {
    (a.state, a.kind, a.proof, &a.source, &a.name, &a.parent, &a.id, dated(a)) == (b.state, b.kind, b.proof, &b.source, &b.name, &b.parent, &b.id, dated(b))
        && a.facts.len() == b.facts.len()
        && a.facts.iter().zip(&b.facts).all(|(a, b)| (&a.key, &a.value, &a.source, &a.reason) == (&b.key, &b.value, &b.source, &b.reason))
}

#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub record: String,
    pub time: i64,
    pub checked: i64,
    pub ttl: i64,
    pub status: &'static str,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Map {
    pub version: u32,
    pub time: i64,
    pub sources: BTreeMap<String, Source>,
    pub things: Things,
    #[serde(serialize_with = "plainly")]
    pub links: Arc<Vec<Link>>,
    pub counts: BTreeMap<String, Option<usize>>,
    pub homes: BTreeMap<String, Option<usize>>,
    /// Where a thing is on this PC, so it can be opened. Never saved with the map. A second line is where to look
    /// if the first is gone.
    #[serde(skip)]
    pub paths: Paths,
    /// Only for deciding whether an in-flight map still belongs to the current settings.
    #[serde(skip)]
    pub privacy_digest: Option<String>,
}

fn plainly<S: serde::Serializer>(v: &Arc<Vec<Link>>, s: S) -> Result<S::Ok, S::Error> {
    v.as_slice().serialize(s)
}

#[derive(Default)]
struct Batch {
    id: String,
    time: i64,
    things: Vec<Arc<Thing>>,
    facts: Vec<(String, Fact)>,
    members: HashMap<String, HashSet<String>>,
    links: Vec<Link>,
    report_paths: HashMap<u64, String>,
    origins: Vec<(String, u64)>,
    cursor: i64,
    /// The last record of each of T3's tables that is read on from, as it was then.
    ends: Vec<Option<String>>,
    /// Each project's folder, by its ID, as it was then. A deleted project's too, since its chats still follow it.
    homes: BTreeMap<String, String>,
    changes: i64,
    wrote: i64,
    /// The edits T3 hasn't finished, so it can still add a file to them.
    unfinished: std::collections::BTreeSet<i64>,
    /// The chats that are hidden because a file they named can't be placed yet, for as long as that is so.
    guessed: std::collections::BTreeSet<String>,
    /// The checkpoints that weren't ready. T3 fills in one of those where it stands.
    waiting: std::collections::BTreeSet<i64>,
    agents: BTreeMap<i64, t3::Agent>,
    generation: u64,
    machine: String,
    native: HashMap<String, String>,
    workspaces: HashMap<String, Vec<String>>,
    private_chats: HashSet<String>,
    remembered: Option<remembered::Remembered>,
    /// The exact settings used for these T3 rows. Never part of the serialized map.
    policy: Option<String>,
    session_versions: HashMap<String, String>,
    helpers: HashMap<String, outside::Helpers>,
    chat_rows: BTreeMap<String, Vec<Option<String>>>,
    metadata_cursors: [i64; 3],
    run_versions: HashMap<String, u64>,
    session_times: HashMap<String, u64>,
    gone: BTreeMap<String, Vec<Option<String>>>,
    reader: Option<rocker::Reader>,
    paths: Arc<HashMap<String, String>>,
}
impl Batch {
    fn path(&mut self, id: String, path: String) {
        Arc::make_mut(&mut self.paths).insert(id, path);
    }
    /// One number for everything here that ends up on the map, whenever it was read.
    fn print(&self) -> u64 {
        fn one(v: impl Hash) -> u64 {
            let mut h = DefaultHasher::new();
            v.hash(&mut h);
            h.finish()
        }
        // The order of a hash map is a matter of chance, so its entries are added up instead.
        fn any<T: Hash>(all: impl Iterator<Item = T>) -> u64 {
            all.fold(0, |sum, v| sum.wrapping_add(one(v)))
        }
        fn fact(f: &Fact, h: &mut DefaultHasher) {
            (&f.key, &f.value, &f.source, &f.reason).hash(h)
        }
        let mut h = DefaultHasher::new();
        for t in &self.things {
            (t.state, t.kind, t.proof, &t.source, &t.name, &t.parent, &t.id, dated(t), t.facts.len()).hash(&mut h);
            for f in &t.facts { fact(f, &mut h) }
        }
        for (id, f) in &self.facts {
            id.hash(&mut h);
            fact(f, &mut h);
        }
        for l in &self.links {
            (&l.from, &l.to, l.kind, l.proof, &l.source, if l.kind == "messaged" { l.time } else { 0 }).hash(&mut h)
        }
        (&self.origins, &self.machine, any(self.report_paths.iter()), any(self.native.iter()), any(self.workspaces.iter()), any(self.private_chats.iter()), any(self.paths.iter())).hash(&mut h);
        h.finish()
    }
    fn at(id: &str, time: i64) -> Self {
        Self {
            id: id.into(),
            time,
            ..Default::default()
        }
    }
    fn thing(
        &mut self,
        id: impl Into<String>,
        parent: &str,
        kind: &'static str,
        name: &str,
        state: &'static str,
    ) -> &mut Thing {
        self.things.push(Arc::new(Thing {
            proof: match kind {
                "folder" => "directory entry",
                "find" => "finds.json project",
                "report" => "library.db files.path",
                "program" => "state.json monthly_apps",
                "tool" => "registry.json tools",
                "knowledge" => "KNOWLEDGE.md kind",
                "job" | "booking" => "ws jobs project",
                "helper" => "T3 lineage.parentThreadId",
                "chat" => "T3 project_id",
                "project" => "T3 workspace_root",
                "download" => "verified.json",
                _ => "PLAN.md",
            },
            id: id.into(),
            parent: (!parent.is_empty()).then(|| parent.into()),
            kind,
            name: name.into(),
            state,
            source: self.id.clone(),
            time: self.time,
            facts: vec![],
        }));
        Arc::get_mut(self.things.last_mut().unwrap()).unwrap()
    }
    fn fact(&mut self, id: &str, key: &str, value: impl Into<Value>) {
        self.facts.push((
            id.into(),
            Fact {
                key: key.into(),
                value: value.into(),
                source: self.id.clone(),
                time: self.time,
                reason: None,
            },
        ));
    }
    fn unknown(&mut self, id: &str, key: &str, why: &str) {
        self.fact(id, key, Value::Null);
        self.facts.last_mut().unwrap().1.reason = Some(why.into());
    }
}

fn now() -> i64 {
    seconds(SystemTime::now())
}
fn seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn error(err: io::Error) -> String {
    format!("I/O: {:?}", err.kind())
}
fn modified(path: &Path) -> Read<i64> {
    Ok(seconds(
        fs::metadata(path)
            .and_then(|m| m.modified())
            .map_err(error)?,
    ))
}
fn fingerprint(paths: &[PathBuf]) -> Read<u64> {
    let mut hash = DefaultHasher::new();
    for path in paths {
        path.hash(&mut hash);
        match fs::metadata(path) {
            Ok(m) => {
                m.len().hash(&mut hash);
                m.modified().map_err(error)?.hash(&mut hash);
                m.created().ok().hash(&mut hash);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0u8.hash(&mut hash),
            Err(e) => return Err(error(e)),
        }
    }
    Ok(hash.finish())
}
fn file(path: &Path) -> Read<String> {
    if fs::metadata(path).map_err(error)?.len() > 16 * 1024 * 1024 {
        return Err("record over size limit".into());
    }
    let s = fs::read_to_string(path).map_err(error)?;
    Ok(s.trim_start_matches('\u{feff}').to_owned())
}
fn json_file(path: &Path) -> Read<Value> {
    serde_json::from_str(&file(path)?).map_err(|_| INVALID.into())
}

struct Cached {
    signature: u64,
    /// What `data` says, once that's been worked out. Anything that changes `data` clears it.
    print: Option<u64>,
    data: Batch,
    source: Source,
}
/// Apply the same local topic policy to an optional remote snapshot.
pub fn private_topics() -> Option<impl Fn(&str) -> bool> {
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    let policy = t3::policy(&home).ok()?.1;
    Some(move |title: &str| policy.topic(title))
}
/// Counted up whenever what's private under the same settings changes: which titles a rule covers, or which chats and files
/// it reaches. Names saved under another number aren't trusted, so the map asks for them again before it shows them.
pub const RULES: u32 = 4;
/// The settings those topics come from, word for word, if they can be used. A saved map made with others can't be trusted.
pub fn privacy() -> Option<String> {
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    t3::policy(&home).ok().map(|(text, _)| text)
}

/// Half-written copies of `map.json` go. One is left behind when the program writing it is ended, and it can hold a name that's
/// been hidden since. `WouldBlock` if somebody is writing there now.
pub fn leftovers() -> io::Result<()> {
    let Some(home) = std::env::var_os("USERPROFILE") else { return Ok(()) };
    swept(&remembered::folder(Path::new(&home)))
}
fn swept(dir: &Path) -> io::Result<()> {
    if !dir.is_dir() { return Ok(()) }
    let _lock = system::lock(dir)?;
    sweep(&dir.join("map.json"))
}
/// The same for any file here, by whoever holds the folder's lock: then nobody else is writing one.
fn sweep(path: &Path) -> io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Ok(()) };
    let name = name.to_string_lossy();
    let mut done = Ok(());
    for f in fs::read_dir(dir)?.flatten() {
        let file = f.file_name();
        let half = file.to_str().and_then(|f| f.strip_prefix(&*name)?.strip_prefix('.')?.strip_suffix(".part")).is_some_and(|id| id.parse::<u32>().is_ok_and(|n| n != 0 && n.to_string() == id));
        if half && let Err(e) = fs::remove_file(f.path()) && e.kind() != io::ErrorKind::NotFound { done = Err(e) }
    }
    done
}

pub struct Collector {
    home: PathBuf,
    cache: BTreeMap<String, Cached>,
    last: Option<Last>,
    queue: fn(&Path) -> Read<Vec<u8>>,
    start: fn() -> Read<Option<i64>>,
    space: fn(&mut Batch) -> Read<()>,
    ask: feed::Ask,
}
/// The last map, and what's needed to change only its jobs. Those come and go all the time, and the rest hardly does.
struct Last {
    map: Map,
    /// One number for everything the map was made from except the jobs, and one for the jobs.
    prints: (u64, u64),
    /// The rows without the jobs. In the map, the jobs come after them.
    base: Things,
    owners: HashMap<String, Vec<String>>,
    /// Where each of those rows is, by its ID.
    known: HashMap<u64, usize>,
    /// The projects, and the ones that are at work whatever the jobs do.
    projects: Vec<usize>,
    active: HashMap<String, (String, i64)>,
    /// The rows that count as up to date for as long as they're read.
    undated: Vec<usize>,
    moved: Moved,
}
/// A row as its record has it, and as it is once it hangs from its project. There are 40,000 pages, and they hardly change.
type Moved = HashMap<usize, (Arc<Thing>, Arc<Thing>)>;
fn number(id: &str) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}
struct Refresh<'a> {
    old: &'a mut BTreeMap<String, Cached>,
    current: BTreeMap<String, Cached>,
    at: i64,
}

impl Refresh<'_> {
    fn done(mut self) { *self.old = std::mem::take(&mut self.current) }
    fn take(&mut self, keys: &[&str]) -> BTreeMap<String, Cached> {
        keys.iter()
            .filter_map(|k| self.old.remove(*k).map(|v| (k.to_string(), v)))
            .collect()
    }
    // A failed source may retain its last good batch. collect() checks the
    // settings before either shortcut can reuse T3 and again before publishing.
    fn read(
        &mut self,
        key: &str,
        record: &str,
        ttl: i64,
        paths: &[PathBuf],
        reader: impl FnOnce(&mut Batch) -> Read<()>,
    ) {
        let mut old = self.old.remove(key);
        let stamp = fingerprint(paths);
        let sig = stamp.as_ref().copied().unwrap_or_default();
        let clocked = key == "jobs" || key == "t3";
        let current = old.as_ref().is_some_and(|c| {
            c.signature == sig
                && c.source.reason.is_none()
                && (!clocked || self.at - c.source.checked < 10)
                && (!key.starts_with("git:") || self.at - c.source.checked < ttl)
        });
        if stamp.is_ok()
            && current
            && (!paths.is_empty()
                || key == "space" && self.at - old.as_ref().unwrap().source.time < ttl)
        {
            let mut c = old.take().unwrap();
            if ttl == 0 && key != "rocker" {
                c.source.time = self.at;
                c.data.time = self.at;
                for t in &mut c.data.things {
                    Arc::make_mut(t).time = self.at
                }
                for (_, f) in &mut c.data.facts {
                    f.time = self.at
                }
            }
            if !clocked && key != "space" && !key.starts_with("git:") {
                c.source.checked = self.at;
            }
            self.current.insert(key.into(), c);
            return;
        }
        let mut data = Batch::at(key, self.at);
        data.reader = old.as_mut().and_then(|prev| prev.data.reader.take());
        let mut source = Source {
            record: record.into(),
            time: self.at,
            checked: self.at,
            ttl,
            status: "ok",
            reason: None,
        };
        let timer = std::time::Instant::now();
        // If the reader crashes, what the last read found goes back first.
        let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stamp.and_then(|_| reader(&mut data)))).unwrap_or_else(|crash| {
            if let Some(old) = old.take() { self.old.insert(key.into(), old); }
            std::panic::resume_unwind(crash)
        }).and_then(|()| {
            if key == "t3" && data.things.is_empty() {
                return Err("T3 changed".into());
            }
            Ok(())
        });
        match attempt {
            Ok(()) => {
                source.time = data.time;
                if let Some(was) = old.as_ref().filter(|c| c.data.paths == data.paths) {
                    data.paths = was.data.paths.clone();
                }
            }
            Err(why) => {
                source.reason = Some(
                    if key == "t3"
                        && matches!(
                            why.as_str(),
                            INVALID
                                | "SQLite error 1"
                                | "SQLite error 17"
                                | "SQLite error 20"
                                | "unsupported thread ID"
                                | "unsupported T3 project ID"
                        )
                    {
                        "T3 changed".into()
                    } else {
                        why
                    },
                );
                if let Some(prev) = old.filter(|c| {
                    (key.starts_with("git:") || matches!(
                        key,
                        "library" | "jobs" | "t3" | "native" | "codex" | "claude"
                    )) && !matches!(c.source.status, "unknown" | "absent")
                }) {
                    data = prev.data;
                    source.time = prev.source.time;
                    source.status = "stale";
                } else {
                    data = Batch::at(key, self.at);
                    source.status = "unknown";
                }
            }
        }
        if std::env::var_os("PC_MAP_TIMING").is_some()
            && (key == "t3" || timer.elapsed().as_millis() >= if cfg!(test) { 2 } else { 50 })
        {
            eprintln!(
                "{} {:.3} s",
                key.split(':').next().unwrap(),
                timer.elapsed().as_secs_f64()
            );
        }
        self.current.insert(
            key.into(),
            Cached {
                source,
                data,
                signature: sig,
                print: None,
            },
        );
    }

    fn absent(&mut self, key: &str, record: &str) {
        self.old.remove(key);
        self.current.insert(key.into(), Cached {
            signature: 0, print: None, data: Batch::at(key, self.at),
            source: Source { record: record.into(), time: self.at, checked: self.at, ttl: 0,
                status: "absent", reason: None },
        });
    }

    fn record(
        &mut self,
        key: &str,
        label: &str,
        ttl: i64,
        p: &Path,
        reader: impl FnOnce(&mut Batch, &Path) -> Read<()>,
    ) {
        self.read(key, label, ttl, &[p.into()], |b| {
            b.time = modified(p)?;
            reader(b, p)
        })
    }

    fn assemble(mut self, policy: Option<(String, t3::Privacy)>, last: &mut Option<Last>) -> Map {
        let mut sources = BTreeMap::new();
        let mut things = Vec::new();
        let mut print = DefaultHasher::new();
        policy.as_ref().map(|(text, _)| text).hash(&mut print);
        for (id, c) in &mut self.current {
            let says = *c.print.get_or_insert_with(|| c.data.print());
            let old = c.source.ttl > 0 && self.at - c.source.time > c.source.ttl;
            if id != "jobs" {
                (id, says, c.source.status, old, &c.source.reason).hash(&mut print);
            }
        }
        // The first jobs, or the first after none could be read, count differently. So does work that's no longer sure.
        let jobs = &self.current["jobs"];
        let sure = jobs.source.status == "ok" && self.at - jobs.source.time <= jobs.source.ttl;
        let mut of_jobs = DefaultHasher::new();
        (jobs.print, jobs.source.status, sure, &jobs.source.reason).hash(&mut of_jobs);
        let prints = (print.finish(), of_jobs.finish());
        for (id, c) in &self.current {
            let mut s = c.source.clone();
            if s.status == "ok" && s.ttl > 0 && self.at - s.time > s.ttl {
                s.status = "stale";
            }
            sources.insert(id.clone(), s);
        }
        if cfg!(test) && std::env::var_os("PC_MAP_TIMING").is_some() { eprintln!("assembling, all of it {}", last.as_ref().is_none_or(|l| l.prints.0 != prints.0)) }
        // Made from the same things, it's the same map. Only when each was checked is new.
        if let Some(l) = last.as_mut().filter(|l| l.prints.0 == prints.0) {
            let mut map = if l.prints == prints {
                Map { sources, time: self.at, ..l.map.clone() }
            } else {
                l.with_jobs(&self.current, sources, self.at, sure)
            };
            let jobs = l.base.len()..map.things.len();
            let old: Vec<_> = l.undated.iter().copied().chain(jobs).map(|i| (i, &map.things[i])).filter(|(_, t)| undated(t)).filter_map(|(i, t)| {
                let read = map.sources.get(&t.source)?.time;
                (read != t.time).then(|| (i, Thing { time: read, ..t.clone() }))
            }).collect();
            for (i, t) in old {
                map.things.put(i, t);
            }
            (l.prints, l.map) = (prints, map.clone());
            *self.old = std::mem::take(&mut self.current);
            return map;
        }
        for (id, c) in &self.current {
            if !matches!(id.as_str(), "codex" | "claude" | "jobs") {
                things.extend(c.data.things.iter().cloned());
            }
        }
        let mut indices: HashMap<u64, usize> = things.iter().enumerate().map(|(i, t)| (number(&t.id), i)).collect();
        for c in self.current.values() {
            for (id, f) in &c.data.facts {
                if let Some(&i) = indices.get(&number(id)) {
                    Arc::make_mut(&mut things[i]).facts.push(f.clone());
                }
            }
        }
        // Standalone sessions need the catalog_name facts to match their
        // folder even when T3 has no project there.
        let first = things.len();
        let session_paths = outside::attach(&self.current, &mut things, policy.as_ref().map(|(_, p)| p));
        indices.extend(things.iter().enumerate().skip(first).map(|(i, t)| (number(&t.id), i)));
        let mut moved = last.as_mut().map(|l| std::mem::take(&mut l.moved)).unwrap_or_default();
        let (links, owners) = tree::connect(&self.current, &mut things, &mut indices, &mut moved);
        let active = tree::active(things.iter().map(|t| &**t), |i| &things[i], &indices, &sources);
        let mut counts = BTreeMap::<String, Option<usize>>::new();
        let mut homes = BTreeMap::new();
        let available = |id: &str| sources.get(id).is_some_and(|s| !matches!(s.status, "unknown" | "absent"));
        for h in HOMES {
            homes.insert(h.to_string(), available("finds").then_some(0));
        }
        for (kind, src) in [
            ("project", "t3"),
            ("catalog_project", "catalog"),
            ("find", "finds"),
            ("report", "library"),
            ("job", "jobs"),
            ("booking", "jobs"),
            ("chat", "t3"),
            ("helper", "t3"),
            ("program", "programs"),
            ("tool", "registry"),
            ("download", "individual"),
            ("knowledge", "knowledge"),
        ] {
            counts.insert(kind.into(), available(src).then_some(0));
        }
        let projects = (0..things.len()).filter(|i| matches!(things[*i].kind, "project" | "catalog_project")).collect();
        for t in &things {
            *counts.entry(t.kind.into()).or_default().get_or_insert(0) += 1;
            if let Some(h) = t.fact("home").and_then(|f| f.value.as_str()) {
                if let Some(Some(n)) = homes.get_mut(h) {
                    *n += 1
                }
            }
        }
        for t in &mut things {
            if !matches!(t.kind, "project" | "catalog_project") {
                continue;
            }
            let t = Arc::make_mut(t);
            if let Some(day) = t.fact("paused_on").cloned() {
                t.state = "paused";
                t.facts.push(Fact {
                    key: "state".into(),
                    value: "paused".into(),
                    source: day.source.clone(),
                    time: day.time,
                    reason: None,
                });
            } else if let Some((source, time)) = active.get(&t.id).cloned() {
                t.state = "working now";
                t.facts.push(Fact {
                    key: "state".into(),
                    value: t.state.into(),
                    source,
                    time,
                    reason: None,
                });
            } else {
                t.unknown("state","No confirmed current work or dated decision. Quiet requires 14 days of history.");
            }
            let git = format!(
                "git:{}",
                // Outside Projects the Git read belongs to the project itself.
                t.fact("folder")
                    .and_then(|f| f.value.as_str())
                    .unwrap_or(&t.id)
            );
            for (key, src, why) in [
                ("head", git.as_str(), "No recorded local commit"),
                ("origin_main", git.as_str(), "No local origin/main ref"),
                ("description", "catalog", "No matching description"),
                (
                    "size_gb",
                    "sizes",
                    "Path absent in the last complete snapshot. Folders may have moved.",
                ),
                (
                    "local_pack",
                    "local",
                    "No passed pack manifest matching this project",
                ),
                (
                    "listed_pack",
                    "listed",
                    "No matching verified local pack in the recorded listing",
                ),
                (
                    "downloaded_pack",
                    "download",
                    "No matching fully downloaded pack receipt",
                ),
                ("icon", "t3", "No project icon recorded"),
            ] {
                if t.fact(key).is_none() {
                    let s = sources.get(src).unwrap_or(&sources[&t.source]);
                    t.facts.push(Fact {
                        key: key.into(),
                        source: if sources.contains_key(src) {
                            src.into()
                        } else {
                            t.source.clone()
                        },
                        value: Value::Null,
                        time: s.time,
                        reason: Some(s.reason.clone().unwrap_or_else(|| why.into())),
                    });
                }
            }
        }
        // Provider caches also contain suppressed sessions and helpers. Only
        // forward paths for rows which passed the current privacy checks.
        let paths = Paths(self.current.iter()
            .filter(|(id, _)| !matches!(id.as_str(), "codex" | "claude"))
            .map(|(_, c)| c.data.paths.clone()).chain(std::iter::once(Arc::new(session_paths)))
            .filter(|p| !p.is_empty()).collect());
        let undated = (0..things.len()).filter(|i| undated(&things[*i])).collect();
        let base = match last.as_ref() {
            Some(l) => Things::since_shared(things, &l.base),
            None => things.into(),
        };
        let map = Map {
            paths,
            privacy_digest: policy.map(|(text, _)| records::checksum(text.as_bytes())),
            version: 2,
            links: links.into(),
            time: self.at,
            sources: sources.clone(),
            // The jobs it had, so the ones that say the same are shared.
            things: last.take().map(|l| l.map.things).unwrap_or_default(),
            counts,
            homes,
        };
        let mut l = Last { map, prints, base, owners, known: indices, projects, active, undated, moved };
        l.map = l.with_jobs(&self.current, sources, self.at, sure);
        *self.old = std::mem::take(&mut self.current);
        last.insert(l).map.clone()
    }
}
impl Last {
    /// The same map with the jobs as they are now, and the projects those jobs are for.
    fn with_jobs(&self, parts: &BTreeMap<String, Cached>, sources: BTreeMap<String, Source>, at: i64, sure: bool) -> Map {
        let had: HashMap<&str, usize> = (self.base.len()..self.map.things.len()).map(|i| (self.map.things[i].id.as_str(), i)).collect();
        let mut active: HashMap<&str, (String, i64)> = HashMap::new();
        let mut jobs: Vec<Thing> = parts["jobs"].data.things.iter().map(|t| (**t).clone()).collect();
        for t in &mut jobs {
            tree::place_job(t, &parts["t3"], &self.owners, |id| self.known.contains_key(&number(id)));
        }
        let mut things = self.base.clone();
        let running: HashMap<&str, &Thing> = jobs.iter().filter(|t| sure && t.state == "running").filter_map(|t| Some((t.parent.as_deref()?, t))).collect();
        if !running.is_empty() {
            // Up from each running job's own place to its project.
            let above = |id: &str| self.known.get(&number(id)).map(|i| &self.base[*i]);
            for (parent, job) in &running {
                let mut node = above(parent);
                while let Some(t) = node {
                    if matches!(t.kind, "project" | "catalog_project") {
                        active.insert(&t.id, (job.source.clone(), job.time));
                        break;
                    }
                    node = t.parent.as_deref().and_then(above);
                }
            }
        }
        for &i in &self.projects {
            let t = &self.base[i];
            let Some((source, time)) = active.get(t.id.as_str()).filter(|_| t.state != "paused" && !self.active.contains_key(&t.id)) else { continue };
            let mut t = t.clone();
            t.state = "working now";
            t.facts.retain(|f| f.key != "state");
            t.facts.push(Fact { key: "state".into(), value: t.state.into(), source: source.clone(), time: *time, reason: None });
            // One that a job had at work already is the row it was.
            match self.map.things.get(i).filter(|was| says_the_same(was, &t)) {
                Some(_) => things.share(i, &self.map.things),
                None => things.put(i, t),
            }
        }
        let mut counts = self.map.counts.clone();
        for kind in ["job", "booking"] {
            let n = jobs.iter().filter(|t| t.kind == kind).count();
            counts.insert(kind.into(), (parts["jobs"].source.status != "unknown").then_some(n).or((n > 0).then_some(n)));
        }
        let rows = jobs.into_iter().map(|t| match had.get(t.id.as_str()).map(|i| self.map.things.shared(*i)) {
            Some(was) if says_the_same(&t, was) && t.time == was.time => was.clone(),
            _ => Arc::new(t),
        }).collect();
        things.append(rows);
        let mut map = Map { sources, time: at, counts, things, ..self.map.clone() };
        // What the queue says about the PC itself.
        for (id, f) in &parts["jobs"].data.facts {
            let Some(i) = map.things.iter().take(64).position(|t| t.id == *id) else { continue };
            let mut t = map.things[i].clone();
            t.facts.retain(|was| was.key != f.key);
            t.facts.push(f.clone());
            map.things.put(i, t);
        }
        map
    }
}

/// What a reader that crashed had read, for the next one of the same home. T3's records can be locked just then, and without
/// this every chat would lose its name until they aren't. The settings are compared before any of it is used, as at every read.
static SPARE: std::sync::Mutex<BTreeMap<PathBuf, BTreeMap<String, Cached>>> = std::sync::Mutex::new(BTreeMap::new());
impl Drop for Collector {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut cache = std::mem::take(&mut self.cache);
            // Only what was read. T3's database isn't held open for a reader that may never come.
            for c in cache.values_mut() { c.data.reader = None }
            SPARE.lock().unwrap_or_else(|e| e.into_inner()).insert(self.home.clone(), cache);
        }
    }
}
impl Drop for Refresh<'_> {
    /// A crash halfway through a read: what was read or carried over so far goes back.
    fn drop(&mut self) {
        if !std::thread::panicking() { return }
        for (key, c) in std::mem::take(&mut self.current) {
            self.old.entry(key).or_insert(c);
        }
    }
}
impl Collector {
    /// Goes on from what a crashed reader knew.
    fn resumed(mut self) -> Self {
        if let Some(cache) = SPARE.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.home) {
            self.cache = cache;
            // A peer can panic before outside sessions pass the final policy
            // check. Discard unverified sessions and their links. Independently
            // validated sources still go through the normal policy comparison.
            if ["codex", "claude"].iter().any(|key|
                self.cache.get(*key).is_some_and(|row| row.data.policy.is_none())) {
                for key in ["codex", "claude", "native"] {
                    self.cache.remove(key);
                }
            }
        }
        self
    }
    pub fn local() -> io::Result<Self> {
        let home = std::env::var_os("USERPROFILE").ok_or(io::ErrorKind::NotFound)?;
        Ok(Self {
            home: home.into(),
            cache: BTreeMap::new(),
            last: None,
            queue: system::jobs,
            start: system::start,
            space: system::space,
            ask: feed::window(),
        }
        .resumed())
    }
    pub fn refresh(&mut self) -> io::Result<Map> {
        self.collect(false, false)
    }
    fn collect(&mut self, streaming: bool, allow_partial: bool) -> io::Result<Map> {
        let tools = remembered::folder(&self.home).join("sources");

        let mut r = Refresh {
            old: &mut self.cache,
            current: Default::default(),
            at: now(),
        };
        r.read("map", "Map", 0, &[], |b| {
            b.thing("pc", "", "pc", "This PC", "snapshot");
            b.thing("unlinked", "pc", "group", "Not linked yet", "unknown")
                .unknown("parent_proof", "No unique parent record");
            for (id, name) in AREAS {
                b.thing(
                    id,
                    "pc",
                    "area",
                    name,
                    if id == "laptop" { "unknown" } else { "area" },
                );
            }
            b.unknown("laptop", "state", "Daily copy has no confirmed time yet");
            Ok(())
        });
        // A synchronized shell already knows about current activity. Recheck
        // its SQL tree on membership changes, settings changes and at 45 s.
        // Carry the original source times, never stamp retained rows as new.
        // A timestamp alone can miss a same-size edit or a restored file.
        // Don't pass old rows to the incremental reader or its error fallback either.
        let policy = t3::settings(&self.home);
        let had_rules = r.old.get("t3").is_some_and(|c| c.data.policy.is_some());
        let current = t3::checked_policy(&self.home, had_rules).ok();
        let rules = current.as_ref().map(|(_, p)| p);
        let used = current.as_ref().map(|(text, _)| text);
        // Bind folder and Library results to their own verified settings. A missing
        // T3 database supplies no policy and must not evict unrelated results.
        let changed_policy = used.is_none() || ["projects", "codex", "claude"].iter().any(|k|
            r.old.get(*k).is_some_and(|c| c.data.policy.as_ref() != used))
            || r.old.get("t3").is_some_and(|c| c.data.policy.as_ref() != used
                && !(c.source.status == "unknown" && c.data.policy.is_none() && c.data.things.is_empty()));
        if changed_policy {
            r.old.retain(|k, _| !k.starts_with("folders:"));
        }
        let previous = r.old.get("projects").map(|c| c.data.paths.clone());
        let roots = records::directories(&mut r, &self.home, rules);
        // A failed provider can unwind before the final policy check. Record the
        // policy used for the folders now, so recovery can validate it afresh.
        r.current.get_mut("projects").unwrap().data.policy = used.cloned();
        let changed = previous.as_ref() != Some(&r.current["projects"].data.paths);
        if changed || changed_policy {
            for key in ["t3", "native", "codex", "claude", "finds", "library", "local"] {
                r.old.remove(key);
            }
        }
        // Without a file on a PC that never had one, nothing has changed. One that's gone is asked about at every read.
        let ruled = if current.as_ref().is_some_and(|(text, _)| text.is_empty()) { 0 } else { modified(&policy).unwrap_or(i64::MAX) };
        let recent = |k: &str| r.old.get(k).is_some_and(|c| r.at - c.source.checked < 45 && ruled < c.source.checked);
        let read = r.old.get("t3").is_some_and(|c| c.source.status == "ok");
        let chats = streaming && read && recent("t3");
        // A new title or a new chat is T3's own. The sessions outside it keep their own pace.
        let sessions = (streaming || allow_partial) && read && recent("codex") && recent("claude");
        let mut keep = vec![];
        if chats { keep.push("t3") }
        if sessions { keep.extend(["codex", "claude"]) }
        if chats && sessions { keep.push("native") }
        let prior = r.take(&keep);
        r.current.extend(prior);

        live::gather(
            &mut r,
            &self.home,
            &tools,
            &roots,
            self.queue,
            self.start,
            rules,
            self.space,
        );
        // Other providers can be slow. If the policy changed while they ran,
        // publish the rest of the map without carrying the old names forward.
        let mut policy = t3::checked_policy(&self.home, current.is_some());
        if r.current["t3"].data.policy.as_ref().is_some_and(|used|
            policy.as_ref().is_ok_and(|(now, _)| used != now)) {
            // One immediate retry under the new rules keeps unaffected chats
            // selected. A second change or a failed query must still fail closed.
            r.current.remove("t3");
            live::read_chats(&mut r, &self.home, &roots, self.start);
            policy = t3::policy(&self.home);
        }
        // A retry of T3 cannot validate provider rows gathered under the old policy.
        let final_text = policy.as_ref().ok().map(|(text, _)| text);
        if final_text != used {
            // The selected folders and imports also reflect the old policy.
            // Leave them out until they have been enumerated under the new one.
            for (key, c) in &mut r.current {
                if key.starts_with("folders:") || key.starts_with("git:")
                    || matches!(key.as_str(), "projects" | "finds" | "library" | "jobs" | "catalog") {
                    c.data = Batch::at(key, r.at);
                    c.print = None;
                    c.source.reason = Some("Privacy settings changed. Refreshing.".into());
                    c.source.status = "unknown";
                }
            }
            self.ask.now();
        }
        for key in ["codex", "claude"] {
            let c = r.current.get_mut(key).unwrap();
            if final_text.is_none() || final_text != used {
                c.data = Batch::at(key, r.at);
                c.print = None;
            }
            c.data.policy = if final_text == used { used.cloned() } else { None };
        }
        let chats = r.current.get_mut("t3").unwrap();
        if chats.source.status == "absent" {
            chats.data.policy = final_text.cloned();
        }
        if policy.is_err() || chats.data.policy.as_ref().is_some_and(|used|
            policy.as_ref().is_ok_and(|(now, _)| used != now)) {
            chats.data = Batch::at("t3", r.at);
            chats.print = None;
            chats.source.status = "unknown";
            chats.source.reason = Some(policy.as_ref().err().cloned()
                .unwrap_or_else(|| "Settings changed again. Retrying.".into()));
        }
        // A fresh read made new rows. Share unchanged ones here too, or the cache keeps a
        // second copy after assembly reuses the old map. Running chats date their project.
        if chats.print.is_none() && let Some(last) = &self.last {
            for t in &mut chats.data.things {
                if !matches!(t.kind, "chat" | "helper" | "archived_chat") || t.state == "running" || undated(t) { continue }
                let Some(&i) = last.known.get(&number(&t.id)) else { continue };
                let old = last.base.shared(i);
                if says_the_same(t, old) { *t = old.clone() }
            }
        }
        let t3 = &r.current["t3"].source;
        if !allow_partial && t3.status == "unknown"
            && t3
                .reason
                .as_deref()
                .is_some_and(|s| s.starts_with("Private topic settings"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Private topic settings missing or unreadable. Last map kept.",
            ));
        }
        // Nothing of T3 could be read, and there's nothing older in memory. A map without its chats would replace a good one.
        if !allow_partial && t3.status == "unknown" && self.home.join(".t3/userdata/statev2.sqlite").is_file() && t3.reason.as_deref() != Some("T3 changed") && !r.current["t3"].data.things.iter().any(|t| t.id.starts_with("chat:")) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "T3's chats couldn't be read. Last map kept."));
        }
        if !allow_partial && t3.status == "unknown" && t3.reason.as_deref() == Some("T3 changed") {
            // A new process has no in-memory last good tree. Never replace a
            // previous complete map on disk with an incompatible projection.
            return Err(io::Error::new(io::ErrorKind::InvalidData, "T3 changed"));
        }
        // Missing records on a PC that has used T3 don't establish that a
        // provider session is independent of a private T3 parent.
        let userdata = self.home.join(".t3/userdata");
        let outside_held = t3.status == "unknown" && ["environment-id", "statev2.sqlite"]
            .iter().any(|name| userdata.join(name).try_exists().unwrap_or(true));
        if outside_held {
            let native = &mut r.current.get_mut("native").unwrap().source;
            native.status = "unknown";
            native.reason = Some("T3 chat ownership unavailable".into());
        }
        Ok(r.assemble(policy.ok(), &mut self.last))
    }

    pub fn write(&mut self, path: &Path) -> io::Result<Map> {
        atomic(path, |out| {
            let map = self.refresh()?;
            serde_json::to_writer(out, &map)?;
            Ok(map)
        })
    }
}

fn atomic<T>(
    path: &Path,
    make: impl FnOnce(&mut io::BufWriter<&File>) -> io::Result<T>,
) -> io::Result<T> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let start = std::time::Instant::now();
    let trace = |stage: &str| {
        if cfg!(test) && std::env::var_os("PC_MAP_SAVE_TIMING").is_some() {
            eprintln!("save {stage} at {:.3} ms", start.elapsed().as_secs_f64()*1000.);
        }
    };
    let _lock = system::lock(dir)?;
    trace("lock");
    // One that can't be deleted doesn't stop the new map. It's tried again at the next write.
    let _ = sweep(path);
    let tmp = path.with_extension(format!("json.{}.part", std::process::id()));
    let file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    trace("opened");
    let result = (|| {
        let mut w = io::BufWriter::with_capacity(128 * 1024, &file);
        let map = make(&mut w)?;
        trace("written");
        w.flush()?;
        trace("buffer flushed");
        // Not flushed to the disk itself: that took 2.9 s on a busy PC, and a map lost in a power cut is read again.
        drop(w);
        drop(file);
        trace("closed");
        let swap = fs::rename(&tmp, path);
        trace("renamed");
        swap?;
        Ok(map)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
