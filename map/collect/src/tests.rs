//! Invented roots, queue, SQLite records and receipts only. No real providers run.
use super::*;
mod review;
mod public;
mod broke;
mod forgotten;
mod opened;
mod cost;
use std::{
    ffi::{CString, c_char, c_int, c_void},
    ptr::null_mut,
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn empty() -> Self {
        // Not beside the code: the map skips folders that start with a dot, and a working copy can sit in one.
        let root = std::env::temp_dir()
            .join("pc-map-fixtures")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        // SQLite uses UTF-8 paths without the Windows extended-length prefix.
        let f = Self(PathBuf::from(
            root.to_string_lossy().trim_start_matches(r"\\?\"),
        ));
        f
    }
    fn new() -> Self {
        let f = Self::empty();
        f.put(".t3/userdata/environment-id", "demo");
        f.put(
            "Projects/pc-map/.cache/privacy.json",
            r#"{"prefixes":["Orchard"],"keep":["Orchard guide"],"folder":"Life","open_inside":"Open-Docs"}"#,
        );
        for n in [
            "AppData/Local/Rocker Map/sources/library",
            "Projects/alpha/src",
            "Projects/beta",
            "Life/Top/PRIVATE",
            "Archives",
            ".t3/userdata",
            "AppData/Local/Rocker Map/sources/disk-growth",
        ] {
            fs::create_dir_all(f.0.join(n)).unwrap();
        }
        f.put("AppData/Local/Rocker Map/sources/PROJECTS.md","Index\n## Projects\n| \u{60}alpha\u{60} | A | Active | git |\n| \u{60}beta\u{60} | B | Active | git |\n");
        f.put(
            "AppData/Local/Rocker Map/sources/jobs.json",
            r#"{"at":1,"version":1,"jobs":[],"quiet":[],"pc":{}}"#,
        );
        f
    }
    fn put(&self, name: &str, s: &str) {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn collector(&self) -> Collector {
        Collector {
            home: self.0.clone(),
            cache: Default::default(),
            last: None,
            queue: |p| fs::read(p).map_err(error),
            start: || Ok(Some(1798761600000)),
            space: |b| {
                b.fact("pc", "free_bytes", 123u64);
                Ok(())
            },
            ask: Default::default(),
        }
    }
    fn library(&self) -> Db {
        let db = Db::new(&self.0.join("AppData/Local/Rocker Map/sources/library/library.db"));
        let home = self
            .0
            .to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''");
        db.exec(&format!("CREATE TABLE files(id INTEGER,path TEXT, private INTEGER,missing_since TEXT);
            CREATE TABLE meta(name TEXT,value TEXT);
            INSERT INTO meta VALUES('last_scan','{{\"at\":\"2026-12-28T10:00:00\"}}');
            INSERT INTO files VALUES(1,'{home}/Projects/alpha/readme.md',0,NULL),
            (2,'{home}/Projects/beta/only-name.pdf',1,''),(3,'{home}/Projects/alpha/gone.md',0,'yesterday'),
            (4,'{home}/Life/Top/PRIVATE.md',0,NULL),(5,'{home}/Projects/alpha/.env',0,NULL),
            (6,'{home}/Projects/alpha/login.json',0,NULL),(7,'{home}/Projects/alpha/PRIVATE.jpg',0,NULL);"));
        db
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // On a busy PC the virus scanner can still be reading a file the test just wrote.
        for _ in 0..50 {
            if fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() { return }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        fs::remove_dir_all(&self.0).unwrap();
    }
}

// Test-only writer for brand new synthetic databases. No write flags exist in the reader.
#[link(name = "winsqlite3", kind = "raw-dylib")]
unsafe extern "C" {
    fn sqlite3_open(name: *const c_char, db: *mut *mut c_void) -> c_int;
    fn sqlite3_exec(
        db: *mut c_void,
        sql: *const c_char,
        cb: Option<
            unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int,
        >,
        data: *mut c_void,
        err: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
}
struct Db(*mut c_void);
// SAFETY: Windows builds SQLite serialized, so one handle may be used from any thread.
unsafe impl Send for Db {}
unsafe impl Sync for Db {}
impl Db {
    fn new(path: &Path) -> Self {
        assert!(!path.exists());
        Self::open(path)
    }
    fn open(path: &Path) -> Self {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let mut db = null_mut();
        // SAFETY: Fresh synthetic path and initialized handle output.
        assert_eq!(unsafe { sqlite3_open(path.as_ptr(), &mut db) }, 0);
        let db = Self(db);
        // T3's own keeps a log, and most of these don't, so a write here can meet a read of the map. It waits its turn.
        db.exec("PRAGMA busy_timeout=1000;");
        db
    }
    fn exec(&self, sql: &str) {
        let query = CString::new(sql).unwrap();
        // SAFETY: Owned live database, null optional arguments, NUL-terminated test SQL.
        assert_eq!(
            unsafe { sqlite3_exec(self.0, query.as_ptr(), None, null_mut(), null_mut()) },
            0
        );
    }
}
impl Drop for Db {
    fn drop(&mut self) {
        // SAFETY: This wrapper exclusively owns the handle.
        unsafe {
            sqlite3_close(self.0);
        }
    }
}
fn get<'a>(map: &'a Map, id: &str) -> &'a Thing {
    map.things.iter().find(|t| t.id == id).unwrap()
}

#[test]
fn missing_record_does_not_look_empty() {
    let f = Fixture::new();
    let map = f.collector().refresh().unwrap();
    assert_eq!(map.sources["finds"].status, "unknown");
    assert!(map.sources["finds"].reason.is_some());
    assert_eq!(map.counts["find"], None);
    assert_eq!(map.homes[""], None);
    assert_eq!(get(&map, "root:alpha").name, "alpha");
}

#[test]
fn empty_queue_and_queue_failure_are_different() {
    let f = Fixture::new();
    let mut c = f.collector();
    f.put(
        "AppData/Local/Rocker Map/sources/jobs.json",
        &format!(
            r#"{{"at":{},"version":1,"jobs":[],"quiet":[],"pc":{{}}}}"#,
            now()
        ),
    );
    let map = c.refresh().unwrap();
    assert_eq!(map.sources["jobs"].status, "ok");
    assert_eq!(map.counts["job"], Some(0));
    f.put("AppData/Local/Rocker Map/sources/jobs.json", "broken");
    let stale = c.refresh().unwrap();
    assert_eq!(stale.sources["jobs"].status, "stale");
    assert_eq!(stale.sources["jobs"].time, map.sources["jobs"].time);
    assert_eq!(f.collector().refresh().unwrap().counts["job"], None);
}

#[test]
fn locked_database_keeps_time_and_retries() {
    let f = Fixture::new();
    let db = f.library();
    let mut c = f.collector();
    let ok = c.refresh().unwrap();
    assert_eq!(ok.counts["report"], Some(2), "{:?}", ok.sources["library"]);
    db.exec("BEGIN EXCLUSIVE; UPDATE files SET missing_since='now' WHERE id=1;");
    let locked = c.refresh().unwrap();
    assert_eq!(locked.sources["library"].status, "stale");
    assert!(
        locked.sources["library"]
            .reason
            .as_ref()
            .unwrap()
            .contains("SQLite")
    );
    assert_eq!(locked.sources["library"].time, ok.sources["library"].time);
    assert_eq!(locked.counts["report"], Some(2));
    let fresh = f.collector().refresh().unwrap();
    assert_eq!(fresh.counts["report"], None);
    assert_eq!(fresh.counts["job"], Some(0));
    db.exec("COMMIT;");
    assert_eq!(c.refresh().unwrap().counts["report"], Some(1));
    db.exec("BEGIN EXCLUSIVE;");
    f.put("Projects/pc-map/.cache/privacy.json", r#"{"prefixes":["New"],"keep":[]}"#);
    let changed = c.refresh().unwrap();
    assert_eq!(changed.sources["library"].status, "unknown");
    assert_eq!(changed.counts["report"], None);
    db.exec("ROLLBACK;");
}

#[test]
fn projects_follow_directory_deletion_and_rename() {
    let f = Fixture::new();
    let _db = f.library();
    let mut c = f.collector();
    let old = c.refresh().unwrap();
    assert_eq!(
        get(&old, "report:1").parent.as_deref(),
        Some("catalog:root:alpha")
    );
    fs::rename(f.0.join("Projects/alpha"), f.0.join("Projects/gamma")).unwrap();
    fs::remove_dir(f.0.join("Projects/beta")).unwrap();
    let new = c.refresh().unwrap();
    assert!(
        !new.things
            .iter()
            .any(|t| t.id.contains("root:alpha") || t.id.contains("root:beta"))
    );
    assert_eq!(
        get(&new, "folder:root:gamma/src").parent.as_deref(),
        Some("root:gamma")
    );
    assert_eq!(get(&new, "report:1").parent.as_deref(), Some("unlinked"));
    assert!(!new.sources.contains_key("git:root:beta"));
}

#[test]
fn simultaneous_refreshes_and_interrupted_writes() {
    let f = Fixture::new();
    let out = f.0.join("map.json");
    fs::write(&out, b"{}").unwrap();
    let mut c = f.collector();
    let result: io::Result<()> = atomic(&out, |w| {
        w.write_all(b"partial")?;
        let path = out.clone();
        let busy = std::thread::spawn(move || c.write(&path).unwrap_err().kind())
            .join()
            .unwrap();
        assert_eq!(busy, io::ErrorKind::WouldBlock);
        assert_eq!(fs::read(&out)?, b"{}");
        // While it's being written, nobody takes it away.
        let half = || fs::read_dir(out.parent().unwrap()).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().ends_with(".part")).count();
        assert_eq!((swept(out.parent().unwrap()).unwrap_err().kind(), half()), (io::ErrorKind::WouldBlock, 1));
        Err(io::Error::other("simulated interruption"))
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&out).unwrap(), b"{}");
    // One that was ended while writing leaves its half behind. The next write takes it away, and nothing else.
    let half = f.0.join("map.json.41.part");
    // No program has these numbers, so they aren't ours.
    let others = ["notes", "0", "00053", "+53", "4294967296"].map(|id| f.0.join(format!("map.json.{id}.part")));
    for p in others.iter().chain([&half]) { fs::write(p, b"partial").unwrap() }
    let ok = f.collector().write(&out).unwrap();
    assert!(!half.exists() && others.iter().all(|p| p.exists()));
    assert_eq!(
        json_file(&out).unwrap()["things"].as_array().unwrap().len(),
        ok.things.len()
    );
}

#[test]
fn private_rows_and_command_fields_do_not_escape() {
    let f = Fixture::new();
    let _db = f.library();
    f.put("AppData/Local/Rocker Map/sources/jobs.json",&format!(r#"{{"at":{},"version":1,"jobs":[{{"id":"line-1","project":"alpha",
        "state":"waiting","why":"PRIVATE","name":"tool.exe --arg PRIVATE","class":"render","chat":{{"title":"PRIVATE"}}}}],
        "pc":{{}},"quiet":[{{"start":1,"end":5,"reason":"PRIVATE"}}]}}"#,now()));
    let map = f.collector().refresh().unwrap();
    assert_eq!(get(&map, "report:2").state, "name only");
    assert_eq!(get(&map, "job:line-1").state, "waiting");
    assert!(!map.things.iter().any(|t| t.name == "Top"), "private folders are never listed automatically");
    let s = serde_json::to_string(&map).unwrap();
    for bad in [
        "PRIVATE",
        ".env",
        "login.json",
        "tool.exe",
        "gone.md",
        "only-name.pdf/",
    ] {
        assert!(!s.contains(bad));
    }
    let ids: HashSet<_> = map.things.iter().map(|t| &t.id).collect();
    assert_eq!(ids.len(), map.things.len());
    for t in &map.things {
        assert!(map.sources.contains_key(&t.source));
        if t.id != "pc" {
            assert!(ids.contains(t.parent.as_ref().unwrap()));
        }
        for fact in &t.facts {
            assert!(map.sources.contains_key(&fact.source));
            assert_eq!(fact.value.is_null(), fact.reason.is_some());
        }
    }
}

#[test]
fn decisions_need_evidence() {
    let f = Fixture::new();
    f.put(
        "AppData/Local/Rocker Map/sources/library/finds.json",
        r#"{"finds":{
       "past":{"project":"alpha","was_used":"2026-10-10","result":{"said":"helped"}},
       "date":{"project":"alpha","decision":{"until":"2026-12-31"}},
       "vague":{"project":"alpha","decision":{"state":"down"}},
       "down":{"project":"alpha","decision":{"state":"down","why":"PRIVATE"}},
       "p":{"project":"alpha","home":"pipeline"},
       "b":{"project":"alpha","home":"built in"},
       "r":{"project":"alpha","home":"rule"},
       "ref":{"project":"alpha","home":"reference"}}}"#,
    );
    let map = f.collector().refresh().unwrap();
    assert_eq!(map.homes[""], Some(3));
    for h in &HOMES[..5] {
        assert_eq!(map.homes[*h], Some(1));
    }
    assert!(!serde_json::to_string(&map).unwrap().contains("PRIVATE"));
}

/// The day to look again shows only while that check is still ahead. Closing it leaves the day in the list.
#[test]
fn a_closed_find_has_no_day_to_look_again() {
    let f = Fixture::new();
    f.put(
        "AppData/Local/Rocker Map/sources/library/finds.json",
        r#"{"finds":{
       "open":{"project":"alpha","decision":{"until":"2026-12-31","why":"PRIVATE"}},
       "null":{"project":"alpha","decision":{"until":"2027-01-02","closed":null}},
       "shut":{"project":"alpha","decision":{"until":"2027-01-01","closed":{"on":"2026-12-29","why":"PRIVATE"}}}}}"#,
    );
    let map = f.collector().refresh().unwrap();
    let mut days: Vec<_> = map
        .things
        .iter()
        .filter(|t| t.kind == "find")
        .map(|t| {
            let day = t.facts.iter().find(|f| f.key == "review_on");
            (t.name.to_string(), day.map(|f| f.value.as_str().unwrap().to_string()))
        })
        .collect();
    days.sort();
    assert_eq!(
        days,
        [
            ("null".to_string(), Some("2027-01-02".to_string())),
            ("open".to_string(), Some("2026-12-31".to_string())),
            ("shut".to_string(), None),
        ]
    );
    assert!(!serde_json::to_string(&map).unwrap().contains("PRIVATE"));
}

#[test]
fn outside_projects_get_real_refs_but_life_has_a_private_reason() {
    let f = Fixture::new();
    let path = f.0.join("Outside");
    fs::create_dir(&path).unwrap();
    let run = |args: &[&str]| {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&path)
            .creation_flags(0x08000000)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .output()
            .unwrap();
        assert!(output.status.success());
    };
    run(&["init", "--initial-branch=main"]);
    run(&[
        "-c",
        "user.name=Example",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--allow-empty",
        "-m",
        "Example",
    ]);
    run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    db.exec(&format!(
        r#"INSERT INTO projection_projects VALUES
 ('outside','{home}/Outside',NULL,NULL,NULL,'Outside',NULL,NULL,NULL),
 ('private','{home}/Life/Top',NULL,NULL,NULL,'PRIVATE',NULL,NULL,NULL);"#
    ));
    let map = f.collector().refresh().unwrap();
    let t = get(&map, "t3:demo:outside");
    let head = &t.fact("head").unwrap().value;
    assert!(head["commit"].as_str().is_some_and(|s| s.len() == 40));
    assert_eq!(head, &t.fact("origin_main").unwrap().value);
    assert_eq!(
        get(&map, "t3:demo:private")
            .fact("head")
            .unwrap()
            .reason
            .as_deref(),
        Some("Private project")
    );
}

#[test]
fn outside_project_git_timeout_keeps_its_own_source_and_retries() {
    let f = Fixture::new();
    let dir = f.0.join("Outside");
    fs::create_dir(&dir).unwrap();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    let folder = dir.to_string_lossy().replace('\\', "/").replace('\'', "''");
    db.exec(&format!("INSERT INTO projection_projects VALUES('outside','{folder}',NULL,NULL,NULL,'Outside',NULL,NULL,NULL);"));
    let mut c = f.collector();
    let id = "t3:demo:outside";
    let key = format!("git:{id}");
    let plain = c.refresh().unwrap();
    assert_eq!(get(&plain, id).fact("head").unwrap().reason.as_deref(), Some("No git repository here"));
    c.cache.remove(&key).unwrap();
    for (step, status) in ["unknown", "ok", "stale", "ok"].into_iter().enumerate() {
        let mut current = std::mem::take(&mut c.cache);
        if let Some(previous) = current.remove(&key) { c.cache.insert(key.clone(), previous); }
        let mut r = Refresh { old: &mut c.cache, current, at: plain.time + step as i64 };
        r.read(&key, "git", 3600, &[], |b| {
            if step % 2 == 0 { return Err("provider timed out".into()) }
            b.fact(id, "head", json!({"commit": step}));
            Ok(())
        });
        let m = r.assemble(t3::policy(&f.0).ok(), &mut None);
        let head = get(&m,id).fact("head").unwrap();
        assert_eq!(m.sources[&key].status, status);
        assert_eq!(head.source, key);
        if step == 0 {
            assert!(head.value.is_null());
            assert_eq!(head.reason.as_deref(), Some("provider timed out"));
        } else {
            assert_eq!(head.value["commit"], if step == 3 { 3 } else { 1 });
        }
    }
}

#[test]
fn native_ids_win_and_outside_chats_link_only_by_folder() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    let a = "00000000-0000-0000-0000-000000000001";
    let b = "00000000-0000-0000-0000-000000000002";
    let c = "00000000-0000-0000-0000-000000000003";
    let d = "00000000-0000-0000-0000-000000000004";
    let root = outside::encoded(&format!("{home}/Projects/alpha").to_lowercase());
    f.put(&format!(".claude/projects/{root}/{a}.jsonl"), "PRIVATE");
    f.put(&format!(".claude/projects/{root}/{b}.jsonl"), "PRIVATE");
    f.put(
        &format!(".claude/projects/{root}/{b}/subagents/agent-child.jsonl"),
        "PRIVATE",
    );
    for id in [a, c, d] {
        f.put(
            &format!(".codex/sessions/2027/01/01/rollout-{id}.jsonl"),
            "PRIVATE",
        );
    }
    db.exec(&format!(r#"INSERT INTO projection_projects VALUES('p','{home}/Projects/alpha',NULL,NULL,NULL,'Alpha',NULL,NULL,NULL);
 INSERT INTO orchestration_v2_projection_threads VALUES('t','Example','p','{{}}',NULL,NULL,NULL,'2027-01-01T00:00:00Z');
 INSERT INTO orchestration_v2_projection_provider_threads VALUES('t','{{"nativeThreadRef":{{"nativeId":"{a}"}}}}','codex');"#));
    let code = Db::new(&f.0.join(".codex/state_5.sqlite"));
    code.exec("CREATE TABLE threads(id TEXT PRIMARY KEY,rollout_path TEXT,cwd TEXT,name TEXT,title TEXT,created_at INTEGER,updated_at INTEGER,source TEXT,archived INTEGER,updated_at_ms INTEGER);");
    for (id, folder) in [(a, "Projects/alpha"), (c, "elsewhere"), (d, "Life/Top")] {
        code.exec(&format!(r#"INSERT INTO threads VALUES('{id}','{home}/.codex/sessions/2027/01/01/rollout-{id}.jsonl','{home}/{folder}','PRIVATE','PRIVATE',1780000000,1780000001,'cli',0,1780000001000);"#));
    }
    let mut collector = f.collector();
    let m = collector.refresh().unwrap();
    assert!(
        !m.things
            .iter()
            .any(|t| t.id.ends_with(a) || t.id.ends_with(d))
    );
    assert_eq!(
        get(&m, &format!("claude:{b}")).parent.as_deref(),
        Some("t3:demo:p")
    );
    assert_eq!(
        get(&m, &format!("claude:{b}:child")).parent,
        Some(format!("claude:{b}"))
    );
    assert_eq!(
        get(&m, &format!("codex:{c}")).parent.as_deref(),
        Some("unlinked")
    );
    assert!(!serde_json::to_string(&m).unwrap().contains("PRIVATE"));
    assert_eq!(collector.refresh().unwrap().counts, m.counts);
    code.exec(&format!("UPDATE threads SET archived=1 WHERE id='{c}'"));
    assert!(
        !collector
            .refresh()
            .unwrap()
            .things
            .iter()
            .any(|t| t.id.ends_with(c))
    );
}

const SCHEMA: &str = r#"CREATE TABLE projection_projects(project_id TEXT,workspace_root TEXT,deleted_at TEXT,favicon_path TEXT,project_icon_json TEXT, title TEXT,archived_at TEXT,pinned_at TEXT,updated_at TEXT);
        CREATE TABLE orchestration_v2_projection_threads(thread_id TEXT,title TEXT,project_id TEXT,payload_json TEXT,worktree_path TEXT,deleted_at TEXT,archived_at TEXT,updated_at TEXT);
        CREATE INDEX orchestration_v2_projection_threads_project_updated_idx ON orchestration_v2_projection_threads(project_id,updated_at);
        CREATE TABLE orchestration_v2_projection_runs(thread_id TEXT,status TEXT,requested_at TEXT,ordinal INTEGER);
        CREATE INDEX orchestration_v2_projection_runs_thread_status_idx ON orchestration_v2_projection_runs(thread_id,status);
        CREATE TABLE orchestration_v2_projection_runtime_requests(thread_id TEXT,status TEXT,resolved_at TEXT,kind TEXT,payload_json TEXT,node_id TEXT);
        CREATE TABLE orchestration_v2_projection_nodes(node_id TEXT PRIMARY KEY,parent_node_id TEXT,thread_id TEXT,kind TEXT,status TEXT,started_at TEXT,run_id TEXT);
        CREATE INDEX orchestration_v2_projection_nodes_live_idx ON orchestration_v2_projection_nodes(thread_id) WHERE status IN ('pending','starting','running','waiting');
        CREATE TABLE orchestration_v2_projection_subagents(subagent_id TEXT PRIMARY KEY,thread_id TEXT,child_thread_id TEXT,parent_node_id TEXT,status TEXT,updated_at TEXT,started_at TEXT,payload_json TEXT,completion_delivery_state TEXT,run_id TEXT);
        CREATE INDEX orchestration_v2_projection_subagents_settled_idx ON orchestration_v2_projection_subagents(thread_id,status,completion_delivery_state,run_id);
        CREATE INDEX orchestration_v2_projection_runs_thread_ordinal_idx ON orchestration_v2_projection_runs(thread_id,ordinal);
        CREATE TABLE orchestration_v2_projection_checkpoints(thread_id TEXT,status TEXT,captured_at TEXT,payload_json TEXT);
        CREATE TABLE orchestration_v2_projection_checkpoint_scopes(thread_id TEXT,payload_json TEXT);
        CREATE TABLE orchestration_v2_projection_provider_sessions(thread_id TEXT,payload_json TEXT,updated_at TEXT GENERATED ALWAYS AS (json_extract(payload_json,'$.updatedAt')));
        CREATE TABLE orchestration_v2_projection_provider_threads(thread_id TEXT,payload_json TEXT,driver TEXT);
        CREATE TABLE provider_session_runtime(thread_id TEXT,provider_name TEXT,resume_cursor_json TEXT);
        CREATE TABLE orchestration_v2_projection_turn_items(thread_id TEXT,type TEXT,status TEXT,payload_json TEXT);
        CREATE TABLE orchestration_v2_projection_messages(payload_json TEXT,thread_id TEXT,role TEXT,created_at TEXT);
"#;

#[test]
fn a_saved_chat_is_not_a_running_chat() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    db.exec(&format!(r#"        INSERT INTO projection_projects VALUES('a','{home}/Projects/alpha',NULL,NULL,NULL,'Alpha',NULL,NULL,NULL),('a2','{home}/Projects/alpha',NULL,NULL,NULL,'Other',NULL,NULL,NULL),('life','{home}/Life/Top',NULL,NULL,NULL,'PRIVATE',NULL,NULL,NULL);
        INSERT INTO orchestration_v2_projection_threads VALUES
        ('main','Main','a','{{}}',NULL,NULL,NULL,'2027-01-01T00:02:00Z'),
        ('child','Helper','a','{{"lineage":{{"parentThreadId":"main"}},"launchedFrom":{{"threadId":"external","environmentId":"remote"}}}}',NULL,NULL,NULL,'2027-01-01T00:02:00Z'),
        ('hidden','PRIVATE','life','{{}}',NULL,NULL,NULL,'2027-01-01T00:02:00Z'),
        ('closed','Archived one','a','{{}}',NULL,NULL,'yesterday','2027-01-01T00:02:00Z');
        INSERT INTO orchestration_v2_projection_runs VALUES
        ('main','running','2026-12-20T12:01:00Z',1),('child','running','2027-01-01T00:01:00Z',1);
            INSERT INTO orchestration_v2_projection_checkpoints VALUES('child','ready','2027-01-01T00:02:00Z','{{"files":[{{"path":"src/demo.rs","kind":"modified"}},{{"path":"PRIVATE.key/x","kind":"modified"}},{{"path":"art/picture.png","kind":"modified"}}]}}');
                INSERT INTO orchestration_v2_projection_messages VALUES('{{"senderThreadId":"main","text":"PRIVATE"}}','child','user','2027-01-01T00:02:00Z');
            INSERT INTO orchestration_v2_projection_runtime_requests VALUES('main','pending',NULL,'command','{{}}',NULL),
                ('child','pending',NULL,'user_input','{{"responseCapability":{{"type":"message"}}}}',NULL);"#));
    let mut c = f.collector();
    let map = c.refresh().unwrap();
    assert_eq!(map.counts["chat"], Some(2), "{:?}", map.sources["t3"]);
    assert_eq!(get(&map, "chat:demo:hidden").name, "Private chat");
    assert_eq!(map.counts["helper"], Some(1));
    assert_eq!(get(&map, "chat:demo:closed").state, "archived");
    assert_eq!(get(&map, "chat:demo:main").state, "waiting on him");
    assert_eq!(
        get(&map, "chat:demo:main")
            .fact("open_requests")
            .unwrap()
            .value,
        1
    );
    assert_eq!(get(&map, "chat:demo:child").state, "running");
    assert_eq!(
        get(&map, "chat:demo:child")
            .fact("open_requests")
            .unwrap()
            .value,
        1
    );
    assert_eq!(
        get(&map, "chat:demo:child")
            .fact("blocking_requests")
            .unwrap()
            .value,
        0
    );
    assert_eq!(get(&map, "t3:demo:a").state, "working now");
    assert!(!serde_json::to_string(&map).unwrap().contains("PRIVATE"));
    assert_eq!(
        get(&map, "chat:demo:child").parent.as_deref(),
        Some("chat:demo:main")
    );
    assert_eq!(
        get(&map, "chat:demo:main").parent.as_deref(),
        Some("t3:demo:a")
    );
    assert_eq!(
        map.links
            .iter()
            .filter(|l| l.kind == "workspace" && l.to == "root:alpha")
            .count(),
        2
    );
    assert!(
        map.links.iter().any(|l| l.kind == "messaged"
            && l.from == "chat:demo:main"
            && l.to == "chat:demo:child")
    );
    assert!(
        map.links
            .iter()
            .any(|l| l.kind == "started by" && l.to == "chat:remote:external")
    );
    assert!(
        map.things
            .iter()
            .any(|t| t.kind == "change" && t.state == "modified" && t.name == "demo.rs")
    );
    db.exec("BEGIN EXCLUSIVE;UPDATE orchestration_v2_projection_threads SET title='x';");
    let blocked = c.refresh().unwrap();
    assert_eq!(blocked.sources["t3"].status, "stale");
    assert_eq!(blocked.sources["t3"].time, map.sources["t3"].time);
    db.exec("ROLLBACK;");
    let mut stopped = f.collector();
    stopped.start = || Ok(None);
    assert_eq!(
        get(&stopped.refresh().unwrap(), "chat:demo:child").state,
        "unknown"
    );
}

#[test]
fn snapshot_and_pack_need_complete_evidence() {
    let f = Fixture::new();
    f.put(
        "AppData/Local/Rocker Map/sources/disk-growth/snapshot-2026-12-20.txt",
        &format!(
            "  3.1 GB  5 files  touched 2026-12-19  {}\nDONE 2026-12-20 06:30:00\n",
            f.0.join("Projects/alpha").display()
        ),
    );
    f.put(
        "AppData/Local/Rocker Map/sources/disk-growth/snapshot-2026-12-21.txt",
        "  9.0 GB  7 files unfinished\n",
    );
    for day in [21, 22, 23] {
        let dir = format!("AppData/Local/Rocker Map/sources/packs/lasting-copy-2026-12-{day}");
        let sums = "abc  manifests/bundles_alpha.refs.json\n";
        f.put(&format!("{dir}/manifests/bundles_alpha.refs.json"), "{}");
        f.put(&format!("{dir}/PACK-CHECKSUMS.sha256"), sums);
        let digest = if day == 23 {
            "mismatch".into()
        } else {
            records::checksum(sums.as_bytes())
        };
        let status = if day == 22 { "FAILED" } else { "PASS" };
        f.put(&format!("{dir}/CHECK-RESULT.txt"),&format!("checked pack {digest} against deny list something\n{status} 2026-12-{day} 09:00, 1 min"));
    }
    let map = f.collector().refresh().unwrap();
    let alpha = get(&map, "catalog:root:alpha");
    assert_eq!(alpha.fact("size_gb").unwrap().value, 3.1);
    assert_eq!(
        alpha.fact("local_pack").unwrap().value,
        "lasting-copy-2026-12-21"
    );
    assert!(alpha.fact("downloaded_pack").unwrap().value.is_null());
    assert!(
        get(&map, "catalog:root:beta")
            .fact("local_pack")
            .unwrap()
            .value
            .is_null()
    );
}

#[test]
fn unchanged_sources_are_not_read_again() {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let f = Fixture::new();
    let mut c = f.collector();
    c.queue = |p| {
        CALLS.fetch_add(1, Ordering::Relaxed);
        fs::read(p).map_err(error)
    };
    c.refresh().unwrap();
    c.refresh().unwrap();
    assert_eq!(CALLS.load(Ordering::Relaxed), 1);
    f.put("AppData/Local/Rocker Map/sources/jobs.json", "bad");
    c.refresh().unwrap();
    assert_eq!(CALLS.load(Ordering::Relaxed), 2);
}

#[test]
#[ignore = "Rocker reader deferred until its installed revision is known"]
fn saved_picture_index_only_counts_the_picture_tree() {
    let f = Fixture::new();
    let path = f.0.join("AppData/Local/Rocker/search-names.bin");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let root = f.0.join("OneDrive").display().to_string();
    let rows = [
        ("OneDrive", u32::MAX, 1u16),
        ("Pictures", 0, 1),
        ("PRIVATE.png", 0, 0),
        ("Trips", 1, 1),
        ("PRIVATE.jpg", 1, 0),
        ("PRIVATE.txt", 3, 0),
        ("PRIVATE.heic", 3, 0),
        ("PRIVATE.mp4", 3, 0),
    ];
    let mut data = b"DESKNAM3".to_vec();
    let text: String = rows.iter().map(|r| r.0).collect();
    for n in [root.len(), rows.len(), text.len()] {
        data.extend((n as u32).to_le_bytes())
    }
    data.extend(root.as_bytes());
    data.resize(data.len().next_multiple_of(16), 0);
    let mut pos = 0u32;
    for (name, parent, flags) in rows {
        data.extend(pos.to_le_bytes());
        data.extend(parent.to_le_bytes());
        data.extend(0u32.to_le_bytes());
        data.extend((name.len() as u16).to_le_bytes());
        data.extend(flags.to_le_bytes());
        pos += name.len() as u32;
    }
    data.resize(data.len() + rows.len() * 4, 0);
    data.extend(text.as_bytes());
    fs::write(&path, &data).unwrap();
    let mut c = f.collector();
    let map = c.refresh().unwrap();
    assert_eq!(get(&map, "pc").fact("pictures").unwrap().value, 2);
    assert!(!serde_json::to_string(&map).unwrap().contains("PRIVATE"));
    fs::write(&path, &data[..45]).unwrap();
    let broken = c.refresh().unwrap();
    assert_eq!(broken.sources["rocker"].status, "unknown");
    assert!(get(&broken, "pc").fact("pictures").is_none());
}

#[test]
fn nested_launch_and_remote_alias_have_distinct_evidence() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(r#"
    INSERT INTO projection_projects VALUES('p','C:/Synthetic',NULL,NULL,NULL,'Example',NULL,NULL,NULL);
    INSERT INTO orchestration_v2_projection_threads VALUES
      ('top','Top','p','{}',NULL,NULL,NULL,'2027-01-01T00:01:00Z'),
      ('one','First','p','{"lineage":{"parentThreadId":"top"}}',NULL,NULL,NULL,'2027-01-01T00:01:00Z'),
      ('two','Second','p','{"lineage":{"parentThreadId":"top"}}',NULL,NULL,NULL,'2027-01-01T00:01:00Z');
    INSERT INTO orchestration_v2_projection_subagents VALUES
      ('s1','top','one','root','completed','2027-01-01T00:00:30Z',NULL,'{}',NULL,NULL),
      ('s2','top','two','s1','running','2027-01-01T00:00:45Z','2027-01-01T00:00:30Z','{}',NULL,NULL),
      ('s3','top',NULL,'root','failed','2027-01-01T00:00:30Z',NULL,'{"remoteChild":{"environmentId":"remote","threadId":"other"}}',NULL,NULL),
      ('s4','top',NULL,'root','completed','2027-01-01T00:00:48Z',NULL,'{"remoteChild":{"environmentId":"remote","threadId":"other"}}',NULL,NULL);
    INSERT INTO orchestration_v2_projection_nodes(node_id,parent_node_id) VALUES ('ask','tool'),('tool','s2');
    INSERT INTO orchestration_v2_projection_runtime_requests VALUES ('top','pending',NULL,'user_input','{"responseCapability":{"type":"live"}}','ask');
    "#);
    let mut c = f.collector();
    let map = c.refresh().unwrap();
    assert_eq!(get(&map, "chat:demo:one").state, "finished");
    assert_eq!(get(&map, "chat:demo:two").state, "waiting on him");
    assert_eq!(get(&map, "chat:demo:top").state, "idle");
    assert_eq!(get(&map, "chat:remote:other").state, "finished");
    assert_eq!(map.counts["remote_chat"], Some(1));
    assert!(
        map.links.iter().any(|l| l.kind == "spawned by"
            && l.from == "chat:demo:two"
            && l.to == "chat:demo:one")
    );
    db.exec("UPDATE orchestration_v2_projection_runtime_requests SET status='resolved';UPDATE orchestration_v2_projection_subagents SET status='completed' WHERE subagent_id='s2';");
    let map = c.refresh().unwrap();
    assert_eq!(get(&map, "chat:demo:two").state, "finished");
}

#[test]
fn sixteen_thousand_synthetic_chats() {
    let f = Fixture::new();
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    let db = Db::new(&path);
    db.exec(SCHEMA);
    // Generated by SQLite alone. No real project, message, filesystem or provider.
    db.exec(r#"
    BEGIN;
    INSERT INTO projection_projects VALUES('p','C:/Synthetic',NULL,NULL,NULL,'Example',NULL,NULL,NULL);
    WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<16000)
    INSERT INTO orchestration_v2_projection_threads
    SELECT 'c'||i,'Synthetic','p',CASE WHEN i<=4000 THEN '{}' ELSE
      json_object('lineage',json_object('parentThreadId','c'||(i-4000),'relationshipToParent','subagent')) END,
      NULL,NULL,NULL,'2027-01-01T00:01:00Z' FROM n;
    INSERT INTO orchestration_v2_projection_subagents
      SELECT 's'||rowid,'c'||(rowid-4000),thread_id,'node','completed','2027-01-01T00:01:00Z',NULL,'{}',NULL,NULL
      FROM orchestration_v2_projection_threads WHERE rowid>4000;
    INSERT INTO orchestration_v2_projection_runs SELECT thread_id,'completed','2027-01-01T00:00:00Z',1
      FROM orchestration_v2_projection_threads WHERE rowid<=4000;
    COMMIT;"#);
    let size = path.metadata().unwrap().len();
    assert!(size < 50_000_000);
    let mut c = f.collector();
    for run in 1..=2 {
        if run == 2 {
            db.exec(
                "UPDATE orchestration_v2_projection_runs SET status='failed' WHERE thread_id='c1';",
            );
        }
        let start = std::time::Instant::now();
        let map = c.refresh().unwrap();
        eprintln!(
            "scale pass {run}, {size} bytes, {:.3}s",
            start.elapsed().as_secs_f64()
        );
        assert_eq!(map.counts["chat"], Some(4000), "{:?}", map.sources["t3"]);
        assert_eq!(map.counts["helper"], Some(12000));
        assert_eq!(
            get(&map, "chat:demo:c16000").parent.as_deref(),
            Some("chat:demo:c12000")
        );
        assert_eq!(
            get(&map, "chat:demo:c1").state,
            if run == 1 { "finished" } else { "failed" }
        );
        assert_eq!(get(&map, "chat:demo:c16000").state, "finished");
    }
}

#[test]
fn provider_activity_comes_from_runless_root_turn_not_subagent_status() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(r#"
        INSERT INTO projection_projects VALUES('p','C:/Example',NULL,NULL,NULL,'Example',NULL,NULL,NULL);
        INSERT INTO orchestration_v2_projection_threads VALUES
        ('main','Parent','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z'),
        ('help','Helper','p','{"creationSource":"provider","lineage":{"parentThreadId":"main","relationshipToParent":"subagent"}}',NULL,NULL,NULL,'2027-01-01T00:00:00Z');
        INSERT INTO orchestration_v2_projection_subagents VALUES
        ('s','main','help','root','completed','2027-01-01T00:02:00Z',NULL,'{}',NULL,NULL);
        INSERT INTO orchestration_v2_projection_nodes VALUES
        ('work',NULL,'help','root_turn','running','2027-01-01T00:03:00Z',NULL);
    "#);
    let mut c = f.collector();
    for (raw, expected) in [
        ("running", "running"),
        ("pending", "starting"),
        ("waiting", "waiting"),
        ("completed", "inactive"),
    ] {
        db.exec(&format!(
            "UPDATE orchestration_v2_projection_nodes SET status='{raw}'"
        ));
        let map = c.refresh().unwrap();
        let node = get(&map, "chat:demo:help");
        assert_eq!(node.fact("activity").unwrap().value, expected);
        assert_eq!(
            node.state,
            if raw == "completed" {
                "finished"
            } else {
                expected
            }
        );
    }
    db.exec("UPDATE orchestration_v2_projection_subagents SET status='running';");
    let map = c.refresh().unwrap();
    assert_eq!(
        get(&map, "chat:demo:help").fact("activity").unwrap().value,
        "inactive"
    );
    assert_ne!(get(&map, "chat:demo:help").state, "running");
}

#[test]
fn incompatible_schema_preserves_whole_tree_and_timestamp() {
    let f = Fixture::new();
    let out = f.0.join("map.json");
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(r#"
        INSERT INTO projection_projects VALUES('p','C:/Example',NULL,NULL,NULL,'Example',NULL,NULL,NULL);
        INSERT INTO orchestration_v2_projection_threads VALUES
        ('main','Parent','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z'),
        ('help','Child','p','{"lineage":{"parentThreadId":"main"}}',NULL,NULL,NULL,'2027-01-01T00:00:00Z');"#);
    let mut c = f.collector();
    c.write(&out).unwrap();
    c.cache.get_mut("t3").unwrap().source.time -= 90;
    let old_time = c.cache["t3"].source.time;
    db.exec("PRAGMA user_version=900;ALTER TABLE orchestration_v2_projection_checkpoints RENAME COLUMN captured_at TO time_v3;");
    let stale = c.write(&out).unwrap();
    assert_eq!(stale.sources["t3"].reason.as_deref(), Some("T3 changed"));
    assert_eq!(stale.sources["t3"].status, "stale");
    assert_eq!(stale.sources["t3"].time, old_time);
    assert_eq!(
        get(&stale, "chat:demo:help").parent.as_deref(),
        Some("chat:demo:main")
    );
    assert_eq!(
        get(&stale, "chat:demo:main").parent.as_deref(),
        Some("t3:demo:p")
    );
    let before = fs::read(&out).unwrap();
    assert_eq!(
        f.collector().write(&out).unwrap_err().to_string(),
        "T3 changed"
    );
    assert_eq!(before, fs::read(&out).unwrap());
    db.exec(
        "ALTER TABLE orchestration_v2_projection_checkpoints RENAME COLUMN time_v3 TO captured_at;",
    );
    assert_eq!(c.refresh().unwrap().sources["t3"].status, "ok");
}

#[test]
fn life_follows_folder_files_topic_and_parent_without_false_resume_matches() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(r#"INSERT INTO projection_projects VALUES('p','C:/Elsewhere',NULL,NULL,NULL,'Outside',NULL,NULL,NULL);
 INSERT INTO orchestration_v2_projection_threads VALUES
 ('a','Orchard guide','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:01Z'),
 ('b','PRIVATE title','p','{"lineage":{"parentThreadId":"a"}}',NULL,NULL,NULL,'2027-01-01T00:00:01Z'),
 ('c','PRIVATE folder','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:01Z'),
 ('d','PRIVATE file','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:01Z'),
 ('e','Resume the build','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:01Z'),
 ('f','Settled long ago','p','{"settledAt":"yesterday"}',NULL,NULL,NULL,'2027-01-01T00:00:01Z'),
 ('g','Sign-in review','p','{"settledOverride":"settled"}',NULL,NULL,NULL,'2027-01-01T00:00:01Z');
 INSERT INTO orchestration_v2_projection_provider_sessions VALUES ('c','{"cwd":"D:/Life/PRIVATE"}');
 INSERT INTO orchestration_v2_projection_checkpoint_scopes VALUES ('g','{"cwd":"D:/work"}');
 INSERT INTO orchestration_v2_projection_checkpoints VALUES
 ('d','ready','2027-01-01T00:00:01Z','{"files":[{"path":"../Life/PRIVATE.md"},{"path":"PRIVATE.txt"}]}'),
 ('b','ready','2027-01-01T00:00:01Z','{"files":[{"path":"PRIVATE.rs"}]}');
 "#);
    let map = f.collector().refresh().unwrap();
    assert_eq!(get(&map, "chat:demo:a").name, "Orchard guide");
    assert_eq!(get(&map, "chat:demo:a").parent.as_deref(), Some("life"));
    for id in ["b", "c", "d"] {
        assert_eq!(get(&map, &format!("chat:demo:{id}")).name, "Private chat")
    }
    assert_eq!(
        get(&map, "chat:demo:b").parent.as_deref(),
        Some("chat:demo:a")
    );
    assert_eq!(get(&map, "chat:demo:e").name, "Resume the build");
    // The map stays on this PC, so a settled chat keeps its own name. Only Life hides one.
    assert_eq!(get(&map, "chat:demo:f").name, "Settled long ago");
    assert_eq!(get(&map, "chat:demo:g").name, "Sign-in review");
    assert!(!serde_json::to_string(&map).unwrap().contains("PRIVATE"));
}

#[test]
fn labels_are_not_secrets_and_queue_size_is_not_a_name() {
    for s in ["Sign-in review", "Login issue", "Reset password prompt"] {
        assert!(records::title(s))
    }
    for s in [
        "password=FAKE",
        "code 123456",
        "token: FAKE",
        "-----BEGIN FAKE",
    ] {
        assert!(!records::title(s))
    }
    let f = Fixture::new();
    f.put("AppData/Local/Rocker Map/sources/jobs.json",r#"{"version":1,"at":123,"pc":{},"quiet":[],"jobs":[{"id":"q","state":"waiting","name":"build-planet","why":"Check terrain","class":"6","asked_gb":6}]}"#);
    let m = f.collector().refresh().unwrap();
    let job = get(&m, "job:q");
    assert_eq!(job.name, "build-planet");
    assert_eq!(job.fact("why").unwrap().value, "Check terrain");
    assert_eq!(job.fact("asked_gb").unwrap().value, 6.0);
}

#[test]
fn dated_pause_and_judged_results() {
    let f = Fixture::new();
    f.put(
        "AppData/Local/Rocker Map/sources/PROJECTS.md",
        "Index\n## Projects\n| \u{60}alpha\u{60} | A | Paused by owner, 23 Dec 2026 | git |\n",
    );
    f.put("AppData/Local/Rocker Map/sources/library/finds.json",r#"{"finds":{"demo":{"project":"alpha","result":{"said":"keep","kind":"judged","verdict":"keep"}},"hidden":{"project":"alpha","from":"../Life/PRIVATE.md"}}}"#);
    let m = f.collector().refresh().unwrap();
    assert_eq!(get(&m, "catalog:root:alpha").state, "paused");
    let t = m.things.iter().find(|t| t.kind == "find").unwrap();
    assert_eq!(t.fact("result").unwrap().value, "keep");
    assert_eq!(t.fact("result_kind").unwrap().value, "judged");
    assert_eq!(m.counts["find"], Some(1));
}

/// The accepted results of a library review. An older mark says "can't be measured", and its verdict is the result.
#[test]
fn every_verdict_the_library_writes_is_kept() {
    let f = Fixture::new();
    f.put("AppData/Local/Rocker Map/sources/PROJECTS.md", "Index\n## Projects\n| \u{60}alpha\u{60} | A | Active | git |\n");
    f.put("AppData/Local/Rocker Map/sources/library/finds.json", r#"{"finds":{
        "stays":{"project":"alpha","result":{"kind":"judged","said":"keep","verdict":"keep"}},
        "goes":{"project":"alpha","result":{"kind":"judged","said":"take it out","verdict":"take it out"}},
        "older":{"project":"alpha","result":{"kind":"judged","said":"can't be measured","verdict":"take it out"}},
        "measured":{"project":"alpha","result":{"said":"worse","verdict":"take it out"}},
        "unknown":{"project":"alpha","result":{"kind":"judged","said":"C:/Sandbox/sample","verdict":"C:/Sandbox/sample"}}}}"#);
    let m = f.collector().refresh().unwrap();
    let mut results: Vec<_> = m.things.iter().filter(|t| t.kind == "find").map(|t| t.fact("result").and_then(|r| r.value.as_str()).unwrap_or("none")).collect();
    results.sort_unstable();
    assert_eq!(results, ["keep", "none", "take it out", "take it out", "worse"]);
}

#[test]
fn rereading_chats_shares_unchanged_rows_with_the_map() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(r#"INSERT INTO projection_projects VALUES('p','C:/Fixture',NULL,NULL,NULL,'Tests',NULL,NULL,NULL);
    INSERT INTO orchestration_v2_projection_threads VALUES
    ('b','Unchanged','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z'),
    ('c','Before','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z');"#);
    let mut c = f.collector();
    let first = c.refresh().unwrap();
    db.exec(r#"INSERT INTO orchestration_v2_projection_threads VALUES('a','New','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:01Z');
    UPDATE orchestration_v2_projection_threads SET title='After', updated_at='2027-01-01T00:00:01Z' WHERE thread_id='c';"#);
    let next = c.refresh().unwrap();
    assert_eq!(get(&next, "chat:demo:a").name, "New");
    assert_eq!(get(&next, "chat:demo:c").name, "After");
    assert_eq!(get(&first, "chat:demo:c").name, "Before");
    let cached = c.cache["t3"].data.things.iter().find(|t| t.id == "chat:demo:b").unwrap();
    assert!(std::ptr::eq(get(&first, "chat:demo:b"), get(&next, "chat:demo:b")));
    assert!(std::ptr::eq(&**cached, get(&next, "chat:demo:b")));
}

#[test]
fn changed_metadata_catches_new_requests_private_scopes_renames_and_removals() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(r#"INSERT INTO projection_projects VALUES('p','C:/Fixture',NULL,NULL,NULL,'Tests',NULL,NULL,NULL);
    INSERT INTO orchestration_v2_projection_threads VALUES
    ('a','Current','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z'),
    ('b','Before','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z'),
    ('c','Gone','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z');"#);
    let mut c = f.collector();
    assert_eq!(get(&c.refresh().unwrap(), "chat:demo:b").name, "Before");
    db.exec(r#"UPDATE orchestration_v2_projection_threads SET deleted_at='now' WHERE thread_id='c';
    UPDATE orchestration_v2_projection_threads SET title='After', updated_at='2027-01-01T00:00:01Z' WHERE thread_id='b';
    INSERT INTO orchestration_v2_projection_runtime_requests VALUES('a','pending',NULL,'command','{"createdAt":"2027-01-01T00:00:02Z"}',NULL);
    "#);
    let m = c.refresh().unwrap();
    assert_eq!(get(&m, "chat:demo:a").state, "waiting on him");
    assert_eq!(
        get(&m, "chat:demo:a").fact("request_type").unwrap().value,
        "approval"
    );
    assert_eq!(
        get(&m, "chat:demo:a").fact("waiting_since").unwrap().value,
        records::date("2027-01-01T00:00:02Z").unwrap()
    );
    assert_eq!(get(&m, "chat:demo:b").name, "After");
    assert!(!m.things.iter().any(|t| t.id == "chat:demo:c"));
    db.exec(r#"UPDATE orchestration_v2_projection_runtime_requests SET status='resolved';
    INSERT INTO orchestration_v2_projection_checkpoint_scopes VALUES('b','{"cwd":"C:/Life/PRIVATE"}');
    "#);
    let m = c.refresh().unwrap();
    assert_eq!(get(&m, "chat:demo:a").state, "idle");
    assert_eq!(get(&m, "chat:demo:b").name, "Private chat");
}

#[test]
fn a_chat_that_waits_for_its_own_job_is_not_idle() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    db.exec(&format!(r#"INSERT INTO projection_projects VALUES('a','{home}/Projects/alpha',NULL,NULL,NULL,'Alpha',NULL,NULL,NULL);
        INSERT INTO orchestration_v2_projection_threads VALUES
        ('waits','One','a','{{"activeProviderThreadId":"p1"}}',NULL,NULL,NULL,'2027-01-01T00:02:00Z'),
        ('watches','Two','a','{{"activeProviderThreadId":"p2"}}',NULL,NULL,NULL,'2027-01-01T00:02:00Z'),
        ('old','Three','a','{{"activeProviderThreadId":"p4"}}',NULL,NULL,NULL,'2027-01-01T00:02:00Z');
        INSERT INTO orchestration_v2_projection_runs VALUES
        ('waits','completed','2027-01-01T00:01:00Z',1),('watches','completed','2027-01-01T00:01:00Z',1),('old','completed','2027-01-01T00:01:00Z',1);
        INSERT INTO orchestration_v2_projection_provider_threads VALUES
        ('waits','{{"id":"p1","pendingBackgroundTasks":[{{"description":"PRIVATE","awaited":true}}]}}','x'),
        ('watches','{{"id":"p2","pendingBackgroundTasks":[{{"description":"PRIVATE"}}]}}','x'),
        ('old','{{"id":"p3","pendingBackgroundTasks":[{{"description":"PRIVATE","awaited":true}}]}}','x');"#));
    let mut c = f.collector();
    let map = c.refresh().unwrap();
    assert_eq!(get(&map, "chat:demo:waits").state, "waiting", "{:?}", map.sources["t3"]);
    // A watcher it doesn't wait for, or one left from an earlier session, changes nothing.
    assert_eq!(get(&map, "chat:demo:watches").state, "finished");
    assert_eq!(get(&map, "chat:demo:old").state, "finished");
    assert!(!serde_json::to_string(&map).unwrap().contains("PRIVATE"));
}

/// Use the same watcher as the window. Neither sample home has a T3 process.
#[test]
fn offline_sources_with_and_without_t3_records() {
    for mode in ["absent", "missing", "closed", "locked"] {
        let records = mode == "closed";
        let f = Fixture::new();
        let _library = f.library();
        let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
        let _lock = if records || mode == "locked" {
            let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
            db.exec(SCHEMA);
            db.exec(&format!("INSERT INTO projection_projects VALUES('p','{home}/Projects/alpha',NULL,NULL,NULL,'Alpha',NULL,NULL,NULL);
                INSERT INTO orchestration_v2_projection_threads VALUES('t','Saved example','p','{{}}',NULL,NULL,NULL,'2026-12-28T15:00:00Z');"));
            if mode == "locked" {
                db.exec("BEGIN EXCLUSIVE;UPDATE orchestration_v2_projection_threads SET title='Changed';");
            }
            Some(db)
        } else {
            if mode == "absent" {
                fs::rename(f.0.join(".t3"), f.0.join("unused")).unwrap();
                assert!(!f.0.join(".t3").exists());
            }
            None
        };
        let project = f.0.join("Projects/alpha");
        for args in [&["init", "--initial-branch=main"][..],
            &["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "--allow-empty", "-m", "Example"]] {
            use std::os::windows::process::CommandExt;
            let out = std::process::Command::new("git").args(args).current_dir(&project)
                .creation_flags(0x08000000).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "NUL").output().unwrap();
            assert!(out.status.success());
        }
        let a = "00000000-0000-0000-0000-000000000011";
        let b = "00000000-0000-0000-0000-000000000012";
        let folder = outside::encoded(&format!("{home}/Projects/alpha").to_lowercase());
        f.put(&format!(".claude/projects/{folder}/{a}.jsonl"), "PRIVATE");
        f.put(&format!(".codex/sessions/2026/12/28/rollout-{b}.jsonl"), "PRIVATE");
        let code = Db::new(&f.0.join(".codex/state_5.sqlite"));
        code.exec("CREATE TABLE threads(id TEXT PRIMARY KEY,rollout_path TEXT,cwd TEXT,name TEXT,title TEXT,created_at INTEGER,updated_at INTEGER,source TEXT,archived INTEGER,updated_at_ms INTEGER);");
        code.exec(&format!("INSERT INTO threads VALUES('{b}','{home}/.codex/sessions/2026/12/28/rollout-{b}.jsonl','{home}/Projects/alpha','PRIVATE','PRIVATE',1780000000,1780000001,'cli',0,1780000001000);"));
        let mut collector = f.collector();
        collector.start = || Ok(None);
        eprintln!("checking offline fixture {mode}");
        let mut published = false;
        collector.watch(std::time::Duration::ZERO, |m| {
            assert_ne!(m.sources["shell"].status, "ok");
            assert_eq!(m.sources["t3"].status == "ok", records);
            assert_eq!(m.things.iter().any(|t| t.id == "chat:demo:t"), records);
            assert!(m.things.iter().any(|t| matches!(t.kind, "catalog_project" | "project") && t.name.eq_ignore_ascii_case("alpha")));
            assert!(m.things.iter().any(|t| t.fact("head").is_some_and(|h| h.value["commit"].as_str().is_some_and(|s| s.len() == 40))));
            for id in ["report:1".to_string(), format!("claude:{a}"), format!("codex:{b}")] {
                let t = get(m, &id);
                assert!(matches!(t.parent.as_deref(), Some("catalog:root:alpha" | "t3:demo:p")), "{id} {:?}", t.parent);
            }
            published = true;
            Ok(())
        }).unwrap();
        assert!(published);
    }
}

#[test]
fn a_late_git_check_keeps_the_last_commit_and_retries() {
    let mut cache = BTreeMap::new();
    let root = Fixture::new();
    let files = [root.0.join("Projects/alpha")];
    for (attempt, expected) in ["unknown", "ok", "stale", "stale", "ok"].into_iter().enumerate() {
        let mut r = Refresh { old: &mut cache, current: Default::default(), at: now() + attempt as i64 };
        if attempt == 2 { fs::write(files[0].join("changed"), "a").unwrap(); }
        if attempt == 2 { r.old.get_mut("git:root:alpha").unwrap().source.checked = 0; }
        r.read("git:root:alpha", "git", 3600, &files, |b| {
            if matches!(attempt, 0 | 2 | 3) { return Err("provider timed out".into()) }
            b.fact("root:alpha", "head", json!({"commit": attempt}));
            Ok(())
        });
        let got = &r.current["git:root:alpha"];
        assert_eq!(got.source.status, expected);
        if attempt > 0 {
            assert_eq!(got.data.facts[0].1.value["commit"], if attempt == 4 { 4 } else { 1 });
        }
        r.done();
    }
}

/// The rows of a map and its counts, whenever they were read and in whatever order.
fn plainly(m: &Map) -> Vec<String> {
    let mut v: Vec<String> = m.things.iter().map(|t| {
        let mut facts: Vec<String> = t.facts.iter().map(|f| format!("{}={} from {} {:?}", f.key, f.value, f.source, f.reason)).collect();
        facts.sort();
        format!("{} in {:?}: {} {} {} {} {} {facts:?}", t.id, t.parent, t.kind, t.name, t.state, t.source, t.proof)
    }).collect();
    v.sort();
    v.push(format!("{:?}", m.counts));
    v
}

#[test]
fn changing_only_the_jobs_gives_the_same_map_as_reading_it_all() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    db.exec(&format!(r#"INSERT INTO projection_projects VALUES('p','{home}/Projects/alpha',NULL,NULL,NULL,'Alpha',NULL,NULL,NULL);
 INSERT INTO orchestration_v2_projection_threads VALUES('t','Example','p','{{}}',NULL,NULL,NULL,'2027-01-01T00:00:00Z');"#));
    let mut kept = f.collector();
    let job = |id: &str, state: &str, project: &str, more: &str| format!(r#"{{"id":"{id}","state":"{state}","name":"build","project":"{project}"{more}}}"#);
    let chat = r#","why":"Made up","ram_gb":2.5,"chat":{"id":"t"}"#;
    let mut lists = vec![];
    for (n, jobs) in [
        vec![],
        vec![job("a", "running", "alpha", "")],
        vec![job("a", "running", "alpha", ""), job("b", "waiting", "nowhere", "")],
        vec![job("b", "running", "nowhere", chat)],
        vec![job("b", "waiting", "nowhere", chat), job("c", "running", "beta", r#","paused":true"#)],
        vec![job("c", "running", "beta", ""), job("d", "running", "alpha", r#","chat":{"id":"unheard-of"}"#)],
        vec![],
    ].into_iter().enumerate() {
        let quiet = if n % 2 == 1 { r#"{"start":1,"end":2,"project":"alpha"}"# } else { "" };
        f.put("AppData/Local/Rocker Map/sources/jobs.json", &format!(r#"{{"at":{},"version":1,"jobs":[{}],"quiet":[{quiet}],"pc":{{"cpu_pct":{n}}}}}"#, now(), jobs.join(",")));
        if let Some(c) = kept.cache.get_mut("jobs") { c.source.checked = 0 }
        let (a, b) = (kept.collect(true, true).unwrap(), f.collector().collect(true, true).unwrap());
        assert_eq!(plainly(&a), plainly(&b), "list {n}");
        lists.push(a);
    }
    // Nothing but the jobs, the PC, and the projects they're for were made again.
    for m in lists.windows(2) {
        let shared: HashSet<_> = m[0].things.shares().map(Arc::as_ptr).collect();
        let new: Vec<_> = m[1].things.shares().filter(|t| !shared.contains(&Arc::as_ptr(t))).map(|t| t.kind).collect();
        assert!(new.iter().all(|k| matches!(*k, "job" | "booking" | "pc" | "project" | "catalog_project")), "{new:?}");
    }
}

#[test]
fn the_job_list_comes_from_its_file_while_that_is_kept_up() {
    let f = Fixture::new();
    let script = f.0.join("ws/jobs.json");
    let write = |version: u32, at: f64, id: &str| f.put("ws/jobs.json", &format!(r#"{{"version":1,"at":1,"jobs":[{{"id":"{id}"}}],"snapshot":{{"version":{version},"n":1,"written_at":{at},"card_at":null}}}}"#));
    let mut asked = system::Asked::default();
    let times = std::cell::Cell::new(0);
    let mut read = |now: f64, says: Read<&str>| system::jobs_from(&script, now, &mut asked, |_| { times.set(times.get() + 1); says.map(|s| s.as_bytes().to_vec()) }).map(|b| String::from_utf8(b).unwrap());
    write(1, 1000., "in-the-file");
    for now in [996., 1000., 1029.] { assert!(read(now, Err("not asked".into())).unwrap().contains("in-the-file")) }
    assert_eq!(times.get(), 0, "nothing is started while the file is kept up");
    // Too old, and too far ahead. The queue is asked once, and not again for a minute.
    assert_eq!(read(1031., Ok("asked")).unwrap(), "asked");
    assert_eq!(read(990., Ok("asked again")).unwrap(), "asked");
    write(2, 1031., "of-a-later-kind");
    assert_eq!(read(1032., Ok("asked again")).unwrap(), "asked");
    f.put("ws/jobs.json", "half a li");
    assert_eq!(read(1033., Ok("asked again")).unwrap(), "asked");
    assert_eq!(times.get(), 1);
    // Back to the file as soon as it's fresh. What was asked for before that isn't shown again.
    write(1, 1040., "back");
    assert!(read(1041., Err("not asked".into())).unwrap().contains("back"));
    // Windows refuses a read while the file is swapped. The last list is kept for as long as it's fresh.
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _held = fs::OpenOptions::new().read(true).share_mode(0).open(f.0.join("ws/jobs.json")).unwrap();
        assert!(read(1042., Err("not asked".into())).unwrap().contains("back"));
        assert!(read(1080., Err("not asked".into())).is_err());
    }
    assert!(read(1042., Err("not asked".into())).unwrap().contains("back"));
    fs::remove_file(f.0.join("ws/jobs.json")).unwrap();
    assert!(read(1042., Ok("asked again")).is_err(), "the last good list is kept by the one who asked");
    assert_eq!(times.get(), 1);
}

#[test]
fn privacy_kept_file_paths_follow_their_owner_and_new_checkpoints() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(r#"INSERT INTO projection_projects VALUES('p','C:/Fixture',NULL,NULL,NULL,'Tests',NULL,NULL,NULL);
    INSERT INTO orchestration_v2_projection_threads VALUES
    ('a','Current','p','{}',NULL,NULL,NULL,'2027-01-01T00:00:00Z');
    INSERT INTO orchestration_v2_projection_checkpoints VALUES
    ('a','ready','2027-01-01T00:00:01Z','{"files":[{"path":"first.rs"},{"path":"sample.png"}]}');"#);
    let mut c = f.collector();
    let first = c.look(feed::Look::Chats).unwrap();
    let ids: Vec<_> = first.things.iter().filter(|t| matches!(t.kind, "change" | "picture")).map(|t| t.id.clone()).collect();
    assert_eq!(ids.len(), 2);
    let again = c.look(feed::Look::Chats).unwrap();
    assert!(ids.iter().all(|id| again.paths.get(id).is_some()));
    db.exec(r#"UPDATE projection_projects SET workspace_root='C:/Moved';
    INSERT INTO orchestration_v2_projection_checkpoints VALUES
    ('a','ready','2027-01-01T00:00:02Z','{"files":[{"path":"first.rs","kind":"modified"},{"path":"second.rs"}]}');"#);
    let moved = c.look(feed::Look::Chats).unwrap();
    assert_eq!(moved.paths.get("t3:demo:p").unwrap(), "C:/Moved");
    let files: Vec<_> = moved.things.iter().filter(|t| matches!(t.kind, "change" | "picture")).collect();
    assert_eq!(files.len(), 3);
    let changed = files.iter().find(|t| t.name == "first.rs").unwrap();
    assert_eq!(moved.paths.get(&changed.id).unwrap(), "C:/Moved/first.rs");
    assert_eq!(first.paths.get(&changed.id).unwrap(), "C:/Fixture/first.rs");
    db.exec(r#"INSERT INTO orchestration_v2_projection_checkpoint_scopes VALUES('a','{"cwd":"C:/Life/Hidden"}');"#);
    let hidden = c.look(feed::Look::Chats).unwrap();
    assert_eq!(get(&hidden, "chat:demo:a").name, "Private chat");
    for t in files {
        assert!(!hidden.things.iter().any(|row| row.id == t.id));
        assert!(hidden.paths.get(&t.id).is_none());
    }
}

#[test]
fn helper_folder_appears_and_goes_without_touching_the_session() {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec("INSERT INTO projection_projects VALUES('p','C:/Fixture',NULL,NULL,NULL,'Tests',NULL,NULL,NULL);");
    let id = "00000000-0000-0000-0000-0000000000af";
    let base = format!(".claude/projects/elsewhere/{id}");
    f.put(&format!("{base}.jsonl"), "PRIVATE");
    File::options().write(true).open(f.0.join(format!("{base}.jsonl"))).unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200)).unwrap();
    let mut c = f.collector();
    let mut found = || {
        let map = c.refresh().unwrap();
        assert!(map.things.iter().any(|t| t.id == format!("claude:{id}")));
        map.things.iter().any(|t| t.id == format!("claude:{id}:new"))
    };
    assert!(!found());
    f.put(&format!("{base}/subagents/agent-new.jsonl"), "PRIVATE");
    assert!(found());
    fs::rename(f.0.join(&base), f.0.join(format!("{base}-old"))).unwrap();
    assert!(!found());
}
