//! Isolated, synthetic homes. No installed apps or user profiles are needed.
use super::*;
const A: &str = "00000000-0000-4000-8000-000000000001";
const B: &str = "00000000-0000-4000-8000-000000000002";
const SETTINGS: &str = "AppData/Local/Rocker Map/privacy.json";
const RULE: &str = r#"{"prefixes":["Quiet"],"keep":[],"folder":"Hidden"}"#;

fn code(f: &Fixture, cwd: &str) -> Db {
    let file = format!(".codex/sessions/rollout-{A}.jsonl");
    f.put(&file, "content not to be read");
    let path = records::norm(&f.0.join(file)).replace('\'', "''");
    let db = Db::new(&f.0.join(".codex/state_5.sqlite"));
    db.exec(&format!("CREATE TABLE threads(id TEXT PRIMARY KEY,rollout_path TEXT,cwd TEXT,name TEXT,title TEXT,created_at INTEGER,updated_at INTEGER,source TEXT,archived INTEGER,updated_at_ms INTEGER);
        INSERT INTO threads VALUES('{A}','{path}','{cwd}','Quiet session','ignored',1780000000,1780000001,'cli',0,1780000001000);"));
    db
}

fn claude(f: &Fixture, cwd: &str) -> PathBuf {
    let file = format!(".claude/projects/{}/{B}.jsonl", outside::encoded(cwd));
    f.put(&file, "content not to be read");
    f.0.join(file)
}

#[test]
fn optional_sources_are_quiet_on_a_fresh_pc() {
    let f = Fixture::empty();
    let mut c = f.collector();
    c.queue = |_| panic!("a missing queue must not run");
    c.start = || panic!("T3 is not installed");
    let mut shown = false;
    c.watch(Duration::ZERO, |m| {
        for k in ["shell", "t3", "codex", "claude", "jobs", "library", "finds"] {
            assert_eq!(m.sources[k].status, "absent", "{k}");
            assert!(m.sources[k].reason.is_none());
        }
        assert!(m.sources.values().all(|s| s.reason.is_none()));
        assert!(!m.things.iter().any(|t| matches!(t.kind, "project" | "chat" | "folder")));
        assert!(m.matches_rules(Some("")));
        shown = true;
        Ok(())
    }).unwrap();
    assert!(shown);
    f.put(".t3/userdata/statev2.sqlite", "broken");
    c.start = || Ok(None);
    let damaged = c.collect(false, true).unwrap();
    assert_eq!(damaged.sources["t3"].status, "unknown");
    assert_eq!(damaged.sources["native"].status, "unknown");
}

#[test]
fn selected_roots_are_independent_and_removal_preserves_files() {
    let f = Fixture::empty();
    let mut c = f.collector();
    f.put("first/Same/src/file.rs", "text");
    f.put("second/Same/docs/file.md", "text");
    let first = f.0.join("first/Same");
    let second = f.0.join("second/Same");
    for p in [&first, &first, &second] { folders::update(&f.0, p, true).unwrap() }
    assert_eq!(folders::read(&f.0).unwrap(), [first.clone(), second.clone()]);
    let map = c.refresh().unwrap();
    assert_eq!(map.counts["project"], Some(2));
    let roots = map.things.iter().filter(|t| t.kind == "project").collect::<Vec<_>>();
    assert_ne!(roots[0].id, roots[1].id);
    assert!(!serde_json::to_string(&map).unwrap().contains("first/"));
    folders::update(&f.0, &first, false).unwrap();
    assert_eq!(c.refresh().unwrap().counts["project"], Some(1));
    assert!(first.join("src/file.rs").is_file());
    fs::rename(&second, f.0.join("moved")).unwrap();
    folders::update(&f.0, &second, false).unwrap();
    assert!(folders::read(&f.0).unwrap().is_empty());
    assert!(!c.refresh().unwrap().things.iter().any(|t| t.kind == "project"));
    for path in ["relative", "Z:/a/../b", "//server/share/dir"] {
        assert!(folders::update(&f.0, Path::new(path), true).is_err());
    }
    let file = "AppData/Local/Rocker Map/folders.json";
    f.put(file, "{");
    assert!(folders::update(&f.0, &first, true).is_err());
    assert_eq!(fs::read_to_string(f.0.join(file)).unwrap(), "{");
}

#[test]
fn metadata_alone_groups_sessions_and_coalesces_t3_on_another_drive() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::empty();
    let cwd = "Q:/Samples/Garden";
    let _index = code(&f, cwd);
    let a = f.0.join(format!(".codex/sessions/rollout-{A}.jsonl"));
    let b = claude(&f, cwd);
    // A transcript open would fail. Only directory entry metadata is available.
    let hold = |p| OpenOptions::new().read(true).share_mode(0).open(p).unwrap();
    let (_a, _b) = (hold(a), hold(b));
    let mut c = f.collector();
    let m = c.refresh().unwrap();
    let parent = |m: &Map, provider: &str, id: &str| get(m, &format!("{provider}:{id}")).parent.clone().unwrap();
    let group = parent(&m, "codex", A);
    assert_eq!(group, parent(&m, "claude", B));
    assert_eq!(get(&m, &group).name, "garden");
    assert_eq!(get(&m, &group).kind, "project");
    let json = serde_json::to_string(&m).unwrap();
    assert!(!json.contains("content not to be read") && !json.to_lowercase().contains("q:/"));
    f.put(".t3/userdata/environment-id", "demo");
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(&format!(r#"INSERT INTO projection_projects VALUES('p','{cwd}',NULL,NULL,NULL,'Garden',NULL,NULL,NULL);
        INSERT INTO orchestration_v2_projection_messages VALUES('{{"text":"![image](Q:/Samples/Garden/hidden.png)"}}','hello','assistant','2027-01-01T00:00:00Z');"#));
    let joined = c.refresh().unwrap();
    assert_eq!(parent(&joined, "claude", B), "t3:demo:p");
    assert_eq!(parent(&joined, "codex", A), "t3:demo:p");
    assert_eq!(joined.counts["project"], Some(1));
    assert!(!joined.things.iter().any(|t| t.kind == "picture"));
}

#[test]
fn claude_alone_groups_even_when_its_path_cannot_be_decoded() {
    let f = Fixture::empty();
    let p = claude(&f, "Q:/samples/game-of-life-rust");
    let other = p.with_file_name(format!("{A}.jsonl"));
    fs::write(other, b"").unwrap();
    let m = f.collector().refresh().unwrap();
    let a = get(&m, &format!("claude:{A}"));
    let b = get(&m, &format!("claude:{B}"));
    assert_eq!(a.parent, b.parent);
    assert_eq!(get(&m, a.parent.as_deref().unwrap()).kind, "project");
    assert!(m.paths.get(&a.id).is_none());
}

#[test]
fn earlier_rules_and_legacy_evidence_fail_closed() {
    let old = Fixture::empty();
    let previous = "AppData/Local/PC map/privacy.json";
    old.put(previous, RULE);
    let old_file = old.0.join(previous);
    assert!(t3::policy(&old.0).unwrap().1.topic("Quiet session"));
    assert_eq!(fs::read_to_string(&old_file).unwrap(), RULE);
    assert_eq!(fs::read_dir(old_file.parent().unwrap()).unwrap().count(), 1);
    fs::remove_file(old_file).unwrap();
    assert!(t3::policy(&old.0).is_err());
    for evidence in ["AppData/Local/Rocker Map/last.json", "AppData/Local/Rocker Map/laptop.json",
        "AppData/Local/PC map/last.map", "AppData/Roaming/PC map/private-names-used.txt",
        "AppData/Local/Rocker Map/private-chats.json", "Projects/pc-map/.cache/placeholder"] {
        let f = Fixture::empty();
        assert_eq!(t3::policy(&f.0).unwrap().0, "");
        f.put(evidence, "{");
        assert!(t3::policy(&f.0).is_err(), "{evidence}");
        fs::remove_file(f.0.join(evidence)).unwrap();
        assert!(t3::policy(&f.0).is_err());
    }
    for dir in ["Local", "Roaming"] {
        let f = Fixture::empty();
        f.put(SETTINGS, RULE);
        t3::policy(&f.0).unwrap();
        fs::remove_file(f.0.join(SETTINGS)).unwrap();
        fs::remove_file(f.0.join(format!("AppData/{dir}/Rocker Map/private-names-used.txt"))).unwrap();
        assert!(t3::policy(&f.0).is_err());
    }
    for bad in ["", "{", "{}", "null", r#"{"folder":"../hidden","prefixes":[],"keep":[]}"#] {
        let f = Fixture::empty();
        f.put(SETTINGS, bad);
        assert!(t3::policy(&f.0).is_err());
        fs::remove_file(f.0.join(SETTINGS)).unwrap();
        assert!(t3::policy(&f.0).is_err());
    }
}

#[test]
fn cached_sessions_and_paths_cannot_outlive_the_rules() {
    let f = Fixture::empty();
    let cwd = "Q:/Hidden/Example";
    let _db = code(&f, cwd);
    claude(&f, cwd);
    let mut c = f.collector();
    let first = c.refresh().unwrap();
    assert_eq!(get(&first, &format!("codex:{A}")).name, "Quiet session");
    assert!(first.things.iter().any(|t| t.source == "claude"));
    f.put(SETTINGS, RULE);
    let (text, policy) = t3::policy(&f.0).unwrap();
    assert!(!first.matches_rules(Some(&text)));
    assert!(policy.private_path(&f.0, &f.0.join("Hidden/a").to_string_lossy()));
    assert!(!policy.private_path(&f.0, &f.0.join("HiddenCopy/a").to_string_lossy()));
    let hidden = c.collect(true, true).unwrap();
    assert!(!hidden.things.iter().any(|t| matches!(t.source.as_str(), "codex" | "claude")));
    assert!(hidden.paths.get(&format!("codex:{A}")).is_none());
    fs::remove_file(f.0.join(SETTINGS)).unwrap();
    let lost = c.collect(false, true).unwrap();
    assert!(lost.matches_rules(None));
    assert_eq!(lost.sources["t3"].status, "unknown");
    assert!(!serde_json::to_string(&lost).unwrap().contains("Quiet session"));
}
