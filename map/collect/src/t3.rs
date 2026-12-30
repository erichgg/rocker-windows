use super::*;
use live::{valid_id, value};
use records::{Roots, date, norm, safe};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::CString;

// No message text, user prompts, paths from commands, or complete JSON payloads.
// Keep the expensive sender lookup incremental after the first indexed read.
const ASK: &str = r#"
WITH RECURSIVE pending(request,thread,node,kind,created,blocks,depth) AS (
 SELECT rowid,thread_id,node_id,kind,json_extract(payload_json,'$.createdAt'),
        CASE WHEN json_extract(payload_json,'$.responseCapability.type')='message' THEN 0 ELSE 1 END,0
 FROM orchestration_v2_projection_runtime_requests
 WHERE resolved_at IS NULL AND status='pending' AND kind!='auth_refresh'
 UNION ALL
 SELECT a.request,a.thread,n.parent_node_id,a.kind,a.created,a.blocks,a.depth+1
 FROM pending a JOIN orchestration_v2_projection_nodes n ON n.node_id=a.node
 WHERE n.parent_node_id IS NOT NULL AND a.depth<64
), routed AS (
 SELECT a.request,a.thread,a.blocks,s.child_thread_id,min(a.depth)
 FROM pending a LEFT JOIN orchestration_v2_projection_subagents s ON s.subagent_id=a.node
 WHERE s.child_thread_id IS NOT NULL GROUP BY a.request
), active_runs AS (
 SELECT a.thread_id, a.status, a.requested_at, max(a.ordinal)
 FROM orchestration_v2_projection_runs a
 -- Match T3's partial recovery index. Queued work has not started.
 WHERE a.status IN ('queued','preparing','starting','running','waiting') AND a.status<>'queued'
 GROUP BY a.thread_id
), requests AS (
 -- The one min() also identifies the row for kind. Prefer a blocking
 -- request and use its original creation time, never the latest poll time.
 SELECT coalesce(r.child_thread_id,p.thread) AS target, count(*)||':'||sum(p.blocks)||':'||
        p.kind||':'||coalesce(min(CASE WHEN p.blocks=1 THEN p.created END),'') AS counts
 FROM pending p LEFT JOIN routed r ON r.request=p.request WHERE p.depth=0 GROUP BY target
)
SELECT 'project',p.project_id,
 CASE WHEN instr(lower(replace(p.workspace_root,'\','/')||'/'),'/life/')=0 THEN p.title END,
 p.workspace_root,p.archived_at,p.pinned_at,p.updated_at,p.favicon_path,p.project_icon_json,NULL,NULL,NULL,NULL,NULL,NULL,NULL
 FROM projection_projects p WHERE p.deleted_at IS NULL
UNION ALL
SELECT CASE
 WHEN instr(lower(replace(coalesce(p.workspace_root,''),'\','/')||'/'),'/life/')>0
   OR instr(lower(replace(coalesce(json_extract(t.payload_json,'$.worktreePath'),''),'\','/')||'/'),'/life/')>0
   OR EXISTS (SELECT 1 FROM orchestration_v2_projection_provider_sessions x WHERE x.thread_id=t.thread_id
      AND instr(lower(replace(json_extract(x.payload_json,'$.cwd'),'\','/')||'/'),'/life/')>0)
   OR EXISTS (SELECT 1 FROM orchestration_v2_projection_checkpoint_scopes x WHERE x.thread_id=t.thread_id
      AND instr(lower(replace(json_extract(x.payload_json,'$.cwd'),'\','/')||'/'),'/life/')>0)
 THEN 'private'
 WHEN length(json_extract(t.payload_json,'$.worktreePath'))>0
   OR EXISTS (SELECT 1 FROM orchestration_v2_projection_provider_sessions x WHERE x.thread_id=t.thread_id AND length(json_extract(x.payload_json,'$.cwd'))>0)
   OR EXISTS (SELECT 1 FROM orchestration_v2_projection_checkpoint_scopes x WHERE x.thread_id=t.thread_id AND length(json_extract(x.payload_json,'$.cwd'))>0)
 THEN 'folder' ELSE 'chat' END,t.thread_id,t.title,json_extract(t.payload_json,'$.lineage.parentThreadId'),
 t.project_id,t.archived_at,t.updated_at,json_extract(t.payload_json,'$.pinnedAt'),
 CASE json_extract(t.payload_json,'$.settledOverride')
 WHEN 'settled' THEN 1 WHEN 'active' THEN NULL ELSE json_extract(t.payload_json,'$.settledAt') END,coalesce(q.counts,'0:0'),coalesce(a.status,r.status),
 a.requested_at,
 json_extract(t.payload_json,'$.launchedFrom.threadId'),json_extract(t.payload_json,'$.launchedFrom.environmentId'),
 json_extract(t.payload_json,'$.delegatedFrom.threadId'),json_extract(t.payload_json,'$.delegatedFrom.environmentId')
 FROM orchestration_v2_projection_threads t
 LEFT JOIN projection_projects p ON t.project_id=p.project_id
 LEFT JOIN requests q ON t.thread_id=q.target
 LEFT JOIN active_runs a ON a.thread_id=t.thread_id
 LEFT JOIN orchestration_v2_projection_runs r INDEXED BY orchestration_v2_projection_runs_thread_status_idx ON r.thread_id=t.thread_id AND r.rowid=(
    SELECT rowid FROM orchestration_v2_projection_runs WHERE thread_id=t.thread_id ORDER BY ordinal DESC LIMIT 1)
 WHERE t.deleted_at IS NULL
"#;
// The installed T3 shell derives activityRunStatus. Provider-created helpers
// may have only a live root_turn and no row at all in the runs projection.
const ACTIVITY: &str = r#"
UNION ALL
SELECT 'cursors',coalesce((SELECT max(rowid) FROM orchestration_v2_projection_checkpoint_scopes),0),
 coalesce((SELECT max(rowid) FROM orchestration_v2_projection_provider_sessions),0),
 coalesce((SELECT max(rowid) FROM orchestration_v2_projection_runs),0),
 NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL
UNION ALL
SELECT 'activity',n.thread_id,n.status,n.started_at,n.node_id,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL
 FROM orchestration_v2_projection_nodes n INDEXED BY orchestration_v2_projection_nodes_live_idx
 JOIN orchestration_v2_projection_threads t ON t.thread_id=n.thread_id
 WHERE n.status IN ('pending','starting','running','waiting')
 AND n.kind='root_turn' AND n.run_id IS NULL
 AND json_extract(t.payload_json,'$.creationSource')='provider'
 AND json_extract(t.payload_json,'$.lineage.relationshipToParent')='subagent'
UNION ALL
SELECT 'awaits',p.thread_id,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL
 FROM orchestration_v2_projection_provider_threads p
 JOIN orchestration_v2_projection_threads t ON t.thread_id=p.thread_id
 WHERE t.deleted_at IS NULL AND t.archived_at IS NULL
 AND instr(p.payload_json,'"pendingBackgroundTasks":[{')>0
 AND json_extract(t.payload_json,'$.activeProviderThreadId')=json_extract(p.payload_json,'$.id')
 AND EXISTS (SELECT 1 FROM json_each(p.payload_json,'$.pendingBackgroundTasks') x WHERE json_extract(x.value,'$.awaited')=1)
"#;
const SENDERS: &str = r#"
UNION ALL
SELECT 'sent',rowid,coalesce(json_extract(payload_json,'$.linkedSender.threadId'),json_extract(payload_json,'$.senderThreadId')),thread_id,created_at,
 json_extract(payload_json,'$.linkedSender.environmentId'),NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL
 FROM orchestration_v2_projection_messages WHERE role='user'
"#;

fn project(
    b: &mut Batch,
    row: &[Option<String>],
    matches: &HashMap<String, &str>,
    home: &Path,
    policy: &Privacy,
) -> Read<()> {
    let id = value(row, 1)?;
    if !valid_id(id) {
        return Err("unsupported T3 project ID".into());
    }
    let path = Path::new(row[3].as_deref().unwrap_or(""));
    let folder = norm(path);
    if row[2].as_deref() == Some("No project") || folder.ends_with("/.t3/scratch") {
        return Ok(());
    }
    let life = norm(&home.join(policy.folder())) + "/";
    let private = folder.starts_with(&life) || folder == life.trim_end_matches('/');
    let life_top = if private {
        path.strip_prefix(home.join(policy.folder()))
            .ok()
            .and_then(|p| p.iter().next())
            .and_then(|s| s.to_str())
    } else {
        None
    };
    let root = matches
        .get(&folder)
        .map(|s| s.to_string())
        .or_else(|| life_top.map(|n| format!("folder:life/{n}")));
    let area = if private {
        "life"
    } else {
        "projects"
    };
    let name = if private {
        life_top.unwrap_or("Private project")
    } else {
        row[2].as_deref().filter(|s| safe(s)).unwrap_or("Project")
    };
    let key = format!("t3:{}:{id}", b.machine);
    if !private && !folder.is_empty() {
        b.workspaces
            .entry(folder.clone())
            .or_default()
            .push(key.clone());
    }
    if !folder.is_empty() {
        b.path(key.clone(), path.to_string_lossy().into_owned());
    }
    let t = b.thing(key, area, "project", name, "unknown");
    t.add("archived", row[4].is_some());
    if let Some(root) = root {
        t.add("folder", root);
    }
    if private {
        for key in ["head", "origin_main"] {
            t.unknown(key, "Private project");
        }
        return Ok(());
    }
    t.add("pinned", row[5].is_some());
    if let Some(s) = &row[6] {
        t.add("updated", date(s)?);
    }
    let icon = row[7]
        .as_deref()
        .map(Path::new)
        .filter(|p| {
            norm(p).starts_with(&(folder.clone() + "/"))
                && !p
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
        })
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .filter(|s| safe(s))
        .map(str::to_owned)
        .or_else(|| {
            let icon: Value = serde_json::from_str(row[8].as_deref()?).ok()?;
            let name = icon["name"].as_str()?;
            (icon["kind"] == "lucide" && safe(name)).then(|| format!("lucide/{name}"))
        });
    if let Some(name) = &icon {
        t.add("icon", name.clone());
    }
    let (root, id) = (path.to_path_buf(), t.id.clone());
    let given = row[7].as_deref().filter(|s| {
        let p = Path::new(s);
        folders::local(p) && norm(p).starts_with(&(folder.clone() + "/"))
    });
    // Synthetic fixtures never probe another drive or an installed workspace.
    if folders::local(&root) && (!cfg!(test) || root.starts_with(home))
        && let Some(p) = logo(&root, given) {
        b.path(format!("logo:{id}"), p);
    }
    Ok(())
}

/// The project's own logo: the one T3 was given, or the usual places for one.
fn logo(root: &Path, given: Option<&str>) -> Option<String> {
    let usual = ["app/icon.png", "public/favicon.png", "public/icon.png", "web/logo.png", "web/icon.png", "web/public/favicon.png", "brand/logo.png", "brand/icon.png", "assets/icon.png", "icon.png", "logo.png", "favicon.png", "public/favicon.ico", "favicon.ico"];
    given
        .into_iter()
        .chain(usual)
        .map(|p| root.join(p))
        .find(|p| p.extension().is_some_and(|e| ["png", "ico", "jpg", "jpeg", "webp"].iter().any(|k| e.eq_ignore_ascii_case(k))) && p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

pub(super) fn request_facts(t: &mut Thing, kind: &str, since: Option<i64>) {
    let category = match kind {
        "command" | "file-read" | "file-change" | "permission" | "mcp-elicitation" => "approval",
        "user_input" => "question",
        _ => "request",
    };
    t.add("request_type", category);
    if category != "request" {
        t.add("request_kind", kind);
    }
    if let Some(start) = since {
        t.add("waiting_since", start);
    } else {
        t.unknown("waiting_since", "T3 supplied no request time");
    }
}

fn chat(b: &mut Batch, row: &[Option<String>], born: Option<i64>) -> Read<()> {
    let tid = value(row, 1)?;
    if !valid_id(tid) {
        return Err("unsupported thread ID".into());
    }
    let name = row[2]
        .as_deref()
        .filter(|s| records::title(s))
        .unwrap_or("Chat");
    let id = format!("chat:{}:{tid}", b.machine);
    let mut chosen = None;
    for (k, env, why) in [
        (3, None, "T3 lineage.parentThreadId"),
        (12, Some(13), "T3 launchedFrom"),
        (14, Some(15), "T3 delegatedFrom"),
    ] {
        let Some(other) = row[k].as_deref().filter(|s| valid_id(s)) else {
            continue;
        };
        let env = env
            .and_then(|i: usize| row[i].as_deref())
            .filter(|s| valid_id(s))
            .unwrap_or(&b.machine);
        let parent = format!("chat:{env}:{other}");
        // A chat that another one opened stands in its own project, the way T3 lists it. Only a helper hangs from its chat.
        if k == 12 {
            b.links.push(Link {
                from: id.clone(),
                to: parent,
                kind: "started by",
                source: "t3".into(),
                time: b.time,
                proof: why,
            });
            continue;
        }
        if let Some((first, _)) = &chosen {
            if first != &parent {
                b.links.push(Link {
                    from: id.clone(),
                    to: parent,
                    kind: "alternate parent",
                    source: "t3".into(),
                    time: b.time,
                    proof: why,
                });
            }
        } else {
            chosen = Some((parent, why));
        }
    }
    let helper = row[3].is_some() || row[14].is_some();
    let (owner, proof) = chosen.unwrap_or_else(|| {
        (
            row[4]
                .as_deref()
                .filter(|s| valid_id(s))
                .map(|s| format!("t3:{}:{s}", b.machine))
                .unwrap_or_else(|| "unlinked".into()),
            "T3 project_id",
        )
    });
    let archived = row[5].is_some();
    let mut request = value(row, 9)?.splitn(4, ':');
    let all = request.next().ok_or(INVALID)?;
    let blocked = request.next().ok_or(INVALID)?;
    let count = all.parse::<u64>().map_err(|_| INVALID)?;
    let blocking = blocked.parse::<u64>().map_err(|_| INVALID)?;
    let kind = if archived {
        "archived_chat"
    } else if helper {
        "helper"
    } else {
        "chat"
    };
    let state = if archived {
        "archived"
    } else if blocking > 0 {
        "waiting on him"
    } else {
        match row[10].as_deref() {
            Some("running")
                if row[11]
                    .as_deref()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .zip(born)
                    .is_some_and(|(asked, start)| asked.timestamp_millis() >= start) =>
            {
                "running"
            }
            Some("running") => "unknown",
            Some("completed") => "finished",
            Some("cancelled") => "cancelled",
            Some("interrupted") => "interrupted",
            Some("failed") => "failed",
            Some("queued" | "preparing" | "starting" | "waiting") => "waiting",
            _ => "idle",
        }
    };
    let t = b.thing(id, &owner, kind, name, state);
    t.proof = proof;
    if state == "unknown" {
        t.unknown("state", "Run could not be tied to this T3 process");
    }
    t.add("updated", date(value(row, 6)?)?);
    t.add("pinned", row[7].is_some());
    t.add("settled", row[8].is_some());
    let activity = match row[10].as_deref() {
        Some(s @ ("running" | "starting" | "preparing" | "waiting")) => s,
        _ => "inactive",
    };
    t.add("activity", activity);
    t.add("open_requests", count);
    t.add("blocking_requests", blocking);
    if count > blocking {
        // It asked something and carried on. Quieter than "waiting on him", but never hidden.
        t.add("asked_you", true);
    }
    if state == "waiting on him" {
        request_facts(
            t,
            request.next().unwrap_or_default(),
            date(request.next().unwrap_or_default()).ok(),
        );
    }
    Ok(())
}

/// A chat that has finished its turn and waits for a job of its own isn't idle.
pub(super) fn with_own_job(state: &'static str, awaits: bool) -> &'static str {
    if awaits && matches!(state, "finished" | "idle") {
        "waiting"
    } else {
        state
    }
}

const CHANGES: &str = r#"
UNION ALL
SELECT 'changed',c.rowid,c.thread_id,c.captured_at,json_extract(f.value,'$.path'),
 json_extract(f.value,'$.kind'),json_extract(t.payload_json,'$.worktreePath'),p.workspace_root,
 CASE WHEN instr(lower(json_extract(f.value,'$.path')),'life')>0 THEN FOLDERS END,
 c.status='ready' AND t.deleted_at IS NULL,NULL,NULL,NULL,NULL,NULL,NULL
 FROM orchestration_v2_projection_checkpoints c
 CROSS JOIN orchestration_v2_projection_threads t ON t.thread_id=c.thread_id
 CROSS JOIN projection_projects p ON p.project_id=t.project_id
 CROSS JOIN json_each(c.payload_json,'$.files') f
 WHERE (c.status='ready' AND t.deleted_at IS NULL OR instr(lower(json_extract(f.value,'$.path')),'life')>0)
 AND instr(lower(replace(p.workspace_root,'\','/')||'/'),'/life/')=0
 AND instr(lower(replace(coalesce(json_extract(t.payload_json,'$.worktreePath'),''),'\','/')||'/'),'/life/')=0
"#;

fn picture(h: &mut History, tid: &str, path: &str, state: &'static str, at: i64, proof: &'static str) {
    let parent = format!("chat:{}:{tid}", h.machine);
    let first = path.lines().next().unwrap_or(path);
    let id = format!(
        "picture:{:016x}",
        tree::path_key(&format!("{parent}/{first}"))
    );
    if h.file(&id).is_some_and(|t| t.time >= at) {
        return;
    }
    Arc::make_mut(&mut h.paths).insert(id.clone(), path.into());
    h.insert(
        id.clone(),
        Arc::new(Thing {
            id,
            parent: Some(parent),
            kind: "picture",
            name: first.rsplit('/').next().unwrap_or(first).into(),
            state,
            source: "t3".into(),
            time: at,
            proof,
            facts: vec![],
        }),
    );
}

/// Where a path starts: at the top of a drive, in the chat's folder, or somewhere that can't be told from here.
#[derive(PartialEq)]
enum Start {
    Top,
    Folder,
    Unknown,
}
/// Where a path starts, and where it leads from there, folder by folder and without its drive. There's more than one way to
/// write a drive: C:/work, /c/work, /C:/work, //?/C:/work, /mnt/c/work, //host/c$/work, file:///c%3A/work.
fn steps(path: &str) -> (Start, Vec<String>) {
    let mut path = path.trim().replace('\\', "/").to_lowercase();
    if let Some(link) = path.strip_prefix("file:") {
        path = link.replacen("//localhost/", "/", 1);
        // In a link, any letter can be written as its number.
        let mut plain = vec![];
        let mut rest = path.as_bytes();
        while let [c, more @ ..] = rest {
            let code = more.get(..2).filter(|_| *c == b'%').and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
            plain.push(code.unwrap_or(*c));
            rest = if code.is_some() { &more[2..] } else { more };
        }
        path = String::from_utf8_lossy(&plain).to_lowercase().replace('\\', "/").replace("///", "/");
    }
    let letter = |s: &str| s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic();
    let mut start = if path.starts_with('/') { Start::Top } else { Start::Folder };
    // C:/x starts at the top of the drive, and C:x in the folder that C: is in.
    if path.get(..1).is_some_and(letter) && path.get(1..2) == Some(":") {
        path.drain(..2);
        if path.starts_with('/') { return (Start::Top, parts(&path)) }
    }
    let mut all = parts(&path);
    if start == Start::Top {
        let drive = match all.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [d, ..] if d.len() == 2 && d.ends_with(':') => 1,
            ["mnt" | "cygdrive", d, ..] if letter(d) => 2,
            ["unc", _, share, ..] if share.ends_with('$') => 3,
            [_, share, ..] if share.ends_with('$') => 2,
            [d, ..] if letter(d) => 1,
            _ => 0,
        };
        // Another PC's share has a name of its own, which doesn't say what folder it is.
        if drive == 0 && path.starts_with("//") { start = Start::Unknown }
        all.drain(..drive);
    }
    (start, all)
}
/// To Windows, "Life." and "Life " are Life.
fn parts(path: &str) -> Vec<String> {
    path.split('/').filter(|s| !matches!(*s, "" | "." | "?")).map(|s| if s == ".." { s } else { s.trim_end_matches(['.', ' ']) }.to_owned()).collect()
}
/// Where an edit's path leads. The later ones count for more.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Led {
    Elsewhere,
    /// It names Life, and nobody can tell where it starts.
    Perhaps,
    Life,
}
/// The private folder, folder by folder without its drive, and the short name Windows gave the one in it that isn't private.
pub(super) struct Life {
    folders: Vec<String>,
    /// Its own name, and the open one's, in small letters.
    name: String,
    open: String,
    /// How Windows starts the open one's short name.
    start: String,
    /// The short name Windows gave each of them, such as LONGNA~1.
    others: Vec<Option<String>>,
    short: Option<String>,
}
impl Life {
    pub fn of(home: &Path, policy: &Privacy) -> Self {
        let life = home.join(policy.folder());
        let folders = steps(&life.to_string_lossy()).1;
        let mut others: Vec<_> = life.ancestors().take(folders.len()).map(system::short_name).collect();
        others.reverse();
        let open = policy.open_inside();
        let start = format!("{}~", open.chars().filter(|c| !matches!(c, ' ' | '.')).take(6).collect::<String>());
        Self { folders, others, name: policy.folder().to_lowercase(), start, short: policy.open_inside.as_ref().and_then(|n| system::short_name(&life.join(n))), open }
    }
}
/// Where the files of a "wrote" row lead: the one that counts most. A text with the whole path of a file in Life somewhere inside
/// it isn't a path, so that's a guess.
pub(super) fn leads(row: &[Option<String>], life: &Life) -> Led {
    let whole = format!("/{}/", life.folders.join("/"));
    let named = |text: &str| steps(text).0 == Start::Folder && text.replace('\\', "/").to_lowercase().split(&whole).skip(1).any(|rest| !rest.starts_with(&life.open));
    row[3].iter().flat_map(|all| all.split('\n'))
        .map(|path| in_life(path, row[4].as_deref(), life).max(if named(path) { Led::Perhaps } else { Led::Elsewhere }))
        .max().unwrap_or(Led::Elsewhere)
}
/// This PC's own name in T3.
pub(super) fn machine(home: &Path) -> Read<String> {
    let id = file(&home.join(".t3/userdata/environment-id"))?.trim().to_owned();
    if valid_id(&id) { Ok(id) } else { Err("T3 environment ID unavailable".into()) }
}
/// Whether an edit's path is in Life, on any drive, so a copy of it counts too. The open folder in it has its own place on the map.
/// A path that starts from the chat's folder is followed from each folder it ran in, one to a line, and one that leads to Life is
/// enough. When it can't be told where a path starts, one that names Life counts.
fn in_life(path: &str, folders: Option<&str>, home: &Life) -> Led {
    let life = &home.folders;
    let (mut start, mut rest) = steps(path);
    if rest.first().is_some_and(|s| s == "~") {
        start = Start::Top;
        rest.splice(..1, life[..life.len() - 1].iter().cloned());
    }
    let mut from = match start {
        Start::Folder => folders.iter().flat_map(|all| all.split('\n')).map(steps).filter(|(start, _)| *start != Start::Folder).collect(),
        start => vec![(start, vec![])],
    };
    if from.is_empty() { from.push((Start::Unknown, vec![])) }
    let own = |next: Option<&String>| next.is_some_and(|s| *s == home.open);
    // Windows calls Garden-Club GARDEN~1 for short, or another folder that starts that way. Windows says which, if it's there.
    let short = Cell::new(false);
    let known = from.iter().all(|(start, _)| *start == Start::Top);
    let there: Vec<bool> = from.into_iter().map(|(start, from)| {
        let mut all: Vec<&String> = vec![];
        for step in from.iter().chain(&rest) {
            if step == ".." { all.pop(); } else { all.push(step) }
        }
        if start == Start::Top {
            let next = all.get(life.len()).copied();
            let ours = own(next) || next.is_some() && next == home.short.as_ref();
            if !ours && next.is_some_and(|s| s.starts_with(&home.start)) { short.set(true) }
            all.len() >= life.len() && all.iter().zip(life).zip(&home.others).all(|((a, b), other)| *a == b || Some(*a) == other.as_ref()) && !ours
        } else {
            all.iter().enumerate().any(|(i, s)| **s == home.name && !own(all.get(i + 1).copied()))
        }
    }).collect();
    match there.contains(&true) {
        false => Led::Elsewhere,
        // From one of the folders the chat ran in is enough. Where it was then, nothing on the disk can say now.
        true if known && !short.get() => Led::Life,
        _ => Led::Perhaps,
    }
}

/// The edits that name a path with "life" in it, or a link that could spell it in numbers, which in_life() then follows, and the ones T3 hasn't finished.
/// The first read goes chat by chat through T3's own index, by the edits' own chats: one can be there before its chat is. After that, only new records are read, with some overlap for a
/// record finished after it was first saved. T3 fills in an edit where it stands, so one that isn't finished is read again
/// until it is, however many records came after it.
/// One edit can change several files, or move one: `fileName` is only the first. Every path of it counts, and its text never does.
fn wrote(last: i64, unfinished: &BTreeSet<i64>) -> String {
    let mut from = vec![if last == 0 {
        "(WITH RECURSIVE x(id) AS (SELECT min(thread_id) FROM orchestration_v2_projection_turn_items UNION ALL
 SELECT (SELECT min(thread_id) FROM orchestration_v2_projection_turn_items WHERE thread_id>x.id) FROM x WHERE x.id IS NOT NULL) SELECT id FROM x) x
 CROSS JOIN orchestration_v2_projection_turn_items i ON i.thread_id=x.id AND i.type='file_change' WHERE 1"
            .to_owned()
    } else {
        format!(
            "orchestration_v2_projection_turn_items i WHERE i.rowid>{} AND i.type='file_change'",
            last - 500
        )
    }];
    if !unfinished.is_empty() {
        let ids = unfinished.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        from.push(format!("json_each('[{ids}]') o CROSS JOIN orchestration_v2_projection_turn_items i ON i.rowid=o.value AND i.type='file_change' WHERE 1"));
    }
    let from = from.join(" UNION ALL SELECT i.rowid,i.thread_id,i.status,i.payload_json FROM ");
    let at = |field: &str| format!("json_extract(i.payload_json,'$.{field}')");
    let [name, path, old] = ["fileName", "changes[0].path", "changes[0].oldPath"].map(at);
    // It's at least 1, so the read after one that found no records at all isn't taken for the first.
    // Most edits are of one file outside Life, so they get a quick look, and only the others have each path gone through.
    format!(
        "
UNION ALL SELECT 'wrote_to',max(coalesce(max(rowid),0),1),NULL{} FROM orchestration_v2_projection_turn_items
UNION ALL SELECT DISTINCT 'wrote',id,e.thread_id,paths,
  {},at{}
 FROM (SELECT i.id AS at,CASE WHEN i.status IN ('pending','running','waiting') THEN i.id END AS id,i.thread_id,
  CASE WHEN json_array_length(i.payload_json,'$.changes')>1
   OR instr(lower(coalesce({name},'')||' '||coalesce({path},'')||' '||coalesce({old},'')),'life')>0
   OR {name} LIKE 'file:%' OR {path} LIKE 'file:%' OR {old} LIKE 'file:%'
  THEN (SELECT group_concat(v,char(10)) FROM (
   SELECT {name} AS v UNION ALL SELECT json_extract(i.payload_json,c.fullkey||f.column1)
    FROM json_each(i.payload_json,'$.changes') c CROSS JOIN (VALUES('.path'),('.oldPath')) f WHERE typeof(c.key)='integer')
   WHERE instr(lower(v),'life')>0 OR v LIKE 'file:%') END AS paths
  FROM (SELECT i.rowid AS id,i.thread_id,i.status,i.payload_json FROM {from}) i) e
 WHERE paths IS NOT NULL OR id IS NOT NULL",
        ",NULL".repeat(13),
        worked_in("e.thread_id"),
        ",NULL".repeat(10)
    )
}
/// Every folder a chat has worked in, one to a line.
pub(super) fn worked_in(chat: &str) -> String {
    format!(
        "(SELECT group_concat(f,char(10)) FROM (
   SELECT coalesce(nullif(json_extract(t.payload_json,'$.worktreePath'),''),p.workspace_root) AS f
    FROM orchestration_v2_projection_threads t LEFT JOIN projection_projects p ON p.project_id=t.project_id WHERE t.thread_id={chat}
   UNION SELECT json_extract(x.payload_json,'$.cwd') FROM orchestration_v2_projection_provider_sessions x WHERE x.thread_id={chat}
   UNION SELECT json_extract(x.payload_json,'$.cwd') FROM orchestration_v2_projection_checkpoint_scopes x WHERE x.thread_id={chat}))"
    )
}

#[derive(Default)]
pub(super) struct History {
    /// The settings its private chats were picked under.
    policy: Option<String>,
    run_versions: HashMap<String, u64>,
    session_times: HashMap<String, u64>,
    /// The deleted chats, by ID. They aren't shown, but the helpers under one still follow the chats over it.
    gone: BTreeMap<String, Vec<Option<String>>>,
    metadata_cursors: [i64; 3],
    rows: BTreeMap<String, Vec<Option<String>>>,
    machine: String,
    private_chats: HashSet<String>,
    /// The ones among them that changed or opened a file in Life, or worked there, now or before. None until the list has been read.
    remembered: Option<remembered::Remembered>,
    cursor: i64,
    ends: Vec<Option<String>>,
    homes: BTreeMap<String, String>,
    generation: u64,
    agents: BTreeMap<i64, Agent>,
    changes: i64,
    wrote: i64,
    unfinished: BTreeSet<i64>,
    guessed: BTreeSet<String>,
    waiting: BTreeSet<i64>,
    links: Vec<Link>,
    // The previous batch already has its files in ID order. Only build a
    // mutable index if a checkpoint or a picture actually adds a row.
    ordered: Vec<Arc<Thing>>,
    files: HashMap<String, Arc<Thing>>,
    paths: Arc<HashMap<String, String>>,
}
impl History {
    fn file(&self, id: &str) -> Option<&Arc<Thing>> {
        if self.ordered.is_empty() {
            self.files.get(id)
        } else {
            self.ordered.binary_search_by(|t| t.id.as_str().cmp(id)).ok().map(|i| &self.ordered[i])
        }
    }
    fn insert(&mut self, id: String, t: Arc<Thing>) {
        if !self.ordered.is_empty() {
            self.files.extend(self.ordered.drain(..).map(|t| (t.id.clone(), t)));
        }
        self.files.insert(id, t);
    }
}
impl From<&Batch> for History {
    fn from(b: &Batch) -> Self {
        Self {
            policy: b.policy.clone(),
            machine: b.machine.clone(),
            rows: b.chat_rows.clone(),
            metadata_cursors: b.metadata_cursors,
            run_versions: b.run_versions.clone(),
            session_times: b.session_times.clone(),
            gone: b.gone.clone(),
            private_chats: b.private_chats.clone(),
            remembered: b.remembered.clone(),
            cursor: b.cursor,
            ends: b.ends.clone(),
            homes: b.homes.clone(),
            generation: b.generation,
            agents: b.agents.clone(),
            changes: b.changes,
            wrote: b.wrote,
            unfinished: b.unfinished.clone(),
            guessed: b.guessed.clone(),
            waiting: b.waiting.clone(),
            paths: b.paths.clone(),
            links: b
                .links
                .iter()
                .filter(|l| l.kind == "messaged")
                .cloned()
                .collect(),
            files: HashMap::new(),
            ordered: b
                .things
                .iter()
                .filter(|t| matches!(t.kind, "change" | "picture"))
                .cloned()
                .collect(),
        }
    }
}

impl History {
    /// This chat changed a file that is in Life, or could be. The first stays true whatever happens to the record of it, so it's
    /// remembered for good. A guess isn't, or an ordinary chat could stay hidden for ever.
    fn led(&mut self, tid: &str, to: Led) {
        if to == Led::Elsewhere { return }
        let id = format!("chat:{}:{tid}", self.machine);
        if to == Led::Life {
            let list = self.remembered.get_or_insert_default();
            if list.ids.insert(id.clone()) { list.saved = false }
        }
        self.private_chats.insert(id);
    }
}

/// The folders in a "life" that a chat has worked in. T3 writes a session's folder when a turn starts, and a checkpoint's in a turn, and
/// keeps both. So something was said there, and a chat that was only opened in Life isn't one of these.
fn worked(scopes: i64) -> String {
    let from = |table: &str, more: &str| format!("
UNION ALL SELECT DISTINCT 'worked',x.thread_id,json_extract(x.payload_json,'$.cwd'){}
 FROM orchestration_v2_projection_{table} x WHERE x.thread_id IS NOT NULL{more}
 AND instr(lower(replace(json_extract(x.payload_json,'$.cwd'),'\\','/')||'/'),'/life/')>0", ",NULL".repeat(13));
    from("provider_sessions", "") + &from("checkpoint_scopes", &format!(" AND x.rowid>{scopes}"))
}

fn change(h: &mut History, row: &[Option<String>], life: &Life) -> Read<()> {
    h.changes = h
        .changes
        .max(value(row, 1)?.parse::<i64>().map_err(|_| INVALID)?);
    let tid = value(row, 2)?;
    let path = value(row, 4)?.replace('\\', "/");
    // A checkpoint's paths start from the chat's folder, so a project's own "life" folder isn't Life. One that climbs out and
    // names Life counts wherever it leads.
    let climbs = path.split('/').any(|s| s == "..");
    let mut to = in_life(&path, row[8].as_deref(), life);
    if climbs { to = to.max(in_life(&path, None, life)) }
    if to != Led::Elsewhere {
        h.led(tid, to);
        return Ok(());
    }
    // Only a ready one of a chat that's still there has files to show. The others can still tell who's private.
    if row[9].as_deref() != Some("1")
        || !valid_id(tid)
        || path.contains(':')
        || path
            .split('/')
            .any(|s| s.starts_with('.') || s.eq_ignore_ascii_case(&life.name) || !safe(s))
    {
        return Ok(());
    }
    let name = path.rsplit('/').next().ok_or(INVALID)?;
    let state = match row[5].as_deref() {
        Some("modified") => "modified",
        Some("added") => "added",
        Some("deleted") => "deleted",
        _ => "changed",
    };
    let at = date(value(row, 3)?)?;
    let parent = format!("chat:{}:{tid}", h.machine);
    let id = format!(
        "change:{:016x}",
        tree::path_key(&format!("{parent}/{path}"))
    );
    let roots: Vec<String> = [&row[6], &row[7]].into_iter().flatten().filter(|r| !r.is_empty()).map(|r| format!("{r}/{path}")).collect();
    if rocker::image(name) {
        let (tid, state) = (tid.to_owned(), if state == "changed" { "modified" } else { state });
        if !roots.is_empty() && state != "deleted" {
            let places = roots.join("\n").replace('\\', "/");
            picture(h, &tid, &places, state, at, "T3 ready checkpoint thread_id and files[].path");
        }
        return Ok(());
    }
    if rocker::picture(name) {
        return Ok(());
    }
    if !roots.is_empty() {
        Arc::make_mut(&mut h.paths).insert(id.clone(), roots.join("\n"));
    }
    if h.file(&id).is_none_or(|t| t.time < at) {
        h.insert(
            id.clone(),
            Arc::new(Thing {
                id,
                parent: Some(parent),
                kind: "change",
                name: name.into(),
                state,
                source: "t3".into(),
                time: at,
                proof: "T3 ready checkpoint thread_id and files[].path",
                facts: vec![],
            }),
        );
    }
    Ok(())
}

#[derive(serde::Deserialize, Default, Clone)]
pub(super) struct Privacy {
    pub prefixes: Vec<String>,
    pub keep: Vec<String>,
    /// Earlier settings didn't specify the protected folder. Keep their default
    /// when loading those records. A fresh profile has no protected folder.
    #[serde(default = "legacy_folder")]
    folder: Option<String>,
    /// One folder in there that isn't private.
    #[serde(default)]
    open_inside: Option<String>,
}
fn legacy_folder() -> Option<String> { Some("Life".into()) }
/// No file on Windows can have this in its name, so it stands for "no folder".
const NONE: &str = "<>";
impl Privacy {
    /// The private folder's name.
    pub fn folder(&self) -> &str { self.folder.as_deref().unwrap_or(NONE) }
    pub fn has_folder(&self) -> bool { self.folder.is_some() }
    pub fn folder_stamp(&self) -> String {
        records::checksum(format!("{RULES}\n{}\n{}", self.folder(), self.open_inside()).as_bytes())
    }
    pub fn private_path(&self, home: &Path, path: &str) -> bool {
        let Some(folder) = &self.folder else { return false };
        let path = path.trim_start_matches(r"\\?\").replace('\\', "/").to_lowercase();
        let root = norm(&home.join(folder));
        if path.split('/').any(|p| p.trim_end() == "..") { return true }
        let normalized = path.split('/').map(|s| s.trim_end_matches([' ', '.']))
            .filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
        normalized == root || normalized.strip_prefix(&root).is_some_and(|p| p.starts_with('/'))
    }
    fn open_inside(&self) -> String { self.open_inside.as_deref().unwrap_or(NONE).to_lowercase() }
    /// T3's records are searched for it in SQL, which only knows small letters from A to Z.
    fn usable(&self) -> bool {
        [&self.folder, &self.open_inside].into_iter().flatten().all(|n| {
            !n.trim().is_empty() && *n == n.trim().trim_end_matches('.') && n.is_ascii() && !n.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\'']) && !n.chars().any(char::is_control)
        })
    }
    /// A question for T3's records that names the folder "life" asks for this one.
    pub fn named(&self, sql: &str) -> String {
        let own = self.folder().to_lowercase();
        sql.replace("'/life/'", &format!("'/{own}/'")).replace("'life'", &format!("'{own}'"))
    }
    pub fn topic(&self, name: &str) -> bool {
        let name = name.trim().to_lowercase();
        self.prefixes
            .iter()
            .any(|s| !s.is_empty() && name.starts_with(&s.to_lowercase()))
    }
}
/// Where the settings were before the map had a folder of its own for them. They stay there on a PC that has that folder.
fn older(home: &Path) -> PathBuf { home.join("Projects/pc-map/.cache") }
pub(super) fn settings(home: &Path) -> PathBuf {
    let old = older(home);
    // One that can't be looked at counts as there.
    if old.try_exists().unwrap_or(true) { return old.join("privacy.json") }
    let dir = remembered::folder(home);
    let previous = dir.with_file_name("PC map").join("privacy.json");
    if previous.try_exists().unwrap_or(true) { previous } else { dir.join("privacy.json") }
}

/// Says that this PC has had settings, in two places, so losing one file or one folder never makes it look like a new PC.
const USED: &str = "private-names-used.txt";
static USING: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());
fn marks(home: &Path) -> [PathBuf; 2] { [remembered::folder(home), remembered::second_folder(home)].map(|d| d.join(USED)) }
fn mark(home: &Path) {
    if USING.lock().unwrap_or_else(|e| e.into_inner()).contains(home) { return }
    let mut done = true;
    for p in marks(home) {
        if p.is_file() { continue }
        let text = "This PC has had settings that say which chats are private. If those are ever missing, the map hides every chat's name.\r\n";
        done &= p.parent().is_some_and(|d| fs::create_dir_all(d).is_ok()) && fs::write(&p, text).is_ok();
    }
    // Tried again at the next read if it couldn't be written.
    if done { USING.lock().unwrap_or_else(|e| e.into_inner()).insert(home.into()); }
    else { remembered::say(home, "It couldn't be noted that this PC has settings for private chats. It's tried again at every read.") }
}
/// Whether this PC has ever had settings, or could have. Only a PC that never did may show names without any.
fn had_settings(home: &Path) -> bool {
    let there = |p: &Path| p.try_exists().unwrap_or(true);
    USING.lock().unwrap_or_else(|e| e.into_inner()).contains(home)
        || there(&older(home))
        || marks(home).iter().any(|p| there(p) || p.parent().is_some_and(|d| there(&d.with_file_name("PC map").join(USED))))
        || ["last.json", "last.map", "laptop.json", "private-opened.json"].iter()
            .any(|f| there(&remembered::folder(home).with_file_name("PC map").join(f)))
        // Only maps from before the note was made wrote these, and all of those had settings.
        || ["last.json", "laptop.json"].iter().any(|f| there(&remembered::folder(home).join(f)))
        || remembered::any(home)
}

/// A save can leave the settings unreadable for an instant. Never retire
/// previously verified names on that first miss.
pub(super) fn checked_policy(home: &Path, had_rules: bool) -> Read<(String, Privacy)> {
    let first = policy(home);
    if first.is_ok() || !had_rules { return first }
    std::thread::sleep(Duration::from_secs(1));
    policy(home)
}

pub(super) fn policy(home: &Path) -> Read<(String, Privacy)> {
    let result = read_policy(home);
    folders::remember(home, result.as_ref().ok().map(|(_, p)| p));
    result
}

fn read_policy(home: &Path) -> Read<(String, Privacy)> {
    let path = settings(home);
    // Mark even unreadable, oversized or malformed files before returning.
    if path.try_exists().unwrap_or(true) { mark(home) }
    if fs::metadata(&path).is_ok_and(|m| m.len() > 16 * 1024 * 1024) {
        return Err("Private topic settings unreadable".into());
    }
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        // Nobody has ever said that anything here is private. A file that's there but empty can't be read, so no text at all means only this.
        Err(e) if e.kind() == io::ErrorKind::NotFound && !had_settings(home) => return Ok((String::new(), Privacy::default())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            mark(home);
            return Err("Private topic settings missing".into());
        }
        Err(_) => { return Err("Private topic settings missing".into()) }
    };
    let policy = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok().filter(Privacy::usable).ok_or("Private topic settings unreadable")?;
    Ok((text, policy))
}

fn protect(b: &mut Batch, _folders: &HashSet<String>, policy: &Privacy) {
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    let life: HashSet<_> = b
        .things
        .iter()
        .filter(|t| t.parent.as_deref() == Some("life"))
        .map(|t| t.id.clone())
        .collect();
    for t in &b.things {
        if !t.id.starts_with("chat:") {
            continue;
        }
        if policy.topic(&t.name) || t.parent.as_ref().is_some_and(|p| life.contains(p)) {
            b.private_chats.insert(t.id.clone());
        }
        if let Some(p) = t.parent.as_deref() {
            children.entry(p).or_default().push(&t.id);
        }
    }
    // A chat that a private one opened is private too, unless it was opened in a project of its own.
    let open: HashSet<&str> = b
        .things
        .iter()
        .filter(|t| matches!(t.parent.as_deref(), Some("projects" | "tools")) && t.kind == "project" && t.name != "Projects")
        .map(|t| t.id.as_str())
        .collect();
    let own: HashSet<&str> = b
        .things
        .iter()
        .filter(|t| t.id.starts_with("chat:") && t.parent.as_deref().is_some_and(|p| open.contains(p)))
        .map(|t| t.id.as_str())
        .collect();
    for link in b.links.iter().filter(|l| {
        matches!(l.kind, "alternate parent" | "spawned by" | "started by")
            && !own.contains(l.from.as_str())
    }) {
        children.entry(&link.to).or_default().push(&link.from);
    }
    let mut work: Vec<_> = b.private_chats.iter().cloned().collect();
    while let Some(id) = work.pop() {
        if let Some(list) = children.get(id.as_str()) {
            for &kid in list {
                if b.private_chats.insert(kid.into()) {
                    work.push(kid.into());
                }
            }
        }
    }
    for t in &mut b.things {
        if !t.id.starts_with("chat:") {
            continue;
        }
        let t = Arc::make_mut(t);
        if b.private_chats.contains(&t.id) {
            if !policy.keep.contains(&t.name) {
                t.name = "Private chat".into();
            }
            if !t
                .parent
                .as_ref()
                .is_some_and(|p| life.contains(p) || b.private_chats.contains(p))
            {
                t.parent = Some("life".into());
                t.proof = "Private working folder, file, family or local topic";
            }
        }
    }
}

// The active-shell index covers these keys even on a busy WAL. Keep only
// metadata from the last complete read and replace changed or live rows.
// Always re-read an old active run or pending request so its end is seen.
fn changed_threads(b: &mut Batch, now: &mut rocker::Moment, prior: &mut History) -> Read<(String, Vec<String>)> {
    // Run corrections can leave the parent thread's updated_at unchanged.
    // The covering status index catches those without fetching run payloads.
    let mut changed = HashSet::new();
    let runs=now.rows(c"SELECT thread_id,group_concat(rowid || ':' || status) FROM orchestration_v2_projection_runs INDEXED BY orchestration_v2_projection_runs_thread_status_idx GROUP BY thread_id")?;
    for row in runs {
        let id = value(&row, 0)?;
        if !valid_id(id) {
            return Err("unsupported thread ID".into());
        }
        let mut hash = DefaultHasher::new();
        row[1].hash(&mut hash);
        let version = hash.finish();
        if prior.run_versions.remove(id) != Some(version) {
            changed.insert(id.to_owned());
        }
        b.run_versions.insert(id.to_owned(), version);
    }
    changed.extend(prior.run_versions.drain().map(|(id, _)| id));
    // T3 keeps a session's row when the session moves to another folder or another chat, and moves its time.
    for row in now.rows(c"SELECT rowid,thread_id,updated_at FROM orchestration_v2_projection_provider_sessions WHERE thread_id IS NOT NULL")? {
        let (id, thread) = (value(&row, 0)?, value(&row, 1)?);
        if !valid_id(thread) {
            return Err("unsupported thread ID".into());
        }
        let mut hash = DefaultHasher::new();
        row[1..].hash(&mut hash);
        let time = hash.finish();
        if prior.session_times.get(id) != Some(&time) {
            changed.insert(thread.to_owned());
        }
        b.session_times.insert(id.to_owned(), time);
    }
    if prior.rows.is_empty() {
        return Ok(Default::default());
    }
    let [scopes, sessions, runs] = prior.metadata_cursors;
    // T3 moves the time when it renames an archived chat, too. Looking at every archived chat reads all their records, about
    // 40 ms, so ask T3's index of projects and times for those touched since a day before the newest one already read, or
    // since yesterday if that one says it's from the future. A chat can outlive its project's row, so the projects of the
    // chats already read are asked for as well.
    let since = prior.rows.values().filter_map(|r| r[6].as_deref()).max()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| (t.to_utc().min(chrono::Utc::now()) - chrono::TimeDelta::days(1)).format("%Y-%m-%dT%H:%M:%S").to_string())
        .unwrap_or_default();
    let homes: HashSet<_> = prior.rows.values().filter_map(|r| r[4].as_deref()).filter(|p| valid_id(p)).collect();
    let homes = serde_json::to_string(&homes).map_err(|_| INVALID)?;
    let sql=CString::new(format!("SELECT thread_id,project_id,updated_at,0,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json,'$.pinnedAt') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json,'$.settledOverride') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json,'$.settledAt') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json,'$.lineage.parentThreadId') END
      FROM orchestration_v2_projection_threads
      WHERE deleted_at IS NULL AND archived_at IS NULL
      UNION ALL SELECT t.thread_id,t.project_id,t.updated_at,3,NULL,NULL,NULL,NULL
      FROM (SELECT project_id FROM projection_projects UNION SELECT value FROM json_each('{homes}')) p
      CROSS JOIN orchestration_v2_projection_threads t ON t.project_id=p.project_id AND t.updated_at>'{since}'
      WHERE t.deleted_at IS NULL AND t.archived_at IS NOT NULL
      UNION ALL SELECT thread_id,NULL,NULL,1,NULL,NULL,NULL,NULL FROM orchestration_v2_projection_threads WHERE deleted_at IS NOT NULL
      UNION ALL SELECT thread_id,NULL,NULL,2,NULL,NULL,NULL,NULL FROM orchestration_v2_projection_checkpoint_scopes WHERE rowid>{scopes}
      UNION ALL SELECT thread_id,NULL,NULL,2,NULL,NULL,NULL,NULL FROM orchestration_v2_projection_provider_sessions WHERE rowid>{sessions}
      UNION ALL SELECT thread_id,NULL,NULL,2,NULL,NULL,NULL,NULL FROM orchestration_v2_projection_runs WHERE rowid>{runs}")).map_err(|_|INVALID)?;
    let rows = now.rows(&sql)?;
    let mut active = HashSet::new();
    let (mut dropped, mut deleted) = (vec![], HashSet::new());
    for row in rows {
        let id = value(&row, 0)?;
        if !valid_id(id) {
            return Err("unsupported thread ID".into());
        }
        if value(&row, 3)? == "1" {
            prior.rows.remove(id);
            if !prior.gone.contains_key(id) { dropped.push(id.to_owned()) }
            deleted.insert(id.to_owned());
            continue;
        }
        if value(&row, 3)? == "2" {
            changed.insert(id.to_owned());
            continue;
        }
        if value(&row, 3)? == "3" {
            if prior.rows.get(id).is_none_or(|old| old[4] != row[1] || old[5].is_none() || old[6] != row[2]) {
                changed.insert(id.to_owned());
            }
            continue;
        }
        let settled = match row[5].as_deref() {
            Some("active") => false,
            Some("settled") => true,
            _ => row[6].is_some(),
        };
        if prior.rows.get(id).is_none_or(|old| {
            old[4] != row[1]
                || old[6] != row[2]
                || old[5].is_some()
                || old[7] != row[4]
                || old[8].is_some() != settled
                || old[3] != row[7]
                || old[9].as_deref() != Some("0:0")
                || matches!(
                    old[10].as_deref(),
                    Some("queued" | "preparing" | "starting" | "running" | "waiting")
                )
        }) {
            changed.insert(id.to_owned());
        }
        active.insert(id.to_owned());
    }
    prior.gone.retain(|id, _| deleted.contains(id));
    for (id, row) in &prior.rows {
        if row[5].is_none() && !active.contains(id) {
            changed.insert(id.clone());
        }
    }
    for id in &changed {
        prior.rows.remove(id);
    }
    if std::env::var_os("PC_MAP_TIMING").is_some() {
        eprintln!("T3 refreshed thread metadata {}", changed.len());
    }
    let ids = serde_json::to_string(&changed).map_err(|_| INVALID)?;
    Ok((format!(
        " AND t.thread_id IN (SELECT value FROM json_each('{ids}') UNION SELECT thread_id FROM active_runs UNION SELECT target FROM requests)"
    ), dropped))
}

pub(super) fn read(
    b: &mut Batch,
    path: &Path,
    home: &Path,
    roots: &Roots,
    born: Option<i64>,
    prior: History,
) -> Read<()> {
    let (id, time) = (b.id.clone(), b.time);
    if let Some(prior) = read_on(b, path, home, roots, born, prior)? {
        *b = Batch { reader: b.reader.take(), ..Batch::at(&id, time) };
        read_on(b, path, home, roots, born, prior)?;
    }
    Ok(())
}

/// The last record of each table that is read on from its number, and what now has the number that was the last one before.
/// T3 clears out a deleted chat's records a moment after it's deleted, and a new record gets the highest number plus one. So if the
/// last one is gone, a new one can have a number that was already read, and only then.
fn ends(before: &[Option<String>]) -> String {
    [("messages", "created_at"), ("turn_items", "json_extract(payload_json,'$.id')"), ("checkpoints", "''"),
     ("checkpoint_scopes", "json_extract(payload_json,'$.id')"), ("subagents", "subagent_id")].iter().enumerate().map(|(i, (table, own))| {
        let row = format!("SELECT rowid||' '||coalesce(thread_id,'')||' '||coalesce({own},'') FROM orchestration_v2_projection_{table}");
        let at = before.get(i).and_then(|r| r.as_deref()?.split(' ').next()?.parse::<i64>().ok()).unwrap_or(0);
        format!("SELECT ({row} ORDER BY rowid DESC LIMIT 1),({row} WHERE rowid={at})")
    }).collect::<Vec<_>>().join(" UNION ALL ")
}

/// Reads on from what the last read left. If a number it would read on from was given out again, a project has another folder,
/// or a guess about a chat no longer holds, nothing is made of this read, and what to start a whole one from comes back. In the
/// last case, the chat's helpers were hidden with it, and its files left out.
fn read_on(
    b: &mut Batch,
    path: &Path,
    home: &Path,
    roots: &Roots,
    born: Option<i64>,
    mut prior: History,
) -> Read<Option<History>> {
    let machine = machine(home)?;
    b.generation = system::identity(path)?;
    let (text, policy) = policy(home)?;
    // The settings can change after collect() compared them and before they're read here. A chat that was private under
    // the ones before would then have stayed private for good.
    let ruled = prior.policy.as_ref().is_none_or(|was| *was == text);
    if prior.machine != machine || prior.generation != b.generation || !ruled {
        prior = History {
            machine: machine.clone(),
            remembered: prior.remembered,
            ..Default::default()
        }
    }
    match &mut prior.remembered {
        Some(list) => list.look(home)?,
        none => *none = Some(remembered::Remembered::load(home)?),
    }
    prior.private_chats.extend(prior.remembered.iter().flat_map(|list| list.ids.iter().cloned()));
    b.machine = machine.clone();
    b.policy = Some(text);
    let mut folders = HashSet::new();
    let matches: HashMap<_, _> = roots.iter().map(|(id, p)| (norm(p), id.as_str())).collect();
    let send_filter = if prior.cursor > 0 {
        format!(" AND rowid>{}", prior.cursor)
    } else {
        String::new()
    };
    let file_filter = if prior.changes > 0 {
        let ids = prior.waiting.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        format!(" AND (c.rowid>{} OR c.rowid IN ({ids}))", prior.changes)
    } else {
        String::new()
    };
    let not_ready = format!(
        " UNION ALL SELECT 'waiting',c.rowid{} FROM orchestration_v2_projection_checkpoints c WHERE c.status IN ('missing','error'){file_filter}",
        ",NULL".repeat(14)
    );
    let max_agent = prior.agents.keys().next_back().copied().unwrap_or(0);
    let live = prior
        .agents
        .iter()
        .filter(|(_, a)| {
            !matches!(
                a.status.as_str(),
                "completed" | "failed" | "cancelled" | "interrupted"
            )
        })
        .map(|(id, _)| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let filter = if max_agent == 0 {
        "1".to_string()
    } else {
        format!("s.rowid>{max_agent} OR s.rowid IN ({live})")
    };
    // T3 can write between two queries. Each would see its own moment then, and a row that one of them just missed would count
    // as read by the next. So all of them see the same one, and it ends before anything is made of the rows.
    let mut now = rocker::Moment::begin(b, path, b.generation)?;
    let first = prior.rows.is_empty();
    for (i, row) in now.rows(&CString::new(ends(&prior.ends)).map_err(|_| INVALID)?)?.into_iter().enumerate() {
        if prior.ends.get(i).is_some_and(|was| was.is_some() && *was != row[1]) {
            now.end(b)?;
            return Ok(Some(History { machine, generation: b.generation, remembered: prior.remembered, unfinished: prior.unfinished, ..Default::default() }));
        }
        b.ends.push(row[0].clone());
    }
    let (thread_filter, dropped) = changed_threads(b, &mut now, &mut prior)?;
    // A chat's own record doesn't change when its project's folder does, or when its project comes after it. But what it may
    // show, and where its files are, follow from that folder. The chats here now are the ones that aren't read again.
    for row in now.rows(c"SELECT project_id,workspace_root FROM projection_projects")? {
        b.homes.insert(value(&row, 0)?.to_owned(), row[1].clone().unwrap_or_default());
    }
    let late = |id: &String| !prior.homes.contains_key(id) && prior.rows.values().chain(prior.gone.values()).any(|r| r[4].as_ref() == Some(id));
    let moved = !first && (prior.homes.iter().any(|(id, was)| b.homes.get(id) != Some(was)) || b.homes.keys().any(late));
    // The first read takes every deleted chat, and later ones those deleted since.
    if first || !dropped.is_empty() {
        let mut sql = policy.named(ASK).replace("t.deleted_at IS NULL", "t.deleted_at IS NOT NULL");
        if !first {
            let ids = serde_json::to_string(&dropped).map_err(|_| INVALID)?;
            sql.push_str(&format!(" AND t.thread_id IN (SELECT value FROM json_each('{ids}'))"));
        }
        for row in now.rows(&CString::new(sql).map_err(|_| INVALID)?)? {
            if row[0].as_deref() != Some("project") {
                prior.gone.insert(value(&row, 1)?.to_owned(), row);
            }
        }
    }
    let ask = CString::new(format!(
        "{}{thread_filter}{ACTIVITY}{SENDERS}{send_filter}{}{file_filter}{not_ready}{}{}{}{AGENTS}{filter}",
        policy.named(ASK),
        policy.named(CHANGES).replace("FOLDERS", &worked_in("c.thread_id")),
        policy.named(&worked(prior.metadata_cursors[0])),
        policy.named(&wrote(prior.wrote, &prior.unfinished)),
        policy.named(&opened::new(home, b.generation, prior.wrote, &prior.unfinished)),
    ))
    .map_err(|_| INVALID)?;
    let rows = now.rows(&ask)?;
    now.end(b)?;
    let mut activity = BTreeMap::<String, (String, String, String)>::new();
    let mut awaits = HashSet::new();
    let mut pairs: BTreeMap<(String, String), i64> = std::mem::take(&mut prior.links)
        .into_iter()
        .map(|l| ((l.from, l.to), l.time))
        .collect();
    b.cursor = prior.cursor;
    let mut agents = std::mem::take(&mut prior.agents);
    let life = Life::of(home, &policy);
    for row in rows {
        match value(&row, 0)? {
            "cursors" => {
                for (i, n) in b.metadata_cursors.iter_mut().enumerate() {
                    *n = value(&row, i + 1)?.parse().map_err(|_| INVALID)?;
                }
            }
            "folder" | "private" | "chat" => {
                prior.rows.insert(value(&row, 1)?.to_owned(), row);
            }
            "project" => project(b, &row, &matches, home, &policy)?,
            "activity" => {
                let k = format!("chat:{machine}:{}", value(&row, 1)?);
                let item = (
                    row[3].clone().unwrap_or_default(),
                    value(&row, 4)?.to_owned(),
                    value(&row, 2)?.to_owned(),
                );
                let last = activity.entry(k).or_default();
                if item > *last {
                    *last = item
                }
            }
            // Its turn is over, but a job it started is still going, and it carries on when that ends.
            "awaits" => {
                awaits.insert(format!("chat:{machine}:{}", value(&row, 1)?));
            }
            "waiting" => {
                b.waiting.insert(value(&row, 1)?.parse().map_err(|_| INVALID)?);
            }
            "changed" => change(&mut prior, &row, &life)?,
            "wrote_to" => b.wrote = value(&row, 1)?.parse().map_err(|_| INVALID)?,
            // Only which chat it was is kept, never the path.
            "wrote" => {
                let to = leads(&row, &life);
                // It's looked at again until it has ended and it's known where its path starts. Its chat can come later.
                if row[1].is_some() || to == Led::Perhaps {
                    b.unfinished.insert(value(&row, 5)?.parse().map_err(|_| INVALID)?);
                }
                if to == Led::Perhaps { b.guessed.insert(value(&row, 2)?.to_owned()); }
                prior.led(value(&row, 2)?, to);
            }
            // It can move out of Life, and what was said there stays private. A folder that only looks like Life hides it as long
            // as it's there, and isn't remembered.
            "worked" => if in_life(value(&row, 2)?, None, &life) == Led::Life { prior.led(value(&row, 1)?, Led::Life) },
            "member" => {
                let id = value(&row, 1)?.parse::<i64>().map_err(|_| INVALID)?;
                if let Some(mut a) = agents.remove(&id) {
                    if a.owner == format!("chat:{machine}:{}", value(&row, 2)?) {
                        a.status = value(&row, 3)?.into();
                        b.agents.insert(id, a);
                    }
                }
            }
            "agent" => agent_row(b, &row)?,

            "sent" => {
                b.cursor = b
                    .cursor
                    .max(value(&row, 1)?.parse::<i64>().map_err(|_| INVALID)?);
                if let (Some(from), Some(to), Some(at)) = (&row[2], &row[3], &row[4]) {
                    if valid_id(from) && valid_id(to) {
                        let env = row[5]
                            .as_deref()
                            .filter(|s| valid_id(s))
                            .unwrap_or(&machine);
                        let last = pairs
                            .entry((format!("chat:{env}:{from}"), format!("chat:{machine}:{to}")))
                            .or_default();
                        *last = (*last).max(date(at)?);
                    }
                }
            }
            _ => return Err(INVALID.into()),
        }
    }
    let listed = |id: &String| prior.remembered.as_ref().is_some_and(|list| list.ids.contains(&format!("chat:{machine}:{id}")));
    if moved || prior.guessed.iter().any(|id| !b.guessed.contains(id) && !listed(id)) {
        // The whole read can fail, and T3 can delete an edit that this one found before the next.
        if let Some(list) = prior.remembered.as_mut().filter(|list| !list.saved) { list.save(home) }
        return Ok(Some(History { machine, generation: b.generation, remembered: prior.remembered, unfinished: std::mem::take(&mut b.unfinished), ..Default::default() }));
    }
    for (id, row) in &prior.rows {
        match value(row, 0)? {
            "private" => {
                prior.private_chats.insert(format!("chat:{machine}:{id}"));
            }
            "folder" => {
                folders.insert(format!("chat:{machine}:{id}"));
            }
            _ => (),
        }
        chat(b, row, born)?;
    }
    let mut deleted = HashSet::new();
    for row in prior.gone.values() {
        let id = format!("chat:{machine}:{}", value(row, 1)?);
        if value(row, 0)? == "private" {
            prior.private_chats.insert(id.clone());
        }
        chat(b, row, born)?;
        deleted.insert(id);
    }
    b.gone = prior.gone;
    b.chat_rows = prior.rows;
    for t in &mut b.things {
        let t = Arc::make_mut(t);
        if awaits.contains(&t.id) {
            t.add("awaits_own_job", true);
            t.state = with_own_job(t.state, true);
        }
        if t.kind != "helper" || t.fact("activity").is_none_or(|v| v.value != "inactive") {
            continue;
        }
        let Some((started, _, raw)) = activity.get(&t.id) else {
            continue;
        };
        let live = match raw.as_str() {
            "pending" => "starting",
            "running" => "running",
            "waiting" => "waiting",
            _ => continue,
        };
        t.facts
            .iter_mut()
            .find(|f| f.key == "activity")
            .unwrap()
            .value = live.into();
        t.add("activity_record", "T3 provider root_turn");
        if t.state == "waiting on him" {
            continue;
        }
        let after_start = chrono::DateTime::parse_from_rfc3339(started)
            .ok()
            .zip(born)
            .is_some_and(|(start, up)| start.timestamp_millis() >= up);
        if !after_start {
            t.state = "unknown";
            t.unknown(
                "state",
                "Provider activity predates the current T3 process or start is unknown",
            );
        } else {
            t.state = live
        }
    }
    join_agents(b);
    folders.extend(prior.ordered.iter().chain(prior.files.values()).filter_map(|t| t.parent.clone()));
    // Before anything is made of this read. T3 can delete the edit at any time after it, and the map can close or crash.
    if let Some(list) = prior.remembered.as_mut().filter(|list| !list.saved) {
        list.save(home);
        prior.private_chats.extend(list.ids.iter().cloned());
    }
    b.remembered = prior.remembered;
    b.private_chats = prior.private_chats;
    protect(b, &folders, &policy);
    b.things.retain(|t| !deleted.contains(&t.id));
    b.links.retain(|l| !deleted.contains(&l.from));
    for t in &mut b.things {
        // A deleted parent can't hold a private helper, so it goes under Life.
        if b.private_chats.contains(&t.id) && t.parent.as_ref().is_some_and(|p| deleted.contains(p))
        {
            let t = Arc::make_mut(t);
            t.parent = Some("life".into());
            t.proof = "Private working folder, file, family or local topic";
        }
    }
    let parents: HashMap<_, _> = b
        .things
        .iter()
        .filter_map(|t| Some((t.id.clone(), t.parent.clone()?)))
        .collect();
    let mut keep = HashSet::new();
    // An archived chat is still his: it's found by its name, in the list with the older ones.
    for t in b.things.iter() {
        let mut at = &t.id;
        while keep.insert(at.clone()) {
            let Some(p) = parents.get(at) else { break };
            at = p;
        }
    }
    b.things.retain(|t| keep.contains(&t.id));
    b.changes = prior.changes;
    let mut changes = prior.ordered;
    if !prior.files.is_empty() {
        changes = prior.files.into_values().collect();
        changes.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    }
    // Always check ownership under today's rules, even for an unchanged file.
    changes.retain(|t| t.parent.as_ref().is_some_and(|p| keep.contains(p) && !b.private_chats.contains(p)));
    // Project and logo paths come from this read. A shared layer is safe only
    // if every path is accounted for, including files whose owner disappeared.
    let paths = changes.iter().filter_map(|t| Some((&t.id, prior.paths.get(&t.id)?)));
    if b.paths.len() + paths.clone().count() == prior.paths.len()
        && b.paths.iter().all(|(k, v)| prior.paths.get(k) == Some(v))
    {
        b.paths = prior.paths;
    } else {
        Arc::make_mut(&mut b.paths).extend(paths.map(|(k, v)| (k.clone(), v.clone())));
    }
    b.things.extend(changes);
    let local = format!("chat:{machine}:");
    let foreign = |id: &str| id.starts_with("chat:") && !id.starts_with(&local);
    for ((from, to), time) in pairs {
        if (keep.contains(&from) || foreign(&from)) && keep.contains(&to) && from != to {
            b.links.push(Link {
                from,
                to,
                time,
                kind: "messaged",
                proof: "T3 senderThreadId or linkedSender, and thread_id",
                source: "t3".into(),
            });
        }
    }
    let mut remote = std::collections::BTreeSet::new();
    for p in b
        .things
        .iter()
        .filter_map(|t| t.parent.as_deref())
        .filter(|id| foreign(id))
    {
        remote.insert(p.to_owned());
    }
    for l in &b.links {
        if foreign(&l.from) {
            remote.insert(l.from.clone());
        }
        if foreign(&l.to) {
            remote.insert(l.to.clone());
        }
    }
    for id in remote {
        if parents.contains_key(&id) {
            continue;
        }
        b.thing(
            id,
            "unlinked",
            "remote_chat",
            "Chat on another machine",
            "unknown",
        )
        .proof = "T3 remote reference only";
    }
    Ok(None)
}

// Only identity and routing metadata is retained. Current status membership
// comes from a covering index. Changes and active delegations get full metadata.
#[derive(Clone)]
pub(super) struct Agent {
    owner: String,
    child: String,
    parent: Option<String>,
    status: String,
    updated: i64,
}
const AGENTS: &str = r#"
UNION ALL
SELECT 'member',rowid,thread_id,status,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL
 FROM orchestration_v2_projection_subagents INDEXED BY orchestration_v2_projection_subagents_settled_idx
UNION ALL
SELECT 'agent',s.rowid,s.thread_id,s.status,s.updated_at,s.started_at,s.child_thread_id,
 json_extract(s.payload_json,'$.remoteChild.threadId'),json_extract(s.payload_json,'$.remoteChild.environmentId'),
 parent.child_thread_id,NULL,NULL,NULL,NULL,NULL,NULL
 FROM orchestration_v2_projection_subagents s
 LEFT JOIN orchestration_v2_projection_subagents parent ON parent.subagent_id=s.parent_node_id
 WHERE "#;

fn agent_row(b: &mut Batch, row: &[Option<String>]) -> Read<()> {
    let key = value(row, 1)?.parse::<i64>().map_err(|_| INVALID)?;
    let remote = row[6].is_none();
    let tid = if remote {
        row[7].as_deref()
    } else {
        row[6].as_deref()
    };
    let Some(tid) = tid.filter(|s| valid_id(s)) else {
        return Ok(());
    };
    let machine = if remote { value(row, 8)? } else { &b.machine };
    if !valid_id(machine) {
        return Ok(());
    }
    let updated = date(value(row, 4)?)?;
    let child = format!("chat:{machine}:{tid}");
    let owner = format!("chat:{}:{}", b.machine, value(row, 2)?);
    let parent = row[9]
        .as_deref()
        .filter(|s| valid_id(s))
        .map(|s| format!("chat:{}:{s}", b.machine));
    b.agents.insert(
        key,
        Agent {
            owner,
            child,
            parent,
            status: value(row, 3)?.to_owned(),
            updated,
        },
    );
    Ok(())
}

fn join_agents(b: &mut Batch) {
    let mut latest = BTreeMap::<String, (i64, Agent)>::new();
    for (&key, a) in &b.agents {
        if latest
            .get(&a.child)
            .is_none_or(|(k, v)| (v.updated, *k) < (a.updated, key))
        {
            latest.insert(a.child.clone(), (key, a.clone()));
        }
    }
    let index: HashMap<_, _> = b
        .things
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i))
        .collect();
    let local = format!("chat:{}:", b.machine);
    for (child, (_, agent)) in latest {
        let parent = agent.parent.as_ref().unwrap_or(&agent.owner);
        let remote = !child.starts_with(&local);
        let state = match agent.status.as_str() {
            "completed" => "finished",
            "cancelled" => "cancelled",
            "interrupted" => "interrupted",
            "failed" => "failed",
            "waiting" | "queued" | "starting" | "preparing" | "running" if remote => "unknown",
            _ => "idle",
        };
        if let Some(&i) = index.get(&child) {
            let t = Arc::make_mut(&mut b.things[i]);
            if t.kind == "archived_chat" {
                continue;
            }
            if t.proof == "T3 project_id" {
                t.parent = Some(parent.clone());
                t.kind = "helper";
                t.proof = "T3 subagent child and parent node";
            } else if t.parent.as_ref() != Some(parent) && index.contains_key(parent) {
                b.links.push(Link {
                    from: child.clone(),
                    to: parent.clone(),
                    kind: "spawned by",
                    proof: "T3 subagent parent_node_id",
                    source: "t3".into(),
                    time: agent.updated,
                });
            }
            if t.state == "idle" && state != "idle" {
                t.state = state;
                t.add("status_record", "T3 subagent status");
                t.add("subagent_updated", agent.updated);
                if state == "unknown" {
                    t.unknown("state", "Helper start could not be confirmed");
                }
            }
        } else if remote
            && index
                .get(parent)
                .is_some_and(|&i| b.things[i].kind != "archived_chat")
        {
            let t = b.thing(
                child,
                parent,
                "remote_chat",
                "Helper on another machine",
                state,
            );
            t.proof = "T3 remoteChild and owner thread";
            t.add("subagent_updated", agent.updated);
            if state == "unknown" {
                t.unknown("state", "Remote process not observed locally");
            }
        }
    }
}
