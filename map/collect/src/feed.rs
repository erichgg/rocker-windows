//! The private SQL tree remains the authority for visibility and relationships.
//! T3's v2 shell supplies activity and changes. No free-form event members are
//! deserialized (in particular latestVisibleMessage, prompts, errors and titles).
use super::*;
use channel::Socket;
use serde::{Deserialize, Deserializer};
use std::io::Read as _;
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
        mpsc,
    },
    time::Instant,
};
const FORMAT: &str = "T3 live feed changed. Using the local database.";
const CLOSED: &str = "T3 disconnected. Using the local database.";
const STALLED: &str = "T3 live feed timed out. Using the local database.";
const SILENT: &str = "T3 stopped answering. Using the local database.";
/// Ask T3 whether it's there this often. Only an unanswered ping starts the timeout.
const ASK_EVERY: Duration = Duration::from_secs(2);
const SILENCE: Duration = Duration::from_secs(4);
/// How often a busy feed looks at the privacy rules while it's gathering.
const RULES: Duration = Duration::from_millis(100);
/// The first change shows at once. The ones right after it are gathered this long, and shown together.
const GATHER: Duration = Duration::from_millis(350);
/// A change that no card shows, such as what kind of work a chat is doing, waits this long at most.
const MINOR: Duration = Duration::from_secs(5);
/// While cut off, try the feed again this often.
const RETRY: Duration = Duration::from_secs(3);
/// Without the feed, the rest of the map is looked at this often while T3's database stays as it was.
const REST: Duration = Duration::from_secs(10);
/// How much of the map one look reads again: what's due, T3's chats as well, or everything, as F5 says it does.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Look { Due, Chats, All }
/// Asks one reader to look again now. Each reader has its own, so none can use up a call meant for another.
#[derive(Clone, Default)]
pub(crate) struct Ask(Arc<AtomicBool>);
impl Ask {
    pub(crate) fn now(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    fn waiting(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}
/// The one the window's reader has. It outlives a reader that failed, so the next one hears a call made in between.
static WINDOW: std::sync::LazyLock<Ask> = std::sync::LazyLock::new(Ask::default);
pub(crate) fn window() -> Ask {
    WINDOW.clone()
}
/// Reads everything again at the next turn, instead of up to ten seconds from now.
pub fn check_now() {
    WINDOW.now();
}
fn clock_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// A missing patch field keeps its old value. An explicit null clears it.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}
#[derive(Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Request {
    kind: String,
    blocking: Option<bool>,
    created_at: String,
}
/// Whether a value changed, without keeping the value. A title is read, hashed, and dropped.
#[derive(Clone, Copy, PartialEq)]
struct Mark(u64);
impl<'de> Deserialize<'de> for Mark {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut hash = DefaultHasher::new();
        Value::deserialize(d)?.to_string().hash(&mut hash);
        Ok(Self(hash.finish()))
    }
}
#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Row {
    title: Option<Mark>,
    project_id: Option<Mark>,
    lineage: Option<Mark>,
    id: Option<String>,
    status: Option<String>,
    updated_at: Option<String>,
    #[serde(default, deserialize_with = "present")]
    active_run_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    latest_run_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pinned_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    settled_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    settled_override: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    activity_run_status: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    activity_run_started_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    latest_run_completed_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pending_runtime_request: Option<Option<Request>>,
}
impl Row {
    fn merge(&mut self, p: Row) {
        macro_rules! apply{($($f:ident),*)=>{$(if p.$f.is_some(){self.$f=p.$f;})*}}
        apply!(
            status,
            updated_at,
            active_run_id,
            latest_run_id,
            pinned_at,
            settled_at,
            settled_override,
            activity_run_status,
            activity_run_started_at,
            latest_run_completed_at,
            pending_runtime_request,
            title,
            project_id,
            lineage
        );
    }
    /// Its name and its place in the tree come from the database, so a change here means reading that again.
    fn placed(&self) -> [Option<Mark>; 3] {
        [self.title, self.project_id, self.lineage]
    }
    fn pending(&self) -> Option<&Request> {
        self.pending_runtime_request
            .as_ref()?
            .as_ref()
            .filter(|r| r.kind != "auth_refresh")
    }
    fn activity(&self) -> &str {
        self.activity_run_status
            .as_ref()
            .and_then(|v| v.as_deref())
            .unwrap_or("inactive")
    }
    fn valid(&self) -> bool {
        self.id.as_deref().is_some_and(live::valid_id)
            && self
                .updated_at
                .as_deref()
                .is_some_and(|s| records::date(s).is_ok())
            && matches!(
                self.status.as_deref(),
                Some(
                    "idle"
                        | "preparing"
                        | "queued"
                        | "starting"
                        | "running"
                        | "waiting"
                        | "completed"
                        | "interrupted"
                        | "cancelled"
                        | "failed"
                        | "rolled_back"
                )
            )
            && matches!(
                self.activity(),
                "preparing" | "starting" | "running" | "waiting" | "inactive"
            )
            && self.pending_runtime_request.is_some()
    }
    fn state(&self, born: Option<i64>) -> &'static str {
        if self.pending().is_some_and(|p| p.blocking == Some(true)) {
            return "waiting on him";
        }
        match self.activity() {
            "running" => {
                if millis(&self.activity_run_started_at)
                    .zip(born)
                    .is_some_and(|(a, b)| a >= b)
                {
                    "running"
                } else {
                    "unknown"
                }
            }
            "preparing" | "starting" | "waiting" => "waiting",
            _ => match self.status.as_deref() {
                Some("completed") => "finished",
                Some("failed") => "failed",
                Some("cancelled") => "cancelled",
                Some("interrupted") => "interrupted",
                Some("queued") => "waiting",
                Some("running" | "preparing" | "waiting" | "starting") => "unknown",
                _ => "idle",
            },
        }
    }
    fn transition_time(&self, state: &str) -> Option<i64> {
        match state {
            "running" => millis(&self.activity_run_started_at),
            "waiting on him" => parse_ms(&self.pending()?.created_at),
            "finished" | "failed" | "cancelled" | "interrupted" => {
                millis(&self.latest_run_completed_at)
            }
            _ => None,
        }
    }
}
fn parse_ms(d: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(d)
        .ok()
        .map(|d| d.timestamp_millis())
}
fn millis(d: &Option<Option<String>>) -> Option<i64> {
    parse_ms(d.as_ref()?.as_ref()?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    schema_version: u32,
    snapshot_sequence: u64,
    event_log_id: Option<String>,
    threads: Vec<Row>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    resolved_repository_identity_roots: Option<serde::de::IgnoredAny>,
    kind: String,
    location: Option<String>,
    thread_id: Option<String>,
    thread: Option<Row>,
    patch: Option<Row>,
    snapshot: Option<Snapshot>,
}
#[derive(Deserialize)]
struct Frame {
    #[serde(rename = "_tag")]
    tag: String,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    values: Option<Vec<Event>>,
}
/// The requests the database holds for one chat. T3's feed names only one per chat, and it can be
/// a newer one that doesn't block, or a sign-in refresh, while an older one still waits.
#[derive(Clone, PartialEq)]
struct Held {
    since: Option<i64>,
    kind: Option<String>,
}
struct Shell {
    held: HashMap<String, Held>,
    rows: HashMap<String, Row>,
    expires: i64,
    born: Option<i64>,
    machine: String,
    /// The chats T3 has said something about since they were last laid over the map. None is all of them.
    touched: Option<HashSet<String>>,
    /// The rows as the database has them. What T3 says is always laid over these, never over what it said before.
    base: Things,
    places: Places,
}
/// Where the rows that T3's feed can change are in the map, so one message doesn't walk every row on the PC.
#[derive(Default)]
struct Places {
    /// How many rows the map had. Another map needs its own places.
    of: usize,
    /// Every T3 chat's row, and whether it's one the feed keeps up to date.
    chats: HashMap<String, (usize, bool)>,
    projects: Vec<usize>,
    /// The project each row hangs from, for every row that can be at work.
    above: HashMap<usize, usize>,
    /// The rows at work now, in the map's own order.
    running: BTreeSet<usize>,
}
impl Places {
    fn of(map: &Map, prefix: &str) -> Self {
        let mut p = Places { of: map.things.len(), ..Default::default() };
        let mut rows = HashMap::new();
        for (i, t) in map.things.iter().enumerate() {
            if matches!(t.kind, "change" | "picture" | "report" | "find") {
                continue;
            }
            rows.insert(t.id.as_str(), (i, t));
            if let Some(id) = t.id.strip_prefix(prefix) {
                p.chats.insert(id.into(), (i, matches!(t.kind, "chat" | "helper")));
            }
            if matches!(t.kind, "project" | "catalog_project") {
                p.projects.push(i);
            }
            if t.state == "running" {
                p.running.insert(i);
            }
        }
        for (i, t) in rows.values() {
            let mut at = t.parent.as_deref();
            while let Some((above, t)) = at.and_then(|id| rows.get(id)) {
                if matches!(t.kind, "project" | "catalog_project") {
                    p.above.insert(*i, *above);
                    break;
                }
                at = t.parent.as_deref();
            }
        }
        p
    }
}
impl Shell {
    fn touch(&mut self, id: &str) {
        if let Some(t) = &mut self.touched {
            t.insert(id.into());
        }
    }
    /// Take a fresh database read, before anything is laid over it. `was` is the map that's laid over the read before.
    /// Rows that read the same keep what T3 said since, so only the others are looked at again.
    fn hold(&mut self, map: &mut Map, was: Option<&Map>) {
        let prefix = format!("chat:{}:", self.machine);
        let old = std::mem::replace(&mut self.base, map.things.clone());
        let news = self.base.changed(&old);
        // Jobs come and go at the end. Anywhere else, a row with another ID means that places have moved.
        let moved = |i: usize| !matches!(self.base[i].kind, "job" | "booking") && old.get(i).is_none_or(|t| t.id != self.base[i].id);
        match was.filter(|_| !news.iter().any(|i| moved(*i))) {
            Some(was) => {
                // Lay what T3 said over the fresh rows again, wherever the row under it still says the same.
                for i in was.things.changed(&old) {
                    let mine = matches!(was.things[i].kind, "project" | "catalog_project") || was.things[i].id.strip_prefix(&prefix).is_some_and(|id| self.rows.contains_key(id));
                    if mine && self.base.get(i).is_some_and(|t| says_the_same(t, &old[i])) {
                        map.things.share(i, &was.things);
                    }
                }
                let mut differ = false;
                for i in news {
                    if old.get(i).is_some_and(|t| says_the_same(t, &self.base[i])) {
                        continue;
                    }
                    differ = true;
                    if let Some(id) = self.base[i].id.strip_prefix(&prefix) {
                        let id = id.to_owned();
                        self.touch(&id);
                    }
                }
                if differ || self.base.len() != old.len() {
                    self.places = Places::of(map, &prefix);
                }
            }
            None => {
                self.places = Places::of(map, &prefix);
                self.touched = None;
            }
        }
        let old = std::mem::take(&mut self.held);
        for (id, (i, _)) in &self.places.chats {
            let t = &self.base[*i];
            let count = |k| t.fact(k).and_then(|f| f.value.as_u64()).unwrap_or(0);
            if count("blocking_requests") > 0 {
                self.held.insert(
                    id.clone(),
                    Held {
                        since: t.fact("waiting_since").and_then(|f| f.value.as_i64()),
                        kind: t
                            .fact("request_kind")
                            .and_then(|f| f.value.as_str())
                            .map(str::to_owned),
                    },
                );
            }
        }
        let differ: Vec<_> = old.keys().chain(self.held.keys()).filter(|id| old.get(*id) != self.held.get(*id)).cloned().collect();
        for id in differ {
            self.touch(&id);
        }
    }
    /// What he has to answer: the kind, and since when. The oldest blocking request wins.
    fn waiting(&self, id: &str, row: &Row) -> Option<(String, Option<i64>)> {
        // T3 names none only when none is open. That clears a held one at once.
        row.pending_runtime_request.as_ref()?.as_ref()?;
        let seen = row
            .pending()
            .filter(|p| p.blocking == Some(true))
            .map(|p| (p.kind.clone(), records::date(&p.created_at).ok()));
        let held = self
            .held
            .get(id)
            .map(|h| (h.kind.clone().unwrap_or_else(|| "request".into()), h.since));
        match (seen, held) {
            (Some(a), Some(b)) if b.1.is_some() && (a.1.is_none() || b.1 <= a.1) => Some(b),
            (Some(a), _) => Some(a),
            (None, b) => b,
        }
    }
    fn state(&self, id: &str, row: &Row) -> &'static str {
        if self.waiting(id, row).is_some() {
            "waiting on him"
        } else {
            row.state(self.born)
        }
    }
    fn replace(&mut self, s: Snapshot) -> Read<()> {
        if s.schema_version != 2 || s.threads.is_empty() || !s.threads.iter().all(Row::valid) {
            return Err(FORMAT.into());
        }
        let n = s.threads.len();
        let rows: HashMap<_, _> = s
            .threads
            .into_iter()
            .map(|t| (t.id.clone().unwrap(), t))
            .collect();
        if rows.len() != n {
            return Err(FORMAT.into());
        }
        self.rows = rows;
        self.touched = None;
        Ok(())
    }
    fn apply(&mut self, events: Vec<Event>) -> Read<Changes> {
        let mut changes = Changes::default();
        for e in events {
            match e.kind.as_str() {
                "snapshot" => {
                    let s = e.snapshot.ok_or(FORMAT)?;
                    // T3 sends an identity-only enrichment snapshot when resuming an
                    // existing cursor. Its empty thread lists must never replace the tree.
                    if s.schema_version == 2
                        && s.threads.is_empty()
                        && e.resolved_repository_identity_roots.is_some()
                    {
                        continue;
                    }
                    self.replace(s)?;
                    changes.rebuild = true;
                }
                "synchronized" => changes.synced = true,
                "cursor" => (),
                "project.updated" | "project.removed" => changes.rebuild = true,
                "thread.removed" => {
                    let id = e.thread_id.ok_or(FORMAT)?;
                    if self.rows.remove(&id).is_some() {
                        changes.rebuild = true;
                    }
                }
                "thread.updated" | "thread.patched" => {
                    if e.location.as_deref() == Some("archive") {
                        if let Some(id) = e.thread_id.or_else(|| e.thread.and_then(|t| t.id)) {
                            if self.rows.remove(&id).is_some() {
                                changes.rebuild = true;
                            }
                        }
                        continue;
                    }
                    if e.location.as_deref() != Some("active") {
                        return Err(FORMAT.into());
                    }
                    let row = if e.kind == "thread.updated" {
                        e.thread.ok_or(FORMAT)?
                    } else {
                        let id = e.thread_id.ok_or(FORMAT)?;
                        let mut row = self.rows.get(&id).ok_or(FORMAT)?.clone();
                        row.merge(e.patch.ok_or(FORMAT)?);
                        row
                    };
                    if !row.valid() {
                        return Err(FORMAT.into());
                    }
                    let id = row.id.as_ref().unwrap().clone();
                    let old = self.rows.get(&id);
                    if old.is_none_or(|prior| {
                        prior.settled_at != row.settled_at
                            || prior.settled_override != row.settled_override
                            || prior.placed() != row.placed()
                            || prior.pending_runtime_request != row.pending_runtime_request
                    }) {
                        changes.rebuild = true
                    }
                    if old.is_some_and(|prior| prior.pinned_at != row.pinned_at) {
                        changes.changed = true
                    }
                    if row.pending_runtime_request == Some(None) {
                        self.held.remove(&id);
                    }
                    let old = self.rows.get(&id);
                    let state = row.state(self.born);
                    changes.soon |= old.is_none_or(|o| {
                        o.state(self.born) != state
                            || o.pending_runtime_request != row.pending_runtime_request
                            || o.pinned_at != row.pinned_at
                    });
                    if old.is_none_or(|o| {
                        o.state(self.born) != state
                            || o.activity() != row.activity()
                            || o.pending_runtime_request != row.pending_runtime_request
                    }) {
                        if let Some(at) = row.transition_time(state) {
                            // Returning from a wait can resume a run that began hours ago.
                            // Only a new timestamp proves a start, finish or new user request.
                            if old.and_then(|prior| prior.transition_time(state)) != Some(at) {
                                changes.times.push((id.clone(), state, at))
                            }
                        }
                        changes.changed = true;
                    }
                    self.touch(&id);
                    self.rows.insert(id, row);
                }
                // T3 says this feed is too far behind to go on. A new one starts from a fresh list.
                "snapshot-required" => return Err(CLOSED.into()),
                // A newer T3 can add kinds this doesn't know. The timed database check still covers them.
                _ => (),
            }
        }
        Ok(changes)
    }
    /// What T3 says now, over what its database said. Only the rows that say something new are replaced.
    fn overlay(&mut self, map: &mut Map) -> Read<usize> {
        let prefix = format!("chat:{}:", self.machine);
        if self.places.of != map.things.len() {
            self.places = Places::of(map, &prefix);
            self.base = map.things.clone();
            self.touched = None;
        }
        let n = self.places.chats.values().filter(|(_, live)| *live).count();
        let matched = self.places.chats.keys().filter(|id| self.rows.contains_key(*id)).count();
        if n == 0 || matched == 0 || matched * 10 < n * 9 {
            return Err(format!(
                "Only {matched} of {n} chats matched T3. Using the local database."
            ));
        }
        let now = now();
        if self.expires <= now {
            return Err("PC map sign-in expired. Using the local database.".into());
        }
        if self.expires - now < 3 * DAY {
            return Err(
                "PC map sign-in ends in less than three days. Using the local database.".into(),
            );
        }
        source(map, None, now);
        let mut touched: Vec<String> = match self.touched.take() {
            Some(some) => some.into_iter().collect(),
            None => self.places.chats.keys().cloned().collect(),
        };
        // If one fails, they're all looked at again.
        while let Some(id) = touched.pop() {
            let Some(&(i, true)) = self.places.chats.get(&id) else {
                continue;
            };
            let Some(row) = self.rows.get(&id) else {
                continue;
            };
            let t = &self.base[i];
            let waiting = self.waiting(&id, row);
            let own_job = t.fact("awaits_own_job").is_some();
            let state = t3::with_own_job(self.state(&id, row), own_job);
            // A completed child may have no run of its own. Its result comes from SQL.
            if state == "idle" && t.fact("status_record").is_some() && t.source == "t3" {
                if t.state == "running" {
                    self.places.running.insert(i);
                } else {
                    self.places.running.remove(&i);
                }
                map.things.share(i, &self.base);
                continue;
            }
            let mut new = t.clone();
            let t = &mut new;
            t.source = "shell".into();
            t.time = now;
            t.state = state;
            t.facts.retain(|f| {
                !matches!(
                    f.key.as_str(),
                    "state"
                        | "activity"
                        | "updated"
                        | "pending_request"
                        | "blocking_request"
                        | "request_type"
                        | "request_kind"
                        | "waiting_since"
                        | "asked_you"
                )
            });
            t.add("activity", row.activity());
            t.add(
                "updated",
                records::date(row.updated_at.as_deref().ok_or(FORMAT)?)?,
            );
            t.add("pending_request", row.pending().is_some());
            t.add(
                "blocking_request",
                waiting.is_some(),
            );
            if let Some((kind, since)) = &waiting {
                t3::request_facts(t, kind, *since);
            }
            // It asked something and carried on. Quieter than "waiting on him", but never hidden.
            if row.pending().is_some_and(|p| p.blocking != Some(true)) {
                t.add("asked_you", true);
            }
            // The shell supplies one summary, not a complete request list.
            // Never retain a contradictory stale count after a patch.
            for (key, yes) in [
                ("open_requests", row.pending().is_some() || waiting.is_some()),
                ("blocking_requests", state == "waiting on him"),
            ] {
                if t.fact(key)
                    .and_then(|f| f.value.as_u64())
                    .is_some_and(|n| (n > 0) != yes)
                {
                    t.facts.retain(|f| f.key != key);
                    if yes {
                        t.unknown(
                            key,
                            "T3 shows a request. The exact count awaits the database check.",
                        );
                    } else {
                        t.add(key, 0);
                    }
                }
            }
            for (key, enabled) in [
                ("pinned", row.pinned_at.as_ref().map(Option::is_some)),
                (
                    "settled",
                    row.settled_at.as_ref().map(|v| {
                        match row.settled_override.as_ref().and_then(|s| s.as_deref()) {
                            Some("active") => false,
                            Some("settled") => true,
                            _ => v.is_some(),
                        }
                    }),
                ),
            ] {
                if let Some(v) = enabled {
                    t.facts.retain(|f| f.key != key);
                    t.add(key, v);
                }
            }
            if state == "unknown" {
                t.unknown("state", "Run could not be tied to the current T3 process")
            }
            if state == "running" {
                self.places.running.insert(i);
            } else {
                self.places.running.remove(&i);
            }
            if !says_the_same(&new, &map.things[i]) {
                map.things.put(i, new);
            }
        }
        self.touched = Some(HashSet::new());
        let mut active = HashMap::new();
        for i in &self.places.running {
            let t = &map.things[*i];
            if let Some(p) = self.places.above.get(i).filter(|_| map.sources[&t.source].status == "ok") {
                let from = (t.source.clone(), t.time);
                // A chat at work says more about a project than a job does, and the jobs come last.
                if t.kind == "job" { active.entry(*p).or_insert(from); } else { active.insert(*p, from); }
            }
        }
        for &i in &self.places.projects {
            if map.things[i].state == "paused" {
                continue;
            }
            let mut new = map.things[i].clone();
            let t = &mut new;
            t.facts.retain(|f| f.key != "state");
            if let Some((s, time)) = active.get(&i) {
                t.state = "working now";
                t.facts.push(Fact {
                    key: "state".into(),
                    value: t.state.into(),
                    source: s.clone(),
                    time: *time,
                    reason: None,
                });
            } else {
                t.state = "unknown";
                t.unknown("state","No confirmed current work or dated decision. Quiet requires 14 days of history.")
            }
            if !says_the_same(&new, &map.things[i]) {
                map.things.put(i, new);
            }
        }
        Ok(matched)
    }
}
#[derive(Default)]
struct Changes {
    synced: bool,
    rebuild: bool,
    changed: bool,
    /// Something a card shows, so it can't wait.
    soon: bool,
    times: Vec<(String, &'static str, i64)>,
}
/// `heard` is when T3 last spoke, which isn't now once it's cut off.
fn source(map: &mut Map, reason: Option<String>, heard: i64) {
    map.time = now();
    let absent = map.sources.get("t3").is_some_and(|s| s.status == "absent");
    map.sources.insert(
        "shell".into(),
        Source {
            record: "T3 shell v2 and subscribeShell".into(),
            time: heard,
            checked: map.time,
            ttl: 30,
            status: if absent { "absent" } else if reason.is_none() { "ok" } else { "unknown" },
            reason: if absent { None } else { reason },
        },
    );
}
fn request(snapshot: &Snapshot) -> Vec<u8> {
    let mut payload = json!({"acceptShellDeltas":true,"requestCompletionMarker":true,"afterSequence":snapshot.snapshot_sequence});
    if let Some(id) = &snapshot.event_log_id {
        payload["eventLogId"] = json!(id)
    }
    serde_json::to_vec(&json!({"_tag":"Request","tag":"orchestration.subscribeShell","id":"1","headers":[],"payload":payload})).unwrap()
}
fn decode(bytes: &[u8]) -> Read<Frame> {
    serde_json::from_slice(bytes).map_err(|_| FORMAT.into())
}
enum Input {
    Chunk(Instant, Vec<Event>),
    Refresh(Instant, u64, Box<Map>),
    Failed(Box<dyn std::any::Any + Send>),
}
fn reader(
    socket: Socket,
    heard: &AtomicI64,
    frames: &AtomicU64,
    tx: &mpsc::SyncSender<Read<Input>>,
) -> Read<()> {
    loop {
        let bytes = socket.receive()?;
        let received = Instant::now();
        heard.store(clock_ms(), Ordering::SeqCst);
        frames.fetch_add(1, Ordering::SeqCst);
        let f = decode(&bytes)?;
        match f.tag.as_str() {
            "Ping" => socket.send(br#"{"_tag":"Pong"}"#)?,
            "Pong" => (),
            "Chunk" if f.request_id.as_deref() == Some("1") => {
                socket.send(br#"{"_tag":"Ack","requestId":"1"}"#)?;
                if tx
                    .send(Ok(Input::Chunk(received, f.values.ok_or(FORMAT)?)))
                    .is_err()
                {
                    return Ok(());
                }
            }
            "Exit" => return Err("T3 ended the read-only feed. Using the local database.".into()),
            _ => return Err(FORMAT.into()),
        }
    }
}

/// Hands maps to a slow reader, such as a save to disk. Only the newest one waits, so a burst of
/// changes never queues up, and the feed never waits for a save.
#[derive(Default)]
struct Desk {
    slot: Mutex<Slot>,
    bell: Condvar,
}
#[derive(Default)]
struct Slot {
    /// The map, and when it was read. One that's tried again later is no newer for it.
    map: Option<(Arc<Map>, Instant)>,
    closed: bool,
    since: Option<Instant>,
    times: Vec<(&'static str, i64)>,
}
#[derive(Default)]
struct Shown {
    refused: usize,
    max_ms: u128,
    observed: BTreeMap<&'static str, Vec<i64>>,
}
struct Closing<'a>(&'a Desk);
impl Drop for Closing<'_> {
    fn drop(&mut self) {
        self.0.slot.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.0.bell.notify_one();
    }
}
impl Desk {
    fn put(&self, map: &Arc<Map>, since: Option<Instant>, times: Vec<(&'static str, i64)>) {
        let mut slot = self.slot.lock().unwrap();
        slot.map = Some((map.clone(), Instant::now()));
        slot.since = slot.since.or(since);
        slot.times.extend(times);
        self.bell.notify_one();
    }
    /// Until closed. A refused save, such as one while another program has the file open, is tried again.
    fn serve(
        &self,
        mut publish: impl FnMut(&Map, Instant) -> io::Result<()>,
    ) -> (io::Result<()>, Shown) {
        let mut shown = Shown::default();
        let mut kept: Option<(Arc<Map>, Instant)> = None;
        let (mut since, mut times) = (None, vec![]);
        let mut last = Ok(());
        let mut pause = Duration::ZERO;
        loop {
            let closed = {
                let mut slot = self.slot.lock().unwrap();
                // A failed window update is expensive. Keep replacing the pending
                // map, but neither fresh traffic nor F5 may shorten the pause.
                if !pause.is_zero() {
                    slot = self.bell.wait_timeout_while(slot, pause, |s| !s.closed).unwrap().0;
                    if slot.closed { return (last, shown) }
                }
                while pause.is_zero() && slot.map.is_none() && !slot.closed {
                    if kept.is_none() {
                        slot = self.bell.wait(slot).unwrap();
                        continue;
                    }
                    let (s, wait) = self
                        .bell
                        .wait_timeout(slot, Duration::from_millis(500))
                        .unwrap();
                    slot = s;
                    if wait.timed_out() {
                        break;
                    }
                }
                if let Some(map) = slot.map.take() {
                    kept = Some(map);
                }
                since = since.or(slot.since.take());
                times.append(&mut slot.times);
                slot.closed
            };
            if let Some((map, read_at)) = kept.take() {
                last = publish(&map, read_at);
                pause = if last.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::Interrupted) {
                    (pause * 2).clamp(Duration::from_secs(1), Duration::from_secs(5))
                } else {
                    Duration::ZERO
                };
                if last.is_ok() {
                    if let Some(at) = since.take() {
                        shown.max_ms = shown.max_ms.max(at.elapsed().as_millis());
                    }
                    for (state, when) in times.drain(..) {
                        shown
                            .observed
                            .entry(state)
                            .or_default()
                            .push(clock_ms() - when);
                    }
                } else {
                    shown.refused += 1;
                    kept = Some((map, read_at));
                }
            }
            if closed {
                return (last, shown);
            }
        }
    }
}
#[derive(Debug, Default)]
pub struct WatchStats {
    pub refreshes: Vec<(u128, u64)>,
    pub max_data_ms: u128,
    pub preexisting: usize,
    pub matched: usize,
    pub chunks: usize,
    pub updates: usize,
    pub max_publish_ms: u128,
    pub observed_ms: BTreeMap<&'static str, Vec<i64>>,
    pub feeds: usize,
    pub refused_saves: usize,
}
/// Open T3's read-only feed. Never on the thread that shows the map: a frozen T3 takes seconds to fail.
fn connect(
    home: &Path,
    start: fn() -> Read<Option<i64>>,
    machine: &str,
) -> Read<(Socket, Shell)> {
    if machine.is_empty() { return Err("T3 is unavailable".into()) }
    let (socket, bytes, expires) = Socket::connect(home)?;
    let s: Snapshot = serde_json::from_slice(&bytes)
        .map_err(|_| "T3 shell snapshot format changed. Using the local database.")?;
    let req = request(&s);
    let mut shell = Shell {
        held: HashMap::new(),
        rows: HashMap::new(),
        expires,
        born: start().unwrap_or_default(),
        machine: machine.into(),
        touched: None,
        base: Things::default(),
        places: Places::default(),
    };
    if std::env::var_os("PC_MAP_TIMING").is_some() {
        eprintln!("GET {} bytes, {} threads", bytes.len(), s.threads.len());
    }
    shell
        .replace(s)
        .map_err(|_| "Incomplete shell snapshot. Using the local database.")?;
    socket.send(&req)?;
    Ok((socket, shell))
}
#[cfg(test)]
thread_local! {
    // Only the thread running the feed. Publication checks the same rules on its own thread.
    pub(super) static SLOW_RULES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Map {
    // A shell update can race a rule change, even without a SQL refresh.
    fn current_rules(&self, home: &Path) -> bool {
        #[cfg(test)]
        if SLOW_RULES.take() { std::thread::sleep(Duration::from_secs(5)) }
        let rules = t3::checked_policy(home, self.privacy_digest.is_some()).ok();
        self.matches_rules(rules.as_ref().map(|(text, _)| text.as_str()))
    }

    pub fn matches_rules(&self, text: Option<&str>) -> bool {
        self.privacy_digest == text.map(|s| records::checksum(s.as_bytes()))
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        atomic(path, |out| {
            serde_json::to_writer(out, self).map_err(io::Error::other)
        })
    }
}
/// Does this at the end, whatever the end is.
struct Last<F: Fn()>(F);
impl<F: Fn()> Drop for Last<F> { fn drop(&mut self) { (self.0)() } }
/// When each whole read began and ended, on the thread that watches.
#[cfg(test)]
thread_local! { pub(crate) static WHOLE: std::cell::RefCell<Vec<(Instant, Instant)>> = const { std::cell::RefCell::new(vec![]) }; }
/// What a test does at each turn of the live part, on its own thread.
#[cfg(test)]
thread_local! { pub(crate) static LIVE: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) }; }
impl Collector {
    /// Run on a worker. Duration zero reads a single synchronized snapshot. `publish` runs on a thread
    /// of its own, always with the newest map. No subscription, timers or servers survive this call.
    pub fn watch(
        &mut self,
        duration: Duration,
        mut publish: impl FnMut(&Map) -> io::Result<()> + Send,
    ) -> io::Result<WatchStats> {
        self.watch_timed(duration, move |map, _| publish(map))
    }
    /// The same, and says when each map was read. A map that's refused comes again with the time it had.
    pub fn watch_timed(
        &mut self,
        duration: Duration,
        mut publish: impl FnMut(&Map, Instant) -> io::Result<()> + Send,
    ) -> io::Result<WatchStats> {
        let desk = Desk::default();
        let home = self.home.clone();
        let ask = self.ask.clone();
        let (begin, stop) = (AtomicBool::new(false), AtomicBool::new(false));
        let back = std::sync::OnceLock::<std::thread::Thread>::new();
        let wake = |flag: &AtomicBool| if !flag.swap(true, Ordering::SeqCst) { if let Some(t) = back.get() { t.unpark() } };
        std::thread::scope(|scope| {
            // A single snapshot has no time for it.
            if !duration.is_zero() {
                let _ = back.set(scope.spawn(|| opened::beside(&home, &begin, &stop, &ask)).thread().clone());
            }
            let shower = std::thread::Builder::new().name("publish map".into()).spawn_scoped(scope, || desk.serve(|map, read_at| {
                wake(&begin);
                // A crash would end this thread, and the map would stand still until the reader ends, a day later. So it's
                // said, and the newest map is tried again after a pause.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if !map.current_rules(&home) {
                        ask.now();
                        return Ok(());
                    }
                    publish(map, read_at)
                })).unwrap_or_else(|_crash| {
                    // Tests make their checks in here, and one that fails has to end the test.
                    #[cfg(test)]
                    if _crash.downcast_ref::<&str>() != Some(&"made to crash here") { std::panic::resume_unwind(_crash) }
                    remembered::say(&home, "Showing a map crashed. The newest one is tried again.");
                    Err(io::ErrorKind::Interrupted.into())
                })
            })).expect("a thread");
            let followed = {
                let _closing = Closing(&desk);
                // However it ends, and if it crashes too, or the scope would wait for the other thread for ever.
                let _stopping = Last(|| wake(&stop));
                self.follow(duration, &desk)
            };
            let (last, shown) = shower
                .join()
                .map_err(|_| io::Error::other("Showing the map failed"))?;
            let mut stats = followed?;
            last?;
            stats.max_publish_ms = shown.max_ms;
            stats.refused_saves = shown.refused;
            stats.observed_ms = shown.observed;
            Ok(stats)
        })
    }

    /// The live feed while T3 answers, the database while it doesn't, and back again by itself.
    fn follow(&mut self, duration: Duration, desk: &Desk) -> io::Result<WatchStats> {
        let mut stats = WatchStats::default();
        let mut map = Arc::new(self.whole()?);
        let mut end = None;
        let mut heard = None;
        let mut rest = None;
        let mut retry = RETRY;
        let mut link = connect(&self.home, self.start, &self.cache["t3"].data.machine);
        loop {
            let why = match link {
                Ok((socket, shell)) => {
                    stats.feeds += 1;
                    let cut = self.live(
                        socket, shell, &mut map, duration, &mut end, &mut heard, desk, &mut stats,
                    )?;
                    let Some((why, stable)) = cut else {
                        return Ok(stats);
                    };
                    if stable { retry = Duration::ZERO }
                    why
                }
                Err(why) => {
                    source(
                        Arc::make_mut(&mut map),
                        Some(why.clone()),
                        heard.unwrap_or_else(now),
                    );
                    desk.put(&map, None, vec![]);
                    why
                }
            };
            let until = *end.get_or_insert_with(|| Instant::now() + duration);
            match self.apart(&mut map, why, heard, until, desk, &mut rest, retry)? {
                Some((back, next)) => {
                    retry = next;
                    link = Ok(back);
                }
                None => return Ok(stats),
            }
        }
    }

    /// Everything from the database, whatever the last read said a moment ago.
    fn whole(&mut self) -> io::Result<Map> {
        #[cfg(test)]
        let _timed = { let began = Instant::now(); Last(move || WHOLE.with_borrow_mut(|w| w.push((began, Instant::now())))) };
        self.again(&["t3"])
    }
    pub(super) fn look(&mut self, much: Look) -> io::Result<Map> {
        match much {
            // The UI needs the partial tree to clear old names
            // even if a chat query failed. File exports stay strict.
            Look::Due => self.collect(true, true),
            Look::Chats => self.whole(),
            Look::All => {
                // The last read's answers are taken again wherever no time has changed. Without them it's all looked up. What's
                // on the map stays in place until then, in case a read fails.
                for (k, c) in &mut self.cache {
                    match k.as_str() {
                        "t3" => c.data.generation = 0,
                        "native" => c.signature = 0,
                        "codex" => c.data.session_versions.clear(),
                        "claude" => c.data.helpers.clear(),
                        _ => {}
                    }
                }
                self.again(&["t3", "codex", "claude"])
            }
        }
    }
    fn again(&mut self, sources: &[&str]) -> io::Result<Map> {
        for k in sources {
            if let Some(c) = self.cache.get_mut(*k) {
                c.source.checked = 0;
            }
        }
        // The window can show other sources while the database is missing
        // or busy. It must not overwrite a complete saved tree with this view.
        self.collect(false, true)
    }

    /// Until the time is up, or why the feed was lost and whether it had
    /// stayed synchronized for two ping intervals. Only then reset backoff.
    #[allow(clippy::too_many_arguments)]
    fn live(
        &mut self,
        socket: Socket,
        mut shell: Shell,
        map: &mut Arc<Map>,
        duration: Duration,
        until: &mut Option<Instant>,
        last_heard: &mut Option<i64>,
        desk: &Desk,
        stats: &mut WatchStats,
    ) -> io::Result<Option<(String, bool)>> {
        if map.sources["t3"].status == "unknown" {
            *map = Arc::new(self.whole()?);
        }
        shell.hold(Arc::make_mut(map), None);
        let connected = clock_ms();
        let mut measured = HashSet::new();
        let close = socket.closer();
        let heard = AtomicI64::new(clock_ms());
        let frames = AtomicU64::new(0);
        let mut failure = None;
        let run = std::thread::scope(|scope| {
            // The listener waits for T3's next word, and this scope for the listener. So it hangs up even after a crash.
            let _hang_up = Last(|| close.stop());
            let (tx, rx) = mpsc::sync_channel(32);
            // A slow queue, index or git process cannot hold up shell delivery.
            // Only one additional collection can be pending.
            let (trigger, checks) = mpsc::sync_channel::<Look>(1);
            let replies = tx.clone();
            let home = self.home.clone();
            let called = self.ask.clone();
            let collector = &mut *self;
            std::thread::Builder::new().name("refresh sources".into()).spawn_scoped(scope, move || {
                let run = || while let Ok(much) = checks.recv() {
                    let start = Instant::now();
                    let checked = usage().map_err(error).and_then(|(_, reads, _)| {
                        channel::verify_session(&collector.home)?;
                        let fresh = collector.look(much);
                        Ok(Input::Refresh(start, reads, Box::new(fresh.map_err(error)?)))
                    });
                    if replies.send(checked).is_err() {
                        break;
                    }
                };
                // Wake the live loop even when there are no further chat events.
                if let Err(err) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
                    let _ = replies.send(Ok(Input::Failed(err)));
                }
            }).expect("a thread");
            let (ear, received) = (&heard, &frames);
            std::thread::Builder::new().name("T3 socket".into()).spawn_scoped(scope, move || {
                if let Err(e) = reader(socket, ear, received, &tx) {
                    let _ = tx.send(Err(e));
                }
            }).expect("a thread");
            let mut synchronized_at = None;
            let mut run = || -> Option<String> {
                let mut synced = false;
                let mut end = Instant::now() + Duration::from_secs(6);
                let mut next = end;
                let mut ask = Instant::now() + ASK_EVERY;
                let mut unanswered = None;
                let mut needs = Look::Due;
                let mut shown = Instant::now() - MINOR;
                let mut due: Option<Instant> = None;
                // A change can wait to be shown. A look at the privacy rules can't.
                let (mut looked, mut look) = (Instant::now(), None::<Instant>);
                let mut since: Option<Instant> = None;
                let mut gathered = vec![];
                loop {
                    #[cfg(test)]
                    LIVE.with(|f| if let Some(f) = f.get() { f() });
                    let wait = next
                        .min(end)
                        .min(ask)
                        .min(due.filter(|_| synced).unwrap_or(end))
                        .min(look.unwrap_or(end))
                        .saturating_duration_since(Instant::now());
                    let mut fresh = None;
                    let (received, change) = match rx.recv_timeout(wait) {
                        Ok(Ok(Input::Failed(err))) => {
                            failure = Some(err);
                            return None;
                        }
                        Ok(Ok(Input::Refresh(at, reads, mut new_map))) => {
                            shell.hold(&mut new_map, Some(map));
                            *map = Arc::from(new_map);
                            fresh = Some(reads);
                            (at, Changes::default())
                        }
                        Ok(Ok(Input::Chunk(at, events))) => {
                            stats.chunks += 1;
                            if std::env::var_os("PC_MAP_TIMING").is_some() && stats.chunks <= 3 {
                                eprintln!(
                                    "{} events, {} updates, {} patches, {} syncs",
                                    events.len(),
                                    events.iter().filter(|e| e.kind == "thread.updated").count(),
                                    events.iter().filter(|e| e.kind == "thread.patched").count(),
                                    events.iter().filter(|e| e.kind == "synchronized").count()
                                );
                            }
                            match shell.apply(events) {
                                Ok(c) => (at, c),
                                Err(e) => return Some(e),
                            }
                        }
                        Ok(Err(e)) => return Some(e),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Some(CLOSED.into()),
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            (Instant::now(), Changes::default())
                        }
                    };
                    if !synced && change.synced {
                        synced = true;
                        synchronized_at = Some(Instant::now());
                        end = *until.get_or_insert_with(|| Instant::now() + duration);
                        next = Instant::now() + Duration::from_secs(10);
                    }
                    if change.rebuild && needs < Look::Chats { needs = Look::Chats }
                    if synced && change.changed {
                        look.get_or_insert(looked + RULES);
                    }
                    let time = Instant::now();
                    if synced && (time >= ask || look.is_some_and(|l| time >= l)) {
                        (looked, look) = (time, None);
                        if !map.current_rules(&home) && needs < Look::Chats { needs = Look::Chats }
                    }
                    // Kept until a look that big is on its way. A smaller one may be waiting already.
                    if synced && called.take() { needs = Look::All }
                    if synced && (needs > Look::Due || Instant::now() >= next) {
                        if trigger.try_send(needs).is_ok() {
                            needs = Look::Due;
                        }
                        next = Instant::now() + Duration::from_secs(10);
                    }
                    if change.changed {
                        let at = shown + if change.soon { GATHER } else { MINOR };
                        due = Some(due.map_or(at, |d| d.min(at)));
                        since.get_or_insert(received);
                        gathered.extend(change.times);
                    }
                    let last = Instant::now() >= end;
                    if synced && (due.is_some_and(|d| last || Instant::now() >= d) || change.synced || fresh.is_some()) {
                        match shell.overlay(Arc::make_mut(map)) {
                            Ok(n) => stats.matched = n,
                            Err(e) => return Some(e),
                        }
                        due = None;
                        shown = Instant::now();
                        let since = since.take();
                        if let Some(at) = since {
                            stats.updates += 1;
                            stats.max_data_ms = stats.max_data_ms.max(at.elapsed().as_millis());
                        }
                        let mut times = vec![];
                        for (id, state, when) in gathered.drain(..) {
                            if when < connected || !measured.insert((id, state, when)) {
                                stats.preexisting += 1;
                            } else {
                                times.push((state, when));
                            }
                        }
                        desk.put(map, since, times);
                        if let Some(before) = fresh {
                            stats.refreshes.push((
                                received.elapsed().as_millis(),
                                usage().map_or(0, |u| u.1.saturating_sub(before)),
                            ));
                        }
                    }
                    if Instant::now() >= end {
                        return (!synced).then(|| STALLED.into());
                    }
                    if Instant::now() >= ask {
                        // A slow rules read can delay our own ping. Count only time after a send.
                        // Sample before sending so even an immediate reply counts on the next check.
                        let seen = frames.load(Ordering::SeqCst);
                        if unanswered.is_some_and(|(n, _)| n != seen) {
                            unanswered = None;
                        }
                        if unanswered.is_some_and(|(_, deadline)| Instant::now() >= deadline) {
                            return Some(SILENT.into());
                        }
                        if let Err(e) = close.send(br#"{"_tag":"Ping"}"#) {
                            return Some(e);
                        }
                        let sent = Instant::now();
                        unanswered.get_or_insert((seen, sent + SILENCE));
                        ask = sent + ASK_EVERY;
                    }
                }
            };
            let cut = run();
            // A slow database worker can outlive the socket. Stop the clock
            // here, before waiting for that worker to finish.
            let stable = synchronized_at.is_some_and(|t| t.elapsed() >= ASK_EVERY * 2);
            let at = heard.load(Ordering::SeqCst) / 1000;
            *last_heard = Some(at);
            if let Some(why) = &cut {
                // Said now, and not after a check that's still running.
                source(Arc::make_mut(map), Some(why.clone()), at);
                desk.put(map, None, vec![]);
            }
            drop(trigger);
            drop(rx);
            close.stop();
            cut.map(|why| (why, stable))
        });
        // Close the socket and join both workers before the reader retries.
        if let Some(err) = failure { std::panic::resume_unwind(err) }
        Ok(run)
    }

    /// Withdraw unverified names without polling the database, queue or
    /// other providers. Reuse the normal partial-map and outside-chat rules.
    fn withheld(&mut self) -> Map {
        let at = now();
        let policy = t3::policy(&self.home);
        let mut current = std::mem::take(&mut self.cache);
        for (k, c) in &mut current {
            if matches!(k.as_str(), "codex" | "claude" | "jobs" | "projects" | "library" | "finds" | "catalog")
                || k.starts_with("git:") || k.starts_with("folders:") {
                c.data = Batch::at(k, at);
                c.print = None;
                c.source.reason = Some("Privacy settings changed. Refreshing.".into());
                c.source.status = "unknown";
            }
        }
        let chats = current.get_mut("t3").unwrap();
        chats.data = Batch::at("t3", at);
        chats.print = None;
        chats.source.status = "unknown";
        chats.source.reason = Some(policy.as_ref().err().cloned()
            .unwrap_or_else(|| "Settings changed. Checking chats again.".into()));
        let native = current.get_mut("native").unwrap();
        native.source.status = "unknown";
        native.source.reason = Some("T3 chat ownership unavailable".into());
        Refresh { old: &mut self.cache, current, at }.assemble(policy.ok(), &mut self.last)
    }

    /// What T3's database looks like without opening it, and which T3 is running. None if that can't be told.
    fn outside(&self) -> Option<u64> {
        let t3 = self.home.join(".t3/userdata/statev2.sqlite");
        let mut files = live::db_files(&t3).to_vec();
        files.push(self.home.join(".t3/userdata/environment-id"));
        files.push(t3::settings(&self.home));
        files.push(remembered::folder(&self.home).join("folders.json"));
        let mut h = DefaultHasher::new();
        fingerprint(&files).ok()?.hash(&mut h);
        // A change can leave the size and the time of both files as they were. SQLite counts every one in the first
        // 48 bytes of the index beside them, which is there while a program has a database with a log open, and
        // without a log in the first 100 bytes of the database.
        let mut head = vec![];
        for (path, bytes) in [(format!("{}-shm", t3.display()), 48), (t3.display().to_string(), 100)] {
            match File::open(path) {
                Ok(f) => { f.take(bytes).read_to_end(&mut head).ok()?; }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        head.hash(&mut h);
        (self.start)().ok().hash(&mut h);
        Some(h.finish())
    }
    /// Whether the last look at T3's chats can stand: it worked, or there's no database to look at.
    fn stands(&self) -> bool {
        self.cache["t3"].source.status == "ok" || !self.home.join(".t3/userdata/statev2.sqlite").exists()
    }

    /// The database alone, until the feed is back (Some) or the time is up (None). `rest` is until when the last whole read here
    /// earned one. A feed that comes back only to drop again doesn't cut it short, or slow reads would follow each other.
    #[allow(clippy::too_many_arguments)]
    fn apart(
        &mut self,
        map: &mut Arc<Map>,
        mut why: String,
        heard: Option<i64>,
        end: Instant,
        desk: &Desk,
        rest: &mut Option<Instant>,
        mut retry: Duration,
    ) -> io::Result<Option<((Socket, Shell), Duration)>> {
        if Instant::now() >= end {
            return Ok(None);
        }
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (home, start, machine, quit) = (
            self.home.clone(),
            self.start,
            self.cache["t3"].data.machine.clone(),
            stop.clone(),
        );
        // Not waited for at the end: a frozen T3 can hold one attempt for some seconds. It then ends by itself.
        std::thread::Builder::new().name("T3 reconnect".into()).spawn(move || {
            while !quit.load(Ordering::SeqCst) {
                // After a stable feed try immediately. A server can still
                // be restarting or drop the new socket straight away. Give
                // it one short follow-up, then keep the normal 3 s interval.
                if !retry.is_zero() { std::thread::sleep(retry) }
                retry = if retry.is_zero() { Duration::from_millis(250) } else { RETRY };
                if quit.load(Ordering::SeqCst) {
                    return;
                }
                // T3 may have been installed since the window first opened.
                let current = if machine.is_empty() {
                    std::fs::read_to_string(home.join(".t3/userdata/environment-id")).unwrap_or_default()
                } else { machine.clone() };
                let link = connect(&home, start, current.trim());
                let back = link.is_ok();
                if tx.send(link.map(|link| (link, retry))).is_err() || back {
                    return;
                }
            }
        }).expect("a thread");
        let found = (|| {
            let mut read = None;
            // The map as the feed left it will do for that long, unless the settings have changed.
            let mut wait = rest.filter(|r| Instant::now() < *r && map.current_rules(&self.home));
            loop {
                if wait.is_none() {
                    let began = Instant::now();
                    // Taken before the read, so a change during it is seen as one.
                    let looks = self.outside();
                    let same = looks.is_some() && looks == read && self.stands();
                    let asked = self.ask.take();
                    *map = Arc::new(self.look(if asked { Look::All } else if same { Look::Due } else { Look::Chats })?);
                    read = looks;
                    // A locked database can make the rest much longer than the
                    // privacy deadline. Check just the settings during that rest.
                    *rest = Some(Instant::now() + (began.elapsed() * 3).max(Duration::from_secs(1)));
                }
                source(
                    Arc::make_mut(map),
                    Some(why.clone()),
                    heard.unwrap_or_else(now),
                );
                desk.put(map, None, vec![]);
                let until = end.min(wait.take().or(*rest).unwrap());
                let rested = until.max(end.min(Instant::now() + REST));
                while Instant::now() < rested {
                    // Read again as soon as anything of T3's has changed, and no sooner.
                    if Instant::now() >= until
                        && (self.ask.waiting() || !self.stands() || read.is_none() || self.outside() != read) {
                        break;
                    }
                    let next = if Instant::now() < until { until } else { rested };
                    let left = next.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(left.min(Duration::from_secs(1))) {
                        Ok(Ok(link)) => return Ok(Some(link)),
                        Ok(Err(e)) => why = e,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if !map.current_rules(&self.home) {
                        *map = Arc::new(self.withheld());
                        source(Arc::make_mut(map), Some(why.clone()), heard.unwrap_or_else(now));
                        desk.put(map, None, vec![]);
                    }
                }
                if Instant::now() >= end {
                    return Ok(None);
                }
            }
        })();
        stop.store(true, Ordering::SeqCst);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot() -> Snapshot {
        serde_json::from_value(json!({"schemaVersion":2,"snapshotSequence":123,
   "threads":[{"id":"a","status":"idle","updatedAt":"2027-01-01T00:00:00Z",
    "pendingRuntimeRequest":null,"latestVisibleMessage":{"text":"PRIVATE"}}]}))
        .unwrap()
    }
    fn shell() -> Shell {
        let mut s = Shell {
            held: HashMap::new(),
            rows: HashMap::new(),
            expires: now() + 7 * DAY,
            born: Some(0),
            machine: "demo".into(),
            touched: None,
            base: Things::default(),
            places: Places::default(),
        };
        s.replace(snapshot()).unwrap();
        s
    }
    fn map() -> Map {
        let mut b = Batch::at("t3", now());
        b.thing("pc", "", "pc", "This PC", "snapshot");
        b.thing("p", "pc", "project", "Demo", "unknown");
        b.thing("chat:demo:a", "p", "chat", "Example", "idle");
        Map {
            paths: Default::default(),
            privacy_digest: None,
            version: 2,
            time: now(),
            sources: BTreeMap::new(),
            things: b.things.into(),
            links: Default::default(),
            counts: BTreeMap::new(),
            homes: BTreeMap::new(),
        }
    }
    #[test]
    fn failed_display_waits_for_the_latest_map_and_close_interrupts_it() {
        let desk = Desk::default();
        desk.put(&Arc::new(map()), None, vec![]);
        let mut visits = vec![];
        let start = Instant::now();
        let (last, shown) = desk.serve(|m, _| {
            visits.push((start.elapsed(), m.time));
            if visits.len() == 3 {
                drop(Closing(&desk));
            } else {
                for i in 0..10 {
                    check_now();
                    let mut next = map();
                    next.time = visits.len() as i64 * 10 + i;
                    desk.put(&Arc::new(next), None, vec![]);
                }
            }
            Err(io::ErrorKind::Interrupted.into())
        });
        assert_eq!(last.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(shown.refused, 3);
        assert_eq!((visits[1].1, visits[2].1), (19, 29));
        assert!(visits[1].0 - visits[0].0 >= Duration::from_millis(990), "{visits:?}");
        assert!(visits[2].0 - visits[1].0 >= Duration::from_millis(1990), "{visits:?}");
        assert!(start.elapsed() - visits[2].0 < Duration::from_secs(2));
    }
    /// The window calls the map out of date after two failures, and only a map read since then ends that.
    #[test]
    fn a_map_tried_again_is_no_newer_for_it() {
        let desk = Desk::default();
        desk.put(&Arc::new(map()), None, vec![]);
        let queued = Instant::now();
        let mut read = vec![];
        let (last, _) = desk.serve(|_, read_at| {
            read.push(read_at);
            match read.len() {
                1 | 2 => return Err(io::ErrorKind::Interrupted.into()),
                3 => desk.put(&Arc::new(map()), None, vec![]),
                _ => drop(Closing(&desk)),
            }
            Ok(())
        });
        last.unwrap();
        assert!(read[0] <= queued && read[1] == read[0] && read[2] == read[0], "a retry is as old as the map");
        assert!(read[3] >= queued + Duration::from_secs(3), "and a new map isn't");
    }

    #[test]
    fn lifecycle_and_expiry_without_a_real_chat() {
        let mut s = shell();
        let mut m = map();
        let mut worst = 0;
        for (state, patch) in [
            (
                "running",
                json!({"status":"running","activityRunStatus":"running","activityRunStartedAt":"2027-01-01T00:00:01Z"}),
            ),
            (
                "waiting on him",
                json!({"pendingRuntimeRequest":{"kind":"user_input","blocking":true,"createdAt":"2027-01-01T00:00:02Z","message":"PRIVATE"}}),
            ),
            ("running", json!({"pendingRuntimeRequest":null})),
            (
                "finished",
                json!({"activityRunStatus":null,"status":"completed","latestRunCompletedAt":"2027-01-01T00:00:03Z","latestVisibleMessage":{"text":"PRIVATE"}}),
            ),
        ] {
            let start = Instant::now();
            let wire=serde_json::to_vec(&json!({"_tag":"Chunk","requestId":"1","values":[{"kind":"thread.patched","location":"active","threadId":"a","patch":patch}]})).unwrap();
            let frame = decode(&wire).unwrap();
            assert!(s.apply(frame.values.unwrap()).unwrap().changed);
            s.overlay(&mut m).unwrap();
            let bytes = serde_json::to_string(&m).unwrap();
            assert_eq!(m.things[2].state, state);
            assert_eq!(m.things[1].state == "working now", state == "running");
            assert!(!bytes.contains("PRIVATE"));
            worst = worst.max(start.elapsed().as_micros());
        }
        println!("Synthetic feed to JSON, worst {worst} microseconds");
        assert!(worst < 2_000_000);
        s.expires = now() + DAY;
        assert!(s.overlay(&mut m).unwrap_err().contains("less than"));
        s.expires = now() - 1;
        assert!(s.overlay(&mut m).unwrap_err().contains("expired"));
    }
    #[test]
    fn t3_018_approval_and_question_open_and_resolve() {
        // Invented 0.1.18 v2 RPC Chunk frames. Field names and kind literals
        // come from orchestrationV2 + settings in the installed server.asar.
        let mut s = shell();
        let mut m = map();
        let who = "chat:demo:a";
        let mut seq = 123;
        for (kind, category) in [("command", "approval"), ("user_input", "question")] {
            let opened = "2027-01-01T08:09:10.123Z";
            for open in [true, false] {
                seq += 1;
                let request = if open {
                    json!({"id":format!("request-{seq}"),"kind":kind,"createdAt":opened,"blocking":true})
                } else {
                    Value::Null
                };
                let status = if open { "waiting" } else { "running" };
                let wire=serde_json::to_vec(&json!({
                    "_tag":"Chunk","requestId":"1","values":[{
                        "kind":"thread.patched","sequence":seq,"location":"active","threadId":"a",
                        "patch":{"status":status,"activityRunStatus":status,
                         "activityRunStartedAt":"2027-01-01T08:09:00.000Z","pendingRuntimeRequest":request}
                    }]
                })).unwrap();
                let before = Instant::now();
                let frame = decode(&wire).unwrap();
                assert_eq!(frame.tag, "Chunk");
                assert_eq!(frame.request_id.as_deref(), Some("1"));
                let change = s.apply(frame.values.unwrap()).unwrap();
                assert!(change.changed);
                s.overlay(&mut m).unwrap();
                let t = m.things.iter().find(|t| t.id == who).unwrap();
                assert_eq!(t.fact("blocking_request").unwrap().value, open);
                if open {
                    assert_eq!(t.state, "waiting on him");
                    assert_eq!(t.fact("request_type").unwrap().value, category);
                    assert_eq!(t.fact("request_kind").unwrap().value, kind);
                    assert_eq!(
                        t.fact("waiting_since").unwrap().value,
                        records::date(opened).unwrap()
                    );
                } else {
                    assert_eq!(t.state, "running");
                    for key in ["request_type", "request_kind", "waiting_since"] {
                        assert!(t.fact(key).is_none());
                    }
                }
                assert!(!serde_json::to_vec(&m).unwrap().is_empty());
                let elapsed = before.elapsed();
                println!(
                    "Synthetic {category} open={open}: {} us to JSON",
                    elapsed.as_micros()
                );
                assert!(elapsed < Duration::from_secs(2));
            }
        }
        // Asynchronous message replies and provider sign-in refreshes don't
        // block work and must never produce a waiting alert.
        for (kind, blocking) in [("user_input", false), ("auth_refresh", true)] {
            let patch = json!({"pendingRuntimeRequest":{"id":"unrelated","kind":kind,
                "createdAt":"2027-01-01T08:11:00.000Z","blocking":blocking}});
            s.apply(serde_json::from_value(json!([{"kind":"thread.patched","location":"active","threadId":"a","patch":patch}])).unwrap()).unwrap();
            s.overlay(&mut m).unwrap();
            assert_eq!(m.things[2].state, "running");
            assert!(m.things[2].fact("waiting_since").is_none());
        }
    }

    /// `cargo test --release -p collect cost -- --ignored --nocapture --test-threads 1` says what one message costs.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn cost_of_one_message() {
        let mut m = map();
        let id = |i: usize| if i == 0 { "a".to_string() } else { format!("c{i}") };
        let row = |i: usize| json!({"id":id(i),"status":"completed","updatedAt":"2027-01-01T00:00:00Z","pendingRuntimeRequest":null,"latestVisibleMessage":{"text":"x".repeat(400)}});
        let mut b = Batch::at("t3", now());
        for i in 1..1661 { let t = b.thing(format!("chat:demo:{}", id(i)), "p", "chat", "Example", "idle"); for k in ["updated", "pinned", "settled", "open_requests", "blocking_requests"] { t.add(k, 0) } }
        for i in 0..65_000 { b.thing(format!("report:{i}"), "p", "report", "page.md", "indexed"); }
        m.things.extend(b.things);
        let mut s = shell();
        s.replace(serde_json::from_value(json!({"schemaVersion":2,"snapshotSequence":1,"threads":(0..1661).map(row).collect::<Vec<_>>()})).unwrap()).unwrap();
        let mut held = Arc::new(m);
        let mut say = |what: &str, f: &mut dyn FnMut(usize)| { let mut ms: Vec<f64> = (0..25).map(|n| { let t = Instant::now(); f(n); t.elapsed().as_secs_f64() * 1e3 }).collect(); ms.sort_by(f64::total_cmp); println!("{what:<44} {:>8.3} ms, slowest {:>8.3}", ms[12], ms[24]) };
        let wire = |n: usize| serde_json::to_vec(&json!({"_tag":"Chunk","requestId":"1","values":[{"kind":"thread.patched","location":"active","threadId":id(n),"patch":{"updatedAt":"2027-01-01T00:00:05Z","latestVisibleMessage":{"text":"x".repeat(2000)}}}]})).unwrap();
        say("read one message and take it in", &mut |n| { s.apply(decode(&wire(n)).unwrap().values.unwrap()).unwrap(); });
        say("lay every row over the map", &mut |_| { s.overlay(Arc::make_mut(&mut held)).unwrap(); });
        say("the same while the desk holds the map", &mut |_| { let desk = held.clone(); s.overlay(Arc::make_mut(&mut held)).unwrap(); drop(desk); });
    }
    #[test]
    fn a_partial_or_changed_snapshot_never_replaces_the_tree() {
        let mut s = shell();
        let mut bad = snapshot();
        bad.threads.clear();
        assert!(s.replace(bad).is_err());
        let mut bad = snapshot();
        bad.schema_version = 3;
        assert!(s.replace(bad).is_err());
        let events=serde_json::from_value(json!([{"kind":"snapshot","resolvedRepositoryIdentityRoots":[],"snapshot":{"schemaVersion":2,"snapshotSequence":500,"threads":[]}},{"kind":"synchronized"}])).unwrap();
        assert!(s.apply(events).unwrap().synced);
        assert!(s.rows.contains_key("a"));
        assert!(
            s.apply(
                serde_json::from_value(
                    json!([{"kind":"thread.patched","threadId":"b","location":"active","patch":{}}])
                )
                .unwrap()
            )
            .is_err()
        );
    }
}
