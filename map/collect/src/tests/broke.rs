//! Regression cases from the independent review. All files are synthetic.
use super::*;
const A: &str = "00000000-0000-0000-0000-0000000000a1";
const B: &str = "00000000-0000-0000-0000-0000000000b2";
fn sessions(f: &Fixture) {
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    let folder = outside::encoded(&format!("{home}/Projects/alpha").to_lowercase());
    f.put(&format!(".claude/projects/{folder}/{A}.jsonl"), "PRIVATE");
    f.put(&format!(".codex/sessions/2026/12/28/rollout-{B}.jsonl"), "PRIVATE");
    let code = Db::new(&f.0.join(".codex/state_5.sqlite"));
    code.exec("CREATE TABLE threads(id TEXT PRIMARY KEY,rollout_path TEXT,cwd TEXT,name TEXT,title TEXT,created_at INTEGER,updated_at INTEGER,source TEXT,archived INTEGER,updated_at_ms INTEGER);");
    code.exec(&format!("INSERT INTO threads VALUES('{B}','{home}/.codex/sessions/2026/12/28/rollout-{B}.jsonl','{home}/Projects/alpha','PRIVATE','PRIVATE',1780000000,1780000001,'cli',0,1780000001000);"));
}
fn fill(f: &Fixture, db: &Db) {
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    db.exec(SCHEMA);
    db.exec(&format!(r#"INSERT INTO projection_projects VALUES('p','{home}/Projects/alpha',NULL,NULL,NULL,'Alpha',NULL,NULL,NULL);
      INSERT INTO orchestration_v2_projection_threads VALUES('one','Claude chat','p','{{}}',NULL,NULL,NULL,'2026-12-28T15:00:00Z'),('two','Codex chat','p','{{}}',NULL,NULL,NULL,'2026-12-28T15:00:00Z');
      INSERT INTO orchestration_v2_projection_provider_threads VALUES('one','{{"nativeThreadRef":{{"nativeId":"{A}"}}}}','claudeAgent'),('two','{{"nativeThreadRef":{{"nativeId":"{B}"}}}}','codex');"#));
}
fn look(name: &str, f: &Fixture) {
    let mut c = f.collector();
    c.start = || Ok(None);
    let mut shown = false;
    c.watch(std::time::Duration::ZERO, |m| {
        if name.contains("privacy") {
            no_names(m);
            assert!(!m.things.iter().any(|t| matches!(t.kind, "report" | "chat" | "helper")));
            shown = true;
            return Ok(());
        }
        assert_eq!(m.things.iter().filter(|t| t.kind == "report").count(), 2, "{name}");
        let chats: Vec<_> = m.things.iter().filter(|t| matches!(t.kind, "chat"|"helper"|"archived_chat")).collect();
        assert_eq!(chats.len(), 2, "{name}");
        if name.contains("session table") {
            assert!(chats.iter().all(|t| t.id.starts_with("chat:demo:")));
        }
        shown = true;
        Ok(())
    }).unwrap();
    assert!(shown, "{name}");
}
/// Check the actual watcher once after a clean close, including any SQLite side files.
#[test]
fn closed_wal_read_preserves_database_bytes() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new();
    let dir = f.0.join(".t3/userdata");
    let path = dir.join("statev2.sqlite");
    {
        let db = Db::new(&path);
        db.exec("PRAGMA journal_mode=WAL");
        fill(&f, &db);
    }
    let files = || {
        let mut names = fs::read_dir(&dir).unwrap().map(|entry| {
            let file = entry.unwrap();
            (file.file_name(), file.metadata().unwrap().len())
        }).collect::<Vec<_>>();
        names.sort();
        names
    };
    let hash = || Sha256::digest(fs::read(&path).unwrap()).iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert!(!dir.join("statev2.sqlite-wal").exists() && !dir.join("statev2.sqlite-shm").exists());
    let before = hash();
    println!("Before {before} {:?}", files());
    let mut reader = f.collector();
    reader.start = || Ok(None);
    let mut reads = 0;
    reader.watch(std::time::Duration::ZERO, |map| {
        reads += 1;
        assert_eq!(map.sources["t3"].status, "ok");
        assert_eq!(map.counts["chat"], Some(2));
        Ok(())
    }).unwrap();
    drop(reader);
    let after = hash();
    println!("After {after} {:?}", files());
    assert_eq!(reads, 1);
    assert_eq!(before, after);
}

#[test]
fn broke_records() {
    let f = Fixture::new(); let _l = f.library(); sessions(&f);
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite")); fill(&f, &db);
    look("usual, T3 shut", &f);
    db.exec("ALTER TABLE orchestration_v2_projection_checkpoints RENAME COLUMN captured_at TO time_v3;");
    look("newer T3, one column renamed, fresh start", &f);
    drop(db);

    let f = Fixture::new(); let _l = f.library(); sessions(&f);
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite")); fill(&f, &db);
    db.exec("ALTER TABLE provider_session_runtime RENAME TO provider_session_runtime_v3;");
    look("newer T3, the session table renamed", &f);
    drop(db);

    for (name, bytes) in [("empty file (0 bytes)", vec![]), ("half written: garbage", b"SQLite format 3\0garbage garbage garbage".repeat(200)), ("not a database", b"hello".repeat(3000))] {
        let f = Fixture::new(); let _l = f.library(); sessions(&f);
        fs::write(f.0.join(".t3/userdata/statev2.sqlite"), bytes).unwrap();
        look(name, &f);
    }
    let f = Fixture::new(); let _l = f.library(); sessions(&f);
    let p = f.0.join(".t3/userdata/statev2.sqlite");
    { let db = Db::new(&p); fill(&f, &db); }
    let b = fs::read(&p).unwrap(); fs::write(&p, &b[..b.len() / 2]).unwrap();
    look("cut in half", &f);

    let f = Fixture::new(); let _l = f.library(); sessions(&f);
    { let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite")); fill(&f, &db); }
    fs::remove_file(f.0.join("Projects/pc-map/.cache/privacy.json")).unwrap();
    look("privacy.json missing", &f);

    let f = Fixture::new(); let _l = f.library(); sessions(&f);
    { let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite")); fill(&f, &db); }
    fs::remove_file(f.0.join(".t3/userdata/environment-id")).unwrap();
    look("environment-id missing", &f);
}


// Simulate a slow provider before the offline reader rests. No live T3, no
// real database. The settings change just after that second full read.
fn offline_changes(locked: bool, twice: bool) {
    use std::time::Instant;
    let (f, db, mut c) = opened();
    if locked { db.exec("BEGIN EXCLUSIVE; UPDATE orchestration_v2_projection_threads SET title='Changed';") }
    c.start = || {
        std::thread::sleep(Duration::from_millis(3600));
        Ok(Some(1798761600000))
    };
    let original = fs::read_to_string(f.0.join(RULES)).unwrap();
    let mut seen = 0;
    let mut began = Instant::now();
    let mut times = vec![];
    c.watch(Duration::from_secs(26), |m| {
        assert_ne!(m.sources["shell"].status, "ok");
        seen += 1;
        if seen <= 2 {
            assert_eq!(get(m, "chat:demo:one").name, "Claude chat");
            if locked { assert_eq!(m.sources["t3"].status, "stale") }
            if seen == 2 {
                began = Instant::now();
                f.put(RULES, "{");
            }
        } else if times.is_empty() || twice && times.len() < 3 {
            no_names(m);
            let damaged = m.sources["t3"].reason.as_deref().unwrap().starts_with("Private topic settings");
            assert_eq!(damaged, times.is_empty());
            times.push(began.elapsed());
            if twice && times.len() < 3 {
                began = Instant::now();
                f.put(RULES, if times.len() == 1 { HIDE } else { &original });
            }
        }
        Ok(())
    }).unwrap();
    eprintln!("offline locked={locked} twice={twice} privacy delays {times:?}, since last change {:?}", began.elapsed());
    assert_eq!(times.len(), if twice { 3 } else { 1 });
    assert!(times.iter().all(|t| *t < Duration::from_secs(10)), "{times:?}");
    if locked { db.exec("ROLLBACK;") }
}
#[test]
fn privacy_offline_locked_after_a_slow_read() { offline_changes(true, false) }
#[test]
fn privacy_offline_closed_after_a_slow_read() { offline_changes(false, false) }
#[test]
fn privacy_offline_locked_settings_change_twice_then_back() { offline_changes(true, true) }


/// Opt-in because the idle check needs a full minute, with no other test
/// sharing its thread. No providers, databases, or subprocesses in the loop.
#[test]
#[ignore = "times one minute of privacy checks"]
fn privacy_minute() {
    use std::time::Instant;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    fn cpu() -> f64 {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: four writable counters for this thread only.
        unsafe { GetThreadTimes(GetCurrentThread(), &mut start, &mut end, &mut kernel, &mut user).unwrap() }
        [kernel, user].iter().map(|v| (((v.dwHighDateTime as u64) << 32) | v.dwLowDateTime as u64) as f64 / 1e7).sum()
    }
    let f = Fixture::new();
    let (text, _) = t3::policy(&f.0).unwrap();
    let expected = records::checksum(text.as_bytes());
    let (start, first) = (Instant::now(), cpu());
    let mut spent = Duration::ZERO;
    let mut longest = Duration::ZERO;
    for second in 1..=60 {
        let at = Instant::now();
        let (s, _) = t3::checked_policy(&f.0, true).unwrap();
        assert_eq!(records::checksum(s.as_bytes()), expected);
        // Include the independent window monitor's settings read and parse.
        assert_eq!(t3::policy(&f.0).unwrap().0, text);
        let cost = at.elapsed();
        spent += cost;
        longest = longest.max(cost);
        std::thread::sleep(Duration::from_secs(second).saturating_sub(start.elapsed()));
    }
    let used = cpu() - first;
    let wall = start.elapsed().as_secs_f64();
    eprintln!("60 pairs of checks, {} bytes, {wall:.3} s elapsed, {used:.6} s CPU ({:.4}% of one core), {spent:?} in checks, worst {longest:?}", text.len(), used*100./wall);
    assert!(used < wall/100.);
}

// All reads below reuse one Collector, like a window left open through a rule change.
const RULES: &str = "Projects/pc-map/.cache/privacy.json";
const HIDE: &str = r#"{"prefixes":["Claude","Codex","Rose"],"keep":["Rose guide"]}"#;
fn snapshot(c: &mut Collector) -> Map {
    if let Some(t3) = c.cache.get_mut("t3") { t3.source.checked = 0 }
    c.collect(false, true).unwrap()
}
fn no_names(m: &Map) {
    assert_eq!(m.sources["t3"].status, "unknown");
    assert!(m.things.iter().filter(|t| matches!(t.kind, "chat" | "helper" | "archived_chat"))
        .all(|t| t.name == "Private chat"));
    let text = serde_json::to_string(m).unwrap();
    for name in ["Claude chat", "Codex chat", "Bolt sketch", "notes-hidden.rs"] {
        assert!(!text.contains(name), "old name in the map: {name}");
    }
}
fn opened() -> (Fixture, Db, Collector) {
    let f = Fixture::new();
    sessions(&f);
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    fill(&f, &db);
    db.exec(r#"INSERT INTO orchestration_v2_projection_checkpoints VALUES
      ('one','ready','2026-12-28T15:00:00Z','{"files":[{"path":"notes-hidden.rs"}]}');"#);
    let mut c = f.collector();
    let shown = snapshot(&mut c);
    assert_eq!(get(&shown,"chat:demo:one").name, "Claude chat");
    assert!(shown.things.iter().any(|t| t.name == "notes-hidden.rs"));
    (f,db,c)
}
#[test]
fn privacy_missing_and_damaged_then_restored() {
    let (f, _db, mut c) = opened();
    let original = fs::read(f.0.join(RULES)).unwrap();
    for damaged in [false, true] {
        if damaged { f.put(RULES,"{") } else { fs::remove_file(f.0.join(RULES)).unwrap() }
        let m = c.collect(true, true).unwrap();
        no_names(&m);
        assert!(m.sources["t3"].reason.as_deref().unwrap().starts_with("Private topic settings"));
        fs::write(f.0.join(RULES), &original).unwrap();
        assert_eq!(get(&c.collect(true,true).unwrap(),"chat:demo:one").name, "Claude chat");
    }
}
fn rules_after_failure(fail: &str, heal: &str) {
    rules_after_failed(fail, heal, snapshot);
    // F5 forgets what was remembered. When its read fails, it shows just what any other failed read does.
    rules_after_failed(fail, heal, |c| {
        let shown = |m: &Map| -> Vec<_> { m.things.iter().map(|t| (t.id.clone(), t.parent.clone(), t.name.clone(), t.state)).collect() };
        let usual = shown(&snapshot(c));
        let m = c.look(feed::Look::All).unwrap();
        assert_eq!(shown(&m), usual);
        // A second one starts from what the first left.
        assert_eq!(shown(&c.look(feed::Look::All).unwrap()), usual);
        if m.sources["t3"].status != "unknown" {
            assert!(!m.things.iter().any(|t| t.id == format!("claude:{A}") || t.id == format!("codex:{B}")), "a chat of T3's shows as one outside it");
        }
        m
    });
}
fn rules_after_failed(fail: &str, heal: &str, read: fn(&mut Collector) -> Map) {
    let (f,db,mut c) = opened();
    db.exec(fail);
    let same = read(&mut c);
    assert_eq!(same.sources["t3"].status,"stale");
    assert_eq!(get(&same,"chat:demo:one").name, "Claude chat");
    f.put(RULES,HIDE);
    no_names(&read(&mut c));
    db.exec(heal);
    let back = c.collect(true,true).unwrap();
    assert_eq!(back.sources["t3"].status,"ok");
    assert_eq!(get(&back,"chat:demo:one").name, "Private chat");
    f.put(RULES,r#"{"prefixes":[],"keep":[]}"#);
    assert_eq!(get(&c.collect(true,true).unwrap(),"chat:demo:one").name, "Claude chat");
}
#[test]
fn privacy_locked_records_only_keep_names_under_the_original_rules() {
    rules_after_failure("BEGIN EXCLUSIVE; UPDATE orchestration_v2_projection_threads SET title='Changed';","ROLLBACK;");
}
#[test]
fn privacy_after_a_t3_column_rename() {
    rules_after_failure("ALTER TABLE orchestration_v2_projection_threads RENAME COLUMN title TO title_v3;",
                        "ALTER TABLE orchestration_v2_projection_threads RENAME COLUMN title_v3 TO title;");
}
#[test]
fn privacy_skipped_read_checks_contents_even_with_an_old_timestamp() {
    let (f,_db,mut c) = opened();
    let p = f.0.join(RULES);
    let old = UNIX_EPOCH + Duration::from_secs(12345678);
    let date = || OpenOptions::new().write(true).open(&p).unwrap().set_modified(old).unwrap();
    f.put(RULES,r#"{"prefixes":["Garden"],"keep":[]}"#);
    date();
    assert_eq!(get(&snapshot(&mut c),"chat:demo:one").name,"Claude chat");
    f.put(RULES,r#"{"prefixes":["Claude"],"keep":[]}"#);
    date();
    assert_eq!(get(&c.collect(true,true).unwrap(),"chat:demo:one").name,"Private chat");
}

#[test]
fn privacy_outside_names_helpers_and_an_incomplete_t3_installation() {
    let f = Fixture::new();
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    let db = Db::new(&path);
    fill(&f,&db);
    fs::create_dir_all(f.0.join(".codex")).unwrap();
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    let code = Db::new(&f.0.join(".codex/state_5.sqlite"));
    code.exec("CREATE TABLE threads(id TEXT PRIMARY KEY,rollout_path TEXT,cwd TEXT,name TEXT,title TEXT,created_at INTEGER,updated_at INTEGER,source TEXT,archived INTEGER,updated_at_ms INTEGER);");
    let rose = "00000000-0000-4000-8000-0000000000c3";
    let guide = "00000000-0000-4000-8000-0000000000d4";
    let child = "00000000-0000-4000-8000-0000000000e5";
    let helper = format!(r#"{{"subagent":{{"thread_spawn":{{"parent_thread_id":"{guide}"}}}}}}"#);
    for (id,name,source) in [(B,"Bolt sketch","cli"),(rose,"Rose codex","cli"),(guide,"Rose guide","cli"),(child,"Child sketch",&helper[..])] {
        let file = format!(".codex/sessions/2026/12/28/rollout-{id}.jsonl");
        f.put(&file,"fixture");
        code.exec(&format!("INSERT INTO threads VALUES('{id}','{home}/{file}','{home}/Projects/alpha','{name}','other',1780000000,1780000001,'{source}',0,1780000001000);"));
    }
    let mut c = f.collector();
    let first = snapshot(&mut c);
    let name = |m: &Map,id: &str| get(m,&format!("codex:{id}")).name.clone();
    assert_eq!(name(&first,rose),"Rose codex");
    assert_eq!(name(&first,child),"Child sketch");
    f.put(RULES,HIDE);
    for m in [c.collect(true,true).unwrap(),snapshot(&mut f.collector())] {
        assert_eq!(name(&m,rose),"Private chat");
        assert_eq!(name(&m,guide),"Rose guide");
        assert_eq!(name(&m,child),"Private chat");
        assert!(!serde_json::to_string(&m).unwrap().contains("Bolt sketch"));
    }
    drop(c);
    drop(db);
    fs::rename(&path,f.0.join("offline")).unwrap();
    let missing = snapshot(&mut f.collector());
    no_names(&missing);
    assert_eq!(name(&missing,B),"Private chat");
    fs::rename(f.0.join(".t3"),f.0.join("elsewhere")).unwrap();
    let independent = snapshot(&mut f.collector());
    assert_eq!(name(&independent,B),"Bolt sketch");
    assert_eq!(name(&independent,rose),"Private chat");
    assert_eq!(name(&independent,guide),"Rose guide");
    assert_eq!(name(&independent,child),"Private chat");
    f.put(RULES,"{");
    no_names(&snapshot(&mut f.collector()));
}

#[test]
fn privacy_named_claude_session_and_helpers() {
    use windows::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentProcess,GetProcessTimes}};
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    fill(&f,&db);
    let id = "00000000-0000-4000-8000-0000000000a3";
    let cwd = f.0.join("Projects/alpha");
    let folder = outside::encoded(&cwd.to_string_lossy().to_lowercase());
    f.put(&format!(".claude/projects/{folder}/{id}.jsonl"), "fixture");
    f.put(&format!(".claude/projects/{folder}/{id}/subagents/agent-helper.jsonl"), "fixture");
    let [mut born, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the test uses its own running process and four separate outputs.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut born, &mut end, &mut kernel, &mut user) }.unwrap();
    let start = (u64::from(born.dwHighDateTime) << 32) | u64::from(born.dwLowDateTime);
    let pid = std::process::id();
    f.put(&format!(".claude/sessions/{pid}.json"), &json!({
        "sessionId":id,"pid":pid,"procStart":start.to_string(),"status":"idle",
        "cwd":cwd,"name":"Rose sketch","nameSource":"user"
    }).to_string());
    let mut c = f.collector();
    let parent = format!("claude:{id}");
    let child = format!("{parent}:helper");
    assert_eq!(get(&snapshot(&mut c), &parent).name,"Rose sketch");
    f.put(RULES,HIDE);
    let m = snapshot(&mut c);
    assert_eq!(get(&m, &parent).name,"Private chat");
    assert_eq!(get(&m, &child).name,"Private chat");
    f.put(RULES,r#"{"prefixes":["Rose"],"keep":["Rose sketch"]}"#);
    let m = snapshot(&mut c);
    assert_eq!(get(&m, &parent).name,"Rose sketch");
    assert_eq!(get(&m, &child).name,"Private chat");
}

#[test]
fn privacy_rule_replaced_during_a_streaming_read_preserves_unaffected_names() {
    let (f,_db,mut c) = opened();
    OpenOptions::new().write(true).open(f.0.join(RULES)).unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(12345678)).unwrap();
    snapshot(&mut c);
    c.cache.remove("jobs");
    // T3's previous snapshot is already selected when the parallel queue read starts.
    c.queue = |p| {
        let base = std::env::temp_dir().join("pc-map-fixtures").canonicalize().unwrap();
        let path = p.canonicalize().unwrap();
        let home = path.ancestors().find(|dir| dir.parent() == Some(base.as_path())).expect("fixture only");
        assert_eq!(path, home.join("AppData/Local/Rocker Map/sources/jobs.json"));
        let policy = home.join(RULES).canonicalize().unwrap();
        assert!(policy.starts_with(home));
        fs::write(policy, r#"{"prefixes":["Claude"],"keep":[]}"#).unwrap();
        fs::read(p).map_err(error)
    };
    let m = c.collect(true, true).unwrap();
    assert_eq!(m.sources["t3"].status, "ok");
    assert_eq!(get(&m, "chat:demo:one").name, "Private chat");
    assert_eq!(get(&m, "chat:demo:two").name, "Codex chat");
}

/// The rule is taken back between the look at the settings and the read of the chats. The names must come back.
#[test]
fn privacy_taken_back_during_a_read_shows_the_names_again() {
    let (f, _db, mut c) = opened();
    let open = fs::read_to_string(f.0.join(RULES)).unwrap();
    f.put(RULES, HIDE);
    assert_eq!(get(&c.collect(true, true).unwrap(), "chat:demo:one").name, "Private chat");
    let read = |c: &Collector| {
        let old = &c.cache["t3"].data;
        assert_eq!(old.policy.as_deref(), Some(HIDE));
        let mut b = Batch::at("t3", now());
        t3::read(&mut b, &f.0.join(".t3/userdata/statev2.sqlite"), &f.0, &Default::default(), None, t3::History::from(old)).unwrap();
        b.things.iter().find(|t| t.id == "chat:demo:one").unwrap().name.clone()
    };
    assert_eq!(read(&c), "Private chat");
    f.put(RULES, &open);
    assert_eq!(read(&c), "Claude chat");
}

/// With T3 closed its chats are read when something of T3's changes, and not over and over. A change still shows within seconds,
/// one that leaves the size and time of the files alone too.
#[test]
fn a_closed_t3_is_read_again_only_when_its_database_changes() { closed("WAL") }
/// Without a log SQLite keeps no index file beside the database, and its own journal is gone again after each change.
#[test]
fn a_closed_t3_without_a_log_is_read_again_when_its_database_changes() { closed("DELETE") }
fn closed(journal: &str) {
    use std::time::Instant;
    let f = Fixture::new();
    sessions(&f);
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    let db = Db::new(&path);
    db.exec(&format!("PRAGMA busy_timeout=2000;PRAGMA journal_mode={journal};"));
    fill(&f, &db);
    // The first copy out of the log makes the database bigger, so that's done before anyone looks.
    db.exec("PRAGMA wal_checkpoint(RESTART);");
    let mut c = f.collector();
    c.start = || Ok(None);
    let shm = f.0.join(".t3/userdata/statev2.sqlite-shm");
    let wal = f.0.join(".t3/userdata/statev2.sqlite-wal");
    let files: Vec<&Path> = if journal == "WAL" { vec![&path, &wal] } else { vec![&path] };
    let times = |p: &Path| { let m = fs::metadata(p).unwrap(); (m.len(), m.modified().unwrap()) };
    let (begun, mut reads, mut shown, mut quiet) = (Instant::now(), vec![], vec![], 0);
    let mut renamed: Option<Instant> = None;
    c.watch(Duration::from_secs(24), |m| {
        assert_eq!(m.sources["t3"].status, "ok");
        let checked = m.sources["t3"].checked;
        if reads.last() != Some(&checked) { reads.push(checked) }
        let name = get(m, "chat:demo:one").name.clone();
        if let Some(at) = renamed.filter(|_| name == format!("Renamed {}", shown.len() + 1)) {
            shown.push(at.elapsed());
            renamed = None;
        }
        if renamed.is_none() && shown.len() < 2 && begun.elapsed() > Duration::from_secs(if shown.is_empty() { 9 } else { 0 }) {
            if shown.is_empty() { quiet = reads.len() }
            let was: Vec<_> = files.iter().map(|p| times(p)).collect();
            // Once the log has been copied into the database, the next change starts it over, and its size stays too.
            db.exec(&format!("PRAGMA wal_checkpoint(RESTART);UPDATE orchestration_v2_projection_threads SET title='Renamed {0}',updated_at='2026-12-28T16:0{0}:00Z' WHERE thread_id='one';", shown.len() + 1));
            for (p, (size, t)) in files.iter().zip(was) {
                File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
                assert_eq!(times(p), (size, t), "neither the size nor the time gives it away");
            }
            assert_eq!((shm.exists(), wal.exists()), (journal == "WAL", journal == "WAL"));
            renamed = Some(Instant::now());
        }
        Ok(())
    }).unwrap();
    eprintln!("closed: {} reads in all, {quiet} before the first change, changes shown after {shown:?}", reads.len());
    // The first read, one more as the loop starts, and one if the reader's own look left a file beside the database.
    assert!(quiet <= 3, "{quiet} reads with nothing changed");
    assert_eq!(shown.len(), 2, "both changes show");
    // It looks every five seconds, and each change comes just after a look. The rest is for reading it on a busy PC.
    assert!(shown.iter().all(|t| *t < Duration::from_secs(7)), "{shown:?}");
}
/// What T3 can change in its records while the map only reads them. Each change moves the chat's updated time just as T3's own
/// code does: a rename, an archive, and a move do, and giving a whole project another folder leaves its chats' times alone.
#[test]
fn every_change_t3_makes_to_a_chat_is_noticed_at_the_next_read() {
    let f = Fixture::new();
    sessions(&f);
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    fill(&f, &db);
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    let chats = "orchestration_v2_projection_threads";
    db.exec(&format!(r#"INSERT INTO projection_projects VALUES('q','{home}/Projects/beta',NULL,NULL,NULL,'Beta',NULL,NULL,NULL),('l','{home}/Life/Top',NULL,NULL,NULL,'Hidden',NULL,NULL,NULL);
      INSERT INTO {chats} VALUES('old','Old chat','p','{{}}',NULL,NULL,'2026-12-28T15:01:00Z','2026-12-28T15:01:00Z'),
      ('gone','Gone chat','p','{{}}',NULL,NULL,'2026-12-28T15:01:00Z','2026-12-28T15:01:00Z'),
      ('three','Third chat','q','{{}}',NULL,NULL,NULL,'2026-12-28T15:00:00Z'),
      ('four','Fourth chat','q','{{"worktreePath":"{home}/Projects/beta/tree"}}',NULL,NULL,NULL,'2026-12-28T15:00:00Z'),
      ('five','Fifth chat','q','{{}}',NULL,NULL,'2026-12-28T15:01:00Z','2026-12-28T15:01:00Z'),
      ('six','Sixth chat','q','{{"lineage":{{"parentThreadId":"three"}}}}',NULL,NULL,NULL,'2026-12-28T15:00:00Z');"#));
    let mut c = f.collector();
    c.start = || Ok(None);
    let first = snapshot(&mut c);
    assert_eq!(first.sources["t3"].status, "ok");
    for (id, name) in [("one", "Claude chat"), ("old", "Old chat"), ("three", "Third chat"), ("four", "Fourth chat"), ("five", "Fifth chat"), ("six", "Sixth chat")] {
        assert_eq!(get(&first, &format!("chat:demo:{id}")).name, name);
    }
    let mut missed = vec![];
    let mut step = |what: &str, sql: String, ok: &dyn Fn(&Map) -> bool| {
        db.exec(&sql);
        let m = snapshot(&mut c);
        assert_eq!(m.sources["t3"].status, "ok", "{what}");
        if !ok(&m) { missed.push(what.to_owned()) }
    };
    let name = |m: &Map, id: &str| get(m, &format!("chat:demo:{id}")).name.clone();
    let has = |m: &Map, id: &str| m.things.iter().any(|t| t.id == format!("chat:demo:{id}"));
    step("a rename", format!("UPDATE {chats} SET title='New name',updated_at='2026-12-28T16:01:00Z' WHERE thread_id='one';"), &|m| name(m, "one") == "New name");
    step("an archive", format!("UPDATE {chats} SET archived_at='2026-12-28T16:02:00Z',updated_at='2026-12-28T16:02:00Z' WHERE thread_id='one';"), &|m| get(m, "chat:demo:one").state == "archived");
    step("a rename of an archived chat", format!("UPDATE {chats} SET title='Newer name',updated_at='2026-12-28T16:03:00Z' WHERE thread_id='old';"), &|m| name(m, "old") == "Newer name");
    step("an unarchive", format!("UPDATE {chats} SET archived_at=NULL,updated_at='2026-12-28T16:04:00Z' WHERE thread_id='old';"), &|m| get(m, "chat:demo:old").state != "archived");
    step("a delete", format!("UPDATE {chats} SET deleted_at='2026-12-28T16:05:00Z',updated_at='2026-12-28T16:05:00Z' WHERE thread_id='old';"), &|m| !has(m, "old"));
    step("a delete of an archived chat", format!("UPDATE {chats} SET deleted_at='2026-12-28T16:05:00Z',updated_at='2026-12-28T16:05:00Z' WHERE thread_id='gone';"), &|m| !has(m, "gone"));
    step("a move to another project", format!("UPDATE {chats} SET project_id='q',updated_at='2026-12-28T16:06:00Z' WHERE thread_id='two';"), &|m| get(m, "chat:demo:two").parent != get(m, "chat:demo:one").parent && name(m, "two") == "Codex chat");
    step("a move to a Life project", format!("UPDATE {chats} SET project_id='l',updated_at='2026-12-28T16:07:00Z' WHERE thread_id='two';"), &|m| name(m, "two") == "Private chat");
    step("a whole project's folder moved under Life", format!(r#"UPDATE {chats} SET payload_json='{{"worktreePath":"{home}/Life/beta/tree"}}' WHERE thread_id='four';UPDATE projection_projects SET workspace_root='{home}/Life/beta',updated_at='2026-12-28T16:08:00Z' WHERE project_id='q';"#),
        &|m| ["three", "four", "five", "six"].iter().all(|id| name(m, id) == "Private chat"));
    assert!(missed.is_empty(), "not noticed: {missed:?}");
}
/// A chat dated in the future doesn't hide a later rename of another, and neither does a project whose row is gone.
#[test]
fn an_archived_rename_is_noticed_beside_a_future_date_and_without_its_project() {
    let f = Fixture::new();
    sessions(&f);
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    fill(&f, &db);
    let chats = "orchestration_v2_projection_threads";
    db.exec(&format!("INSERT INTO {chats} VALUES('old','Old chat','p','{{}}',NULL,NULL,'2026-12-01T15:01:00Z','2026-12-01T15:01:00Z'),
      ('stray','Stray chat','nowhere','{{}}',NULL,NULL,'2026-12-01T15:01:00Z','2026-12-01T15:01:00Z');"));
    let mut c = f.collector();
    c.start = || Ok(None);
    let name = |m: &Map, id: &str| m.things.iter().find(|t| t.id == format!("chat:demo:{id}")).map(|t| t.name.clone());
    let first = snapshot(&mut c);
    assert_eq!((name(&first, "old").as_deref(), name(&first, "stray").as_deref()), (Some("Old chat"), Some("Stray chat")));
    let mut missed = vec![];
    for (what, id, future) in [("without its project", "stray", false), ("beside a future date", "old", true)] {
        if future {
            db.exec(&format!("UPDATE {chats} SET updated_at='2199-01-01T00:00:00Z' WHERE thread_id='two';"));
            snapshot(&mut c);
        }
        let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ");
        db.exec(&format!("UPDATE {chats} SET title='New name',updated_at='{now}' WHERE thread_id='{id}';"));
        if name(&snapshot(&mut c), id).as_deref() != Some("New name") { missed.push(what) }
    }
    assert!(missed.is_empty(), "not noticed: {missed:?}");
}
