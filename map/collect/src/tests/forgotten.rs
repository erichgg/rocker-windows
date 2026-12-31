//! The chats that changed a file in Life are remembered by their IDs. Made-up chats, folders, and records only.
use super::*;
use remembered::Remembered;

const ITEMS: &str = "orchestration_v2_projection_turn_items";
const POINTS: &str = "orchestration_v2_projection_checkpoints";
const WHEN: &str = "2027-01-01T00:01:00Z";

/// Chats in a project, each with its ID as part of its name, and whatever else a test puts in.
fn start(chats: &[&str]) -> (Fixture, Db) {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(&format!("INSERT INTO projection_projects VALUES('p','{}',NULL,NULL,NULL,'Example',NULL,NULL,NULL);", slashed(&f, "Projects/alpha")));
    for id in chats { chat(&db, id, "p", "{}") }
    (f, db)
}
fn slashed(f: &Fixture, tail: &str) -> String { f.0.join(tail).to_string_lossy().replace('\\', "/") }
fn chat(db: &Db, id: &str, project: &str, payload: &str) {
    db.exec(&format!("INSERT INTO orchestration_v2_projection_threads VALUES('{id}','Rose {id}','{project}','{payload}',NULL,NULL,NULL,'{WHEN}');"));
}
fn edit(db: &Db, id: &str, path: &str) { db.exec(&format!("INSERT INTO {ITEMS} VALUES('{id}','file_change','completed','{}');", json!({"fileName": path}))) }
fn point(db: &Db, id: &str, path: &str) { db.exec(&format!("INSERT INTO {POINTS} VALUES('{id}','ready','{WHEN}','{}');", json!({"files": [{"path": path, "kind": "modified"}]}))) }
fn forget(db: &Db) { db.exec(&format!("DELETE FROM {ITEMS}; DELETE FROM {POINTS};")) }
fn again(c: &mut Collector) -> Map {
    if let Some(t3) = c.cache.get_mut("t3") { t3.source.checked = 0 }
    let m = c.refresh().unwrap();
    assert_eq!(m.sources["t3"].status, "ok", "{:?}", m.sources["t3"].reason);
    m
}
/// He deletes the chat that wrote last, and T3 clears out its records. The next ones get the numbers those had, and still count.
/// It could have been last in any one of T3's tables, so each is tried alone, and then all of them.
#[test]
fn privacy_a_number_t3_gives_out_again_is_read_again() {
    const MESSAGES: &str = "orchestration_v2_projection_messages";
    const HELPERS: &str = "orchestration_v2_projection_subagents";
    const SCOPES: &str = "orchestration_v2_projection_checkpoint_scopes";
    let tables = [MESSAGES, ITEMS, POINTS, SCOPES, HELPERS];
    for cleared in tables.iter().map(std::slice::from_ref).chain([&tables[..]]) {
        let (f, db) = start(&["a", "b", "last", "edited", "worked", "kid"]);
        let say = |from: &str, to: &str| db.exec(&format!("INSERT INTO {MESSAGES} VALUES('{}','{to}','user','{WHEN}');", json!({"senderThreadId": from})));
        let help = |id: &str, chat: &str, child: &str| db.exec(&format!("INSERT INTO {HELPERS} VALUES('{id}','{chat}','{child}',NULL,'completed','{WHEN}','{WHEN}','{{}}',NULL,NULL);"));
        let work = |id: &str, folder: &str| db.exec(&format!("INSERT INTO {SCOPES} VALUES('{id}','{}');", json!({"id": id, "cwd": slashed(&f, folder)})));
        say("a", "b");
        point(&db, "a", "old.md");
        db.exec("BEGIN;");
        for i in 0..600 { say("a", "last"); help(&format!("h{i}"), "last", "none"); edit(&db, "last", "D:/work/a.rs"); point(&db, "last", "a.rs"); work("last", "Projects/alpha") }
        db.exec("COMMIT;");
        let mut c = f.collector();
        assert!(hidden(&again(&mut c)).is_empty());
        db.exec(&format!("UPDATE orchestration_v2_projection_threads SET deleted_at='{WHEN}',updated_at='{WHEN}' WHERE thread_id='last';"));
        again(&mut c);
        // All before the map looks again.
        for table in cleared { db.exec(&format!("DELETE FROM {table} WHERE thread_id='last';")) }
        say("b", "a");
        help("new1", "a", "kid");
        help("new2", "a", "none");
        edit(&db, "edited", &slashed(&f, "Life/Top/letter.md"));
        work("worked", "Life/Top");
        point(&db, "b", "new.md");
        let see = |m: &Map| {
            let mut all: Vec<_> = m.links.iter().map(|l| format!("{} {} {}", l.kind, l.from, l.to)).chain(m.things.iter().map(|t| format!("{} {:?} {} {}", t.id, t.parent, t.kind, t.name))).collect();
            all.sort();
            all
        };
        let (open, new) = (again(&mut c), again(&mut f.collector()));
        assert_eq!(hidden(&open), ["edited", "worked"], "{cleared:?}");
        assert_eq!(see(&open), see(&new), "as on a map opened now, {cleared:?}");
        let all = see(&open).join("\n");
        for part in ["messaged chat:demo:b chat:demo:a", "chat:demo:kid Some(\"chat:demo:a\") helper", "new.md"] { assert!(all.contains(part), "{part} in {all}, {cleared:?}") }
    }
}

/// He gives a project another folder in T3, and none of its chats' own records change. What the open map shows is what a new one would.
#[test]
fn privacy_a_project_that_moves_takes_its_chats_along() {
    let (f, db) = start(&["top", "other", "editor"]);
    let at = |tail: &str| slashed(&f, tail);
    let project = |id: &str, tail: &str| db.exec(&format!("INSERT INTO projection_projects VALUES('{id}','{}',NULL,NULL,NULL,'Example {id}',NULL,NULL,NULL);", at(tail)));
    let moves = |tail: &str| db.exec(&format!("UPDATE projection_projects SET workspace_root='{}' WHERE project_id='q';", at(tail)));
    let under = |parent: &str| json!({"lineage": {"parentThreadId": parent}}).to_string();
    project("q", "Projects/beta");
    chat(&db, "own", "q", "{}");
    // Helpers in it whose parent is in another project, isn't there at all, or was deleted.
    for (id, parent) in [("kid", "top"), ("orphan", "nobody"), ("heir", "gone"), ("old", "top")] { chat(&db, id, "q", &under(parent)) }
    db.exec("UPDATE orchestration_v2_projection_threads SET archived_at='x' WHERE thread_id='old';");
    chat(&db, "gone", "p", "{}");
    // A helper in another project, of a chat of this one that was deleted.
    chat(&db, "dead", "q", "{}");
    chat(&db, "left", "p", &under("dead"));
    db.exec(&format!("UPDATE orchestration_v2_projection_threads SET deleted_at='{WHEN}' WHERE thread_id IN ('gone','dead');"));
    // It's saved before its project is.
    chat(&db, "early", "r", &under("top"));
    for id in ["own", "kid", "orphan", "old", "other"] { point(&db, id, "a.rs") }
    edit(&db, "editor", &at("Life/Open-Docs/plan.md"));
    let see = |m: &Map| {
        let mut all: Vec<_> = m.things.iter().map(|t| format!("{} {:?} {} {}", t.id, t.parent, t.kind, t.name)).chain(m.paths.iter().map(|(id, p)| format!("{id} {p}"))).collect();
        all.sort();
        all
    };
    let mut c = f.collector();
    let mut look = |what: &str| {
        let (open, new) = (again(&mut c), again(&mut f.collector()));
        assert_eq!(hidden(&open), hidden(&new), "{what}");
        assert_eq!(see(&open), see(&new), "{what}");
        hidden(&open)
    };
    let inside = ["heir", "kid", "left", "old", "orphan", "own"];
    assert_eq!(look("before"), [""; 0]);
    for round in 0..2 {
        moves("Life/Top");
        assert_eq!(look("into Life"), inside, "round {round}");
        assert_eq!(look("the next read"), inside, "round {round}");
        moves("Projects/beta");
        assert_eq!(look("back out"), [""; 0], "round {round}");
        moves("Projects/alpha/src");
        assert_eq!(look("to another project's folder"), [""; 0], "round {round}");
    }
    // A chat whose folder is Open-Docs is hidden, as before. One that only changes files there keeps its name all along.
    moves("Life/Open-Docs");
    assert_eq!(look("into Open-Docs"), inside);
    moves("Projects/beta");
    assert_eq!(look("out of Open-Docs"), [""; 0]);
    project("r", "Life/Top");
    assert_eq!(look("a project that comes after its chat"), ["early"]);
    db.exec("UPDATE projection_projects SET deleted_at='x' WHERE project_id='q';");
    look("deleted");
    db.exec(&format!("UPDATE projection_projects SET deleted_at=NULL,workspace_root='{}' WHERE project_id='q';", at("Life/Top")));
    look("restored in Life");
    db.exec(&format!("UPDATE projection_projects SET deleted_at='x',workspace_root='{}' WHERE project_id='q';", at("Projects/beta")));
    look("moved out and deleted at once");
    db.exec("UPDATE projection_projects SET deleted_at=NULL WHERE project_id='q';");
    assert_eq!(look("restored"), ["early"]);
    db.exec(&format!("UPDATE projection_projects SET deleted_at='x',workspace_root='{}' WHERE project_id='q';", at("Life/Top")));
    look("moved into Life and deleted at once");
    moves("Projects/beta");
    assert_eq!(look("moved out after it was deleted"), ["early"]);
    moves("Life/Top");
    look("moved into Life after it was deleted");
    db.exec("DELETE FROM projection_projects WHERE project_id='q';");
    look("cleared out");
}

/// An edit in Life is found by the read that also finds a moved project. The whole read after it fails, and T3 deletes the edit.
#[test]
fn privacy_an_edit_found_just_before_a_whole_read_that_fails_is_kept() {
    let (f, db) = start(&["a", "b"]);
    db.exec("PRAGMA journal_mode=WAL;");
    db.exec("INSERT INTO projection_projects VALUES('q','C:/Fixture',NULL,NULL,NULL,'Q',NULL,NULL,NULL);");
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    let mut b = Batch::at("t3", now());
    t3::read(&mut b, &path, &f.0, &Default::default(), None, Default::default()).unwrap();
    edit(&db, "a", &slashed(&f, "Life/Notes/a.md"));
    db.exec("UPDATE projection_projects SET workspace_root='C:/Moved' WHERE project_id='q';");
    let (n, id) = (std::rc::Rc::new(std::cell::Cell::new(0)), f.0.join(".t3/userdata/environment-id"));
    let (count, away) = (n.clone(), id.with_extension("away"));
    let (from, to) = (id.clone(), away.clone());
    // The file that says which PC this is goes when the first of the two ends.
    rocker::BEFORE.set(Some(Box::new(move |sql| if sql == c"COMMIT" { count.set(count.get() + 1); if count.get() == 1 { fs::rename(&from, &to).unwrap() } })));
    let failed = t3::read(&mut Batch::at("t3", now()), &path, &f.0, &Default::default(), None, t3::History::from(&b));
    rocker::BEFORE.set(None);
    assert!(failed.is_err() && n.get() == 1, "{} reads", n.get());
    fs::rename(&away, &id).unwrap();
    db.exec("DELETE FROM orchestration_v2_projection_turn_items;");
    let mut next = Batch::at("t3", now());
    t3::read(&mut next, &path, &f.0, &Default::default(), None, t3::History::from(&b)).unwrap();
    assert!(next.private_chats.iter().any(|id| id.ends_with(":a")), "the edit was lost");
}

/// Only another folder makes the map read T3's records whole. Anything else costs one short read, as before.
#[test]
fn a_whole_read_only_when_a_projects_folder_changes() {
    let (f, db) = start(&["a", "b"]);
    db.exec("PRAGMA journal_mode=WAL;");
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    let mut b = Batch::at("t3", now());
    let mut reads = |what: &str| {
        let n = std::rc::Rc::new(std::cell::Cell::new(0));
        let (count, old) = (n.clone(), t3::History::from(&b));
        rocker::BEFORE.set(Some(Box::new(move |sql| if sql.to_bytes().starts_with(b"BEGIN") { count.set(count.get() + 1) })));
        b = Batch::at("t3", now());
        let read = t3::read(&mut b, &path, &f.0, &Default::default(), None, old);
        rocker::BEFORE.set(None);
        read.expect(what);
        n.get()
    };
    assert_eq!(reads("the first"), 1);
    assert_eq!(reads("nothing new"), 1);
    for (what, sql) in [
        ("a chat renamed", format!("UPDATE orchestration_v2_projection_threads SET title='New',updated_at='2027-01-01T00:02:00Z' WHERE thread_id='a';")),
        ("a new chat", format!("INSERT INTO orchestration_v2_projection_threads VALUES('c','C','p','{{}}',NULL,NULL,NULL,'{WHEN}');")),
        ("a project renamed, pinned, and touched", format!("UPDATE projection_projects SET title='New',pinned_at='{WHEN}',updated_at='{WHEN}';")),
        ("a new project", "INSERT INTO projection_projects VALUES('q','C:/Fixture',NULL,NULL,NULL,'Q',NULL,NULL,NULL);".into()),
        ("a new project with its first chat", format!("INSERT INTO projection_projects VALUES('r','C:/Other',NULL,NULL,NULL,'R',NULL,NULL,NULL);INSERT INTO orchestration_v2_projection_threads VALUES('d','D','r','{{}}',NULL,NULL,NULL,'{WHEN}');")),
        ("a chat moved to another project", "UPDATE orchestration_v2_projection_threads SET project_id='q',updated_at='2027-01-01T00:03:00Z' WHERE thread_id='b';".into()),
        ("the same folder saved again", "UPDATE projection_projects SET workspace_root=workspace_root;".into()),
    ] {
        db.exec(&sql);
        assert_eq!(reads(what), 1, "{what}");
    }
    db.exec("UPDATE projection_projects SET workspace_root='C:/Moved' WHERE project_id='q';");
    assert_eq!(reads("another folder"), 2);
    assert_eq!(reads("the one after"), 1);
    db.exec("UPDATE projection_projects SET deleted_at='x' WHERE project_id='r';");
    assert_eq!(reads("a project deleted"), 1);
}

/// The chats whose names are hidden, by ID.
fn hidden(m: &Map) -> Vec<String> {
    let mut all: Vec<_> = m.things.iter().filter(|t| t.name == "Private chat").filter_map(|t| t.id.strip_prefix("chat:demo:")).map(str::to_owned).collect();
    all.sort();
    all
}
fn at(f: &Fixture, name: &str) -> PathBuf { remembered::folder(&f.0).join(name) }
const LIST: &str = "private-chats.json";
const COPY: &str = "private-chats.copy.json";
/// What a file holds, if it's whole.
fn held(f: &Fixture, name: &str) -> Vec<String> {
    let v: Value = serde_json::from_slice(&fs::read(at(f, name)).unwrap()).unwrap();
    v["chats"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().strip_prefix("chat:demo:").unwrap().to_owned()).collect()
}
fn log(f: &Fixture) -> String { fs::read_to_string(at(f, "log.txt")).unwrap_or_default() }

#[test]
fn privacy_stays_after_t3_deletes_the_edits() {
    let (f, db) = start(&["edited", "helped", "listed", "plain"]);
    chat(&db, "helper", "p", r#"{"lineage":{"parentThreadId":"helped"}}"#);
    // All there before the map is ever opened, so the first read has to fill the list.
    for id in ["edited", "helped"] { edit(&db, id, &slashed(&f, "Life/Top/letter.md")) }
    db.exec(&format!("INSERT INTO projection_projects VALUES('home','{}',NULL,NULL,NULL,'Home',NULL,NULL,NULL);UPDATE orchestration_v2_projection_threads SET project_id='home' WHERE thread_id='listed';", slashed(&f, "")));
    point(&db, "listed", "Life/Top/letter.md");
    let right = ["edited", "helped", "helper", "listed"];
    let mut c = f.collector();
    assert_eq!(hidden(&again(&mut c)), right, "before");
    forget(&db);
    assert_eq!(hidden(&again(&mut c)), right, "still open");
    assert_eq!(hidden(&again(&mut f.collector())), right, "opened again");
    f.put("Projects/pc-map/.cache/privacy.json", r#"{"prefixes":["Orchard","Willow"],"keep":[]}"#);
    assert_eq!(hidden(&again(&mut c)), right, "other settings");
    assert_eq!(hidden(&again(&mut f.collector())), right, "other settings, opened again");
}

/// Windows' own short name for Open-Docs leads there, so it keeps a chat's name. Another folder's short name doesn't.
#[test]
fn a_short_name_of_open_docs_keeps_the_chats_name() {
    let (f, db) = start(&["ours", "other", "plain"]);
    fs::create_dir_all(f.0.join("Life/Open-Docs")).unwrap();
    let Some(short) = system::short_name(&f.0.join("Life/Open-Docs")) else { return println!("this drive has no short names, so nothing was checked") };
    assert!(short.starts_with("open-d~"), "{short}");
    edit(&db, "ours", &slashed(&f, &format!("Life/{}/plan.md", short.to_uppercase())));
    edit(&db, "other", &slashed(&f, "Life/OPEN-D~9/plan.md"));
    let mut c = f.collector();
    assert_eq!(hidden(&again(&mut c)), ["other"]);
    forget(&db);
    assert!(hidden(&again(&mut f.collector())).is_empty(), "a guess isn't remembered");
}

/// T3 can have deleted everything a helper did, so nothing says what it changed. It follows the chats above it, however many, and
/// whether they're still there or not.
#[test]
fn privacy_a_helper_with_nothing_left_follows_the_chats_above_it() {
    let (f, db) = start(&["top", "calm"]);
    let under = |id: &str, over: &str| chat(&db, id, "p", &format!(r#"{{"lineage":{{"parentThreadId":"{over}"}}}}"#));
    let sent = |id: &str, over: &str| chat(&db, id, "p", &format!(r#"{{"delegatedFrom":{{"threadId":"{over}"}}}}"#));
    under("one", "top"); sent("two", "one"); under("three", "two"); sent("sent", "top");
    under("calm-one", "calm"); sent("calm-two", "calm-one");
    let gone = |id: &str| db.exec(&format!("UPDATE orchestration_v2_projection_threads SET deleted_at='{WHEN}',updated_at='2027-01-01T00:02:00Z' WHERE thread_id='{id}';"));
    let mut c = f.collector();
    assert!(hidden(&again(&mut c)).is_empty());
    // One in the middle is deleted first, and only then does the one at the top change a file in Life.
    gone("two");
    assert!(hidden(&again(&mut c)).is_empty());
    edit(&db, "top", &slashed(&f, "Life/Top/letter.md"));
    let left = ["one", "sent", "three", "top"];
    assert_eq!(hidden(&again(&mut c)), left, "still open");
    forget(&db);
    assert_eq!(hidden(&again(&mut c)), left, "the edit is gone");
    assert_eq!(hidden(&again(&mut f.collector())), left, "opened again");
    gone("top");
    assert_eq!(hidden(&again(&mut c)), ["one", "sent", "three"], "the top one is deleted");
    assert_eq!(hidden(&again(&mut f.collector())), ["one", "sent", "three"], "deleted, and opened again");
    assert_eq!(held(&f, LIST), ["top"], "only the one that changed the file is remembered");
}

#[test]
fn privacy_a_damaged_list_never_means_nobody_is_private() {
    let cut = |b: &[u8]| b[..b.len() / 2].to_vec();
    let other = |b: &[u8]| String::from_utf8_lossy(b).replace("chat:demo:gone", "chat:demo:gonf").into_bytes();
    let harm: [(&str, &dyn Fn(&[u8]) -> Option<Vec<u8>>); 6] = [
        ("cut short", &|b| Some(cut(b))), ("another ID in it", &|b| Some(other(b))), ("empty", &|_| Some(vec![])),
        ("something else", &|_| Some(b"{}".to_vec())), ("a list with no sum", &|_| Some(br#"{"version":1,"chats":[]}"#.to_vec())), ("missing", &|_| None),
    ];
    let put = |f: &Fixture, name: &str, now: Option<Vec<u8>>| match now { Some(b) => fs::write(at(f, name), b).unwrap(), None => fs::remove_file(at(f, name)).unwrap() };
    for (how, harm) in harm {
        // One of the two. The other one is used, and both are whole again.
        for name in [LIST, COPY] {
            let (f, db) = start(&["gone", "plain"]);
            edit(&db, "gone", &slashed(&f, "Life/Top/letter.md"));
            again(&mut f.collector());
            forget(&db);
            put(&f, name, harm(&fs::read(at(&f, name)).unwrap()));
            assert_eq!(hidden(&again(&mut f.collector())), ["gone"], "{name}: {how}");
            for name in [LIST, COPY] { assert_eq!(held(&f, name), ["gone"], "{name} is written again: {how}") }
        }
        // Both. While T3 can't be read there are no names at all. Then all it still has is found again.
        let (f, db) = start(&["gone", "still", "plain"]);
        edit(&db, "still", &slashed(&f, "Life/Top/letter.md"));
        edit(&db, "gone", &slashed(&f, "Life/Top/letter.md"));
        again(&mut f.collector());
        db.exec(&format!("DELETE FROM {ITEMS} WHERE thread_id='gone';"));
        for name in [LIST, COPY] { put(&f, name, harm(&fs::read(at(&f, name)).unwrap())) }
        db.exec("BEGIN EXCLUSIVE;");
        let mut c = f.collector();
        let m = c.collect(false, true).unwrap();
        assert_ne!(m.sources["t3"].status, "ok");
        assert!(!serde_json::to_string(&m).unwrap().contains("Rose"), "{how}");
        db.exec("COMMIT;");
        assert_eq!(hidden(&again(&mut c)), ["still"], "{how}");
        for name in [LIST, COPY] { assert_eq!(held(&f, name), ["still"], "{how}") }
        // Without either file, it's the first start there ever was.
        assert_eq!(log(&f).matches("The list of private chats can't be read").count(), (how != "missing") as usize, "{how}: {}", log(&f));
    }
}

/// Another program holds the list when the map starts, so nobody can say who's private. No chat has a name until it can be read.
#[test]
fn privacy_a_list_thats_held_gives_no_names() {
    use std::os::windows::fs::OpenOptionsExt;
    let hold = |f: &Fixture, name: &str| fs::OpenOptions::new().read(true).share_mode(0).open(at(f, name)).unwrap();
    for (how, held_too) in [("both", true), ("one, and the other is damaged", false), ("one, and the other is good", false)] {
        let (f, db) = start(&["old", "plain"]);
        edit(&db, "old", &slashed(&f, "Life/Top/letter.md"));
        again(&mut f.collector());
        forget(&db);
        if how.ends_with("damaged") { fs::write(at(&f, COPY), "{}").unwrap() }
        let mut holds = vec![hold(&f, LIST)];
        if held_too { holds.push(hold(&f, COPY)) }
        let mut c = f.collector();
        // The window keeps its last map until then.
        assert!(c.refresh().is_err(), "{how}");
        let m = c.collect(false, true).unwrap();
        assert!(!m.things.iter().any(|t| t.name.contains("Rose")), "{how}");
        drop(holds);
        assert_eq!(hidden(&again(&mut c)), ["old"], "{how}, and free again");
        for name in [LIST, COPY] { assert_eq!(held(&f, name), ["old"], "{how}") }
        assert!(log(&f).contains("Another program holds"), "{how}");
    }
}

/// Two maps are open. Only one of them reads T3 while an edit is there, and the other still learns whose it was.
#[test]
fn privacy_an_open_map_learns_what_another_one_saved() {
    let (f, db) = start(&["mine", "theirs", "plain"]);
    edit(&db, "mine", &slashed(&f, "Life/Top/letter.md"));
    let (mut a, mut b) = (f.collector(), f.collector());
    for c in [&mut a, &mut b] { assert_eq!(hidden(&again(c)), ["mine"]) }
    edit(&db, "theirs", &slashed(&f, "Life/Top/letter.md"));
    assert_eq!(hidden(&again(&mut a)), ["mine", "theirs"]);
    forget(&db);
    assert_eq!(hidden(&again(&mut b)), ["mine", "theirs"], "the other one");
    // Someone deletes both files. What an open map knows is written again.
    for name in [LIST, COPY] { fs::remove_file(at(&f, name)).unwrap() }
    assert_eq!(hidden(&again(&mut b)), ["mine", "theirs"]);
    for name in [LIST, COPY] { assert_eq!(held(&f, name), ["mine", "theirs"]) }
}

/// The map stopped after it wrote the copy, so only the copy knows the new one, and T3 has deleted the edit. Then the copy is held.
#[test]
fn privacy_one_list_is_held_and_knows_more() {
    use std::os::windows::fs::OpenOptionsExt;
    let hold = |f: &Fixture, name: &str| fs::OpenOptions::new().read(true).share_mode(0).open(at(f, name)).unwrap();
    let (f, db) = start(&["old", "new", "plain"]);
    edit(&db, "old", &slashed(&f, "Life/Top/letter.md"));
    again(&mut f.collector());
    let before = fs::read(at(&f, LIST)).unwrap();
    edit(&db, "new", &slashed(&f, "Life/Top/letter.md"));
    again(&mut f.collector());
    fs::write(at(&f, LIST), before).unwrap();
    forget(&db);
    let holds = hold(&f, COPY);
    let mut c = f.collector();
    let m = c.collect(false, true).unwrap();
    assert!(!m.things.iter().any(|t| t.name.contains("Rose new")), "only the copy knows it");
    drop(holds);
    assert_eq!(hidden(&again(&mut c)), ["new", "old"]);
    for name in [LIST, COPY] { assert_eq!(held(&f, name), ["new", "old"]) }
}

#[test]
fn privacy_a_list_from_a_newer_map_is_left_alone() {
    let (f, db) = start(&["one"]);
    fs::create_dir_all(at(&f, "")).unwrap();
    let newer = r#"{"version":2,"sum":"","chats":["chat:demo:x"],"more":1}"#;
    fs::write(at(&f, LIST), newer).unwrap();
    edit(&db, "one", &slashed(&f, "Life/Top/letter.md"));
    let mut c = f.collector();
    for _ in 0..2 { assert_eq!(hidden(&again(&mut c)), ["one"]) }
    assert_eq!(fs::read_to_string(at(&f, LIST)).unwrap(), newer);
    assert_eq!(held(&f, COPY), ["one", "x"], "what it knows counts too");
}

/// The ID is on disk before the read that found it is over. So the map can close or crash right after, before it shows anything.
#[test]
fn privacy_is_saved_before_the_map_can_crash() {
    let (f, db) = start(&["early", "late"]);
    let read = |old: Option<&Batch>| {
        let mut b = Batch::at("t3", now());
        t3::read(&mut b, &f.0.join(".t3/userdata/statev2.sqlite"), &f.0, &Default::default(), None, old.map(t3::History::from).unwrap_or_default()).unwrap();
        b
    };
    edit(&db, "early", &slashed(&f, "Life/Top/letter.md"));
    let b = read(None);
    assert_eq!((held(&f, LIST), held(&f, COPY)), (vec!["early".into()], vec!["early".into()]));
    edit(&db, "late", &slashed(&f, "Life/Top/letter.md"));
    drop(read(Some(&b)));
    assert_eq!(held(&f, LIST), ["early", "late"]);
    // It stopped between the two files: the copy is new, and the list is an older one.
    let old = Remembered { ids: ["chat:demo:early".to_owned()].into(), ..Default::default() };
    let whole = fs::read(at(&f, LIST)).unwrap();
    { let mut old = old; fs::remove_file(at(&f, LIST)).unwrap(); fs::remove_file(at(&f, COPY)).unwrap(); old.save(&f.0); }
    fs::write(at(&f, COPY), &whole).unwrap();
    forget(&db);
    assert_eq!(hidden(&again(&mut f.collector())), ["early", "late"]);
    assert_eq!(held(&f, LIST), ["early", "late"]);
    // A list that can't be written now is written as soon as it can be.
    edit(&db, "late", &slashed(&f, "Life/Top/letter.md"));
    // Keep the synthetic sources intact while the new settings folder is unavailable.
    let dir = remembered::folder(&f.0);
    assert_eq!(dir, f.0.join("AppData/Local/Rocker Map"));
    let previous = f.0.join("held-map");
    fs::rename(&dir, &previous).unwrap();
    fs::write(&dir, "a file where the folder should be").unwrap();
    let mut c = f.collector();
    assert_eq!(hidden(&again(&mut c)), ["late"]);
    fs::remove_file(&dir).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::rename(previous.join("sources"), dir.join("sources")).unwrap();
    assert_eq!(hidden(&again(&mut c)), ["late"]);
    assert_eq!(held(&f, LIST), ["late"]);
}

#[test]
fn privacy_two_maps_keep_each_others_chats() {
    let (f, _db) = start(&[]);
    std::thread::scope(|s| for map in 0..4 {
        let home = &f.0;
        s.spawn(move || {
            let mut list = Remembered::load(home).unwrap();
            for n in 0..10 {
                list.ids.insert(format!("chat:demo:{map}-{n}"));
                list.saved = false;
                // Busy for over a second is tried again, as at the next read.
                while !list.saved { list.save(home) }
            }
        });
    });
    let mut all: Vec<_> = (0..4).flat_map(|m| (0..10).map(move |n| format!("{m}-{n}"))).collect();
    all.sort();
    assert_eq!(held(&f, LIST), all);
    assert_eq!(held(&f, COPY), all);
    assert_eq!(fs::read_dir(at(&f, "")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".part")).count(), 0);
}

/// Only a file or a folder that's really in Life gets a chat on the list. One that's hidden for another folder called life, its topic, its
/// parent, or a guess isn't.
#[test]
fn privacy_only_a_file_in_life_is_remembered() {
    let (f, db) = start(&["real", "short", "share", "mixed", "both", "guess", "climbs", "own", "allowed", "plain"]);
    let life = slashed(&f, "Life/Top/a.md");
    edit(&db, "real", &life);
    edit(&db, "own", &slashed(&f, "Projects/alpha/life/cell.rs"));
    point(&db, "own", "life/cell.rs");
    edit(&db, "short", &slashed(&f, "Life/OPEN-D~1/plan.md"));
    edit(&db, "share", "//laptop/files/Life/a.md");
    edit(&db, "allowed", &slashed(&f, "Life/Open-Docs/plan.md"));
    point(&db, "climbs", "../Life/a.md");
    // Both ran in two folders, and only from one of them does this lead to Life. What's on the disk now says nothing about where
    // it was written: the second one's file is only in its project today.
    let ran = |id: &str, tail: &str| db.exec(&format!("INSERT INTO orchestration_v2_projection_provider_sessions VALUES('{id}','{}');", json!({"cwd": slashed(&f, tail)})));
    ran("mixed", "");
    edit(&db, "mixed", "Life/Top/a.md");
    ran("both", "");
    f.put("Projects/alpha/Life/Top/b.md", "");
    edit(&db, "both", "Life/Top/b.md");
    // Its project isn't known, so neither is where its path starts.
    db.exec("UPDATE orchestration_v2_projection_threads SET project_id='none' WHERE thread_id='guess';");
    edit(&db, "guess", "../Life/a.md");
    for (id, tail) in [("folder", "Projects/alpha/life"), ("example", "Life/Open-Docs"), ("works", "Life/Top")] {
        chat(&db, id, "p", "{}");
        ran(id, tail);
    }
    chat(&db, "helper", "p", r#"{"lineage":{"parentThreadId":"real"}}"#);
    db.exec(&format!("INSERT INTO orchestration_v2_projection_threads VALUES('topic','Orchard plan','p','{{}}',NULL,NULL,NULL,'{WHEN}');"));
    let m = again(&mut f.collector());
    for name in ["own", "allowed", "plain"] { assert!(!hidden(&m).contains(&name.to_owned()), "{name}") }
    for name in ["real", "short", "share", "mixed", "both", "guess", "climbs", "works", "helper", "topic"] { assert!(hidden(&m).contains(&name.to_owned()), "{name}") }
    assert_eq!(held(&f, LIST), ["both", "mixed", "real", "works"]);
    forget(&db);
    let m = again(&mut f.collector());
    for name in ["both", "mixed", "real", "helper"] { assert!(hidden(&m).contains(&name.to_owned()), "{name}, after T3 forgets") }
}

/// The list never leaves its two files. A chat that's on the map has its own ID there, as before, so this looks for one that isn't.
#[test]
fn privacy_the_list_is_in_no_map_and_no_log() {
    let (f, db) = start(&["secret-away", "plain"]);
    edit(&db, "secret-away", &slashed(&f, "Life/Top/letter.md"));
    let mut c = f.collector();
    again(&mut c);
    db.exec("DELETE FROM orchestration_v2_projection_threads WHERE thread_id='secret-away';");
    fs::write(at(&f, LIST), "damaged").unwrap();
    let out = f.0.join("out/map.json");
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    for m in [again(&mut c), again(&mut f.collector())] {
        assert!(!serde_json::to_string(&m).unwrap().contains("secret-away"));
    }
    f.collector().write(&out).unwrap();
    assert!(!fs::read_to_string(&out).unwrap().contains("secret-away"));
    assert!(log(&f).contains("One of the two lists") && !log(&f).contains("secret-away"), "{}", log(&f));
    assert_eq!(held(&f, LIST), ["secret-away"]);
}

/// T3 moves a session where its row stands, and what was said in Life was still said there.
#[test]
fn privacy_a_chat_that_worked_in_life_and_left_stays_hidden() {
    let (f, db) = start(&["session", "turn", "own", "allowed", "opened", "plain"]);
    chat(&db, "helper", "p", r#"{"lineage":{"parentThreadId":"session"}}"#);
    db.exec(&format!("INSERT INTO projection_projects VALUES('top','{}',NULL,NULL,NULL,'Top',NULL,NULL,NULL);", slashed(&f, "Life/Top")));
    let ran = |table: &str, id: &str, tail: &str| db.exec(&format!("INSERT INTO orchestration_v2_projection_{table}(thread_id,payload_json) VALUES('{id}','{}');", json!({"cwd": slashed(&f, tail), "updatedAt": "1"})));
    ran("provider_sessions", "plain", "Projects/alpha");
    let mut c = f.collector();
    assert!(hidden(&again(&mut c)).is_empty());
    ran("provider_sessions", "session", "Life/Top");
    ran("checkpoint_scopes", "turn", "Life");
    // Folders that aren't his Life. They hide the chat for as long as it's there.
    ran("provider_sessions", "own", "Projects/alpha/life");
    ran("provider_sessions", "allowed", "Life/Open-Docs");
    // Nothing was ever said in this one.
    db.exec("UPDATE orchestration_v2_projection_threads SET project_id='top',updated_at='2027-01-01T00:02:00Z' WHERE thread_id='opened';");
    assert_eq!(hidden(&again(&mut c)), ["allowed", "helper", "opened", "own", "session", "turn"], "while they're there");
    assert_eq!(held(&f, LIST), ["session", "turn"]);
    db.exec(&format!("UPDATE orchestration_v2_projection_provider_sessions SET payload_json='{}';
        DELETE FROM orchestration_v2_projection_checkpoint_scopes;
        UPDATE orchestration_v2_projection_threads SET project_id='p',updated_at='2027-01-01T00:03:00Z' WHERE thread_id='opened';", json!({"cwd": slashed(&f, "Projects/alpha"), "updatedAt": "2"})));
    let m = again(&mut c);
    for id in ["helper", "session", "turn"] { assert!(hidden(&m).contains(&id.to_owned()), "{id}, still open") }
    assert_eq!(hidden(&again(&mut f.collector())), ["helper", "session", "turn"], "opened again");
}
