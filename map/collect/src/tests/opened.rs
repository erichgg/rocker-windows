//! A chat that only opened a file in Life. Made-up chats, folders, and records only.
use super::*;
use crate::opened::Upto;
use std::cell::Cell;
use std::time::Instant;

const RECORDS: &str = "orchestration_v2_projection_turn_items";
const WHEN: &str = "2027-01-01T00:01:00Z";
fn never() -> bool { false }
fn look_back(home: &Path, stop: impl Fn() -> bool) -> Read<bool> { crate::opened::look_back(home, stop, || ()) }

/// Chats in a project, each with its ID as part of its name. T3's records keep a log, as they really do.
fn start(chats: &[&str]) -> (Fixture, Db) {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec("PRAGMA journal_mode=WAL;");
    db.exec(SCHEMA);
    db.exec(&format!("INSERT INTO projection_projects VALUES('p','{}',NULL,NULL,NULL,'Example',NULL,NULL,NULL);", at(&f, "Projects/alpha")));
    for id in chats { chat(&db, id, "{}") }
    (f, db)
}
fn at(f: &Fixture, tail: &str) -> String { f.0.join(tail).to_string_lossy().replace('\\', "/") }
fn chat(db: &Db, id: &str, payload: &str) {
    db.exec(&format!("INSERT INTO orchestration_v2_projection_threads VALUES('{id}','Rose {id}','p','{payload}',NULL,NULL,NULL,'{WHEN}');"));
}
/// A tool record of a chat, with an ID of its own as in T3.
fn tool(db: &Db, id: &str, status: &str, name: &str, input: Value) {
    thread_local! { static NEXT: Cell<u32> = const { Cell::new(0) }; }
    let n = NEXT.replace(NEXT.get() + 1);
    db.exec(&format!("INSERT INTO {RECORDS} VALUES('{id}','dynamic_tool','{status}','{}');", json!({"id": format!("item-{n}"), "toolName": name, "input": input})));
}
fn open(db: &Db, id: &str, path: &str) { tool(db, id, "completed", "Read", json!({"file_path": path})) }
fn filler(db: &Db, id: &str, n: usize) { db.exec("BEGIN;"); for _ in 0..n { tool(db, id, "completed", "Read", json!({"file_path": "D:/work/a.rs"})) } db.exec("COMMIT;") }
fn again(c: &mut Collector) -> Map {
    if let Some(t3) = c.cache.get_mut("t3") { t3.source.checked = 0 }
    let m = c.refresh().unwrap();
    assert_eq!(m.sources["t3"].status, "ok", "{:?}", m.sources["t3"].reason);
    m
}
fn hidden(m: &Map) -> Vec<String> {
    let mut all: Vec<_> = m.things.iter().filter(|t| t.name == "Private chat").filter_map(|t| t.id.strip_prefix("chat:demo:")).map(str::to_owned).collect();
    all.sort();
    all
}
fn place(f: &Fixture) -> PathBuf { f.0.join("AppData/Local/Rocker Map/private-opened.json") }
fn upto(f: &Fixture) -> i64 { fs::read(place(f)).ok().and_then(|b| serde_json::from_slice::<Upto>(&b).ok()).map_or(0, |u| u.row) }
fn listed(f: &Fixture) -> Vec<String> {
    remembered::Remembered::load(&f.0).unwrap().ids.iter().map(|s| s.strip_prefix("chat:demo:").unwrap().to_owned()).collect()
}

/// What counts, both for a map that's open and for the look back.
#[test]
fn privacy_opening_a_file_in_life_hides_the_chat() {
    let right = ["helper", "late", "picture", "read", "relative"];
    for before in [false, true] {
        let (f, db) = start(&["read", "picture", "relative", "late", "allowed", "outside", "listing", "search", "command", "failed", "plain"]);
        chat(&db, "helper", r#"{"lineage":{"parentThreadId":"read"}}"#);
        let mut c = f.collector();
        if !before { assert!(hidden(&again(&mut c)).is_empty()) }
        let private = at(&f, "Life/Top/letter.md");
        open(&db, "read", &private);
        tool(&db, "picture", "completed", "view_image", json!({"path": at(&f, "Life/Top/scan.png")}));
        open(&db, "relative", "../../Life/Top/letter.md");
        tool(&db, "late", "running", "Read", json!({"file_path": private}));
        open(&db, "allowed", &at(&f, "Life/Open-Docs/plan.md"));
        open(&db, "outside", &at(&f, "Projects/alpha/life/cell.rs"));
        tool(&db, "listing", "completed", "Glob", json!({"path": at(&f, "Life/Top"), "pattern": "*"}));
        tool(&db, "listing", "completed", "LS", json!({"path": at(&f, "Life/Top")}));
        tool(&db, "search", "completed", "Grep", json!({"path": private, "pattern": "x"}));
        db.exec(&format!("INSERT INTO {RECORDS} VALUES('search','file_search','completed','{}');", json!({"pattern": "x", "results": [{"fileName": private}]})));
        db.exec(&format!("INSERT INTO {RECORDS} VALUES('command','command_execution','completed','{}');", json!({"input": format!("cat {private}")})));
        tool(&db, "failed", "failed", "Read", json!({"file_path": private}));
        if before { assert!(look_back(&f.0, never).unwrap()) }
        assert_eq!(hidden(&again(&mut c)), ["helper", "picture", "read", "relative"], "before the last one ends, {before}");
        // It ends where it stands, long after others were written.
        filler(&db, "plain", 700);
        again(&mut c);
        db.exec(&format!("UPDATE {RECORDS} SET status='completed' WHERE thread_id='late';"));
        assert_eq!(hidden(&again(&mut c)), right, "{before}");
        assert_eq!(listed(&f), ["late", "picture", "read", "relative"], "{before}");
        db.exec(&format!("DELETE FROM {RECORDS};"));
        assert_eq!(hidden(&again(&mut f.collector())), right, "after T3 deletes them, {before}");
    }
}

/// Its path starts from the chat's folder, and that isn't known yet: the chat or its project comes later. Until then the chat is hidden,
/// and after that it's as if it had been there. Edits too.
#[test]
fn privacy_one_that_cannot_be_placed_yet_is_looked_at_again() {
    for opened in [true, false] {
        let (f, db) = start(&["plain"]);
        let put = |id: &str, path: &str| if opened { open(&db, id, path) } else { db.exec(&format!("INSERT INTO {RECORDS} VALUES('{id}','file_change','completed','{}');", json!({"fileName": path}))) };
        put("late", "../../Life/Top/letter.md");
        put("project", "../../Life/Top/letter.md");
        put("elsewhere", "../Life/letter.md");
        put("share", "//laptop/files/Life/letter.md");
        for id in ["project", "elsewhere"] { chat(&db, id, "{}") }
        db.exec("UPDATE orchestration_v2_projection_threads SET project_id='none' WHERE thread_id IN ('project','elsewhere');");
        for id in ["share", "after"] { chat(&db, id, "{}") }
        chat(&db, "helper", r#"{"lineage":{"parentThreadId":"late"}}"#);
        filler(&db, "plain", 700);
        look_back(&f.0, never).unwrap();
        assert!(!place(&f).with_file_name("private-chats.json").exists(), "a guess is remembered");
        assert_eq!(hidden(&again(&mut f.collector())), ["elsewhere", "helper", "project", "share"], "the first map, {opened}");
        // They come while no map is open.
        chat(&db, "late", "{}");
        db.exec("UPDATE orchestration_v2_projection_threads SET project_id='p' WHERE thread_id IN ('project','elsewhere');");
        look_back(&f.0, never).unwrap();
        assert_eq!(hidden(&again(&mut f.collector())), ["helper", "late", "project", "share"], "{opened}");
        assert_eq!(listed(&f), ["late", "project"], "{opened}");
        // And one while it is.
        let mut c = f.collector();
        put("newer", "../../Life/Top/letter.md");
        again(&mut c);
        filler(&db, "plain", 700);
        again(&mut c);
        chat(&db, "newer", "{}");
        assert!(hidden(&again(&mut c)).contains(&"newer".into()));
        db.exec(&format!("DELETE FROM {RECORDS};"));
        assert_eq!(hidden(&again(&mut f.collector())), ["helper", "late", "newer", "project"], "after T3 deletes them, {opened}");
    }
}

/// It turns out that its path didn't lead to Life. The chat comes back while the map is open, with its helper and its files, and one that
/// still can't be placed stays hidden.
#[test]
fn privacy_a_wrong_guess_ends_while_the_map_is_open() {
    let (f, db) = start(&["plain", "public", "still"]);
    chat(&db, "helper", r#"{"lineage":{"parentThreadId":"public"}}"#);
    db.exec("UPDATE orchestration_v2_projection_threads SET project_id='none' WHERE thread_id IN ('public','still');");
    let mut c = f.collector();
    again(&mut c);
    db.exec(&format!("INSERT INTO orchestration_v2_projection_checkpoints VALUES('public','ready','{WHEN}','{}');", json!({"files": [{"path": "notes.md", "kind": "modified"}]})));
    open(&db, "public", "../Life/notes.md");
    open(&db, "still", "../Life/notes.md");
    let files = |m: &Map| m.things.iter().filter(|t| t.kind == "change").map(|t| (t.name.clone(), m.paths.contains_key(&t.id))).collect::<Vec<_>>();
    let m = again(&mut c);
    assert_eq!((hidden(&m), files(&m).len()), (vec!["helper".into(), "public".into(), "still".into()], 0));
    filler(&db, "plain", 700);
    again(&mut c);
    db.exec("UPDATE orchestration_v2_projection_threads SET project_id='p' WHERE thread_id='public';");
    let m = again(&mut c);
    assert_eq!(hidden(&m), ["still"]);
    let new = again(&mut f.collector());
    assert_eq!(files(&m), files(&new), "as on a map opened now");
    assert_eq!(files(&m).len(), 1);
    assert!(listed(&f).is_empty(), "a guess is remembered");
}

/// The look back goes on only once a minute. New settings, a crash, or the map opened again don't show a name in the meantime.
#[test]
fn privacy_what_came_after_the_look_back_counts_in_a_first_read() {
    let (f, db) = start(&["plain", "sure", "guess"]);
    db.exec("UPDATE orchestration_v2_projection_threads SET project_id='none' WHERE thread_id='guess';");
    filler(&db, "plain", 700);
    look_back(&f.0, never).unwrap();
    let mut c = f.collector();
    assert!(hidden(&again(&mut c)).is_empty());
    open(&db, "guess", "../Life/notes.md");
    filler(&db, "plain", 100);
    assert_eq!(hidden(&again(&mut c)), ["guess"]);
    fs::write(f.0.join("Projects/pc-map/.cache/privacy.json"), r#"{"prefixes":["Zed"],"keep":[]}"#).unwrap();
    assert_eq!(hidden(&again(&mut c)), ["guess"], "with new settings");
    open(&db, "sure", &at(&f, "Life/Top/letter.md"));
    assert_eq!(hidden(&again(&mut f.collector())), ["guess", "sure"], "opened again");
    assert_eq!(listed(&f), ["sure"]);
}

/// T3's own records only ever name one path, as text. This is for a tool that does it in another way.
#[test]
fn privacy_whatever_a_read_was_given_counts() {
    let (f, db) = start(&["list", "deep", "name", "short", "words", "plain", "allowed"]);
    f.put("Life/Top/letter.md", "");
    let life = at(&f, "Life/Top/letter.md");
    for (id, input) in [
        ("list", json!({"paths": ["D:/work/a.rs", life]})),
        ("deep", json!({"files": [{"uri": format!("file:///{}", life.replace('/', "%5C"))}]})),
        ("name", json!({"path": "D:/work/a.rs", "source_path": life})),
        // His home's own short name, if it has one: here a folder on the way to it does.
        ("short", json!({"file_path": short(&f.0.join("Life/Top")) + "/letter.md"})),
        ("words", json!({"what": format!("see {life}")})),
        ("plain", json!({"path": "D:/work/a.rs", "pages": "1-5", "what": "a still life"})),
        ("allowed", json!({"paths": [at(&f, "Life/Open-Docs/plan.md")]})),
    ] { tool(&db, id, "completed", "Read", input) }
    look_back(&f.0, never).unwrap();
    assert_eq!(hidden(&again(&mut f.collector())), ["deep", "list", "name", "short", "words"]);
    assert_eq!(listed(&f), ["deep", "list", "name", "short"]);
}
/// Each folder by the short name Windows gave it, where it has one.
fn short(path: &Path) -> String {
    let mut all: Vec<_> = path.ancestors().filter(|p| p.file_name().is_some()).map(|p| system::short_name(p).unwrap_or_else(|| p.file_name().unwrap().to_string_lossy().into_owned())).collect();
    all.reverse();
    let short = format!("C:/{}", all.join("/"));
    assert!(short.contains('~'), "Windows gives no short names here");
    assert_eq!(fs::canonicalize(&short).unwrap(), fs::canonicalize(path).unwrap());
    short
}

/// It's stopped or it crashes between any two steps, and the next one misses nothing.
#[test]
fn privacy_the_look_back_goes_on_where_it_stopped() {
    let (f, db) = start(&["first", "second", "plain"]);
    let life = at(&f, "Life/Top/letter.md");
    open(&db, "first", &life);
    filler(&db, "plain", 1200);
    open(&db, "second", &life);
    let steps = Cell::new(0);
    let stop_after = |n: i32| { steps.set(0); let steps = &steps; move || { steps.set(steps.get() + 1); steps.get() > n } };
    look_back(&f.0, stop_after(3)).unwrap();
    assert_eq!((upto(&f), listed(&f)), (150, vec!["first".into()]));
    // The next one goes on, with an overlap, and doesn't start over.
    look_back(&f.0, stop_after(20)).unwrap();
    assert_eq!((upto(&f), listed(&f)), (1000, vec!["first".into()]));
    // Closed after the chat was saved, and before the place was.
    let was = fs::read(place(&f)).unwrap();
    assert!(look_back(&f.0, never).unwrap());
    assert_eq!((upto(&f), listed(&f)), (1202, vec!["first".into(), "second".into()]));
    fs::write(place(&f), was).unwrap();
    assert!(!look_back(&f.0, never).unwrap());
    assert_eq!(upto(&f), 1202);
    // The chat can't be saved, so the place doesn't move past it.
    open(&db, "plain", &life);
    let list = ["private-chats.json", "private-chats.copy.json"].map(|n| place(&f).with_file_name(n));
    use std::os::windows::fs::OpenOptionsExt;
    // Another program holds the list altogether, or it lets others read it and not write it.
    for share in [0, 1] {
        let held = fs::OpenOptions::new().read(true).share_mode(share).open(&list[0]).unwrap();
        assert!(look_back(&f.0, never).is_err());
        assert_eq!(upto(&f), 1202, "{share}");
        drop(held);
    }
    look_back(&f.0, never).unwrap();
    assert_eq!((upto(&f), listed(&f).len()), (1203, 3));
}

#[test]
fn privacy_the_look_back_starts_over_when_its_place_means_nothing() {
    type Harm = fn(&Fixture, &Db);
    let ways: [(&str, Harm); 5] = [
        ("missing", |f, _| fs::remove_file(place(f)).unwrap()),
        ("damaged", |f, _| fs::write(place(f), r#"{"version":1,"rec"#).unwrap()),
        ("another number in it", |f, _| { let t = fs::read_to_string(place(f)).unwrap(); fs::write(place(f), t.replace("1200", "1100")).unwrap() }),
        // T3 deleted the newest ones, and new ones got their numbers. There are more of them, so the last number is higher.
        ("the numbers are used again", |_, db| { db.exec(&format!("DELETE FROM {RECORDS} WHERE rowid>10;")); filler(db, "plain", 1300) }),
        ("they start again at a lower number", |_, db| { db.exec(&format!("DELETE FROM {RECORDS};")); filler(db, "plain", 20) }),
    ];
    for (how, harm) in ways {
        let (f, db) = start(&["old", "plain"]);
        filler(&db, "plain", 1200);
        look_back(&f.0, never).unwrap();
        assert_eq!(upto(&f), 1200);
        // An early number that a look from the old place would never reach.
        harm(&f, &db);
        db.exec(&format!("UPDATE {RECORDS} SET thread_id='old',payload_json='{}' WHERE rowid=5;", json!({"id": "x", "toolName": "Read", "input": {"file_path": at(&f, "Life/Top/letter.md")}})));
        assert!(look_back(&f.0, never).unwrap(), "{how}");
        assert_eq!(listed(&f), ["old"], "{how}");
    }
    // Other records in their place, while T3 and the map have none open.
    let (f, db) = start(&["old", "plain"]);
    filler(&db, "plain", 1200);
    look_back(&f.0, never).unwrap();
    drop(db);
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    fs::rename(&path, path.with_extension("old")).unwrap();
    let db = Db::new(&path);
    db.exec(SCHEMA);
    chat(&db, "old", "{}");
    open(&db, "old", &at(&f, "Life/Top/letter.md"));
    filler(&db, "plain", 1300);
    assert!(look_back(&f.0, never).unwrap());
    assert_eq!(listed(&f), ["old"], "other records");
    // A copy put in its place, with the same newest record and another early one.
    let (f, db) = start(&["old", "plain"]);
    filler(&db, "plain", 1200);
    look_back(&f.0, never).unwrap();
    drop(db);
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    fs::copy(&path, path.with_extension("copy")).unwrap();
    let db = Db::open(&path.with_extension("copy"));
    db.exec(&format!("UPDATE {RECORDS} SET thread_id='old',payload_json='{}' WHERE rowid=5;", json!({"id": "x", "toolName": "Read", "input": {"file_path": at(&f, "Life/Top/letter.md")}})));
    drop(db);
    fs::rename(&path, path.with_extension("old")).unwrap();
    fs::rename(path.with_extension("copy"), &path).unwrap();
    assert!(look_back(&f.0, never).unwrap());
    assert_eq!(listed(&f), ["old"], "a copy of them");
}

/// It had found them, and it's past them.
#[test]
fn privacy_the_look_back_finds_them_again_when_the_list_is_lost() {
    let ways: [fn(&Path); 2] = [|p| fs::remove_file(p).unwrap(), |p| fs::write(p, "{").unwrap()];
    for (n, harm) in ways.into_iter().enumerate() {
        let (f, db) = start(&["one", "plain"]);
        open(&db, "one", &at(&f, "Life/Top/letter.md"));
        filler(&db, "plain", 1200);
        assert!(look_back(&f.0, never).unwrap());
        for name in ["private-chats.json", "private-chats.copy.json"] { harm(&place(&f).with_file_name(name)) }
        assert!(look_back(&f.0, never).unwrap(), "{n}");
        assert_eq!(listed(&f), ["one"], "{n}");
    }
}

/// It hadn't ended when the look back passed it, and it ended while no map was open.
#[test]
fn privacy_one_that_ends_while_no_map_is_open_is_found() {
    let (f, db) = start(&["late", "plain"]);
    tool(&db, "late", "running", "Read", json!({"file_path": at(&f, "Life/Top/letter.md")}));
    filler(&db, "plain", 1200);
    for _ in 0..2 { assert!(!look_back(&f.0, never).unwrap()) }
    db.exec(&format!("UPDATE {RECORDS} SET status='completed' WHERE thread_id='late';"));
    assert!(look_back(&f.0, never).unwrap());
    assert_eq!(hidden(&again(&mut f.collector())), ["late"], "on the first map");
}

/// T3 writes before every query of it. Each write gets through at once, and what's written meanwhile is found too, by this one or
/// by the map's own reads. One that ended after later ones has a lower number.
#[test]
fn privacy_t3_writes_while_it_looks_back() {
    let (f, db) = start(&["during", "late", "plain"]);
    filler(&db, "plain", 400);
    tool(&db, "late", "running", "Read", json!({"file_path": at(&f, "Life/Top/letter.md")}));
    filler(&db, "plain", 300);
    let mut c = f.collector();
    assert!(hidden(&again(&mut c)).is_empty());
    let db = Arc::new(db);
    let (writer, life, mut n) = (db.clone(), at(&f, "Life/Top/letter.md"), 0);
    let slowest = Arc::new(std::sync::Mutex::new(Duration::ZERO));
    let slow = slowest.clone();
    rocker::BEFORE.set(Some(Box::new(move |_| {
        let t = Instant::now();
        n += 1;
        filler(&writer, "plain", 5);
        if n == 4 { open(&writer, "during", &life) }
        // The look back is past it or not. The map waits for this one, whichever it is.
        if n == 12 { writer.exec(&format!("UPDATE {RECORDS} SET status='completed' WHERE thread_id='late';")) }
        let mut s = slow.lock().unwrap();
        *s = (*s).max(t.elapsed());
    })));
    let looked = look_back(&f.0, never);
    rocker::BEFORE.set(None);
    looked.unwrap();
    println!("T3's slowest write beside it: {:?}", slowest.lock().unwrap());
    // Nothing of it is left open, so T3 can empty its log.
    db.exec("CREATE TEMP TABLE left AS SELECT 1; PRAGMA wal_checkpoint(TRUNCATE);");
    assert_eq!(fs::metadata(f.0.join(".t3/userdata/statev2.sqlite-wal")).map_or(0, |m| m.len()), 0);
    assert_eq!(hidden(&again(&mut c)), ["during", "late"]);
    look_back(&f.0, never).unwrap();
    assert_eq!(listed(&f), ["during", "late"]);
}

/// The whole of it, as the window runs it: the first map comes first, an old one is found beside it, and a new one while it's open.
#[test]
fn privacy_an_open_map_looks_back_and_tries_again() {
    let (f, db) = start(&["before", "while", "plain"]);
    let life = at(&f, "Life/Top/letter.md");
    open(&db, "before", &life);
    filler(&db, "plain", 700);
    // Its place can't be saved at first, so it doesn't finish.
    fs::create_dir_all(place(&f)).unwrap();
    let (began, mut seen, mut wrote) = (Instant::now(), vec![], false);
    let path = place(&f);
    f.collector().watch(Duration::from_secs(14), |m| {
        let now = hidden(m);
        if seen.last().is_none_or(|(_, x)| *x != now) { seen.push((began.elapsed(), now.clone())) }
        if now == ["before"] && !wrote {
            wrote = true;
            // The map can be this quick, before the look back has tried to save its place.
            while !path.with_file_name("log.txt").exists() && began.elapsed() < Duration::from_secs(8) { std::thread::sleep(Duration::from_millis(10)) }
            fs::remove_dir(&path).unwrap();
            open(&db, "while", &life);
        }
        Ok(())
    }).unwrap();
    println!("{seen:?}");
    assert_eq!(seen.iter().map(|s| s.1.len()).collect::<Vec<_>>(), [0, 1, 2], "{seen:?}");
    assert!(upto(&f) >= 701, "it never finished");
    let log = fs::read_to_string(place(&f).with_file_name("log.txt")).unwrap();
    assert_eq!(log.matches("didn't finish. It's tried again.").count(), 1, "{log}");
    assert!(!log.contains("Rose") && !log.contains("chat:") && !log.contains("before"), "{log}");
}

/// With PC_MAP_REAL_STEPS=1, `cargo test --release -p collect cost_of_opened -- --ignored --nocapture` says what this adds to the
/// map's reads, and how long the look back takes the first time and after.
#[test]
#[ignore = "a measurement, not a check"]
fn cost_of_opened_files() {
    let (f, db) = start(&[]);
    db.exec(&format!("CREATE INDEX t1 ON {RECORDS}(thread_id,type,status); CREATE INDEX t2 ON orchestration_v2_projection_checkpoint_scopes(thread_id); CREATE INDEX t3 ON orchestration_v2_projection_provider_sessions(thread_id); BEGIN;"));
    for i in 0..1600 { chat(&db, &format!("c{i}"), "{}") }
    // As many as in a large fixture: 60,000 of these, of which 16,000 opened a file.
    let text = "x".repeat(6000);
    for i in 0..60_000 {
        let name = if i % 15 < 4 { "Read" } else { "mcp__x" };
        db.exec(&format!("INSERT INTO {RECORDS} VALUES('c{}','dynamic_tool','completed','{}');", i % 1600, json!({"id": i, "output": text, "toolName": name, "input": {"file_path": "D:/work/a.rs"}})));
    }
    // A session for each chat, and ten turns with a checkpoint.
    for i in 0..17_600 {
        let table = if i < 1600 { "provider_sessions" } else { "checkpoint_scopes" };
        db.exec(&format!("INSERT INTO orchestration_v2_projection_{table}(thread_id,payload_json) VALUES('c{}','{}');", i % 1600, json!({"id": i, "cwd": "D:/work/example", "more": &text[..600]})));
    }
    db.exec("COMMIT;");
    let read = |old: Option<&Batch>| {
        let mut b = Batch::at("t3", now());
        let t = Instant::now();
        t3::read(&mut b, &f.0.join(".t3/userdata/statev2.sqlite"), &f.0, &Default::default(), None, old.map(t3::History::from).unwrap_or_default()).unwrap();
        (t.elapsed().as_secs_f64() * 1000., b)
    };
    read(None);
    let mid = |mut v: Vec<f64>| { v.sort_by(f64::total_cmp); (v[v.len() / 2], v[0]) };
    let (first, b) = (mid((0..15).map(|_| read(None).0).collect()), read(None).1);
    let next = mid((0..40).map(|_| read(Some(&b)).0).collect());
    println!("first read {:.1} ms, {:.1} at best; a later one {:.1} ms, {:.1} at best", first.0, first.1, next.0, next.1);
    looked(&f);
}
fn looked(f: &Fixture) {
    for what in ["the first time", "again, with nothing new"] {
        let t = Instant::now();
        look_back(&f.0, never).unwrap();
        println!("the look back, {what}: {:.0} ms, up to {}", t.elapsed().as_secs_f64() * 1000., upto(f));
    }
}
