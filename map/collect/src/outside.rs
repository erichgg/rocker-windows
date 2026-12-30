//! Local sessions. The metadata indexes supply IDs and folders. Transcript files
//! are directory entries only, never opened, even for a missing title.
use super::*;
use live::{db_files, valid_id, value};
use records::{Roots, norm, safe};

fn clean(path: &Path) -> String {
    norm(path).trim_start_matches("//?/").to_owned()
}
fn private(path: &str, policy: &t3::Privacy) -> bool {
    path.split('/').any(|p| p == ".." || p.trim_end_matches([' ', '.']).eq_ignore_ascii_case(policy.folder()))
}
/// What's in the folders that hold Codex's sessions. One look at a folder answers for all the sessions in it.
#[derive(Default)]
struct Folders(HashMap<String, HashSet<String>>);
impl Folders {
    // Codex compresses its older sessions in place, to the same name with .zst after it.
    fn session_file(&mut self, path: &str) -> Read<bool> {
        let Some((dir, name)) = path.rsplit_once('/') else { return Ok(false) };
        if !self.0.contains_key(dir) {
            let names = match fs::read_dir(dir) {
                Ok(all) => all.map(|f| Ok(f?.file_name().to_string_lossy().to_lowercase())).collect::<io::Result<_>>().map_err(error)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => HashSet::new(),
                Err(e) => return Err(error(e)),
            };
            self.0.insert(dir.into(), names);
        }
        let names = &self.0[dir];
        Ok(names.contains(name) || names.contains(&format!("{name}.zst")))
    }
}
/// A session's helpers: when that was looked up, how new the session was, and each one's name, start, and last change.
pub(super) type Helpers = (i64, i64, Vec<(String, i64, i64)>);
/// A session that moved this lately is looked at every time. Another one's helpers are looked up again after a while.
const LATELY: i64 = 3600;
const AGAIN: i64 = 600;

/// How far ahead of the world's clock his is. Asking Windows is slow for thousands of sessions, and it can only change
/// on a quarter of an hour.
fn ahead(t: i64) -> Option<i64> {
    use chrono::{Offset, TimeZone};
    thread_local! { static AHEAD: std::cell::RefCell<HashMap<i64, i64>> = Default::default() }
    AHEAD.with_borrow_mut(|a| match a.get(&t.div_euclid(900)) {
        Some(s) => Some(*s),
        None => {
            let s = i64::from(chrono::Local.timestamp_opt(t, 0).single()?.offset().fix().local_minus_utc());
            a.insert(t.div_euclid(900), s);
            Some(s)
        }
    })
}
fn guid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn native(b: &mut Batch, db: &Path) -> Read<()> {
    // Include archived/deleted threads and runtime cursors so they can't reappear.
    let mut rows=rocker::cached(b,db,c"SELECT CASE WHEN json_valid(payload_json) THEN json_extract(payload_json,'$.nativeThreadRef.nativeId') END,thread_id
 FROM orchestration_v2_projection_provider_threads WHERE driver IN ('codex','claudeAgent')
 AND (CASE WHEN json_valid(payload_json) THEN json_extract(payload_json,'$.nativeThreadRef.nativeId') END) IS NOT NULL")?;
    // A missing optional runtime table must not throw away the authoritative
    // native IDs already read from the provider threads.
    match rocker::cached(b,db,c"SELECT json_extract(resume_cursor_json,'$.threadId'),thread_id FROM provider_session_runtime WHERE provider_name='codex'
 UNION ALL SELECT json_extract(resume_cursor_json,'$.resume'),thread_id FROM provider_session_runtime WHERE provider_name='claudeAgent'") {
        Ok(runtime) => rows.extend(runtime),
        Err(reason) if reason == "SQLite error 1" => {},
        Err(reason) => return Err(reason),
    }
    for row in rows {
        if let (Some(key), Some(thread)) = (&row[0], &row[1]) {
            if guid(key) && valid_id(thread) {
                b.native
                    .entry(key.to_ascii_lowercase())
                    .and_modify(|v| {
                        if v != thread {
                            v.clear()
                        }
                    })
                    .or_insert_with(|| thread.clone());
            }
        }
    }
    Ok(())
}

struct Entry<'a> {
    id: &'a str,
    cwd: &'a str,
    name: Option<&'a str>,
    parent: Option<&'a str>,
    helper: bool,
    created: i64,
    updated: i64,
    state: &'static str,
}
fn add(b: &mut Batch, policy: &t3::Privacy, e: Entry<'_>) {
    if private(e.cwd, policy) {
        return;
    }
    let provider = &b.id;
    let folder = e
        .cwd
        .strip_prefix("encoded:").map(|_| "").unwrap_or(e.cwd)
        .rsplit('/')
        .next()
        .filter(|s| safe(s))
        .unwrap_or(if provider == "claude" {
            "Claude Code"
        } else {
            "Codex"
        });
    let when = ahead(e.created)
        .and_then(|a| chrono::DateTime::from_timestamp(e.created + a, 0))
        .map(|v| v.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let fallback = format!("{folder} {when}");
    let name = e
        .name
        .filter(|n| records::title(n) && !private(&norm(Path::new(n)), policy))
        .unwrap_or(&fallback);
    let provisional = if let Some(p) = e.parent {
        format!("{provider}:{p}")
    } else {
        format!("cwd:{}", e.cwd)
    };
    let id = format!("{provider}:{}", e.id);
    if folders::local(Path::new(e.cwd)) {
        let cwd = e.cwd.to_owned();
        b.path(id.clone(), cwd);
    }
    let t = b.thing(
        id,
        &provisional,
        if e.helper { "helper" } else { "chat" },
        name,
        e.state,
    );
    t.proof = if e.parent.is_some() {
        "Provider parent session ID"
    } else {
        "Provider working folder"
    };
    t.add("created", e.created);
    t.add("updated", e.updated);
    if !e.cwd.is_empty() && safe(folder) {
        t.add("folder_name", folder)
    }
    if e.state == "unknown" {
        t.unknown("state", "No live process record for this session")
    }
}

fn codex(
    b: &mut Batch,
    home: &Path,
    policy: &t3::Privacy,
    mut prior: HashMap<String, (String, Option<Arc<Thing>>)>,
) -> Read<()> {
    let dir = home.join(".codex/sessions");
    let base = clean(&dir) + "/";
    if !dir.is_dir() {
        return Err("Codex sessions folder missing".into());
    }
    let db = home.join(".codex/state_5.sqlite");
    // A covering index contains the ID and revision even when the session
    // table spans many megabytes. Fetch folder metadata only for changed IDs.
    let versions = rocker::cached(
        b,
        &db,
        c"SELECT id,updated_at_ms FROM threads WHERE archived=0",
    )?;
    let mut changed = Vec::new();
    let mut folders = Folders::default();
    for row in versions {
        let id = value(&row, 0)?.to_ascii_lowercase();
        if !guid(&id) {
            continue;
        }
        let stamp = value(&row, 1)?;
        if let Some((old, t)) = prior.remove(&id) {
            let (v, path) = old.split_once('|').ok_or(INVALID)?;
            if v == stamp {
                if !folders.session_file(path)? {
                    b.session_versions.insert(id, old);
                    continue;
                }
                if let Some(t) = t {
                    if let Some(cwd) = t.parent.as_deref().and_then(|p| p.strip_prefix("cwd:")) {
                        b.path(t.id.clone(), cwd.into());
                    }
                    b.things.push(t);
                    b.session_versions.insert(id, old);
                    continue;
                }
            }
        }
        // SQL literals below contain only validated, canonical GUIDs.
        changed.push(format!("'{id}'"));
    }
    if changed.is_empty() {
        return Ok(());
    }
    let filter = if b.things.is_empty() {
        String::new()
    } else {
        format!(" AND id IN ({})", changed.join(","))
    };
    let index = if filter.is_empty() {
        ""
    } else {
        "INDEXED BY sqlite_autoindex_threads_1"
    };
    if std::env::var_os("PC_MAP_TIMING").is_some() {
        eprintln!("Codex metadata lookups {}", changed.len());
    }
    let sql=std::ffi::CString::new(format!("SELECT id,rollout_path,cwd,
 CASE WHEN name IS NOT title THEN name END,created_at,updated_at,
 json_extract(CASE WHEN json_valid(source) THEN source END,'$.subagent.thread_spawn.parent_thread_id'),
 json_type(CASE WHEN json_valid(source) THEN source END,'$.subagent'),updated_at_ms
 FROM threads {index} WHERE archived=0{filter}")).map_err(|_|INVALID)?;
    let rows = rocker::cached(b, &db, &sql)?;
    for row in rows {
        let id = value(&row, 0)?.to_ascii_lowercase();
        let path = clean(Path::new(value(&row, 1)?));
        let path = path.strip_suffix(".zst").unwrap_or(&path).to_owned();
        let mut cwd = clean(Path::new(value(&row, 2)?));
        if cwd == clean(home) { cwd = "home:".into(); }
        if private(&cwd, policy)
            || !guid(&id)
            || !path.starts_with(&base)
            || private(&path, policy)
            || !path.ends_with(&format!("-{id}.jsonl"))
        {
            continue;
        }
        b.session_versions
            .insert(id.clone(), format!("{}|{path}", value(&row, 8)?));
        if !folders.session_file(&path)? {
            continue;
        }
        let parent = row[6].as_deref().filter(|v| guid(v));
        add(
            b,
            policy,
            Entry {
                id: &id,
                cwd: &cwd,
                name: row[3].as_deref(),
                parent,
                helper: row[7].is_some(),
                created: value(&row, 4)?.parse().map_err(|_| INVALID)?,
                updated: value(&row, 5)?.parse().map_err(|_| INVALID)?,
                state: "unknown",
            },
        );
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeProcess {
    session_id: String,
    pid: u32,
    proc_start: String,
    status: String,
    cwd: String,
    name: Option<String>,
    name_source: Option<String>,
}
fn processes(home: &Path) -> HashMap<String, ClaudeProcess> {
    let mut found = HashMap::new();
    let Ok(dir) = fs::read_dir(home.join(".claude/sessions")) else {
        return found;
    };
    for item in dir.flatten() {
        let path = item.path();
        if path.extension().is_none_or(|s| s != "json")
            || path
                .file_stem()
                .and_then(|s| s.to_str()?.parse::<u32>().ok())
                .is_none()
        {
            continue;
        }
        let Some(p) = file(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<ClaudeProcess>(&s).ok())
        else {
            continue;
        };
        if p.proc_start
            .parse()
            .is_ok_and(|start| system::matches_process(p.pid, start))
        {
            found.insert(p.session_id.to_ascii_lowercase(), p);
        }
    }
    found
}
pub(super) fn encoded(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}
fn claude(b: &mut Batch, home: &Path, roots: &Roots, policy: &t3::Privacy, mut had: HashMap<String, Helpers>) -> Read<()> {
    let base = home.join(".claude/projects");
    let mut known = HashMap::new();
    known.insert(encoded(&clean(home)), "home:".to_string());
    for p in roots.values() {
        let s = clean(p);
        known
            .entry(encoded(&s))
            .and_modify(|old: &mut String| old.clear())
            .or_insert(s);
    }
    let live = processes(home);
    let skip = format!("-{}-", encoded(&policy.folder().to_lowercase()));
    let mut seen = HashSet::new();
    for dir in fs::read_dir(base).map_err(error)? {
        let dir = dir.map_err(error)?;
        let key = dir.file_name().to_string_lossy().to_ascii_lowercase();
        if !dir.file_type().map_err(error)?.is_dir()
            || (policy.has_folder() && format!("-{key}-").contains(&skip))
        {
            continue;
        }
        // A helper lives under <session id>/subagents. The same listing
        // that gives us the sessions also tells us which could have helpers.
        // Take a new listing on every read, even if no timestamp moved.
        let mut sessions = Vec::new();
        let mut folders = HashSet::new();
        for item in fs::read_dir(dir.path()).map_err(error)? {
            let item = item.map_err(error)?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            if guid(name) {
                folders.insert(name.to_ascii_lowercase());
            } else if name.ends_with(".jsonl") {
                sessions.push(item);
            }
        }
        for item in sessions {
            let path = item.path();
            if !item.file_type().map_err(error)?.is_file() {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| guid(s))
                .map(str::to_ascii_lowercase)
            else {
                continue;
            };
            let proc = live.get(&id);
            let mut cwd = proc
                .map(|p| clean(Path::new(&p.cwd)))
                .or_else(|| known.get(&key).cloned())
                // Encoded Claude directories lose punctuation. Keep an opaque
                // group, never guess a path or try to open it.
                .unwrap_or_else(|| format!("encoded:{key}"));
            if cwd == clean(home) { cwd = "home:".into(); }
            if private(&cwd, policy) || !seen.insert(id.clone()) {
                continue;
            }
            let meta = item.metadata().map_err(error)?;
            let updated = seconds(meta.modified().map_err(error)?);
            let state = match proc.map(|p| p.status.as_str()) {
                Some("busy") => "running",
                Some("idle") => "idle",
                _ => "unknown",
            };
            let name = proc
                .filter(|p| p.name_source.as_deref() == Some("user"))
                .and_then(|p| p.name.as_deref());
            add(
                b,
                policy,
                Entry {
                    id: &id,
                    cwd: &cwd,
                    name,
                    parent: None,
                    helper: false,
                    created: seconds(meta.created().map_err(error)?),
                    updated,
                    state,
                },
            );
            // Don't cache an absent folder. A new one must be noticed
            // on the next read even if the session itself stayed quiet.
            if !folders.contains(&id) {
                continue;
            }
            let kept = had.remove(&id).filter(|(looked, was, all)| {
                let newest = all.iter().map(|h| h.2).fold(updated, i64::max);
                *was == updated && b.time - looked < AGAIN && b.time - newest > LATELY
            });
            let kept = match kept {
                Some(k) => k,
                None => (b.time, updated, helpers(&path)?),
            };
            for (agent, created, updated) in &kept.2 {
                add(
                    b,
                    policy,
                    Entry {
                        id: &format!("{id}:{agent}"),
                        cwd: &cwd,
                        name: None,
                        parent: Some(&id),
                        helper: true,
                        created: *created,
                        updated: *updated,
                        state: "unknown",
                    },
                );
            }
            b.helpers.insert(id, kept);
        }
    }
    Ok(())
}
/// What's in the folder of a session's helpers. Their transcripts are never opened.
fn helpers(session: &Path) -> Read<Vec<(String, i64, i64)>> {
    let mut all = vec![];
    let sub = match fs::read_dir(session.with_extension("").join("subagents")) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(all),
        Err(e) => return Err(error(e)),
    };
    for file in sub {
        let file = file.map_err(error)?;
        let path = file.path();
        if path.extension().is_none_or(|s| s != "jsonl")
            || !file.file_type().map_err(error)?.is_file()
        {
            continue;
        }
        let Some(agent) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("agent-"))
            .filter(|s| valid_id(s))
        else {
            continue;
        };
        let meta = file.metadata().map_err(error)?;
        all.push((agent.into(), seconds(meta.created().map_err(error)?), seconds(meta.modified().map_err(error)?)));
    }
    Ok(all)
}
/// `sessions` is whether the sessions themselves are read again too, or only which of them are T3's.
pub(super) fn gather(r: &mut Refresh, home: &Path, roots: &Roots, sessions: bool, policy: Option<&t3::Privacy>) {
    let db = home.join(".t3/userdata/statev2.sqlite");
    r.read(
        "native",
        "T3 provider thread and resume session IDs",
        60,
        &db_files(&db),
        // An absent T3 installation has no native IDs to exclude. A broken or
        // inaccessible database still fails closed to protect private ancestry.
        |b| if db.try_exists().unwrap_or(true) { native(b, &db) } else { Ok(()) },
    );
    let known = &mut r.current.get_mut("native").unwrap().data.workspaces;
    known.clear();
    for (id, root) in roots {
        known.entry(clean(root)).or_default().push(id.clone())
    }
    if !sessions {
        return;
    }
    let Some(policy) = policy else {
        r.absent("codex", "Codex");
        r.absent("claude", "Claude Code");
        return;
    };
    let mut old = HashMap::new();
    if let Some(c) = r.old.get("codex") {
        let chats: HashMap<_, _> = c
            .data
            .things
            .iter()
            .filter_map(|t| Some((t.id.strip_prefix("codex:")?, t)))
            .collect();
        for (id, v) in &c.data.session_versions {
            old.insert(
                id.clone(),
                (v.clone(), chats.get(id.as_str()).copied().cloned()),
            );
        }
    }
    if !home.join(".codex/state_5.sqlite").try_exists().unwrap_or(true) {
        r.absent("codex", "Codex");
    } else {
    r.read(
        "codex",
        "Codex sessions and state_5.sqlite thread metadata",
        60,
        &[],
        |b| codex(b, home, policy, old),
    );
    }
    if !home.join(".claude/projects").try_exists().unwrap_or(true) {
        r.absent("claude", "Claude Code");
        return;
    }
    let had = r.old.get("claude").map(|c| c.data.helpers.clone()).unwrap_or_default();
    r.read(
        "claude",
        "Claude project directory entries and live session metadata",
        60,
        &[],
        |b| claude(b, home, roots, policy, had),
    );
}

pub(super) fn attach(parts: &BTreeMap<String, Cached>, things: &mut Vec<Arc<Thing>>, policy: Option<&t3::Privacy>) -> HashMap<String, String> {
    let mut paths = HashMap::new();
    let Some(native) = parts.get("native") else { return paths };
    let missing = parts["t3"].source.status == "unknown";
    let uncertain = policy.is_none() || parts["t3"].source.status == "stale" || matches!(native.source.status, "unknown" | "stale")
        || (missing && !native.data.native.is_empty());
    let known = &native.data.native;
    let db = &parts["t3"].data;
    let roots: HashSet<_> = things
        .iter()
        .filter(|t| t.id.starts_with("root:") && (t.fact("catalog_name").is_some() || t.fact("selected").is_some()))
        .map(|t| t.id.clone())
        .collect();
    let first = things.len();
    let mut unmatched = HashMap::new();
    let mut groups = Batch::at("native", native.source.time);
    let has_catalog = parts["catalog"].source.status == "ok";
    // Claude records contain an encoded directory key. Match only unique
    // metadata from local workspaces. An ambiguous key cannot identify a path.
    let mut encoded_roots = HashMap::new();
    for path in db.workspaces.keys().chain(native.data.workspaces.keys())
        .chain(parts["codex"].data.paths.values()).filter(|p| folders::local(Path::new(p))) {
        encoded_roots.entry(encoded(path)).and_modify(|v: &mut &str| {
            if *v != path.as_str() { *v = "" }
        }).or_insert(path.as_str());
    }
    for provider in ["claude", "codex"] {
        for raw in &parts[provider].data.things {
            let Some((_, key)) = raw.id.split_once(':') else {
                continue;
            };
            if !missing && known.contains_key(key.split(':').next().unwrap_or(key)) {
                continue;
            }
            let mut t = (**raw).clone();
            // The local provider's own entries are still present during a lock,
            // but we can't yet rule out T3 ancestry or show a private title.
            if uncertain {
                t.name = "Private chat".into();
                t.facts.retain(|f| f.key != "folder_name");
                t.state = "unknown";
            }
            let p = raw.parent.as_deref().unwrap_or("");
            let parent = if let Some(cwd) = p.strip_prefix("cwd:") {
                let cwd = cwd.strip_prefix("encoded:").and_then(|k| encoded_roots.get(k)).copied().unwrap_or(cwd);
                match db.workspaces.get(cwd).map(Vec::as_slice) {
                    Some([id]) => Some(id.clone()),
                    None => native
                        .data
                        .workspaces
                        .get(cwd)
                        .and_then(|v| v.first())
                        .filter(|r| roots.contains(*r))
                        .map(|r| format!("catalog:{r}"))
                        .or_else(|| {
                            if uncertain || has_catalog || cwd.is_empty() || policy.is_some_and(|p| p.topic(&t.name)) { return None }
                            let name = if cwd == "home:" {
                                "Home"
                            } else if let Some(key) = cwd.strip_prefix("encoded:") {
                                key.rsplit('-').find(|n| !n.is_empty())?
                            } else {
                                if !folders::local(Path::new(cwd)) { return None }
                                cwd.rsplit('/').next()?
                            };
                            if !safe(name) { return None }
                            let id = unmatched.entry(cwd.to_owned()).or_insert_with(|| {
                                let id = format!("workspace:{}", records::checksum(cwd.as_bytes()));
                                if folders::local(Path::new(cwd)) { paths.insert(id.clone(), cwd.to_owned()); }
                                let group = groups.thing(id.clone(), "projects", "project", name, "unknown");
                                group.proof = "Provider working folder";
                                id
                            });
                            Some(id.clone())
                        }),
                    _ => None,
                }
            } else if let Some(thread) = p.split_once(':').and_then(|(_, id)| known.get(id)) {
                Some(format!("chat:{}:{thread}", db.machine))
            } else {
                Some(p.into())
            };
            t.parent = Some(parent.unwrap_or_else(|| "unlinked".into()));
            if t.parent.as_deref() == Some("unlinked") {
                t.proof = "No unique project for provider folder"
            }
            things.push(t.into());
        }
    }
    things.extend(groups.things);
    // Apply the current rules to copies, not the provider cache. An exact
    // exception permits the title itself, never its helpers or metadata.
    let mut sensitive = db.private_chats.clone();
    for t in &mut things[first..] {
        if t.kind == "project" { continue }
        if let Some(p) = policy.filter(|p| p.topic(&t.name)) {
            let t = Arc::make_mut(t);
            sensitive.insert(t.id.clone());
            if !p.keep.contains(&t.name) {
                t.name = "Private chat".into();
            }
            t.facts.retain(|f| f.key != "folder_name");
        }
    }
    // A provider-only child may still have a private T3 or provider ancestor.
    loop {
        let was = sensitive.len();
        for t in &mut things[first..] {
            if t.parent.as_ref().is_some_and(|p| sensitive.contains(p)) {
                sensitive.insert(t.id.clone());
                let t = Arc::make_mut(t);
                t.name = "Private chat".into();
                t.facts.retain(|f| f.key != "folder_name");
            }
        }
        if sensitive.len() == was {
            break;
        }
    }
    if !uncertain {
        for t in &things[first..] {
            if t.kind != "project" && !sensitive.contains(&t.id)
                && let Some(path) = parts[&t.source].data.paths.get(&t.id) {
                paths.insert(t.id.clone(), path.clone());
            }
        }
    }
    paths
}
